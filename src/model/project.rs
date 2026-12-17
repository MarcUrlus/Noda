use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::graph::{Graph, NodeId, Node};
use super::node::{self, NodeKind};
use super::param::{MaskPoint, Param, Value};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Format {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub start: i32,
    pub end: i32,
}

impl Default for Format {
    fn default() -> Self {
        Format {
            width: 1920,
            height: 1080,
            fps: 24.0,
            start: 0,
            end: 100,
        }
    }
}

impl Format {
    /// Common delivery resolutions offered in the timeline controls.
    pub const PRESETS: &'static [(&'static str, u32, u32)] = &[
        ("HD 720p", 1280, 720),
        ("FHD 1080p", 1920, 1080),
        ("DCI 2K", 2048, 1080),
        ("UHD 4K", 3840, 2160),
        ("DCI 4K", 4096, 2160),
        ("UHD 8K", 7680, 4320),
    ];

    /// Common delivery frame rates offered in the project and output menus.
    pub const FPS_PRESETS: &'static [(&'static str, f32)] = &[
        ("24 fps", 24.0),
        ("23.97 fps", 23.97),
        ("25 fps", 25.0),
        ("29.97 fps", 29.97),
        ("30 fps", 30.0),
        ("60 fps", 60.0),
    ];

    pub fn preset_name(&self) -> &'static str {
        Format::PRESETS
            .iter()
            .find(|(_, w, h)| *w == self.width && *h == self.height)
            .map(|(name, _, _)| *name)
            .unwrap_or("Custom")
    }

    pub fn apply_preset(&mut self, name: &str) -> bool {
        if let Some((_, w, h)) = Format::PRESETS.iter().find(|(n, _, _)| *n == name) {
            self.width = *w;
            self.height = *h;
            true
        } else {
            false
        }
    }

    pub fn fps_preset_name(fps: f32) -> &'static str {
        Format::FPS_PRESETS
            .iter()
            .find(|(_, value)| (*value - fps).abs() < 0.001)
            .map(|(name, _)| *name)
            .unwrap_or("Custom")
    }

}

/// Bumped whenever a load-time migration has to run exactly once. Projects
/// written before this field existed deserialize as 0, so their migrations run
/// on the next load and never again.
///
/// 3: a tracker's default output became "None" instead of "Path", so old
///    projects that were never given an output no longer warp their own plate.
/// 5: the Text font changed from a fixed enum to a persisted font selector so
///    every installed system face can be used without index drift.
/// 6: Channels Manager's channel pickers changed from fixed enum indices to named
///    selectors, so layer channels from any EXR can be chosen by name.
/// 7: Channels Manager gained Layer Input so a named Output Layer could extract from A
///    or B instead of only writing an invisible sidecar channel.
/// 8: Layer Input was removed; the `A.`/`B.` prefix on the R channel selector
///    already identifies the source clip for a named Output Layer.
/// 9: ColorLookup's black/mid/white knobs became editable master/R/G/B/A
///    curves, so old three-point settings are converted to spline points.
/// 10: Noise gained Animate/Evolution Speed; GridWarp and HeatDistortion were
///     added with animated control points and noise displacement.
/// 11: Defocus gained a Z input between its image and mask slots, plus depth
///     focus controls. Old two-slot Defocus nodes keep their mask connection.
/// 12: Roto gained a Source input before its mask slot for brush, clone and
///     reveal strokes. Old one-slot Roto nodes keep their mask connection.
/// 14: Move2D, Rotate and Scale were merged into Transform. Old nodes keep
///     their values, keys and links, with Scale's X/Y becoming Scale X/Y.
/// 17: Noise's Animate/Evolution Speed controls were removed. The generator is
///     always static; Scale, Octaves, Seed and Monochrome remain keyable.
/// 18: GridWarp wiggle moved from a literal expression amount to the visible
///     `wiggle_amount` control. Meshes corrupted by the old pixel-sized amount
///     are restored to the normalised identity grid.
/// 19: `wiggle_amount` changed from a normalised fraction to output pixels.
///     Old values are converted with the smaller project dimension and the
///     expression now divides the control by `min(width, height)`.
/// 21: 3D Scene gained a dedicated CAM slot 0, its Object sockets moved to
///     1…N and gain a new spare whenever one is connected; Scanline Render was
///     reduced to its single Scene socket. Old renders move their Camera link
///     to the upstream hub's CAM socket, or get a hub when they had none.
/// 22: 3D Model gained a Material socket and 3D Card gained project-ratio and
///     subdivision controls. The generic socket pass pads old 3D Model nodes
///     with an empty Material input; the new params use their defaults.
/// 23: 3D node display names changed from "Camera 3D" to "3D Camera" and so on.
///     Nodes still using an untouched legacy default name are renamed once;
///     user-written names are left alone.
/// 24: 3D Text gained a real mesh, Material socket and automatic UVs. Projects
///     written before the mesh path keep `Geometry = Legacy`.
/// 25: Particle3D gained the Fyrox-style emitter. Older comps are pinned to
///     `Model = Legacy` so their particle renders are unchanged.
/// 26: HueCurves was retired. Old nodes are rewritten as AdjustHSV with their
///     hue, saturation, gain and Mix mapped onto the equivalent controls.
pub const PROJECT_VERSION: u32 = 26;

/// Rename only default 3D node names such as `Camera 3D` or `Camera 3D12`.
/// A custom name that merely contains the old words is deliberately preserved.
fn migrate_three_d_display_name(node: &mut Node) {
    const RENAMES: &[(NodeKind, &str, &str)] = &[
        (NodeKind::CameraTracker3D, "Camera Tracker 3D", "3D Camera Tracker"),
        (NodeKind::Camera3D, "Camera 3D", "3D Camera"),
        (NodeKind::Card3D, "Card 3D", "3D Card"),
        (NodeKind::Projector3D, "Projector 3D", "3D Projector"),
        (NodeKind::Material3D, "Material 3D", "3D Material"),
        (NodeKind::Scene3D, "Scene 3D", "3D Scene"),
        (NodeKind::Light3D, "Light 3D", "3D Light"),
        (NodeKind::Text3D, "Text 3D", "3D Text"),
        (NodeKind::Particle3D, "Particle 3D", "3D Particles"),
        (NodeKind::Model3D, "Model 3D", "3D Model"),
    ];
    let Some((_, old, new)) = RENAMES.iter().find(|(kind, old, _)| {
        *kind == node.kind
            && (node.name == *old
                || node
                    .name
                    .strip_prefix(old)
                    .is_some_and(|suffix| suffix.chars().all(|c| c.is_ascii_digit())))
    }) else {
        return;
    };
    let suffix = node.name.strip_prefix(old).unwrap_or("");
    node.name = format!("{new}{suffix}");
}

/// 3D Text used to be a stack of offset text plates. It now builds a real
/// extruded mesh. Projects written before that change carry no `geometry`
/// parameter; give them `Legacy` so reopening them does not silently change
/// how they render. Projects that already saved the parameter keep their choice.
fn migrate_text3d_geometry(node: &mut Node) {
    if node.kind != NodeKind::Text3D || node.param(node::TEXT_GEOMETRY_KEY).is_some() {
        return;
    }
    node.params.push(
        Param::enumeration(
            node::TEXT_GEOMETRY_KEY,
            "Geometry",
            node::TEXT_GEOMETRY_LEGACY,
            node::TEXT_GEOMETRY_OPTIONS,
        )
        .group("Geometry"),
    );
}

/// Find the first 3D Scene hub upstream of `root`, including `root` itself.
/// Used once at load time to migrate legacy Camera sockets.
fn upstream_scene_hub(g: &Graph, root: Option<NodeId>) -> Option<NodeId> {
    let root = root?;
    let mut stack = vec![root];
    let mut seen = HashSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = g.node(id) else { continue };
        if n.kind == NodeKind::Scene3D {
            return Some(id);
        }
        for child in n.inputs.iter().flatten() {
            stack.push(*child);
        }
    }
    None
}

/// Fold a legacy Move2D/Rotate/Scale node into the combined Transform node.
/// The three operators share the same sockets; only the parameter names of
/// Scale differ, so its X/Y values become Scale X/Y and its translation stays
/// at zero.
fn migrate_transform_node(node: &mut Node) {
    let legacy = node.kind;
    if !matches!(
        legacy,
        NodeKind::Move2D | NodeKind::Rotate | NodeKind::Scale
    ) {
        return;
    }
    let saved = node.params.clone();
    let mapping: &[(&str, &str)] = match legacy {
        NodeKind::Move2D => &[
            ("x", "x"),
            ("y", "y"),
            ("scale_x", "scale_x"),
            ("scale_y", "scale_y"),
            ("angle", "angle"),
            ("center_x", "center_x"),
            ("center_y", "center_y"),
            ("wrap", "wrap"),
        ],
        NodeKind::Rotate => &[
            ("angle", "angle"),
            ("center_x", "center_x"),
            ("center_y", "center_y"),
        ],
        NodeKind::Scale => &[
            ("x", "scale_x"),
            ("y", "scale_y"),
            ("center_x", "center_x"),
            ("center_y", "center_y"),
        ],
        _ => unreachable!(),
    };
    node.kind = NodeKind::Transform;
    let defaults = NodeKind::Transform.default_params();
    let valid: Vec<String> = defaults.iter().map(|p| p.key.clone()).collect();
    node.params.retain(|p| valid.contains(&p.key));
    // Rotate and Scale did not have all of Transform's knobs, so add the
    // missing targets before transferring their saved values and keys.
    for param in defaults {
        if !node.params.iter().any(|p| p.key == param.key) {
            node.params.push(param);
        }
    }
    for (from, to) in mapping {
        let Some(source) = saved.iter().find(|p| p.key == *from) else {
            continue;
        };
        let Some(target) = node.params.iter_mut().find(|p| p.key == *to) else {
            continue;
        };
        target.value = source.value.clone();
        target.keys = source.keys.clone();
        target.expression = source.expression.clone();
        target.expression_language = source.expression_language;
    }
    // Scale's X/Y were scale factors, not translation. Clear the inherited
    // Transform translation so the migrated image is not also moved.
    if legacy != NodeKind::Move2D {
        for key in ["x", "y"] {
            if let Some(param) = node.param_mut(key) {
                param.value = Value::Float(0.0);
                param.keys.clear();
                param.expression = None;
            }
        }
    }
}

/// HueCurves was retired: its hue rotation, saturation and gain are already
/// covered by AdjustHSV. Convert old nodes so existing comps keep their look:
/// the multiplicative Saturation and Gain become AdjustHSV's additive
/// Saturation and Value offsets, and the old Mix becomes universal Strength.
fn migrate_hue_curves_node(node: &mut Node) {
    if node.kind != NodeKind::HueCurves {
        return;
    }
    let saved = node.params.clone();
    node.kind = NodeKind::AdjustHSV;
    let defaults = NodeKind::AdjustHSV.default_params();
    let valid: Vec<String> = defaults.iter().map(|p| p.key.clone()).collect();
    node.params.retain(|p| valid.contains(&p.key));
    for param in defaults {
        if !node.params.iter().any(|p| p.key == param.key) {
            node.params.push(param);
        }
    }
    let transfer = |from: &str,
                    to: &str,
                    map: &dyn Fn(f32) -> f32,
                    node: &mut Node| {
        let Some(source) = saved.iter().find(|p| p.key == from) else {
            return;
        };
        let Some(target) = node.params.iter_mut().find(|p| p.key == to) else {
            return;
        };
        target.value = Value::Float(map(source.value.as_f32()));
        target.keys = source
            .keys
            .iter()
            .map(|key| {
                let mut key = key.clone();
                key.value = Value::Float(map(key.value.as_f32()));
                key
            })
            .collect();
        target.expression = source.expression.clone();
        target.expression_language = source.expression_language;
    };
    let identity = |v: f32| v;
    let multiplicative_to_additive = |v: f32| v - 1.0;
    transfer("hue", "hue", &identity, node);
    transfer("sat", "sat", &multiplicative_to_additive, node);
    transfer("gain", "val", &multiplicative_to_additive, node);
    transfer("mix", "strength", &identity, node);
}

/// Read the amount from a legacy literal `wiggle(freq, amount, ...)` so an
/// artist's chosen strength survives the move to the shared control.
fn legacy_wiggle_amount(expr: &str) -> Option<f32> {
    let inner = expr.trim().strip_prefix("wiggle(")?.rsplit_once(')')?.0;
    let mut parts = inner.split(',');
    parts.next()?;
    parts.next()?.trim().parse::<f32>().ok()
}

/// Version 18 gave GridWarp wiggle a visible amplitude control and repaired
/// meshes that earlier pixel-sized wiggle amounts pushed far outside the frame.
fn migrate_grid_warp_wiggle_v18(node: &mut Node) {
    if node.kind != NodeKind::GridWarp {
        return;
    }
    let cols = node.i("columns").clamp(2, 16) as usize;
    let rows = node.i("rows").clamp(2, 16) as usize;
    let legacy_amount = {
        let Some(param) = node.param_mut("points") else {
            return;
        };
        let exploded = match &param.value {
            Value::Points(points) => points.iter().any(|point| {
                !point.pos[0].is_finite()
                    || !point.pos[1].is_finite()
                    || point.pos[0].abs() > 2.0
                    || point.pos[1].abs() > 2.0
            }),
            _ => false,
        };
        if exploded {
            param.value = Value::Points(node::grid_warp_points(cols, rows));
            param.keys.clear();
        }
        let amount = param.expression.as_deref().and_then(legacy_wiggle_amount);
        let is_wiggle = param
            .expression
            .as_deref()
            .is_some_and(|text| text.trim_start().to_ascii_lowercase().starts_with("wiggle("));
        if is_wiggle {
            let language = param.expression_language;
            param.expression = Some(node::grid_wiggle_expression(language));
        }
        amount
    };
    if let Some(amount) = legacy_amount {
        node::set_grid_wiggle_amount(node, amount);
    } else {
        node::ensure_grid_wiggle_amount(node);
    }
}

