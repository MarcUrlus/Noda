//! Minimal, dependency-free FBX reader.
//!
//! The module has two jobs. The first is the one it was written for: read one
//! or more cameras, their lens and their animated translation/rotation/focal
//! channels out of an FBX file written by a DCC, and turn those channels into
//! Noda camera keys. The second is to be the container parser for model
//! import — [`parse_tree`] hands the raw record tree to
//! [`super::scene::fbx_model`], which reads meshes, materials and transform
//! curves. Keeping the container here and the interpretation there means the
//! binary/ASCII decoding is written once.
//!
//! FBX is a huge format; parsing every node type would be wasted work for a
//! compositor, so only the small subset that describes cameras, geometry and
//! `AnimationCurve`s is interpreted.
//!
//! Coordinate conventions: FBX stores translations in centimetres by default
//! and rotations in degrees. `unit_scale` (normally 0.01) converts centimetres
//! to Noda world units. Y-up files map straight onto Noda's Y-up, -Z-forward
//! camera; Z-up files are converted with `(x, y, z) -> (x, z, -y)`.

use std::collections::HashMap;
use std::path::Path;

/// Default FBX time base: ticks per second when `GlobalSettings/UnitTime` is
/// absent. This is the Autodesk default for 30 fps files.
const DEFAULT_TICKS_PER_SECOND: f64 = 46_186_158_000.0;
/// FBX binary files at or above 7500 use 64-bit record headers and a 13-byte
/// node terminator; older files use 32-bit headers and a 9-byte terminator.
const BINARY_V7_MAGIC: &[u8] = b"Kaydara FBX Binary  \x00\x1a\x00";
const MAX_NODES: usize = 200_000;
const MAX_DEPTH: usize = 64;
/// FBX stores `FilmWidth` in inches; Noda film backs are in millimetres.
const INCH_TO_MM: f64 = 25.4;

/// One sampled camera pose. Frames are project frames, already offset by the
/// caller's start frame.
#[derive(Clone, Debug, PartialEq)]
pub struct FbxCameraSample {
    pub frame: i32,
    pub translate: [f32; 3],
    pub rotate: [f32; 3],
    pub focal: f32,
    pub aperture: f32,
}

/// The camera selected from an FBX file, with one sample per authored key.
#[derive(Clone, Debug, PartialEq)]
pub struct FbxCameraImport {
    pub name: String,
    pub samples: Vec<FbxCameraSample>,
    pub summary: String,
}

/// One value inside an FBX record.
///
/// Public because [`parse_tree`] hands the raw tree to
/// [`super::scene::fbx_model`], which interprets meshes, materials and
/// transform curves the camera importer has no use for.
#[derive(Clone, Debug, PartialEq)]
pub enum Prop {
    I64(i64),
    F64(f64),
    Str(String),
    Bool(bool),
    I64Array(Vec<i64>),
    F64Array(Vec<f64>),
}

impl Prop {
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Prop::I64(v) => Some(*v),
            Prop::F64(v) => Some(*v as i64),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Prop::I64(v) => Some(*v as f64),
            Prop::F64(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Prop::Str(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Prop::Bool(v) => Some(*v),
            Prop::I64(v) => Some(*v != 0),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<Vec<f64>> {
        match self {
            Prop::I64Array(v) => Some(v.iter().map(|x| *x as f64).collect()),
            Prop::F64Array(v) => Some(v.clone()),
            _ => None,
        }
    }
    pub fn as_int_array(&self) -> Option<Vec<i64>> {
        match self {
            Prop::I64Array(v) => Some(v.clone()),
            Prop::F64Array(v) => Some(v.iter().map(|x| *x as i64).collect()),
            _ => None,
        }
    }
}

/// One record of the FBX node tree: a name, its leading values and children.
#[derive(Clone, Debug, Default)]
pub struct Node {
    pub name: String,
    pub props: Vec<Prop>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn first(&self) -> Option<&Prop> {
        self.props.first()
    }
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|n| n.name == name)
    }
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |n| n.name == name)
    }
    /// A named sub-record, e.g. `Objects/Model`, or `None`.
    pub fn id(&self) -> Option<i64> {
        self.first().and_then(Prop::as_i64)
    }
}

/// Parse the generic FBX node tree without interpreting any of it.
///
/// Both the text and binary 7.x encodings are accepted; the caller decides
/// which records matter.
pub fn parse_tree(bytes: &[u8]) -> Result<Node, String> {
    if bytes.len() < 8 {
        return Err("FBX file is too short".into());
    }
    if bytes.starts_with(BINARY_V7_MAGIC) {
        parse_binary(bytes)
    } else {
        parse_ascii(bytes)
    }
}

