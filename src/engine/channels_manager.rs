//! Channels Manager: named channel routing across two clips and EXR layers.
//!
//! This module is the canonical implementation. Legacy `engine::shuffle` paths
//! re-export it for old scripts and source integrations.

use super::{AlphaState, Image};
use rayon::prelude::*;

pub const COLOR_LAYER: &str = "Color";
pub const DEFAULT_R: &str = "A.Color.R";
pub const DEFAULT_G: &str = "A.Color.G";
pub const DEFAULT_B: &str = "A.Color.B";
pub const DEFAULT_A: &str = "A.Color.A";
pub const LEGACY_SELECTORS: &[&str] = &[
    "A.Color.R", "A.Color.G", "A.Color.B", "A.Color.A", "B.Color.R", "B.Color.G",
    "B.Color.B", "B.Color.A", "Zero", "One",
];
pub const UV_MAPPING_OPTIONS: &[&str] = &["UVWA", "UVA"];
pub const UV_MAPPING_UVA_INDEX: usize = 1;

/// Case-insensitive prefix test that never splits a UTF-8 character.
///
/// Channel names come from EXR headers and layer names from a free-text
/// inspector field, so both can be non-ASCII. Slicing by byte length on a
/// multi-byte name used to panic inside a viewer render, which took the whole
/// application down.
fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &text[prefix.len()..])
}

