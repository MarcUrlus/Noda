//! Keyframe animation for typed parameters.
//!
//! Every parameter can carry keyframes, including text, selectors, file paths
//! and point lists. Values are evaluated at an arbitrary (fractional) frame,
//! so playback, scrubbing and range rendering all see the same result.
//! Interpolation modes mirror the
//! common compositing tools: Constant (step), Linear, Smooth (ease in/out)
//! and Bezier with user-editable handles.

use serde::{Deserialize, Serialize};

use super::param::Value;

/// How a keyframe interpolates towards the following keyframe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Interp {
    /// Hold the current value until the next key (step).
    Constant,
    /// Straight-line interpolation.
    Linear,
    /// Cubic ease-in/ease-out (smoothstep).
    Smooth,
    /// Cubic Bezier using the outgoing/next incoming handles.
    Bezier,
}

impl Default for Interp {
    fn default() -> Self {
        Interp::Bezier
    }
}

/// Horizontal, symmetric Bezier handles for a newly created key.
/// The incoming x offset mirrors the outgoing one, and both y coordinates
/// keep the tangent level with the point itself.
pub const DEFAULT_OUT_HANDLE: [f32; 2] = [0.35, 0.0];
pub const DEFAULT_IN_HANDLE: [f32; 2] = [-0.35, 1.0];

impl Interp {
    pub fn label(self) -> &'static str {
        match self {
            Interp::Constant => "Constant",
            Interp::Linear => "Linear",
            Interp::Smooth => "Smooth",
            Interp::Bezier => "Bezier",
        }
    }
    pub const ALL: [Interp; 4] = [
        Interp::Constant,
        Interp::Linear,
        Interp::Smooth,
        Interp::Bezier,
    ];
}

/// How a keyed parameter repeats outside its first and last key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    /// Hold the first or last key. This is the legacy behaviour.
    Hold,
    /// Repeat the whole key range end to end.
    Cycle,
    /// Palindrome the range, so the animation reverses at each end.
    PingPong,
}

impl Default for Repeat {
    fn default() -> Self {
        Repeat::Hold
    }
}

impl Repeat {
    pub fn label(self) -> &'static str {
        match self {
            Repeat::Hold => "Hold",
            Repeat::Cycle => "Cycle",
            Repeat::PingPong => "Ping-Pong",
        }
    }

    pub const ALL: [Repeat; 3] = [Repeat::Hold, Repeat::Cycle, Repeat::PingPong];
}

/// A single animated value at a point in time.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Keyframe {
    pub frame: f32,
    pub value: Value,
    #[serde(default)]
    pub interp: Interp,
    /// Outgoing Bezier handle as an offset (frames, value-delta fraction).
    /// `None` uses a default auto handle.
    #[serde(default)]
    pub out_handle: Option<[f32; 2]>,
    /// Incoming Bezier handle as an offset (frames, value-delta fraction).
    #[serde(default)]
    pub in_handle: Option<[f32; 2]>,
}

impl Keyframe {
    pub fn new(frame: f32, value: Value) -> Self {
        Keyframe {
            frame,
            value,
            interp: Interp::Bezier,
            out_handle: Some(DEFAULT_OUT_HANDLE),
            in_handle: Some(DEFAULT_IN_HANDLE),
        }
    }

    /// Apply the default horizontal handles while keeping the key's value.
    pub fn make_horizontal_bezier(&mut self) {
        self.interp = Interp::Bezier;
        self.out_handle = Some(DEFAULT_OUT_HANDLE);
        self.in_handle = Some(DEFAULT_IN_HANDLE);
    }

    pub fn out(&self) -> [f32; 2] {
        self.out_handle.unwrap_or([0.35, 1.0 / 3.0])
    }
    pub fn incoming(&self) -> [f32; 2] {
        self.in_handle.unwrap_or([-0.35, 2.0 / 3.0])
    }
}

/// Smoothstep easing used by `Interp::Smooth`.
fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Solve a cubic Bezier in normalized space for the eased value fraction.
///
/// `p1` is the outgoing handle (x = fraction of the segment, y = fraction of
/// the value delta) and `p2` the incoming handle of the next key. We solve
/// x(u) = t by bisection, which is robust for the monotone handles the UI
/// produces, then return y(u). Handle y coordinates are not clamped: values
/// above `1` or below `0` intentionally overshoot or undershoot the key delta.
fn bezier_ease(t: f32, p1: [f32; 2], p2: [f32; 2]) -> f32 {
    let x1 = p1[0].clamp(0.0, 1.0);
    let x2 = p2[0].clamp(0.0, 1.0);
    let curve = |u: f32, axis: usize| -> f32 {
        let (a, b) = match axis {
            0 => (x1, x2),
            _ => (p1[1], p2[1]),
        };
        let v = 1.0 - u;
        3.0 * v * v * u * a + 3.0 * v * u * u * b + u * u * u
    };
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    let mut u = t;
    for _ in 0..24 {
        u = (lo + hi) * 0.5;
        if curve(u, 0) < t {
            lo = u;
        } else {
            hi = u;
        }
    }
    curve(u, 1)
}

