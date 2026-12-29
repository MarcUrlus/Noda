//! OpenEXR deep scanline reader and writer.
//!
//! The `exr` crate's high-level API rejects deep data (`deep data not
//! supported yet`), so this module speaks the OpenEXR 2.0 deep scanline
//! container directly: header attributes, chunk offset table, and the
//! `y / packed table size / packed sample size / unpacked sample size` chunk
//! leader. ZIP/ZIPS payloads use `flate2` plus OpenEXR's byte-split and
//! delta predictor.
//!
//! Scope of Step 1: single-part `deepscanline`, F32 channels, `NO_COMPRESSION`,
//! `ZIPS` (1 scanline per chunk) and `ZIP` (16 scanlines per chunk). Deep tile
//! parts and other compressions are rejected with an explicit error rather
//! than silently mis-parsed.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression as ZlibCompression;

use super::deep::{DeepFrame, DEFAULT_MAX_SAMPLES, Z_CHANNEL};
use super::{AlphaState, Image, ImageWindows};
use crate::engine::exr_io::ALPHA_STATE_ATTRIBUTE;

const EXR_MAGIC: u32 = 2000_0630;
const VERSION_DEEP: u32 = 2 | (1 << 11);
const FLAG_TILED: u32 = 1 << 9;
const FLAG_LONG_NAMES: u32 = 1 << 10;
const FLAG_DEEP: u32 = 1 << 11;
const FLAG_MULTIPART: u32 = 1 << 12;

const COMP_NONE: u8 = 0;
const COMP_ZIPS: u8 = 2;
const COMP_ZIP: u8 = 3;

/// Header information reported for an EXR file.
#[derive(Clone, Debug)]
pub struct DeepExrInfo {
    pub deep: bool,
    pub part_type: String,
    pub compression: u8,
    pub width: usize,
    pub height: usize,
    pub data_window: [i32; 4],
    pub display_window: [i32; 4],
    pub channels: Vec<String>,
    pub chunk_count: usize,
}

#[derive(Debug)]
struct ExrHeader {
    version_flags: u32,
    part_type: Option<String>,
    compression: u8,
    data_window: [i32; 4],
    display_window: [i32; 4],
    channels: Vec<(String, u8)>,
    chunk_count: Option<usize>,
    max_samples_per_pixel: Option<i32>,
    alpha_state: Option<String>,
    body_offset: u64,
}

impl ExrHeader {
    fn width(&self) -> usize {
        (self.data_window[2] - self.data_window[0] + 1).max(0) as usize
    }

    fn height(&self) -> usize {
        (self.data_window[3] - self.data_window[1] + 1).max(0) as usize
    }

    fn is_deep(&self) -> bool {
        self.version_flags & FLAG_DEEP != 0
            || self
                .part_type
                .as_deref()
                .is_some_and(|t| t == "deepscanline" || t == "deeptile")
    }
}

fn read_u8(r: &mut impl Read) -> Result<u8, String> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b).map_err(|e| format!("EXR read: {e}"))?;
    Ok(b[0])
}

fn read_u32_le(r: &mut impl Read) -> Result<u32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b).map_err(|e| format!("EXR read: {e}"))?;
    Ok(u32::from_le_bytes(b))
}

fn read_i32_le(r: &mut impl Read) -> Result<i32, String> {
    Ok(read_u32_le(r)? as i32)
}

fn read_u64_le(r: &mut impl Read) -> Result<u64, String> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).map_err(|e| format!("EXR read: {e}"))?;
    Ok(u64::from_le_bytes(b))
}

fn read_cstring(r: &mut impl Read, max_len: usize) -> Result<String, String> {
    let mut out = Vec::new();
    loop {
        if out.len() >= max_len {
            return Err("EXR string attribute is too long".into());
        }
        let b = read_u8(r)?;
        if b == 0 {
            break;
        }
        out.push(b);
    }
    String::from_utf8(out).map_err(|_| "EXR string is not valid UTF-8".into())
}

fn read_box2i(bytes: &[u8]) -> Result<[i32; 4], String> {
    if bytes.len() != 16 {
        return Err("invalid EXR box2i attribute".into());
    }
    let mut out = [0i32; 4];
    for i in 0..4 {
        out[i] = i32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
    }
    Ok(out)
}

fn parse_chlist(bytes: &[u8]) -> Result<Vec<(String, u8)>, String> {
    let mut pos = 0usize;
    let mut out = Vec::new();
    while pos < bytes.len() {
        let start = pos;
        while pos < bytes.len() && bytes[pos] != 0 {
            pos += 1;
        }
        if pos >= bytes.len() || pos == start {
            break; // terminating null byte of the channel list
        }
        let name = std::str::from_utf8(&bytes[start..pos])
            .map_err(|_| "invalid EXR channel name".to_string())?
            .to_string();
        pos += 1;
        if pos + 13 > bytes.len() {
            return Err("truncated EXR channel description".into());
        }
        let pixel_type = bytes[pos];
        out.push((name, pixel_type));
        // pixelType(1) + pLinear(1) + reserved(3) + xSampling(4) + ySampling(4)
        pos += 13;
    }
    if out.is_empty() {
        return Err("EXR header declares no channels".into());
    }
    Ok(out)
}

fn parse_header(r: &mut (impl Read + Seek)) -> Result<ExrHeader, String> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)
        .map_err(|e| format!("EXR read: {e}"))?;
    if u32::from_le_bytes(magic) != EXR_MAGIC {
        return Err("not an OpenEXR file".into());
    }
    let version_flags = read_u32_le(r)?;
    if (version_flags & 0xff) != 2 {
        return Err("unsupported OpenEXR version (expected 2)".into());
    }
    if version_flags >> 13 != 0 {
        return Err("unsupported OpenEXR feature flags".into());
    }
    let max_name = if version_flags & FLAG_LONG_NAMES != 0 {
        256
    } else {
        32
    };
    let mut header = ExrHeader {
        version_flags,
        part_type: None,
        compression: COMP_NONE,
        data_window: [0, 0, 0, 0],
        display_window: [0, 0, 0, 0],
        channels: Vec::new(),
        chunk_count: None,
        max_samples_per_pixel: None,
        alpha_state: None,
        body_offset: 0,
    };
    loop {
        let first = read_u8(r)?;
        if first == 0 {
            break;
        }
        let mut name = vec![first];
        while name.len() < max_name {
            let b = read_u8(r)?;
            if b == 0 {
                break;
            }
            name.push(b);
        }
        let name =
            String::from_utf8(name).map_err(|_| "invalid EXR attribute name".to_string())?;
        let kind = read_cstring(r, max_name)?;
        let size = read_u32_le(r)? as usize;
        if size > 64 * 1024 * 1024 {
            return Err("EXR attribute is unreasonably large".into());
        }
        let mut value = vec![0u8; size];
        r.read_exact(&mut value)
            .map_err(|e| format!("EXR read: {e}"))?;
        match (name.as_str(), kind.as_str()) {
            ("channels", "chlist") => header.channels = parse_chlist(&value)?,
            ("compression", "compression") if size == 1 => header.compression = value[0],
            ("dataWindow", "box2i") => header.data_window = read_box2i(&value)?,
            ("displayWindow", "box2i") => header.display_window = read_box2i(&value)?,
            ("chunkCount", "int") if size == 4 => {
                header.chunk_count = Some(i32::from_le_bytes(value.try_into().unwrap()) as usize);
            }
            ("maxSamplesPerPixel", "int") if size == 4 => {
                header.max_samples_per_pixel =
                    Some(i32::from_le_bytes(value.try_into().unwrap()));
            }
            ("type", "string") => {
                let empty: &[u8] = &[];
                header.part_type = Some(
                    String::from_utf8(value.split(|&b| b == 0).next().unwrap_or(empty).to_vec())
                        .map_err(|_| "invalid EXR part type".to_string())?,
                );
            }
            (ALPHA_STATE_ATTRIBUTE, "string") => {
                let empty: &[u8] = &[];
                header.alpha_state = Some(
                    String::from_utf8(value.split(|&b| b == 0).next().unwrap_or(empty).to_vec())
                        .map_err(|_| "invalid alpha state attribute".to_string())?,
                );
            }
            _ => {}
        }
    }
    header.body_offset = r.stream_position().map_err(|e| format!("EXR seek: {e}"))?;
    Ok(header)
}

