use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use egui::{Color32, Pos2, Rect, RichText, Stroke};
use serde_json::{json, Value as Json};

use crate::crash;
use crate::engine::output::{frame_path, MovieWriter, OutputFormat};
use crate::engine::sequence::Sequence;
use crate::engine::{self, CameraExportKind, Image, Renderer, TrackExportKind};
use crate::gpu::{Frame as GpuFrame, GpuPreview};
use crate::mcp::{self, McpCommand, McpServer, Scope};
use crate::model::{
    backup, Category, Format, Graph, Interp, Node, NodeId, NodeKind, NodePreset, PaneKind,
    PaneWindow, Preferences, Project, Value,
};
use crate::script::ScriptState;
use crate::ui::{
    anim, graphview, params, preferences, project_settings, shelf, theme, timeline, viewer,
    viewport3d, Action, ColorPickerTarget,
};
use crate::update::{self, UpdateOutcome, UpdateState};

#[derive(Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Params,
    Project,
    Script,
    Info,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeTab {
    Graph,
    Dope,
    Curve,
}

/// What a viewer pane shows. The 3D view is a full pane rather than an
/// overlay, so it gets the same space as the image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewMode {
    Image,
    Scene,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Workspace {
    /// Former Workspace 4: full-height graph, wide centre viewer.
    WideGraph,
    /// Former Workspace 1: the original panel arrangement.
    Classic,
    /// Former Workspace 2: viewer left, node graph right.
    ViewerLeft,
    /// Former Workspace 3: node graph left, viewer right.
    GraphLeft,
}

impl Workspace {
    /// Stable key used to keep each workspace's pane arrangement separate.
    fn key(self) -> &'static str {
        match self {
            Self::WideGraph => "wide_graph",
            Self::Classic => "classic",
            Self::ViewerLeft => "viewer_left",
            Self::GraphLeft => "graph_left",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BottomTab {
    Tools,
    Dope,
    Graph,
}

/// Target of the context-sensitive plain `F` shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameKeyTarget {
    None,
    Timeline,
    DopeSheet,
    CurveEditor,
}

const WORKSPACES: [(Workspace, &str, &str); 4] = [
    (
        Workspace::WideGraph,
        "Workspace 1",
        "Full-height graph, wide centre viewer, parameters right",
    ),
    (
        Workspace::Classic,
        "Workspace 2",
        "Original layout — graph left, viewer right",
    ),
    (
        Workspace::ViewerLeft,
        "Workspace 3",
        "Viewer left, node graph right",
    ),
    (
        Workspace::GraphLeft,
        "Workspace 4",
        "Node graph left, viewer right",
    ),
];

/// One draggable divider. `denom` is the available width or height when it was
/// drawn, so a pointer delta can be converted into a ratio change.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Splitter {
    rect: Option<egui::Rect>,
    dragging: bool,
    denom: f32,
}

/// Ratios and divider state for one of the three alternative workspaces.
#[derive(Clone, Copy, Debug)]
struct AltWorkspace {
    ratios: [f32; 3],
    splitters: [Splitter; 3],
}

impl AltWorkspace {
    fn new(primary: f32, secondary: f32, tertiary: f32) -> Self {
        Self {
            ratios: [primary, secondary, tertiary],
            splitters: [Splitter::default(); 3],
        }
    }
}

/// Digits 1-9 (top row or numpad) select the matching Viewer node slot.
const VIEWER_KEYS: [egui::Key; 9] = [
    egui::Key::Num1,
    egui::Key::Num2,
    egui::Key::Num3,
    egui::Key::Num4,
    egui::Key::Num5,
    egui::Key::Num6,
    egui::Key::Num7,
    egui::Key::Num8,
    egui::Key::Num9,
];

/// Pending yes/no choice after a numbered first image was selected.
struct SequencePrompt {
    node: NodeId,
    sequence: Sequence,
}

/// Plain `V` immediately wires the selection to Viewer 1 so the key still feels
/// instant. The selection and Viewer 1's prior wiring are remembered briefly:
/// a following `2`–`9` retracts the Viewer 1 link and targets that slot
/// instead, so `V2` leaves the node feeding only Viewer 2.
struct ViewerChordPending {
    selection: NodeId,
    at: Instant,
    viewer1: Option<NodeId>,
    viewer1_created: bool,
    viewer1_previous_input: Option<NodeId>,
}

/// Newly imported media always starts at frame 0. The inclusive end is the
/// detected sequence's timeline span, so 609 files at step 1 occupy 0–608.
fn sequence_timeline_range(sequence: &Sequence) -> (i32, i32) {
    (0, sequence.timeline_span().max(0))
}

/// Resolve which FileIn an OS drop belongs to. The node painted under the
/// pointer wins, then the inspector selection, then a marquee selection. A
/// non-FileIn target is ignored so the drop creates a new node instead of
/// changing an unrelated operator's parameters.
fn file_in_drop_target(
    graph: &Graph,
    view: &graphview::GraphViewState,
    pointer: Option<Pos2>,
    selected: Option<NodeId>,
    selection: &[NodeId],
) -> Option<NodeId> {
    let is_file_in = |id: &NodeId| {
        graph
            .node(*id)
            .is_some_and(|node| node.kind == NodeKind::FileIn)
    };
    pointer
        .and_then(|p| view.node_at_screen(graph, p))
        .filter(is_file_in)
        .or_else(|| selected.filter(is_file_in))
        .or_else(|| selection.iter().copied().find(is_file_in))
}

enum RenderEvent {
    Frame {
        frame: i32,
        done: usize,
        total: usize,
        path: String,
    },
    Error {
        frame: i32,
        error: String,
    },
    Finished {
        written: usize,
        failed: usize,
        cancelled: bool,
        /// Single-frame Render builds its own final status message; range
        /// renders let `poll_range()` report the sequence summary.
        status: Option<String>,
    },
}

struct RangeRender {
    join: Option<JoinHandle<()>>,
    rx: Receiver<RenderEvent>,
    cancel: Arc<AtomicBool>,
    done: usize,
    total: usize,
    /// Shown on the viewer while the job is running.
    title: String,
}

/// Frames written by a range render come from the Timeline's green in point
/// and red out point. With no markers the selection is the project range.
fn render_frames_for_selection(fmt: &Format, selection: (i32, i32)) -> Vec<i32> {
    let start = selection.0.clamp(fmt.start, fmt.end);
    let end = selection.1.clamp(fmt.start, fmt.end);
    if start > end {
        Vec::new()
    } else {
        (start..=end).collect()
    }
}

/// One ContactSheet build in progress for the active viewer. Tiles are
/// rendered a frame at a time so the viewer can show the sheet filling up and
/// a progress card, instead of freezing while every source is decoded at once.
struct ContactSheetBuild {
    node: NodeId,
    frame: i32,
    scale: f32,
    fmt: [u32; 2],
    /// Render signature of the whole graph when the build started. Any edit
    /// cancels it rather than showing tiles from two different comps.
    signature: String,
    plan: Vec<(NodeId, i32, String)>,
    tiles: Vec<Image>,
    labels: Vec<String>,
    next: usize,
}

/// Progress reported by a background tracker analysis. The worker owns a
/// cloned graph and sends it back on completion so the UI never runs the
/// frame-by-frame correlation on the main thread.
enum TrackEvent {
    Progress {
        id: NodeId,
        done: usize,
        total: usize,
        frame: i32,
        points: Vec<[f32; 2]>,
    },
    Finished {
        id: NodeId,
        graph: Graph,
        frames: usize,
        /// Frames analysed backwards from the reference frame.
        backward_frames: usize,
        /// Frames analysed forwards from the reference frame.
        forward_frames: usize,
        /// Mean round-trip error in pixels when Both was requested.
        round_trip_px: Option<f32>,
        /// Frames whose match failed and whose position was held or guessed.
        held: usize,
        error: Option<String>,
        cancelled: bool,
        /// Mean relevance of the analysed tracks, when quality was measured.
        confidence: Option<Vec<f32>>,
    },
}

struct TrackJob {
    join: Option<JoinHandle<()>>,
    rx: Receiver<TrackEvent>,
    cancel: Arc<AtomicBool>,
    id: NodeId,
    done: usize,
    total: usize,
}

/// One File In proxy build. The worker only reads and writes image files;
/// parameter edits stay on the UI thread.
struct ProxyJob {
    _join: JoinHandle<()>,
    rx: Receiver<Result<Vec<engine::file_proxy::GeneratedProxy>, String>>,
    node: NodeId,
    source: PathBuf,
}

/// A camera solve is cheaper than image tracking but can still take long
/// enough to freeze the UI. The worker only computes on a cloned graph; key
/// application happens back on the UI thread as one undo transaction.
struct CameraSolveJob {
    join: Option<JoinHandle<()>>,
    rx: Receiver<CameraSolveEvent>,
    cancel: Arc<AtomicBool>,
    name: String,
    created_camera: bool,
}

enum CameraSolveEvent {
    Progress {
        stage: String,
        done: usize,
        total: usize,
    },
    Done {
        id: NodeId,
        camera_id: NodeId,
        result: Result<engine::tracking3d_solve::CameraSolveReport, String>,
        camera_params: Vec<(String, crate::model::param::Param)>,
        solver_params: Vec<(String, crate::model::param::Param)>,
        cancelled: bool,
    },
}

// The solved focal length is written back as well: with Camera Info left off
// it came from the estimate, and with a known lens it is the authored value.
const CAMERA_SOLVE_CHANNELS: [&str; 7] = [
    "translate_x",
    "translate_y",
    "translate_z",
    "rotate_x",
    "rotate_y",
    "rotate_z",
    "focal",
];
const CAMERA_SOLVE_REPORT_KEYS: [&str; 12] = [
    "solve_status",
    "solve_overlay",
    "solve_data",
    "solved_frames",
    "inliers",
    "rejected",
    "rms_error_px",
    "focal_estimated",
    "focal_source",
    "track_count",
    "filtered_tracks",
    "survey_anchored",
];

fn snapshot_solved_params(
    graph: &Graph,
    id: NodeId,
    keys: &[&str],
) -> Vec<(String, crate::model::param::Param)> {
    let Some(node) = graph.node(id) else {
        return Vec::new();
    };
    keys.iter()
        .filter_map(|key| {
            node.param(key)
                .cloned()
                .map(|param| ((*key).to_string(), param))
        })
        .collect()
}

fn viewer_slot(node: &Node) -> usize {
    node.i("slot").clamp(1, 9) as usize
}

/// Find the Viewer node bound to a numpad slot, optionally ignoring one that
/// is being configured so its default slot cannot shadow a free slot.
fn find_viewer_for_slot(graph: &Graph, slot: usize, exclude: Option<NodeId>) -> Option<NodeId> {
    graph.nodes.iter().find_map(|n| {
        if n.kind == NodeKind::Viewer && Some(n.id) != exclude && viewer_slot(n) == slot {
            Some(n.id)
        } else {
            None
        }
    })
}

fn next_free_viewer_slot(graph: &Graph, exclude: Option<NodeId>) -> usize {
    (1..=9)
        .find(|slot| find_viewer_for_slot(graph, *slot, exclude).is_none())
        .unwrap_or(1)
}

/// Viewer slots already carry their number, so unlike generic node names the
/// preferred name must not be passed through `unique_name` (which would turn
/// `Viewer1` into `Viewer11`).
fn viewer_name_for_slot(graph: &Graph, id: NodeId, slot: usize) -> String {
    let preferred = format!("Viewer{}", slot);
    if graph
        .nodes
        .iter()
        .any(|n| n.id != id && n.name.eq_ignore_ascii_case(&preferred))
    {
        graph.unique_name("Viewer")
    } else {
        preferred
    }
}

/// Trackers expose editing points in the coordinate space of their input, so
/// viewing a tracker really means viewing the footage it analyses.
fn viewer_target(graph: &Graph, id: NodeId) -> NodeId {
    if let Some(node) = graph.node(id) {
        if matches!(
            node.kind,
            NodeKind::Tracking2D | NodeKind::PlanarTracker | NodeKind::RotoBrush
        ) {
            if let Some(input) = node.inputs.first().copied().flatten() {
                return input;
            }
        }
    }
    id
}

/// Find the editable mask drawing node driving a node's Mask input. The viewer
/// can then edit the source mask while a downstream node (typically Merge) is
/// selected, which is the compositing workflow the graph connections imply.
fn upstream_draw_mask(graph: &Graph, id: Option<NodeId>) -> Option<NodeId> {
    let id = id?;
    let node = graph.node(id)?;
    let slot = node.kind.mask_slot();
    if slot == usize::MAX || slot >= node.inputs.len() {
        return None;
    }
    let source = node.inputs[slot]?;
    let source_node = graph.node(source)?;
    matches!(source_node.kind, NodeKind::Roto | NodeKind::RotoBrush).then_some(source)
}

/// Which viewer overlay belongs to the current selection. Transform is a
/// property of the selected node rather than of the displayed image, so its
/// gizmo stays available even when the Viewer is showing another branch.
/// Tracker points keep their existing rule: they are meaningful only over the
/// footage the tracker analyses.
fn viewer_edit_role(graph: &Graph, selected: Option<NodeId>) -> Option<(NodeId, &'static str)> {
    let id = selected?;
    match graph.node(id)?.kind {
        NodeKind::Roto
            if !graph
                .node(id)
                .is_some_and(engine::roto::active_is_locked) =>
        {
            Some((id, "mask"))
        }
        NodeKind::Roto => None,
        NodeKind::RotoBrush => Some((id, "mask")),
        NodeKind::GridWarp => Some((id, "grid")),
        NodeKind::Ramp => Some((id, "ramp")),
        NodeKind::Tracking2D | NodeKind::PlanarTracker | NodeKind::CameraTracker3D => {
            Some((id, "tracker"))
        }
        NodeKind::Transform => Some((id, "transform")),
        NodeKind::Relight2D => Some((id, "relight")),
        NodeKind::CornerPin => Some((id, "corner_pin")),
        NodeKind::Crop => Some((id, "crop")),
        _ => upstream_draw_mask(graph, Some(id)).map(|mask| (mask, "mask")),
    }
}

/// Decide whether tracker points can be drawn over the visible plate.
///
/// `viewed` must be the node feeding the Viewer, not the Viewer node itself:
/// with a dedicated Viewer, `active_viewer()` returns the Viewer and would
/// otherwise hide every tracker overlay, including the Camera Tracker's dots.
fn tracker_view_for(
    graph: &Graph,
    id: NodeId,
    viewed: Option<NodeId>,
) -> viewer::TrackerView {
    let input = graph
        .node(id)
        .and_then(|n| n.inputs.first().copied().flatten());
    if viewed == Some(id) {
        viewer::TrackerView::Output
    } else if viewed.is_some() && viewed == input {
        viewer::TrackerView::Input
    } else {
        viewer::TrackerView::Hidden
    }
}

impl SlateApp {
    /// Pixel size of the image an editable node authors its coordinates in.
    /// Roto can render at Custom dimensions independent of the project format;
    /// starting the edit map at the project size would scale the shape overlay
    /// against its own matte whenever the Viewer shows a plate of another size.
    fn edit_space_source_size(project: &Project, id: NodeId) -> [f32; 2] {
        let fallback = [
            project.format.width.max(1) as f32,
            project.format.height.max(1) as f32,
        ];
        let Some(node) = project.graph.node(id) else {
            return fallback;
        };
        if node.kind == NodeKind::Roto
            && node.e("output_format") == engine::roto::OUTPUT_FORMAT_CUSTOM
        {
            let w = node
                .param("output_width")
                .map(|p| p.value.as_f32())
                .unwrap_or(fallback[0]);
            let h = node
                .param("output_height")
                .map(|p| p.value.as_f32())
                .unwrap_or(fallback[1]);
            return [w.max(1.0), h.max(1.0)];
        }
        fallback
    }

    /// Affine map from an editable node's normalized image space to the image
    /// currently shown in the viewer.
    ///
    /// Roto stores spline points in its own image space, but the artist draws
    /// them over the Viewer's output. When a Transform/Merge chain changes the
    /// format between those two images, clicking the red ball on screen would
    /// otherwise write a point that lands on the sand in the Roto plate. Walk
    /// the downstream path and compose the same pixel transforms the renderer
    /// applies, so screen edits and the mask overlay stay registered.
    fn edit_space_map(
        project: &Project,
        from: NodeId,
        viewer_size: [usize; 2],
    ) -> viewer::EditSpaceMap {
        let Some(to) = project.viewer else {
            return viewer::EditSpaceMap::identity();
        };
        let graph = &project.graph;
        let mut children: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
        for node in &graph.nodes {
            for input in node.inputs.iter().flatten() {
                children.entry(*input).or_default().push(node.id);
            }
        }
        let mut previous: HashMap<NodeId, Option<NodeId>> = HashMap::new();
        previous.insert(from, None);
        let mut queue = vec![from];
        let mut found = false;
        while let Some(current) = queue.pop() {
            if current == to {
                found = true;
                break;
            }
            for &next in children.get(&current).into_iter().flatten() {
                if previous.contains_key(&next) {
                    continue;
                }
                previous.insert(next, Some(current));
                queue.push(next);
            }
        }
        if !found {
            return viewer::EditSpaceMap::identity();
        }

        let mut path = Vec::new();
        let mut current = to;
        loop {
            path.push(current);
            match previous.get(&current) {
                Some(Some(parent)) => current = *parent,
                _ => break,
            }
        }
        path.reverse();

        let mut map = viewer::EditSpaceMap::identity();
        let mut size = Self::edit_space_source_size(project, from);
        // A Roto wired into a Mask socket is rendered by `apply_mask` with the
        // masked node's output format, not with the project format. In that
        // case `output_format = Project` describes where the Roto would draw
        // on its own, but the matte actually lives in the plate's pixel space.
        // ProbRoto2.noda hits this: FHD project, UHD plate, Project Roto, and
        // the overlay was squeezed into the top-left quarter of the plate.
        let roto_uses_project_format = graph
            .node(from)
            .is_some_and(|node| {
                node.kind == NodeKind::Roto
                    && node.e("output_format") == engine::roto::OUTPUT_FORMAT_PROJECT
            });
        let used_as_mask = path.iter().skip(1).any(|&id| {
            graph.node(id).is_some_and(|node| {
                node.inputs
                    .get(node.kind.mask_slot())
                    .and_then(|slot| *slot)
                    == Some(from)
            })
        });
        if roto_uses_project_format && used_as_mask {
            size = [viewer_size[0].max(1) as f32, viewer_size[1].max(1) as f32];
        }
        for &id in path.iter().skip(1) {
            let Some(node) = graph.node(id) else { continue };
            match node.kind {
                NodeKind::Transform => {
                    let evaluated = crate::script::eval_node_values(
                        project,
                        id,
                        project.current_frame as f32,
                    );
                    let value = |key: &str, fallback: f32| {
                        evaluated
                            .get(key)
                            .map(|v| v.as_f32())
                            .unwrap_or(fallback)
                    };
                    map = map.then(viewer::EditSpaceMap::transform(
                        size,
                        value("x", 0.0),
                        value("y", 0.0),
                        value("angle", 0.0),
                        value("scale_x", 1.0),
                        value("scale_y", 1.0),
                        value("center_x", 0.5),
                        value("center_y", 0.5),
                    ));
                }
                NodeKind::Reformat => {
                    let w = node.param("width").map(|p| p.value.as_f32()).unwrap_or(size[0]);
                    let h = node.param("height").map(|p| p.value.as_f32()).unwrap_or(size[1]);
                    let next = [w.max(1.0), h.max(1.0)];
                    map = map.then(viewer::EditSpaceMap::resize(size, next));
                    size = next;
                }
                _ => {}
            }
            if id == to {
                let shown = [viewer_size[0].max(1) as f32, viewer_size[1].max(1) as f32];
                map = map.then(viewer::EditSpaceMap::resize(size, shown));
                size = shown;
            }
        }
        map
    }

    /// Older projects authored Roto points against whatever was on screen, even
    /// when the selected Roto plate was a different format further upstream.
    /// Convert those points once so existing Clone selections land on the
    /// pixels the artist actually clicked.
    fn migrate_edit_space_points(&mut self) {
        if self.project.loaded_version >= crate::model::project::PROJECT_VERSION {
            return;
        }
        let Some(image) = self.image.as_ref() else {
            return;
        };
        let viewer_size = [image.w, image.h];
        let ids: Vec<NodeId> = self
            .project
            .graph
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Roto)
            .map(|n| n.id)
            .collect();
        for id in ids {
            // A Roto wired into a Mask socket is rasterized at the masked
            // node's format, which is already the viewer image in this case.
            let used_as_mask = self.project.graph.nodes.iter().any(|n| {
                n.inputs
                    .get(n.kind.mask_slot())
                    .and_then(|slot| *slot)
                    == Some(id)
            });
            if used_as_mask {
                continue;
            }
            let map = Self::edit_space_map(&self.project, id, viewer_size);
            if map.is_identity() {
                continue;
            }
            let Some(node) = self.project.graph.node_mut(id) else {
                continue;
            };
            let remap = |points: Vec<crate::model::MaskPoint>| -> Vec<crate::model::MaskPoint> {
                points
                    .into_iter()
                    .map(|mut point| {
                        point.pos = map.to_node(point.pos);
                        // Handles are offsets from the on-curve point; only
                        // the point itself carries the affine translation.
                        point
                    })
                    .collect()
            };
            node.set_points("points", remap(node.points("points")));
            let mut shapes = engine::roto::decode(node);
            for shape in &mut shapes {
                shape.points = remap(std::mem::take(&mut shape.points));
            }
            engine::roto::encode(node, &shapes);
        }
        self.project.loaded_version = crate::model::project::PROJECT_VERSION;
        self.project.version = crate::model::project::PROJECT_VERSION;
    }
}

/// Put a graph item at the bottom of the draw/hit order. Backdrops are painted
/// before nodes in a separate pass, but graph order still decides which frame
/// owns a nested element and which overlapping frame wins a hit test.
fn move_node_to_back(graph: &mut Graph, id: NodeId) {
    if let Some(index) = graph.nodes.iter().position(|n| n.id == id) {
        let node = graph.nodes.remove(index);
        graph.nodes.insert(0, node);
    }
}

/// Wrap nodes in a Backdrop without invalidating the rendered image.
///
/// Group membership, frame geometry and canvas stacking are editor metadata:
/// they must be persisted and undoable, but the compositor sees the same graph
/// before and after. Returning `false` keeps those clicks from scheduling a
/// full Viewer/thumbnail rebuild on footage-heavy comps.
fn add_backdrop_edit(
    project: &mut Project,
    graph_selection: &mut Vec<NodeId>,
    ids: Vec<NodeId>,
    status: &mut String,
) -> bool {
    let boxes: Vec<[f32; 4]> = ids
        .iter()
        .filter_map(|id| project.graph.node(*id))
        .filter(|n| n.kind != NodeKind::Backdrop)
        .map(|n| {
            let s = n.size();
            [n.pos[0], n.pos[1], n.pos[0] + s[0], n.pos[1] + s[1]]
        })
        .collect();
    if boxes.is_empty() {
        *status = "select nodes to wrap in a Backdrop".into();
        return false;
    }
    let pad = 36.0_f32;
    let header = 28.0_f32;
    let min_x = boxes.iter().map(|b| b[0]).fold(f32::INFINITY, f32::min);
    let min_y = boxes.iter().map(|b| b[1]).fold(f32::INFINITY, f32::min);
    let max_x = boxes.iter().map(|b| b[2]).fold(f32::NEG_INFINITY, f32::max);
    let max_y = boxes.iter().map(|b| b[3]).fold(f32::NEG_INFINITY, f32::max);
    let id = project
        .graph
        .add_node(NodeKind::Backdrop, [min_x - pad, min_y - pad - header]);
    let label = project.node_name(Some(id));
    if let Some(n) = project.graph.node_mut(id) {
        for (key, value) in [
            ("label", Value::Text(label)),
            ("width", Value::Float(max_x - min_x + pad * 2.0)),
            ("height", Value::Float(max_y - min_y + pad * 2.0 + header)),
        ] {
            if let Some(p) = n.param_mut(key) {
                p.value = value;
            }
        }
    }
    // The drawing pass already paints frames before nodes, but graph order
    // still decides hit priority and nesting. Put a freshly framed group
    // at the bottom of the list so it is literally behind everything it
    // surrounds, including older Backdrops.
    move_node_to_back(&mut project.graph, id);
    project.selected = Some(id);
    *graph_selection = vec![id];
    *status = format!("Backdrop around {} nodes", boxes.len());
    false
}

/// Close or open a Backdrop as a layout-only edit. Frozen membership is graph
/// metadata, not a compositing connection, so no image rebuild is required.
fn set_backdrop_collapsed_edit(
    project: &mut Project,
    graph_selection: &mut Vec<NodeId>,
    id: NodeId,
    collapsed: bool,
    status: &mut String,
) -> bool {
    let Some(node) = project.graph.node(id) else {
        return false;
    };
    if node.kind != NodeKind::Backdrop || node.collapsed == collapsed {
        return false;
    }
    let name = node.name.clone();
    let members = if collapsed {
        project.graph.frame_members(id)
    } else {
        Vec::new()
    };
    if let Some(n) = project.graph.node_mut(id) {
        n.collapsed = collapsed;
        if collapsed {
            n.members = members.clone();
        }
    }
    if collapsed {
        // The contents are off the canvas, so leaving one of them selected
        // would give the inspector a node the artist cannot see.
        project.selected = Some(id);
        *graph_selection = vec![id];
        *status = format!(
            "{} closed: {} node{} inside",
            project.node_name(Some(id)),
            members.len(),
            if members.len() == 1 { "" } else { "s" }
        );
    } else {
        *status = format!("{name} opened");
    }
    false
}

/// Fold or unfold a source thumbnail. The source image and its links are
/// untouched, so only the graph canvas needs repainting.
fn set_preview_collapsed_edit(
    project: &mut Project,
    id: NodeId,
    collapsed: bool,
    status: &mut String,
) -> bool {
    let Some(node) = project.graph.node(id) else {
        return false;
    };
    if !node.kind.shows_source_thumbnail() || node.preview_collapsed == collapsed {
        return false;
    }
    let name = project.node_name(Some(id));
    if let Some(n) = project.graph.node_mut(id) {
        n.preview_collapsed = collapsed;
    }
    *status = format!(
        "{name} preview {}",
        if collapsed { "hidden" } else { "shown" }
    );
    false
}

/// Rename a node and rewrite expression references. Names are editor labels,
/// not rendered data, and the rewrite preserves expression meaning, so the
/// compositor output is unchanged.
fn rename_node_edit(
    project: &mut Project,
    id: NodeId,
    requested: String,
    status: &mut String,
) -> bool {
    let name = requested.trim().to_string();
    if name.is_empty() {
        *status = "node name cannot be empty".into();
        return false;
    }
    let Some(node) = project.graph.node(id) else {
        return false;
    };
    let old_name = node.name.clone();
    if old_name == name {
        return false;
    }
    let final_name = if project
        .graph
        .nodes
        .iter()
        .any(|n| n.id != id && n.name.eq_ignore_ascii_case(&name))
    {
        project.graph.unique_name(&name)
    } else {
        name
    };
    for node in &mut project.graph.nodes {
        for param in &mut node.params {
            if let Some(expression) = param.expression.as_ref() {
                let rewritten =
                    crate::script::rename_expression_references(expression, &old_name, &final_name);
                if rewritten != *expression {
                    param.expression = Some(rewritten);
                }
            }
        }
    }
    if let Some(node) = project.graph.node_mut(id) {
        node.name = final_name.clone();
        // A Backdrop draws its label, not its node name. Keeping the two
        // in step is what makes renaming a `G_` tile actually stick.
        if node.kind == NodeKind::Backdrop {
            node.set_text("label", &final_name);
        }
    }
    *status = format!("renamed {} to {}", old_name, final_name);
    false
}

/// Wire an upstream node into a newly created node. The source always lands on
/// the default Background socket when one exists, leaving Foreground free.
/// Source-only nodes have no image input and are left unwired.
fn connect_upstream_by_default(graph: &mut Graph, upstream: Option<NodeId>, to: NodeId) -> bool {
    let Some(upstream) = upstream else {
        return false;
    };
    let Some(kind) = graph.node(to).map(|n| n.kind) else {
        return false;
    };
    // 3D Camera Tracker has two data sockets, so its normal image-input count
    // is zero. A newly created solver should still take the selected tracker
    // on its Tracks socket; the CAM socket stays free for the target camera.
    let slot = if kind == NodeKind::CameraTracker3D {
        0
    } else {
        let Some(slot) = kind.default_input_slot() else {
            return false;
        };
        slot
    };
    if !graph.can_connect(upstream, to) {
        return false;
    }
    if graph
        .node(to)
        .and_then(|n| n.inputs.get(slot).copied())
        .flatten()
        .is_some()
    {
        return false;
    }
    graph.connect(upstream, to, slot).is_ok()
}

/// Drop an existing node into a connection: `from -> to` becomes
/// `from -> inserted -> to`. The inserted node takes `from` on its default
/// input (Background for compositing nodes) so its other links stay intact.
fn insert_node_into_connection(
    graph: &mut Graph,
    id: NodeId,
    from: NodeId,
    to: NodeId,
    slot: usize,
) -> bool {
    let Some(target) = graph.node(to) else {
        return false;
    };
    if slot >= target.inputs.len() || target.inputs[slot] != Some(from) {
        return false;
    }
    let Some(kind) = graph.node(id).map(|n| n.kind) else {
        return false;
    };
    let Some(in_slot) = kind.default_input_slot() else {
        return false;
    };
    if graph
        .node(id)
        .and_then(|n| n.inputs.get(in_slot).copied())
        .flatten()
        .is_some()
        || !graph.can_connect(from, id)
        || !graph.can_connect(id, to)
    {
        return false;
    }

    graph.node_mut(to).unwrap().inputs[slot] = None;
    if graph.connect(from, id, in_slot).is_err() || graph.connect(id, to, slot).is_err() {
        if let Some(n) = graph.node_mut(id) {
            if in_slot < n.inputs.len() {
                n.inputs[in_slot] = None;
            }
        }
        if let Some(n) = graph.node_mut(to) {
            n.inputs[slot] = Some(from);
        }
        return false;
    }
    true
}

/// Wire a newly created node into the graph. If the selected node already
/// feeds a downstream image input, splice the new node into that link;
/// otherwise take the selected node on the new node's default input. Mask
/// links are left alone, so adding an image operator never silently hijacks a
/// roto or tracker matte.
fn connect_created_node(graph: &mut Graph, upstream: Option<NodeId>, to: NodeId) -> bool {
    let Some(upstream) = upstream else {
        return false;
    };

    let downstream_link = graph.nodes.iter().find_map(|node| {
        let image_slots = node.kind.image_input_count().min(node.inputs.len());
        (0..image_slots)
            .find(|&slot| node.inputs[slot] == Some(upstream))
            .map(|slot| (node.id, slot))
    });

    if let Some((downstream, slot)) = downstream_link {
        if insert_node_into_connection(graph, to, upstream, downstream, slot) {
            return true;
        }
    }
    connect_upstream_by_default(graph, Some(upstream), to)
}

/// Shake-to-disconnect: pull a node out of the chain without deleting it.
///
/// The node stays on the canvas with all of its inputs cleared. The link on
/// its default pass-through input is spliced into every downstream input that
/// used to receive the shaken node. That is the Background socket on Merge,
/// ZCompose and Lightwrap, and the first image input elsewhere; other
/// links, including Foreground and Mask, are simply removed. Dangling nodes
/// and invalid reconnections leave the graph untouched.
fn disconnect_shaken_node(graph: &mut Graph, id: NodeId) -> Option<String> {
    let Some(node) = graph.node(id) else {
        return None;
    };
    if matches!(node.kind, NodeKind::Backdrop | NodeKind::Viewer) {
        return None;
    }

    let Some(pass_slot) = node.kind.default_input_slot() else {
        return None;
    };
    let Some(upstream) = node.inputs.get(pass_slot).copied().flatten() else {
        return None;
    };

    let downstream: Vec<(NodeId, usize)> = graph
        .nodes
        .iter()
        .flat_map(|n| {
            n.inputs
                .iter()
                .enumerate()
                .filter_map(move |(slot, link)| {
                    if n.id != id && *link == Some(id) {
                        Some((n.id, slot))
                    } else {
                        None
                    }
                })
        })
        .collect();
    if downstream.is_empty() {
        return None;
    }

    let upstream_name = graph
        .node(upstream)
        .map(|n| n.name.clone())
        .unwrap_or_else(|| upstream.to_string());
    let downstream_names: Vec<String> = downstream
        .iter()
        .filter_map(|(to, _)| graph.node(*to).map(|n| n.name.clone()))
        .collect();

    // Validate on a copy with the shaken node's inputs cleared. The node
    // itself must survive; only its noodles are removed.
    let mut trial = graph.clone();
    if let Some(shaken) = trial.node_mut(id) {
        for slot in &mut shaken.inputs {
            *slot = None;
        }
    }
    for (to, slot) in &downstream {
        let Some(target) = trial.node_mut(*to) else {
            return None;
        };
        if *slot >= target.inputs.len() || !trial.can_connect(upstream, *to) {
            return None;
        }
    }

    // No unwraps from here on: the graph may be edited or loaded while the
    // gesture is processed, so a missing node is a refusal, not a panic.
    let Some(shaken) = graph.node_mut(id) else {
        return None;
    };
    for slot in &mut shaken.inputs {
        *slot = None;
    }
    for (to, slot) in downstream {
        let Some(target) = graph.node_mut(to) else {
            continue;
        };
        if slot < target.inputs.len() {
            target.inputs[slot] = Some(upstream);
        }
    }
    Some(format!("{} now feeds {}", upstream_name, downstream_names.join(", ")))
}

/// `B` toggles a node's effect without removing its graph links.
fn toggle_bypass(node: &mut Node) -> bool {
    node.bypass = !node.bypass;
    node.bypass
}

/// `Shift+X` swaps the first two inputs of nodes with Foreground/Background
/// sockets (Merge, ZCompose and Lightwrap).
fn swap_fg_bg_inputs(node: &mut Node) -> bool {
    let can_swap = {
        let labels = node.kind.inputs();
        labels.first() == Some(&"Foreground") && labels.get(1) == Some(&"Background")
    };
    if !can_swap {
        return false;
    }
    node.inputs.swap(0, 1);
    true
}

/// Plain letter keys add a node to the graph. Modifiers stay reserved for
/// commands such as `Ctrl+O` (open), so they must never create a node.
fn plain_create_node_kind(i: &egui::InputState) -> Option<NodeKind> {
    if i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt || i.modifiers.shift {
        return None;
    }
    [
        (egui::Key::M, NodeKind::Merge),
        (egui::Key::O, NodeKind::Roto),
        (egui::Key::G, NodeKind::Grade),
        (egui::Key::T, NodeKind::Transform),
    ]
    .into_iter()
    .find(|(key, _)| i.key_pressed(*key))
    .map(|(_, kind)| kind)
}

/// Ctrl/Cmd+Space toggles the fullscreen viewer. Alt is excluded so the Windows
/// system shortcut cannot accidentally trigger it.
fn fullscreen_viewer_shortcut(modifier: bool, alt: bool, space_pressed: bool) -> bool {
    modifier && space_pressed && !alt
}

/// Plain Space still toggles playback; any modifier belongs to another command.
fn playback_shortcut(modifier: bool, alt: bool, space_pressed: bool) -> bool {
    space_pressed && !modifier && !alt
}

/// Alt+I creates an instance. Ctrl/Cmd+Alt+I is deliberately excluded so the
/// old Ctrl+Alt+K combination cannot be reintroduced by accident.
fn instance_shortcut(i: &egui::InputState) -> bool {
    i.key_pressed(egui::Key::I)
        && i.modifiers.alt
        && !i.modifiers.command
        && !i.modifiers.ctrl
        && !i.modifiers.shift
}

/// Ctrl/Cmd+C copies the selected graph nodes. Shift and Alt belong to other
/// commands and must not be swallowed by the graph clipboard.
///
/// egui-winit rewrites Ctrl+C into `Event::Copy` and never emits the `Key::C`
/// press, so the clipboard command event is the real path. The key check stays
/// for hosts and tests that deliver raw key events.
fn copy_nodes_shortcut(i: &egui::InputState) -> bool {
    (i.modifiers.ctrl || i.modifiers.command)
        && !i.modifiers.shift
        && !i.modifiers.alt
        && (i
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::Copy))
            || i.key_pressed(egui::Key::C))
}

/// Ctrl/Cmd+V pastes the node clipboard. A plain V remains the viewer chord,
/// so the modifier is mandatory here. Like copy, egui-winit turns Ctrl+V into
/// `Event::Paste` instead of a key press.
fn paste_nodes_shortcut(i: &egui::InputState) -> bool {
    (i.modifiers.ctrl || i.modifiers.command)
        && !i.modifiers.shift
        && !i.modifiers.alt
        && (i
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::Paste(_)))
            || i.key_pressed(egui::Key::V))
}

/// B replaces P as the plain bypass toggle. Modified B belongs to text entry
/// or other commands.
fn bypass_shortcut(i: &egui::InputState) -> bool {
    i.key_pressed(egui::Key::B)
        && !i.modifiers.command
        && !i.modifiers.ctrl
        && !i.modifiers.alt
        && !i.modifiers.shift
}

/// Write a viewer-sampled straight RGBA value into a colour swatch, respecting
/// that parameter's range and the shared AutoKey behaviour. Returns the display
/// label for status text.
fn apply_picked_color(
    node: &mut Node,
    key: &str,
    value: [f32; 4],
    frame: i32,
    auto_key: bool,
) -> Option<String> {
    let param = node.param_mut(key)?;
    if !matches!(param.value, Value::Color(_)) {
        return None;
    }
    let (min, max) = (param.min, param.max);
    // A sampled colour is a literal edit and takes control from an expression.
    param.expression = None;
    param.expression_language = crate::model::ExpressionLanguage::Native;
    let before = param.value.clone();
    param.value = Value::Color([
        crate::util::clamp_f32(value[0], min, max),
        crate::util::clamp_f32(value[1], min, max),
        crate::util::clamp_f32(value[2], min, max),
        crate::util::clamp_f32(value[3], min, max),
    ]);
    let _ = params::auto_key_edit(param, frame, auto_key, &before);
    Some(param.label.clone())
}

/// Everything that changes how the viewer encodes linear pixels into the
/// texture: the comp's colour management plus the viewer's exposure/gamma/channel.
type DisplayKey = (
    engine::ocio::ColourSettings,
    (f32, f32, usize, engine::AlphaState),
);

/// Ensure the graph has a 3D Scene hub with a 3D Camera in its CAM socket.
/// `created` reports whether anything was added, so the UI can explain what
/// happened without turning repeated 3D tab clicks into repeated edits.
fn ensure_3d_base(graph: &mut Graph, at: [f32; 2]) -> Option<(NodeId, NodeId, bool)> {
    let Some(existing_scene) = graph
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Scene3D)
        .map(|n| n.id)
    else {
        let scene = graph.add_node(NodeKind::Scene3D, at);
        let scene_pos = graph.node(scene).map(|n| n.pos).unwrap_or(at);
        let camera = graph.add_node(NodeKind::Camera3D, [scene_pos[0] - 260.0, scene_pos[1]]);
        if let Some(node) = graph.node_mut(camera) {
            node.set_f("translate_y", 1.0);
            node.set_f("translate_z", 5.0);
            node.set_f("rotate_x", -10.0);
        }
        let _ = graph.connect(camera, scene, 0);
        return Some((scene, camera, true));
    };

    let linked_camera = graph
        .node(existing_scene)
        .and_then(|n| n.inputs.first().copied().flatten())
        .filter(|id| {
            graph
                .node(*id)
                .map(|n| n.kind == NodeKind::Camera3D)
                .unwrap_or(false)
        });
    if let Some(camera) = linked_camera {
        return Some((existing_scene, camera, false));
    }

    let scene_pos = graph
        .node(existing_scene)
        .map(|n| n.pos)
        .unwrap_or(at);
    let camera = graph.add_node(
        NodeKind::Camera3D,
        [scene_pos[0] - 260.0, scene_pos[1]],
    );
    if let Some(node) = graph.node_mut(camera) {
        node.set_f("translate_y", 1.0);
        node.set_f("translate_z", 5.0);
        node.set_f("rotate_x", -10.0);
    }
    let _ = graph.connect(camera, existing_scene, 0);
    Some((existing_scene, camera, true))
}

/// Build a small, self-contained validation branch from a finished solve:
/// the solved `3D Camera` feeds a new `3D Scene`, which owns a reference cube
/// placed at the centroid of the triangulated cloud. A `Scanline Render` is
/// added so the branch can be sent to a Viewer immediately. The helper is
/// pure graph mutation so it can be regression-tested without the UI.
fn build_solve_validation_scene_edit(
    graph: &mut Graph,
    solver_id: NodeId,
    at: [f32; 2],
) -> Result<(NodeId, NodeId, NodeId, NodeId, usize), String> {
    let (json, camera_id, solver_pos) = {
        let solver = graph
            .node(solver_id)
            .ok_or_else(|| "camera tracker no longer exists".to_string())?;
        if solver.kind != NodeKind::CameraTracker3D {
            return Err("validation scene needs a 3D Camera Tracker".into());
        }
    let camera_id = solver
        .inputs
        .get(engine::tracking3d_solve::CAMERA_SLOT)
        .copied()
        .flatten()
            .filter(|id| {
                graph
                    .node(*id)
                    .map(|node| node.kind == NodeKind::Camera3D)
                    .unwrap_or(false)
            });
        (solver.t("solve_data").to_string(), camera_id, solver.pos)
    };
    if json.trim().is_empty() {
        return Err("solve once before building the validation scene".into());
    }
    let camera_id = camera_id.ok_or("connect the solved 3D Camera to CAM")?;
    let data = engine::tracking3d_export::decode_solve_data(&json)
        .ok_or_else(|| "stored solve data is unreadable".to_string())?;

    let centre = data
        .points
        .iter()
        .fold(engine::scene::Vec3::ZERO, |sum, point| {
            sum + engine::scene::Vec3::new(point.world[0], point.world[1], point.world[2])
        })
        * (1.0 / data.points.len().max(1) as f32);
    let radius = data
        .points
        .iter()
        .map(|point| {
            (engine::scene::Vec3::new(point.world[0], point.world[1], point.world[2]) - centre)
                .length()
        })
        .fold(0.0f32, f32::max);
    let scale = if radius.is_finite() && radius > 0.0 {
        (radius * 0.25).clamp(0.1, 100.0)
    } else {
        1.0
    };
    let base = if at == [0.0, 0.0] { solver_pos } else { at };

    let scene = graph.add_node_named(NodeKind::Scene3D, "Track Validation", base);
    let cube = graph.add_node_named(
        NodeKind::Model3D,
        "Track Validation Cube",
        [base[0] - 260.0, base[1] + 190.0],
    );
    if let Some(node) = graph.node_mut(cube) {
        node.set_text("model_path", "Comps/SampleCube.glb");
        node.set_f("translate_x", centre.x);
        node.set_f("translate_y", centre.y);
        node.set_f("translate_z", centre.z);
        node.set_f("scale_x", scale);
        node.set_f("scale_y", scale);
        node.set_f("scale_z", scale);
    }
    let render = graph.add_node_named(
        NodeKind::ScanlineRender,
        "Track Validation Render",
        [base[0] + 260.0, base[1]],
    );
    // 3D Scene keeps CAM at socket 0; CAMERA_SLOT is the solver's socket.
    let _ = graph.connect(camera_id, scene, 0);
    let _ = graph.connect(cube, scene, 1);
    let _ = graph.connect(scene, render, 0);
    Ok((scene, camera_id, cube, render, data.points.len()))
}

/// Read-only state of one extra Viewer pane. Pane 0 stays the editing Viewer;
/// panes 1-3 can watch any graph node without changing what the main Viewer
/// renders or how it is framed.
#[derive(Default)]
struct PaneView {
    source: Option<NodeId>,
    image: Option<Arc<Image>>,
    texture: Option<egui::TextureHandle>,
    viewer: viewer::ViewerState,
}

/// One MCP call waiting for the artist to allow or decline it. The command
/// keeps its JSON-RPC reply channel, so the model on the other end sees a
/// normal tool result either way.
struct McpConfirmation {
    command: McpCommand,
    title: String,
    message: String,
}

pub struct SlateApp {
    project: Project,
    renderer: Renderer,
    viewer: viewer::ViewerState,
    /// Independent state for the optional control-monitor window. It follows
    /// the main Viewer's picture but never changes the main Viewer's framing.
    mirror_viewer: viewer::ViewerState,
    /// One orbit state per possible pane, kept across mode switches so each
    /// 3D view has its own framing and survives a trip to the Viewer.
    viewport3ds: [viewport3d::Viewport3D; 4],
    /// Each of the possible 1/2/4 panes chooses its own content. The pane
    /// count lives in `viewport3d.layout`, which the right-click menu sets.
    pane_modes: [ViewMode; 4],
    /// Per-pane source and framing for the 1/2/4 Viewer layout. Entries are
    /// kept when the layout returns to one pane, so splitting again restores
    /// the previous choices.
    pane_views: [PaneView; 4],
    /// Scene hub pinned when the artist selected it, so clicking an object in
    /// the 3D view does not silently switch the viewport to another scene.
    pinned_scene: Option<NodeId>,
    /// Frame the scene the first time a newly selected 3D Scene hub is drawn.
    frame_pending: bool,
    graph: graphview::GraphViewState,
    /// Internal node clipboard. Like Nuke, copied nodes are not text on the
    /// system clipboard: they remember their knobs and internal wires until
    /// the next paste in this session.
    node_clipboard: Vec<Node>,
    node_tab: NodeTab,
    workspace: Workspace,
    /// Workspace restored when Ctrl/Cmd+Space exits the fullscreen viewer.
    workspace_before_fullscreen: Workspace,
    fullscreen_viewer: bool,
    /// Docked pane currently filling the main window. Detached panes use
    /// their native window's own maximized state instead.
    maximized_pane: Option<PaneKind>,
    /// Geometry is written to preferences once a drag settles, not per frame.
    pane_layout_dirty: bool,
    bottom_tab: BottomTab,
    /// Draggable pane ratios for the three alternative layouts.
    wide: AltWorkspace,
    viewer_left: AltWorkspace,
    graph_left: AltWorkspace,
    shelf: shelf::ShelfState,
    timeline: timeline::TimelineState,
    anim: anim::AnimState,
    script: ScriptState,

    texture: Option<egui::TextureHandle>,
    thumbs: HashMap<u64, egui::TextureHandle>,
    /// Thumbnails are decorative 150x92 previews. They used to be rendered
    /// with the full viewer renderer at the composition's resolution, after
    /// `renderer.clear()`, on every rebuild. On a comp with 11 FileIn nodes
    /// that cost 2.4 s on the UI thread, including 1.7 s for one 42 MB PNG —
    /// all to produce a 150x92 image that was discarded and rebuilt again.
    /// A dedicated renderer keeps those decodes out of the viewer cache and
    /// renders them at a bounded size. It is reused until the graph content
    /// actually changes.
    thumb_renderer: Renderer,
    /// Signature of the graph content used for the current thumbnails. Node
    /// positions, collapsed frames and preview folding are deliberately
    /// excluded: they change the canvas, not the pixels.
    thumb_sig: Option<String>,
    /// Global render inputs that cannot be attributed to one node. A change
    /// here clears the whole render cache; a node-local change only drops that
    /// node and its downstream chain.
    render_global_sig: Option<String>,
    /// Last serialised pixel-affecting state per node. Layout-only edits keep
    /// these signatures, so a node drag no longer re-decodes the whole comp.
    render_node_sigs: HashMap<NodeId, String>,
    /// Cached Curv/Lin button artwork for the node graph header.
    noodle_icons: Option<[egui::TextureHandle; 2]>,
    image: Option<Arc<Image>>,
    /// Optional GPU preview backend built on eframe's existing GL context.
    gpu: Option<GpuPreview>,
    /// Transient GPU frame for the current rebuild; draws directly in egui.
    gpu_frame: Option<GpuFrame>,
    /// Global preview switch. Export and tracking always stay on the CPU path.
    gpu_preview_enabled: bool,

    dirty: bool,
    /// A Viewer parameter drag edited the graph this frame. Unlike a node
    /// layout gesture, the picture must follow the pointer immediately.
    viewer_edit_pending: bool,
    /// Cached display transform plus the settings that produced it. Rebuilding
    /// an OCIO chain deep-copies its tables, so the viewer must not do it on
    /// every repaint.
    display_cache: Option<(DisplayKey, Result<engine::DisplayEncode, String>)>,
    /// Last 32 edits and their redo counterparts.
    history: EditHistory,
    /// Set while undo/redo is applying a snapshot so the frame's own restore
    /// is not recorded as a new edit.
    skip_history_commit: bool,
    hover: Option<(usize, usize, [f32; 4])>,
    status: String,
    about: bool,
    /// Application-wide settings loaded from the user's Noda preferences file.
    preferences: Preferences,
    preferences_open: bool,
    /// First-launch greeting. Clicks inside the window are ignored; clicks in
    /// the main UI dismiss it.
    welcome_open: bool,
    /// Set when the checkbox starts an update check, so the greeting stays
    /// open until that result arrives instead of closing on the same click.
    welcome_update_pending: bool,
    /// Background GitHub update check state, started from the welcome checkbox
    /// or from the persisted opt-in at startup.
    update_state: UpdateState,
    update_receiver: Option<Receiver<UpdateOutcome>>,
    update_result_open: bool,
    /// Quit confirmation shown for both File > Quit and the window close button.
    quit_confirm_open: bool,
    /// Set only after Save/Abort has authorised the actual viewport close.
    quit_confirmed: bool,
    /// Live MCP control. The server runs on a background thread; every tool
    /// call is queued back here because only the UI thread may mutate a project.
    mcp_server: Option<McpServer>,
    mcp_commands: Option<std::sync::mpsc::Receiver<McpCommand>>,
    mcp_confirm: Option<McpConfirmation>,
    mcp_status: String,
    /// Restart point for the dirty-project auto-save timer.
    last_autosave: Instant,
    /// Last persisted edit state, independent of image-cache invalidation.
    saved_edit_signature: Option<String>,
    right_tab: RightTab,
    /// Shared auto-key switch used by the inspector and viewer overlays.
    auto_key: bool,
    path: Option<PathBuf>,
    last_render_ms: f32,
    /// Per-stage timings for the last rebuild, also written to the session log.
    last_rebuild_stages: RebuildStages,
    last_view: (f32, f32, usize, engine::AlphaState),
    /// Colour settings the current texture was encoded with. A change here is a
    /// display-only change, exactly like exposure or gamma.
    last_colour: Option<engine::ocio::ColourSettings>,
    play_accum: f32,
    /// First key of a `V`/`V2` viewer-routing chord, with the time it was
    /// pressed and enough state to undo the Viewer 1 link when a digit retargets it.
    viewer_key_pending: Option<ViewerChordPending>,
    range: Option<RangeRender>,
    tracking: Option<TrackJob>,
    proxy_jobs: Vec<ProxyJob>,
    camera_solve: Option<CameraSolveJob>,
    /// Latest stage reported by a running camera solve, shown in the viewer
    /// and the Solve tab so a long computation never looks like a freeze.
    camera_solve_progress: Option<(String, usize, usize)>,
    /// ContactSheet tiles still to render, and the matching card in the
    /// viewer. Both are cleared as soon as the final cached render takes over.
    contact_sheet_build: Option<ContactSheetBuild>,
    contact_sheet_progress: Option<(String, usize, usize)>,
    sequence_prompt: Option<SequencePrompt>,
    /// Grade colour swatch currently waiting for a viewer pixel sample.
    color_picker: Option<ColorPickerTarget>,
    /// Cryptomatte node waiting for a viewer click to pick an object.
    crypto_picker: Option<NodeId>,
    /// Interaction preview scale: 1.0, 1/2, 1/4 or 1/8.
    proxy: f32,
    preview_active: bool,
    full_pending: bool,
    /// A dirty frame arrived while a node-layout gesture was active. Rebuild
    /// once the pointer is released instead of on every mouse-move frame.
    deferred_rebuild: bool,
    last_change: Instant,
    right_w: f32,
    bottom_h: f32,
    tools_w: f32,
    bottom_max: f32,
    tools_max: f32,
    splitter_rect: Option<egui::Rect>,
    dragging_splitter: bool,
    row_splitter_rect: Option<egui::Rect>,
    dragging_row: bool,
    tools_splitter_rect: Option<egui::Rect>,
    dragging_tools: bool,
}

/// Width of the draggable gutter between the two side panels.
const SPLITTER_W: f32 = 8.0;
/// Thin divider used by the alternative workspaces: just a grab line, not a
/// blank strip of dead space between panels.
const ALT_GUTTER_W: f32 = 3.0;
/// Minimum width the left (node graph) panel may shrink to.
const LEFT_MIN_W: f32 = 420.0;
/// Minimum width the right (viewer) panel may shrink to.
const RIGHT_MIN_W: f32 = 320.0;
/// Idle time before the proxy preview is replaced by a full-resolution render.
///
/// 200 ms was too short: it fired while the hand was still on the mouse, so a
/// 3.2 s full-size render landed immediately after every gesture and the app
/// appeared to freeze a second time. Wait until an artist has genuinely
/// stopped interacting before paying for full quality.
const FULL_REBUILD_DELAY: Duration = Duration::from_millis(1200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RebuildRequest {
    None,
    Deferred,
    Preview,
    Full,
}

/// Timings for the last Viewer rebuild, in milliseconds. Keeping the stages
/// separate matters: a 3 s rebuild caused by one Roto shape and a 3 s rebuild
/// caused by re-decoding eleven plates need different fixes.
#[derive(Clone, Copy, Debug, Default)]
struct RebuildStages {
    signatures: f32,
    invalidation: f32,
    render: f32,
    texture: f32,
    thumbnails: f32,
    total: f32,
}

/// Layout gestures wait for pointer release, but Viewer parameter drags are
/// direct manipulation: the downstream picture has to move with the handle.
/// A leftover full-resolution refresh still waits for the gesture to end.
fn rebuild_request(
    dirty: bool,
    deferred: bool,
    full_pending: bool,
    interacting: bool,
    elapsed: Duration,
    live_viewer_edit: bool,
) -> RebuildRequest {
    if interacting {
        if live_viewer_edit && dirty {
            RebuildRequest::Preview
        } else if dirty || deferred {
            RebuildRequest::Deferred
        } else {
            RebuildRequest::None
        }
    } else if dirty || deferred {
        RebuildRequest::Preview
    } else if full_pending && elapsed >= FULL_REBUILD_DELAY {
        RebuildRequest::Full
    } else {
        RebuildRequest::None
    }
}

/// A long gesture may postpone autosave once, but never past twice the user's
/// interval. Rebuild flags must not keep the project unsaved indefinitely.
fn autosave_busy(interacting: bool, elapsed: Duration, interval: Duration) -> bool {
    interacting && elapsed < interval.saturating_mul(2)
}

/// Number of undo steps kept in memory.
const UNDO_LIMIT: usize = 32;
/// Gap left between a selected node and a new node stacked beneath it.
const INSERTED_NODE_GAP: f32 = 50.0;
/// Horizontal gap between a FileIn and its generated Channels Managers.
const CHANNEL_MANAGER_GAP: f32 = 80.0;
const CHANNEL_MANAGER_WIDTH: f32 = 150.0;
const CHANNEL_MANAGER_HEIGHT: f32 = 34.0;
const CHANNEL_MANAGER_STEP: f32 = 44.0;
/// AOV contact sheets are inspection tools, not deliverables: three 640 px
/// columns give a 1920 px sheet with each thumbnail wider than the 630 px
/// minimum, while the height grows with the number of EXR passes.
const AOV_CONTACT_COLUMNS: usize = 3;
const AOV_CONTACT_TILE_PX: f32 = 640.0;

/// What the user picked from File › Open Recent.
enum RecentChoice {
    None,
    Open(PathBuf),
    Clear,
}

/// Body of the File › Open Recent submenu.
///
/// Split out of `menu()` so it can be driven by a headless egui context in
/// tests: the menubar itself needs a full `SlateApp`, which needs a window.
fn recent_menu_items(ui: &mut egui::Ui, recents: &[PathBuf]) -> RecentChoice {
    if recents.is_empty() {
        ui.add_enabled(
            false,
            egui::Button::new(RichText::new("No recent projects").color(theme::TEXT_FAINT)),
        );
        return RecentChoice::None;
    }
    let mut choice = RecentChoice::None;
    for path in recents {
        // A file moved or deleted since it was opened stays in the list but is
        // disabled, so the menu explains itself instead of quietly losing rows.
        let label = RichText::new(recent_label(path)).color(theme::TEXT);
        let response = ui
            .add_enabled(path.is_file(), egui::Button::new(label))
            .on_hover_text(path.display().to_string());
        if response.clicked() {
            choice = RecentChoice::Open(path.clone());
        }
    }
    ui.separator();
    if ui.button("Clear Menu").clicked() {
        choice = RecentChoice::Clear;
    }
    choice
}

/// Menu label for one Open Recent entry: the file name, qualified by its parent
/// folder so two `project.noda` files in different comps stay distinguishable.
fn recent_label(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    match path.parent().and_then(|p| p.file_name()) {
        Some(folder) => format!("{}  —  {}", name, folder.to_string_lossy()),
        None => name,
    }
}

/// One undoable project state. Viewer zoom, playhead and text focus are
/// deliberately outside history: they are navigation, not edits.
/// Serialisable view of the project fields that are undoable. `EditSnapshot`
/// used to clone the whole project merely to compute this string; doing it
/// from borrowed fields keeps pointer drags from cloning every animation key.
fn edit_signature(project: &Project, path: Option<&Path>) -> String {
    #[derive(serde::Serialize)]
    struct Signature<'a> {
        name: &'a str,
        graph: &'a Graph,
        format: &'a Format,
        render_range: &'a Option<(i32, i32)>,
        colour: &'a engine::ocio::ColourSettings,
        version: u32,
        path: &'a str,
    }

    let path = path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    serde_json::to_string(&Signature {
        name: &project.name,
        graph: &project.graph,
        format: &project.format,
        render_range: &project.render_range,
        colour: &project.colour,
        version: project.version,
        path: &path,
    })
    .unwrap_or_default()
}

/// Compute only at autosave checkpoints, not during pointer-move frames.
/// Layout edits are save-worthy even though they never invalidate the image.
fn has_unsaved_edits(project: &Project, path: Option<&Path>, saved: Option<&str>) -> bool {
    saved.map_or(true, |saved| edit_signature(project, path) != saved)
}

#[derive(Clone)]
struct EditSnapshot {
    project: Project,
    path: Option<PathBuf>,
    graph_selection: Vec<NodeId>,
}

impl EditSnapshot {
    /// Stable identity for comparing two snapshots. Selection, viewer choice
    /// and current frame are ignored so clicking around or scrubbing cannot
    /// consume an undo slot, while node/parameter/format changes can.
    fn signature(&self) -> String {
        edit_signature(&self.project, self.path.as_deref())
    }
}

/// Bounded undo/redo history plus per-gesture transaction state.
#[derive(Default)]
struct EditHistory {
    past: Vec<EditSnapshot>,
    future: Vec<EditSnapshot>,
    /// Snapshot taken when the current pointer gesture or background job began.
    open: Option<EditSnapshot>,
    /// Snapshot taken at the start of this UI frame, before any mutation.
    frame: Option<EditSnapshot>,
}

impl EditHistory {
    fn clear(&mut self) {
        self.past.clear();
        self.future.clear();
        self.open = None;
        self.frame = None;
    }

    fn begin_frame(&mut self, snapshot: EditSnapshot) {
        // Once a pointer transaction is open, its baseline is the state from
        // the first moved frame. Replacing it on every subsequent mouse-move
        // frame clones the entire project for no undo benefit.
        if self.open.is_none() {
            self.frame = Some(snapshot);
        } else {
            self.frame = None;
        }
    }

    /// Keep a single snapshot for the whole interaction. Used by asynchronous
    /// tracker analysis, which writes keys after the originating click.
    fn begin_gesture(&mut self) {
        if self.open.is_none() {
            self.open = self.frame.clone();
        }
    }

    fn cancel_frame(&mut self) {
        self.frame = None;
        self.open = None;
    }

    fn push(&mut self, snapshot: EditSnapshot) {
        self.past.push(snapshot);
        if self.past.len() > UNDO_LIMIT {
            self.past.remove(0);
        }
        self.future.clear();
    }

    /// Commit the state before the current edit. While the primary button is
    /// held, repeated frames stay inside one transaction and are not pushed
    /// until release, so a slider or node drag costs one undo step.
    fn commit(&mut self, current_signature: &str, pointer_down: bool) -> bool {
        let baseline = self.open.as_ref().or(self.frame.as_ref());
        // Once a gesture is open we already know it is one undo step. Skipping
        // the comparison avoids serialising the whole project on every
        // pointer-move frame; the release frame still commits the baseline.
        if pointer_down && self.open.is_some() {
            self.frame = None;
            return false;
        }
        let changed = baseline
            .map(|s| s.signature() != current_signature)
            .unwrap_or(false);
        if !changed {
            if !pointer_down {
                self.open = None;
            }
            self.frame = None;
            return false;
        }
        if pointer_down {
            if self.open.is_none() {
                self.open = self.frame.take();
            } else {
                self.frame = None;
            }
            return false;
        }
        let before = self.open.take().or_else(|| self.frame.take()).unwrap();
        self.push(before);
        true
    }

    fn undo(&mut self, current: EditSnapshot) -> Option<EditSnapshot> {
        self.frame = None;
        self.open = None;
        let previous = self.past.pop()?;
        if self.future.len() >= UNDO_LIMIT {
            self.future.remove(0);
        }
        self.future.push(current);
        Some(previous)
    }

    fn redo(&mut self, current: EditSnapshot) -> Option<EditSnapshot> {
        self.frame = None;
        self.open = None;
        let next = self.future.pop()?;
        if self.past.len() >= UNDO_LIMIT {
            self.past.remove(0);
        }
        self.past.push(current);
        Some(next)
    }
}

fn start_mcp_server(
    prefs: &Preferences,
) -> (
    Option<McpServer>,
    Option<std::sync::mpsc::Receiver<McpCommand>>,
    String,
) {
    if !prefs.mcp_enabled {
        return (None, None, "MCP control is off".into());
    }
    match McpServer::start(prefs.mcp_port, prefs.mcp_token.clone()) {
        Ok((server, receiver)) => (
            Some(server),
            Some(receiver),
            format!(
                "listening on 127.0.0.1:{}{}",
                prefs.mcp_port,
                if prefs.mcp_token.is_empty() {
                    ""
                } else {
                    " with bearer token"
                }
            ),
        ),
        Err(error) => (None, None, format!("MCP server failed: {error}")),
    }
}

fn send_mcp_reply(command: McpCommand, result: Result<Json, String>) {
    let text = match result {
        Ok(value) => mcp::ok(command.id, value),
        Err(message) => mcp::err(command.id, -32603, &message),
    };
    let _ = command.reply.send(text);
}

impl SlateApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        theme::install(&cc.egui_ctx);
        // Index installed faces in the background. A Text inspector used to
        // trigger the full scan on the UI thread the first time it was shown,
        // which looked like an application hang.
        crate::engine::fonts::prefetch_catalog();
        let gpu = cc.gl.clone().map(GpuPreview::new);
        let gpu_preview_enabled = gpu.as_ref().map(|g| g.available()).unwrap_or(false);
        let preferences = Preferences::load();
        // A persisted opt-in starts the check with the window, before the
        // greeting is dismissed. The checkbox in the greeting does the same
        // for a first-time visitor.
        let update_receiver = if preferences.check_updates_on_startup {
            Some(update::spawn_check())
        } else {
            None
        };
        let update_state = if update_receiver.is_some() {
            UpdateState::Checking
        } else {
            UpdateState::Idle
        };
        let (mcp_server, mcp_commands, mcp_status) = start_mcp_server(&preferences);
        SlateApp {
            project: Project::demo(),
            renderer: {
                let mut renderer = Renderer::new();
                // The viewer is at most a couple of thousand pixels wide, so
                // decoding an 8K plate at full f32 size during interaction was
                // pure cost. Export renderers keep this unset.
                renderer.set_file_decode_limit(Some(2048));
                renderer
            },
            viewport3ds: std::array::from_fn(|_| viewport3d::Viewport3D::default()),
            pane_modes: [ViewMode::Image; 4],
            pane_views: std::array::from_fn(|_| PaneView::default()),
            pinned_scene: None,
            frame_pending: false,
            viewer: viewer::ViewerState::default(),
            mirror_viewer: viewer::ViewerState::default(),
            graph: graphview::GraphViewState::default(),
            node_clipboard: Vec::new(),
            node_tab: NodeTab::Graph,
            workspace: Workspace::WideGraph,
            workspace_before_fullscreen: Workspace::WideGraph,
            fullscreen_viewer: false,
            maximized_pane: None,
            pane_layout_dirty: false,
            bottom_tab: BottomTab::Tools,
            wide: AltWorkspace::new(0.26, 0.62, 0.70),
            viewer_left: AltWorkspace::new(0.58, 0.56, 0.58),
            graph_left: AltWorkspace::new(0.40, 0.56, 0.40),
            shelf: shelf::ShelfState::default(),
            timeline: timeline::TimelineState::default(),
            anim: anim::AnimState::default(),
            script: ScriptState::default(),
            texture: None,
            thumbs: HashMap::new(),
            thumb_renderer: {
                let mut r = Renderer::new();
                // A 150x92 preview must never retain a full-resolution plate.
                r.set_file_decode_limit(Some(256));
                r
            },
            thumb_sig: None,
            render_global_sig: None,
            render_node_sigs: HashMap::new(),
            noodle_icons: None,
            image: None,
            gpu,
            gpu_frame: None,
            gpu_preview_enabled,
            dirty: true,
            viewer_edit_pending: false,
            display_cache: None,
            history: EditHistory::default(),
            skip_history_commit: false,
            hover: None,
            status: "Noda — a nodal float compositor in Rust".into(),
            about: false,
            preferences,
            preferences_open: false,
            welcome_open: true,
            welcome_update_pending: false,
            update_state,
            update_receiver,
            update_result_open: false,
            quit_confirm_open: false,
            quit_confirmed: false,
            mcp_server,
            mcp_commands,
            mcp_confirm: None,
            mcp_status,
            last_autosave: Instant::now(),
            saved_edit_signature: None,
            right_tab: RightTab::Params,
            auto_key: false,
            path: None,
            last_render_ms: 0.0,
            last_rebuild_stages: RebuildStages::default(),
            last_view: (0.0, 1.0, 0, engine::AlphaState::Premultiplied),
            last_colour: None,
            play_accum: 0.0,
            viewer_key_pending: None,
            range: None,
            tracking: None,
            proxy_jobs: Vec::new(),
            camera_solve: None,
            camera_solve_progress: None,
            contact_sheet_build: None,
            contact_sheet_progress: None,
            sequence_prompt: None,
            color_picker: None,
            crypto_picker: None,
            proxy: 0.5,
            preview_active: false,
            full_pending: false,
            deferred_rebuild: false,
            last_change: Instant::now(),
            // Set from the real window width on the first frame: one third for
            // the graph, two thirds for the viewer.
            right_w: 0.0,
            bottom_h: 300.0,
            tools_w: 380.0,
            bottom_max: 500.0,
            tools_max: 600.0,
            splitter_rect: None,
            dragging_splitter: false,
            row_splitter_rect: None,
            dragging_row: false,
            tools_splitter_rect: None,
            dragging_tools: false,
        }
    }

    /// Start the application with a project already open.
    ///
    /// Used by the command line (`noda scene.noda`), which also makes a crash
    /// during project loading reproducible without clicking through a dialog.
    pub fn new_with_project(
        cc: &eframe::CreationContext<'_>,
        path: Option<std::path::PathBuf>,
    ) -> Self {
        let mut app = Self::new(cc);
        if let Some(path) = path {
            app.load_project(&path);
        }
        app
    }

    /// Name, slot and wire a Viewer node, then point the Viewer window at it.
    fn configure_viewer_node(&mut self, id: NodeId, slot: usize, source: Option<NodeId>) {
        let name = viewer_name_for_slot(&self.project.graph, id, slot);
        if let Some(node) = self.project.graph.node_mut(id) {
            node.name = name;
            if let Some(p) = node.param_mut("slot") {
                p.value = Value::Int(slot as i32);
            }
        }
        if let Some(src) = source.filter(|s| *s != id) {
            if self.project.graph.node(src).is_some() {
                let _ = self.project.graph.connect(src, id, 0);
            }
        }
        self.project.viewer = Some(id);
    }

    /// A fresh Viewer node starts on whatever the current Viewer is showing,
    /// so adding a slot gives an immediate result to inspect while editing.
    fn finish_added_node(&mut self, id: NodeId, kind: NodeKind, _source: Option<NodeId>) {
        if kind == NodeKind::Viewer {
            let slot = next_free_viewer_slot(&self.project.graph, Some(id));
            let source = self.viewer_content_source();
            self.configure_viewer_node(id, slot, source);
        }
    }

    /// Wrap a set of nodes in a resizable Backdrop. The frame picks up their
    /// bounding box plus a margin; moving the frame later moves every node
    /// whose centre is inside it.
    fn add_backdrop(&mut self, ids: Vec<NodeId>) {
        let mut status = String::new();
        let invalidate = add_backdrop_edit(
            &mut self.project,
            &mut self.graph.selection,
            ids,
            &mut status,
        );
        if !status.is_empty() {
            self.status = status;
        }
        if invalidate {
            self.dirty = true;
        }
    }

    /// Close a Backdrop into a group tile, or open it again.
    ///
    /// Closing freezes the nodes the frame currently holds: membership is a
    /// snapshot, not a live hit test, so a group cannot gain or lose nodes
    /// while it is being dragged around as a single tile. The frame's position
    /// and size parameters are untouched, so reopening restores it exactly.
    fn set_backdrop_collapsed(&mut self, id: NodeId, collapsed: bool) {
        let mut status = String::new();
        let invalidate = set_backdrop_collapsed_edit(
            &mut self.project,
            &mut self.graph.selection,
            id,
            collapsed,
            &mut status,
        );
        if !status.is_empty() {
            self.status = status;
        }
        if invalidate {
            self.dirty = true;
        }
    }

    /// Fold a source node's thumbnail away. No image is discarded and no input
    /// is touched, so a closed File In keeps rendering exactly as before; the
    /// only saving is the thumbnail upload and the taller graph box.
    fn set_preview_collapsed(&mut self, id: NodeId, collapsed: bool) {
        let mut status = String::new();
        let invalidate = set_preview_collapsed_edit(&mut self.project, id, collapsed, &mut status);
        if !status.is_empty() {
            self.status = status;
        }
        if invalidate {
            self.dirty = true;
        }
    }

    /// Numpad 1-9: switch to that Viewer node, or create one from the current
    /// selection when the slot is still empty.
    fn activate_viewer_slot(&mut self, slot: usize) {
        if let Some(id) = find_viewer_for_slot(&self.project.graph, slot, None) {
            self.project.viewer = Some(id);
            self.status = format!(
                "viewer {} -> {}",
                slot,
                self.project.node_name(Some(id))
            );
            self.dirty = true;
            return;
        }
        let Some(source) = self.project.selected.or_else(|| self.viewer_content_source()) else {
            self.status = format!("select a node to feed viewer {}", slot);
            return;
        };
        if self.project.graph.node(source).is_none() {
            self.status = format!("select a node to feed viewer {}", slot);
            return;
        }
        let pos = self
            .project
            .graph
            .node(source)
            .map(|n| [n.pos[0], n.pos[1] + 140.0])
            .unwrap_or([0.0, 0.0]);
        let id = self.project.graph.add_node(NodeKind::Viewer, pos);
        self.configure_viewer_node(id, slot, Some(source));
        self.status = format!(
            "viewer {} -> {} from {}",
            slot,
            self.project.node_name(Some(id)),
            self.project.node_name(Some(source))
        );
        self.dirty = true;
    }

    /// The node a newly created tool should hang off, captured before the new
    /// node becomes the selection.
    fn selected_source(&self) -> Option<NodeId> {
        self.project
            .selected
            .filter(|id| self.project.graph.node(*id).is_some())
    }

    /// Only Viewer nodes are displayed. Selection and tool creation never
    /// change this; numpad slots and the node's send button do.
    fn active_viewer(&self) -> Option<u64> {
        if let Some(id) = self.project.viewer {
            if self
                .project
                .graph
                .node(id)
                .is_some_and(|n| n.kind == NodeKind::Viewer)
            {
                return Some(id);
            }
        }
        self.project
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Viewer)
            .map(|n| n.id)
    }

    /// Pixels currently feeding the viewer, used when creating another Viewer
    /// so it shows the same result rather than the Viewer node itself.
    fn viewer_content_source(&self) -> Option<NodeId> {
        let id = self.active_viewer()?;
        let node = self.project.graph.node(id)?;
        if node.kind == NodeKind::Viewer {
            node.inputs.first().copied().flatten()
        } else {
            Some(id)
        }
    }

    /// Explicitly send a node's output to the Viewer node on screen.
    fn send_node_to_viewer(&mut self, id: NodeId) {        let Some(node) = self.project.graph.node(id) else {
            return;
        };
        if !node.kind.can_send_to_viewer() {
            self.status = "File Out cannot be sent to the viewer".into();
            return;
        }
        if node.kind == NodeKind::Viewer {
            self.project.viewer = Some(id);
            self.status = format!("viewer -> {}", self.project.node_name(Some(id)));
            self.dirty = true;
            return;
        }
        // Trackers expose their input's coordinates, so their viewer content
        // is the footage they analyse rather than the key spline.
        let source = viewer_target(&self.project.graph, id);
        let viewer = match self.active_viewer() {
            Some(viewer) => viewer,
            None => self.project.ensure_viewer(),
        };
        match self.project.graph.connect(source, viewer, 0) {
            Ok(_) => {
                self.project.viewer = Some(viewer);
                self.status = format!(
                    "{} -> {}",
                    self.project.node_name(Some(source)),
                    self.project.node_name(Some(viewer))
                );
                self.dirty = true;
            }
            Err(e) => self.status = e,
        }
    }

    /// Wire one node to a numbered Viewer slot, creating that Viewer if it does
    /// not exist yet. This is the action behind `V` (slot 1) and `V2`…`V9`.
    fn connect_node_to_viewer_slot(&mut self, id: NodeId, slot: usize) -> bool {
        let Some(node) = self.project.graph.node(id) else {
            return false;
        };
        if node.kind == NodeKind::Viewer {
            self.project.viewer = Some(id);
            self.status = format!("viewer -> {}", self.project.node_name(Some(id)));
            self.dirty = true;
            return true;
        }
        if !node.kind.can_send_to_viewer() {
            self.status = "File Out cannot be sent to the viewer".into();
            return false;
        }
        // Trackers expose their input's coordinates, so their viewer content
        // is the footage they analyse rather than the key spline.
        let source = viewer_target(&self.project.graph, id);
        if let Some(viewer) = find_viewer_for_slot(&self.project.graph, slot, None) {
            return match self.project.graph.connect(source, viewer, 0) {
                Ok(_) => {
                    self.project.viewer = Some(viewer);
                    self.status = format!(
                        "{} -> {}",
                        self.project.node_name(Some(source)),
                        self.project.node_name(Some(viewer))
                    );
                    self.dirty = true;
                    true
                }
                Err(e) => {
                    self.status = e;
                    false
                }
            };
        }
        let pos = self
            .project
            .graph
            .node(source)
            .map(|n| [n.pos[0], n.pos[1] + 140.0])
            .unwrap_or([0.0, 0.0]);
        let viewer = self.project.graph.add_node(NodeKind::Viewer, pos);
        self.configure_viewer_node(viewer, slot, Some(source));
        self.status = format!(
            "viewer {} -> {} from {}",
            slot,
            self.project.node_name(Some(viewer)),
            self.project.node_name(Some(source))
        );
        self.dirty = true;
        true
    }

    /// Undo the immediate Viewer 1 link made by plain `V` when a following
    /// digit retargets the chord. A Viewer 1 created only for that keypress is
    /// removed; an existing one gets its previous A input back.
    fn retract_viewer_chord(&mut self, pending: &ViewerChordPending) {
        let Some(viewer) = pending.viewer1 else {
            return;
        };
        if self.project.graph.node(viewer).is_none() {
            return;
        }
        if pending.viewer1_created {
            self.project.graph.remove_node(viewer);
            if self.project.viewer == Some(viewer) {
                self.project.viewer = self
                    .project
                    .graph
                    .nodes
                    .iter()
                    .find(|n| n.kind == NodeKind::Viewer)
                    .map(|n| n.id);
            }
        } else if let Some(node) = self.project.graph.node_mut(viewer) {
            if let Some(slot) = node.inputs.first_mut() {
                *slot = pending.viewer1_previous_input;
            }
        }
    }

    /// `V` connects the selected node to Viewer 1; `V2`…`V9` connect it to the
    /// Viewer with that number, creating the slot when it is still empty.
    fn send_selected_to_viewer_slot(&mut self, slot: usize) -> Option<NodeId> {
        let Some(id) = self.project.selected else {
            self.status = format!("select a node to send to viewer {}", slot);
            return None;
        };
        self.connect_node_to_viewer_slot(id, slot).then_some(id)
    }

    fn new_project(&mut self) {
        self.project = Project::default();
        self.project.ensure_viewer();
        self.anim.reset_clip_view();
        self.path = None;
        self.saved_edit_signature = None;
        self.last_autosave = Instant::now();
        self.graph.needs_fit = true;
        self.graph.selection.clear();
        for viewport in &mut self.viewport3ds {
            viewport.clear_solve_points();
        }
        self.camera_solve_progress = None;
        self.contact_sheet_build = None;
        self.contact_sheet_progress = None;
        self.status = "new project".into();
        self.dirty = true;
    }

    /// Logical dimensions of the active viewer. Proxy renders are smaller than
    /// the final frames at every node now — including FileIn — so the same
    /// division restores the intrinsic size of footage and the project format
    /// of generated images alike. Oversized stills decoded at an interaction
    /// cap report their native header size instead.
    fn viewer_full_size(&self) -> [usize; 2] {
        let fmt = [
            self.project.format.width as usize,
            self.project.format.height as usize,
        ];
        if let Some(view) = self.active_viewer() {
            if let Some(file) = upstream_file_in(&self.project.graph, view) {
                if let Some(node) = self.project.graph.node(file) {
                    let path = engine::file_in_path(node, self.project.current_frame);
                    if let Some(size) = self.renderer.source_size(&path) {
                        return [size.0, size.1];
                    }
                }
            }
        }
        if let Some(img) = self.image.as_ref() {
            let s = if self.preview_active { self.proxy } else { 1.0 };
            return [
                ((img.w as f32 / s).round() as usize).max(1),
                ((img.h as f32 / s).round() as usize).max(1),
            ];
        }
        fmt
    }

    /// Logical size of one extra pane, derived from its own render so a node
    /// with a different format is not stretched to the main Viewer's aspect.
    fn pane_full_size(&self, pane: usize) -> [usize; 2] {
        if let Some(img) = self.pane_views[pane].image.as_ref() {
            let s = if self.preview_active { self.proxy } else { 1.0 };
            return [
                ((img.w as f32 / s).round() as usize).max(1),
                ((img.h as f32 / s).round() as usize).max(1),
            ];
        }
        self.viewer_full_size()
    }

    /// Node ids whose upstream chains must be signed for the current pane
    /// layout. Pane 0 is the editing Viewer and is already covered by `view`;
    /// only independently sourced panes need adding here.
    fn pane_source_ids(&self) -> Vec<NodeId> {
        let active = self.active_viewer();
        let count = self.viewport3ds[0].layout.count();
        (1..count)
            .filter_map(|pane| self.pane_views[pane].source)
            .filter(|id| self.project.graph.node(*id).is_some())
            .filter(|id| Some(*id) != active)
            .collect()
    }

    /// Point one extra pane at a graph node. `None` follows the main Viewer.
    /// Framing resets on a source change so the new picture starts fitted.
    fn set_pane_source(&mut self, pane: usize, source: Option<NodeId>) {
        if pane == 0 || pane >= self.pane_views.len() {
            return;
        }
        if self.pane_views[pane].source == source {
            return;
        }
        self.pane_views[pane].source = source;
        self.pane_views[pane].viewer = viewer::ViewerState::default();
        self.dirty = true;
    }

    /// Display-encode one extra pane's render into its own GPU texture.
    fn encode_pane_texture(&mut self, ctx: &egui::Context, pane: usize, img: &Image) {
        let (e, _, c, _) = self.viewer.display_params();
        let encode = self.display_encode();
        let data = img.to_rgba8_display(e, c, &encode);
        let ci = egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &data);
        match &mut self.pane_views[pane].texture {
            Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
            None => {
                self.pane_views[pane].texture = Some(
                    ctx.load_texture(format!("viewer-pane-{pane}"), ci, egui::TextureOptions::LINEAR),
                );
            }
        }
    }

    /// IDs targeted by selection-based commands: marquee selection first,
    /// falling back to the single inspector selection.
    fn selected_ids(&self) -> Vec<NodeId> {
        if self.graph.selection.is_empty() {
            self.project.selected.into_iter().collect()
        } else {
            self.graph.selection.clone()
        }
    }

    /// Re-encode the current image for display. Display-only changes (exposure,
    /// gamma, channel, colour management) use this instead of re-running the
    /// whole graph.
    fn refresh_texture(&mut self, ctx: &egui::Context) {
        let image = self.image.clone();
        if let Some(img) = image {
            let (e, _, c, _) = self.viewer.display_params();
            let encode = self.display_encode();
            let data = img.to_rgba8_display(e, c, &encode);
            let ci = egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &data);
            match &mut self.texture {
                Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
                None => {
                    self.texture =
                        Some(ctx.load_texture("viewer", ci, egui::TextureOptions::LINEAR))
                }
            }
        }
    }

    /// Settings that decide how the viewer encodes its image. Used to know when
    /// the cached transform has to be rebuilt.
    fn display_key(&self) -> DisplayKey {
        (self.project.colour.clone(), self.viewer.display_params())
    }

    /// Resolve and cache the display transform. An OCIO failure is kept in the
    /// cache rather than retried every frame; the viewer falls back to the gamma
    /// path and Project Settings reports the reason.
    fn ensure_display(&mut self) {
        let key = self.display_key();
        if self.display_cache.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        let gamma = key.1 .1;
        let resolved = match self.project.colour.display_processor() {
            Ok(Some(p)) => Ok(engine::DisplayEncode::Ocio(p)),
            Ok(None) => Ok(engine::DisplayEncode::Gamma(gamma)),
            Err(e) => Err(e),
        };
        self.display_cache = Some((key, resolved));
    }

    fn display_encode(&mut self) -> engine::DisplayEncode {
        self.ensure_display();
        match self.display_cache.as_ref() {
            Some((_, Ok(encode))) => encode.clone(),
            _ => engine::DisplayEncode::Gamma(self.viewer.display_params().1),
        }
    }

    /// True when the picture is encoded by OpenColorIO rather than by the
    /// built-in sRGB curve.
    fn ocio_display_active(&mut self) -> bool {
        matches!(self.display_encode(), engine::DisplayEncode::Ocio(_))
    }

    /// Why colour management is not doing what the comp asks for, if anything.
    fn colour_error(&mut self) -> Option<String> {
        self.ensure_display();
        match self.display_cache.as_ref() {
            Some((_, Err(e))) => Some(e.clone()),
            _ => None,
        }
    }

    /// Render one tile of a ContactSheet feeding the viewer and return the
    /// sheet assembled from the tiles rendered so far.
    ///
    /// A sheet of two tiles or more is built a tile per rebuild frame: sources
    /// land in the renderer cache as they go, so the last full render is cheap
    /// and the viewer can show the sheet filling up with a live progress card
    /// instead of freezing for the whole multi-second render.
    fn advance_contact_sheet(
        &mut self,
        ctx: &egui::Context,
        view: Option<NodeId>,
        frame: i32,
        fmt: &Format,
        scale: f32,
        signature: &str,
    ) -> Option<Arc<Image>> {
        let g = &self.project.graph;
        let Some((id, name)) = contact_sheet_view_node(g, view) else {
            self.contact_sheet_build = None;
            self.contact_sheet_progress = None;
            return None;
        };
        let fmt_dims = [fmt.width, fmt.height];
        let same_job = self.contact_sheet_build.as_ref().is_some_and(|b| {
            b.node == id && b.frame == frame && b.fmt == fmt_dims && b.signature == signature
        });
        if !same_job {
            let node = crate::script::eval_node(g.node(id).unwrap(), g, fmt, frame as f32);
            let plan = engine::contact_sheet_tiles(&node, frame, g);
            // A single tile never blocks long enough to need a build.
            if plan.len() < 2 {
                self.contact_sheet_build = None;
                self.contact_sheet_progress = None;
                return None;
            }
            self.contact_sheet_build = Some(ContactSheetBuild {
                node: id,
                frame,
                scale,
                fmt: fmt_dims,
                signature: signature.to_string(),
                plan,
                tiles: Vec::new(),
                labels: Vec::new(),
                next: 0,
            });
        }
        let (source, tile_frame, label) = {
            let build = self.contact_sheet_build.as_ref().unwrap();
            if build.next >= build.plan.len() {
                self.contact_sheet_build = None;
                self.contact_sheet_progress = None;
                return None;
            }
            build.plan[build.next].clone()
        };
        if let Ok(Some(img)) = render_guarded(&mut self.renderer, g, source, tile_frame, fmt) {
            let build = self.contact_sheet_build.as_mut().unwrap();
            build.tiles.push((*img).clone());
            build.labels.push(label);
        }
        let build = self.contact_sheet_build.as_mut().unwrap();
        build.next += 1;
        let done = build.next;
        let total = build.plan.len();
        if done >= total {
            // All sources are cached now: let the normal render supply the
            // final image, with masks and strength applied as usual.
            self.contact_sheet_build = None;
            self.contact_sheet_progress = None;
            return None;
        }
        self.contact_sheet_progress = Some((name, done, total));
        ctx.request_repaint();
        let node = crate::script::eval_node(g.node(id).unwrap(), g, fmt, frame as f32);
        Some(Arc::new(engine::contact_sheet_finish(
            &node, &build.tiles, &build.labels,
        )))
    }

    fn rebuild(&mut self, ctx: &egui::Context, scale: f32) {
        let t0 = Instant::now();
        let mut stages = RebuildStages::default();
        // GpuPreview textures are transient: they belong to this rebuild only.
        self.gpu_frame = None;
        let view = self.active_viewer();
        // Clear only what can have changed. The old code called
        // `renderer.clear()` here for every edit, which discarded every decoded
        // plate in the comp: one slider tick re-read all footage and looked
        // like a freeze. Only nodes that can reach the active Viewer are
        // signed: a 3D Card translation on a disconnected 3D branch must not
        // serialise the Roto shape table or invalidate the 2D image.
        let sig_t = Instant::now();
        let pane_sources = self.pane_source_ids();
        let (global_sig, node_sigs) = render_signatures(&self.project, view, &pane_sources);
        stages.signatures = sig_t.elapsed().as_secs_f32() * 1000.0;
        let invalidation_t = Instant::now();
        if self.render_global_sig.as_deref() != Some(global_sig.as_str()) {
            self.renderer.clear();
        } else {
            let mut changed: Vec<NodeId> = node_sigs
                .iter()
                .filter_map(|(id, sig)| {
                    (self.render_node_sigs.get(id).map(String::as_str) != Some(sig.as_str()))
                        .then_some(*id)
                })
                .collect();
            // Deleted nodes must drop their own cached image even though no
            // current node signature mentions them any more.
            changed.extend(
                self.render_node_sigs
                    .keys()
                    .filter(|id| !node_sigs.contains_key(*id))
                    .copied(),
            );
            for id in changed {
                self.renderer.invalidate_from(&self.project.graph, id);
            }
        }
        stages.invalidation = invalidation_t.elapsed().as_secs_f32() * 1000.0;
        self.render_global_sig = Some(global_sig);
        self.render_node_sigs = node_sigs;
        self.renderer.set_preview_scale(scale);
        // ColourSpace nodes in OCIO mode convert through the composition's
        // config, so install it before anything is rendered.
        self.renderer
            .set_colour_config(self.project.colour.config().ok());
        let frame = self.project.current_frame;
        let fmt = scaled_format(&self.project.format, scale);
        crash::trace(format!(
            "render viewer {:?} frame {} scale {:.2}",
            view, frame, scale
        ));
        let compare = view
            .and_then(|id| self.project.graph.node(id))
            .filter(|n| n.kind == NodeKind::Viewer && n.b("compare"))
            .map(|n| {
                (
                    n.inputs.first().copied().flatten(),
                    n.inputs.get(1).copied().flatten(),
                    n.f("wipe"),
                )
            });
        let mut render_error = None;
        let render_t = Instant::now();
        let render_sig = self.render_global_sig.clone().unwrap_or_default();
        let contact_partial = if compare.is_none() {
            self.advance_contact_sheet(ctx, view, frame, &fmt, scale, &render_sig)
        } else {
            None
        };
        self.image = if let Some(partial) = contact_partial {
            Some(partial)
        } else if let Some((a, b, wipe)) = compare {
            let mut render = |id: NodeId| -> Option<Arc<Image>> {
                match render_guarded(&mut self.renderer, &self.project.graph, id, frame, &fmt) {
                    Ok(image) => image,
                    Err(e) => {
                        render_error = Some(format!("render failed: {}", e));
                        None
                    }
                }
            };
            let a_image = a.and_then(&mut render);
            let b_image = b.and_then(&mut render);
            match (a_image, b_image) {
                (Some(a), Some(b)) => Some(Arc::new(engine::ops::wipe_compare(&a, &b, wipe))),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            }
        } else {
            match view.map(|id| {
                render_guarded(&mut self.renderer, &self.project.graph, id, frame, &fmt)
            }) {
                Some(Ok(image)) => image,
                Some(Err(e)) => {
                    render_error = Some(format!("viewer render failed: {}", e));
                    None
                }
                None => None,
            }
        };
        self.viewer.alpha_state = self
            .image
            .as_ref()
            .map_or(engine::AlphaState::Premultiplied, |img| img.alpha_state);
        stages.render = render_t.elapsed().as_secs_f32() * 1000.0;
        if let Some(error) = render_error {
            // `render_guarded` already reset the renderer's transient state.
            self.status = error;
        }
        if let Some(error) = self.renderer.take_last_expression_error() {
            self.status = error;
        }
        self.migrate_edit_space_points();
        self.preview_active = scale < 1.0;

        // Preview-only GPU chain. The CPU image above remains canonical for
        // pixel probing, overlays, export, tracking and OFX. When the GPU
        // succeeds we skip the per-frame `to_rgba8` + egui texture upload and
        // draw the float texture with a display shader instead.
        //
        // The GPU display shader is a fixed sRGB curve, so an OpenColorIO view
        // cannot be evaluated there. Colour-managed comps therefore use the CPU
        // display path: correctness first, and the float chain is still cached
        // by the renderer.
        let ocio_display = self.ocio_display_active();
        if self.gpu_preview_enabled && !ocio_display {
            if let (Some(gpu), Some(id)) = (self.gpu.as_mut(), view) {
                self.gpu_frame = gpu.render(
                    &mut self.renderer,
                    &self.project.graph,
                    id,
                    frame,
                    &fmt,
                );
            }
        } else {
            self.gpu_frame = None;
        }
        let tracker_selected = self
            .project
            .selected
            .and_then(|id| self.project.graph.node(id))
            .map(|n| matches!(n.kind, NodeKind::Tracking2D | NodeKind::PlanarTracker))
            .unwrap_or(false);
        // Tracker zoom still uses the CPU texture, and CPU fallback needs it
        // for display. The control-monitor window also keeps a CPU copy in
        // sync so it can draw the same picture even when the GPU path is used
        // in the editing Viewer.
        let texture_t = Instant::now();
        if self.gpu_frame.is_none() || tracker_selected || self.duplicate_viewer_open() {
            self.refresh_texture(ctx);
        }
        stages.texture = texture_t.elapsed().as_secs_f32() * 1000.0;

        // Extra panes of the 1/2/4 layout watch their own node. The main
        // `image` stays the editing Viewer, so pixel probing, overlays and
        // export are untouched. Node results are shared through the renderer
        // cache; only display encoding and framing are per pane.
        let pane_count = self.viewport3ds[0].layout.count();
        for pane in 1..pane_count {
            let source = self.pane_views[pane]
                .source
                .filter(|id| self.project.graph.node(*id).is_some())
                .or(view);
            let Some(source) = source else { continue };
            let img = if Some(source) == view {
                self.image.clone()
            } else {
                match render_guarded(&mut self.renderer, &self.project.graph, source, frame, &fmt) {
                    Ok(img) => img,
                    Err(e) => {
                        self.status = format!("viewer pane render failed: {e}");
                        None
                    }
                }
            };
            let changed = self.pane_views[pane].texture.is_none()
                || match (&self.pane_views[pane].image, &img) {
                    (Some(old), Some(new)) => !Arc::ptr_eq(old, new),
                    (None, None) => false,
                    _ => true,
                };
            if changed {
                if let Some(new) = &img {
                    self.encode_pane_texture(ctx, pane, new);
                } else {
                    self.pane_views[pane].texture = None;
                }
                self.pane_views[pane].image = img;
            }
        }

        // Thumbnails are cheap only when they are not rebuilt. A drag used to
        // clear every handle, re-render every source node into the viewer's
        // cache, then upload all of them again — 580 ms in proxy and 2.5 s at
        // full size on the reference comp. Compare a signature that excludes
        // layout-only changes and reuse the existing egui textures when the
        // pixels cannot have changed.
        // Thumbnails have their own fixed resolution. Signing them with the
        // viewer's proxy format made every 0.5 -> 1.0 transition re-decode all
        // plates even though the thumbnail pixels could not change.
        let thumbnails_t = Instant::now();
        let thumb_fmt = Format {
            width: 320,
            height: 196,
            ..self.project.format.clone()
        };
        let sig = thumbnail_signature(
            &self.project.graph,
            frame,
            &thumb_fmt,
            &self.project.colour,
        );
        if self.thumb_sig.as_deref() != Some(sig.as_str()) {
            self.thumb_sig = Some(sig);
            self.thumbs.clear();
            self.thumb_renderer.clear();
            self.thumb_renderer
                .set_colour_config(self.project.colour.config().ok());
            // Thumbnails are 150x92 decoration. Render them at a fixed small
            // size, independent of the viewer's proxy scale, so the cost does
            // not grow with the composition format.
            self.thumb_renderer.set_preview_scale(1.0);
            let mut failed_preview = None;
            for n in &self.project.graph.nodes {
                if !n.kind.shows_source_thumbnail() || n.preview_collapsed {
                    continue;
                }
                // A thumbnail is decorative. If one node panics it must not
                // close the session; the report names the node and the rest
                // keeps going.
                let rendered = render_guarded(
                    &mut self.thumb_renderer,
                    &self.project.graph,
                    n.id,
                    frame,
                    &thumb_fmt,
                );
                let img = match rendered {
                    Ok(Some(img)) => img,
                    Ok(None) => continue,
                    Err(e) => {
                        failed_preview = Some(format!("{} could not be previewed: {}", n.name, e));
                        continue;
                    }
                };
                let small = img.resized(150, 92);
                let data = small.to_rgba8(0.0, 1.0, 0);
                let ci = egui::ColorImage::from_rgba_unmultiplied([small.w, small.h], &data);
                let t = ctx.load_texture(
                    format!("thumb{}", n.id),
                    ci,
                    egui::TextureOptions::LINEAR,
                );
                self.thumbs.insert(n.id, t);
            }
            if let Some(message) = failed_preview {
                self.status = message;
            }
        }
        stages.thumbnails = thumbnails_t.elapsed().as_secs_f32() * 1000.0;
        stages.total = t0.elapsed().as_secs_f32() * 1000.0;
        self.last_render_ms = stages.total;
        self.last_rebuild_stages = stages;
        crash::trace(format!(
            "rebuild stages ms sig={:.2} invalidate={:.2} render={:.2} texture={:.2} thumbs={:.2} total={:.2}",
            stages.signatures,
            stages.invalidation,
            stages.render,
            stages.texture,
            stages.thumbnails,
            stages.total
        ));
        // The texture just encoded with the current settings, so record them and
        // save the next frame a redundant re-encode.
        self.last_view = self.viewer.display_params();
        self.last_colour = Some(self.project.colour.clone());
    }

    fn snapshot(&self) -> EditSnapshot {
        EditSnapshot {
            project: self.project.clone(),
            path: self.path.clone(),
            graph_selection: self.graph.selection.clone(),
        }
    }

    fn restore_snapshot(&mut self, snapshot: EditSnapshot) {
        // The playhead is navigation: keep the frame the user is looking at
        // even when the edit was made at a different time.
        let current_frame = self.project.current_frame;
        self.project = snapshot.project;
        self.project.current_frame = current_frame;
        self.path = snapshot.path;
        self.graph.selection = snapshot.graph_selection;
        self.color_picker = None;
        self.crypto_picker = None;
        self.sequence_prompt = None;
        self.renderer.clear();
        self.dirty = true;
        self.last_change = Instant::now();
    }

    fn undo(&mut self) {
        let current = self.snapshot();
        if let Some(previous) = self.history.undo(current) {
            let remaining = self.history.past.len();
            self.restore_snapshot(previous);
            self.skip_history_commit = true;
            self.status = format!("undo · {} step(s) left", remaining);
        } else {
            self.status = "nothing to undo".into();
        }
    }

    fn redo(&mut self) {
        let current = self.snapshot();
        if let Some(next) = self.history.redo(current) {
            let remaining = self.history.future.len();
            self.restore_snapshot(next);
            self.skip_history_commit = true;
            self.status = format!("redo · {} step(s) left", remaining);
        } else {
            self.status = "nothing to redo".into();
        }
    }

    fn finish_history(&mut self, ctx: &egui::Context) {
        if self.skip_history_commit {
            self.history.cancel_frame();
            self.skip_history_commit = false;
            return;
        }
        if self.history.frame.is_none() && self.history.open.is_none() {
            return;
        }
        // Tracker progress streams keyframes over several frames. Keep the
        // click-time transaction open until the worker is gone, otherwise the
        // first analysed frame would become its own undo step.
        if self.tracking.is_some() || self.camera_solve.is_some() {
            self.history.frame = None;
            return;
        }
        let pointer_down = ctx.input(|i| i.pointer.primary_down());
        // With a transaction already open the whole gesture is one undo step.
        // Serialising the project here just to throw the signature away was
        // the other half of the per-frame drag cost; only the release frame
        // compares against the baseline.
        if pointer_down && self.history.open.is_some() {
            self.history.frame = None;
            return;
        }
        let current = edit_signature(&self.project, self.path.as_deref());
        self.history.commit(&current, pointer_down);
    }

    /// Which target owns the plain `F` shortcut. The animation editors expose
    /// their whole panel as the hover region, so the active tab — not a second
    /// hover test — decides whether the keys are framed with the dope-sheet or
    /// the curve-plot rectangle. Previously the curve tab always took the
    /// dope-sheet branch, whose plot rect is `NOTHING` outside that tab, so
    /// the keys were framed against an 80 px fallback and stayed cramped.
    fn frame_key_target(
        f_pressed: bool,
        hover: Option<Pos2>,
        timeline_rect: Rect,
        dope_rect: Rect,
        curve_rect: Rect,
    ) -> FrameKeyTarget {
        if !f_pressed {
            return FrameKeyTarget::None;
        }
        let Some(hover) = hover else {
            return FrameKeyTarget::None;
        };
        if timeline_rect.contains(hover) {
            FrameKeyTarget::Timeline
        } else if dope_rect.contains(hover) {
            FrameKeyTarget::DopeSheet
        } else if curve_rect.contains(hover) {
            FrameKeyTarget::CurveEditor
        } else {
            FrameKeyTarget::None
        }
    }

    /// Tab opens the graph tool menu even when a top menu button still owns
    /// keyboard focus. The point comes from the live pointer and the graph's
    /// last canvas rect, both of which are available before the menu bar is
    /// drawn. Text editors inside the graph keep their own Tab behaviour.
    fn graph_tab_menu_point(
        hover: Option<Pos2>,
        graph: &graphview::GraphViewState,
    ) -> Option<Pos2> {
        let at = hover.filter(|p| graph.canvas.contains(*p))?;
        if graph.is_text_entry_active() {
            return None;
        }
        Some(at)
    }

    fn shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        // Consume before the menu bar so menu-to-menu Tab navigation cannot
        // swallow the shortcut. Focus is surrendered explicitly because egui
        // keeps the last menu button focused after its popup closes.
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
            let hover = ctx.input(|i| i.pointer.hover_pos());
            if let Some(at) = Self::graph_tab_menu_point(hover, &self.graph) {
                if let Some(focused) = ctx.memory(|m| m.focused()) {
                    ctx.memory_mut(|m| m.surrender_focus(focused));
                }
                graphview::open_add_tool_menu(&mut self.graph, at);
            }
        }
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let timeline_rect = self.timeline.panel_rect;
        let curve_editor_visible = curve_editor_is_visible(
            self.fullscreen_viewer,
            self.workspace,
            self.anim.tab,
            self.node_tab,
            self.bottom_tab,
        );
        let curve_rect = if curve_editor_visible {
            self.anim.curve_editor_rect
        } else {
            egui::Rect::NOTHING
        };
        let dope_sheet_visible = dope_sheet_is_visible(
            self.fullscreen_viewer,
            self.workspace,
            self.anim.tab,
            self.node_tab,
            self.bottom_tab,
        );
        let dope_rect = if dope_sheet_visible {
            self.anim.dope_sheet_rect
        } else {
            egui::Rect::NOTHING
        };
        let (
            del,
            fullscreen_viewer,
            space,
            save,
            open,
            new,
            toggle_anim,
            set_key,
            previous_key,
            frame_selection,
            frame_timeline,
            frame_timeline_keys,
            frame_curve_selection,
            select_all_anim_keys,
            toggle_project_settings,
            create_node,
            swap_fg_bg,
            viewer_keys,
            undo,
            redo,
            copy_nodes,
            paste_nodes,
            create_instance,
            plain_viewer_key,
        ) = ctx.input(|i| {
            let modifier = i.modifiers.command || i.modifiers.ctrl;
            let alt = i.modifiers.alt;
            let space_pressed = i.key_pressed(egui::Key::Space);
            let a_pressed = i.key_pressed(egui::Key::A);
            let anim_hover = i.pointer.hover_pos().map_or(false, |p| {
                curve_rect.contains(p) || dope_rect.contains(p)
            });
            let frame_target = Self::frame_key_target(
                i.key_pressed(egui::Key::F),
                i.pointer.hover_pos(),
                timeline_rect,
                dope_rect,
                curve_rect,
            );
            let select_all_anim_keys = a_pressed
                && !modifier
                && !alt
                && !i.modifiers.shift
                && anim_hover;
            (
                i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
                fullscreen_viewer_shortcut(modifier, alt, space_pressed),
                playback_shortcut(modifier, alt, space_pressed),
                i.modifiers.command && i.key_pressed(egui::Key::S),
                i.modifiers.command && i.key_pressed(egui::Key::O),
                i.modifiers.command && i.key_pressed(egui::Key::N),
                a_pressed && !select_all_anim_keys,
                i.key_pressed(egui::Key::K) && !modifier && !alt && !i.modifiers.shift,
                i.key_pressed(egui::Key::K) && i.modifiers.shift && !modifier && !alt,
                i.key_pressed(egui::Key::F),
                frame_target == FrameKeyTarget::Timeline,
                // F over either animation editor frames its selected keys in
                // that editor's own plot; it must not fall through to fitting
                // the Node Graph or reuse the other tab's (empty) plot rect.
                frame_target == FrameKeyTarget::DopeSheet,
                frame_target == FrameKeyTarget::CurveEditor,
                select_all_anim_keys,
                bypass_shortcut(i),
                plain_create_node_kind(i),
                !modifier
                    && !i.modifiers.alt
                    && i.modifiers.shift
                    && i.key_pressed(egui::Key::X),
                {
                    let mut keys = [false; 9];
                    for (k, key) in keys.iter_mut().enumerate() {
                        *key = i.key_pressed(VIEWER_KEYS[k]);
                    }
                    keys
                },
                modifier && i.key_pressed(egui::Key::Z) && !i.modifiers.shift,
                modifier
                    && ((i.modifiers.shift && i.key_pressed(egui::Key::Z))
                        || i.key_pressed(egui::Key::Y)),
                copy_nodes_shortcut(i),
                paste_nodes_shortcut(i),
                instance_shortcut(i),
                !modifier
                    && !alt
                    && !i.modifiers.shift
                    && i.key_pressed(egui::Key::V),
            )
        });
        if undo {
            self.undo();
        } else if redo {
            self.redo();
        }
        if copy_nodes {
            actions.push(Action::CopyNodes);
        }
        if paste_nodes {
            actions.push(Action::PasteNodes);
        }
        if create_instance {
            let ids = self.selected_ids();
            actions.push(Action::CreateInstances(ids));
        }
        if del {
            // Delete is context-sensitive: over the Dope Sheet or Curve Editor
            // it removes the selected animation keys, not the node. Previously
            // a single Backspace over a key destroyed the whole node, which
            // is a data-loss trap for anyone editing animation.
            let hover = ctx.input(|i| i.pointer.hover_pos());
            let over_anim = hover
                .map(|p| curve_rect.contains(p) || dope_rect.contains(p))
                .unwrap_or(false);
            let removed = if over_anim {
                self.anim.delete_selected_keys(&mut self.project)
            } else {
                0
            };
            if removed > 0 {
                self.dirty = true;
                self.status = format!("deleted {} animation key(s)", removed);
            } else {
                for id in self.selected_ids() {
                    self.delete_node(id);
                }
                self.graph.selection.clear();
            }
        }
        if fullscreen_viewer {
            self.toggle_fullscreen_viewer();
        }
        if space {
            if self
                .timeline
                .toggle_playback(&self.project.format, &mut self.project.current_frame)
            {
                self.dirty = true;
            }
        }
        if save {
            self.save(false);
        }
        if open {
            self.open();
        }
        if new {
            self.new_project();
        }
        if plain_viewer_key {
            // Plain V routes the selection to Viewer 1. Keep the selection and
            // Viewer 1's previous wiring briefly so a following 2-9 can retarget
            // the same chord to V2…V9 without leaving a stray Viewer 1 link.
            self.viewer_key_pending = None;
            let viewer1 = find_viewer_for_slot(&self.project.graph, 1, None);
            let previous_input = viewer1
                .and_then(|v| self.project.graph.node(v))
                .and_then(|n| n.inputs.first().copied().flatten());
            let selection = self.project.selected;
            let selection_is_viewer = selection
                .and_then(|id| self.project.graph.node(id))
                .is_some_and(|n| n.kind == NodeKind::Viewer);
            if let Some(id) = self.send_selected_to_viewer_slot(1) {
                if !selection_is_viewer {
                    self.viewer_key_pending = Some(ViewerChordPending {
                        selection: id,
                        at: Instant::now(),
                        viewer1: find_viewer_for_slot(&self.project.graph, 1, None),
                        viewer1_created: viewer1.is_none(),
                        viewer1_previous_input: previous_input,
                    });
                }
            }
        }
        if let Some(slot) = viewer_keys.iter().position(|pressed| *pressed) {
            let pending = self
                .viewer_key_pending
                .take()
                .filter(|p| p.at.elapsed() <= Duration::from_millis(900));
            if let Some(pending) = pending {
                self.retract_viewer_chord(&pending);
                let _ = self.connect_node_to_viewer_slot(pending.selection, slot + 1);
            } else {
                self.activate_viewer_slot(slot + 1);
            }
        } else if self
            .viewer_key_pending
            .as_ref()
            .is_some_and(|p| p.at.elapsed() > Duration::from_millis(900))
        {
            self.viewer_key_pending = None;
        }
        if toggle_project_settings {
            if let Some(id) = self.project.selected {
                actions.push(Action::ToggleBypass(id));
            } else {
                self.right_tab = if self.right_tab == RightTab::Project {
                    RightTab::Params
                } else {
                    RightTab::Project
                };
            }
        }
        if let Some(kind) = create_node {
            actions.push(Action::AddNodeAuto(kind));
        }
        if swap_fg_bg {
            if let Some(id) = self.project.selected {
                actions.push(Action::SwapForegroundBackground(id));
            } else {
                self.status = "select a node to swap Foreground and Background".into();
            }
        }
        if toggle_anim {
            self.node_tab = if self.node_tab == NodeTab::Graph {
                match self.anim.tab {
                    anim::AnimTab::Dope => NodeTab::Dope,
                    anim::AnimTab::Curve => NodeTab::Curve,
                }
            } else {
                NodeTab::Graph
            };
        }
        if set_key {
            let frame = self.project.current_frame;
            if self.anim.key_selected_channel(&mut self.project, frame) {
                self.dirty = true;
                self.status = format!(
                    "keyed selected channel at frame {}",
                    self.project.current_frame
                );
            } else {
                // No channel selected yet: keep the original convenience of
                // keying every parameter of the selected node(s).
                let frame_f = frame as f32;
                let ids = self.selected_ids();
                let mut count = 0;
                for id in ids {
                    if let Some(node) = self.project.graph.node_mut(id) {
                        for param in &mut node.params {
                            let v = param.value_at(frame_f);
                            let interp = param.key_interp_at(frame_f);
                            param.set_key(frame_f, v, interp);
                        }
                        count += 1;
                    }
                }
                if count > 0 {
                    self.dirty = true;
                    self.status = format!("keyed {} node(s) at frame {}", count, frame);
                }
            }
        }
        if previous_key {
            let frame = self.project.current_frame as f32;
            if let Some((node, key, target)) =
                self.anim.step_key_frame(&self.project, frame, -1)
            {
                actions.push(Action::GoToKey(node, key, target));
            }
        }
        if select_all_anim_keys {
            let panel = self.anim.tab;
            let count = self.anim.select_all_keys(&self.project, panel);
            self.status = if count > 0 {
                format!("selected {} animation key(s)", count)
            } else {
                "no animation keys to select".into()
            };
        } else if frame_timeline {
            let (start, end) = self.timeline.frame_selection(&self.project.format);
            self.status = format!("framed frames {}-{}", start, end);
        } else if frame_timeline_keys {
            let count = self.anim.frame_selected_keys(&self.project, self.anim.dope_sheet_rect);
            self.status = if count > 0 {
                format!("framed {} animation key(s) in the dope sheet", count)
            } else {
                "no animation keys to frame".into()
            };
        } else if frame_curve_selection {
            let curve_plot = self.anim.curve_plot_rect;
            let count = self
                .anim
                .frame_selected_keys(&self.project, curve_plot);
            self.status = if count > 0 {
                format!("framed {} animation key(s) in time and value", count)
            } else {
                "no animation keys to frame".into()
            };
        } else if frame_selection && self.graph.canvas.width() > 20.0 {
            let ids = self.graph.selection.clone();
            self.graph.fit_ids(&self.project.graph, &ids, self.graph.canvas);
            self.status = if ids.is_empty() {
                "framed all nodes".into()
            } else {
                format!("framed {} node(s)", ids.len())
            };
        }
    }

    fn delete_node(&mut self, id: u64) {
        let name = self.project.node_name(Some(id));
        self.project.graph.remove_node(id);
        if self.project.selected == Some(id) {
            self.project.selected = None;
        }
        if self.project.viewer == Some(id) {
            self.project.viewer = None;
        }
        self.status = format!("deleted {}", name);
        self.dirty = true;
    }

    fn shake_disconnect_node(&mut self, id: u64) {
        let Some(name) = self.project.graph.node(id).map(|n| n.name.clone()) else {
            return;
        };
        match disconnect_shaken_node(&mut self.project.graph, id) {
            Some(summary) => {
                self.status = format!("shook {} out of the tree: {}", name, summary);
                // The node deliberately stays selected and on the canvas.
                self.dirty = true;
            }
            None => {
                self.status = format!("cannot shake {}: no safe pass-through connection", name);
            }
        }
    }

    fn duplicate(&mut self, id: u64) {
        if let Some(src) = self.project.graph.node(id).cloned() {
            let new_id = self.project.graph.next_id;
            self.project.graph.next_id += 1;
            let base = src
                .name
                .trim_end_matches(|c: char| c.is_ascii_digit())
                .to_string();
            let name = self.project.graph.unique_name(&base);
            let mut n = src;
            n.id = new_id;
            n.name = name.clone();
            n.pos[0] += 40.0;
            n.pos[1] += 40.0;
            // A copied frame must not inherit the original's frozen contents:
            // it would hide nodes it does not own and draw their boundary
            // ports on the wrong tile. The copy starts as an ordinary frame.
            if n.kind == NodeKind::Backdrop {
                n.collapsed = false;
                n.members.clear();
            }
            self.project.graph.nodes.push(n);
            self.project.selected = Some(new_id);
            self.status = format!("duplicated -> {}", name);
            self.dirty = true;
        }
    }

    fn copy_selected_nodes(&mut self, ctx: &egui::Context) {
        let ids = self.selected_ids();
        let copied = self.project.graph.copy_nodes(&ids);
        if copied.is_empty() {
            self.status = "select nodes to copy".into();
            return;
        }
        self.node_clipboard = copied;
        // The node clipboard stays internal, but egui-winit only delivers
        // Ctrl+V as `Event::Paste` when the system clipboard holds text and
        // emits nothing at all for an empty clipboard. A short marker keeps
        // the paste shortcut alive without exporting the graph.
        ctx.copy_text(format!("Noda: {} node(s)", self.node_clipboard.len()));
        self.status = format!(
            "copied {} node(s) — Ctrl+V to paste, Alt+I to make an instance",
            self.node_clipboard.len()
        );
    }

    fn paste_nodes(&mut self) {
        if self.node_clipboard.is_empty() {
            self.status = "no nodes to paste — copy a node first".into();
            return;
        }
        let at = self.graph.creation_world();
        let ids = self.project.graph.paste_nodes(&self.node_clipboard, at);
        if ids.is_empty() {
            return;
        }
        self.project.selected = ids.first().copied();
        self.graph.selection = ids.clone();
        self.status = format!("pasted {} node(s)", ids.len());
        self.dirty = true;
    }

    fn create_instances(&mut self, ids: Vec<NodeId>) {
        let ids: Vec<NodeId> = if ids.is_empty() {
            self.selected_ids()
        } else {
            ids
        };
        if ids.is_empty() {
            self.status = "select a node to create an instance".into();
            return;
        }
        let at = self.graph.creation_world();
        let mut created = Vec::with_capacity(ids.len());
        for (i, source) in ids.iter().copied().enumerate() {
            let source_pos = self
                .project
                .graph
                .node(source)
                .map(|n| n.pos)
                .unwrap_or(at);
            // Several selected nodes are stacked around the cursor while
            // keeping their original order and spacing.
            let offset = if ids.len() > 1 {
                [i as f32 * 36.0, i as f32 * 28.0]
            } else {
                [0.0, 0.0]
            };
            let mut pos = [at[0] + offset[0], at[1] + offset[1]];
            if pos == [0.0, 0.0] {
                pos = [source_pos[0] + 40.0, source_pos[1] + 40.0];
            }
            if let Some((id, master)) = self.project.graph.add_instance(source, pos) {
                created.push(id);
                if created.len() == 1 {
                    let master_name = self
                        .project
                        .graph
                        .node(master)
                        .map(|n| n.name.clone())
                        .unwrap_or_else(|| master.to_string());
                    self.status = format!("created instance of {master_name}");
                }
            }
        }
        if created.is_empty() {
            self.status = "could not create an instance from the selection".into();
            return;
        }
        self.project.selected = created.first().copied();
        self.graph.selection = created;
        self.dirty = true;
    }

    fn add_custools_node(&mut self, path: PathBuf, at: Option<[f32; 2]>) {
        use crate::model::custools;
        let path_text = path.to_string_lossy().into_owned();
        let definition = match custools::CustoolDefinition::load(&path) {
            Ok(def) => def,
            Err(e) => {
                self.status = format!("cannot load custom tool: {}", e);
                return;
            }
        };
        let source = self.active_viewer();
        let upstream = self.selected_source();
        let centre = at.unwrap_or_else(|| self.graph.creation_world());
        let id = self.project.graph.add_node(NodeKind::Custools, [0.0, 0.0]);
        let unique_name = self.project.graph.unique_name(&definition.name);
        if let Some(node) = self.project.graph.node_mut(id) {
            node.name = unique_name;
            custools::apply_definition(node, &definition, &path_text);
        }
        self.place_created_node(id, upstream, centre);
        self.project.selected = Some(id);
        self.finish_added_node(id, NodeKind::Custools, source);
        let linked = connect_created_node(&mut self.project.graph, upstream, id);
        self.status = format!(
            "added custom tool {}{}",
            self.project.node_name(Some(id)),
            if linked { " from selection" } else { "" }
        );
        self.dirty = true;
    }

    fn export_custools_selection(&mut self, ids: Vec<NodeId>) {
        use crate::model::custools;
        let selected: Vec<NodeId> = if ids.is_empty() {
            self.graph.selection.clone()
        } else {
            ids
        };
        if selected.is_empty() {
            self.status = "select nodes before saving a custom tool".into();
            return;
        }
        let saved_from = self
            .path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let _provisional = match custools::build_from_graph(
            &self.project.graph,
            &selected,
            "Custom Tool",
            &saved_from,
        ) {
            Ok(def) => def,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        let Some(mut path) = rfd::FileDialog::new()
            .add_filter("Noda custom tool", &["custools"])
            .set_file_name("CustomTool.custools")
            .save_file()
        else {
            return;
        };
        match path.extension().and_then(|e| e.to_str()) {
            Some(ext) if ext.eq_ignore_ascii_case("custools") => {}
            _ => {
                path.set_extension("custools");
            }
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Custom Tool")
            .replace('_', " ");
        let definition = match custools::build_from_graph(
            &self.project.graph,
            &selected,
            &name,
            &saved_from,
        ) {
            Ok(def) => def,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        let path_text = path.to_string_lossy().into_owned();
        if let Err(e) = definition.save(&path) {
            self.status = format!("save custom tool failed: {}", e);
            return;
        }
        match custools::replace_selection_with_tool(
            &mut self.project.graph,
            &selected,
            &definition,
            &path_text,
        ) {
            Ok(id) => {
                self.project.selected = Some(id);
                self.graph.selection.clear();
                self.status = format!("saved {} and replaced selection", path.display());
                self.dirty = true;
            }
            Err(e) => self.status = format!("saved {} but could not replace selection: {}", path.display(), e),
        }
    }

    /// Place a freshly added node. When it is being spliced under a selected
    /// node, stack it below that node with a fixed gap; otherwise centre it on
    /// the graph cursor. The caller supplies the selection captured before the
    /// new node became selected.
    fn place_created_node(&mut self, id: NodeId, upstream: Option<NodeId>, cursor: [f32; 2]) {
        let pos = created_node_position(&self.project.graph, upstream, id, cursor);
        if let Some(n) = self.project.graph.node_mut(id) {
            n.pos = pos;
        }
    }

    /// Read the selected FileIn's EXR header and build one connected Channels
    /// Manager per logical pass. Node names and `Output Layer` both use the
    /// layer name from the file, so the graph reads like the EXR's AOV list.
    /// Append a picked object once, without duplicating an equivalent hex ID.
    fn add_crypto_selection(objects: &mut String, token: &str, hex: &str) -> bool {
        let already = objects
            .split(|c| c == ';' || c == ',' || c == '\n')
            .any(|t| t.trim() == token || t.trim().eq_ignore_ascii_case(hex));
        if already {
            return false;
        }
        if !objects.trim().is_empty() {
            objects.push_str("; ");
        }
        objects.push_str(token);
        true
    }

    /// Turn a viewer click into a Cryptomatte selection. The picked ID is
    /// resolved against the EXR manifest when one is available, otherwise its
    /// raw hex ID is used so picking still works on stripped headers.
    fn apply_crypto_pick(&mut self, id: NodeId, uv: [f32; 2]) {
        self.crypto_picker = None;
        let frame = self.project.current_frame;
        let Some(path) = engine::cryptomatte_path(&self.project.graph, id, frame) else {
            self.status = "Cryptomatte pick: no EXR upstream".into();
            return;
        };
        let sets = self.renderer.cryptomatte_sets_for(&path);
        if sets.is_empty() {
            self.status = format!("Cryptomatte pick: no sets in {}", path);
            return;
        }
        let wanted = self
            .project
            .graph
            .node(id)
            .map(|node| node.t("set"))
            .unwrap_or_default();
        let set = sets
            .iter()
            .find(|s| {
                !wanted.trim().is_empty()
                    && (s.name == wanted || s.key == wanted || s.label() == wanted)
            })
            .unwrap_or(&sets[0]);
        let picked = match engine::exr_io::pick_id_at(&path, set, uv[0], uv[1]) {
            Ok(Some(id)) => id,
            Ok(None) => {
                self.status = "Cryptomatte pick: no object under the cursor".into();
                return;
            }
            Err(e) => {
                self.status = format!("Cryptomatte pick failed: {}", e);
                return;
            }
        };
        let token = set
            .manifest
            .iter()
            .find(|(_, value)| value.to_bits() == picked.to_bits())
            .map(|(name, _)| name.clone())
            .unwrap_or_else(|| format!("0x{:08x}", picked.to_bits()));
        let mut objects = self
            .project
            .graph
            .node(id)
            .map(|node| node.t("objects"))
            .unwrap_or_default();
        let hex = format!("0x{:08x}", picked.to_bits());
        if Self::add_crypto_selection(&mut objects, &token, &hex) {
            if let Some(node) = self.project.graph.node_mut(id) {
                if let Some(param) = node.param_mut("objects") {
                    param.value = Value::Text(objects);
                }
                if let Some(param) = node.param_mut("view_mode") {
                    param.value = Value::Enum(engine::exr_io::CRYPTO_VIEW_MATTE);
                }
            }
            self.dirty = true;
        }
        self.status = format!("Cryptomatte: selected {} · Matte view", token);
    }

    /// Configure one of the Channels Managers created from a discovered EXR
    /// pass. UV passes get the display convention that matches their name;
    /// all other passes keep the default mapping.
    fn configure_generated_channel_manager(node: &mut Node, pass: &str, channels: &[String]) {
        node.set_text("output_layer", pass);
        let mapping = engine::channels_manager::uv_mapping_index_for_pass(channels, pass);
        if let Some(param) = node.param_mut("uv_mapping") {
            param.value = Value::Enum(mapping);
        }
    }

    fn create_channel_managers(&mut self, file_id: NodeId) {
        let frame = self.project.current_frame;
        let Some(source) = self.project.graph.node(file_id) else {
            return;
        };
        if source.kind != NodeKind::FileIn {
            self.status = "AOV: selected node is not a File In".into();
            return;
        }
        let source_name = source.name.clone();
        let source_pos = source.pos;
        let source_size = source.size();
        let path = engine::file_in_path(source, frame);

        let channels = self.renderer.channels_for(&path);
        let passes = engine::exr_io::pass_names(&channels);
        if passes.is_empty() {
            self.status = format!("{}: no EXR layers found in {}", source_name, path);
            return;
        }

        let occupied: Vec<[f32; 4]> = self
            .project
            .graph
            .nodes
            .iter()
            .map(|n| {
                let size = n.size();
                [n.pos[0], n.pos[1], size[0], size[1]]
            })
            .collect();
        let positions = channel_manager_positions(source_pos, source_size, passes.len(), &occupied);

        let mut manager_ids = Vec::with_capacity(passes.len());
        let mut created = 0usize;
        for (pass, pos) in passes.iter().zip(positions) {
            let id = self.project.graph.add_node_named(
                NodeKind::ChannelsManager,
                pass,
                pos,
            );
            manager_ids.push(id);
            if let Some(node) = self.project.graph.node_mut(id) {
                Self::configure_generated_channel_manager(node, pass, &channels);
            }
            if self.project.graph.connect(file_id, id, 0).is_ok() {
                created += 1;
            }
        }

        // The sheet receives one clip from File In (the beauty/RGBA pass) and
        // one from every generated Channels Manager. Cap the fan-out to the
        // socket limit and report anything left out instead of failing silently.
        let max_tiles = crate::model::graph::CONTACT_MAX_INPUTS;
        let linked: Vec<NodeId> = manager_ids
            .iter()
            .copied()
            .take(max_tiles.saturating_sub(1))
            .collect();
        let tile_count = linked.len() + 1;
        let sheet_x = source_pos[0] + source_size[0] + CHANNEL_MANAGER_GAP * 2.0 + CHANNEL_MANAGER_WIDTH;
        let sheet_id = self.project.graph.add_node_named(
            NodeKind::ContactSheet,
            "EXR AOV Contact Sheet",
            [sheet_x, source_pos[1]],
        );
        if let Some(node) = self.project.graph.node_mut(sheet_id) {
            configure_aov_contact_sheet(node, tile_count);
        }
        let _ = self.project.graph.connect(file_id, sheet_id, 0);
        for (offset, manager_id) in linked.iter().enumerate() {
            let _ = self.project.graph.connect(*manager_id, sheet_id, offset + 1);
        }

        // One frame around the source, all of its passes and the review sheet.
        let mut wrapped = Vec::with_capacity(manager_ids.len() + 2);
        wrapped.push(file_id);
        wrapped.extend(manager_ids.iter().copied());
        wrapped.push(sheet_id);
        let mut backdrop_status = String::new();
        add_backdrop_edit(
            &mut self.project,
            &mut self.graph.selection,
            wrapped,
            &mut backdrop_status,
        );
        if let Some(backdrop_id) = self.project.selected {
            let label = format!("{} · EXR AOV", source_name);
            if let Some(node) = self.project.graph.node_mut(backdrop_id) {
                node.set_text("label", &label);
            }
        }

        self.project.selected = Some(sheet_id);
        self.graph.selection = vec![sheet_id];
        self.dirty = true;
        let (resolution, _) = aov_contact_sheet_geometry(tile_count);
        let unlinked = manager_ids.len().saturating_sub(linked.len());
        self.status = if unlinked == 0 {
            format!(
                "{}: {} Channels Manager(s), contact sheet {}x{} (3 columns, {} tile(s)), wrapped in Backdrop",
                source_name,
                created,
                resolution[0] as i32,
                resolution[1] as i32,
                tile_count
            )
        } else {
            format!(
                "{}: {} Channels Manager(s), contact sheet {}x{} (3 columns, {} tile(s), {} AOV(s) unlinked), wrapped in Backdrop",
                source_name,
                created,
                resolution[0] as i32,
                resolution[1] as i32,
                tile_count,
                unlinked
            )
        };
    }

    /// Apply a canvas title edit. Expression references are rewritten with the
    /// old node name so existing animation links keep working after a rename.
    fn rename_node(&mut self, id: NodeId, requested: String) {
        let mut status = String::new();
        let invalidate = rename_node_edit(&mut self.project, id, requested, &mut status);
        if !status.is_empty() {
            self.status = status;
        }
        if invalidate {
            self.dirty = true;
        }
    }

    /// Store the current static parameter values of one node in the shared
    /// user library. The preset is scoped to the node class.
    fn save_node_preset(&mut self, id: NodeId, name: String) {
        let Some(node) = self.project.graph.node(id) else {
            self.status = "node no longer exists".into();
            return;
        };
        let mut preset = NodePreset::capture(node);
        preset.name = name.clone();
        match self.preferences.put_node_preset(preset) {
            Ok(()) => self.status = format!("saved preset \"{name}\""),
            Err(error) => self.status = format!("could not save preset: {error}"),
        }
    }

    /// Restore a named preset. Keys and expressions on the stored parameters
    /// are cleared so the restored numbers are the values actually displayed.
    fn load_node_preset(&mut self, id: NodeId, name: String) {
        let Some(node) = self.project.graph.node(id) else {
            self.status = "node no longer exists".into();
            return;
        };
        let kind = NodePreset::scope(node);
        let preset = self
            .preferences
            .presets_for(&kind)
            .into_iter()
            .find(|preset| preset.name == name)
            .cloned();
        let Some(preset) = preset else {
            self.status = format!("preset \"{name}\" not found for {kind}");
            return;
        };
        let label = self.project.node_name(Some(id));
        if let Some(node) = self.project.graph.node_mut(id) {
            let changed = preset.apply_to(node);
            if changed > 0 {
                self.dirty = true;
                self.status = format!("{label}: loaded preset \"{name}\" ({changed} parameters)");
            } else {
                self.status = format!("{label}: preset \"{name}\" is already active");
            }
        }
    }

    fn delete_node_preset(&mut self, kind: String, name: String) {
        match self.preferences.remove_node_preset(&kind, &name) {
            Ok(()) => self.status = format!("deleted preset \"{name}\""),
            Err(error) => self.status = format!("could not delete preset: {error}"),
        }
    }

    /// Seed a 2D tracker from image features at the current frame, then run a
    /// full bidirectional analysis with relevance scoring.
    fn autotrack_node(&mut self, id: NodeId) {
        use engine::TrackDirection;
        if self.tracking.is_some() {
            self.status = "a tracker analysis is already running".into();
            return;
        }
        let (name, source, count, separation, pattern) = {
            let Some(node) = self.project.graph.node(id) else {
                return;
            };
            if node.kind == NodeKind::CameraTracker3D
                && !NodeKind::CameraTracker3D.is_creatable()
            {
                self.status = "3D Camera Tracker is disabled in this build".into();
                return;
            }
            if !matches!(node.kind, NodeKind::Tracking2D | NodeKind::CameraTracker3D) {
                self.status = "Auto Track needs a Tracking 2D or 3D Camera Tracker node".into();
                return;
            }
            let Some(source) = node.inputs.first().copied().flatten() else {
                self.status = format!("{}: connect an input before Auto Track", node.name);
                return;
            };
            if node.kind == NodeKind::CameraTracker3D
                && self
                    .project
                    .graph
                    .node(source)
                    .is_some_and(|up| up.kind == NodeKind::Tracking2D)
            {
                self.status = format!(
                    "{}: disconnect the Tracking 2D input to use its built-in tracker",
                    node.name
                );
                return;
            }
            (
                node.name.clone(),
                source,
                node.i("auto_count")
                    .clamp(1, engine::tracking::MAX_AUTO_TRACKS as i32) as usize,
                node.f("auto_sep").max(1.0),
                node.param("pattern")
                    .map(|p| p.value.as_vec2())
                    .unwrap_or([21.0, 21.0]),
            )
        };
        let frame = self.project.current_frame;
        let fmt = self.project.format.clone();
        let Some(image) = self.renderer.render(&self.project.graph, source, frame, &fmt) else {
            self.status = format!("{}: could not render the source frame", name);
            return;
        };
        let radius = [
            (pattern[0] * 0.5).round().max(1.0) as usize,
            (pattern[1] * 0.5).round().max(1.0) as usize,
        ];
        let features = engine::tracking::detect_features(&image, count, separation, radius);
        if features.is_empty() {
            self.status = format!(
                "{}: no trackable feature found — lower Auto Separation or check the input",
                name
            );
            return;
        }
        let points: Vec<[f32; 2]> = features.iter().map(|f| f.pos).collect();
        self.history.begin_gesture();
        engine::set_tracker_seed(&mut self.project.graph, id, frame, &points);
        self.renderer.clear();
        self.dirty = true;
        self.status = format!(
            "{}: seeded {} feature(s); tracking both directions…",
            name,
            points.len()
        );
        self.track_node(id, TrackDirection::Both);
    }

    /// Run native tracking for a selected tracker node. Analysis uses its
    /// input branch only, so the tracker's own animated output can never feed
    /// back into the feature search.
    fn track_node(&mut self, id: NodeId, direction: engine::TrackDirection) {
        use engine::TrackDirection::*;
        if self.tracking.is_some() {
            self.status = "a tracker analysis is already running".into();
            return;
        }
        let (name, is_2d, has_points) = {
            let Some(node) = self.project.graph.node(id) else {
                return;
            };
            if !matches!(
                node.kind,
                NodeKind::Tracking2D | NodeKind::PlanarTracker | NodeKind::CameraTracker3D
            ) {
                self.status = "selected node is not a tracker".into();
                return;
            }
            if node.inputs.first().copied().flatten().is_none() {
                self.status = format!("{}: connect an input before tracking", node.name);
                return;
            }
            (
                node.name.clone(),
                matches!(node.kind, NodeKind::Tracking2D | NodeKind::CameraTracker3D),
                !node.points("points").is_empty(),
            )
        };
        if !has_points {
            self.status = format!("{}: add at least one track point first", name);
            return;
        }
        // Keyframes arrive asynchronously. Keep the click-time snapshot open
        // until the worker installs them, so the whole analysis is one step.
        self.history.begin_gesture();
        let frame = self.project.current_frame;
        let fmt = self.project.format.clone();
        let reference_points = engine::tracker_points_at(&self.project.graph, id, frame);
        let track_count = reference_points.len();
        let spans: Vec<(i32, i32)> = match direction {
            Backward => vec![(frame, fmt.start)],
            Forward => vec![(frame, fmt.end)],
            Both => vec![(frame, fmt.start), (frame, fmt.end)],
        };
        let total: usize = spans
            .iter()
            .map(|(from, to)| (to - from).unsigned_abs() as usize)
            .sum();
        let measure_quality = is_2d && direction == Both && track_count > 0;
        let graph = self.project.graph.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = channel();

        // The correlation loop and per-frame source renders used to run on the
        // UI thread, which made Windows report Noda as hung on long shots.
        // Run them on a worker and trickle progress back to the status line.
        let join = thread::spawn(move || {
            let mut renderer = Renderer::new();
            let mut graph = graph;
            let mut frames = 0usize;
            let mut backward_frames = 0usize;
            let mut forward_frames = 0usize;
            let mut held = 0usize;
            let mut first_error = None;
            let mut cancelled = false;
            let mut quality = if measure_quality {
                Some(engine::tracking::TrackQuality::new(track_count))
            } else {
                None
            };
            let mut backward_end: Option<(i32, Vec<[f32; 2]>)> = None;
            let mut forward_end: Option<(i32, Vec<[f32; 2]>)> = None;
            for (from, to) in spans {
                if worker_cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let result = if let Some(q) = quality.as_mut() {
                    renderer.analyze_tracker_inner_with_quality(
                        &mut graph,
                        id,
                        from,
                        to,
                        &fmt,
                        Some(&worker_cancel),
                        |done, span_total, frame, points| {
                            let _ = tx.send(TrackEvent::Progress {
                                id,
                                done: frames + done,
                                total: total.max(span_total),
                                frame,
                                points: points.to_vec(),
                            });
                        },
                        Some(q),
                    )
                } else {
                    renderer.analyze_tracker_inner(
                        &mut graph,
                        id,
                        from,
                        to,
                        &fmt,
                        Some(&worker_cancel),
                        |done, span_total, frame, points| {
                            let _ = tx.send(TrackEvent::Progress {
                                id,
                                done: frames + done,
                                total: total.max(span_total),
                                frame,
                                points: points.to_vec(),
                            });
                        },
                    )
                };
                match result {
                    Ok(n) => {
                        let last = if to >= from {
                            from.saturating_add(n as i32)
                        } else {
                            from.saturating_sub(n as i32)
                        };
                        let endpoint = engine::tracker_points_at(&graph, id, last);
                        if to < from {
                            backward_end = Some((last, endpoint));
                            backward_frames += n;
                        } else {
                            forward_end = Some((last, endpoint));
                            forward_frames += n;
                        }
                        frames += n;
                    }
                    Err(e) if first_error.is_none() => first_error = Some(e),
                    Err(_) => {}
                }
                held += renderer.take_track_held();
            }

            let mut confidence = None;
            let mut round_trip_px = None;
            if let Some(q) = quality.as_mut() {
                let tolerance = graph
                    .node(id)
                    .and_then(|n| n.param("search"))
                    .map(|p| {
                        let search = p.value.as_vec2();
                        search[0].min(search[1]).max(16.0) * 0.25
                    })
                    .unwrap_or(8.0);
                let mut errors: Vec<Option<f32>> = vec![None; track_count];
                let dim = [fmt.width.max(1) as usize, fmt.height.max(1) as usize];
                let reverse_runs = [
                    backward_end.map(|(f, p)| (f, p, frame)),
                    forward_end.map(|(f, p)| (f, p, frame)),
                ];
                for (endpoint_frame, endpoint_points, target_frame) in
                    reverse_runs.into_iter().flatten()
                {
                    if worker_cancel.load(Ordering::Relaxed) {
                        cancelled = true;
                        break;
                    }
                    if endpoint_points.len() != track_count {
                        continue;
                    }
                    let mut reverse_graph = graph.clone();
                    if !engine::set_tracker_seed(
                        &mut reverse_graph,
                        id,
                        endpoint_frame,
                        &endpoint_points,
                    ) {
                        continue;
                    }
                    if let Err(e) = renderer.analyze_tracker_inner(
                        &mut reverse_graph,
                        id,
                        endpoint_frame,
                        target_frame,
                        &fmt,
                        Some(&worker_cancel),
                        |_, _, _, _| {},
                    ) {
                        if first_error.is_none() {
                            first_error = Some(e);
                        }
                        continue;
                    }
                    let returned = engine::tracker_points_at(&reverse_graph, id, target_frame);
                    if returned.len() != track_count {
                        continue;
                    }
                    for i in 0..track_count {
                        let error = engine::tracking::track_distance_px(
                            returned[i],
                            reference_points[i],
                            dim,
                        );
                        errors[i] = Some(match errors[i] {
                            Some(old) => old.max(error),
                            None => error,
                        });
                    }
                }
                let measured: Vec<f32> = errors.iter().flatten().copied().collect();
                if !measured.is_empty() {
                    round_trip_px =
                        Some(measured.iter().sum::<f32>() / measured.len() as f32);
                }
                q.set_round_trip_errors(&errors);
                let scores = q.relevance(tolerance);
                engine::apply_track_confidence(&mut graph, id, &q.written_frames, &scores);
                confidence = Some(scores);
            }
            if worker_cancel.load(Ordering::Relaxed) {
                cancelled = true;
            }
            let _ = tx.send(TrackEvent::Finished {
                id,
                graph,
                frames,
                backward_frames,
                forward_frames,
                round_trip_px,
                held,
                error: first_error,
                cancelled,
                confidence,
            });
        });

        self.tracking = Some(TrackJob {
            join: Some(join),
            rx,
            cancel,
            id,
            done: 0,
            total,
        });
        self.status = format!("{}: tracking {} frame(s) in background…", name, total);
    }

    /// Turn the tracker's motion into a Transform node with per-frame keys, so
    /// the result can be connected to text for a matchmove or to footage for
    /// a stabilisation without leaving the graph.
    fn create_track_transform_node(&mut self, id: NodeId, kind: TrackExportKind) {
        let Some(node) = self.project.graph.node(id) else {
            self.status = "select a tracker node first".into();
            return;
        };
        let name = node.name.clone();
        let pos = node.pos;
        let source = node.inputs.first().copied().flatten();
        let transform = match engine::track_transform(node, &self.project.format, kind) {
            Ok(transform) => transform,
            Err(e) => {
                self.status = format!("{}: could not build transform: {}", name, e);
                return;
            }
        };
        // A single point can only solve translation. Say so at creation time,
        // otherwise the generated node looks like it ignored rotation/scale.
        let track_hint = if node.kind == NodeKind::Tracking2D
            && node.e("model") >= 1
            && engine::tracker_point_count(node, node.f("reference")) < 2
        {
            " — one track point: add a second point for rotation/scale"
        } else {
            ""
        };
        let (label, is_stabilizer) = match kind {
            TrackExportKind::MatchMove => ("Matchmover", false),
            TrackExportKind::Stabilize => ("Stabilizer", true),
        };
        // Keep the tracker's name on the first line and put the role on the
        // second, so several trackers can each produce both nodes.
        let base = name.lines().next().unwrap_or(&name);
        let new_name = format!("{}\n{}", base, label);
        let new_id = self.project.graph.add_node_named(
            NodeKind::Transform,
            &new_name,
            [pos[0] + 260.0, pos[1] + 40.0],
        );
        {
            let transform_node = self.project.graph.node_mut(new_id).unwrap();
            engine::apply_track_transform(transform_node, &transform);
        }
        if is_stabilizer {
            // Stabilising the tracked footage is useful immediately; a
            // matchmover normally takes a different input, such as Text.
            if let Some(src) = source {
                let _ = self.project.graph.connect(src, new_id, 0);
            }
        }
        self.project.selected = Some(new_id);
        self.status = format!(
            "created {} with {} key frame(s) from {}{}",
            new_name.replace('\n', " "),
            transform.keys.len(),
            name,
            track_hint
        );
        self.dirty = true;
    }

    /// Solve a 3D Camera Tracker node into its target 3D Camera.
    ///
    /// The solver writes ordinary per-frame keys, so the resulting camera can
    /// be plugged straight into 3D Scene CAM and rendered. If CAM is empty we
    /// create a camera next to the solver; this makes the first solve useful
    /// without forcing the artist to build the target by hand.
    fn solve_camera_tracker(&mut self, id: NodeId, ctx: &egui::Context) {
        if self.camera_solve.is_some() {
            self.status = "a camera solve is already running".into();
            return;
        }
        let Some(node) = self.project.graph.node(id) else {
            self.status = "select a 3D Camera Tracker node first".into();
            return;
        };
        let name = node.name.clone();
        let pos = node.pos;
        let cam_link = node
            .inputs
            .get(engine::tracking3d_solve::CAMERA_SLOT)
            .copied()
            .flatten();

        let has_upstream_tracks =
            !engine::tracking3d_solve::collect_upstream_trackers(&self.project.graph, id).is_empty();
        let has_own_tracks = self
            .project
            .graph
            .node(id)
            .is_some_and(|node| !node.points("points").is_empty());
        if !has_upstream_tracks && !has_own_tracks {
            self.status = format!("{name}: run Auto Track or add points first");
            return;
        }
        if !NodeKind::CameraTracker3D.is_creatable() {
            self.status = "3D Camera Tracker is disabled in this build".into();
            ctx.request_repaint();
            return;
        }
        // The camera may be created here and its keys arrive from the worker
        // several frames later. Keep the click-time snapshot open so the whole
        // solve is one undo step.
        self.history.begin_gesture();
        let mut created_camera = None;
        let camera_id = if let Some(id) =
            engine::tracking3d_solve::resolve_camera_id(&self.project.graph, id)
        {
            id
        } else if cam_link.is_some() {
            self.status = format!("{name}: CAM input must reach a 3D Camera node");
            return;
        } else {
            let new_id = self.project.graph.add_node(
                NodeKind::Camera3D,
                [pos[0] + 260.0, pos[1] - 150.0],
            );
            let _ = self.project.graph.connect(
                new_id,
                id,
                engine::tracking3d_solve::CAMERA_SLOT,
            );
            created_camera = Some(new_id);
            new_id
        };

        let fmt = self.project.format.clone();
        let mut graph = self.project.graph.clone();
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let created = created_camera.is_some();
        let progress_tx = tx.clone();
        let progress: engine::tracking3d_solve::SolveProgress = Arc::new(move |stage, done, total| {
            let _ = progress_tx.send(CameraSolveEvent::Progress {
                stage: stage.to_string(),
                done,
                total,
            });
        });
        let join = thread::spawn(move || {
            if worker_cancel.load(Ordering::Relaxed) {
                let _ = tx.send(CameraSolveEvent::Done {
                    id,
                    camera_id,
                    result: Err("cancelled".into()),
                    camera_params: Vec::new(),
                    solver_params: Vec::new(),
                    cancelled: true,
                });
                return;
            }
            let result = engine::tracking3d_solve::solve_camera_tracker_with_progress(
                &mut graph,
                id,
                camera_id,
                &fmt,
                Some(progress.clone()),
            );
            let cancelled = worker_cancel.load(Ordering::Relaxed);
            let (camera_params, solver_params) = if result.is_ok() && !cancelled {
                (
                    snapshot_solved_params(&graph, camera_id, &CAMERA_SOLVE_CHANNELS),
                    snapshot_solved_params(&graph, id, &CAMERA_SOLVE_REPORT_KEYS),
                )
            } else {
                (Vec::new(), Vec::new())
            };
            let _ = tx.send(CameraSolveEvent::Done {
                id,
                camera_id,
                result,
                camera_params,
                solver_params,
                cancelled,
            });
        });

        self.camera_solve = Some(CameraSolveJob {
            join: Some(join),
            rx,
            cancel,
            name: name.clone(),
            created_camera: created,
        });
        self.status = format!("{name}: solving camera in background…");
        self.camera_solve_progress = Some(("starting".into(), 0, 4));
        ctx.request_repaint();
    }

    /// Write the solver's stored interchange snapshot to disk.
    ///
    /// Exporting is not a project edit, so it deliberately stays outside undo.
    fn build_solve_validation_scene(&mut self, id: NodeId) {
        if !NodeKind::CameraTracker3D.is_creatable() {
            self.status = "3D Camera Tracker is disabled in this build".into();
            return;
        }
        let name = self.project.node_name(Some(id));
        let at = self.graph.creation_world();
        match build_solve_validation_scene_edit(&mut self.project.graph, id, at) {
            Ok((scene, camera, cube, render, points)) => {
                self.pinned_scene = Some(scene);
                self.pane_modes[0] = ViewMode::Scene;
                // The validation branch is meant to be checked from the
                // solved camera, so make CAM the visible view there.
                for viewport in &mut self.viewport3ds {
                    viewport.look_through = Some(camera);
                }
                self.viewport3ds[0].set_pane_preset(0, viewport3d::ViewPreset::Cam);
                self.frame_pending = true;
                self.project.selected = Some(cube);
                self.graph.selection = vec![cube];
                self.dirty = true;
                self.status = format!(
                    "{name}: validation scene ready with {points} solved points; select {} and send it to a Viewer to check the move",
                    self.project.node_name(Some(render))
                );
            }
            Err(error) => self.status = format!("{name}: {error}"),
        }
    }

    fn export_camera_solve(&mut self, id: NodeId, kind: CameraExportKind, ctx: &egui::Context) {
        if !NodeKind::CameraTracker3D.is_creatable() {
            self.status = "3D Camera Tracker is disabled in this build".into();
            return;
        }
        let Some(node) = self.project.graph.node(id) else {
            self.status = "select a 3D Camera Tracker node first".into();
            return;
        };
        if node.kind != NodeKind::CameraTracker3D {
            self.status = "exports are available on 3D Camera Tracker only".into();
            return;
        }
        let name = node.name.clone();
        let json = node.t("solve_data");
        let Some(data) = engine::tracking3d_export::decode_solve_data(&json) else {
            self.status = format!("{name}: solve once before exporting");
            return;
        };
        let stem: String = name
            .lines()
            .next()
            .unwrap_or("camera_solve")
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let stem = if stem.is_empty() {
            "camera_solve".to_string()
        } else {
            stem
        };

        let outcome = match kind {
            CameraExportKind::Csv => {
                let Some(mut path) = rfd::FileDialog::new()
                    .add_filter("CSV", &["csv"])
                    .set_file_name(format!("{stem}.csv"))
                    .save_file()
                else {
                    return;
                };
                if path.extension().and_then(|e| e.to_str()) != Some("csv") {
                    path.set_extension("csv");
                }
                std::fs::write(&path, engine::tracking3d_export::export_csv(&data))
                    .map(|_| path.display().to_string())
            }
            CameraExportKind::PointsCsv => {
                let Some(mut path) = rfd::FileDialog::new()
                    .add_filter("CSV", &["csv"])
                    .set_file_name(format!("{stem}-points.csv"))
                    .save_file()
                else {
                    return;
                };
                if path.extension().and_then(|e| e.to_str()) != Some("csv") {
                    path.set_extension("csv");
                }
                std::fs::write(&path, engine::tracking3d_export::export_points_csv(&data))
                    .map(|_| path.display().to_string())
            }
            CameraExportKind::Blender => {
                let Some(mut path) = rfd::FileDialog::new()
                    .add_filter("Python", &["py"])
                    .set_file_name(format!("{stem}.py"))
                    .save_file()
                else {
                    return;
                };
                if path.extension().and_then(|e| e.to_str()) != Some("py") {
                    path.set_extension("py");
                }
                std::fs::write(&path, engine::tracking3d_export::export_blender(&data))
                    .map(|_| path.display().to_string())
            }
            CameraExportKind::Colmap => {
                let Some(directory) = rfd::FileDialog::new().pick_folder() else {
                    return;
                };
                let (cameras, images, points3d) = engine::tracking3d_export::export_colmap(&data);
                let files = [
                    ("cameras.txt", cameras),
                    ("images.txt", images),
                    ("points3D.txt", points3d),
                ];
                let mut result = Ok(directory.display().to_string());
                for (file_name, text) in files {
                    if let Err(error) = std::fs::write(directory.join(file_name), text) {
                        result = Err(error);
                        break;
                    }
                }
                result.map(|path| format!("{path} (3 files)"))
            }
        };

        match outcome {
            Ok(path) => self.status = format!("{name}: exported {} → {path}", kind.label()),
            Err(error) => self.status = format!("{name}: {} export failed: {error}", kind.label()),
        }
        ctx.request_repaint();
    }

    /// Create the smallest usable 3D base when the 3D view is activated.
    /// Reusing an existing hub/camera keeps the action idempotent: switching
    /// panes back and forth must not add a new scene each time.
    fn bootstrap_3d_base(&mut self) -> Option<NodeId> {
        let at = self.graph.creation_world();
        let (scene, camera, created) = ensure_3d_base(&mut self.project.graph, at)?;
        self.pinned_scene = Some(scene);
        self.frame_pending = true;
        self.graph.selection = vec![scene];
        self.project.selected = Some(scene);
        self.dirty = true;
        self.status = if created {
            format!(
                "3D base ready: {} with {}",
                self.project.node_name(Some(scene)),
                self.project.node_name(Some(camera))
            )
        } else {
            format!("3D base ready: {}", self.project.node_name(Some(scene)))
        };
        Some(scene)
    }

    /// Selecting a 3D Scene hub is what opens the 3D view: the hub stays pinned
    /// as the scene root even after an object inside it is picked, while
    /// Scanline Render stays the image producer.
    fn reveal_selected_scene(&mut self, id: NodeId) {
        let Some(kind) = self.project.graph.node(id).map(|n| n.kind) else {
            return;
        };
        if kind == NodeKind::Scene3D {
            self.pinned_scene = Some(id);
            self.pane_modes[0] = ViewMode::Scene;
            // The first draw of the newly pinned scene frames it, so selecting
            // a hub always shows its objects instead of a stale orbit distance.
            self.frame_pending = true;
        }
        // The viewport draws a gizmo for the object selected in the graph.
        // A Transform 3D is included: it can move cameras and lights below it.
        if matches!(
            kind,
            NodeKind::Card3D
                | NodeKind::Transform3D
                | NodeKind::Camera3D
                | NodeKind::Projector3D
                | NodeKind::Light3D
                | NodeKind::Model3D
                | NodeKind::Text3D
                | NodeKind::Particle3D
        ) {
            for state in &mut self.viewport3ds {
                state.selected = Some(id);
            }
        }
    }

    /// Selection affects inspectors and overlays, not image content. Keep the
    /// existing render and thumbnails rather than invalidating them on every
    /// click or repeat drag. A GPU-displayed tracker still needs a CPU texture.
    fn select_node_without_render(&mut self, id: NodeId, ctx: &egui::Context) {
        if self.project.selected == Some(id) {
            return;
        }
        self.reveal_selected_scene(id);
        self.project.selected = Some(id);
        if self.gpu_frame.is_some()
            && self.project.graph.node(id).is_some_and(|n| {
                matches!(n.kind, NodeKind::Tracking2D | NodeKind::PlanarTracker)
            })
        {
            self.refresh_texture(ctx);
        }
    }

    fn apply(&mut self, actions: Vec<Action>, ctx: &egui::Context) {
        for a in actions {
            match a {
                Action::Select(id) => self.select_node_without_render(id, ctx),
                Action::SelectMany(ids) => {
                    if let Some(&first) = ids.first() {
                        self.select_node_without_render(first, ctx);
                    }
                    self.graph.selection = ids;
                }
                Action::DeselectAll => {
                    self.project.selected = None;
                    self.graph.selection.clear();
                }
                Action::SendToViewer(id) => self.send_node_to_viewer(id),
                Action::SetViewerInput(viewer_id, slot, source) => {
                    if slot > 1 {
                        self.status = "unknown Viewer compare buffer".into();
                        continue;
                    }
                    match self.project.graph.connect(source, viewer_id, slot) {
                        Ok(_) => {
                            if let Some(n) = self.project.graph.node_mut(viewer_id) {
                                if slot == 1 {
                                    if let Some(p) = n.param_mut("compare") {
                                        p.value = Value::Bool(true);
                                    }
                                }
                            }
                            self.project.viewer = Some(viewer_id);
                            self.status = format!(
                                "{} -> viewer {} {}",
                                self.project.node_name(Some(source)),
                                self.project.node_name(Some(viewer_id)),
                                if slot == 0 { "A" } else { "B" }
                            );
                            self.dirty = true;
                        }
                        Err(e) => self.status = e,
                    }
                }
                Action::SetViewerCompare(id, on) => {
                    if let Some(n) = self.project.graph.node_mut(id) {
                        if let Some(p) = n.param_mut("compare") {
                            p.value = Value::Bool(on);
                        }
                    }
                    self.project.viewer = Some(id);
                    self.dirty = true;
                }
                Action::SetViewerWipe(id, position) => {
                    if let Some(n) = self.project.graph.node_mut(id) {
                        if let Some(p) = n.param_mut("wipe") {
                            p.value = Value::Float(position.clamp(0.0, 1.0));
                        }
                    }
                    self.project.viewer = Some(id);
                    self.dirty = true;
                }
                Action::ToggleDuplicateViewer => self.toggle_duplicate_viewer(),
                Action::CloseDuplicateViewer => self.set_duplicate_viewer_open(false),
                Action::Delete(id) => self.delete_node(id),
                Action::Duplicate(id) => self.duplicate(id),
                Action::CopyNodes => self.copy_selected_nodes(ctx),
                Action::PasteNodes => self.paste_nodes(),
                Action::CreateInstances(ids) => self.create_instances(ids),
                Action::DecloneInstance(id) => {
                    if self.project.graph.make_independent(id) {
                        self.status = format!(
                            "{} is now an independent node",
                            self.project.node_name(Some(id))
                        );
                        self.dirty = true;
                    }
                }
                Action::Disconnect(id, slot) => {
                    if let Some(n) = self.project.graph.node_mut(id) {
                        if slot == usize::MAX {
                            for s in &mut n.inputs {
                                *s = None;
                            }
                        } else if slot < n.inputs.len() {
                            n.inputs[slot] = None;
                        }
                    }
                    self.dirty = true;
                }
                Action::Connect(from, to, slot) => {
                    match self.project.graph.connect(from, to, slot) {
                        Ok(_) => {
                            self.status = format!(
                                "{} -> {}",
                                self.project.node_name(Some(from)),
                                self.project.node_name(Some(to))
                            );
                            self.dirty = true;
                        }
                        Err(e) => self.status = e,
                    }
                }
                Action::InsertNodeIntoConnection(id, from, to, slot) => {
                    if insert_node_into_connection(
                        &mut self.project.graph,
                        id,
                        from,
                        to,
                        slot,
                    ) {
                        self.status = format!(
                            "inserted {} between {} and {}",
                            self.project.node_name(Some(id)),
                            self.project.node_name(Some(from)),
                            self.project.node_name(Some(to))
                        );
                        self.dirty = true;
                    } else {
                        self.status = "cannot insert node into that connection".into();
                    }
                }
                Action::ShakeDisconnect(id) => self.shake_disconnect_node(id),
                Action::SwitchInput(id, delta) => {
                    let mut resized = None;
                    if let Some(n) = self.project.graph.node_mut(id) {
                        let count = if delta > 0 {
                            n.inputs.len() + 1
                        } else {
                            n.inputs.len().saturating_sub(1)
                        };
                        if n.set_switch_inputs(count) {
                            resized = Some((n.name.clone(), n.inputs.len()));
                        }
                    }
                    if let Some((name, len)) = resized {
                        self.status = format!("{}: {} inputs", name, len);
                        self.dirty = true;
                    }
                }
                Action::SceneInput(id, delta) => {
                    let mut resized = None;
                    if let Some(n) = self.project.graph.node_mut(id) {
                        let count = if delta > 0 {
                            n.inputs.len() + 1
                        } else {
                            n.inputs.len().saturating_sub(1)
                        };
                        if n.set_scene_inputs(count) {
                            resized = Some((n.name.clone(), n.inputs.len()));
                        }
                    }
                    if let Some((name, len)) = resized {
                        self.status = format!("{name}: {} objects", len.saturating_sub(1));
                        self.dirty = true;
                    }
                }
                Action::MultiMergeInput(id, delta) => {
                    let mut resized = None;
                    if let Some(n) = self.project.graph.node_mut(id) {
                        let current = crate::model::multimerge_foreground_count(n.inputs.len());
                        let wanted = if delta > 0 {
                            current + 1
                        } else {
                            current.saturating_sub(1)
                        };
                        if n.set_multimerge_inputs(wanted) {
                            let foregrounds = crate::model::multimerge_foreground_count(n.inputs.len());
                            resized = Some((n.name.clone(), foregrounds));
                        }
                    }
                    if let Some((name, count)) = resized {
                        self.status = format!("{name}: {count} foregrounds");
                        self.dirty = true;
                    }
                }
                Action::ToggleBypass(id) => {
                    if let Some(node) = self.project.graph.node_mut(id) {
                        let bypassed = toggle_bypass(node);
                        self.status = format!(
                            "{}: {}",
                            node.name,
                            if bypassed { "bypassed" } else { "active" }
                        );
                        self.dirty = true;
                    }
                }
                Action::SwapForegroundBackground(id) => {
                    if let Some(node) = self.project.graph.node_mut(id) {
                        if swap_fg_bg_inputs(node) {
                            self.status =
                                format!("{}: swapped Foreground and Background", node.name);
                            self.dirty = true;
                        } else {
                            self.status = format!("{} has no Foreground/Background inputs", node.name);
                        }
                    }
                }
                Action::Track(id, direction) => self.track_node(id, direction),
                Action::AutoTrack(id) => self.autotrack_node(id),
                Action::TrackTransformNode(id, kind) => self.create_track_transform_node(id, kind),
                Action::SolveCameraTracker(id) => self.solve_camera_tracker(id, ctx),
                Action::BuildSolveValidationScene(id) => self.build_solve_validation_scene(id),
                Action::ExportCameraSolve(id, kind) => self.export_camera_solve(id, kind, ctx),
                Action::AddCustools(path) => self.add_custools_node(path, None),
                Action::AddCustoolsAt(path, centre) => self.add_custools_node(path, Some(centre)),
                Action::ExportCustools(ids) => self.export_custools_selection(ids),
                Action::AddNodeAuto(kind) => {
                    if !kind.is_creatable() {
                        self.status = format!("{} is disabled in this build", kind.display_name());
                    } else {
                        let source = self.active_viewer();
                        let upstream = self.selected_source();
                        let centre = self.graph.creation_world();
                        let id = self.project.graph.add_node(kind, [0.0, 0.0]);
                        self.place_created_node(id, upstream, centre);
                        self.project.selected = Some(id);
                        self.finish_added_node(id, kind, source);
                        let linked = connect_created_node(&mut self.project.graph, upstream, id);
                        self.status = if linked {
                            format!(
                                "added {} from {}",
                                self.project.node_name(Some(id)),
                                self.project.node_name(upstream)
                            )
                        } else {
                            format!("added {}", self.project.node_name(Some(id)))
                        };
                        // A node that is not in the active Viewer's upstream chain
                        // changes no pixels. Creating a 3D Card used to set dirty
                        // unconditionally, so merely dropping one on the canvas
                        // paid a full viewer + thumbnail rebuild. Only invalidate
                        // when the new node is actually part of the rendered image.
                        let affects_viewer = source
                            .map(|v| self.project.graph.reaches(v, id))
                            .unwrap_or(false)
                            || kind == NodeKind::Viewer;
                        if affects_viewer {
                            self.dirty = true;
                        }
                        if kind == NodeKind::FileIn {
                            self.choose_file_in_media(id);
                        }
                    }
                }
                Action::AddOfx(identifier) => {
                    let source = self.active_viewer();
                    let upstream = self.selected_source();
                    let centre = self.graph.creation_world();
                    let label = crate::ofx::plugin_list()
                        .into_iter()
                        .find(|(id, _)| id == &identifier)
                        .map(|(_, label)| label)
                        .filter(|label| !label.is_empty())
                        .unwrap_or_else(|| identifier.clone());
                    let name = self.project.graph.unique_name(&label);
                    let id = self.project.graph.add_node(NodeKind::Ofx, [0.0, 0.0]);
                    if let Some(n) = self.project.graph.node_mut(id) {
                        n.name = name.clone();
                        n.params = crate::ofx::default_params_for(&identifier);
                    }
                    self.place_created_node(id, upstream, centre);
                    self.project.selected = Some(id);
                    self.finish_added_node(id, NodeKind::Ofx, source);
                    let linked = connect_created_node(&mut self.project.graph, upstream, id);
                    self.status = if linked {
                        format!("added OFX {} from {}", name, self.project.node_name(upstream))
                    } else {
                        format!("added OFX {}", name)
                    };
                    self.dirty = true;
                }
                Action::AddNodeAt(kind, centre) => {
                    let source = self.active_viewer();
                    let upstream = self.selected_source();
                    let id = self.project.graph.add_node(kind, [0.0, 0.0]);
                    self.place_created_node(id, upstream, centre);
                    self.project.selected = Some(id);
                    self.finish_added_node(id, kind, source);
                    let linked = connect_created_node(&mut self.project.graph, upstream, id);
                    self.status = if linked {
                        format!(
                            "added {} from {}",
                            self.project.node_name(Some(id)),
                            self.project.node_name(upstream)
                        )
                    } else {
                        format!("added {}", self.project.node_name(Some(id)))
                    };
                    self.dirty = true;
                    if kind == NodeKind::FileIn {
                        self.choose_file_in_media(id);
                    }
                }
                Action::AddBackdrop(ids) => self.add_backdrop(ids),
                Action::SetBackdropCollapsed(id, collapsed) => {
                    self.set_backdrop_collapsed(id, collapsed)
                }
                Action::SetPreviewCollapsed(id, collapsed) => {
                    self.set_preview_collapsed(id, collapsed)
                }
                Action::AddOfxAt(identifier, centre) => {
                    let source = self.active_viewer();
                    let upstream = self.selected_source();
                    let label = crate::ofx::plugin_list()
                        .into_iter()
                        .find(|(id, _)| id == &identifier)
                        .map(|(_, label)| label)
                        .filter(|label| !label.is_empty())
                        .unwrap_or_else(|| identifier.clone());
                    let name = self.project.graph.unique_name(&label);
                    let id = self.project.graph.add_node(NodeKind::Ofx, [0.0, 0.0]);
                    if let Some(n) = self.project.graph.node_mut(id) {
                        n.name = name.clone();
                        n.params = crate::ofx::default_params_for(&identifier);
                    }
                    self.place_created_node(id, upstream, centre);
                    self.project.selected = Some(id);
                    self.finish_added_node(id, NodeKind::Ofx, source);
                    let linked = connect_created_node(&mut self.project.graph, upstream, id);
                    self.status = if linked {
                        format!("added OFX {} from {}", name, self.project.node_name(upstream))
                    } else {
                        format!("added OFX {}", name)
                    };
                    self.dirty = true;
                }
                Action::RenderCurrent => self.render_output(None, ctx),
                Action::RenderNode(id) => self.render_output(Some(id), ctx),
                Action::RenderRange(node_hint) => self.start_range(node_hint, ctx),
                Action::CancelRender => {
                    if let Some(r) = &self.range {
                        r.cancel.store(true, Ordering::Relaxed);
                        self.status = "cancelling range render…".into();
                    }
                }
                Action::CancelTrack => {
                    if let Some(job) = &self.tracking {
                        job.cancel.store(true, Ordering::Relaxed);
                        self.status = "cancelling tracker analysis…".into();
                    }
                }
                Action::CancelCameraSolve => {
                    if let Some(job) = &self.camera_solve {
                        job.cancel.store(true, Ordering::Relaxed);
                        self.status = format!("{}: cancelling camera solve…", job.name);
                    }
                }
                Action::Undo => self.undo(),
                Action::Redo => self.redo(),
                Action::NewProject => {
                    if let Some(job) = self.tracking.take() {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                    if let Some(job) = self.camera_solve.take() {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                    self.new_project();
                }
                Action::OpenProject => {
                    if let Some(job) = self.camera_solve.take() {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                    self.open();
                }
                Action::OpenRecentProject(path) => {
                    if let Some(job) = self.camera_solve.take() {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                    if path.is_file() {
                        self.load_project(&path);
                    } else {
                        // Drop the entry the moment it is known to be dead;
                        // the menu had already greyed it out.
                        self.preferences.forget_recent(&path);
                        let _ = self.preferences.save();
                        self.status = format!("recent project is gone: {}", path.display());
                    }
                }
                Action::ClearRecentProjects => {
                    self.preferences.recent_projects.clear();
                    match self.preferences.save() {
                        Ok(()) => self.status = "recent projects cleared".into(),
                        Err(error) => {
                            self.status = format!("could not save preferences: {error}")
                        }
                    }
                }
                Action::ImportMedia => self.import_media(),
                Action::DetectSequence(id, path, manual) => {
                    if !self.offer_sequence(id, &path) && manual {
                        self.status = if path.contains('#') || path.contains("%0") {
                            "Seq: this path is already a frame pattern".into()
                        } else {
                            format!("Seq: no numbered series found next to {}", path)
                        };
                    }
                }
                Action::CreateChannelManagers(id) => self.create_channel_managers(id),
                Action::BuildFileProxies(id) => self.build_file_proxies(id),
                Action::RenameNode(id, name) => self.rename_node(id, name),
                Action::SaveNodePreset(id, name) => self.save_node_preset(id, name),
                Action::LoadNodePreset(id, name) => self.load_node_preset(id, name),
                Action::DeleteNodePreset(kind, name) => self.delete_node_preset(kind, name),
                Action::SetToolIconScale(scale) => {
                    self.preferences.tool_icon_scale = scale.clamp(1.0, 3.0);
                    if let Err(error) = self.preferences.save() {
                        self.status = format!("could not save icon size: {error}");
                    } else {
                        self.status = format!("tool icons at {}×", self.preferences.tool_icon_scale);
                    }
                }
                Action::GoToKey(id, key, frame) => {
                    let before = self.project.current_frame;
                    let same_channel = self
                        .anim
                        .selected
                        .as_ref()
                        .is_some_and(|(node, param)| *node == id && param == &key);
                    let component = if same_channel {
                        self.anim.active_component
                    } else {
                        0
                    };
                    let index = self.project.graph.node(id).and_then(|node| {
                        node.param(&key).and_then(|p| {
                            p.keys
                                .iter()
                                .position(|k| (k.frame - frame as f32).abs() < 0.5)
                        })
                    });
                    let component = self
                        .project
                        .graph
                        .node(id)
                        .and_then(|node| node.param(&key))
                        .map(|p| {
                            component.min(p.value.component_count().saturating_sub(1))
                        })
                        .unwrap_or(0);
                    self.project.current_frame = frame;
                    self.anim.select_key(id, key.clone(), index, component);
                    if frame_change_needs_rebuild(before, frame) {
                        self.dirty = true;
                    }
                    self.status = format!("{}: key at frame {}", key, frame);
                }
                Action::PickColor(id, key) => {
                    let label = self
                        .project
                        .graph
                        .node(id)
                        .and_then(|node| node.param(&key))
                        .map(|p| p.label.clone());
                    if let Some(label) = label {
                        self.color_picker = Some(ColorPickerTarget { node: id, key });
                        self.status = format!("Pick a viewer pixel for {} · Esc to cancel", label);
                    }
                }
                Action::ApplyPickedColor(id, key, value) => {
                    let frame = self.project.current_frame;
                    let auto_key = self.auto_key;
                    let label = self.project.graph.node_mut(id).and_then(|node| {
                        apply_picked_color(node, &key, value, frame, auto_key)
                    });
                    self.color_picker = None;
                    self.viewer.clear_color_pick();
                    if let Some(label) = label {
                        self.dirty = true;
                        self.status = format!("{} sampled from viewer", label);
                    }
                }
                Action::CancelColorPick => {
                    self.color_picker = None;
                    self.crypto_picker = None;
                    self.viewer.clear_color_pick();
                    self.status = "colour pick cancelled".into();
                }
                Action::PickCrypto(id) => {
                    self.color_picker = None;
                    self.crypto_picker = Some(id);
                    self.status = "Click a Cryptomatte object in the viewer · Esc to cancel".into();
                }
                Action::ApplyCryptoPick(id, uv) => {
                    self.apply_crypto_pick(id, uv);
                }
                Action::SaveProject => {
                    self.save(false);
                }
                Action::SaveProjectAs => {
                    self.save(true);
                }
                Action::OpenPreferences => self.preferences_open = true,
                Action::Quit => self.request_quit(ctx),
            }
        }
    }

    fn menu(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        egui::TopBottomPanel::top("menubar")
            .exact_height(24.0)
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(48, 48, 48))
                    .inner_margin(egui::Margin::symmetric(4.0, 2.0)),
            )
            .show(ctx, |ui| {
                egui::menu::bar(ui, |ui| {
                    ui.menu_button(RichText::new("File").color(theme::TEXT), |ui| {
                        if ui.button("New").clicked() {
                            actions.push(Action::NewProject);
                            ui.close_menu();
                        }
                        if ui.button("Open…    Ctrl+O").clicked() {
                            actions.push(Action::OpenProject);
                            ui.close_menu();
                        }
                        ui.menu_button(RichText::new("Open Recent").color(theme::TEXT), |ui| {
                            let recents = self.preferences.recent_projects.clone();
                            match recent_menu_items(ui, &recents) {
                                RecentChoice::Open(path) => {
                                    actions.push(Action::OpenRecentProject(path));
                                    ui.close_menu();
                                }
                                RecentChoice::Clear => {
                                    actions.push(Action::ClearRecentProjects);
                                    ui.close_menu();
                                }
                                RecentChoice::None => {}
                            }
                        });
                        if ui.button("Import Media…").clicked() {
                            actions.push(Action::ImportMedia);
                            ui.close_menu();
                        }
                        if ui.button("Project Settings…    P").clicked() {
                            self.right_tab = RightTab::Project;
                            ui.close_menu();
                        }
                        if ui.button("Save    Ctrl+S").clicked() {
                            actions.push(Action::SaveProject);
                            ui.close_menu();
                        }
                        if ui.button("Save As…").clicked() {
                            actions.push(Action::SaveProjectAs);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Render Current Frame").clicked() {
                            actions.push(Action::RenderCurrent);
                            ui.close_menu();
                        }
                        if ui.button("Render Range").clicked() {
                            actions.push(Action::RenderRange(None));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Quit").clicked() {
                            actions.push(Action::Quit);
                            ui.close_menu();
                        }
                    });
                    ui.menu_button(RichText::new("Edit").color(theme::TEXT), |ui| {
                        let undo_label = RichText::new("Undo (Ctrl+Z)").color(theme::TEXT);
                        if ui
                            .add_enabled(!self.history.past.is_empty(), egui::Button::new(undo_label))
                            .clicked()
                        {
                            actions.push(Action::Undo);
                            ui.close_menu();
                        }
                        let redo_label = RichText::new("Redo (Ctrl+Shift+Z)").color(theme::TEXT);
                        if ui
                            .add_enabled(
                                !self.history.future.is_empty(),
                                egui::Button::new(redo_label),
                            )
                            .clicked()
                        {
                            actions.push(Action::Redo);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Copy Nodes    Ctrl+C").clicked() {
                            actions.push(Action::CopyNodes);
                            ui.close_menu();
                        }
                        if ui.button("Paste Nodes    Ctrl+V").clicked() {
                            actions.push(Action::PasteNodes);
                            ui.close_menu();
                        }
                        if ui.button("Create Instance    Alt+I").clicked() {
                            let ids = if self.graph.selection.is_empty() {
                                self.project.selected.into_iter().collect()
                            } else {
                                self.graph.selection.clone()
                            };
                            actions.push(Action::CreateInstances(ids));
                            ui.close_menu();
                        }
                        if ui.button("Delete Selected").clicked() {
                            if let Some(id) = self.project.selected {
                                actions.push(Action::Delete(id));
                            }
                            ui.close_menu();
                        }
                        if ui.button("Duplicate Selected").clicked() {
                            if let Some(id) = self.project.selected {
                                actions.push(Action::Duplicate(id));
                            }
                            ui.close_menu();
                        }
                        if ui.button("Disconnect Inputs").clicked() {
                            if let Some(id) = self.project.selected {
                                actions.push(Action::Disconnect(id, usize::MAX));
                            }
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Preferences…").clicked() {
                            actions.push(Action::OpenPreferences);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .button("Save selection as Custool...")
                            .on_hover_text("Save the selected nodes as a reusable .custools file")
                            .clicked()
                        {
                            let ids = if self.graph.selection.is_empty() {
                                self.project.selected.into_iter().collect()
                            } else {
                                self.graph.selection.clone()
                            };
                            actions.push(Action::ExportCustools(ids));
                            ui.close_menu();
                        }
                    });
                    ui.menu_button(RichText::new("Tools").color(theme::TEXT), |ui| {
                        for cat in Category::ALL {
                            ui.menu_button(cat.name(), |ui| {
                                if cat == Category::Ofx {
                                    egui::ScrollArea::vertical()
                                        .max_height(420.0)
                                        .auto_shrink([false, true])
                                        .show(ui, |ui| {
                                            for (id, label) in crate::ofx::plugin_list() {
                                                let caption = if label.is_empty() {
                                                    id.clone()
                                                } else {
                                                    label
                                                };
                                                if ui.button(caption).on_hover_text(&id).clicked() {
                                                    actions.push(Action::AddOfx(id));
                                                    ui.close_menu();
                                                }
                                            }
                                        });
                                } else {
                                    for k in NodeKind::creatable_of_category(cat) {
                                        if ui.button(k.class_name()).clicked() {
                                            actions.push(Action::AddNodeAuto(k));
                                            ui.close_menu();
                                        }
                                    }
                                }
                            });
                        }
                    });
                    ui.menu_button(RichText::new("Viewers").color(theme::TEXT), |ui| {
                        let duplicate_label = if self.duplicate_viewer_open() {
                            "Close Duplicated Viewer Window"
                        } else {
                            "Duplicate Viewer Window"
                        };
                        if ui
                            .button(duplicate_label)
                            .on_hover_text(
                                "Open a read-only copy of the current Viewer in its own native window, for a control monitor",
                            )
                            .clicked()
                        {
                            actions.push(Action::ToggleDuplicateViewer);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Fit").clicked() {
                            self.viewer.fit = true;
                            ui.close_menu();
                        }
                        if ui.button("Actual Pixels 1:1").clicked() {
                            self.viewer.zoom = 1.0;
                            self.viewer.pan = egui::Vec2::ZERO;
                            self.viewer.fit = false;
                            ui.close_menu();
                        }
                        ui.separator();
                        for &(channel, name) in viewer::VIEWER_CHANNELS {
                            if ui
                                .selectable_label(self.viewer.channel == channel, name)
                                .clicked()
                            {
                                self.viewer.channel = channel;
                                self.dirty = true;
                                ui.close_menu();
                            }
                        }
                        ui.separator();
                        if ui
                            .selectable_label(self.viewer.checker, "Checkerboard")
                            .clicked()
                        {
                            self.viewer.checker = !self.viewer.checker;
                            ui.close_menu();
                        }
                        ui.separator();
                        let gpu_ok = self
                            .gpu
                            .as_ref()
                            .map(|g| g.available())
                            .unwrap_or(false);
                        if gpu_ok {
                            if ui
                                .selectable_label(
                                    self.gpu_preview_enabled,
                                    "GPU Preview (shader chain)",
                                )
                                .on_hover_text(
                                    "Draw supported nodes through a transient GPU texture. \
                                     Export, tracking and OFX still use the CPU renderer.",
                                )
                                .clicked()
                            {
                                self.gpu_preview_enabled = !self.gpu_preview_enabled;
                                self.dirty = true;
                                ui.close_menu();
                            }
                        } else {
                            let reason = self
                                .gpu
                                .as_ref()
                                .and_then(|g| g.last_error())
                                .unwrap_or("no OpenGL context");
                            ui.add_enabled(false, egui::Button::new("GPU Preview (unavailable)"))
                                .on_hover_text(reason.to_string());
                        }
                        ui.separator();
                        for (label, scale) in [
                            ("Interaction proxy: Full", 1.0),
                            ("Interaction proxy: 1/2", 0.5),
                            ("Interaction proxy: 1/4", 0.25),
                            ("Interaction proxy: 1/8", 0.125),
                        ] {
                            if ui
                                .selectable_label((self.proxy - scale).abs() < 1e-3, label)
                                .clicked()
                            {
                                self.proxy = scale;
                                self.dirty = true;
                                ui.close_menu();
                            }
                        }
                        ui.separator();
                        if ui
                            .selectable_label(
                                self.node_tab != NodeTab::Graph,
                                "Animation Editors",
                            )
                            .on_hover_text("Dope sheet and curve editor in the node view (A)")
                            .clicked()
                        {
                            self.node_tab = if self.node_tab == NodeTab::Graph {
                                NodeTab::Dope
                            } else {
                                NodeTab::Graph
                            };
                            ui.close_menu();
                        }
                    });
                    ui.menu_button(RichText::new("Render").color(theme::TEXT), |ui| {
                        if ui.button("Render Current Frame").clicked() {
                            actions.push(Action::RenderCurrent);
                            ui.close_menu();
                        }
                        if ui.button("Render Range").clicked() {
                            actions.push(Action::RenderRange(None));
                            ui.close_menu();
                        }
                        if ui.button("Cancel Range Render").clicked() {
                            actions.push(Action::CancelRender);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Clear Image Cache").clicked() {
                            self.renderer.clear_files();
                            self.dirty = true;
                            ui.close_menu();
                        }
                    });
                    ui.menu_button(RichText::new("Workspace").color(theme::TEXT), |ui| {
                        for (workspace, label, hint) in WORKSPACES {
                            if ui
                                .selectable_label(self.workspace == workspace, label)
                                .on_hover_text(hint)
                                .clicked()
                            {
                                self.workspace = workspace;
                                self.maximized_pane = None;
                                ui.close_menu();
                            }
                        }
                        ui.separator();
                        if ui.button("Reset panes in this workspace").clicked() {
                            let key = self.workspace.key();
                            *self.preferences.panes.for_workspace_mut(key) =
                                crate::model::WorkspacePanes::default();
                            self.maximized_pane = None;
                            if let Err(error) = self.preferences.save() {
                                self.status = format!("cannot save pane layout: {error}");
                            }
                            ui.close_menu();
                        }
                    });
                    ui.menu_button(RichText::new("Help").color(theme::TEXT), |ui| {
                        if ui.button("About Noda").clicked() {
                            self.about = true;
                            ui.close_menu();
                        }
                        ui.separator();
                        ui.hyperlink_to(
                            "Replay font (free)",
                            "https://www.dafont.com/replay.font",
                        );
                    });

                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{}  ·  {}",
                                    self.project.name,
                                    self.path
                                        .as_ref()
                                        .map(|p| p.display().to_string())
                                        .unwrap_or_else(|| "unsaved".into())
                                ))
                                .size(theme::scaled(9.0))
                                .color(theme::TEXT_FAINT),
                            );
                        },
                    );
                });
            });
    }

    /// Empty strip below the status line so the window edge has breathing room.
    fn bottom_margin(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("bottom_margin")
            .exact_height(10.0)
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(36, 36, 36))
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |_| {});
    }

    fn timeline_contents(&mut self, ui: &mut egui::Ui) {
        let before = self.project.current_frame;
        let selected = self.selected_ids();
        let key_frames = timeline::key_frames(&self.project, &selected);
        let format_changed = timeline::show(
            ui,
            &mut self.project.format,
            &mut self.project.current_frame,
            &mut self.timeline,
            &key_frames,
        );
        if format_changed || frame_change_needs_rebuild(before, self.project.current_frame) {
            self.dirty = true;
        }
    }

    fn timeline_panel(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("timeline")
            .exact_height(64.0)
            .frame(timeline_frame())
            .show(ctx, |ui| self.timeline_contents(ui));
    }

    fn status_bar(&mut self, ctx: &egui::Context) {
        let progress = self.range.as_ref().map(|r| {
            (
                (r.done as f32 / r.total.max(1) as f32).clamp(0.0, 1.0),
                r.done,
                r.total,
            )
        });
        let (iw, ih) = self
            .image
            .as_ref()
            .map(|i| (i.w, i.h))
            .unwrap_or((self.project.format.width as usize, self.project.format.height as usize));
        let quality = if self.preview_active {
            format!("proxy {}%", (self.proxy * 100.0).round() as u32)
        } else {
            "full".into()
        };
        let quality = if self.gpu_frame.is_some() {
            format!("{} · GPU", quality)
        } else {
            quality
        };
        egui::TopBottomPanel::bottom("status")
            .exact_height(20.0)
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(44, 44, 44))
                    .inner_margin(egui::Margin::symmetric(6.0, 1.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(
                        RichText::new(&self.status)
                            .size(theme::scaled(9.5))
                            .color(theme::TEXT_DIM),
                    );
                    if let Some((x, y, c)) = self.hover {
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                "px {x},{y}   {:.3} {:.3} {:.3} {:.3}",
                                c[0], c[1], c[2], c[3]
                            ))
                            .size(theme::scaled(9.5))
                            .monospace()
                            .color(theme::TEXT_FAINT),
                        );
                    }
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} nodes  ·  {}x{} ({})  ·  {:.1} ms",
                                    self.project.graph.nodes.len(),
                                    iw,
                                    ih,
                                    quality,
                                    self.last_render_ms
                                ))
                                .size(theme::scaled(9.5))
                                .color(theme::TEXT_FAINT),
                            );
                            if let Some((fraction, done, total)) = progress {
                                ui.add(
                                    egui::ProgressBar::new(fraction)
                                        .desired_width(110.0)
                                        .show_percentage(),
                                )
                                .on_hover_text(format!("rendered {}/{} frames", done, total));
                            }
                        },
                    );
                });
            });
    }

    /// Left column: node graph and animation editors as tabs.
    fn node_panel(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if self.pane_detached(PaneKind::Graph) {
            return;
        }
        // The two sides share the width: widening one shrinks the other.
        let left_w = (ctx.screen_rect().width() - self.right_w - SPLITTER_W).max(LEFT_MIN_W);
        egui::SidePanel::left("node_panel")
            .resizable(false)
            .exact_width(left_w)
            .frame(flat_panel_frame())
            .show(ctx, |ui| self.node_panel_contents(ui, actions));
    }

    /// Curved/straight noodle buttons, using the two supplied PNGs. Textures
    /// are decoded once and reused by every graph header in every workspace.
    fn noodle_style_buttons(&mut self, ui: &mut egui::Ui) {
        let icons = self.noodle_icons.get_or_insert_with(|| {
            let load = |bytes: &'static [u8], name: &str| {
                let decoded = image::load_from_memory(bytes).expect("embedded noodle icon");
                let rgba = decoded.to_rgba8();
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [rgba.width() as usize, rgba.height() as usize],
                    rgba.as_raw(),
                );
                ui.ctx()
                    .load_texture(name, image, egui::TextureOptions::LINEAR)
            };
            [
                load(include_bytes!("../assets/Curv.png"), "noodle-curved"),
                load(include_bytes!("../assets/Lin.png"), "noodle-straight"),
            ]
        });
        for (texture, (style, tooltip)) in icons.iter().zip([
            (graphview::NoodleStyle::Curved, "Curved noodles"),
            (graphview::NoodleStyle::Straight, "Straight noodles"),
        ]) {
            let active = self.graph.noodle_style == style;
            let size = egui::Vec2::splat(17.0);
            let response = ui.add(
                egui::Button::image(
                    egui::Image::new((texture.id(), texture.size_vec2()))
                        .fit_to_exact_size(size)
                        .tint(if active { theme::ACCENT } else { theme::TEXT }),
                )
                .frame(active)
                .min_size(size),
            );
            if response.clicked() {
                self.graph.noodle_style = style;
            }
            response.on_hover_text(tooltip);
        }
    }

    fn node_panel_contents(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            panel_label(ui, "NODE VIEW");
            ui.separator();
            for (tab, label) in [
                (NodeTab::Graph, "Graph"),
                (NodeTab::Dope, "Dope Sheet"),
                (NodeTab::Curve, "Curve Editor"),
            ] {
                let color = if self.node_tab == tab {
                    Color32::WHITE
                } else {
                    theme::TEXT
                };
                if ui
                    .selectable_label(self.node_tab == tab, RichText::new(label).color(color))
                    .on_hover_text(match tab {
                        NodeTab::Graph => "Node graph",
                        NodeTab::Dope => "Dope sheet (A)",
                        NodeTab::Curve => "Curve editor (A)",
                    })
                    .clicked()
                {
                    self.node_tab = tab;
                    match tab {
                        NodeTab::Dope => self.anim.tab = anim::AnimTab::Dope,
                        NodeTab::Curve => self.anim.tab = anim::AnimTab::Curve,
                        NodeTab::Graph => {}
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.pane_buttons(ui, PaneKind::Graph);
                if ui.small_button("Fit").clicked() {
                    self.graph.needs_fit = true;
                }
                self.noodle_style_buttons(ui);
            });
        });
        ui.add_space(2.0);
        match self.node_tab {
            NodeTab::Graph => self.graph_contents(ui, actions),
            NodeTab::Dope | NodeTab::Curve => {
                if anim::show(ui, &mut self.project, &mut self.anim) {
                    self.dirty = true;
                }
            }
        }
    }

    /// Plain graph pane used by the alternative workspaces, with no tab strip.
    fn graph_pane(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            panel_label(ui, "NODE GRAPH");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.pane_buttons(ui, PaneKind::Graph);
                if ui.small_button("Fit").clicked() {
                    self.graph.needs_fit = true;
                }
                self.noodle_style_buttons(ui);
            });
        });
        ui.add_space(2.0);
        self.graph_contents(ui, actions);
    }

    fn graph_contents(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let selected = self.project.selected;
        let selection = self.graph.selection.clone();
        let viewer_id = self.project.viewer;
        graphview::show(
            ui,
            &mut self.graph,
            &mut self.project.graph,
            selected,
            &selection,
            viewer_id,
            &self.thumbs,
            actions,
            self.path.as_deref().and_then(Path::parent),
        );
    }

    /// Right side: viewers on top, tools and parameters in a bottom row.
    fn main_area(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show(ctx, |ui| {
                self.splitter_strip_inside(ui);

                let h = ui.available_height();
                self.bottom_max = (h - 150.0).max(140.0);
                self.bottom_h = self.bottom_h.clamp(140.0, self.bottom_max);

                egui::TopBottomPanel::bottom("bottom_row")
                    .exact_height(self.bottom_h)
                    .frame(egui::Frame::none())
                    .show_inside(ui, |ui| {
                        self.bottom_row(ui, actions);
                    });
                // Gutter above the tools/parameters row.
                egui::TopBottomPanel::bottom("row_gutter")
                    .exact_height(SPLITTER_W)
                    .frame(egui::Frame::none().fill(theme::BG_DARK))
                    .show_inside(ui, |ui| {
                        let rect = ui.max_rect();
                        self.row_splitter_rect = Some(rect);
                        let color = if self.dragging_row {
                            theme::ACCENT
                        } else {
                            egui::Color32::from_rgb(36, 36, 36)
                        };
                        let y = rect.center().y;
                        ui.painter().line_segment(
                            [
                                egui::pos2(rect.left() + 3.0, y),
                                egui::pos2(rect.right() - 3.0, y),
                            ],
                            egui::Stroke::new(1.0_f32, color),
                        );
                    });

                if !self.pane_detached(PaneKind::Viewer) {
                    egui::CentralPanel::default()
                        .frame(flat_panel_frame())
                        .show_inside(ui, |ui| {
                            self.viewer_panel(ui, actions);
                        });
                }
            });
    }

    /// The three alternative layouts are built inside one central area. The
    /// classic layout keeps its original global panels and splitters.
    fn workspace_area(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show(ctx, |ui| match self.workspace {
                Workspace::WideGraph => self.wide_graph(ui, actions),
                Workspace::ViewerLeft => self.viewer_left(ui, actions),
                Workspace::GraphLeft => self.graph_left(ui, actions),
                Workspace::Classic => {}
            });
    }

    /// Ctrl/Cmd+Space: remember the current layout, show only the viewer and
    /// the timeline, then restore exactly that layout on the next press.
    fn toggle_fullscreen_viewer(&mut self) {
        toggle_fullscreen_state(
            &mut self.fullscreen_viewer,
            &mut self.workspace,
            &mut self.workspace_before_fullscreen,
        );
        self.maximized_pane = None;
    }

    // --- Detachable panes -------------------------------------------------

    fn pane_window(&self, pane: PaneKind) -> PaneWindow {
        *self
            .preferences
            .panes
            .for_workspace(self.workspace.key())
            .pane(pane)
    }

    fn store_pane_window(&mut self, pane: PaneKind, state: PaneWindow, save_now: bool) {
        *self
            .preferences
            .panes
            .for_workspace_mut(self.workspace.key())
            .pane_mut(pane) = state;
        if save_now {
            if let Err(error) = self.preferences.save() {
                self.status = format!("cannot save pane layout: {error}");
            }
            self.pane_layout_dirty = false;
        } else {
            self.pane_layout_dirty = true;
        }
    }

    fn pane_detached(&self, pane: PaneKind) -> bool {
        self.pane_window(pane).detached
    }

    /// The extra control Viewer has no docked form: `detached` simply means
    /// its native window is open.
    fn duplicate_viewer_open(&self) -> bool {
        self.pane_detached(PaneKind::ViewerMirror)
    }

    fn set_duplicate_viewer_open(&mut self, open: bool) {
        let mut state = self.pane_window(PaneKind::ViewerMirror);
        state.detached = open;
        if !open {
            state.maximized = false;
        }
        self.store_pane_window(PaneKind::ViewerMirror, state, true);
        self.status = if open {
            "control Viewer opened — move it to the monitor you want".into()
        } else {
            "control Viewer closed".into()
        };
    }

    fn toggle_duplicate_viewer(&mut self) {
        let open = !self.duplicate_viewer_open();
        self.set_duplicate_viewer_open(open);
    }

    /// Header shared by docked and floating versions of a pane.
    fn pane_header(&mut self, ui: &mut egui::Ui, pane: PaneKind, title: &str) {
        ui.horizontal(|ui| {
            panel_label(ui, title);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.pane_buttons(ui, pane);
            });
        });
    }

    /// Detach/attach and maximize controls. Both are drawn as vector icons so
    /// they do not depend on a font containing arrow glyphs.
    fn pane_buttons(&mut self, ui: &mut egui::Ui, pane: PaneKind) {
        let mut state = self.pane_window(pane);
        if pane == PaneKind::Viewer {
            let label = if self.duplicate_viewer_open() {
                "Close monitor"
            } else {
                "Duplicate"
            };
            if ui
                .small_button(label)
                .on_hover_text(if self.duplicate_viewer_open() {
                    "Close the extra control Viewer window"
                } else {
                    "Open an extra Viewer window that follows this picture, so you can keep editing here"
                })
                .clicked()
            {
                self.toggle_duplicate_viewer();
            }
        }
        if pane_detach_button(ui, state.detached)
            .on_hover_text(if state.detached {
                "Dock pane back into the workspace"
            } else {
                "Detach pane into its own window (can be moved to another screen)"
            })
            .clicked()
        {
            state.detached = !state.detached;
            if !state.detached {
                state.maximized = false;
                if self.maximized_pane == Some(pane) {
                    self.maximized_pane = None;
                }
            }
            self.store_pane_window(pane, state, true);
        }
        if pane_maximize_button(ui, state.maximized)
            .on_hover_text(if state.maximized {
                "Restore pane"
            } else {
                "Make this pane fill the window"
            })
            .clicked()
        {
            if state.detached {
                state.maximized = !state.maximized;
                self.store_pane_window(pane, state, true);
            } else {
                self.maximized_pane = if self.maximized_pane == Some(pane) {
                    None
                } else {
                    Some(pane)
                };
            }
        }
    }

    /// Render one pane's content. Used by both the docked layout and its
    /// native floating window, so a pane never has two implementations.
    fn pane_contents(&mut self, pane: PaneKind, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        match pane {
            PaneKind::Graph => self.node_panel_contents(ui, actions),
            PaneKind::Viewer => self.viewer_panel(ui, actions),
            PaneKind::ViewerMirror => self.viewer_mirror_panel(ui),
            PaneKind::Params => self.inspector(ui, actions),
            PaneKind::Tools => {
                self.pane_header(ui, pane, "TOOLS");
                shelf::show(
                    ui,
                    &mut self.shelf,
                    actions,
                    self.path.as_deref().and_then(Path::parent),
                    self.preferences.tool_icon_scale,
                );
            }
            PaneKind::Anim => self.bottom_tabs(ui, actions),
        }
    }

    /// One native OS window per detached pane. egui keeps the geometry, so a
    /// pane can sit on a second monitor and comes back there next session.
    fn show_floating_panes(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        for pane in PaneKind::ALL {
            if !self.pane_detached(pane) {
                continue;
            }
            let mut state = self.pane_window(pane);
            let before = state;
            let id = egui::ViewportId::from_hash_of(format!("noda-pane-{pane:?}"));
            let builder = egui::ViewportBuilder::default()
                .with_title(format!("Noda — {}", pane.label()))
                .with_position(Pos2::new(state.x, state.y))
                .with_inner_size(egui::vec2(
                    state.width.max(320.0),
                    state.height.max(240.0),
                ))
                .with_min_inner_size(egui::vec2(320.0, 240.0))
                .with_maximized(state.maximized)
                .with_resizable(true);
            let mut close_requested = false;
            ctx.show_viewport_immediate(id, builder, |child_ctx, class| {
                let info = child_ctx.input(|i| i.viewport().clone());
                if info.close_requested() {
                    close_requested = true;
                    return;
                }
                state.maximized = info.maximized.unwrap_or(state.maximized);
                if !state.maximized {
                    // `with_position` wants the outer frame; `with_inner_size`
                    // wants the client area. Mixing the two would drift the
                    // window down by the title-bar height on every frame.
                    if let Some(rect) = info.outer_rect {
                        state.x = rect.min.x;
                        state.y = rect.min.y;
                    }
                    if let Some(rect) = info.inner_rect {
                        let w = rect.width();
                        let h = rect.height();
                        if w > 0.0 && h > 0.0 {
                            state.width = w;
                            state.height = h;
                        }
                    }
                }
                if class == egui::ViewportClass::Embedded {
                    // Backends without native viewports still get a movable
                    // in-app window rather than a duplicate pane.
                    egui::Window::new(pane.label()).show(child_ctx, |ui| {
                        self.pane_contents(pane, ui, actions);
                    });
                } else {
                    egui::CentralPanel::default()
                        .frame(flat_panel_frame())
                        .show(child_ctx, |ui| self.pane_contents(pane, ui, actions));
                }
            });
            if close_requested {
                state.detached = false;
                state.maximized = false;
                if self.maximized_pane == Some(pane) {
                    self.maximized_pane = None;
                }
            }
            if state != before {
                self.store_pane_window(pane, state, close_requested);
            }
        }
    }

    /// Apply divider drags before the panels are laid out, like the classic
    /// workspace does, so a pane reacts in the same frame it is resized.
    fn workspace_input(&mut self, ctx: &egui::Context) {
        let layouts: [(Workspace, usize); 3] = [
            (Workspace::WideGraph, 0),
            (Workspace::ViewerLeft, 1),
            (Workspace::GraphLeft, 2),
        ];
        // Ratios live in separate fields; gather mutable references explicitly.
        let current = self.workspace;
        let Self {
            wide,
            viewer_left,
            graph_left,
            ..
        } = self;
        let active = layouts.into_iter().find(|(ws, _)| *ws == current);
        if let Some((_, index)) = active {
            let layout = match index {
                0 => wide,
                1 => viewer_left,
                _ => graph_left,
            };
            for (i, splitter) in layout.splitters.iter_mut().enumerate() {
                let cursor = if i == 1 {
                    egui::CursorIcon::ResizeVertical
                } else {
                    egui::CursorIcon::ResizeHorizontal
                };
                if let Some(delta) = gutter_drag(ctx, splitter.rect, &mut splitter.dragging, cursor) {
                    let denom = splitter.denom;
                    if denom > 1.0 {
                        let move_px = if i == 1 { delta.y } else { delta.x };
                        let min_px = if i == 1 { 150.0 } else { 320.0 };
                        let other_min = if i == 1 { 120.0 } else { 240.0 };
                        let next = layout.ratios[i] + move_px / denom;
                        layout.ratios[i] = split_size(denom, next, min_px, other_min) / denom;
                    }
                }
            }
        }
    }

    /// Workspace 1: full-height graph, wide centre viewer, parameters right.
    fn wide_graph(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let total_w = ui.available_width();
        let mut split = self.wide;
        let mut top_split = split.splitters[1];
        let mut viewer_split = split.splitters[2];
        let graph_w = split_size(total_w, split.ratios[0], 300.0, 420.0);
        if !self.pane_detached(PaneKind::Graph) {
            egui::SidePanel::left("w1_graph")
                .exact_width(graph_w)
                .frame(flat_panel_frame())
                .show_inside(ui, |ui| self.graph_pane(ui, actions));
            alt_vertical_gutter(ui, &mut split.splitters[0], total_w, "w1_graph_gutter");
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show_inside(ui, |ui| {
                let total_h = ui.available_height();
                let top = split_size(total_h, split.ratios[1], 220.0, 150.0);
                egui::TopBottomPanel::top("w1_top")
                    .exact_height(top)
                    .frame(egui::Frame::none())
                    .show_inside(ui, |ui| {
                        let inner_w = ui.available_width();
                        let viewer_w = split_size(inner_w, split.ratios[2], 360.0, 260.0);
                        if !self.pane_detached(PaneKind::Viewer) {
                            egui::SidePanel::left("w1_viewer")
                                .exact_width(viewer_w)
                                .frame(flat_panel_frame())
                                .show_inside(ui, |ui| self.viewer_panel(ui, actions));
                            alt_vertical_gutter(
                                ui,
                                &mut viewer_split,
                                inner_w,
                                "w1_viewer_gutter",
                            );
                        }
                        if !self.pane_detached(PaneKind::Params) {
                            egui::CentralPanel::default()
                                .frame(flat_panel_frame())
                                .show_inside(ui, |ui| self.inspector(ui, actions));
                        }
                    });
                alt_horizontal_gutter(ui, &mut top_split, total_h, "w1_top_gutter");
                egui::TopBottomPanel::top("w1_timeline")
                    .exact_height(64.0)
                    .frame(timeline_frame())
                    .show_inside(ui, |ui| self.timeline_contents(ui));
                if !self.pane_detached(PaneKind::Anim) {
                    egui::CentralPanel::default()
                        .frame(flat_panel_frame())
                        .show_inside(ui, |ui| self.bottom_tabs(ui, actions));
                }
            });
        split.splitters[1] = top_split;
        split.splitters[2] = viewer_split;
        self.wide = split;
    }

    /// Workspace 3: viewer left, node graph right. The top and bottom columns
    /// have independent widths, so either divider can move on its own.
    fn viewer_left(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let total_w = ui.available_width();
        let total_h = ui.available_height();
        let mut split = self.viewer_left;
        let mut top_split = split.splitters[0];
        let mut row_split = split.splitters[1];
        let mut bottom_split = split.splitters[2];
        let top_left = split_size(total_w, split.ratios[0], 360.0, 320.0);
        let bottom_left = split_size(total_w, split.ratios[2], 360.0, 320.0);
        let top = split_size(total_h, split.ratios[1], 220.0, 180.0);
        egui::TopBottomPanel::top("w3_top")
            .exact_height(top)
            .frame(egui::Frame::none())
            .show_inside(ui, |ui| {
                if !self.pane_detached(PaneKind::Viewer) {
                    egui::SidePanel::left("w3_viewer")
                        .exact_width(top_left)
                        .frame(flat_panel_frame())
                        .show_inside(ui, |ui| self.viewer_panel(ui, actions));
                    alt_vertical_gutter(ui, &mut top_split, total_w, "w3_top_gutter");
                }
                if !self.pane_detached(PaneKind::Graph) {
                    egui::CentralPanel::default()
                        .frame(flat_panel_frame())
                        .show_inside(ui, |ui| self.graph_pane(ui, actions));
                }
            });
        alt_horizontal_gutter(ui, &mut row_split, total_h, "w3_row_gutter");
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show_inside(ui, |ui| {
                if !self.pane_detached(PaneKind::Anim) {
                    egui::SidePanel::left("w3_left")
                        .exact_width(bottom_left)
                        .frame(egui::Frame::none())
                        .show_inside(ui, |ui| {
                            egui::TopBottomPanel::top("w3_timeline")
                                .exact_height(64.0)
                                .frame(timeline_frame())
                                .show_inside(ui, |ui| self.timeline_contents(ui));
                            egui::CentralPanel::default()
                                .frame(flat_panel_frame())
                                .show_inside(ui, |ui| self.bottom_tabs(ui, actions));
                        });
                    alt_vertical_gutter(ui, &mut bottom_split, total_w, "w3_bottom_gutter");
                }
                if !self.pane_detached(PaneKind::Params) {
                    egui::CentralPanel::default()
                        .frame(flat_panel_frame())
                        .show_inside(ui, |ui| self.inspector(ui, actions));
                }
            });
        split.splitters[0] = top_split;
        split.splitters[1] = row_split;
        split.splitters[2] = bottom_split;
        self.viewer_left = split;
    }

    /// Workspace 4: node graph left, viewer right. The top graph and bottom
    /// parameter column resize independently.
    fn graph_left(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let total_w = ui.available_width();
        let total_h = ui.available_height();
        let mut split = self.graph_left;
        let mut top_split = split.splitters[0];
        let mut row_split = split.splitters[1];
        let mut bottom_split = split.splitters[2];
        let top_left = split_size(total_w, split.ratios[0], 320.0, 420.0);
        let bottom_left = split_size(total_w, split.ratios[2], 320.0, 420.0);
        let top = split_size(total_h, split.ratios[1], 220.0, 180.0);
        egui::TopBottomPanel::top("w4_top")
            .exact_height(top)
            .frame(egui::Frame::none())
            .show_inside(ui, |ui| {
                if !self.pane_detached(PaneKind::Graph) {
                    egui::SidePanel::left("w4_graph")
                        .exact_width(top_left)
                        .frame(flat_panel_frame())
                        .show_inside(ui, |ui| self.graph_pane(ui, actions));
                    alt_vertical_gutter(ui, &mut top_split, total_w, "w4_top_gutter");
                }
                if !self.pane_detached(PaneKind::Viewer) {
                    egui::CentralPanel::default()
                        .frame(flat_panel_frame())
                        .show_inside(ui, |ui| self.viewer_panel(ui, actions));
                }
            });
        alt_horizontal_gutter(ui, &mut row_split, total_h, "w4_row_gutter");
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show_inside(ui, |ui| {
                if !self.pane_detached(PaneKind::Params) {
                    egui::SidePanel::left("w4_params")
                        .exact_width(bottom_left)
                        .frame(flat_panel_frame())
                        .show_inside(ui, |ui| self.inspector(ui, actions));
                    alt_vertical_gutter(ui, &mut bottom_split, total_w, "w4_bottom_gutter");
                }
                if !self.pane_detached(PaneKind::Anim) {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::none())
                        .show_inside(ui, |ui| {
                            egui::TopBottomPanel::top("w4_timeline")
                                .exact_height(64.0)
                                .frame(timeline_frame())
                                .show_inside(ui, |ui| self.timeline_contents(ui));
                            egui::CentralPanel::default()
                                .frame(flat_panel_frame())
                                .show_inside(ui, |ui| self.bottom_tabs(ui, actions));
                        });
                }
            });
        split.splitters[0] = top_split;
        split.splitters[1] = row_split;
        split.splitters[2] = bottom_split;
        self.graph_left = split;
    }

    fn bottom_row(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let avail = ui.available_width();
        self.tools_max = (avail - RIGHT_MIN_W - SPLITTER_W).max(240.0);
        self.tools_w = self.tools_w.clamp(240.0, self.tools_max);

        if !self.pane_detached(PaneKind::Tools) {
            egui::SidePanel::left("tools_panel")
                .exact_width(self.tools_w)
                .frame(flat_panel_frame())
                .show_inside(ui, |ui| {
                    self.pane_header(ui, PaneKind::Tools, "TOOLS");
                    shelf::show(
                        ui,
                        &mut self.shelf,
                        actions,
                        self.path.as_deref().and_then(Path::parent),
                        self.preferences.tool_icon_scale,
                    );
                });
            // Gutter between tools and parameters.
            if !self.pane_detached(PaneKind::Params) {
                egui::SidePanel::left("tools_gutter")
                    .exact_width(SPLITTER_W)
                    .frame(egui::Frame::none().fill(theme::BG_DARK))
                    .show_inside(ui, |ui| {
                        let rect = ui.max_rect();
                        self.tools_splitter_rect = Some(rect);
                        let color = if self.dragging_tools {
                            theme::ACCENT
                        } else {
                            egui::Color32::from_rgb(36, 36, 36)
                        };
                        let x = rect.center().x;
                        ui.painter().line_segment(
                            [
                                egui::pos2(x, rect.top() + 3.0),
                                egui::pos2(x, rect.bottom() - 3.0),
                            ],
                            egui::Stroke::new(1.0_f32, color),
                        );
                    });
            }
        }

        if !self.pane_detached(PaneKind::Params) {
            egui::CentralPanel::default()
                .frame(flat_panel_frame())
                .show_inside(ui, |ui| self.inspector(ui, actions));
        }
    }

    /// Bottom panel used by the alternative workspaces: Tools, DopeSheet and
    /// GraphEditor share one tab strip.
    fn bottom_tabs(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        self.pane_header(ui, PaneKind::Anim, "ANIMATION");
        ui.horizontal(|ui| {
            for (tab, label) in [
                (BottomTab::Tools, "Tools"),
                (BottomTab::Dope, "DopeSheet"),
                (BottomTab::Graph, "GraphEditor"),
            ] {
                if ui
                    .selectable_label(self.bottom_tab == tab, label)
                    .clicked()
                {
                    self.bottom_tab = tab;
                    match tab {
                        BottomTab::Dope => self.anim.tab = anim::AnimTab::Dope,
                        BottomTab::Graph => self.anim.tab = anim::AnimTab::Curve,
                        BottomTab::Tools => {}
                    }
                }
            }
        });
        ui.separator();
        match self.bottom_tab {
            BottomTab::Tools => shelf::show(
                ui,
                &mut self.shelf,
                actions,
                self.path.as_deref().and_then(Path::parent),
                self.preferences.tool_icon_scale,
            ),
            BottomTab::Dope | BottomTab::Graph => {
                if anim::show(ui, &mut self.project, &mut self.anim) {
                    self.dirty = true;
                }
            }
        }
    }

    /// Natron-style A/B strip above the image. Both buffers are regular graph
    /// connections to the active Viewer node, so they persist with the project.
    fn draw_compare_bar(&self, ui: &mut egui::Ui, id: NodeId, actions: &mut Vec<Action>) {
        let Some(node) = self.project.graph.node(id) else {
            return;
        };
        if node.kind != NodeKind::Viewer {
            return;
        }
        let a = node.inputs.first().copied().flatten();
        let b = node.inputs.get(1).copied().flatten();
        let compare = node.b("compare");
        let mut wipe = node.f("wipe");
        let options: Vec<(NodeId, String)> = self
            .project
            .graph
            .nodes
            .iter()
            .map(|n| (n.id, n.name.clone()))
            .collect();
        let source_name = |slot: Option<NodeId>| -> String {
            slot.and_then(|id| options.iter().find(|(sid, _)| *sid == id))
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| "None".to_string())
        };

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(
                RichText::new("A:")
                    .size(theme::scaled(9.5))
                    .color(theme::TEXT_DIM),
            );
            egui::ComboBox::from_id_salt(("viewer-a", id))
                .width(108.0)
                .selected_text(source_name(a))
                .show_ui(ui, |ui| {
                    for (sid, name) in &options {
                        if ui.selectable_label(a == Some(*sid), name).clicked() {
                            actions.push(Action::SetViewerInput(id, 0, *sid));
                            ui.close_menu();
                        }
                    }
                });
            if ui.selectable_label(compare, "Compare A/B").clicked() {
                actions.push(Action::SetViewerCompare(id, !compare));
            }
            if compare {
                ui.label(
                    RichText::new("B:")
                        .size(theme::scaled(9.5))
                        .color(theme::TEXT_DIM),
                );
                egui::ComboBox::from_id_salt(("viewer-b", id))
                    .width(108.0)
                    .selected_text(source_name(b))
                    .show_ui(ui, |ui| {
                        for (sid, name) in &options {
                            if ui.selectable_label(b == Some(*sid), name).clicked() {
                                actions.push(Action::SetViewerInput(id, 1, *sid));
                                ui.close_menu();
                            }
                        }
                    });
                if ui
                    .add(
                        egui::DragValue::new(&mut wipe)
                            .speed(0.01)
                            .range(0.0..=1.0)
                            .suffix(" wipe"),
                    )
                    .changed()
                {
                    actions.push(Action::SetViewerWipe(id, wipe));
                }
            }
        });
    }

    /// The scene the 3D viewport should show. The pinned hub wins, then a
    /// selected 3D Scene or Scanline Render, then the one feeding the Viewer.
    fn scene_root(&self) -> Option<NodeId> {
        let g = &self.project.graph;
        for id in self.pinned_scene.into_iter().chain(self.project.selected) {
            if let Some(n) = g.node(id) {
                if n.kind == NodeKind::Scene3D || n.kind == NodeKind::ScanlineRender {
                    return Some(n.id);
                }
            }
        }
        if let Some(root) = self
            .active_viewer()
            .and_then(|v| upstream_of_kind(g, v, NodeKind::ScanlineRender))
        {
            return Some(root);
        }
        g.nodes.iter().find(|n| n.kind == NodeKind::ScanlineRender).map(|n| n.id)
    }

    /// The dedicated 3D viewport. It draws the same scene `ScanlineRender`
    /// rasterises, using egui meshes, so what you move is what renders.
    /// Selecting a 3D Scene node makes that node the scene root.
    fn scene_viewport(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>, pane: usize) {
        let Some(root) = self.scene_root() else {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.label("No 3D Scene in this project.");
                ui.label(
                    egui::RichText::new(
                        "Add a 3D Scene, wire a 3D Card into an Object input and a \
                         3D Camera into CAM, then render it with Scanline Render.",
                    )
                    .weak()
                    .small(),
                );
            });
            return;
        };
        // A 3D Scene root is already the scene; a Scanline Render still points
        // at its Scene socket. In both cases CAM comes from the hub upstream.
        let scene_slot = self.project.graph.node(root).and_then(|n| {
            if n.kind == NodeKind::Scene3D {
                Some(root)
            } else {
                n.inputs.first().copied().flatten()
            }
        });
        let scene_aspect = self.project.format.width as f32
            / self.project.format.height.max(1) as f32;
        let frame = self.project.current_frame;
        // The viewport reads the whole scene at once, so it needs the same
        // key/expression evaluation the renderer applies to a single node.
        let scene_graph = crate::script::eval_graph_if(
            &self.project.graph,
            &self.project.format,
            frame as f32,
            |n| n.kind.category() == Category::ThreeD,
        );
        let plan = engine::scene::compile_with_aspect(
            &scene_graph,
            scene_slot,
            None,
            Some(scene_aspect),
        );
        if self.frame_pending {
            self.frame_pending = false;
            for state in &mut self.viewport3ds {
                state.frame(&plan);
            }
        }

        // Resolve card textures through the render cache, at the same proxy
        // size the viewer uses, so switching views does not re-render plates.
        let fmt = scaled_format(&self.project.format, self.proxy);
        let mut textures: HashMap<NodeId, Arc<Image>> = HashMap::new();
        for card in &plan.cards {
            if let Some(src) = card.texture_source {
                if textures.contains_key(&src) {
                    continue;
                }
                if let Some(img) = self.renderer.render(&self.project.graph, src, frame, &fmt) {
                    textures.insert(src, img);
                }
            } else if let Some(style) = &card.text {
                if !textures.contains_key(&card.node) {
                    textures.insert(card.node, Arc::new(engine::scene::text_image(style)));
                }
            }
        }
        // Resolve camera IMG plates at the same size as card plates. A
        // connected 3D Camera draws this instead of its Parameters still, so
        // a whole comp tree can act as a live 3D backdrop.
        for cam in &plan.cameras {
            let Some(src) = scene_graph
                .node(cam.node)
                .and_then(|n| n.inputs.first().copied().flatten())
            else {
                continue;
            };
            if textures.contains_key(&src) {
                continue;
            }
            if let Some(img) = self.renderer.render(&self.project.graph, src, frame, &fmt) {
                textures.insert(src, img);
            }
        }
        // Resolve the active projector's plate once. The 3D viewport samples
        // this directly on every card, so the artist can judge the projection
        // before paying for a full ScanlineRender.
        let projector_plate = plan.active_projector().and_then(|p| p.texture_source);
        if let Some(src) = projector_plate {
            if !textures.contains_key(&src) {
                if let Some(img) = self.renderer.render(&self.project.graph, src, frame, &fmt) {
                    textures.insert(src, img);
                }
            }
        }
        for model in &plan.models {
            // Every wired material socket is resolved once per frame so the
            // viewport can shade the same channels as the renderer.
            for src in model.sources.all() {
                if textures.contains_key(&src) {
                    continue;
                }
                if let Some(img) = self.renderer.render(&self.project.graph, src, frame, &fmt) {
                    textures.insert(src, img);
                }
            }
        }
        for emitter in &plan.emitters {
            if textures.contains_key(&emitter.node) {
                continue;
            }
            let plate = emitter
                .texture_source
                .and_then(|src| self.renderer.render(&self.project.graph, src, frame, &fmt));
            textures.insert(
                emitter.node,
                plate.unwrap_or_else(|| {
                    Arc::new(engine::scene::sprite_image(emitter.config.shape() as usize))
                }),
            );
        }

        let encode = self.display_encode();
        let scene = viewport3d::SceneFrame {
            plan: &plan,
            eval_graph: &scene_graph,
            textures: &textures,
            frame,
            fps: self.project.format.fps,
            aspect: scene_aspect,
            encode: &encode,
        };
        let ctx = ui.ctx().clone();
        let auto_key = self.auto_key;
        let (picked, changed, gizmo_active, gizmo_ended) = viewport3d::show(
            &mut self.viewport3ds[pane],
            ui,
            &mut self.project.graph,
            &scene,
            &ctx,
            pane as u8,
            auto_key,
        );
        // The right-click menu in any pane changes the pane count for the
        // whole Viewer area, so keep that one setting shared.
        let layout = self.viewport3ds[pane].layout;
        for state in &mut self.viewport3ds {
            state.set_layout(layout);
        }
        if let Some(id) = picked {
            actions.push(Action::Select(id));
        }
        // During a gizmo drag the 3D pane already shows the new transform, so
        // rebuilding the viewer/thumbnails on every mouse-move frame only made
        // the drag stutter. The release frame commits one normal rebuild.
        if (changed && !gizmo_active) || gizmo_ended {
            self.dirty = true;
        }
    }

    /// Split the viewer area into exact 1/2/4 cells.
    ///
    /// `allocate_ui` lets a child widget that overflows its requested size
    /// push the next child to the right. The viewer and 3D toolbars are long
    /// enough to do exactly that in a narrow pane, which squeezed the last
    /// pane into a thin strip. Computing the rectangles up front keeps every
    /// pane at the same size and clips overflow inside its own cell.
    fn viewer_pane_rects(rect: egui::Rect, count: usize) -> Vec<egui::Rect> {
        let (columns, rows) = match count {
            1 => (1, 1),
            2 => (2, 1),
            _ => (2, 2),
        };
        let cell_w = rect.width() / columns as f32;
        let cell_h = rect.height() / rows as f32;
        (0..count)
            .map(|pane| {
                let column = pane % columns;
                let row = pane / columns;
                egui::Rect::from_min_size(
                    rect.min + egui::vec2(column as f32 * cell_w, row as f32 * cell_h),
                    egui::vec2(cell_w, cell_h),
                )
            })
            .collect()
    }

    /// Optional second Viewer window for a control monitor. It shares the
    /// rendered picture and display settings with the editing Viewer, but has
    /// no tools, gizmos, selection or pan/zoom state of its own.
    fn viewer_mirror_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            panel_label(ui, "VIEWER — CONTROL (read-only)");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut state = self.pane_window(PaneKind::ViewerMirror);
                if pane_maximize_button(ui, state.maximized)
                    .on_hover_text(if state.maximized {
                        "Restore the control Viewer window"
                    } else {
                        "Maximize the control Viewer window"
                    })
                    .clicked()
                {
                    state.maximized = !state.maximized;
                    self.store_pane_window(PaneKind::ViewerMirror, state, true);
                }
                if ui
                    .small_button("Close")
                    .on_hover_text("Close the extra control Viewer window")
                    .clicked()
                {
                    self.set_duplicate_viewer_open(false);
                }
            });
        });

        let name = self.project.node_name(self.active_viewer());
        let full_size = self.viewer_full_size();
        let frame = self.project.current_frame;
        let display = self.viewer.display_params();
        let checker = self.viewer.checker;
        let gpu = self.gpu_frame.zip(self.gpu.as_ref());
        viewer::show_mirror(
            ui,
            &mut self.mirror_viewer,
            self.texture.as_ref(),
            gpu,
            full_size,
            &name,
            frame,
            display,
            checker,
        );
    }

    /// Viewer area. The 3D viewport's right-click menu chooses 1, 2 or 4
    /// panes; each pane has its own Viewer/3D mode toggle in its header.
    fn viewer_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        self.pane_header(ui, PaneKind::Viewer, "VIEWER");
        let count = self.viewport3ds[0].layout.count();
        let rect = ui.available_rect_before_wrap();
        if !rect.is_positive() {
            return;
        }
        // Reserve the whole grid once, then draw each pane in an explicit
        // child Ui. Toolbars may wrap or clip inside their pane, but they can
        // no longer change the size of a sibling pane.
        ui.allocate_rect(rect, egui::Sense::hover());
        for (pane, cell) in Self::viewer_pane_rects(rect, count).into_iter().enumerate() {
            let builder = egui::UiBuilder::new()
                .id_salt(pane)
                .max_rect(cell)
                .layout(egui::Layout::top_down(egui::Align::Min));
            let mut pane_ui = ui.new_child(builder);
            self.viewer_pane(&mut pane_ui, actions, pane);
        }
    }

    fn viewer_pane(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>, pane: usize) {
        let mut chosen_layout = None;
        let mut picked_source = None;
        let sources: Vec<(NodeId, String)> = self
            .project
            .graph
            .nodes
            .iter()
            .map(|n| (n.id, n.name.clone()))
            .collect();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.pane_modes[pane], ViewMode::Image, "Viewer");
            let activate_3d = ui
                .selectable_value(&mut self.pane_modes[pane], ViewMode::Scene, "3D")
                .clicked();
            if activate_3d {
                self.bootstrap_3d_base();
            }
            let current_layout = self.viewport3ds[0].layout;
            ui.menu_button(format!("Layout: {}", current_layout.label()), |ui| {
                for layout in viewport3d::ViewLayout::ALL {
                    if ui
                        .selectable_label(current_layout == layout, layout.label())
                        .clicked()
                    {
                        chosen_layout = Some(layout);
                        ui.close_menu();
                    }
                }
            })
            .response
            .on_hover_text("Split the Viewer area into 1, 2 or 4 panes");
            if self.pane_modes[pane] == ViewMode::Scene {
                if let Some(root) = self.scene_root() {
                    let name = self.project.node_name(Some(root));
                    ui.label(egui::RichText::new(name).weak().small());
                }
            }
            if pane > 0 && self.viewport3ds[0].layout.count() > 1 {
                let source = self.pane_views[pane].source;
                let name = source
                    .and_then(|id| sources.iter().find(|(sid, _)| *sid == id))
                    .map(|(_, name)| name.as_str())
                    .unwrap_or("Follow Viewer");
                egui::ComboBox::from_id_salt(("pane-source", pane))
                    .width(110.0)
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(source.is_none(), "Follow Viewer").clicked() {
                            picked_source = Some(None);
                            ui.close_menu();
                        }
                        for (sid, label) in &sources {
                            if ui.selectable_label(source == Some(*sid), label).clicked() {
                                picked_source = Some(Some(*sid));
                                ui.close_menu();
                            }
                        }
                    });
            }
        });
        if let Some(source) = picked_source {
            self.set_pane_source(pane, source);
        }
        if let Some(layout) = chosen_layout {
            for state in &mut self.viewport3ds {
                state.set_layout(layout);
            }
        }
        match self.pane_modes[pane] {
            ViewMode::Scene => self.scene_viewport(ui, actions, pane),
            ViewMode::Image if pane > 0 => self.viewer_alt_pane(ui, pane),
            ViewMode::Image => self.viewer_image_panel(ui, actions),
        }
    }

    /// Read-only picture for panes 1-3. It shares the editing Viewer's display
    /// settings and frame, but keeps its own source, texture and framing.
    fn viewer_alt_pane(&mut self, ui: &mut egui::Ui, pane: usize) {
        let source = self.pane_views[pane].source.or_else(|| self.active_viewer());
        let name = self.project.node_name(source);
        let full_size = self.pane_full_size(pane);
        let display = self.viewer.display_params();
        let checker = self.viewer.checker;
        let frame = self.project.current_frame;
        let tex = self.pane_views[pane].texture.clone();
        viewer::show_pane(
            ui,
            &mut self.pane_views[pane].viewer,
            tex.as_ref(),
            full_size,
            &name,
            frame,
            display,
            checker,
        );
    }

    fn viewer_image_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let compare_viewer = self.active_viewer().filter(|id| {
            self.project
                .graph
                .node(*id)
                .map(|n| n.kind == NodeKind::Viewer)
                .unwrap_or(false)
        });
        let wipe_state = compare_viewer.and_then(|id| {
            self.project
                .graph
                .node(id)
                .filter(|n| n.b("compare"))
                .map(|n| (id, n.f("wipe")))
        });
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let primary_down = ui.input(|i| i.pointer.primary_down());
        if let Some((_, wipe)) = wipe_state {
            let r = self.viewer.image_rect;
            if r.is_positive() {
                let handle = egui::pos2(r.left() + r.width() * wipe, r.center().y);
                if !self.viewer.wipe_dragging
                    && primary_down
                    && pointer.map_or(false, |p| p.distance(handle) <= 10.0)
                {
                    self.viewer.wipe_dragging = true;
                }
            }
        }
        if self.viewer.wipe_dragging {
            if primary_down {
                if let (Some((id, _)), Some(p)) = (wipe_state, pointer) {
                    let r = self.viewer.image_rect;
                    if r.is_positive() {
                        let position = ((p.x - r.left()) / r.width()).clamp(0.0, 1.0);
                        actions.push(Action::SetViewerWipe(id, position));
                    }
                }
            } else {
                self.viewer.wipe_dragging = false;
            }
        }
        if let Some(id) = compare_viewer {
            self.draw_compare_bar(ui, id, actions);
            ui.separator();
        }
        let name = self.project.node_name(self.active_viewer());
        let full_size = self.viewer_full_size();
        let frame = self.project.current_frame;
        let render_status = self.render_progress();
        let camera_solve_overlay = self
            .project
            .selected
            .and_then(|id| self.project.graph.node(id))
            .filter(|node| node.kind == NodeKind::CameraTracker3D)
            .map(|node| engine::tracking3d_solve::decode_solve_overlay(&node.t("solve_overlay")))
            .unwrap_or_default();
        let editable = viewer_edit_role(&self.project.graph, self.project.selected);
        self.viewer.edit_map = match editable {
            Some((id, "mask")) => Self::edit_space_map(&self.project, id, full_size),
            _ => viewer::EditSpaceMap::identity(),
        };
        let (
            mut mask,
            mut grid,
            mut ramp,
            mut tracker,
            mut transform,
            mut relight,
            mut corner_pin,
            mut crop,
        ) = (None, None, None, None, None, None, None, None);
        let mut transform_values = None;
        let mut relight_values = None;
        let mut corner_pin_values = None;
        let mut grid_display = None;
        let mut tracker_view = viewer::TrackerView::Hidden;
        if let Some((id, role)) = editable {
            // The overlay only means something over the image whose
            // coordinates it is keyed in: the tracker's input. When the
            // tracker's own output is on screen it is drawn through the
            // tracker's transform, and over any other node it is not drawn.
            if role == "tracker" {
                // The Viewer node is only a display slot; the pixels come from
                // its first input. Use that content source so tracker dots stay
                // visible in projects that use a dedicated Viewer.
                let viewed = self.viewer_content_source();
                tracker_view = tracker_view_for(&self.project.graph, id, viewed);
            }
            if role == "grid" {
                // Draw the evaluated mesh so keyed and expression-driven wiggle
                // is visible on the overlay, while `grid` below stays editable.
                grid_display = self.project.graph.node(id).map(|node| {
                    let mut evaluated = crate::script::eval_node(
                        node,
                        &self.project.graph,
                        &self.project.format,
                        frame as f32,
                    );
                    // The renderer clamps animated meshes to their authored
                    // cells. Draw that same mesh, otherwise a light wiggle can
                    // show a crossed-over grid while the plate renders fine.
                    let cols = evaluated.i("columns").clamp(2, 16) as usize;
                    let rows = evaluated.i("rows").clamp(2, 16) as usize;
                    if let Some(param) = evaluated.param_mut("points") {
                        if let Value::Points(points) = &param.value {
                            param.value = Value::Points(
                                crate::model::node::clamp_grid_warp_points(points, cols, rows),
                            );
                        }
                    }
                    evaluated
                });
            }
            if role == "transform" {
                // Expressions and keys are resolved exactly as the renderer
                // resolves them, so the handles match the visible pixels.
                let fallback = self
                    .project
                    .graph
                    .node(id)
                    .map(|node| viewer::TransformGizmoValues::from_node(node))
                    .unwrap_or(viewer::TransformGizmoValues {
                        x: 0.0,
                        y: 0.0,
                        angle: 0.0,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        center_x: 0.5,
                        center_y: 0.5,
                    });
                let evaluated = crate::script::eval_node_values(&self.project, id, frame as f32);
                let get = |key: &str, default: f32| {
                    evaluated.get(key).map(|v| v.as_f32()).unwrap_or(default)
                };
                transform_values = Some(viewer::TransformGizmoValues {
                    x: get("x", fallback.x),
                    y: get("y", fallback.y),
                    angle: get("angle", fallback.angle),
                    scale_x: get("scale_x", fallback.scale_x),
                    scale_y: get("scale_y", fallback.scale_y),
                    center_x: get("center_x", fallback.center_x),
                    center_y: get("center_y", fallback.center_y),
                });
            }
            if role == "relight" {
                // Resolve keys/expressions exactly as the renderer does so the
                // cyan lamp sits where the light actually is on this frame.
                let fallback = self
                    .project
                    .graph
                    .node(id)
                    .map(viewer::RelightGizmoValues::from_node)
                    .unwrap_or(viewer::RelightGizmoValues { x: 1.0, y: 0.62 });
                let evaluated = crate::script::eval_node_values(&self.project, id, frame as f32);
                let get = |key: &str, default: f32| {
                    evaluated.get(key).map(|v| v.as_f32()).unwrap_or(default)
                };
                relight_values = Some(viewer::RelightGizmoValues {
                    x: get("light_x", fallback.x),
                    y: get("light_y", fallback.y),
                });
            }
            if role == "corner_pin" {
                // Resolve keys/expressions the same way the renderer does. The
                // four gizmo handles must sit where the warped corners land,
                // not at the raw values stored in the parameter row.
                let fallback = self
                    .project
                    .graph
                    .node(id)
                    .map(viewer::CornerPinGizmoValues::from_node)
                    .unwrap_or(viewer::CornerPinGizmoValues {
                        corners: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                    });
                let evaluated = crate::script::eval_node_values(&self.project, id, frame as f32);
                let get = |key: &str, fallback: [f32; 2]| {
                    evaluated
                        .get(key)
                        .map(|v| v.as_vec2())
                        .unwrap_or(fallback)
                };
                corner_pin_values = Some(viewer::CornerPinGizmoValues {
                    corners: [
                        get("tl", fallback.corners[0]),
                        get("tr", fallback.corners[1]),
                        get("br", fallback.corners[2]),
                        get("bl", fallback.corners[3]),
                    ],
                });
            }
            let node = self.project.graph.node_mut(id).unwrap();
            match role {
                "mask" => mask = Some(node),
                "grid" => grid = Some(node),
                "ramp" => ramp = Some(node),
                "transform" => transform = Some(node),
                "relight" => relight = Some(node),
                "corner_pin" => corner_pin = Some(node),
                "crop" => crop = Some(node),
                _ => tracker = Some(node),
            }
        }
        panel_label(ui, "VIEWERS");
        ui.add_space(2.0);
        let block_pan = self.viewer.wipe_dragging;
        let gpu = self.gpu_frame.zip(self.gpu.as_ref());
        let mut layout = self.viewport3ds[0].layout;
        let changed = viewer::show(
            ui,
            &mut self.viewer,
            &mut self.project.colour,
            self.texture.as_ref(),
            gpu,
            self.image.as_deref(),
            full_size,
            &name,
            frame,
            &mut self.auto_key,
            self.tracking.as_ref().map(|j| (j.done, j.total)),
            self.camera_solve_progress.as_ref(),
            self.contact_sheet_progress.as_ref(),
            render_status.as_ref(),
            actions,
            &mut self.hover,
            mask,
            grid,
            grid_display.as_ref(),
            ramp,
            tracker,
            transform,
            relight,
            corner_pin,
            crop.as_deref(),
            transform_values,
            relight_values,
            corner_pin_values,
            tracker_view,
            &camera_solve_overlay,
            block_pan,
            self.color_picker.as_ref(),
            self.crypto_picker,
            &mut layout,
        );
        if layout != self.viewport3ds[0].layout {
            for state in &mut self.viewport3ds {
                state.set_layout(layout);
            }
        }
        if changed {
            if let Some((id, role)) = editable {
                if role == "mask"
                    && self
                        .project
                        .graph
                        .node(id)
                        .is_some_and(|n| n.kind == NodeKind::Roto)
                {
                    if let Some(node) = self.project.graph.node_mut(id) {
                        engine::roto::commit_active(node);
                    }
                }
            }
            self.dirty = true;
            // Viewer gestures are direct manipulation: do not defer this
            // rebuild behind `pointer_down` like a node-layout gesture.
            self.viewer_edit_pending = true;
        }
        if let Some((_, wipe)) = wipe_state {
            let r = self.viewer.image_rect;
            if r.is_positive() {
                let x = r.left() + r.width() * wipe.clamp(0.0, 1.0);
                let color = Color32::from_rgb(220, 220, 220);
                ui.painter().line_segment(
                    [egui::pos2(x, r.top()), egui::pos2(x, r.bottom())],
                    Stroke::new(1.5_f32, color),
                );
                let handle = egui::pos2(x, r.center().y);
                ui.painter().circle_filled(handle, 5.0, color);
                ui.painter().circle_stroke(
                    handle,
                    5.0,
                    Stroke::new(1.0_f32, Color32::from_rgb(40, 40, 40)),
                );
            }
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        self.pane_header(ui, PaneKind::Params, "PARAMETERS");
        let mut tab = self.right_tab;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (t, label) in [
                (RightTab::Params, "Parameters"),
                (RightTab::Project, "Project"),
                (RightTab::Script, "Script"),
                (RightTab::Info, "Info"),
            ] {
                let color = if tab == t { Color32::WHITE } else { theme::TEXT };
                if ui
                    .selectable_label(tab == t, RichText::new(label).color(color))
                    .clicked()
                {
                    tab = t;
                }
            }
        });
        ui.separator();

        let selected = self.project.selected;
        let instance_master = selected.and_then(|id| self.project.graph.instance_master(id));
        let instance_master_name = instance_master.map(|master| {
            self.project
                .graph
                .node(master)
                .map(|node| node.name.clone())
                .unwrap_or_else(|| master.to_string())
        });
        match tab {
            RightTab::Params => {
                let candidates: Vec<(u64, String)> = self
                    .project
                    .graph
                    .nodes
                    .iter()
                    .map(|n| (n.id, n.name.clone()))
                    .collect();
                let a_channel_path = selected.and_then(|id| {
                    let g = &self.project.graph;
                    let node = g.node(id)?;
                    match node.kind {
                        NodeKind::FileIn => {
                            Some(engine::file_in_path(node, self.project.current_frame))
                        }
                        NodeKind::ChannelsManager => engine::upstream_file_path(
                            g,
                            id,
                            self.project.current_frame,
                            0,
                        ),
                        _ => None,
                    }
                });
                // Channels Manager lists EXR channels from both clips. A and B
                // may read different files, so keep the two catalogues apart.
                let b_channel_path = selected.and_then(|id| {
                    let g = &self.project.graph;
                    if g.node(id).is_some_and(|n| n.kind == NodeKind::ChannelsManager) {
                        engine::upstream_file_path(g, id, self.project.current_frame, 1)
                    } else {
                        None
                    }
                });
                let channels = a_channel_path
                    .as_ref()
                    .map(|p| self.renderer.channels_for(p))
                    .unwrap_or_default();
                let b_channels = b_channel_path
                    .as_ref()
                    .map(|p| self.renderer.channels_for(p))
                    .unwrap_or_default();
                let camera_img_source = selected.and_then(|id| {
                    let g = &self.project.graph;
                    if !g.node(id).is_some_and(|n| n.kind == NodeKind::Camera3D) {
                        return None;
                    }
                    let src = g.node(id)?.inputs.first().copied().flatten()?;
                    Some(
                        g.node(src)
                            .map(|n| n.name.clone())
                            .unwrap_or_else(|| format!("Node {src}")),
                    )
                });
                let mut crypto_sets = Vec::new();
                if let Some(id) = selected {
                    if self
                        .project
                        .graph
                        .node(id)
                        .is_some_and(|n| n.kind == NodeKind::Cryptomatte)
                    {
                        if let Some(path) =
                            engine::cryptomatte_path(&self.project.graph, id, self.project.current_frame)
                        {
                            crypto_sets = self.renderer.cryptomatte_sets_for(&path);
                        }
                    }
                }
                if let Some(id) = selected {
                    if let Some(name) = instance_master_name.as_deref() {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Instance of {name}"))
                                    .size(theme::scaled(10.0))
                                    .color(theme::ACCENT),
                            );
                            if ui.small_button("Detach").clicked() {
                                actions.push(Action::DecloneInstance(id));
                            }
                        });
                        ui.separator();
                    }
                    let expr_values = crate::script::eval_node_values(
                        &self.project,
                        id,
                        self.project.current_frame as f32,
                    );
                    // The VDB inspector shows the last user-facing volume note
                    // (GPU grid reduction or Final CPU fallback) from the log.
                    let vdb_status = self
                        .renderer
                        .log
                        .iter()
                        .rev()
                        .find(|line| line.starts_with("VDB "))
                        .cloned();
                    // Size reference for imported VDB volumes: the visible Cube
                    // Model3D in the volume's scene. Resolved before the node
                    // borrow because it reads the graph.
                    let vdb_fit_reference = if self
                        .project
                        .graph
                        .node(id)
                        .is_some_and(|n| n.kind == NodeKind::VdbIn)
                    {
                        crate::engine::scene::scene_cube_reference(&self.project.graph, id)
                    } else {
                        None
                    };
                    if let Some(node) = self.project.graph.node_mut(id) {
                        let viewer_is = node.kind == NodeKind::Viewer && self.project.viewer == Some(id);
                        let is_crop = node.kind == NodeKind::Crop;
                        if params::show(
                            ui,
                            node,
                            &self.project.format,
                            &candidates,
                            viewer_is,
                            camera_img_source.as_deref(),
                            actions,
                            &channels,
                            &b_channels,
                            &crypto_sets,
                            self.project.current_frame,
                            &mut self.auto_key,
                            &expr_values,
                            self.camera_solve.is_some(),
                            self.camera_solve_progress.as_ref(),
                            self.tracking.as_ref().map(|job| (job.done, job.total)),
                            self.tracking.as_ref().map(|job| job.id),
                            &self.project.colour,
                            vdb_status.as_deref(),
                            vdb_fit_reference.as_ref(),
                            &mut self.preferences,
                        ) {
                            self.viewer.pin_fit_from_edit();
                            if is_crop {
                                self.viewer.arm_crop_overlay(id);
                            }
                            self.dirty = true;
                        }
                    }
                } else {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Select a node to edit its controls.")
                            .size(theme::scaled(10.5))
                            .color(theme::TEXT_FAINT),
                    );
                }
            }
            RightTab::Project => {
                let colour_error = self.colour_error();
                if project_settings::show(ui, &mut self.project, &mut self.path, colour_error) {
                    self.dirty = true;
                }
            }
            RightTab::Script => {
                let outcome = crate::script::show(ui, &mut self.script, &mut self.project);
                if outcome.changed {
                    self.dirty = true;
                }
                if outcome.new_project {
                    // The console can reset the project; keep app-owned state
                    // in sync so a later Ctrl+S does not overwrite the old file.
                    self.path = None;
                    self.graph.needs_fit = true;
                    self.renderer.clear_files();
                }
            }
            RightTab::Info => self.info_panel(ui),
        }
        self.right_tab = tab;
    }

    /// Read the divider drag before the panels are laid out, so the left panel
    /// can react to the new width in the same frame.
    fn splitter_input(&mut self, ctx: &egui::Context) {
        let screen_w = ctx.screen_rect().width();
        let max_right = (screen_w - LEFT_MIN_W - SPLITTER_W).max(RIGHT_MIN_W);
        if self.right_w <= 0.0 {
            self.right_w = default_viewer_width(screen_w);
        }

        if let Some(d) = gutter_drag(
            ctx,
            self.splitter_rect,
            &mut self.dragging_splitter,
            egui::CursorIcon::ResizeHorizontal,
        ) {
            if d.x != 0.0 {
                self.right_w = (self.right_w - d.x).clamp(RIGHT_MIN_W, max_right);
            }
        }
        if let Some(d) = gutter_drag(
            ctx,
            self.row_splitter_rect,
            &mut self.dragging_row,
            egui::CursorIcon::ResizeVertical,
        ) {
            if d.y != 0.0 {
                self.bottom_h = (self.bottom_h - d.y).clamp(140.0, self.bottom_max);
            }
        }
        if let Some(d) = gutter_drag(
            ctx,
            self.tools_splitter_rect,
            &mut self.dragging_tools,
            egui::CursorIcon::ResizeHorizontal,
        ) {
            if d.x != 0.0 {
                self.tools_w = (self.tools_w + d.x).clamp(240.0, self.tools_max);
            }
        }
    }

    /// The narrow gutter between the two sides; records its rect for hit-testing.
    fn splitter_strip_inside(&mut self, ui: &mut egui::Ui) {
        egui::SidePanel::left("splitter")
            .resizable(false)
            .exact_width(SPLITTER_W)
            .frame(egui::Frame::none().fill(theme::BG_DARK))
            .show_inside(ui, |ui| {
                let rect = ui.max_rect();
                self.splitter_rect = Some(rect);
                let color = if self.dragging_splitter {
                    theme::ACCENT
                } else {
                    egui::Color32::from_rgb(36, 36, 36)
                };
                let x = rect.center().x;
                ui.painter().line_segment(
                    [
                        egui::pos2(x, rect.top() + 3.0),
                        egui::pos2(x, rect.bottom() - 3.0),
                    ],
                    egui::Stroke::new(1.0_f32, color),
                );
            });
    }

    fn info_panel(&self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                theme::section_label(ui, "Pixel Analyzer");
                match self.hover {
                    Some((x, y, c)) => {
                        egui::Grid::new("pixel").num_columns(2).show(ui, |ui| {
                            for (label, v) in [
                                ("x / y", format!("{} / {}", x, y)),
                                ("R", format!("{:.4}", c[0])),
                                ("G", format!("{:.4}", c[1])),
                                ("B", format!("{:.4}", c[2])),
                                ("A", format!("{:.4}", c[3])),
                            ] {
                                ui.label(RichText::new(label).size(theme::scaled(10.0)).color(theme::TEXT_DIM));
                                ui.label(RichText::new(v).size(theme::scaled(10.0)).monospace().color(theme::TEXT));
                                ui.end_row();
                            }
                        });
                        let sw = Color32::from_rgba_unmultiplied(
                            (c[0].clamp(0.0, 1.0) * 255.0) as u8,
                            (c[1].clamp(0.0, 1.0) * 255.0) as u8,
                            (c[2].clamp(0.0, 1.0) * 255.0) as u8,
                            255,
                        );
                        let (r, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 18.0),
                            egui::Sense::hover(),
                        );
                        ui.painter().rect_filled(r, 2.0, sw);
                    }
                    None => {
                        ui.label(
                            RichText::new("Hover the viewer to sample pixels.")
                                .size(theme::scaled(10.0))
                                .color(theme::TEXT_FAINT),
                        );
                    }
                }

                theme::section_label(ui, "Image");
                if let Some(img) = &self.image {
                    ui.label(
                        RichText::new(format!(
                            "{} x {}  ·  linear float RGBA  ·  premultiplied",
                            img.w, img.h
                        ))
                        .size(theme::scaled(10.0))
                        .color(theme::TEXT_DIM),
                    );
                }
                ui.label(
                    RichText::new(format!(
                        "viewer: {}",
                        self.project.node_name(self.active_viewer())
                    ))
                    .size(theme::scaled(10.0))
                    .color(theme::TEXT_DIM),
                );

                theme::section_label(ui, "Tree");
                ui.label(
                    RichText::new(format!(
                        "{} nodes  ·  {} sources  ·  {} outputs",
                        self.project.graph.nodes.len(),
                        self.project
                            .graph
                            .nodes
                            .iter()
                            .filter(|n| n.kind.is_source())
                            .count(),
                        self.project
                            .graph
                            .nodes
                            .iter()
                            .filter(|n| n.kind.is_output())
                            .count()
                    ))
                    .size(theme::scaled(10.0))
                    .color(theme::TEXT_DIM),
                );
                ui.label(
                    RichText::new(format!(
                        "last evaluation: {:.1} ms",
                        self.last_render_ms
                    ))
                    .size(theme::scaled(10.0))
                    .color(theme::TEXT_DIM),
                );

                theme::section_label(ui, "Reference");
                ui.label(
                    RichText::new(
                        "Node graph, explicit Merge, a float linear pipeline and a scripting \
                         console — the four pillars of a classic compositor.",
                    )
                    .size(theme::scaled(10.0))
                    .color(theme::TEXT_FAINT),
                );
            });
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        if !self.about {
            return;
        }
        let mut open = true;
        egui::Window::new("About Noda")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(430.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(concat!("Noda ", env!("CARGO_PKG_VERSION")))
                        .size(theme::scaled(18.0))
                        .strong()
                        .color(theme::TEXT),
                );
                ui.label(
                    RichText::new("Noda icon designed for this project.")
                        .size(theme::scaled(10.5))
                        .color(theme::TEXT_DIM),
                );
                ui.label(
                    RichText::new("A node-based float compositor written in Rust.")
                        .size(theme::scaled(11.0))
                        .color(theme::TEXT_DIM),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "The interface follows the classic node-compositor layout: a viewer, a \
                         node view with noodles, a parameter inspector, a category tool shelf \
                         and a timebar. The operator vocabulary (Merge, AdjustHSV, Transform, \
                         FileIn…) and the float linear pipeline follow the same model. The \
                         data model uses a Tools / Inputs / SourceOp-style layout, studied in \
                         shipped text resources from a commercial compositor.\n\nNo code from \
                         any commercial compositor is used or reproduced: this is an \
                         independent implementation.",
                    )
                    .size(theme::scaled(10.5))
                    .color(theme::TEXT_DIM),
                );
                ui.add_space(8.0);
                ui.separator();
                ui.label(
                    RichText::new("Keys")
                        .size(theme::scaled(10.0))
                        .strong()
                        .color(theme::TEXT),
                );
                for (k, v) in [
                    ("Ctrl+S / Ctrl+O / Ctrl+N", "save, open, new"),
                    ("Ctrl+C / Ctrl+V", "copy / paste graph nodes"),
                    ("Alt+I", "create a node instance (clone)"),
                    ("Space", "play / stop"),
                    ("B", "bypass / project settings"),
                    ("A", "graph / animation editors"),
                    ("F", "frame the selected nodes"),
                    ("F over timeline", "frame the in/out range"),
                    ("F over Curve Editor", "frame the selected keys"),
                    ("K", "key selected parameters"),
                    ("Delete", "remove selected node"),
                    ("Double-click node", "send to viewer"),
                    ("V / V2…V9", "send the selected node to Viewer 1, 2…9"),
                    ("1 - 9", "show / create that Viewer node from the selection"),
                    ("Wheel", "zoom the node view or the viewer"),
                    ("Middle-drag / Space-drag", "pan the node view"),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(k)
                                .size(theme::scaled(10.0))
                                .monospace()
                                .color(theme::TEXT_DIM),
                        );
                        ui.label(RichText::new(v).size(theme::scaled(10.0)).color(theme::TEXT_FAINT));
                    });
                }
            });
        self.about = open;
    }

    fn preferences_window(&mut self, ctx: &egui::Context) {
        if !self.preferences_open {
            return;
        }
        let mut open = true;
        egui::Window::new("Preferences")
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_width(520.0)
            .show(ctx, |ui| {
                if preferences::show(ui, &mut self.preferences) {
                    // A changed interval starts fresh instead of firing on the
                    // next frame from time accumulated under the old value.
                    self.last_autosave = Instant::now();
                    // MCP settings change the live endpoint immediately. The
                    // old server is dropped before the new port is bound.
                    self.sync_mcp_server();
                    match self.preferences.save() {
                        Ok(_) => self.status = "preferences saved".into(),
                        Err(e) => self.status = format!("preferences save failed: {}", e),
                    }
                }
            });
        self.preferences_open = open;
    }

    /// True when a click should dismiss the greeting. A press inside its own
    /// window (including the checkbox) must never dismiss it; an explicit
    /// Continue button always does.
    fn welcome_dismissed(
        primary_pressed: bool,
        press_origin: Option<Pos2>,
        window_rect: Option<Rect>,
        continue_clicked: bool,
    ) -> bool {
        if continue_clicked {
            return true;
        }
        if !primary_pressed {
            return false;
        }
        match (press_origin, window_rect) {
            (Some(point), Some(rect)) => !rect.contains(point),
            _ => true,
        }
    }

    /// First-launch greeting. Clicks in the main UI dismiss it; clicks inside
    /// this window do not. Ticking the update box persists the choice and
    /// starts the check immediately, keeping the window open until it finishes.
    fn welcome_window(&mut self, ctx: &egui::Context) {
        if !self.welcome_open {
            return;
        }
        let mut checked = self.preferences.check_updates_on_startup;
        let mut start_check = false;
        let mut continue_clicked = false;
        let shown = egui::Window::new("Welcome to Noda")
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, -70.0))
            .resizable(false)
            .collapsible(false)
            .default_width(470.0)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(concat!("Welcome to Noda ", env!("CARGO_PKG_VERSION")))
                            .size(theme::scaled(20.0))
                            .strong()
                            .color(theme::TEXT),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("A node-based float compositor.")
                            .size(theme::scaled(11.0))
                            .color(theme::TEXT_DIM),
                    );
                });
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(4.0);
                let response = ui.checkbox(
                    &mut checked,
                    "Check GitHub for a newer version and download it",
                );
                if response.changed() {
                    self.preferences.check_updates_on_startup = checked;
                    if let Err(error) = self.preferences.save() {
                        self.status = format!("cannot save update preference: {error}");
                    }
                    if checked {
                        start_check = true;
                    } else {
                        self.welcome_update_pending = false;
                    }
                }
                if self.welcome_update_pending && matches!(self.update_state, UpdateState::Checking) {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Checking GitHub for a newer release…")
                            .size(theme::scaled(10.0))
                            .color(theme::TEXT_DIM),
                    );
                }
                ui.label(
                    RichText::new(
                        "The download goes to your Downloads folder. Noda never replaces the \
                         running executable automatically. Tick the box to check now; the window \
                         closes when the check finishes. Click outside or press Continue to close.",
                    )
                    .size(theme::scaled(10.0))
                    .color(theme::TEXT_FAINT),
                );
                ui.add_space(4.0);
                if ui.button("Continue").clicked() {
                    continue_clicked = true;
                }
            });
        let window_rect = shown.as_ref().map(|inner| inner.response.rect);
        if start_check {
            self.welcome_update_pending = true;
            self.start_update_check();
        }
        let dismissed = ctx.input(|input| {
            Self::welcome_dismissed(
                input.pointer.primary_pressed(),
                input.pointer.press_origin(),
                window_rect,
                continue_clicked,
            )
        });
        if dismissed {
            self.welcome_open = false;
            self.welcome_update_pending = false;
        }
    }

    fn start_update_check(&mut self) {
        self.update_state = UpdateState::Checking;
        self.update_receiver = Some(update::spawn_check());
        self.status = "checking GitHub for a newer Noda release…".into();
    }

    fn finish_update_check(&mut self, outcome: UpdateOutcome) {
        self.status = outcome.message();
        self.update_state = UpdateState::Finished(outcome);
        self.update_result_open = true;
        if self.welcome_update_pending {
            self.welcome_open = false;
            self.welcome_update_pending = false;
        }
    }

    fn poll_update(&mut self) {
        let Some(receiver) = self.update_receiver.take() else {
            return;
        };
        match receiver.try_recv() {
            Ok(outcome) => self.finish_update_check(outcome),
            Err(TryRecvError::Empty) => {
                self.update_receiver = Some(receiver);
            }
            Err(TryRecvError::Disconnected) => {
                self.finish_update_check(UpdateOutcome::Failed(
                    "the update worker stopped".into(),
                ));
            }
        }
    }

    fn update_result_window(&mut self, ctx: &egui::Context) {
        if !self.update_result_open {
            return;
        }
        let mut open = true;
        let mut close_clicked = false;
        egui::Window::new("Noda update")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(450.0)
            .show(ctx, |ui| {
                match &self.update_state {
                    UpdateState::Idle => {
                        ui.label("No update check was started.");
                    }
                    UpdateState::Checking => {
                        ui.label("Checking GitHub for a newer release…");
                    }
                    UpdateState::Finished(outcome) => {
                        ui.label(RichText::new(outcome.message()).color(theme::TEXT));
                        if let UpdateOutcome::Downloaded { path, .. } = outcome {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(path.display().to_string())
                                    .monospace()
                                    .size(theme::scaled(10.0))
                                    .color(theme::TEXT_DIM),
                            );
                        }
                    }
                }
                ui.add_space(6.0);
                if ui.button("Close").clicked() {
                    close_clicked = true;
                }
            });
        self.update_result_open = open && !close_clicked;
    }

    /// Shared entry point for File > Quit and the native window close button.
    fn request_quit(&mut self, ctx: &egui::Context) {
        if self.quit_confirmed {
            return;
        }
        self.quit_confirm_open = true;
        ctx.request_repaint();
    }

    fn quit_confirm_window(&mut self, ctx: &egui::Context) {
        if !self.quit_confirm_open {
            return;
        }
        let mut open = true;
        egui::Window::new("Quit Noda")
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .resizable(false)
            .collapsible(false)
            .default_width(400.0)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Save your work before quitting?")
                            .size(theme::scaled(14.0))
                            .strong()
                            .color(theme::TEXT),
                    );
                });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "Save writes the current .noda project and quits. Abort quits without \
                         saving. Cancel returns to Noda.",
                    )
                    .size(theme::scaled(10.5))
                    .color(theme::TEXT_DIM),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        if self.save(false) {
                            self.quit_confirmed = true;
                            self.quit_confirm_open = false;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        } else {
                            self.status =
                                "save cancelled — Noda is still open".into();
                        }
                    }
                    if ui.button("Abort").clicked() {
                        self.quit_confirmed = true;
                        self.quit_confirm_open = false;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if ui.button("Cancel").clicked() {
                        self.quit_confirm_open = false;
                    }
                });
                ui.add_space(4.0);
            });
        self.quit_confirm_open = open && self.quit_confirm_open;
    }

    fn playback(&mut self, ctx: &egui::Context) {
        if !self.timeline.playing {
            return;
        }
        let dt = ctx.input(|i| i.stable_dt).min(0.2);
        self.play_accum += dt;
        let step = 1.0 / self.project.format.fps.max(1.0);
        if self.play_accum >= step {
            self.play_accum = 0.0;
            let before = self.project.current_frame;
            let sel = self.timeline.selection(&self.project.format);
            self.project.current_frame =
                timeline::next_playback_frame(before, &self.project.format, sel);
            if frame_change_needs_rebuild(before, self.project.current_frame) {
                self.dirty = true;
            }
        }
        ctx.request_repaint();
    }

    /// Drain progress from the background tracker analysis and install the
    /// returned keyframes without blocking the UI thread.
    fn poll_track(&mut self, ctx: &egui::Context) {
        let events: Vec<TrackEvent> = match self.tracking.as_mut() {
            Some(job) => {
                let mut v = Vec::new();
                loop {
                    match job.rx.try_recv() {
                        Ok(e) => v.push(e),
                        Err(_) => break,
                    }
                }
                v
            }
            None => return,
        };
        let mut finished = None;
        for event in events {
            match event {
                TrackEvent::Progress {
                    id,
                    done,
                    total,
                    frame,
                    points,
                } => {
                    if let Some(job) = self.tracking.as_mut() {
                        if job.id == id {
                            job.done = done;
                            job.total = job.total.max(total);
                        }
                    }
                    // Stream each analysed frame into the live graph so the
                    // viewer and animation editors do not wait for the whole
                    // analysis to finish before showing anything.
                    if engine::set_tracker_points_key(
                        &mut self.project.graph,
                        id,
                        frame,
                        &points,
                    ) {
                        self.project.current_frame = frame.clamp(
                            self.project.format.start,
                            self.project.format.end,
                        );
                        self.renderer.clear();
                        self.dirty = true;
                    }
                    let name = self
                        .project
                        .graph
                        .node(id)
                        .map(|n| n.name.clone())
                        .unwrap_or_else(|| "Tracker".into());
                    self.status = format!("{}: tracking frame {} ({}/{})…", name, frame, done, total);
                    ctx.request_repaint();
                }
                TrackEvent::Finished {
                    id,
                    graph,
                    frames,
                    backward_frames,
                    forward_frames,
                    round_trip_px,
                    held,
                    error,
                    cancelled,
                    confidence,
                } => finished = Some((
                    id,
                    graph,
                    frames,
                    backward_frames,
                    forward_frames,
                    round_trip_px,
                    held,
                    error,
                    cancelled,
                    confidence,
                )),
            }
        }
        if let Some((
            id,
            graph,
            frames,
            backward_frames,
            forward_frames,
            round_trip_px,
            held,
            error,
            cancelled,
            confidence,
        )) = finished
        {
            let name = self
                .project
                .graph
                .node(id)
                .map(|n| n.name.clone())
                .unwrap_or_else(|| "Tracker".into());
            if let Some(job) = self.tracking.as_mut() {
                if let Some(h) = job.join.take() {
                    let _ = h.join();
                }
            }
            self.tracking = None;
            self.project.graph = graph;
            self.renderer.clear();
            self.dirty = true;
            let confidence_note = confidence
                .as_ref()
                .filter(|scores| !scores.is_empty())
                .map(|scores| {
                    let mean = scores.iter().sum::<f32>() / scores.len() as f32;
                    format!(", mean confidence {:.2}", mean)
                })
                .unwrap_or_default();
            // Make the two passes explicit: a round trip is not visible in
            // the graph because both directions write into the same curve.
            let direction_note = if backward_frames > 0 && forward_frames > 0 {
                format!("{} backward + {} forward", backward_frames, forward_frames)
            } else if backward_frames > 0 {
                format!("{} backward", backward_frames)
            } else {
                format!("{} forward", forward_frames)
            };
            let round_trip_note = round_trip_px
                .map(|error| format!(", round-trip {error:.2} px"))
                .unwrap_or_default();
            self.status = if cancelled {
                format!("{}: tracking cancelled after {} frame(s)", name, frames)
            } else if let Some(e) = error {
                format!("{}: tracking stopped: {}", name, e)
            } else if held > 0 {
                // A held frame keeps the last position, so a track that lost
                // the feature looks like a static one. Say so instead of
                // leaving the user to blame the output mode.
                format!(
                    "{}: tracked {} ({} held) — lower Min Match or enlarge Search{}{}",
                    name, direction_note, held, round_trip_note, confidence_note
                )
            } else {
                format!(
                    "{}: tracked {}{}{}",
                    name, direction_note, round_trip_note, confidence_note
                )
            };
            ctx.request_repaint();
        }
    }

    /// Drain progress messages from the background range renderer. Rendering
    /// itself happens on a worker thread so the UI stays responsive.
    /// Drain the background camera solve and apply its result as a single
    /// UI-thread edit. The worker uses a cloned graph, so any artist edit made
    /// during the solve stays intact; only the solved channels are copied back.
    fn poll_camera_solve(&mut self, ctx: &egui::Context) {
        let events: Vec<CameraSolveEvent> = match self.camera_solve.as_mut() {
            Some(job) => {
                let mut events = Vec::new();
                loop {
                    match job.rx.try_recv() {
                        Ok(event) => events.push(event),
                        Err(_) => break,
                    }
                }
                events
            }
            None => return,
        };
        let mut finished = None;
        for event in events {
            match event {
                CameraSolveEvent::Progress { stage, done, total } => {
                    self.camera_solve_progress = Some((stage, done, total));
                }
                CameraSolveEvent::Done {
                    id,
                    camera_id,
                    result,
                    camera_params,
                    solver_params,
                    cancelled,
                } => {
                    finished = Some((
                        id,
                        camera_id,
                        result,
                        camera_params,
                        solver_params,
                        cancelled,
                    ));
                    break;
                }
            }
        }
        let Some((id, camera_id, result, camera_params, solver_params, cancelled)) = finished else {
            ctx.request_repaint();
            return;
        };
        self.camera_solve_progress = None;

        let (name, made) = match self.camera_solve.take() {
            Some(job) => {
                if let Some(join) = job.join {
                    let _ = join.join();
                }
                let made = if job.created_camera { " and created" } else { "" };
                (job.name, made)
            }
            None => (format!("camera tracker {id}"), ""),
        };

        if cancelled {
            self.status = format!("{name}: camera solve cancelled");
            ctx.request_repaint();
            return;
        }
        match result {
            Ok(report) => {
                {
                    let Some(camera) = self.project.graph.node_mut(camera_id) else {
                        self.status = format!("{name}: target camera no longer exists");
                        return;
                    };
                    for (key, value) in camera_params {
                        if let Some(param) = camera.param_mut(&key) {
                            *param = value;
                        }
                    }
                }
                if let Some(solver) = self.project.graph.node_mut(id) {
                    for (key, value) in solver_params {
                        if let Some(param) = solver.param_mut(&key) {
                            *param = value;
                        }
                    }
                }
                let target = self.project.node_name(Some(camera_id));
                self.status = format!("{name}: {}{} {target}", report.status, made);
                if let Some(data) =
                    engine::tracking3d_export::decode_solve_data(&report.export_json)
                {
                    let markers: Vec<viewport3d::SolvePointMarker> = data
                        .points
                        .into_iter()
                        .map(|point| viewport3d::SolvePointMarker {
                            world: engine::scene::Vec3::new(
                                point.world[0],
                                point.world[1],
                                point.world[2],
                            ),
                            track: point.track,
                            node: point.node,
                            point: point.point,
                        })
                        .collect();
                    if !markers.is_empty() {
                        for viewport in &mut self.viewport3ds {
                            viewport.set_solve_points(markers.clone());
                            viewport.frame_solve_points();
                        }
                        self.status.push_str(&format!(" · {} points", markers.len()));
                    }
                }
                self.project.selected = Some(camera_id);
                self.renderer.clear();
                self.dirty = true;
            }
            Err(error) => {
                self.status = format!("{name}: solve failed: {error}");
                // Keep the reason on the node, not only in the status bar.
                // The bar is transient, so a failed solve used to leave the
                // Solve panel showing its previous numbers (or zeros, right
                // after a rejected-track clean-up) with no indication that
                // anything had gone wrong — it looked like the button did
                // nothing at all.
                if let Some(solver) = self.project.graph.node_mut(id) {
                    if let Some(param) = solver.param_mut("solve_status") {
                        param.value = Value::Text(format!("solve failed: {error}"));
                    }
                }
                self.dirty = true;
            }
        }
        ctx.request_repaint();
    }

    fn render_progress(&self) -> Option<(String, usize, usize)> {
        self.range
            .as_ref()
            .map(|r| (r.title.clone(), r.done, r.total))
    }

    fn poll_range(&mut self, ctx: &egui::Context) {
        let events: Vec<RenderEvent> = match self.range.as_mut() {
            Some(r) => {
                let mut v = Vec::new();
                loop {
                    match r.rx.try_recv() {
                        Ok(e) => v.push(e),
                        Err(_) => break,
                    }
                }
                v
            }
            None => return,
        };

        let mut finished = None;
        for event in events {
            match event {
                RenderEvent::Frame {
                    frame,
                    done,
                    total,
                    path,
                } => {
                    if let Some(r) = self.range.as_mut() {
                        r.done = done;
                        r.total = total.max(r.total);
                    }
                    self.status =
                        format!("rendered frame {} -> {} ({}/{})", frame, path, done, total);
                    ctx.request_repaint();
                }
                RenderEvent::Error { frame, error } => {
                    self.status = format!("frame {} failed: {}", frame, error);
                }
                RenderEvent::Finished {
                    written,
                    failed,
                    cancelled,
                    status,
                } => finished = Some((written, failed, cancelled, status)),
            }
        }

        if let Some((written, failed, cancelled, status)) = finished {
            let handle = self.range.as_mut().and_then(|r| r.join.take());
            if let Some(h) = handle {
                let _ = h.join();
            }
            let total = self.range.as_ref().map(|r| r.total).unwrap_or(0);
            self.range = None;
            self.status = status.unwrap_or_else(|| {
                if cancelled {
                    format!("range render cancelled: {}/{} written", written, total)
                } else {
                    format!("range render complete: {} written, {} failed", written, failed)
                }
            });
            ctx.request_repaint();
        }
    }

    /// Render one frame. The inspector passes the FileOut it is editing so
    /// the button cannot write a different output node; the Render menu uses
    /// the first FileOut as before.
    fn render_output(&mut self, node_hint: Option<NodeId>, ctx: &egui::Context) {
        if self.range.is_some() {
            self.status = "a render is already running".into();
            return;
        }
        let frame = self.project.current_frame;
        let out = match node_hint {
            Some(id) => self
                .project
                .graph
                .node(id)
                .filter(|n| n.kind.is_output())
                .map(|n| (n.id, n.t("path"), n.e("format"), n.f("fps"))),
            None => self
                .project
                .graph
                .nodes
                .iter()
                .find(|n| n.kind.is_output())
                .map(|n| (n.id, n.t("path"), n.e("format"), n.f("fps"))),
        };
        let Some((id, path, fmt_index, fps)) = out else {
            self.status = "no FileOut node in the tree".into();
            return;
        };
        let format = OutputFormat::from_index(fmt_index);
        // A one-frame movie used to overwrite the complete range render at
        // the same path. Keep it separate with a numbered name, but still
        // write the selected codec: a PNG preview here was reported as
        // "FileOut only writes PNG" when a movie format was chosen.
        let (target, preview) = if format.is_movie() {
            (
                engine::output::movie_preview_path(&path, frame, format),
                true,
            )
        } else {
            (frame_path(&path, frame, format), false)
        };
        let fmt = self.project.format.clone();
        let graph = self.project.graph.clone();
        let display = self.display_encode();
        let colour_config = self.project.colour.config().ok();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = channel();
        let join = thread::spawn(move || {
            let mut renderer = Renderer::new();
            renderer.set_colour_config(colour_config);
            let result = renderer
                .render(&graph, id, frame, &fmt)
                .ok_or_else(|| "render failed".to_string())
                .and_then(|img| {
                    let (w, h) = (img.w, img.h);
                    let written = if format.is_movie() {
                        MovieWriter::new(&target, format, img.w, img.h, fps).and_then(|mut writer| {
                            writer.write_frame_display(&img, 0.0, &display)?;
                            writer.finish()
                        })
                    } else {
                        engine::output::write_still_display(&img, &target, format, 0.0, &display)
                    };
                    written.map(|_| {
                        if preview {
                            format!(
                                "wrote single-frame {} {target}  ({w}x{h}, {:.3} fps) · use Range for the full movie",
                                format.label(),
                                fps
                            )
                        } else {
                            format!("wrote {target}  ({w}x{h}, {})", format.label())
                        }
                    })
                });
            match result {
                Ok(status) => {
                    let _ = tx.send(RenderEvent::Frame {
                        frame,
                        done: 1,
                        total: 1,
                        path: target.clone(),
                    });
                    let _ = tx.send(RenderEvent::Finished {
                        written: 1,
                        failed: 0,
                        cancelled: false,
                        status: Some(status),
                    });
                }
                Err(error) => {
                    let _ = tx.send(RenderEvent::Error { frame, error });
                    let _ = tx.send(RenderEvent::Finished {
                        written: 0,
                        failed: 1,
                        cancelled: worker_cancel.load(Ordering::Relaxed),
                        status: Some("render failed".into()),
                    });
                }
            }
        });
        self.range = Some(RangeRender {
            join: Some(join),
            rx,
            cancel,
            done: 0,
            total: 1,
            title: "FILE OUT Rendering".into(),
        });
        self.status = format!("rendering frame {}…", frame);
        ctx.request_repaint();
    }

    fn start_range(&mut self, node_hint: Option<NodeId>, ctx: &egui::Context) {
        if self.range.is_some() {
            self.status = "a range render is already running".into();
            return;
        }
        let out = match node_hint {
            Some(id) => self
                .project
                .graph
                .node(id)
                .filter(|n| n.kind.is_output())
                .map(|n| (n.id, n.t("path"), n.e("format"), n.f("fps"))),
            None => self
                .project
                .graph
                .nodes
                .iter()
                .find(|n| n.kind.is_output())
                .map(|n| (n.id, n.t("path"), n.e("format"), n.f("fps"))),
        };
        let Some((id, path, fmt_index, fps)) = out else {
            self.status = "no FileOut node in the tree".into();
            return;
        };
        let format = OutputFormat::from_index(fmt_index);
        let movie_out = if format.is_movie() {
            engine::output::movie_path(&path, format)
        } else {
            path.clone()
        };

        // The green in point and red out point on the Timeline are the range
        // artists expect Range to write, not `project.render_range` (B).
        let selection = self.timeline.selection(&self.project.format);
        let frames = render_frames_for_selection(&self.project.format, selection);
        let Some((render_start, render_end)) = frames.first().zip(frames.last()) else {
            self.status = "empty Timeline selection".into();
            return;
        };
        let (render_start, render_end) = (*render_start, *render_end);
        let total = frames.len();
        let graph = self.project.graph.clone();
        let fmt = self.project.format.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = channel();
        // Resolve colour management on the main thread: the worker needs the
        // same display transform the viewer shows, and the same config for any
        // ColorSpace node in OCIO mode.
        let display = self.display_encode();
        let colour_config = self.project.colour.config().ok();

        let join = thread::spawn(move || {
            let mut renderer = Renderer::new();
            renderer.set_colour_config(colour_config);
            let mut written = 0usize;
            let mut failed = 0usize;
            // Opened lazily on the first rendered frame so the movie inherits
            // the incoming image's resolution instead of the project format.
            let mut writer: Option<MovieWriter> = None;

            for (i, f) in frames.iter().enumerate() {
                if worker_cancel.load(Ordering::Relaxed) {
                    break;
                }
                let Some(img) = renderer.render(&graph, id, *f, &fmt) else {
                    failed += 1;
                    let _ = tx.send(RenderEvent::Error {
                        frame: *f,
                        error: "render failed".into(),
                    });
                    continue;
                };
                let result = if format.is_movie() {
                    if writer.is_none() {
                        match MovieWriter::new(&movie_out, format, img.w, img.h, fps) {
                            Ok(w) => writer = Some(w),
                            Err(e) => {
                                failed += 1;
                                let _ = tx.send(RenderEvent::Error { frame: *f, error: e });
                                continue;
                            }
                        }
                    }
                    match writer.as_mut() {
                        Some(w) => w.write_frame_display(&img, 0.0, &display),
                        None => Err("movie writer unavailable".to_string()),
                    }
                } else {
                    let p = frame_path(&path, *f, format);
                    engine::output::write_still_display(&img, &p, format, 0.0, &display)
                        .map(|_| ())
                };
                match result {
                    Ok(_) => {
                        written += 1;
                        let _ = tx.send(RenderEvent::Frame {
                            frame: *f,
                            done: i + 1,
                            total,
                            path: if format.is_movie() {
                                movie_out.clone()
                            } else {
                                frame_path(&path, *f, format)
                            },
                        });
                    }
                    Err(e) => {
                        failed += 1;
                        let _ = tx.send(RenderEvent::Error { frame: *f, error: e });
                    }
                }
            }

            if let Some(w) = writer.take() {
                if let Err(e) = w.finish() {
                    failed += 1;
                    let _ = tx.send(RenderEvent::Error { frame: 0, error: e });
                }
            }
            let _ = tx.send(RenderEvent::Finished {
                written,
                failed,
                cancelled: worker_cancel.load(Ordering::Relaxed),
                status: None,
            });
        });

        self.range = Some(RangeRender {
            join: Some(join),
            rx,
            cancel,
            done: 0,
            total,
            title: "FILE OUT Rendering".into(),
        });
        self.status = format!(
            "rendering frames {}-{} ({} frames) in background…",
            render_start, render_end, total
        );
        ctx.request_repaint();
    }

    /// Offer to turn a numbered still into a full image sequence. Returns true
    /// when a prompt was shown, so callers can keep their own status message.
    fn offer_sequence(&mut self, id: NodeId, path: &str) -> bool {
        let pb = PathBuf::from(path);
        if engine::video::is_video(&pb) {
            return false;
        }
        match Sequence::detect(&pb) {
            Some(sequence) => {
                self.status = format!(
                    "found {} numbered images: {}–{} (step {})",
                    sequence.count, sequence.first, sequence.last, sequence.step
                );
                self.sequence_prompt = Some(SequencePrompt { node: id, sequence });
                true
            }
            None => false,
        }
    }

    fn apply_sequence(&mut self, prompt: SequencePrompt) {
        let SequencePrompt { node, sequence } = prompt;
        crash::trace(format!(
            "load sequence {} [{}-{} step {}]",
            sequence.pattern, sequence.first, sequence.last, sequence.step
        ));
        let Some(n) = self.project.graph.node_mut(node) else {
            return;
        };
        let (start, end) = sequence_timeline_range(&sequence);
        for (key, value) in [
            ("path", Value::Text(sequence.pattern.clone())),
            ("sequence", Value::Bool(true)),
            ("seq_first", Value::Int(sequence.first)),
            ("seq_last", Value::Int(sequence.last)),
            ("seq_step", Value::Int(sequence.step)),
            ("seq_start", Value::Int(start)),
        ] {
            if let Some(p) = n.param_mut(key) {
                p.value = value;
            }
        }
        self.project.format.start = start;
        self.project.format.end = end;
        self.project.current_frame = start;
        self.project.render_range = None;
        self.anim.reset_clip_view();
        self.renderer.clear_files();
        self.dirty = true;
        self.status = format!(
            "loaded {} images · {}–{} frames · step {}",
            sequence.count, start, end, sequence.step
        );
        let Some(node) = self.project.graph.node(node).cloned() else {
            return;
        };
        if node.b("proxy") && !engine::video::is_video(&node.t("path")) {
            let folder = node.t("proxy_folder");
            let paths: Vec<PathBuf> = (sequence.first..=sequence.last)
                .step_by(sequence.step.max(1) as usize)
                .map(|f| PathBuf::from(engine::file_in_path(&node, f)))
                .filter(|p| p.is_file())
                .collect();
            self.spawn_proxy_build(node.id, paths, folder, false);
        }
    }

    fn sequence_window(&mut self, ctx: &egui::Context) {
        let Some(prompt) = self.sequence_prompt.take() else {
            return;
        };
        let mut open = true;
        let mut choice = 0;
        egui::Window::new("Image sequence")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(format!(
                    "The selected file belongs to a numbered series ({} images, {}–{}, step {}).",
                    prompt.sequence.count,
                    prompt.sequence.first,
                    prompt.sequence.last,
                    prompt.sequence.step
                ));
                ui.label("Load them all into this FileIn, start at frame 0 and set the timeline range?");
                ui.horizontal(|ui| {
                    if ui.button("Load sequence").clicked() {
                        choice = 1;
                    }
                    if ui.button("Single image").clicked() {
                        choice = 2;
                    }
                });
            });
        if !open {
            choice = 2;
        }
        match choice {
            1 => self.apply_sequence(prompt),
            2 => self.status = "kept the selected file as a single image".into(),
            _ => self.sequence_prompt = Some(prompt),
        }
    }

    /// Media browser used by Import, newly added FileIn nodes and the
    /// inspector's "..." button. Keeping one dialog means a FileIn created
    /// from the tool menu is immediately usable, just like an imported one.
    fn pick_media_path() -> Option<PathBuf> {
        let movies = engine::video::VIDEO_EXTENSIONS;
        let stills = [
            "exr", "png", "jpg", "jpeg", "tif", "tiff", "dpx", "bmp", "tga", "hdr", "webp",
        ];
        let all: Vec<&str> = stills.iter().copied().chain(movies.iter().copied()).collect();
        rfd::FileDialog::new()
            .add_filter("All media", &all)
            .add_filter("Video", movies)
            .add_filter("Images", &stills)
            .pick_file()
    }

    /// Open the media browser for a FileIn that was just added to the graph.
    /// Cancelling leaves the empty node in place for the inspector's "..." button.
    fn choose_file_in_media(&mut self, id: NodeId) {
        if let Some(path) = Self::pick_media_path() {
            self.apply_file_in_path(id, &path);
        }
    }

    /// Collect proxy build results on the UI thread. A build only writes PNG
    /// files, so the decode can run off-thread without touching the graph.
    fn poll_proxy_jobs(&mut self, ctx: &egui::Context) {
        let mut finished = Vec::new();
        self.proxy_jobs.retain(|job| match job.rx.try_recv() {
            Ok(result) => {
                finished.push((job.node, job.source.clone(), result));
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        for (node, source, result) in finished {
            let name = self.project.node_name(Some(node));
            match result {
                Ok(proxies) => {
                    self.status = format!(
                        "{}: built {} proxies for {} (1/2, 1/4, 1/8)",
                        name,
                        proxies.len(),
                        source.display()
                    );
                    self.dirty = true;
                }
                Err(error) => {
                    self.status = format!("{}: proxy build failed: {error}", name);
                }
            }
            ctx.request_repaint();
        }
    }

    /// Queue a proxy build for one or more concrete still paths. Explicit
    /// Build clicks force generation; import generation respects the large-
    /// source threshold in `engine::file_proxy`.
    fn spawn_proxy_build(
        &mut self,
        id: NodeId,
        paths: Vec<PathBuf>,
        folder: String,
        force: bool,
    ) {
        if paths.is_empty() {
            return;
        }
        let duplicate = self
            .proxy_jobs
            .iter()
            .any(|job| job.node == id && job.source == paths[0]);
        if duplicate {
            return;
        }
        let (tx, rx) = channel();
        let first = paths[0].clone();
        let join = thread::spawn(move || {
            let mut results = Vec::new();
            let mut first_error = None;
            for path in paths {
                match engine::file_proxy::generate_all(&path, &folder, force) {
                    Ok(made) => results.extend(made),
                    Err(error) if first_error.is_none() => first_error = Some(error),
                    Err(_) => {}
                }
            }
            let _ = tx.send(match first_error {
                Some(error) => Err(error),
                None => Ok(results),
            });
        });
        self.proxy_jobs.push(ProxyJob {
            _join: join,
            rx,
            node: id,
            source: first.clone(),
        });
        self.status = format!("building proxies for {}", first.display());
    }

    /// Auto-build proxies when a large still is imported. Movies and small
    /// images leave no files behind.
    fn auto_build_file_proxies(&mut self, id: NodeId, path: &Path) {
        if engine::video::is_video(path) || !path.is_file() {
            return;
        }
        let Some(node) = self.project.graph.node(id) else {
            return;
        };
        if node.kind != NodeKind::FileIn || !node.b("proxy") {
            return;
        }
        let folder = node.t("proxy_folder");
        self.spawn_proxy_build(id, vec![path.to_path_buf()], folder, false);
    }

    /// Inspector Build button: regenerate all three sizes even for smaller
    /// stills, so the artist can force proxies for any source.
    fn build_file_proxies(&mut self, id: NodeId) {
        let Some(node) = self.project.graph.node(id).cloned() else {
            return;
        };
        if node.kind != NodeKind::FileIn {
            return;
        }
        let frame = self.project.current_frame;
        let path = PathBuf::from(engine::file_in_path(&node, frame));
        if engine::video::is_video(&path) {
            self.status = "proxy: movies are streamed, not copied into still proxies".into();
            return;
        }
        let folder = node.t("proxy_folder");
        self.spawn_proxy_build(id, vec![path], folder, true);
    }

    /// FileIn nodes that opt into proxies but have no proxy file yet. Opening
    /// a comp used to leave `proxy=True` nodes pointing at full-resolution
    /// media, so every scrub decoded the originals. Rebuild those files in the
    /// background, just like the explicit inspector Build button.
    fn missing_proxy_sources(project: &Project, frame: i32) -> Vec<(NodeId, PathBuf, String)> {
        let mut pending = Vec::new();
        for node in &project.graph.nodes {
            if node.kind != NodeKind::FileIn || !node.b("proxy") {
                continue;
            }
            let Some(divisor) = engine::file_proxy::divisor_for_index(node.e("proxy_scale")) else {
                continue;
            };
            let source = PathBuf::from(engine::file_in_path(node, frame));
            if source.as_os_str().is_empty()
                || !source.is_file()
                || engine::video::is_video(&source)
            {
                continue;
            }
            let proxy =
                engine::file_proxy::proxy_path(&source, divisor, &node.t("proxy_folder"));
            if proxy.is_file() {
                continue;
            }
            pending.push((node.id, source, node.t("proxy_folder")));
        }
        pending
    }

    fn build_missing_project_proxies(&mut self) {
        let frame = self.project.current_frame;
        for (id, source, folder) in Self::missing_proxy_sources(&self.project, frame) {
            self.spawn_proxy_build(id, vec![source], folder, true);
        }
    }

    /// Write a media path into a FileIn and adopt movie timing. This is the
    /// non-interactive part shared by the browser and OS file drops.
    fn set_file_in_path(&mut self, id: NodeId, path: &Path) {
        let text = path.to_string_lossy().to_string();
        crash::trace(format!("FileIn {} -> {}", id, text));
        if let Some(node) = self.project.graph.node_mut(id) {
            if let Some(param) = node.param_mut("path") {
                param.value = Value::Text(text);
            }
        }
        self.renderer.clear_files();
        self.dirty = true;
        self.auto_build_file_proxies(id, path);
        if engine::video::is_video(path) {
            match engine::video::probe(path) {
                Ok(info) => {
                    self.project.format.width = info.width as u32;
                    self.project.format.height = info.height as u32;
                    self.project.format.fps = info.fps;
                    self.project.format.start = 0;
                    self.project.format.end = info.end_frame(0).max(0);
                    self.project.current_frame = 0;
                    self.project.render_range = None;
                    self.anim.reset_clip_view();
                    self.status = format!(
                        "imported {} · {}x{} · {:.3} fps · {} frames",
                        path.display(),
                        info.width,
                        info.height,
                        info.fps,
                        info.frames
                    );
                }
                Err(e) => {
                    self.status = format!("imported {} (movie probe failed: {})", path.display(), e);
                }
            }
        }
    }

    /// Fill a FileIn with a chosen path and adopt movie timing or offer to
    /// load a numbered still as a sequence.
    fn apply_file_in_path(&mut self, id: NodeId, path: &Path) {
        self.set_file_in_path(id, path);
        if engine::video::is_video(path) {
            return;
        }
        let text = path.to_string_lossy().to_string();
        if !self.offer_sequence(id, &text) {
            self.status = format!("imported {}", path.display());
        }
    }

    /// Still formats accepted by the media browser and by OS file drops.
    const STILL_EXTENSIONS: &'static [&'static str] = &[
        "exr", "png", "jpg", "jpeg", "tif", "tiff", "dpx", "bmp", "tga", "hdr", "webp",
    ];

    fn is_media_path(path: &Path) -> bool {
        let Some(extension) = path.extension().and_then(|e| e.to_str()) else {
            return false;
        };
        let extension = extension.to_ascii_lowercase();
        Self::STILL_EXTENSIONS.contains(&extension.as_str())
            || engine::video::VIDEO_EXTENSIONS.contains(&extension.as_str())
    }

    /// Only local paths can populate a FileIn. The web backend may supply
    /// bytes without a path, which this native build cannot resolve.
    fn dropped_media_paths(files: &[egui::DroppedFile]) -> Vec<PathBuf> {
        files
            .iter()
            .filter_map(|file| file.path.clone())
            .filter(|path| Self::is_media_path(path) && path.is_file())
            .collect()
    }

    /// A drop targets the FileIn under the pointer first, then the inspector
    /// selection, then the graph marquee selection. Other node kinds are not
    /// silently repurposed: a drop on them creates a new FileIn instead.
    fn drop_target_file_in(&self, pointer: Option<Pos2>) -> Option<NodeId> {
        file_in_drop_target(
            &self.project.graph,
            &self.graph,
            pointer,
            self.project.selected,
            &self.graph.selection,
        )
    }

    /// Create a FileIn from an OS drop. Numbered siblings are loaded as a
    /// sequence immediately: the drop itself is the confirmation, so no extra
    /// modal prompt is needed.
    fn add_file_in_from_drop(&mut self, path: &Path, pos: [f32; 2]) {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Media")
            .to_string();
        let first_node = self.project.graph.nodes.is_empty();
        let id = self
            .project
            .graph
            .add_node_named(NodeKind::FileIn, &stem, pos);
        self.project.selected = Some(id);
        self.graph.selection.clear();
        if first_node {
            self.graph.needs_fit = true;
        }
        self.set_file_in_path(id, path);
        if engine::video::is_video(path) {
            return;
        }
        match Sequence::detect(path) {
            Some(sequence) => self.apply_sequence(SequencePrompt { node: id, sequence }),
            None => self.status = format!("dropped {}", path.display()),
        }
    }

    /// Route files dragged in from Explorer/Finder into FileIn nodes. A drop
    /// over an existing FileIn fills that node; anywhere else creates one at
    /// the drop point. Duplicate frame paths collapse to one sequence.
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let (files, pointer) = ctx.input(|i| (i.raw.dropped_files.clone(), i.pointer.latest_pos()));
        if files.is_empty() {
            return;
        }
        let mut paths = Self::dropped_media_paths(&files);
        if paths.is_empty() {
            self.status = "drop an image or movie file to create a File In".into();
            return;
        }
        let mut seen = HashSet::new();
        paths.retain(|path| seen.insert(path.clone()));

        if let Some(id) = self.drop_target_file_in(pointer) {
            self.apply_file_in_path(id, &paths[0]);
            if paths.len() > 1 {
                let name = self.project.node_name(Some(id));
                self.status = format!(
                    "dropped {} files into {} · first file loaded; numbered siblings were detected from its folder",
                    paths.len(),
                    name
                );
            }
            return;
        }

        let mut pos = pointer
            .filter(|p| self.graph.canvas.contains(*p))
            .map(|p| self.graph.world_at_screen(p))
            .unwrap_or_else(|| self.graph.creation_world());
        let mut groups = HashSet::new();
        let mut created = 0usize;
        for path in &paths {
            let group = if engine::video::is_video(path) {
                path.to_string_lossy().to_string()
            } else {
                Sequence::detect(path)
                    .map(|sequence| sequence.pattern)
                    .unwrap_or_else(|| path.to_string_lossy().to_string())
            };
            if !groups.insert(group) {
                continue;
            }
            self.add_file_in_from_drop(path, pos);
            pos[1] += 150.0;
            created += 1;
        }
        if created > 1 {
            self.status = format!("dropped {} media file(s) as File In nodes", created);
        }
    }

    /// Add a FileIn node for a still or movie and adopt movie timing/format.
    fn import_media(&mut self) {
        let Some(path) = Self::pick_media_path() else {
            return;
        };
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Media")
            .to_string();
        let pos = self
            .project
            .selected
            .and_then(|id| self.project.graph.node(id))
            .map(|n| [n.pos[0] - 280.0, n.pos[1] + 240.0])
            .unwrap_or([0.0, 0.0]);
        let first_node = self.project.graph.nodes.is_empty();
        let id = self
            .project
            .graph
            .add_node_named(NodeKind::FileIn, &stem, pos);
        self.project.selected = Some(id);
        self.graph.selection.clear();
        if first_node {
            self.graph.needs_fit = true;
        }
        self.apply_file_in_path(id, &path);
    }

    fn open(&mut self) {
        if let Some(job) = self.tracking.take() {
            job.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(p) = rfd::FileDialog::new()
            .add_filter(
                "Noda project",
                &["noda"],
            )
            .pick_file()
        {
            self.load_project(&p);
        }
    }

    /// Load a project into the running application. Shared by the Open dialog
    /// and by a path passed on the command line, so both behave identically.
    fn load_project(&mut self, p: &Path) {
        crash::trace(format!("open project {}", p.display()));
        match Project::load_recovered(p) {
            Ok(report) => {
                self.project = report.project;
                self.anim.reset_clip_view();
                let media_notes = std::mem::take(&mut self.project.load_notes);
                if report.recovered {
                    // The damaged source is left exactly as it was. Clear
                    // the save target so the recovered content can only be
                    // written through Save As, never over the original.
                    self.path = None;
                    let detail = report.warnings.join(" | ");
                    self.status = format!(
                        "recovered {} node(s) from {} — {} | source untouched; use Save As",
                        self.project.graph.nodes.len(),
                        p.display(),
                        detail
                    );
                } else {
                    self.path = Some(p.to_path_buf());
                    self.status = format!("opened {}", p.display());
                    self.remember_recent(p);
                }
                if !media_notes.is_empty() {
                    self.status = format!("{} | {}", self.status, media_notes.join(" | "));
                }
                self.saved_edit_signature = self.path.as_deref()
                    .map(|path| edit_signature(&self.project, Some(path)));
                self.last_autosave = Instant::now();
                // Loading a document starts a fresh edit session; undoing
                // into the previously open project would be surprising.
                self.history.clear();
                self.skip_history_commit = true;
                for viewport in &mut self.viewport3ds {
                    viewport.clear_solve_points();
                }
                self.camera_solve_progress = None;
                self.contact_sheet_build = None;
                self.contact_sheet_progress = None;
                self.renderer.clear_files();
                self.graph.needs_fit = true;
                self.dirty = true;
                self.build_missing_project_proxies();
                crash::set_project(self.path.as_deref());
            }
            Err(e) => self.status = format!("open failed: {}", e),
        }
    }

    /// Save the current project after the configured idle time. A held drag,
    /// range render or track analysis is not interrupted by a disk write.
    fn autosave(&mut self, ctx: &egui::Context) {
        let elapsed = self.last_autosave.elapsed();
        let interval = Duration::from_secs(self.preferences.autosave_interval_secs as u64);
        // Rebuild state is not a reason to postpone autosave: a long session of
        // edits used to leave `deferred_rebuild`, `full_pending` or
        // `preview_active` set and the project was never written. A bounded
        // hard deadline guarantees a save even during a long gesture.
        let interacting = ctx.input(|i| i.pointer.primary_down())
            || self.history.open.is_some()
            || self.timeline.playing
            || self.range.is_some()
            || self.tracking.is_some();
        let busy = autosave_busy(interacting, elapsed, interval);
        // `dirty` only invalidates rendering and is cleared after a rebuild.
        // Gate by timing first, then compare with the last persisted state.
        if self.preferences.autosave_due(true, self.path.is_some(), elapsed, busy) {
            self.last_autosave = Instant::now();
            if has_unsaved_edits(
                &self.project, self.path.as_deref(), self.saved_edit_signature.as_deref(),
            ) {
                self.save_internal(false, true);
            }
        }
        if self.preferences.autosave_enabled && self.path.is_some() {
            // Wake even when egui is otherwise idle. If a due save is blocked,
            // use a short poll rather than requesting an immediate busy loop.
            ctx.request_repaint_after(
                interval.saturating_sub(self.last_autosave.elapsed())
                    .max(Duration::from_millis(100)),
            );
        }
    }

    /// Record a project in the File › Open Recent list and persist it.
    ///
    /// The preference file is small and written atomically, so saving it here
    /// costs nothing measurable compared with loading the project itself. A
    /// failure is reported on the status line rather than swallowed: a recent
    /// list that silently stops growing is confusing.
    fn remember_recent(&mut self, path: &Path) {
        self.preferences.push_recent(path);
        if let Err(error) = self.preferences.save() {
            self.status
                .push_str(&format!(" · could not save recent list: {error}"));
        }
    }

    fn mcp_scope_allowed(&self, scope: Scope) -> bool {
        match scope {
            Scope::Read => true,
            Scope::Edit => self.preferences.mcp_allow_edit,
            Scope::Files => self.preferences.mcp_allow_files,
            Scope::Render => self.preferences.mcp_allow_render,
        }
    }

    /// Restart the loopback server after a Preferences change. Dropping the
    /// old server stops its accept loop before the new port is bound.
    fn sync_mcp_server(&mut self) {
        self.mcp_server = None;
        self.mcp_commands = None;
        if self.mcp_confirm.is_some() {
            self.mcp_confirm = None;
            self.status = "MCP permission cancelled by settings change".into();
        }
        let (server, commands, status) = start_mcp_server(&self.preferences);
        self.mcp_server = server;
        self.mcp_commands = commands;
        self.mcp_status = status;
        self.status = format!("MCP · {}", self.mcp_status);
    }

    /// Bridge the HTTP worker's queue into the UI thread. The endpoint keeps
    /// repainting Noda while enabled, otherwise a waiting tool call would only
    /// be answered after the next mouse movement.
    fn poll_mcp_commands(&mut self, ctx: &egui::Context) {
        if self.mcp_server.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if self.mcp_confirm.is_some() {
            ctx.request_repaint();
        }
        for _ in 0..8 {
            if self.mcp_confirm.is_some() {
                break;
            }
            let next = self
                .mcp_commands
                .as_ref()
                .and_then(|rx| rx.try_recv().ok());
            let Some(command) = next else { break };
            self.handle_mcp_command(command, ctx);
        }
    }

    fn handle_mcp_command(&mut self, command: McpCommand, ctx: &egui::Context) {
        let tool_name = command.name.clone();
        let Some(scope) = mcp::tool_scope(&tool_name) else {
            send_mcp_reply(command, Err(format!("unknown tool: {tool_name}")));
            return;
        };
        if !self.mcp_scope_allowed(scope) {
            if self.preferences.mcp_audit {
                mcp::audit(&tool_name, &command.args, "denied", "scope disabled");
            }
            send_mcp_reply(
                command,
                Err(format!("MCP {} scope is disabled in Preferences", scope.label())),
            );
            return;
        }
        let destructive = matches!(tool_name.as_str(), "noda.remove_node" | "noda.save_project")
            || (tool_name == "noda.render_node" && command.args.get("path").is_some());
        if self.preferences.mcp_confirm_edits && destructive {
            let message = format!(
                "{} wants to call {}.\n\n{}\n\nAllow this change in Noda?",
                scope.label(),
                tool_name,
                serde_json::to_string_pretty(&command.args).unwrap_or_default()
            );
            if self.preferences.mcp_audit {
                mcp::audit(&tool_name, &command.args, "pending", "awaiting GUI");
            }
            self.mcp_confirm = Some(McpConfirmation {
                command,
                title: format!("MCP · {tool_name}"),
                message,
            });
            self.status = format!("MCP permission required · {tool_name}");
            ctx.request_repaint();
            return;
        }
        self.execute_mcp_command(command, ctx);
    }

    fn mcp_read_result(&self, command: &McpCommand) -> Result<Json, String> {
        let value = match command.name.as_str() {
            "noda.ping" => json!({ "ok": true, "product": "Noda", "scope": "live" }),
            "noda.get_project" => json!({
                "name": self.project.name,
                "width": self.project.format.width,
                "height": self.project.format.height,
                "fps": self.project.format.fps,
                "start": self.project.format.start,
                "end": self.project.format.end,
                "frame": self.project.current_frame,
                "viewer": self.project.viewer,
                "nodes": self.project.graph.nodes.len(),
                "mcp": self.mcp_status,
            }),
            "noda.list_nodes" => json!({
                "nodes": self.project.graph.nodes.iter().map(|n| json!({
                    "id": n.id,
                    "name": n.name,
                    "class": n.kind.class_name(),
                    "pos": n.pos,
                    "bypassed": n.bypass,
                })).collect::<Vec<_>>(),
            }),
            "noda.get_node" => {
                let id = mcp::arg_id(&command.args, "id")?;
                json!({ "node": mcp::node_json(id, &self.project).ok_or("node not found")? })
            }
            "noda.get_selection" => json!({ "selection": self.graph.selection }),
            "noda.get_status" => json!({
                "status": self.status,
                "mcp": self.mcp_status,
                "dirty": self.dirty,
            }),
            other => return Err(format!("unknown tool: {other}")),
        };
        Ok(mcp::tool_text(
            serde_json::to_string_pretty(&value).unwrap_or_default(),
        ))
    }

    fn execute_mcp_command(&mut self, command: McpCommand, ctx: &egui::Context) {
        let result = self.run_mcp_tool(&command, ctx);
        if self.preferences.mcp_audit {
            let outcome = match &result {
                Ok(_) => "ok",
                Err(message) => message.as_str(),
            };
            mcp::audit(&command.name, &command.args, "executed", outcome);
        }
        if result.is_ok() {
            self.status = format!("MCP · {}", command.name);
        }
        send_mcp_reply(command, result);
        ctx.request_repaint();
    }

    fn run_mcp_tool(&mut self, command: &McpCommand, ctx: &egui::Context) -> Result<Json, String> {
        let name = command.name.as_str();
        let args = &command.args;
        if mcp::tool_scope(name) == Some(Scope::Read) {
            return self.mcp_read_result(command);
        }
        match name {
            "noda.undo" => {
                self.undo();
                Ok(json!({ "status": self.status }))
            }
            "noda.redo" => {
                self.redo();
                Ok(json!({ "status": self.status }))
            }
            "noda.save_project" => {
                let path = args
                    .get("path")
                    .and_then(Json::as_str)
                    .map(PathBuf::from)
                    .or_else(|| self.path.clone())
                    .ok_or("no project path; pass a path argument")?;
                let old_path = self.path.clone();
                self.path = Some(path.clone());
                if self.save_internal(false, false) {
                    Ok(json!({ "path": path.display().to_string(), "status": self.status }))
                } else {
                    self.path = old_path;
                    Err(self.status.clone())
                }
            }
            "noda.render_node" => {
                let id = args
                    .get("id")
                    .map(|_| mcp::arg_id(args, "id"))
                    .transpose()?
                    .or(self.project.viewer)
                    .ok_or("no viewer node and no id supplied")?;
                let frame = args
                    .get("frame")
                    .map(|_| mcp::arg_i32(args, "frame"))
                    .transpose()?
                    .unwrap_or(self.project.current_frame);
                let scale = args
                    .get("scale")
                    .map(|_| mcp::arg_f32(args, "scale"))
                    .transpose()?
                    .unwrap_or(1.0)
                    .clamp(0.01, 1.0);
                let path = args.get("path").and_then(Json::as_str).map(str::to_string);
                let mut fmt = self.project.format.clone();
                fmt.width = ((fmt.width as f32 * scale).round() as u32).max(1);
                fmt.height = ((fmt.height as f32 * scale).round() as u32).max(1);
                let mut renderer = Renderer::new();
                renderer.set_preview_scale(scale);
                renderer.set_file_decode_limit(Some(2048));
                renderer.set_colour_config(self.project.colour.config().ok());
                let img = renderer
                    .render(&self.project.graph, id, frame, &fmt)
                    .ok_or_else(|| {
                        format!(
                            "node {} returned no image at frame {}",
                            id, frame
                        )
                    })?;
                if let Some(path) = path.as_deref() {
                    let encode = match self.project.colour.display_processor() {
                        Ok(Some(processor)) => engine::DisplayEncode::Ocio(processor),
                        Ok(None) => engine::DisplayEncode::Gamma(1.0),
                        Err(error) => {
                            eprintln!("MCP render colour management unavailable: {error}");
                            engine::DisplayEncode::Gamma(1.0)
                        }
                    };
                    engine::write_png_display(&img, path, 0.0, &encode)
                        .map_err(|e| format!("write PNG: {e}"))?;
                }
                Ok(json!({
                    "id": id,
                    "frame": frame,
                    "scale": scale,
                    "width": img.w,
                    "height": img.h,
                    "path": path,
                    "logs": renderer.log.last(),
                }))
            }
            "noda.set_frame" => {
                let frame = mcp::arg_i32(args, "frame")?;
                self.project.current_frame = frame;
                self.status = format!("frame {frame}");
                Ok(json!({ "frame": frame }))
            }
            _ => {
                let before = self.snapshot();
                let mut changed = false;
                let result = match name {
                    "noda.set_param" => {
                        let id = mcp::arg_id(args, "id")?;
                        let key = mcp::arg_str(args, "key")?;
                        let frame = args
                            .get("frame")
                            .map(|_| mcp::arg_i32(args, "frame"))
                            .transpose()?
                            .unwrap_or(self.project.current_frame);
                        let keyframe = args
                            .get("keyframe")
                            .and_then(Json::as_bool)
                            .unwrap_or(false);
                        let node = self
                            .project
                            .graph
                            .node_mut(id)
                            .ok_or_else(|| format!("node {id} not found"))?;
                        let param = node
                            .param_mut(key)
                            .ok_or_else(|| format!("unknown parameter {key:?}"))?;
                        let value = mcp::parse_param_value(
                            param,
                            args.get("value").unwrap_or(&Json::Null),
                        )?;
                        if keyframe {
                            param.set_key(frame as f32, value, Interp::Linear);
                            changed = true;
                        } else if param.value != value {
                            param.value = value;
                            changed = true;
                        }
                        Ok(json!({ "id": id, "key": key, "frame": frame, "keyframe": keyframe }))
                    }
                    "noda.add_node" => {
                        let class = mcp::arg_str(args, "class")?;
                        let kind = NodeKind::from_class(class)
                            .ok_or_else(|| format!("unknown node class {class:?}"))?;
                        if !kind.is_creatable() {
                            return Err(format!("{class} is not available in this build"));
                        }
                        let x = args
                            .get("x")
                            .map(|_| mcp::arg_f32(args, "x"))
                            .transpose()?
                            .unwrap_or(0.0);
                        let y = args
                            .get("y")
                            .map(|_| mcp::arg_f32(args, "y"))
                            .transpose()?
                            .unwrap_or(0.0);
                        let id = self.project.graph.add_node(kind, [x, y]);
                        if let Some(name) = args.get("name").and_then(Json::as_str) {
                            if !name.trim().is_empty() {
                                if let Some(node) = self.project.graph.node_mut(id) {
                                    node.name = name.trim().to_string();
                                }
                            }
                        }
                        self.finish_added_node(id, kind, None);
                        changed = true;
                        Ok(json!({ "id": id, "node": mcp::node_json(id, &self.project) }))
                    }
                    "noda.remove_node" => {
                        let id = mcp::arg_id(args, "id")?;
                        let name = self
                            .project
                            .graph
                            .node(id)
                            .map(|n| n.name.clone())
                            .ok_or("node not found")?;
                        self.project.graph.remove_node(id);
                        self.graph.selection.retain(|selected| *selected != id);
                        if self.project.viewer == Some(id) {
                            self.project.viewer = None;
                        }
                        for pane in &mut self.pane_views {
                            if pane.source == Some(id) {
                                pane.source = None;
                                pane.image = None;
                                pane.texture = None;
                            }
                        }
                        changed = true;
                        Ok(json!({ "id": id, "name": name }))
                    }
                    "noda.connect" => {
                        let from = mcp::arg_id(args, "from")?;
                        let to = mcp::arg_id(args, "to")?;
                        let slot = mcp::arg_i32(args, "slot")?;
                        if slot < 0 {
                            return Err("slot must not be negative".into());
                        }
                        let slot = slot as usize;
                        self.project.graph.connect(from, to, slot)?;
                        changed = true;
                        Ok(json!({ "from": from, "to": to, "slot": slot }))
                    }
                    "noda.disconnect" => {
                        let to = mcp::arg_id(args, "to")?;
                        let slot = mcp::arg_i32(args, "slot")?;
                        if slot < 0 {
                            return Err("slot must not be negative".into());
                        }
                        let slot = slot as usize;
                        let node = self
                            .project
                            .graph
                            .node_mut(to)
                            .ok_or_else(|| format!("node {to} not found"))?;
                        if slot >= node.inputs.len() {
                            return Err("no such input".into());
                        }
                        node.inputs[slot] = None;
                        changed = true;
                        Ok(json!({ "to": to, "slot": slot }))
                    }
                    "noda.set_bypass" => {
                        let id = mcp::arg_id(args, "id")?;
                        let bypass = args
                            .get("bypass")
                            .and_then(Json::as_bool)
                            .ok_or("bypass must be a boolean")?;
                        let node = self
                            .project
                            .graph
                            .node_mut(id)
                            .ok_or_else(|| format!("node {id} not found"))?;
                        if node.bypass != bypass {
                            node.bypass = bypass;
                            changed = true;
                        }
                        Ok(json!({ "id": id, "bypass": bypass }))
                    }
                    "noda.rename_node" => {
                        let id = mcp::arg_id(args, "id")?;
                        let name = mcp::arg_str(args, "name")?.to_string();
                        let mut status = String::new();
                        rename_node_edit(&mut self.project, id, name, &mut status);
                        if status.is_empty() {
                            return Err(format!("node {id} not found"));
                        }
                        changed = true;
                        self.status = status.clone();
                        Ok(json!({ "id": id, "status": status }))
                    }
                    "noda.set_viewer" => {
                        let id = mcp::arg_id(args, "id")?;
                        let kind = self
                            .project
                            .graph
                            .node(id)
                            .map(|n| n.kind)
                            .ok_or("node not found")?;
                        if !kind.can_send_to_viewer() {
                            return Err("node cannot drive the Viewer".into());
                        }
                        self.project.viewer = Some(id);
                        changed = true;
                        Ok(json!({ "viewer": id }))
                    }
                    other => Err(format!("unknown tool: {other}")),
                };
                if changed {
                    self.history.push(before);
                    self.history.frame = None;
                    self.history.open = None;
                    self.dirty = true;
                    self.last_change = Instant::now();
                    ctx.request_repaint();
                }
                result
            }
        }
    }

    fn mcp_confirm_window(&mut self, ctx: &egui::Context) {
        if self.mcp_confirm.is_none() {
            return;
        }
        let mut open = true;
        let mut decision = None;
        egui::Window::new("MCP permission")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                if let Some(pending) = self.mcp_confirm.as_ref() {
                    ui.label(RichText::new(&pending.title).strong());
                    ui.add_space(6.0);
                    ui.label(&pending.message);
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Deny").clicked() {
                        decision = Some(false);
                    }
                    if ui.button("Allow").clicked() {
                        decision = Some(true);
                    }
                });
            });
        if !open {
            decision = Some(false);
        }
        let Some(allowed) = decision else { return };
        let Some(pending) = self.mcp_confirm.take() else { return };
        if self.preferences.mcp_audit {
            mcp::audit(
                &pending.command.name,
                &pending.command.args,
                if allowed { "allowed" } else { "denied" },
                "GUI",
            );
        }
        if allowed {
            self.execute_mcp_command(pending.command, ctx);
        } else {
            self.status = format!("MCP call denied · {}", pending.command.name);
            send_mcp_reply(pending.command, Err("MCP call denied in Noda".into()));
            ctx.request_repaint();
        }
    }

    /// Save the project. Returns true only when a path was chosen and the
    /// write succeeded, so the quit confirmation can proceed after a real save.
    fn save(&mut self, force_dialog: bool) -> bool {
        self.save_internal(force_dialog, false)
    }

    fn save_internal(&mut self, force_dialog: bool, autosave: bool) -> bool {
        let path = if force_dialog {
            None
        } else {
            self.path.clone()
        }
        .or_else(|| {
            rfd::FileDialog::new()
                .add_filter("Noda project", &["noda"])
                .set_file_name("project.noda")
                .save_file()
        });
        let Some(p) = path else { return false };

        let allow_backup = autosave || self.preferences.backup_on_manual_save;
        let display = p.display().to_string();
        match backup::save_project(&self.project, &p, &self.preferences, allow_backup) {
            Ok(outcome) => {
                self.path = Some(p.clone());
                // Keep the crash reporter pointed at the file that now holds
                // the work, including after a Save As.
                crash::set_project(self.path.as_deref());
                self.saved_edit_signature = Some(edit_signature(&self.project, self.path.as_deref()));
                // Saving does not mean a pending image rebuild has completed.
                self.last_autosave = Instant::now();
                let verb = if autosave { "autosaved" } else { "saved" };
                self.status = format!("{} {}", verb, display);
                if let Some(dest) = outcome.backup {
                    let name = dest
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.status.push_str(&format!(" · backup {}", name));
                }
                if let Some(e) = outcome.backup_error {
                    self.status.push_str(&format!(" · backup failed: {}", e));
                }
                if outcome.pruned > 0 {
                    self.status
                        .push_str(&format!(" · pruned {} old backup(s)", outcome.pruned));
                }
                if let Some(e) = outcome.prune_error {
                    self.status.push_str(&format!(" · prune failed: {}", e));
                }
                // Save As introduces a new path; Save refreshes its position.
                // Autosave goes through the same path, which is harmless
                // because the entry is de-duplicated and moved to the front.
                self.remember_recent(&p);
                true
            }
            Err(e) => {
                self.status = format!("save failed: {}", e);
                false
            }
        }
    }
}

impl eframe::App for SlateApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // eframe applies the OS theme after the app is constructed, which would
        // discard the custom palette installed in `new`. Re-install whenever the
        // active style is not ours.
        if ctx.style().visuals.panel_fill != theme::BG_PANEL {
            theme::install(ctx);
        }
        // The native title-bar X arrives as a close request. Cancel it while
        // the Save / Abort / Confirmation window is deciding, otherwise the
        // process exits before the artist can answer.
        let native_close = ctx.input(|i| i.viewport().close_requested());
        if native_close && !self.quit_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit_confirm_open = true;
        }
        self.poll_update();
        self.poll_mcp_commands(ctx);
        // Snapshot only frames that can mutate the project. Idle repaints do
        // not pay for a clone, and playback/scrubbing is excluded from the
        // signature so it never consumes an undo slot.
        let interactive = ctx.input(|i| {
            i.pointer.primary_down()
                || i
                    .events
                    .iter()
                    .any(|e| !matches!(e, egui::Event::PointerMoved(_)))
        });
        // A held pointer keeps one transaction open. Cloning the project for
        // every mouse-move frame only to discard the clone inside begin_frame
        // was one of the main causes of sticky drags.
        if interactive && self.history.open.is_none() {
            self.history.begin_frame(self.snapshot());
        }
        self.handle_dropped_files(ctx);
        self.poll_proxy_jobs(ctx);
        if self.color_picker.is_some() || self.crypto_picker.is_some() {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.color_picker = None;
                self.crypto_picker = None;
                self.viewer.clear_color_pick();
                self.status = "pick cancelled".into();
            }
        }
        let vp = self.viewer.display_params();
        let colour = self.project.colour.clone();
        if vp != self.last_view || self.last_colour.as_ref() != Some(&colour) {
            self.last_view = vp;
            self.last_colour = Some(colour);
            // Display-only change: no need to re-evaluate the graph. A GPU
            // frame rebuilds its paint callback with the new params at paint
            // time. The control-monitor window still needs a correct CPU
            // texture because it can fall back to that image in an embedded
            // viewport or when the GPU callback is unavailable.
            if self.gpu_frame.is_none() || self.duplicate_viewer_open() {
                self.refresh_texture(ctx);
            }
        }
        let mut actions: Vec<Action> = Vec::new();
        self.shortcuts(ctx, &mut actions);
        if self.fullscreen_viewer {
            // No menus, status strip or side panels: just the image and the
            // transport at the bottom. Ctrl/Cmd+Space restores the previous layout.
            self.timeline_panel(ctx);
            egui::CentralPanel::default()
                .frame(egui::Frame::none())
                .show(ctx, |ui| self.viewer_panel(ui, &mut actions));
        } else if let Some(pane) = self.maximized_pane {
            // A docked pane can fill the main window just like the viewer's
            // fullscreen mode, without hiding its own header controls.
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.maximized_pane = None;
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::none())
                .show(ctx, |ui| self.pane_contents(pane, ui, &mut actions));
        } else {
            self.menu(ctx, &mut actions);
            self.bottom_margin(ctx);
            self.status_bar(ctx);
            if self.workspace == Workspace::Classic {
                self.timeline_panel(ctx);
                self.splitter_input(ctx);
                self.node_panel(ctx, &mut actions);
                self.main_area(ctx, &mut actions);
            } else {
                self.workspace_input(ctx);
                self.workspace_area(ctx, &mut actions);
            }
        }
        // Floating panes are native windows. Their actions are collected in
        // the same frame and applied with the main window's actions below.
        self.show_floating_panes(ctx, &mut actions);
        let mut expression_changed = false;
        params::show_expression_editor(ctx, &mut self.project, &mut expression_changed);
        if expression_changed {
            self.viewer.pin_fit_from_edit();
            self.dirty = true;
        }
        self.about_window(ctx);
        self.preferences_window(ctx);
        self.welcome_window(ctx);
        self.update_result_window(ctx);
        self.quit_confirm_window(ctx);
        self.mcp_confirm_window(ctx);
        self.apply(actions, ctx);
        // Instance knobs are shared: reconcile after UI edits and actions but
        // before autosave/undo commit, so one gesture stays one undo step and
        // the viewer sees the propagated values in the same frame.
        if self.project.graph.sync_instances() {
            self.dirty = true;
        }
        self.autosave(ctx);
        self.sequence_window(ctx);
        self.poll_track(ctx);
        self.poll_camera_solve(ctx);
        self.poll_range(ctx);
        self.playback(ctx);
        self.finish_history(ctx);

        // Apply actions and background events BEFORE deciding whether the
        // image must be rebuilt. Previously this block ran above the panels,
        // so a click that set `dirty` was only consumed on the next frame:
        // the graph was painted without the new node, then the frame froze on
        // a 2.4 s rebuild before the node finally appeared. Now the action is
        // visible in the same frame and the rebuild follows it.
        //
        // Node positions and live connection lines do not change the rendered
        // image. Rebuilding on every mouse-move frame made footage-heavy comps
        // feel frozen, so defer the refresh until the graph gesture ends.
        let pointer_down = ctx.input(|i| i.pointer.primary_down());
        // A 3D gizmo drag lives in the viewport state, not in the 2D graph's
        // gesture state. Counting it here keeps the 2D Viewer and thumbnail
        // rebuilds deferred until the artist releases the handle.
        let viewport_interacting = self.viewport3ds.iter().any(|v| v.is_interacting());
        let continuous_interaction =
            self.graph.is_interacting() || viewport_interacting || pointer_down;
        let live_viewer_edit = std::mem::take(&mut self.viewer_edit_pending);
        let mut rebuilt = false;
        // A ContactSheet is built one tile per frame. Keep the loop running at
        // the scale that started it; going through rebuild_request here would
        // idle as soon as `dirty` clears and strand the sheet half-built.
        if let Some(scale) = self.contact_sheet_build.as_ref().map(|b| b.scale) {
            self.deferred_rebuild = false;
            self.dirty = false;
            self.full_pending = false;
            self.last_change = Instant::now();
            self.rebuild(ctx, scale);
            rebuilt = true;
        } else {
            match rebuild_request(
                self.dirty,
                self.deferred_rebuild,
                self.full_pending,
                continuous_interaction,
                self.last_change.elapsed(),
                live_viewer_edit,
            ) {
                RebuildRequest::Deferred => {
                    if self.dirty {
                        self.last_change = Instant::now();
                        self.full_pending = self.proxy < 1.0;
                    }
                    self.deferred_rebuild = true;
                    self.dirty = false;
                }
                RebuildRequest::Preview => {
                    self.deferred_rebuild = false;
                    self.last_change = Instant::now();
                    self.full_pending = self.proxy < 1.0;
                    self.rebuild(ctx, self.proxy);
                    self.dirty = false;
                    rebuilt = true;
                }
                RebuildRequest::Full => {
                    self.full_pending = false;
                    self.rebuild(ctx, 1.0);
                    rebuilt = true;
                }
                RebuildRequest::None => {}
            }
        }

        // A pending full rebuild must not force a busy 60 fps repaint loop.
        // Ask egui for one wake-up when the idle delay has elapsed instead;
        // this is what used to keep the application hot while the user was
        // simply reading the proxy image.
        if self.full_pending && !self.dirty && !rebuilt && !continuous_interaction {
            ctx.request_repaint_after(
                FULL_REBUILD_DELAY.saturating_sub(self.last_change.elapsed()),
            );
        }
        if self.pane_layout_dirty && !pointer_down {
            if let Err(error) = self.preferences.save() {
                self.status = format!("cannot save pane layout: {error}");
            }
            self.pane_layout_dirty = false;
        }
        if self.dirty
            || rebuilt
            || self.deferred_rebuild
            || continuous_interaction
            || self.range.is_some()
            || self.tracking.is_some()
        {
            ctx.request_repaint();
        }
    }
}

/// Shared hit-testing for a draggable gutter. Returns the pointer delta while
/// the gutter is being dragged.
fn gutter_drag(
    ctx: &egui::Context,
    rect: Option<egui::Rect>,
    dragging: &mut bool,
    cursor: egui::CursorIcon,
) -> Option<egui::Vec2> {
    let rect = rect?;
    let (hovered, pressed, down, delta) = ctx.input(|i| {
        (
            i.pointer
                .hover_pos()
                .map_or(false, |p| rect.expand(2.0).contains(p)),
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.delta(),
        )
    });
    if hovered && pressed {
        *dragging = true;
    }
    if !down {
        *dragging = false;
    }
    if hovered || *dragging {
        ctx.set_cursor_icon(cursor);
    }
    if *dragging {
        Some(delta)
    } else {
        None
    }
}

/// Pure state transition for Ctrl/Cmd+Space, kept separate so it can be tested.
fn toggle_fullscreen_state(
    fullscreen: &mut bool,
    workspace: &mut Workspace,
    saved_workspace: &mut Workspace,
) {
    if *fullscreen {
        *fullscreen = false;
        *workspace = *saved_workspace;
    } else {
        *saved_workspace = *workspace;
        *fullscreen = true;
    }
}

/// Panel frame without the 1 px border: in the alternative workspaces that
/// border drew a second, immovable line next to every draggable divider.
fn flat_panel_frame() -> egui::Frame {
    theme::panel_frame().stroke(egui::Stroke::new(0.0_f32, Color32::TRANSPARENT))
}

/// Small uppercase caption that names a panel area.
fn panel_label(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(theme::scaled(9.0))
            .strong()
            .color(theme::TEXT_FAINT),
    );
}

/// Two overlapping frames plus an arrow: out of the grid when detaching,
/// back into it when docking.
fn pane_detach_button(ui: &mut egui::Ui, detached: bool) -> egui::Response {
    let size = egui::vec2(16.0, 16.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let color = if response.hovered() {
        theme::ACCENT
    } else {
        theme::TEXT_DIM
    };
    let stroke = Stroke::new(1.0_f32, color);
    let p = ui.painter();
    let outer = rect.shrink(1.0);
    p.rect_stroke(outer, egui::Rounding::same(2.0), stroke);
    let inner = Rect::from_min_max(
        egui::pos2(outer.min.x + 2.0, outer.min.y + 4.0),
        egui::pos2(outer.min.x + 8.0, outer.max.y - 2.0),
    );
    p.rect_filled(inner, egui::Rounding::same(1.0), color.gamma_multiply(0.65));
    let from = if detached {
        egui::pos2(outer.max.x - 1.0, outer.min.y + 1.0)
    } else {
        egui::pos2(outer.min.x + 9.0, outer.min.y + 6.0)
    };
    let to = if detached {
        egui::pos2(outer.min.x + 9.0, outer.min.y + 6.0)
    } else {
        egui::pos2(outer.max.x - 1.0, outer.min.y + 1.0)
    };
    p.line_segment([from, to], stroke);
    p.line_segment([egui::pos2(to.x - 4.0, to.y), to], stroke);
    p.line_segment([egui::pos2(to.x, to.y + 4.0), to], stroke);
    response
}

/// A small frame with an inner frame: maximize / restore.
fn pane_maximize_button(ui: &mut egui::Ui, maximized: bool) -> egui::Response {
    let size = egui::vec2(16.0, 16.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let color = if response.hovered() {
        theme::ACCENT
    } else {
        theme::TEXT_DIM
    };
    let stroke = Stroke::new(1.0_f32, color);
    let p = ui.painter();
    let outer = rect.shrink(1.0);
    p.rect_stroke(outer, egui::Rounding::same(1.0), stroke);
    let inset = if maximized { 4.0 } else { 3.0 };
    p.rect_stroke(outer.shrink(inset), egui::Rounding::same(1.0), stroke);
    response
}

fn timeline_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(Color32::from_rgb(52, 52, 52))
        .inner_margin(egui::Margin::symmetric(4.0, 3.0))
}

fn split_size(total: f32, ratio: f32, min: f32, other_min: f32) -> f32 {
    let max = (total - other_min).max(min);
    (total * ratio).clamp(min, max)
}

/// Workspace 1 opens with the viewer taking two thirds of the available width.
fn default_viewer_width(screen_w: f32) -> f32 {
    split_size(screen_w - SPLITTER_W, 2.0 / 3.0, RIGHT_MIN_W, LEFT_MIN_W)
}

/// Thin, draggable vertical divider for the alternative workspaces.
fn alt_vertical_gutter(ui: &mut egui::Ui, splitter: &mut Splitter, denom: f32, id: &'static str) {
    egui::SidePanel::left(id)
        .exact_width(ALT_GUTTER_W)
        .frame(egui::Frame::none().fill(theme::BG_DARK))
        .show_inside(ui, |ui| {
            let rect = ui.max_rect();
            splitter.rect = Some(rect);
            splitter.denom = denom;
            let x = rect.center().x;
            // Idle dividers blend into the background; only the grab area
            // that can actually be dragged becomes visible.
            let color = if ui.rect_contains_pointer(rect.expand(2.0)) {
                theme::ACCENT
            } else {
                theme::BG_DARK
            };
            ui.painter().line_segment(
                [
                    egui::pos2(x, rect.top() + 3.0),
                    egui::pos2(x, rect.bottom() - 3.0),
                ],
                egui::Stroke::new(1.0_f32, color),
            );
        });
}

/// Thin, draggable horizontal divider for the alternative workspaces.
fn alt_horizontal_gutter(ui: &mut egui::Ui, splitter: &mut Splitter, denom: f32, id: &'static str) {
    egui::TopBottomPanel::top(id)
        .exact_height(ALT_GUTTER_W)
        .frame(egui::Frame::none().fill(theme::BG_DARK))
        .show_inside(ui, |ui| {
            let rect = ui.max_rect();
            splitter.rect = Some(rect);
            splitter.denom = denom;
            let y = rect.center().y;
            let color = if ui.rect_contains_pointer(rect.expand(2.0)) {
                theme::ACCENT
            } else {
                theme::BG_DARK
            };
            ui.painter().line_segment(
                [
                    egui::pos2(rect.left() + 3.0, y),
                    egui::pos2(rect.right() - 3.0, y),
                ],
                egui::Stroke::new(1.0_f32, color),
            );
        });
}

/// Top-left corner that puts a node of `size` centred on `centre`. Used when a
/// tool is added without an upstream selection.
fn centred_pos(size: [f32; 2], centre: [f32; 2]) -> [f32; 2] {
    [centre[0] - size[0] * 0.5, centre[1] - size[1] * 0.5]
}

/// Geometry for the AOV inspection sheet: three 640 px columns, with as many
/// rows as the linked sources need. The width is therefore always 1920 px and
/// every thumbnail is at least 630 px wide, whatever the EXR's channel count.
fn aov_contact_sheet_geometry(tile_count: usize) -> ([f32; 2], [f32; 2]) {
    let tiles = tile_count.max(1);
    let rows = (tiles + AOV_CONTACT_COLUMNS - 1) / AOV_CONTACT_COLUMNS;
    (
        [
            AOV_CONTACT_COLUMNS as f32 * AOV_CONTACT_TILE_PX,
            rows as f32 * AOV_CONTACT_TILE_PX,
        ],
        [AOV_CONTACT_COLUMNS as f32, rows as f32],
    )
}

/// Turn a new ContactSheet into the AOV review sheet created by File In's
/// AOV button: fixed three-column grid, no gaps, thumbnails centred in cells.
fn configure_aov_contact_sheet(node: &mut Node, tile_count: usize) {
    let (resolution, grid) = aov_contact_sheet_geometry(tile_count);
    node.set_vec2("resolution", resolution);
    node.set_vec2("rows_columns", grid);
    for (key, value) in [("gap", Value::Int(0)), ("center", Value::Bool(true))] {
        if let Some(param) = node.param_mut(key) {
            param.value = value;
        }
    }
}

/// Stack generated Channels Managers in a column to the right of their source.
/// `occupied` entries are `[x, y, width, height]` rectangles in world space;
/// an occupied slot is skipped so repeated extraction never piles nodes on
/// top of existing work.
fn channel_manager_positions(
    source_pos: [f32; 2],
    source_size: [f32; 2],
    count: usize,
    occupied: &[[f32; 4]],
) -> Vec<[f32; 2]> {
    let x = source_pos[0] + source_size[0] + CHANNEL_MANAGER_GAP;
    let mut y = source_pos[1];
    let mut positions = Vec::with_capacity(count);
    for _ in 0..count {
        loop {
            let overlaps = occupied.iter().any(|[ox, oy, w, h]| {
                x < ox + w
                    && x + CHANNEL_MANAGER_WIDTH > *ox
                    && y < oy + h
                    && y + CHANNEL_MANAGER_HEIGHT > *oy
            });
            if !overlaps {
                break;
            }
            y += CHANNEL_MANAGER_STEP;
        }
        positions.push([x, y]);
        y += CHANNEL_MANAGER_STEP;
    }
    positions
}

/// Top-left corner for a newly created node. Automatic insertion stacks the
/// node under the selection, aligned to its left edge with a fixed gap. With
/// no selection, the graph cursor wins.
fn created_node_position(
    graph: &Graph,
    upstream: Option<NodeId>,
    new_id: NodeId,
    cursor: [f32; 2],
) -> [f32; 2] {
    let Some(new_node) = graph.node(new_id) else {
        return cursor;
    };
    if new_node.kind.default_input_slot().is_some() {
        if let Some(id) = upstream {
            if let Some(node) = graph.node(id) {
                let size = node.size();
                return [node.pos[0], node.pos[1] + size[1] + INSERTED_NODE_GAP];
            }
        }
    }
    centred_pos(new_node.size(), cursor)
}

/// Pixel-affecting state of one node, used to invalidate only the renders that
/// can actually have changed.
///
/// `pos`, `collapsed`, `preview_collapsed` and `members` are intentionally
/// absent: they change the canvas or the thumbnail cache, not the composited
/// image. The node name is absent too because renaming rewrites every
/// expression that referenced it, so the affected expressions change their
/// own signature instead.
#[derive(serde::Serialize)]
struct NodeRenderSig<'a> {
    kind: crate::model::NodeKind,
    params: &'a [crate::model::Param],
    inputs: &'a [Option<NodeId>],
    bypass: bool,
}

fn node_render_sig(n: &Node) -> String {
    serde_json::to_string(&NodeRenderSig {
        kind: n.kind,
        params: &n.params,
        inputs: &n.inputs,
        bypass: n.bypass,
    })
    .unwrap_or_default()
}

/// Nodes whose pixels can reach the active Viewer.
///
/// A 3D branch that is not wired into the Viewer must not force a 2D cache
/// invalidation, and its Roto `shapes` JSON must not be serialised on every
/// gizmo frame. With no Viewer on the graph, every node is kept so the first
/// Viewer creation still sees a complete set of signatures.
fn viewer_branch_ids(graph: &Graph, viewer: Option<NodeId>) -> HashSet<NodeId> {
    let Some(viewer) = viewer.filter(|id| graph.node(*id).is_some()) else {
        return graph.nodes.iter().map(|n| n.id).collect();
    };
    graph
        .nodes
        .iter()
        .filter(|n| graph.reaches(viewer, n.id))
        .map(|n| n.id)
        .collect()
}

/// Global render inputs plus one signature per Viewer-reachable node. `None`
/// for the global signature means "nothing has been rendered yet", which
/// forces one full clear on the first frame. The reachable id list is part of
/// the global signature: rewiring the Viewer changes what the cache may
/// contain, so that case gets one deliberate full clear.
fn render_signatures(
    project: &Project,
    viewer: Option<NodeId>,
    extra_sources: &[NodeId],
) -> (String, HashMap<NodeId, String>) {
    #[derive(serde::Serialize)]
    struct GlobalSig<'a> {
        format: &'a Format,
        colour: &'a engine::ocio::ColourSettings,
        viewer_branch: Vec<NodeId>,
    }
    let mut branch = viewer_branch_ids(&project.graph, viewer);
    // Extra Viewer panes watch their own node. Their upstream chains must be
    // signed too, or an edit outside the main Viewer branch would leave a
    // cached pane picture stale until an unrelated change cleared the cache.
    for source in extra_sources {
        branch.extend(viewer_branch_ids(&project.graph, Some(*source)));
    }
    let mut viewer_branch: Vec<NodeId> = branch.iter().copied().collect();
    viewer_branch.sort_unstable();
    viewer_branch.dedup();
    let global = serde_json::to_string(&GlobalSig {
        format: &project.format,
        colour: &project.colour,
        viewer_branch,
    })
    .unwrap_or_default();
    let nodes = project
        .graph
        .nodes
        .iter()
        .filter(|n| branch.contains(&n.id))
        .map(|n| (n.id, node_render_sig(n)))
        .collect();
    (global, nodes)
}

/// Signature of everything that can change a source thumbnail's pixels.
///
/// Positions, Backdrop membership, collapsed frames and preview folding are
/// deliberately absent: they change how the canvas is drawn, not the image.
/// Keeping them out means a node drag or a group toggle never invalidates a
/// thumbnail cache that cost seconds to build.
fn thumbnail_signature(
    graph: &crate::model::Graph,
    frame: i32,
    fmt: &Format,
    colour: &engine::ocio::ColourSettings,
) -> String {
    #[derive(serde::Serialize)]
    struct ThumbNode<'a> {
        id: u64,
        kind: crate::model::NodeKind,
        params: &'a [crate::model::Param],
        inputs: &'a [Option<u64>],
        bypass: bool,
    }
    #[derive(serde::Serialize)]
    struct ThumbSignature<'a> {
        frame: i32,
        fmt: &'a Format,
        colour: &'a engine::ocio::ColourSettings,
        nodes: Vec<ThumbNode<'a>>,
    }
    let nodes = graph
        .nodes
        .iter()
        .filter(|n| n.kind.shows_source_thumbnail() && !n.preview_collapsed)
        .map(|n| ThumbNode {
            id: n.id,
            kind: n.kind,
            params: &n.params,
            inputs: &n.inputs,
            bypass: n.bypass,
        })
        .collect();
    serde_json::to_string(&ThumbSignature {
        frame,
        fmt,
        colour,
        nodes,
    })
    .unwrap_or_default()
}

fn scaled_format(fmt: &Format, scale: f32) -> Format {
    let mut out = fmt.clone();
    let s = scale.clamp(0.05, 1.0);
    if s < 1.0 {
        out.width = ((out.width as f32 * s).round() as u32).max(1);
        out.height = ((out.height as f32 * s).round() as u32).max(1);
    }
    out
}

/// Render one node, turning a panic inside the engine into an error.
///
/// A single malformed node — a channel layer extracted from a smaller B clip,
/// a truncated plate — used to unwind out of the event loop and take the whole
/// session with it, with no visible message in a windowed build. Catching the
/// panic keeps the project open and saves the report, so the bad node can be
/// found and fixed instead of guessed at.
fn render_guarded(
    renderer: &mut Renderer,
    graph: &Graph,
    id: NodeId,
    frame: i32,
    fmt: &Format,
) -> Result<Option<Arc<Image>>, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        renderer.render(graph, id, frame, fmt)
    })) {
        Ok(image) => Ok(image),
        Err(payload) => {
            // The unwind skipped the bookkeeping that normally closes the
            // recursion guard, so a half-evaluated graph would make later
            // renders skip nodes. Drop the transient state and start clean.
            renderer.clear();
            Err(crash::payload_text(payload.as_ref()))
        }
    }
}

/// The ContactSheet whose tiles are what the active viewer shows, if any.
/// Only the direct viewer input counts: a sheet further downstream is still
/// rendered by the normal path, which keeps the incremental build simple and
/// never shows a partial image under another operator.
fn contact_sheet_view_node(g: &Graph, view: Option<NodeId>) -> Option<(NodeId, String)> {
    view.and_then(|v| g.node(v))
        .and_then(|n| n.inputs.first().copied().flatten())
        .and_then(|id| g.node(id))
        .filter(|n| n.kind == NodeKind::ContactSheet)
        .map(|n| (n.id, n.name.clone()))
}

/// The first node of `kind` found walking upstream from `from`, breadth first so
/// the nearest one wins. Cycles are cut with a visited set.
fn upstream_of_kind(g: &Graph, from: NodeId, kind: NodeKind) -> Option<NodeId> {
    let mut seen = std::collections::HashSet::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(from);
    while let Some(id) = queue.pop_front() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = g.node(id) else { continue };
        if n.kind == kind {
            return Some(id);
        }
        for slot in &n.inputs {
            if let Some(child) = *slot {
                queue.push_back(child);
            }
        }
    }
    None
}

/// Nodes whose own parameters define the size of the raster they output.
///
/// A FileIn found beyond one of these describes the input pixels, not the
/// frame the viewer is showing. ContactSheet is the important case: three
/// 640 px columns and one row per three tiles can be far taller than the
/// source plate, so inheriting the plate size squashes every tile. Reformat
/// declares Width/Height for the same reason.
fn owns_output_size(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::ContactSheet | NodeKind::Reformat)
}

/// The FileIn that actually supplies the raster the viewer is showing, found
/// walking upstream from `from`.
///
/// This is deliberately not `upstream_of_kind(.., FileIn)`: a 3D Camera and a
/// 3D Projector carry an IMG socket that is a viewing plate, not the image
/// being composited. Walking through them made a 1920x1080 3D Scene report the
/// 864x648 still wired into its camera, in the viewer header and in the mask
/// edit space. Nodes that author their own output size are boundaries too, so
/// the answer is only the plate whose geometry the rendered frame inherits —
/// or nothing, which leaves the caller with the rendered size.
fn upstream_file_in(g: &Graph, from: NodeId) -> Option<NodeId> {
    let mut seen = std::collections::HashSet::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(from);
    while let Some(id) = queue.pop_front() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = g.node(id) else { continue };
        if n.kind == NodeKind::FileIn {
            return Some(id);
        }
        if owns_output_size(n.kind)
            || matches!(n.kind, NodeKind::Camera3D | NodeKind::Projector3D)
        {
            continue;
        }
        for slot in &n.inputs {
            if let Some(child) = *slot {
                queue.push_back(child);
            }
        }
    }
    None
}

/// Resolve whether the Curve Editor is the panel under the editor tabs.
/// Classic keeps it in the left node panel; the other workspaces keep it in
/// the shared bottom tab strip. Fullscreen viewer has neither.
fn curve_editor_is_visible(
    fullscreen: bool,
    workspace: Workspace,
    tab: anim::AnimTab,
    node_tab: NodeTab,
    bottom_tab: BottomTab,
) -> bool {
    if fullscreen || tab != anim::AnimTab::Curve {
        return false;
    }
    if workspace == Workspace::Classic {
        node_tab == NodeTab::Curve
    } else {
        bottom_tab == BottomTab::Graph
    }
}

fn dope_sheet_is_visible(
    fullscreen: bool,
    workspace: Workspace,
    tab: anim::AnimTab,
    node_tab: NodeTab,
    bottom_tab: BottomTab,
) -> bool {
    if fullscreen || tab != anim::AnimTab::Dope {
        return false;
    }
    if workspace == Workspace::Classic {
        node_tab == NodeTab::Dope
    } else {
        bottom_tab == BottomTab::Graph
    }
}

/// A playhead move always invalidates the viewer. Movie clips, image
/// sequences, animated parameters and tracker keys all evaluate at the current
/// frame, so detecting only `#`/`%` sequence paths left movie scrubbing stale.
fn frame_change_needs_rebuild(before: i32, after: i32) -> bool {
    before != after
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_window_ignores_clicks_inside_itself() {
        let rect = Rect::from_min_size(Pos2::new(120.0, 80.0), egui::vec2(400.0, 220.0));
        let inside = Pos2::new(200.0, 140.0);
        let outside = Pos2::new(20.0, 20.0);

        assert!(!SlateApp::welcome_dismissed(
            true,
            Some(inside),
            Some(rect),
            false
        ));
        assert!(SlateApp::welcome_dismissed(
            true,
            Some(outside),
            Some(rect),
            false
        ));
        assert!(SlateApp::welcome_dismissed(
            false,
            None,
            Some(rect),
            true
        ));
        assert!(!SlateApp::welcome_dismissed(
            false,
            None,
            Some(rect),
            false
        ));
        assert!(SlateApp::welcome_dismissed(true, None, None, false));
    }

    #[test]
    fn graph_tab_tool_menu_follows_the_pointer_over_the_canvas() {
        let mut graph = graphview::GraphViewState::default();
        graph.canvas = Rect::from_min_size(Pos2::new(100.0, 80.0), egui::vec2(600.0, 400.0));
        let inside = Pos2::new(240.0, 180.0);
        let outside = Pos2::new(40.0, 20.0);

        assert_eq!(
            SlateApp::graph_tab_menu_point(Some(inside), &graph),
            Some(inside)
        );
        assert_eq!(SlateApp::graph_tab_menu_point(Some(outside), &graph), None);

        // An open tool menu (or an in-place rename) owns Tab for its text
        // field; the shortcut must not recursively reopen the menu.
        graph.add_menu = Some(inside);
        assert_eq!(
            SlateApp::graph_tab_menu_point(Some(inside), &graph),
            None
        );
    }

    #[test]
    fn recent_menu_renders_every_branch_without_a_click() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 240.0));
        let run = |recents: &[PathBuf]| -> bool {
            let mut cleared = false;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        cleared = matches!(
                            recent_menu_items(ui, recents),
                            RecentChoice::Clear
                        );
                    });
                },
            );
            cleared
        };
        // Empty list, a live file and a missing one all lay out cleanly.
        assert!(!run(&[]));
        assert!(!run(&[PathBuf::from("C:/definitely/not/here.noda")]));
        let dir = std::env::temp_dir().join(format!("noda-recent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let live = dir.join("Live.noda");
        std::fs::write(&live, b"{}").unwrap();
        assert!(!run(&[live.clone(), PathBuf::from("C:/gone.noda")]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_menu_labels_name_the_file_and_its_folder() {
        assert_eq!(
            recent_label(Path::new("C:/work/Comps/VDB_Test2.noda")),
            "VDB_Test2.noda  —  Comps"
        );
        // A bare file name has no folder to qualify it with.
        assert_eq!(recent_label(Path::new("project.noda")), "project.noda");
        // A path with no file name (a filesystem root) falls back to its
        // display form rather than producing an empty menu row.
        #[cfg(windows)]
        assert_eq!(recent_label(Path::new("C:/")), "C:/");
        #[cfg(not(windows))]
        assert_eq!(recent_label(Path::new("/")), "/");
    }

    #[test]
    fn file_out_range_frames_come_from_the_timeline_selection() {
        let fmt = Format {
            width: 1920,
            height: 1080,
            fps: 24.0,
            start: 0,
            end: 100,
        };
        // This is the separate project render range (B), which must not drive
        // the File Out inspector's Range button.
        let project_render_range = (90, 95);
        let timeline_in_out = (12, 18);

        let frames = render_frames_for_selection(&fmt, timeline_in_out);
        assert_eq!(frames, (12..=18).collect::<Vec<_>>());
        assert_ne!(frames, (90..=95).collect::<Vec<_>>());

        // Marker positions outside the composition are clamped, and an
        // inverted pair produces no frames rather than a reversed movie.
        assert_eq!(
            render_frames_for_selection(&fmt, (-5, 250)),
            (0..=100).collect::<Vec<_>>()
        );
        assert!(render_frames_for_selection(&fmt, (200, -10)).is_empty());
        assert_eq!(project_render_range, (90, 95));
    }

    #[test]
    fn only_a_direct_contact_sheet_gets_an_incremental_build() {
        let mut g = Graph::new();
        let clip = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let sheet = g.add_node(NodeKind::ContactSheet, [100.0, 0.0]);
        g.connect(clip, sheet, 0).unwrap();
        let viewer = g.add_node(NodeKind::Viewer, [200.0, 0.0]);
        g.connect(sheet, viewer, 0).unwrap();
        assert_eq!(
            contact_sheet_view_node(&g, Some(viewer)),
            Some((sheet, "ContactSheet1".to_string()))
        );
        assert_eq!(contact_sheet_view_node(&g, Some(sheet)), None);
        assert_eq!(contact_sheet_view_node(&g, None), None);

        // One filter downstream: the normal render path owns it, so no
        // half-built sheet can appear under the filter.
        let grade = g.add_node(NodeKind::Grade, [300.0, 0.0]);
        g.connect(sheet, grade, 0).unwrap();
        g.connect(grade, viewer, 0).unwrap();
        assert_eq!(contact_sheet_view_node(&g, Some(viewer)), None);
    }

    #[test]
    fn a_camera_plate_is_not_the_viewer_size_source() {
        // Viewer <- Scanline Render <- 3D Scene <- 3D Camera <- FileIn.
        // The FileIn is the camera's background plate, so its 864x648 header
        // says nothing about the 1920x1080 frame the viewer is showing.
        let mut g = Graph::new();
        let plate = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let cam = g.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        let scene = g.add_node(NodeKind::Scene3D, [0.0, 0.0]);
        let render = g.add_node(NodeKind::ScanlineRender, [0.0, 0.0]);
        let viewer = g.add_node(NodeKind::Viewer, [0.0, 0.0]);
        g.connect(plate, cam, 0).unwrap();
        g.connect(cam, scene, 0).unwrap();
        g.connect(scene, render, 0).unwrap();
        g.connect(render, viewer, 0).unwrap();
        assert_eq!(upstream_file_in(&g, viewer), None);
        // The old, greedy search still finds it: that is the bug this guards.
        assert_eq!(
            upstream_of_kind(&g, viewer, NodeKind::FileIn),
            Some(plate)
        );
    }

    #[test]
    fn a_composited_plate_still_reports_its_intrinsic_size() {
        // Viewer <- Grade <- FileIn keeps the footage size, and so does a
        // FileIn wired straight into the viewer.
        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let grade = g.add_node(NodeKind::Grade, [0.0, 0.0]);
        let viewer = g.add_node(NodeKind::Viewer, [0.0, 0.0]);
        g.connect(file, grade, 0).unwrap();
        g.connect(grade, viewer, 0).unwrap();
        assert_eq!(upstream_file_in(&g, viewer), Some(file));

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let viewer = g.add_node(NodeKind::Viewer, [0.0, 0.0]);
        g.connect(file, viewer, 0).unwrap();
        assert_eq!(upstream_file_in(&g, viewer), Some(file));
    }

    #[test]
    fn authored_output_sizes_are_not_inherited_from_an_upstream_plate() {
        // Viewer <- Grade <- ContactSheet <- FileIn. The contact sheet's
        // resolution is its own grid, not the 1920x1080 plate geometry. The
        // viewer must therefore fall back to the rendered image dimensions.
        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let sheet = g.add_node(NodeKind::ContactSheet, [0.0, 0.0]);
        let grade = g.add_node(NodeKind::Grade, [0.0, 0.0]);
        let viewer = g.add_node(NodeKind::Viewer, [0.0, 0.0]);
        g.connect(file, sheet, 0).unwrap();
        g.connect(sheet, grade, 0).unwrap();
        g.connect(grade, viewer, 0).unwrap();
        assert_eq!(upstream_file_in(&g, viewer), None);

        // Reformat declares Width/Height in the same way.
        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let reformat = g.add_node(NodeKind::Reformat, [0.0, 0.0]);
        let viewer = g.add_node(NodeKind::Viewer, [0.0, 0.0]);
        g.connect(file, reformat, 0).unwrap();
        g.connect(reformat, viewer, 0).unwrap();
        assert_eq!(upstream_file_in(&g, viewer), None);
    }

    #[test]
    fn f_frames_keys_in_the_hovered_animation_editor() {
        let panel = Rect::from_min_size(Pos2::new(100.0, 100.0), egui::Vec2::new(700.0, 400.0));
        let timeline = Rect::from_min_size(Pos2::new(0.0, 900.0), egui::Vec2::new(1000.0, 64.0));
        let inside = Pos2::new(400.0, 250.0);
        let outside = Pos2::new(40.0, 40.0);

        // Curve tab: the dope-sheet rect is cleared, so only the curve panel
        // can own the shortcut. This is the case that used to frame against
        // Rect::NOTHING and leave the keys cramped at the left edge.
        assert_eq!(
            SlateApp::frame_key_target(true, Some(inside), timeline, Rect::NOTHING, panel),
            FrameKeyTarget::CurveEditor
        );
        // Dope Sheet tab: the mirror case.
        assert_eq!(
            SlateApp::frame_key_target(true, Some(inside), timeline, panel, Rect::NOTHING),
            FrameKeyTarget::DopeSheet
        );
        // Timeline keeps priority over both editors.
        assert_eq!(
            SlateApp::frame_key_target(true, Some(Pos2::new(400.0, 930.0)), timeline, panel, panel),
            FrameKeyTarget::Timeline
        );
        assert_eq!(
            SlateApp::frame_key_target(true, Some(outside), timeline, panel, panel),
            FrameKeyTarget::None
        );
        assert_eq!(
            SlateApp::frame_key_target(false, Some(inside), timeline, Rect::NOTHING, panel),
            FrameKeyTarget::None
        );
    }

    #[test]
    fn curve_tab_f_uses_the_curve_plot_width_not_the_cleared_dope_rect() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::Blur, [0.0, 0.0]);
        let param = project.graph.node_mut(id).unwrap().param_mut("radius").unwrap();
        param.set_key(0.0, Value::Float(0.0), crate::model::Interp::Linear);
        param.set_key(34.0, Value::Float(1.0), crate::model::Interp::Linear);

        let keys = vec![
            anim::AnimKeyRef { node: id, key: "radius".into(), index: 0, component: 0 },
            anim::AnimKeyRef { node: id, key: "radius".into(), index: 1, component: 0 },
        ];
        // The real curve plot measured from the user's screenshot is ~490 px.
        let mut curve = anim::AnimState::default();
        curve.set_selected_keys(keys.clone());
        assert_eq!(
            curve.frame_selected_keys(&project, Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(490.0, 200.0))),
            2
        );
        let framed_px = 34.0 * curve.zoom;
        assert!(framed_px > 450.0, "selected span should fill the plot: {framed_px}px");

        // The old routing passed the dope-sheet rect, which is NOTHING on the
        // curve tab; its 80 px fallback produced the cramped ~2.3 px/frame.
        let mut dope = anim::AnimState::default();
        dope.set_selected_keys(keys);
        assert_eq!(dope.frame_selected_keys(&project, Rect::NOTHING), 2);
        assert!(
            34.0 * dope.zoom < 100.0,
            "the old routing kept the 34-frame span under 100 px; reproduced zoom = {} px/frame",
            dope.zoom
        );
    }

    #[test]
    fn autosave_runs_during_continuous_editing() {
        let interval = Duration::from_secs(120);
        assert!(autosave_busy(true, Duration::from_secs(30), interval));
        assert!(!autosave_busy(true, Duration::from_secs(240), interval));
        assert!(!autosave_busy(false, Duration::from_secs(30), interval));
    }

    #[test]
    fn render_signatures_ignore_layout_but_track_pixels() {
        let mut project = Project::default();
        let a = project.graph.add_node(NodeKind::Background, [10.0, 20.0]);
        let b = project.graph.add_node(NodeKind::Blur, [30.0, 40.0]);
        project.graph.node_mut(b).unwrap().inputs[0] = Some(a);
        let (global, nodes) = render_signatures(&project, None, &[]);

        project.graph.node_mut(a).unwrap().pos = [900.0, 700.0];
        project.graph.node_mut(a).unwrap().collapsed = true;
        project.graph.node_mut(a).unwrap().preview_collapsed = true;
        project.graph.node_mut(a).unwrap().members = vec![b];
        let (global_after_layout, nodes_after_layout) = render_signatures(&project, None, &[]);
        assert_eq!(global, global_after_layout);
        assert_eq!(nodes, nodes_after_layout);

        project.graph.node_mut(b).unwrap().set_f("radius", 12.0);
        let (_, nodes_after_param) = render_signatures(&project, None, &[]);
        assert_ne!(nodes, nodes_after_param);

        project.graph.node_mut(b).unwrap().inputs[0] = None;
        let (_, nodes_after_unlink) = render_signatures(&project, None, &[]);
        assert_ne!(nodes_after_param, nodes_after_unlink);

        project.graph.node_mut(b).unwrap().bypass = true;
        let (_, nodes_after_bypass) = render_signatures(&project, None, &[]);
        assert_ne!(nodes_after_unlink, nodes_after_bypass);

        project.colour.view = "Other view".into();
        let (global_after_colour, _) = render_signatures(&project, None, &[]);
        assert_ne!(global, global_after_colour);
    }

    #[test]
    fn render_signatures_skip_nodes_outside_the_viewer_branch() {
        let mut project = Project::default();
        let source = project.graph.add_node(NodeKind::Background, [10.0, 20.0]);
        let offline = project.graph.add_node(NodeKind::Blur, [30.0, 40.0]);
        let viewer = project.graph.add_node(NodeKind::Viewer, [50.0, 60.0]);
        project.graph.node_mut(viewer).unwrap().inputs[0] = Some(source);

        let (global, nodes) = render_signatures(&project, Some(viewer), &[]);
        assert!(nodes.contains_key(&viewer));
        assert!(nodes.contains_key(&source));
        assert!(!nodes.contains_key(&offline));

        // A Roto/3D branch edit cannot affect the 2D Viewer image.
        project.graph.node_mut(offline).unwrap().set_f("radius", 44.0);
        let (global_after_offline, nodes_after_offline) =
            render_signatures(&project, Some(viewer), &[]);
        assert_eq!(global, global_after_offline);
        assert_eq!(nodes, nodes_after_offline);

        // Rewiring changes what the cache may hold, so the global signature
        // must force one deliberate clear.
        project.graph.node_mut(viewer).unwrap().inputs[0] = Some(offline);
        let (global_after_rewire, nodes_after_rewire) = render_signatures(&project, Some(viewer), &[]);
        assert_ne!(global, global_after_rewire);
        assert!(nodes_after_rewire.contains_key(&offline));
        assert!(!nodes_after_rewire.contains_key(&source));
    }

    #[test]
    fn extra_pane_sources_keep_their_upstream_cache_valid() {
        let mut project = Project::default();
        let main_source = project.graph.add_node(NodeKind::Background, [10.0, 20.0]);
        let viewer = project.graph.add_node(NodeKind::Viewer, [50.0, 60.0]);
        project.graph.node_mut(viewer).unwrap().inputs[0] = Some(main_source);
        let pane_upstream = project.graph.add_node(NodeKind::Blur, [30.0, 40.0]);
        let pane_source = project.graph.add_node(NodeKind::Blur, [70.0, 80.0]);
        project.graph.node_mut(pane_source).unwrap().inputs[0] = Some(pane_upstream);

        let (global, nodes) = render_signatures(&project, Some(viewer), &[]);
        assert!(!nodes.contains_key(&pane_source));
        let (global_pane, nodes_pane) = render_signatures(&project, Some(viewer), &[pane_source]);
        assert_ne!(global, global_pane);
        assert!(nodes_pane.contains_key(&pane_source));
        assert!(nodes_pane.contains_key(&pane_upstream));

        project.graph.node_mut(pane_upstream).unwrap().set_f("radius", 21.0);
        let (global_after, nodes_after) = render_signatures(&project, Some(viewer), &[]);
        assert_eq!(global, global_after, "main viewer must not care about a pane upstream");
        assert_eq!(nodes, nodes_after);

        let (global_pane_after, nodes_pane_after) =
            render_signatures(&project, Some(viewer), &[pane_source]);
        assert_eq!(global_pane, global_pane_after, "rewiring did not change the branch set");
        assert_ne!(nodes_pane, nodes_pane_after);
    }

    /// Render a real composition exactly the way the viewer does.
    ///
    /// `--project-render` leaves the interaction decode cap and the proxy scale
    /// at their defaults, so it can pass while the GUI crashes: the app decodes
    /// oversized stills to viewport size and rebuilds every thumbnail through
    /// the same renderer. Point `NODA_CRASH_PROJECT` at a `.noda` file to run
    /// every node through those settings at each proxy scale.
    #[test]
    fn supplied_project_renders_like_the_viewer_at_every_proxy_scale() {
        let Ok(path) = std::env::var("NODA_CRASH_PROJECT") else {
            return;
        };
        let project = Project::load(Path::new(&path)).expect("project loads");
        let mut renderer = Renderer::new();
        renderer.set_file_decode_limit(Some(2048));
        let frames = [project.format.start, project.current_frame, project.format.end];
        for scale in [0.25f32, 0.5, 1.0] {
            renderer.set_preview_scale(scale);
            let fmt = scaled_format(&project.format, scale);
            for frame in frames {
                for n in &project.graph.nodes {
                    let Some(img) = renderer.render(&project.graph, n.id, frame, &fmt) else {
                        continue;
                    };
                    assert_eq!(img.px.len(), img.w * img.h, "{} px size", n.name);
                    // The node graph thumbnail path.
                    let small = img.resized(150, 92);
                    let data = small.to_rgba8(0.0, 1.0, 0);
                    assert_eq!(data.len(), small.w * small.h * 4, "{} thumbnail", n.name);
                    // The viewer display path.
                    let data = img.to_rgba8(0.0, 1.0, 0);
                    assert_eq!(data.len(), img.w * img.h * 4, "{} display", n.name);
                }
            }
            renderer.clear();
        }
    }

    #[test]
    fn viewer_panes_are_equal_and_stay_inside_the_area() {
        let area = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(800.0, 400.0));

        let one = SlateApp::viewer_pane_rects(area, 1);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0], area);

        let two = SlateApp::viewer_pane_rects(area, 2);
        assert_eq!(two.len(), 2);
        assert_eq!(two[0].min, area.min);
        assert_eq!(two[1].min.x, area.min.x + 400.0);
        assert_eq!(two[1].max.x, area.max.x);
        for r in &two {
            assert_eq!(r.width(), 400.0);
            assert_eq!(r.height(), 400.0);
            assert!(r.min.x >= area.min.x && r.max.x <= area.max.x);
            assert!(r.min.y >= area.min.y && r.max.y <= area.max.y);
        }

        let four = SlateApp::viewer_pane_rects(area, 4);
        assert_eq!(four.len(), 4);
        assert_eq!(four[0].min, area.min);
        assert_eq!(four[3].max, area.max);
        for r in &four {
            assert_eq!(r.width(), 400.0);
            assert_eq!(r.height(), 200.0);
            assert!(r.min.x >= area.min.x && r.max.x <= area.max.x);
            assert!(r.min.y >= area.min.y && r.max.y <= area.max.y);
        }
    }

    #[test]
    fn pane_detach_button_is_clickable() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 200.0));
        let mut rect = None;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    rect = Some(pane_detach_button(ui, false).rect);
                });
            },
        );
        let centre = rect.expect("detach button is laid out").center();
        let pointer = |pressed| egui::Event::PointerButton {
            pos: centre,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let draw = |events: Vec<egui::Event>| {
            let mut clicked = false;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        clicked = pane_detach_button(ui, false).clicked();
                    });
                },
            );
            clicked
        };
        draw(vec![egui::Event::PointerMoved(centre), pointer(true)]);
        assert!(draw(vec![pointer(false)]), "the vector icon must be clickable");
    }

    #[test]
    fn cryptomatte_pick_adds_each_object_once() {
        let mut objects = String::new();
        assert!(SlateApp::add_crypto_selection(&mut objects, "Body", "0x3f800000"));
        assert_eq!(objects, "Body");
        assert!(!SlateApp::add_crypto_selection(&mut objects, "Body", "0x3f800000"));
        assert!(SlateApp::add_crypto_selection(&mut objects, "Claws", "0x40000000"));
        assert_eq!(objects, "Body; Claws");

        let mut hex = String::from("0x3f800000");
        assert!(!SlateApp::add_crypto_selection(&mut hex, "0x3F800000", "0x3f800000"));
    }

    #[test]
    fn generated_uv_channel_manager_starts_in_uva_display() {
        let channels: Vec<String> = [
            "View Layer.Combined.R",
            "View Layer.Combined.G",
            "View Layer.Combined.B",
            "View Layer.Combined.A",
            "View Layer.UV.U",
            "View Layer.UV.V",
            "View Layer.UV.A",
        ]
        .iter()
        .map(|name| name.to_string())
        .collect();

        let mut uv = Node::new(1, NodeKind::ChannelsManager, "UV".into(), [0.0, 0.0]);
        SlateApp::configure_generated_channel_manager(&mut uv, "View Layer.UV", &channels);
        assert_eq!(uv.t("output_layer"), "View Layer.UV");
        assert_eq!(uv.e("uv_mapping"), 1);

        let mut beauty = Node::new(2, NodeKind::ChannelsManager, "Combined".into(), [0.0, 0.0]);
        SlateApp::configure_generated_channel_manager(&mut beauty, "View Layer.Combined", &channels);
        assert_eq!(beauty.e("uv_mapping"), 0);
    }

    #[test]
    fn imported_sequences_start_at_frame_zero() {
        let sequence = Sequence {
            first_path: PathBuf::new(),
            pattern: "shot.########.exr".into(),
            first: 108000,
            last: 108608,
            step: 1,
            count: 609,
        };
        assert_eq!(sequence_timeline_range(&sequence), (0, 608));
    }

    #[test]
    fn f_context_resolves_to_the_visible_curve_editor() {
        let curve = anim::AnimTab::Curve;
        assert!(curve_editor_is_visible(
            false,
            Workspace::Classic,
            curve,
            NodeTab::Curve,
            BottomTab::Tools,
        ));
        assert!(!curve_editor_is_visible(
            false,
            Workspace::Classic,
            curve,
            NodeTab::Graph,
            BottomTab::Graph,
        ));
        for workspace in [
            Workspace::WideGraph,
            Workspace::ViewerLeft,
            Workspace::GraphLeft,
        ] {
            assert!(curve_editor_is_visible(
                false,
                workspace,
                curve,
                NodeTab::Graph,
                BottomTab::Graph,
            ));
            assert!(!curve_editor_is_visible(
                false,
                workspace,
                curve,
                NodeTab::Curve,
                BottomTab::Tools,
            ));
        }
        assert!(!curve_editor_is_visible(
            true,
            Workspace::WideGraph,
            curve,
            NodeTab::Graph,
            BottomTab::Graph,
        ));
        assert!(!curve_editor_is_visible(
            false,
            Workspace::WideGraph,
            anim::AnimTab::Dope,
            NodeTab::Graph,
            BottomTab::Graph,
        ));
    }

    #[test]
    fn a_context_resolves_to_the_visible_dope_sheet() {
        let dope = anim::AnimTab::Dope;
        assert!(dope_sheet_is_visible(
            false,
            Workspace::Classic,
            dope,
            NodeTab::Dope,
            BottomTab::Tools,
        ));
        assert!(!dope_sheet_is_visible(
            false,
            Workspace::Classic,
            dope,
            NodeTab::Curve,
            BottomTab::Graph,
        ));
        for workspace in [
            Workspace::WideGraph,
            Workspace::ViewerLeft,
            Workspace::GraphLeft,
        ] {
            assert!(dope_sheet_is_visible(
                false,
                workspace,
                dope,
                NodeTab::Graph,
                BottomTab::Graph,
            ));
        }
        assert!(!dope_sheet_is_visible(
            true,
            Workspace::WideGraph,
            dope,
            NodeTab::Graph,
            BottomTab::Graph,
        ));
        assert!(!dope_sheet_is_visible(
            false,
            Workspace::WideGraph,
            anim::AnimTab::Curve,
            NodeTab::Graph,
            BottomTab::Graph,
        ));
    }

    #[test]
    fn workspace_menu_covers_four_layouts_in_the_new_order() {
        assert_eq!(WORKSPACES.len(), 4);
        assert_eq!(WORKSPACES[0].0, Workspace::WideGraph);
        assert_eq!(WORKSPACES[1].0, Workspace::Classic);
        assert_eq!(WORKSPACES[2].0, Workspace::ViewerLeft);
        assert_eq!(WORKSPACES[3].0, Workspace::GraphLeft);
        for (index, (_, label, hint)) in WORKSPACES.iter().enumerate() {
            assert_eq!(*label, format!("Workspace {}", index + 1));
            assert!(!hint.is_empty());
        }
    }

    #[test]
    fn alternative_workspaces_start_with_usable_draggable_ratios() {
        let wide = AltWorkspace::new(0.26, 0.62, 0.70);
        let viewer_left = AltWorkspace::new(0.58, 0.56, 0.5);
        let graph_left = AltWorkspace::new(0.40, 0.56, 0.5);
        for layout in [wide, viewer_left, graph_left] {
            assert!(layout.ratios.iter().all(|r| *r > 0.0 && *r < 1.0));
            assert!(layout.splitters.iter().all(|s| s.rect.is_none() && !s.dragging));
        }
    }

    #[test]
    fn channel_managers_stack_to_the_right_and_skip_occupied_slots() {
        let source = [100.0, 200.0];
        let source_size = [150.0, 96.0];
        let occupied = [[330.0, 200.0, 150.0, 34.0]];
        let positions = channel_manager_positions(source, source_size, 3, &occupied);
        assert_eq!(positions[0], [330.0, 244.0]);
        assert_eq!(positions[1], [330.0, 288.0]);
        assert_eq!(positions[2], [330.0, 332.0]);
        assert_eq!(CHANNEL_MANAGER_GAP, 80.0);
        assert_eq!(CHANNEL_MANAGER_STEP, 44.0);
    }

    #[test]
    fn aov_contact_sheet_uses_three_columns_of_at_least_630_px() {
        let (resolution, grid) = aov_contact_sheet_geometry(39);
        assert_eq!(resolution, [1920.0, 8320.0]);
        assert_eq!(grid, [3.0, 13.0]);
        assert!(resolution[0] / grid[0] >= 630.0);

        let (resolution, grid) = aov_contact_sheet_geometry(1);
        assert_eq!(resolution, [1920.0, 640.0]);
        assert_eq!(grid, [3.0, 1.0]);
    }

    #[test]
    fn aov_contact_sheet_configuration_sets_grid_and_centring() {
        let mut node = Node::new(
            9,
            NodeKind::ContactSheet,
            "EXR AOV Contact Sheet".into(),
            [0.0, 0.0],
        );
        configure_aov_contact_sheet(&mut node, 7);
        assert_eq!(node.v2("resolution"), [1920.0, 1920.0]);
        assert_eq!(node.v2("rows_columns"), [3.0, 3.0]);
        assert_eq!(node.i("gap"), 0);
        assert!(node.b("center"));
    }

    #[test]
    fn aov_contact_sheet_wiring_and_backdrop_keep_every_source() {
        let mut project = Project::default();
        let file = project.graph.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let a = project.graph.add_node(NodeKind::ChannelsManager, [300.0, 0.0]);
        let b = project.graph.add_node(NodeKind::ChannelsManager, [300.0, 60.0]);
        let sheet = project.graph.add_node_named(
            NodeKind::ContactSheet,
            "EXR AOV Contact Sheet".into(),
            [600.0, 0.0],
        );
        configure_aov_contact_sheet(project.graph.node_mut(sheet).unwrap(), 3);
        project.graph.connect(file, a, 0).unwrap();
        project.graph.connect(file, b, 0).unwrap();
        project.graph.connect(file, sheet, 0).unwrap();
        project.graph.connect(a, sheet, 1).unwrap();
        project.graph.connect(b, sheet, 2).unwrap();

        let mut selection = Vec::new();
        let mut status = String::new();
        add_backdrop_edit(
            &mut project,
            &mut selection,
            vec![file, a, b, sheet],
            &mut status,
        );
        let backdrop = project
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Backdrop)
            .unwrap()
            .id;
        let members = project.graph.frame_members(backdrop);
        for id in [file, a, b, sheet] {
            assert!(members.contains(&id), "AOV source {id} is outside the backdrop");
        }
        let sheet_node = project.graph.node(sheet).unwrap();
        assert_eq!(sheet_node.v2("resolution"), [1920.0, 640.0]);
        assert_eq!(sheet_node.inputs.iter().filter(|s| s.is_some()).count(), 3);
    }

    #[test]
    fn ctrl_space_fullscreen_restores_the_previous_workspace() {
        let mut fullscreen = false;
        let mut workspace = Workspace::GraphLeft;
        let mut saved = Workspace::WideGraph;
        toggle_fullscreen_state(&mut fullscreen, &mut workspace, &mut saved);
        assert!(fullscreen);
        assert_eq!(saved, Workspace::GraphLeft);

        workspace = Workspace::ViewerLeft;
        toggle_fullscreen_state(&mut fullscreen, &mut workspace, &mut saved);
        assert!(!fullscreen);
        assert_eq!(workspace, Workspace::GraphLeft);
    }

    #[test]
    fn fullscreen_uses_ctrl_space_and_leaves_alt_space_to_windows() {
        assert!(fullscreen_viewer_shortcut(true, false, true));
        assert!(!fullscreen_viewer_shortcut(false, false, true));
        assert!(!fullscreen_viewer_shortcut(false, true, true));
        assert!(!fullscreen_viewer_shortcut(true, true, true));
        assert!(!fullscreen_viewer_shortcut(true, false, false));

        assert!(playback_shortcut(false, false, true));
        assert!(!playback_shortcut(true, false, true));
        assert!(!playback_shortcut(false, true, true));
        assert!(!playback_shortcut(false, false, false));
    }

    #[test]
    fn split_size_keeps_both_sides_usable() {
        assert!((split_size(1000.0, 0.58, 360.0, 320.0) - 580.0).abs() < 0.01);
        assert!((split_size(600.0, 0.58, 360.0, 320.0) - 360.0).abs() < 0.01);
        assert!((split_size(800.0, 0.40, 320.0, 420.0) - 320.0).abs() < 0.01);
    }

    #[test]
    fn workspace_one_opens_with_a_third_graph_and_two_thirds_viewer() {
        let screen = 1920.0;
        let viewer = default_viewer_width(screen);
        assert!((viewer - (screen - SPLITTER_W) * 2.0 / 3.0).abs() < 0.01);
        assert!((screen - viewer - SPLITTER_W) < viewer);

        let narrow = default_viewer_width(900.0);
        assert!(narrow >= RIGHT_MIN_W);
        assert!(narrow <= 900.0 - LEFT_MIN_W - SPLITTER_W);
    }

    fn key_input(key: egui::Key, modifiers: egui::Modifiers) -> egui::InputState {
        let mut input = egui::InputState::default();
        input.modifiers = modifiers;
        input.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
        input
    }

    #[test]
    fn graph_copy_paste_shortcuts_accept_ctrl_and_cmd_only() {
        assert!(copy_nodes_shortcut(&key_input(
            egui::Key::C,
            egui::Modifiers::CTRL
        )));
        assert!(paste_nodes_shortcut(&key_input(
            egui::Key::V,
            egui::Modifiers::COMMAND
        )));
        assert!(!copy_nodes_shortcut(&key_input(
            egui::Key::C,
            egui::Modifiers::NONE
        )));
        assert!(!paste_nodes_shortcut(&key_input(
            egui::Key::V,
            egui::Modifiers::NONE
        )));
        assert!(!copy_nodes_shortcut(&key_input(
            egui::Key::C,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT
        )));
        assert!(!paste_nodes_shortcut(&key_input(
            egui::Key::V,
            egui::Modifiers::CTRL | egui::Modifiers::ALT
        )));
    }

    #[test]
    fn graph_copy_paste_shortcuts_accept_egui_clipboard_events() {
        // egui-winit never emits Key::C / Key::V for Ctrl+C / Ctrl+V: it
        // pushes Event::Copy / Event::Paste instead. Both paths must work.
        let mut copy = egui::InputState::default();
        copy.modifiers = egui::Modifiers::CTRL;
        copy.events.push(egui::Event::Copy);
        assert!(copy_nodes_shortcut(&copy));

        let mut paste = egui::InputState::default();
        paste.modifiers = egui::Modifiers::CTRL;
        paste.events
            .push(egui::Event::Paste("Noda: 1 node(s)".into()));
        assert!(paste_nodes_shortcut(&paste));

        let mut bare_copy = egui::InputState::default();
        bare_copy.events.push(egui::Event::Copy);
        assert!(!copy_nodes_shortcut(&bare_copy));

        let mut bare_paste = egui::InputState::default();
        bare_paste
            .events
            .push(egui::Event::Paste("text".into()));
        assert!(!paste_nodes_shortcut(&bare_paste));
    }

    #[test]
    fn alt_i_creates_an_instance_and_ctrl_alt_i_does_not() {
        assert!(instance_shortcut(&key_input(
            egui::Key::I,
            egui::Modifiers::ALT
        )));
        assert!(!instance_shortcut(&key_input(
            egui::Key::I,
            egui::Modifiers::ALT | egui::Modifiers::CTRL
        )));
        assert!(!instance_shortcut(&key_input(
            egui::Key::K,
            egui::Modifiers::ALT
        )));
        assert!(!instance_shortcut(&key_input(
            egui::Key::I,
            egui::Modifiers::NONE
        )));
    }

    #[test]
    fn plain_b_toggles_bypass_and_p_does_not() {
        assert!(bypass_shortcut(&key_input(
            egui::Key::B,
            egui::Modifiers::NONE
        )));
        assert!(!bypass_shortcut(&key_input(
            egui::Key::B,
            egui::Modifiers::CTRL
        )));
        assert!(!bypass_shortcut(&key_input(
            egui::Key::P,
            egui::Modifiers::NONE
        )));
    }

    #[test]
    fn plain_t_creates_a_transform_node() {
        assert_eq!(
            plain_create_node_kind(&key_input(egui::Key::T, egui::Modifiers::NONE)),
            Some(NodeKind::Transform)
        );
        assert_eq!(
            plain_create_node_kind(&key_input(egui::Key::T, egui::Modifiers::CTRL)),
            None
        );
        assert_eq!(
            plain_create_node_kind(&key_input(egui::Key::T, egui::Modifiers::SHIFT)),
            None
        );
        assert_eq!(
            plain_create_node_kind(&key_input(egui::Key::T, egui::Modifiers::ALT)),
            None
        );
    }

    #[test]
    fn existing_plain_node_creation_shortcuts_are_unchanged() {
        let cases = [
            (egui::Key::M, NodeKind::Merge),
            (egui::Key::O, NodeKind::Roto),
            (egui::Key::G, NodeKind::Grade),
        ];
        for (key, kind) in cases {
            assert_eq!(
                plain_create_node_kind(&key_input(key, egui::Modifiers::NONE)),
                Some(kind)
            );
        }
        assert_eq!(
            plain_create_node_kind(&key_input(egui::Key::V, egui::Modifiers::NONE)),
            None,
            "V now routes the selected node to a Viewer instead of creating one"
        );
        assert_eq!(
            plain_create_node_kind(&key_input(egui::Key::O, egui::Modifiers::CTRL)),
            None
        );
    }

    #[test]
    fn b_toggles_bypass_without_changing_links() {
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let grade = g.add_node(NodeKind::Grade, [100.0, 0.0]);
        g.connect(source, grade, 0).unwrap();

        let node = g.node_mut(grade).unwrap();
        assert!(!node.bypass);
        assert!(toggle_bypass(node));
        assert!(g.node(grade).unwrap().bypass);
        assert!(!toggle_bypass(g.node_mut(grade).unwrap()));
        assert_eq!(g.node(grade).unwrap().inputs[0], Some(source));
    }

    #[test]
    fn shift_x_swaps_only_foreground_background_nodes() {
        let mut g = Graph::new();
        let front = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let back = g.add_node(NodeKind::Background, [100.0, 0.0]);
        let merge = g.add_node(NodeKind::Merge, [200.0, 0.0]);
        g.connect(front, merge, 0).unwrap();
        g.connect(back, merge, 1).unwrap();

        assert!(swap_fg_bg_inputs(g.node_mut(merge).unwrap()));
        assert_eq!(g.node(merge).unwrap().inputs[0], Some(back));
        assert_eq!(g.node(merge).unwrap().inputs[1], Some(front));
        assert!(swap_fg_bg_inputs(g.node_mut(merge).unwrap()));
        assert_eq!(g.node(merge).unwrap().inputs[0], Some(front));

        let blur = g.add_node(NodeKind::Blur, [0.0, 100.0]);
        assert!(!swap_fg_bg_inputs(g.node_mut(blur).unwrap()));
    }

    #[test]
    fn a_new_node_takes_the_selected_node_on_its_background_input() {
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let foreground = g.add_node(NodeKind::Background, [0.0, 160.0]);
        let merge = g.add_node(NodeKind::Merge, [220.0, 0.0]);
        g.connect(foreground, merge, 0).unwrap();

        assert!(connect_upstream_by_default(&mut g, Some(source), merge));
        assert_eq!(g.node(merge).unwrap().inputs[0], Some(foreground));
        assert_eq!(g.node(merge).unwrap().inputs[1], Some(source));

        let grade = g.add_node(NodeKind::Grade, [420.0, 0.0]);
        assert!(connect_upstream_by_default(&mut g, Some(merge), grade));
        assert_eq!(g.node(grade).unwrap().inputs[0], Some(merge));
        assert_eq!(g.node(grade).unwrap().inputs[1], None);

        // Sources have no image input, and a missing/dangling selection is a no-op.
        let plate = g.add_node(NodeKind::Background, [620.0, 0.0]);
        assert!(!connect_upstream_by_default(&mut g, Some(grade), plate));
        assert_eq!(g.node(plate).unwrap().inputs, vec![None]);
        assert!(!connect_upstream_by_default(&mut g, None, grade));

        // Background is already occupied, so Foreground must not be stolen.
        let other = g.add_node(NodeKind::Background, [0.0, 320.0]);
        let second_merge = g.add_node(NodeKind::Merge, [220.0, 320.0]);
        g.connect(other, second_merge, 1).unwrap();
        assert!(!connect_upstream_by_default(
            &mut g,
            Some(source),
            second_merge
        ));
        assert_eq!(g.node(second_merge).unwrap().inputs[0], None);
    }

    #[test]
    fn a_new_node_is_inserted_after_a_connected_selection() {
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let target = g.add_node(NodeKind::Blur, [200.0, 0.0]);
        g.connect(source, target, 0).unwrap();

        let inserted = g.add_node(NodeKind::Grade, [100.0, 80.0]);
        assert!(connect_created_node(&mut g, Some(source), inserted));
        assert_eq!(g.node(inserted).unwrap().inputs[0], Some(source));
        assert_eq!(g.node(target).unwrap().inputs[0], Some(inserted));
    }

    #[test]
    fn created_node_insertion_keeps_the_background_rule() {
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let foreground = g.add_node(NodeKind::Background, [0.0, 160.0]);
        let merge = g.add_node(NodeKind::Merge, [220.0, 0.0]);
        g.connect(foreground, merge, 0).unwrap();
        g.connect(source, merge, 1).unwrap();

        let inserted = g.add_node(NodeKind::Merge, [110.0, 80.0]);
        assert!(connect_created_node(&mut g, Some(source), inserted));
        assert_eq!(
            g.node(inserted).unwrap().inputs,
            vec![None, Some(source), None]
        );
        assert_eq!(g.node(merge).unwrap().inputs[0], Some(foreground));
        assert_eq!(g.node(merge).unwrap().inputs[1], Some(inserted));
    }

    #[test]
    fn created_node_insertion_does_not_take_over_a_mask_link() {
        let mut g = Graph::new();
        let plate = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let matte = g.add_node(NodeKind::Background, [0.0, 160.0]);
        let blur = g.add_node(NodeKind::Blur, [220.0, 0.0]);
        g.connect(plate, blur, 0).unwrap();
        g.connect(matte, blur, 1).unwrap();

        let inserted = g.add_node(NodeKind::Grade, [110.0, 80.0]);
        assert!(connect_created_node(&mut g, Some(matte), inserted));
        assert_eq!(g.node(inserted).unwrap().inputs[0], Some(matte));
        assert_eq!(g.node(blur).unwrap().inputs[0], Some(plate));
        assert_eq!(g.node(blur).unwrap().inputs[1], Some(matte));
    }

    #[test]
    fn dropping_a_node_on_a_noodle_makes_it_the_intermediary() {
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let target = g.add_node(NodeKind::Blur, [200.0, 0.0]);
        let inserted = g.add_node(NodeKind::Grade, [100.0, 80.0]);
        g.connect(source, target, 0).unwrap();

        assert!(insert_node_into_connection(&mut g, inserted, source, target, 0));
        assert_eq!(g.node(source).unwrap().inputs[0], None);
        assert_eq!(g.node(inserted).unwrap().inputs[0], Some(source));
        assert_eq!(g.node(target).unwrap().inputs[0], Some(inserted));
    }

    #[test]
    fn noodle_insertion_feeds_the_background_not_the_foreground() {
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let target = g.add_node(NodeKind::Blur, [320.0, 0.0]);
        let inserted = g.add_node(NodeKind::Merge, [160.0, 120.0]);
        g.connect(source, target, 0).unwrap();

        assert!(insert_node_into_connection(
            &mut g,
            inserted,
            source,
            target,
            0
        ));
        assert_eq!(
            g.node(inserted).unwrap().inputs,
            vec![None, Some(source), None]
        );
        assert_eq!(g.node(target).unwrap().inputs[0], Some(inserted));

        // An occupied Background must not silently steal the Foreground slot.
        let occupied = g.add_node(NodeKind::Background, [0.0, 240.0]);
        let second = g.add_node(NodeKind::Blur, [320.0, 240.0]);
        let merge = g.add_node(NodeKind::Merge, [160.0, 360.0]);
        g.connect(occupied, merge, 1).unwrap();
        g.connect(occupied, second, 0).unwrap();
        assert!(!insert_node_into_connection(
            &mut g,
            merge,
            occupied,
            second,
            0
        ));
        assert_eq!(g.node(merge).unwrap().inputs[0], None);
        assert_eq!(g.node(second).unwrap().inputs[0], Some(occupied));
    }

    #[test]
    fn noodle_insertion_rejects_cycles_and_nodes_without_inputs() {
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let target = g.add_node(NodeKind::Blur, [200.0, 0.0]);
        let downstream = g.add_node(NodeKind::Grade, [400.0, 0.0]);
        g.connect(source, target, 0).unwrap();
        g.connect(target, downstream, 0).unwrap();

        // The downstream node already depends on the connection; inserting it
        // would close a loop.
        assert!(!insert_node_into_connection(&mut g, downstream, source, target, 0));
        assert!(!insert_node_into_connection(&mut g, source, source, target, 0));
        assert_eq!(g.node(target).unwrap().inputs[0], Some(source));
        assert_eq!(g.node(downstream).unwrap().inputs[0], Some(target));
    }

    #[test]
    fn shaking_a_node_splices_its_input_into_every_downstream_link_and_keeps_the_node() {
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let shaken = g.add_node(NodeKind::Grade, [200.0, 0.0]);
        let downstream = g.add_node(NodeKind::Blur, [400.0, 0.0]);
        let branch = g.add_node(NodeKind::Grade, [400.0, 160.0]);
        g.connect(source, shaken, 0).unwrap();
        g.connect(shaken, downstream, 0).unwrap();
        g.connect(shaken, branch, 0).unwrap();

        let summary = disconnect_shaken_node(&mut g, shaken).unwrap();

        assert!(g.node(shaken).is_some(), "the shaken node must stay on the graph");
        assert_eq!(g.node(shaken).unwrap().inputs, vec![None, None]);
        assert_eq!(g.node(downstream).unwrap().inputs[0], Some(source));
        assert_eq!(g.node(branch).unwrap().inputs[0], Some(source));
        assert!(summary.contains("now feeds"));
    }

    #[test]
    fn shaking_a_merge_passes_background_and_erases_foreground_and_mask() {
        let mut g = Graph::new();
        let foreground = g.add_node(NodeKind::Blur, [0.0, 0.0]);
        let background = g.add_node(NodeKind::Background, [0.0, 160.0]);
        let matte = g.add_node(NodeKind::Roto, [0.0, 320.0]);
        let merge = g.add_node(NodeKind::Merge, [220.0, 0.0]);
        let downstream = g.add_node(NodeKind::ColorCorrect, [420.0, 0.0]);
        g.connect(foreground, merge, 0).unwrap();
        g.connect(background, merge, 1).unwrap();
        g.connect(matte, merge, 2).unwrap();
        g.connect(merge, downstream, 0).unwrap();

        let summary = disconnect_shaken_node(&mut g, merge).unwrap();

        assert!(g.node(merge).is_some(), "the shaken Merge must stay on the graph");
        assert_eq!(g.node(merge).unwrap().inputs, vec![None, None, None]);
        assert_eq!(g.node(downstream).unwrap().inputs[0], Some(background));
        assert!(summary.contains("now feeds"));
    }

    #[test]
    fn shake_disconnect_refuses_missing_pass_through_and_dangling_nodes() {
        let mut g = Graph::new();
        let foreground = g.add_node(NodeKind::Blur, [0.0, 0.0]);
        let merge = g.add_node(NodeKind::Merge, [220.0, 0.0]);
        let downstream = g.add_node(NodeKind::Blur, [420.0, 0.0]);
        g.connect(foreground, merge, 0).unwrap();
        g.connect(merge, downstream, 0).unwrap();

        // Foreground alone is not a pass-through; Background is empty.
        assert!(disconnect_shaken_node(&mut g, merge).is_none());
        assert_eq!(g.node(merge).unwrap().inputs, vec![Some(foreground), None, None]);
        assert_eq!(g.node(downstream).unwrap().inputs[0], Some(merge));

        let orphan = g.add_node(NodeKind::Grade, [620.0, 0.0]);
        g.connect(downstream, orphan, 0).unwrap();
        assert!(disconnect_shaken_node(&mut g, orphan).is_none());
        assert_eq!(g.node(orphan).unwrap().inputs[0], Some(downstream));
    }

    #[test]
    fn scaled_format_keeps_full_size_and_scales_down() {
        let fmt = Format {
            width: 1920,
            height: 1080,
            ..Format::default()
        };
        assert_eq!((scaled_format(&fmt, 1.0).width, scaled_format(&fmt, 1.0).height), (1920, 1080));

        let half = scaled_format(&fmt, 0.5);
        assert_eq!((half.width, half.height), (960, 540));

        let quarter = scaled_format(&fmt, 0.25);
        assert_eq!((quarter.width, quarter.height), (480, 270));
    }

    #[test]
    fn transform_gizmo_does_not_require_the_transform_to_be_on_the_viewer() {
        let mut graph = Graph::new();
        let plate = graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let transform = graph.add_node(NodeKind::Transform, [120.0, 0.0]);
        let other = graph.add_node(NodeKind::Blur, [240.0, 0.0]);
        let viewer = graph.add_node(NodeKind::Viewer, [360.0, 0.0]);
        graph.connect(plate, transform, 0).unwrap();
        graph.connect(other, viewer, 0).unwrap();

        assert_eq!(graph.node(viewer).unwrap().inputs[0], Some(other));
        assert_eq!(
            viewer_edit_role(&graph, Some(transform)),
            Some((transform, "transform"))
        );
        assert_eq!(viewer_edit_role(&graph, Some(other)), None);
    }

    #[test]
    fn selected_corner_pin_gets_a_viewer_gizmo_role() {
        let mut graph = Graph::new();
        let plate = graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let corner = graph.add_node(NodeKind::CornerPin, [120.0, 0.0]);
        graph.connect(plate, corner, 0).unwrap();
        assert_eq!(
            viewer_edit_role(&graph, Some(corner)),
            Some((corner, "corner_pin"))
        );

        let crop = graph.add_node(NodeKind::Crop, [240.0, 0.0]);
        graph.connect(corner, crop, 0).unwrap();
        assert_eq!(viewer_edit_role(&graph, Some(crop)), Some((crop, "crop")));
    }

    #[test]
    fn scaled_format_never_produces_zero_dimensions() {
        let fmt = Format {
            width: 2,
            height: 2,
            ..Format::default()
        };
        let tiny = scaled_format(&fmt, 0.01);
        assert_eq!((tiny.width, tiny.height), (1, 1));
    }

    #[test]
    fn projects_always_get_a_viewer_node_that_wires_up_the_old_target() {
        let mut project = Project::default();
        let source = project.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        project.viewer = Some(source);

        let viewer = project.ensure_viewer();
        assert_eq!(project.viewer, Some(viewer));
        assert_eq!(project.graph.node(viewer).unwrap().kind, NodeKind::Viewer);
        assert_eq!(project.graph.node(viewer).unwrap().inputs[0], Some(source));
        assert_eq!(project.ensure_viewer(), viewer);
    }

    #[test]
    fn demo_project_opens_on_a_viewer_node() {
        let project = Project::demo();
        let viewer = project.viewer.unwrap();
        assert_eq!(project.graph.node(viewer).unwrap().kind, NodeKind::Viewer);
        assert!(project.graph.node(viewer).unwrap().inputs[0].is_some());
    }

    #[test]
    fn viewer_slots_are_found_and_next_free_slot_skips_used_ones() {
        let mut graph = Graph::new();
        assert_eq!(find_viewer_for_slot(&graph, 1, None), None);
        assert_eq!(next_free_viewer_slot(&graph, None), 1);

        let first = graph.add_node(NodeKind::Viewer, [0.0, 0.0]);
        graph
            .node_mut(first)
            .unwrap()
            .param_mut("slot")
            .unwrap()
            .value = Value::Int(1);
        let third = graph.add_node(NodeKind::Viewer, [0.0, 0.0]);
        graph
            .node_mut(third)
            .unwrap()
            .param_mut("slot")
            .unwrap()
            .value = Value::Int(3);

        assert_eq!(find_viewer_for_slot(&graph, 1, None), Some(first));
        assert_eq!(find_viewer_for_slot(&graph, 3, None), Some(third));
        assert_eq!(find_viewer_for_slot(&graph, 2, None), None);
        assert_eq!(next_free_viewer_slot(&graph, None), 2);
        assert_eq!(next_free_viewer_slot(&graph, Some(first)), 1);
    }

    #[test]
    fn viewer_slot_names_are_not_double_numbered() {
        let mut graph = Graph::new();
        let first = graph.add_node_named(NodeKind::Viewer, "Viewer1", [0.0, 0.0]);
        let second = graph.add_node_named(NodeKind::Viewer, "Viewer2", [0.0, 0.0]);
        assert_eq!(viewer_name_for_slot(&graph, first, 1), "Viewer1");
        assert_eq!(viewer_name_for_slot(&graph, second, 2), "Viewer2");

        let duplicate = graph.add_node_named(NodeKind::Viewer, "Viewer3", [0.0, 0.0]);
        assert_eq!(
            viewer_name_for_slot(&graph, duplicate, 2),
            graph.unique_name("Viewer")
        );
    }

    #[test]
    fn viewing_a_tracker_shows_its_input_footage() {
        let mut graph = Graph::new();
        let footage = graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let tracker = graph.add_node(NodeKind::Tracking2D, [200.0, 0.0]);
        graph.connect(footage, tracker, 0).unwrap();
        assert_eq!(viewer_target(&graph, tracker), footage);
    }

    #[test]
    fn downstream_selection_exposes_its_upstream_roto() {
        let mut graph = Graph::new();
        let mask = graph.add_node(NodeKind::Roto, [0.0, 0.0]);
        let merge = graph.add_node(NodeKind::Merge, [200.0, 0.0]);
        let slot = NodeKind::Merge.mask_slot();
        graph.connect(mask, merge, slot).unwrap();

        assert_eq!(upstream_draw_mask(&graph, Some(merge)), Some(mask));
        assert_eq!(upstream_draw_mask(&graph, Some(mask)), None);
        assert_eq!(upstream_draw_mask(&graph, None), None);
    }

    #[test]
    fn non_mask_inputs_and_missing_masks_do_not_expose_a_roto() {
        let mut graph = Graph::new();
        let mask = graph.add_node(NodeKind::Roto, [0.0, 0.0]);
        let merge = graph.add_node(NodeKind::Merge, [200.0, 0.0]);
        graph.connect(mask, merge, 0).unwrap();

        assert_eq!(upstream_draw_mask(&graph, Some(merge)), None);
        assert_eq!(upstream_draw_mask(&graph, Some(999)), None);

        let viewer = graph.add_node(NodeKind::Viewer, [400.0, 0.0]);
        graph.connect(merge, viewer, 0).unwrap();
        assert_eq!(upstream_draw_mask(&graph, Some(viewer)), None);
    }

    #[test]
    fn any_playhead_change_needs_a_viewer_rebuild() {
        assert!(frame_change_needs_rebuild(10, 11));
        assert!(frame_change_needs_rebuild(11, 10));
        assert!(!frame_change_needs_rebuild(10, 10));
    }

    #[test]
    fn centred_pos_puts_the_node_centre_on_the_pointer() {
        // A source node is 150 x 96, a filter is 150 x 34, and the position
        // handed to the graph is always the top-left corner.
        assert_eq!(centred_pos([150.0, 96.0], [400.0, 300.0]), [325.0, 252.0]);
        assert_eq!(centred_pos([150.0, 34.0], [400.0, 300.0]), [325.0, 283.0]);
        assert_eq!(centred_pos([0.0, 0.0], [10.0, 20.0]), [10.0, 20.0]);
    }

    #[test]
    fn inserted_node_stacks_below_the_selected_node() {
        let mut graph = Graph::new();
        let selected = graph.add_node(NodeKind::Blur, [120.0, 200.0]);
        let new = graph.add_node(NodeKind::Grade, [0.0, 0.0]);
        let selected_size = graph.node(selected).unwrap().size();
        let new_size = graph.node(new).unwrap().size();

        // Left edges align, and the gap starts below the selected node's real
        // bottom edge rather than its origin.
        assert_eq!(
            created_node_position(&graph, Some(selected), new, [800.0, 600.0]),
            [120.0, 200.0 + selected_size[1] + INSERTED_NODE_GAP]
        );
        assert_eq!(INSERTED_NODE_GAP, 50.0);

        // With no selection, cursor placement is unchanged.
        assert_eq!(
            created_node_position(&graph, None, new, [800.0, 600.0]),
            centred_pos(new_size, [800.0, 600.0])
        );

        // Source-only tools cannot be inserted, so they still use the cursor.
        let source = graph.add_node(NodeKind::Background, [0.0, 0.0]);
        assert_eq!(
            created_node_position(&graph, Some(selected), source, [800.0, 600.0]),
            centred_pos(graph.node(source).unwrap().size(), [800.0, 600.0])
        );
    }

    #[test]
    fn picked_viewer_colours_write_and_clamp_the_target_grade_swatch() {
        let mut node = Node::new(1, NodeKind::Grade, "Grade1".into(), [0.0, 0.0]);
        // Black Point is the reported case: a mid-grey viewer sample must be
        // stored as straight scene-linear RGB, not collapsed to black.
        let label = apply_picked_color(
            &mut node,
            "black_point",
            [0.2, 0.5, 0.9, 1.0],
            1,
            false,
        )
        .unwrap();
        assert_eq!(label, "Black Point");
        assert_eq!(node.c("black_point"), [0.2, 0.5, 0.9, 1.0]);

        let label = apply_picked_color(&mut node, "lift", [10.0, -10.0, 0.5, 1.0], 1, false)
            .unwrap();
        assert_eq!(label, "Lift");
        assert_eq!(node.c("lift"), [4.0, -2.0, 0.5, 1.0]);
        assert_eq!(node.c("gain"), [1.0, 1.0, 1.0, 1.0]);
        assert!(apply_picked_color(&mut node, "mix", [1.0; 4], 1, false).is_none());
    }

    #[test]
    fn picked_chroma_key_colour_can_be_auto_keyed() {
        let mut node = Node::new(1, NodeKind::ChromaKey, "ChromaKey1".into(), [0.0, 0.0]);
        let label = apply_picked_color(&mut node, "key", [0.1, 0.8, 0.2, 1.0], 12, true)
            .unwrap();
        assert_eq!(label, "Key Colour");
        assert_eq!(node.c("key"), [0.1, 0.8, 0.2, 1.0]);
        let key = node.param("key").unwrap();
        assert!(key.is_animated());
        assert_eq!(key.key_at(12.0).unwrap().value, Value::Color([0.1, 0.8, 0.2, 1.0]));
    }

    #[test]
    fn frame_path_honours_placeholders_and_adds_frame_numbers() {
        assert_eq!(
            frame_path("shot.####.png", 12, OutputFormat::Png8),
            "shot.0012.png"
        );
        let expected = PathBuf::from("render")
            .join("out.0007.png")
            .to_string_lossy()
            .to_string();
        assert_eq!(frame_path("render/out.png", 7, OutputFormat::Png8), expected);
    }

    fn snap(project: &Project) -> EditSnapshot {
        EditSnapshot {
            project: project.clone(),
            path: None,
            graph_selection: Vec::new(),
        }
    }

    #[test]
    fn a_new_camera_tracker_takes_the_selected_tracker_on_its_tracks_socket() {
        let mut graph = Graph::new();
        let track = graph.add_node_named(NodeKind::Tracking2D, "Track1", [0.0, 0.0]);
        let solver = graph.add_node_named(NodeKind::CameraTracker3D, "Tracker1", [0.0, 0.0]);
        assert!(connect_upstream_by_default(&mut graph, Some(track), solver));
        assert_eq!(graph.node(solver).unwrap().inputs[0], Some(track));
        assert_eq!(graph.node(solver).unwrap().inputs[1], None);
    }

    #[test]
    fn a_new_backdrop_is_moved_behind_the_nodes_it_frames() {
        let mut graph = Graph::new();
        let first = graph.add_node_named(NodeKind::FileIn, "Plate1", [0.0, 0.0]);
        let second = graph.add_node_named(NodeKind::FileIn, "Plate2", [0.0, 120.0]);
        let frame = graph.add_node_named(NodeKind::Backdrop, "Backdrop1", [0.0, 0.0]);
        assert_eq!(graph.nodes.last().unwrap().id, frame);
        move_node_to_back(&mut graph, frame);
        assert_eq!(graph.nodes.first().unwrap().id, frame);
        assert_eq!(graph.node(first).unwrap().kind, NodeKind::FileIn);
        assert_eq!(graph.node(second).unwrap().kind, NodeKind::FileIn);
    }

    #[test]
    fn activating_3d_creates_a_scene_and_attaches_a_camera() {
        let mut graph = Graph::new();
        let (scene, camera, created) = ensure_3d_base(&mut graph, [100.0, 200.0]).unwrap();
        assert!(created);
        assert_eq!(graph.nodes.len(), 2);
        assert_eq!(graph.node(scene).unwrap().kind, NodeKind::Scene3D);
        assert_eq!(graph.node(camera).unwrap().kind, NodeKind::Camera3D);
        assert_eq!(graph.node(scene).unwrap().inputs[0], Some(camera));

        // Re-entering the 3D view must not duplicate the base.
        let (scene_again, camera_again, created_again) =
            ensure_3d_base(&mut graph, [900.0, 900.0]).unwrap();
        assert!(!created_again);
        assert_eq!(scene_again, scene);
        assert_eq!(camera_again, camera);
        assert_eq!(graph.nodes.len(), 2);
    }

    #[test]
    fn activating_3d_attaches_a_camera_to_an_existing_scene() {
        let mut graph = Graph::new();
        let scene = graph.add_node(NodeKind::Scene3D, [300.0, 50.0]);
        let (same_scene, camera, created) = ensure_3d_base(&mut graph, [0.0, 0.0]).unwrap();
        assert!(created);
        assert_eq!(same_scene, scene);
        assert_eq!(graph.node(scene).unwrap().inputs[0], Some(camera));
        assert_eq!(
            graph.nodes.iter().filter(|n| n.kind == NodeKind::Camera3D).count(),
            1
        );
    }

    #[test]
    fn undo_history_is_bounded_to_32_edits() {
        let mut history = EditHistory::default();
        for i in 0..(UNDO_LIMIT + 8) {
            let mut project = Project::default();
            project
                .graph
                .add_node(NodeKind::Background, [i as f32 * 10.0, 0.0]);
            history.push(snap(&project));
        }
        assert_eq!(history.past.len(), UNDO_LIMIT);
        assert_eq!(
            history.past[0].project.graph.nodes[0].pos[0],
            8.0 * 10.0,
            "the four oldest edits must have been dropped"
        );
    }

    #[test]
    fn undo_and_redo_restore_project_edits() {
        let base = Project::default();
        let mut edited = base.clone();
        edited.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let mut history = EditHistory::default();
        // History stores the state before an edit, not the resulting state.
        history.push(snap(&base));

        let restored = history.undo(snap(&edited)).unwrap();
        assert!(restored.project.graph.nodes.is_empty());
        assert!(history.future.len() == 1);

        let redone = history.redo(snap(&restored.project)).unwrap();
        assert_eq!(redone.project.graph.nodes.len(), 1);
        assert!(history.past.len() == 1);
        assert!(history.future.is_empty());
    }

    #[test]
    fn delayed_full_render_waits_for_any_active_gesture() {
        let elapsed = FULL_REBUILD_DELAY + Duration::from_millis(1);
        assert_eq!(rebuild_request(false, false, true, true, elapsed, false), RebuildRequest::None);
        assert_eq!(rebuild_request(false, false, true, false, elapsed, false), RebuildRequest::Full);
    }

    #[test]
    fn layout_only_gestures_do_not_schedule_a_render_after_release() {
        let elapsed = Duration::from_secs(1);
        assert_eq!(rebuild_request(false, false, false, true, elapsed, false), RebuildRequest::None);
        assert_eq!(rebuild_request(false, false, false, false, elapsed, false), RebuildRequest::None);
    }

    #[test]
    fn viewer_parameter_drag_renders_live_while_the_pointer_is_down() {
        let elapsed = FULL_REBUILD_DELAY + Duration::from_millis(1);
        assert_eq!(
            rebuild_request(true, false, false, true, elapsed, true),
            RebuildRequest::Preview,
            "a Transform gizmo drag must move the downstream picture now"
        );
        // A pending full-size refresh still waits for the hand to leave.
        assert_eq!(
            rebuild_request(false, false, true, true, elapsed, true),
            RebuildRequest::None
        );
        assert_eq!(
            rebuild_request(true, false, false, true, elapsed, false),
            RebuildRequest::Deferred,
            "node-layout drags keep the old deferred behaviour"
        );
    }

    #[test]
    fn content_edits_defer_then_render_once_after_release() {
        let elapsed = FULL_REBUILD_DELAY + Duration::from_millis(1);
        assert_eq!(rebuild_request(true, false, false, true, elapsed, false), RebuildRequest::Deferred);
        assert_eq!(rebuild_request(false, true, false, true, elapsed, false), RebuildRequest::Deferred);
        assert_eq!(rebuild_request(false, true, false, false, elapsed, false), RebuildRequest::Preview);
        assert_eq!(rebuild_request(false, false, true, false, Duration::ZERO, false), RebuildRequest::None);
        assert_eq!(rebuild_request(false, false, true, false, elapsed, false), RebuildRequest::Full);
    }

    #[test]
    fn canvas_layout_edits_are_persisted_without_render_invalidation() {
        let mut project = Project::default();
        let a = project.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let b = project.graph.add_node(NodeKind::FileIn, [240.0, 0.0]);
        let mut selection = vec![a, b];
        let path = Some(Path::new("shot.noda"));
        let initial = edit_signature(&project, path);
        let mut status = String::new();

        assert!(!add_backdrop_edit(
            &mut project,
            &mut selection,
            vec![a, b],
            &mut status,
        ));
        assert!(status.contains("Backdrop around 2 nodes"));
        assert!(has_unsaved_edits(&project, path, Some(&initial)));

        let backdrop = project
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Backdrop)
            .map(|n| n.id)
            .expect("backdrop was added");
        let after_backdrop = edit_signature(&project, path);
        assert!(!set_backdrop_collapsed_edit(
            &mut project,
            &mut selection,
            backdrop,
            true,
            &mut status,
        ));
        assert!(project.graph.node(backdrop).unwrap().collapsed);
        assert_eq!(selection, vec![backdrop]);
        assert!(has_unsaved_edits(&project, path, Some(&after_backdrop)));

        let after_group = edit_signature(&project, path);
        assert!(!set_preview_collapsed_edit(
            &mut project,
            b,
            true,
            &mut status,
        ));
        assert!(project.graph.node(b).unwrap().preview_collapsed);
        assert!(has_unsaved_edits(&project, path, Some(&after_group)));

        let after_preview = edit_signature(&project, path);
        assert!(!rename_node_edit(
            &mut project,
            b,
            "Plate".into(),
            &mut status,
        ));
        assert_eq!(project.graph.node(b).unwrap().name, "Plate");
        assert!(has_unsaved_edits(&project, path, Some(&after_preview)));
    }

    #[test]
    fn autosave_detects_layout_edits_without_render_invalidation() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::Background, [10.0, 20.0]);
        let path = Some(Path::new("shot.noda"));
        let saved = edit_signature(&project, path);
        assert!(!has_unsaved_edits(&project, path, Some(&saved)));
        project.graph.node_mut(id).unwrap().pos = [800.0, 450.0];
        assert!(has_unsaved_edits(&project, path, Some(&saved)));
        let saved_after_move = edit_signature(&project, path);
        assert!(!has_unsaved_edits(&project, path, Some(&saved_after_move)));
        // Undo back to the last persisted state requires no new autosave.
        project.graph.node_mut(id).unwrap().pos = [10.0, 20.0];
        assert!(!has_unsaved_edits(&project, path, Some(&saved)));
    }

    #[test]
    fn autosave_ignores_selection_and_playhead_but_detects_content_edits() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::Background, [10.0, 20.0]);
        let path = Some(Path::new("shot.noda"));
        let saved = edit_signature(&project, path);
        project.selected = Some(id);
        project.current_frame += 1;
        project.viewer = Some(id);
        assert!(!has_unsaved_edits(&project, path, Some(&saved)));
        project.graph.node_mut(id).unwrap().param_mut("color").unwrap().value =
            Value::Color([0.25, 0.5, 0.75, 1.0]);
        assert!(has_unsaved_edits(&project, path, Some(&saved)));
        assert!(has_unsaved_edits(&project, path, None));
    }

    #[test]
    fn playhead_and_selection_changes_do_not_consume_undo_slots() {
        let mut project = Project::default();
        let id = project
            .graph
            .add_node(NodeKind::Background, [0.0, 0.0]);
        project.current_frame = 1;
        project.selected = Some(id);
        project.viewer = Some(id);
        let before = snap(&project);

        project.current_frame = 99;
        project.selected = None;
        project.viewer = None;
        assert_eq!(before.signature(), snap(&project).signature());

        project
            .graph
            .add_node(NodeKind::Background, [40.0, 0.0]);
        assert_ne!(before.signature(), snap(&project).signature());
    }

    #[test]
    fn a_pointer_drag_is_one_undo_step() {
        let base = Project::default();
        let before = snap(&base);
        let mut history = EditHistory::default();
        history.begin_frame(before.clone());

        let mut drag = base.clone();
        drag.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        assert!(
            !history.commit(&snap(&drag).signature(), true),
            "drag frames must be open"
        );
        assert!(history.past.is_empty());

        drag.graph.add_node(NodeKind::Background, [50.0, 0.0]);
        assert!(history.commit(&snap(&drag).signature(), false));
        assert_eq!(history.past.len(), 1);
        assert_eq!(history.past[0].signature(), before.signature());
        assert!(history.future.is_empty());
    }

    #[test]
    fn a_background_camera_solve_is_one_undo_step() {
        let base = Project::default();
        let before = snap(&base);
        let mut history = EditHistory::default();
        history.begin_frame(before.clone());
        // solve_camera_tracker() opens this at click time. Intermediate frames
        // are held open while the worker runs, then committed once when the
        // solved keys arrive.
        history.begin_gesture();

        let mut solving = base.clone();
        solving.graph.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        history.begin_frame(snap(&solving));
        assert!(history.frame.is_none(), "worker frames must not open a baseline");
        assert_eq!(history.open.as_ref().unwrap().signature(), before.signature());

        solving.graph.add_node(NodeKind::CameraTracker3D, [20.0, 0.0]);
        assert!(history.commit(&snap(&solving).signature(), false));
        assert_eq!(history.past.len(), 1);
        assert_eq!(history.past[0].signature(), before.signature());
    }

    #[test]
    fn repeated_pointer_frames_keep_the_gesture_baseline() {
        let base = Project::default();
        let before = snap(&base);
        let mut history = EditHistory::default();
        history.begin_frame(before.clone());

        let mut drag = base.clone();
        drag.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        assert!(!history.commit(&snap(&drag).signature(), true));
        let baseline = history.open.as_ref().unwrap().signature();

        // A real drag sends one pointer-move frame per pixel. Those frames
        // must not replace the baseline taken when the gesture started.
        history.begin_frame(snap(&drag));
        assert!(history.frame.is_none());
        drag.graph.add_node(NodeKind::Background, [50.0, 0.0]);
        assert!(!history.commit(&snap(&drag).signature(), true));
        assert_eq!(history.open.as_ref().unwrap().signature(), baseline);

        assert!(history.commit(&snap(&drag).signature(), false));
        assert_eq!(history.past[0].signature(), before.signature());
    }

    #[test]
    fn a_discrete_click_is_recorded_immediately() {
        let base = Project::default();
        let before = snap(&base);
        let mut history = EditHistory::default();
        history.begin_frame(before.clone());

        let mut edited = base;
        edited.graph.add_node(NodeKind::Background, [0.0, 0.0]);
        assert!(history.commit(&snap(&edited).signature(), false));
        assert_eq!(history.past.len(), 1);
    }

    #[test]
    fn edit_space_map_follows_transform_and_merge_crop() {
        let mut project = Project::default();
        project.format = Format {
            width: 2160,
            height: 3840,
            ..Format::default()
        };
        let roto = project.graph.add_node(NodeKind::Roto, [0.0, 0.0]);
        let transform = project.graph.add_node(NodeKind::Transform, [200.0, 0.0]);
        let merge = project.graph.add_node(NodeKind::Merge, [400.0, 0.0]);
        let viewer = project.graph.add_node(NodeKind::Viewer, [600.0, 0.0]);
        {
            let node = project.graph.node_mut(transform).unwrap();
            node.set_f("x", -230.0);
            node.set_f("y", -1450.0);
        }
        project.graph.connect(roto, transform, 0).unwrap();
        project.graph.connect(transform, merge, 0).unwrap();
        project.graph.connect(merge, viewer, 0).unwrap();
        project.viewer = Some(viewer);

        let map = SlateApp::edit_space_map(&project, roto, [1920, 1080]);
        let plate = map.to_node([0.88, 0.65]);
        assert!((plate[0] - 0.8887).abs() < 0.01, "x: {:?}", plate);
        assert!((plate[1] - 0.5604).abs() < 0.01, "y: {:?}", plate);
        let screen = map.to_viewer(plate);
        assert!((screen[0] - 0.88).abs() < 1e-4);
        assert!((screen[1] - 0.65).abs() < 1e-4);
    }

    #[test]
    fn edit_space_map_honours_custom_roto_format() {
        let mut project = Project::default();
        project.format = Format {
            width: 1920,
            height: 1080,
            ..Format::default()
        };
        let roto = project.graph.add_node(NodeKind::Roto, [0.0, 0.0]);
        {
            let node = project.graph.node_mut(roto).unwrap();
            node.param_mut("output_format").unwrap().value =
                Value::Enum(engine::roto::OUTPUT_FORMAT_CUSTOM);
            node.param_mut("output_width").unwrap().value = Value::Int(3840);
            node.param_mut("output_height").unwrap().value = Value::Int(2160);
        }
        let file = project.graph.add_node(NodeKind::FileIn, [200.0, 0.0]);
        let viewer = project.graph.add_node(NodeKind::Viewer, [400.0, 0.0]);
        // The Roto drives FileIn's Mask socket, exactly like ProbRoto.noda.
        project.graph.connect(roto, file, 0).unwrap();
        project.graph.connect(file, viewer, 0).unwrap();
        project.viewer = Some(viewer);

        let map = SlateApp::edit_space_map(&project, roto, [3840, 2160]);
        assert!(map.is_identity(), "UHD Roto over a UHD plate must stay registered: {map:?}");
        let screen = map.to_viewer([0.63, 0.35]);
        assert!((screen[0] - 0.63).abs() < 1e-6);
        assert!((screen[1] - 0.35).abs() < 1e-6);
    }

    #[test]
    fn edit_space_map_uses_masked_node_format_for_project_roto() {
        let mut project = Project::default();
        project.format = Format {
            width: 1920,
            height: 1080,
            ..Format::default()
        };
        let roto = project.graph.add_node(NodeKind::Roto, [0.0, 0.0]);
        let file = project.graph.add_node(NodeKind::FileIn, [200.0, 0.0]);
        let viewer = project.graph.add_node(NodeKind::Viewer, [400.0, 0.0]);
        // ProbRoto2.noda: Project-format Roto on a UHD plate's Mask socket.
        // apply_mask rasterises it at the plate size, not the project size.
        project.graph.connect(roto, file, 0).unwrap();
        project.graph.connect(file, viewer, 0).unwrap();
        project.viewer = Some(viewer);

        let map = SlateApp::edit_space_map(&project, roto, [3840, 2160]);
        assert!(
            map.is_identity(),
            "project Roto used as a UHD plate mask must stay registered: {map:?}"
        );
        let screen = map.to_viewer([0.63, 0.35]);
        assert!((screen[0] - 0.63).abs() < 1e-6);
        assert!((screen[1] - 0.35).abs() < 1e-6);
    }

    #[test]
    fn camera_solve_snapshot_copies_only_solved_channels() {
        let mut graph = Graph::new();
        let camera = graph.add_node_named(NodeKind::Camera3D, "Cam", [0.0, 0.0]);
        graph.node_mut(camera).unwrap().set_f("translate_x", 1.25);
        let snapshot = snapshot_solved_params(&graph, camera, &CAMERA_SOLVE_CHANNELS);
        assert_eq!(snapshot.len(), CAMERA_SOLVE_CHANNELS.len());
        assert!(snapshot.iter().any(|(key, param)| {
            key == "translate_x" && (param.value.as_f32() - 1.25).abs() < 1e-6
        }));
        assert!(CAMERA_SOLVE_REPORT_KEYS.contains(&"solve_data"));
    }

    #[test]
    fn validation_scene_links_solved_camera_and_places_cube_at_the_cloud() {
        let mut graph = Graph::new();
        let solver = graph.add_node_named(NodeKind::CameraTracker3D, "Tracker", [0.0, 0.0]);
        let camera = graph.add_node_named(NodeKind::Camera3D, "Cam", [-200.0, 0.0]);
        graph
            .connect(camera, solver, engine::tracking3d_solve::CAMERA_SLOT)
            .unwrap();
        let json = r#"{"version":1,"width":1920,"height":1080,"focal_mm":35,"aperture_mm":36,"radial":[0,0,0],"tangential":[0,0],"principal":[0.5,0.5],"fps":24,"frame_start":1,"frame_count":2,"survey_anchored":false,"frames":[],"points":[{"track":0,"world":[4,2,-6],"rms_px":null,"observations":[]}]}"#;
        graph.node_mut(solver).unwrap().set_text("solve_data", json);

        let (scene, cam, cube, render, points) =
            build_solve_validation_scene_edit(&mut graph, solver, [0.0, 0.0]).unwrap();

        assert_eq!(points, 1);
        assert_eq!(cam, camera);
        assert_eq!(graph.node(scene).unwrap().kind, NodeKind::Scene3D);
        assert_eq!(graph.node(scene).unwrap().inputs[0], Some(camera));
        assert_eq!(graph.node(scene).unwrap().inputs[1], Some(cube));
        assert_eq!(graph.node(render).unwrap().kind, NodeKind::ScanlineRender);
        assert_eq!(graph.node(render).unwrap().inputs[0], Some(scene));
        assert_eq!(
            graph.node(cube).unwrap().t("model_path"),
            "Comps/SampleCube.glb"
        );
        assert!((graph.node(cube).unwrap().f("translate_x") - 4.0).abs() < 1e-6);
        assert!((graph.node(cube).unwrap().f("translate_y") - 2.0).abs() < 1e-6);
        assert!((graph.node(cube).unwrap().f("translate_z") + 6.0).abs() < 1e-6);

        graph.node_mut(solver).unwrap().set_text("solve_data", "");
        assert!(build_solve_validation_scene_edit(&mut graph, solver, [0.0, 0.0]).is_err());
    }

    #[test]
    fn camera_tracker_is_an_editable_viewer_tracker() {
        let mut graph = Graph::new();
        let solver = graph.add_node(NodeKind::CameraTracker3D, [0.0, 0.0]);
        assert_eq!(
            viewer_edit_role(&graph, Some(solver)),
            Some((solver, "tracker"))
        );
    }

    #[test]
    fn tracker_dots_follow_the_viewer_content_source_not_the_viewer_node() {
        let mut graph = Graph::new();
        let source = graph.add_node(NodeKind::Checkerboard, [0.0, 0.0]);
        let tracker = graph.add_node(NodeKind::CameraTracker3D, [100.0, 0.0]);
        let viewer = graph.add_node(NodeKind::Viewer, [200.0, 0.0]);
        graph.connect(source, tracker, 0).unwrap();
        graph.connect(tracker, viewer, 0).unwrap();

        // Using the Viewer node id itself would hide the overlay. The pixels
        // on screen come from its first input, which is the tracker output.
        assert_eq!(
            tracker_view_for(&graph, tracker, Some(viewer)),
            viewer::TrackerView::Hidden
        );
        assert_eq!(
            tracker_view_for(&graph, tracker, Some(tracker)),
            viewer::TrackerView::Output
        );
    }

    #[test]
    fn dropped_media_paths_accept_local_media_only() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let exr = root.join("tests/fixtures/hdri/studio_blue_warm.exr");
        assert!(exr.is_file(), "fixture must exist for this test");
        let files = vec![
            egui::DroppedFile {
                path: Some(exr.clone()),
                ..Default::default()
            },
            egui::DroppedFile {
                path: Some(root.join("Cargo.toml")),
                ..Default::default()
            },
            egui::DroppedFile {
                path: Some(root.join("tests/fixtures/does-not-exist.png")),
                ..Default::default()
            },
            egui::DroppedFile::default(),
        ];
        assert_eq!(SlateApp::dropped_media_paths(&files), vec![exr]);
    }

    #[test]
    fn os_drop_targets_the_hovered_file_in_before_the_selection() {
        let mut graph = Graph::new();
        let file = graph.add_node(NodeKind::FileIn, [40.0, 20.0]);
        let blur = graph.add_node(NodeKind::Blur, [260.0, 20.0]);
        let mut view = graphview::GraphViewState::default();
        view.canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 400.0));
        view.pan = egui::Vec2::ZERO;
        view.zoom = 1.0;

        let over_file = Pos2::new(60.0, 30.0);
        assert_eq!(
            file_in_drop_target(&graph, &view, Some(over_file), Some(blur), &[]),
            Some(file),
            "the node under the pointer must win over an inspector selection"
        );
        assert_eq!(
            file_in_drop_target(&graph, &view, None, Some(blur), &[file]),
            Some(file),
            "the marquee selection is the fallback when no pointer position exists"
        );
        let over_blur = Pos2::new(280.0, 30.0);
        assert_eq!(
            file_in_drop_target(&graph, &view, Some(over_blur), Some(file), &[]),
            Some(file),
            "a selected FileIn still wins when the drop lands on another node"
        );
        assert_eq!(
            file_in_drop_target(&graph, &view, Some(over_blur), None, &[]),
            None,
            "without any FileIn target the drop must create a new reader"
        );
    }

    #[test]
    fn opening_a_project_queues_only_missing_file_proxies() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("noda-load-proxies-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("plate.png");
        std::fs::write(&source, b"not-a-real-image").unwrap();

        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::FileIn, [10.0, 20.0]);
        {
            let node = project.graph.node_mut(id).unwrap();
            node.set_text("path", &source.to_string_lossy());
            node.param_mut("proxy").unwrap().value = Value::Bool(true);
            node.param_mut("proxy_scale").unwrap().value = Value::Enum(1);
        }
        let pending = SlateApp::missing_proxy_sources(&project, 0);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0, id);
        assert_eq!(pending[0].1, source);

        let proxy = engine::file_proxy::proxy_path(&source, 2, "");
        std::fs::create_dir_all(proxy.parent().unwrap()).unwrap();
        std::fs::write(&proxy, b"already-built").unwrap();
        assert!(SlateApp::missing_proxy_sources(&project, 0).is_empty());

        project.graph.node_mut(id).unwrap().param_mut("proxy_scale").unwrap().value = Value::Enum(0);
        assert!(
            SlateApp::missing_proxy_sources(&project, 0).is_empty(),
            "Full proxy scale must not create proxy files"
        );

        let _ = std::fs::remove_dir_all(dir);
    }
}
