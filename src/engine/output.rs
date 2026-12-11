//! Image sequence and movie output.
//!
//! Stills are written directly from the f32 pipeline. PNG is 8-bit display
//! referred, EXR keeps the full 32-bit float linear premultiplied RGBA values.
//! DPX and the movie formats are piped to FFmpeg as raw RGBA frames; FFmpeg is
//! only needed for those four output modes.

use crate::engine::{DisplayEncode, Image};
use crate::model::Format;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};

/// Kept in sync with the FileOut `format` parameter options.
pub const FORMAT_OPTIONS: &[&str] = &[
    "PNG · 8 bit",
    "PNG · 16 bit",
    "TIFF · 8 bit",
    "TIFF · 16 bit",
    "TGA · 8 bit",
    "EXR · 16 bit half",
    "EXR · 32 bit float",
    "DPX · 10 bit",
    "MP4 · H.264",
    "MP4 · H.265",
    "MOV · ProRes 422 LT",
    "MOV · ProRes 422 HQ",
    "MOV · ProRes 4444",
    "MOV · Avid DNxHD",
    "MOV · Qt RLE",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Png8,
    Png16,
    Tiff8,
    Tiff16,
    Tga,
    Exr16,
    Exr32,
    Dpx,
    H264,
    H265,
    ProRes422Lt,
    ProRes422Hq,
    ProRes4444,
    DnxHd,
    QtRle,
}

impl OutputFormat {
    pub fn from_index(i: usize) -> Self {
        match i {
            1 => OutputFormat::Png16,
            2 => OutputFormat::Tiff8,
            3 => OutputFormat::Tiff16,
            4 => OutputFormat::Tga,
            5 => OutputFormat::Exr16,
            6 => OutputFormat::Exr32,
            7 => OutputFormat::Dpx,
            8 => OutputFormat::H264,
            9 => OutputFormat::H265,
            10 => OutputFormat::ProRes422Lt,
            11 => OutputFormat::ProRes422Hq,
            12 => OutputFormat::ProRes4444,
            13 => OutputFormat::DnxHd,
            14 => OutputFormat::QtRle,
            _ => OutputFormat::Png8,
        }
    }

    pub fn index(self) -> usize {
        match self {
            OutputFormat::Png8 => 0,
            OutputFormat::Png16 => 1,
            OutputFormat::Tiff8 => 2,
            OutputFormat::Tiff16 => 3,
            OutputFormat::Tga => 4,
            OutputFormat::Exr16 => 5,
            OutputFormat::Exr32 => 6,
            OutputFormat::Dpx => 7,
            OutputFormat::H264 => 8,
            OutputFormat::H265 => 9,
            OutputFormat::ProRes422Lt => 10,
            OutputFormat::ProRes422Hq => 11,
            OutputFormat::ProRes4444 => 12,
            OutputFormat::DnxHd => 13,
            OutputFormat::QtRle => 14,
        }
    }

    pub fn label(self) -> &'static str {
        FORMAT_OPTIONS[self.index()]
    }

    pub fn extension(self) -> &'static str {
        match self {
            OutputFormat::Png8 | OutputFormat::Png16 => "png",
            OutputFormat::Tiff8 | OutputFormat::Tiff16 => "tif",
            OutputFormat::Tga => "tga",
            OutputFormat::Exr16 | OutputFormat::Exr32 => "exr",
            OutputFormat::Dpx => "dpx",
            OutputFormat::H264 | OutputFormat::H265 => "mp4",
            OutputFormat::ProRes422Lt
            | OutputFormat::ProRes422Hq
            | OutputFormat::ProRes4444
            | OutputFormat::DnxHd
            | OutputFormat::QtRle => "mov",
        }
    }

    pub fn is_movie(self) -> bool {
        matches!(
            self,
            OutputFormat::H264
                | OutputFormat::H265
                | OutputFormat::ProRes422Lt
                | OutputFormat::ProRes422Hq
                | OutputFormat::ProRes4444
                | OutputFormat::DnxHd
                | OutputFormat::QtRle
        )
    }

    pub fn needs_ffmpeg(self) -> bool {
        self.is_movie() || self == OutputFormat::Dpx
    }
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// Resolve a FileOut path for one frame.
///
/// A run of `#` is replaced by the frame number padded to that many digits
/// (`shot.####.png` -> `shot.0012.png`). `%04d` is accepted as an alias. With
/// no padding token a `.0001` frame number is inserted before the extension.
/// Movie formats ignore padding and always resolve to a single file.
pub fn frame_path(path: &str, frame: i32, format: OutputFormat) -> String {
    if format.is_movie() {
        return movie_path(path, format);
    }
    if path.contains('#') || path.contains('%') {
        return crate::engine::expand_path(path, frame);
    }
    let p = PathBuf::from(path);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "out".into());
    let ext = p
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| format.extension().into());
    let name = format!("{}.{:04}.{}", stem, frame, ext);
    match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.join(name).to_string_lossy().to_string(),
        _ => name,
    }
}