fn read_header_from_path(path: &str) -> Result<ExrHeader, String> {
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path))?;
    parse_header(&mut f)
}

/// True when the file is a single- or multi-part OpenEXR with deep data.
pub fn is_deep_exr(path: &str) -> Result<bool, String> {
    Ok(read_header_from_path(path)?.is_deep())
}

/// Inspect an EXR header without decoding its pixel chunks.
pub fn probe(path: &str) -> Result<DeepExrInfo, String> {
    let h = read_header_from_path(path)?;
    Ok(DeepExrInfo {
        deep: h.is_deep(),
        part_type: h.part_type.clone().unwrap_or_default(),
        compression: h.compression,
        width: h.width(),
        height: h.height(),
        data_window: h.data_window,
        display_window: h.display_window,
        channels: h.channels.iter().map(|(n, _)| n.clone()).collect(),
        chunk_count: h.chunk_count.unwrap_or(h.height()),
    })
}

/// Channel names declared by a deep EXR header.
pub fn channel_names(path: &str) -> Result<Vec<String>, String> {
    Ok(read_header_from_path(path)?
        .channels
        .into_iter()
        .map(|(name, _)| name)
        .collect())
}

/// OpenEXR ZIP byte transform: split even/odd bytes, then delta-encode.
fn zip_deconstruct(raw: &[u8]) -> Vec<u8> {
    let n = raw.len();
    let mut tmp = vec![0u8; n];
    let half = (n + 1) / 2;
    for (i, &b) in raw.iter().enumerate() {
        tmp[if i % 2 == 0 { i / 2 } else { half + i / 2 }] = b;
    }
    let mut p = 0i32;
    for i in 0..n {
        let cur = tmp[i] as i32;
        tmp[i] = if i == 0 {
            cur as u8
        } else {
            (cur - p + (128 + 256)) as u8
        };
        p = cur;
    }
    tmp
}

/// Inverse of `zip_deconstruct`.
fn zip_reconstruct(mut data: Vec<u8>) -> Vec<u8> {
    let n = data.len();
    if n == 0 {
        return data;
    }
    for i in 1..n {
        data[i] = data[i - 1].wrapping_add(data[i]).wrapping_sub(128);
    }
    let half = (n + 1) / 2;
    let mut out = vec![0u8; n];
    for i in 0..n {
        out[i] = if i % 2 == 0 {
            data[i / 2]
        } else {
            data[half + i / 2]
        };
    }
    out
}

fn zlib_compress(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut enc = ZlibEncoder::new(Vec::new(), ZlibCompression::default());
    enc.write_all(raw).map_err(|e| format!("EXR zlib: {e}"))?;
    enc.finish().map_err(|e| format!("EXR zlib: {e}"))
}

fn zlib_decompress(packed: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let dec = ZlibDecoder::new(packed);
    let mut out = Vec::with_capacity(expected.min(16 * 1024 * 1024));
    dec.take(expected as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("EXR zlib: {e}"))?;
    if out.len() != expected {
        return Err(format!(
            "EXR deep chunk decompressed to {} bytes, expected {}",
            out.len(),
            expected
        ));
    }
    Ok(out)
}

fn decompress_payload(
    packed: &[u8],
    unpacked_size: usize,
    compression: u8,
) -> Result<Vec<u8>, String> {
    match compression {
        COMP_NONE => Ok(packed.to_vec()),
        COMP_ZIPS | COMP_ZIP => {
            if packed.len() == unpacked_size {
                // OpenEXR stores raw bytes when compression does not shrink them.
                return Ok(packed.to_vec());
            }
            let stream = zlib_decompress(packed, unpacked_size)?;
            Ok(zip_reconstruct(stream))
        }
        other => Err(format!(
            "Deep EXR compression {} is not supported; use ZIP/ZIPS or None",
            other
        )),
    }
}

fn compress_payload(raw: &[u8], compression: u8) -> Result<Vec<u8>, String> {
    match compression {
        COMP_NONE => Ok(raw.to_vec()),
        COMP_ZIPS | COMP_ZIP => {
            let compressed = zlib_compress(&zip_deconstruct(raw))?;
            if compressed.len() < raw.len() {
                Ok(compressed)
            } else {
                Ok(raw.to_vec())
            }
        }
        other => Err(format!(
            "Deep EXR compression {} is not supported for writing",
            other
        )),
    }
}

fn xdr_i32(out: &mut Vec<u8>, v: i32) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn xdr_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn read_xdr_i32(bytes: &[u8], pos: &mut usize) -> Result<i32, String> {
    if *pos + 4 > bytes.len() {
        return Err("truncated EXR deep sample data".into());
    }
    let v = i32::from_be_bytes(bytes[*pos..*pos + 4].try_into().unwrap());
    *pos += 4;
    Ok(v)
}

fn read_xdr_f32(bytes: &[u8], pos: &mut usize) -> Result<f32, String> {
    if *pos + 4 > bytes.len() {
        return Err("truncated EXR deep sample data".into());
    }
    let v = f32::from_be_bytes(bytes[*pos..*pos + 4].try_into().unwrap());
    *pos += 4;
    Ok(v)
}

fn leaf(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

fn find_channel<'a>(channels: &'a [(String, u8)], target: &str) -> Option<usize> {
    channels
        .iter()
        .position(|(name, _)| name.eq_ignore_ascii_case(target))
        .or_else(|| {
            channels
                .iter()
                .position(|(name, _)| leaf(name).eq_ignore_ascii_case(target))
        })
}

fn sample_type_bytes(kind: u8, name: &str) -> Result<usize, String> {
    match kind {
        2 => Ok(4), // FLOAT
        1 => Ok(2), // HALF (decoded via half crate below)
        0 => Ok(4), // UINT
        other => Err(format!(
            "deep EXR channel '{}' has unsupported sample type {}",
            name, other
        )),
    }
}

