//! Deep pixel samples carried alongside a flat `Image`.
//!
//! A deep image stores an arbitrary number of samples at every pixel, each
//! with a camera-space depth `z` and premultiplied RGBA. Noda's conventions
//! match the rest of the engine: premultiplied RGBA, smaller `z` is nearer,
//! and samples inside a pixel are sorted front-to-back. Auxiliary per-sample
//! channels (AOVs) travel in `aovs`, so deep samples can carry normals,
//! IDs, or Cryptomatte values without flattening them away.
//!
//! `DeepFrame` is an optional payload on `Image` (`Image::deep`). Flat
//! operators keep working on `Image::px` and simply drop the payload; deep
//! operators in the next stages will read and write `DeepFrame` explicitly.

use std::collections::BTreeMap;
use std::ops::Range;

use super::{AlphaState, Image, ImageWindows};

/// Default upper bound on samples per pixel used by DeepCompress.
pub const DEFAULT_MAX_SAMPLES: usize = 64;

/// Standard depth channel name in OpenEXR deep files and Noda's flat sidecar.
pub const Z_CHANNEL: &str = "Z";

#[derive(Clone, Debug, PartialEq)]
pub struct DeepFrame {
    pub w: usize,
    pub h: usize,
    /// Number of samples in each pixel, row-major (`w * h` entries).
    pub counts: Vec<u32>,
    /// Depth of every sample, smaller is nearer. Sorted ascending within each
    /// pixel. Length equals the sum of `counts`.
    pub z: Vec<f32>,
    /// Premultiplied RGBA of every sample, in the same order as `z`.
    pub rgba: Vec<[f32; 4]>,
    /// Per-sample auxiliary channels. Every vector has the same length as `z`.
    pub aovs: BTreeMap<String, Vec<f32>>,
    /// Data/display window pair inherited from the EXR header, if any.
    pub windows: Option<ImageWindows>,
}

impl DeepFrame {
    pub fn new(w: usize, h: usize) -> Self {
        let w = w.max(1);
        let h = h.max(1);
        DeepFrame {
            w,
            h,
            counts: vec![0; w * h],
            z: Vec::new(),
            rgba: Vec::new(),
            aovs: BTreeMap::new(),
            windows: None,
        }
    }

    /// Total number of samples across all pixels.
    pub fn sample_total(&self) -> usize {
        self.counts.iter().map(|&c| c as usize).sum()
    }

