//! Native OpenColorIO-compatible colour management.
//!
//! Noda reads `.ocio` configuration files directly and evaluates their
//! transforms on the CPU, so colour decisions come from the config instead of
//! from hard-coded transfer functions. The engine covers the transform types the
//! ACES and studio configs actually use: matrices, exponents, log, range, CDL,
//! groups, named transforms and builtin styles, including the ACES 2.0 output
//! transforms.
//!
//! Typical use:
//!
//! ```ignore
//! let cfg = Config::load(path)?;
//! let proc = cfg.display_processor("ACEScg", "sRGB - Display", "ACES 2.0 - SDR 100 nits (Rec.709)")?;
//! proc.apply(&mut rgb);
//! ```

pub mod aces2;
pub mod colorimetry;
pub mod transform;
pub mod yaml;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

pub use transform::Transform;

/// The bundled ACES CG config, compiled in so Noda works with no external files.
pub const BUNDLED_CONFIG: &str = include_str!("../../../assets/ocio/cg-config-v4.0.0_aces-v2.0_ocio-v2.5.ocio");

/// A colour space or display colour space.
#[derive(Clone, Debug)]
pub struct ColorSpace {
    pub name: String,
    pub aliases: Vec<String>,
    pub family: String,
    pub encoding: String,
    pub is_data: bool,
    /// Transform from this space to its reference space.
    pub to_reference: Option<Transform>,
    /// Transform from the reference space to this space.
    pub from_reference: Option<Transform>,
}

/// A view transform, mapping scene reference to display reference.
#[derive(Clone, Debug)]
pub struct ViewTransform {
    pub name: String,
    pub from_scene_reference: Option<Transform>,
    pub from_display_reference: Option<Transform>,
}

/// One selectable view of a display.
#[derive(Clone, Debug)]
pub struct View {
    pub name: String,
    /// A view transform name, when the view is tone-mapped.
    pub view_transform: Option<String>,
    /// A display colour space, or a scene colour space for `Raw`-style views.
    pub colorspace: Option<String>,
}

/// A display and the views it offers.
#[derive(Clone, Debug)]
pub struct Display {
    pub name: String,
    pub views: Vec<View>,
}

/// A named colour modification applied between reference and display.
#[derive(Clone, Debug)]
pub struct Look {
    pub name: String,
    pub process_space: String,
    pub transform: Option<Transform>,
}

/// A parsed OpenColorIO configuration.
#[derive(Clone, Debug)]
pub struct Config {
    pub name: String,
    pub description: String,
    pub version: f32,
    pub source: String,
    pub roles: Vec<(String, String)>,
    pub color_spaces: Vec<ColorSpace>,
    pub display_spaces: Vec<ColorSpace>,
    pub displays: Vec<Display>,
    pub view_transforms: Vec<ViewTransform>,
    pub looks: Vec<Look>,
    pub default_view_transform: String,
    pub default_display: String,
    /// Non-fatal problems found while loading, e.g. an optional look whose
    /// transform is not implemented. Colour spaces and views are never skipped.
    pub warnings: Vec<String>,
}

fn text(node: &yaml::Node, key: &str) -> Option<String> {
    node.get(key).and_then(|n| n.as_str()).map(|s| s.to_string())
}

fn parse_colorspace(node: &yaml::Node, display: bool) -> Result<ColorSpace, String> {
    let name = text(node, "name").ok_or_else(|| "colour space without a name".to_string())?;
    let aliases = node
        .get("aliases")
        .and_then(|a| a.as_str_list())
        .unwrap_or_default();
    let to_key = if display { "to_display_reference" } else { "to_scene_reference" };
    let from_key = if display { "from_display_reference" } else { "from_scene_reference" };
    let to_reference = match node.get(to_key) {
        Some(t) => Some(transform::parse_transform(t).map_err(|e| format!("{name}: {e}"))?),
        None => None,
    };
    let from_reference = match node.get(from_key) {
        Some(t) => Some(transform::parse_transform(t).map_err(|e| format!("{name}: {e}"))?),
        None => None,
    };
    Ok(ColorSpace {
        name,
        aliases,
        family: text(node, "family").unwrap_or_default(),
        encoding: text(node, "encoding").unwrap_or_default(),
        is_data: node.get("isdata").and_then(|n| n.as_bool()).unwrap_or(false),
        to_reference,
        from_reference,
    })
}

