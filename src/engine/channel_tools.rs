use super::Image;

/// Luminance of linear RGB under the selected weighting scheme.
fn luma(rgb: [f32; 3], luma_math: usize) -> f32 {
    let (r, g, b) = (rgb[0], rgb[1], rgb[2]);
    match luma_math {
        1 => 0.2627 * r + 0.6780 * g + 0.0593 * b,
        2 => 0.2728 * r + 0.7164 * g + 0.0108 * b,
        3 => 0.2738 * r + 0.7165 * g + 0.0097 * b,
        4 => 0.299 * r + 0.587 * g + 0.114 * b,
        5 => (r + g + b) / 3.0,
        6 => r.max(g).max(b),
        _ => 0.2126 * r + 0.7152 * g + 0.0722 * b,
    }
}

/// Generate a centred two-colour checkerboard.
pub fn checker(w: usize, h: usize, a: [f32; 4], b: [f32; 4], size: f32) -> Image {
    let cell = if size > 1.0 { size } else { 1.0 };
    let cx_origin = w as f32 * 0.5;
    let cy_origin = h as f32 * 0.5;
    let mut result = Image::new(w, h);

    for y in 0..h {
        for x in 0..w {
            let cell_x = ((x as f32 - cx_origin) / cell).floor();
            let cell_y = ((y as f32 - cy_origin) / cell).floor();
            result.px[y * w + x] = if (cell_x + cell_y) as i64 % 2 == 0 { a } else { b };
        }
    }

    result
}

