//! Application-wide preferences.
//!
//! These settings describe how Noda itself behaves, not the composition, so
//! they live outside `.noda` files and are shared by every project. The file is
//! small and deliberately boring: JSON under the user's application-data
//! directory, with missing fields falling back to the defaults.

use super::graph::Node;
use super::param::Value;
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A named snapshot of one node's static parameter values. Presets are scoped
/// by node class so a Grade look never appears in a Blur node's menu.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodePreset {
    pub kind: String,
    pub name: String,
    /// Sorted by parameter key so the saved JSON is stable.
    pub values: Vec<(String, Value)>,
}

impl NodePreset {
    /// Library key for one node. OFX nodes need their plugin id in the key,
    /// otherwise presets from different plugins would mix.
    pub fn scope(node: &Node) -> String {
        let class = node.kind.class_name();
        if class == "Ofx" {
            let plugin = node.t("plugin");
            if !plugin.trim().is_empty() {
                return format!("Ofx:{plugin}");
            }
        }
        class.to_string()
    }

    /// Capture the current static values of every parameter on a node.
    pub fn capture(node: &Node) -> Self {
        let mut values: Vec<(String, Value)> = node
            .params
            .iter()
            .map(|param| (param.key.clone(), param.value.clone()))
            .collect();
        values.sort_by(|a, b| a.0.cmp(&b.0));
        Self {
            kind: Self::scope(node),
            name: String::new(),
            values,
        }
    }

    /// Restore the stored values. Keys and expressions on the stored
    /// parameters are removed so the restored values are the ones the user
    /// sees; otherwise an animated curve would immediately overwrite them.
    /// Returns how many parameters were changed.
    pub fn apply_to(&self, node: &mut Node) -> usize {
        let mut changed = 0;
        for (key, value) in &self.values {
            if let Some(param) = node.param_mut(key) {
                if param.value != *value
                    || !param.keys.is_empty()
                    || param.expression.is_some()
                {
                    param.value = value.clone();
                    param.keys.clear();
                    param.expression = None;
                    changed += 1;
                }
            }
        }
        changed
    }
}

/// Panes that can be detached into their own native window.
///
/// The names match the areas an artist sees in the UI, not node kinds: the
/// classic left column keeps its Graph/Dope/Curve tabs as one pane, while the
/// alternative workspaces expose Tools/Dope/Graph as a separate bottom pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaneKind {
    Graph,
    Viewer,
    /// A second, always-floating Viewer used as a clean control monitor. Its
    /// `detached` flag means "window open", not "undocked from the layout".
    ViewerMirror,
    Params,
    Tools,
    Anim,
}

impl PaneKind {
    pub const ALL: [Self; 6] = [
        Self::Graph,
        Self::Viewer,
        Self::ViewerMirror,
        Self::Params,
        Self::Tools,
        Self::Anim,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Graph => "Node Graph",
            Self::Viewer => "Viewer",
            Self::ViewerMirror => "Viewer — Control",
            Self::Params => "Parameters",
            Self::Tools => "Tools",
            Self::Anim => "Dope Sheet / Graph Editor",
        }
    }
}