/// Version 19 turns the normalised v18 `wiggle_amount` into output pixels.
/// Values above the old 0.1 ceiling are assumed to be hand-edited pixel values
/// and are left alone (apart from the final 0..50 clamp).
fn migrate_grid_warp_wiggle_to_pixels(node: &mut Node, format: &Format, source_version: u32) {
    if node.kind != NodeKind::GridWarp || source_version >= 19 {
        return;
    }
    const LEGACY_NORMALISED_MAX: f32 = 0.1;
    let min_dimension = format.width.min(format.height).max(1) as f32;
    let convert = |value: f32| -> f32 {
        if value.is_finite() && value.abs() <= LEGACY_NORMALISED_MAX + f32::EPSILON {
            (value * min_dimension).clamp(0.0, node::GRID_WIGGLE_AMOUNT_MAX)
        } else {
            value
        }
    };

    let next = convert(node.f(node::GRID_WIGGLE_AMOUNT_KEY));
    if let Some(param) = node.param_mut(node::GRID_WIGGLE_AMOUNT_KEY) {
        for key in &mut param.keys {
            if let Value::Float(value) = key.value {
                key.value = Value::Float(convert(value));
            }
        }
    }
    node::set_grid_wiggle_amount(node, next);
}

/// A GridWarp mesh with adjacent points stacked on the same position cannot
/// be inverted: its cells have zero area and resizing from it keeps collapsing
/// interior points. Repair it regardless of project version so a damaged saved
/// comp opens as a usable flat grid instead of silently doing nothing.
fn repair_grid_warp_mesh(node: &mut Node) {
    if node.kind != NodeKind::GridWarp {
        return;
    }
    let cols = node.i("columns").clamp(2, 16) as usize;
    let rows = node.i("rows").clamp(2, 16) as usize;
    let (collapsed, out_of_cell) = match node.param("points").map(|param| &param.value) {
        Some(Value::Points(points)) if points.len() == cols * rows => {
            let same = |a: &MaskPoint, b: &MaskPoint| {
                (a.pos[0] - b.pos[0]).abs() < 1e-4
                    && (a.pos[1] - b.pos[1]).abs() < 1e-4
            };
            let mut collapsed = false;
            'rows: for r in 0..rows {
                for c in 1..cols {
                    if same(&points[r * cols + c - 1], &points[r * cols + c]) {
                        collapsed = true;
                        break 'rows;
                    }
                }
            }
            if !collapsed {
                'columns: for c in 0..cols {
                    for r in 1..rows {
                        if same(&points[(r - 1) * cols + c], &points[r * cols + c]) {
                            collapsed = true;
                            break 'columns;
                        }
                    }
                }
            }
            let clamped = node::clamp_grid_warp_points(points, cols, rows);
            let out_of_cell = clamped
                .iter()
                .zip(points)
                .any(|(a, b)| (a.pos[0] - b.pos[0]).abs() > 1e-6 || (a.pos[1] - b.pos[1]).abs() > 1e-6);
            (collapsed, out_of_cell)
        }
        _ => (true, false),
    };
    if collapsed {
        if let Some(param) = node.param_mut("points") {
            param.value = Value::Points(node::grid_warp_points(cols, rows));
            param.keys.clear();
        }
    } else if out_of_cell {
        if let Some(param) = node.param_mut("points") {
            if let Value::Points(points) = &param.value {
                param.value = Value::Points(node::clamp_grid_warp_points(points, cols, rows));
            }
            for key in &mut param.keys {
                if let Value::Points(points) = &key.value {
                    key.value = Value::Points(node::clamp_grid_warp_points(points, cols, rows));
                }
            }
        }
    }
}

/// Older builds saved a detected image sequence as a bare filename such as
/// `shot.########.exr`. That pattern resolves against the process working
/// directory, so the sequence was found during import but rendered nothing.
/// On load, look for the first numbered file next to the project and in nearby
/// folders, then store a fully qualified pattern. The repair is self-limiting:
/// current builds always write a directory-qualified path, so a repaired
/// project never matches the condition again.
fn repair_legacy_sequence_paths(project: &mut Project, path: &Path) {
    let Some(root) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return;
    };
    // Comps commonly live beside, or one folder below, their footage.
    let bases: Vec<PathBuf> = [Some(root.to_path_buf()), root.parent().map(Path::to_path_buf)]
        .into_iter()
        .flatten()
        .collect();
    let mut roots: Vec<PathBuf> = Vec::new();
    for base in &bases {
        if !roots.contains(base) {
            roots.push(base.clone());
        }
        if let Ok(entries) = fs::read_dir(base) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    let candidate = entry.path();
                    if roots.len() < 256 && !roots.contains(&candidate) {
                        roots.push(candidate);
                    }
                }
            }
        }
    }

    let mut notes = Vec::new();
    for node in &mut project.graph.nodes {
        if node.kind != NodeKind::FileIn || !node.b("sequence") {
            continue;
        }
        let pattern = node.t("path");
        if pattern.trim().is_empty()
            || Path::new(&pattern)
                .parent()
                .is_some_and(|parent| !parent.as_os_str().is_empty())
        {
            continue;
        }
        let first_frame = crate::engine::expand_path(&pattern, node.i("seq_first"));
        let Some(folder) = roots.iter().find(|dir| dir.join(&first_frame).is_file()) else {
            notes.push(format!(
                "FileIn '{}' has a sequence path without a folder; reselect its first frame to relink",
                node.name
            ));
            continue;
        };
        let qualified = folder.join(&pattern).to_string_lossy().into_owned();
        if let Some(param) = node.param_mut("path") {
            param.value = Value::Text(qualified);
            notes.push(format!(
                "relinked FileIn '{}' to {}",
                node.name,
                folder.display()
            ));
        }
    }
    project.load_notes.extend(notes);
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub graph: Graph,
    pub format: Format,
    pub current_frame: i32,
    /// Optional subset of the timeline written by Render Range.
    #[serde(default)]
    pub render_range: Option<(i32, i32)>,
    pub viewer: Option<NodeId>,
    pub selected: Option<NodeId>,
    /// Colour management for this composition. Stored in the document so the
    /// picture is reproducible: the working space, display and view travel with
    /// the comp instead of depending on a local preference.
    #[serde(default)]
    pub colour: crate::engine::ocio::ColourSettings,
    #[serde(default)]
    pub version: u32,
    /// Version read from disk before migrations run. Used by the app for
    /// viewer-space corrections that need the rendered viewer format.
    #[serde(skip)]
    pub loaded_version: u32,
    /// Non-persistent hints produced while opening a project: footage that was
    /// relinked, or media that still has to be selected again. The app shows
    /// these in the status bar; they are never written back into the file.
    #[serde(skip)]
    pub load_notes: Vec<String>,
}

impl Default for Project {
    fn default() -> Self {
        Project {
            name: "untitled".into(),
            graph: Graph::new(),
            format: Format::default(),
            current_frame: 0,
            render_range: None,
            viewer: None,
            selected: None,
            colour: crate::engine::ocio::ColourSettings::default(),
            version: PROJECT_VERSION,
            loaded_version: PROJECT_VERSION,
            load_notes: Vec::new(),
        }
    }
}

impl Project {
    /// Inclusive frame range written by Render Range. Falls back to the whole
    /// timeline and is always clamped to it.
    pub fn render_bounds(&self) -> (i32, i32) {
        let (start, end) = self
            .render_range
            .unwrap_or((self.format.start, self.format.end));
        let start = start.clamp(self.format.start, self.format.end);
        let end = end.clamp(start, self.format.end);
        (start, end)
    }

    pub fn clamp_render_range(&mut self) {
        if self.render_range.is_some() {
            self.render_range = Some(self.render_bounds());
        }
    }

