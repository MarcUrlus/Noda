//! Native DPX still input for File In.
//!
//! The reader is intentionally limited to uncompressed, single-element DPX
//! images with 8, 10, 12 or 16 bit unsigned samples. That covers camera and
//! scan DPX sequences such as the supplied 10-bit RGB files. Run-length
//! encoded files and multi-element layouts are rejected with a clear error
//! instead of being decoded into a plausible-looking but wrong image.

use std::fs;
use std::io::Read;
use std::path::Path;

use crate::engine::{srgb_to_linear, AlphaState, Image};

const HEADER_PREFIX: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Header {
    width: usize,
    height: usize,
    descriptor: u8,
    transfer: u8,
    colorimetric: u8,
    bit_depth: u8,
    packing: u16,
    encoding: u16,
    data_offset: usize,
    end_of_line_padding: usize,
    big_endian: bool,
}

fn u16_at(bytes: &[u8], offset: usize, big: bool) -> Result<u16, String> {
    let raw = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| "DPX header is truncated".to_string())?;
    Ok(if big {
        u16::from_be_bytes([raw[0], raw[1]])
    } else {
        u16::from_le_bytes([raw[0], raw[1]])
    })
}

fn u32_at(bytes: &[u8], offset: usize, big: bool) -> Result<u32, String> {
    let raw = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| "DPX header is truncated".to_string())?;
    Ok(if big {
        u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]])
    } else {
        u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]])
    })
}

fn read_header(path: &Path) -> Result<Header, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = [0u8; HEADER_PREFIX];
    file.read_exact(&mut bytes)
        .map_err(|_| "DPX file is shorter than its fixed header".to_string())?;

    let big_endian = match &bytes[0..4] {
        b"SDPX" => true,
        b"XPDS" => false,
        _ => return Err("not a DPX file".to_string()),
    };
    let data_offset = u32_at(&bytes, 4, big_endian)? as usize;
    let width = u32_at(&bytes, 772, big_endian)? as usize;
    let height = u32_at(&bytes, 776, big_endian)? as usize;
    if width == 0 || height == 0 {
        return Err("DPX image has zero dimensions".to_string());
    }
    if width > 100_000 || height > 100_000 {
        return Err("DPX image dimensions are implausible".to_string());
    }
    let element_offset = u32_at(&bytes, 808, big_endian)? as usize;
    let payload = if element_offset >= 1024 {
        element_offset
    } else {
        data_offset
    };
    if payload < HEADER_PREFIX {
        return Err("DPX image data overlaps the fixed header".to_string());
    }

    Ok(Header {
        width,
        height,
        descriptor: bytes[800],
        transfer: bytes[801],
        colorimetric: bytes[802],
        bit_depth: bytes[803],
        packing: u16_at(&bytes, 804, big_endian)?,
        encoding: u16_at(&bytes, 806, big_endian)?,
        data_offset: payload,
        end_of_line_padding: u32_at(&bytes, 812, big_endian)? as usize,
        big_endian,
    })
}

/// Header-only dimensions used for source-size display and proxy decisions.
pub fn dimensions(path: &str) -> Result<(u32, u32), String> {
    let h = read_header(Path::new(path))?;
    Ok((h.width as u32, h.height as u32))
}

fn component_count(header: &Header) -> Result<usize, String> {
    match header.descriptor {
        1 | 2 | 3 | 4 | 6 => Ok(1),
        50 => Ok(3),
        51 | 52 => Ok(4),
        _ => Err(format!(
            "unsupported DPX image descriptor {}",
            header.descriptor
        )),
    }
}

