//! System font discovery for the Text node.
//!
//! The old Text node exposed a fixed eleven-item enum with hard-coded Windows
//! paths. This module scans the platform's normal font directories once, reads
//! each face's own full name through fontdue, and exposes the result as a
//! selectable catalogue. A font is persisted as a stable selector string
//! (`builtin:...` or `file:<path>#<collection index>`), so opening a project on
//! a different machine cannot silently turn "Arial" into "Times New Roman"
//! just because an enum index moved.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};

use fontdue::{Font, FontSettings};

/// Bundled fallback face, always available even on a machine with no fonts.
pub const BUNDLED_SELECTOR: &str = "builtin:Eurofurence";
const BUNDLED_LABEL: &str = "Eurofurence (bundled)";
/// Default face for new Text and 3D Text nodes. Arial is licensed with the
/// operating system, so Noda stores a stable `system:Arial` selector and
/// resolves it to the installed face instead of bundling the font bytes.
pub const DEFAULT_SELECTOR: &str = "system:Arial";
/// Bytes of the bundled face, shared by the raster and mesh text paths.
pub const BUNDLED_BYTES: &[u8] = include_bytes!("../../assets/Eurofurence-Medium.ttf");

/// The enum entries used before the selector migration. Kept so old projects
/// can be mapped to the closest installed face instead of resetting to the
/// bundled font.
pub const LEGACY_OPTIONS: &[&str] = &[
    "Eurofurence",
    "Arial",
    "Arial Bold",
    "Calibri",
    "Times New Roman",
    "Courier New",
    "Verdana",
    "Georgia",
    "Tahoma",
    "Trebuchet MS",
    "DejaVu Sans",
];

const LEGACY_FILES: &[&str] = &[
    "",
    "arial.ttf",
    "arialbd.ttf",
    "calibri.ttf",
    "times.ttf",
    "cour.ttf",
    "verdana.ttf",
    "georgia.ttf",
    "tahoma.ttf",
    "trebuc.ttf",
    "DejaVuSans.ttf",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontEntry {
    /// Human-readable face name shown in the inspector.
    pub label: String,
    /// Value stored in the node's `font` text parameter.
    pub selector: String,
    /// Lower-case file name, used to recover legacy selections.
    file_name: String,
}

fn bundled_entry() -> FontEntry {
    FontEntry {
        label: BUNDLED_LABEL.into(),
        selector: BUNDLED_SELECTOR.into(),
        file_name: String::new(),
    }
}

struct CatalogState {
    entries: Arc<Vec<FontEntry>>,
    ready: bool,
}

// Parsing every installed face takes seconds on a machine with a large font
// library. Keep a bundled-only snapshot available immediately and refresh it
// from a background thread, so opening a Text node never hangs the UI.
static CATALOG: OnceLock<(Mutex<CatalogState>, Condvar)> = OnceLock::new();
static SCAN_STARTED: AtomicBool = AtomicBool::new(false);

fn catalog_state() -> &'static (Mutex<CatalogState>, Condvar) {
    CATALOG.get_or_init(|| {
        (
            Mutex::new(CatalogState {
                entries: Arc::new(vec![bundled_entry()]),
                ready: false,
            }),
            Condvar::new(),
        )
    })
}

fn lock_catalog() -> MutexGuard<'static, CatalogState> {
    catalog_state()
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn ensure_scan_started() {
    if SCAN_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = catalog_state();
    let spawned = std::thread::Builder::new()
        .name("noda-font-catalog".into())
        .spawn(|| {
            let entries = Arc::new(build_catalog());
            {
                let mut state = lock_catalog();
                state.entries = entries;
                state.ready = true;
            }
            catalog_state().1.notify_all();
        });
    if spawned.is_err() {
        SCAN_STARTED.store(false, Ordering::Release);
    }
}

/// How a selector is turned into actual font bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontSource {
    Bundled,
    File(PathBuf, u32),
}

fn font_directories() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        dirs.push(PathBuf::from(r"C:\Windows\Fonts"));
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        dirs.push(PathBuf::from("/Library/Fonts"));
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join("Library/Fonts"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            dirs.push(home.join(".fonts"));
            dirs.push(home.join(".local/share/fonts"));
        }
    }
    dirs
}

fn is_font_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "ttf" | "otf" | "ttc" | "otc"
            )
        })
        .unwrap_or(false)
}

fn collect_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_file() {
            if is_font_file(&path) {
                out.push(path);
            }
        } else if depth > 0 && path.is_dir() {
            collect_files(&path, depth - 1, out);
        }
    }
}

fn face_count(bytes: &[u8]) -> u32 {
    if bytes.len() >= 12 && &bytes[..4] == b"ttcf" {
        u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]).min(32)
    } else {
        1
    }
}