/// Eased fraction for a segment governed by `interp`.
///
/// Constant/Linear/Smooth stay inside `[0,1]`; Bezier handles may push the
/// returned fraction beyond either end, which is what creates overshoot.
pub fn ease(interp: Interp, t: f32, out: [f32; 2], incoming: [f32; 2]) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match interp {
        Interp::Constant => 0.0,
        Interp::Linear => t,
        Interp::Smooth => smoothstep(t),
        Interp::Bezier => bezier_ease(t, out, incoming),
    }
}

fn value_in_range(keys: &[Keyframe], frame: f32) -> Option<Value> {
    if keys.is_empty() {
        return None;
    }
    if frame <= keys[0].frame {
        return Some(keys[0].value.clone());
    }
    let last = keys.len() - 1;
    if frame >= keys[last].frame {
        return Some(keys[last].value.clone());
    }
    // Keys are kept sorted by frame. Find the segment containing `frame`.
    let mut i = 0;
    while i + 1 < keys.len() && keys[i + 1].frame <= frame {
        i += 1;
    }
    let a = &keys[i];
    let b = &keys[i + 1];
    let span = (b.frame - a.frame).max(1e-6);
    let t = ((frame - a.frame) / span).clamp(0.0, 1.0);
    let out = a.out();
    let incoming = b.incoming();
    let e = ease(a.interp, t, [out[0], out[1]], [1.0 + incoming[0], incoming[1]]);
    Some(a.value.lerp(&b.value, e))
}

/// Map a frame outside the key range back into it.
fn repeat_frame(frame: f32, first: f32, last: f32, mode: Repeat, before: bool) -> f32 {
    let span = (last - first).max(1e-6);
    let delta = if before { first - frame } else { frame - last };
    if delta <= 0.0 {
        return frame;
    }
    match mode {
        Repeat::Hold => if before { first } else { last },
        Repeat::Cycle => {
            let phase = delta.rem_euclid(span);
            if before {
                first + (span - phase).rem_euclid(span)
            } else {
                first + phase
            }
        }
        Repeat::PingPong => {
            let period = span * 2.0;
            let phase = delta.rem_euclid(period);
            if before {
                if phase <= span {
                    first + phase
                } else {
                    last - (phase - span)
                }
            } else if phase <= span {
                last - phase
            } else {
                first + (phase - span)
            }
        }
    }
}

/// Evaluate a sorted slice of keyframes at `frame`.
///
/// `pre` and `post` control what happens outside the key range. Both default
/// to `Hold`, which is the historical behaviour; right-click presets can set
/// either or both to `Cycle`/`PingPong`.
pub fn value_at_with_repeat(
    keys: &[Keyframe],
    frame: f32,
    pre: Repeat,
    post: Repeat,
) -> Option<Value> {
    if keys.is_empty() {
        return None;
    }
    let first = keys[0].frame;
    let last = keys[keys.len() - 1].frame;
    if frame < first {
        let mapped = repeat_frame(frame, first, last, pre, true);
        return value_in_range(keys, mapped);
    }
    if frame > last {
        let mapped = repeat_frame(frame, first, last, post, false);
        return value_in_range(keys, mapped);
    }
    value_in_range(keys, frame)
}

/// Hold-based evaluation, retained for call sites that only have keys.
pub fn value_at(keys: &[Keyframe], frame: f32) -> Option<Value> {
    value_at_with_repeat(keys, frame, Repeat::Hold, Repeat::Hold)
}

