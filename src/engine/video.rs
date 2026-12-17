//! Frame-accurate movie input through the FFmpeg command line tools.
//!
//! Stills go through the `image` crate; movies (MP4/H.264, MOV/ProRes, AVI,
//! MKV and friends) are decoded one frame at a time by FFmpeg and converted to
//! the same linear, premultiplied float image used everywhere else.

use std::io::Read;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

use serde_json::Value;

use super::{srgb_to_linear, AlphaState, Image};
use crate::engine::output::{ffmpeg_exe, ffprobe_exe};

/// Extensions offered in the import dialog and recognised by the renderer.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mov", "avi", "mkv", "webm", "mxf", "mpg", "mpeg", "ts",
];

#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    pub width: usize,
    pub height: usize,
    pub fps: f32,
    pub frames: usize,
    pub duration: f32,
}

impl VideoInfo {
    /// Last project frame when the clip starts on `start`.
    pub fn end_frame(&self, start: i32) -> i32 {
        start + self.frames.saturating_sub(1) as i32
    }
}

/// True when the path looks like a movie rather than a still image.
pub fn is_video(path: impl AsRef<Path>) -> bool {
    path.as_ref()
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let e = e.to_ascii_lowercase();
            VIDEO_EXTENSIONS.iter().any(|x| *x == e)
        })
        .unwrap_or(false)
}

/// Read the first video stream's geometry, frame rate and length.
pub fn probe(path: &Path) -> Result<VideoInfo, String> {
    let exe = ffprobe_exe()?;
    let out = Command::new(exe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,r_frame_rate,avg_frame_rate,nb_frames,duration:format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("could not start ffprobe: {}", e))?;
    if !out.status.success() {
        return Err(tool_error("ffprobe", &out.stderr));
    }
    let json: Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe JSON: {}", e))?;
    let stream = json
        .get("streams")
        .and_then(|s| s.get(0))
        .ok_or_else(|| "no video stream found".to_string())?;
    let width = field_u64(stream, "width").ok_or_else(|| "video width unavailable".to_string())?;
    let height =
        field_u64(stream, "height").ok_or_else(|| "video height unavailable".to_string())?;
    // Average rate is more useful for variable-frame-rate files; nominal rate
    // is the fallback when ffprobe does not report an average.
    let fps = parse_rate(field_str(stream, "avg_frame_rate"))
        .or_else(|| parse_rate(field_str(stream, "r_frame_rate")))
        .unwrap_or(24.0)
        .clamp(0.1, 240.0);
    let duration = field_f64(stream, "duration")
        .or_else(|| {
            json.get("format")
                .and_then(|f| field_f64(f, "duration"))
        })
        .unwrap_or(0.0) as f32;
    let frames = field_u64(stream, "nb_frames")
        .map(|n| n as usize)
        .filter(|n| *n > 0)
        .unwrap_or_else(|| (duration * fps).round().max(1.0) as usize);
    Ok(VideoInfo {
        width: width as usize,
        height: height as usize,
        fps,
        frames,
        duration,
    })
}

fn field_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn field_u64(v: &Value, key: &str) -> Option<u64> {
    field_str(v, key)
        .and_then(|s| s.parse().ok())
        .or_else(|| v.get(key).and_then(Value::as_u64))
}

fn field_f64(v: &Value, key: &str) -> Option<f64> {
    field_str(v, key)
        .and_then(|s| s.parse().ok())
        .or_else(|| v.get(key).and_then(Value::as_f64))
}

fn parse_rate(text: Option<&str>) -> Option<f32> {
    let text = text?;
    let (num, den) = text.split_once('/').unwrap_or((text, "1"));
    let den: f32 = den.parse().ok()?;
    if den <= 0.0 {
        return None;
    }
    let fps: f32 = num.parse().ok()?;
    if fps <= 0.0 {
        None
    } else {
        Some(fps / den)
    }
}