/// Read a single sample value in XDR byte order, returning `f32`.
fn read_sample_value(bytes: &[u8], pos: &mut usize, kind: u8) -> Result<f32, String> {
    match kind {
        2 => read_xdr_f32(bytes, pos),
        1 => {
            if *pos + 2 > bytes.len() {
                return Err("truncated EXR half sample".into());
            }
            let bits = u16::from_be_bytes(bytes[*pos..*pos + 2].try_into().unwrap());
            *pos += 2;
            Ok(half::f16::from_bits(bits).to_f32())
        }
        0 => Ok(read_xdr_i32(bytes, pos)? as u32 as f32),
        other => Err(format!("unsupported EXR sample type {}", other)),
    }
}

fn decode_deep_frame(path: &str) -> Result<(DeepFrame, Option<AlphaState>), String> {
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path))?;
    let h = parse_header(&mut file)?;
    if !h.is_deep() {
        return Err("not a deep OpenEXR file".into());
    }
    if h.version_flags & FLAG_MULTIPART != 0 {
        return Err("multi-part deep EXR is not supported yet".into());
    }
    let part = h.part_type.as_deref().unwrap_or("");
    if part == "deeptile" || h.version_flags & FLAG_TILED != 0 {
        return Err("deep tile EXR is not supported yet; use deepscanline".into());
    }
    let w = h.width();
    let height = h.height();
    if w == 0 || height == 0 || w.saturating_mul(height) > 64_000_000 {
        return Err("invalid or excessively large EXR data window".into());
    }
    if h.channels.iter().any(|(_, k)| *k > 2) {
        return Err("deep EXR channels must be UINT, HALF or FLOAT".into());
    }
    let lines_per_chunk = if h.compression == COMP_ZIP { 16 } else { 1 };
    let chunk_count = h.chunk_count.unwrap_or(height.div_ceil(lines_per_chunk));
    if chunk_count == 0 || chunk_count > height {
        return Err("invalid EXR chunkCount for deep scanline file".into());
    }
    let mut offsets = vec![0u64; chunk_count];
    for slot in &mut offsets {
        *slot = read_u64_le(&mut file)?;
    }

    let mut deep = DeepFrame::new(w, height);
    deep.windows = Some(ImageWindows {
        data: super::ImageWindow::new(h.data_window[0], h.data_window[1], w, height),
        display: super::ImageWindow::new(
            h.display_window[0],
            h.display_window[1],
            (h.display_window[2] - h.display_window[0] + 1).max(0) as usize,
            (h.display_window[3] - h.display_window[1] + 1).max(0) as usize,
        ),
    });
    let r_idx = find_channel(&h.channels, "R");
    let g_idx = find_channel(&h.channels, "G");
    let b_idx = find_channel(&h.channels, "B");
    let a_idx = find_channel(&h.channels, "A");
    let z_idx = find_channel(&h.channels, Z_CHANNEL);
    let core = [r_idx, g_idx, b_idx, a_idx, z_idx];
    let aov_indices: Vec<usize> = (0..h.channels.len())
        .filter(|&i| !core.contains(&Some(i)))
        .collect();
    for &i in &aov_indices {
        deep.aovs.insert(h.channels[i].0.clone(), Vec::new());
    }

    for ci in 0..chunk_count {
        file.seek(SeekFrom::Start(offsets[ci]))
            .map_err(|e| format!("EXR chunk seek: {e}"))?;
        let y = read_i32_le(&mut file)?;
        let packed_table_size = read_u64_le(&mut file)? as usize;
        let packed_data_size = read_u64_le(&mut file)? as usize;
        let unpacked_data_size = read_u64_le(&mut file)? as usize;
        if packed_table_size > 256 * 1024 * 1024
            || packed_data_size > 512 * 1024 * 1024
            || unpacked_data_size > 512 * 1024 * 1024
        {
            return Err("EXR deep chunk is unreasonably large".into());
        }
        let mut packed_table = vec![0u8; packed_table_size];
        let mut packed_data = vec![0u8; packed_data_size];
        file.read_exact(&mut packed_table)
            .map_err(|e| format!("EXR chunk table: {e}"))?;
        file.read_exact(&mut packed_data)
            .map_err(|e| format!("EXR chunk data: {e}"))?;
        let rows_in_chunk = (h.data_window[3] - y + 1)
            .min(lines_per_chunk as i32)
            .max(0) as usize;
        if rows_in_chunk == 0 || rows_in_chunk > height {
            return Err(format!("EXR deep chunk at y={} has an invalid row count", y));
        }
        let table_bytes =
            decompress_payload(&packed_table, rows_in_chunk * w * 4, h.compression)?;
        let sample_bytes = decompress_payload(&packed_data, unpacked_data_size, h.compression)?;

        let mut counts_by_row = Vec::with_capacity(rows_in_chunk);
        let mut row_totals = Vec::with_capacity(rows_in_chunk);
        let mut pos = 0usize;
        for _ in 0..rows_in_chunk {
            let mut cumulative = Vec::with_capacity(w);
            for _ in 0..w {
                cumulative.push(read_xdr_i32(&table_bytes, &mut pos)?);
            }
            if cumulative.iter().any(|&v| v < 0) {
                return Err("negative sample count in EXR pixel offset table".into());
            }
            let mut row_count = 0usize;
            let mut row_counts = Vec::with_capacity(w);
            for col in 0..w {
                let total = cumulative[col] as usize;
                let n = total.checked_sub(row_count).ok_or_else(|| {
                    "EXR pixel offset table is not monotonically increasing".to_string()
                })?;
                row_counts.push(n);
                row_count = total;
            }
            row_totals.push(row_count);
            counts_by_row.push(row_counts);
        }
        let total_samples: usize = row_totals.iter().sum();
        let expected_size: usize = h
            .channels
            .iter()
            .map(|(n, k)| sample_type_bytes(*k, n).map(|sz| sz * total_samples))
            .sum::<Result<usize, String>>()?;
        if expected_size != unpacked_data_size {
            return Err(format!(
                "EXR deep chunk sample data is {} bytes, expected {}",
                unpacked_data_size, expected_size
            ));
        }

        // Unpacked deep data is stored channel-major: all samples of channel 0
        // for row 0, then channel 1 for row 0, ...; then row 1, and so on.
        let mut channel_rows: Vec<Vec<Vec<f32>>> = Vec::with_capacity(h.channels.len());
        let mut data_pos = 0usize;
        for &n in &row_totals {
            let mut row_channels = Vec::with_capacity(h.channels.len());
            for (name, kind) in &h.channels {
                let mut values = Vec::with_capacity(n);
                for _ in 0..n {
                    values.push(read_sample_value(&sample_bytes, &mut data_pos, *kind).map_err(
                        |e| format!("channel '{}': {e}", name),
                    )?);
                }
                row_channels.push(values);
            }
            channel_rows.push(row_channels);
        }
        for row in 0..rows_in_chunk {
            let y_idx = (y - h.data_window[1]) as usize + row;
            if y_idx >= deep.h {
                continue;
            }
            let mut sample_cursor = vec![0usize; h.channels.len()];
            for col in 0..w {
                let count = counts_by_row[row][col];
                deep.counts[y_idx * w + col] = count as u32;
                for s in 0..count {
                    let get = |idx: Option<usize>| -> f32 {
                        idx.and_then(|i| {
                            channel_rows[row][i]
                                .get(sample_cursor[i] + s)
                                .copied()
                        })
                        .unwrap_or(0.0)
                    };
                    deep.z.push(get(z_idx));
                    deep.rgba.push([
                        get(r_idx),
                        get(g_idx),
                        get(b_idx),
                        if a_idx.is_some() {
                            get(a_idx)
                        } else {
                            1.0
                        },
                    ]);
                    for &i in &aov_indices {
                        deep.aovs
                            .get_mut(&h.channels[i].0)
                            .unwrap()
                            .push(get(Some(i)));
                    }
                }
                for i in 0..h.channels.len() {
                    sample_cursor[i] += count;
                }
            }
        }
    }
    deep.sort_pixels_front_to_back();
    let alpha_state = h.alpha_state.as_deref().and_then(|s| match s.to_ascii_lowercase().as_str() {
        "premultiplied" | "associated" => Some(AlphaState::Premultiplied),
        "straight" | "unassociated" => Some(AlphaState::Straight),
        "opaque" => Some(AlphaState::Opaque),
        _ => None,
    });
    Ok((deep, alpha_state))
}