/// Fit a rendered frame to the project format before it is written.
///
/// FileIn deliberately keeps its intrinsic resolution, so a comp whose plate
/// is 4K can hand FileOut a 3840x2160 image while the project format — and the
/// movie writer opened from it — is 1920x1080. `MovieWriter` rejects that
/// frame, `finish()` still muxes an empty container, and the artist sees a
/// 261-byte file that reads as "nothing came out". Scale to the project format
/// instead and tell the caller that a resize happened.
pub fn fit_to_format(img: &Image, fmt: &Format) -> (Image, bool) {
    let w = fmt.width.max(1) as usize;
    let h = fmt.height.max(1) as usize;
    if img.w == w && img.h == h {
        (img.clone(), false)
    } else {
        (img.resized(w, h), true)
    }
}

fn strip_padding(path: &str) -> String {
    let chars: Vec<char> = path.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '#' {
            while i < chars.len() && chars[i] == '#' {
                i += 1;
            }
        } else if chars[i] == '%' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && j < chars.len() && (chars[j] == 'd' || chars[j] == 'i') {
                i = j + 1;
            } else {
                out.push(chars[i]);
                i += 1;
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Movies are one file: drop any sequence padding and normalise the extension.
pub fn movie_path(path: &str, format: OutputFormat) -> String {
    let clean = strip_padding(path);
    let p = PathBuf::from(&clean);
    let ext = p
        .extension()
        .map(|s| s.to_string_lossy().to_ascii_lowercase());
    // Honour a container the user picked explicitly, as long as FFmpeg can
    // mux the selected codec into it.
    let muxable = matches!(ext.as_deref(), Some("mp4") | Some("mov") | Some("m4v"));
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "out".into());
    let stem = stem.trim_end_matches(|c| c == '.' || c == '_' || c == '-').to_string();
    let final_ext = if muxable {
        ext.unwrap_or_else(|| format.extension().to_string())
    } else {
        format.extension().to_string()
    };
    let name = match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => {
            d.join(format!("{}.{}", stem, final_ext))
                .to_string_lossy()
                .to_string()
        }
        _ => format!("{}.{}", stem, final_ext),
    };
    ensure_parent(&name);
    name
}

/// One-frame preview for a movie FileOut.
///
/// The previous inspector Render wrote a one-frame *movie* to the same path as
/// the range render, silently replacing a complete clip with a 1-frame file.
/// A PNG beside the movie gives visible feedback without destroying it.
pub fn movie_preview_path(path: &str, frame: i32) -> String {
    let clean = strip_padding(path);
    let p = PathBuf::from(&clean);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "out".into());
    // `shot.####.mov` becomes `shot..mov` after padding removal.
    let stem = stem.trim_end_matches(|c| c == '.' || c == '_' || c == '-').to_string();
    let name = format!("{}.{:04}.png", stem, frame);
    match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.join(name).to_string_lossy().to_string(),
        _ => name,
    }
}

fn ensure_parent(path: &str) {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
}

// ---------------------------------------------------------------------------
// FFmpeg plumbing
// ---------------------------------------------------------------------------