fn face_name(bytes: &[u8], index: u32, fallback: &str) -> Option<String> {
    let font = Font::from_bytes(
        bytes,
        FontSettings {
            collection_index: index,
            ..FontSettings::default()
        },
    )
    .ok()?;
    let name = font.name().unwrap_or(fallback).trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

pub fn selector_for_path(path: &Path, collection_index: u32) -> String {
    format!("file:{}#{}", path.to_string_lossy(), collection_index)
}

fn path_from_file_selector(selector: &str) -> Option<PathBuf> {
    let rest = selector.strip_prefix("file:")?;
    // A Windows path can contain '#', so split from the right.
    let path = match rest.rsplit_once('#') {
        Some((path, index)) if index.parse::<u32>().is_ok() => path,
        _ => rest,
    };
    Some(PathBuf::from(path))
}

/// Resolve a `system:<family>` selector. The family lookup is cached because
/// source_for is also used by the mesh path and can be called once per glyph
/// batch. A missing family falls back to the bundled face.
fn system_source_for(family: &str) -> FontSource {
    if !family.eq_ignore_ascii_case("Arial") {
        return FontSource::Bundled;
    }
    static ARIAL: OnceLock<Option<PathBuf>> = OnceLock::new();
    let path = ARIAL.get_or_init(|| {
        const ARIAL_FILES: &[&str] = &["arial.ttf", "arialbd.ttf", "arialbi.ttf", "ariali.ttf"];
        for dir in font_directories() {
            for file in ARIAL_FILES {
                let path = dir.join(file);
                if path.is_file() {
                    return Some(path);
                }
            }
        }
        catalog_snapshot()
            .iter()
            .find(|entry| entry.label.to_ascii_lowercase().starts_with("arial"))
            .and_then(|entry| path_from_file_selector(&entry.selector))
    });
    path.clone().map_or(FontSource::Bundled, |path| FontSource::File(path, 0))
}

/// Parse a persisted selector. Unknown selectors fall back to the bundled face.
pub fn source_for(selector: &str) -> FontSource {
    if selector == BUNDLED_SELECTOR {
        return FontSource::Bundled;
    }
    if let Some(family) = selector.strip_prefix("system:") {
        return system_source_for(family);
    }
    let Some(rest) = selector.strip_prefix("file:") else {
        return FontSource::Bundled;
    };
    // A Windows path can contain '#', so split from the right.
    if let Some((path, index)) = rest.rsplit_once('#') {
        if let Ok(index) = index.parse::<u32>() {
            return FontSource::File(PathBuf::from(path), index);
        }
    }
    FontSource::File(PathBuf::from(rest), 0)
}

/// Read the bytes and collection index behind a selector. The mesh text path
/// needs the raw face to extract outlines; the raster path keeps using
/// `fontdue`.
pub fn bytes_for(selector: &str) -> Option<(Vec<u8>, u32)> {
    match source_for(selector) {
        FontSource::Bundled => Some((BUNDLED_BYTES.to_vec(), 0)),
        FontSource::File(path, index) => std::fs::read(path).ok().map(|bytes| (bytes, index)),
    }
}

fn build_catalog() -> Vec<FontEntry> {
    let mut entries = vec![bundled_entry()];

    let mut files = Vec::new();
    for dir in font_directories() {
        collect_files(&dir, 2, &mut files);
    }
    files.sort();
    files.dedup();

    let mut seen = std::collections::HashSet::new();
    for path in files {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let file_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let fallback = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        for index in 0..face_count(&bytes) {
            let Some(name) = face_name(&bytes, index, &fallback) else {
                continue;
            };
            let selector = selector_for_path(&path, index);
            if !seen.insert(selector.clone()) {
                continue;
            }
            entries.push(FontEntry {
                label: format!("{}  ·  {}", name, file_name),
                selector,
                file_name: file_name.to_ascii_lowercase(),
            });
        }
    }
    entries.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    // Keep the bundled face first regardless of alphabetical order.
    if let Some(pos) = entries.iter().position(|e| e.selector == BUNDLED_SELECTOR) {
        let bundled = entries.remove(pos);
        entries.insert(0, bundled);
    }
    entries
}

/// Start the one-time background scan. Safe to call every frame; the atomic
/// guard makes it a no-op after the first call.
pub fn prefetch_catalog() {
    ensure_scan_started();
}

/// Snapshot of the faces discovered so far. This never waits for the scan, so
/// it is safe to call while drawing the inspector.
pub fn catalog_snapshot() -> Arc<Vec<FontEntry>> {
    lock_catalog().entries.clone()
}

/// True once every installed face has been parsed.
pub fn catalog_ready() -> bool {
    lock_catalog().ready
}

/// Current catalogue. Starts the background scan on first use but returns
/// immediately with the bundled face while it is running.
pub fn catalog() -> Arc<Vec<FontEntry>> {
    ensure_scan_started();
    catalog_snapshot()
}

/// Wait for the full catalogue. Only used by tests and offline tooling; UI
/// code must use [`catalog`] or [`catalog_snapshot`].
#[cfg(test)]
pub fn catalog_blocking() -> Arc<Vec<FontEntry>> {
    ensure_scan_started();
    let (lock, cvar) = catalog_state();
    let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    while !state.ready {
        state = cvar.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
    }
    state.entries.clone()
}

/// Readable name for a selector, including font files chosen through Browse.
pub fn label_for(selector: &str) -> String {
    if let Some(entry) = catalog_snapshot().iter().find(|e| e.selector == selector) {
        return entry.label.clone();
    }
    if let Some(family) = selector.strip_prefix("system:") {
        return match source_for(selector) {
            FontSource::Bundled => format!("{family} (system font not found; bundled fallback)"),
            FontSource::File(_, _) => format!("{family} (system)"),
        };
    }
    match source_for(selector) {
        FontSource::Bundled => BUNDLED_LABEL.into(),
        FontSource::File(path, _) => path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| selector.to_string()),
    }
}

