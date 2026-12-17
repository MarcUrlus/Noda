use egui::{Color32, RichText};
use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    types::{PyDict, PyList, PyTuple},
    IntoPyObjectExt,
};
use std::{collections::HashMap, ffi::CString};

use crate::model::{
    ExpressionLanguage, Format, Graph, MaskPoint, Node, NodeId, NodeKind, Param, Project, Value,
    SCENE_CAM_SLOT, SCENE_OBJECT_START, SWITCH_MIN_INPUTS,
};
use crate::ui::theme;

/// Printed parameter precision. Stored values remain full f32.
const VALUE_DECIMALS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind {
    Echo,
    Info,
    Error,
}

pub struct LogLine {
    pub kind: LogKind,
    pub text: String,
}

/// A runtime expression failure with enough context for an artist to act on.
/// Runtime errors no longer disappear into a stored-value fallback: the
/// renderer records them, the inspector editor shows them, and the script
/// console prints the same structured text.
#[derive(Clone, Debug, PartialEq)]
pub struct ExpressionError {
    pub node: String,
    pub param: String,
    pub language: ExpressionLanguage,
    pub expression: String,
    pub frame: f32,
    pub cause: String,
}

impl ExpressionError {
    fn new(ctx: &ExprContext<'_>, param: &Param, cause: impl Into<String>) -> Self {
        let node = ctx
            .graph
            .node(ctx.node)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| format!("node {}", ctx.node));
        Self {
            node,
            param: param.label.clone(),
            language: param.expression_language,
            expression: param.expression.clone().unwrap_or_default(),
            frame: ctx.frame,
            cause: cause.into(),
        }
    }
}

impl std::fmt::Display for ExpressionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} expression error: {}.{} at frame {:.2}: {} | expression: {}",
            self.language.label(),
            self.node,
            self.param,
            self.frame,
            self.cause,
            self.expression
        )
    }
}

impl std::error::Error for ExpressionError {}

fn is_reference_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Replace whole-name references to a renamed node in one expression.
///
/// Native expressions use `Node.param`; Python uses `nodes["Node"]` or
/// `node("Node")`. Both spellings are updated so a canvas rename does not
/// silently leave an expression pointing at the old name. Whole-token
/// matching keeps `Blur1` from also rewriting `Blur10`.
pub fn rename_expression_references(expression: &str, old: &str, new: &str) -> String {
    if old.is_empty() || old == new || expression.is_empty() {
        return expression.to_string();
    }
    let old_bytes = old.as_bytes();
    let mut out = String::with_capacity(expression.len());
    let mut rest = expression;
    let mut first = true;

    while !rest.is_empty() {
        let matched = rest.as_bytes().starts_with(old_bytes);
        let before_ok = first
            || expression
                .as_bytes()
                .get(expression.len() - rest.len() - 1)
                .is_none_or(|b| !is_reference_ident_byte(*b));
        let after_ok = rest
            .as_bytes()
            .get(old_bytes.len())
            .is_none_or(|b| !is_reference_ident_byte(*b));
        if matched && before_ok && after_ok {
            out.push_str(new);
            rest = &rest[old_bytes.len()..];
        } else {
            let ch = rest.chars().next().expect("non-empty string has a char");
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
        first = false;
    }
    out
}

/// What the console did to the project, so the app can keep its own state
/// (current file path, graph framing, ...) in sync.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScriptOutcome {
    pub changed: bool,
    pub new_project: bool,
}

pub struct ScriptState {
    pub input: String,
    pub history: Vec<String>,
    pub hist: usize,
    pub lines: Vec<LogLine>,
    /// Language used by the Script panel and by `expr` commands.
    pub language: ExpressionLanguage,
}

impl Default for ScriptState {
    fn default() -> Self {
        let mut s = ScriptState {
            input: String::new(),
            history: Vec::new(),
            hist: 0,
            lines: Vec::new(),
            language: ExpressionLanguage::Native,
        };
        s.lines.push(LogLine {
            kind: LogKind::Info,
            text: "Noda script — type `help` for the command set.".into(),
        });
        s.lines.push(LogLine {
            kind: LogKind::Echo,
            text: "Merge1 = Merge(Blur1, Ramp1)".into(),
        });
        s.lines.push(LogLine {
            kind: LogKind::Echo,
            text: "set Blur1.radius 24".into(),
        });
        s
    }
}

impl ScriptState {
    pub fn execute(&mut self, line: &str, project: &mut Project) -> ScriptOutcome {
        let line = line.trim().to_string();
        if line.is_empty() {
            return ScriptOutcome::default();
        }
        let is_new = line
            .split_whitespace()
            .next()
            .is_some_and(|c| c.eq_ignore_ascii_case("new"));
        self.history.push(line.clone());
        self.hist = self.history.len();
        self.lines.push(LogLine {
            kind: LogKind::Echo,
            text: format!("> {}", line),
        });
        let mut command = line.splitn(2, char::is_whitespace);
        let word = command.next().unwrap_or("");
        if word.eq_ignore_ascii_case("language") || word.eq_ignore_ascii_case("lang") {
            let arg = command.next().unwrap_or("").trim();
            if arg.is_empty() {
                self.lines.push(LogLine {
                    kind: LogKind::Info,
                    text: format!("script language: {}", self.language.label()),
                });
            } else if let Some(language) = ExpressionLanguage::parse(arg) {
                self.language = language;
                self.lines.push(LogLine {
                    kind: LogKind::Info,
                    text: format!("script language: {}", language.label()),
                });
            } else {
                self.lines.push(LogLine {
                    kind: LogKind::Error,
                    text: "language: expected Native or Python".into(),
                });
            }
            return ScriptOutcome::default();
        }
        let mut changed = false;
        let result = if self.language == ExpressionLanguage::Python && !line.starts_with(":native ") {
            run_python_console(&line, project)
        } else {
            let native_line = line
                .strip_prefix(":native ")
                .unwrap_or(&line)
                .trim_start();
            run(native_line, project, self.language)
        };
        match result {
            Ok((msgs, ch)) => {
                changed = ch;
                for m in msgs {
                    self.lines.push(LogLine {
                        kind: LogKind::Info,
                        text: m,
                    });
                }
            }
            Err(e) => self.lines.push(LogLine {
                kind: LogKind::Error,
                text: e,
            }),
        }
        if self.lines.len() > 400 {
            self.lines.drain(0..100);
        }
        ScriptOutcome {
            changed,
            new_project: is_new && changed,
        }
    }
}

pub fn show(ui: &mut egui::Ui, st: &mut ScriptState, project: &mut Project) -> ScriptOutcome {
    let mut outcome = ScriptOutcome::default();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Script")
                .size(theme::scaled(11.0))
                .strong()
                .color(theme::TEXT),
        );
        ui.label(
            RichText::new("expr, pexpr, set, node, view, print · :native prefix overrides Python mode")
                .size(theme::scaled(9.0))
                .color(theme::TEXT_FAINT),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .selectable_label(st.language == ExpressionLanguage::Python, "Python")
                .on_hover_text("Execute Python with nodes[...] and node(\"Name\") access")
                .clicked()
            {
                st.language = ExpressionLanguage::Python;
            }
            if ui
                .selectable_label(st.language == ExpressionLanguage::Native, "Native")
                .on_hover_text("Use Noda's compact native command language")
                .clicked()
            {
                st.language = ExpressionLanguage::Native;
            }
        });
    });
    ui.separator();

    let h = (ui.available_height() - 26.0).max(40.0);
    egui::ScrollArea::vertical()
        .max_height(h)
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            for l in &st.lines {
                let c = match l.kind {
                    LogKind::Echo => Color32::from_rgb(150, 150, 150),
                    LogKind::Info => theme::GOOD,
                    LogKind::Error => theme::RED,
                };
                ui.label(RichText::new(&l.text).monospace().size(theme::scaled(10.5)).color(c));
            }
        });

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("›")
                .monospace()
                .size(theme::scaled(13.0))
                .color(theme::ACCENT),
        );
        let resp = ui.add(
            egui::TextEdit::singleline(&mut st.input)
                .desired_width(f32::INFINITY)
                .hint_text(if st.language == ExpressionLanguage::Python {
                    "nodes[\"Blur1\"][\"radius\"] = frame * 0.5"
                } else {
                    "Merge1 = Merge(Blur1, Ramp1)"
                })
                .font(egui::TextStyle::Monospace),
        );
        if resp.has_focus() {
            let up = ui.input(|i| i.key_pressed(egui::Key::ArrowUp));
            let down = ui.input(|i| i.key_pressed(egui::Key::ArrowDown));
            if up && !st.history.is_empty() {
                st.hist = st.hist.saturating_sub(1);
                st.input = st.history.get(st.hist).cloned().unwrap_or_default();
            }
            if down && st.hist + 1 < st.history.len() {
                st.hist += 1;
                st.input = st.history.get(st.hist).cloned().unwrap_or_default();
            }
        }
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        if enter && resp.has_focus() {
            let line = st.input.clone();
            st.input.clear();
            let step = st.execute(&line, project);
            outcome.changed |= step.changed;
            outcome.new_project |= step.new_project;
            resp.request_focus();
        }
    });

    outcome
}

// ---------------------------------------------------------------------------
// A tiny compositor expression language
// ---------------------------------------------------------------------------

/// Evaluation scope for a parameter expression. Expressions can read the
/// current frame, the project format and any other node's evaluated parameter.
/// `stack` rejects circular references, including a parameter referring to
/// itself by name. Use `value` or `base` to read the stored, un-driven value.
pub struct ExprContext<'a> {
    pub graph: &'a Graph,
    pub format: &'a Format,
    pub frame: f32,
    pub node: NodeId,
    stack: Vec<(NodeId, String)>,
}

impl<'a> ExprContext<'a> {
    pub fn new(graph: &'a Graph, format: &'a Format, frame: f32, node: NodeId) -> Self {
        Self {
            graph,
            format,
            frame,
            node,
            stack: Vec::new(),
        }
    }

    pub fn fps(&self) -> f32 {
        self.format.fps.abs().max(1e-6)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Op(String),
}

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '"' || c == '\'' {
            let quote = c;
            i += 1;
            let mut s = String::new();
            while i < chars.len() && chars[i] != quote {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                }
                s.push(chars[i]);
                i += 1;
            }
            if i >= chars.len() {
                return Err("unterminated string in expression".into());
            }
            i += 1;
            out.push(Tok::Str(s));
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit()) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            let value = text
                .parse::<f64>()
                .map_err(|_| format!("invalid number '{}'", text))?;
            out.push(Tok::Num(value));
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '.')
            {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            if text.ends_with('.') {
                return Err(format!("incomplete name '{}'", text));
            }
            out.push(Tok::Ident(text));
            continue;
        }
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        if matches!(two.as_str(), "<=" | ">=" | "==" | "!=" | "&&" | "||" | "**") {
            out.push(Tok::Op(two));
            i += 2;
            continue;
        }
        if "+-*/%^(),<>=!".contains(c) {
            out.push(Tok::Op(c.to_string()));
            i += 1;
            continue;
        }
        return Err(format!("unexpected character '{}' in expression", c));
    }
    Ok(out)
}

#[derive(Clone, Debug)]
enum Expr {
    Num(f64),
    Str(String),
    Ident(String),
    Call(String, Vec<Expr>),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
}