/// Decode one frame (`index` is zero based) into the compositor's float format.
pub fn frame(
    path: &Path,
    index: usize,
    premultiply: bool,
    force_linear: bool,
) -> Result<Image, String> {
    let exe = ffmpeg_exe()?;
    // `-vf select` is frame accurate; seeking with `-ss` is faster but can
    // land on the neighbouring keyframe for long GOP material.
    let filter = format!("select=eq(n\\,{})", index);
    let out = Command::new(exe)
        .arg("-v")
        .arg("error")
        .arg("-i")
        .arg(path)
        .arg("-vf")
        .arg(filter)
        .arg("-vsync")
        .arg("0")
        .arg("-frames:v")
        .arg("1")
        .arg("-an")
        .arg("-f")
        .arg("image2pipe")
        .arg("-c:v")
        .arg("png")
        .arg("pipe:1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("could not start FFmpeg: {}", e))?;
    if !out.status.success() {
        return Err(tool_error("FFmpeg", &out.stderr));
    }
    if out.stdout.is_empty() {
        return Err(format!("no frame {} in {}", index, path.display()));
    }
    let decoded = image::load_from_memory(&out.stdout)
        .map_err(|e| format!("decoding movie frame {}: {}", index, e))?;
    Ok(from_rgba(
        decoded,
        premultiply,
        force_linear,
        &path.to_string_lossy().to_ascii_lowercase(),
    ))
}

fn rgba_bytes_to_image(
    raw: &[u8],
    w: usize,
    h: usize,
    premultiply: bool,
    force_linear: bool,
    lower: &str,
) -> Image {
    let linear = force_linear || lower.ends_with(".hdr");
    let mut img = Image::new(w, h);
    let mut max_a = 0.0f32;
    for (px, src) in img.px.iter_mut().zip(raw.chunks_exact(4)) {
        let a = src[3] as f32 / 255.0;
        max_a = max_a.max(a);
        let r = src[0] as f32 / 255.0;
        let g = src[1] as f32 / 255.0;
        let b = src[2] as f32 / 255.0;
        let (r, g, b) = if linear {
            (r, g, b)
        } else {
            (srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b))
        };
        let k = if premultiply { a } else { 1.0 };
        *px = [r * k, g * k, b * k, a];
    }
    if max_a < 1e-4 {
        for p in &mut img.px {
            let (r, g, b) = (p[0], p[1], p[2]);
            *p = [r, g, b, 1.0];
        }
    }
    img
}

/// Decode one frame directly at analysis resolution using FFmpeg's fast input
/// seek and a single raw RGBA pipe. Tracker analysis needs many sequential
/// frames; using `frame()` there would rescan the movie from frame zero for
/// every step and decode full-resolution pixels that are immediately resized.
///
/// `clip_fps` is the rate of the *file*, never the project's: frame numbers
/// belong to the clip, and seeking at a different rate silently decodes a
/// different frame. That mismatch made analysis track motion the viewer never
/// showed whenever the clip and the project disagreed on frame rate.
pub fn frame_scaled(
    path: &Path,
    index: usize,
    clip_fps: f32,
    width: usize,
    height: usize,
    premultiply: bool,
    force_linear: bool,
) -> Result<Image, String> {
    let w = width.max(1);
    let h = height.max(1);
    // Seek half a frame early so a rounded time never lands on the next frame;
    // FFmpeg then returns the first frame at or after the seek, which is the
    // one the caller asked for.
    let seconds = (index as f64 - 0.5).max(0.0) / clip_fps.max(0.001) as f64;
    let filter = format!("scale={}:{}:flags=fast_bilinear", w, h);
    let expected = w
        .checked_mul(h)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "analysis frame is too large".to_string())?;
    let out = Command::new(ffmpeg_exe()?)
        .arg("-v")
        .arg("error")
        .arg("-ss")
        .arg(format!("{:.6}", seconds))
        .arg("-i")
        .arg(path)
        .arg("-vf")
        .arg(filter)
        .arg("-frames:v")
        .arg("1")
        .arg("-vsync")
        .arg("0")
        .arg("-an")
        .arg("-f")
        .arg("rawvideo")
        .arg("-pix_fmt")
        .arg("rgba")
        .arg("pipe:1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("could not start FFmpeg: {}", e))?;
    if !out.status.success() {
        return Err(tool_error("FFmpeg", &out.stderr));
    }
    if out.stdout.len() < expected {
        return Err(format!("no frame {} in {}", index, path.display()));
    }
    Ok(rgba_bytes_to_image(
        &out.stdout,
        w,
        h,
        premultiply,
        force_linear,
        &path.to_string_lossy().to_ascii_lowercase(),
    ))
}

/// A single FFmpeg process streaming a contiguous range of proxy frames.
/// Tracker analysis consumes one frame per step, so this avoids a process
/// launch and a fresh decode for every analysed frame.
pub struct FrameStream {
    child: Child,
    stdout: ChildStdout,
    width: usize,
    height: usize,
    frame_bytes: usize,
    premultiply: bool,
    force_linear: bool,
    lower: String,
    next_index: isize,
    step: isize,
    remaining: usize,
}