impl Config {
    /// Parse a config from text. `source` is only used for diagnostics.
    pub fn from_str(source_text: &str, source: &str) -> Result<Config, String> {
        let root = yaml::parse(source_text).map_err(|e| format!("{source}: {e}"))?;

        let mut roles = Vec::new();
        if let Some(map) = root.get("roles").and_then(|r| r.as_map()) {
            for (k, v) in map {
                if let Some(s) = v.as_str() {
                    roles.push((k.clone(), s.to_string()));
                }
            }
        }

        let mut color_spaces = Vec::new();
        if let Some(list) = root.get("colorspaces").and_then(|c| c.as_seq()) {
            for node in list {
                color_spaces.push(parse_colorspace(node, false)?);
            }
        }
        let mut display_spaces = Vec::new();
        if let Some(list) = root.get("display_colorspaces").and_then(|c| c.as_seq()) {
            for node in list {
                display_spaces.push(parse_colorspace(node, true)?);
            }
        }

        let mut view_transforms = Vec::new();
        if let Some(list) = root.get("view_transforms").and_then(|c| c.as_seq()) {
            for node in list {
                let name = text(node, "name")
                    .ok_or_else(|| "view transform without a name".to_string())?;
                let from_scene_reference = match node.get("from_scene_reference") {
                    Some(t) => {
                        Some(transform::parse_transform(t).map_err(|e| format!("{name}: {e}"))?)
                    }
                    None => None,
                };
                let from_display_reference = match node.get("from_display_reference") {
                    Some(t) => {
                        Some(transform::parse_transform(t).map_err(|e| format!("{name}: {e}"))?)
                    }
                    None => None,
                };
                view_transforms.push(ViewTransform {
                    name,
                    from_scene_reference,
                    from_display_reference,
                });
            }
        }

        // Shared views are named once and referenced by display.
        let mut shared: Vec<View> = Vec::new();
        if let Some(list) = root.get("shared_views").and_then(|c| c.as_seq()) {
            for node in list {
                shared.push(parse_view(node)?);
            }
        }

        let mut displays = Vec::new();
        if let Some(map) = root.get("displays").and_then(|d| d.as_map()) {
            for (display_name, entries) in map {
                let mut views = Vec::new();
                if let Some(list) = entries.as_seq() {
                    for node in list {
                        match node.tag() {
                            Some("View") => views.push(parse_view(node)?),
                            Some("Views") => {
                                if let Some(names) = node.as_str_list() {
                                    for name in names {
                                        if let Some(v) =
                                            shared.iter().find(|v| v.name == name).cloned()
                                        {
                                            views.push(v);
                                        } else {
                                            return Err(format!(
                                                "display `{display_name}` references unknown shared view `{name}`"
                                            ));
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                displays.push(Display { name: display_name.clone(), views });
            }
        }

        // Looks are optional: a look Noda cannot evaluate must not stop the
        // whole config from loading, because that would take every view with it.
        let mut looks = Vec::new();
        let mut warnings = Vec::new();
        if let Some(list) = root.get("looks").and_then(|c| c.as_seq()) {
            for node in list {
                let name = text(node, "name").unwrap_or_default();
                let process_space = text(node, "process_space").unwrap_or_default();
                match node.get("transform") {
                    Some(t) => match transform::parse_transform(t) {
                        Ok(t) => looks.push(Look { name, process_space, transform: Some(t) }),
                        Err(e) => warnings.push(format!("look `{name}` unavailable: {e}")),
                    },
                    None => looks.push(Look { name, process_space, transform: None }),
                }
            }
        }

        let default_view_transform = text(&root, "default_view_transform").unwrap_or_default();
        let default_display = displays.first().map(|d| d.name.clone()).unwrap_or_default();

        Ok(Config {
            name: text(&root, "name").unwrap_or_else(|| "unnamed".to_string()),
            description: text(&root, "description").unwrap_or_default(),
            version: root.get("ocio_profile_version").and_then(|v| v.as_f32()).unwrap_or(0.0),
            source: source.to_string(),
            roles,
            color_spaces,
            display_spaces,
            displays,
            view_transforms,
            looks,
            default_view_transform,
            default_display,
            warnings,
        })
    }

    /// Load a config from disk.
    pub fn load(path: &Path) -> Result<Config, String> {
        let source_text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Config::from_str(&source_text, &path.display().to_string())
    }

    /// The config compiled into the binary.
    pub fn bundled() -> Result<Config, String> {
        Config::from_str(BUNDLED_CONFIG, "<bundled ACES CG config>")
    }

    /// Resolve a role name to its colour space name.
    pub fn role(&self, role: &str) -> Option<&str> {
        self.roles.iter().find(|(r, _)| r == role).map(|(_, v)| v.as_str())
    }

    /// Find a colour space by name, alias or role.
    pub fn color_space(&self, name: &str) -> Option<&ColorSpace> {
        if let Some(cs) = self.color_spaces.iter().find(|c| c.name == name) {
            return Some(cs);
        }
        if let Some(cs) = self
            .color_spaces
            .iter()
            .find(|c| c.aliases.iter().any(|a| a == name))
        {
            return Some(cs);
        }
        if let Some(target) = self.role(name) {
            return self.color_spaces.iter().find(|c| c.name == target);
        }
        // Display colour spaces share the namespace for lookup purposes.
        self.display_spaces
            .iter()
            .find(|c| c.name == name || c.aliases.iter().any(|a| a == name))
    }

    /// Find a display colour space by name or alias.
    pub fn display_space(&self, name: &str) -> Option<&ColorSpace> {
        self.display_spaces
            .iter()
            .find(|c| c.name == name || c.aliases.iter().any(|a| a == name))
    }

    /// Names of the scene-referred colour spaces, sorted for menus.
    pub fn color_space_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .color_spaces
            .iter()
            .filter(|c| !c.is_data)
            .map(|c| c.name.clone())
            .collect();
        names.sort();
        names
    }

    pub fn display_names(&self) -> Vec<String> {
        self.displays.iter().map(|d| d.name.clone()).collect()
    }

    pub fn view_names(&self, display: &str) -> Vec<String> {
        self.displays
            .iter()
            .find(|d| d.name == display)
            .map(|d| d.views.iter().map(|v| v.name.clone()).collect())
            .unwrap_or_default()
    }

    /// Build the transform chain from one scene colour space to another.
    pub fn processor(&self, src: &str, dst: &str) -> Result<Processor, String> {
        let src_cs = self
            .color_space(src)
            .ok_or_else(|| format!("unknown colour space `{src}`"))?;
        let dst_cs = self
            .color_space(dst)
            .ok_or_else(|| format!("unknown colour space `{dst}`"))?;
        if src_cs.is_data || dst_cs.is_data {
            return Ok(Processor { steps: Vec::new() });
        }
        let mut steps = Vec::new();
        push_to_reference(&mut steps, src_cs, src)?;
        push_from_reference(&mut steps, dst_cs, dst)?;
        Ok(Processor { steps })
    }

    /// Build the transform chain that turns a scene colour space into the
    /// display-encoded values for one view.
    pub fn display_processor(
        &self,
        src: &str,
        display: &str,
        view: &str,
    ) -> Result<Processor, String> {
        let src_cs = self
            .color_space(src)
            .ok_or_else(|| format!("unknown colour space `{src}`"))?;
        let display_def = self
            .displays
            .iter()
            .find(|d| d.name == display)
            .ok_or_else(|| format!("unknown display `{display}`"))?;
        let view_def = display_def
            .views
            .iter()
            .find(|v| v.name == view)
            .ok_or_else(|| format!("display `{display}` has no view `{view}`"))?;

        let mut steps = Vec::new();
        if src_cs.is_data {
            return Ok(Processor { steps });
        }
        push_to_reference(&mut steps, src_cs, src)?;

        match (&view_def.view_transform, &view_def.colorspace) {
            (Some(vt_name), _) => {
                let vt = self
                    .view_transforms
                    .iter()
                    .find(|v| &v.name == vt_name)
                    .ok_or_else(|| format!("unknown view transform `{vt_name}`"))?;
                let t = vt
                    .from_scene_reference
                    .as_ref()
                    .ok_or_else(|| format!("view transform `{vt_name}` has no forward direction"))?;
                steps.push(t.clone());

                // `<USE_DISPLAY_NAME>` means "the display's own colour space".
                let space_name = view_def
                    .colorspace
                    .clone()
                    .unwrap_or_else(|| display.to_string());
                let space = self.display_space(&space_name).ok_or_else(|| {
                    format!("view `{view}` needs display colour space `{space_name}`")
                })?;
                push_from_display_reference(&mut steps, space, &space_name)?;
            }
            (None, Some(cs_name)) => {
                // A `Raw`-style view names a colour space directly. A data
                // space means "show the values untouched".
                if let Some(space) = self.display_space(cs_name) {
                    if !space.is_data {
                        push_from_display_reference(&mut steps, space, cs_name)?;
                    }
                } else if let Some(space) = self.color_space(cs_name) {
                    if !space.is_data {
                        push_from_reference(&mut steps, space, cs_name)?;
                    }
                } else {
                    return Err(format!("unknown colour space `{cs_name}` in view `{view}`"));
                }
            }
            (None, None) => {
                return Err(format!("view `{view}` has neither a view transform nor a colour space"))
            }
        }
        Ok(Processor { steps })
    }

    /// True when the view needs a tone-mapping view transform.
    pub fn view_is_tone_mapped(&self, display: &str, view: &str) -> bool {
        self.displays
            .iter()
            .find(|d| d.name == display)
            .and_then(|d| d.views.iter().find(|v| v.name == view))
            .map(|v| v.view_transform.is_some())
            .unwrap_or(false)
    }
}

fn parse_view(node: &yaml::Node) -> Result<View, String> {
    let name = text(node, "name").ok_or_else(|| "view without a name".to_string())?;
    Ok(View {
        name,
        view_transform: text(node, "view_transform"),
        colorspace: text(node, "colorspace"),
    })
}

fn push_to_reference(
    steps: &mut Vec<Transform>,
    cs: &ColorSpace,
    name: &str,
) -> Result<(), String> {
    if let Some(t) = &cs.to_reference {
        steps.push(t.clone());
        return Ok(());
    }
    if let Some(t) = &cs.from_reference {
        steps.push(Transform::Inverse(Box::new(t.clone())));
        return Ok(());
    }
    Err(format!("colour space `{name}` defines no transform"))
}

fn push_from_reference(
    steps: &mut Vec<Transform>,
    cs: &ColorSpace,
    name: &str,
) -> Result<(), String> {
    if let Some(t) = &cs.from_reference {
        steps.push(t.clone());
        return Ok(());
    }
    if let Some(t) = &cs.to_reference {
        steps.push(Transform::Inverse(Box::new(t.clone())));
        return Ok(());
    }
    Err(format!("colour space `{name}` defines no transform"))
}

fn push_from_display_reference(
    steps: &mut Vec<Transform>,
    cs: &ColorSpace,
    name: &str,
) -> Result<(), String> {
    if let Some(t) = &cs.from_reference {
        steps.push(t.clone());
        return Ok(());
    }
    if let Some(t) = &cs.to_reference {
        steps.push(Transform::Inverse(Box::new(t.clone())));
        return Ok(());
    }
    Err(format!("display colour space `{name}` defines no transform"))
}

/// A resolved colour transform chain.
#[derive(Clone, Debug, Default)]
pub struct Processor {
    steps: Vec<Transform>,
}

impl Processor {
    pub fn is_identity(&self) -> bool {
        self.steps.is_empty()
    }

    /// Apply the chain to one linear RGB triple in place.
    #[inline]
    pub fn apply(&self, rgb: &mut [f32; 3]) {
        for step in &self.steps {
            step.apply(rgb);
        }
    }

    /// Apply the chain to a whole image buffer of premultiplied RGBA pixels.
    pub fn apply_rgba_buffer(&self, px: &mut [[f32; 4]]) {
        if self.steps.is_empty() {
            return;
        }
        use rayon::prelude::*;
        px.par_iter_mut().for_each(|p| {
            let a = p[3];
            if a.abs() <= 1e-8 {
                p[0] = 0.0;
                p[1] = 0.0;
                p[2] = 0.0;
                return;
            }
            let inv = 1.0 / a;
            let mut rgb = [p[0] * inv, p[1] * inv, p[2] * inv];
            self.apply(&mut rgb);
            p[0] = rgb[0] * a;
            p[1] = rgb[1] * a;
            p[2] = rgb[2] * a;
        });
    }
}

// ---------------------------------------------------------------------------
// Config cache
// ---------------------------------------------------------------------------
//
// The viewer resolves its display transform on every rebuild, so a config must
// never be parsed twice. Failures are cached too: a missing file would
// otherwise re-hit the disk once per frame, and the caller only needs to know
// that the display falls back to the gamma path.

type Cache = HashMap<Option<String>, Result<Arc<Config>, String>>;

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

fn cache() -> &'static Mutex<Cache> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Resolve a config by path. `None` selects the bundled ACES config, which is
/// compiled into the binary and therefore always available.
pub fn config_for(path: Option<&str>) -> Result<Arc<Config>, String> {
    let key = path.map(|p| p.to_string());
    if let Some(hit) = cache().lock().unwrap().get(&key) {
        return hit.clone();
    }
    let loaded = match path {
        Some(p) => Config::load(Path::new(p)).map(Arc::new),
        None => Config::bundled().map(Arc::new),
    };
    cache()
        .lock()
        .unwrap()
        .insert(key, loaded.clone());
    loaded
}

/// Drop every cached config so the next lookup re-reads from disk. Called when
/// the artist edits or reloads a config file.
pub fn invalidate_configs() {
    cache().lock().unwrap().clear();
}

/// Drop one cached config entry.
pub fn invalidate_config(path: Option<&str>) {
    cache()
        .lock()
        .unwrap()
        .remove(&path.map(|p| p.to_string()));
}

// ---------------------------------------------------------------------------
// Project colour management
// ---------------------------------------------------------------------------

/// The working space Noda converts 8-bit and video sources into on load.
pub const DEFAULT_SCENE_SPACE: &str = "Linear Rec.709 (sRGB)";
/// The display device Noda assumes when nothing else is chosen.
pub const DEFAULT_DISPLAY: &str = "sRGB - Display";
/// A view transform that only encodes: no tone mapping, no creative decision.
pub const DEFAULT_VIEW: &str = "Un-tone-mapped";

/// Colour management settings stored in the composition.
///
/// These are document data, not a local preference: a comp opened on another
/// machine must show the same picture. The defaults reproduce Noda's historical
/// behaviour exactly (`linear_to_srgb`), so enabling OpenColorIO never changes
/// an existing comp until the artist picks a different view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColourSettings {
    /// Route the viewer and display-referred output through OpenColorIO.
    pub ocio: bool,
    /// External `.ocio` file. `None` uses the bundled ACES CG config.
    pub config: Option<String>,
    /// Scene-referred working space of the composition.
    pub scene_space: String,
    /// Display device, for example `sRGB - Display`.
    pub display: String,
    /// View transform, for example `ACES 2.0 - SDR 100 nits (Rec.709)`.
    pub view: String,
}

impl Default for ColourSettings {
    fn default() -> Self {
        ColourSettings {
            ocio: true,
            config: None,
            scene_space: DEFAULT_SCENE_SPACE.into(),
            display: DEFAULT_DISPLAY.into(),
            view: DEFAULT_VIEW.into(),
        }
    }
}

impl ColourSettings {
    /// The config this comp uses, or the reason it could not be read.
    pub fn config(&self) -> Result<Arc<Config>, String> {
        config_for(self.config.as_deref())
    }

    /// True when the comp asks for OpenColorIO display management.
    pub fn is_enabled(&self) -> bool {
        self.ocio
    }

    /// Resolve the display chain. `Ok(None)` means "use the legacy gamma path",
    /// either because OCIO is off or because the config could not be loaded.
    pub fn display_processor(&self) -> Result<Option<Processor>, String> {
        if !self.ocio {
            return Ok(None);
        }
        let cfg = self.config()?;
        cfg.display_processor(&self.scene_space, &self.display, &self.view)
            .map(Some)
    }

    /// Snap the names onto values the active config actually defines. Called
    /// after loading a comp, and whenever the config or display changes, so a
    /// stale name can never leave the viewer showing nothing.
    pub fn normalise(&mut self) {
        let Ok(cfg) = self.config() else { return };
        if cfg.color_space(&self.scene_space).is_none() {
            let fallback = cfg
                .role("scene_linear")
                .map(|s| s.to_string())
                .unwrap_or_else(|| DEFAULT_SCENE_SPACE.to_string());
            self.scene_space = if cfg.color_space(&fallback).is_some() {
                fallback
            } else {
                cfg.color_space_names()
                    .first()
                    .cloned()
                    .unwrap_or_else(|| DEFAULT_SCENE_SPACE.to_string())
            };
        }
        let displays = cfg.display_names();
        if !displays.iter().any(|d| d == &self.display) {
            let preferred = Some(cfg.default_display.clone())
                .filter(|d| !d.is_empty() && displays.iter().any(|x| x == d));
            self.display = preferred
                .or_else(|| displays.first().cloned())
                .unwrap_or_else(|| DEFAULT_DISPLAY.to_string());
        }
        let views = cfg.view_names(&self.display);
        if !views.iter().any(|v| v == &self.view) {
            self.view = views
                .iter()
                .find(|v| *v == DEFAULT_VIEW)
                .cloned()
                .or_else(|| views.first().cloned())
                .unwrap_or_else(|| DEFAULT_VIEW.to_string());
        }
    }

    /// Short label for the viewer toolbar: `scene → display / view`.
    pub fn summary(&self) -> String {
        if !self.ocio {
            return "Gamma".to_string();
        }
        format!("{} -> {} / {}", self.scene_space, self.display, self.view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundled() -> Config {
        Config::bundled().expect("bundled config must parse")
    }

    #[test]
    fn bundled_config_parses_fully() {
        let c = bundled();
        assert!(c.name.contains("cg-config"), "{}", c.name);
        assert_eq!(c.version, 2.5);
        assert_eq!(c.color_spaces.len(), 18);
        assert_eq!(c.display_spaces.len(), 9);
        assert_eq!(c.displays.len(), 8);
        assert_eq!(c.view_transforms.len(), 6);
        assert!(c.roles.iter().any(|(r, v)| r == "scene_linear" && v == "ACEScg"));
    }

    #[test]
    fn displays_expose_the_expected_views() {
        let c = bundled();
        let views = c.view_names("sRGB - Display");
        assert!(views.contains(&"ACES 2.0 - SDR 100 nits (Rec.709)".to_string()), "{views:?}");
        assert!(views.contains(&"Raw".to_string()), "{views:?}");
        assert!(views.contains(&"Un-tone-mapped".to_string()), "{views:?}");
        let hdr = c.view_names("Rec.2100-PQ - Display");
        assert!(hdr.contains(&"ACES 2.0 - HDR 1000 nits (Rec.2020)".to_string()), "{hdr:?}");
    }

    #[test]
    fn roles_and_aliases_resolve() {
        let c = bundled();
        assert_eq!(c.color_space("scene_linear").unwrap().name, "ACEScg");
        assert_eq!(c.color_space("srgb_display").unwrap().name, "sRGB - Display");
    }

    /// Converting ACEScg to sRGB-encoded Rec.709 must agree with OpenColorIO.
    #[test]
    fn acescg_to_srgb_matches_ocio() {
        let c = bundled();
        let p = c.processor("ACEScg", "sRGB Encoded Rec.709 (sRGB)").unwrap();
        let mut v = [0.18f32, 0.18, 0.18];
        p.apply(&mut v);
        // Reference: OpenColorIO 2.6, same colours spaces.
        assert!((v[0] as f64 - 0.4613).abs() < 2e-3, "{v:?}");
        for i in 1..3 {
            assert!((v[i] - v[0]).abs() < 1e-4, "{v:?}");
        }
    }

    #[test]
    fn display_processor_produces_display_values() {
        let c = bundled();
        let p = c
            .display_processor("ACEScg", "sRGB - Display", "ACES 2.0 - SDR 100 nits (Rec.709)")
            .unwrap();
        // Reference: OpenColorIO 2.6 DisplayViewTransform, ACEScg to sRGB with
        // the ACES 2.0 SDR 100 nit view. 18% grey maps to 10 nits, which is
        // 0.349 in sRGB code values.
        let mut v = [0.18f32, 0.18, 0.18];
        p.apply(&mut v);
        assert!((v[0] as f64 - 0.349189).abs() < 1e-4, "{v:?}");
        assert!((v[0] - v[1]).abs() < 1e-5, "{v:?}");
        assert!((v[1] - v[2]).abs() < 1e-5, "{v:?}");

        // Diffuse white at 1.0 sits at 100 nits and encodes to 0.7067.
        let mut w = [1.0f32, 1.0, 1.0];
        p.apply(&mut w);
        assert!((w[0] as f64 - 0.706683).abs() < 1e-4, "{w:?}");

        // A saturated colour keeps its hue direction.
        let mut s = [0.05f32, 0.02, 0.01];
        p.apply(&mut s);
        assert!((s[0] as f64 - 0.143789).abs() < 1e-4, "{s:?}");
        assert!((s[1] as f64 - 0.029923).abs() < 1e-4, "{s:?}");
        assert!((s[2] as f64 - 0.007461).abs() < 1e-4, "{s:?}");
    }

    #[test]
    fn raw_view_is_linear() {
        let c = bundled();
        let p = c.display_processor("ACEScg", "sRGB - Display", "Raw").unwrap();
        let mut v = [0.18f32, 0.18, 0.18];
        p.apply(&mut v);
        // Raw shows the reference values without tone mapping or encoding.
        assert!((v[1] as f64 - 0.18).abs() < 1e-4, "{v:?}");
    }

    #[test]
    fn unknown_names_report_clearly() {
        let c = bundled();
        let e = c.processor("Nope", "ACEScg").unwrap_err();
        assert!(e.contains("Nope"), "{e}");
        let e = c.display_processor("ACEScg", "sRGB - Display", "Nope").unwrap_err();
        assert!(e.contains("Nope"), "{e}");
    }

    /// The defaults exist so that turning colour management on cannot change an
    /// existing comp. Linear Rec.709 through the sRGB display's un-tone-mapped
    /// view must be exactly the sRGB encode Noda used before OCIO existed.
    #[test]
    fn default_settings_reproduce_the_legacy_srgb_encode() {
        let settings = ColourSettings::default();
        assert!(settings.ocio);
        let processor = settings
            .display_processor()
            .expect("bundled config must load")
            .expect("OCIO is on by default");
        for v in [0.0f32, 0.001, 0.0031308, 0.01, 0.18, 0.5, 1.0, 2.0] {
            let mut rgb = [v; 3];
            processor.apply(&mut rgb);
            let expected = crate::engine::linear_to_srgb(v);
            assert!(
                (rgb[0] - expected).abs() < 1e-5,
                "{v}: got {} expected {expected}",
                rgb[0]
            );
        }
    }

    /// End-to-end ACES 2.0 check through the settings a comp actually stores.
    /// The reference value comes from PyOpenColorIO 2.6 with optimisation off.
    #[test]
    fn aces_view_produces_the_reference_display_value() {
        let settings = ColourSettings {
            scene_space: "ACEScg".into(),
            view: "ACES 2.0 - SDR 100 nits (Rec.709)".into(),
            ..ColourSettings::default()
        };
        let processor = settings.display_processor().unwrap().unwrap();
        let mut rgb = [0.18f32; 3];
        processor.apply(&mut rgb);
        for c in rgb {
            assert!((c - 0.349189).abs() < 2e-4, "{rgb:?}");
        }
    }

    #[test]
    fn disabling_ocio_returns_the_gamma_path() {
        let settings = ColourSettings {
            ocio: false,
            ..ColourSettings::default()
        };
        assert!(settings.display_processor().unwrap().is_none());
        assert_eq!(settings.summary(), "Gamma");
    }

    #[test]
    fn normalise_repairs_names_the_config_does_not_have() {
        let mut settings = ColourSettings {
            scene_space: "Not A Space".into(),
            display: "Not A Display".into(),
            view: "Not A View".into(),
            ..ColourSettings::default()
        };
        settings.normalise();
        let cfg = settings.config().unwrap();
        assert!(
            cfg.color_space(&settings.scene_space).is_some(),
            "{}",
            settings.scene_space
        );
        assert!(
            cfg.display_names().contains(&settings.display),
            "{}",
            settings.display
        );
        assert!(
            cfg.view_names(&settings.display).contains(&settings.view),
            "{}",
            settings.view
        );
    }

    #[test]
    fn a_missing_config_reports_instead_of_panicking() {
        let settings = ColourSettings {
            config: Some("no/such/config.ocio".into()),
            ..ColourSettings::default()
        };
        assert!(settings.display_processor().is_err());
        // normalise must stay silent rather than make a broken comp unopenable.
        let mut broken = settings.clone();
        broken.normalise();
        assert_eq!(broken.display, settings.display);
    }
}