/// Read an FBX camera from disk.
pub fn read_file(
    path: &Path,
    fps: f32,
    start_frame: i32,
    unit_scale: f32,
) -> Result<FbxCameraImport, String> {
    let bytes = std::fs::read(path)
        .map_err(|e| format!("cannot read {}: {e}", path.to_string_lossy()))?;
    parse(&bytes, fps, start_frame, unit_scale)
}

/// Parse FBX bytes. `start_frame` is the project frame represented by FBX time
/// zero; `unit_scale` converts FBX centimetres to world units.
pub fn parse(
    bytes: &[u8],
    fps: f32,
    start_frame: i32,
    unit_scale: f32,
) -> Result<FbxCameraImport, String> {
    if bytes.len() < 8 {
        return Err("FBX file is too short".into());
    }
    let root = parse_tree(bytes)?;
    extract_camera(&root, fps, start_frame, unit_scale)
}

// ---------------------------------------------------------------------------
// Generic node tree: ASCII FBX
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
    Num(f64),
    LBrace,
    RBrace,
    Colon,
    Comma,
    Star,
}

fn tokenize_ascii(bytes: &[u8]) -> Result<Vec<Tok>, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "FBX text is not UTF-8; use a binary FBX file".to_string())?;
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == ';' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        match c {
            '{' => {
                out.push(Tok::LBrace);
                i += 1;
            }
            '}' => {
                out.push(Tok::RBrace);
                i += 1;
            }
            ':' => {
                out.push(Tok::Colon);
                i += 1;
            }
            ',' => {
                out.push(Tok::Comma);
                i += 1;
            }
            '*' => {
                out.push(Tok::Star);
                i += 1;
            }
            '"' => {
                i += 1;
                let mut s = String::new();
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                        match chars[i] {
                            'n' => s.push('\n'),
                            'r' => s.push('\r'),
                            't' => s.push('\t'),
                            'x' if i + 2 < chars.len() => {
                                let hex: String = chars[i + 1..i + 3].iter().collect();
                                if let Ok(v) = u8::from_str_radix(&hex, 16) {
                                    s.push(v as char);
                                }
                                i += 2;
                            }
                            other => s.push(other),
                        }
                    } else {
                        s.push(chars[i]);
                    }
                    i += 1;
                }
                if i >= chars.len() {
                    return Err("unterminated string in ASCII FBX".into());
                }
                i += 1;
                out.push(Tok::Str(s));
            }
            _ => {
                let start = i;
                while i < chars.len()
                    && !chars[i].is_whitespace()
                    && !matches!(chars[i], '{' | '}' | ':' | ',' | '*' | ';')
                {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                if word.is_empty() {
                    return Err(format!("unexpected character {c:?} in ASCII FBX"));
                }
                if let Ok(n) = word.parse::<f64>() {
                    out.push(Tok::Num(n));
                } else {
                    out.push(Tok::Word(word));
                }
            }
        }
    }
    Ok(out)
}

struct AsciiParser {
    toks: Vec<Tok>,
    pos: usize,
    count: usize,
}

impl AsciiParser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn take(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }
    fn value(&mut self) -> Result<Prop, String> {
        match self.take() {
            Some(Tok::Num(v)) => Ok(Prop::F64(v)),
            Some(Tok::Str(s)) => Ok(Prop::Str(s)),
            Some(Tok::Word(w)) if w == "true" || w == "true\x00" => Ok(Prop::Bool(true)),
            Some(Tok::Word(w)) if w == "false" => Ok(Prop::Bool(false)),
            Some(Tok::Word(w)) => Ok(Prop::Str(w)),
            Some(Tok::Star) => self.array(),
            other => Err(format!("expected an FBX property value, found {other:?}")),
        }
    }
    fn array(&mut self) -> Result<Prop, String> {
        // `KeyTime: *3 { a: ... }`: the count is written after the star and
        // must be consumed before the opening brace.
        match self.take() {
            Some(Tok::Num(_)) => {}
            other => return Err(format!("FBX array has no count, found {other:?}")),
        }
        if self.take() != Some(Tok::LBrace) {
            return Err("FBX array must start with '{'".into());
        }
        if self.take() != Some(Tok::Word("a".into())) || self.take() != Some(Tok::Colon) {
            return Err("FBX array must be introduced by 'a:'".into());
        }
        let mut vals = Vec::new();
        loop {
            match self.take() {
                Some(Tok::Num(v)) => vals.push(v),
                Some(Tok::Comma) => continue,
                Some(Tok::RBrace) => break,
                other => return Err(format!("unexpected token in FBX array: {other:?}")),
            }
        }
        Ok(Prop::F64Array(vals))
    }
    fn node(&mut self, depth: usize) -> Result<Node, String> {
        if depth > MAX_DEPTH {
            return Err("FBX node tree is too deep".into());
        }
        self.count += 1;
        if self.count > MAX_NODES {
            return Err("FBX node tree is too large".into());
        }
        let name = match self.take() {
            Some(Tok::Word(w)) | Some(Tok::Str(w)) => w,
            other => return Err(format!("expected an FBX node name, found {other:?}")),
        };
        if self.take() != Some(Tok::Colon) {
            return Err(format!("FBX node '{name}' has no ':' after its name"));
        }
        let mut node = Node {
            name,
            ..Node::default()
        };
        while let Some(tok) = self.peek() {
            if matches!(tok, Tok::LBrace | Tok::RBrace) {
                break;
            }
            // ASCII FBX has no length prefix for a property list. The next
            // node starts with `Name:` on a following line, so stop before
            // mistaking that name for one more string property.
            if matches!(tok, Tok::Word(_) | Tok::Str(_))
                && matches!(self.toks.get(self.pos + 1), Some(Tok::Colon))
            {
                break;
            }
            node.props.push(self.value().map_err(|e| format!("{}: {e}", node.name))?);
            if matches!(self.peek(), Some(Tok::Comma)) {
                self.pos += 1;
            }
        }
        // Scalar-only nodes such as `FBXVersion: 7400` have no brace body.
        if matches!(self.peek(), Some(Tok::LBrace)) {
            self.pos += 1;
            loop {
                match self.peek() {
                    Some(Tok::RBrace) => {
                        self.pos += 1;
                        break;
                    }
                    None => return Err(format!("unclosed FBX node '{}'", node.name)),
                    _ => node.children.push(self.node(depth + 1)?),
                }
            }
        }
        Ok(node)
    }
}