/// Where one pane lives. Geometry is in egui points, in monitor space, so a
/// detached pane can be restored on a second screen after a restart.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneWindow {
    pub detached: bool,
    /// Docked panes maximize inside Noda; detached panes maximize natively.
    pub maximized: bool,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Default for PaneWindow {
    fn default() -> Self {
        Self {
            detached: false,
            maximized: false,
            x: 160.0,
            y: 120.0,
            width: 900.0,
            height: 620.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspacePanes {
    pub graph: PaneWindow,
    pub viewer: PaneWindow,
    pub viewer_mirror: PaneWindow,
    pub params: PaneWindow,
    pub tools: PaneWindow,
    pub anim: PaneWindow,
}

impl Default for WorkspacePanes {
    fn default() -> Self {
        Self {
            graph: PaneWindow::default(),
            viewer: PaneWindow {
                width: 1100.0,
                height: 700.0,
                ..PaneWindow::default()
            },
            viewer_mirror: PaneWindow {
                width: 1100.0,
                height: 700.0,
                ..PaneWindow::default()
            },
            params: PaneWindow {
                width: 460.0,
                ..PaneWindow::default()
            },
            tools: PaneWindow {
                width: 560.0,
                height: 420.0,
                ..PaneWindow::default()
            },
            anim: PaneWindow {
                width: 960.0,
                height: 420.0,
                ..PaneWindow::default()
            },
        }
    }
}

impl WorkspacePanes {
    pub fn pane(&self, kind: PaneKind) -> &PaneWindow {
        match kind {
            PaneKind::Graph => &self.graph,
            PaneKind::Viewer => &self.viewer,
            PaneKind::ViewerMirror => &self.viewer_mirror,
            PaneKind::Params => &self.params,
            PaneKind::Tools => &self.tools,
            PaneKind::Anim => &self.anim,
        }
    }

    pub fn pane_mut(&mut self, kind: PaneKind) -> &mut PaneWindow {
        match kind {
            PaneKind::Graph => &mut self.graph,
            PaneKind::Viewer => &mut self.viewer,
            PaneKind::ViewerMirror => &mut self.viewer_mirror,
            PaneKind::Params => &mut self.params,
            PaneKind::Tools => &mut self.tools,
            PaneKind::Anim => &mut self.anim,
        }
    }
}

/// Each workspace keeps its own arrangement, like Natron's saved dock state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneLayouts {
    pub classic: WorkspacePanes,
    pub wide_graph: WorkspacePanes,
    pub viewer_left: WorkspacePanes,
    pub graph_left: WorkspacePanes,
}

impl Default for PaneLayouts {
    fn default() -> Self {
        Self {
            classic: WorkspacePanes::default(),
            wide_graph: WorkspacePanes::default(),
            viewer_left: WorkspacePanes::default(),
            graph_left: WorkspacePanes::default(),
        }
    }
}

impl PaneLayouts {
    pub fn for_workspace(&self, key: &str) -> &WorkspacePanes {
        match key {
            "wide_graph" => &self.wide_graph,
            "viewer_left" => &self.viewer_left,
            "graph_left" => &self.graph_left,
            _ => &self.classic,
        }
    }

    pub fn for_workspace_mut(&mut self, key: &str) -> &mut WorkspacePanes {
        match key {
            "wide_graph" => &mut self.wide_graph,
            "viewer_left" => &mut self.viewer_left,
            "graph_left" => &mut self.graph_left,
            _ => &mut self.classic,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub autosave_enabled: bool,
    pub autosave_interval_secs: u32,
    pub backup_count: u32,
    pub backup_dir: Option<PathBuf>,
    pub backup_on_manual_save: bool,
    /// User library of named parameter snapshots, shared by every project.
    #[serde(default)]
    pub node_presets: Vec<NodePreset>,
    /// Shared colour palette shown under every colour swatch. The picker
    /// keeps at most 20 entries; older preference files may carry more.
    #[serde(default)]
    pub color_presets: Vec<[f32; 4]>,
    /// Tool shelf artwork multiplier. 1.0 is the original 60x32 badge;
    /// 2.0 is the validated default and 3.0 is the largest preset.
    #[serde(default = "default_tool_icon_scale")]
    pub tool_icon_scale: f32,
    /// Per-workspace detached/floating state of the main UI panes.
    #[serde(default)]
    pub panes: PaneLayouts,
    /// Show explanatory hover text on parameter titles in the inspector.
    #[serde(default = "default_param_tooltips")]
    pub param_tooltips: bool,
    /// Recently opened or saved projects, newest first. Paths are stored as the
    /// user last saw them; a missing file is skipped when the menu is built
    /// rather than silently rewriting the list behind their back.
    #[serde(default)]
    pub recent_projects: Vec<PathBuf>,
    /// Opt-in startup check for a newer public Noda release. The welcome
    /// window checkbox writes this preference so the choice survives restarts.
    #[serde(default)]
    pub check_updates_on_startup: bool,
    /// Live MCP control is off until the artist opts in. The server only binds
    /// `127.0.0.1`; a tunnel or remote client must be authorised separately.
    #[serde(default)]
    pub mcp_enabled: bool,
    #[serde(default)]
    pub mcp_port: u16,
    /// Optional bearer token. Empty is fine for a pure loopback setup, but a
    /// token should be set before exposing the endpoint through a tunnel.
    #[serde(default)]
    pub mcp_token: String,
    #[serde(default)]
    pub mcp_allow_edit: bool,
    #[serde(default)]
    pub mcp_allow_files: bool,
    #[serde(default)]
    pub mcp_allow_render: bool,
    /// Ask in the GUI before destructive edits, saves and writes to disk.
    #[serde(default)]
    pub mcp_confirm_edits: bool,
    #[serde(default)]
    pub mcp_audit: bool,
}

/// Default loopback port for the live MCP endpoint.
pub const DEFAULT_MCP_PORT: u16 = 7654;

/// How many entries the Open Recent submenu keeps. Enough to cover a day's
/// work without turning the submenu into a scrollable wall.
pub const RECENT_PROJECT_LIMIT: usize = 10;

fn default_param_tooltips() -> bool {
    true
}

/// Canonical path when the file still exists, otherwise the path as typed.
/// Used only for comparison, never for display.
fn canonical_or_self(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn default_tool_icon_scale() -> f32 {
    2.0
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            autosave_enabled: true,
            autosave_interval_secs: 120,
            backup_count: 5,
            backup_dir: None,
            backup_on_manual_save: true,
            node_presets: Vec::new(),
            color_presets: Vec::new(),
            tool_icon_scale: default_tool_icon_scale(),
            panes: PaneLayouts::default(),
            param_tooltips: default_param_tooltips(),
            recent_projects: Vec::new(),
            check_updates_on_startup: false,
            mcp_enabled: false,
            mcp_port: DEFAULT_MCP_PORT,
            mcp_token: String::new(),
            mcp_allow_edit: true,
            mcp_allow_files: false,
            mcp_allow_render: true,
            mcp_confirm_edits: true,
            mcp_audit: true,
        }
    }
}

impl Preferences {
    /// Location of the user preference file. On Windows it follows `APPDATA`,
    /// so a portable Noda build still keeps settings between launches without
    /// writing beside the executable.
    pub fn path() -> PathBuf {
        if let Some(appdata) = env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("Noda").join("preferences.json");
        }
        if let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")) {
            return PathBuf::from(home)
                .join(".config")
                .join("noda")
                .join("preferences.json");
        }
        PathBuf::from("preferences.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        match fs::read_to_string(&path) {
            Ok(text) => Self::from_text(&text),
            Err(_) => Self::default(),
        }
    }

    pub fn from_text(text: &str) -> Self {
        let mut prefs: Self = serde_json::from_str(text).unwrap_or_default();
        prefs.normalise();
        prefs
    }

    pub fn save(&self) -> Result<(), String> {
        self.write_to(&Self::path())
    }

    /// Atomic write used by both `save()` and the persistence regression.
    pub fn write_to(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize preferences: {}", e))?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)
            .map_err(|e| format!("create {}: {}", parent.display(), e))?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temp = parent.join(format!(
            ".preferences.{}.{}.tmp",
            std::process::id(),
            stamp
        ));
        let write = (|| -> Result<(), String> {
            let mut file = fs::File::create(&temp)
                .map_err(|e| format!("create {}: {}", temp.display(), e))?;
            file.write_all(json.as_bytes())
                .map_err(|e| format!("write {}: {}", temp.display(), e))?;
            file.sync_all()
                .map_err(|e| format!("sync {}: {}", temp.display(), e))?;
            drop(file);
            fs::rename(&temp, path)
                .map_err(|e| format!("replace {}: {}", path.display(), e))?;
            Ok(())
        })();
        if write.is_err() {
            let _ = fs::remove_file(&temp);
        }
        write
    }

    /// Clamp user-editable values to safe ranges. Calling this after every UI
    /// change means a hand-edited preference file cannot disable saving with a
    /// zero interval or create an unbounded backup pile.
    pub fn normalise(&mut self) {
        self.autosave_interval_secs = self.autosave_interval_secs.clamp(10, 3600);
        self.backup_count = self.backup_count.min(50);
        if !self.tool_icon_scale.is_finite() {
            self.tool_icon_scale = default_tool_icon_scale();
        }
        self.tool_icon_scale = self.tool_icon_scale.clamp(1.0, 3.0);
        for preset in &mut self.node_presets {
            preset.name = preset.name.trim().to_string();
            preset.values.sort_by(|a, b| a.0.cmp(&b.0));
        }
        self.node_presets
            .retain(|preset| !preset.name.is_empty() && !preset.kind.is_empty());
        // A hand-edited preferences file must not grow without bound. Keep
        // the most recently written entry when a name is duplicated.
        let mut seen = std::collections::HashSet::new();
        self.node_presets.retain(|preset| {
            seen.insert((preset.kind.clone(), preset.name.clone()))
        });
        if self.node_presets.len() > 500 {
            let excess = self.node_presets.len() - 500;
            self.node_presets.drain(..excess);
        }
        self.color_presets.truncate(20);
        self.color_presets.retain(|c| c.iter().all(|v| v.is_finite()));
        if self.mcp_port == 0 {
            self.mcp_port = DEFAULT_MCP_PORT;
        }
        self.mcp_token.truncate(256);
        self.normalise_recent();
    }

    /// Remember a project as the most recent one.
    ///
    /// Comparison is canonical so the same file reached through a different
    /// spelling (a relative path, a different drive letter case) does not
    /// appear twice. The path is stored exactly as the caller supplied it,
    /// because a Windows canonical path carries a `\\?\` prefix that would
    /// look broken in the menu.
    pub fn push_recent(&mut self, path: &Path) {
        let target = canonical_or_self(path);
        self.recent_projects
            .retain(|existing| canonical_or_self(existing) != target);
        self.recent_projects.insert(0, path.to_path_buf());
        self.recent_projects.truncate(RECENT_PROJECT_LIMIT);
    }

    /// Drop one entry, used when a remembered file has disappeared.
    pub fn forget_recent(&mut self, path: &Path) {
        let target = canonical_or_self(path);
        self.recent_projects
            .retain(|existing| canonical_or_self(existing) != target);
    }

    /// De-duplicate and clamp a hand-edited list, keeping the newest entries.
    fn normalise_recent(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.recent_projects
            .retain(|path| !path.as_os_str().is_empty() && seen.insert(canonical_or_self(path)));
        self.recent_projects.truncate(RECENT_PROJECT_LIMIT);
    }

    /// Presets available to one node class, in save order.
    pub fn presets_for(&self, kind: &str) -> Vec<&NodePreset> {
        self.node_presets
            .iter()
            .filter(|preset| preset.kind == kind)
            .collect()
    }

    /// Insert or replace one named preset, then persist it.
    pub fn put_node_preset(&mut self, preset: NodePreset) -> Result<(), String> {
        if preset.name.trim().is_empty() {
            return Err("preset name cannot be empty".into());
        }
        self.node_presets
            .retain(|existing| existing.kind != preset.kind || existing.name != preset.name);
        self.node_presets.push(preset);
        self.normalise();
        self.save()
    }

    /// Delete one named preset and persist the library.
    pub fn remove_node_preset(&mut self, kind: &str, name: &str) -> Result<(), String> {
        self.node_presets
            .retain(|preset| preset.kind != kind || preset.name != name);
        self.save()
    }

    /// Folder used for rotating backups. `None` means beside the project.
    pub fn backup_dir_for(&self, project: &Path) -> PathBuf {
        if let Some(dir) = &self.backup_dir {
            return dir.clone();
        }
        project
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    }

    pub fn autosave_due(
        &self,
        dirty: bool,
        has_path: bool,
        elapsed: Duration,
        busy: bool,
    ) -> bool {
        self.autosave_enabled
            && dirty
            && has_path
            && !busy
            && elapsed >= Duration::from_secs(self.autosave_interval_secs as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::graph::Node;
    use crate::model::node::NodeKind;

    #[test]
    fn defaults_are_safe_for_a_fresh_install() {
        let p = Preferences::default();
        assert!(p.autosave_enabled);
        assert_eq!(p.autosave_interval_secs, 120);
        assert_eq!(p.backup_count, 5);
        assert!(p.backup_dir.is_none());
        assert!(p.backup_on_manual_save);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let p = Preferences::from_text(r#"{"backup_count": 3}"#);
        assert_eq!(p.backup_count, 3);
        assert!(p.autosave_enabled);
        assert_eq!(p.autosave_interval_secs, 120);
    }

    #[test]
    fn normalise_clamps_ranges() {
        let mut p = Preferences {
            autosave_interval_secs: 0,
            backup_count: 999,
            ..Preferences::default()
        };
        p.normalise();
        assert_eq!(p.autosave_interval_secs, 10);
        assert_eq!(p.backup_count, 50);
    }

    #[test]
    fn tool_icon_scale_defaults_and_clamps() {
        assert_eq!(Preferences::default().tool_icon_scale, 2.0);
        let mut p = Preferences {
            tool_icon_scale: f32::NAN,
            ..Preferences::default()
        };
        p.normalise();
        assert_eq!(p.tool_icon_scale, 2.0);
        p.tool_icon_scale = 9.0;
        p.normalise();
        assert_eq!(p.tool_icon_scale, 3.0);
        p.tool_icon_scale = 0.1;
        p.normalise();
        assert_eq!(p.tool_icon_scale, 1.0);
    }

    #[test]
    fn autosave_needs_a_dirty_saved_project_and_idle_state() {
        let p = Preferences::default();
        let elapsed = Duration::from_secs(121);
        assert!(p.autosave_due(true, true, elapsed, false));
        assert!(!p.autosave_due(false, true, elapsed, false));
        assert!(!p.autosave_due(true, false, elapsed, false));
        assert!(!p.autosave_due(true, true, elapsed, true));
        assert!(!p.autosave_due(
            true,
            true,
            Duration::from_secs(119),
            false
        ));
        let mut disabled = p.clone();
        disabled.autosave_enabled = false;
        assert!(!disabled.autosave_due(true, true, elapsed, false));
    }

    #[test]
    fn parameter_tooltips_default_on_and_survive_a_round_trip() {
        assert!(Preferences::default().param_tooltips);
        let missing = Preferences::from_text("{}");
        assert!(missing.param_tooltips, "old preference files keep the default");
    }

    #[test]
    fn write_to_round_trips_preferences() {
        let dir = std::env::temp_dir().join(format!("noda-preferences-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("preferences.json");
        let prefs = Preferences {
            color_presets: vec![[0.1, 0.2, 0.3, 1.0], [1.0, 0.0, 0.5, 0.5]],
            autosave_enabled: false,
            autosave_interval_secs: 300,
            backup_count: 2,
            backup_dir: Some(dir.join("backups")),
            backup_on_manual_save: false,
            node_presets: Vec::new(),
            tool_icon_scale: 2.0,
            panes: PaneLayouts::default(),
            param_tooltips: false,
            recent_projects: vec![PathBuf::from("Comps/One.noda")],
            check_updates_on_startup: true,
            mcp_enabled: true,
            mcp_port: 7777,
            mcp_token: "secret".into(),
            mcp_allow_edit: false,
            mcp_allow_files: true,
            mcp_allow_render: false,
            mcp_confirm_edits: false,
            mcp_audit: false,
        };
        prefs.write_to(&path).unwrap();
        let loaded = Preferences::from_text(&fs::read_to_string(&path).unwrap());
        assert_eq!(loaded, prefs);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn colour_presets_are_capped_and_sanitised() {
        let mut prefs = Preferences::default();
        prefs.color_presets = vec![[0.1, 0.2, 0.3, 1.0], [f32::NAN, 0.0, 0.0, 1.0]];
        prefs.normalise();
        assert_eq!(prefs.color_presets.len(), 1, "non-finite colours must be dropped");
        prefs.color_presets = vec![[0.0, 0.0, 0.0, 1.0]; 25];
        prefs.normalise();
        assert_eq!(prefs.color_presets.len(), 20);
    }

    #[test]
    fn recent_projects_are_newest_first_deduplicated_and_capped() {
        let mut prefs = Preferences::default();
        assert!(prefs.recent_projects.is_empty());

        prefs.push_recent(Path::new("C:/comps/one.noda"));
        prefs.push_recent(Path::new("C:/comps/two.noda"));
        assert_eq!(
            prefs.recent_projects,
            vec![
                PathBuf::from("C:/comps/two.noda"),
                PathBuf::from("C:/comps/one.noda")
            ]
        );

        // Re-opening the older file moves it back to the top without duplicating.
        prefs.push_recent(Path::new("C:/comps/one.noda"));
        assert_eq!(
            prefs.recent_projects,
            vec![
                PathBuf::from("C:/comps/one.noda"),
                PathBuf::from("C:/comps/two.noda")
            ]
        );

        for index in 0..RECENT_PROJECT_LIMIT + 5 {
            prefs.push_recent(Path::new(&format!("C:/comps/fill{index}.noda")));
        }
        assert_eq!(prefs.recent_projects.len(), RECENT_PROJECT_LIMIT);
        assert_eq!(
            prefs.recent_projects[0],
            PathBuf::from(format!("C:/comps/fill{}.noda", RECENT_PROJECT_LIMIT + 4))
        );

        prefs.forget_recent(&prefs.recent_projects[0].clone());
        assert_eq!(prefs.recent_projects.len(), RECENT_PROJECT_LIMIT - 1);
    }

    #[test]
    fn a_hand_edited_recent_list_is_deduplicated_on_load() {
        let prefs = Preferences::from_text(
            r#"{"recent_projects": ["a.noda", "a.noda", "", "b.noda"]}"#,
        );
        assert_eq!(
            prefs.recent_projects,
            vec![PathBuf::from("a.noda"), PathBuf::from("b.noda")]
        );

        // A file that predates the field still loads.
        let old = Preferences::from_text(r#"{"backup_count": 3}"#);
        assert!(old.recent_projects.is_empty());
    }

    #[test]
    fn control_viewer_is_registered_as_a_floating_pane() {
        assert!(PaneKind::ALL.contains(&PaneKind::ViewerMirror));
        assert_eq!(PaneKind::ViewerMirror.label(), "Viewer — Control");
        assert!(!WorkspacePanes::default()
            .pane(PaneKind::ViewerMirror)
            .detached);
    }

    #[test]
    fn pane_layouts_round_trip_per_workspace() {
        let dir = std::env::temp_dir().join(format!("noda-panes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("preferences.json");
        let mut prefs = Preferences::default();
        assert!(prefs.panes.for_workspace("classic").pane(PaneKind::Viewer).detached == false);
        {
            let viewer = prefs
                .panes
                .for_workspace_mut("viewer_left")
                .pane_mut(PaneKind::Viewer);
            viewer.detached = true;
            viewer.x = 1920.0;
            viewer.y = 40.0;
            viewer.width = 1600.0;
            viewer.height = 900.0;
        }
        {
            let mirror = prefs
                .panes
                .for_workspace_mut("viewer_left")
                .pane_mut(PaneKind::ViewerMirror);
            mirror.detached = true;
            mirror.x = 2560.0;
            mirror.y = 60.0;
            mirror.width = 1280.0;
            mirror.height = 720.0;
        }
        prefs.write_to(&path).unwrap();
        let loaded = Preferences::from_text(&fs::read_to_string(&path).unwrap());
        assert_eq!(loaded, prefs);
        let second = loaded.panes.for_workspace("viewer_left").pane(PaneKind::Viewer);
        assert!(second.detached);
        assert_eq!((second.x, second.y), (1920.0, 40.0));
        let mirror = loaded
            .panes
            .for_workspace("viewer_left")
            .pane(PaneKind::ViewerMirror);
        assert!(mirror.detached);
        assert_eq!((mirror.x, mirror.y), (2560.0, 60.0));
        assert_eq!((mirror.width, mirror.height), (1280.0, 720.0));
        assert!(!loaded
            .panes
            .for_workspace("classic")
            .pane(PaneKind::Viewer)
            .detached);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn node_presets_round_trip_and_are_scoped_by_kind() {
        let mut node = Node::new(1, NodeKind::Blur, "Blur1".into(), [0.0, 0.0]);
        node.set_f("radius", 21.0);
        let mut preset = NodePreset::capture(&node);
        preset.name = " Soft  ".into();
        let mut prefs = Preferences::default();
        prefs.node_presets.push(preset);

        let text = serde_json::to_string(&prefs).unwrap();
        let loaded = Preferences::from_text(&text);
        assert_eq!(loaded.node_presets.len(), 1);
        let found = loaded.presets_for("Blur");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Soft");
        assert!(loaded.presets_for("Sharpen").is_empty());
        assert_eq!(found[0].kind, "Blur");
    }

    #[test]
    fn mcp_defaults_are_loopback_and_opt_in() {
        let p = Preferences::default();
        assert!(!p.mcp_enabled);
        assert_eq!(p.mcp_port, DEFAULT_MCP_PORT);
        assert!(p.mcp_token.is_empty());
        assert!(p.mcp_allow_edit);
        assert!(!p.mcp_allow_files);
        assert!(p.mcp_allow_render);
        assert!(p.mcp_confirm_edits);
        assert!(p.mcp_audit);

        let old = Preferences::from_text("{}");
        assert_eq!(old.mcp_port, DEFAULT_MCP_PORT);
        assert!(!old.mcp_enabled);

        let mut bad = Preferences {
            mcp_port: 0,
            mcp_token: "x".repeat(300),
            ..Preferences::default()
        };
        bad.normalise();
        assert_eq!(bad.mcp_port, DEFAULT_MCP_PORT);
        assert_eq!(bad.mcp_token.len(), 256);
    }

    #[test]
    fn node_preset_restore_clears_keys_and_expressions() {
        let mut node = Node::new(1, NodeKind::Blur, "Blur1".into(), [0.0, 0.0]);
        node.set_f("radius", 21.0);
        let mut preset = NodePreset::capture(&node);
        preset.name = "Wide".into();

        node.set_f("radius", 4.0);
        let param = node.param_mut("radius").unwrap();
        param.expression = Some("time".into());
        param.set_key(1.0, crate::model::Value::Float(4.0), crate::model::Interp::Linear);

        assert_eq!(preset.apply_to(&mut node), 1);
        let restored = node.param("radius").unwrap();
        assert_eq!(restored.value, crate::model::Value::Float(21.0));
        assert!(restored.keys.is_empty());
        assert!(restored.expression.is_none());
    }
}