struct Parser {
    tokens: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn new(src: &str) -> Result<Self, String> {
        Ok(Self {
            tokens: lex(src)?,
            pos: 0,
        })
    }

    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos)
    }

    fn eat_op(&mut self, op: &str) -> bool {
        if self.peek() == Some(&Tok::Op(op.into())) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse(mut self) -> Result<Expr, String> {
        let expr = self.parse_or()?;
        if self.pos != self.tokens.len() {
            return Err("unexpected trailing token in expression".into());
        }
        Ok(expr)
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_and()?;
        while self.eat_op("||") {
            lhs = Expr::Binary("||".into(), Box::new(lhs), Box::new(self.parse_and()?));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_cmp()?;
        while self.eat_op("&&") {
            lhs = Expr::Binary("&&".into(), Box::new(lhs), Box::new(self.parse_cmp()?));
        }
        Ok(lhs)
    }

    fn parse_cmp(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(s)) if matches!(s.as_str(), "==" | "!=" | "<" | ">" | "<=" | ">=") => s.clone(),
                _ => break,
            };
            self.pos += 1;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_add()?));
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(s)) if s == "+" || s == "-" => s.clone(),
                _ => break,
            };
            self.pos += 1;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_mul()?));
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(s)) if matches!(s.as_str(), "*" | "/" | "%" | "^" | "**") => s.clone(),
                _ => break,
            };
            self.pos += 1;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_unary()?));
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        let op = match self.peek() {
            Some(Tok::Op(s)) if s == "-" || s == "+" || s == "!" => s.clone(),
            _ => return self.parse_primary(),
        };
        self.pos += 1;
        Ok(Expr::Unary(op, Box::new(self.parse_unary()?)))
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        let token = self.peek().cloned().ok_or("incomplete expression")?;
        self.pos += 1;
        match token {
            Tok::Num(n) => Ok(Expr::Num(n)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Ident(name) => {
                if self.eat_op("(") {
                    let mut args = Vec::new();
                    if !self.eat_op(")") {
                        loop {
                            args.push(self.parse_or()?);
                            if self.eat_op(")") {
                                break;
                            }
                            if !self.eat_op(",") {
                                return Err("expected ',' or ')' in function call".into());
                            }
                        }
                    }
                    Ok(Expr::Call(name, args))
                } else {
                    Ok(Expr::Ident(name))
                }
            }
            Tok::Op(s) if s == "(" => {
                let expr = self.parse_or()?;
                if !self.eat_op(")") {
                    return Err("missing ')' in expression".into());
                }
                Ok(expr)
            }
            _ => Err(format!("unexpected token in expression: {:?}", token)),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum ExprValue {
    Num(f64),
    Str(String),
    List(Vec<ExprValue>),
}

impl ExprValue {
    fn number(&self) -> Result<f64, String> {
        match self {
            ExprValue::Num(n) => Ok(*n),
            ExprValue::Str(s) => s
                .parse::<f64>()
                .map_err(|_| format!("'{}' is not a number", s)),
            ExprValue::List(_) => Err("expected a number, got a list".into()),
        }
    }

    fn truth(&self) -> bool {
        match self {
            ExprValue::Num(n) => *n != 0.0,
            ExprValue::Str(s) => !s.is_empty(),
            ExprValue::List(v) => !v.is_empty(),
        }
    }

    fn text(&self) -> String {
        match self {
            ExprValue::Str(s) => s.clone(),
            ExprValue::Num(n) => {
                if n.is_finite() && (n - n.round()).abs() < 1e-9 {
                    format!("{}", n.round() as i64)
                } else {
                    format!("{}", n)
                }
            }
            ExprValue::List(v) => v
                .iter()
                .map(|x| x.text())
                .collect::<Vec<_>>()
                .join(","),
        }
    }
}

fn expr_from_value(v: &Value) -> ExprValue {
    match v {
        Value::Float(n) => ExprValue::Num(*n as f64),
        Value::Int(n) => ExprValue::Num(*n as f64),
        Value::Bool(b) => ExprValue::Num(if *b { 1.0 } else { 0.0 }),
        Value::Enum(e) => ExprValue::Num(*e as f64),
        Value::Color(c) => ExprValue::List(c.iter().map(|n| ExprValue::Num(*n as f64)).collect()),
        Value::Vec2(v) => ExprValue::List(v.iter().map(|n| ExprValue::Num(*n as f64)).collect()),
        Value::Text(t) => ExprValue::Str(t.clone()),
        Value::Points(p) => ExprValue::List(
            p.iter()
                .map(|pt| ExprValue::List(vec![
                    ExprValue::Num(pt.pos[0] as f64),
                    ExprValue::Num(pt.pos[1] as f64),
                    ExprValue::Num(pt.falloff as f64),
                ]))
                .collect(),
        ),
    }
}

fn flatten_numbers(v: &ExprValue, out: &mut Vec<f32>) -> Result<(), String> {
    match v {
        ExprValue::Num(n) => out.push(*n as f32),
        ExprValue::List(items) => {
            for item in items {
                flatten_numbers(item, out)?;
            }
        }
        ExprValue::Str(s) => {
            let n = s
                .parse::<f32>()
                .map_err(|_| format!("'{}' is not a number", s))?;
            out.push(n);
        }
    }
    Ok(())
}

fn coerce(v: ExprValue, template: &Value) -> Result<Value, String> {
    Ok(match template {
        Value::Float(_) => Value::Float(v.number()? as f32),
        Value::Int(_) => Value::Int(v.number()?.round() as i32),
        Value::Bool(_) => Value::Bool(v.truth()),
        Value::Enum(_) => Value::Enum(v.number()?.round().max(0.0) as usize),
        Value::Text(_) => Value::Text(v.text()),
        Value::Vec2(_) => {
            let mut n = Vec::new();
            flatten_numbers(&v, &mut n)?;
            if n.len() < 2 {
                return Err("a Vec2 expression needs x,y".into());
            }
            Value::Vec2([n[0], n[1]])
        }
        Value::Color(_) => {
            let mut n = Vec::new();
            flatten_numbers(&v, &mut n)?;
            if n.is_empty() {
                return Err("a colour expression needs r,g,b".into());
            }
            let (r, g, b) = if n.len() >= 3 {
                (n[0], n[1], n[2])
            } else {
                (n[0], n[0], n[0])
            };
            Value::Color([r, g, b, *n.get(3).unwrap_or(&1.0)])
        }
        Value::Points(_) => Value::Points(match &v {
            ExprValue::Str(s) => serde_json::from_str::<Vec<MaskPoint>>(s)
                .map_err(|e| format!("point expression JSON: {}", e))?,
            ExprValue::List(items) => {
                let as_point = |value: &ExprValue| -> Result<MaskPoint, String> {
                    let mut n = Vec::new();
                    flatten_numbers(value, &mut n)?;
                    if n.len() < 2 {
                        return Err("point() needs x,y[,feather]".into());
                    }
                    Ok(MaskPoint::new(
                        [n[0], n[1]],
                        *n.get(2).unwrap_or(&0.0),
                    ))
                };
                if items.iter().all(|item| matches!(item, ExprValue::List(_))) {
                    items.iter().map(as_point).collect::<Result<Vec<_>, _>>()?
                } else {
                    vec![as_point(&v)?]
                }
            }
            ExprValue::Num(_) => return Err("a point expression needs point(x,y)".into()),
        }),
    })
}

fn eval_ident(name: &str, base: &Value, ctx: &mut ExprContext<'_>) -> Result<ExprValue, String> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "frame" => return Ok(ExprValue::Num(ctx.frame as f64)),
        "time" => return Ok(ExprValue::Num(ctx.frame as f64 / ctx.fps() as f64)),
        "fps" => return Ok(ExprValue::Num(ctx.format.fps as f64)),
        "width" => return Ok(ExprValue::Num(ctx.format.width as f64)),
        "height" => return Ok(ExprValue::Num(ctx.format.height as f64)),
        "start" => return Ok(ExprValue::Num(ctx.format.start as f64)),
        "end" => return Ok(ExprValue::Num(ctx.format.end as f64)),
        "value" | "base" => return Ok(expr_from_value(base)),
        _ => {}
    }
    let key = lower
        .strip_prefix("thisnode.")
        .or_else(|| lower.strip_prefix("this."));
    if key.is_some() {
        return eval_named_param(ctx.node, key.unwrap(), ctx);
    }
    let (node_name, key) = name
        .split_once('.')
        .ok_or_else(|| format!("unknown expression name '{}'", name))?;
    let id = ctx
        .graph
        .by_name(node_name)
        .map(|n| n.id)
        .ok_or_else(|| format!("no node named '{}'", node_name))?;
    eval_named_param(id, key, ctx)
}

fn eval_named_param(
    node_id: NodeId,
    key: &str,
    ctx: &mut ExprContext<'_>,
) -> Result<ExprValue, String> {
    let node = ctx
        .graph
        .node(node_id)
        .ok_or_else(|| "expression references a missing node".to_string())?;
    let param = node
        .param(key)
        .ok_or_else(|| format!("no parameter '{}.{}'", node.name, key))?;
    Ok(expr_from_value(&eval_param_value(param, node_id, ctx)?))
}

// Effect Craft uses deterministic, property-seeded noise for `wiggle` and
// keyframe-derived ranges for its `loopIn` / `loopOut` helpers. These small
// equivalents keep the same conventions without needing a JavaScript runtime.
fn hash64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn mix64(parts: &[u64]) -> u64 {
    parts
        .iter()
        .fold(0x2545_f491_4f6c_dd1d, |h, p| hash64(h ^ hash64(*p)))
}

fn noise_lattice(seed: u64, i: i64) -> f64 {
    ((hash64(seed ^ hash64(i as u64)) >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
}

fn noise1(seed: u64, x: f64) -> f64 {
    if !x.is_finite() {
        return 0.0;
    }
    let x = x.clamp(-1.0e6, 1.0e6);
    let i_f = x.floor();
    let u = x - i_f;
    let fade = u * u * u * (u * (u * 6.0 - 15.0) + 10.0);
    let i = i_f as i64;
    let a = noise_lattice(seed, i);
    let b = noise_lattice(seed, i.wrapping_add(1));
    a + (b - a) * fade
}

fn wiggle_offsets(
    seed: u64,
    dims: usize,
    freq: f64,
    amp: f64,
    octaves: f64,
    amp_mult: f64,
    t: f64,
) -> Vec<f64> {
    let octaves = if octaves.is_finite() {
        octaves.clamp(1.0, 16.0) as usize
    } else {
        1
    };
    // A 16x16 GridWarp mesh has 256*3 = 768 numeric leaves. The old 64-channel
    // cap left every point after the first ~21 completely static, which made
    // wiggle look like it was applied to only one selected point.
    (0..dims.min(2048))
        .map(|dim| {
            let mut amplitude = amp;
            let mut frequency = freq;
            let mut sum = 0.0;
            for octave in 0..octaves {
                let octave_seed = mix64(&[seed, dim as u64, octave as u64]);
                let phase = ((hash64(octave_seed) >> 11) as f64 / (1u64 << 53) as f64) * 1000.0;
                sum += amplitude
                    * noise1(
                        octave_seed,
                        frequency * t + phase,
                    );
                amplitude *= amp_mult;
                frequency *= 2.0;
            }
            sum
        })
        .collect()
}

/// Wiggle a control mesh without turning it into a saw blade.
///
/// The generic `wiggle()` gives every numeric leaf its own independent noise
/// stream. On a `Value::Points` mesh that means adjacent grid points jump in
/// opposite directions, cells overlap, and the GridWarp inverse solve starts
/// sampling unrelated parts of the plate — the "explosion" artists see even at
/// the smallest preset. Here every point samples the same temporal noise at a
/// grid-shifted time, so the mesh bends as a surface. Falloff is left alone.
fn wiggle_point_offsets(
    seed: u64,
    count: usize,
    cols: usize,
    freq: f64,
    amp: f64,
    octaves: f64,
    amp_mult: f64,
    t: f64,
) -> Vec<f64> {
    let cols = cols.max(1);
    let limit = amp.abs();
    let mut out = Vec::with_capacity(count.saturating_mul(3));
    for index in 0..count {
        let gx = (index % cols) as f64;
        let gy = (index / cols) as f64;
        let x = wiggle_offsets(
            mix64(&[seed, 0x3f1a]),
            1,
            freq,
            amp,
            octaves,
            amp_mult,
            t + gx * 0.37 + gy * 0.11,
        )[0]
        .clamp(-limit, limit);
        let y = wiggle_offsets(
            mix64(&[seed, 0x7cd2]),
            1,
            freq,
            amp,
            octaves,
            amp_mult,
            t + gx * 0.17 + gy * 0.29,
        )[0]
        .clamp(-limit, limit);
        out.extend_from_slice(&[x, y, 0.0]);
    }
    out
}

fn expression_seed(ctx: &ExprContext<'_>, param: &Param) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in ctx.node.to_le_bytes() {
        hash = (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
    }
    for byte in param.key.as_bytes() {
        hash = (hash ^ *byte as u64).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn numeric_leaves(value: &Value) -> usize {
    match value {
        Value::Color(c) => c.len(),
        Value::Vec2(v) => v.len(),
        Value::Points(points) => points.len() * 3,
        _ => 1,
    }
}

/// Normalised point meshes must not receive pixel-sized wiggle amounts. The
/// generated GridWarp preset divides its pixel control by the image size, but
/// a hand-typed `wiggle(3, 10, ...)` is still clamped here so a typo cannot
/// produce degenerate triangles and stall the renderer.
fn bounded_wiggle_amplitude(param: &Param, amp: f64) -> f64 {
    if !amp.is_finite() {
        return 0.0;
    }
    let normalised = matches!(param.value, Value::Points(_))
        || (matches!(param.value, Value::Vec2(_)) && param.max - param.min <= 2.0);
    if normalised {
        amp.clamp(-0.1, 0.1)
    } else {
        amp
    }
}

fn add_offsets(value: ExprValue, offsets: &[f64]) -> ExprValue {
    fn add_to(value: ExprValue, offsets: &[f64], index: &mut usize) -> ExprValue {
        match value {
            ExprValue::Num(n) => {
                let offset = offsets.get(*index).copied().unwrap_or(0.0);
                *index += 1;
                ExprValue::Num(n + offset)
            }
            ExprValue::List(items) => ExprValue::List(
                items
                    .into_iter()
                    .map(|item| add_to(item, offsets, index))
                    .collect(),
            ),
            ExprValue::Str(s) => ExprValue::Str(s),
        }
    }
    let mut index = 0;
    add_to(value, offsets, &mut index)
}

fn expr_zip(
    a: ExprValue,
    b: ExprValue,
    op: impl Fn(f64, f64) -> f64 + Copy,
) -> Result<ExprValue, String> {
    Ok(match (a, b) {
        (ExprValue::Num(x), ExprValue::Num(y)) => ExprValue::Num(op(x, y)),
        (ExprValue::List(xs), ExprValue::List(ys)) if xs.len() == ys.len() => ExprValue::List(
            xs.into_iter()
                .zip(ys)
                .map(|(x, y)| expr_zip(x, y, op))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        (ExprValue::List(xs), ExprValue::Num(y)) => ExprValue::List(
            xs.into_iter()
                .map(|x| expr_zip(x, ExprValue::Num(y), op))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        (ExprValue::Num(x), ExprValue::List(ys)) => ExprValue::List(
            ys.into_iter()
                .map(|y| expr_zip(ExprValue::Num(x), y, op))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        _ => return Err("loop expression cannot combine these value types".into()),
    })
}

fn expr_scale(value: ExprValue, factor: f64) -> Result<ExprValue, String> {
    expr_zip(value, ExprValue::Num(factor), |a, b| a * b)
}

fn loop_mode(raw: &str) -> String {
    raw.to_ascii_lowercase()
        .replace('-', "")
        .replace('_', "")
}

fn loop_bounds(
    param: &Param,
    ctx: &ExprContext<'_>,
    out: bool,
    num_keyframes: f64,
    duration_seconds: Option<f64>,
) -> Result<(f64, f64), String> {
    let keys = &param.keys;
    if keys.len() < 2 {
        return Ok((ctx.format.start as f64, ctx.format.end as f64));
    }
    let first = keys.first().unwrap().frame as f64;
    let last = keys.last().unwrap().frame as f64;
    let count = keys.len();
    if out {
        let duration = duration_seconds
            .filter(|d| *d > 0.0)
            .map(|d| d * ctx.fps() as f64);
        let start = if let Some(duration) = duration {
            last - duration
        } else if num_keyframes > 0.0 && count > 1 {
            let n = (num_keyframes as usize).min(count - 1);
            keys[count - 1 - n].frame as f64
        } else {
            first
        };
        Ok((start, last))
    } else {
        let duration = duration_seconds
            .filter(|d| *d > 0.0)
            .map(|d| d * ctx.fps() as f64);
        let end = if let Some(duration) = duration {
            first + duration
        } else if num_keyframes > 0.0 {
            let n = (num_keyframes as usize).min(count - 1);
            keys[n].frame as f64
        } else {
            last
        };
        Ok((first, end))
    }
}

fn loop_value(
    mode: &str,
    param: &Param,
    ctx: &ExprContext<'_>,
    out: bool,
    num_keyframes: f64,
    duration_seconds: Option<f64>,
) -> Result<ExprValue, String> {
    let t = ctx.frame as f64;
    let base = || expr_from_value(&param.value_at(ctx.frame));
    let (start, end) = loop_bounds(param, ctx, out, num_keyframes, duration_seconds)?;
    if (out && t <= end) || (!out && t >= start) {
        return Ok(base());
    }
    let mode = loop_mode(mode);
    let sample = |frame: f64| expr_from_value(&param.value_at(frame as f32));
    let h = 0.001_f64;

    if mode == "continue" {
        if out {
            let last = sample(end);
            let slope = expr_zip(last.clone(), sample(end - h), |a, b| (a - b) / h)?;
            return expr_zip(last, expr_scale(slope, t - end)?, |a, b| a + b);
        }
        let first = sample(start);
        let slope = expr_zip(sample(start + h), first.clone(), |a, b| (a - b) / h)?;
        return expr_zip(first, expr_scale(slope, t - start)?, |a, b| a + b);
    }

    let span = end - start;
    if span <= 0.0 {
        return Ok(base());
    }
    let phase = (t - start).rem_euclid(span);
    match mode.as_str() {
        "pingpong" | "pingpongloop" => {
            if out {
                let cycle = ((t - start) / span).floor() as i64;
                let frame = if cycle.rem_euclid(2) == 1 {
                    end - phase
                } else {
                    start + phase
                };
                Ok(sample(frame))
            } else {
                let cycle = ((end - t) / span).floor() as i64;
                let back = (start - t).rem_euclid(span);
                let frame = if cycle.rem_euclid(2) == 1 {
                    start + back
                } else {
                    end - back
                };
                Ok(sample(frame))
            }
        }
        "offset" => {
            let cycle = ((t - start) / span).floor() as f64;
            let delta = expr_zip(sample(end), sample(start), |a, b| a - b)?;
            expr_zip(sample(start + phase), expr_scale(delta, cycle)?, |a, b| a + b)
        }
        _ => Ok(sample(start + phase)),
    }
}

fn call(
    name: &str,
    args: &[ExprValue],
    param: &Param,
    ctx: &mut ExprContext<'_>,
) -> Result<ExprValue, String> {
    let nums = || -> Result<Vec<f64>, String> { args.iter().map(|v| v.number()).collect() };
    let one = || -> Result<f64, String> {
        nums().and_then(|v| {
            v.first()
                .copied()
                .ok_or_else(|| format!("{}() needs an argument", name))
        })
    };
    Ok(match name.to_ascii_lowercase().as_str() {
        "time" => ExprValue::Num(ctx.frame as f64 / ctx.fps() as f64),
        "sin" => ExprValue::Num(one()?.sin()),
        "cos" => ExprValue::Num(one()?.cos()),
        "tan" => ExprValue::Num(one()?.tan()),
        "abs" => ExprValue::Num(one()?.abs()),
        "sqrt" => ExprValue::Num(one()?.max(0.0).sqrt()),
        "floor" => ExprValue::Num(one()?.floor()),
        "ceil" => ExprValue::Num(one()?.ceil()),
        "round" => ExprValue::Num(one()?.round()),
        "min" => ExprValue::Num(nums()?.into_iter().fold(f64::INFINITY, f64::min)),
        "max" => ExprValue::Num(nums()?.into_iter().fold(f64::NEG_INFINITY, f64::max)),
        "pow" => {
            let n = nums()?;
            ExprValue::Num(n.first().copied().unwrap_or(0.0).powf(n.get(1).copied().unwrap_or(0.0)))
        }
        "clamp" => {
            let n = nums()?;
            let x = n.first().copied().unwrap_or(0.0);
            ExprValue::Num(
                x.max(n.get(1).copied().unwrap_or(0.0))
                    .min(n.get(2).copied().unwrap_or(1.0)),
            )
        }
        "lerp" => {
            let n = nums()?;
            let a = n.first().copied().unwrap_or(0.0);
            let b = n.get(1).copied().unwrap_or(0.0);
            let t = n.get(2).copied().unwrap_or(0.0);
            ExprValue::Num(a + (b - a) * t)
        }
        "if" => {
            if args.len() < 3 {
                return Err("if(condition, true, false) needs three arguments".into());
            }
            if args[0].truth() {
                args[1].clone()
            } else {
                args[2].clone()
            }
        }
        "vec" => ExprValue::List(nums()?.into_iter().take(2).map(ExprValue::Num).collect()),
        "rgb" => {
            let mut n = nums()?;
            while n.len() < 4 {
                n.push(1.0);
            }
            ExprValue::List(n.into_iter().take(4).map(ExprValue::Num).collect())
        }
        "point" => {
            let n = nums()?;
            let x = n.first().copied().unwrap_or(0.5);
            let y = n.get(1).copied().unwrap_or(0.5);
            let f = n.get(2).copied().unwrap_or(0.0);
            ExprValue::List(vec![
                ExprValue::Num(x),
                ExprValue::Num(y),
                ExprValue::Num(f),
            ])
        }
        "wiggle" => {
            let n = nums()?;
            let freq = n.first().copied().unwrap_or(1.0);
            let amp = bounded_wiggle_amplitude(
                param,
                n.get(1).copied().unwrap_or(10.0),
            );
            let octaves = n.get(2).copied().unwrap_or(1.0);
            let amp_mult = n.get(3).copied().unwrap_or(0.5);
            let t = n
                .get(4)
                .copied()
                .unwrap_or(ctx.frame as f64 / ctx.fps() as f64);
            let seed = n
                .get(5)
                .map(|v| *v as u64)
                .unwrap_or_else(|| expression_seed(ctx, param));
            let offsets = if let Value::Points(points) = &param.value {
                let cols = ctx
                    .graph
                    .node(ctx.node)
                    .and_then(|node| node.param("columns"))
                    .map(|p| p.value.as_f32().round().max(2.0) as usize)
                    .unwrap_or_else(|| points.len().max(1));
                wiggle_point_offsets(
                    seed,
                    points.len(),
                    cols,
                    freq,
                    amp,
                    octaves,
                    amp_mult,
                    t,
                )
            } else {
                wiggle_offsets(
                    seed,
                    numeric_leaves(&param.value).max(1),
                    freq,
                    amp,
                    octaves,
                    amp_mult,
                    t,
                )
            };
            add_offsets(expr_from_value(&param.value_at(ctx.frame)), &offsets)
        }
        "loopout" => {
            let mode = args.first().map(|v| v.text()).unwrap_or_else(|| "cycle".into());
            let count = if args.len() > 1 {
                args[1].number()?
            } else {
                0.0
            };
            loop_value(&mode, param, ctx, true, count, None)?
        }
        "loopin" => {
            let mode = args.first().map(|v| v.text()).unwrap_or_else(|| "cycle".into());
            let count = if args.len() > 1 {
                args[1].number()?
            } else {
                0.0
            };
            loop_value(&mode, param, ctx, false, count, None)?
        }
        "loopoutduration" => {
            let mode = args.first().map(|v| v.text()).unwrap_or_else(|| "cycle".into());
            let duration = if args.len() > 1 {
                Some(args[1].number()?)
            } else {
                None
            };
            loop_value(&mode, param, ctx, true, 0.0, duration)?
        }
        "loopinduration" => {
            let mode = args.first().map(|v| v.text()).unwrap_or_else(|| "cycle".into());
            let duration = if args.len() > 1 {
                Some(args[1].number()?)
            } else {
                None
            };
            loop_value(&mode, param, ctx, false, 0.0, duration)?
        }
        other => return Err(format!("unknown expression function '{}'", other)),
    })
}

fn eval_expr(
    expr: &Expr,
    param: &Param,
    ctx: &mut ExprContext<'_>,
) -> Result<ExprValue, String> {
    let base = &param.value;
    Ok(match expr {
        Expr::Num(n) => ExprValue::Num(*n),
        Expr::Str(s) => ExprValue::Str(s.clone()),
        Expr::Ident(name) => eval_ident(name, base, ctx)?,
        Expr::Call(name, args) => {
            let mut values = Vec::new();
            for arg in args {
                values.push(eval_expr(arg, param, ctx)?);
            }
            call(name, &values, param, ctx)?
        }
        Expr::Unary(op, value) => {
            let v = eval_expr(value, param, ctx)?;
            match op.as_str() {
                "-" => ExprValue::Num(-v.number()?),
                "+" => ExprValue::Num(v.number()?),
                "!" => ExprValue::Num(if v.truth() { 0.0 } else { 1.0 }),
                _ => return Err(format!("unknown unary operator '{}'", op)),
            }
        }
        Expr::Binary(op, lhs, rhs) => {
            // Short-circuit logical operators so invalid branches do not fail.
            if op == "&&" || op == "||" {
                let a = eval_expr(lhs, param, ctx)?.truth();
                if op == "&&" && !a {
                    ExprValue::Num(0.0)
                } else if op == "||" && a {
                    ExprValue::Num(1.0)
                } else {
                    ExprValue::Num(if eval_expr(rhs, param, ctx)?.truth() { 1.0 } else { 0.0 })
                }
            } else {
                let a = eval_expr(lhs, param, ctx)?;
                let b = eval_expr(rhs, param, ctx)?;
                match op.as_str() {
                    "+" => match (&a, &b) {
                        (ExprValue::Str(_), _) | (_, ExprValue::Str(_)) => {
                            ExprValue::Str(format!("{}{}", a.text(), b.text()))
                        }
                        _ => ExprValue::Num(a.number()? + b.number()?),
                    },
                    "-" => ExprValue::Num(a.number()? - b.number()?),
                    "*" => ExprValue::Num(a.number()? * b.number()?),
                    "/" => ExprValue::Num(a.number()? / b.number()?),
                    "%" => ExprValue::Num(a.number()? % b.number()?),
                    "^" | "**" => ExprValue::Num(a.number()?.powf(b.number()?)),
                    "==" => ExprValue::Num(if a == b { 1.0 } else { 0.0 }),
                    "!=" => ExprValue::Num(if a != b { 1.0 } else { 0.0 }),
                    ">" | ">=" | "<" | "<=" => {
                        let x = a.number()?;
                        let y = b.number()?;
                        let yes = match op.as_str() {
                            ">" => x > y,
                            ">=" => x >= y,
                            "<" => x < y,
                            _ => x <= y,
                        };
                        ExprValue::Num(if yes { 1.0 } else { 0.0 })
                    }
                    _ => return Err(format!("unknown operator '{}'", op)),
                }
            }
        }
    })
}

fn split_top_level(src: &str, sep: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, c) in src.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if c == sep && depth == 0 => {
                parts.push(src[start..i].trim().to_string());
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(src[start..].trim().to_string());
    parts
}

/// Evaluate a parameter expression and convert the result to the parameter's
/// declared type. A top-level comma list builds vectors, colours and points.
/// Failures carry node, parameter, language and expression context.
pub fn eval_param_value_detailed(
    param: &Param,
    node_id: NodeId,
    ctx: &mut ExprContext<'_>,
) -> Result<Value, ExpressionError> {
    let Some(expr) = param.expression.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Ok(param.value_at(ctx.frame));
    };
    let guard = (node_id, param.key.clone());
    if ctx.stack.contains(&guard) {
        return Err(ExpressionError::new(
            ctx,
            param,
            format!("expression cycle at {}", param.key),
        ));
    }
    ctx.stack.push(guard);
    let result = match param.expression_language {
        ExpressionLanguage::Native => eval_native_expression(param, expr, ctx),
        ExpressionLanguage::Python => eval_python_expression(param, expr, ctx),
    };
    ctx.stack.pop();
    result.map_err(|cause| ExpressionError::new(ctx, param, cause))
}

/// Backward-compatible string form used by console commands and callers that
/// do not need the structured error. The text itself is fully contextual.
pub fn eval_param_value(
    param: &Param,
    node_id: NodeId,
    ctx: &mut ExprContext<'_>,
) -> Result<Value, String> {
    eval_param_value_detailed(param, node_id, ctx).map_err(|e| e.to_string())
}

fn eval_native_expression(
    param: &Param,
    expr: &str,
    ctx: &mut ExprContext<'_>,
) -> Result<Value, String> {
    let parts = split_top_level(expr, ',');
    let mut values = Vec::new();
    for part in parts {
        let ast = Parser::new(&part)?.parse()?;
        values.push(eval_expr(&ast, param, ctx)?);
    }
    let value = if values.len() == 1 {
        values.remove(0)
    } else {
        ExprValue::List(values)
    };
    coerce(value, &param.value)
}

// ---------------------------------------------------------------------------
// Python expression and console bridge
// ---------------------------------------------------------------------------

fn py_error(error: PyErr) -> String {
    Python::attach(|py| {
        let type_name = error
            .get_type(py)
            .name()
            .and_then(|name| name.extract::<String>())
            .unwrap_or_else(|_| "PythonError".to_string());
        format!("{}: {}", type_name, error)
    })
}

fn py_cstring(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| "Python code contains a null byte".to_string())
}

fn value_to_py<'py>(py: Python<'py>, value: &Value) -> PyResult<Bound<'py, PyAny>> {
    Ok(match value {
        Value::Float(v) => (*v as f64).into_bound_py_any(py)?,
        Value::Int(v) => (*v as i64).into_bound_py_any(py)?,
        Value::Bool(v) => (*v).into_bound_py_any(py)?,
        Value::Enum(v) => (*v as u64).into_bound_py_any(py)?,
        Value::Text(v) => v.as_str().into_bound_py_any(py)?,
        Value::Color(c) => {
            let tuple = PyTuple::new(py, c.iter().map(|v| *v as f64))?;
            tuple.into_any()
        }
        Value::Vec2(v) => {
            let tuple = PyTuple::new(py, v.iter().map(|n| *n as f64))?;
            tuple.into_any()
        }
        Value::Points(points) => {
            let mut rows = Vec::with_capacity(points.len());
            for point in points {
                rows.push(PyTuple::new(
                    py,
                    [
                        point.pos[0] as f64,
                        point.pos[1] as f64,
                        point.falloff as f64,
                    ],
                )?);
            }
            PyList::new(py, rows)?.into_any()
        }
    })
}

/// A read-only Python view of one parameter. It lets Python's `loopOut` and
/// friends sample the same stored keyframes that the native helpers use,
/// without exposing mutable project state to a script.
#[pyclass]
struct NodaKeyParam {
    param: Param,
}

#[pymethods]
impl NodaKeyParam {
    fn value_at<'py>(&self, py: Python<'py>, frame: f64) -> PyResult<Bound<'py, PyAny>> {
        value_to_py(py, &self.param.value_at(frame as f32))
            .map_err(PyValueError::new_err)
    }

    fn key_frames(&self) -> Vec<f64> {
        self.param
            .keys
            .iter()
            .map(|key| key.frame as f64)
            .collect()
    }
}

/// Python mirrors of the native preset helpers. They are installed into every
/// script and expression scope so the same snippets work in both languages.
/// The `_noda_` helper names are internal and never shown to artists.
const PY_EXPR_PRELUDE: &str = r#"
import math as _noda_math

def _noda_map2(a, b, op):
    if isinstance(a, (tuple, list)) and isinstance(b, (tuple, list)):
        return tuple(_noda_map2(x, y, op) for x, y in zip(a, b))
    if isinstance(a, (tuple, list)):
        return tuple(_noda_map2(x, b, op) for x in a)
    if isinstance(b, (tuple, list)):
        return tuple(_noda_map2(a, y, op) for y in b)
    return op(a, b)

def _noda_add(a, b): return _noda_map2(a, b, lambda x, y: x + y)
def _noda_sub(a, b): return _noda_map2(a, b, lambda x, y: x - y)
def _noda_scale(a, k): return _noda_map2(a, k, lambda x, y: x * y)

def _noda_offsets(v, values):
    if isinstance(v, (tuple, list)):
        return tuple(_noda_offsets(item, values) for item in v)
    value = next(values, 0.0)
    return v + value

def _noda_noise(seed, x):
    return (
        _noda_math.sin(x + seed * 1.7)
        + _noda_math.sin((x + seed * 2.3) * 2.13 + 1.7)
        + _noda_math.sin((x + seed * 3.1) * 4.31 + 0.6)
    ) / 3.0

def _noda_param():
    return globals().get('_thisparam')

def _noda_sample(t):
    param = _noda_param()
    return param.value_at(t) if param is not None else value

def _noda_key_times():
    param = _noda_param()
    if param is None:
        return [float(start), float(end)]
    return list(param.key_frames())

def wiggle(freq, amp, octaves=1, amp_mult=0.5, t=None, seed=None):
    if t is None:
        t = time
    if seed is None:
        seed = globals().get('_noda_seed', 0)
    octaves = max(1, min(16, int(octaves)))
    point_mesh = (
        isinstance(value, (tuple, list))
        and len(value) > 0
        and all(isinstance(row, (tuple, list)) and len(row) >= 2 for row in value)
    )
    if point_mesh:
        # GridWarp points are row-major. A shifted noise lookup per grid index
        # keeps neighbouring points moving together; independent per-leaf noise
        # folds the mesh and looks like the image exploding.
        out = []
        for index, row in enumerate(value):
            gx = index % 8
            gy = index // 8
            moved = []
            for component, v in enumerate(row):
                if component >= 2:
                    moved.append(v)
                    continue
                total, amp_now, freq_now = 0.0, amp, freq
                shift = gx * (0.37 if component == 0 else 0.17) + gy * (0.11 if component == 0 else 0.29)
                for octave in range(octaves):
                    phase = (seed + component * 1.31 + octave * 2.17) * 7.17
                    total += amp_now * _noda_noise(phase, freq_now * t + shift)
                    amp_now *= amp_mult
                    freq_now *= 2.0
                total = max(-abs(amp), min(abs(amp), total))
                moved.append(v + total)
            out.append(tuple(moved))
        return tuple(out)
    def build(v, dim):
        if isinstance(v, (tuple, list)):
            out = []
            for item in v:
                built = build(item, dim)
                out.append(built[0])
                dim = built[1]
            return tuple(out), dim
        total, amp_now, freq_now = 0.0, amp, freq
        for octave in range(octaves):
            phase = (seed + dim * 1.31 + octave * 2.17) * 7.17
            total += amp_now * _noda_noise(phase, freq_now * t)
            amp_now *= amp_mult
            freq_now *= 2.0
        return v + total, dim + 1
    result, _ = build(value, 0)
    return result

def _noda_loop(out, mode, count=0, duration=None):
    mode = str(mode).lower().replace('-', '').replace('_', '')
    times = _noda_key_times()
    if len(times) < 2:
        return value
    first, last = float(times[0]), float(times[-1])
    t = float(frame)
    if duration is not None and float(duration) > 0:
        span_seconds = float(duration)
        if out:
            start, end = last - span_seconds * fps, last
        else:
            start, end = first, first + span_seconds * fps
    elif count and int(count) > 0:
        n = int(count)
        if out:
            start, end = float(times[max(0, len(times) - 1 - min(n, len(times) - 1))]), last
        else:
            start, end = first, float(times[min(n, len(times) - 1)])
    else:
        start, end = first, last
    base = value
    if (out and t <= end) or (not out and t >= start):
        return base
    if mode == 'continue':
        h = 0.001
        if out:
            tip = _noda_sample(end)
            return _noda_add(tip, _noda_scale(_noda_sub(tip, _noda_sample(end - h)), (t - end) / h))
        head = _noda_sample(start)
        return _noda_add(head, _noda_scale(_noda_sub(_noda_sample(start + h), head), (t - start) / h))
    span = end - start
    if span <= 0:
        return base
    phase = (t - start) % span
    cycle = int(_noda_math.floor((t - start) / span))
    if mode == 'pingpong':
        if out:
            at = end - phase if cycle % 2 else start + phase
        else:
            back = (start - t) % span
            back_cycle = int(_noda_math.floor((end - t) / span))
            at = start + back if back_cycle % 2 else end - back
        return _noda_sample(at)
    if mode == 'offset':
        delta = _noda_sub(_noda_sample(end), _noda_sample(start))
        return _noda_add(_noda_sample(start + phase), _noda_scale(delta, cycle))
    return _noda_sample(start + phase)

def loopOut(mode='cycle', numKeyframes=0):
    return _noda_loop(True, mode, numKeyframes)

def loopIn(mode='cycle', numKeyframes=0):
    return _noda_loop(False, mode, numKeyframes)

def loopOutDuration(mode='cycle', duration=0):
    return _noda_loop(True, mode, 0, duration)

def loopInDuration(mode='cycle', duration=0):
    return _noda_loop(False, mode, 0, duration)
"#;

fn install_python_helpers<'py>(
    py: Python<'py>,
    globals: &Bound<'py, PyDict>,
) -> PyResult<()> {
    py.run(
        &py_cstring(PY_EXPR_PRELUDE).map_err(PyValueError::new_err)?,
        Some(globals),
        Some(globals),
    )
}

fn py_to_expr_value(value: &Bound<'_, PyAny>) -> Result<ExprValue, String> {
    if value.is_none() {
        return Ok(ExprValue::Str(String::new()));
    }
    if let Ok(v) = value.extract::<bool>() {
        return Ok(ExprValue::Num(if v { 1.0 } else { 0.0 }));
    }
    if let Ok(v) = value.extract::<i64>() {
        return Ok(ExprValue::Num(v as f64));
    }
    if let Ok(v) = value.extract::<f64>() {
        return Ok(ExprValue::Num(v));
    }
    if let Ok(v) = value.extract::<String>() {
        return Ok(ExprValue::Str(v));
    }
    if let Ok(list) = value.cast::<PyList>() {
        let mut values = Vec::with_capacity(list.len());
        for item in list.iter() {
            values.push(py_to_expr_value(&item)?);
        }
        return Ok(ExprValue::List(values));
    }
    if let Ok(tuple) = value.cast::<PyTuple>() {
        let mut values = Vec::with_capacity(tuple.len());
        for item in tuple.iter() {
            values.push(py_to_expr_value(&item)?);
        }
        return Ok(ExprValue::List(values));
    }
    let type_name = value
        .get_type()
        .name()
        .and_then(|name| name.extract::<String>())
        .unwrap_or_else(|_| "object".to_string());
    Err(format!("Python returned unsupported type '{}'", type_name))
}

/// Read every parameter's evaluated value into a Python-facing tree. The
/// throwaway graph clone in `eval_expression_text` keeps candidate values
/// visible for cycle detection.
fn python_node_snapshot(
    ctx: &mut ExprContext<'_>,
    skip_key: Option<&str>,
) -> HashMap<String, HashMap<String, Value>> {
    let graph = ctx.graph.clone();
    let mut out = HashMap::new();
    for node in &graph.nodes {
        let mut params = HashMap::new();
        for param in &node.params {
            if node.id == ctx.node && skip_key == Some(param.key.as_str()) {
                continue;
            }
            if let Ok(value) = eval_param_value(param, node.id, ctx) {
                params.insert(param.key.clone(), value);
            }
        }
        out.insert(node.name.clone(), params);
    }
    out
}

fn python_globals<'py>(
    py: Python<'py>,
    ctx: &mut ExprContext<'_>,
    param: &Param,
    skip_key: Option<&str>,
) -> PyResult<Bound<'py, PyDict>> {
    let base = param.value_at(ctx.frame);
    let globals = PyDict::new(py);
    globals.set_item("frame", ctx.frame)?;
    globals.set_item("time", ctx.frame / ctx.fps())?;
    globals.set_item("fps", ctx.format.fps)?;
    globals.set_item("width", ctx.format.width)?;
    globals.set_item("height", ctx.format.height)?;
    globals.set_item("start", ctx.format.start)?;
    globals.set_item("end", ctx.format.end)?;
    globals.set_item("value", value_to_py(py, &base)?)?;
    globals.set_item("base", value_to_py(py, &base)?)?;
    globals.set_item("math", py.import("math")?)?;
    globals.set_item("_thisparam", Py::new(py, NodaKeyParam { param: param.clone() })?)?;
    globals.set_item("_noda_seed", expression_seed(ctx, param))?;
    install_python_helpers(py, &globals)?;

    let snapshot = python_node_snapshot(ctx, skip_key);
    let nodes = PyDict::new(py);
    for (name, params) in &snapshot {
        let entry = PyDict::new(py);
        for (key, value) in params {
            entry.set_item(key, value_to_py(py, value)?)?;
        }
        nodes.set_item(name, entry)?;
    }
    globals.set_item("nodes", &nodes)?;
    let lookup = py.eval(
        &py_cstring("lambda name: nodes[name]")
            .map_err(PyValueError::new_err)?,
        Some(&globals),
        Some(&globals),
    )?;
    globals.set_item("node", &lookup)?;
    globals.set_item("n", &lookup)?;
    let this_name = ctx.graph.node(ctx.node).map(|node| node.name.clone());
    if let Some(name) = this_name {
        if let Some(entry) = nodes.get_item(name)? {
            globals.set_item("thisnode", entry)?;
        }
    }
    Ok(globals)
}