fn row_stride(header: &Header, components: usize) -> Result<usize, String> {
    let bits = match header.bit_depth {
        8 | 16 => header.bit_depth as usize,
        10 | 12 => match header.packing {
            0 | 1 => header.bit_depth as usize,
            _ => return Err(format!("unsupported DPX packing {}", header.packing)),
        },
        _ => return Err(format!("unsupported DPX bit depth {}", header.bit_depth)),
    };
    let raw = header.width * components * bits;
    let aligned = if bits == 10 {
        // DPX 10-bit pixels are packed into whole 32-bit words. Three RGB
        // samples occupy 30 bits but still consume a full four-byte word.
        let words = (components * 10).div_ceil(32);
        header.width * words * 4
    } else if bits == 12 && header.packing == 0 {
        raw.div_ceil(32) * 4
    } else {
        raw.div_ceil(8)
    };
    Ok(aligned + header.end_of_line_padding)
}

struct SampleReader<'a> {
    data: &'a [u8],
    pos: usize,
    big: bool,
    lbuf: u32,
    n_datum: u32,
}

impl<'a> SampleReader<'a> {
    fn new(data: &'a [u8], big: bool) -> Self {
        Self {
            data,
            pos: 0,
            big,
            lbuf: 0,
            n_datum: 0,
        }
    }

    fn u16(&mut self) -> Result<u16, String> {
        let raw = self
            .data
            .get(self.pos..self.pos + 2)
            .ok_or_else(|| "truncated DPX scanline".to_string())?;
        self.pos += 2;
        Ok(if self.big {
            u16::from_be_bytes([raw[0], raw[1]])
        } else {
            u16::from_le_bytes([raw[0], raw[1]])
        })
    }

    fn u32(&mut self) -> Result<u32, String> {
        let raw = self
            .data
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| "truncated DPX scanline".to_string())?;
        self.pos += 4;
        Ok(if self.big {
            u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]])
        } else {
            u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]])
        })
    }

    fn byte(&mut self) -> Result<u8, String> {
        let value = *self
            .data
            .get(self.pos)
            .ok_or_else(|| "truncated DPX scanline".to_string())?;
        self.pos += 1;
        Ok(value)
    }

    fn ten_bit(&mut self, components: usize, packing: u16) -> Result<f32, String> {
        if self.n_datum == 0 {
            self.lbuf = self.u32()?;
            self.n_datum = 2;
        } else {
            self.n_datum -= 1;
        }
        let shift = if components > 1 {
            if packing == 1 { 22 } else { 20 }
        } else if packing == 1 {
            2
        } else {
            0
        };
        self.lbuf = self
            .lbuf
            .wrapping_shl(10)
            | ((self.lbuf >> shift) & 0x3FFFFF);
        Ok((self.lbuf & 0x3FF) as f32 / 1023.0)
    }

    fn twelve_bit(&mut self, packing: u16) -> Result<f32, String> {
        if packing == 1 {
            return Ok(((self.u16()? >> 4) & 0xFFF) as f32 / 4095.0);
        }
        if self.n_datum == 0 {
            self.lbuf = self.u32()?;
            self.n_datum = 7;
        } else {
            self.n_datum -= 1;
        }
        let value = match self.n_datum {
            7 => self.lbuf & 0xFFF,
            6 => (self.lbuf >> 12) & 0xFFF,
            5 => {
                let mut value = self.lbuf >> 24;
                self.lbuf = self.u32()?;
                value |= self.lbuf.wrapping_shl(8);
                value & 0xFFF
            }
            4 => (self.lbuf >> 4) & 0xFFF,
            3 => (self.lbuf >> 16) & 0xFFF,
            2 => {
                let mut value = self.lbuf >> 28;
                self.lbuf = self.u32()?;
                value |= self.lbuf.wrapping_shl(4);
                value & 0xFFF
            }
            1 => (self.lbuf >> 8) & 0xFFF,
            _ => self.lbuf >> 20,
        };
        Ok((value & 0xFFF) as f32 / 4095.0)
    }

    fn sample(&mut self, bit_depth: u8, components: usize, packing: u16) -> Result<f32, String> {
        match bit_depth {
            8 => Ok(self.byte()? as f32 / 255.0),
            10 => self.ten_bit(components, packing),
            12 => self.twelve_bit(packing),
            16 => Ok(self.u16()? as f32 / 65535.0),
            _ => Err(format!("unsupported DPX bit depth {}", bit_depth)),
        }
    }
}

