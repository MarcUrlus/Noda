//! Minimal YAML reader for OpenColorIO configuration files.
//!
//! `.ocio` files use a deliberately small YAML subset: block mappings, block
//! sequences, flow mappings and sequences, local tags (`!<MatrixTransform>`),
//! block scalars (`|`, `>`) and plain or quoted scalars. This reader supports
//! exactly that subset. Anything outside it fails with the offending line
//! number, so a malformed config reports where it broke instead of returning a
//! generic parse error.

use std::fmt;

/// A parsed YAML node.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Seq(Vec<Node>),
    Map(Vec<(String, Node)>),
    /// A locally tagged node, e.g. `!<MatrixTransform> {..}`.
    Tagged(String, Box<Node>),
}

impl Node {
    /// Tag name without the surrounding `!<` / `>`.
    pub fn tag(&self) -> Option<&str> {
        match self {
            Node::Tagged(t, _) => Some(t),
            _ => None,
        }
    }

    /// The node with any single tag peeled off.
    pub fn untag(&self) -> &Node {
        match self {
            Node::Tagged(_, inner) => inner,
            other => other,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Node> {
        match self.untag() {
            Node::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_seq(&self) -> Option<&[Node]> {
        match self.untag() {
            Node::Seq(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&[(String, Node)]> {
        match self.untag() {
            Node::Map(entries) => Some(entries),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self.untag() {
            Node::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Scalar as `f64`; integers are widened, strings are parsed.
    pub fn as_f64(&self) -> Option<f64> {
        match self.untag() {
            Node::Float(f) => Some(*f),
            Node::Int(i) => Some(*i as f64),
            Node::Str(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        self.as_f64().map(|v| v as f32)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.untag() {
            Node::Bool(b) => Some(*b),
            Node::Str(s) => match s.to_ascii_lowercase().as_str() {
                "true" | "yes" | "on" => Some(true),
                "false" | "no" | "off" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    /// Flatten a sequence of scalars into `Vec<f64>`.
    pub fn as_f64_list(&self) -> Option<Vec<f64>> {
        self.as_seq()?
            .iter()
            .map(|n| n.as_f64())
            .collect::<Option<Vec<_>>>()
    }

    /// Flatten a sequence of scalars into `Vec<f32>`.
    pub fn as_f32_list(&self) -> Option<Vec<f32>> {
        self.as_f64_list()
            .map(|v| v.into_iter().map(|x| x as f32).collect())
    }

    /// Flatten a sequence of scalars into `Vec<String>`.
    pub fn as_str_list(&self) -> Option<Vec<String>> {
        self.as_seq()?
            .iter()
            .map(|n| n.as_str().map(|s| s.to_string()))
            .collect::<Option<Vec<_>>>()
    }
}

/// Parse error with the source line it came from.
#[derive(Debug, Clone)]
pub struct YamlError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for YamlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for YamlError {}

type Result<T> = std::result::Result<T, YamlError>;

fn err<T>(line: usize, message: impl Into<String>) -> Result<T> {
    Err(YamlError { line, message: message.into() })
}

/// One structural token produced by the line pre-pass.
#[derive(Debug, Clone)]
enum Tok {
    /// `- ` sequence marker at `indent`.
    SeqItem { indent: usize, line: usize },
    /// A `key: value` or bare scalar entry at `indent`.
    Entry { indent: usize, text: String, line: usize },
}

/// Parse an OCIO-flavoured YAML document into a [`Node`].
pub fn parse(src: &str) -> Result<Node> {
    let toks = preprocess(src)?;
    if toks.is_empty() {
        return Ok(Node::Null);
    }
    let mut p = Parser { toks, pos: 0 };
    let first = p.toks[0].clone();
    let indent = match first {
        Tok::SeqItem { indent, .. } | Tok::Entry { indent, .. } => indent,
    };
    let node = p.parse_block(indent)?;
    if p.pos < p.toks.len() {
        let line = match &p.toks[p.pos] {
            Tok::SeqItem { line, .. } | Tok::Entry { line, .. } => *line,
        };
        return err(line, "unexpected content after the document root");
    }
    Ok(node)
}

// ---------------------------------------------------------------------------
// Line pre-pass
// ---------------------------------------------------------------------------

fn indent_of(raw: &str) -> usize {
    raw.len() - raw.trim_start_matches(' ').len()
}

/// Strip a trailing `# comment`, honouring quoted scalars.
fn strip_comment(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == b'\\' && q == b'"' {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'#' && (i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t') {
                    return text[..i].trim_end();
                }
            }
        }
        i += 1;
    }
    text.trim_end()
}

fn is_block_scalar_header(text: &str) -> bool {
    // The indicator must be its own token: `key: |`, `- >`, or a bare `|-`.
    // Checking `ends_with('>')` alone would misread tags such as `!<ColorSpace>`.
    match text.split_whitespace().last() {
        Some(tok) => {
            let tok = tok.trim_end();
            tok == "|" || tok == ">" || tok == "|-" || tok == ">-" || tok == "|+" || tok == ">+"
        }
        None => false,
    }
}

fn preprocess(src: &str) -> Result<Vec<Tok>> {
    let normalized = src.replace("\r\n", "\n").replace('\r', "\n");
    let raw: Vec<&str> = normalized.split('\n').collect();
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0usize;
    while i < raw.len() {
        let line_no = i + 1;
        let line = raw[i];
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        // `---` document marker / `...` end marker.
        if trimmed == "---" || trimmed == "..." || trimmed.starts_with("--- ") {
            i += 1;
            continue;
        }
        let mut indent = indent_of(line);
        let mut text = strip_comment(trimmed).to_string();

        // Capture block scalars before anything else: they consume raw lines.
        if is_block_scalar_header(&text) {
            let indicator = text.split_whitespace().last().unwrap_or("|");
            let folded = indicator.starts_with('>');
            let keep = indicator.ends_with('+');
            let key_part = text
                .trim_end()
                .trim_end_matches(indicator)
                .trim_end()
                .to_string();
            let mut body: Vec<String> = Vec::new();
            let mut j = i + 1;
            while j < raw.len() {
                let l = raw[j];
                if l.trim().is_empty() {
                    body.push(String::new());
                    j += 1;
                    continue;
                }
                if indent_of(l) <= indent {
                    break;
                }
                body.push(l.to_string());
                j += 1;
            }
            // Drop trailing blanks unless `+` was requested.
            if !keep {
                while body.last().map(|s| s.trim().is_empty()).unwrap_or(false) {
                    body.pop();
                }
            }
            let base = body
                .iter()
                .filter(|l| !l.trim().is_empty())
                .map(|l| indent_of(l))
                .min()
                .unwrap_or(0);
            let mut lines: Vec<String> = body
                .iter()
                .map(|l| {
                    if l.len() >= base {
                        l[base..].to_string()
                    } else {
                        String::new()
                    }
                })
                .collect();
            let value = if folded {
                // Folded scalars join lines with spaces, keeping blank-line breaks.
                let mut s = String::new();
                for (k, l) in lines.iter().enumerate() {
                    if k > 0 {
                        if l.is_empty() || lines[k - 1].is_empty() {
                            s.push('\n');
                        } else {
                            s.push(' ');
                        }
                    }
                    s.push_str(l);
                }
                s
            } else {
                lines.push(String::new());
                lines.join("\n")
            };
            let value = value.trim_end_matches('\n').to_string();
            if key_part.trim() == "-" {
                // A block scalar that is a sequence item: `- |`.
                out.push(Tok::SeqItem { indent, line: line_no });
                out.push(Tok::Entry {
                    indent: indent + 2,
                    text: quote_scalar(&value),
                    line: line_no,
                });
            } else if key_part.trim().is_empty() {
                out.push(Tok::Entry { indent, text: quote_scalar(&value), line: line_no });
            } else {
                out.push(Tok::Entry {
                    indent,
                    text: format!("{} {}", key_part.trim_end(), quote_scalar(&value)),
                    line: line_no,
                });
            }
            i = j;
            continue;
        }

        // Expand sequence markers, including nested `- - x`.
        while text == "-" || text.starts_with("- ") {
            out.push(Tok::SeqItem { indent, line: line_no });
            indent += 2;
            text = if text == "-" {
                String::new()
            } else {
                strip_comment(text[2..].trim_start()).to_string()
            };
            if text.is_empty() {
                break;
            }
        }
        if text.is_empty() {
            i += 1;
            continue;
        }
        out.push(Tok::Entry { indent, text, line: line_no });
        i += 1;
    }
    Ok(out)
}

/// Render a string as a double-quoted YAML scalar.
fn quote_scalar(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---------------------------------------------------------------------------
// Structural parser
// ---------------------------------------------------------------------------

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn peek_indent(&self) -> Option<usize> {
        self.peek().map(|t| match t {
            Tok::SeqItem { indent, .. } | Tok::Entry { indent, .. } => *indent,
        })
    }

    /// Parse a nested value: either a block, or a bare inline value such as
    /// the `{}` that OCIO configs use for an empty `environment:`.
    fn parse_child(&mut self, indent: usize) -> Result<Node> {
        if let Some(Tok::Entry { indent: ind, text, line }) = self.peek().cloned() {
            if ind >= indent && split_key(&text).is_none() {
                self.pos += 1;
                return self.parse_inline(&text, line);
            }
        }
        self.parse_block(indent)
    }

    fn parse_block(&mut self, indent: usize) -> Result<Node> {
        match self.peek() {
            Some(Tok::SeqItem { .. }) => self.parse_seq(indent),
            Some(Tok::Entry { .. }) => self.parse_map(indent, None),
            None => Ok(Node::Null),
        }
    }

    fn parse_seq(&mut self, indent: usize) -> Result<Node> {
        let mut items = Vec::new();
        while let Some(Tok::SeqItem { indent: ind, line }) = self.peek().cloned() {
            if ind != indent {
                break;
            }
            self.pos += 1;
            let item = match self.peek().cloned() {
                Some(Tok::Entry { indent: ind2, .. }) if ind2 > indent + 2 => {
                    self.parse_block(ind2)?
                }
                Some(Tok::SeqItem { indent: ind2, .. }) if ind2 > indent => self.parse_block(ind2)?,
                Some(Tok::Entry { indent: ind2, text, line: l2 }) if ind2 == indent + 2 => {
                    // `- key: value` continues as a mapping at indent+2, but
                    // `- !<Tag> {..}` or `- scalar` is an inline value whose
                    // own entry must be consumed before any following block.
                    if split_key(&text).is_some() {
                        self.parse_map(ind2, None)?
                    } else {
                        self.pos += 1;
                        self.parse_inline(&text, l2)?
                    }
                }
                _ => {
                    // `- ` followed by nothing usable.
                    let _ = line;
                    Node::Null
                }
            };
            items.push(item);
        }
        Ok(Node::Seq(items))
    }

    fn parse_map(&mut self, indent: usize, first: Option<(String, Node)>) -> Result<Node> {
        let mut entries: Vec<(String, Node)> = Vec::new();
        if let Some(kv) = first {
            entries.push(kv);
        }
        while let Some(Tok::Entry { indent: ind, text, line }) = self.peek().cloned() {
            if ind != indent {
                if ind < indent {
                    break;
                }
                return err(line, "inconsistent indentation");
            }
            self.pos += 1;
            let (key, rest) = split_key(&text).ok_or_else(|| YamlError {
                line,
                message: format!("expected `key: value`, found `{text}`"),
            })?;
            let value = if rest.trim().is_empty() {
                // Nested block, or null.
                match self.peek_indent() {
                    Some(next) if next > indent => self.parse_child(next)?,
                    _ => Node::Null,
                }
            } else {
                self.parse_inline(&rest, line)?
            };
            entries.push((key, value));
        }
        Ok(Node::Map(entries))
    }

    fn parse_inline(&mut self, text: &str, line: usize) -> Result<Node> {
        let mut cur = Inline { src: text, pos: 0, line, flow: false };
        let node = cur.value()?;
        cur.skip_ws();
        if cur.pos < cur.src.len() {
            return err(line, format!("trailing content after value: `{}`", &cur.src[cur.pos..]));
        }
        // A tag standing alone on the line takes the following block as its body.
        if let Node::Tagged(name, inner) = &node {
            if matches!(**inner, Node::Null) {
                if let Some(next) = self.peek_indent() {
                    if next > 0 {
                        let body = self.parse_block(next)?;
                        return Ok(Node::Tagged(name.clone(), Box::new(body)));
                    }
                }
            }
        }
        Ok(node)
    }
}

/// Split `key: value` at the first top-level colon.
fn split_key(text: &str) -> Option<(String, String)> {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    let mut depth = 0i32;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == b'\\' && q == b'"' {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'{' | b'[' => depth += 1,
                b'}' | b']' => depth -= 1,
                b':' if depth == 0 => {
                    let next_ok = i + 1 >= bytes.len() || bytes[i + 1] == b' ' || bytes[i + 1] == b'\t';
                    if next_ok {
                        let key = unquote(text[..i].trim());
                        let rest = text[i + 1..].trim().to_string();
                        return Some((key, rest));
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    None
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 {
        let bytes = s.as_bytes();
        if (bytes[0] == b'"' && bytes[s.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[s.len() - 1] == b'\'')
        {
            let inner = &s[1..s.len() - 1];
            if bytes[0] == b'"' {
                return unescape(inner);
            }
            return inner.replace("''", "'");
        }
    }
    s.to_string()
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('/') => out.push('/'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Inline (flow) parser
// ---------------------------------------------------------------------------

struct Inline<'a> {
    src: &'a str,
    pos: usize,
    line: usize,
    /// Inside `{..}` or `[..]` a comma or bracket ends a plain scalar; in block
    /// context only the end of the line does.
    flow: bool,
}

impl<'a> Inline<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.rest().chars().next() {
            if c == ' ' || c == '\t' || c == '\n' || c == '\r' {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
    }

    fn value(&mut self) -> Result<Node> {
        self.skip_ws();
        if self.rest().is_empty() {
            return Ok(Node::Null);
        }
        // Tag.
        if self.rest().starts_with("!<") {
            if let Some(end) = self.rest().find('>') {
                let name = self.src[self.pos + 2..self.pos + end].to_string();
                self.pos += end + 1;
                self.skip_ws();
                let inner = if self.rest().is_empty() {
                    Node::Null
                } else {
                    self.value()?
                };
                return Ok(Node::Tagged(name, Box::new(inner)));
            }
        }
        let c = self.rest().chars().next().unwrap();
        match c {
            '{' => self.flow_map(),
            '[' => self.flow_seq(),
            '"' | '\'' => self.quoted(),
            _ => self.plain(),
        }
    }

    fn quoted(&mut self) -> Result<Node> {
        let quote = self.rest().chars().next().unwrap();
        let start = self.pos;
        self.pos += 1;
        let mut out = String::new();
        while let Some(c) = self.rest().chars().next() {
            if c == '\\' && quote == '"' {
                self.pos += 1;
                if let Some(n) = self.rest().chars().next() {
                    out.push('\\');
                    out.push(n);
                    self.pos += n.len_utf8();
                }
                continue;
            }
            if c == quote {
                if quote == '\'' && self.rest()[1..].starts_with('\'') {
                    out.push('\'');
                    self.pos += 2;
                    continue;
                }
                self.pos += 1;
                let text = if quote == '"' { unescape(&out) } else { out };
                return Ok(Node::Str(text));
            }
            out.push(c);
            self.pos += c.len_utf8();
        }
        err(self.line, format!("unterminated string starting at `{}`", &self.src[start..]))
    }

    fn plain(&mut self) -> Result<Node> {
        let start = self.pos;
        let bytes = self.src.as_bytes();
        while self.pos < bytes.len() {
            let c = bytes[self.pos];
            if self.flow && (c == b',' || c == b'}' || c == b']') {
                break;
            }
            self.pos += 1;
        }
        let raw = self.src[start..self.pos].trim();
        Ok(scalar(raw))
    }

    fn flow_seq(&mut self) -> Result<Node> {
        let outer = self.flow;
        self.flow = true;
        self.pos += 1; // '['
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.rest().is_empty() {
                return err(self.line, "unterminated `[` sequence");
            }
            if self.rest().starts_with(']') {
                self.pos += 1;
                break;
            }
            items.push(self.value()?);
            self.skip_ws();
            if self.rest().starts_with(',') {
                self.pos += 1;
            } else if self.rest().starts_with(']') {
                self.pos += 1;
                break;
            } else if self.rest().is_empty() {
                return err(self.line, "unterminated `[` sequence");
            }
        }
        self.flow = outer;
        Ok(Node::Seq(items))
    }

    fn flow_map(&mut self) -> Result<Node> {
        let outer = self.flow;
        self.flow = true;
        self.pos += 1; // '{'
        let mut entries: Vec<(String, Node)> = Vec::new();
        loop {
            self.skip_ws();
            if self.rest().is_empty() {
                return err(self.line, "unterminated `{` mapping");
            }
            if self.rest().starts_with('}') {
                self.pos += 1;
                break;
            }
            // Key: quoted or plain up to `:`.
            let key = if self.rest().starts_with('"') || self.rest().starts_with('\'') {
                match self.quoted()? {
                    Node::Str(s) => s,
                    _ => String::new(),
                }
            } else {
                let start = self.pos;
                while self.pos < self.src.len() {
                    let c = self.src.as_bytes()[self.pos];
                    if c == b':' || c == b',' || c == b'}' {
                        break;
                    }
                    self.pos += 1;
                }
                self.src[start..self.pos].trim().to_string()
            };
            self.skip_ws();
            let value = if self.rest().starts_with(':') {
                self.pos += 1;
                self.value()?
            } else {
                Node::Null
            };
            entries.push((key, value));
            self.skip_ws();
            if self.rest().starts_with(',') {
                self.pos += 1;
            } else if self.rest().starts_with('}') {
                self.pos += 1;
                break;
            } else if self.rest().is_empty() {
                return err(self.line, "unterminated `{` mapping");
            }
        }
        self.flow = outer;
        Ok(Node::Map(entries))
    }
}

/// Classify a plain scalar as null / bool / int / float / string.
fn scalar(raw: &str) -> Node {
    let t = raw.trim();
    if t.is_empty() || t == "~" || t == "null" || t == "Null" || t == "NULL" {
        return Node::Null;
    }
    match t {
        "true" | "True" | "TRUE" => return Node::Bool(true),
        "false" | "False" | "FALSE" => return Node::Bool(false),
        _ => {}
    }
    if let Ok(i) = t.parse::<i64>() {
        return Node::Int(i);
    }
    // Floats may use exponent notation; reject the special YAML words.
    if t.chars().any(|c| c.is_ascii_digit()) {
        if let Ok(f) = t.parse::<f64>() {
            return Node::Float(f);
        }
    }
    Node::Str(unquote(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_maps_and_sequences() {
        let src = "\
ocio_profile_version: 2.5
roles:
  scene_linear: ACEScg
  data: Raw
displays:
  sRGB - Display:
    - !<View> {name: Raw, colorspace: Raw}
    - !<Views> [ACES 2.0 - SDR 100 nits (Rec.709), Un-tone-mapped]
";
        let root = parse(src).unwrap();
        assert_eq!(root.get("ocio_profile_version").unwrap().as_f64(), Some(2.5));
        assert_eq!(root.get("roles").unwrap().get("scene_linear").unwrap().as_str(), Some("ACEScg"));
        let disp = root.get("displays").unwrap().get("sRGB - Display").unwrap();
        let items = disp.as_seq().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].tag(), Some("View"));
        assert_eq!(items[0].get("name").unwrap().as_str(), Some("Raw"));
        let views = items[1].as_seq().unwrap();
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].as_str(), Some("ACES 2.0 - SDR 100 nits (Rec.709)"));
    }

    #[test]
    fn parses_block_scalars() {
        let src = "\
description: |
  first line
  second line
name: after
";
        let root = parse(src).unwrap();
        assert_eq!(root.get("description").unwrap().as_str(), Some("first line\nsecond line"));
        assert_eq!(root.get("name").unwrap().as_str(), Some("after"));
    }

    #[test]
    fn parses_tagged_block_sequence() {
        let src = "\
colorspaces:
  - !<ColorSpace>
    name: ACEScg
    family: ACES
    to_scene_reference: !<MatrixTransform> {matrix: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]}
";
        let root = parse(src).unwrap();
        let cs = &root.get("colorspaces").unwrap().as_seq().unwrap()[0];
        assert_eq!(cs.tag(), Some("ColorSpace"));
        assert_eq!(cs.get("name").unwrap().as_str(), Some("ACEScg"));
        let m = cs.get("to_scene_reference").unwrap();
        assert_eq!(m.tag(), Some("MatrixTransform"));
        assert_eq!(m.get("matrix").unwrap().as_f64_list().unwrap().len(), 16);
    }

    #[test]
    fn strips_comments_but_keeps_hashes_in_quotes() {
        let root = parse("a: 1 # trailing\nb: \"x # y\"\n").unwrap();
        assert_eq!(root.get("a").unwrap().as_f64(), Some(1.0));
        assert_eq!(root.get("b").unwrap().as_str(), Some("x # y"));
    }

    #[test]
    fn rejects_bad_indentation_with_line_number() {
        let e = parse("a:\n  b: 1\n c: 2\n").unwrap_err();
        assert!(e.line >= 2, "unexpected line {}", e.line);
    }
}