    /// Keep exactly the Viewer-node model: a project has at least one Viewer,
    /// and the viewer panel always points at a Viewer rather than an arbitrary
    /// selected node. When a project predates that rule, the node that used to
    /// be on screen becomes the new Viewer's input so nothing visually changes.
    pub fn ensure_viewer(&mut self) -> NodeId {
        if let Some(id) = self.viewer {
            if self
                .graph
                .node(id)
                .is_some_and(|n| n.kind == NodeKind::Viewer)
            {
                return id;
            }
        }
        if let Some(id) = self
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Viewer)
            .map(|n| n.id)
        {
            self.viewer = Some(id);
            return id;
        }
        let previous = self.viewer.or(self.selected);
        let pos = previous
            .and_then(|id| self.graph.node(id))
            .map(|n| [n.pos[0] + 320.0, n.pos[1] + 140.0])
            .unwrap_or([420.0, 120.0]);
        let id = self.graph.add_node(NodeKind::Viewer, pos);
        if let Some(node) = self.graph.node_mut(id) {
            node.name = "Viewer1".into();
            if let Some(param) = node.param_mut("slot") {
                param.value = Value::Int(1);
            }
        }
        if let Some(source) = previous.filter(|s| *s != id && self.graph.node(*s).is_some()) {
            let _ = self.graph.connect(source, id, 0);
        }
        self.viewer = Some(id);
        id
    }

    /// Save through a sibling temporary file and rename it into place.
    ///
    /// A direct `fs::write` can leave a truncated project when the process is
    /// interrupted or the disk fills up. The previous good file is copied to
    /// `<name>.bak` before the rename so a failed save never destroys the last
    /// saved version. The backup is kept on success as a recovery point.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize project: {}", e))?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("{}: invalid project file name", path.display()))?;
        fs::create_dir_all(parent)
            .map_err(|e| format!("create {}: {}", parent.display(), e))?;

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp: PathBuf = parent.join(format!(
            ".{}.{}.{}.tmp",
            file_name,
            std::process::id(),
            stamp
        ));
        let backup = parent.join(format!("{}.bak", file_name));

        let write = (|| -> Result<(), String> {
            let mut file = fs::File::create(&temp)
                .map_err(|e| format!("create {}: {}", temp.display(), e))?;
            file.write_all(json.as_bytes())
                .map_err(|e| format!("write {}: {}", temp.display(), e))?;
            file.sync_all()
                .map_err(|e| format!("sync {}: {}", temp.display(), e))?;
            drop(file);

            if path.exists() {
                fs::copy(path, &backup)
                    .map_err(|e| format!("back up {}: {}", path.display(), e))?;
            }
            fs::rename(&temp, path)
                .map_err(|e| format!("replace {}: {}", path.display(), e))?;
            Ok(())
        })();

        if write.is_err() {
            let _ = fs::remove_file(&temp);
        }
        write
    }

    /// Strict load. A file with a newer schema version or malformed JSON is
    /// rejected without any write to the source file.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("read {}: {}", path.display(), e))?;
        Self::from_text(&text, path)
    }

    fn from_text(text: &str, path: &Path) -> Result<Self, String> {
        let mut project: Project = serde_json::from_str(text).map_err(|e| {
            format!(
                "{}: invalid project JSON (line {}, column {}): {}",
                path.display(),
                e.line(),
                e.column(),
                e
            )
        })?;
        if project.version > PROJECT_VERSION {
            return Err(format!(
                "{}: project version {} is newer than this build supports ({}); source left untouched",
                path.display(),
                project.version,
                PROJECT_VERSION
            ));
        }
        project.loaded_version = project.version;
        // Migrations below only apply to projects written by an older build.
        // Without this gate a value-based migration would undo a deliberate
        // choice every time the project was reopened.
        let legacy_project = project.version < PROJECT_VERSION;
        // A Scanline Render used to carry [Scene, Camera, Mask]. Capture those
        // links before the generic pass truncates the socket list to one.
        let legacy_scanline: Vec<(NodeId, Option<NodeId>, Option<NodeId>)> = if legacy_project {
            project
                .graph
                .nodes
                .iter()
                .filter(|n| n.kind == NodeKind::ScanlineRender && n.inputs.len() >= 2)
                .map(|n| {
                    (
                        n.id,
                        n.inputs.first().copied().flatten(),
                        n.inputs.get(1).copied().flatten(),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        // Older projects predate Mask inputs and the EXR channel parameter.
        // Bring them up to the current node definition instead of failing.
        for node in &mut project.graph.nodes {
            // Move2D, Rotate and Scale became one Transform operator. Do this
            // before the generic schema pass so Scale's X/Y are read as
            // scale factors rather than translation.
            if legacy_project {
                migrate_transform_node(node);
                migrate_hue_curves_node(node);
                migrate_grid_warp_wiggle_v18(node);
                migrate_grid_warp_wiggle_to_pixels(node, &project.format, project.loaded_version);
                migrate_three_d_display_name(node);
                migrate_text3d_geometry(node);
            }
            // A collapsed or over-displaced GridWarp lattice can be written by
            // an older build, a bad resize or a baked wiggle. Repair it after
            // legacy migrations so the v18 repair can still see the original
            // runaway mesh instead of a pre-clamped one.
            repair_grid_warp_mesh(node);
            // Text used to store its font as an index into a hard-coded list.
            // Convert that index to the closest installed face before the
            // generic schema pass sees the new text parameter.
            if node.kind == NodeKind::Text {
                if let Some(param) = node.param_mut("font") {
                    let legacy = match &param.value {
                        Value::Enum(i) => {
                            Some(crate::engine::fonts::legacy_selector(*i))
                        }
                        Value::Int(i) => {
                            Some(crate::engine::fonts::legacy_selector(*i as usize))
                        }
                        Value::Text(t) if t.is_empty() => {
                            Some(crate::engine::fonts::BUNDLED_SELECTOR.to_string())
                        }
                        _ => None,
                    };
                    if let Some(selector) = legacy {
                        param.value = Value::Text(selector);
                    }
                }
            }
            // Pattern and search used to be one integer for a square. They now
            // carry independent width and height, so widen the old scalar in
            // place. This is a type migration and can safely run on any file;
            // a deliberately rectangular size is already a Vec2 and is kept.
            if matches!(node.kind, NodeKind::Tracking2D | NodeKind::PlanarTracker) {
                for param_key in ["pattern", "search"] {
                    if let Some(param) = node.param_mut(param_key) {
                        if let Value::Int(size) = param.value {
                            param.value = Value::Vec2([size as f32, size as f32]);
                        }
                        for key in &mut param.keys {
                            if let Value::Int(size) = key.value {
                                key.value = Value::Vec2([size as f32, size as f32]);
                            }
                        }
                    }
                }
            }
            // Defocus used to be [Input, Mask]. Insert the new Z slot before
            // the generic schema pass so an existing mask link is not lost.
            if legacy_project && node.kind == NodeKind::Defocus && node.inputs.len() == 2 {
                node.inputs.insert(1, None);
            }
            // DrawMask is now Roto: one layered shape node covers every mask
            // job. Keep the old spline/feather/points and its Mask link.
            if legacy_project && node.kind == NodeKind::DrawMask {
                crate::engine::roto::migrate_draw_mask(node);
            }
            // Roto used to be a matte-only node with just a Mask slot. Insert
            // the new Source socket ahead of it so existing masks survive.
            if legacy_project && node.kind == NodeKind::Roto && node.inputs.len() == 1 {
                node.inputs.insert(0, None);
            }
            // Noise used to carry an Animate toggle and Evolution Speed. The
            // generator is now always static; drop those obsolete controls so
            // old files open with only the keyable parameters.
            if node.kind == NodeKind::Noise {
                node.params
                    .retain(|p| !matches!(p.key.as_str(), "animate" | "speed"));
            }
            // 3D Scene's slot 0 became CAM. Shift the old object slots right
            // so their connections survive; the second migration pass fills
            // the CAM socket from the renderer's old Camera link.
            if legacy_project && node.kind == NodeKind::Scene3D {
                node.inputs.insert(0, None);
            }
            // The fourth 3D Light type was renamed from Planar to Area when it
            // became a real rectangular emitter. Index 3 keeps its meaning, so
            // update the saved option list in place and let the generic schema
            // pass preserve the value instead of resetting it to Point.
            if node.kind == NodeKind::Light3D {
                if let Some(param) = node.param_mut("light_type") {
                    let saved: Vec<&str> = param.options.iter().map(String::as_str).collect();
                    if saved != crate::engine::scene::LIGHT_TYPE_OPTIONS {
                        // This covers the old Planar → Area rename and the new
                        // Spot option. Index 0-3 keep their meaning, so the
                        // saved enum value survives intact.
                        param.options = crate::engine::scene::LIGHT_TYPE_OPTIONS
                            .iter()
                            .map(|name| name.to_string())
                            .collect();
                    }
                }
            }
            // Variadic kinds keep their per-node input count; other kinds have
            // a fixed slot layout defined by NodeKind.
            let slots = match node.kind {
                NodeKind::Switch => node.inputs.len().max(super::graph::SWITCH_MIN_INPUTS),
                NodeKind::Scene3D => node.inputs.len().clamp(
                    super::graph::SCENE_MIN_INPUTS,
                    super::graph::SCENE_MAX_INPUTS,
                ),
                // ContactSheet's clip count is saved with the node. Never
                // truncate existing AOV links down to the one-slot default.
                NodeKind::ContactSheet => node.inputs.len().clamp(
                    super::graph::CONTACT_MIN_INPUTS,
                    super::graph::CONTACT_MAX_INPUTS,
                ),
                _ => node.kind.inputs().len(),
            };
            if node.inputs.len() < slots {
                node.inputs.resize(slots, None);
            } else if node.inputs.len() > slots {
                node.inputs.truncate(slots);
            }
            // Ramp used to store a single angle. Convert it to the editable
            // start/end handles now used by the renderer and viewer.
            if node.kind == NodeKind::Ramp && node.param("start").is_none() {
                let angle = node
                    .param("angle")
                    .map(|p| p.value.as_f32())
                    .unwrap_or(90.0);
                let rad = angle.to_radians();
                let dx = rad.cos() * 0.5;
                let dy = rad.sin() * 0.5;
                node.params.retain(|p| p.key != "angle");
                node.params.push(Param {
                    value: Value::Vec2([0.5 - dx, 0.5 - dy]),
                    ..Param::vec2("start", "Start", [0.0, 0.5])
                });
                node.params.push(Param {
                    value: Value::Vec2([0.5 + dx, 0.5 + dy]),
                    ..Param::vec2("end", "End", [1.0, 0.5])
                });
            }
            // Channels Manager used fixed enum indices and a separate grouped EXR Layer
            // picker. Both become named channel selectors so any layer from
            // either input can be shuffled exactly as in Natron.
            if node.kind == NodeKind::ChannelsManager {
                let legacy_input = node.e("exr_input");
                let legacy_layer = node.t("exr_layer");
                let layer_selectors = if legacy_layer.trim().is_empty() {
                    None
                } else {
                    let clip = if legacy_input == 1 { "B" } else { "A" };
                    let layer = legacy_layer.trim();
                    Some([
                        format!("{}.{}.R", clip, layer),
                        format!("{}.{}.G", clip, layer),
                        format!("{}.{}.B", clip, layer),
                        format!("{}.{}.A", clip, layer),
                    ])
                };
                let legacy_selector = |value: &Value| -> Option<String> {
                    match value {
                        Value::Enum(i) => crate::engine::channels_manager::LEGACY_SELECTORS
                            .get(*i)
                            .map(|s| (*s).to_string()),
                        Value::Int(i) if *i >= 0 => crate::engine::channels_manager::LEGACY_SELECTORS
                            .get(*i as usize)
                            .map(|s| (*s).to_string()),
                        _ => None,
                    }
                };
                for (index, key) in ["channel_r", "channel_g", "channel_b", "channel_a"]
                    .iter()
                    .enumerate()
                {
                    if let Some(param) = node.param_mut(key) {
                        let replacement = layer_selectors
                            .as_ref()
                            .map(|selectors| selectors[index].clone())
                            .or_else(|| legacy_selector(&param.value));
                        if let Some(selector) = replacement {
                            param.value = Value::Text(selector);
                        }
                        for animated in &mut param.keys {
                            if let Some(selector) = legacy_selector(&animated.value) {
                                animated.value = Value::Text(selector);
                            }
                        }
                    }
                }
                node.params.retain(|p| {
                    !matches!(p.key.as_str(), "exr_layer" | "exr_input" | "layer_input")
                });
            }
            // ColorLookup used three-point black/mid/white knobs. Convert them
            // to editable channel curves so the migrated node looks the same.
            if node.kind == NodeKind::ColorLookup && node.param("curve_master").is_none() {
                let black = node
                    .param("black")
                    .map(|p| p.value.as_color())
                    .unwrap_or([0.0; 4]);
                let mid = node
                    .param("mid")
                    .map(|p| p.value.as_vec2())
                    .unwrap_or([0.5, 0.5]);
                let white = node
                    .param("white")
                    .map(|p| p.value.as_color())
                    .unwrap_or([1.0; 4]);
                let tint = node
                    .param("tint")
                    .map(|p| p.value.as_color())
                    .unwrap_or([0.0; 4]);
                let legacy_mode = node
                    .param("mode")
                    .map(|p| p.value.as_i32())
                    .unwrap_or(0);
                let curves = crate::engine::color_lookup::legacy_curves(black, mid, white, tint);
                node.params.retain(|p| {
                    !matches!(p.key.as_str(), "black" | "mid" | "white" | "tint" | "mode")
                });
                for ((key, label), json) in crate::engine::color_lookup::CURVE_KEYS
                    .iter()
                    .zip(crate::engine::color_lookup::CURVE_LABELS.iter())
                    .zip(curves.iter())
                {
                    node.params.push(Param {
                        value: Value::Text(json.clone()),
                        ..Param::text(*key, *label, crate::engine::color_lookup::IDENTITY_JSON)
                    });
                }
                if legacy_mode == 1 {
                    if let Some(p) = node.param_mut("master_mode") {
                        p.value = Value::Enum(1);
                    }
                }
            }
            let depth_had_method =
                node.kind == NodeKind::DepthMap && node.param("method").is_some();
            // Channels Manager's UV mapping enumeration was renamed from
            // descriptive labels to the pass names (`UVWA` / `UVA`). The saved
            // index still means the same convention, so carry it over instead
            // of letting the generic option-list check below reset it to the
            // default. The condition looks at the saved labels, so it stops
            // firing as soon as the project is written once with the new ones.
            if node.kind == NodeKind::ChannelsManager {
                if let Some(param) = node.param_mut("uv_mapping") {
                    let legacy_labels = [
                        String::from("Standard UVW"),
                        String::from("Natron UVA"),
                    ];
                    if param.options == legacy_labels {
                        param.options = crate::engine::channels_manager::UV_MAPPING_OPTIONS
                            .iter()
                            .map(|name| name.to_string())
                            .collect();
                    }
                }
            }
            for param in node.kind.default_params() {
                match node.params.iter_mut().find(|p| p.key == param.key) {
                    None => node.params.push(param),
                    Some(existing) => {
                        // Enum option lists can change meaning between versions
                        // (FileOut.format used to mean PNG/TIFF/EXR). Reset
                        // rather than silently reinterpreting a stale index.
                        if !param.options.is_empty() && existing.options != param.options {
                            *existing = param;
                        } else {
                            // Numeric bounds are schema, not user values, so
                            // adopt the current defaults while keeping the saved
                            // value.
                            if param.options.is_empty() {
                                existing.min = param.min;
                                existing.max = param.max;
                                existing.step = param.step;
                            }
                        }
                    }
                }
            }
            // DepthMap used to be model-only. Keep old projects on the ONNX
            // provider when they already carry a model or runtime path.
            if legacy_project && node.kind == NodeKind::DepthMap {
                let had_model = !node.t("model").trim().is_empty()
                    || !node.t("runtime").trim().is_empty();
                if had_model {
                    if let Some(p) = node.param_mut("provider") {
                        p.value = Value::Enum(crate::engine::depth_map::DEPTH_PROVIDER_ONNX);
                    }
                }
                // `Landscape` is a newer index 3 default. Projects without a
                // saved method keep the historical Shading cue.
                if !depth_had_method {
                    if let Some(p) = node.param_mut("method") {
                        p.value = Value::Enum(crate::engine::procedural_depth::METHOD_SHADING);
                    }
                }
            }
            // Roto feathering used to be always on. Preserve the look of old
            // files by enabling the new knob whenever any feather was saved.
            if legacy_project && node.kind == NodeKind::Roto {
                let had_feather = node.f("softness") > 0.0
                    || crate::engine::roto::decode(node).iter().any(|item| {
                        item.feather > 0.0 || item.points.iter().any(|p| p.falloff > 0.0)
                    });
                if had_feather {
                    crate::engine::roto::set_feather_enabled(node, true);
                }
            }
            // The old 0.35 tracker threshold accepted near-duplicate patches
            // too readily, then Adapt could replace the reference with them.
            // Raise only that exact legacy default; explicit user values stay.
            if node.kind == NodeKind::Tracking2D && legacy_project {
                if let Some(p) = node.param_mut("min_score") {
                    if (p.value.as_f32() - 0.35).abs() < 1e-6 {
                        p.value = Value::Float(0.75);
                    }
                    for key in &mut p.keys {
                        if (key.value.as_f32() - 0.35).abs() < 1e-6 {
                            key.value = Value::Float(0.75);
                        }
                    }
                }
                // Prediction used to default to 0, which meant the search was
                // always centred on the last position: any pan faster than the
                // search window lost the feature on its second frame. Prediction
                // is now the default, so raise only the exact legacy value.
                if let Some(p) = node.param_mut("predict") {
                    if (p.value.as_f32() - 0.0).abs() < 1e-6 {
                        p.value = Value::Float(1.0);
                    }
                    for key in &mut p.keys {
                        if (key.value.as_f32() - 0.0).abs() < 1e-6 {
                            key.value = Value::Float(1.0);
                        }
                    }
                }
                // Adapt was the old default for a low match, and it replaced the
                // reference with whatever it found, including a decoy. Hold is
                // the safe default now, so migrate the old default value only.
                if let Some(p) = node.param_mut("action") {
                    if p.value.as_i32() == 2 {
                        p.value = Value::Enum(0);
                    }
                    for key in &mut p.keys {
                        if key.value.as_i32() == 2 {
                            key.value = Value::Enum(0);
                        }
                    }
                }
                // Path used to be the default output, so merely adding a
                // tracker warped the whole frame by the track and the plate
                // appeared to move on its own. "None" is the default now and
                // the old default value is migrated; a deliberate Path chosen
                // after this version is left alone.
                if let Some(p) = node.param_mut("mode") {
                    if p.value.as_i32() == 0 {
                        p.value = Value::Enum(crate::engine::tracking::motion::NONE);
                    }
                    for key in &mut p.keys {
                        if key.value.as_i32() == 0 {
                            key.value = Value::Enum(crate::engine::tracking::motion::NONE);
                        }
                    }
                }
                // The metric list used to be ["SAD", "ZNCC"] with SAD as the
                // default and is now the four-entry TrackerPM set. SAD also
                // saturates near a perfect match, so its scores differ by
                // hundredths where a correlation score differs by tenths and
                // the Match Margin test rejected good matches frame after
                // frame — the track then sat still while the plate moved.
                // Every pre-version-3 tracker moves to ZNCC, which is the
                // default now; the metric can be changed back in the panel.
                if let Some(p) = node.param_mut("score") {
                    p.value = Value::Enum(crate::engine::tracking::metric::ZNCC);
                    for key in &mut p.keys {
                        key.value = Value::Enum(crate::engine::tracking::metric::ZNCC);
                    }
                }
            }
            // FileOut used to inherit the universal Strength control even
            // though a sink has nothing to blend against; Viewer likewise has
            // no image to blend against, only A/B buffers to display.
            if node.kind.is_output() || node.kind == NodeKind::Viewer {
                node.params.retain(|p| p.key != "strength");
            }
            if node.kind == NodeKind::Switch {
                let last = node.inputs.len().saturating_sub(1) as i32;
                if let Some(p) = node.param_mut("which") {
                    p.value = Value::Int(p.value.as_i32().clamp(0, last));
                    for key in &mut p.keys {
                        key.value = Value::Int(key.value.as_i32().clamp(0, last));
                    }
                }
            }
            // OFX controls are plugin-specific, so they are not part of the
            // static NodeKind defaults. Restore any newly exposed ones.
            if node.kind == NodeKind::Ofx {
                let identifier = node.t("plugin");
                if !identifier.is_empty() {
                    for param in crate::ofx::default_params_for(&identifier) {
                        if node.param(&param.key).is_none() {
                            node.params.push(param);
                        }
                    }
                }
            }
        }
        // 3D Scene now owns the camera and Scanline Render owns exactly one
        // Scene socket. Move the old Camera link onto the upstream hub's CAM
        // socket; a render that had no hub gets one so the camera is not lost.
        for (render, scene_src, camera) in legacy_scanline {
            let mut final_scene = scene_src;
            let hub = match upstream_scene_hub(&project.graph, scene_src) {
                Some(id) => id,
                None => {
                    let pos = project
                        .graph
                        .node(render)
                        .map(|n| [n.pos[0] - 180.0, n.pos[1]])
                        .unwrap_or([0.0, 0.0]);
                    let id = project.graph.add_node(NodeKind::Scene3D, pos);
                    let hub_name = project.graph.unique_name("Scene");
                    if let Some(hub) = project.graph.node_mut(id) {
                        hub.name = hub_name;
                        if let Some(cam) = camera {
                            hub.inputs[0] = Some(cam);
                        }
                        if let Some(src) = scene_src {
                            hub.inputs[1] = Some(src);
                        }
                    }
                    final_scene = Some(id);
                    project
                        .load_notes
                        .push("Scanline Render gained a 3D Scene hub for its camera".into());
                    id
                }
            };
            if let Some(cam) = camera {
                if project
                    .graph
                    .node(cam)
                    .map(|n| n.kind == NodeKind::Camera3D)
                    .unwrap_or(false)
                {
                    if let Some(hub) = project.graph.node_mut(hub) {
                        // Older hubs often had the camera as one of their
                        // Object sockets as well; remove that duplicate so it
                        // is not compiled twice.
                        for slot in 1..hub.inputs.len() {
                            if hub.inputs[slot] == Some(cam) {
                                hub.inputs[slot] = None;
                            }
                        }
                        if hub.inputs[0].is_none() || hub.inputs[0] != Some(cam) {
                            hub.inputs[0] = Some(cam);
                        }
                    }
                }
            }
            if let Some(n) = project.graph.node_mut(render) {
                n.inputs = vec![final_scene];
                n.params.retain(|p| {
                    !matches!(
                        p.key.as_str(),
                        "mask_channel" | "mask_invert" | "mask_combine"
                    )
                });
            }
        }
        // Migrated masks keep a recognisable Roto name without colliding with
        // a Roto node that already existed in the same project.
        let renamed: Vec<_> = project
            .graph
            .nodes
            .iter()
            .filter(|n| legacy_project && n.name.starts_with("DrawMask"))
            .map(|n| n.id)
            .collect();
        for id in renamed {
            let name = project.graph.unique_name("Roto");
            if let Some(node) = project.graph.node_mut(id) {
                node.name = name;
            }
        }
        // Migrated transform nodes keep a recognisable name without colliding
        // with a Transform that already existed in the same project.
        let transform_names: Vec<_> = project
            .graph
            .nodes
            .iter()
            .filter(|n| {
                legacy_project
                    && ["Move2D", "Rotate", "Scale"]
                        .iter()
                        .any(|prefix| n.name.starts_with(prefix))
            })
            .map(|n| n.id)
            .collect();
        for id in transform_names {
            let name = project.graph.unique_name("Transform");
            if let Some(node) = project.graph.node_mut(id) {
                node.name = name;
            }
        }
        // Retired HueCurves nodes were converted to AdjustHSV above; give them
        // a matching name while keeping their numeric suffix where possible.
        let hue_names: Vec<(NodeId, String)> = project
            .graph
            .nodes
            .iter()
            .filter(|n| legacy_project && n.name.starts_with("HueCurves"))
            .map(|n| (n.id, n.name.clone()))
            .collect();
        for (id, old) in hue_names {
            let suffix = old.strip_prefix("HueCurves").unwrap_or("");
            let candidate = if suffix.is_empty() {
                "AdjustHSV".to_string()
            } else {
                format!("AdjustHSV{}", suffix)
            };
            let name = if project.graph.nodes.iter().any(|n| n.name == candidate) {
                project.graph.unique_name("AdjustHSV")
            } else {
                candidate
            };
            if let Some(node) = project.graph.node_mut(id) {
                node.name = name;
            }
        }
        project.version = PROJECT_VERSION;
        project.clamp_render_range();
        // Colour management is an optional, behaviour-preserving field: a comp
        // written before it existed loads with the defaults, which reproduce the
        // legacy gamma display exactly. No schema migration is needed, but the
        // names still have to be checked against whatever config this machine
        // can actually load.
        project.colour.normalise();
        project.ensure_viewer();
        repair_legacy_sequence_paths(&mut project, path);
        Ok(project)
    }

    /// Load a project, salvaging whatever is readable when the strict path
    /// fails. The source file is never modified by this call; callers that
    /// accept a recovered project must save it somewhere else (Save As).
    pub fn load_recovered(path: &Path) -> Result<LoadReport, String> {
        match Self::load(path) {
            Ok(project) => Ok(LoadReport {
                project,
                warnings: Vec::new(),
                recovered: false,
            }),
            Err(strict_error) => {
                let text = fs::read_to_string(path)
                    .map_err(|e| format!("read {}: {}", path.display(), e))?;
                let (project, mut warnings) = Self::salvage(&text, path)?;
                if project.graph.nodes.is_empty() {
                    return Err(format!(
                        "{}: no recoverable content; {}",
                        path.display(),
                        strict_error
                    ));
                }
                warnings.insert(
                    0,
                    format!(
                        "{} could not be opened normally: {}",
                        path.display(),
                        strict_error
                    ),
                );
                Ok(LoadReport {
                    project,
                    warnings,
                    recovered: true,
                })
            }
        }
    }

    /// Rebuild a best-effort project from a damaged file. Unknown or broken
    /// nodes are skipped; valid nodes and top-level fields are kept.
    fn salvage(text: &str, path: &Path) -> Result<(Self, Vec<String>), String> {
        let mut object = serde_json::Map::new();
        let mut warnings = Vec::new();

        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
            for key in [
                "name",
                "format",
                "current_frame",
                "render_range",
                "viewer",
                "selected",
                "version",
            ] {
                if let Some(field) = value.get(key) {
                    object.insert(key.to_string(), field.clone());
                }
            }
            let values = value
                .get("graph")
                .and_then(|g| g.get("nodes"))
                .and_then(|n| n.as_array())
                .map(|nodes| nodes.iter().cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            warnings.extend(Self::salvage_nodes(values, &mut object));
        } else {
            warnings.push(
                "file is not valid JSON end to end; recovering complete node objects".into(),
            );
            let values = stream_node_objects(text);
            warnings.extend(Self::salvage_nodes(values, &mut object));
            if let Some(version) = extract_number::<u32>(text, "version") {
                object.insert("version".into(), serde_json::json!(version));
            }
            if let Some(name) = extract_string(text, "name") {
                object.insert("name".into(), serde_json::json!(name));
            }
            if let Some(frame) = extract_number::<i32>(text, "current_frame") {
                object.insert("current_frame".into(), serde_json::json!(frame));
            }
        }

        // Required top-level fields can be lost with the damaged bytes. Fill
        // only the missing or unreadable ones so a recoverable node list is
        // still enough to open the project.
        let defaults = Project::default();
        object
            .entry("name".to_string())
            .or_insert_with(|| serde_json::json!(defaults.name));
        object
            .entry("current_frame".to_string())
            .or_insert_with(|| serde_json::json!(defaults.current_frame));
        object
            .entry("viewer".to_string())
            .or_insert_with(|| serde_json::json!(defaults.viewer));
        object
            .entry("selected".to_string())
            .or_insert_with(|| serde_json::json!(defaults.selected));
        match object.get("format") {
            Some(value) if serde_json::from_value::<Format>(value.clone()).is_ok() => {}
            other => {
                if other.is_some() {
                    warnings.push("format block was incomplete; using defaults".into());
                } else {
                    warnings.push("format block was missing; using defaults".into());
                }
                object.insert(
                    "format".to_string(),
                    serde_json::to_value(&defaults.format).unwrap_or(serde_json::Value::Null),
                );
            }
        }
        // An unknown version must not trigger value-based migrations that
        // would reinterpret data we could not verify.
        object
            .entry("version".to_string())
            .or_insert_with(|| serde_json::json!(PROJECT_VERSION));
        let rebuilt = serde_json::to_string(&object)
            .map_err(|e| format!("{}: rebuild recovered project: {}", path.display(), e))?;
        let project = Self::from_text(&rebuilt, path)?;
        Ok((project, warnings))
    }

    fn salvage_nodes(
        values: Vec<serde_json::Value>,
        object: &mut serde_json::Map<String, serde_json::Value>,
    ) -> Vec<String> {
        let mut warnings = Vec::new();
        if values.is_empty() {
            warnings.push("no node objects could be recovered".into());
        }
        let mut nodes = Vec::new();
        let mut seen = HashSet::new();
        let mut next_id = 1u64;
        for (index, value) in values.into_iter().enumerate() {
            match serde_json::from_value::<Node>(value) {
                Ok(node) => {
                    if !seen.insert(node.id) {
                        warnings.push(format!("duplicate node id {} skipped", node.id));
                        continue;
                    }
                    next_id = next_id.max(node.id.saturating_add(1));
                    nodes.push(serde_json::to_value(node).unwrap_or(serde_json::Value::Null));
                }
                Err(e) => warnings.push(format!("node {} skipped: {}", index, e)),
            }
        }
        object.insert(
            "graph".into(),
            serde_json::json!({ "nodes": nodes, "next_id": next_id }),
        );
        warnings
    }

    pub fn node_name(&self, id: Option<NodeId>) -> String {
        id.and_then(|i| self.graph.node(i))
            .map(|n| n.name.clone())
            .unwrap_or_else(|| "-".into())
    }

    /// A small scene that exercises most of the pipeline on launch.
    pub fn demo() -> Self {
        let mut p = Project::default();
        p.name = "welcome.noda".into();

        // Vertical flow: sources feed Merge from above/left, then the chain
        // continues downward through ColorCorrect to the output.
        let ramp = p.graph.add_node(NodeKind::Ramp, [260.0, 40.0]);
        let wheel = p.graph.add_node(NodeKind::ColorWheel, [40.0, 240.0]);
        let blur = p.graph.add_node(NodeKind::Blur, [40.0, 430.0]);
        let merge = p.graph.add_node(NodeKind::Merge, [260.0, 240.0]);
        let cc = p.graph.add_node(NodeKind::ColorCorrect, [260.0, 440.0]);
        let out = p.graph.add_node(NodeKind::FileOut, [260.0, 640.0]);

        let _ = p.graph.connect(blur, merge, 0);
        let _ = p.graph.connect(ramp, merge, 1);
        let _ = p.graph.connect(wheel, blur, 0);
        let _ = p.graph.connect(merge, cc, 0);
        let _ = p.graph.connect(cc, out, 0);

        if let Some(n) = p.graph.node_mut(blur) {
            n.set_f("radius", 18.0);
        }
        if let Some(n) = p.graph.node_mut(merge) {
            n.set_f("opacity", 0.85);
        }
        if let Some(n) = p.graph.node_mut(cc) {
            n.set_f("gain", 1.08);
            n.set_f("saturation", 1.15);
        }
        if let Some(n) = p.graph.node_mut(out) {
            n.set_text("path", "render/out.png");
        }

        p.selected = Some(merge);
        p.viewer = Some(cc);
        p.ensure_viewer();
        p.current_frame = 0;
        p
    }
}

/// Result of opening a damaged project. `recovered` is true only when the
/// strict loader failed and readable nodes were salvaged.
#[derive(Debug, Clone)]
pub struct LoadReport {
    pub project: Project,
    pub warnings: Vec<String>,
    pub recovered: bool,
}

/// Pull complete node objects out of a truncated JSON array. Braces inside
/// strings are ignored, and a missing closing bracket is tolerated.
fn stream_node_objects(text: &str) -> Vec<serde_json::Value> {
    let Some(key) = text.find("\"nodes\"") else {
        return Vec::new();
    };
    let Some(open) = text[key..].find('[') else {
        return Vec::new();
    };
    let slice = &text[key + open + 1..];
    let mut parts = Vec::new();
    let mut start = None;
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for (index, ch) in slice.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => {
                if depth == 0 {
                    start = Some(index);
                }
                depth += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    if let Some(begin) = start.take() {
                        parts.push(&slice[begin..=index]);
                    }
                }
            }
            ']' if depth == 0 => break,
            _ => {}
        }
    }
    parts
        .into_iter()
        .filter_map(|part| serde_json::from_str(part).ok())
        .collect()
}