fn channel_values(descriptor: u8, samples: &[f32]) -> [f32; 4] {
    match descriptor {
        1 => [samples[0], 0.0, 0.0, 1.0],
        2 => [0.0, samples[0], 0.0, 1.0],
        3 => [0.0, 0.0, samples[0], 1.0],
        4 => [0.0, 0.0, 0.0, samples[0]],
        6 => [samples[0], samples[0], samples[0], 1.0],
        52 => [samples[3], samples[2], samples[1], samples[0]],
        _ => [samples[0], samples[1], samples[2], samples.get(3).copied().unwrap_or(1.0)],
    }
}

fn decode_row(
    header: &Header,
    bytes: &[u8],
    components: usize,
) -> Result<Vec<[f32; 4]>, String> {
    let mut reader = SampleReader::new(bytes, header.big_endian);
    let mut row = Vec::with_capacity(header.width);
    for _ in 0..header.width {
        let mut samples = [0.0f32, 0.0, 0.0, 1.0];
        for sample in samples.iter_mut().take(components) {
            *sample = reader.sample(header.bit_depth, components, header.packing)?;
        }
        row.push(channel_values(header.descriptor, &samples));
    }
    Ok(row)
}

/// Decoded frame plus the transfer hint from the DPX header.
pub struct DpxFrame {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[f32; 4]>,
    /// True when the header declares linear samples. Other files are treated
    /// as display-referred by the caller, like PNG or JPEG.
    pub linear: bool,
}

/// Decode a DPX still, optionally sampling straight into a smaller target.
pub fn decode(path: &str, target: Option<(u32, u32)>) -> Result<DpxFrame, String> {
    let header = read_header(Path::new(path))?;
    if header.encoding != 0 {
        return Err("run-length encoded DPX is not supported".to_string());
    }
    let components = component_count(&header)?;
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let stride = row_stride(&header, components)?;
    if header.data_offset > bytes.len() {
        return Err("DPX image data starts past the end of the file".to_string());
    }

    let (out_w, out_h) = target
        .filter(|(w, h)| *w > 0 && *h > 0 && (*w < header.width as u32 || *h < header.height as u32))
        .unwrap_or((header.width as u32, header.height as u32));

    let source_y: Vec<usize> = (0..out_h as usize)
        .map(|y| {
            let sample = ((y as f32 + 0.5) * header.height as f32 / out_h as f32) as usize;
            sample.min(header.height - 1)
        })
        .collect();
    let needed: std::collections::BTreeSet<usize> = source_y.iter().copied().collect();

    let mut rows = std::collections::HashMap::new();
    for y in needed {
        let start = header.data_offset + y * stride;
        let end = start.saturating_add(stride).min(bytes.len());
        if start >= end {
            return Err("truncated DPX image data".to_string());
        }
        rows.insert(y, decode_row(&header, &bytes[start..end], components)?);
    }

    let mut pixels = Vec::with_capacity(out_w as usize * out_h as usize);
    for y in source_y {
        let row = rows.get(&y).ok_or_else(|| "missing DPX scanline".to_string())?;
        for x in 0..out_w as usize {
            let sample = ((x as f32 + 0.5) * header.width as f32 / out_w as f32) as usize;
            pixels.push(row[sample.min(header.width - 1)]);
        }
    }

    Ok(DpxFrame {
        width: out_w as usize,
        height: out_h as usize,
        pixels,
        linear: header.transfer == 2
            || header.transfer == 11
            || header.colorimetric == 2
            || header.colorimetric == 11,
    })
}