fn eval_python_expression(
    param: &Param,
    expr: &str,
    ctx: &mut ExprContext<'_>,
) -> Result<Value, String> {
    Python::attach(|py| {
        let globals =
            python_globals(py, ctx, param, Some(param.key.as_str())).map_err(py_error)?;
        let code = py_cstring(expr)?;
        let result = py
            .eval(&code, Some(&globals), Some(&globals))
            .map_err(py_error)?;
        coerce(py_to_expr_value(&result)?, &param.value)
    })
}

pub fn validate_python_expression_syntax(expr: &str) -> Result<(), String> {
    Python::attach(|py| {
        let globals = PyDict::new(py);
        globals
            .set_item("_noda_expr", expr)
            .map_err(py_error)?;
        let code = py_cstring("compile(_noda_expr, '<noda>', 'eval')")?;
        py.eval(&code, Some(&globals), Some(&globals))
            .map_err(py_error)?;
        Ok(())
    })
}

pub fn validate_expression_text(
    expr: &str,
    language: ExpressionLanguage,
) -> Result<(), String> {
    match language {
        ExpressionLanguage::Native => validate_expression_syntax(expr),
        ExpressionLanguage::Python => validate_python_expression_syntax(expr),
    }
}

/// Bake one node's expressions and keys into a clone for renderer accessors.
/// Returns every failure instead of hiding it, so callers can surface it.
pub fn eval_node_with_errors(
    node: &Node,
    graph: &Graph,
    fmt: &Format,
    frame: f32,
) -> (Node, Vec<ExpressionError>) {
    let mut out = node.clone();
    let mut ctx = ExprContext::new(graph, fmt, frame, node.id);
    let mut errors = Vec::new();
    for p in &mut out.params {
        p.value = match eval_param_value_detailed(p, node.id, &mut ctx) {
            Ok(value) => value,
            Err(error) => {
                errors.push(error);
                p.value_at(frame)
            }
        };
    }
    (out, errors)
}