impl FrameStream {
    /// `clip_fps` is the file's own rate. Analysis reads frames by number, so
    /// seeking at the project's rate would land on a different frame than the
    /// viewer displays as soon as the two rates differ.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        path: &Path,
        start_index: usize,
        clip_fps: f32,
        count: usize,
        step: isize,
        width: usize,
        height: usize,
        premultiply: bool,
        force_linear: bool,
    ) -> Result<Self, String> {
        Self::start(
            path,
            start_index,
            clip_fps,
            count,
            step,
            width,
            height,
            premultiply,
            force_linear,
            true,
        )
    }

    /// Native-resolution, forward-only stream used by FileIn playback.
    ///
    /// `frame()` rescans the movie from its first frame for every request, so
    /// playing a clip spends most of its time launching FFmpeg and decoding
    /// frames nobody looks at. A native stream seeks once and then delivers
    /// consecutive frames from the same process. Width and height must be the
    /// clip's intrinsic size; no scale filter is inserted, so the pixels match
    /// the single-frame decode path.
    #[allow(clippy::too_many_arguments)]
    pub fn native(
        path: &Path,
        start_index: usize,
        clip_fps: f32,
        count: usize,
        width: usize,
        height: usize,
        premultiply: bool,
        force_linear: bool,
    ) -> Result<Self, String> {
        Self::start(
            path,
            start_index,
            clip_fps,
            count,
            1,
            width,
            height,
            premultiply,
            force_linear,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn start(
        path: &Path,
        start_index: usize,
        clip_fps: f32,
        count: usize,
        step: isize,
        width: usize,
        height: usize,
        premultiply: bool,
        force_linear: bool,
        scaled: bool,
    ) -> Result<Self, String> {
        let w = width.max(1);
        let h = height.max(1);
        let count = count.max(1);
        let frame_bytes = w
            .checked_mul(h)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| "analysis frame is too large".to_string())?;
        let scale = if scaled {
            format!("scale={}:{}:flags=fast_bilinear", w, h)
        } else {
            "null".to_string()
        };
        let filter = if step < 0 {
            format!("trim=end_frame={},reverse,{}", count, scale)
        } else {
            scale
        };
        // Reverse ranges still decode forwards: seek to the beginning of the
        // requested span, take `count` frames, then let FFmpeg reverse them.
        let seek_index = if step < 0 {
            start_index.saturating_sub(count - 1)
        } else {
            start_index
        };
        // Half a frame early, so the seek always starts on `seek_index`.
        let seconds = (seek_index as f64 - 0.5).max(0.0) / clip_fps.max(0.001) as f64;
        let mut child = Command::new(ffmpeg_exe()?)
            .arg("-v")
            .arg("error")
            .arg("-ss")
            .arg(format!("{:.6}", seconds))
            .arg("-i")
            .arg(path)
            .arg("-vf")
            .arg(filter)
            .arg("-frames:v")
            .arg(count.to_string())
            .arg("-vsync")
            .arg("0")
            .arg("-an")
            .arg("-f")
            .arg("rawvideo")
            .arg("-pix_fmt")
            .arg("rgba")
            .arg("pipe:1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("could not start FFmpeg: {}", e))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "FFmpeg did not open a video pipe".to_string())?;
        Ok(FrameStream {
            child,
            stdout,
            width: w,
            height: h,
            frame_bytes,
            premultiply,
            force_linear,
            lower: path.to_string_lossy().to_ascii_lowercase(),
            next_index: start_index as isize,
            step: if step < 0 { -1 } else { 1 },
            remaining: count,
        })
    }

    /// True when the next frame from this stream is `index`.
    pub fn matches(&self, index: usize) -> bool {
        self.remaining > 0 && self.next_index >= 0 && index as isize == self.next_index
    }

    /// Next clip frame this stream will deliver, used by playback diagnostics.
    pub fn next_index(&self) -> isize {
        self.next_index
    }

    pub fn next_image(&mut self) -> Result<Image, String> {
        if self.remaining == 0 {
            return Err("tracker frame stream is exhausted".into());
        }
        let mut raw = vec![0u8; self.frame_bytes];
        self.stdout
            .read_exact(&mut raw)
            .map_err(|e| format!("reading tracker frame stream: {}", e))?;
        self.remaining -= 1;
        self.next_index += self.step;
        Ok(rgba_bytes_to_image(
            &raw,
            self.width,
            self.height,
            self.premultiply,
            self.force_linear,
            &self.lower,
        ))
    }
}

impl Drop for FrameStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Shared conversion with `engine::load_image`, but for an already decoded
/// display-referred image.
fn from_rgba(decoded: image::DynamicImage, premultiply: bool, force_linear: bool, lower: &str) -> Image {
    let rgba = decoded.to_rgba32f();
    let (w, h) = rgba.dimensions();
    let raw = rgba.into_raw();
    let linear = force_linear || lower.ends_with(".hdr");
    let mut out = Image::new(w as usize, h as usize);
    out.alpha_state = if premultiply {
        AlphaState::Premultiplied
    } else {
        AlphaState::Straight
    };
    let mut max_a = 0.0f32;
    for (i, px) in out.px.iter_mut().enumerate() {
        let a = raw[i * 4 + 3];
        max_a = max_a.max(a);
        let (r, g, b) = (raw[i * 4], raw[i * 4 + 1], raw[i * 4 + 2]);
        let (r, g, b) = if linear {
            (r, g, b)
        } else {
            (srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b))
        };
        let k = if premultiply { a } else { 1.0 };
        *px = [r * k, g * k, b * k, a];
    }
    if max_a < 1e-4 {
        for p in &mut out.px {
            let (r, g, b) = (p[0], p[1], p[2]);
            *p = [r, g, b, 1.0];
        }
        out.alpha_state = AlphaState::Opaque;
    }
    out
}