/// Locate FFmpeg. An explicit `FFMPEG` variable wins, then PATH, then the
/// usual Windows install locations (the app is often launched from Explorer
/// with a shorter PATH than a terminal).
pub fn ffmpeg_exe() -> std::result::Result<PathBuf, String> {
    if let Ok(p) = std::env::var("FFMPEG") {
        if !p.trim().is_empty() && Path::new(p.trim()).is_file() {
            return Ok(PathBuf::from(p.trim()));
        }
    }
    if Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return Ok(PathBuf::from("ffmpeg"));
    }
    let candidates = [
        r"C:\Program Files\FFmpeg\bin\ffmpeg.exe",
        r"C:\Program Files\FFmpeg\ffmpeg.exe",
        r"C:\ffmpeg\bin\ffmpeg.exe",
        r"C:\tools\ffmpeg\bin\ffmpeg.exe",
        "/usr/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
    ];
    for c in candidates {
        if Path::new(c).is_file() {
            return Ok(PathBuf::from(c));
        }
    }
    Err("FFmpeg not found. Install it or set the FFMPEG environment variable.".into())
}

/// Locate ffprobe using the same rules as FFmpeg. Used by movie import to
/// read clip dimensions, frame rate and duration.
pub fn ffprobe_exe() -> std::result::Result<PathBuf, String> {
    if let Ok(p) = std::env::var("FFPROBE") {
        if !p.trim().is_empty() && Path::new(p.trim()).is_file() {
            return Ok(PathBuf::from(p.trim()));
        }
    }
    if Command::new("ffprobe")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return Ok(PathBuf::from("ffprobe"));
    }
    if let Ok(ffmpeg) = ffmpeg_exe() {
        let sibling = ffmpeg.with_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" });
        if sibling.is_file() {
            return Ok(sibling);
        }
    }
    let candidates = [
        r"C:\Program Files\FFmpeg\bin\ffprobe.exe",
        r"C:\Program Files\FFmpeg\ffprobe.exe",
        r"C:\ffmpeg\bin\ffprobe.exe",
        r"C:\tools\ffmpeg\bin\ffprobe.exe",
        "/usr/bin/ffprobe",
        "/usr/local/bin/ffprobe",
    ];
    for c in candidates {
        if Path::new(c).is_file() {
            return Ok(PathBuf::from(c));
        }
    }
    Err("ffprobe not found. Install it or set the FFPROBE environment variable.".into())
}

fn spawn_ffmpeg(args: &[String]) -> std::result::Result<Child, String> {
    let exe = ffmpeg_exe()?;
    Command::new(exe)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start FFmpeg: {}", e))
}

fn ffmpeg_error(output: &std::process::Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr);
    let text = text.trim();
    if text.is_empty() {
        "FFmpeg failed".into()
    } else {
        let tail: String = text.chars().rev().take(600).collect::<Vec<_>>().into_iter().rev().collect();
        format!("FFmpeg: {}", tail.replace('\n', " | "))
    }
}

fn raw_input_args(w: usize, h: usize, fps: f32) -> Vec<String> {
    vec![
        "-y".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pixel_format".into(),
        "rgba".into(),
        "-video_size".into(),
        format!("{}x{}", w, h),
        "-framerate".into(),
        format!("{:.6}", fps.clamp(0.1, 240.0)),
        "-i".into(),
        "pipe:0".into(),
    ]
}

// ---------------------------------------------------------------------------
// Stills
// ---------------------------------------------------------------------------

/// Write a single frame in the requested format.
pub fn write_still(
    img: &Image,
    path: &str,
    format: OutputFormat,
    exposure: f32,
    gamma: f32,
) -> std::result::Result<(), String> {
    write_still_display(img, path, format, exposure, &DisplayEncode::Gamma(gamma))
}