/// Scale key times around `pivot`. A factor below 1 compresses the animation,
/// above 1 stretches it; interpolation values and handles are unchanged.
pub fn scale_key_times(keys: &mut [Keyframe], pivot: f32, factor: f32) {
    let factor = factor.max(0.01);
    for key in keys.iter_mut() {
        key.frame = pivot + (key.frame - pivot) * factor;
    }
    keys.sort_by(|a, b| a.frame.partial_cmp(&b.frame).unwrap());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_and_clamped_evaluation() {
        assert_eq!(value_at(&[], 10.0), None);
        let keys = vec![
            Keyframe::new(1.0, Value::Float(0.0)),
            Keyframe::new(11.0, Value::Float(10.0)),
        ];
        assert_eq!(value_at(&keys, -5.0), Some(Value::Float(0.0)));
        assert_eq!(value_at(&keys, 50.0), Some(Value::Float(10.0)));
    }

    #[test]
    fn interpolation_modes_at_midpoint() {
        let mk = |interp| {
            vec![
                Keyframe {
                    interp,
                    ..Keyframe::new(0.0, Value::Float(0.0))
                },
                Keyframe::new(10.0, Value::Float(10.0)),
            ]
        };
        assert_eq!(value_at(&mk(Interp::Constant), 5.0), Some(Value::Float(0.0)));
        assert_eq!(value_at(&mk(Interp::Linear), 5.0), Some(Value::Float(5.0)));
        assert_eq!(value_at(&mk(Interp::Smooth), 5.0), Some(Value::Float(5.0)));
        // Smooth eases: quarter point is below the linear quarter.
        let q = value_at(&mk(Interp::Smooth), 2.5).unwrap().as_f32();
        assert!(q < 2.5 && q > 0.0, "smooth quarter = {}", q);
    }

    #[test]
    fn scaling_key_times_changes_rhythm_but_not_values() {
        let mut keys = vec![
            Keyframe::new(10.0, Value::Float(0.0)),
            Keyframe::new(20.0, Value::Float(1.0)),
            Keyframe::new(30.0, Value::Float(0.0)),
        ];
        scale_key_times(&mut keys, 20.0, 2.0);
        assert_eq!(keys[0].frame, 0.0);
        assert_eq!(keys[1].frame, 20.0);
        assert_eq!(keys[2].frame, 40.0);
        assert_eq!(keys[1].value, Value::Float(1.0));
        let midpoint = value_at(&keys, 10.0).unwrap().as_f32();
        assert!((midpoint - 0.5).abs() < 1e-5, "midpoint = {}", midpoint);
    }

    #[test]
    fn bezier_handles_change_the_curve() {
        let keys = vec![
            Keyframe {
                interp: Interp::Bezier,
                out_handle: Some([0.9, 0.0]),
                ..Keyframe::new(0.0, Value::Float(0.0))
            },
            Keyframe {
                in_handle: Some([-0.9, 1.0]),
                ..Keyframe::new(10.0, Value::Float(10.0))
            },
        ];
        let v = value_at(&keys, 2.5).unwrap().as_f32();
        // Slow start: at a quarter of the time the value is well below linear.
        assert!(v < 2.5, "bezier quarter = {}", v);
    }

    #[test]
    fn bezier_handles_can_overshoot_and_undershoot_key_values() {
        let undershoot = vec![
            Keyframe {
                interp: Interp::Bezier,
                out_handle: Some([0.35, -1.0]),
                in_handle: Some([-0.35, 1.0]),
                ..Keyframe::new(0.0, Value::Float(0.0))
            },
            Keyframe::new(10.0, Value::Float(10.0)),
        ];
        let quarter = value_at(&undershoot, 2.5).unwrap().as_f32();
        assert!(
            quarter < 0.0,
            "outgoing handle below zero should undershoot: {}",
            quarter
        );

        let overshoot = vec![
            Keyframe {
                interp: Interp::Bezier,
                out_handle: Some([0.35, 0.0]),
                in_handle: Some([-0.35, 1.0]),
                ..Keyframe::new(0.0, Value::Float(0.0))
            },
            Keyframe {
                interp: Interp::Bezier,
                in_handle: Some([-0.35, 1.5]),
                ..Keyframe::new(10.0, Value::Float(10.0))
            },
        ];
        let three_quarters = value_at(&overshoot, 7.5).unwrap().as_f32();
        assert!(
            three_quarters > 10.0,
            "incoming handle above one should overshoot the next key: {}",
            three_quarters
        );
    }

    #[test]
    fn new_keys_default_to_horizontal_symmetric_bezier() {
        let key = Keyframe::new(5.0, Value::Float(1.0));
        assert_eq!(key.interp, Interp::Bezier);
        assert_eq!(key.out(), DEFAULT_OUT_HANDLE);
        assert_eq!(key.incoming(), DEFAULT_IN_HANDLE);
        assert_eq!(key.out()[0], -key.incoming()[0]);
        assert_eq!(key.out()[1], 0.0);
        assert_eq!(key.incoming()[1], 1.0);
    }

    #[test]
    fn cycle_repeats_in_both_directions() {
        let keys = vec![
            Keyframe::new(0.0, Value::Float(0.0)),
            Keyframe::new(10.0, Value::Float(10.0)),
        ];
        // At the last frame before the first key the value is just below the
        // final key; one frame after the last key it is just above the first.
        let before = value_at_with_repeat(&keys, -1.0, Repeat::Cycle, Repeat::Cycle)
            .unwrap()
            .as_f32();
        let after = value_at_with_repeat(&keys, 11.0, Repeat::Cycle, Repeat::Cycle)
            .unwrap()
            .as_f32();
        assert!(before > 9.0, "cycle before = {}", before);
        assert!(after < 1.0, "cycle after = {}", after);
    }

    #[test]
    fn pingpong_repeats_in_both_directions() {
        let keys = vec![
            Keyframe::new(0.0, Value::Float(0.0)),
            Keyframe::new(10.0, Value::Float(10.0)),
        ];
        let before = value_at_with_repeat(&keys, -1.0, Repeat::PingPong, Repeat::PingPong)
            .unwrap()
            .as_f32();
        let after = value_at_with_repeat(&keys, 11.0, Repeat::PingPong, Repeat::PingPong)
            .unwrap()
            .as_f32();
        assert!(before < 1.0, "pingpong before = {}", before);
        assert!(after > 9.0, "pingpong after = {}", after);
    }
}