    /// Cumulative sample offsets, `w * h + 1` entries. Matches the OpenEXR
    /// deep pixel offset table layout (one extra terminal entry).
    pub fn offsets(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.counts.len() + 1);
        out.push(0);
        for &c in &self.counts {
            out.push(out.last().copied().unwrap_or(0) + c as usize);
        }
        out
    }

    /// Sample slice for a pixel in data-window coordinates.
    pub fn pixel_range(&self, x: usize, y: usize) -> Range<usize> {
        let offsets = self.offsets();
        let i = y * self.w + x;
        offsets[i]..offsets[i + 1]
    }

    /// Check the structural invariants of a deep frame.
    pub fn validate(&self) -> Result<(), String> {
        if self.w == 0 || self.h == 0 || self.counts.len() != self.w * self.h {
            return Err("deep frame dimensions do not match its sample counts".into());
        }
        let total = self.sample_total();
        if self.z.len() != total || self.rgba.len() != total {
            return Err(format!(
                "deep sample arrays have mismatched lengths: z={}, rgba={}, counts={}",
                self.z.len(),
                self.rgba.len(),
                total
            ));
        }
        if self.z.iter().any(|v| v.is_nan()) {
            return Err("deep frame contains NaN depth samples".into());
        }
        for (name, values) in &self.aovs {
            if values.len() != total {
                return Err(format!(
                    "deep AOV '{}' has {} values, expected {}",
                    name,
                    values.len(),
                    total
                ));
            }
        }
        Ok(())
    }

    /// Sort every pixel's samples by depth (front-to-back, stable).
    pub fn sort_pixels_front_to_back(&mut self) {
        let offsets = self.offsets();
        for pixel in 0..self.counts.len() {
            let start = offsets[pixel];
            let end = offsets[pixel + 1];
            if end - start < 2 {
                continue;
            }
            let mut indices: Vec<usize> = (start..end).collect();
            indices.sort_by(|&a, &b| {
                let za = if self.z[a].is_nan() {
                    f32::INFINITY
                } else {
                    self.z[a]
                };
                let zb = if self.z[b].is_nan() {
                    f32::INFINITY
                } else {
                    self.z[b]
                };
                za.total_cmp(&zb)
            });
            let z = &mut self.z;
            let rgba = &mut self.rgba;
            let aovs = &mut self.aovs;
            let mut reordered_z = Vec::with_capacity(indices.len());
            let mut reordered_rgba = Vec::with_capacity(indices.len());
            let names: Vec<String> = aovs.keys().cloned().collect();
            let mut reordered_aovs: BTreeMap<&str, Vec<f32>> = BTreeMap::new();
            for name in &names {
                reordered_aovs.insert(name.as_str(), Vec::with_capacity(indices.len()));
            }
            for &src in &indices {
                reordered_z.push(z[src]);
                reordered_rgba.push(rgba[src]);
                for (name, values) in &mut reordered_aovs {
                    values.push(aovs[*name][src]);
                }
            }
            z[start..end].copy_from_slice(&reordered_z);
            rgba[start..end].copy_from_slice(&reordered_rgba);
            for (name, values) in reordered_aovs {
                aovs.get_mut(name).unwrap()[start..end].copy_from_slice(&values);
            }
        }
    }

    /// Limit samples per pixel while preserving the total opacity and colour
    /// of the discarded tail. The frontmost `max - 1` samples are kept
    /// verbatim; the remaining samples are composited over into one final
    /// sample whose depth is that of the first tail sample.
    pub fn compress(&self, max_samples: usize) -> DeepFrame {
        if max_samples == 0 {
            let mut out = DeepFrame::new(self.w, self.h);
            out.windows = self.windows;
            return out;
        }
        self.validate().expect("valid deep frame before compress");
        let mut out = DeepFrame::new(self.w, self.h);
        out.windows = self.windows;
        let aov_names: Vec<String> = self.aovs.keys().cloned().collect();
        for name in &aov_names {
            out.aovs.insert(name.clone(), Vec::new());
        }
        let offsets = self.offsets();
        for pixel in 0..self.counts.len() {
            let start = offsets[pixel];
            let end = offsets[pixel + 1];
            let n = end - start;
            if n <= max_samples {
                out.counts[pixel] = n as u32;
                for i in start..end {
                    out.z.push(self.z[i]);
                    out.rgba.push(self.rgba[i]);
                    for (name, values) in &mut out.aovs {
                        values.push(self.aovs[name][i]);
                    }
                }
                continue;
            }
            let head_end = start + max_samples - 1;
            out.counts[pixel] = max_samples as u32;
            for i in start..head_end {
                out.z.push(self.z[i]);
                out.rgba.push(self.rgba[i]);
                for (name, values) in &mut out.aovs {
                    values.push(self.aovs[name][i]);
                }
            }
            let mut acc = [0.0f32; 4];
            let mut weighted: BTreeMap<&str, f32> = BTreeMap::new();
            for name in &aov_names {
                weighted.insert(name.as_str(), 0.0);
            }
            for i in head_end..end {
                let behind = 1.0 - acc[3].clamp(0.0, 1.0);
                let alpha = self.rgba[i][3].clamp(0.0, 1.0);
                // RGB is already premultiplied; only AOVs are straight data.
                for c in 0..3 {
                    acc[c] += behind * self.rgba[i][c];
                }
                acc[3] += behind * alpha;
                for (name, values) in &mut weighted {
                    *values += behind * alpha * self.aovs[*name][i];
                }
            }
            out.z.push(self.z[head_end]);
            out.rgba.push(acc);
            let total_w = acc[3];
            for (name, values) in &mut out.aovs {
                values.push(if total_w > 0.0 {
                    weighted[name.as_str()] / total_w
                } else {
                    0.0
                });
            }
        }
        out
    }

    /// Flatten the deep samples front-to-back with premultiplied over.
    /// The resulting `Image` keeps a `Z` plane (nearest visibly covered
    /// sample) and flattened AOV planes in its sidecar channels.
    pub fn flatten(&self) -> Image {
        self.validate().expect("valid deep frame before flatten");
        let mut out = Image::new(self.w, self.h);
        out.alpha_state = AlphaState::Premultiplied;
        out.windows = self.windows;
        let mut z_plane = vec![f32::INFINITY; out.px.len()];
        let mut aov_planes: BTreeMap<String, Vec<f32>> = BTreeMap::new();
        for name in self.aovs.keys() {
            aov_planes.insert(name.clone(), vec![0.0; out.px.len()]);
        }
        let offsets = self.offsets();
        for pixel in 0..self.counts.len() {
            let start = offsets[pixel];
            let end = offsets[pixel + 1];
            let mut acc = [0.0f32; 4];
            let mut nearest_z = f32::INFINITY;
            for i in start..end {
                let s = self.rgba[i];
                let alpha = s[3].clamp(0.0, 1.0);
                let behind = 1.0 - acc[3].clamp(0.0, 1.0);
                for c in 0..3 {
                    acc[c] += behind * s[c];
                }
                acc[3] += behind * alpha;
                if alpha > 1e-4 && nearest_z.is_infinite() {
                    nearest_z = self.z[i];
                }
                for (name, plane) in &mut aov_planes {
                    plane[pixel] += behind * alpha * self.aovs[name][i];
                }
            }
            // AOVs are straight per-sample data values; normalise their
            // coverage-weighted sum by total opacity so flat AOV planes stay
            // meaningful (e.g. object IDs are not scaled by alpha).
            if acc[3] > 0.0 {
                for plane in aov_planes.values_mut() {
                    plane[pixel] /= acc[3];
                }
            }
            out.px[pixel] = acc;
            z_plane[pixel] = if nearest_z.is_infinite() {
                self.z.get(start).copied().unwrap_or(f32::INFINITY)
            } else {
                nearest_z
            };
        }
        out.channels.insert(Z_CHANNEL.to_string(), z_plane);
        out.channels.extend(aov_planes);
        out
    }

    /// Build a single-sample deep frame from a flat image. `depth` overrides
    /// `Image::channels["Z"]`; with neither, depth is zero.
    pub fn from_flat(image: &Image, depth: Option<&[f32]>) -> DeepFrame {
        let mut out = DeepFrame::new(image.w, image.h);
        out.windows = image.windows;
        let flat = image.as_premultiplied();
        let z_source = depth.or_else(|| flat.channels.get(Z_CHANNEL).map(Vec::as_slice));
        for (i, p) in flat.px.iter().enumerate() {
            out.counts[i] = 1;
            out.z.push(z_source.and_then(|v| v.get(i)).copied().unwrap_or(0.0));
            out.rgba.push(*p);
        }
        for (name, values) in &flat.channels {
            if name == Z_CHANNEL || values.len() != flat.px.len() {
                continue;
            }
            out.aovs.insert(name.clone(), values.clone());
        }
        out
    }

    /// Sorted channel names for an OpenEXR deep header: the core `Z`, `R`,
    /// `G`, `B`, `A` planes plus every per-sample AOV.
    pub fn channel_names(&self) -> Vec<String> {
        let mut names = vec![
            Z_CHANNEL.to_string(),
            "R".into(),
            "G".into(),
            "B".into(),
            "A".into(),
        ];
        for name in self.aovs.keys() {
            if name != Z_CHANNEL && !names.contains(name) {
                names.push(name.clone());
            }
        }
        names.sort();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_frame() -> DeepFrame {
        let mut d = DeepFrame::new(2, 1);
        // Pixel (0,0): two samples, far one stored first on purpose.
        d.counts = vec![2, 1];
        d.z = vec![8.0, 3.0, 5.0];
        d.rgba = vec![
            [0.5, 0.0, 0.0, 0.5],  // far red
            [0.0, 0.0, 0.5, 0.5],  // near blue
            [0.0, 0.8, 0.0, 0.8],  // pixel (1,0) green
        ];
        d.aovs.insert("id".into(), vec![1.0, 2.0, 3.0]);
        d
    }

    #[test]
    fn sort_pixels_front_to_back_permutes_rgba_and_aovs_together() {
        let mut d = sample_frame();
        d.sort_pixels_front_to_back();
        assert_eq!(d.offsets(), vec![0, 2, 3]);
        assert_eq!(d.pixel_range(0, 0), 0..2);
        assert_eq!(d.z, vec![3.0, 8.0, 5.0]);
        assert_eq!(d.rgba[0], [0.0, 0.0, 0.5, 0.5]);
        assert_eq!(d.rgba[1], [0.5, 0.0, 0.0, 0.5]);
        assert_eq!(d.aovs["id"], vec![2.0, 1.0, 3.0]);
        assert!(d.validate().is_ok());
    }

    #[test]
    fn flatten_composites_premultiplied_front_to_back_and_keeps_visible_depth() {
        let mut d = sample_frame();
        d.sort_pixels_front_to_back();
        let flat = d.flatten();
        assert_eq!(flat.alpha_state, AlphaState::Premultiplied);
        // near blue 0.5 over far red 0.5 => rgb (0.25, 0, 0.5), a 0.75
        assert!((flat.px[0][0] - 0.25).abs() < 1e-6);
        assert!((flat.px[0][2] - 0.5).abs() < 1e-6);
        assert!((flat.px[0][3] - 0.75).abs() < 1e-6);
        assert_eq!(flat.px[1], [0.0, 0.8, 0.0, 0.8]);
        assert_eq!(flat.channels[Z_CHANNEL][0], 3.0);
        assert_eq!(flat.channels[Z_CHANNEL][1], 5.0);
        // weighted AOV: (0.5 * 2 + 0.5 * 1 * 0.5) / 0.75 = 1.666...
        assert!((flat.channels["id"][0] - 5.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn compress_preserves_total_coverage_by_merging_the_tail() {
        let mut d = DeepFrame::new(1, 1);
        d.counts = vec![4];
        d.z = vec![1.0, 2.0, 3.0, 4.0];
        d.rgba = vec![
            [0.1, 0.0, 0.0, 0.25],
            [0.0, 0.2, 0.0, 0.25],
            [0.0, 0.0, 0.3, 0.25],
            [0.4, 0.0, 0.0, 0.25],
        ];
        d.aovs.insert("id".into(), vec![10.0, 20.0, 30.0, 40.0]);

        let c = d.compress(2);
        assert!(c.validate().is_ok());
        assert_eq!(c.counts, vec![2]);
        assert_eq!(&c.z, &[1.0, 2.0]);
        assert_eq!(c.rgba[0], d.rgba[0]);
        assert_eq!(c.aovs["id"][0], 10.0);
        // Tail starts at sample 1: 0.25 + 0.75*0.25 + 0.5625*0.25
        let expected_a = 0.25 + 0.75 * 0.25 + 0.5625 * 0.25;
        assert!((c.rgba[1][3] - expected_a).abs() < 1e-6);
        let before = d.flatten();
        let after = c.flatten();
        for ch in 0..4 {
            assert!((before.px[0][ch] - after.px[0][ch]).abs() < 1e-6);
        }
        assert!((before.channels["id"][0] - after.channels["id"][0]).abs() < 1e-6);

        let empty = d.compress(0);
        assert_eq!(empty.counts, vec![0]);
        assert_eq!(empty.flatten().px[0], [0.0; 4]);
    }

    #[test]
    fn from_flat_round_trips_depth_and_aovs() {
        let mut flat = Image::new(2, 1);
        flat.px[0] = [0.2, 0.4, 0.6, 0.8];
        flat.channels.insert(Z_CHANNEL.into(), vec![9.0, 12.0]);
        flat.channels.insert("id".into(), vec![3.0, 4.0]);
        let deep = DeepFrame::from_flat(&flat, None);
        assert!(deep.validate().is_ok());
        assert_eq!(deep.counts, vec![1, 1]);
        assert_eq!(deep.z, vec![9.0, 12.0]);
        assert_eq!(deep.rgba[0], [0.2, 0.4, 0.6, 0.8]);
        assert_eq!(deep.aovs["id"], vec![3.0, 4.0]);
        let back = deep.flatten();
        assert_eq!(back.px[0], flat.px[0]);
        assert_eq!(back.channels[Z_CHANNEL], vec![9.0, 12.0]);
        assert_eq!(back.channels["id"], vec![3.0, 0.0]);
    }

    #[test]
    fn validate_rejects_mismatched_aov_lengths() {
        let mut d = sample_frame();
        d.aovs.insert("broken".into(), vec![1.0]);
        assert!(d.validate().is_err());
    }
}