/// Write a single frame through an explicit display encoder.
///
/// Display-referred formats (PNG, TIFF, TGA, DPX, movies) go through the same
/// transform the viewer uses, so a colour-managed comp writes the picture the
/// artist approved. EXR keeps scene-linear float values: a display transform
/// baked into an EXR would destroy the render.
pub fn write_still_display(
    img: &Image,
    path: &str,
    format: OutputFormat,
    exposure: f32,
    display: &DisplayEncode,
) -> std::result::Result<(), String> {
    ensure_parent(path);
    match format {
        OutputFormat::Png8 => super::write_png_display(img, path, exposure, display),
        OutputFormat::Png16 | OutputFormat::Tiff16 => {
            write_rgba16_display(img, path, exposure, display)
        }
        OutputFormat::Tiff8 | OutputFormat::Tga => write_rgba8_display(img, path, exposure, display),
        OutputFormat::Exr16 | OutputFormat::Exr32 => write_exr(img, path, format == OutputFormat::Exr16),
        OutputFormat::Dpx => {
            let mut args = vec![
                "-y".into(),
                "-loglevel".into(),
                "error".into(),
                "-f".into(),
                "rawvideo".into(),
                "-pixel_format".into(),
                "rgba".into(),
                "-video_size".into(),
                format!("{}x{}", img.w, img.h),
                "-i".into(),
                "pipe:0".into(),
                "-frames:v".into(),
                "1".into(),
                "-c:v".into(),
                "dpx".into(),
                "-pix_fmt".into(),
                "gbrp10le".into(),
            ];
            args.push(path.into());
            let mut child = spawn_ffmpeg(&args)?;
            {
                let mut stdin = child.stdin.take().ok_or("FFmpeg stdin unavailable")?;
                stdin
                    .write_all(&img.to_rgba8_display(exposure, 0, display))
                    .map_err(|e| format!("writing DPX frame: {}", e))?;
            }
            let out = child.wait_with_output().map_err(|e| e.to_string())?;
            if out.status.success() {
                Ok(())
            } else {
                Err(ffmpeg_error(&out))
            }
        }
        _ if format.is_movie() => {
            // A one-frame movie is a valid preview render.
            let mut writer = MovieWriter::new(path, format, img.w, img.h, 1.0)?;
            writer.write_frame_display(img, exposure, display)?;
            writer.finish()
        }
        _ => Err(format!("unsupported still format {}", format.label())),
    }
}

fn to_rgba16_display(img: &Image, exposure: f32, display: &DisplayEncode) -> Vec<u16> {
    let ev = 2f32.powf(exposure.clamp(-10.0, 10.0));
    let mut out = vec![0u16; img.w * img.h * 4];
    out.chunks_exact_mut(4)
        .zip(img.px.iter())
        .for_each(|(o, p)| {
            let a = p[3].clamp(0.0, 1.0);
            let inv = if a > 1e-7 { 1.0 / a } else { 0.0 };
            let enc = |v: f32| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
            let mut rgb = [
                (p[0] * inv * ev).max(0.0),
                (p[1] * inv * ev).max(0.0),
                (p[2] * inv * ev).max(0.0),
            ];
            display.apply(&mut rgb);
            for (c, v) in o[..3].iter_mut().zip(rgb.iter()) {
                *c = enc(*v);
            }
            o[3] = enc(a);
        });
    out
}

fn write_rgba8_display(
    img: &Image,
    path: &str,
    exposure: f32,
    display: &DisplayEncode,
) -> Result<(), String> {
    use image::{DynamicImage, ImageBuffer, Rgba};
    let data = img.to_rgba8_display(exposure, 0, display);
    let buffer = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(img.w as u32, img.h as u32, data)
        .ok_or_else(|| "buffer size".to_string())?;
    DynamicImage::ImageRgba8(buffer)
        .save(path)
        .map_err(|e| e.to_string())
}

fn write_rgba16_display(
    img: &Image,
    path: &str,
    exposure: f32,
    display: &DisplayEncode,
) -> Result<(), String> {
    use image::{DynamicImage, ImageBuffer, Rgba};
    let data = to_rgba16_display(img, exposure, display);
    let buffer = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_raw(img.w as u32, img.h as u32, data)
        .ok_or_else(|| "buffer size".to_string())?;
    DynamicImage::ImageRgba16(buffer)
        .save(path)
        .map_err(|e| e.to_string())
}

