//! Deterministic on-disk proxies for File In stills.
//!
//! An 8K still has to be decoded and converted to float before Noda can
//! display it. Interaction already renders at a reduced scale, but the first
//! decode still reads the whole file. These proxies are small sRGB PNGs next
//! to the source (or in an explicit folder). The renderer only reads them
//! during interaction; export and headless renders always use the original.

use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageBuffer, Rgba};

use crate::engine::{clean_path, load_still, video, DisplayEncode};

/// Divisors offered by File In, in the same order as `PROXY_SCALE_OPTIONS`.
pub const PROXY_DIVISORS: [usize; 3] = [2, 4, 8];
pub const PROXY_SCALE_OPTIONS: &[&str] = &["Full", "1/2", "1/4", "1/8"];
const LABELS: [&str; 3] = ["half", "quarter", "eighth"];

/// Automatic generation only kicks in for genuinely large stills. Smaller
/// media decodes fast enough that a proxy folder would just be clutter.
pub const AUTO_MIN_LONG_EDGE: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedProxy {
    pub divisor: usize,
    pub path: PathBuf,
    pub width: usize,
    pub height: usize,
}

/// Map a `Proxy Scale` enum value (1..3) to its divisor. Index 0 means Full.
pub fn divisor_for_index(index: usize) -> Option<usize> {
    if index == 0 {
        None
    } else {
        PROXY_DIVISORS.get(index - 1).copied()
    }
}

/// Folder that receives proxies for `source`. An empty override places a
/// `NodaProxies` folder beside the media, which keeps proxies discoverable
/// without touching the source file or its original directory layout.
pub fn proxy_folder(source: &Path, folder_override: &str) -> PathBuf {
    let override_text = clean_path(folder_override);
    if !override_text.is_empty() {
        return PathBuf::from(override_text);
    }
    source
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join("NodaProxies")
}

/// Deterministic proxy file name for one concrete source frame. The original
/// extension is part of the name so `shot.exr` and `shot.png` cannot clash in
/// a shared proxy folder.
pub fn proxy_path(source: &Path, divisor: usize, folder_override: &str) -> PathBuf {
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("media");
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("img");
    let label = match divisor {
        2 => LABELS[0],
        4 => LABELS[1],
        8 => LABELS[2],
        _ => "custom",
    };
    proxy_folder(source, folder_override).join(format!("{stem}_{ext}_{label}.png"))
}

/// Rounded proxy dimensions for a source and divisor, never smaller than one
/// pixel on either axis.
pub fn proxy_size(width: usize, height: usize, divisor: usize) -> (usize, usize) {
    let d = divisor.max(1);
    ((width / d).max(1), (height / d).max(1))
}

/// Write all three proxies for one still. `force` is used by the inspector's
/// explicit Build button; automatic import generation passes false so normal
/// footage is left alone.
pub fn generate_all(
    source: &Path,
    folder_override: &str,
    force: bool,
) -> Result<Vec<GeneratedProxy>, String> {
    if video::is_video(source) {
        return Err("videos are not copied into still proxies".to_string());
    }
    if !source.is_file() {
        return Err(format!("source file not found: {}", source.display()));
    }
    let image = load_still(&source.to_string_lossy())?;
    if !force && image.w.max(image.h) < AUTO_MIN_LONG_EDGE {
        return Err(format!(
            "source is {}x{}, below the {} px automatic proxy threshold",
            image.w,
            image.h,
            AUTO_MIN_LONG_EDGE
        ));
    }

    let folder = proxy_folder(source, folder_override);
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("create {}: {e}", folder.display()))?;

    let mut out = Vec::with_capacity(PROXY_DIVISORS.len());
    for divisor in PROXY_DIVISORS {
        let (w, h) = proxy_size(image.w, image.h, divisor);
        let small = image.resized(w, h);
        let data = small.to_rgba8_display(0.0, 0, &DisplayEncode::Gamma(1.0));
        let buffer = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(w as u32, h as u32, data)
            .ok_or_else(|| format!("proxy buffer size for {divisor}"))?;
        let path = proxy_path(source, divisor, folder_override);
        DynamicImage::ImageRgba8(buffer)
            .save(&path)
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        out.push(GeneratedProxy {
            divisor,
            path,
            width: w,
            height: h,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Image;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("noda-file-proxy-{name}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_source(path: &Path, w: usize, h: usize) {
        let img = Image::filled(w, h, [0.8, 0.2, 0.1, 1.0]);
        let data = img.to_rgba8_display(0.0, 0, &DisplayEncode::Gamma(1.0));
        let buffer = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(w as u32, h as u32, data).unwrap();
        DynamicImage::ImageRgba8(buffer).save(path).unwrap();
    }

    #[test]
    fn proxy_paths_and_divisors_are_stable() {
        assert_eq!(divisor_for_index(0), None);
        assert_eq!(divisor_for_index(1), Some(2));
        assert_eq!(divisor_for_index(2), Some(4));
        assert_eq!(divisor_for_index(3), Some(8));
        assert_eq!(divisor_for_index(4), None);

        let source = Path::new("D:/plates/shot.exr");
        assert_eq!(
            proxy_path(source, 4, ""),
            Path::new("D:/plates/NodaProxies/shot_exr_quarter.png")
        );
        assert_eq!(
            proxy_path(source, 8, "D:/cache/noda"),
            Path::new("D:/cache/noda/shot_exr_eighth.png")
        );
        assert_eq!(proxy_size(7681, 4321, 2), (3840, 2160));
        assert_eq!(proxy_size(3, 2, 8), (1, 1));
    }

    #[test]
    fn generates_all_three_proxies_from_one_still() {
        let dir = test_dir("generate");
        let source = dir.join("plate.png");
        write_source(&source, 64, 32);

        let made = generate_all(&source, "", true).unwrap();
        assert_eq!(made.len(), 3);
        for (proxy, divisor) in made.iter().zip(PROXY_DIVISORS) {
            assert_eq!(proxy.divisor, divisor);
            assert!(proxy.path.is_file());
            let (w, h) = image::image_dimensions(&proxy.path).unwrap();
            assert_eq!((w as usize, h as usize), (proxy.width, proxy.height));
        }
        assert_eq!((made[0].width, made[0].height), (32, 16));
        assert_eq!((made[1].width, made[1].height), (16, 8));
        assert_eq!((made[2].width, made[2].height), (8, 4));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn automatic_generation_leaves_small_media_alone() {
        let dir = test_dir("small");
        let source = dir.join("small.png");
        write_source(&source, 64, 32);

        let err = generate_all(&source, "", false).unwrap_err();
        assert!(err.contains("automatic proxy threshold"));
        assert!(!proxy_path(&source, 4, "").exists());

        let _ = std::fs::remove_dir_all(dir);
    }
}
