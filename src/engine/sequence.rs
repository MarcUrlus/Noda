use std::fs;
use std::path::{Path, PathBuf};

/// A detected numbered image series, described well enough to turn it into a
/// `FileIn` path pattern and a timeline range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sequence {
    /// Concrete first frame that the user selected.
    pub first_path: PathBuf,
    /// Pattern with either `#` runs or a printf-style `%04d` placeholder,
    /// including the selected file's directory.
    pub pattern: String,
    pub first: i32,
    pub last: i32,
    pub step: i32,
    pub count: usize,
}

/// Location of the final digit run in a file stem. This is the run compositing
/// applications normally treat as the frame number.
#[derive(Clone, Debug, PartialEq, Eq)]
struct NumberRun {
    prefix: String,
    suffix: String,
    width: usize,
    number: i32,
}

fn last_number_run(stem: &str) -> Option<NumberRun> {
    let chars: Vec<char> = stem.chars().collect();
    let mut end = None;
    for (i, c) in chars.iter().enumerate() {
        if c.is_ascii_digit() {
            end = Some(i + 1);
        }
    }
    let end = end?;
    let mut start = end;
    while start > 0 && chars[start - 1].is_ascii_digit() {
        start -= 1;
    }
    let number: String = chars[start..end].iter().collect();
    Some(NumberRun {
        prefix: chars[..start].iter().collect(),
        suffix: chars[end..].iter().collect(),
        width: number.len(),
        number: number.parse().ok()?,
    })
}