fn parse_ascii(bytes: &[u8]) -> Result<Node, String> {
    let toks = tokenize_ascii(bytes)?;
    let mut parser = AsciiParser {
        toks,
        pos: 0,
        count: 0,
    };
    let mut root = Node::default();
    while parser.peek().is_some() {
        root.children.push(parser.node(0)?);
    }
    Ok(root)
}

// ---------------------------------------------------------------------------
// Generic node tree: binary FBX 7.x
// ---------------------------------------------------------------------------

struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
    wide: bool,
    count: usize,
}

impl<'a> BinReader<'a> {
    fn need(&self, n: usize) -> Result<(), String> {
        if self.pos.checked_add(n).map_or(true, |end| end > self.data.len()) {
            Err("FBX binary file is truncated".into())
        } else {
            Ok(())
        }
    }
    fn u8(&mut self) -> Result<u8, String> {
        self.need(1)?;
        let v = self.data[self.pos];
        self.pos += 1;
        Ok(v)
    }
    fn u32(&mut self) -> Result<u32, String> {
        self.need(4)?;
        let v = u32::from_le_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
        self.pos += 4;
        Ok(v)
    }
    fn u64(&mut self) -> Result<u64, String> {
        self.need(8)?;
        let v = u64::from_le_bytes(self.data[self.pos..self.pos + 8].try_into().unwrap());
        self.pos += 8;
        Ok(v)
    }
    fn size(&mut self) -> Result<u64, String> {
        if self.wide {
            self.u64()
        } else {
            self.u32().map(u64::from)
        }
    }
    /// FBX 7.x binary node names are length-prefixed (one byte), not NUL
    /// terminated. Reading to the first NUL lands in the middle of the next
    /// record and makes the following header nonsense.
    fn cstring(&mut self) -> Result<String, String> {
        let len = self.u8()? as usize;
        self.need(len)?;
        let bytes = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
    fn prop(&mut self) -> Result<Prop, String> {
        match self.u8()? {
            b'C' => Ok(Prop::I64(self.u8()? as i64)), // FBX SDK bool, one byte
            b'Y' => {
                self.need(2)?;
                let v = i16::from_le_bytes(self.data[self.pos..self.pos + 2].try_into().unwrap());
                self.pos += 2;
                Ok(Prop::I64(v as i64))
            }
            b'I' => {
                self.need(4)?;
                let v = i32::from_le_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
                self.pos += 4;
                Ok(Prop::I64(v as i64))
            }
            b'L' => Ok(Prop::I64(self.u64()? as i64)),
            b'F' => {
                self.need(4)?;
                let v = f32::from_le_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
                self.pos += 4;
                Ok(Prop::F64(v as f64))
            }
            b'D' => {
                self.need(8)?;
                let v = f64::from_le_bytes(self.data[self.pos..self.pos + 8].try_into().unwrap());
                self.pos += 8;
                Ok(Prop::F64(v))
            }
            b'S' | b'R' => {
                let n = self.u32()? as usize;
                self.need(n)?;
                let bytes = &self.data[self.pos..self.pos + n];
                self.pos += n;
                let s = String::from_utf8_lossy(bytes).trim_end_matches('\0').to_string();
                Ok(Prop::Str(s))
            }
            b'b' => self.array(1, false, true),
            b'i' => self.array(4, false, true),
            b'l' => self.array(8, false, true),
            b'f' => self.array(4, true, false),
            b'd' => self.array(8, true, false),
            other => Err(format!(
                "unsupported FBX binary property type {other:?} at {}",
                self.pos - 1
            )),
        }
    }
    /// Read an array property. `float` selects f32/f64 elements, otherwise the
    /// elements are booleans/ints and come back as `I64Array`.
    fn array(&mut self, elem: usize, float: bool, integer: bool) -> Result<Prop, String> {
        let count = self.u32()? as usize;
        let encoding = self.u32()?;
        let bytes = self.u32()? as usize;
        self.need(bytes)?;
        let start = self.pos;
        self.pos += bytes;
        if encoding != 0 {
            // Compressed arrays need zlib; DCCs almost always write curve keys
            // uncompressed. Skip rather than fail the whole import.
            return Ok(if float {
                Prop::F64Array(vec![])
            } else {
                Prop::I64Array(vec![])
            });
        }
        if count.checked_mul(elem).map_or(true, |n| n > bytes) {
            return Err("FBX array is shorter than its declared length".into());
        }
        if float {
            let mut out = Vec::with_capacity(count.min(1_000_000));
            for i in 0..count {
                let at = start + i * elem;
                let v = if elem == 8 {
                    f64::from_le_bytes(self.data[at..at + 8].try_into().unwrap())
                } else {
                    f32::from_le_bytes(self.data[at..at + 4].try_into().unwrap()) as f64
                };
                out.push(v);
            }
            Ok(Prop::F64Array(out))
        } else {
            let _ = integer;
            let mut out = Vec::with_capacity(count.min(1_000_000));
            for i in 0..count {
                let at = start + i * elem;
                let v = match elem {
                    1 => self.data[at] as i64,
                    4 => i32::from_le_bytes(self.data[at..at + 4].try_into().unwrap()) as i64,
                    _ => i64::from_le_bytes(self.data[at..at + 8].try_into().unwrap()),
                };
                out.push(v);
            }
            Ok(Prop::I64Array(out))
        }
    }
    fn node(&mut self, depth: usize) -> Result<Node, String> {
        if depth > MAX_DEPTH {
            return Err("FBX node tree is too deep".into());
        }
        self.count += 1;
        if self.count > MAX_NODES {
            return Err("FBX node tree is too large".into());
        }
        let end = self.size()? as usize;
        let num_props = self.size()? as usize;
        let prop_len = self.size()? as usize;
        if end < self.pos || end > self.data.len() {
            return Err(format!(
                "FBX node has an invalid end offset: pos={} end={} len={} wide={}",
                self.pos,
                end,
                self.data.len(),
                self.wide
            ));
        }
        let name = self.cstring()?;
        let prop_end = self
            .pos
            .checked_add(prop_len)
            .filter(|p| *p <= end)
            .ok_or_else(|| "FBX property list overruns its node".to_string())?;
        let mut node = Node {
            name,
            ..Node::default()
        };
        for _ in 0..num_props.min(1_000_000) {
            if self.pos >= prop_end {
                return Err("FBX node has fewer properties than declared".into());
            }
            node.props.push(self.prop()?);
        }
        self.pos = prop_end;
        // A node's child list is closed by a NULL record whose size follows
        // the file's header width (13 bytes for 7.4, 25 for 7.5). `end` is an
        // absolute offset pointing just after that record.
        let null_len = if self.wide { 25 } else { 13 };
        loop {
            if self.pos >= end {
                break;
            }
            if end - self.pos >= null_len
                && self.data[self.pos..self.pos + null_len].iter().all(|&b| b == 0)
            {
                self.pos += null_len;
                break;
            }
            node.children.push(self.node(depth + 1)?);
        }
        self.pos = end;
        Ok(node)
    }
}

fn parse_binary(bytes: &[u8]) -> Result<Node, String> {
    if bytes.len() < 27 {
        return Err("FBX binary header is truncated".into());
    }
    let version = u32::from_le_bytes(bytes[23..27].try_into().unwrap());
    let wide = version >= 7500;
    let mut reader = BinReader {
        data: bytes,
        pos: 27,
        wide,
        count: 0,
    };
    let mut root = Node::default();
    loop {
        // The file ends with a NULL node record (all zeroes).
        let remaining = reader.data.len().saturating_sub(reader.pos);
        if remaining == 0 {
            break;
        }
        let size_len = if wide { 8 } else { 4 };
        if remaining < size_len {
            break;
        }
        let first = if wide {
            u64::from_le_bytes(reader.data[reader.pos..reader.pos + 8].try_into().unwrap())
        } else {
            u32::from_le_bytes(reader.data[reader.pos..reader.pos + 4].try_into().unwrap()) as u64
        };
        if first == 0 {
            break;
        }
        root.children.push(reader.node(0)?);
    }
    Ok(root)
}

// ---------------------------------------------------------------------------
// Camera extraction
// ---------------------------------------------------------------------------

pub fn properties70(node: &Node) -> HashMap<String, Vec<Prop>> {
    let mut out = HashMap::new();
    let Some(p70) = node.child("Properties70") else {
        return out;
    };
    for p in p70.children_named("P") {
        if let Some(key) = p.props.first().and_then(Prop::as_str) {
            // FBX stores the value after four descriptor fields.
            out.insert(key.to_string(), p.props[4..].to_vec());
        }
    }
    out
}

pub fn prop_f64(map: &HashMap<String, Vec<Prop>>, key: &str, fallback: f64) -> f64 {
    map.get(key)
        .and_then(|v| v.first())
        .and_then(Prop::as_f64)
        .unwrap_or(fallback)
}

fn value_at_time(times: &[f64], values: &[f64], t: f64) -> Option<f64> {
    if times.is_empty() || values.is_empty() {
        return None;
    }
    if t <= times[0] {
        return values.first().copied();
    }
    if t >= *times.last().unwrap() {
        return values.last().copied();
    }
    for i in 1..times.len() {
        if t <= times[i] {
            let span = times[i] - times[i - 1];
            if span.abs() < 1e-9 {
                return values.get(i).copied();
            }
            let mix = (t - times[i - 1]) / span;
            return Some(values[i - 1] + (values[i] - values[i - 1]) * mix);
        }
    }
    values.last().copied()
}

#[derive(Clone, Debug)]
struct Curve {
    channel: usize,
    times: Vec<f64>,
    values: Vec<f64>,
}

fn curve_from_node(node: &Node, label: &str) -> Option<Curve> {
    let fallback = node.props.get(2).and_then(Prop::as_str).unwrap_or("");
    let label = if label.is_empty() { fallback } else { label };
    let channel = match label {
        "d|X" | "X" => 0,
        "d|Y" | "Y" => 1,
        "d|Z" | "Z" => 2,
        _ => return None,
    };
    let times = node.child("KeyTime")?.props.first()?.as_array()?;
    let values = node
        .child("KeyValueFloat")
        .or_else(|| node.child("KeyValue"))
        .and_then(|n| n.props.first())?
        .as_array()?;
    Some(Curve {
        channel,
        times,
        values,
    })
}

fn extract_camera(
    root: &Node,
    fps: f32,
    start_frame: i32,
    unit_scale: f32,
) -> Result<FbxCameraImport, String> {
    let settings = root
        .child("GlobalSettings")
        .map(|n| properties70(n))
        .unwrap_or_default();
    let ticks = prop_f64(&settings, "UnitTime", DEFAULT_TICKS_PER_SECOND);
    let ticks = if ticks.is_finite() && ticks > 0.0 {
        ticks
    } else {
        DEFAULT_TICKS_PER_SECOND
    };
    let up_axis = prop_f64(&settings, "UpAxis", 1.0) as i32;
    let fps = if fps.is_finite() && fps > 0.0 { fps } else { 24.0 };
    let unit_scale = if unit_scale.is_finite() && unit_scale.abs() > 1e-9 {
        unit_scale
    } else {
        0.01
    };

    let objects = root
        .child("Objects")
        .ok_or_else(|| "FBX file has no Objects section".to_string())?;
    let by_id: HashMap<i64, &Node> = objects
        .children
        .iter()
        .filter_map(|n| Some((n.first()?.as_i64()?, n)))
        .collect();

    // C: "OO", source_id, destination_id, optional property label.
    let mut links: Vec<(i64, i64, String)> = Vec::new();
    if let Some(conn) = root.child("Connections") {
        for c in conn.children_named("C") {
            if let (Some(src), Some(dst)) = (
                c.props.get(1).and_then(Prop::as_i64),
                c.props.get(2).and_then(Prop::as_i64),
            ) {
                let label = c.props.get(3).and_then(Prop::as_str).unwrap_or("").to_string();
                links.push((src, dst, label));
            }
        }
    }

    let models: Vec<(i64, String)> = objects
        .children
        .iter()
        .filter(|n| {
            n.name == "Model"
                && n.props.get(2).and_then(Prop::as_str) == Some("Camera")
        })
        .filter_map(|n| Some((n.first()?.as_i64()?, n.props.get(1)?.as_str()?.to_string())))
        .collect();
    if models.is_empty() {
        return Err("FBX file contains no camera Model object".into());
    }

    // Pick the first camera that actually has an AnimationCurve attached; a
    // static camera in a scene full of animated lights is still a valid
    // fallback, so keep the first id in reserve.
    let mut chosen: Option<(i64, String)> = None;
    for (id, name) in &models {
        let animated = links.iter().any(|(src, dst, _)| {
            *dst == *id
                && by_id
                    .get(src)
                    .map_or(false, |n| n.name == "AnimationCurveNode")
        });
        if animated {
            chosen = Some((*id, name.clone()));
            break;
        }
    }
    let (model_id, name) = chosen.or_else(|| models.first().cloned()).unwrap();
    let model = by_id.get(&model_id).ok_or("camera model disappeared")?;
    let model_props = properties70(model);

    // The lens properties normally live on the Camera data object linked to
    // the model; older exports put them on the Model itself.
    // Both Blender and Maya store the lens on a NodeAttribute typed "Camera";
    // older exports use a Camera object directly.
    let is_camera_attribute = |n: &Node| {
        n.name == "Camera"
            || (n.name == "NodeAttribute"
                && n.props.get(2).and_then(Prop::as_str) == Some("Camera"))
            || n.child("TypeFlags")
                .and_then(|t| t.first())
                .and_then(Prop::as_str)
                == Some("Camera")
    };
    let lens_id = links
        .iter()
        .find(|(src, dst, _)| {
            *dst == model_id && by_id.get(src).map_or(false, |n| is_camera_attribute(n))
        })
        .map(|(src, _, _)| *src);
    let lens_props = lens_id
        .and_then(|id| by_id.get(&id))
        .map(|n| properties70(n))
        .unwrap_or_default();
    let lens = if lens_props.is_empty() {
        &model_props
    } else {
        &lens_props
    };
    let focal = prop_f64(lens, "FocalLength", 50.0).clamp(1.0, 1000.0) as f32;
    // FBX FilmWidth is in inches (1.4173" = 36 mm), while Noda's film back is
    // in millimetres. Blender and Maya exports both use the inch convention.
    let aperture = (prop_f64(lens, "FilmWidth", 36.0 / INCH_TO_MM) * INCH_TO_MM)
        .clamp(1.0, 100.0) as f32;

    // Properties70 stores a translation as P: "Lcl Translation", ..., x,y,z
    // in one entry. Some exporters also emit individual d|X/d|Y/d|Z entries.
    let mut base_translate = [0.0f32; 3];
    let mut base_rotate = [0.0f32; 3];
    if let Some(vals) = model_props.get("Lcl Translation").map(Vec::as_slice) {
        for (i, v) in vals.iter().take(3).enumerate() {
            if let Some(v) = v.as_f64() {
                base_translate[i] = v as f32;
            }
        }
    }
    if let Some(vals) = model_props.get("Lcl Rotation").map(Vec::as_slice) {
        for (i, v) in vals.iter().take(3).enumerate() {
            if let Some(v) = v.as_f64() {
                base_rotate[i] = v as f32;
            }
        }
    }
    for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
        if let Some(v) = model_props
            .get(&format!("d|{axis}"))
            .and_then(|p| p.first())
            .and_then(Prop::as_f64)
        {
            base_translate[i] = v as f32;
        }
    }

