//! CPU-precomputed 2D CDF for HDRI importance sampling.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use super::layout::MAX_RT_CDF_SAMPLES;

const CDF_WIDTH: usize = 64;
const CDF_HEIGHT: usize = 48;

#[derive(Clone, Copy, Debug)]
pub struct EnvSample {
    pub direction: [f32; 3],
    pub radiance: [f32; 3],
    pub pdf: f32,
}

#[derive(Clone, Debug)]
pub struct RtHdriGpu {
    pub image: crate::engine::Image,
    pub cdf: Vec<f32>,
    pub cdf_width: usize,
    pub cdf_height: usize,
    pub total_weight: f32,
    pub intensity: f32,
    pub rotation_radians: f32,
}

impl RtHdriGpu {
    pub fn from_image(image: &crate::engine::Image, intensity: f32, rotation_degrees: f32) -> Self {
        let mut weights = Vec::with_capacity(CDF_WIDTH * CDF_HEIGHT);
        for y in 0..CDF_HEIGHT {
            let v = (y as f32 + 0.5) / CDF_HEIGHT as f32;
            let sin_theta = (v * PI).sin().max(1.0e-6);
            for x in 0..CDF_WIDTH {
                let u = (x as f32 + 0.5) / CDF_WIDTH as f32;
                let radiance = nearest_radiance(image, u, v);
                let luma = radiance[0] * 0.2126 + radiance[1] * 0.7152 + radiance[2] * 0.0722;
                weights.push(luma.max(0.0) * sin_theta);
            }
        }

        let total: f32 = weights.iter().sum();
        if !total.is_finite() || total <= 0.0 {
            weights.fill(1.0);
        }
        let total: f32 = weights.iter().sum();

        let mut cdf = Vec::with_capacity(CDF_WIDTH * CDF_HEIGHT + CDF_HEIGHT);
        for y in 0..CDF_HEIGHT {
            let mut row = 0.0f32;
            for x in 0..CDF_WIDTH {
                row += weights[y * CDF_WIDTH + x];
                cdf.push(row / total);
            }
        }
        let row_base = CDF_WIDTH * CDF_HEIGHT;
        let mut row_total = 0.0f32;
        for y in 0..CDF_HEIGHT {
            row_total += weights
                .iter()
                .skip(y * CDF_WIDTH)
                .take(CDF_WIDTH)
                .sum::<f32>();
            cdf.push(row_total / total);
        }
        let last = row_base + CDF_HEIGHT - 1;
        cdf[last] = 1.0;
        cdf.resize(MAX_RT_CDF_SAMPLES, 0.0);

        Self {
            image: image.clone(),
            cdf,
            cdf_width: CDF_WIDTH,
            cdf_height: CDF_HEIGHT,
            total_weight: total,
            intensity: intensity.max(0.0),
            rotation_radians: rotation_degrees.to_radians(),
        }
    }

    pub fn from_hdri(
        map: &Arc<crate::engine::scene::HdriMap>,
        intensity: f32,
        rotation: f32,
    ) -> Self {
        let image = map
            .radiance_levels()
            .first()
            .cloned()
            .unwrap_or_else(|| crate::engine::Image::filled(2, 2, [1.0, 1.0, 1.0, 1.0]));
        Self::from_image(&image, intensity, rotation)
    }

    /// CPU mirror of the WGSL CDF lookup, useful for tests and debugging.
    pub fn sample(&self, u: f32, v: f32) -> EnvSample {
        let row_base = self.cdf_height * self.cdf_width;
        let row = upper_bound(&self.cdf[row_base..row_base + self.cdf_height], v)
            .min(self.cdf_height - 1);
        let row_start = row * self.cdf_width;
        let column_cdf = &self.cdf[row_start..row_start + self.cdf_width];
        let column = upper_bound(column_cdf, u).min(self.cdf_width - 1);
        let column_prior = if column == 0 {
            0.0
        } else {
            column_cdf[column - 1]
        };
        let span = (column_cdf[column] - column_prior).max(1.0e-6);
        let sub = ((u - column_prior) / span).clamp(0.0, 1.0);

        let u = (column as f32 + sub) / self.cdf_width as f32;
        let v = (row as f32 + 0.5) / self.cdf_height as f32;
        let direction = direction_from_uv(u, v, self.rotation_radians);
        let radiance = nearest_radiance(&self.image, u, v);
        let sin_theta = (v * PI).sin().max(1.0e-6);
        let luma = radiance[0] * 0.2126 + radiance[1] * 0.7152 + radiance[2] * 0.0722;
        let weight = luma.max(0.0) * sin_theta;
        let pdf = (weight * (self.cdf_width * self.cdf_height) as f32
            / (2.0 * PI * PI * self.total_weight.max(1.0e-6)))
        .max(1.0e-8);
        EnvSample {
            direction,
            radiance: [
                radiance[0] * self.intensity,
                radiance[1] * self.intensity,
                radiance[2] * self.intensity,
            ],
            pdf,
        }
    }
}

fn upper_bound(values: &[f32], value: f32) -> usize {
    let mut low = 0usize;
    let mut high = values.len();
    while low < high {
        let mid = (low + high) / 2;
        if values[mid] < value {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    low
}

fn nearest_radiance(image: &crate::engine::Image, u: f32, v: f32) -> [f32; 3] {
    let x = (u * image.w as f32) as usize;
    let y = (v * image.h as f32) as usize;
    let pixel = image.px[y.min(image.h - 1) * image.w + x.min(image.w - 1)];
    [pixel[0].max(0.0), pixel[1].max(0.0), pixel[2].max(0.0)]
}

fn direction_from_uv(u: f32, v: f32, rotation: f32) -> [f32; 3] {
    let longitude = (u - 0.5) * TAU - rotation;
    let theta = v.clamp(0.0, 1.0) * PI;
    let sin_theta = theta.sin();
    [
        longitude.cos() * sin_theta,
        theta.cos(),
        longitude.sin() * sin_theta,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cdf_is_monotonic_and_normalised() {
        let image = crate::engine::Image::filled(8, 4, [1.0, 1.0, 1.0, 1.0]);
        let hdri = RtHdriGpu::from_image(&image, 1.0, 0.0);
        let rows = hdri.cdf_height;
        let cols = hdri.cdf_width;
        for y in 0..rows {
            let row = &hdri.cdf[y * cols..(y + 1) * cols];
            for pair in row.windows(2) {
                assert!(pair[0] <= pair[1] + 1.0e-6);
            }
        }
        assert!((hdri.cdf[rows * cols + rows - 1] - 1.0).abs() < 1.0e-5);
    }

    #[test]
    fn sampled_directions_are_unit_length() {
        let image = crate::engine::Image::filled(8, 4, [0.5, 0.8, 1.0, 1.0]);
        let hdri = RtHdriGpu::from_image(&image, 1.0, 30.0);
        for index in 0..16u32 {
            let sample = hdri.sample((index as f32 + 0.5) / 16.0, 0.5);
            let length = sample.direction.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!((length - 1.0).abs() < 1.0e-4);
            assert!(sample.pdf.is_finite() && sample.pdf > 0.0);
        }
    }
}