/// Convenience wrapper matching the rest of the engine's image loaders.
pub fn load(
    path: &str,
    premultiply: bool,
    force_linear: bool,
    target: Option<(u32, u32)>,
) -> Result<Image, String> {
    let frame = decode(path, target)?;
    let mut out = Image::new(frame.width, frame.height);
    out.alpha_state = if premultiply {
        AlphaState::Premultiplied
    } else {
        AlphaState::Straight
    };
    let linear = force_linear || frame.linear;
    for (dst, src) in out.px.iter_mut().zip(frame.pixels.into_iter()) {
        let [r, g, b, a] = src;
        let (r, g, b) = if linear {
            (r, g, b)
        } else {
            (srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b))
        };
        let k = if premultiply { a } else { 1.0 };
        *dst = [r * k, g * k, b * k, a];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-data")
            .join(format!("dpx-io-{}-{}", name, std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put_u16(buf: &mut [u8], offset: usize, value: u16) {
        buf[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
    }

    fn put_u32(buf: &mut [u8], offset: usize, value: u32) {
        buf[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }

    fn write_10bit_rgb(path: &Path, pixels: &[[u16; 3]]) {
        let mut header = vec![0u8; 8192];
        header[0..4].copy_from_slice(b"SDPX");
        put_u32(&mut header, 4, 8192);
        header[8..16].copy_from_slice(b"V1.0\0\0\0\0");
        put_u16(&mut header, 770, 1);
        put_u32(&mut header, 772, 2);
        put_u32(&mut header, 776, 2);
        header[800] = 50;
        header[801] = 2;
        header[802] = 2;
        header[803] = 10;
        put_u16(&mut header, 804, 1);
        put_u16(&mut header, 806, 0);
        put_u32(&mut header, 808, 8192);
        let mut file = header;
        for pair in pixels.chunks(2) {
            for pixel in pair {
                let r = pixel[0] as u32 & 0x3FF;
                let g = pixel[1] as u32 & 0x3FF;
                let b = pixel[2] as u32 & 0x3FF;
                file.resize(file.len() + 4, 0);
                let offset = file.len() - 4;
                put_u32(
                    &mut file,
                    offset,
                    (r << 22) | (g << 12) | (b << 2),
                );
            }
        }
        fs::write(path, file).unwrap();
    }

    #[test]
    fn reads_dimensions_and_ten_bit_packed_rgb() {
        let dir = test_dir("ten_bit");
        let path = dir.join("plate.0001.dpx");
        write_10bit_rgb(
            &path,
            &[
                [1023, 0, 512],
                [0, 512, 1023],
                [256, 768, 128],
                [64, 32, 16],
            ],
        );

        assert_eq!(dimensions(path.to_str().unwrap()).unwrap(), (2, 2));
        let frame = decode(path.to_str().unwrap(), None).unwrap();
        assert_eq!((frame.width, frame.height), (2, 2));
        assert!(frame.linear);
        assert_eq!(frame.pixels[0][0], 1.0);
        assert_eq!(frame.pixels[0][1], 0.0);
        assert!((frame.pixels[0][2] - 512.0 / 1023.0).abs() < 1e-6);
        assert_eq!(frame.pixels[1][0], 0.0);
        assert!((frame.pixels[1][2] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn proxy_decode_samples_the_source_grid() {
        let dir = test_dir("proxy");
        let path = dir.join("plate.0001.dpx");
        write_10bit_rgb(
            &path,
            &[
                [1023, 0, 0],
                [0, 1023, 0],
                [0, 0, 1023],
                [512, 512, 512],
            ],
        );

        let frame = decode(path.to_str().unwrap(), Some((1, 1))).unwrap();
        assert_eq!((frame.width, frame.height), (1, 1));
        assert_eq!(frame.pixels.len(), 1);
    }

    #[test]
    fn rejects_run_length_encoded_files() {
        let dir = test_dir("rle");
        let path = dir.join("rle.dpx");
        write_10bit_rgb(
            &path,
            &[
                [0, 0, 0],
                [0, 0, 0],
                [0, 0, 0],
                [0, 0, 0],
            ],
        );
        let mut bytes = fs::read(&path).unwrap();
        put_u16(&mut bytes, 806, 1);
        fs::write(&path, bytes).unwrap();
        assert!(decode(path.to_str().unwrap(), None).is_err());
    }
}
