use serde::{Deserialize, Serialize};

use super::anim::{self as anim, Interp, Keyframe, Repeat};

/// A drawable mask control point on a closed Bezier spline.
///
/// `pos` and the two tangent offsets are normalised to the image, while
/// `falloff` is an extra feather radius relative to the smaller image
/// dimension. On a smooth point, zero tangent offsets mean "automatic smooth
/// handles", derived from the neighbouring points, so older projects load as
/// smooth splines. A corner point keeps its offsets verbatim, including zero
/// offsets, which makes a linear vertex possible.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct MaskPoint {
    pub pos: [f32; 2],
    pub falloff: f32,
    pub in_handle: [f32; 2],
    pub out_handle: [f32; 2],
    pub smooth: bool,
    /// Per-tracker relevance in `[0, 1]`. Masks and roto splines ignore this
    /// field and keep the neutral value, so existing projects load unchanged.
    #[serde(default = "default_track_confidence")]
    pub track_confidence: f32,
}

fn default_track_confidence() -> f32 {
    1.0
}

impl<'de> Deserialize<'de> for MaskPoint {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Raw {
            pos: [f32; 2],
            #[serde(default)]
            falloff: f32,
            in_handle: Option<[f32; 2]>,
            out_handle: Option<[f32; 2]>,
            smooth: Option<bool>,
            #[serde(default = "default_track_confidence")]
            track_confidence: f32,
        }

        let raw = Raw::deserialize(deserializer)?;
        // Old polygon points had circular falloff radii with no spline handles.
        // Dropping that value avoids turning their 6% blobs into huge feathers.
        let legacy = raw.in_handle.is_none() && raw.out_handle.is_none();
        Ok(Self {
            pos: raw.pos,
            falloff: if legacy { 0.0 } else { raw.falloff },
            in_handle: raw.in_handle.unwrap_or_default(),
            out_handle: raw.out_handle.unwrap_or_default(),
            smooth: if legacy { true } else { raw.smooth.unwrap_or(true) },
            track_confidence: raw.track_confidence,
        })
    }
}

impl MaskPoint {
    pub fn new(pos: [f32; 2], falloff: f32) -> Self {
        Self {
            pos,
            falloff,
            in_handle: [0.0, 0.0],
            out_handle: [0.0, 0.0],
            smooth: true,
            track_confidence: default_track_confidence(),
        }
    }

    /// A sharp vertex with no stored tangents, so segments stay linear.
    pub fn linear(pos: [f32; 2], falloff: f32) -> Self {
        Self {
            smooth: false,
            ..Self::new(pos, falloff)
        }
    }

    fn auto_tangent(prev: [f32; 2], next: [f32; 2]) -> [f32; 2] {
        let k = 1.0 / 6.0;
        [(next[0] - prev[0]) * k, (next[1] - prev[1]) * k]
    }

    /// Collapse both handles into the point, leaving a linear corner.
    pub fn make_corner(&mut self) {
        self.smooth = false;
        self.in_handle = [0.0, 0.0];
        self.out_handle = [0.0, 0.0];
    }

    /// Return handles to their idle, automatically smoothed positions.
    pub fn make_smooth(&mut self) {
        self.smooth = true;
        self.in_handle = [0.0, 0.0];
        self.out_handle = [0.0, 0.0];
    }

    /// Resolve the incoming/outgoing handle offsets. On a smooth point a zero
    /// offset uses the Catmull-Rom tangent implied by the neighbouring
    /// on-curve points; a corner point keeps zero offsets as a sharp vertex.
    pub fn effective_handles(
        &self,
        prev: [f32; 2],
        next: [f32; 2],
    ) -> ([f32; 2], [f32; 2]) {
        if !self.smooth {
            return (self.in_handle, self.out_handle);
        }
        let incoming = if self.in_handle == [0.0, 0.0] {
            let t = Self::auto_tangent(prev, next);
            [-t[0], -t[1]]
        } else {
            self.in_handle
        };
        let outgoing = if self.out_handle == [0.0, 0.0] {
            Self::auto_tangent(prev, next)
        } else {
            self.out_handle
        };
        (incoming, outgoing)
    }