/// Compatibility wrapper for callers that only need the baked node. Runtime
/// paths use `eval_node_with_errors` so failures remain visible.
pub fn eval_node(node: &Node, graph: &Graph, fmt: &Format, frame: f32) -> Node {
    eval_node_with_errors(node, graph, fmt, frame).0
}

/// Bake every node's keys and expressions into a clone of `graph`.
///
/// Single-node render paths call [`eval_node`] just before they read a node.
/// Consumers that read a whole subgraph at once — the 3D scene compiler and
/// its viewport — need the same evaluation, otherwise keyed transforms and
/// camera moves would be ignored until the value was scrubbed by hand. Each
/// node is evaluated against the original graph so cross-node expressions
/// still resolve through the normal expression context.
pub fn eval_graph(graph: &Graph, fmt: &Format, frame: f32) -> Graph {
    eval_graph_if(graph, fmt, frame, |_| true)
}

/// Evaluate only the nodes a consumer will actually read.
///
/// The 3D viewport compiles a scene every frame; on a comp with many 2D nodes
/// evaluating all of them just to read eleven 3D objects wasted a full graph
/// clone and an expression pass per pointer move. Cross-node expressions are
/// still resolved against the original authored graph, exactly as in
/// `eval_graph`, so filtering the written nodes does not change their inputs.
pub fn eval_graph_if(
    graph: &Graph,
    fmt: &Format,
    frame: f32,
    include: impl Fn(&Node) -> bool,
) -> Graph {
    let mut baked = graph.clone();
    for node in &graph.nodes {
        if !include(node) {
            continue;
        }
        let evaluated = eval_node(node, graph, fmt, frame);
        if let Some(slot) = baked.node_mut(node.id) {
            slot.params = evaluated.params;
        }
    }
    baked
}

