//! Radiance `.hdr` (RGBE) decoder for environment maps.
//!
//! HDRIs are published in two formats: float OpenEXR and Radiance RGBE, and
//! most free libraries (Poly Haven, HDRI Haven) offer the `.hdr` file first.
//! The EXR reader cannot open those, so an HDRI light pointed at one used to
//! fail with an EXR parse error. This module decodes the format directly:
//! a text header followed by either flat or run-length encoded scanlines of
//! four bytes per pixel (shared mantissa exponent, three 8-bit mantissas).
//!
//! Only what an equirectangular environment needs is implemented: the standard
//! `32-bit_rle_rgbe` format, new-style RLE and the uncompressed fallback.
//! Old-style RLE (used by files written before 1991) is rejected rather than
//! guessed at.

use crate::engine::Image;

/// Decode a Radiance `.hdr` file into scene-linear RGB radiance.
///
/// Alpha is set to `1.0`: an environment map has no transparency, and the HDRI
/// sampler ignores alpha anyway.
pub fn load(path: &str) -> Result<Image, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    decode(&bytes).map_err(|e| format!("{path}: {e}"))
}

/// Decode an in-memory Radiance file.
pub fn decode(bytes: &[u8]) -> Result<Image, String> {
    let mut cursor = 0usize;
    let mut exposure = 1.0f32;
    let mut format_seen = false;

    // Header: newline separated `KEY=VALUE` lines, terminated by an empty line.
    loop {
        let line = read_line(bytes, &mut cursor).ok_or("header ends before the resolution line")?;
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if line.starts_with('#') {
            // A `#?RADIANCE` magic or a comment.
            continue;
        }
        if let Some(rest) = line.strip_prefix("FORMAT=") {
            if rest.trim() != "32-bit_rle_rgbe" {
                return Err(format!("unsupported Radiance format `{}`", rest.trim()));
            }
            format_seen = true;
        } else if let Some(rest) = line.strip_prefix("EXPOSURE=") {
            exposure = rest.trim().parse::<f32>().unwrap_or(1.0).max(1.0e-6);
        }
    }
    if !format_seen {
        return Err("missing FORMAT=32-bit_rle_rgbe header".into());
    }

    // Resolution line. The common case is `-Y height +X width`; `+Y` means the
    // scanlines are stored bottom-up and are flipped on read.
    let resolution =
        read_line(bytes, &mut cursor).ok_or("missing resolution line")?;
    let (width, height, flip) = parse_resolution(resolution.trim())?;
    if width == 0 || height == 0 {
        return Err(format!("degenerate resolution {width}x{height}"));
    }

    let mut image = Image::new(width, height);
    let mut scanline = vec![0u8; width * 4];
    for row in 0..height {
        // New-style RLE announces itself with `2 2 hi lo` where `hi lo` is the
        // scanline width. Anything else is a flat scanline, which is also how
        // narrow images (< 8 px) are always stored.
        let declared = if bytes.len() >= cursor + 4
            && bytes[cursor] == 2
            && bytes[cursor + 1] == 2
        {
            ((bytes[cursor + 2] as usize) << 8) | bytes[cursor + 3] as usize
        } else {
            0
        };
        if width >= 8 && width <= 0x7fff && declared == width {
            cursor += 4;
            for channel in 0..4 {
                let mut x = 0usize;
                while x < width {
                    let count = *bytes.get(cursor).ok_or("truncated RLE scanline")? as usize;
                    cursor += 1;
                    if count > 128 {
                        // A run: one value repeated `count - 128` times.
                        let value = *bytes.get(cursor).ok_or("truncated RLE run")?;
                        cursor += 1;
                        let run = count - 128;
                        if x + run > width {
                            return Err("RLE run overflows the scanline".into());
                        }
                        for i in 0..run {
                            scanline[(x + i) * 4 + channel] = value;
                        }
                        x += run;
                    } else {
                        // A literal span of `count` distinct values.
                        if count == 0 {
                            return Err("zero-length RLE literal".into());
                        }
                        let end = cursor + count;
                        if end > bytes.len() {
                            return Err("truncated RLE literal".into());
                        }
                        if x + count > width {
                            return Err("RLE literal overflows the scanline".into());
                        }
                        for i in 0..count {
                            scanline[(x + i) * 4 + channel] = bytes[cursor + i];
                        }
                        cursor = end;
                        x += count;
                    }
                }
            }
        } else {
            let end = cursor + width * 4;
            if end > bytes.len() {
                return Err("truncated scanline data".into());
            }
            scanline.copy_from_slice(&bytes[cursor..end]);
            cursor = end;
        }

        let target = if flip { height - 1 - row } else { row };
        for x in 0..width {
            let [r, g, b, e] = [
                scanline[x * 4],
                scanline[x * 4 + 1],
                scanline[x * 4 + 2],
                scanline[x * 4 + 3],
            ];
            let rgb = rgbe_to_linear([r, g, b, e]);
            image.px[target * width + x] =
                [rgb[0] / exposure, rgb[1] / exposure, rgb[2] / exposure, 1.0];
        }
    }
    Ok(image)
}