    /// Interpolate every editable component of a point.
    pub fn lerp(&self, other: &Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self {
            pos: [mix(self.pos[0], other.pos[0]), mix(self.pos[1], other.pos[1])],
            falloff: mix(self.falloff, other.falloff),
            in_handle: [
                mix(self.in_handle[0], other.in_handle[0]),
                mix(self.in_handle[1], other.in_handle[1]),
            ],
            out_handle: [
                mix(self.out_handle[0], other.out_handle[0]),
                mix(self.out_handle[1], other.out_handle[1]),
            ],
            smooth: if t >= 0.5 { other.smooth } else { self.smooth },
            track_confidence: mix(self.track_confidence, other.track_confidence),
        }
    }
}

/// A typed parameter value. Mirrors Fusion's `Input { Value = ... }` model
/// while staying simple enough to serialize as JSON.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t", content = "v")]
pub enum Value {
    Float(f32),
    Int(i32),
    Bool(bool),
    Enum(usize),
    Color([f32; 4]),
    Vec2([f32; 2]),
    Text(String),
    Points(Vec<MaskPoint>),
}

impl Value {
    pub fn as_f32(&self) -> f32 {
        match self {
            Value::Float(v) => *v,
            Value::Int(v) => *v as f32,
            Value::Bool(b) => {
                if *b {
                    1.0
                } else {
                    0.0
                }
            }
            Value::Enum(e) => *e as f32,
            Value::Color(c) => c[0],
            Value::Vec2(v) => v[0],
            Value::Text(_) | Value::Points(_) => 0.0,
        }
    }
    pub fn as_i32(&self) -> i32 {
        match self {
            Value::Int(v) => *v,
            Value::Enum(e) => *e as i32,
            other => other.as_f32().round() as i32,
        }
    }
    pub fn as_bool(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            other => other.as_f32() > 0.5,
        }
    }
    pub fn as_color(&self) -> [f32; 4] {
        match self {
            Value::Color(c) => *c,
            _ => [0.0, 0.0, 0.0, 1.0],
        }
    }
    pub fn as_vec2(&self) -> [f32; 2] {
        match self {
            Value::Vec2(v) => *v,
            _ => [0.0, 0.0],
        }
    }
    pub fn as_text(&self) -> String {
        match self {
            Value::Text(t) => t.clone(),
            Value::Float(v) => format!("{:.8}", v),
            Value::Int(v) => format!("{}", v),
            Value::Bool(b) => format!("{}", b),
            Value::Enum(e) => format!("{}", e),
            _ => String::new(),
        }
    }

    /// Every parameter value can be keyed. Discrete types hold their value
    /// between keys instead of blending, but they are still fully animatable.
    pub fn is_animatable(&self) -> bool {
        true
    }

    /// Interpolation used when the first key is created for this value.
    /// Text, booleans and enumerations are discrete, so new keys step exactly
    /// on the keyed frame rather than halfway through the preceding segment.
    pub fn default_interp(&self) -> Interp {
        if matches!(self, Value::Bool(_) | Value::Enum(_) | Value::Text(_)) {
            Interp::Constant
        } else {
            Interp::Bezier
        }
    }

    /// Number of independently editable scalar channels (used by the curve editor).
    /// A point list exposes X, Y and Feather for every point, so each vertex can
    /// be keyed and edited on its own in the dope sheet and curve editor.
    pub fn component_count(&self) -> usize {
        match self {
            Value::Float(_) | Value::Int(_) | Value::Bool(_) | Value::Enum(_) | Value::Text(_) => 1,
            Value::Vec2(_) => 2,
            Value::Color(_) => 4,
            Value::Points(p) => p.len() * 3,
        }
    }

    pub fn component(&self, i: usize) -> f32 {
        match self {
            Value::Float(v) => *v,
            Value::Int(v) => *v as f32,
            Value::Bool(v) => if *v { 1.0 } else { 0.0 },
            Value::Enum(v) => *v as f32,
            Value::Vec2(v) => v.get(i).copied().unwrap_or(0.0),
            Value::Color(v) => v.get(i).copied().unwrap_or(0.0),
            Value::Points(p) => p.get(i / 3).map(|p| match i % 3 {
                0 => p.pos[0],
                1 => p.pos[1],
                _ => p.falloff,
            }).unwrap_or(0.0),
            Value::Text(_) => 0.0,
        }
    }

    pub fn component_name(&self, i: usize) -> String {
        match self {
            Value::Vec2(_) => ["X", "Y"].get(i).copied().unwrap_or("?").into(),
            Value::Color(_) => ["R", "G", "B", "A"].get(i).copied().unwrap_or("?").into(),
            Value::Points(_) => format!(
                "P{} {}",
                i / 3 + 1,
                ["X", "Y", "Feather"].get(i % 3).copied().unwrap_or("?")
            ),
            _ => "Value".into(),
        }
    }

    /// Logical axis of a scalar channel: X/R=1, Y/G=2, Z/B=3, A=4. Point
    /// feather is treated as the third axis so the Z/B filter selects it.
    pub fn component_axis(&self, i: usize) -> usize {
        match self {
            Value::Points(_) => i % 3 + 1,
            Value::Text(_) => 0,
            _ => i + 1,
        }
    }

    /// Return a copy with scalar channel `i` replaced by `v`.
    pub fn with_component(&self, i: usize, v: f32) -> Value {
        match self {
            Value::Float(_) => Value::Float(v),
            Value::Int(_) => Value::Int(v.round() as i32),
            Value::Bool(_) => Value::Bool(v >= 0.5),
            Value::Enum(_) => Value::Enum(v.round().max(0.0) as usize),
            Value::Text(t) => Value::Text(t.clone()),
            Value::Vec2(c) => {
                let mut c = *c;
                if i < 2 { c[i] = v; }
                Value::Vec2(c)
            }
            Value::Color(c) => {
                let mut c = *c;
                if i < 4 { c[i] = v; }
                Value::Color(c)
            }
            Value::Points(p) => {
                let mut p = p.clone();
                if let Some(pt) = p.get_mut(i / 3) {
                    match i % 3 {
                        0 => pt.pos[0] = v,
                        1 => pt.pos[1] = v,
                        _ => pt.falloff = v,
                    }
                }
                Value::Points(p)
            }
        }
    }

    /// Blend two values of the same type by `t`.
    ///
    /// Continuous types intentionally accept `t` outside `[0,1]` so a Bezier
    /// easing curve can overshoot past the following key or undershoot before
    /// it. Discrete types (bool, enum, text) ignore `t` and hold until the
    /// following key, so extrapolation never changes their step behaviour.
    pub fn lerp(&self, other: &Value, t: f32) -> Value {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        match (self, other) {
            (Value::Float(a), Value::Float(b)) => Value::Float(mix(*a, *b)),
            (Value::Int(a), Value::Int(b)) => Value::Int(mix(*a as f32, *b as f32).round() as i32),
            // Discrete values hold until the following key. Even legacy keys
            // written with Smooth/Bezier interpolation therefore switch on the
            // keyed frame instead of halfway through the preceding segment.
            (Value::Bool(a), Value::Bool(_)) => Value::Bool(*a),
            (Value::Enum(a), Value::Enum(_)) => Value::Enum(*a),

            (Value::Color(a), Value::Color(b)) => {
                Value::Color([mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]), mix(a[3], b[3])])
            }
            (Value::Vec2(a), Value::Vec2(b)) => Value::Vec2([mix(a[0], b[0]), mix(a[1], b[1])]),
            // Shared points interpolate; points that only exist in one key are
            // carried through unchanged. Adding a vertex mid-animation therefore
            // does not make the whole mask step between keys.
            (Value::Points(a), Value::Points(b)) => Value::Points(
                (0..a.len().max(b.len()))
                    .map(|i| match (a.get(i), b.get(i)) {
                        (Some(p), Some(q)) => p.lerp(q, t),
                        (Some(p), None) => p.clone(),
                        (None, Some(q)) => q.clone(),
                        _ => unreachable!(),
                    })
                    .collect(),
            ),
            (Value::Text(a), Value::Text(_)) => Value::Text(a.clone()),
            // Mismatched types should not occur for a single parameter; hold.
            _ => self.clone(),
        }
    }
}