fn write_attribute(out: &mut Vec<u8>, name: &str, kind: &str, value: &[u8]) {
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    out.extend_from_slice(kind.as_bytes());
    out.push(0);
    out.extend_from_slice(&(value.len() as u32).to_le_bytes());
    out.extend_from_slice(value);
}

fn box2i_value(bounds: [i32; 4]) -> Vec<u8> {
    let mut v = Vec::with_capacity(16);
    for x in bounds {
        v.extend_from_slice(&x.to_le_bytes());
    }
    v
}

fn chlist_value(channels: &[(String, u8)]) -> Vec<u8> {
    let mut v = Vec::new();
    for (name, kind) in channels {
        v.extend_from_slice(name.as_bytes());
        v.push(0);
        v.push(*kind);
        v.push(0); // pLinear
        v.extend_from_slice(&[0, 0, 0]); // reserved
        v.extend_from_slice(&1i32.to_le_bytes()); // xSampling
        v.extend_from_slice(&1i32.to_le_bytes()); // ySampling
    }
    v.push(0);
    v
}

/// Write an `Image` as a single-part deep scanline EXR. If `Image::deep` is
/// present it is written verbatim (sorted and capped at `DEFAULT_MAX_SAMPLES`);
/// otherwise a one-sample-per-pixel deep frame is built from `Image::px`.
pub fn write(path: &str, image: &Image, premultiply: bool) -> Result<(), String> {
    let mut deep = match &image.deep {
        Some(d) => (**d).clone(),
        None => DeepFrame::from_flat(image, None),
    };
    if premultiply && image.alpha_state == AlphaState::Straight {
        for p in &mut deep.rgba {
            let a = p[3].clamp(0.0, 1.0);
            p[0] *= a;
            p[1] *= a;
            p[2] *= a;
        }
    }
    deep.sort_pixels_front_to_back();
    let capped = deep.compress(DEFAULT_MAX_SAMPLES);
    capped.validate()?;
    let w = capped.w;
    let h = capped.h;
    let max_samples = capped.counts.iter().copied().max().unwrap_or(0) as i32;

    let mut channels: Vec<(String, u8)> = capped
        .channel_names()
        .into_iter()
        .map(|name| (name, 2u8)) // F32
        .collect();
    channels.sort_by(|a, b| a.0.cmp(&b.0));
    let offsets = capped.offsets();

    let data_bounds = capped.windows.map(|w| w.data);
    let display_bounds = capped.windows.map(|w| w.display);
    let data_window = data_bounds.unwrap_or(super::ImageWindow::new(0, 0, w, h));
    let display_window = display_bounds.unwrap_or(data_window);
    let box_of = |win: super::ImageWindow| -> [i32; 4] {
        [
            win.x,
            win.y,
            win.x + win.width as i32 - 1,
            win.y + win.height as i32 - 1,
        ]
    };

    let mut header = Vec::new();
    write_attribute(&mut header, "channels", "chlist", &chlist_value(&channels));
    write_attribute(&mut header, "chunkCount", "int", &i32::to_le_bytes(h as i32));
    write_attribute(&mut header, "compression", "compression", &[COMP_ZIPS]);
    write_attribute(
        &mut header,
        "dataWindow",
        "box2i",
        &box2i_value(box_of(data_window)),
    );
    write_attribute(
        &mut header,
        "displayWindow",
        "box2i",
        &box2i_value(box_of(display_window)),
    );
    write_attribute(&mut header, "lineOrder", "lineOrder", &[0u8]);
    write_attribute(
        &mut header,
        "maxSamplesPerPixel",
        "int",
        &max_samples.to_le_bytes(),
    );
    write_attribute(&mut header, "name", "string", b"deep\0");
    write_attribute(
        &mut header,
        ALPHA_STATE_ATTRIBUTE,
        "string",
        b"premultiplied\0",
    );
    write_attribute(&mut header, "pixelAspectRatio", "float", &1.0f32.to_le_bytes());
    write_attribute(
        &mut header,
        "screenWindowCenter",
        "v2f",
        &[0u8; 8],
    );
    write_attribute(&mut header, "screenWindowWidth", "float", &1.0f32.to_le_bytes());
    write_attribute(&mut header, "type", "string", b"deepscanline\0");
    write_attribute(&mut header, "version", "int", &1i32.to_le_bytes());
    header.push(0); // end of header

    let mut file = File::create(path).map_err(|e| format!("{}: {e}", path))?;
    file.write_all(&EXR_MAGIC.to_le_bytes())
        .map_err(|e| format!("EXR write: {e}"))?;
    file.write_all(&VERSION_DEEP.to_le_bytes())
        .map_err(|e| format!("EXR write: {e}"))?;
    file.write_all(&header)
        .map_err(|e| format!("EXR write: {e}"))?;

    let table_pos = file.stream_position().map_err(|e| format!("EXR seek: {e}"))?;
    file.write_all(&vec![0u8; h * 8])
        .map_err(|e| format!("EXR write: {e}"))?;

    let mut chunk_offsets = Vec::with_capacity(h);
    // Resolve per-channel sample arrays once, in header order.
    let mut channel_data: Vec<(String, Vec<f32>)> = Vec::with_capacity(channels.len());
    for (name, _) in &channels {
        let values = match name.as_str() {
            Z_CHANNEL => capped.z.clone(),
            "R" => capped.rgba.iter().map(|p| p[0]).collect(),
            "G" => capped.rgba.iter().map(|p| p[1]).collect(),
            "B" => capped.rgba.iter().map(|p| p[2]).collect(),
            "A" => capped.rgba.iter().map(|p| p[3]).collect(),
            other => capped.aovs.get(other).cloned().unwrap_or_default(),
        };
        channel_data.push((name.clone(), values));
    }

    let y0 = data_window.y;
    for row in 0..h {
        let row_start = row * w;
        let row_end = row_start + w;
        let mut table_raw = Vec::with_capacity(w * 4);
        let mut cumulative = 0i32;
        for &count in &capped.counts[row_start..row_end] {
            cumulative += count as i32;
            xdr_i32(&mut table_raw, cumulative);
        }
        let mut sample_raw = Vec::new();
        for (_, values) in &channel_data {
            for &v in &values[offsets[row_start]..offsets[row_end]] {
                xdr_f32(&mut sample_raw, v);
            }
        }
        let table_packed = compress_payload(&table_raw, COMP_ZIPS)?;
        let sample_packed = compress_payload(&sample_raw, COMP_ZIPS)?;
        let chunk_offset = file.stream_position().map_err(|e| format!("EXR seek: {e}"))?;
        chunk_offsets.push(chunk_offset);
        file.write_all(&(y0 + row as i32).to_le_bytes())
            .map_err(|e| format!("EXR write: {e}"))?;
        file.write_all(&(table_packed.len() as u64).to_le_bytes())
            .map_err(|e| format!("EXR write: {e}"))?;
        file.write_all(&(sample_packed.len() as u64).to_le_bytes())
            .map_err(|e| format!("EXR write: {e}"))?;
        file.write_all(&(sample_raw.len() as u64).to_le_bytes())
            .map_err(|e| format!("EXR write: {e}"))?;
        file.write_all(&table_packed)
            .map_err(|e| format!("EXR write: {e}"))?;
        file.write_all(&sample_packed)
            .map_err(|e| format!("EXR write: {e}"))?;
    }
    file.seek(SeekFrom::Start(table_pos))
        .map_err(|e| format!("EXR seek: {e}"))?;
    for off in chunk_offsets {
        file.write_all(&off.to_le_bytes())
            .map_err(|e| format!("EXR write: {e}"))?;
    }
    file.flush().map_err(|e| format!("EXR flush: {e}"))?;
    Ok(())
}