/// EXR keeps the internal linear premultiplied float values bit for bit.
fn write_exr(img: &Image, path: &str, half: bool) -> std::result::Result<(), String> {
    use exr::prelude::*;
    let mut list = Vec::with_capacity(4 + img.channels.len());
    for (name, comp) in [("R", 0usize), ("G", 1), ("B", 2), ("A", 3)] {
        let samples = img.px.iter().map(|p| p[comp]);
        let channel = if half {
            FlatSamples::F16(samples.map(f16::from_f32).collect())
        } else {
            FlatSamples::F32(samples.collect())
        };
        list.push(AnyChannel::new(name, channel));
    }
    // Auxiliary passes must survive export. DepthMap writes `Z` here so the
    // EXR can feed ZCompose/Defocus in another application without a second
    // inference pass. Skip malformed sidecars rather than writing a short
    // channel that would make the whole file invalid.
    for (name, samples) in &img.channels {
        if samples.len() != img.w * img.h {
            continue;
        }
        let channel = if half {
            FlatSamples::F16(samples.iter().copied().map(f16::from_f32).collect())
        } else {
            FlatSamples::F32(samples.clone())
        };
        list.push(AnyChannel::new(name.as_str(), channel));
    }
    let channels = AnyChannels::sort(SmallVec::from_vec(list));
    let layer = Layer::new(
        (img.w, img.h),
        LayerAttributes::default(),
        Encoding::FAST_LOSSLESS,
        channels,
    );
    exr::image::Image::from_layer(layer)
        .write()
        .to_file(path)
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Movies
// ---------------------------------------------------------------------------

/// Streams raw RGBA frames into FFmpeg. Used by both single-frame and range
/// movie renders so the encoder process is started exactly once.
pub struct MovieWriter {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    width: usize,
    height: usize,
    path: String,
    finished: bool,
}

impl MovieWriter {
    pub fn new(
        path: &str,
        format: OutputFormat,
        width: usize,
        height: usize,
        fps: f32,
    ) -> std::result::Result<Self, String> {
        if !format.is_movie() {
            return Err(format!("{} is not a movie format", format.label()));
        }
        let path = movie_path(path, format);
        let mut args = raw_input_args(width, height, fps);
        args.push("-an".into());
        match format {
            OutputFormat::H264 => {
                args.extend(
                    [
                        "-c:v", "libx264", "-preset", "medium", "-crf", "18", "-pix_fmt",
                        "yuv420p", "-movflags", "+faststart",
                    ]
                    .iter()
                    .map(|s| s.to_string()),
                );
            }
            OutputFormat::H265 => {
                args.extend(
                    [
                        "-c:v", "libx265", "-preset", "medium", "-crf", "20", "-pix_fmt",
                        "yuv420p", "-tag:v", "hvc1", "-movflags", "+faststart",
                    ]
                    .iter()
                    .map(|s| s.to_string()),
                );
            }
            OutputFormat::ProRes422Lt | OutputFormat::ProRes422Hq | OutputFormat::ProRes4444 => {
                let (profile, pix_fmt) = match format {
                    OutputFormat::ProRes422Lt => ("1", "yuv422p10le"),
                    OutputFormat::ProRes422Hq => ("3", "yuv422p10le"),
                    OutputFormat::ProRes4444 => ("4", "yuv444p10le"),
                    _ => unreachable!(),
                };
                args.extend(
                    ["-c:v", "prores_ks", "-profile:v", profile, "-pix_fmt", pix_fmt]
                        .iter()
                        .map(|s| s.to_string()),
                );
            }
            OutputFormat::DnxHd => {
                args.extend(
                    ["-c:v", "dnxhd", "-b:v", "185M", "-pix_fmt", "yuv422p10le"]
                        .iter()
                        .map(|s| s.to_string()),
                );
            }
            OutputFormat::QtRle => {
                args.extend(
                    ["-c:v", "qtrle", "-pix_fmt", "argb"]
                        .iter()
                        .map(|s| s.to_string()),
                );
            }
            _ => unreachable!(),
        }
        args.push(path.clone());
        let mut child = spawn_ffmpeg(&args)?;
        let stdin = child.stdin.take().ok_or("FFmpeg stdin unavailable")?;
        Ok(MovieWriter {
            child: Some(child),
            stdin: Some(stdin),
            width,
            height,
            path,
            finished: false,
        })
    }

    pub fn write_frame(
        &mut self,
        img: &Image,
        exposure: f32,
        gamma: f32,
    ) -> std::result::Result<(), String> {
        self.write_frame_display(img, exposure, &DisplayEncode::Gamma(gamma))
    }

    /// Write one frame through an explicit display encoder.
    pub fn write_frame_display(
        &mut self,
        img: &Image,
        exposure: f32,
        display: &DisplayEncode,
    ) -> std::result::Result<(), String> {
        if img.w != self.width || img.h != self.height {
            return Err(format!(
                "frame is {}x{}, movie is {}x{}",
                img.w, img.h, self.width, self.height
            ));
        }
        let stdin = self.stdin.as_mut().ok_or("movie writer is closed")?;
        let data = img.to_rgba8_display(exposure, 0, display);
        stdin
            .write_all(&data)
            .map_err(|e| format!("writing {}: {}", self.path, e))?;
        Ok(())
    }

    pub fn finish(mut self) -> std::result::Result<(), String> {
        self.finished = true;
        drop(self.stdin.take());
        let child = self.child.take().ok_or("movie writer is closed")?;
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(ffmpeg_error(&out))
        }
    }

}