/// Snapshot of a node's evaluated parameters, used by the inspector so the
/// displayed controls match what the renderer sees at the current frame.
pub fn eval_node_values(
    project: &Project,
    id: NodeId,
    frame: f32,
) -> HashMap<String, Value> {
    let mut values = HashMap::new();
    let Some(node) = project.graph.node(id) else {
        return values;
    };
    let mut ctx = ExprContext::new(&project.graph, &project.format, frame, id);
    for p in &node.params {
        if let Ok(value) = eval_param_value(p, id, &mut ctx) {
            values.insert(p.key.clone(), value);
        }
    }
    values
}

/// Evaluate an expression string as if it were stored on `param`. Used by the
/// inspector editor and the script console to validate a candidate before it
/// becomes the authored expression.
pub fn eval_expression_text_detailed(
    expr: &str,
    param: &Param,
    node_id: NodeId,
    graph: &Graph,
    format: &Format,
    frame: f32,
) -> Result<Value, ExpressionError> {
    let expression = if expr.trim().is_empty() {
        None
    } else {
        Some(expr.to_string())
    };
    let mut candidate = param.clone();
    candidate.expression = expression.clone();
    // Install the candidate in a throwaway graph so cross-node lookups see it
    // too; otherwise a two-way cycle would look acyclic during validation.
    let mut graph = graph.clone();
    let key = param.key.clone();
    if let Some(node) = graph.node_mut(node_id) {
        if let Some(param) = node.param_mut(&key) {
            param.expression = expression;
        }
    }
    let mut ctx = ExprContext::new(&graph, format, frame, node_id);
    eval_param_value_detailed(&candidate, node_id, &mut ctx)
}

/// String form used by the editor and console. The message already includes
/// node, parameter, language and expression context.
pub fn eval_expression_text(
    expr: &str,
    param: &Param,
    node_id: NodeId,
    graph: &Graph,
    format: &Format,
    frame: f32,
) -> Result<Value, String> {
    eval_expression_text_detailed(expr, param, node_id, graph, format, frame)
        .map_err(|e| e.to_string())
}

/// Syntax-only check used by the expression editor. Names are not resolved.
pub fn validate_expression_syntax(expr: &str) -> Result<(), String> {
    if expr.trim().is_empty() {
        return Ok(());
    }
    for part in split_top_level(expr, ',') {
        Parser::new(&part)?.parse()?;
    }
    Ok(())
}

struct PythonParamEntry {
    name: String,
    id: NodeId,
    key: String,
    template: Value,
    options: Vec<String>,
    current: Value,
}

/// Run one Python console line against a read-only snapshot of every parameter,
/// then copy any changed values back into the project. This keeps Python from
/// holding mutable Rust references while still giving it a natural dictionary
/// API: `nodes["Blur1"]["radius"] = frame * 2`.
fn run_python_console(line: &str, project: &mut Project) -> Result<(Vec<String>, bool), String> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Ok((Vec::new(), false));
    }
    let frame = project.current_frame as f32;
    let (fps, entries) = {
        let mut ctx = ExprContext::new(
            &project.graph,
            &project.format,
            frame,
            project.selected.unwrap_or(0),
        );
        let fps = ctx.fps();
        let graph = project.graph.clone();
        let mut entries = Vec::new();
        for node in &graph.nodes {
            for param in &node.params {
                let current = eval_param_value(param, node.id, &mut ctx)
                    .unwrap_or_else(|_| param.value_at(frame));
                entries.push(PythonParamEntry {
                    name: node.name.clone(),
                    id: node.id,
                    key: param.key.clone(),
                    template: param.value.clone(),
                    options: param.options.clone(),
                    current,
                });
            }
        }
        (fps, entries)
    };

    Python::attach(|py| -> Result<(Vec<String>, bool), String> {
        let globals = PyDict::new(py);
        globals.set_item("frame", frame).map_err(py_error)?;
        globals
            .set_item("time", frame / fps)
            .map_err(py_error)?;
        globals
            .set_item("fps", project.format.fps)
            .map_err(py_error)?;
        globals
            .set_item("width", project.format.width)
            .map_err(py_error)?;
        globals
            .set_item("height", project.format.height)
            .map_err(py_error)?;
        globals
            .set_item("start", project.format.start)
            .map_err(py_error)?;
        globals
            .set_item("end", project.format.end)
            .map_err(py_error)?;
        globals
            .set_item("math", py.import("math").map_err(py_error)?)
            .map_err(py_error)?;
        globals.set_item("value", 0.0).map_err(py_error)?;
        globals.set_item("base", 0.0).map_err(py_error)?;
        globals.set_item("_noda_seed", 0.0).map_err(py_error)?;
        install_python_helpers(py, &globals).map_err(py_error)?;
        let nodes = PyDict::new(py);
        for entry in &entries {
            let row = match nodes.get_item(&entry.name).map_err(py_error)? {
                Some(row) => row,
                None => {
                    let row = PyDict::new(py);
                    nodes.set_item(&entry.name, &row).map_err(py_error)?;
                    row.into_any()
                }
            };
            row.set_item(
                &entry.key,
                value_to_py(py, &entry.current).map_err(py_error)?,
            )
            .map_err(py_error)?;
        }
        globals.set_item("nodes", &nodes).map_err(py_error)?;
        let lookup = py
            .eval(
                &py_cstring("lambda name: nodes[name]")?,
                Some(&globals),
                Some(&globals),
            )
            .map_err(py_error)?;
        globals.set_item("node", &lookup).map_err(py_error)?;
        globals.set_item("n", &lookup).map_err(py_error)?;

        let sys = py.import("sys").map_err(py_error)?;
        let old_stdout = sys.getattr("stdout").map_err(py_error)?;
        let buffer = py
            .import("io")
            .map_err(py_error)?
            .call_method0("StringIO")
            .map_err(py_error)?;
        sys.setattr("stdout", &buffer).map_err(py_error)?;
        let run_result = py
            .run(&py_cstring(line)?, Some(&globals), Some(&globals))
            .map(|_| ())
            .map_err(py_error);
        let output_result = buffer.call_method0("getvalue").map_err(py_error);
        sys.setattr("stdout", old_stdout).map_err(py_error)?;
        run_result?;
        let output = output_result?.extract::<String>().map_err(py_error)?;

        let final_nodes = globals
            .get_item("nodes")
            .map_err(py_error)?
            .and_then(|value| value.cast::<PyDict>().ok().cloned())
            .ok_or_else(|| "nodes was replaced with a non-dictionary".to_string())?;
        let mut messages = Vec::new();
        if !output.trim().is_empty() {
            messages.push(output.trim_end_matches('\n').to_string());
        }
        let mut changed = false;
        for entry in &entries {
            let row = final_nodes
                .get_item(&entry.name)
                .map_err(py_error)?
                .and_then(|value| value.cast::<PyDict>().ok().cloned())
                .ok_or_else(|| format!("nodes['{}'] was replaced", entry.name))?;
            let Some(py_value) = row.get_item(&entry.key).map_err(py_error)? else {
                continue;
            };
            let expr_value = py_to_expr_value(&py_value)?;
            let next = match (&entry.template, expr_value) {
                (Value::Enum(_), ExprValue::Str(name)) => entry
                    .options
                    .iter()
                    .position(|option| option.eq_ignore_ascii_case(&name))
                    .map(Value::Enum)
                    .ok_or_else(|| format!("unknown option '{}' for {}", name, entry.key))?,
                (_, value) => coerce(value, &entry.template)?,
            };
            if next == entry.current {
                continue;
            }
            if let Some(param) = project
                .graph
                .node_mut(entry.id)
                .and_then(|node| node.param_mut(&entry.key))
            {
                let interp = param.key_interp_at(frame);
                param.expression = None;
                param.expression_language = ExpressionLanguage::Native;
                if param.is_animated() {
                    param.set_key(frame, next.clone(), interp);
                } else {
                    param.value = next;
                }
                messages.push(format!("{}.{} updated", entry.name, entry.key));
                changed = true;
            }
        }
        if messages.is_empty() {
            messages.push("Python: no parameter changes".to_string());
        }
        Ok((messages, changed))
    })
}

fn run(
    line: &str,
    p: &mut Project,
    language: ExpressionLanguage,
) -> Result<(Vec<String>, bool), String> {
    let s = line.trim();
    if s.is_empty() || s.starts_with('#') {
        return Ok((vec![], false));
    }

    // assignment forms: Name = Class(...)   |   Node.param = value
    if let Some((lhs, rhs)) = s.split_once('=') {
        let lhs = lhs.trim();
        let rhs = rhs.trim();
        if !lhs.contains(char::is_whitespace) {
            if let Some((name, key)) = lhs.split_once('.') {
                set_value(p, name, key, rhs)?;
                return Ok((vec![format!("{}.{} set", name, key)], true));
            }
            if rhs.contains('(') {
                return create_node(p, lhs, rhs);
            }
        }
    }

    let mut it = s.splitn(2, char::is_whitespace);
    let cmd = it.next().unwrap_or("").to_ascii_lowercase();
    let rest = it.next().unwrap_or("").trim();

    match cmd.as_str() {
        "help" | "?" => Ok((help_text(), false)),
        "ls" | "list" => Ok((
            p.graph
                .nodes
                .iter()
                .map(|n| format!("{:<16} {}", n.name, n.kind.class_name()))
                .collect(),
            false,
        )),
        "node" | "select" => {
            let id = find(p, rest)?;
            p.selected = Some(id);
            Ok((vec![format!("selected {}", p.node_name(Some(id)))], false))
        }
        "view" => {
            let id = find(p, rest)?;
            if p.graph
                .node(id)
                .is_some_and(|n| !n.kind.can_send_to_viewer())
            {
                return Err("File Out cannot be sent to the viewer".into());
            }
            if p.graph.node(id).is_some_and(|n| n.kind == NodeKind::Viewer) {
                p.viewer = Some(id);
                return Ok((vec![format!("viewer -> {}", p.node_name(Some(id)))], true));
            }
            // Trackers expose their input's coordinates, so viewing one means
            // viewing the footage it analyses.
            let target = p
                .graph
                .node(id)
                .filter(|n| matches!(n.kind, NodeKind::Tracking2D | NodeKind::PlanarTracker))
                .and_then(|n| n.inputs.first().copied().flatten())
                .unwrap_or(id);
            let viewer = p.ensure_viewer();
            p.graph.connect(target, viewer, 0).map_err(|e| e.to_string())?;
            p.viewer = Some(viewer);
            Ok((vec![format!("{} -> {}", p.node_name(Some(target)), p.node_name(Some(viewer)))], true))
        }
        "delete" | "del" => {
            let id = find(p, rest)?;
            let name = p.node_name(Some(id));
            p.graph.remove_node(id);
            if p.selected == Some(id) {
                p.selected = None;
            }
            if p.viewer == Some(id) {
                p.viewer = None;
            }
            Ok((vec![format!("deleted {}", name)], true))
        }
        "set" => {
            let mut kv = rest.splitn(2, char::is_whitespace);
            let target = kv.next().unwrap_or("");
            let val = kv.next().unwrap_or("").trim();
            let (name, key) = target
                .split_once('.')
                .ok_or("usage: set Node.param value")?;
            set_value(p, name, key, val)?;
            Ok((vec![format!("{}.{} set", name, key)], true))
        }
        "connect" => {
            let args: Vec<&str> = rest.split_whitespace().collect();
            if args.len() < 2 {
                return Err("usage: connect Source Target [slot]".into());
            }
            let from = find(p, args[0])?;
            let to = find(p, args[1])?;
            let slot = args
                .get(2)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or_else(|| p.graph.free_input(to));
            p.graph.connect(from, to, slot)?;
            Ok((vec![format!("connected {} -> {}", args[0], args[1])], true))
        }
        "disconnect" => {
            let id = find(p, rest)?;
            if let Some(n) = p.graph.node_mut(id) {
                for slot in &mut n.inputs {
                    *slot = None;
                }
            }
            Ok((vec![format!("disconnected {}", rest)], true))
        }
        "inputs" => {
            let args: Vec<&str> = rest.split_whitespace().collect();
            if args.len() != 2 {
                return Err("usage: inputs SwitchName count (2-10)".into());
            }
            let id = find(p, args[0])?;
            let count: usize = args[1].parse().map_err(|_| "inputs: expected a count")?;
            let changed = p
                .graph
                .node_mut(id)
                .map(|n| n.set_switch_inputs(count))
                .unwrap_or(false);
            if !changed {
                return Err(format!(
                    "{} is not a Switch, or {} inputs is out of range",
                    args[0], count
                ));
            }
            Ok((
                vec![format!(
                    "{}: {} inputs",
                    args[0],
                    count.max(SWITCH_MIN_INPUTS)
                )],
                true,
            ))
        }
        "crypto" | "cryptomatte" => cryptomatte_info(p, rest),
        "print" | "p" => {
            if rest.is_empty() {
                return Err("usage: print Node[.param]".into());
            }
            if let Some((name, key)) = rest.split_once('.') {
                let id = find(p, name)?;
                let mut ctx = ExprContext::new(&p.graph, &p.format, p.current_frame as f32, id);
                let node = p.graph.node(id).unwrap();
                let param = node
                    .param(key)
                    .ok_or_else(|| format!("no parameter '{}'", key))?;
                let v = eval_param_value(param, id, &mut ctx)?;
                let suffix = if let Some(expr) = &param.expression {
                    format!("  ({} expression: {})", param.expression_language.label(), expr)
                } else if param.is_animated() {
                    "  (animated)".to_string()
                } else {
                    String::new()
                };
                Ok((vec![format!("{} = {}{}", key, fmt_value(&v), suffix)], false))
            } else {
                let id = find(p, rest)?;
                Ok((describe(p.graph.node(id).unwrap()), false))
            }
        }
        "frame" => {
            let f: i32 = rest.parse().map_err(|_| "frame: expected a number")?;
            p.current_frame = f.clamp(p.format.start, p.format.end);
            Ok((vec![format!("frame {}", p.current_frame)], true))
        }
        "key" | "setkey" => {
            // key Node.param [frame] — capture the current value into a key.
            let args: Vec<&str> = rest.split_whitespace().collect();
            let target = *args.first().ok_or("usage: key Node.param [frame]")?;
            let (name, key) = target.split_once('.').ok_or("usage: key Node.param [frame]")?;
            let frame = args
                .get(1)
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(p.current_frame as f32);
            let id = find(p, name)?;
            let node = p.graph.node_mut(id).unwrap();
            let param = node.param_mut(key).ok_or_else(|| format!("no parameter '{}'", key))?;
            let value = param.value_at(frame);
            let interp = param.key_interp_at(frame);
            param.set_key(frame, value, interp);
            Ok((vec![format!("key {}.{} @ {}", name, key, frame)], true))
        }
        "nokey" | "delkey" => {
            let args: Vec<&str> = rest.split_whitespace().collect();
            let target = *args.first().ok_or("usage: nokey Node.param [frame|all]")?;
            let (name, key) = target.split_once('.').ok_or("usage: nokey Node.param [frame|all]")?;
            let id = find(p, name)?;
            let node = p.graph.node_mut(id).unwrap();
            let param = node.param_mut(key).ok_or_else(|| format!("no parameter '{}'", key))?;
            match args.get(1).copied() {
                None | Some("current") => param.remove_key(p.current_frame as f32),
                Some("all") => param.clear_keys(),
                Some(s) => {
                    let frame: f32 = s.parse().map_err(|_| "nokey: expected frame")?;
                    param.remove_key(frame);
                }
            }
            Ok((vec![format!("removed key(s) from {}.{}", name, key)], true))
        }
        "expr" | "expression" => set_expression_command(p, rest, language),
        "pexpr" | "pyexpr" => set_expression_command(p, rest, ExpressionLanguage::Python),
        "noexpr" | "noexpression" => {
            let target = rest
                .split_whitespace()
                .next()
                .ok_or("usage: noexpr Node.param")?;
            let (name, key) = target.split_once('.').ok_or("usage: noexpr Node.param")?;
            let id = find(p, name)?;
            let param = p
                .graph
                .node_mut(id)
                .and_then(|n| n.param_mut(key))
                .ok_or_else(|| format!("no parameter '{}.{}'", name, key))?;
            param.expression = None;
            Ok((vec![format!("cleared expression on {}.{}", name, key)], true))
        }
        "new" => {
            *p = Project::default();
            p.ensure_viewer();
            Ok((vec!["new project".into()], true))
        }
        _ => Err(format!("unknown command '{}' (try help)", cmd)),
    }
}