/// Pick the display convention for a pass discovered in an EXR header.
///
/// A layer that actually carries named `U` and `V` planes is a UV pass: the
/// expected display is the three-plane `UVA` view (`R=A, G=U, B=V`), while
/// ordinary RGBA and vector layers keep the default `UVWA` mapping.
pub fn uv_mapping_index_for_pass(channels: &[String], pass: &str) -> usize {
    let prefix = format!("{}.", pass);
    let mut has_u = false;
    let mut has_v = false;
    for name in channels {
        let Some(leaf) = strip_prefix_ignore_case(name, &prefix) else {
            continue;
        };
        has_u |= leaf.eq_ignore_ascii_case("u");
        has_v |= leaf.eq_ignore_ascii_case("v");
    }
    if has_u && has_v {
        UV_MAPPING_UVA_INDEX
    } else {
        0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UvMapping {
    /// Four-plane UVWA convention: U=R, V=G, W=B, alpha=A.
    Uvwa,
    /// Three-plane UVA display convention: A=R, U=G, V=B, alpha=A.
    Uva,
}

impl UvMapping {
    pub fn from_index(index: usize) -> Self {
        if index == 1 {
            Self::Uva
        } else {
            Self::Uvwa
        }
    }
}

#[derive(Clone, Debug)]
enum Source {
    Zero,
    One,
    AComp(usize),
    BComp(usize),
    ASide(String),
    BSide(String),
}

fn push_unique(out: &mut Vec<String>, name: String) {
    if out.iter().any(|existing| existing.eq_ignore_ascii_case(&name)) {
        return;
    }
    out.push(name);
}

/// Build the ordered list of selectable channel names from the two inputs.
pub fn channel_options(a_channels: &[String], b_channels: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();

    for name in [
        "A.Color.R",
        "A.Color.G",
        "A.Color.B",
        "A.Color.A",
        "Zero",
        "One",
        "B.Color.R",
        "B.Color.G",
        "B.Color.B",
        "B.Color.A",
    ] {
        push_unique(&mut out, name.to_string());
    }

    for (names, prefix) in [(a_channels, "A."), (b_channels, "B.")] {
        for name in names {
            if name.is_empty() {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            // Bare colour components are already represented by the colour plane.
            if lower == "r" || lower == "g" || lower == "b" || lower == "a" {
                continue;
            }
            let qualified = if lower.starts_with("a.") || lower.starts_with("b.") {
                name.clone()
            } else {
                format!("{}{}", prefix, name)
            };
            push_unique(&mut out, qualified);
        }
    }

    out
}

/// Guess the G/B/A selectors that accompany an R selector.
pub fn gba_from_r(options: &[String], r_selector: &str) -> [String; 3] {
    let mut result = ["Zero".to_string(), "Zero".to_string(), "One".to_string()];

    if !r_selector.to_ascii_lowercase().ends_with(".r") {
        return result;
    }

    // Keep the caller's original spelling (including the A./B. prefix).
    let base = &r_selector[..r_selector.len() - 2];
    for (slot, component) in result.iter_mut().zip(["G", "B", "A"].iter()) {
        let candidate = format!("{}.{}", base, component);
        if options
            .iter()
            .any(|option| option.eq_ignore_ascii_case(&candidate))
        {
            *slot = candidate;
        }
    }

    result
}

fn resolve(selector: &str) -> Source {
    if selector.is_empty() || selector.eq_ignore_ascii_case("zero") {
        return Source::Zero;
    }
    if selector.eq_ignore_ascii_case("one") {
        return Source::One;
    }

    let dot = match selector.find('.') {
        Some(index) => index,
        None => return Source::Zero,
    };
    let prefix = &selector[..dot];
    let from_a = prefix.eq_ignore_ascii_case("A");
    let from_b = prefix.eq_ignore_ascii_case("B");
    if !from_a && !from_b {
        return Source::Zero;
    }

    let rest = &selector[dot + 1..];
    let last_dot = match rest.rfind('.') {
        Some(index) => index,
        None => return Source::Zero,
    };
    let layer = &rest[..last_dot];
    let component = &rest[last_dot + 1..];

    if layer.eq_ignore_ascii_case(COLOR_LAYER) {
        let index = if component.eq_ignore_ascii_case("R") {
            0
        } else if component.eq_ignore_ascii_case("G") {
            1
        } else if component.eq_ignore_ascii_case("B") {
            2
        } else if component.eq_ignore_ascii_case("A") {
            3
        } else {
            return Source::Zero;
        };
        return if from_a {
            Source::AComp(index)
        } else {
            Source::BComp(index)
        };
    }

    // Sidecar keys omit the leading A./B.; `rest` is exactly that key.
    let key = rest.to_string();
    if from_a {
        Source::ASide(key)
    } else {
        Source::BSide(key)
    }
}

fn missing_sidecar_value(key: &str) -> f32 {
    if key.to_ascii_lowercase().ends_with(".a") {
        1.0
    } else {
        0.0
    }
}

fn component_index(name: &str) -> Option<usize> {
    match name.to_ascii_lowercase().as_str() {
        "r" | "x" | "u" => Some(0),
        "g" | "y" | "v" => Some(1),
        "b" | "z" => Some(2),
        "a" | "w" => Some(3),
        _ => None,
    }
}

fn component_plane<'a>(image: &'a Image, prefix: &str, component: &str) -> Option<&'a Vec<f32>> {
    image.channels.iter().find_map(|(key, plane)| {
        strip_prefix_ignore_case(key, prefix)
            .filter(|leaf| !leaf.is_empty() && leaf.eq_ignore_ascii_case(component))
            .map(|_| plane)
    })
}

fn without_side_prefix(name: &str) -> &str {
    if name.len() > 2
        && name
            .get(..2)
            .is_some_and(|head| head.eq_ignore_ascii_case("A.") || head.eq_ignore_ascii_case("B."))
    {
        &name[2..]
    } else {
        name
    }
}

/// A layer lifted out of one clip, together with the size it was lifted from.
///
/// The B clip is not guaranteed to match A — an unconnected input falls back to
/// A, but a second plate or a contact sheet can be a different resolution. The
/// size travels with the planes so the caller remaps instead of indexing past
/// the end of a plane, which used to abort a viewer render.
struct LayerPlanes {
    planes: [Vec<f32>; 4],
    w: usize,
    h: usize,
}

impl LayerPlanes {
    /// Map a destination pixel into this layer. Same-size clips take the
    /// identity path; otherwise the pixel is clamped like `sample()` does.
    fn index_for(&self, x: usize, y: usize, w: usize, h: usize) -> usize {
        if self.w == w && self.h == h {
            return y * w + x;
        }
        let sx = x.min(self.w.saturating_sub(1));
        let sy = y.min(self.h.saturating_sub(1));
        sy * self.w + sx
    }

    fn at(&self, slot: usize, index: usize, fill: f32) -> f32 {
        self.planes[slot].get(index).copied().unwrap_or(fill)
    }
}

/// Force a plane to exactly `len` samples. A truncated or oversized sidecar
/// plane then degrades instead of panicking.
fn fit_plane(mut plane: Vec<f32>, len: usize, fill: f32) -> Vec<f32> {
    if plane.len() != len {
        plane.resize(len, fill);
    }
    plane
}

/// Build RGBA planes from a named EXR layer's sidecar channels.
///
/// Blender writes cryptomatte components as lowercase `r/g/b/a`, normal or
/// vector passes as `x/y/z/w`, and UV passes as `u/v/a` or `u/v/w`, so all
/// spellings are accepted. By default a UV layer follows the UVWA convention
/// `R=U, G=V, B=W, A=A`, with blue zero when W is absent. The UVA display maps
/// `R=A, G=U, B=V, A=A`. A single-plane layer
/// such as `Depth.Z` becomes greyscale RGB with opaque alpha.
fn layer_planes(image: &Image, layer: &str, uv_mapping: UvMapping) -> Option<LayerPlanes> {
    let layer = layer.trim();
    if layer.is_empty() {
        return None;
    }
    let prefix = format!("{}.", layer);
    let mut found: [Option<&Vec<f32>>; 4] = [None, None, None, None];
    for (key, plane) in &image.channels {
        let Some(leaf) = strip_prefix_ignore_case(key, &prefix) else {
            continue;
        };
        if leaf.is_empty() {
            continue;
        }
        if let Some(index) = component_index(leaf) {
            found[index] = Some(plane);
        }
    }
    if found.iter().all(|plane| plane.is_none()) {
        return None;
    }

    let len = image.w.saturating_mul(image.h);
    let w = image.w;
    let h = image.h;
    let planes = if let (Some(u), Some(v)) = (
        component_plane(image, &prefix, "u"),
        component_plane(image, &prefix, "v"),
    ) {
        let alpha = component_plane(image, &prefix, "a")
            .or(found[3])
            .cloned()
            .unwrap_or_else(|| vec![1.0; len]);
        match uv_mapping {
            UvMapping::Uvwa => {
                let blue = component_plane(image, &prefix, "w")
                    .or(found[2])
                    .cloned()
                    .unwrap_or_else(|| vec![0.0; len]);
                [
                    fit_plane(u.clone(), len, 0.0),
                    fit_plane(v.clone(), len, 0.0),
                    fit_plane(blue, len, 0.0),
                    fit_plane(alpha, len, 1.0),
                ]
            }
            UvMapping::Uva => {
                let blue = found[2].cloned().unwrap_or_else(|| v.clone());
                [
                    fit_plane(alpha.clone(), len, 1.0),
                    fit_plane(u.clone(), len, 0.0),
                    fit_plane(blue, len, 0.0),
                    fit_plane(alpha, len, 1.0),
                ]
            }
        }
    } else if found.iter().filter(|plane| plane.is_some()).count() == 1 {
        let plane = found.iter().filter_map(|plane| *plane).next()?;
        let grey = fit_plane(plane.clone(), len, 0.0);
        [grey.clone(), grey.clone(), grey, vec![1.0; len]]
    } else {
        // Missing components are zero, except alpha which stays opaque. A
        // present-but-short plane is padded with the same default.
        let plane_or = |slot: usize, fill: f32| {
            found[slot]
                .map(|p| fit_plane(p.clone(), len, fill))
                .unwrap_or_else(|| vec![fill; len])
        };
        [
            plane_or(0, 0.0),
            plane_or(1, 0.0),
            plane_or(2, 0.0),
            plane_or(3, 1.0),
        ]
    };
    Some(LayerPlanes { planes, w, h })
}

fn sample(source: &Source, a: &Image, b: &Image, x: usize, y: usize) -> f32 {
    let a_index = y * a.w + x;
    let bx = x.min(b.w.saturating_sub(1));
    let by = y.min(b.h.saturating_sub(1));
    let b_index = by * b.w + bx;

    match source {
        Source::Zero => 0.0,
        Source::One => 1.0,
        Source::AComp(i) => a.px.get(a_index).map(|pixel| pixel[*i]).unwrap_or(0.0),
        Source::BComp(i) => b.px.get(b_index).map(|pixel| pixel[*i]).unwrap_or(0.0),
        Source::ASide(key) => a
            .channels
            .get(key)
            .and_then(|plane| plane.get(a_index))
            .copied()
            .unwrap_or_else(|| missing_sidecar_value(key)),
        Source::BSide(key) => b
            .channels
            .get(key)
            .and_then(|plane| plane.get(b_index))
            .copied()
            .unwrap_or_else(|| missing_sidecar_value(key)),
    }
}

/// Resolve the four streams for one destination pixel.
///
/// Keeping this read-only lets the caller write into disjoint row chunks from
/// Rayon without sharing a mutable sidecar buffer between threads.
fn stream_at(
    a: &Image,
    b: &Image,
    w: usize,
    h: usize,
    sources: &[Source; 4],
    extracted: Option<&LayerPlanes>,
    x: usize,
    y: usize,
) -> [f32; 4] {
    if let Some(layer) = extracted {
        let src = layer.index_for(x, y, w, h);
        [
            layer.at(0, src, 0.0),
            layer.at(1, src, 0.0),
            layer.at(2, src, 0.0),
            layer.at(3, src, 1.0),
        ]
    } else {
        [
            sample(&sources[0], a, b, x, y),
            sample(&sources[1], a, b, x, y),
            sample(&sources[2], a, b, x, y),
            sample(&sources[3], a, b, x, y),
        ]
    }
}

/// Compose four named streams into RGBA pixels with the default UVWA mapping.
/// Callers that need the UVA display should use
/// `render_with_uv_mapping()`.
pub fn render(
    a: &Image,
    b: &Image,
    selectors: &[String; 4],
    components: usize,
    alpha_state: usize,
    output_layer: &str,
) -> Image {
    render_with_uv_mapping(
        a,
        b,
        selectors,
        components,
        alpha_state,
        output_layer,
        UvMapping::Uvwa,
    )
}

/// Compose four named streams into RGBA pixels, or into a named output layer.
pub fn render_with_uv_mapping(
    a: &Image,
    b: &Image,
    selectors: &[String; 4],
    components: usize,
    alpha_state: usize,
    output_layer: &str,
    uv_mapping: UvMapping,
) -> Image {
    let out_alpha_state = AlphaState::from_index(alpha_state);
    let w = a.w;
    let h = a.h;

    let defaults = [
        DEFAULT_R.to_string(),
        DEFAULT_G.to_string(),
        DEFAULT_B.to_string(),
        DEFAULT_A.to_string(),
    ];
    let chosen: [&str; 4] = if selectors.iter().all(|selector| selector.is_empty()) {
        [
            defaults[0].as_str(),
            defaults[1].as_str(),
            defaults[2].as_str(),
            defaults[3].as_str(),
        ]
    } else {
        [
            selectors[0].as_str(),
            selectors[1].as_str(),
            selectors[2].as_str(),
            selectors[3].as_str(),
        ]
    };

    let sources: [Source; 4] = [
        resolve(chosen[0]),
        resolve(chosen[1]),
        resolve(chosen[2]),
        resolve(chosen[3]),
    ];

    let layer_name = output_layer.trim();
    let to_pixels = layer_name.is_empty() || layer_name.eq_ignore_ascii_case(COLOR_LAYER);
    // A named layer found on either input is an extraction request, matching the
    // inspector hint and the artist's expectation. Only an unknown layer name
    // falls back to the legacy "write selected channels to a new sidecar" path.
    let extracted = if to_pixels {
        None
    } else {
        layer_planes(a, layer_name, uv_mapping)
            .or_else(|| layer_planes(b, layer_name, uv_mapping))
            .or_else(|| {
                let stripped = without_side_prefix(layer_name);
                if stripped == layer_name {
                    None
                } else {
                    layer_planes(a, stripped, uv_mapping)
                        .or_else(|| layer_planes(b, stripped, uv_mapping))
                }
            })
    };
    let extracts_to_pixels = extracted.is_some();

    let mut result = Image::new(w, h);
    result.alpha_state = out_alpha_state;
    result.channels = a.channels.clone();
    if !to_pixels && !extracts_to_pixels {
        result.px = a.px.clone();
    }

    if w == 0 || h == 0 {
        if !to_pixels && !extracts_to_pixels {
            result
                .channels
                .insert(format!("{}.R", layer_name), Vec::new());
            result
                .channels
                .insert(format!("{}.G", layer_name), Vec::new());
            result
                .channels
                .insert(format!("{}.B", layer_name), Vec::new());
            result
                .channels
                .insert(format!("{}.A", layer_name), Vec::new());
        }
        return result;
    }

    if to_pixels || extracts_to_pixels {
        result
            .px
            .par_chunks_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, pixel) in row.iter_mut().enumerate() {
                    let stream = stream_at(
                        a,
                        b,
                        w,
                        h,
                        &sources,
                        extracted.as_ref(),
                        x,
                        y,
                    );
                    let mut rgba = match components {
                        1 => [stream[0], stream[1], stream[2], 1.0],
                        2 => [0.0, 0.0, 0.0, stream[3]],
                        _ => stream,
                    };
                    if out_alpha_state == AlphaState::Opaque {
                        rgba[3] = 1.0;
                    }
                    // Premultiplied output assumes the selected RGB streams are
                    // already associated with the selected alpha. Straight
                    // output keeps them as authored, so A=0 can retain colour.
                    *pixel = rgba;
                }
            });
    } else {
        let len = w.saturating_mul(h);
        let mut planes: [Vec<f32>; 4] = [
            vec![0.0; len],
            vec![0.0; len],
            vec![0.0; len],
            vec![0.0; len],
        ];
        let [p0, p1, p2, p3] = &mut planes;
        p0.par_chunks_mut(w)
            .zip(p1.par_chunks_mut(w))
            .zip(p2.par_chunks_mut(w))
            .zip(p3.par_chunks_mut(w))
            .enumerate()
            .for_each(|(y, (((r0, r1), r2), r3))| {
                for x in 0..w {
                    let stream = stream_at(a, b, w, h, &sources, None, x, y);
                    r0[x] = stream[0];
                    r1[x] = stream[1];
                    r2[x] = stream[2];
                    r3[x] = stream[3];
                }
            });
        result
            .channels
            .insert(format!("{}.R", layer_name), planes[0].clone());
        result
            .channels
            .insert(format!("{}.G", layer_name), planes[1].clone());
        result
            .channels
            .insert(format!("{}.B", layer_name), planes[2].clone());
        result
            .channels
            .insert(format!("{}.A", layer_name), planes[3].clone());
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn image(w: usize, h: usize, px: Vec<[f32; 4]>) -> Image {
        Image {
            w,
            h,
            px,
            channels: BTreeMap::new(),
            alpha_state: AlphaState::Premultiplied,
            windows: None,
            deep: None,
        }
    }

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    fn strings3(names: [&str; 3]) -> [String; 3] {
        names.map(|name| name.to_string())
    }

    #[test]
    fn channel_options_ordering_and_dedup() {
        let a = strings(&["beauty.R", "depth.Z", "R", "BEAUTY.r"]);
        let b = strings(&["beauty.R", "normal.X", "A.vel.Y"]);
        let got = channel_options(&a, &b);
        let expected = strings(&[
            "A.Color.R",
            "A.Color.G",
            "A.Color.B",
            "A.Color.A",
            "Zero",
            "One",
            "B.Color.R",
            "B.Color.G",
            "B.Color.B",
            "B.Color.A",
            "A.beauty.R",
            "A.depth.Z",
            "B.beauty.R",
            "B.normal.X",
            "A.vel.Y",
        ]);
        assert_eq!(got, expected);
    }

    #[test]
    fn gba_from_r_complete_and_missing_planes() {
        let complete = channel_options(&strings(&["beauty.R", "beauty.G", "beauty.B", "beauty.A"]), &[]);
        assert_eq!(
            gba_from_r(&complete, "A.beauty.R"),
            strings3(["A.beauty.G", "A.beauty.B", "A.beauty.A"])
        );

        let partial = channel_options(&strings(&["beauty.R", "beauty.G"]), &[]);
        assert_eq!(
            gba_from_r(&partial, "a.beauty.r"),
            strings3(["a.beauty.G", "Zero", "One"])
        );
        assert_eq!(gba_from_r(&partial, "Zero"), strings3(["Zero", "Zero", "One"]));
    }

    #[test]
    fn render_moves_a_color_r_into_every_component() {
        let a = image(
            2,
            2,
            vec![
                [0.2, 0.8, 0.5, 0.9],
                [0.4, 0.1, 0.7, 0.3],
                [0.6, 0.2, 0.9, 0.7],
                [0.8, 0.3, 0.1, 0.2],
            ],
        );
        let b = image(1, 1, vec![[1.0, 1.0, 1.0, 1.0]]);
        let selectors = strings(&["A.Color.R", "A.Color.R", "A.Color.R", "A.Color.R"]);
        let selectors = [selectors[0].clone(), selectors[1].clone(), selectors[2].clone(), selectors[3].clone()];
        let out = render(&a, &b, &selectors, 0, 0, "");
        for index in 0..4 {
            let value = a.px[index][0];
            assert!((out.px[index][0] - value).abs() < 1e-6);
            assert!((out.px[index][1] - value).abs() < 1e-6);
            assert!((out.px[index][2] - value).abs() < 1e-6);
            assert!((out.px[index][3] - value).abs() < 1e-6);
        }
    }

    #[test]
    fn render_writes_named_sidecar_layer() {
        let mut a = image(2, 1, vec![[0.2, 0.3, 0.4, 0.5], [0.6, 0.7, 0.8, 0.9]]);
        a.channels
            .insert("depth.Z".to_string(), vec![1.0, 2.0]);
        let b = image(1, 1, vec![[0.0, 0.0, 0.0, 0.0]]);
        let selectors = strings(&["A.Color.G", "A.Color.B", "Zero", "One"]);
        let selectors = [selectors[0].clone(), selectors[1].clone(), selectors[2].clone(), selectors[3].clone()];
        let out = render(&a, &b, &selectors, 0, 1, "Matte");

        assert_eq!(out.px, a.px);
        assert_eq!(out.channels.get("depth.Z"), a.channels.get("depth.Z"));
        assert_eq!(out.channels.get("Matte.R").unwrap(), &vec![0.3, 0.7]);
        assert_eq!(out.channels.get("Matte.G").unwrap(), &vec![0.4, 0.8]);
        assert_eq!(out.channels.get("Matte.B").unwrap(), &vec![0.0, 0.0]);
        assert_eq!(out.channels.get("Matte.A").unwrap(), &vec![1.0, 1.0]);
    }

    #[test]
    fn straight_output_keeps_rgb_with_zero_alpha() {
        let a = image(1, 1, vec![[0.5, 0.25, 0.1, 1.0]]);
        let b = image(1, 1, vec![[0.0; 4]]);
        let s = strings(&["A.Color.R", "A.Color.G", "A.Color.B", "Zero"]);
        let selectors = [s[0].clone(), s[1].clone(), s[2].clone(), s[3].clone()];

        let out = render(&a, &b, &selectors, 0, 1, "");
        assert_eq!(out.alpha_state, AlphaState::Straight);
        assert_eq!(out.pixel_at(0, 0), [0.5, 0.25, 0.1, 0.0]);
    }

    #[test]
    fn opaque_output_forces_alpha_to_one() {
        let a = image(1, 1, vec![[0.5, 0.25, 0.1, 0.3]]);
        let b = image(1, 1, vec![[0.0; 4]]);
        let s = strings(&["A.Color.R", "A.Color.G", "A.Color.B", "A.Color.A"]);
        let selectors = [s[0].clone(), s[1].clone(), s[2].clone(), s[3].clone()];

        let out = render(&a, &b, &selectors, 0, 2, "");
        assert_eq!(out.alpha_state, AlphaState::Opaque);
        assert_eq!(out.pixel_at(0, 0), [0.5, 0.25, 0.1, 1.0]);
    }

    fn uv_selectors() -> [String; 4] {
        let s = strings(&["A.Color.R", "A.Color.G", "A.Color.B", "A.Color.A"]);
        [s[0].clone(), s[1].clone(), s[2].clone(), s[3].clone()]
    }

    fn uva_image() -> Image {
        let mut a = image(2, 1, vec![[0.0; 4], [0.0; 4]]);
        a.channels
            .insert("View Layer.UV.U".to_string(), vec![0.25, 0.75]);
        a.channels
            .insert("View Layer.UV.V".to_string(), vec![0.50, 0.10]);
        a.channels
            .insert("View Layer.UV.A".to_string(), vec![1.0, 0.0]);
        a
    }

    #[test]
    fn named_uva_layer_uses_uvwa_mapping_by_default() {
        let a = uva_image();
        let b = image(1, 1, vec![[0.0; 4]]);
        let out = render(&a, &b, &uv_selectors(), 0, 0, "View Layer.UV");

        assert_eq!(out.pixel_at(0, 0), [0.25, 0.50, 0.0, 1.0]);
        assert_eq!(out.pixel_at(1, 0), [0.75, 0.10, 0.0, 0.0]);
    }

    #[test]
    fn named_uva_layer_can_use_uva_display() {
        let a = uva_image();
        let b = image(1, 1, vec![[0.0; 4]]);
        let out = render_with_uv_mapping(
            &a,
            &b,
            &uv_selectors(),
            0,
            0,
            "View Layer.UV",
            UvMapping::Uva,
        );

        assert_eq!(out.pixel_at(0, 0), [1.0, 0.25, 0.50, 1.0]);
        assert_eq!(out.pixel_at(1, 0), [0.0, 0.75, 0.10, 0.0]);
    }

    #[test]
    fn named_uvw_layer_uses_w_for_blue() {
        let mut a = uva_image();
        a.channels
            .insert("View Layer.UV.W".to_string(), vec![0.80, 0.60]);
        let b = image(1, 1, vec![[0.0; 4]]);
        let out = render(&a, &b, &uv_selectors(), 0, 0, "View Layer.UV");

        assert_eq!(out.pixel_at(0, 0), [0.25, 0.50, 0.80, 1.0]);
        assert_eq!(out.pixel_at(1, 0), [0.75, 0.10, 0.60, 0.0]);
    }

    #[test]
    fn generated_passes_select_the_uv_display_only_for_uv_layers() {
        let channels: Vec<String> = [
            "R",
            "G",
            "B",
            "A",
            "View Layer.Combined.R",
            "View Layer.Combined.G",
            "View Layer.Combined.B",
            "View Layer.Combined.A",
            "View Layer.UV.U",
            "View Layer.UV.V",
            "View Layer.UV.A",
            "View Layer.Normal.X",
            "View Layer.Normal.Y",
            "View Layer.Normal.Z",
        ]
        .iter()
        .map(|name| name.to_string())
        .collect();

        assert_eq!(
            uv_mapping_index_for_pass(&channels, "View Layer.UV"),
            UV_MAPPING_UVA_INDEX
        );
        assert_eq!(
            uv_mapping_index_for_pass(&channels, "View Layer.Combined"),
            0
        );
        assert_eq!(uv_mapping_index_for_pass(&channels, "View Layer.Normal"), 0);
        assert_eq!(uv_mapping_index_for_pass(&channels, "Color"), 0);
    }

    #[test]
    fn extraction_from_a_smaller_b_does_not_panic() {
        // B clips are not guaranteed to match A: an unconnected input falls
        // back to A, but a second plate or a contact sheet can be smaller.
        // Extracting a layer from the smaller side used to index past the
        // plane, which crashed the whole application during a viewer render.
        let a = image(4, 4, vec![[0.1, 0.2, 0.3, 1.0]; 16]);
        let mut b = image(2, 2, vec![[0.0; 4]; 4]);
        b.channels.insert("Depth.Z".to_string(), vec![0.25, 0.5, 0.75, 1.0]);
        let out = render(&a, &b, &uv_selectors(), 0, 0, "Depth");
        assert_eq!(out.px.len(), 16);
        // The smaller source is sampled with the same clamped nearest rule as
        // the per-pixel selector path, so the whole frame is covered.
        assert_eq!(out.pixel_at(0, 0), [0.25, 0.25, 0.25, 1.0]);
        assert_eq!(out.pixel_at(3, 3), [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn malformed_sidecar_plane_length_does_not_panic() {
        // A channel plane shorter than the image (truncated EXR, mixed
        // resolutions) must degrade instead of indexing out of bounds.
        let a = image(2, 2, vec![[0.0; 4]; 4]);
        let mut b = image(2, 2, vec![[0.0; 4]; 4]);
        b.channels.insert("Depth.Z".to_string(), vec![0.5]);
        let out = render(&a, &b, &uv_selectors(), 0, 0, "Depth");
        assert_eq!(out.px.len(), 4);
    }

    #[test]
    fn non_ascii_layer_names_do_not_split_a_character() {
        // Byte-length slicing on a UTF-8 name panicked when the layer name
        // started with a multi-byte character.
        let mut a = image(1, 1, vec![[0.0; 4]]);
        a.channels.insert("深度.Z".to_string(), vec![0.5]);
        a.channels.insert("€.R".to_string(), vec![0.5]);
        let b = image(1, 1, vec![[0.0; 4]]);
        let out = render(&a, &b, &uv_selectors(), 0, 0, "深度");
        assert_eq!(out.pixel_at(0, 0), [0.5, 0.5, 0.5, 1.0]);
        let _ = render(&a, &b, &uv_selectors(), 0, 0, "€");
        let _ = render(&a, &b, &uv_selectors(), 0, 0, "Écran");
        let _ = channel_options(&strings(&["深度.Z"]), &[]);
        let _ = uv_mapping_index_for_pass(&strings(&["深度.Z"]), "深度");
    }

    #[test]
    fn generated_uv_pass_detection_ignores_case() {
        let channels: Vec<String> = ["uv.u", "uv.v", "uv.a"]
            .iter()
            .map(|name| name.to_string())
            .collect();
        assert_eq!(uv_mapping_index_for_pass(&channels, "UV"), UV_MAPPING_UVA_INDEX);
        // One plane alone is not enough to identify a UV pass.
        let partial: Vec<String> = ["UV.U".to_string()].into();
        assert_eq!(uv_mapping_index_for_pass(&partial, "UV"), 0);
    }
}
