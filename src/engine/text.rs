//! Raster text generator.
//!
//! Text is rendered through fontdue into the same premultiplied linear-float
//! `Image` used by every other operator. The bundled Eurofurence face is the
//! guaranteed fallback; installed system faces are selected by a stable
//! `file:<path>#<collection>` string from `engine::fonts`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use fontdue::{Font, FontSettings};

use super::fonts::{self, FontSource};
use super::Image;
use crate::model::time::{expand_template, smpte};

const EUROFURENCE: &[u8] = include_bytes!("../../assets/Eurofurence-Medium.ttf");

thread_local! {
    /// Parsing a large font on every probe/render frame was expensive. Keep
    /// one cache per worker thread; `Font` does not need to be `Sync` for this.
    static FONT_CACHE: RefCell<HashMap<String, Rc<Font>>> = RefCell::new(HashMap::new());
}

fn bundled_font() -> Font {
    Font::from_bytes(EUROFURENCE, FontSettings::default())
        .expect("bundled Eurofurence font must be valid")
}

fn load_font(selector: &str) -> Rc<Font> {
    FONT_CACHE.with(|cache| {
        if let Some(font) = cache.borrow().get(selector) {
            return font.clone();
        }
        let settings = |index| FontSettings {
            collection_index: index,
            ..FontSettings::default()
        };
        let font = match fonts::source_for(selector) {
            FontSource::Bundled => bundled_font(),
            FontSource::File(path, index) => {
                match std::fs::read(&path) {
                    Ok(bytes) => Font::from_bytes(bytes, settings(index))
                        .unwrap_or_else(|_| bundled_font()),
                    Err(_) => bundled_font(),
                }
            }
        };
        let font = Rc::new(font);
        cache.borrow_mut().insert(selector.to_string(), font.clone());
        font
    })
}

/// Source-over onto a premultiplied destination. Both `dst` and the result
/// store colour channels already multiplied by their alpha, so there is no
/// extra `dst[3]` factor and no un-premultiplying division.
fn blend(dst: &mut [f32; 4], color: [f32; 4], coverage: f32) {
    let src_a = (color[3].clamp(0.0, 1.0) * coverage).clamp(0.0, 1.0);
    if src_a <= 0.0 {
        return;
    }
    for c in 0..3 {
        let src = color[c].clamp(0.0, 1.0) * src_a;
        dst[c] = src + dst[c] * (1.0 - src_a);
    }
    dst[3] = src_a + dst[3] * (1.0 - src_a);
}

