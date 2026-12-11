//! Frame / SMPTE time formatting shared by the timeline and the Text node.
//!
//! Timecodes are non-drop: the frame field counts 0..fps.round()-1 in each
//! second. This matches ordinary SMPTE non-drop labelling for 24/25/30 and
//! 50/60 fps projects, and keeps parsing unambiguous.

use serde::{Deserialize, Serialize};

/// How the timeline ruler and current-frame field are labelled.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeDisplay {
    Frames,
    Timecode,
}

impl Default for TimeDisplay {
    fn default() -> Self {
        TimeDisplay::Frames
    }
}

fn rate(fps: f32) -> i32 {
    if fps.is_finite() {
        fps.round().max(1.0) as i32
    } else {
        24
    }
}

/// Format `frame` as `HH:MM:SS:FF` at the given project rate.
pub fn smpte(frame: i32, fps: f32) -> String {
    let r = rate(fps);
    let sign = if frame < 0 { "-" } else { "" };
    let total = frame.unsigned_abs() as i64;
    let ff = (total % r as i64) as i32;
    let seconds = total / r as i64;
    let ss = (seconds % 60) as i32;
    let mm = ((seconds / 60) % 60) as i32;
    let hh = ((seconds / 3600) % 24) as i32;
    format!("{}{:02}:{:02}:{:02}:{:02}", sign, hh, mm, ss, ff)
}

/// Parse a non-drop `HH:MM:SS:FF` string into an absolute frame number.
pub fn parse_smpte(text: &str, fps: f32) -> Option<i32> {
    let text = text.trim();
    let (negative, body) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut n = [0_i32; 4];
    for (part, slot) in parts.iter().zip(n.iter_mut()) {
        *slot = part.trim().parse().ok()?;
    }
    if n[0] < 0 || n[1] < 0 || n[2] < 0 || n[3] < 0 || n[1] >= 60 || n[2] >= 60 {
        return None;
    }
    let r = rate(fps);
    if n[3] >= r {
        return None;
    }
    let frames = ((n[0] as i64 * 60 + n[1] as i64) * 60 + n[2] as i64) * r as i64 + n[3] as i64;
    let frames = frames.min(i32::MAX as i64) as i32;
    Some(if negative { -frames } else { frames })
}

/// Format a frame according to the timeline display mode.
pub fn format(frame: i32, fps: f32, display: TimeDisplay) -> String {
    match display {
        TimeDisplay::Frames => frame.to_string(),
        TimeDisplay::Timecode => smpte(frame, fps),
    }
}

/// Parse a frame in either display mode.
pub fn parse(text: &str, fps: f32, display: TimeDisplay) -> Option<i32> {
    match display {
        TimeDisplay::Frames => text.trim().parse().ok(),
        TimeDisplay::Timecode => parse_smpte(text, fps),
    }
}

/// Expand the tokens supported by the Text node:
/// `{tc}` / `{time}` → SMPTE of `tc_frame`, `{frame}` → plain `frame`,
/// `{frame:04}` → padded. The two frame values differ when the Text node has
/// a timecode start offset. Unknown tokens are left untouched.
pub fn expand_template(template: &str, frame: i32, tc_frame: i32, fps: f32) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push('{');
            rest = after;
            continue;
        };
        let token = &after[..close];
        match token {
            "tc" | "time" => out.push_str(&smpte(tc_frame, fps)),
            "frame" => out.push_str(&frame.to_string()),
            _ if token.starts_with("frame:") => {
                let width: usize = token["frame:".len()..].parse().unwrap_or(0);
                if (1..=8).contains(&width) {
                    out.push_str(&format!("{:0width$}", frame, width = width));
                } else {
                    out.push('{');
                    out.push_str(token);
                    out.push('}');
                }
            }
            _ => {
                out.push('{');
                out.push_str(token);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smpte_formats_hours_minutes_seconds_and_frames() {
        assert_eq!(smpte(0, 24.0), "00:00:00:00");
        assert_eq!(smpte(24 * 60 + 12, 24.0), "00:01:00:12");
        assert_eq!(smpte(25 * 3600 + 25 * 60 + 25, 25.0), "01:01:01:00");
        assert_eq!(smpte(-25, 25.0), "-00:00:01:00");
    }

    #[test]
    fn timecode_parses_back_to_frames() {
        for f in [0, 1, 23, 24, 1499, 86400 + 17] {
            assert_eq!(parse_smpte(&smpte(f, 24.0), 24.0), Some(f));
        }
        assert_eq!(parse_smpte("00:00:01:24", 24.0), None);
        assert_eq!(parse_smpte("nonsense", 24.0), None);
        assert_eq!(parse("-12", 24.0, TimeDisplay::Frames), Some(-12));
        assert_eq!(parse("00:00:01:00", 24.0, TimeDisplay::Timecode), Some(24));
    }

    #[test]
    fn template_tokens_expand_in_place() {
        assert_eq!(
            expand_template("TC {tc} · F{frame:04}", 27, 27, 24.0),
            "TC 00:00:01:03 · F0027"
        );
        assert_eq!(expand_template("{unknown}", 27, 27, 24.0), "{unknown}");
        assert_eq!(
            expand_template("{tc}/{frame}", 100, 76, 24.0),
            "00:00:03:04/100"
        );
    }
}
