//! One entry point for every model format 3D Model can open.
//!
//! Format dispatch lives here rather than in the node code so the parameter
//! panel, the script console and any future batch tool all agree on which
//! extensions exist. Parsing itself stays in the per-format modules; this file
//! only picks one and caches the result.
//!
//! The cache is keyed by canonical path and modification time because the
//! scene compiler runs for every viewer frame. Re-reading a 40 MB FBX on every
//! scrub would make the viewport unusable.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use super::model::Model;

/// Extensions 3D Model accepts, in the order the open dialog lists them.
pub const EXTENSIONS: &[&str] = &["glb", "gltf", "obj", "fbx", "abc"];

/// Human-readable description of the formats above, for the open dialog and
/// the inspector's help text.
pub const FORMAT_SUMMARY: &str = "GLB, glTF, OBJ, FBX and Alembic";

type Cache = HashMap<PathBuf, (Option<SystemTime>, Arc<Model>)>;

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

/// Canonical path, or the path as written when the file does not exist yet.
pub fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Parse through the shared cache, reusing the result while the file's
/// modification time is unchanged.
pub(crate) fn cached(
    key: &Path,
    parse: impl FnOnce() -> Result<Model, String>,
) -> Result<Arc<Model>, String> {
    let modified = fs::metadata(key).and_then(|m| m.modified()).ok();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().map_err(|_| "model cache is poisoned".to_string())?;
    if let Some((stamp, model)) = cache.get(key) {
        if *stamp == modified {
            return Ok(model.clone());
        }
    }
    let model = Arc::new(parse()?);
    cache.insert(key.to_path_buf(), (modified, model.clone()));
    Ok(model)
}

/// Load any supported model file.
pub fn load_model(path: &Path) -> Result<Arc<Model>, String> {
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "glb" => super::gltf::load_glb(path),
        "gltf" => super::gltf::load_gltf(path),
        "obj" => {
            let key = canonical(path);
            cached(&key, || super::obj::load_obj(&key))
        }
        "fbx" => {
            let key = canonical(path);
            cached(&key, || super::fbx_model::load_fbx(&key))
        }
        "abc" => super::alembic::load_abc(path),
        "" => Err(format!(
            "{} has no file extension; expected {FORMAT_SUMMARY}",
            path.display()
        )),
        other => Err(format!(
            "`.{other}` is not a supported model format; use {FORMAT_SUMMARY}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_extensions_say_what_is_supported() {
        let err = load_model(Path::new("C:/tmp/scene.usd")).unwrap_err();
        assert!(err.contains(".usd"), "{err}");
        assert!(err.contains("FBX"), "{err}");
        let err = load_model(Path::new("C:/tmp/noextension")).unwrap_err();
        assert!(err.contains("no file extension"), "{err}");
    }

    #[test]
    fn every_listed_extension_has_a_loader() {
        // A missing file must fail on reading, not on "unsupported format".
        for extension in EXTENSIONS {
            let path = format!("C:/definitely/not/here/model.{extension}");
            let err = load_model(Path::new(&path)).unwrap_err();
            assert!(
                !err.contains("not a supported"),
                "{extension} has no loader: {err}"
            );
        }
    }
}