    let convert_translate = |v: [f32; 3]| -> [f32; 3] {
        let v = [v[0] * unit_scale, v[1] * unit_scale, v[2] * unit_scale];
        if up_axis == 2 {
            [v[0], v[2], -v[1]]
        } else {
            v
        }
    };
    let convert_rotate = |v: [f32; 3]| -> [f32; 3] {
        if up_axis == 2 {
            [v[0], v[2], -v[1]]
        } else {
            v
        }
    };

    // Collect every curve attached to this camera, keyed by (channel group,
    // component). Curve nodes are labelled "Lcl Translation"/"Lcl Rotation"
    // or "FocalLength" in their third property.
    let mut channels: HashMap<(String, usize), Curve> = HashMap::new();
    for (src, dst, link_label) in &links {
        if *dst != model_id && lens_id.map_or(true, |id| *dst != id) {
            continue;
        }
        let Some(cn) = by_id.get(src).filter(|n| n.name == "AnimationCurveNode") else {
            continue;
        };
        let group = if !link_label.is_empty() {
            link_label.clone()
        } else {
            cn.props.get(2).and_then(Prop::as_str).unwrap_or("").to_string()
        };
        for (curve_src, curve_dst, curve_label) in &links {
            if *curve_dst != *src {
                continue;
            }
            let Some(curve_node) = by_id.get(curve_src).filter(|n| n.name == "AnimationCurve")
            else {
                continue;
            };
            if let Some(curve) = curve_from_node(curve_node, curve_label) {
                channels.insert((group.clone(), curve.channel), curve);
            }
        }
    }