/// Language used to evaluate an optional parameter expression.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExpressionLanguage {
    #[default]
    Native,
    Python,
}

impl ExpressionLanguage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "Native",
            Self::Python => "Python",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        if value.eq_ignore_ascii_case("python") {
            Some(Self::Python)
        } else if value.eq_ignore_ascii_case("native")
            || value.eq_ignore_ascii_case("slate")
            || value.eq_ignore_ascii_case("noda")
            || value.eq_ignore_ascii_case("shark")
        {
            Some(Self::Native)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Param {
    pub key: String,
    pub label: String,
    pub value: Value,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub options: Vec<String>,
    pub group: String,
    /// Keyframes driving this parameter. Empty means a static value.
    #[serde(default)]
    pub keys: Vec<Keyframe>,
    /// Extrapolation before the first key. Missing in older projects, which
    /// keep the historical hold behaviour.
    #[serde(default)]
    pub pre_repeat: Repeat,
    /// Extrapolation after the last key.
    #[serde(default)]
    pub post_repeat: Repeat,
    /// Optional Slate expression. When present it overrides the stored value
    /// (and any keys) at evaluation time. Kept as `Option` so older projects
    /// load unchanged.
    #[serde(default)]
    pub expression: Option<String>,
    /// Language of `expression`. Missing in older projects, which means Native.
    #[serde(default)]
    pub expression_language: ExpressionLanguage,
}

impl Param {
    pub fn float(key: &str, label: &str, v: f32, min: f32, max: f32) -> Self {
        let span = (max - min).abs().max(1e-6);
        Param {
            key: key.into(),
            label: label.into(),
            value: Value::Float(v),
            min,
            max,
            step: (span / 1000.0).max(0.0001),
            options: vec![],
            group: String::new(),
            keys: Vec::new(),
            expression: None,
            expression_language: ExpressionLanguage::Native,
            pre_repeat: Repeat::Hold,
            post_repeat: Repeat::Hold,
        }
    }

    /// Float parameter with no artificial ceiling or floor.
    ///
    /// The stored bounds are the finite limits of `f32` so the project stays
    /// valid JSON. UI code uses `is_unbounded()` to omit sliders and range
    /// clamps; the renderer still evaluates the raw float value.
    pub fn unbounded_float(key: &str, label: &str, v: f32) -> Self {
        let mut param = Self::float(key, label, v, 0.0, 1.0);
        param.min = f32::MIN;
        param.max = f32::MAX;
        param.step = 0.01;
        param
    }

    /// True when this parameter uses the finite `f32` limits as an unbounded
    /// sentinel rather than a real editing range.
    pub fn is_unbounded(&self) -> bool {
        self.min <= f32::MIN || self.max >= f32::MAX
    }

    /// True when the Inspector and animation editors should show a slider and
    /// clamp drag edits to `min..=max`.
    pub fn has_bounded_range(&self) -> bool {
        !self.is_unbounded()
            && self.min.is_finite()
            && self.max.is_finite()
            && self.max > self.min
    }
    pub fn int(key: &str, label: &str, v: i32, min: i32, max: i32) -> Self {
        Param {
            key: key.into(),
            label: label.into(),
            value: Value::Int(v),
            min: min as f32,
            max: max as f32,
            step: 1.0,
            options: vec![],
            group: String::new(),
            keys: Vec::new(),
            expression: None,
            expression_language: ExpressionLanguage::Native,
            pre_repeat: Repeat::Hold,
            post_repeat: Repeat::Hold,
        }
    }
    pub fn bool(key: &str, label: &str, v: bool) -> Self {
        Param {
            key: key.into(),
            label: label.into(),
            value: Value::Bool(v),
            min: 0.0,
            max: 1.0,
            step: 1.0,
            options: vec![],
            group: String::new(),
            keys: Vec::new(),
            expression: None,
            expression_language: ExpressionLanguage::Native,
            pre_repeat: Repeat::Hold,
            post_repeat: Repeat::Hold,
        }
    }
    pub fn enumeration(key: &str, label: &str, v: usize, options: &[&str]) -> Self {
        Param {
            key: key.into(),
            label: label.into(),
            value: Value::Enum(v),
            min: 0.0,
            max: (options.len().saturating_sub(1)) as f32,
            step: 1.0,
            options: options.iter().map(|s| s.to_string()).collect(),
            group: String::new(),
            keys: Vec::new(),
            expression: None,
            expression_language: ExpressionLanguage::Native,
            pre_repeat: Repeat::Hold,
            post_repeat: Repeat::Hold,
        }
    }
    pub fn color(key: &str, label: &str, c: [f32; 4]) -> Self {
        Param {
            key: key.into(),
            label: label.into(),
            value: Value::Color(c),
            min: 0.0,
            max: 1.0,
            step: 0.001,
            options: vec![],
            group: String::new(),
            keys: Vec::new(),
            expression: None,
            expression_language: ExpressionLanguage::Native,
            pre_repeat: Repeat::Hold,
            post_repeat: Repeat::Hold,
        }
    }
    /// Colour parameter whose components can represent linear HDR values,
    /// not just display-referred 0..1 swatch values.
    pub fn linear_color(key: &str, label: &str, c: [f32; 4], min: f32, max: f32) -> Self {
        let mut p = Self::color(key, label, c);
        p.min = min;
        p.max = max;
        p
    }

    pub fn vec2(key: &str, label: &str, v: [f32; 2]) -> Self {
        Param {
            key: key.into(),
            label: label.into(),
            value: Value::Vec2(v),
            min: -10.0,
            max: 10.0,
            step: 0.001,
            options: vec![],
            group: String::new(),
            keys: Vec::new(),
            expression: None,
            expression_language: ExpressionLanguage::Native,
            pre_repeat: Repeat::Hold,
            post_repeat: Repeat::Hold,
        }
    }
    pub fn points(key: &str, label: &str, points: Vec<MaskPoint>) -> Self {
        Param {
            key: key.into(),
            label: label.into(),
            value: Value::Points(points),
            min: 0.0,
            max: 0.0,
            step: 0.0,
            options: vec![],
            group: String::new(),
            keys: Vec::new(),
            expression: None,
            expression_language: ExpressionLanguage::Native,
            pre_repeat: Repeat::Hold,
            post_repeat: Repeat::Hold,
        }
    }
    pub fn text(key: &str, label: &str, v: &str) -> Self {
        Param {
            key: key.into(),
            label: label.into(),
            value: Value::Text(v.into()),
            min: 0.0,
            max: 0.0,
            step: 0.0,
            options: vec![],
            group: String::new(),
            keys: Vec::new(),
            expression: None,
            expression_language: ExpressionLanguage::Native,
            pre_repeat: Repeat::Hold,
            post_repeat: Repeat::Hold,
        }
    }
    pub fn group(mut self, g: &str) -> Self {
        self.group = g.into();
        self
    }

    // ---- animation -----------------------------------------------------

    pub fn is_animated(&self) -> bool {
        !self.keys.is_empty()
    }

    /// Value at `frame`, or the static value when there are no keys.
    pub fn value_at(&self, frame: f32) -> Value {
        anim::value_at_with_repeat(&self.keys, frame, self.pre_repeat, self.post_repeat)
            .unwrap_or_else(|| self.value.clone())
    }

    /// Apply a repeat mode both before and after the key range.
    pub fn set_repeat(&mut self, mode: Repeat) {
        self.pre_repeat = mode;
        self.post_repeat = mode;
    }

    /// Step evaluation: the most recent key at or before `frame` stays in
    /// force until the next key, regardless of interpolation. Used by discrete
    /// controls such as the Switch node's input selector.
    pub fn value_at_held(&self, frame: f32) -> Value {
        if self.keys.is_empty() {
            return self.value.clone();
        }
        let mut held = self.keys.first().map(|k| k.value.clone()).unwrap();
        for key in &self.keys {
            if key.frame <= frame {
                held = key.value.clone();
            } else {
                break;
            }
        }
        held
    }

    /// Keyframe exactly at `frame` (within a small epsilon), if present.
    pub fn key_at(&self, frame: f32) -> Option<&Keyframe> {
        self.keys.iter().find(|k| (k.frame - frame).abs() < 0.5)
    }
    pub fn key_at_mut(&mut self, frame: f32) -> Option<&mut Keyframe> {
        self.keys.iter_mut().find(|k| (k.frame - frame).abs() < 0.5)
    }

    /// Interpolation for a new key at `frame`, reusing an existing key's mode
    /// or falling back to the value type's natural default.
    pub fn key_interp_at(&self, frame: f32) -> Interp {
        self.key_at(frame)
            .map(|k| k.interp)
            .unwrap_or_else(|| self.value.default_interp())
    }

    /// Insert or replace a keyframe at `frame`, keeping keys sorted.
    pub fn set_key(&mut self, frame: f32, value: Value, interp: Interp) {
        if let Some(k) = self.key_at_mut(frame) {
            k.value = value;
            k.interp = interp;
            if interp == Interp::Bezier && k.out_handle.is_none() && k.in_handle.is_none() {
                k.make_horizontal_bezier();
            }
        } else {
            let mut k = Keyframe::new(frame, value);
            k.interp = interp;
            let pos = self
                .keys
                .iter()
                .position(|x| x.frame > frame)
                .unwrap_or(self.keys.len());
            self.keys.insert(pos, k);
        }
    }

    pub fn remove_key(&mut self, frame: f32) {
        self.keys.retain(|k| (k.frame - frame).abs() >= 0.5);
    }

    pub fn clear_keys(&mut self) {
        self.keys.clear();
    }

    /// Scale key times around `pivot`, changing timing without changing values.
    pub fn scale_times(&mut self, pivot: f32, factor: f32) {
        anim::scale_key_times(&mut self.keys, pivot, factor);
    }
}

#[cfg(test)]
mod tests {
    use super::{MaskPoint, Param, Value};
    use crate::model::Interp;

    #[test]
    fn float_values_keep_f32_precision_and_eight_decimal_text() {
        let value = 0.123456789_f32;
        let json = serde_json::to_string(&Value::Float(value)).unwrap();
        let restored: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, Value::Float(value));
        assert_eq!(restored.as_text(), format!("{:.8}", value));
        assert!(restored.as_text().split('.').nth(1).unwrap().len() >= 8);
    }

    #[test]
    fn unbounded_float_survives_serialization_without_infinity() {
        let param = Param::unbounded_float("val", "Value", 9.5);
        assert!(param.is_unbounded());
        assert!(!param.has_bounded_range());

        let json = serde_json::to_string(&param).unwrap();
        assert!(!json.contains("inf"), "{json}");
        assert!(!json.contains("NaN"), "{json}");

        let restored: Param = serde_json::from_str(&json).unwrap();
        assert!(restored.is_unbounded());
        assert_eq!(restored.min, f32::MIN);
        assert_eq!(restored.max, f32::MAX);
        assert_eq!(restored.value.as_f32(), 9.5);
    }

    #[test]
    fn keyframes_stay_sorted_and_survive_serialization() {
        let mut param = Param::float("x", "X", 0.0, 0.0, 1.0);
        param.set_key(10.0, Value::Float(1.0), Interp::Linear);
        param.set_key(1.0, Value::Float(0.0), Interp::Linear);

        assert_eq!(param.keys[0].frame, 1.0);
        assert_eq!(param.keys[1].frame, 10.0);
        assert_eq!(param.value_at(5.5), Value::Float(0.5));

        let json = serde_json::to_string(&param).unwrap();
        let restored: Param = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.keys.len(), 2);
        assert_eq!(restored.value_at(5.5), Value::Float(0.5));

        param.remove_key(1.0);
        assert_eq!(param.keys.len(), 1);
        param.clear_keys();
        assert!(!param.is_animated());
    }

    #[test]
    fn scaling_times_preserves_values_and_moves_keys() {
        let mut param = Param::float("x", "X", 0.0, 0.0, 1.0);
        param.set_key(10.0, Value::Float(0.0), Interp::Linear);
        param.set_key(20.0, Value::Float(1.0), Interp::Linear);
        param.scale_times(15.0, 2.0);
        assert_eq!(param.keys[0].frame, 5.0);
        assert_eq!(param.keys[1].frame, 25.0);
        assert_eq!(param.keys[1].value, Value::Float(1.0));
    }

    #[test]
    fn mask_points_expose_one_channel_per_point_component() {
        let value = Value::Points(vec![
            MaskPoint::new([0.2, 0.3], 0.05),
            MaskPoint::new([0.8, 0.7], 0.0),
        ]);
        assert_eq!(value.component_count(), 6);
        assert_eq!(value.component_name(0), "P1 X");
        assert_eq!(value.component_name(4), "P2 Y");
        assert_eq!(value.component_name(5), "P2 Feather");
        assert!((value.component(4) - 0.7).abs() < 1e-6);
        assert_eq!(value.component_axis(3), 1);
        assert_eq!(value.component_axis(5), 3);
        let edited = value.with_component(1, 0.9);
        assert!((edited.component(1) - 0.9).abs() < 1e-6);
        assert!((edited.component(0) - 0.2).abs() < 1e-6);
    }

    #[test]
    fn mask_keys_with_different_point_counts_interpolate_shared_points() {
        let a = Value::Points(vec![
            MaskPoint::new([0.0, 0.0], 0.0),
            MaskPoint::new([1.0, 0.0], 0.0),
        ]);
        let b = Value::Points(vec![
            MaskPoint::new([0.0, 1.0], 0.0),
            MaskPoint::new([1.0, 1.0], 0.0),
            MaskPoint::new([0.5, 0.5], 0.0),
        ]);
        let mid = a.lerp(&b, 0.5);
        assert_eq!(mid.component_count(), 9);
        assert!((mid.component(1) - 0.5).abs() < 1e-6, "P1 Y interpolates");
        assert!((mid.component(4) - 0.5).abs() < 1e-6, "P2 Y interpolates");
        assert!((mid.component(7) - 0.5).abs() < 1e-6, "P3 Y is carried");
    }

    #[test]
    fn legacy_mask_points_load_as_smooth_spline_points() {
        let json = r#"{"pos":[0.5,0.5],"falloff":0.06}"#;
        let point: MaskPoint = serde_json::from_str(json).unwrap();
        assert_eq!(point.falloff, 0.0, "old circular falloff must not become a huge feather");
        assert!(point.smooth);
        assert_eq!(point.in_handle, [0.0, 0.0]);
        assert_eq!(point.out_handle, [0.0, 0.0]);

        let (incoming, outgoing) =
            point.effective_handles([0.0, 0.5], [1.0, 0.5]);
        assert!((incoming[0] + 1.0 / 6.0).abs() < 1e-6);
        assert!((outgoing[0] - 1.0 / 6.0).abs() < 1e-6);
        assert_eq!(incoming[1], 0.0);
        assert_eq!(outgoing[1], 0.0);
    }

    #[test]
    fn legacy_points_get_neutral_track_confidence() {
        let point: MaskPoint = serde_json::from_str(r#"{"pos":[0.5,0.5],"falloff":0.0}"#).unwrap();
        assert_eq!(point.track_confidence, 1.0);
        assert_eq!(MaskPoint::new([0.5, 0.5], 0.0).track_confidence, 1.0);
    }

    #[test]
    fn track_confidence_interpolates_and_serializes() {
        let mut a = MaskPoint::new([0.2, 0.3], 0.0);
        a.track_confidence = 0.2;
        let mut b = MaskPoint::new([0.4, 0.5], 0.0);
        b.track_confidence = 0.8;
        assert!((a.lerp(&b, 0.5).track_confidence - 0.5).abs() < 1e-6);

        let value = Value::Points(vec![a.clone(), b]);
        let json = serde_json::to_string(&value).unwrap();
        let restored: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, value);
        let Value::Points(points) = restored else { unreachable!() };
        assert!((points[0].track_confidence - 0.2).abs() < 1e-6);
        assert_eq!(value.component_count(), 6, "confidence is not a curve channel");
    }

    #[test]
    fn corner_points_keep_zero_handles_and_smooth_points_recover_them() {
        let mut point = MaskPoint::new([0.5, 0.5], 0.0);
        point.in_handle = [-0.08, 0.02];
        point.out_handle = [0.08, -0.02];

        point.make_corner();
        assert!(!point.smooth);
        assert_eq!(point.in_handle, [0.0, 0.0]);
        assert_eq!(point.out_handle, [0.0, 0.0]);
        let (incoming, outgoing) = point.effective_handles([0.2, 0.5], [0.8, 0.5]);
        assert_eq!(incoming, [0.0, 0.0], "linear corner has no incoming handle");
        assert_eq!(outgoing, [0.0, 0.0], "linear corner has no outgoing handle");

        point.make_smooth();
        assert!(point.smooth);
        assert_eq!(point.in_handle, [0.0, 0.0]);
        assert_eq!(point.out_handle, [0.0, 0.0]);
        let (incoming, outgoing) = point.effective_handles([0.2, 0.5], [0.8, 0.5]);
        assert!((incoming[0] + 0.1).abs() < 1e-6);
        assert!((outgoing[0] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn every_value_type_can_be_keyed() {
        let values = [
            Value::Float(0.5),
            Value::Int(2),
            Value::Bool(true),
            Value::Enum(1),
            Value::Color([0.1, 0.2, 0.3, 1.0]),
            Value::Vec2([0.4, 0.6]),
            Value::Text("shot".into()),
            Value::Points(vec![MaskPoint::new([0.5, 0.5], 0.0)]),
        ];
        assert!(values.iter().all(|v| v.is_animatable()));
    }

    #[test]
    fn continuous_values_extrapolate_past_the_blend_range() {
        let a = Value::Float(1.0);
        let b = Value::Float(3.0);
        assert_eq!(a.lerp(&b, 1.5), Value::Float(4.0));
        assert_eq!(a.lerp(&b, -0.5), Value::Float(0.0));

        let a = Value::Color([0.0, 1.0, 0.5, 1.0]);
        let b = Value::Color([1.0, 0.0, 0.5, 1.0]);
        let over = a.lerp(&b, 1.25).as_color();
        assert!((over[0] - 1.25).abs() < 1e-6);
        assert!((over[1] + 0.25).abs() < 1e-6);
    }

    #[test]
    fn discrete_values_hold_until_the_next_key() {
        let mut param = Param::text("text", "Text", "first");
        param.set_key(1.0, Value::Text("first".into()), Interp::Smooth);
        param.set_key(10.0, Value::Text("second".into()), Interp::Smooth);
        assert_eq!(param.value_at(5.0), Value::Text("first".into()));
        assert_eq!(param.value_at(10.0), Value::Text("second".into()));

        let mut toggle = Param::bool("on", "On", false);
        toggle.set_key(1.0, Value::Bool(false), Interp::Bezier);
        toggle.set_key(5.0, Value::Bool(true), Interp::Bezier);
        assert!(!toggle.value_at(4.9).as_bool());
        assert!(toggle.value_at(5.0).as_bool());
    }

    #[test]
    fn new_keys_use_the_natural_interpolation_for_their_type() {
        let text = Param::text("text", "Text", "hello");
        assert_eq!(text.key_interp_at(1.0), Interp::Constant);
        let number = Param::float("x", "X", 0.0, 0.0, 1.0);
        assert_eq!(number.key_interp_at(1.0), Interp::Bezier);
    }
}