/// Load a deep EXR file. Returns an `Image` whose `px` is the front-to-back
/// flattened premultiplied result and whose `deep` payload holds the sorted
/// per-pixel samples. When `channel` is given, the flattened `px` shows that
/// channel as greyscale while `deep` is still preserved.
pub fn load(path: &str, channel: Option<&str>, premultiply: bool) -> Result<Image, String> {
    let (mut deep, state) = decode_deep_frame(path)?;
    if state == Some(AlphaState::Straight) && premultiply {
        for p in &mut deep.rgba {
            let a = p[3].clamp(0.0, 1.0);
            p[0] *= a;
            p[1] *= a;
            p[2] *= a;
        }
    }
    deep = deep.compress(DEFAULT_MAX_SAMPLES);
    let mut out = deep.flatten();
    let requested = channel.map(str::trim).filter(|s| !s.is_empty());
    if let Some(name) = requested {
        let plane = out.channels.get(name).cloned().ok_or_else(|| {
            format!("no deep EXR channel '{}'", name)
        })?;
        for (i, p) in out.px.iter_mut().enumerate() {
            let v = plane.get(i).copied().unwrap_or(0.0);
            *p = [v, v, v, 1.0];
        }
        out.alpha_state = AlphaState::Opaque;
    } else {
        out.alpha_state = AlphaState::Premultiplied;
    }
    out.deep = Some(Arc::new(deep));
    Ok(out)
}