    let mut frames: Vec<i32> = Vec::new();
    for curve in channels.values() {
        for t in &curve.times {
            let f = start_frame + ((*t / ticks) * fps as f64).round() as i32;
            if !frames.contains(&f) {
                frames.push(f);
            }
        }
    }
    frames.sort_unstable();
    if frames.is_empty() {
        frames.push(start_frame);
    }
    // A very dense FBX animation would produce thousands of Noda keys; cap it
    // to one key per output frame while keeping the endpoints.
    frames.dedup();
    let mut samples = Vec::with_capacity(frames.len());
    for frame in frames {
        let t = (frame - start_frame) as f64 / fps as f64 * ticks;
        let mut translate = convert_translate(base_translate);
        let mut rotate = convert_rotate(base_rotate);
        let mut sample_focal = focal;
        let mut sample_aperture = aperture;
        for ((group, axis), curve) in &channels {
            let Some(v) = value_at_time(&curve.times, &curve.values, t) else {
                continue;
            };
            let v = v as f32;
            match group.as_str() {
                "Lcl Translation" | "Translation" => translate[*axis] = v * unit_scale,
                "Lcl Rotation" | "Rotation" => rotate[*axis] = v,
                _ if group.contains("Focal") => sample_focal = v.clamp(1.0, 1000.0),
                _ if group.contains("FilmWidth") => {
                    sample_aperture = (v as f64 * INCH_TO_MM).clamp(1.0, 100.0) as f32
                }
                _ => {}
            }
        }
        if up_axis == 2 {
            translate = [translate[0], translate[2], -translate[1]];
            rotate = [rotate[0], rotate[2], -rotate[1]];
        }
        samples.push(FbxCameraSample {
            frame,
            translate,
            rotate,
            focal: sample_focal,
            aperture: sample_aperture,
        });
    }