fn field_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{}\"", key);
    let after = text.find(&needle)? + needle.len();
    let rest = &text[after..];
    let colon = rest.find(':')?;
    Some(rest[colon + 1..].trim_start())
}

fn extract_number<T: std::str::FromStr>(text: &str, key: &str) -> Option<T> {
    let raw = field_value(text, key)?;
    let end = raw
        .find(|ch: char| {
            !(ch.is_ascii_digit() || ch == '-' || ch == '+' || ch == '.' || ch == 'e' || ch == 'E')
        })
        .unwrap_or(raw.len());
    raw[..end].parse().ok()
}

fn extract_string(text: &str, key: &str) -> Option<String> {
    let raw = field_value(text, key)?;
    if !raw.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for ch in raw[1..].chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            break;
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::node::{
        TEXT_GEOMETRY_KEY, TEXT_GEOMETRY_LEGACY, TEXT_GEOMETRY_MESH,
    };
    use std::path::PathBuf;

    #[test]
    fn new_projects_start_at_frame_zero() {
        let project = Project::default();
        assert_eq!(project.format.start, 0);
        assert_eq!(project.current_frame, 0);
        assert_eq!(Project::demo().current_frame, 0);
        let mut with_file_in = Project::default();
        let id = with_file_in
            .graph
            .add_node(NodeKind::FileIn, [0.0, 0.0]);
        assert_eq!(with_file_in.graph.node(id).unwrap().i("seq_start"), 0);
    }

    #[test]
    fn legacy_three_d_default_names_are_migrated_once() {
        let mut node = Node::new(
            1,
            NodeKind::Camera3D,
            "Camera 3D12".into(),
            [0.0, 0.0],
        );
        migrate_three_d_display_name(&mut node);
        assert_eq!(node.name, "3D Camera12");
        migrate_three_d_display_name(&mut node);
        assert_eq!(node.name, "3D Camera12");

        for (kind, old, expected) in [
            (NodeKind::CameraTracker3D, "Camera Tracker 3D", "3D Camera Tracker"),
            (NodeKind::Card3D, "Card 3D2", "3D Card2"),
            (NodeKind::Projector3D, "Projector 3D", "3D Projector"),
            (NodeKind::Material3D, "Material 3D7", "3D Material7"),
            (NodeKind::Scene3D, "Scene 3D", "3D Scene"),
            (NodeKind::Light3D, "Light 3D4", "3D Light4"),
            (NodeKind::Text3D, "Text 3D", "3D Text"),
            (NodeKind::Particle3D, "Particle 3D9", "3D Particles9"),
            (NodeKind::Model3D, "Model 3D", "3D Model"),
        ] {
            let mut node = Node::new(1, kind, old.into(), [0.0, 0.0]);
            migrate_three_d_display_name(&mut node);
            assert_eq!(node.name, expected, "{old}");
        }

        let mut custom = Node::new(
            1,
            NodeKind::Camera3D,
            "Camera 3D hero".into(),
            [0.0, 0.0],
        );
        migrate_three_d_display_name(&mut custom);
        assert_eq!(custom.name, "Camera 3D hero");
    }

    /// A project written by the build that saved detected sequences as bare
    /// filenames. The footage is deliberately not next to the project file.
    fn legacy_sequence_project(name: &str) -> (PathBuf, PathBuf) {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data")
            .join(format!("legacy_seq_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("comp.noda");
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let node = project.graph.node_mut(id).unwrap();
        for (key, value) in [
            ("path", Value::Text("legacyseq_####.exr".into())),
            ("sequence", Value::Bool(true)),
            ("seq_first", Value::Int(100)),
            ("seq_last", Value::Int(102)),
            ("seq_step", Value::Int(1)),
            ("seq_start", Value::Int(0)),
        ] {
            node.param_mut(key).unwrap().value = value;
        }
        fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        (dir, path)
    }

    #[test]
    fn loading_a_legacy_bare_sequence_pattern_relinks_the_footage_folder() {
        let (dir, path) = legacy_sequence_project("relink");
        let footage = dir.join("plates");
        fs::create_dir_all(&footage).unwrap();
        for n in 100..=102 {
            fs::write(footage.join(format!("legacyseq_{:04}.exr", n)), b"exr").unwrap();
        }
        let loaded = Project::load(&path).unwrap();
        let node = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::FileIn)
            .unwrap();
        assert_eq!(
            PathBuf::from(node.t("path")),
            footage.join("legacyseq_####.exr")
        );
        assert_eq!(
            PathBuf::from(crate::engine::file_in_path(node, 0)),
            footage.join("legacyseq_0100.exr")
        );
        assert!(loaded.load_notes.iter().any(|n| n.contains("relinked")));
        // Load notes are hints for the UI, never part of the saved document.
        assert!(!serde_json::to_string(&loaded).unwrap().contains("load_notes"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unresolved_legacy_sequence_paths_are_reported_instead_of_guessed() {
        let (dir, path) = legacy_sequence_project("unresolved");
        let loaded = Project::load(&path).unwrap();
        let node = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::FileIn)
            .unwrap();
        assert_eq!(node.t("path"), "legacyseq_####.exr");
        assert!(loaded.load_notes.iter().any(|n| n.contains("reselect")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn loading_old_projects_adds_mask_slots_and_new_params() {
        let mut project = Project::demo();
        project.graph.add_node(NodeKind::FileIn, [0.0, 300.0]);
        let mut value = serde_json::to_value(project).unwrap();
        let nodes = value["graph"]["nodes"].as_array_mut().unwrap();
        let blur = nodes
            .iter_mut()
            .find(|n| n["kind"] == "Blur")
            .unwrap();
        blur["inputs"] = serde_json::json!([null]);
        let file_in = nodes
            .iter_mut()
            .find(|n| n["kind"] == "FileIn")
            .unwrap();
        file_in["params"]
            .as_array_mut()
            .unwrap()
            .retain(|p| p["key"] != "channel");

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_project.noda");
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = Project::load(&path).unwrap();
        let node = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Blur)
            .unwrap();
        assert_eq!(node.inputs.len(), NodeKind::Blur.inputs().len());
        assert!(node.param("mask_channel").is_some());
        assert!(node.param("mask_invert").is_some());
        assert!(node.param("mask_combine").is_some());
        let file_in = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::FileIn)
            .unwrap();
        assert!(file_in.param("channel").is_none());
        assert!(file_in.param("sequence").is_some());
        assert!(file_in.param("seq_first").is_some());
        assert!(file_in.param("seq_start").is_some());
        assert!(file_in.param("mask_channel").is_some());
        let file_out = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::FileOut)
            .unwrap();
        assert!(file_out.param("mask_channel").is_none());
        let color_correct = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::ColorCorrect)
            .unwrap();
        assert_eq!(
            color_correct
                .param("gpu")
                .expect("GPU toggle migrated to old ColorCorrect node")
                .value
                .as_bool(),
            true
        );

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn fps_presets_are_recognised_and_applied() {
        let mut fmt = Format::default();
        assert_eq!(Format::fps_preset_name(fmt.fps), "24 fps");

        fmt.fps = Format::FPS_PRESETS[3].1;
        assert_eq!(Format::fps_preset_name(fmt.fps), "29.97 fps");

        fmt.fps = 42.5;
        assert_eq!(Format::fps_preset_name(fmt.fps), "Custom");
    }

    #[test]
    fn render_bounds_fall_back_to_the_timeline_and_clamp_overrides() {
        let mut project = Project::default();
        assert_eq!(project.render_bounds(), (project.format.start, project.format.end));

        project.render_range = Some((10, 20));
        assert_eq!(project.render_bounds(), (10, 20));

        project.render_range = Some((-5, 999));
        assert_eq!(
            project.render_bounds(),
            (project.format.start, project.format.end)
        );

        project.render_range = Some((50, 30));
        assert_eq!(project.render_bounds(), (50, 50));
    }

    #[test]
    fn stale_output_format_enum_is_reset_on_load() {
        let project = Project::demo();
        let mut value = serde_json::to_value(project).unwrap();
        let nodes = value["graph"]["nodes"].as_array_mut().unwrap();
        let out = nodes
            .iter_mut()
            .find(|n| n["kind"] == "FileOut")
            .unwrap();
        out["params"].as_array_mut().unwrap().retain(|p| p["key"] != "format");
        out["params"].as_array_mut().unwrap().push(serde_json::json!({
            "key": "format", "label": "Format",
            "value": { "t": "Enum", "v": 2 },
            "min": 0.0, "max": 2.0, "step": 1.0,
            "options": ["PNG 8 bit", "TIFF 16 bit", "EXR half"],
            "group": ""
        }));
        out["params"].as_array_mut().unwrap().push(serde_json::json!({
            "key": "strength", "label": "Strength",
            "value": { "t": "Float", "v": 0.5 },
            "min": 0.0, "max": 1.0, "step": 0.01,
            "options": [], "group": ""
        }));

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_format.noda");
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = Project::load(&path).unwrap();
        let node = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::FileOut)
            .unwrap();
        assert_eq!(node.e("format"), 0, "old TIFF/EXR index must not become DPX");
        assert!(node.param("fps").is_some());
        assert!(node.param("strength").is_none());

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn viewer_nodes_drop_the_inherited_strength_control() {
        let mut project = Project::demo();
        project.graph.add_node(NodeKind::Viewer, [0.0, 900.0]);
        let mut value = serde_json::to_value(project).unwrap();
        let nodes = value["graph"]["nodes"].as_array_mut().unwrap();
        let viewer = nodes
            .iter_mut()
            .find(|n| n["kind"] == "Viewer")
            .unwrap();
        viewer["params"].as_array_mut().unwrap().push(serde_json::json!({
            "key": "strength", "label": "Strength",
            "value": { "t": "Float", "v": 0.5 },
            "min": 0.0, "max": 1.0, "step": 0.01,
            "options": [], "group": ""
        }));

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_viewer_strength.noda");
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = Project::load(&path).unwrap();
        let node = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Viewer)
            .unwrap();
        assert!(node.param("strength").is_none());
        assert!(node.param("slot").is_some());
        assert!(node.param("compare").is_some());
        assert!(node.param("wipe").is_some());

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn old_ramp_angle_becomes_editable_endpoints() {
        let mut value = serde_json::to_value(Project::demo()).unwrap();
        let nodes = value["graph"]["nodes"].as_array_mut().unwrap();
        let ramp = nodes.iter_mut().find(|n| n["kind"] == "Ramp").unwrap();
        let params = ramp["params"].as_array_mut().unwrap();
        params.retain(|p| p["key"] != "start" && p["key"] != "end");
        params.push(serde_json::json!({
            "key": "angle", "label": "Angle",
            "value": { "t": "Float", "v": 90.0 },
            "min": -360.0, "max": 360.0, "step": 1.0,
            "options": [], "group": ""
        }));

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_ramp.noda");
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = Project::load(&path).unwrap();
        let node = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Ramp)
            .unwrap();
        let start = node.v2("start");
        let end = node.v2("end");
        assert!((start[0] - 0.5).abs() < 1e-6 && (start[1] - 0.0).abs() < 1e-6);
        assert!((end[0] - 0.5).abs() < 1e-6 && (end[1] - 1.0).abs() < 1e-6);
        assert!(node.param("angle").is_none());
        assert!(node.param("strength").is_some());

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn legacy_over_class_loads_as_merge() {
        let mut value = serde_json::to_value(Project::demo()).unwrap();
        let nodes = value["graph"]["nodes"].as_array_mut().unwrap();
        let merge = nodes
            .iter_mut()
            .find(|n| n["kind"] == "Merge")
            .unwrap();
        merge["kind"] = serde_json::json!("Over");

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_over.noda");
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = Project::load(&path).unwrap();
        assert!(loaded
            .graph
            .nodes
            .iter()
            .any(|n| n.kind == NodeKind::Merge));

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn demo_project_round_trips_through_json() {
        let project = Project::demo();
        let json = serde_json::to_string(&project).unwrap();
        let loaded: Project = serde_json::from_str(&json).unwrap();

        assert_eq!(loaded.graph.nodes.len(), project.graph.nodes.len());
        assert_eq!(loaded.graph.next_id, project.graph.next_id);
        assert_eq!(loaded.viewer, project.viewer);
        assert_eq!(loaded.selected, project.selected);
    }

    #[test]
    fn old_camera_projects_gain_the_img_socket_on_load() {
        let mut project = Project::default();
        let camera = project.graph.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        let mut value = serde_json::to_value(&project).unwrap();
        value["graph"]["nodes"][0]["inputs"] = serde_json::json!([]);
        let loaded = Project::from_text(&value.to_string(), Path::new("old-camera.noda")).unwrap();
        let node = loaded.graph.node(camera).unwrap();
        assert_eq!(node.inputs.len(), NodeKind::Camera3D.inputs().len());
        assert_eq!(node.inputs[0], None);
    }

    #[test]
    fn old_material_projects_gain_the_pbr_sockets_on_load() {
        let mut project = Project::default();
        let material = project.graph.add_node(NodeKind::Material3D, [0.0, 0.0]);
        let plate = project.graph.add_node(NodeKind::Background, [-200.0, 0.0]);
        let mut value = serde_json::to_value(&project).unwrap();
        // A comp saved before COLOR/METAL/ROUGH/CO existed has HEIGHT only.
        value["graph"]["nodes"][0]["inputs"] = serde_json::json!([plate]);
        let loaded =
            Project::from_text(&value.to_string(), Path::new("old-material.noda")).unwrap();
        let node = loaded.graph.node(material).unwrap();
        assert_eq!(node.inputs.len(), crate::model::MATERIAL_INPUT_COUNT);
        // The existing displacement plate keeps slot 0.
        assert_eq!(node.inputs[0], Some(plate));
        assert!(node.inputs[1..].iter().all(Option::is_none));
    }

    #[test]
    fn numeric_param_ranges_update_on_load() {
        let mut project = Project::demo();
        project.graph.add_node(NodeKind::Noise, [0.0, 300.0]);
        let mut value = serde_json::to_value(project).unwrap();
        let nodes = value["graph"]["nodes"].as_array_mut().unwrap();

        let blur = nodes.iter_mut().find(|n| n["kind"] == "Blur").unwrap();
        for param in blur["params"].as_array_mut().unwrap() {
            if param["key"] == "radius" {
                param["max"] = serde_json::json!(100.0);
                param["value"]["v"] = serde_json::json!(12.0);
            }
        }
        let noise = nodes.iter_mut().find(|n| n["kind"] == "Noise").unwrap();
        for param in noise["params"].as_array_mut().unwrap() {
            if param["key"] == "scale" {
                param["max"] = serde_json::json!(64.0);
            }
        }

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("numeric_schema.noda");
        std::fs::write(&path, value.to_string()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let blur = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Blur)
            .unwrap();
        let radius = blur.param("radius").unwrap();
        assert_eq!(radius.max, 200.0);
        assert_eq!(radius.value.as_f32(), 12.0, "saved value must be preserved");

        let noise = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Noise)
            .unwrap();
        assert_eq!(noise.param("scale").unwrap().max, 512.0);
    }

    #[test]
    fn legacy_adjust_hsv_value_range_becomes_unbounded_on_load() {
        let mut project = Project::demo();
        project
            .graph
            .add_node(NodeKind::AdjustHSV, [0.0, 300.0]);
        let mut value = serde_json::to_value(project).unwrap();
        let nodes = value["graph"]["nodes"].as_array_mut().unwrap();
        let node = nodes
            .iter_mut()
            .find(|n| n["kind"] == "AdjustHSV")
            .unwrap();
        for param in node["params"].as_array_mut().unwrap() {
            if param["key"] == "val" {
                param["max"] = serde_json::json!(1.0);
                param["value"]["v"] = serde_json::json!(0.75);
            }
        }

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("adjust_hsv_range.noda");
        std::fs::write(&path, value.to_string()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let value = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::AdjustHSV)
            .unwrap()
            .param("val")
            .unwrap();
        assert!(value.is_unbounded());
        assert_eq!(value.max, f32::MAX);
        assert_eq!(value.value.as_f32(), 0.75);
    }

    #[test]
    fn legacy_hue_curves_node_loads_as_an_equivalent_adjust_hsv() {
        let mut project = Project::default();
        project.version = PROJECT_VERSION - 1;
        let source = project.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let legacy = project.graph.add_node(NodeKind::HueCurves, [150.0, 0.0]);
        project.graph.connect(source, legacy, 0).unwrap();
        {
            let node = project.graph.node_mut(legacy).unwrap();
            node.name = "HueCurves1".into();
            node.set_f("hue", 30.0);
            node.set_f("sat", 0.5);
            node.set_f("gain", 2.0);
            node.set_f("mix", 0.4);
            let sat = node.param_mut("sat").unwrap();
            sat.keys.push(crate::model::anim::Keyframe::new(
                0.0,
                Value::Float(0.25),
            ));
            sat.keys.push(crate::model::anim::Keyframe::new(
                10.0,
                Value::Float(1.5),
            ));
        }
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_hue_curves.noda");
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(legacy).unwrap();
        assert_eq!(node.kind, NodeKind::AdjustHSV);
        assert_eq!(node.name, "AdjustHSV1");
        assert!(!node.params.iter().any(|p| p.key == "mix"));
        assert_eq!(node.f("hue"), 30.0);
        assert!((node.f("sat") - (-0.5)).abs() < 1e-6, "0.5x saturation -> -0.5 offset");
        assert!((node.f("val") - 1.0).abs() < 1e-6, "2x gain -> +1.0 value offset");
        assert!((node.f("strength") - 0.4).abs() < 1e-6, "Mix maps to Strength");
        let sat = node.param("sat").unwrap();
        assert_eq!(sat.keys.len(), 2);
        assert!((sat.keys[0].value.as_f32() - (-0.75)).abs() < 1e-6);
        assert!((sat.keys[1].value.as_f32() - 0.5).abs() < 1e-6);
        assert_eq!(loaded.version, PROJECT_VERSION);
    }

    #[test]
    fn noise_animation_controls_are_removed_on_load() {
        let mut project = Project::demo();
        let id = project.graph.add_node(NodeKind::Noise, [0.0, 300.0]);
        project.version = PROJECT_VERSION - 1;
        {
            let noise = project.graph.node_mut(id).unwrap();
            noise.params.push(Param::bool("animate", "Animate", true));
            noise.params.push(Param::float(
                "speed",
                "Evolution Speed",
                0.5,
                -2.0,
                2.0,
            ));
        }
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_noise_animation.noda");
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let noise = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Noise)
            .unwrap();
        assert!(noise.param("animate").is_none());
        assert!(noise.param("speed").is_none());
        assert_eq!(noise.param("scale").unwrap().max, 512.0);
    }

    #[test]
    fn legacy_text3d_keeps_the_plate_geometry() {
        // A project written before the mesh path has no `geometry` parameter.
        // It must come back as Legacy, otherwise reopening it would silently
        // replace its plate stack with an extruded mesh.
        let mut project = Project::default();
        project.version = PROJECT_VERSION - 1;
        let text = project.graph.add_node(NodeKind::Text3D, [0.0, 0.0]);
        project
            .graph
            .node_mut(text)
            .unwrap()
            .params
            .retain(|p| p.key != TEXT_GEOMETRY_KEY);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_text3d_geometry.noda");
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let geometry = loaded
            .graph
            .node(text)
            .unwrap()
            .param(TEXT_GEOMETRY_KEY)
            .expect("migration must write the geometry parameter");
        assert_eq!(geometry.value.as_i32(), TEXT_GEOMETRY_LEGACY as i32);
        assert_eq!(geometry.options, vec!["Mesh", "Legacy"]);
    }

    #[test]
    fn current_text3d_keeps_its_chosen_geometry() {
        // A project that already saved `geometry = Mesh` must not be forced
        // back to Legacy by the migration.
        let mut project = Project::default();
        let text = project.graph.add_node(NodeKind::Text3D, [0.0, 0.0]);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("current_text3d_geometry.noda");
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let geometry = loaded
            .graph
            .node(text)
            .unwrap()
            .param(TEXT_GEOMETRY_KEY)
            .unwrap();
        assert_eq!(geometry.value.as_i32(), TEXT_GEOMETRY_MESH as i32);
    }

    #[test]
    fn legacy_particle3d_loads_with_the_native_emitter_schema() {
        let mut project = Project::default();
        project.version = PROJECT_VERSION - 1;
        let emitter = project.graph.add_node(NodeKind::Particle3D, [0.0, 0.0]);
        project
            .graph
            .node_mut(emitter)
            .unwrap()
            .params
            .retain(|p| !p.key.starts_with("fx_") && p.key != "particle_model");
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_particle3d_native.noda");
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let node = loaded.graph.node(emitter).unwrap();
        assert!(node.param("life_min").is_some());
        assert!(node.param("turbulence").is_some());
        assert!(node.param("particle_model").is_none());
    }

    #[test]
    fn draw_mask_points_round_trip_through_json() {
        let mut project = Project::demo();
        let id = project
            .graph
            .add_node(NodeKind::DrawMask, [0.0, 0.0]);
        let json = serde_json::to_string(&project).unwrap();
        let loaded: Project = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.graph.node(id).unwrap().points("points").len(), 4);
    }

    #[test]
    fn legacy_draw_mask_loads_as_an_equivalent_roto_shape() {
        let mut project = Project::default();
        project.version = PROJECT_VERSION - 1;
        let source = project.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let mask = project.graph.add_node(NodeKind::DrawMask, [200.0, 0.0]);
        let merge = project.graph.add_node(NodeKind::Merge, [400.0, 0.0]);
        project.graph.connect(source, mask, 0).unwrap();
        project
            .graph
            .connect(mask, merge, NodeKind::Merge.mask_slot())
            .unwrap();
        if let Some(node) = project.graph.node_mut(mask) {
            node.name = "DrawMask1".into();
            node.param_mut("shape").unwrap().value = Value::Enum(1);
            node.param_mut("softness").unwrap().value = Value::Float(14.0);
            node.param_mut("invert").unwrap().value = Value::Bool(true);
            node.set_points(
                "points",
                vec![
                    crate::model::MaskPoint::new([0.1, 0.2], 0.0),
                    crate::model::MaskPoint::new([0.9, 0.8], 0.0),
                ],
            );
        }

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_draw_mask.noda");
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(mask).unwrap();
        assert_eq!(node.kind, NodeKind::Roto);
        assert!(node.name.starts_with("Roto"));
        assert_eq!(node.inputs, vec![None, Some(source)]);
        assert_eq!(loaded.graph.node(merge).unwrap().inputs[NodeKind::Merge.mask_slot()], Some(mask));
        assert_eq!(node.e("shape"), 1);
        assert_eq!(node.f("softness"), 14.0);
        assert!(node.b("feather_enabled"));
        assert!(node.b("invert"));
        assert_eq!(node.points("points").len(), 2);
        assert!(node.param("shapes").is_some());
        let shapes: Vec<crate::engine::RotoShapeData> =
            serde_json::from_str(&node.t("shapes")).unwrap();
        assert_eq!(shapes.len(), 1);
        assert_eq!(shapes[0].kind, 1);
        assert_eq!(shapes[0].feather, 14.0);
        assert!(shapes[0].invert);
        assert_eq!(shapes[0].points.len(), 2);
    }

    #[test]
    fn legacy_roto_keeps_existing_feather_enabled() {
        let mut project = Project::default();
        project.version = PROJECT_VERSION - 1;
        let id = project.graph.add_node(NodeKind::Roto, [0.0, 0.0]);
        project.graph.node_mut(id).unwrap().set_f("softness", 12.0);

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_roto_feather.noda");
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(id).unwrap();
        assert!(node.b("feather_enabled"));
        assert_eq!(node.f("softness"), 12.0);
    }

    #[test]
    fn contact_sheet_keeps_saved_aov_inputs() {
        let mut project = Project::default();
        let a = project.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let b = project.graph.add_node(NodeKind::Background, [200.0, 0.0]);
        let c = project.graph.add_node(NodeKind::Background, [400.0, 0.0]);
        let sheet = project.graph.add_node(NodeKind::ContactSheet, [600.0, 0.0]);
        project.graph.node_mut(sheet).unwrap().inputs = vec![Some(a), Some(b), Some(c), None];

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("contact_sheet_inputs.noda");
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(sheet).unwrap();
        assert_eq!(node.inputs.len(), 4, "saved AOV links must not be truncated");
        assert_eq!(node.inputs[0], Some(a));
        assert_eq!(node.inputs[2], Some(c));
    }

    #[test]
    fn legacy_planar_light_migrates_to_area() {
        let mut project = Project::default();
        project.version = PROJECT_VERSION - 1;
        let id = project.graph.add_node(NodeKind::Light3D, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            let param = node.param_mut("light_type").unwrap();
            param.value = Value::Enum(3);
            param.options = vec![
                "Point".into(),
                "Direct".into(),
                "Ambient".into(),
                "Planar".into(),
            ];
        }

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_planar_light.noda");
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(id).unwrap();
        assert_eq!(node.e("light_type"), 3);
        assert_eq!(node.param("light_type").unwrap().options.len(), 6);
        assert_eq!(node.param("light_type").unwrap().options.last().unwrap(), "HDRI");
        assert!(node.param("area_width").is_some());
        assert!(node.param("cast_shadow").is_some());
        assert!(node.param("link_mode").is_some());
        assert!(node.param("hdri_path").is_some());
        assert!(node.param("hdri_rotation").is_some());
        assert!(node.param("hdri_samples").is_some());
        assert!(node.param("hdri_specular").is_some());
        assert!(node.param("hdri_ao_strength").is_some());
        assert!(node.param("hdri_ao_samples").is_some());
        assert!(node.param("hdri_ao_radius").is_some());
    }

    #[test]
    fn legacy_area_light_gains_the_spot_option() {
        let mut project = Project::default();
        project.version = PROJECT_VERSION - 1;
        let id = project.graph.add_node(NodeKind::Light3D, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            let param = node.param_mut("light_type").unwrap();
            param.value = Value::Enum(3);
            param.options = vec![
                "Point".into(),
                "Direct".into(),
                "Ambient".into(),
                "Area".into(),
            ];
        }

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_area_light_gains_spot.noda");
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(id).unwrap();
        assert_eq!(node.e("light_type"), 3, "Area must keep its index");
        assert_eq!(
            node.param("light_type").unwrap().options,
            [
                "Point".to_string(),
                "Direct".to_string(),
                "Ambient".to_string(),
                "Area".to_string(),
                "Spot".to_string(),
                "HDRI".to_string(),
            ]
        );
        assert!(node.param("spot_angle").is_some());
        assert!(node.param("spot_penumbra").is_some());
        assert!(node.param("hdri_path").is_some());
    }

    #[test]
    fn legacy_move_rotate_and_scale_merge_into_transform() {
        use crate::model::Interp;

        let mut project = Project::default();
        project.version = PROJECT_VERSION - 1;
        let source = project.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let mover = project.graph.add_node(NodeKind::Move2D, [150.0, 0.0]);
        let rotate = project.graph.add_node(NodeKind::Rotate, [300.0, 0.0]);
        let scale = project.graph.add_node(NodeKind::Scale, [450.0, 0.0]);
        project.graph.connect(source, mover, 0).unwrap();
        project.graph.connect(mover, rotate, 0).unwrap();
        project.graph.connect(rotate, scale, 0).unwrap();
        {
            let node = project.graph.node_mut(mover).unwrap();
            node.name = "Move2D1".into();
            node.set_f("x", 12.0);
            node.set_f("y", -4.0);
            node.set_f("angle", 30.0);
            node.set_f("scale_x", 1.2);
            node.set_f("scale_y", 0.8);
        }
        {
            let node = project.graph.node_mut(rotate).unwrap();
            node.name = "Rotate1".into();
            node.set_f("angle", 45.0);
            node.set_f("center_x", 0.25);
        }
        {
            let node = project.graph.node_mut(scale).unwrap();
            node.name = "Scale1".into();
            node.set_f("x", 2.0);
            node.set_f("y", 0.5);
            node.set_f("center_y", 0.75);
            node.param_mut("x")
                .unwrap()
                .set_key(5.0, Value::Float(1.5), Interp::Linear);
        }

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_transform.noda");
        std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        for id in [mover, rotate, scale] {
            let node = loaded.graph.node(id).unwrap();
            assert_eq!(node.kind, NodeKind::Transform);
            assert!(node.name.starts_with("Transform"));
        }
        assert_eq!(loaded.graph.node(mover).unwrap().inputs[0], Some(source));
        assert_eq!(loaded.graph.node(rotate).unwrap().inputs[0], Some(mover));
        assert_eq!(loaded.graph.node(scale).unwrap().inputs[0], Some(rotate));

        let moved = loaded.graph.node(mover).unwrap();
        assert_eq!((moved.f("x"), moved.f("y")), (12.0, -4.0));
        assert_eq!((moved.f("scale_x"), moved.f("scale_y")), (1.2, 0.8));
        assert_eq!(moved.f("angle"), 30.0);

        let turned = loaded.graph.node(rotate).unwrap();
        assert_eq!(turned.f("angle"), 45.0);
        assert_eq!(turned.f("center_x"), 0.25);
        assert_eq!((turned.f("x"), turned.f("y")), (0.0, 0.0));

        let scaled = loaded.graph.node(scale).unwrap();
        assert_eq!((scaled.f("scale_x"), scaled.f("scale_y")), (2.0, 0.5));
        assert_eq!((scaled.f("x"), scaled.f("y")), (0.0, 0.0));
        assert_eq!(scaled.f("center_y"), 0.75);
        let keys = &scaled.param("scale_x").unwrap().keys;
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].frame, 5.0);
        assert_eq!(keys[0].value.as_f32(), 1.5);
    }

    #[test]
    fn legacy_proxy_field_is_ignored() {
        let mut json = serde_json::to_string(&Project::demo()).unwrap();
        json.pop();
        json.push_str(",\"proxy\":0.5}");

        let loaded: Project = serde_json::from_str(&json).unwrap();
        assert!(!loaded.graph.nodes.is_empty());
    }

    #[test]
    fn format_presets_apply_and_report_custom_sizes() {
        let mut fmt = Format::default();
        assert_eq!(fmt.preset_name(), "FHD 1080p");
        assert!(fmt.apply_preset("UHD 4K"));
        assert_eq!((fmt.width, fmt.height), (3840, 2160));
        fmt.width = 1234;
        assert_eq!(fmt.preset_name(), "Custom");
        assert!(!fmt.apply_preset("Nope"));
    }

    #[test]
    fn old_tracker_threshold_is_raised_on_load() {
        let mut project = Project::default();
        // A project written before the tracker changes carries no version.
        project.version = 0;
        project.graph.add_node(NodeKind::Tracking2D, [0.0, 0.0]);
        let mut value = serde_json::to_value(project).unwrap();
        let tracker = value["graph"]["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n["kind"] == "Tracking2D")
            .unwrap();
        let param = tracker["params"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| p["key"] == "min_score")
            .unwrap();
        param["value"] = serde_json::json!({ "t": "Float", "v": 0.35 });
        let score = tracker["params"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| p["key"] == "score")
            .unwrap();
        // SAD, the old default: it must come back as ZNCC.
        score["value"] = serde_json::json!({ "t": "Enum", "v": 1 });
        // Pattern and search used to be one integer each; both are widened
        // to width x height while keeping the chosen numbers.
        for (key, size) in [("pattern", 31), ("search", 121)] {
            tracker["params"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|p| p["key"] == key)
                .unwrap()["value"] = serde_json::json!({ "t": "Int", "v": size });
        }

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_tracker.noda");
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = Project::load(&path).unwrap();
        let node = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Tracking2D)
            .unwrap();
        assert!((node.f("min_score") - 0.75).abs() < 1e-6);
        // Prediction and Hold replace the old no-prediction / Adapt defaults,
        // which lost the feature on the second frame of a pan.
        assert!((node.f("predict") - 1.0).abs() < 1e-6);
        assert_eq!(node.e("action"), 0);
        // Path was the old default output, so a saved tracker that never had
        // its output chosen no longer warps the plate by itself.
        assert_eq!(
            node.e("mode"),
            crate::engine::tracking::motion::NONE,
            "the old Path default should migrate to None"
        );
        assert_eq!(
            node.e("score"),
            crate::engine::tracking::metric::ZNCC,
            "the inherited SAD metric should migrate to ZNCC"
        );
        assert_eq!(node.v2("pattern"), [31.0, 31.0]);
        assert_eq!(node.v2("search"), [121.0, 121.0]);
        // The migration runs once: the file is stamped with the new version.
        assert_eq!(loaded.version, PROJECT_VERSION);

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn loading_old_projects_adds_defocus_z_slot_without_losing_mask() {
        let mut project = Project::default();
        let source = project.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let mask = project.graph.add_node(NodeKind::Background, [0.0, 200.0]);
        let defocus = project.graph.add_node(NodeKind::Defocus, [200.0, 0.0]);
        project.graph.node_mut(defocus).unwrap().inputs = vec![Some(source), Some(mask)];

        let mut value = serde_json::to_value(&project).unwrap();
        value["version"] = serde_json::json!(PROJECT_VERSION - 1);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_defocus_z.noda");
        std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded
            .graph
            .node(defocus)
            .expect("defocus node must survive migration");
        assert_eq!(node.inputs.len(), 3);
        assert_eq!(node.inputs[0], Some(source));
        assert_eq!(node.inputs[1], None);
        assert_eq!(node.inputs[2], Some(mask));
        for key in ["use_z", "depth", "focus", "range", "near_blur", "far_blur"] {
            assert!(node.param(key).is_some(), "missing {}", key);
        }
        assert_eq!(loaded.version, PROJECT_VERSION);
    }

    #[test]
    fn loading_old_depth_map_projects_keeps_the_onnx_provider() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::DepthMap, [0.0, 0.0]);
        project
            .graph
            .node_mut(id)
            .unwrap()
            .param_mut("model")
            .unwrap()
            .value = Value::Text("F:/models/depth.onnx".into());

        let mut value = serde_json::to_value(&project).unwrap();
        value["version"] = serde_json::json!(PROJECT_VERSION - 1);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_depth_map_provider.noda");
        std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(id).unwrap();
        assert_eq!(
            node.e("provider"),
            crate::engine::depth_map::DEPTH_PROVIDER_ONNX
        );
    }

    #[test]
    fn legacy_depth_maps_without_a_method_keep_shading() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::DepthMap, [0.0, 0.0]);
        let mut value = serde_json::to_value(&project).unwrap();
        value["version"] = serde_json::json!(PROJECT_VERSION - 1);
        if let Some(nodes) = value["graph"]["nodes"].as_array_mut() {
            for node in nodes {
                if node["id"] == serde_json::json!(id) {
                    if let Some(params) = node["params"].as_array_mut() {
                        params.retain(|p| p["key"] != serde_json::json!("method"));
                    }
                }
            }
        }
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_depth_map_method.noda");
        std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(id).unwrap();
        assert_eq!(
            node.e("method"),
            crate::engine::procedural_depth::METHOD_SHADING
        );
    }

    #[test]
    fn loading_old_projects_adds_roto_source_slot_without_losing_mask() {
        let mut project = Project::default();
        let mask = project.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let roto = project.graph.add_node(NodeKind::Roto, [200.0, 0.0]);
        project.graph.node_mut(roto).unwrap().inputs = vec![Some(mask)];

        let mut value = serde_json::to_value(&project).unwrap();
        value["version"] = serde_json::json!(PROJECT_VERSION - 1);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_roto_source.noda");
        std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded
            .graph
            .node(roto)
            .expect("roto node must survive migration");
        assert_eq!(node.inputs.len(), 2);
        assert_eq!(node.inputs[0], None);
        assert_eq!(node.inputs[1], Some(mask));
        for key in ["paint_tool", "brush_size", "track_enable", "track_node"] {
            assert!(node.param(key).is_some(), "missing {}", key);
        }
        assert_eq!(loaded.version, PROJECT_VERSION);
    }

    #[test]
    fn a_chosen_path_output_survives_a_reload() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chosen_path_output.noda");

        let mut project = Project::default();
        project.graph.add_node(NodeKind::Tracking2D, [0.0, 0.0]);
        {
            let node = project.graph.nodes.last_mut().unwrap();
            node.param_mut("mode").unwrap().value =
                Value::Enum(crate::engine::tracking::motion::PATH);
        }
        project.save(&path).unwrap();

        let loaded = Project::load(&path).unwrap();
        let node = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Tracking2D)
            .unwrap();
        assert_eq!(node.e("mode"), crate::engine::tracking::motion::PATH);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn loading_legacy_color_lookup_converts_knobs_to_channel_curves() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::ColorLookup, [0.0, 0.0]);
        let node = project.graph.node_mut(id).unwrap();
        node.params.retain(|p| {
            matches!(
                p.key.as_str(),
                "strength" | "mask_channel" | "mask_invert" | "mask_combine"
            )
        });
        node.params.push(Param::color("black", "Black", [0.1, 0.0, 0.0, 0.0]));
        node.params.push(Param::vec2("mid", "Mid", [0.4, 0.7]));
        node.params.push(Param::color("white", "White", [0.9, 1.0, 1.0, 1.0]));
        node.params.push(Param::color("tint", "Channel Offset", [0.0, 0.1, 0.0, 0.0]));
        project.version = PROJECT_VERSION - 1;

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_color_lookup.noda");
        project.save(&path).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(id).unwrap();
        assert!(node.param("black").is_none());
        assert!(node.param("mid").is_none());
        let red = crate::engine::color_lookup::Curve::from_json(&node.t("curve_red"));
        assert!(red
            .points()
            .iter()
            .any(|p| (p.0 - 0.4).abs() < 1e-5 && (p.1 - 0.7).abs() < 1e-5));
        let green = crate::engine::color_lookup::Curve::from_json(&node.t("curve_green"));
        assert!(green
            .points()
            .iter()
            .any(|p| (p.0 - 0.4).abs() < 1e-5 && (p.1 - 0.8).abs() < 1e-5));
    }

    #[test]
    fn loading_old_projects_migrates_natron_node_params() {
        let kinds = [
            NodeKind::FileIn,
            NodeKind::Crop,
            NodeKind::Reformat,
            NodeKind::Erode,
            NodeKind::ZCompose,
            NodeKind::ColorLookup,
            NodeKind::FrameHold,
            NodeKind::ChannelsManager,
            NodeKind::Grade,
            NodeKind::Unpremult,
            NodeKind::Premult,
            NodeKind::Lightwrap,
            NodeKind::ColorSuppress,
            NodeKind::Saturation,
            NodeKind::IDistort,
            NodeKind::DirectionalBlur,
            NodeKind::Godray,
            NodeKind::Soften,
            NodeKind::Text,
        ];
        let mut project = Project::default();
        for (i, kind) in kinds.iter().enumerate() {
            project.graph.add_node(*kind, [i as f32 * 40.0, 0.0]);
        }
        let mut value = serde_json::to_value(&project).unwrap();
        value["version"] = serde_json::json!(PROJECT_VERSION - 1);
        for node in value["graph"]["nodes"].as_array_mut().unwrap() {
            node["params"].as_array_mut().unwrap().retain(|p| {
                matches!(
                    p["key"].as_str(),
                    Some("mask_channel" | "mask_invert" | "mask_combine" | "strength")
                )
            });
        }

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_natron_nodes.noda");
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = Project::load(&path).unwrap();
        for kind in kinds {
            let node = loaded
                .graph
                .nodes
                .iter()
                .find(|n| n.kind == kind)
                .unwrap_or_else(|| panic!("{} missing after load", kind.class_name()));
            for expected in kind.default_params() {
                assert!(
                    node.param(&expected.key).is_some(),
                    "{} missing {} after migration",
                    kind.class_name(),
                    expected.key
                );
            }
        }
        let grade = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Grade)
            .unwrap();
        assert!(grade.param("white_point").unwrap().max > 1.0);
        assert_eq!(loaded.version, PROJECT_VERSION);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn loading_old_projects_migrates_text_font_enum_to_selector() {
        let mut project = Project::default();
        project.graph.add_node(NodeKind::Text, [0.0, 0.0]);
        let mut value = serde_json::to_value(&project).unwrap();
        value["version"] = serde_json::json!(PROJECT_VERSION - 1);
        for node in value["graph"]["nodes"].as_array_mut().unwrap() {
            for param in node["params"].as_array_mut().unwrap() {
                if param["key"] == "font" {
                    param["value"] = serde_json::json!({ "t": "Enum", "v": 4 });
                }
            }
        }
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_text_font.noda");
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = Project::load(&path).unwrap();
        let text = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Text)
            .unwrap();
        let font = text.param("font").unwrap();
        match &font.value {
            Value::Text(selector) => assert!(
                selector.starts_with("builtin:") || selector.starts_with("file:"),
                "legacy font index should map to a selector, got {}",
                selector
            ),
            other => panic!("font should be a selector after migration: {:?}", other),
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn legacy_shuffle_channel_indices_become_named_selectors() {
        let mut project = Project::default();
        project.graph.add_node(NodeKind::ChannelsManager, [0.0, 0.0]);
        let mut value = serde_json::to_value(&project).unwrap();
        value["version"] = serde_json::json!(PROJECT_VERSION - 1);
        for node in value["graph"]["nodes"].as_array_mut().unwrap() {
            for param in node["params"].as_array_mut().unwrap() {
                let index = match param["key"].as_str().unwrap_or("") {
                    "channel_r" => 4,
                    "channel_g" => 5,
                    "channel_b" => 6,
                    "channel_a" => 7,
                    _ => continue,
                };
                param["value"] = serde_json::json!({ "t": "Enum", "v": index });
                param["options"] = serde_json::json!([
                    "A.R", "A.G", "A.B", "A.A", "B.R", "B.G", "B.B", "B.A", "0", "1"
                ]);
            }
        }
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_shuffle_channels.noda");
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = Project::load(&path).unwrap();
        let node = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::ChannelsManager)
            .unwrap();
        assert_eq!(node.t("channel_r"), "B.Color.R");
        assert_eq!(node.t("channel_a"), "B.Color.A");
        assert_eq!(node.t("output_layer"), crate::engine::channels_manager::COLOR_LAYER);
        assert!(node.b("set_gba_from_r"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn legacy_shuffle_exr_layer_becomes_named_layer_selectors() {
        let mut project = Project::default();
        project.graph.add_node(NodeKind::ChannelsManager, [0.0, 0.0]);
        let mut value = serde_json::to_value(&project).unwrap();
        value["version"] = serde_json::json!(PROJECT_VERSION - 1);
        for node in value["graph"]["nodes"].as_array_mut().unwrap() {
            let params = node["params"].as_array_mut().unwrap();
            params.push(serde_json::json!({
                "key": "exr_layer",
                "label": "EXR Layer",
                "value": { "t": "Text", "v": "beauty" },
                "min": 0.0,
                "max": 0.0,
                "step": 0.0,
                "options": [],
                "group": "EXR",
                "keys": []
            }));
            params.push(serde_json::json!({
                "key": "exr_input",
                "label": "EXR Input",
                "value": { "t": "Enum", "v": 1 },
                "min": 0.0,
                "max": 1.0,
                "step": 1.0,
                "options": ["A", "B"],
                "group": "EXR",
                "keys": []
            }));
            params.push(serde_json::json!({
                "key": "layer_input",
                "label": "Layer Input",
                "value": { "t": "Enum", "v": 1 },
                "min": 0.0,
                "max": 1.0,
                "step": 1.0,
                "options": ["A", "B"],
                "group": "Output",
                "keys": []
            }));
        }
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_shuffle_layer.noda");
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = Project::load(&path).unwrap();
        let node = loaded
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::ChannelsManager)
            .unwrap();
        assert_eq!(node.t("channel_r"), "B.beauty.R");
        assert_eq!(node.t("channel_a"), "B.beauty.A");
        assert!(node.param("exr_layer").is_none());
        assert!(node.param("exr_input").is_none());
        assert!(node.param("layer_input").is_none());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn legacy_shuffle_kind_loads_as_channels_manager() {
        let mut project = Project::default();
        project.graph.add_node(NodeKind::ChannelsManager, [0.0, 0.0]);
        let mut value = serde_json::to_value(&project).unwrap();
        let node = value["graph"]["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n["kind"] == "ChannelsManager")
            .unwrap();
        node["kind"] = serde_json::json!("Shuffle");

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_shuffle_kind.noda");
        std::fs::write(&path, value.to_string()).unwrap();

        let loaded = Project::load(&path).unwrap();
        assert!(loaded
            .graph
            .nodes
            .iter()
            .any(|n| n.kind == NodeKind::ChannelsManager));
        let saved = serde_json::to_string(&loaded).unwrap();
        assert!(saved.contains("\"kind\":\"ChannelsManager\""));
        std::fs::remove_file(path).unwrap();
    }

    fn corrupt_fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("corrupt")
            .join(name)
    }

    #[test]
    fn atomic_save_keeps_the_previous_version_as_a_backup() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data")
            .join(format!("atomic_save_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("atomic.noda");
        let backup_path = dir.join("atomic.noda.bak");

        let mut first = Project::demo();
        first.name = "first".into();
        first.save(&path).unwrap();
        let first_bytes = fs::read(&path).unwrap();
        let mut second = first.clone();
        second.name = "second".into();
        second.save(&path).unwrap();

        assert_eq!(fs::read(&backup_path).unwrap(), first_bytes);
        assert_ne!(fs::read(&path).unwrap(), first_bytes);
        assert_eq!(Project::load(&path).unwrap().name, "second");
        assert_eq!(Project::load(&backup_path).unwrap().name, "first");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn future_project_version_is_rejected_without_touching_the_source() {
        let path = corrupt_fixture("future_version.noda");
        let before = fs::read(&path).unwrap();
        let error = Project::load(&path).unwrap_err();
        assert!(error.contains("newer than this build"), "{}", error);
        assert!(Project::load_recovered(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn unknown_node_is_skipped_and_other_nodes_survive() {
        let path = corrupt_fixture("bad_node.noda");
        let before = fs::read(&path).unwrap();
        assert!(Project::load(&path).is_err());

        let report = Project::load_recovered(&path).unwrap();
        assert!(report.recovered);
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("node 3 skipped")));
        assert_eq!(report.project.graph.nodes.len(), 9);
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn truncated_project_recovers_complete_nodes() {
        let path = corrupt_fixture("truncated.noda");
        let before = fs::read(&path).unwrap();
        assert!(Project::load(&path).is_err());

        let report = Project::load_recovered(&path).unwrap();
        assert!(report.recovered);
        assert!(report.warnings.iter().any(|w| w.contains("not valid JSON")));
        assert_eq!(report.project.graph.nodes.len(), 10);
        assert_eq!(report.project.format.width, 1920);
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn missing_format_uses_defaults_and_keeps_nodes() {
        let path = corrupt_fixture("missing_fields.noda");
        assert!(Project::load(&path).is_err());

        let report = Project::load_recovered(&path).unwrap();
        assert!(report.recovered);
        assert_eq!(report.project.format.width, Format::default().width);
        assert_eq!(report.project.graph.nodes.len(), 10);
    }

    #[test]
    fn legacy_grid_warp_wiggle_migrates_to_a_pixel_amount_control() {
        let mut project = Project::default();
        project.format = Format {
            width: 1600,
            height: 900,
            ..Format::default()
        };
        let id = project.graph.add_node(NodeKind::GridWarp, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            let mut corrupted = node.points("points");
            for point in &mut corrupted {
                point.pos = [point.pos[0] * 20.0 - 5.0, point.pos[1] * 20.0 - 5.0];
            }
            let param = node.param_mut("points").unwrap();
            param.value = Value::Points(corrupted);
            param.expression = Some("wiggle(2, 0.03, 1, 0.5)".into());
        }
        let mut value = serde_json::to_value(&project).unwrap();
        // This particular conversion is gated on the exact v18 schema, not on
        // "any older version", so pin it rather than tracking PROJECT_VERSION.
        value["version"] = serde_json::json!(18);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy_grid_warp_wiggle.noda");
        std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(id).unwrap();
        assert_eq!(loaded.version, PROJECT_VERSION);
        assert_eq!(node.f("wiggle_amount"), 27.0, "0.03 of 900 px should be 27 px");
        assert_eq!(
            node.param("wiggle_amount").unwrap().label,
            "Wiggle Amount (px)"
        );
        assert_eq!(
            node.param("points").unwrap().expression.as_deref(),
            Some("wiggle(3, thisnode.wiggle_amount / min(width, height), 1, 0.5)")
        );
        for point in node.points("points") {
            assert!((-0.01..=1.01).contains(&point.pos[0]));
            assert!((-0.01..=1.01).contains(&point.pos[1]));
        }
    }

    #[test]
    fn version18_grid_wiggle_control_converts_to_pixels() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::GridWarp, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            node.params.push(node::grid_wiggle_amount_param());
            let param = node.param_mut("wiggle_amount").unwrap();
            param.value = Value::Float(0.02);
            node.param_mut("points").unwrap().expression =
                Some("wiggle(3, thisnode.wiggle_amount, 1, 0.5)".into());
        }
        let mut value = serde_json::to_value(&project).unwrap();
        value["version"] = serde_json::json!(18);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("version18_grid_warp_wiggle.noda");
        std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(id).unwrap();
        assert_eq!(loaded.version, PROJECT_VERSION);
        assert_eq!(node.f("wiggle_amount"), 21.6, "0.02 of 1080 px should be 21.6 px");
        assert_eq!(
            node.param("points").unwrap().expression.as_deref(),
            Some("wiggle(3, thisnode.wiggle_amount / min(width, height), 1, 0.5)")
        );
    }

    fn round_trip_current_project(project: &Project, file_name: &str) -> Project {
        let mut value = serde_json::to_value(project).unwrap();
        value["version"] = serde_json::json!(PROJECT_VERSION);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(file_name);
        std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        loaded
    }

    /// Colour management is document data: a comp must reopen with the same
    /// working space, display and view it was saved with.
    #[test]
    fn colour_settings_round_trip_through_json() {        let mut project = Project::default();
        project.colour.scene_space = "ACEScg".into();
        project.colour.display = "Display P3 - Display".into();
        project.colour.view = "ACES 2.0 - SDR 100 nits (P3 D65)".into();
        project.colour.config = Some("C:/configs/studio.ocio".into());

        let loaded = round_trip_current_project(&project, "colour-round-trip.noda");
        assert_eq!(loaded.colour, project.colour);
    }

    /// A comp written before colour management existed has no `colour` field.
    /// It must load with the defaults, which reproduce the old gamma display.
    #[test]
    fn comps_without_colour_settings_load_with_the_neutral_defaults() {
        let project = Project::default();
        let mut value = serde_json::to_value(&project).unwrap();
        value.as_object_mut().unwrap().remove("colour");

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy-no-colour.noda");
        std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        assert!(loaded.colour.ocio);
        assert_eq!(loaded.colour.scene_space, crate::engine::ocio::DEFAULT_SCENE_SPACE);
        assert_eq!(loaded.colour.display, crate::engine::ocio::DEFAULT_DISPLAY);
        assert_eq!(loaded.colour.view, crate::engine::ocio::DEFAULT_VIEW);
    }

    /// A stale or unavailable config must not make a comp unopenable; the names
    /// are repaired against whatever config this machine can load.
    #[test]
    fn a_missing_config_falls_back_to_the_bundled_one() {
        let mut project = Project::default();
        project.colour.config = Some("no/such/file.ocio".into());
        let loaded = round_trip_current_project(&project, "colour-missing-config.noda");
        // normalise() cannot repair against a config it cannot load, so the
        // names survive untouched and the viewer reports the error instead.
        assert_eq!(loaded.colour.config, project.colour.config);
        assert!(loaded.colour.display_processor().is_err());
    }

    #[test]
    fn collapsed_grid_warp_mesh_is_repaired_on_load() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::GridWarp, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            let mut points = node.points("points");
            for r in 0..4 {
                for c in 2..=5 {
                    points[r * 7 + c] = points[r * 7 + 1].clone();
                }
            }
            node.param_mut("points").unwrap().value = Value::Points(points);
        }

        let loaded = round_trip_current_project(&project, "collapsed_grid_warp_mesh.noda");
        let node = loaded.graph.node(id).unwrap();
        assert_eq!(node.points("points"), node::grid_warp_points(7, 4));
    }

    #[test]
    fn over_displaced_grid_warp_points_are_clamped_on_load() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::GridWarp, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            let mut points = node.points("points");
            points[2].pos = [0.272_948_7, 0.221_207_05];
            node.param_mut("points").unwrap().value = Value::Points(points);
        }

        let loaded = round_trip_current_project(&project, "over_displaced_grid_warp_mesh.noda");
        let node = loaded.graph.node(id).unwrap();
        let points = node.points("points");
        let max_dy = node::GRID_WARP_CELL_EXCURSION / 3.0;
        assert!((points[2].pos[1] - max_dy).abs() < 1e-6);
        assert!((points[2].pos[0] - 0.272_948_7).abs() < 1e-6);
    }

    #[test]
    fn valid_deformed_grid_warp_mesh_survives_load() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::GridWarp, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            let mut points = node.points("points");
            points[11].pos = [0.58, 0.31];
            node.param_mut("points").unwrap().value = Value::Points(points);
        }

        let loaded = round_trip_current_project(&project, "deformed_grid_warp_mesh.noda");
        let node = loaded.graph.node(id).unwrap();
        let points = node.points("points");
        assert!((points[11].pos[0] - 0.58).abs() < 1e-6);
        assert!((points[11].pos[1] - 0.31).abs() < 1e-6);
    }

    #[test]
    fn renamed_uv_mapping_keeps_the_saved_convention() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::ChannelsManager, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            let param = node.param_mut("uv_mapping").unwrap();
            // Written by the build that labelled the options descriptively.
            param.options = vec!["Standard UVW".into(), "Natron UVA".into()];
            param.value = Value::Enum(1);
        }

        let loaded = round_trip_current_project(&project, "uv_mapping_rename.noda");
        let param = loaded.graph.node(id).unwrap().param("uv_mapping").unwrap();
        assert_eq!(
            param.options,
            crate::engine::channels_manager::UV_MAPPING_OPTIONS
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(param.value, Value::Enum(1));
    }

    #[test]
    fn renamed_uv_mapping_defaults_to_uvwa_for_new_nodes() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::ChannelsManager, [0.0, 0.0]);
        let param = project.graph.node(id).unwrap().param("uv_mapping").unwrap();
        assert_eq!(param.value, Value::Enum(0));
        assert_eq!(param.options.first().map(String::as_str), Some("UVWA"));
    }

    fn write_legacy(path: &str, project: &Project) -> PathBuf {
        let mut value = serde_json::to_value(project).unwrap();
        value["version"] = serde_json::json!(PROJECT_VERSION - 1);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(path);
        std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
        path
    }

    #[test]
    fn legacy_camera_socket_moves_to_the_hub_cam_slot() {
        let mut project = Project::default();
        let card = project.graph.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let cam = project.graph.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        let hub = project.graph.add_node(NodeKind::Scene3D, [200.0, 0.0]);
        let render = project.graph.add_node(NodeKind::ScanlineRender, [400.0, 0.0]);
        // Pre-v21 layout: no CAM slot, camera also sat on Object 3.
        project.graph.node_mut(hub).unwrap().inputs = vec![Some(card), Some(cam), None];
        project.graph.node_mut(render).unwrap().inputs = vec![Some(hub), Some(cam), None];

        let path = write_legacy("legacy_scene_cam.noda", &project);
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let hub_id = hub;
        let hub = loaded.graph.node(hub_id).unwrap();
        assert_eq!(hub.inputs[0], Some(cam), "camera must land in CAM");
        assert_eq!(hub.inputs[1], Some(card), "objects shift right by one");
        assert_eq!(hub.inputs[3], None, "old Object 3 camera link is removed");
        let render = loaded.graph.node(render).unwrap();
        assert_eq!(render.inputs, vec![Some(hub_id)]);
        assert!(render.param("mask_channel").is_none());
    }

    #[test]
    fn legacy_render_without_a_hub_gets_one() {
        let mut project = Project::default();
        let card = project.graph.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let cam = project.graph.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        let render = project.graph.add_node(NodeKind::ScanlineRender, [400.0, 0.0]);
        project.graph.node_mut(render).unwrap().inputs = vec![Some(card), Some(cam), None];

        let path = write_legacy("legacy_render_no_hub.noda", &project);
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let render = loaded.graph.node(render).unwrap();
        assert_eq!(render.inputs.len(), 1);
        let hub = loaded.graph.node(render.inputs[0].unwrap()).unwrap();
        assert_eq!(hub.kind, NodeKind::Scene3D);
        assert_eq!(hub.inputs[0], Some(cam));
        assert_eq!(hub.inputs[1], Some(card));
        assert!(loaded.load_notes.iter().any(|n| n.contains("3D Scene hub")));
    }

    #[test]
    fn legacy_model_3d_gains_an_empty_material_socket() {
        let mut project = Project::default();
        let model = project.graph.add_node(NodeKind::Model3D, [0.0, 0.0]);
        // Pre-v22 3D Model had no sockets at all.
        project.graph.node_mut(model).unwrap().inputs = vec![];

        let path = write_legacy("legacy_model_material.noda", &project);
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(model).unwrap();
        assert_eq!(node.kind, NodeKind::Model3D);
        assert_eq!(node.inputs, vec![None]);
        assert_eq!(loaded.version, PROJECT_VERSION);
    }

    #[test]
    fn legacy_scanline_render_gains_a_cpu_backend_selector() {
        let mut project = Project::default();
        let render = project.graph.add_node(NodeKind::ScanlineRender, [0.0, 0.0]);
        // Simulate an older file written before the Backend knob existed.
        let node = project.graph.node_mut(render).unwrap();
        node.params.retain(|p| p.key != "backend");

        let path = write_legacy("legacy_render_backend.noda", &project);
        let loaded = Project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let node = loaded.graph.node(render).unwrap();
        let backend = node
            .param("backend")
            .expect("old renders must gain the backend selector");
        assert_eq!(backend.value, crate::model::Value::Enum(0), "CPU stays default");
        assert_eq!(backend.options, ["CPU", "GPU (experimental)"]);
    }

    #[test]
    #[ignore]
    fn generate_ocio_reference_comp() {
        let mut project = Project::default();
        project.name = "OCIO Reference".into();
        project.format.width = 960;
        project.format.height = 540;
        project.format.start = 0;
        project.format.end = 24;
        project.colour.scene_space = "ACEScg".into();
        project.colour.display = "sRGB - Display".into();
        project.colour.view = "ACES 2.0 - SDR 100 nits (Rec.709)".into();

        let ramp = project.graph.add_node(NodeKind::Ramp, [0.0, 0.0]);
        {
            let n = project.graph.node_mut(ramp).unwrap();
            n.name = "Linear Ramp 0-8".into();
            n.param_mut("color_a").unwrap().value = Value::Color([0.0, 0.0, 0.0, 1.0]);
            // Above 1.0 on purpose: tone mapping is only visible on highlights.
            n.param_mut("color_b").unwrap().value = Value::Color([8.0, 8.0, 8.0, 1.0]);
            n.param_mut("start").unwrap().value = Value::Vec2([0.0, 0.5]);
            n.param_mut("end").unwrap().value = Value::Vec2([1.0, 0.5]);
        }
        let convert = project.graph.add_node(NodeKind::ColorSpace, [220.0, 0.0]);
        {
            let n = project.graph.node_mut(convert).unwrap();
            n.name = "To ACEScg".into();
            n.param_mut("mode").unwrap().value = Value::Enum(4);
            n.param_mut("source_space").unwrap().value =
                Value::Text("Linear Rec.709 (sRGB)".into());
            n.param_mut("dest_space").unwrap().value = Value::Text("ACEScg".into());
        }
        let viewer = project.graph.add_node(NodeKind::Viewer, [440.0, 0.0]);
        project.graph.connect(ramp, convert, 0).unwrap();
        project.graph.connect(convert, viewer, 0).unwrap();
        project.viewer = Some(viewer);
        project.selected = Some(viewer);
        project.ensure_viewer();

        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("Comps")
            .join("OCIO Reference.noda");
        project.save(&path).unwrap();
        println!("wrote {}", path.display());
    }
}