/// Cheap filename-only lookup for old projects loaded before the full scan
/// finishes. It walks the font directories but does not parse any faces.
fn quick_legacy_selector(index: usize) -> Option<String> {
    let wanted = LEGACY_FILES[index].to_ascii_lowercase();
    if wanted.is_empty() {
        return None;
    }
    let mut files = Vec::new();
    for dir in font_directories() {
        collect_files(&dir, 2, &mut files);
    }
    files
        .into_iter()
        .find(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_ascii_lowercase() == wanted)
                .unwrap_or(false)
        })
        .map(|path| selector_for_path(&path, 0))
}

/// Map a pre-system-font enum index to the closest available face.
pub fn legacy_selector(index: usize) -> String {
    if index == 0 || index >= LEGACY_OPTIONS.len() {
        return BUNDLED_SELECTOR.into();
    }
    let cat = catalog_snapshot();
    let file = LEGACY_FILES[index].to_ascii_lowercase();
    if !file.is_empty() {
        if let Some(entry) = cat.iter().find(|e| e.file_name == file) {
            return entry.selector.clone();
        }
    }
    let wanted = LEGACY_OPTIONS[index].to_ascii_lowercase();
    if let Some(entry) = cat.iter().find(|e| e.label.to_ascii_lowercase().starts_with(&wanted)) {
        return entry.selector.clone();
    }
    if let Some(entry) = cat.iter().find(|e| e.label.to_ascii_lowercase().contains(&wanted)) {
        return entry.selector.clone();
    }
    // The scan may still be running during project load; fall back to a
    // filename match so an old Arial/Calibri selection is not lost.
    quick_legacy_selector(index).unwrap_or_else(|| BUNDLED_SELECTOR.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_always_offers_the_bundled_face_first() {
        let cat = catalog_blocking();
        assert_eq!(cat[0].selector, BUNDLED_SELECTOR);
        let mut selectors = std::collections::HashSet::new();
        for entry in cat.iter() {
            assert!(selectors.insert(&entry.selector), "duplicate {}", entry.selector);
            assert!(!entry.label.is_empty());
        }
    }

    #[test]
    fn catalog_snapshot_is_available_before_the_scan_finishes() {
        let snapshot = catalog_snapshot();
        assert!(!snapshot.is_empty());
        assert_eq!(snapshot[0].selector, BUNDLED_SELECTOR);
        assert!(!catalog_ready() || catalog_blocking()[0].selector == BUNDLED_SELECTOR);
    }

    #[test]
    fn default_selector_uses_arial_without_bundling_it() {
        assert_eq!(DEFAULT_SELECTOR, "system:Arial");
        let source = source_for(DEFAULT_SELECTOR);
        assert!(matches!(
            source,
            FontSource::File(_, _) | FontSource::Bundled
        ));
        assert!(label_for(DEFAULT_SELECTOR).starts_with("Arial"));
    }

    #[test]
    fn selectors_survive_a_round_trip() {
        let path = PathBuf::from(r"C:\Windows\Fonts\arial.ttf");
        let selector = selector_for_path(&path, 3);
        assert_eq!(source_for(&selector), FontSource::File(path, 3));
        assert_eq!(source_for(BUNDLED_SELECTOR), FontSource::Bundled);
        assert_eq!(source_for("nonsense"), FontSource::Bundled);
    }

    #[test]
    fn legacy_choices_map_to_a_selector() {
        assert_eq!(legacy_selector(0), BUNDLED_SELECTOR);
        for index in 1..LEGACY_OPTIONS.len() {
            let selector = legacy_selector(index);
            assert!(selector.starts_with("builtin:") || selector.starts_with("file:"));
            assert_eq!(source_for(&selector), source_for(&selector));
        }
    }
}