fn gcd(mut a: i32, mut b: i32) -> i32 {
    a = a.abs();
    b = b.abs();
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

impl Sequence {
    /// Inspect the directory around `path` for siblings that share its name
    /// around the final digit run and its extension.
    pub fn detect(path: &Path) -> Option<Self> {
        if !path.is_file() {
            return None;
        }
        let stem = path.file_stem()?.to_str()?;
        let ext = path.extension()?.to_str()?;
        let run = last_number_run(stem)?;
        let raw_parent = path.parent().unwrap_or_else(|| Path::new("."));
        let scan_parent = if raw_parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            raw_parent
        };
        let ext_lower = ext.to_ascii_lowercase();

        let mut numbers: Vec<i32> = Vec::new();
        let mut widths: Vec<usize> = Vec::new();
        for entry in fs::read_dir(scan_parent).ok()?.flatten() {
            let file = entry.path();
            if !file.is_file() {
                continue;
            }
            if file.extension().and_then(|s| s.to_str())?
                .to_ascii_lowercase()
                != ext_lower
            {
                continue;
            }
            let Some(other_stem) = file.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(other) = last_number_run(other_stem) else {
                continue;
            };
            if other.prefix == run.prefix && other.suffix == run.suffix {
                numbers.push(other.number);
                widths.push(other.width);
            }
        }
        numbers.sort_unstable();
        numbers.dedup();
        if numbers.len() < 2 {
            return None;
        }
        let step = numbers
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0, gcd)
            .max(1);

        // Use the narrowest observed number, not the selected file's width.
        // Embergen writes `_0.vdb` ... `_130.vdb`, so picking frame 10 must
        // still produce `#` and resolve frame 0 to `_0.vdb`, not `_00.vdb`.
        let width = widths.iter().copied().min().unwrap_or(run.width);
        let placeholder = "#".repeat(width.max(1));
        let file_pattern = format!("{}{}{}.{}", run.prefix, placeholder, run.suffix, ext);
        // Keep the selected file's directory. Dropping it made confirmed
        // sequences unrenderable because the saved pattern was resolved from
        // the process working directory instead of the footage folder.
        let pattern = if raw_parent.as_os_str().is_empty() {
            file_pattern
        } else {
            raw_parent
                .join(file_pattern)
                .to_string_lossy()
                .into_owned()
        };

        Some(Self {
            first_path: path.to_path_buf(),
            pattern,
            first: numbers[0],
            last: *numbers.last()?,
            step,
            count: numbers.len(),
        })
    }

    /// Number of timeline frames spanned by the detected files.
    pub fn timeline_span(&self) -> i32 {
        ((self.last - self.first) / self.step).max(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data")
            .join(format!("sequence-{}-{}", name, std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_a_numbered_series_from_the_first_file() {
        let dir = test_dir("first_file");
        for n in 1..=4 {
            fs::write(dir.join(format!("shot.{:04}.png", n)), b"png").unwrap();
        }
        let seq = Sequence::detect(&dir.join("shot.0001.png")).unwrap();
        assert_eq!(
            seq.pattern,
            dir.join("shot.####.png").to_string_lossy().into_owned()
        );
        assert_eq!((seq.first, seq.last, seq.step, seq.count), (1, 4, 1, 4));
        assert_eq!(seq.timeline_span(), 3);
        let expanded = crate::engine::expand_path(&seq.pattern, 2);
        assert_eq!(PathBuf::from(expanded), dir.join("shot.0002.png"));
    }

    #[test]
    fn keeps_prefix_suffix_and_padded_regular_steps() {
        let dir = test_dir("prefix_suffix");
        for n in [10, 20, 30] {
            fs::write(dir.join(format!("beauty.{:03}.left.exr", n)), b"exr").unwrap();
        }
        let seq = Sequence::detect(&dir.join("beauty.020.left.exr")).unwrap();
        assert_eq!(
            seq.pattern,
            dir.join("beauty.###.left.exr").to_string_lossy().into_owned()
        );
        assert_eq!((seq.first, seq.last, seq.step, seq.count), (10, 30, 10, 3));
        assert_eq!(seq.timeline_span(), 2);
    }

    #[test]
    fn detects_tiff_and_dpx_series() {
        let dir = test_dir("tiff_dpx");
        for n in 1001..=1003 {
            fs::write(dir.join(format!("plate.{:04}.tiff", n)), b"tiff").unwrap();
            fs::write(dir.join(format!("scan.{:04}.dpx", n)), b"dpx").unwrap();
        }
        let tiff = Sequence::detect(&dir.join("plate.1002.tiff")).unwrap();
        assert_eq!(
            tiff.pattern,
            dir.join("plate.####.tiff").to_string_lossy().into_owned()
        );
        assert_eq!((tiff.first, tiff.last, tiff.count), (1001, 1003, 3));
        assert_eq!(
            crate::engine::expand_path(&tiff.pattern, 1003),
            dir.join("plate.1003.tiff").to_string_lossy().into_owned()
        );

        let dpx = Sequence::detect(&dir.join("scan.1001.dpx")).unwrap();
        assert_eq!(
            dpx.pattern,
            dir.join("scan.####.dpx").to_string_lossy().into_owned()
        );
        assert_eq!((dpx.first, dpx.last, dpx.count), (1001, 1003, 3));
    }

    #[test]
    fn a_single_file_is_not_a_sequence() {
        let dir = test_dir("single");
        fs::write(dir.join("still.0001.png"), b"png").unwrap();
        assert!(Sequence::detect(&dir.join("still.0001.png")).is_none());
    }

    #[test]
    fn detects_unpadded_vdb_series_for_embergen_frames() {
        let dir = test_dir("vdb_unpadded");
        for n in 0..=3 {
            fs::write(dir.join(format!("explosion_{}.vdb", n)), b"vdb").unwrap();
        }
        let sequence = Sequence::detect(&dir.join("explosion_1.vdb")).unwrap();
        assert_eq!(
            sequence.pattern,
            dir.join("explosion_#.vdb").to_string_lossy().into_owned()
        );
        assert_eq!(
            (sequence.first, sequence.last, sequence.step, sequence.count),
            (0, 3, 1, 4)
        );
        assert_eq!(
            crate::engine::expand_path(&sequence.pattern, 10),
            dir.join("explosion_10.vdb").to_string_lossy().into_owned()
        );
    }

    #[test]
    fn unpadded_series_uses_narrowest_width_when_picking_a_later_frame() {
        let dir = test_dir("vdb_unpadded_late");
        for n in 0..=12 {
            fs::write(dir.join(format!("explosion_{}.vdb", n)), b"vdb").unwrap();
        }
        let sequence = Sequence::detect(&dir.join("explosion_10.vdb")).unwrap();
        assert_eq!(
            sequence.pattern,
            dir.join("explosion_#.vdb").to_string_lossy().into_owned()
        );
        assert_eq!(
            (sequence.first, sequence.last, sequence.step, sequence.count),
            (0, 12, 1, 13)
        );
        assert_eq!(
            crate::engine::expand_path(&sequence.pattern, sequence.first),
            dir.join("explosion_0.vdb").to_string_lossy().into_owned()
        );
    }
}