/// Remove primary and secondary colour tints, or extract a removal matte.
#[allow(clippy::too_many_arguments)]
pub fn color_suppress(
    img: &Image,
    red: f32,
    green: f32,
    blue: f32,
    cyan: f32,
    magenta: f32,
    yellow: f32,
    output_mode: usize,
    preserve_luma: bool,
    luma_math: usize,
    unpremult: bool,
    mix_amt: f32,
) -> Image {
    let red = red.clamp(0.0, 1.0);
    let green = green.clamp(0.0, 1.0);
    let blue = blue.clamp(0.0, 1.0);
    let cyan = cyan.clamp(0.0, 1.0);
    let magenta = magenta.clamp(0.0, 1.0);
    let yellow = yellow.clamp(0.0, 1.0);
    let mix_amt = mix_amt.clamp(0.0, 1.0);

    let mut result = Image::new(img.w, img.h);
    result.channels = img.channels.clone();

    for index in 0..img.w * img.h {
        let source = img.px.get(index).copied().unwrap_or([0.0; 4]);
        let alpha = source[3];

        let mut rgb = if unpremult && alpha > 1e-4 {
            [source[0] / alpha, source[1] / alpha, source[2] / alpha]
        } else {
            [source[0], source[1], source[2]]
        };
        let original_luma = luma(rgb, luma_math);
        let mut removed: f32 = 0.0;

        // Secondaries are removed when their complementary channel is darkest.
        if rgb[2] < rgb[1] && rgb[2] < rgb[0] {
            let reduction = ((rgb[1] - rgb[2]) * yellow).min((rgb[0] - rgb[2]) * yellow);
            rgb[1] -= reduction;
            rgb[0] -= reduction;
            removed += reduction.abs();
        }
        if rgb[1] < rgb[2] && rgb[1] < rgb[0] {
            let reduction = ((rgb[2] - rgb[1]) * magenta).min((rgb[0] - rgb[1]) * magenta);
            rgb[2] -= reduction;
            rgb[0] -= reduction;
            removed += reduction.abs();
        }
        if rgb[0] < rgb[1] && rgb[0] < rgb[2] {
            let reduction = ((rgb[1] - rgb[0]) * cyan).min((rgb[2] - rgb[0]) * cyan);
            rgb[1] -= reduction;
            rgb[2] -= reduction;
            removed += reduction.abs();
        }

        // Primaries are removed when they are the brightest channel.
        if rgb[0] > rgb[1] && rgb[0] > rgb[2] {
            let reduction = (rgb[0] - rgb[1].max(rgb[2])) * red;
            rgb[0] -= reduction;
            removed += reduction.abs();
        }
        if rgb[1] > rgb[2] && rgb[1] > rgb[0] {
            let reduction = (rgb[1] - rgb[2].max(rgb[0])) * green;
            rgb[1] -= reduction;
            removed += reduction.abs();
        }
        if rgb[2] > rgb[1] && rgb[2] > rgb[0] {
            let reduction = (rgb[2] - rgb[1].max(rgb[0])) * blue;
            rgb[2] -= reduction;
            removed += reduction.abs();
        }

        if preserve_luma {
            let shift = original_luma - luma(rgb, luma_math);
            rgb[0] += shift;
            rgb[1] += shift;
            rgb[2] += shift;
        }

        let mut output = match output_mode {
            1 => [source[0], source[1], source[2], removed],
            2 => [rgb[0], rgb[1], rgb[2], removed],
            _ => [rgb[0], rgb[1], rgb[2], alpha],
        };
        if unpremult {
            output[0] *= alpha;
            output[1] *= alpha;
            output[2] *= alpha;
        }

        for channel in 0..4 {
            result.px[index][channel] = source[channel] * (1.0 - mix_amt) + output[channel] * mix_amt;
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(px: Vec<[f32; 4]>) -> Image {
        Image {
            w: px.len(),
            h: 1,
            px,
            channels: std::collections::BTreeMap::new(),
            alpha_state: crate::engine::AlphaState::Premultiplied,
            windows: None,
            deep: None,
        }
    }

    fn close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-5,
            "expected {}, got {}",
            expected,
            actual
        );
    }

    #[test]
    fn checker_parity() {
        let a = [1.0, 0.0, 0.0, 1.0];
        let b = [0.0, 0.0, 1.0, 1.0];
        let out = checker(4, 4, a, b, 1.0);
        for y in 0..4 {
            for x in 0..4 {
                // With integer w/2 == 2, cell_x = x - 2 and cell_y = y - 2,
                // so the parity is the same as (x + y) % 2.
                let expected = if (x + y) % 2 == 0 { a } else { b };
                assert_eq!(out.px[y * 4 + x], expected);
            }
        }
        assert_eq!(out.px[2 * 4 + 2], a);
        assert_eq!(out.px[2 * 4 + 3], b);
        assert_eq!(out.px.len(), 16);
    }

    #[test]
    fn checker_cell_size_around_centre_and_minimum_size() {
        let a = [1.0, 1.0, 1.0, 1.0];
        let b = [0.0, 0.0, 0.0, 0.0];
        let out = checker(5, 5, a, b, 2.0);
        // The origin is the real image centre, 2.5, so cell indices are
        // [-2, -1, -1, 0, 0] along each axis.
        assert_eq!(out.px[2 * 5 + 2], a);
        assert_eq!(out.px[2 * 5 + 1], a);
        assert_eq!(out.px[4 * 5 + 4], a);
        assert_eq!(out.px[0 * 5 + 1], b);
        let minimum = checker(3, 3, a, b, 0.0);
        let unit = checker(3, 3, a, b, 1.0);
        assert_eq!(minimum.px, unit.px);
    }

    #[test]
    fn checker_does_not_clamp_colours() {
        let a = [2.0, -1.0, 0.5, 3.0];
        let b = [0.0, 0.0, 0.0, 0.0];
        let out = checker(2, 2, a, b, 1.0);
        assert_eq!(out.px[0], a);
        assert_eq!(out.px[3], a);
    }

    #[test]
    fn color_suppress_fully_removes_saturated_red() {
        let source = image(vec![[1.0, 0.0, 0.0, 1.0]]);
        let out = color_suppress(&source, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0, false, 0, false, 1.0);
        close(out.px[0][0], 0.0);
        close(out.px[0][1], 0.0);
        close(out.px[0][2], 0.0);
        close(out.px[0][3], 1.0);
    }

    #[test]
    fn color_suppress_alpha_represents_removed_colour() {
        let source = image(vec![[1.0, 0.0, 0.0, 1.0]]);
        let out = color_suppress(&source, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 1, false, 0, false, 1.0);
        close(out.px[0][0], 1.0);
        close(out.px[0][1], 0.0);
        close(out.px[0][2], 0.0);
        close(out.px[0][3], 0.5);
    }

    #[test]
    fn color_suppress_mix_zero_returns_input() {
        let source = image(vec![
            [1.0, 0.2, 0.3, 1.0],
            [0.1, 0.9, 0.2, 0.8],
            [0.4, 0.5, 1.0, 0.6],
            [0.25, 0.75, 0.5, 0.0],
        ]);
        let out = color_suppress(
            &source, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2, true, 6, true, 0.0,
        );
        for index in 0..source.px.len() {
            for channel in 0..4 {
                close(out.px[index][channel], source.px[index][channel]);
            }
        }
    }

    #[test]
    fn color_suppress_secondary_yellow_removal() {
        let source = image(vec![[0.8, 0.6, 0.2, 1.0]]);
        let out = color_suppress(
            &source, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0, false, 0, false, 1.0,
        );
        close(out.px[0][0], 0.4);
        close(out.px[0][1], 0.2);
        close(out.px[0][2], 0.2);

        let matte = color_suppress(
            &source, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2, false, 0, false, 1.0,
        );
        close(matte.px[0][3], 0.4);
    }

    #[test]
    fn luma_math_options_and_fallback() {
        let white = [1.0, 1.0, 1.0];
        for math in 0..8 {
            close(luma(white, math), 1.0);
        }
        close(luma([1.0, 0.0, 0.0], 0), 0.2126);
        close(luma([1.0, 0.0, 0.0], 4), 0.299);
        close(luma([0.0, 1.0, 0.0], 6), 1.0);
        close(luma([1.0, 0.0, 0.0], 99), 0.2126);
    }
}