fn tool_error(name: &str, stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr).trim().to_string();
    if text.is_empty() {
        format!("{} failed", name)
    } else {
        let tail: String = text
            .chars()
            .rev()
            .take(600)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("{}: {}", name, tail.replace('\n', " | "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn recognises_common_movie_extensions() {
        for ext in ["mp4", "MP4", "mov", "avi", "mxf", "mkv"] {
            assert!(is_video(format!("shot.{}", ext)), "{}", ext);
        }
        assert!(!is_video("shot.png"));
        assert!(!is_video("shot.####.exr"));
        assert!(!is_video("shot.mp4.backup"));
    }

    #[test]
    fn rates_are_parsed_as_fractions() {
        assert_eq!(parse_rate(Some("24000/1001")), Some(23.976024));
        assert_eq!(parse_rate(Some("25/1")), Some(25.0));
        assert_eq!(parse_rate(None), None);
    }

    /// Analysis reads frame `i` of the clip, never its neighbour. The scaled
    /// decode path must agree with the viewer's frame-exact `frame()`.
    #[test]
    fn scaled_frames_match_the_viewer_frames() {
        if ffmpeg_exe().is_err() || ffprobe_exe().is_err() {
            eprintln!("FFmpeg not available; skipping scaled frame test");
            return;
        }
        use crate::engine::output::{MovieWriter, OutputFormat};
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("noda_scaled_frames.mp4");
        let mut writer =
            MovieWriter::new(path.to_str().unwrap(), OutputFormat::H264, 32, 18, 25.0).unwrap();
        for i in 0..6 {
            let v = 0.05 + i as f32 * 0.15;
            let img = Image::filled(32, 18, [v, v, v, 1.0]);
            writer.write_frame(&img, 0.0, 1.0).unwrap();
        }
        writer.finish().unwrap();

        let mean = |img: &Image| -> f32 {
            let sum: f32 = img.px.iter().map(|p| p[0]).sum();
            sum / img.px.len() as f32
        };
        for index in 0..6usize {
            let exact = frame(&path, index, false, true).unwrap();
            let scaled = frame_scaled(&path, index, 25.0, 16, 9, false, true).unwrap();
            let (want, got) = (mean(&exact), mean(&scaled));
            assert!(
                (want - got).abs() < 0.02,
                "frame {} decoded {:.3}, expected {:.3}",
                index,
                got,
                want
            );
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn probe_and_decode_generated_movie() {
        if ffmpeg_exe().is_err() || ffprobe_exe().is_err() {
            eprintln!("FFmpeg not available; skipping movie input test");
            return;
        }
        use crate::engine::output::{MovieWriter, OutputFormat};
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("noda_input.mp4");
        let img = Image::filled(32, 18, [0.1, 0.2, 0.3, 1.0]);
        let mut writer = MovieWriter::new(path.to_str().unwrap(), OutputFormat::H264, 32, 18, 25.0)
            .unwrap();
        for _ in 0..3 {
            writer.write_frame(&img, 0.0, 1.0).unwrap();
        }
        writer.finish().unwrap();

        let info = probe(&path).unwrap();
        assert_eq!((info.width, info.height), (32, 18));
        assert_eq!(info.frames, 3);
        assert!((info.fps - 25.0).abs() < 0.1, "fps {}", info.fps);

        let decoded = frame(&path, 1, true, false).unwrap();
        assert_eq!((decoded.w, decoded.h), (32, 18));
        let p = decoded.pixel_at(16, 9);
        assert!(p[0] > 0.001 && p[1] > 0.01, "decoded pixel {:?}", p);
        let scaled = frame_scaled(&path, 1, 25.0, 16, 9, true, false).unwrap();
        assert_eq!((scaled.w, scaled.h), (16, 9));

        let mut forward = FrameStream::new(&path, 0, 25.0, 3, 1, 16, 9, true, false).unwrap();
        for i in 0..3 {
            assert!(forward.matches(i));
            assert_eq!(forward.next_image().unwrap().w, 16);
        }
        let mut backward = FrameStream::new(&path, 2, 25.0, 3, -1, 16, 9, true, false).unwrap();
        for i in (0..3).rev() {
            assert!(backward.matches(i));
            assert_eq!(backward.next_image().unwrap().h, 9);
        }
        drop(forward);
        drop(backward);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn probe_and_decode_generated_prores_422() {
        if ffmpeg_exe().is_err() || ffprobe_exe().is_err() {
            eprintln!("FFmpeg not available; skipping ProRes input test");
            return;
        }
        use crate::engine::output::{MovieWriter, OutputFormat};
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();

        for (format, name) in [
            (OutputFormat::ProRes422Lt, "noda_prores_lt_input.mov"),
            (OutputFormat::ProRes422Hq, "noda_prores_hq_input.mov"),
        ] {
            let path = dir.join(name);
            let mut writer =
                MovieWriter::new(path.to_str().unwrap(), format, 64, 36, 25.0).unwrap();
            for i in 0..3 {
                let v = 0.1 + i as f32 * 0.2;
                writer
                    .write_frame(&Image::filled(64, 36, [v, v * 0.5, 0.2, 1.0]), 0.0, 1.0)
                    .unwrap();
            }
            writer.finish().unwrap();

            let info = probe(&path).unwrap_or_else(|e| panic!("{}: {}", name, e));
            assert_eq!((info.width, info.height), (64, 36), "{}", name);
            assert_eq!(info.frames, 3, "{}", name);
            assert!((info.fps - 25.0).abs() < 0.1, "{} fps {}", name, info.fps);

            let decoded = frame(&path, 1, true, false)
                .unwrap_or_else(|e| panic!("{} frame 1: {}", name, e));
            assert_eq!((decoded.w, decoded.h), (64, 36), "{}", name);
            let p = decoded.pixel_at(32, 18);
            assert!(p[0] > 0.05 && p[2] > 0.01, "{} decoded {:?}", name, p);
            std::fs::remove_file(path).unwrap();
        }
    }

    /// FileIn playback streams native-resolution frames without a scale
    /// filter. They must still agree with the frame-exact decoder, or a clip
    /// would visibly change brightness when playback starts.
    #[test]
    fn native_playback_stream_matches_frame_exact_decode() {
        if ffmpeg_exe().is_err() || ffprobe_exe().is_err() {
            eprintln!("FFmpeg not available; skipping native playback test");
            return;
        }
        use crate::engine::output::{MovieWriter, OutputFormat};
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("noda_playback.mp4");
        let mut writer =
            MovieWriter::new(path.to_str().unwrap(), OutputFormat::H264, 32, 18, 25.0).unwrap();
        for i in 0..6 {
            let v = 0.05 + i as f32 * 0.15;
            writer
                .write_frame(&Image::filled(32, 18, [v, v, v, 1.0]), 0.0, 1.0)
                .unwrap();
        }
        writer.finish().unwrap();

        let mean = |img: &Image| -> f32 {
            img.px.iter().map(|p| p[0]).sum::<f32>() / img.px.len() as f32
        };
        let mut stream =
            FrameStream::native(&path, 1, 25.0, 5, 32, 18, false, true).unwrap();
        for index in 1..6 {
            assert!(stream.matches(index), "stream desynced at {}", index);
            let exact = mean(&frame(&path, index, false, true).unwrap());
            let got = mean(&stream.next_image().unwrap());
            assert!(
                (exact - got).abs() < 0.02,
                "frame {} decoded {:.3}, expected {:.3}",
                index,
                got,
                exact
            );
        }
        assert_eq!(stream.next_index(), 6);
        drop(stream);
        std::fs::remove_file(path).unwrap();
    }
}