impl Drop for MovieWriter {
    fn drop(&mut self) {
        if !self.finished {
            drop(self.stdin.take());
            if let Some(child) = self.child.as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    #[test]
    fn movie_render_button_writes_a_preview_beside_the_movie() {
        let p = movie_preview_path("C:/shots/Test.mp4", 18);
        assert!(p.ends_with("Test.0018.png"), "got {p}");
        assert_ne!(p, movie_path("C:/shots/Test.mp4", OutputFormat::H264));
        let p = movie_preview_path("shot.####.mov", 7);
        assert!(p.ends_with("shot.0007.png"), "got {p}");
    }

    #[test]
    fn hash_run_sets_padding_width() {
        assert_eq!(frame_path("shot.####.png", 12, OutputFormat::Png8), "shot.0012.png");
        assert_eq!(frame_path("shot.##.exr", 7, OutputFormat::Exr32), "shot.07.exr");
        assert_eq!(frame_path("a.#_b.###.dpx", 3, OutputFormat::Dpx), "a.3_b.003.dpx");
    }

    #[test]
    fn no_padding_gets_four_digit_frame_number() {
        let expected = PathBuf::from("render")
            .join("out.0007.png")
            .to_string_lossy()
            .to_string();
        assert_eq!(frame_path("render/out.png", 7, OutputFormat::Png8), expected);
    }

    #[test]
    fn new_formats_have_expected_extensions_and_kinds() {
        assert_eq!(OutputFormat::Png16.extension(), "png");
        assert_eq!(OutputFormat::Tiff8.extension(), "tif");
        assert_eq!(OutputFormat::Tiff16.extension(), "tif");
        assert_eq!(OutputFormat::Tga.extension(), "tga");
        assert_eq!(OutputFormat::Exr16.extension(), "exr");
        assert!(OutputFormat::H265.is_movie());
        assert!(!OutputFormat::Exr16.needs_ffmpeg());
        assert!(OutputFormat::DnxHd.needs_ffmpeg());
        assert_eq!(OutputFormat::from_index(12), OutputFormat::ProRes4444);
        assert_eq!(OutputFormat::QtRle.index(), 14);
    }

    #[test]
    fn movies_drop_padding_and_normalise_extension() {
        assert_eq!(frame_path("shot.####.png", 12, OutputFormat::H264), "shot.mp4");
        assert_eq!(frame_path("shot.####.mov", 12, OutputFormat::H265), "shot.mov");
        assert_eq!(
            frame_path("render/seq_%04d.exr", 5, OutputFormat::ProRes422Hq),
            PathBuf::from("render")
                .join("seq.mov")
                .to_string_lossy()
                .to_string()
        );
        assert_eq!(frame_path("cut.mov", 1, OutputFormat::ProRes422Hq), "cut.mov");
    }

    #[test]
    fn exr_still_round_trips_float_values() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("compfactory_out.exr");
        let p = path.to_str().unwrap();
        let mut img = Image::new(2, 2);
        img.px[0] = [0.125, 0.5, 2.5, 0.75];
        img.px[3] = [4.0, 0.0, 0.0, 1.0];

        write_still(&img, p, OutputFormat::Exr32, 0.0, 1.0).unwrap();
        let back = crate::engine::exr_io::load(p, None, false).unwrap();

        assert_eq!(back.pixel_at(0, 0), img.px[0]);
        assert_eq!(back.pixel_at(1, 1), img.px[3]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn exr_still_round_trips_auxiliary_z_channel() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("compfactory_z.exr");
        let mut img = Image::filled(2, 2, [0.1, 0.2, 0.3, 1.0]);
        img.channels
            .insert("Z".into(), vec![0.0, 0.25, 0.5, 1.0]);
        write_still(&img, path.to_str().unwrap(), OutputFormat::Exr32, 0.0, 1.0).unwrap();
        let back = crate::engine::exr_io::load(path.to_str().unwrap(), None, false).unwrap();
        let z = back.channels.get("Z").expect("Z channel survived export");
        for (a, b) in z.iter().zip([0.0f32, 0.25, 0.5, 1.0]) {
            assert!((a - b).abs() < 1.0e-6);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn exr_half_writes_valid_files() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("compfactory_half.exr");
        let img = Image::filled(4, 4, [0.125, 0.5, 1.0, 1.0]);
        write_still(&img, path.to_str().unwrap(), OutputFormat::Exr16, 0.0, 1.0).unwrap();
        let back = crate::engine::exr_io::load(path.to_str().unwrap(), None, false).unwrap();
        let p = back.pixel_at(1, 1);
        assert!((p[0] - 0.125).abs() < 0.001);
        assert!((p[1] - 0.5).abs() < 0.001);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn new_still_formats_write_valid_files() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let img = Image::filled(8, 6, [0.2, 0.4, 0.6, 1.0]);
        for (format, ext) in [
            (OutputFormat::Png16, "png"),
            (OutputFormat::Tiff8, "tif"),
            (OutputFormat::Tiff16, "tif"),
            (OutputFormat::Tga, "tga"),
        ] {
            let path = dir.join(format!("compfactory_new_{}.{}", format.index(), ext));
            write_still(&img, path.to_str().unwrap(), format, 0.0, 1.0).unwrap();
            let opened = image::open(&path).unwrap();
            assert_eq!(opened.dimensions(), (8, 6));
            std::fs::remove_file(path).unwrap();
        }
    }

    fn probe_codec(path: &Path) -> Option<String> {
        let exe = if let Ok(p) = std::env::var("FFPROBE") {
            PathBuf::from(p)
        } else if let Ok(p) = ffmpeg_exe() {
            match p.file_name().and_then(|n| n.to_str()) {
                Some("ffmpeg.exe") | Some("ffmpeg") => {
                    p.with_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" })
                }
                _ => PathBuf::from("ffprobe"),
            }
        } else {
            PathBuf::from("ffprobe")
        };
        let out = Command::new(exe)
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_name",
                "-of",
                "csv=p=0",
            ])
            .arg(path)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    #[test]
    fn movie_writer_streams_multiple_frames() {
        if ffmpeg_exe().is_err() {
            eprintln!("FFmpeg not available; skipping movie writer test");
            return;
        }
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("compfactory_sequence.mp4");
        let p = path.to_str().unwrap();
        let img = Image::filled(16, 16, [0.1, 0.2, 0.3, 1.0]);

        let mut writer = MovieWriter::new(p, OutputFormat::H264, 16, 16, 24.0).unwrap();
        for _ in 0..3 {
            writer.write_frame(&img, 0.0, 1.0).unwrap();
        }
        writer.finish().unwrap();

        let exe = if let Ok(v) = std::env::var("FFPROBE") {
            PathBuf::from(v)
        } else if let Ok(f) = ffmpeg_exe() {
            f.with_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" })
        } else {
            PathBuf::from("ffprobe")
        };
        if let Ok(out) = Command::new(exe)
            .args([
                "-v",
                "error",
                "-count_frames",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=nb_read_frames",
                "-of",
                "csv=p=0",
            ])
            .arg(&path)
            .output()
        {
            if out.status.success() {
                let n = String::from_utf8_lossy(&out.stdout).trim().to_string();
                assert_eq!(n, "3", "movie should contain 3 frames, got {}", n);
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn oversized_filein_frame_is_fitted_before_a_movie_write() {
        // Reproduces the 2026-12-08 report: a 4K EXR plate in a 1080p project
        // reached MovieWriter at 3840x2160, was rejected, and left a 261-byte
        // empty container behind. Fitting before the write must yield a movie
        // that actually contains a frame.
        if ffmpeg_exe().is_err() {
            eprintln!("FFmpeg not available; skipping fitted movie test");
            return;
        }
        let fmt = Format { width: 64, height: 64, fps: 24.0, start: 0, end: 2 };
        let plate = Image::filled(128, 128, [0.1, 0.2, 0.3, 1.0]);
        let (fitted, scaled) = fit_to_format(&plate, &fmt);
        assert!(scaled);
        assert_eq!((fitted.w, fitted.h), (64, 64));

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fitted_movie.mp4");
        let p = path.to_str().unwrap();
        let mut writer = MovieWriter::new(p, OutputFormat::H264, 64, 64, 24.0).unwrap();
        writer.write_frame(&fitted, 0.0, 1.0).unwrap();
        writer.finish().unwrap();

        let exe = std::env::var("FFPROBE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                ffmpeg_exe()
                    .map(|f| f.with_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" }))
                    .unwrap_or_else(|_| PathBuf::from("ffprobe"))
            });
        if let Ok(out) = Command::new(exe)
            .args(["-v", "error", "-count_frames", "-select_streams", "v:0",
                   "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
            .arg(&path)
            .output()
        {
            if out.status.success() {
                let n = String::from_utf8_lossy(&out.stdout).trim().to_string();
                assert_eq!(n, "1", "fitted movie should contain one frame, got {}", n);
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn fit_to_format_leaves_a_matching_frame_alone() {
        let fmt = Format { width: 32, height: 24, fps: 24.0, start: 0, end: 0 };
        let img = Image::filled(32, 24, [0.0, 0.0, 0.0, 1.0]);
        let (fitted, scaled) = fit_to_format(&img, &fmt);
        assert!(!scaled);
        assert_eq!((fitted.w, fitted.h), (32, 24));
    }

    #[test]
    fn ffmpeg_formats_write_valid_files() {
        if ffmpeg_exe().is_err() {
            eprintln!("FFmpeg not available; skipping encoder test");
            return;
        }
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let img = Image::filled(16, 16, [0.2, 0.4, 0.6, 1.0]);

        for (format, ext, codec) in [
            (OutputFormat::Dpx, "dpx", "dpx"),
            (OutputFormat::H264, "mp4", "h264"),
            (OutputFormat::ProRes422Hq, "mov", "prores"),
        ] {
            let path = dir.join(format!("compfactory_out.{}", ext));
            let p = path.to_str().unwrap();
            write_still(&img, p, format, 0.0, 1.0).unwrap();
            assert!(path.metadata().unwrap().len() > 0, "{} is empty", ext);
            if let Some(found) = probe_codec(&path) {
                assert!(
                    found.contains(codec),
                    "{} codec was {}, expected {}",
                    ext,
                    found,
                    codec
                );
            }
            std::fs::remove_file(path).unwrap();
        }
    }
}