/// RGBE to scene-linear float.
///
/// The three mantissas share one exponent biased by 128 and scaled by another
/// 8 bits, so the value is `mantissa * 2^(e - 136)`. A zero exponent means
/// "black" rather than a denormal, so it short-circuits. The half-texel bias
/// matches Radiance's own `colr_color` and avoids a dark seam at low values.
pub fn rgbe_to_linear(rgbe: [u8; 4]) -> [f32; 3] {
    let [r, g, b, e] = rgbe;
    if e == 0 {
        return [0.0; 3];
    }
    let f = 2.0f32.powi(e as i32 - 136);
    [
        (r as f32 + 0.5) * f,
        (g as f32 + 0.5) * f,
        (b as f32 + 0.5) * f,
    ]
}

fn read_line<'a>(bytes: &'a [u8], cursor: &mut usize) -> Option<&'a str> {
    let start = *cursor;
    let mut end = start;
    while end < bytes.len() && bytes[end] != b'\n' {
        end += 1;
    }
    if end >= bytes.len() && start >= bytes.len() {
        return None;
    }
    *cursor = (end + 1).min(bytes.len());
    std::str::from_utf8(&bytes[start..end]).ok()
}

/// Parse `-Y <h> +X <w>` (or `+Y`/`-X` variants) into `(w, h, flip)`.
fn parse_resolution(line: &str) -> Result<(usize, usize, bool), String> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() != 4 {
        return Err(format!("cannot parse resolution line `{line}`"));
    }
    let axis = |token: &str, expected: char| -> Result<bool, String> {
        let mut chars = token.chars();
        let sign = chars.next().ok_or("empty axis token")?;
        let name = chars.next().ok_or("axis token has no name")?;
        if name != expected || (sign != '+' && sign != '-') {
            return Err(format!("unexpected axis token `{token}`"));
        }
        // `-Y` stores rows top-down; `+Y` stores them bottom-up.
        Ok(sign == '+')
    };
    let flip = axis(parts[0], 'Y')?;
    let height: usize = parts[1]
        .parse()
        .map_err(|_| format!("bad height `{}`", parts[1]))?;
    let _ = axis(parts[2], 'X')?;
    let width: usize = parts[3]
        .parse()
        .map_err(|_| format!("bad width `{}`", parts[3]))?;
    Ok((width, height, flip))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a flat (uncompressed) Radiance file with a single 2×2 image.
    fn flat_file(pixels: [[u8; 4]; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"#?RADIANCE\n");
        out.extend_from_slice(b"FORMAT=32-bit_rle_rgbe\n");
        out.extend_from_slice(b"\n");
        out.extend_from_slice(b"-Y 2 +X 2\n");
        for px in pixels {
            out.extend_from_slice(&px);
        }
        out
    }

    #[test]
    fn flat_rgbe_scanlines_decode_to_linear_radiance() {
        // Exponent 128 is 1.0; mantissa 128 is 0.5 before the half-texel bias.
        let file = flat_file([[128, 64, 32, 128], [0, 0, 0, 0], [255, 255, 255, 129], [1, 2, 3, 100]]);
        let image = decode(&file).unwrap();
        assert_eq!((image.w, image.h), (2, 2));
        let top_left = image.px[0];
        assert!((top_left[0] - 0.501_960_8).abs() < 1.0e-5, "{top_left:?}");
        assert!(top_left[3] == 1.0);
        assert_eq!(image.px[1], [0.0, 0.0, 0.0, 1.0], "a zero exponent is black");
        assert!(image.px[2][0] > 1.0, "a larger exponent brightens the texel");
    }

    #[test]
    fn new_style_rle_scanlines_expand_to_the_declared_width() {
        let width = 8usize;
        let mut out = Vec::new();
        out.extend_from_slice(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n");
        out.extend_from_slice(format!("-Y 1 +X {width}\n").as_bytes());
        // Four channels, each a single run of `width` identical values.
        out.extend_from_slice(&[2, 2, 0, width as u8]);
        for value in [200u8, 100, 50, 128] {
            out.push(128 + width as u8);
            out.push(value);
        }
        let image = decode(&out).unwrap();
        assert_eq!((image.w, image.h), (width, 1));
        for x in 0..width {
            assert_eq!(image.px[x], image.px[0], "every texel in the run matches");
        }
        assert!(image.px[0][0] > image.px[0][1], "channel order is RGBE");
    }

    #[test]
    fn a_missing_format_header_is_rejected() {
        let file = b"#?RADIANCE\n\n-Y 1 +X 1\n\x80\x80\x80\x80".to_vec();
        let error = decode(&file).unwrap_err();
        assert!(error.contains("FORMAT"), "{error}");
    }
}