/// Build a minimal in-memory deep scanline EXR to test the reader against
/// hand-constructed bytes independent of the writer.
#[cfg(test)]
pub(crate) fn build_fixture(
    width: usize,
    height: usize,
    compression: u8,
    counts: &[u32],
    z: &[f32],
    rgba: &[[f32; 4]],
) -> Vec<u8> {
    let mut file = Vec::new();
    let channels = [
        ("A".to_string(), 2u8),
        ("B".to_string(), 2),
        ("G".to_string(), 2),
        ("R".to_string(), 2),
        ("Z".to_string(), 2),
    ];
    let lines_per_chunk = if compression == COMP_ZIP { 16 } else { 1 };
    let chunk_count = height.div_ceil(lines_per_chunk);
    let mut header = Vec::new();
    write_attribute(&mut header, "channels", "chlist", &chlist_value(&channels));
    write_attribute(
        &mut header,
        "chunkCount",
        "int",
        &i32::to_le_bytes(chunk_count as i32),
    );
    write_attribute(&mut header, "compression", "compression", &[compression]);
    write_attribute(
        &mut header,
        "dataWindow",
        "box2i",
        &box2i_value([0, 0, width as i32 - 1, height as i32 - 1]),
    );
    write_attribute(
        &mut header,
        "displayWindow",
        "box2i",
        &box2i_value([0, 0, width as i32 - 1, height as i32 - 1]),
    );
    write_attribute(&mut header, "lineOrder", "lineOrder", &[0u8]);
    write_attribute(&mut header, "name", "string", b"deep\0");
    write_attribute(&mut header, "pixelAspectRatio", "float", &1.0f32.to_le_bytes());
    write_attribute(&mut header, "screenWindowCenter", "v2f", &[0u8; 8]);
    write_attribute(&mut header, "screenWindowWidth", "float", &1.0f32.to_le_bytes());
    write_attribute(&mut header, "type", "string", b"deepscanline\0");
    write_attribute(&mut header, "version", "int", &1i32.to_le_bytes());
    header.push(0);
    file.extend_from_slice(&EXR_MAGIC.to_le_bytes());
    file.extend_from_slice(&VERSION_DEEP.to_le_bytes());
    file.extend_from_slice(&header);
    let table_pos = file.len();
    file.extend_from_slice(&vec![0u8; chunk_count * 8]);
    let mut offsets = Vec::new();
    let mut cursor = 0usize;
    for chunk in 0..chunk_count {
        let y = chunk * lines_per_chunk;
        let rows = (height - y).min(lines_per_chunk);
        let mut table_raw = Vec::new();
        let mut chunk_sample_raw = Vec::new();
        for row in y..y + rows {
            let mut cumulative = 0i32;
            for &c in &counts[row * width..(row + 1) * width] {
                cumulative += c as i32;
                xdr_i32(&mut table_raw, cumulative);
            }
            let row_count: usize = counts[row * width..(row + 1) * width]
                .iter()
                .map(|&c| c as usize)
                .sum();
            // Channel-major order within each row: A, B, G, R, Z.
            for chan in 0..5 {
                for s in 0..row_count {
                    let idx = cursor + s;
                    let v = match chan {
                        0 => rgba[idx][3],
                        1 => rgba[idx][2],
                        2 => rgba[idx][1],
                        3 => rgba[idx][0],
                        _ => z[idx],
                    };
                    xdr_f32(&mut chunk_sample_raw, v);
                }
            }
            cursor += row_count;
        }
        let table_packed = compress_payload(&table_raw, compression).unwrap();
        let sample_packed = compress_payload(&chunk_sample_raw, compression).unwrap();
        offsets.push(file.len() as u64);
        file.extend_from_slice(&(y as i32).to_le_bytes());
        file.extend_from_slice(&(table_packed.len() as u64).to_le_bytes());
        file.extend_from_slice(&(sample_packed.len() as u64).to_le_bytes());
        file.extend_from_slice(&(chunk_sample_raw.len() as u64).to_le_bytes());
        file.extend_from_slice(&table_packed);
        file.extend_from_slice(&sample_packed);
    }
    let mut c = std::io::Cursor::new(&mut file);
    c.seek(SeekFrom::Start(table_pos as u64)).unwrap();
    for off in offsets {
        c.write_all(&off.to_le_bytes()).unwrap();
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_path(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(format!("noda_deep_{}.exr", name))
    }

    #[test]
    fn reads_hand_built_uncompressed_deep_scanline_fixture() {
        let bytes = build_fixture(
            2,
            1,
            COMP_NONE,
            &[2, 0],
            &[8.0, 3.0],
            &[
                [0.5, 0.0, 0.0, 0.5],
                [0.0, 0.0, 0.5, 0.5],
            ],
        );
        let path = sample_path("fixture_none");
        std::fs::write(&path, &bytes).unwrap();
        let p = path.to_str().unwrap();
        assert!(is_deep_exr(p).unwrap());
        let info = probe(p).unwrap();
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(info.part_type, "deepscanline");

        let img = load(p, None, true).unwrap();
        let d = img.deep.as_ref().unwrap();
        assert_eq!(d.counts, vec![2, 0]);
        assert_eq!(d.z, vec![3.0, 8.0]);
        assert_eq!(d.rgba[0], [0.0, 0.0, 0.5, 0.5]);
        assert_eq!(img.px[0], [0.25, 0.0, 0.5, 0.75]);
        assert_eq!(img.px[1], [0.0; 4]);
        assert_eq!(img.channels[Z_CHANNEL][0], 3.0);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn zip_and_zips_deep_chunks_round_trip_with_aovs_and_windows() {
        for compression in [COMP_NONE, COMP_ZIPS] {
            let mut deep = DeepFrame::new(2, 2);
            deep.windows = Some(ImageWindows {
                data: super::super::ImageWindow::new(-1, 4, 2, 2),
                display: super::super::ImageWindow::new(-3, 0, 6, 8),
            });
            deep.counts = vec![3, 0, 1, 2];
            deep.z = vec![5.0, 2.0, 1.0, 9.0, 4.0, 7.0];
            deep.rgba = vec![
                [0.3, 0.0, 0.0, 0.3],
                [0.0, 0.0, 0.4, 0.4],
                [0.5, 0.5, 0.0, 0.5],
                [0.1, 0.2, 0.3, 0.4],
                [0.0, 0.9, 0.0, 0.9],
                [0.2, 0.0, 0.0, 0.2],
            ];
            deep.aovs
                .insert("normal.X".into(), vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6]);
            deep.aovs.insert("id".into(), vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
            deep.sort_pixels_front_to_back();
            let mut img = Image::new(2, 2);
            img.windows = deep.windows;
            img.deep = Some(Arc::new(deep.clone()));
            let path = sample_path(&format!("roundtrip_{}", compression));
            let p = path.to_str().unwrap();
            write(p, &img, false).unwrap();

            assert!(is_deep_exr(p).unwrap());
            let info = probe(p).unwrap();
            assert_eq!(info.compression, COMP_ZIPS);
            assert!(info.channels.contains(&"normal.X".to_string()));

            let back = load(p, None, false).unwrap();
            let d = back.deep.as_ref().unwrap();
            assert_eq!(d.counts, deep.counts);
            assert_eq!(d.z, deep.z);
            assert_eq!(d.rgba, deep.rgba);
            assert_eq!(d.aovs, deep.aovs);
            assert_eq!(d.windows, deep.windows);
            assert_eq!(back.windows, img.windows);
            assert_eq!(back.alpha_state, AlphaState::Premultiplied);
            for i in 0..4 {
                for c in 0..4 {
                    assert!((back.px[i][c] - deep.flatten().px[i][c]).abs() < 1e-6);
                }
            }
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn deep_exr_writer_can_read_zip_16_line_chunks() {
        // Exercise the ZIP_COMPRESSION (16 scanlines/chunk) layout with a
        // hand-built 17-row fixture, since our writer emits ZIPS (1 line).
        let w = 1usize;
        let h = 17usize;
        let counts = vec![1u32; h];
        let z: Vec<f32> = (0..h).map(|i| i as f32).collect();
        let rgba: Vec<[f32; 4]> = (0..h)
            .map(|i| [1.0 / (i + 1) as f32, 0.25, 0.5, 0.5])
            .collect();
        let bytes = build_fixture(w, h, COMP_ZIP, &counts, &z, &rgba);
        let path = sample_path("zip16");
        std::fs::write(&path, &bytes).unwrap();
        let img = load(path.to_str().unwrap(), None, false).unwrap();
        assert_eq!(img.deep.as_ref().unwrap().counts, counts);
        assert_eq!(img.deep.as_ref().unwrap().z, z);
        assert_eq!(img.deep.as_ref().unwrap().rgba, rgba);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn rejects_deep_tiles_and_unsupported_compression_with_clear_errors() {
        let mut bytes = build_fixture(1, 1, COMP_NONE, &[1], &[1.0], &[[1.0, 0.0, 0.0, 1.0]]);
        let pos = bytes
            .windows(12)
            .position(|w| w.starts_with(b"type\0string\0"))
            .unwrap();
        // 12 bytes of name+type, 4 bytes of size, then the 13-byte value.
        assert_eq!(&bytes[pos + 12..pos + 16], &13u32.to_le_bytes());
        bytes[pos + 16..pos + 29].copy_from_slice(b"deeptile\0\0\0\0\0");
        let path = sample_path("deeptile");
        std::fs::write(&path, &bytes).unwrap();
        let err = load(path.to_str().unwrap(), None, false).unwrap_err();
        assert!(err.contains("deep tile"), "{err}");
        std::fs::remove_file(path).unwrap();

        let mut bytes = build_fixture(1, 1, COMP_NONE, &[1], &[1.0], &[[1.0, 0.0, 0.0, 1.0]]);
        let pos = bytes
            .windows(24)
            .position(|w| w.starts_with(b"compression\0compression\0"))
            .unwrap();
        // 24 bytes of name+type, 4 bytes of size (=1), then the 1-byte value.
        assert_eq!(&bytes[pos + 24..pos + 28], &1u32.to_le_bytes());
        bytes[pos + 28] = 4; // PIZ
        let path = sample_path("piz");
        std::fs::write(&path, &bytes).unwrap();
        let err = load(path.to_str().unwrap(), None, false).unwrap_err();
        assert!(err.contains("compression"), "{err}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn file_in_and_file_out_carry_deep_samples_end_to_end() {
        use crate::engine::output::OutputFormat;
        use crate::engine::{output, DisplayEncode, Renderer};
        use crate::model::{Format, Graph, NodeKind, Value};

        let mut deep = DeepFrame::new(2, 1);
        deep.counts = vec![2, 0];
        deep.z = vec![4.0, 2.0];
        deep.rgba = vec![[0.6, 0.0, 0.0, 0.6], [0.0, 0.0, 0.4, 0.4]];
        deep.aovs.insert("id".into(), vec![7.0, 8.0]);
        let src = Image::new(2, 1).with_deep(deep.clone());

        let path = sample_path("graph_roundtrip");
        let p = path.to_str().unwrap();
        write(p, &src, false).unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file).unwrap().param_mut("path").unwrap().value =
            Value::Text(p.into());
        let fmt = Format {
            width: 2,
            height: 1,
            ..Format::default()
        };
        let rendered = Renderer::new().render(&g, file, 0, &fmt).unwrap();
        let got = rendered.deep.as_ref().expect("FileIn must keep the deep payload");
        assert_eq!(got.counts, vec![2, 0]);
        assert_eq!(got.z, vec![2.0, 4.0]);
        assert_eq!(got.aovs["id"], vec![8.0, 7.0]);
        assert!((rendered.px[0][0] - 0.36).abs() < 1e-6); // 0.6 * 0.6
        assert!((rendered.px[0][2] - 0.4).abs() < 1e-6);
        assert!((rendered.px[0][3] - 0.76).abs() < 1e-6);

        let dst = sample_path("graph_out");
        let dp = dst.to_str().unwrap();
        output::write_still_display(
            &rendered,
            dp,
            OutputFormat::Exr32,
            0.0,
            &DisplayEncode::Gamma(1.0),
        )
        .unwrap();
        assert!(is_deep_exr(dp).unwrap());
        let back = load(dp, None, false).unwrap();
        assert_eq!(back.deep.as_ref().unwrap().counts, vec![2, 0]);
        assert_eq!(back.deep.as_ref().unwrap().z, vec![2.0, 4.0]);
        assert_eq!(back.deep.as_ref().unwrap().rgba, got.rgba);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(dst).unwrap();
    }

    #[test]
    fn channel_selection_on_a_deep_exr_keeps_the_deep_payload() {
        let mut deep = DeepFrame::new(1, 1);
        deep.counts = vec![1];
        deep.z = vec![12.5];
        deep.rgba = vec![[0.2, 0.3, 0.4, 0.5]];
        let img = Image::new(1, 1).with_deep(deep);
        let path = sample_path("channel_select");
        let p = path.to_str().unwrap();
        write(p, &img, false).unwrap();

        let z = load(p, Some("Z"), false).unwrap();
        assert_eq!(z.px[0], [12.5, 12.5, 12.5, 1.0]);
        assert!(z.deep.is_some());
        assert!(load(p, Some("missing"), false).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn deep_nodes_work_through_graph_evaluation_and_file_out() {
        use crate::engine::output::OutputFormat;
        use crate::engine::{output, DisplayEncode, Renderer};
        use crate::model::{Format, Graph, NodeKind, Value};

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let a_path = dir.join("noda_step3_a.exr");
        let b_path = dir.join("noda_step3_b.exr");
        let out_path = dir.join("noda_step3_out.exr");

        let mut a = DeepFrame::new(1, 1);
        a.counts = vec![2];
        a.z = vec![8.0, 2.0];
        a.rgba = vec![[0.5, 0.0, 0.0, 0.5], [0.0, 0.0, 0.5, 0.5]];
        a.aovs.insert("id".into(), vec![1.0, 2.0]);
        let mut b = DeepFrame::new(1, 1);
        b.counts = vec![1];
        b.z = vec![5.0];
        b.rgba = vec![[0.0, 0.8, 0.0, 0.8]];
        b.aovs.insert("id".into(), vec![3.0]);
        write(a_path.to_str().unwrap(), &Image::new(1, 1).with_deep(a), false).unwrap();
        write(b_path.to_str().unwrap(), &Image::new(1, 1).with_deep(b), false).unwrap();

        let mut g = Graph::new();
        let file_a = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let file_b = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file_a).unwrap().param_mut("path").unwrap().value =
            Value::Text(a_path.to_str().unwrap().into());
        g.node_mut(file_b).unwrap().param_mut("path").unwrap().value =
            Value::Text(b_path.to_str().unwrap().into());
        let merge = g.add_node(NodeKind::DeepMerge, [0.0, 0.0]);
        g.connect(file_a, merge, 0).unwrap();
        g.connect(file_b, merge, 1).unwrap();
        let compress = g.add_node(NodeKind::DeepCompress, [0.0, 0.0]);
        g.node_mut(compress).unwrap().param_mut("max_samples").unwrap().value = Value::Int(2);
        g.connect(merge, compress, 0).unwrap();

        let fmt = Format { width: 1, height: 1, ..Format::default() };
        let mut renderer = Renderer::new();
        let merged = renderer.render(&g, merge, 0, &fmt).unwrap();
        assert_eq!(merged.deep.as_ref().unwrap().z, vec![2.0, 5.0, 8.0]);
        let compressed = renderer.render(&g, compress, 0, &fmt).unwrap();
        assert_eq!(compressed.deep.as_ref().unwrap().counts, vec![2]);
        for c in 0..4 {
            assert!((compressed.px[0][c] - merged.px[0][c]).abs() < 1e-6);
        }

        // A flat operator must warn explicitly when it discards deep samples.
        let blur = g.add_node(NodeKind::Blur, [0.0, 0.0]);
        g.connect(merge, blur, 0).unwrap();
        let blurred = renderer.render(&g, blur, 0, &fmt).unwrap();
        assert!(blurred.deep.is_none());
        assert!(renderer.log.iter().any(|note| note.starts_with("Deep: Blur")));

        let flat = g.add_node(NodeKind::DeepToFlat, [0.0, 0.0]);
        g.connect(compress, flat, 0).unwrap();
        let flattened = renderer.render(&g, flat, 0, &fmt).unwrap();
        assert!(flattened.deep.is_none());
        assert_eq!(flattened.px, compressed.px);

        output::write_still_display(
            &compressed,
            out_path.to_str().unwrap(),
            OutputFormat::Exr32,
            0.0,
            &DisplayEncode::Gamma(1.0),
        )
        .unwrap();
        let written = load(out_path.to_str().unwrap(), None, false).unwrap();
        assert_eq!(written.deep.as_ref().unwrap().z, vec![2.0, 5.0]);
        assert_eq!(&written.deep.as_ref().unwrap().rgba, &compressed.deep.as_ref().unwrap().rgba);

        for p in [a_path, b_path, out_path] {
            std::fs::remove_file(p).unwrap();
        }
    }

    #[test]
    fn deep_from_flat_and_deep_holdout_nodes_work_in_a_graph() {
        use crate::engine::Renderer;
        use crate::model::{Format, Graph, NodeKind, Value};

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("noda_step3_flat_z.exr");
        let mut flat = Image::new(1, 1);
        flat.px[0] = [0.4, 0.0, 0.0, 0.4];
        flat.channels.insert(Z_CHANNEL.into(), vec![7.0]);
        write(path.to_str().unwrap(), &flat, false).unwrap();

        let mut g = Graph::new();
        let src = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(src).unwrap().param_mut("path").unwrap().value =
            Value::Text(path.to_str().unwrap().into());
        let deep = g.add_node(NodeKind::DeepFromFlat, [0.0, 0.0]);
        g.connect(src, deep, 0).unwrap();

        let mut hold = DeepFrame::new(1, 1);
        hold.counts = vec![1];
        hold.z = vec![3.0];
        hold.rgba = vec![[0.0, 1.0, 0.0, 1.0]];
        let hold_file = dir.join("noda_step3_hold.exr");
        write(
            hold_file.to_str().unwrap(),
            &Image::new(1, 1).with_deep(hold),
            false,
        )
        .unwrap();
        let file_hold = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file_hold).unwrap().param_mut("path").unwrap().value =
            Value::Text(hold_file.to_str().unwrap().into());
        let cut = g.add_node(NodeKind::DeepHoldout, [0.0, 0.0]);
        g.connect(deep, cut, 0).unwrap();
        g.connect(file_hold, cut, 1).unwrap();

        let fmt = Format { width: 1, height: 1, ..Format::default() };
        let mut renderer = Renderer::new();
        let made = renderer.render(&g, deep, 0, &fmt).unwrap();
        assert_eq!(made.deep.as_ref().unwrap().z, vec![7.0]);
        let result = renderer.render(&g, cut, 0, &fmt).unwrap();
        assert_eq!(result.deep.as_ref().unwrap().counts, vec![0]);
        assert_eq!(result.px, [[0.0; 4]]);

        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(hold_file).unwrap();
    }

    #[test]
    fn step4_deep_transform_and_deep_blur_nodes_work_in_a_graph() {
        use crate::engine::Renderer;
        use crate::model::{Format, Graph, NodeKind, Value};

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("noda_step4_strip.exr");
        let mut d = DeepFrame::new(3, 1);
        d.counts = vec![1, 1, 1];
        d.z = vec![2.0, 2.0, 2.0];
        d.rgba = vec![
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
        ];
        write(path.to_str().unwrap(), &Image::new(3, 1).with_deep(d), false).unwrap();

        let mut g = Graph::new();
        let src = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(src).unwrap().param_mut("path").unwrap().value =
            Value::Text(path.to_str().unwrap().into());
        let xform = g.add_node(NodeKind::DeepTransform, [0.0, 0.0]);
        g.connect(src, xform, 0).unwrap();
        g.node_mut(xform).unwrap().param_mut("z_offset").unwrap().value =
            Value::Float(5.0);
        let blur = g.add_node(NodeKind::DeepBlur, [0.0, 0.0]);
        g.connect(xform, blur, 0).unwrap();
        for (key, value) in [
            ("radius", Value::Float(1.0)),
            ("passes", Value::Int(1)),
            ("z_tolerance", Value::Float(0.01)),
        ] {
            g.node_mut(blur).unwrap().param_mut(key).unwrap().value = value;
        }
        let flat = g.add_node(NodeKind::DeepToFlat, [0.0, 0.0]);
        g.connect(blur, flat, 0).unwrap();

        let fmt = Format { width: 3, height: 1, ..Format::default() };
        let mut renderer = Renderer::new();
        let moved = renderer.render(&g, xform, 0, &fmt).unwrap();
        assert_eq!(moved.deep.as_ref().unwrap().z, vec![7.0, 7.0, 7.0]);
        let blurred = renderer.render(&g, blur, 0, &fmt).unwrap();
        assert_eq!(blurred.deep.as_ref().unwrap().counts, vec![1, 1, 0]);
        assert_eq!(blurred.deep.as_ref().unwrap().z, vec![7.0, 7.0]);
        let flattened = renderer.render(&g, flat, 0, &fmt).unwrap();
        assert!(flattened.deep.is_none());
        assert_eq!(flattened.px, blurred.px);

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn step4_zcompose_and_defocus_are_deep_aware() {
        use crate::engine::{Renderer, DEPTH_SOURCE_Z_PASS};
        use crate::model::{Format, Graph, NodeKind, Value};

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let fg_path = dir.join("noda_step4_fg.exr");
        let bg_path = dir.join("noda_step4_bg.exr");

        let mut fg = DeepFrame::new(1, 1);
        fg.counts = vec![2];
        fg.z = vec![2.0, 8.0];
        fg.rgba = vec![[0.5, 0.0, 0.0, 0.5], [0.0, 0.0, 0.5, 0.5]];
        let mut bg = DeepFrame::new(1, 1);
        bg.counts = vec![1];
        bg.z = vec![5.0];
        bg.rgba = vec![[0.0, 0.8, 0.0, 0.8]];
        write(fg_path.to_str().unwrap(), &Image::new(1, 1).with_deep(fg), false).unwrap();
        write(bg_path.to_str().unwrap(), &Image::new(1, 1).with_deep(bg), false).unwrap();

        let mut g = Graph::new();
        let fg_node = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(fg_node).unwrap().param_mut("path").unwrap().value =
            Value::Text(fg_path.to_str().unwrap().into());
        let bg_node = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(bg_node).unwrap().param_mut("path").unwrap().value =
            Value::Text(bg_path.to_str().unwrap().into());
        let zcomp = g.add_node(NodeKind::ZCompose, [0.0, 0.0]);
        g.connect(fg_node, zcomp, 0).unwrap();
        g.connect(bg_node, zcomp, 1).unwrap();
        g.node_mut(zcomp).unwrap().param_mut("depth").unwrap().value =
            Value::Int(DEPTH_SOURCE_Z_PASS as i32);

        let defocus = g.add_node(NodeKind::Defocus, [0.0, 0.0]);
        g.connect(fg_node, defocus, 0).unwrap();
        g.node_mut(defocus).unwrap().param_mut("use_z").unwrap().value = Value::Bool(false);
        g.node_mut(defocus).unwrap().param_mut("focus").unwrap().value = Value::Float(2.0);
        g.node_mut(defocus).unwrap().param_mut("radius").unwrap().value = Value::Float(2.0);

        let fmt = Format { width: 1, height: 1, ..Format::default() };
        let mut renderer = Renderer::new();
        let composed = renderer.render(&g, zcomp, 0, &fmt).unwrap();
        assert_eq!(composed.deep.as_ref().unwrap().z, vec![2.0, 8.0]);
        let defocused = renderer.render(&g, defocus, 0, &fmt).unwrap();
        assert_eq!(defocused.deep.as_ref().unwrap().z, vec![2.0, 8.0]);
        assert!(!renderer.log.iter().any(|note| note.contains("does not support deep samples")));

        std::fs::remove_file(fg_path).unwrap();
        std::fs::remove_file(bg_path).unwrap();
    }

    #[test]
    fn zip_predictor_round_trips_arbitrary_bytes() {
        for len in [0usize, 1, 2, 7, 64, 1023] {
            let raw: Vec<u8> = (0..len)
                .map(|i| ((i * 37 + (i >> 3) * 11) & 0xff) as u8)
                .collect();
            let packed = compress_payload(&raw, COMP_ZIPS).unwrap();
            let back = decompress_payload(&packed, raw.len(), COMP_ZIPS).unwrap();
            assert_eq!(back, raw);
        }
    }
}