/// List Cryptomatte sets and manifest names available to a node.
fn cryptomatte_info(p: &Project, name: &str) -> Result<(Vec<String>, bool), String> {
    let id = find(p, name)?;
    let path = crate::engine::cryptomatte_path(&p.graph, id, p.current_frame)
        .ok_or_else(|| format!("{} has no EXR path", name))?;
    let sets = crate::engine::exr_io::cryptomatte_sets(&path)
        .map_err(|e| format!("Cryptomatte {}: {}", path, e))?;
    if sets.is_empty() {
        return Ok((vec![format!("{}: no Cryptomatte sets in {}", name, path)], false));
    }
    let mut out = vec![format!(
        "{}: {} set(s) in {}",
        name,
        sets.len(),
        path
    )];
    for set in sets {
        out.push(format!(
            "  {} — {} rank(s), {} manifest name(s)",
            set.label(),
            set.rank_count(),
            set.manifest.len()
        ));
        for (object, id) in &set.manifest {
            out.push(format!("    {} = 0x{:08x}", object, id.to_bits()));
        }
    }
    Ok((out, false))
}

fn find(p: &Project, name: &str) -> Result<crate::model::NodeId, String> {
    p.graph
        .by_name(name)
        .map(|n| n.id)
        .ok_or_else(|| format!("no node named '{}'", name))
}

fn create_node(p: &mut Project, name: &str, rhs: &str) -> Result<(Vec<String>, bool), String> {
    let open = rhs.find('(').ok_or("expected Class(args)")?;
    let class = rhs[..open].trim();
    let kind = NodeKind::from_class(class).ok_or_else(|| format!("unknown class '{}'", class))?;
    if !kind.is_creatable() {
        return Err(format!("{} is disabled in this build", kind.display_name()));
    }
    let args = rhs[open + 1..].trim_end_matches(')');
    let inputs: Vec<&str> = args
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    let pos = auto_pos(p);
    let id = p.graph.add_node_named(kind, name, pos);
    if kind == NodeKind::Scene3D {
        // The first argument may be a Camera3D: it goes to CAM rather than to
        // an object socket. Everything else is an object, and the hub grows to
        // hold all of them (up to its own clamp).
        let mut objects = Vec::new();
        for (i, a) in inputs.iter().enumerate() {
            let src = find(p, a)?;
            if i == 0
                && p.graph
                    .node(src)
                    .map(|n| n.kind == NodeKind::Camera3D)
                    .unwrap_or(false)
            {
                p.graph.connect(src, id, SCENE_CAM_SLOT)?;
            } else {
                objects.push(src);
            }
        }
        let wanted = SCENE_OBJECT_START + objects.len();
        if let Some(n) = p.graph.node_mut(id) {
            n.set_scene_inputs(wanted);
        }
        for (i, src) in objects.into_iter().enumerate() {
            p.graph.connect(src, id, SCENE_OBJECT_START + i)?;
        }
    } else {
        // Switch starts with two sockets and grows to accept the list.
        if kind == NodeKind::Switch && inputs.len() > kind.inputs().len() {
            if let Some(n) = p.graph.node_mut(id) {
                n.set_switch_inputs(inputs.len());
            }
        }
        let slots = p
            .graph
            .node(id)
            .map(|n| n.inputs.len())
            .unwrap_or_else(|| kind.inputs().len());
        for (i, a) in inputs.iter().enumerate() {
            if i >= slots {
                break;
            }
            let src = find(p, a)?;
            p.graph.connect(src, id, i)?;
        }
    }
    p.selected = Some(id);
    Ok((vec![format!("created {}", p.node_name(Some(id)))], true))
}

fn auto_pos(p: &Project) -> [f32; 2] {
    let max_x = p
        .graph
        .nodes
        .iter()
        .map(|n| n.pos[0])
        .fold(f32::NEG_INFINITY, f32::max);
    if max_x.is_finite() {
        [max_x + 190.0, 100.0]
    } else {
        [60.0, 60.0]
    }
}

fn set_expression_command(
    p: &mut Project,
    rest: &str,
    language: ExpressionLanguage,
) -> Result<(Vec<String>, bool), String> {
    let (target, raw) = rest
        .split_once(char::is_whitespace)
        .ok_or("usage: expr Node.param expression")?;
    let (name, key) = target
        .split_once('.')
        .ok_or("usage: expr Node.param expression")?;
    let raw = raw.trim().trim_start_matches('=').trim();
    let id = find(p, name)?;
    let param = p
        .graph
        .node(id)
        .and_then(|n| n.param(key))
        .cloned()
        .ok_or_else(|| format!("no parameter '{}.{}'", name, key))?;
    if raw.is_empty() {
        let param = p
            .graph
            .node_mut(id)
            .and_then(|n| n.param_mut(key))
            .unwrap();
        param.expression = None;
        param.expression_language = ExpressionLanguage::Native;
        return Ok((vec![format!("cleared expression on {}.{}", name, key)], true));
    }
    let mut candidate = param.clone();
    candidate.expression_language = language;
    eval_expression_text(
        raw,
        &candidate,
        id,
        &p.graph,
        &p.format,
        p.current_frame as f32,
    )?;
    let param = p
        .graph
        .node_mut(id)
        .and_then(|n| n.param_mut(key))
        .unwrap();
    param.expression = Some(raw.to_string());
    param.expression_language = language;
    Ok((
        vec![format!(
            "{}.{} = {} expression({})",
            name,
            key,
            language.label(),
            raw
        )],
        true,
    ))
}

fn set_value(p: &mut Project, name: &str, key: &str, raw: &str) -> Result<(), String> {
    let id = find(p, name)?;
    let frame = p.current_frame as f32;
    let node = p.graph.node_mut(id).unwrap();
    let param = node
        .param_mut(key)
        .ok_or_else(|| format!("no parameter '{}.{}'", name, key))?;
    let value = parse_value(param, raw)?;
    // A direct literal edit takes control back from an expression.
    param.expression = None;
    param.expression_language = ExpressionLanguage::Native;
    // On an animated parameter, an edit becomes a key at the current frame.
    if param.is_animated() {
        let interp = param.key_interp_at(frame);
        param.set_key(frame, value, interp);
    } else {
        param.value = value;
    }
    Ok(())
}