    let key_count: usize = channels.values().map(|c| c.times.len()).sum();
    Ok(FbxCameraImport {
        name,
        summary: format!(
            "FBX: {} · {} sample(s), {} curve key(s), {:.1} mm",
            if channels.is_empty() { "static camera" } else { "camera" },
            samples.len(),
            key_count,
            focal
        ),
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASCII: &str = r#"
; FBX 7.4.0 project file
FBXHeaderExtension:  {
    FBXVersion: 7400
}
GlobalSettings:  {
    Properties70:  {
        P: "UnitTime", "int", "Integer", "", 46186158000
        P: "UpAxis", "int", "Integer", "", 1
    }
}
Objects:  {
    Model: 100, "Model::Hero", "Camera" {
        Properties70:  {
            P: "Lcl Translation", "Lcl Translation", "", "A", 10,20,30
            P: "Lcl Rotation", "Lcl Rotation", "", "A", 0,0,0
        }
    }
    Camera: 200, "Camera::Hero", "Camera" {
        Properties70:  {
            P: "FocalLength", "Length", "", "A", 35
        }
    }
    AnimationStack: 300, "Stack::Take 001", "" {
    }
    AnimationLayer: 301, "Layer::Take 001", "" {
    }
    AnimationCurveNode: 400, "AnimationCurveNode::HeroTranslation", "Lcl Translation" {
    }
    AnimationCurve: 401, "AnimationCurve::X", "" {
        KeyTime: *3 { a: 0,1924414950,3848829900 }
        KeyValueFloat: *3 { a: 10,20,30 }
    }
    AnimationCurve: 402, "AnimationCurve::Y", "" {
        KeyTime: *3 { a: 0,1924414950,3848829900 }
        KeyValueFloat: *3 { a: 1,2,3 }
    }
}
Connections:  {
    C: "OO",301,300
    C: "OO",400,100,"Lcl Translation"
    C: "OO",401,400,"d|X"
    C: "OO",402,400,"d|Y"
    C: "OO",200,100
}
"#;

    #[test]
    fn ascii_fbx_reads_lens_and_animation_keys() {
        let cam = parse(ASCII.as_bytes(), 24.0, 5, 0.01).expect("ascii import");
        assert_eq!(cam.name, "Model::Hero");
        assert_eq!(cam.samples.len(), 3);
        assert_eq!(cam.samples[0].frame, 5);
        assert_eq!(cam.samples[1].frame, 6);
        assert_eq!(cam.samples[2].frame, 7);
        assert!((cam.samples[0].focal - 35.0).abs() < 1e-3);
        // 10 cm becomes 0.1 world unit; X is animated, Y keeps its authored
        // value at frame zero and follows the curve afterwards.
        assert!((cam.samples[0].translate[0] - 0.1).abs() < 1e-4);
        assert!((cam.samples[1].translate[0] - 0.2).abs() < 1e-4);
        assert!((cam.samples[1].translate[1] - 0.02).abs() < 1e-4);
    }

    #[derive(Clone)]
    struct TNode {
        name: String,
        props: Vec<Vec<u8>>,
        children: Vec<TNode>,
    }

    fn tnode(name: &str, props: Vec<Vec<u8>>, children: Vec<TNode>) -> TNode {
        TNode {
            name: name.into(),
            props,
            children,
        }
    }

    fn p_i64(v: i64) -> Vec<u8> {
        let mut b = vec![b'L'];
        b.extend_from_slice(&v.to_le_bytes());
        b
    }

    fn p_f64(v: f64) -> Vec<u8> {
        let mut b = vec![b'D'];
        b.extend_from_slice(&v.to_le_bytes());
        b
    }

    fn p_str(v: &str) -> Vec<u8> {
        let mut b = vec![b'S'];
        b.extend_from_slice(&(v.len() as u32).to_le_bytes());
        b.extend_from_slice(v.as_bytes());
        b
    }

    fn encode_node(n: &TNode, out: &mut Vec<u8>) {
        let start = out.len();
        out.extend_from_slice(&[0; 12]);
        out.push(n.name.len() as u8);
        out.extend_from_slice(n.name.as_bytes());
        let prop_start = out.len();
        for prop in &n.props {
            out.extend_from_slice(prop);
        }
        let prop_len = out.len() - prop_start;
        for child in &n.children {
            encode_node(child, out);
        }
        if !n.children.is_empty() {
            out.extend_from_slice(&[0; 13]); // child-list NULL record
        }
        let end = out.len();
        out[start..start + 4].copy_from_slice(&(end as u32).to_le_bytes());
        out[start + 4..start + 8].copy_from_slice(&(n.props.len() as u32).to_le_bytes());
        out[start + 8..start + 12].copy_from_slice(&(prop_len as u32).to_le_bytes());
    }

    #[test]
    fn binary_fbx_reads_a_real_world_camera() {
        // Mirror the shape Blender and Maya actually export: a Camera Model,
        // a typed NodeAttribute holding the lens, an FBX bool property, and
        // absolute node offsets with child-list NULL records.
        let translate_p = tnode(
            "P",
            vec![
                p_str("Lcl Translation"),
                p_str("Lcl Translation"),
                p_str(""),
                p_str("A+"),
                p_f64(735.88916),
                p_f64(495.83093),
                p_f64(692.57910),
            ],
            vec![],
        );
        let model = tnode(
            "Model",
            vec![p_i64(100), p_str("Camera::Bin"), p_str("Camera")],
            vec![
                tnode("Properties70", vec![], vec![translate_p]),
                tnode("Shading", vec![vec![b'C', 1]], vec![]),
            ],
        );
        let focal_p = tnode(
            "P",
            vec![
                p_str("FocalLength"),
                p_str("double"),
                p_str("Number"),
                p_str("A"),
                p_f64(50.0),
            ],
            vec![],
        );
        let film_p = tnode(
            "P",
            vec![
                p_str("FilmWidth"),
                p_str("double"),
                p_str("Number"),
                p_str(""),
                p_f64(1.417323),
            ],
            vec![],
        );
        let attribute = tnode(
            "NodeAttribute",
            vec![p_i64(200), p_str("Camera::Bin"), p_str("Camera")],
            vec![
                tnode("Properties70", vec![], vec![focal_p, film_p]),
                tnode("TypeFlags", vec![p_str("Camera")], vec![]),
            ],
        );
        let objects = tnode("Objects", vec![], vec![model, attribute]);
        let link = tnode(
            "C",
            vec![p_str("OO"), p_i64(200), p_i64(100)],
            vec![],
        );
        let connections = tnode("Connections", vec![], vec![link]);
        let mut bytes = BINARY_V7_MAGIC.to_vec();
        bytes.extend_from_slice(&7100u32.to_le_bytes());
        // Real FBX files have no outer Root record: Objects and Connections
        // are top-level nodes.
        encode_node(&objects, &mut bytes);
        encode_node(&connections, &mut bytes);
        bytes.extend_from_slice(&[0; 13]); // file-level NULL record

        let cam = parse(&bytes, 24.0, 1, 0.01).expect("binary import");
        assert_eq!(cam.name, "Camera::Bin");
        assert_eq!(cam.samples.len(), 1);
        let s = &cam.samples[0];
        assert!((s.translate[0] - 7.3588916).abs() < 1e-4);
        assert!((s.focal - 50.0).abs() < 1e-3);
        assert!((s.aperture - 36.0).abs() < 0.01, "film width is in inches");
    }

    #[test]
    fn rejects_files_without_a_camera() {
        let err = parse(b"Objects: {}", 24.0, 1, 0.01).unwrap_err();
        assert!(err.contains("no camera"), "{err}");
    }

}