/// Render one or more lines of text. `size` is in output pixels, `spacing` is
/// extra advance in pixels, `shear` is degrees, `scale` multiplies size and
/// spacing, and `position` is the normalised baseline origin.
///
/// `mode` is the Text node Content selector: 0 = custom template, 1 = SMPTE
/// timecode appended to `text`, 2 = frame number appended to `text`. Templates
/// accept `{tc}`, `{frame}` and `{frame:04}` tokens. Newlines split lines;
/// `align` is 0/1/2 for Left/Center/Right with `position` as the anchor.
#[allow(clippy::too_many_arguments)]
pub fn render(
    w: usize,
    h: usize,
    text: &str,
    mode: usize,
    font_selector: &str,
    size: f32,
    spacing: f32,
    shear: f32,
    scale: f32,
    color: [f32; 4],
    position: [f32; 2],
    frame: i32,
    fps: f32,
    frame_offset: i32,
    tc_start: i32,
    align: usize,
    bold: bool,
    underline: bool,
    line_spacing: f32,
) -> Image {
    let local = frame.saturating_add(frame_offset);
    let tc_frame = local.saturating_sub(tc_start);
    let content = match mode {
        1 => format!("{}{}", text, smpte(tc_frame, fps)),
        2 => format!("{}{}", text, local),
        _ => expand_template(text, local, tc_frame, fps),
    };

    let mut out = Image::new(w, h);
    if content.is_empty() || w == 0 || h == 0 {
        return out;
    }

    let font = load_font(font_selector);
    let scale = scale.clamp(0.05, 8.0);
    let px = (size * scale).max(1.0);
    let spacing_px = spacing * scale;
    let shear_factor = shear.clamp(-60.0, 60.0).to_radians().tan();
    let line_height = font
        .horizontal_line_metrics(px)
        .map(|m| m.new_line_size)
        .unwrap_or(px * 1.25)
        .max(px * 0.5)
        + line_spacing * scale;
    // A negative Line Spacing is useful for tight captions, but lines must not
    // overlap to the point of drawing on the same baseline.
    let line_height = line_height.max(px * 0.5);
    let start_x = position[0] * w as f32;
    let first_baseline = position[1] * h as f32;

    for (line_index, line) in content.lines().enumerate() {
        // Rasterise once, then measure and draw from the same glyph list so
        // Centre/Right use exactly the advances the drawing loop consumes.
        // Kerning is included here: without it pairs like "AV" and "To" read
        // as unevenly spaced even though every glyph is on the right baseline.
        let mut prev_glyph = None;
        let glyphs: Vec<_> = line
            .chars()
            .map(|ch| {
                let index = font.lookup_glyph_index(ch);
                let kern = prev_glyph
                    .and_then(|prev| font.horizontal_kern_indexed(prev, index, px))
                    .unwrap_or(0.0);
                prev_glyph = Some(index);
                let (metrics, bitmap) = font.rasterize(ch, px);
                (metrics, bitmap, kern)
            })
            .collect();

        let width = glyphs
            .iter()
            .map(|(m, _, kern)| m.advance_width + kern + spacing_px)
            .sum::<f32>()
            - spacing_px;
        let width = width.max(0.0);
        let line_start = match align {
            1 => start_x - width * 0.5,
            2 => start_x - width,
            _ => start_x,
        };
        let baseline_y = first_baseline + line_index as f32 * line_height;
        let mut cursor_x = line_start;
        let mut line_bottom = baseline_y;

        for (metrics, bitmap, kern) in &glyphs {
            cursor_x += kern;
            // fontdue's bitmap starts at its top-left, while `ymin` is the
            // glyph's bottom edge relative to the baseline (negative for
            // descenders). Placing the bitmap at `baseline + ymin` mirrored
            // every glyph around the baseline and moved each one by a
            // different amount, which is why lowercase faces and punctuation
            // looked misaligned. The top row is `baseline - (ymin + height)`.
            let origin_x = cursor_x + metrics.xmin as f32;
            let top_y = baseline_y - metrics.ymin as f32 - metrics.height as f32;
            line_bottom = line_bottom.max(top_y + metrics.height as f32);
            // Synthetic bold thickens the coverage mask symmetrically. Drawing
            // a second offset copy instead reads as a shadow and makes letters
            // look misaligned, especially on thin vertical strokes.
            let coverage_at = |gx: usize, gy: usize| -> f32 {
                if !bold {
                    return bitmap[gy * metrics.width + gx] as f32 / 255.0;
                }
                let (mut best, mw, mh) = (0.0_f32, metrics.width as i32, metrics.height as i32);
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (sx, sy) = (gx as i32 + dx, gy as i32 + dy);
                        if sx >= 0 && sy >= 0 && sx < mw && sy < mh {
                            best = best
                                .max(bitmap[sy as usize * metrics.width + sx as usize] as f32 / 255.0);
                        }
                    }
                }
                best
            };
            for gy in 0..metrics.height {
                for gx in 0..metrics.width {
                    let coverage = coverage_at(gx, gy);
                    if coverage <= 0.0 {
                        continue;
                    }
                    let local_y = top_y + gy as f32 - baseline_y;
                    let x = origin_x + gx as f32 + local_y * shear_factor;
                    let y = top_y + gy as f32;
                    if x < 0.0 || y < 0.0 {
                        continue;
                    }
                    let (xi, yi) = (x as usize, y as usize);
                    if xi >= w || yi >= h {
                        continue;
                    }
                    blend(&mut out.px[yi * w + xi], color, coverage);
                }
            }
            cursor_x += metrics.advance_width + spacing_px;
        }

        if underline && width > 0.0 {
            let top = line_bottom + (px * 0.05).max(1.0);
            let thickness = (px * 0.06).max(1.0).ceil() as usize;
            for row in 0..thickness {
                let y = top + row as f32;
                let dx = (y - baseline_y) * shear_factor;
                for col in 0..width.ceil() as usize {
                    let x = line_start + col as f32 + dx;
                    if x < 0.0 || y < 0.0 {
                        continue;
                    }
                    let (xi, yi) = (x as usize, y as usize);
                    if xi >= w || yi >= h {
                        continue;
                    }
                    blend(&mut out.px[yi * w + xi], color, 1.0);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::fonts::BUNDLED_SELECTOR;

    fn draw(text: &str, mode: usize, frame: i32) -> Image {
        render(
            160,
            48,
            text,
            mode,
            BUNDLED_SELECTOR,
            24.0,
            0.0,
            0.0,
            1.0,
            [1.0, 1.0, 1.0, 1.0],
            [0.05, 0.75],
            frame,
            24.0,
            0,
            0,
            0,
            false,
            false,
            0.0,
        )
    }

    #[test]
    fn text_renders_with_requested_colour() {
        let img = render(
            96,
            48,
            "AB",
            0,
            BUNDLED_SELECTOR,
            32.0,
            0.0,
            0.0,
            1.0,
            [1.0, 0.2, 0.0, 1.0],
            [0.05, 0.75],
            0,
            24.0,
            0,
            0,
            0,
            false,
            false,
            0.0,
        );
        let painted = img.px.iter().any(|p| p[3] > 0.2 && p[0] > p[2]);
        assert!(painted, "text should paint red glyph pixels");
    }

    #[test]
    fn shear_changes_glyph_positions() {
        let plain = render(
            96,
            48,
            "A",
            0,
            BUNDLED_SELECTOR,
            32.0,
            0.0,
            0.0,
            1.0,
            [1.0, 1.0, 1.0, 1.0],
            [0.1, 0.75],
            0,
            24.0,
            0,
            0,
            0,
            false,
            false,
            0.0,
        );
        let sheared = render(
            96,
            48,
            "A",
            0,
            BUNDLED_SELECTOR,
            32.0,
            0.0,
            30.0,
            1.0,
            [1.0, 1.0, 1.0, 1.0],
            [0.1, 0.75],
            0,
            24.0,
            0,
            0,
            0,
            false,
            false,
            0.0,
        );
        assert_ne!(plain.px, sheared.px);
    }

    #[test]
    fn unknown_font_falls_back_to_bundled_face() {
        let img = render(
            64, 32, "X", 0, "file:/no/such/font.ttf#0", 24.0, 0.0, 0.0, 1.0, [1.0; 4], [0.1, 0.8],
            0, 24.0, 0, 0, 0, false, false, 0.0,
        );
        assert!(img.px.iter().any(|p| p[3] > 0.1));
    }

    #[test]
    fn timecode_and_frame_modes_change_with_frame() {
        let template = draw("F{frame:04} {tc}", 0, 24);
        let next = draw("F{frame:04} {tc}", 0, 25);
        assert_ne!(template.px, next.px, "tokens must follow the current frame");

        let tc = draw("TC ", 1, 24);
        let frames = draw("F", 2, 24);
        assert!(tc.px.iter().any(|p| p[3] > 0.0));
        assert!(frames.px.iter().any(|p| p[3] > 0.0));
        assert_ne!(tc.px, frames.px);
    }

    fn bounds(img: &Image) -> (usize, usize, usize, usize) {
        let (mut x0, mut x1) = (usize::MAX, 0);
        let (mut y0, mut y1) = (usize::MAX, 0);
        for y in 0..img.h {
            for x in 0..img.w {
                if img.pixel_at(x, y)[3] > 0.1 {
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                }
            }
        }
        (x0, x1, y0, y1)
    }

    /// Rows containing glyph ink for a given string.
    fn ink_rows(text: &str, baseline: f32) -> Vec<usize> {
        let img = render(
            120,
            80,
            text,
            0,
            BUNDLED_SELECTOR,
            32.0,
            0.0,
            0.0,
            1.0,
            [1.0; 4],
            [0.05, baseline / 80.0],
            0,
            24.0,
            0,
            0,
            0,
            false,
            false,
            0.0,
        );
        (0..img.h)
            .filter(|y| (0..img.w).any(|x| img.pixel_at(x, *y)[3] > 0.1))
            .collect()
    }

    #[test]
    fn ascenders_sit_above_the_baseline_and_descenders_below() {
        let baseline = 50.0_f32;
        let ascender = ink_rows("H", baseline);
        let descender = ink_rows("gjpqy", baseline);
        assert!(!ascender.is_empty() && !descender.is_empty());
        assert!(
            *ascender.iter().max().unwrap() < baseline as usize,
            "a capitals should end above the baseline: {:?}",
            ascender
        );
        assert!(
            *descender.iter().max().unwrap() > baseline as usize,
            "descenders should cross the baseline: {:?}",
            descender
        );
    }

    #[test]
    fn lowercase_glyphs_share_one_baseline() {
        // Every x-height glyph must bottom out on the same row; the old
        // `baseline + ymin` mapping scattered them by several pixels.
        let baseline = 50.0_f32;
        let bottoms: Vec<usize> = "acemnorsuvwxz"
            .chars()
            .map(|ch| {
                ink_rows(&ch.to_string(), baseline)
                    .into_iter()
                    .max()
                    .expect("glyph should paint ink")
            })
            .collect();
        let min = *bottoms.iter().min().unwrap();
        let max = *bottoms.iter().max().unwrap();
        assert!(max - min <= 2, "baseline drift across lowercase glyphs: {:?}", bottoms);
    }

    #[test]
    fn multiline_text_uses_separate_baselines() {
        let args = |text: &str| {
            render(
                160, 96, text, 0, BUNDLED_SELECTOR, 24.0, 0.0, 0.0, 1.0, [1.0; 4], [0.05, 0.3],
                0, 24.0, 0, 0, 0, false, false, 0.0,
            )
        };
        let one = bounds(&args("A"));
        let two = bounds(&args("A\nA"));
        assert!(one.2 != usize::MAX && two.2 != usize::MAX);
        assert!(
            two.3 >= one.3 + 20,
            "second line should sit on a lower baseline: {:?} vs {:?}",
            two,
            one
        );
    }

    #[test]
    fn alignment_anchors_to_the_position_point() {
        let draw_aligned = |align| {
            render(
                200, 48, "A", 0, BUNDLED_SELECTOR, 24.0, 0.0, 0.0, 1.0, [1.0; 4], [0.5, 0.75],
                0, 24.0, 0, 0, align, false, false, 0.0,
            )
        };
        let left = bounds(&draw_aligned(0));
        let center = bounds(&draw_aligned(1));
        let right = bounds(&draw_aligned(2));
        assert!(left.0 > center.0 && center.0 > right.0, "{:?} {:?} {:?}", left, center, right);
        assert!(left.1 > center.1 && center.1 > right.1);
    }

    #[test]
    fn bold_and_underline_change_the_rasterised_text() {
        let draw_styled = |bold, underline| {
            render(
                140, 64, "A", 0, BUNDLED_SELECTOR, 24.0, 0.0, 0.0, 1.0, [1.0; 4], [0.05, 0.45],
                0, 24.0, 0, 0, 0, bold, underline, 0.0,
            )
        };
        let plain = draw_styled(false, false);
        let bold = draw_styled(true, false);
        let underline = draw_styled(false, true);
        let ink = |img: &Image| img.px.iter().map(|p| p[3]).sum::<f32>();
        assert!(ink(&bold) > ink(&plain) + 1.0, "bold should add ink");
        assert!(ink(&underline) > ink(&plain) + 1.0, "underline should add ink");
        assert!(bounds(&underline).3 > bounds(&plain).3);
    }

    #[test]
    fn blend_keeps_premultiplied_destination() {
        // Opaque blue background, 50 % white text: source-over gives
        // (0.5, 0.5, 1.0) with alpha 1.0. A double-multiplied destination
        // would incorrectly darken the blue channel.
        let mut dst = [0.0_f32, 0.0, 1.0, 1.0];
        blend(&mut dst, [1.0, 1.0, 1.0, 1.0], 0.5);
        assert!((dst[0] - 0.5).abs() < 1e-6);
        assert!((dst[1] - 0.5).abs() < 1e-6);
        assert!((dst[2] - 1.0).abs() < 1e-6);
        assert!((dst[3] - 1.0).abs() < 1e-6);
    }
}