fn parse_value(param: &Param, raw: &str) -> Result<Value, String> {
    let raw = raw.trim().trim_matches('"');
    Ok(match &param.value {
        Value::Float(_) => Value::Float(raw.parse().map_err(|_| format!("'{}' is not a number", raw))?),
        Value::Int(_) => Value::Int(raw.parse().map_err(|_| format!("'{}' is not an integer", raw))?),
        Value::Bool(_) => Value::Bool(matches!(raw.to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes")),
        Value::Enum(_) => {
            if let Ok(i) = raw.parse::<usize>() {
                Value::Enum(i)
            } else {
                let idx = param
                    .options
                    .iter()
                    .position(|o| o.eq_ignore_ascii_case(raw))
                    .ok_or_else(|| format!("unknown option '{}'", raw))?;
                Value::Enum(idx)
            }
        }
        Value::Color(_) => {
            let nums = parse_floats(raw);
            if nums.len() < 3 {
                return Err("colour needs r,g,b[,a]".into());
            }
            Value::Color([nums[0], nums[1], nums[2], *nums.get(3).unwrap_or(&1.0)])
        }
        Value::Vec2(_) => {
            let nums = parse_floats(raw);
            if nums.len() < 2 {
                return Err("vector needs x,y".into());
            }
            Value::Vec2([nums[0], nums[1]])
        }
        Value::Points(points) => {
            let nums = parse_floats(raw);
            if nums.len() < 2 {
                return Err("point needs x,y[,feather]".into());
            }
            let mut out = points.clone();
            out.push(MaskPoint::new(
                [nums[0], nums[1]],
                *nums.get(2).unwrap_or(&0.0),
            ));
            Value::Points(out)
        }
        Value::Text(_) => Value::Text(raw.to_string()),
    })
}

fn parse_floats(s: &str) -> Vec<f32> {
    s.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .filter_map(|t| t.parse::<f32>().ok())
        .collect()
}

fn fmt_value(v: &Value) -> String {
    match v {
        Value::Float(f) => format!("{:.prec$}", f, prec = VALUE_DECIMALS),
        Value::Int(i) => format!("{}", i),
        Value::Bool(b) => format!("{}", b),
        Value::Enum(e) => format!("{}", e),
        Value::Color(c) => format!(
            "{:.prec$},{:.prec$},{:.prec$},{:.prec$}",
            c[0], c[1], c[2], c[3], prec = VALUE_DECIMALS
        ),
        Value::Vec2(v) => format!(
            "{:.prec$},{:.prec$}",
            v[0], v[1], prec = VALUE_DECIMALS
        ),
        Value::Points(p) => format!("{} point(s)", p.len()),
        Value::Text(t) => t.clone(),
    }
}

fn describe(n: &Node) -> Vec<String> {
    let mut out = vec![format!(
        "{} = {}   (id {}, {} input(s))",
        n.name,
        n.kind.class_name(),
        n.id,
        n.inputs.len()
    )];
    for p in &n.params {
        out.push(format!("  {:<12} {}", p.key, fmt_value(&p.value)));
    }
    out
}

fn help_text() -> Vec<String> {
    vec![
        "Name = Class(input1, input2, mask)   create a node and wire its inputs".into(),
        "set Node.param value           change a control".into(),
        "Node.param = value             shorthand for set".into(),
        "node Name / select Name        select a node".into(),
        "view Name                      send a node to the active Viewer".into(),
        "connect Source Target [slot]   wire two existing nodes".into(),
        "disconnect Name                clear all inputs".into(),
        "inputs SwitchName N            set Switch inputs (2-10)".into(),
        "crypto Name                    list EXR Cryptomatte sets and manifest IDs".into(),
        "Tracking2D / PlanarTracker     native feature and plane tracking tools".into(),
        "delete Name                    remove a node".into(),
        "print Name[.param]             inspect values".into(),
        "ls                             list nodes".into(),
        "frame N                        jump the timebar".into(),
        "key Node.param [frame]         add a keyframe at the current value".into(),
        "nokey Node.param [frame|all]   remove keyframe(s)".into(),
        "expr Node.param expression     drive a control (uses selected language)".into(),
        "pexpr Node.param expression    force a Python expression".into(),
        "noexpr Node.param              remove an expression".into(),
        "language Native|Python         switch the Script panel language".into(),
        "Python mode                    nodes[\"Blur1\"][\"radius\"] = math.sin(time)".into(),
        "node(name) / n(name)            shortcut to nodes[name] in Python mode".into(),
        ":native <command>              run one native command from Python mode".into(),
        "new                            clear the project".into(),
        "help                           this text".into(),
        "Editing an animated param writes a key at the current frame.".into(),
        "Expressions read frame,time,fps,width,height,start,end,value and Node.param.".into(),
        "Expression functions: sin cos tan abs sqrt floor ceil round min max pow clamp lerp if vec rgb point time wiggle.".into(),
        "Loop functions: loopOut(mode, keys) loopIn(mode, keys) loopOutDuration(mode, seconds) loopInDuration(mode, seconds).".into(),
        "Loop modes: cycle, pingpong (ping-pong), offset, continue. Python has the same helpers.".into(),
        "Colours are r,g,b[,a]; vectors are x,y; enums accept an index or a name.".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_a_node_rewrites_native_and_python_references() {
        let expression = "Blur1.radius + node(\"Blur1\")[\"size\"] + nodes['Blur1']['mix']";
        assert_eq!(
            rename_expression_references(expression, "Blur1", "Soften1"),
            "Soften1.radius + node(\"Soften1\")[\"size\"] + nodes['Soften1']['mix']"
        );
    }

    #[test]
    fn renaming_a_node_does_not_rewrite_a_longer_name() {
        let expression = "Blur10.radius + node(\"Blur1_extra\")";
        assert_eq!(
            rename_expression_references(expression, "Blur1", "Soften1"),
            expression
        );
    }

    #[test]
    fn new_command_reports_a_project_reset() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();

        let outcome = state.execute("new", &mut project);

        assert_eq!(
            outcome,
            ScriptOutcome {
                changed: true,
                new_project: true
            }
        );
        assert_eq!(project.graph.nodes.len(), 1);
        assert_eq!(project.graph.nodes[0].kind, NodeKind::Viewer);
    }

    #[test]
    fn disabled_camera_tracker_3d_cannot_be_created_from_script() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        let before = project.graph.nodes.len();

        state.execute("Tracker1 = CameraTracker3D()", &mut project);

        assert_eq!(project.graph.nodes.len(), before);
        assert!(project.graph.by_name("Tracker1").is_none());
        let last = state.lines.last().expect("script logs the refusal");
        assert_eq!(last.kind, LogKind::Error);
        assert!(last.text.contains("disabled in this build"));

        // 3D Camera and the rest of 3D remain available in this build.
        state.execute("Cam = Camera3D()", &mut project);
        assert_eq!(
            project.graph.by_name("Cam").unwrap().kind,
            NodeKind::Camera3D
        );
    }

    #[test]
    fn ordinary_commands_do_not_report_a_project_reset() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();

        let outcome = state.execute("set Blur1.radius 24", &mut project);

        assert!(outcome.changed);
        assert!(!outcome.new_project);
        assert_eq!(
            project
                .graph
                .by_name("Blur1")
                .unwrap()
                .f("radius"),
            24.0
        );
    }

    #[test]
    fn view_command_refuses_file_out() {
        // FileOut writes the frame it gets; it has no image of its own to
        // inspect, so `view` must not create a viewer for it.
        let mut project = Project::default();
        let source = project.graph.add_node_named(NodeKind::ColorWheel, "Wheel1", [0.0, 0.0]);
        let out = project
            .graph
            .add_node_named(NodeKind::FileOut, "Output1", [0.0, 100.0]);
        project.graph.connect(source, out, 0).unwrap();
        let mut state = ScriptState::default();

        let outcome = state.execute("view Output1", &mut project);

        assert!(!outcome.changed);
        assert!(project.viewer.is_none());
    }

    #[test]
    fn animation_commands_create_and_edit_keys() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();

        let _ = state.execute("frame 42", &mut project);
        let _ = state.execute("key Blur1.radius", &mut project);
        let param = project
            .graph
            .by_name("Blur1")
            .unwrap()
            .param("radius")
            .unwrap();
        assert!(param.is_animated());
        assert!(param.key_at(42.0).is_some());

        let _ = state.execute("set Blur1.radius 33", &mut project);
        let param = project
            .graph
            .by_name("Blur1")
            .unwrap()
            .param("radius")
            .unwrap();
        assert_eq!(param.key_at(42.0).unwrap().value.as_f32(), 33.0);

        let _ = state.execute("nokey Blur1.radius all", &mut project);
        let param = project
            .graph
            .by_name("Blur1")
            .unwrap()
            .param("radius")
            .unwrap();
        assert!(!param.is_animated());
    }

    #[test]
    fn inputs_command_resizes_a_switch() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::Switch, [0.0, 0.0]);
        project.graph.node_mut(id).unwrap().name = "Switch1".into();
        let mut state = ScriptState::default();

        assert!(state.execute("inputs Switch1 5", &mut project).changed);
        assert_eq!(project.graph.node(id).unwrap().inputs.len(), 5);
        assert!(state.execute("inputs Switch1 99", &mut project).changed);
        assert_eq!(project.graph.node(id).unwrap().inputs.len(), 99);
    }

    #[test]
    fn cryptomatte_nodes_can_be_created_and_configured_from_script() {
        let mut project = Project::default();
        let mut state = ScriptState::default();

        assert!(state
            .execute("Crypto1 = Cryptomatte()", &mut project)
            .changed);
        let node = project.graph.by_name("Crypto1").unwrap();
        assert_eq!(node.kind, NodeKind::Cryptomatte);

        assert!(state
            .execute("set Crypto1.objects bunny; sphere", &mut project)
            .changed);
        let node = project.graph.by_name("Crypto1").unwrap();
        assert_eq!(node.t("objects"), "bunny; sphere");
    }

    #[test]
    fn tracker_nodes_can_be_created_and_configured_from_script() {
        let mut project = Project::default();
        let mut state = ScriptState::default();

        assert!(state.execute("Plate = Background()", &mut project).changed);
        assert!(state
            .execute("Track1 = Tracking2D(Plate)", &mut project)
            .changed);
        assert!(state
            .execute("Plane1 = PlanarTracker(Plate)", &mut project)
            .changed);

        assert_eq!(
            project.graph.by_name("Track1").unwrap().kind,
            NodeKind::Tracking2D
        );
        assert_eq!(
            project.graph.by_name("Plane1").unwrap().kind,
            NodeKind::PlanarTracker
        );
        assert!(state.execute("set Track1.reference 12", &mut project).changed);
        assert_eq!(project.graph.by_name("Track1").unwrap().i("reference"), 12);
        assert!(state.execute("set Plane1.mode Stabilize", &mut project).changed);
        assert_eq!(project.graph.by_name("Plane1").unwrap().e("mode"), 1);
    }

    #[test]
    fn expressions_evaluate_at_the_current_frame() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        let id = project.graph.by_name("Blur1").unwrap().id;

        assert!(state
            .execute("expr Blur1.radius clamp(frame * 2, 4, 10)", &mut project)
            .changed);

        assert_eq!(
            eval_node_values(&project, id, 1.0)["radius"],
            Value::Float(4.0)
        );
        assert_eq!(
            eval_node_values(&project, id, 3.0)["radius"],
            Value::Float(6.0)
        );
        assert_eq!(
            eval_node_values(&project, id, 12.0)["radius"],
            Value::Float(10.0)
        );
    }

    #[test]
    fn expressions_can_reference_other_nodes() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        assert!(state.execute("set Blur1.radius 8", &mut project).changed);
        assert!(state
            .execute("expr Merge1.opacity Blur1.radius / 16", &mut project)
            .changed);
        let id = project.graph.by_name("Merge1").unwrap().id;

        assert_eq!(
            eval_node_values(&project, id, 1.0)["opacity"],
            Value::Float(0.5)
        );
    }

    #[test]
    fn literal_edits_release_expressions() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        assert!(state.execute("expr Blur1.radius frame", &mut project).changed);
        assert!(project
            .graph
            .by_name("Blur1")
            .unwrap()
            .param("radius")
            .unwrap()
            .expression
            .is_some());

        assert!(state.execute("set Blur1.radius 12", &mut project).changed);
        let param = project
            .graph
            .by_name("Blur1")
            .unwrap()
            .param("radius")
            .unwrap();
        assert_eq!(param.expression, None);
        assert_eq!(param.value, Value::Float(12.0));
    }

    #[test]
    fn expression_cycles_and_syntax_errors_are_reported() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        let self_ref = state.execute("expr Blur1.radius Blur1.radius + 1", &mut project);
        assert!(!self_ref.changed);
        assert_eq!(state.lines.last().unwrap().kind, LogKind::Error);
        assert!(state
            .execute("expr Blur1.radius Merge1.opacity + 1", &mut project)
            .changed);
        let outcome = state.execute("expr Merge1.opacity Blur1.radius + 1", &mut project);

        assert!(!outcome.changed);
        assert_eq!(state.lines.last().unwrap().kind, LogKind::Error);
        assert_eq!(
            project
                .graph
                .by_name("Merge1")
                .unwrap()
                .param("opacity")
                .unwrap()
                .expression,
            None
        );
        assert!(validate_expression_syntax("clamp(frame, 0, 1").is_err());
        assert!(validate_expression_syntax("clamp(frame, 0, 1)").is_ok());
    }

    #[test]
    fn vector_and_colour_expressions_coerce_to_parameter_types() {
        let project = Project::default();
        let vec_param = Param::vec2("offset", "Offset", [0.0, 0.0]);
        let color_param = Param::color("color", "Colour", [0.0; 4]);
        let id = 1;

        assert_eq!(
            eval_expression_text(
                "vec(frame, 2)",
                &vec_param,
                id,
                &project.graph,
                &project.format,
                3.0
            )
            .unwrap(),
            Value::Vec2([3.0, 2.0])
        );
        assert_eq!(
            eval_expression_text(
                "rgb(1, 0.5, 0)",
                &color_param,
                id,
                &project.graph,
                &project.format,
                1.0
            )
            .unwrap(),
            Value::Color([1.0, 0.5, 0.0, 1.0])
        );
    }

    #[test]
    fn wiggle_is_seeded_bounded_and_time_varying() {
        let project = Project::default();
        let param = Param::float("radius", "Radius", 5.0, 0.0, 10.0);
        let id = 1;
        let eval = |t: f64| {
            let expr = format!("wiggle(3, 2, 1, 0.5, {}, 42)", t);
            eval_expression_text(
                &expr,
                &param,
                id,
                &project.graph,
                &project.format,
                t as f32,
            )
            .unwrap()
        };

        let first = eval(1.0);
        assert_eq!(first, eval(1.0));
        let Value::Float(offset) = first else {
            panic!("wiggle should coerce to a scalar");
        };
        assert!((3.0..=7.0).contains(&offset));
        assert_ne!(offset, 5.0);
        assert_ne!(first, eval(1.25));
    }

    #[test]
    fn native_loop_presets_replay_stored_keyframes() {
        let mut project = Project::demo();
        let id = project.graph.by_name("Blur1").unwrap().id;
        {
            let param = project.graph.node_mut(id).unwrap().param_mut("radius").unwrap();
            param.keys.clear();
            param.set_key(10.0, Value::Float(0.0), crate::model::Interp::Linear);
            param.set_key(20.0, Value::Float(100.0), crate::model::Interp::Linear);
        }
        let mut scripted = ScriptState::default();
        let near = |value: &Value, expected: f32| match value {
            Value::Float(v) => (v - expected).abs() < 1.0,
            other => panic!("expected a float, got {:?}", other),
        };

        assert!(scripted
            .execute("expr Blur1.radius loopOut(\"cycle\")", &mut project)
            .changed);
        assert!(near(&eval_node_values(&project, id, 25.0)["radius"], 50.0));

        assert!(scripted
            .execute("expr Blur1.radius loopOut(\"ping-pong\")", &mut project)
            .changed);
        assert!(near(&eval_node_values(&project, id, 22.5)["radius"], 75.0));

        assert!(scripted
            .execute("expr Blur1.radius loopOut(\"offset\")", &mut project)
            .changed);
        assert!(near(&eval_node_values(&project, id, 22.5)["radius"], 125.0));

        assert!(scripted
            .execute("expr Blur1.radius loopOut(\"continue\")", &mut project)
            .changed);
        assert!(near(&eval_node_values(&project, id, 25.0)["radius"], 150.0));
    }

    #[test]
    fn grid_warp_point_expressions_are_baked_before_render() {
        let project = Project::default();
        let mut node = Node::new(1, NodeKind::GridWarp, "GridWarp".into(), [0.0, 0.0]);
        node.param_mut("points").unwrap().expression =
            Some("wiggle(2, 0.05, 1, 0.5, frame, 7)".into());

        let first = eval_node(&node, &project.graph, &project.format, 1.0);
        let second = eval_node(&node, &project.graph, &project.format, 2.0);
        let a = first.points("points");
        let b = second.points("points");

        assert_eq!(a.len(), b.len());
        assert!(
            a.iter().zip(&b).any(|(x, y)| x.pos != y.pos),
            "wiggle should move the mesh between frames"
        );
        assert!(
            a.iter()
                .all(|p| p.pos[0].is_finite() && p.pos[1].is_finite()),
            "wiggled grid points must stay finite"
        );
    }

    #[test]
    fn eval_graph_bakes_keys_for_scene_consumers() {
        let mut g = Graph::new();
        let cam = g.add_node_named(NodeKind::Camera3D, "Cam", [0.0, 0.0]);
        let p = g.node_mut(cam).unwrap().param_mut("translate_x").unwrap();
        p.set_key(0.0, Value::Float(0.0), crate::model::Interp::Linear);
        p.set_key(10.0, Value::Float(8.0), crate::model::Interp::Linear);

        let fmt = Format::default();
        let mid = eval_graph(&g, &fmt, 5.0);
        let end = eval_graph(&g, &fmt, 10.0);
        assert!(
            (mid.node(cam).unwrap().f("translate_x") - 4.0).abs() < 1e-5,
            "3D transform keys must be baked before the scene compiler reads them"
        );
        assert!((end.node(cam).unwrap().f("translate_x") - 8.0).abs() < 1e-5);
        // Baking is a snapshot: the authored node keeps its keys.
        assert_eq!(g.node(cam).unwrap().param("translate_x").unwrap().keys.len(), 2);
    }

    #[test]
    fn eval_graph_if_only_bakes_the_nodes_asked_for() {
        let mut g = Graph::new();
        let cam = g.add_node_named(NodeKind::Camera3D, "Cam", [0.0, 0.0]);
        let blur = g.add_node_named(NodeKind::Blur, "Blur", [0.0, 0.0]);
        let cam_key = g.node_mut(cam).unwrap().param_mut("translate_x").unwrap();
        cam_key.set_key(0.0, Value::Float(0.0), crate::model::Interp::Linear);
        cam_key.set_key(10.0, Value::Float(8.0), crate::model::Interp::Linear);
        let blur_key = g.node_mut(blur).unwrap().param_mut("radius").unwrap();
        blur_key.set_key(0.0, Value::Float(0.0), crate::model::Interp::Linear);
        blur_key.set_key(10.0, Value::Float(20.0), crate::model::Interp::Linear);

        let fmt = Format::default();
        let baked = eval_graph_if(&g, &fmt, 5.0, |n| {
            n.kind.category() == crate::model::Category::ThreeD
        });
        assert!(
            (baked.node(cam).unwrap().f("translate_x") - 4.0).abs() < 1e-5,
            "3D nodes must still be evaluated"
        );
        assert_eq!(
            baked.node(blur).unwrap().param("radius").unwrap().value.as_f32(),
            g.node(blur).unwrap().param("radius").unwrap().value.as_f32(),
            "2D nodes must keep their authored value when filtered out"
        );
    }

    #[test]
    fn grid_warp_wiggle_cannot_explode_the_mesh() {
        let project = Project::default();
        let mut node = Node::new(1, NodeKind::GridWarp, "GridWarp".into(), [0.0, 0.0]);
        node.param_mut("points").unwrap().expression =
            Some("wiggle(2, 10, 1, 0.5, 1, 7)".into());

        let base = node.points("points");
        let evaluated = eval_node(&node, &project.graph, &project.format, 1.0);
        let wiggled = evaluated.points("points");
        assert_eq!(base.len(), wiggled.len());
        for (a, b) in base.iter().zip(&wiggled) {
            assert!(
                (b.pos[0] - a.pos[0]).abs() <= 0.11,
                "wiggle must stay in normalised grid units"
            );
            assert!((b.pos[1] - a.pos[1]).abs() <= 0.11);
            assert!(b.pos[0].is_finite() && b.pos[1].is_finite());
        }
    }

    fn max_grid_offset_px(project: &Project, id: NodeId, frames: &[f32]) -> f64 {
        let base = project.graph.node(id).unwrap().points("points");
        let min_dimension = project.format.width.min(project.format.height) as f64;
        let mut max: f64 = 0.0;
        for frame in frames {
            let evaluated = eval_node(
                project.graph.node(id).unwrap(),
                &project.graph,
                &project.format,
                *frame,
            );
            for (a, b) in base.iter().zip(evaluated.points("points")) {
                let dx = ((b.pos[0] - a.pos[0]) as f64).abs() * min_dimension;
                let dy = ((b.pos[1] - a.pos[1]) as f64).abs() * min_dimension;
                max = max.max(dx.max(dy));
            }
        }
        max
    }

    #[test]
    fn grid_wiggle_moves_every_point_on_a_keyed_mesh() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::GridWarp, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            node.set_f("columns", 9.0);
            node.set_f("rows", 6.0);
            let points = crate::model::node::grid_warp_points(9, 6);
            let param = node.param_mut("points").unwrap();
            param.value = Value::Points(points.clone());
            param.set_key(6.0, Value::Points(points.clone()), crate::model::Interp::Bezier);
            param.set_key(506.0, Value::Points(points), crate::model::Interp::Bezier);
        }
        crate::model::node::set_grid_wiggle(
            project.graph.node_mut(id).unwrap(),
            ExpressionLanguage::Native,
            46.0,
        );

        let base = crate::model::node::grid_warp_points(9, 6);
        let moved = eval_node(
            project.graph.node(id).unwrap(),
            &project.graph,
            &project.format,
            1437.0,
        )
        .points("points");
        assert_eq!(moved.len(), base.len());
        let moving = base
            .iter()
            .zip(&moved)
            .filter(|(a, b)| {
                (a.pos[0] - b.pos[0]).abs() > 1e-5 || (a.pos[1] - b.pos[1]).abs() > 1e-5
            })
            .count();
        assert!(
            moving == base.len(),
            "wiggle should move every grid point, moved {}/{}",
            moving,
            base.len()
        );
    }

    #[test]
    fn grid_wave_axis_limits_displacement_to_selected_coordinate() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::GridWarp, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            node.set_f("columns", 5.0);
            node.set_f("rows", 4.0);
            node.param_mut("points").unwrap().value = Value::Points(
                crate::model::node::grid_warp_points(5, 4),
            );
        }
        crate::model::node::set_grid_wave(project.graph.node_mut(id).unwrap());
        project
            .graph
            .node_mut(id)
            .unwrap()
            .param_mut("points")
            .unwrap()
            .expression_language = ExpressionLanguage::Python;

        let base = project.graph.node(id).unwrap().points("points");
        let mut offsets = |axis: usize| -> (f64, f64) {
            project
                .graph
                .node_mut(id)
                .unwrap()
                .param_mut(crate::model::node::GRID_WAVE_AXIS_KEY)
                .unwrap()
                .value = Value::Enum(axis);
            let evaluated = eval_node(
                project.graph.node(id).unwrap(),
                &project.graph,
                &project.format,
                30.0,
            )
            .points("points");
            let mut dx = 0.0f64;
            let mut dy = 0.0f64;
            for (a, b) in base.iter().zip(&evaluated) {
                dx = dx.max(((b.pos[0] - a.pos[0]) as f64).abs());
                dy = dy.max(((b.pos[1] - a.pos[1]) as f64).abs());
            }
            (dx, dy)
        };

        let (x_only_dx, x_only_dy) = offsets(1);
        assert!(x_only_dx > 1e-4, "X-only wave must move horizontally");
        assert!(x_only_dy < 1e-6, "X-only wave must not move vertically");

        let (y_only_dx, y_only_dy) = offsets(2);
        assert!(y_only_dx < 1e-6, "Y-only wave must not move horizontally");
        assert!(y_only_dy > 1e-4, "Y-only wave must move vertically");

        let (both_dx, both_dy) = offsets(0);
        assert!(both_dx > 1e-4, "Both wave must move horizontally");
        assert!(both_dy > 1e-4, "Both wave must move vertically");
    }

    #[test]
    fn grid_wiggle_amount_control_moves_points_in_pixels() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::GridWarp, [0.0, 0.0]);
        crate::model::node::set_grid_wiggle(
            project.graph.node_mut(id).unwrap(),
            ExpressionLanguage::Native,
            20.0,
        );

        let frames: Vec<f32> = (1..=12).map(|f| f as f32).collect();
        let small_max = max_grid_offset_px(&project, id, &frames);
        assert!(
            small_max > 0.0 && small_max <= 20.5,
            "20 px wiggle should stay within its pixel ceiling: {}",
            small_max
        );

        project
            .graph
            .node_mut(id)
            .unwrap()
            .param_mut("wiggle_amount")
            .unwrap()
            .value = Value::Float(50.0);
        let large_max = max_grid_offset_px(&project, id, &frames);
        assert!(
            large_max > small_max * 2.0,
            "raising Wiggle Amount should visibly increase deformation: {} -> {}",
            small_max,
            large_max
        );
        assert!(
            large_max <= 50.5,
            "the pixel control cannot exceed its 50 px ceiling: {}",
            large_max
        );
    }

    #[test]
    fn grid_wiggle_moves_neighbouring_points_together() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::GridWarp, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            node.set_f("columns", 7.0);
            node.set_f("rows", 4.0);
            node.param_mut("points").unwrap().value =
                Value::Points(crate::model::node::grid_warp_points(7, 4));
        }
        crate::model::node::set_grid_wiggle(
            project.graph.node_mut(id).unwrap(),
            ExpressionLanguage::Native,
            20.0,
        );

        let base = project.graph.node(id).unwrap().points("points");
        let moved = eval_node(
            project.graph.node(id).unwrap(),
            &project.graph,
            &project.format,
            1.0,
        )
        .points("points");
        assert_eq!(moved.len(), base.len());
        let amplitude = 20.0 / project.format.height.min(project.format.width) as f64;
        let mut biggest_step = 0.0f64;
        for row in 0..4 {
            for col in 0..6 {
                let i = row * 7 + col;
                let j = i + 1;
                let dx = ((moved[i].pos[0] - base[i].pos[0])
                    - (moved[j].pos[0] - base[j].pos[0]))
                    .abs() as f64;
                let dy = ((moved[i].pos[1] - base[i].pos[1])
                    - (moved[j].pos[1] - base[j].pos[1]))
                    .abs() as f64;
                biggest_step = biggest_step.max(dx.max(dy));
            }
        }
        assert!(
            biggest_step < amplitude * 1.2,
            "neighbouring wiggle offsets must stay related, got {} px-normalised step",
            biggest_step
        );
        for (a, b) in base.iter().zip(&moved) {
            assert_eq!(a.falloff, b.falloff, "wiggle must not randomise falloff");
        }
    }

    #[test]
    fn python_presets_expose_wiggle_and_loop_helpers() {
        let mut project = Project::demo();
        let id = project.graph.by_name("Blur1").unwrap().id;
        {
            let param = project.graph.node_mut(id).unwrap().param_mut("radius").unwrap();
            param.keys.clear();
            param.set_key(10.0, Value::Float(0.0), crate::model::Interp::Linear);
            param.set_key(20.0, Value::Float(100.0), crate::model::Interp::Linear);
        }
        let mut scripted = ScriptState::default();
        assert!(scripted
            .execute("pexpr Blur1.radius wiggle(3, 2, 1, 0.5, 1.0, 42)", &mut project)
            .changed);
        let value = eval_node_values(&project, id, 1.0)["radius"].clone();
        let Value::Float(offset) = value else {
            panic!("Python wiggle should coerce to a scalar");
        };
        assert!((-2.0..=2.0).contains(&offset));

        assert!(scripted
            .execute("pexpr Blur1.radius loopOut('offset')", &mut project)
            .changed);
        let Value::Float(looped) = eval_node_values(&project, id, 22.5)["radius"] else {
            panic!("Python loopOut should coerce to a scalar");
        };
        assert!((looped - 125.0).abs() < 1.0);
    }

    #[test]
    fn python_expressions_evaluate_frames_and_node_values() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        let id = project.graph.by_name("Blur1").unwrap().id;

        assert!(state
            .execute("pexpr Blur1.radius min(frame * 2, 8)", &mut project)
            .changed);
        let param = project.graph.node(id).unwrap().param("radius").unwrap();
        assert_eq!(param.expression_language, ExpressionLanguage::Python);
        assert_eq!(
            eval_node_values(&project, id, 2.0)["radius"],
            Value::Float(4.0)
        );
        assert_eq!(
            eval_node_values(&project, id, 9.0)["radius"],
            Value::Float(8.0)
        );
    }

    #[test]
    fn python_expressions_can_read_other_nodes() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        assert!(state.execute("set Blur1.radius 8", &mut project).changed);
        assert!(state
            .execute(
                "pexpr Merge1.opacity node(\"Blur1\")[\"radius\"] / 16",
                &mut project
            )
            .changed);
        let id = project.graph.by_name("Merge1").unwrap().id;

        assert_eq!(
            eval_node_values(&project, id, 1.0)["opacity"],
            Value::Float(0.5)
        );
    }

    #[test]
    fn python_expression_syntax_is_checked_before_storage() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        let outcome = state.execute("pexpr Blur1.radius (", &mut project);

        assert!(!outcome.changed);
        assert_eq!(state.lines.last().unwrap().kind, LogKind::Error);
        assert!(project
            .graph
            .by_name("Blur1")
            .unwrap()
            .param("radius")
            .unwrap()
            .expression
            .is_none());
    }

    #[test]
    fn python_console_edits_parameters_and_captures_print() {
        let mut project = Project::demo();
        let mut state = ScriptState {
            language: ExpressionLanguage::Python,
            ..ScriptState::default()
        };

        let frame = project.current_frame;
        let outcome = state.execute(
            "print('radius', frame); nodes['Blur1']['radius'] = frame * 3",
            &mut project,
        );

        assert!(outcome.changed);
        assert!(state
            .lines
            .iter()
            .any(|line| line.text.contains(&format!("radius {}", frame))));
        assert_eq!(
            project.graph.by_name("Blur1").unwrap().f("radius"),
            frame as f32 * 3.0
        );
    }

    #[test]
    fn language_command_switches_console_mode() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();

        let _ = state.execute("language Python", &mut project);
        assert_eq!(state.language, ExpressionLanguage::Python);
        let _ = state.execute("language native", &mut project);
        assert_eq!(state.language, ExpressionLanguage::Native);
    }

    #[test]
    fn python_console_can_return_to_native_with_a_prefix() {
        let mut project = Project::demo();
        let mut state = ScriptState {
            language: ExpressionLanguage::Python,
            ..ScriptState::default()
        };

        assert!(state
            .execute(":native set Blur1.radius 7", &mut project)
            .changed);
        assert_eq!(
            project.graph.by_name("Blur1").unwrap().f("radius"),
            7.0
        );
    }

    #[test]
    fn python_expression_cycles_are_rejected() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        assert!(state
            .execute(
                "pexpr Blur1.radius node('Merge1')['opacity'] + 1",
                &mut project
            )
            .changed);
        let outcome = state.execute(
            "pexpr Merge1.opacity node('Blur1')['radius'] + 1",
            &mut project,
        );

        assert!(!outcome.changed);
        assert_eq!(state.lines.last().unwrap().kind, LogKind::Error);
    }

    #[test]
    fn python_expressions_round_trip_through_project_json() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        assert!(state
            .execute("pexpr Blur1.radius frame + 1", &mut project)
            .changed);

        let json = serde_json::to_string(&project).unwrap();
        let loaded: Project = serde_json::from_str(&json).unwrap();
        let param = loaded
            .graph
            .by_name("Blur1")
            .unwrap()
            .param("radius")
            .unwrap();

        assert_eq!(param.expression.as_deref(), Some("frame + 1"));
        assert_eq!(param.expression_language, ExpressionLanguage::Python);
    }

    #[test]
    fn python_runtime_errors_carry_full_expression_context() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        let id = project.graph.by_name("Blur1").unwrap().id;
        let expected_label = project
            .graph
            .node(id)
            .unwrap()
            .param("radius")
            .unwrap()
            .label
            .clone();

        assert!(state
            .execute("pexpr Blur1.radius 10 / (frame - 100)", &mut project)
            .changed);

        let (baked, errors) = eval_node_with_errors(
            project.graph.node(id).unwrap(),
            &project.graph,
            &project.format,
            100.0,
        );

        assert_eq!(errors.len(), 1);
        let error = &errors[0];
        assert_eq!(error.node, "Blur1");
        assert_eq!(error.param, expected_label);
        assert_eq!(error.language, ExpressionLanguage::Python);
        assert_eq!(error.expression, "10 / (frame - 100)");
        assert_eq!(error.frame, 100.0);
        assert!(error.cause.contains("ZeroDivisionError"));
        assert!(error.cause.contains("division by zero"));

        let rendered = error.to_string();
        assert!(rendered.contains("Python expression error"));
        assert!(rendered.contains("Blur1"));
        assert!(rendered.contains("frame 100.00"));
        assert!(rendered.contains("10 / (frame - 100)"));
        assert!(baked.f("radius").is_finite(), "render continues with a fallback");
    }

    #[test]
    fn python_expression_evaluation_is_deterministic_per_frame() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        let id = project.graph.by_name("Blur1").unwrap().id;

        assert!(state
            .execute("pexpr Blur1.radius min(frame * 0.5, 8)", &mut project)
            .changed);

        let first = eval_node_values(&project, id, 6.0)["radius"].clone();
        let second = eval_node_values(&project, id, 6.0)["radius"].clone();
        assert_eq!(first, second);
        assert_eq!(first, Value::Float(3.0));
        assert_eq!(
            eval_node_values(&project, id, 20.0)["radius"],
            Value::Float(8.0)
        );
    }

    #[test]
    fn invalid_command_does_not_change_project() {
        let mut project = Project::demo();
        let mut state = ScriptState::default();
        let before = project.graph.nodes.len();

        let outcome = state.execute("wibble", &mut project);

        assert!(!outcome.changed);
        assert!(!outcome.new_project);
        assert_eq!(project.graph.nodes.len(), before);
    }
}
