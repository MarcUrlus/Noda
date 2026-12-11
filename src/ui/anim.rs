//! Dope sheet and curve editor for parameter keyframes.
//!
//! Shown as tabs inside the node view. The dope sheet lists animated channels
//! with their keys on a frame timeline, plus a draggable in/out bar per node.
//! The curve editor uses a single gridded plot with a channel tree, like the
//! graph editors in Fusion/Nuke, with draggable keys and Bezier handles.

use std::collections::HashMap;

use egui::{Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::model::{Format, Graph, Interp, Node, NodeId, NodeKind, Param, Project, Repeat, Value};
use crate::ui::theme;

/// Time zoom is expressed in pixels per frame. Two adjacent keys must be able
/// to fill a wide plot, so the old 120 px/f ceiling was far too small.
pub const MAX_TIME_ZOOM: f32 = 5000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimTab {
    Dope,
    Curve,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipZone {
    In,
    Out,
    Body,
}

/// One key selected by a Curve Editor marquee. The parameter key and scalar
/// component identify the channel; `index` identifies the key inside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimKeyRef {
    pub node: NodeId,
    pub key: String,
    pub index: usize,
    pub component: usize,
}

#[derive(Clone, Debug)]
pub struct AnimState {
    pub tab: AnimTab,
    /// Pixels per frame in the timeline area.
    pub zoom: f32,
    /// Leftmost visible frame.
    pub scroll: f32,
    /// Selected channel (node, param key).
    pub selected: Option<(NodeId, String)>,
    /// Key currently selected inside that channel.
    pub active_key: Option<usize>,
    /// Scalar component of the selected key. A colour, vector or point-list
    /// parameter exposes several Dope Sheet / Curve Editor channels, so the
    /// inspector must edit the same component the user selected.
    pub active_component: usize,
    /// Keys selected by a Curve Editor marquee. A single click or drag still
    /// updates `selected` / `active_key` for the context menu.
    pub selected_keys: Vec<AnimKeyRef>,
    /// Start point and current rectangle of a Curve Editor marquee drag.
    marquee_start: Option<Pos2>,
    marquee_rect: Option<Rect>,
    /// Plot rectangle from the last Curve Editor draw, used for F-to-frame scale.
    pub curve_plot_rect: Rect,
    /// Whole Curve Editor panel from the last draw, used for cursor context.
    pub curve_editor_rect: Rect,
    /// Whole Dope Sheet panel from the last draw, used for cursor context.
    pub dope_sheet_rect: Rect,
    /// Optional shared value-space view set by F-to-frame. While present it
    /// replaces each channel's automatic range so a framed curve fills the
    /// plot vertically as well as horizontally.
    pub value_view: Option<(f32, f32)>,
    /// Bezier handle being edited: node, key, key index, incoming.
    pub handle: Option<(NodeId, String, usize, bool)>,
    /// Optional scalar component filter: 1=X/R, 2=Y/G, 3=Z/B, 4=A.
    pub component_filter: Option<usize>,
    /// Factor used by the key-time scaling tool.
    pub time_scale: f32,
    /// Text filter for the curve editor's channel tree.
    pub curve_filter: String,
    row_scroll: f32,
    node_scroll: f32,
    /// Dope-sheet clip in/out per node.
    ranges: HashMap<NodeId, (i32, i32)>,
    /// Active clip drag: node, zone, frame at the previous drag event.
    clip_drag: Option<(NodeId, ClipZone, i32)>,
}

impl Default for AnimState {
    fn default() -> Self {
        AnimState {
            tab: AnimTab::Dope,
            zoom: 10.0,
            scroll: 0.0,
            selected: None,
            active_key: None,
            active_component: 0,
            selected_keys: Vec::new(),
            marquee_start: None,
            marquee_rect: None,
            curve_plot_rect: Rect::NOTHING,
            curve_editor_rect: Rect::NOTHING,
            dope_sheet_rect: Rect::NOTHING,
            value_view: None,
            handle: None,
            component_filter: None,
            time_scale: 1.0,
            curve_filter: String::new(),
            row_scroll: 0.0,
            node_scroll: 0.0,
            ranges: HashMap::new(),
            clip_drag: None,
        }
    }
}

impl AnimState {
    /// Forget cached clip ranges and return the time view to frame 0 when the
    /// active project or an imported media range changes.
    pub fn reset_clip_view(&mut self) {
        self.ranges.clear();
        self.clip_drag = None;
        self.scroll = 0.0;
        self.value_view = None;
    }

    /// Select a key consistently from both animation editors and the
    /// inspector's key-navigation buttons.
    pub fn select_key(
        &mut self,
        node: NodeId,
        key: String,
        index: Option<usize>,
        component: usize,
    ) {
        self.selected = Some((node, key.clone()));
        self.active_key = index;
        self.active_component = component;
        self.selected_keys = index
            .map(|i| {
                vec![AnimKeyRef {
                    node,
                    key,
                    index: i,
                    component,
                }]
            })
            .unwrap_or_default();
        self.marquee_start = None;
        self.marquee_rect = None;
        self.handle = None;
    }

    /// Select every key inside a Curve Editor marquee. The first key becomes
    /// the active one for the context menu and the value editor.
    pub fn set_selected_keys(&mut self, keys: Vec<AnimKeyRef>) {
        self.selected_keys = keys;
        if let Some(first) = self.selected_keys.first() {
            self.selected = Some((first.node, first.key.clone()));
            self.active_key = Some(first.index);
            self.active_component = first.component;
        } else {
            self.selected = None;
            self.active_key = None;
            self.active_component = 0;
        }
        self.handle = None;
    }

    /// Delete the keys currently selected in the Dope Sheet or Curve Editor.
    ///
    /// Indices are removed from the end so earlier indices stay valid while a
    /// parameter loses several keys in one batch. Returns how many keys were
    /// removed; zero means the current selection was empty and the caller may
    /// fall back to a node deletion.
    pub fn delete_selected_keys(&mut self, project: &mut Project) -> usize {
        let mut by_param: HashMap<(NodeId, String), Vec<usize>> = HashMap::new();
        for sel in &self.selected_keys {
            by_param
                .entry((sel.node, sel.key.clone()))
                .or_default()
                .push(sel.index);
        }
        let mut removed = 0;
        for ((node_id, key), mut indices) in by_param {
            indices.sort_unstable();
            indices.dedup();
            let Some(node) = project.graph.node_mut(node_id) else {
                continue;
            };
            let Some(param) = node.param_mut(&key) else {
                continue;
            };
            for index in indices.into_iter().rev() {
                if index < param.keys.len() {
                    param.keys.remove(index);
                    removed += 1;
                }
            }
        }
        if removed > 0 {
            self.clear_selected_key();
        }
        removed
    }

    /// Select every key in the channels currently visible in `panel`.
    /// The Curve Editor applies its channel filter; the Dope Sheet uses the
    /// same component filter but ignores a filter left over from the Curve tab.
    /// Returns the number of selected keys.
    pub fn select_all_keys(&mut self, project: &Project, panel: AnimTab) -> usize {
        let mut visible = channels(project, self.component_filter);
        if panel == AnimTab::Curve && !self.curve_filter.is_empty() {
            let needle = self.curve_filter.to_lowercase();
            visible.retain(|ch| {
                ch.label.to_lowercase().contains(&needle)
                    || ch.node_name.to_lowercase().contains(&needle)
            });
        }
        let mut keys = Vec::new();
        for ch in visible {
            if let Some(param) = project
                .graph
                .node(ch.node)
                .and_then(|node| node.param(&ch.key))
            {
                for index in 0..param.keys.len() {
                    keys.push(AnimKeyRef {
                        node: ch.node,
                        key: ch.key.clone(),
                        index,
                        component: ch.component,
                    });
                }
            }
        }
        let count = keys.len();
        self.set_selected_keys(keys);
        count
    }

    /// Move the playhead to the next or previous key of the selected channel.
    /// With no channel selected, the first visible keyed channel is used.
    pub fn step_key_frame(
        &self,
        project: &Project,
        frame: f32,
        direction: i32,
    ) -> Option<(NodeId, String, i32)> {
        let visible = channels(project, self.component_filter);
        let candidates: Vec<Channel> = match &self.selected {
            Some((node, key)) => visible
                .into_iter()
                .filter(|ch| ch.node == *node && &ch.key == key)
                .collect(),
            None => visible,
        };
        for ch in candidates {
            let Some(param) = project
                .graph
                .node(ch.node)
                .and_then(|node| node.param(&ch.key))
            else {
                continue;
            };
            let index = if direction >= 0 {
                param.keys.iter().position(|k| k.frame > frame + 0.5)
            } else {
                param.keys.iter().rposition(|k| k.frame < frame - 0.5)
            };
            if let Some(index) = index {
                return Some((
                    ch.node,
                    ch.key.clone(),
                    param.keys[index].frame.round() as i32,
                ));
            }
        }
        None
    }

    /// Key the current frame on the selected channel only.
    pub fn key_selected_channel(&mut self, project: &mut Project, frame: i32) -> bool {
        let Some((node, key)) = self.selected.clone() else {
            return false;
        };
        let component = self.active_component;
        let Some(index) = project.graph.node_mut(node).and_then(|n| n.param_mut(&key)).map(|p| {
            let value = p.value_at(frame as f32);
            let interp = p.key_interp_at(frame as f32);
            p.set_key(frame as f32, value, interp);
            p.keys.iter().position(|k| (k.frame - frame as f32).abs() < 0.5)
        }) else {
            return false;
        };
        self.select_key(node, key, index, component);
        true
    }

    /// True when a key is part of the current selection, including a single
    /// active key selected by click instead of marquee.
    pub fn is_key_selected(&self, node: NodeId, key: &str, index: usize, component: usize) -> bool {
        if self.selected_keys.iter().any(|sel| {
            sel.node == node && sel.key == key && sel.index == index && sel.component == component
        }) {
            return true;
        }
        self.selected.as_ref().is_some_and(|(n, k)| {
            *n == node && k == key && component == self.active_component && self.active_key == Some(index)
        })
    }

    /// Clear the selected key after a node change or key deletion.
    pub fn clear_selected_key(&mut self) {
        self.selected = None;
        self.active_key = None;
        self.active_component = 0;
        self.selected_keys.clear();
        self.marquee_start = None;
        self.marquee_rect = None;
        self.handle = None;
    }

    /// Value range used to map scalar channels to plot y. F-to-frame stores a
    /// shared range in `value_view`; otherwise each channel keeps its own
    /// automatic range from its limits and key values.
    pub fn curve_value_range(&self, param: &Param, component: usize) -> (f32, f32) {
        self.value_view
            .unwrap_or_else(|| value_range(param, component))
    }

    /// Zoom and scroll the Curve Editor so the selected keys fill the plot in
    /// both time and value. Returns how many keys were used; zero means there
    /// was nothing to frame.
    pub fn frame_selected_keys(&mut self, project: &Project, plot: Rect) -> usize {
        let samples = self.selected_key_samples(project);
        if samples.is_empty() {
            self.value_view = None;
            return 0;
        }

        let frames: Vec<f32> = samples.iter().map(|(frame, _)| *frame).collect();
        let min_f = frames.iter().copied().fold(f32::INFINITY, f32::min);
        let max_f = frames.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let (scroll, zoom) = framed_time_view(min_f, max_f, plot.width());
        self.scroll = scroll;
        self.zoom = zoom;

        let values: Vec<f32> = samples
            .iter()
            .flat_map(|(_, values)| values.iter().copied())
            .collect();
        self.value_view = Some(framed_value_range(&values));
        samples.len()
    }

    /// Frames and scalar values of the keys currently considered selected.
    /// Falls back to the active key and then to every key in the project,
    /// matching the existing horizontal framing behaviour.
    fn selected_key_samples(&self, project: &Project) -> Vec<(f32, Vec<f32>)> {
        let mut samples = Vec::new();
        for sel in &self.selected_keys {
            if let Some(sample) = key_sample(
                project,
                sel.node,
                &sel.key,
                sel.index,
                sel.component,
            ) {
                samples.push(sample);
            }
        }
        if samples.is_empty() {
            if let (Some((node, key)), Some(index)) = (&self.selected, self.active_key) {
                if let Some(sample) = key_sample(
                    project,
                    *node,
                    key,
                    index,
                    self.active_component,
                ) {
                    samples.push(sample);
                }
            }
        }
        if samples.is_empty() {
            for node in &project.graph.nodes {
                for param in &node.params {
                    for (index, key) in param.keys.iter().enumerate() {
                        for component in 0..key.value.component_count().max(1) {
                            if let Some(sample) =
                                key_sample(project, node.id, &param.key, index, component)
                            {
                                samples.push(sample);
                            }
                        }
                    }
                }
            }
        }
        samples
    }
}

/// One editable channel shown in the dope sheet / curve editor.
#[derive(Clone, Debug)]
struct Channel {
    node: NodeId,
    node_name: String,
    key: String,
    label: String,
    color: Color32,
    component: usize,
}

/// Curve-editor graph paper, kept at half the previous green intensity so the
/// curves and keys stay the focus.
const CURVE_GRID_MINOR: Color32 = Color32::from_rgb(17, 39, 22);
const CURVE_GRID_MAJOR: Color32 = Color32::from_rgb(24, 54, 29);

const CHANNEL_COLORS: [Color32; 6] = [
    theme::ANIM_KEY,
    Color32::from_rgb(240, 160, 110),
    Color32::from_rgb(150, 220, 140),
    Color32::from_rgb(226, 130, 190),
    Color32::from_rgb(220, 210, 120),
    Color32::from_rgb(160, 160, 230),
];

/// Axis colours are fixed in the animation editors: X is pure red, Y is pure
/// green and Z is pure blue. Parameters without an axis keep the legacy palette.
const AXIS_X_COLOR: Color32 = Color32::from_rgb(255, 0, 0);
const AXIS_Y_COLOR: Color32 = Color32::from_rgb(0, 255, 0);
const AXIS_Z_COLOR: Color32 = Color32::from_rgb(0, 0, 255);

/// Read an axis from a parameter name such as `translate_y`, `Scale Z` or
/// `X Scale`. A bare trailing letter is not enough: `mix` and `size` must not
/// become X channels. Discrete parameters are deliberately excluded.
fn named_axis(name: &str) -> Option<usize> {
    let axis = |token: &str| match token {
        "x" => Some(1),
        "y" => Some(2),
        "z" => Some(3),
        _ => None,
    };
    let lower = name.trim().to_ascii_lowercase();
    if let Some(found) = axis(&lower) {
        return Some(found);
    }
    let separator = |c: char| matches!(c, '_' | '.' | ' ');
    if let Some((_, tail)) = lower.rsplit_once(separator) {
        if let Some(found) = axis(tail) {
            return Some(found);
        }
    }
    if let Some((head, _)) = lower.split_once(separator) {
        if let Some(found) = axis(head) {
            return Some(found);
        }
    }
    None
}

/// Logical axis of one curve: 1=X/R, 2=Y/G, 3=Z/B, 4=A, 0=no axis.
/// Compound values use their component index; scalar values cannot, because
/// `component_axis(0)` would label every scalar as X. Their axis comes from
/// the parameter name instead.
fn channel_axis(param: &Param, component: usize) -> usize {
    match &param.value {
        Value::Float(_) | Value::Int(_) => named_axis(&param.key)
            .or_else(|| named_axis(&param.label))
            .unwrap_or(0),
        Value::Bool(_) | Value::Enum(_) | Value::Text(_) => 0,
        _ => param.value.component_axis(component),
    }
}

fn channel_color(param: &Param, component: usize) -> Color32 {
    match channel_axis(param, component) {
        1 => AXIS_X_COLOR,
        2 => AXIS_Y_COLOR,
        3 => AXIS_Z_COLOR,
        _ => CHANNEL_COLORS[component % CHANNEL_COLORS.len()],
    }
}

/// Decimal places in the key-value editor. Stored values stay f32.
const KEY_VALUE_DECIMALS: usize = 4;

/// Expand the selected node's animatable params into channels. When nothing
/// is selected, show every parameter that already has keys. Point parameters
/// contribute one X/Y/Feather channel for each mask vertex.
fn channels(project: &Project, filter: Option<usize>) -> Vec<Channel> {
    let mut out = Vec::new();
    let selected = project.selected;
    for node in &project.graph.nodes {
        for param in &node.params {
            let relevant = match selected {
                Some(id) => node.id == id,
                None => param.is_animated(),
            };
            if !relevant {
                continue;
            }
            let components = param.value.component_count().max(1);
            for c in 0..components {
                let axis = channel_axis(param, c);
                if filter.map(|f| f != 0 && f != axis).unwrap_or(false) {
                    continue;
                }
                let label = if matches!(param.value, Value::Points(_)) {
                    format!("{} {}", param.label, param.value.component_name(c))
                } else if components > 1 {
                    format!("{} · {}", param.label, param.value.component_name(c))
                } else {
                    param.label.clone()
                };
                out.push(Channel {
                    node: node.id,
                    node_name: node.name.clone(),
                    key: param.key.clone(),
                    label,
                    color: channel_color(param, c),
                    component: c,
                });
            }
        }
    }
    out
}

/// Nodes offered by the animation editor's node column. Every node is listed
/// because every parameter is keyable, including file paths and output fps.
#[derive(Clone, Debug)]
struct NodeEntry {
    id: NodeId,
    name: String,
    animated: bool,
}

fn animatable_nodes(project: &Project) -> Vec<NodeEntry> {
    project
        .graph
        .nodes
        .iter()
        .map(|n| NodeEntry {
            id: n.id,
            name: n.name.clone(),
            animated: n.params.iter().any(|p| p.is_animated()),
        })
        .collect()
}

/// A row in the editor body. Dope sheets interleave clip bars with channels;
/// curve editors show a hierarchy of node headers and channels.
#[derive(Clone, Debug)]
enum Row {
    Clip(NodeId, String),
    NodeHeader(NodeId, String),
    Channel(Channel),
}

/// Draw the node picker beside the channel list. Returns the node that was
/// clicked, if any; the caller owns the selection change.
fn draw_node_column(
    ui: &mut egui::Ui,
    st: &mut AnimState,
    nodes: &[NodeEntry],
    selected: Option<NodeId>,
    rect: Rect,
    ruler_h: f32,
) -> Option<NodeId> {
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, Color32::from_rgb(40, 40, 40));
    p.line_segment(
        [rect.right_top(), rect.right_bottom()],
        Stroke::new(1.0_f32, Color32::from_rgb(70, 70, 70)),
    );
    p.text(
        rect.left_top() + Vec2::new(6.0, 11.0),
        egui::Align2::LEFT_CENTER,
        "NODES",
        FontId::proportional(theme::scaled(8.5)),
        theme::TEXT_FAINT,
    );

    let list_top = rect.top() + ruler_h;
    let row_h = 20.0;
    let visible = ((rect.bottom() - list_top) / row_h).floor().max(0.0) as usize;
    st.node_scroll = st.node_scroll.max(0.0);
    let max_scroll = nodes.len().saturating_sub(visible) as f32 * row_h;
    st.node_scroll = st.node_scroll.min(max_scroll);
    let pointer = ui.input(|i| i.pointer.hover_pos());
    if pointer.map(|q| rect.contains(q)).unwrap_or(false) {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        if dy.abs() > 0.0 {
            st.node_scroll = crate::util::clamp_f32(st.node_scroll - dy, 0.0, max_scroll);
        }
    }

    if nodes.is_empty() {
        let empty = Rect::from_min_size(
            Pos2::new(rect.left(), list_top),
            Vec2::new(rect.width(), 60.0),
        );
        p.text(
            empty.center(),
            egui::Align2::CENTER_CENTER,
            "No nodes",
            FontId::proportional(theme::scaled(9.0)),
            theme::TEXT_FAINT,
        );
    }

    let mut clicked = None;
    for (i, node) in nodes.iter().enumerate() {
        let y = list_top + i as f32 * row_h - st.node_scroll;
        if y + row_h < list_top || y > rect.bottom() {
            continue;
        }
        let row = Rect::from_min_size(
            Pos2::new(rect.left(), y),
            Vec2::new(rect.width(), row_h),
        );
        let resp = ui.interact(row, ui.id().with(("animenode", node.id)), Sense::click());
        let active = selected == Some(node.id);
        let bg = if active {
            Color32::from_rgba_unmultiplied(92, 150, 214, 52)
        } else if resp.hovered() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 18)
        } else if i % 2 == 0 {
            Color32::from_rgb(44, 44, 44)
        } else {
            Color32::from_rgb(48, 48, 48)
        };
        p.rect_filled(row, 0.0, bg);
        if active {
            p.rect_filled(
                Rect::from_min_size(row.min, Vec2::new(2.0, row_h)),
                0.0,
                theme::ACCENT,
            );
        }
        p.text(
            Pos2::new(row.left() + 6.0, row.center().y),
            egui::Align2::LEFT_CENTER,
            &node.name,
            FontId::proportional(theme::scaled(9.0)),
            if active { theme::TEXT } else { theme::TEXT_DIM },
        );
        if node.animated {
            p.circle_filled(
                Pos2::new(row.right() - 7.0, row.center().y),
                2.5_f32,
                CHANNEL_COLORS[0],
            );
        }
        if resp.clicked() {
            clicked = Some(node.id);
        }
    }
    clicked
}

fn param_mut<'a>(graph: &'a mut Graph, ch: &Channel) -> Option<&'a mut Param> {
    graph.node_mut(ch.node)?.param_mut(&ch.key)
}

fn param_ref<'a>(graph: &'a Graph, ch: &Channel) -> Option<&'a Param> {
    graph.node(ch.node)?.param(&ch.key)
}

/// Mapping between frame numbers and screen x.
struct FrameMap {
    left: f32,
    zoom: f32,
    scroll: f32,
}
impl FrameMap {
    fn x(&self, frame: f32) -> f32 {
        self.left + (frame - self.scroll) * self.zoom
    }
    fn frame(&self, x: f32) -> f32 {
        self.scroll + (x - self.left) / self.zoom
    }
}

/// Time zoom about the pixel under the cursor, using the same wheel factor as
/// the Viewer and Node Graph. Returns `(zoom, scroll)` with the frame under the
/// cursor unchanged.
fn zoom_time_at(map: &FrameMap, cursor_x: f32, raw_y: f32) -> (f32, f32) {
    let old = map.zoom.max(1.0);
    let factor = (1.0 + raw_y * 0.0015).max(0.1);
    let new = (old * factor).clamp(1.0, MAX_TIME_ZOOM);
    let frame = map.frame(cursor_x);
    (new, frame - (cursor_x - map.left) / new)
}

/// Horizontal view for F-to-frame: the selected key span nearly fills the
/// plot, even when the keys are one or two frames apart.
fn framed_time_view(min_frame: f32, max_frame: f32, plot_width: f32) -> (f32, f32) {
    let span = (max_frame - min_frame).max(0.0);
    let margin = (span * 0.02).clamp(0.05, 2.0);
    let zoom = (plot_width.max(80.0) / (span + margin * 2.0)).clamp(1.0, MAX_TIME_ZOOM);
    (min_frame - margin, zoom)
}

fn nearest_key(param: &Param, map: &FrameMap, x: f32, tol: f32) -> Option<usize> {
    param
        .keys
        .iter()
        .enumerate()
        .filter(|(_, k)| (map.x(k.frame) - x).abs() <= tol)
        .min_by(|(_, a), (_, b)| {
            (map.x(a.frame) - x)
                .abs()
                .partial_cmp(&(map.x(b.frame) - x).abs())
                .unwrap()
        })
        .map(|(i, _)| i)
}

/// Vertical mapping for the graph editor's full-height plot.
fn value_to_y(v: f32, vmin: f32, vmax: f32, top: f32, height: f32) -> f32 {
    let t = ((v - vmin) / (vmax - vmin).max(1e-6)).clamp(0.0, 1.0);
    top + 6.0 + (height - 12.0).max(1.0) * (1.0 - t)
}

fn y_to_value(py: f32, top: f32, height: f32, vmin: f32, vmax: f32) -> f32 {
    let t = ((top + 6.0 + (height - 12.0).max(1.0) - py) / (height - 12.0).max(1.0)).clamp(0.0, 1.0);
    vmin + t * (vmax - vmin)
}

/// Value range used by the plot for one scalar channel. Point channels use
/// their normalised coordinate space (0..1, feather 0..0.5).
fn value_range(param: &Param, component: usize) -> (f32, f32) {
    let points = matches!(param.value, Value::Points(_));
    let (mut lo, mut hi) = if points {
        if component % 3 == 2 {
            (0.0, 0.5)
        } else {
            (0.0, 1.0)
        }
    } else {
        (param.min, param.max)
    };
    if !points && (!lo.is_finite() || !hi.is_finite() || (hi - lo) < 1e-4 || (hi - lo) > 1e5) {
        // Unbounded parameters store the finite f32 limits as a sentinel. Use
        // the current value as the graph centre instead of trying to draw the
        // entire float domain, and keep the arithmetic inside f32's range.
        let center = param.value.component(component);
        let half = 1.0f32.max(center.abs().min(f32::MAX / 4.0) * 0.25);
        lo = (center - half).max(f32::MIN);
        hi = (center + half).min(f32::MAX);
    }
    for k in &param.keys {
        let v = k.value.component(component);
        if v.is_finite() {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    // Bezier control points can sit past either key value. Include their
    // extremes in the automatic range so an overshoot is drawn instead of
    // being flattened against the top or bottom of the plot.
    for pair in param.keys.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if a.interp != Interp::Bezier {
            continue;
        }
        let av = a.value.component(component);
        let bv = b.value.component(component);
        for t in [a.out()[1], b.incoming()[1]] {
            if t.is_finite() {
                let v = av + (bv - av) * t;
                if v.is_finite() {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
        }
    }
    let v = param.value.component(component);
    if v.is_finite() {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    if (hi - lo).abs() < 1e-5 {
        hi = lo + 1.0;
    }
    let pad = (hi - lo) * 0.08 + 0.001;
    (lo - pad, hi + pad)
}

/// Frame and scalar values used by one key when it participates in F-framing.
/// Bezier handles are included so an overshoot is not clipped by the new view.
fn key_sample(
    project: &Project,
    node: NodeId,
    key: &str,
    index: usize,
    component: usize,
) -> Option<(f32, Vec<f32>)> {
    let param = project.graph.node(node)?.param(key)?;
    let frame = param.keys.get(index)?.frame;
    if !frame.is_finite() {
        return None;
    }
    let mut values = Vec::new();
    let mut push = |v: f32| {
        if v.is_finite() {
            values.push(v);
        }
    };
    let current = param.keys.get(index)?;
    let v = current.value.component(component);
    push(v);
    if current.interp == Interp::Bezier {
        if let Some(next) = param.keys.get(index + 1) {
            push(key_v_mix(v, next.value.component(component), current.out()[1]));
        }
    }
    // The incoming handle belongs to this key but controls the segment from
    // the previous key. It only matters when that previous segment is Bezier.
    if index > 0 {
        let prev = &param.keys[index - 1];
        if prev.interp == Interp::Bezier {
            push(key_v_mix(prev.value.component(component), v, current.incoming()[1]));
        }
    }
    if values.is_empty() {
        None
    } else {
        Some((frame, values))
    }
}

/// Turn a set of framed values into a padded, non-degenerate vertical range.
fn framed_value_range(values: &[f32]) -> (f32, f32) {
    let min = values.iter().copied().fold(f32::INFINITY, f32::min);
    let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if !min.is_finite() || !max.is_finite() {
        return (0.0, 1.0);
    }
    // Do the padding in f64 so framing extreme but finite float keys cannot
    // overflow into infinity and break the value mapping.
    let lo = f64::from(min);
    let hi = f64::from(max);
    let span = hi - lo;
    let (lo, hi) = if span < 1e-5 {
        let half = f64::from((min.abs() * 0.1).max(0.5));
        (lo - half, hi + half)
    } else {
        let pad = (span * 0.08 + 0.001).min(f64::from(f32::MAX / 4.0));
        (lo - pad, hi + pad)
    };
    (
        lo.max(f64::from(f32::MIN)) as f32,
        hi.min(f64::from(f32::MAX)) as f32,
    )
}

/// Collect every curve key whose marker intersects the marquee rectangle.
/// A small hit box keeps thin diagonals and nearly overlapping keys grab-able.
fn keys_in_marquee(
    project: &Project,
    channels: &[Channel],
    map: &FrameMap,
    plot: Rect,
    marquee: Rect,
    value_view: Option<(f32, f32)>,
) -> Vec<AnimKeyRef> {
    let mut out = Vec::new();
    for ch in channels {
        let Some(param) = param_ref(&project.graph, ch) else {
            continue;
        };
        let (lo, hi) = value_view.unwrap_or_else(|| value_range(param, ch.component));
        for (index, key) in param.keys.iter().enumerate() {
            let x = map.x(key.frame);
            let y = value_to_y(
                key.value.component(ch.component),
                lo,
                hi,
                plot.top(),
                plot.height(),
            );
            let hit = Rect::from_center_size(Pos2::new(x, y), Vec2::splat(12.0));
            if marquee.intersects(hit) {
                out.push(AnimKeyRef {
                    node: ch.node,
                    key: ch.key.clone(),
                    index,
                    component: ch.component,
                });
            }
        }
    }
    out
}

/// Draw the frame ruler and return the interaction rect.
fn draw_ruler(
    ui: &mut egui::Ui,
    rect: Rect,
    fmt: &Format,
    current: i32,
    map: &FrameMap,
    id: egui::Id,
) -> Option<i32> {
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, Color32::from_rgb(36, 36, 36));
    let end = map.frame(rect.right());
    let step = if map.zoom >= 8.0 {
        1
    } else if map.zoom >= 3.0 {
        5
    } else {
        10
    };
    let first = (map.scroll / step as f32).ceil() as i32;
    for f in first.. {
        let fv = f as f32;
        if fv > end {
            break;
        }
        let x = map.x(fv);
        if x < rect.left() || x > rect.right() {
            continue;
        }
        let major = f % (step * 5) == 0;
        let shade = if major { 128 } else { 76 };
        p.line_segment(
            [
                Pos2::new(x, rect.bottom() - if major { 8.0 } else { 4.0 }),
                Pos2::new(x, rect.bottom()),
            ],
            Stroke::new(1.0_f32, Color32::from_rgb(shade, shade, 80)),
        );
        if major {
            p.text(
                Pos2::new(x + 2.0, rect.top() + 2.0),
                egui::Align2::LEFT_TOP,
                format!("{}", f),
                FontId::proportional(theme::scaled(8.0)),
                theme::TEXT_FAINT,
            );
        }
    }
    let x = map.x(current as f32);
    p.line_segment(
        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
        Stroke::new(1.5_f32, theme::ACCENT),
    );
    p.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(x - 4.0, rect.bottom()),
            Pos2::new(x + 4.0, rect.bottom()),
            Pos2::new(x, rect.bottom() - 6.0),
        ],
        theme::ACCENT,
        Stroke::NONE,
    ));

    let resp = ui.interact(rect, id, Sense::click_and_drag());
    if resp.clicked() || resp.dragged() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let f = map.frame(pos.x).round() as i32;
            return Some(f.clamp(fmt.start, fmt.end));
        }
    }
    None
}

/// Dope-sheet keys are tall, narrow bars so they remain easy to grab.
fn draw_dope_key(p: &egui::Painter, x: f32, y: f32, color: Color32, selected: bool) {
    let r = Rect::from_center_size(Pos2::new(x, y), Vec2::new(9.0, 15.0));
    p.rect_filled(r, 1.0, if selected { Color32::WHITE } else { color });
    p.rect_stroke(
        r,
        1.0,
        Stroke::new(
            1.5_f32,
            if selected {
                color
            } else {
                Color32::from_rgb(24, 24, 24)
            },
        ),
    );
}

/// Curve keys are square markers, centred on the exact key time and value.
fn draw_curve_key(p: &egui::Painter, x: f32, y: f32, color: Color32, selected: bool) {
    let r = Rect::from_center_size(Pos2::new(x, y), Vec2::new(10.0, 10.0));
    p.rect_filled(r, 0.0, if selected { Color32::WHITE } else { color });
    p.rect_stroke(
        r,
        0.0,
        Stroke::new(
            1.5_f32,
            if selected {
                Color32::from_rgb(255, 170, 40)
            } else {
                Color32::from_rgb(18, 18, 18)
            },
        ),
    );
}

fn draw_handle(p: &egui::Painter, pos: Pos2, color: Color32, selected: bool) {
    p.circle_filled(pos, 3.5, if selected { Color32::WHITE } else { color });
    p.circle_stroke(
        pos,
        3.5,
        Stroke::new(1.0_f32, Color32::from_rgb(24, 24, 24)),
    );
}

/// Replace one key's value without touching its interpolation or Bezier
/// handles. Shared by the Dope Sheet and Curve Editor key menus.
fn replace_key_value(p: &mut Param, index: usize, value: Value) -> bool {
    match p.keys.get_mut(index) {
        Some(key) if key.value != value => {
            key.value = value;
            true
        }
        _ => false,
    }
}

fn set_key_component(p: &mut Param, index: usize, component: usize, v: f32) -> bool {
    match p.keys.get_mut(index) {
        Some(key) => {
            let value = key.value.with_component(component, v);
            if value == key.value {
                false
            } else {
                key.value = value;
                true
            }
        }
        None => false,
    }
}

/// Exact value editor shown in the right-click menu of a keyed channel. The
/// normal parameter row always edits the playhead value; this edits the keyed
/// value on its own frame, preserving interpolation and Bezier handles.
fn show_key_value_editor(
    ui: &mut egui::Ui,
    node_id: NodeId,
    p: &mut Param,
    ki: usize,
    component: usize,
    changed: &mut bool,
) {
    let component = component.min(p.value.component_count().saturating_sub(1));
    let component_name = p.value.component_name(component);
    let (min, max, step) = (p.min, p.max, p.step);
    let numeric_range = p.has_bounded_range();
    let Some(current) = p.keys.get(ki).map(|key| key.value.clone()) else {
        return;
    };
    let frame = p.keys[ki].frame.round() as i32;
    let options = p.options.clone();

    ui.label(
        RichText::new(format!("Value · {}", component_name))
            .size(theme::scaled(9.0))
            .strong()
            .color(theme::TEXT_FAINT),
    );
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new(format!("frame {}", frame))
                .size(theme::scaled(9.0))
                .color(theme::ANIM_KEY),
        );
        let new_value = match &current {
            Value::Text(text) => {
                let mut edit = text.clone();
                if ui
                    .add_sized([150.0, 18.0], egui::TextEdit::singleline(&mut edit))
                    .changed()
                    && &edit != text
                {
                    Some(Value::Text(edit))
                } else {
                    None
                }
            }
            Value::Bool(flag) => {
                let mut value = *flag;
                let label = value.to_string();
                if ui.checkbox(&mut value, label).changed() {
                    Some(Value::Bool(value))
                } else {
                    None
                }
            }
            Value::Enum(selected) => {
                let current = *selected;
                let mut value = current;
                egui::ComboBox::from_id_salt((node_id, p.key.as_str(), ki, component))
                    .selected_text(
                        options
                            .get(current)
                            .cloned()
                            .unwrap_or_else(|| current.to_string()),
                    )
                    .show_ui(ui, |ui| {
                        for (i, option) in options.iter().enumerate() {
                            if ui.selectable_label(value == i, option).clicked() {
                                value = i;
                            }
                        }
                    });
                if value != current {
                    Some(Value::Enum(value))
                } else {
                    None
                }
            }
            value => {
                let mut v = value.component(component);
                let mut drag = egui::DragValue::new(&mut v)
                    .speed(step.max(0.0005))
                    .min_decimals(KEY_VALUE_DECIMALS)
                    .max_decimals(KEY_VALUE_DECIMALS);
                if numeric_range {
                    drag = drag.range(min..=max);
                }
                if ui.add_sized([100.0, 18.0], drag).changed() {
                    *changed |= set_key_component(p, ki, component, v);
                }
                None
            }
        };
        if let Some(value) = new_value {
            *changed |= replace_key_value(p, ki, value);
        }
    });
}

#[derive(Clone, Copy, Debug)]
enum MenuAction {
    Interp(Interp, Option<usize>),
    Repeat(Repeat),
    Remove(Option<usize>),
    Clear,
}

/// Shared right-click menu for a channel row. `active` is the selected key
/// index, or `None` to apply interpolation changes to every key.
fn key_context_menu(
    resp: egui::Response,
    project: &mut Project,
    ch: &Channel,
    st: &mut AnimState,
    active: Option<usize>,
) -> bool {
    let mut changed = false;
    let mut action: Option<MenuAction> = None;
    let key_count = param_ref(&project.graph, ch).map(|pa| pa.keys.len()).unwrap_or(0);
    let animated = param_ref(&project.graph, ch)
        .map(|pa| pa.is_animated())
        .unwrap_or(false);
    let active = active.filter(|&i| i < key_count);
    if resp.secondary_clicked() {
        if let Some(i) = active {
            st.select_key(ch.node, ch.key.clone(), Some(i), ch.component);
        }
    }

    resp.context_menu(|ui| {
        if !animated {
            ui.label(
                RichText::new("No keys on this channel")
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_FAINT),
            );
            return;
        }
        if let Some(i) = active {
            if let Some(pa) = param_mut(&mut project.graph, ch) {
                show_key_value_editor(ui, ch.node, pa, i, ch.component, &mut changed);
            }
        }
        ui.separator();
        ui.label(
            RichText::new(if active.is_some() {
                "Interpolation for selected key"
            } else {
                "Interpolation for all keys"
            })
            .size(theme::scaled(9.0))
            .color(theme::TEXT_FAINT),
        );
        for interp in Interp::ALL {
            if ui.small_button(interp.label()).clicked() {
                action = Some(MenuAction::Interp(interp, active));
                ui.close_menu();
            }
        }
        ui.separator();
        ui.label(
            RichText::new("Repeat before and after key range")
                .size(theme::scaled(9.0))
                .color(theme::TEXT_FAINT),
        );
        for mode in Repeat::ALL {
            let caption = match mode {
                Repeat::Hold => "Hold",
                Repeat::Cycle => "Loop / Cycle",
                Repeat::PingPong => "Ping-Pong",
            };
            if ui.small_button(caption).clicked() {
                action = Some(MenuAction::Repeat(mode));
                ui.close_menu();
            }
        }
        ui.separator();
        if active.is_some() && ui.small_button("Remove key").clicked() {
            action = Some(MenuAction::Remove(active));
            ui.close_menu();
        }
        if ui
            .small_button("Remove all keys on this channel")
            .clicked()
        {
            action = Some(MenuAction::Clear);
            ui.close_menu();
        }
    });

    if let Some(action) = action {
        if let Some(pa) = param_mut(&mut project.graph, ch) {
            match action {
                MenuAction::Interp(interp, None) => {
                    for k in &mut pa.keys {
                        if interp == Interp::Bezier {
                            k.make_horizontal_bezier();
                        } else {
                            k.interp = interp;
                        }
                    }
                }
                MenuAction::Interp(interp, Some(i)) => {
                    if let Some(k) = pa.keys.get_mut(i) {
                        if interp == Interp::Bezier {
                            k.make_horizontal_bezier();
                        } else {
                            k.interp = interp;
                        }
                    }
                }
                MenuAction::Repeat(mode) => pa.set_repeat(mode),
                MenuAction::Remove(Some(i)) => {
                    if i < pa.keys.len() {
                        pa.keys.remove(i);
                        st.clear_selected_key();
                    }
                }
                MenuAction::Remove(None) => {}
                MenuAction::Clear => {
                    pa.clear_keys();
                    st.clear_selected_key();
                }
            }
            changed = true;
        }
    }
    changed
}

/// Inclusive timeline range occupied by a FileIn image sequence. This is the
/// source of truth for its dope-sheet bar; keyframes can extend the bar but
/// must never shorten the loaded footage.
fn sequence_clip_range(node: &Node) -> Option<(i32, i32)> {
    if node.kind != NodeKind::FileIn || !node.b("sequence") {
        return None;
    }
    let start = node.i("seq_start");
    let first = node.i("seq_first");
    let last = node.i("seq_last").max(first);
    let step = node.i("seq_step").max(1);
    let span = last.saturating_sub(first).saturating_div(step);
    Some((start, start.saturating_add(span)))
}

/// Lazily initialise a node's clip bar from its sequence range and key extents.
fn ensure_range(st: &mut AnimState, project: &Project, id: NodeId, fmt: &Format) -> (i32, i32) {
    if let Some(range) = st.ranges.get(&id) {
        return *range;
    }
    let (mut lo, mut hi) = (i32::MAX, i32::MIN);
    if let Some(node) = project.graph.node(id) {
        if let Some((start, end)) = sequence_clip_range(node) {
            lo = lo.min(start);
            hi = hi.max(end);
        }
        for param in &node.params {
            for key in &param.keys {
                let f = key.frame.round() as i32;
                lo = lo.min(f);
                hi = hi.max(f);
            }
        }
    }
    let range = if lo <= hi {
        (lo, hi)
    } else {
        (fmt.start, (fmt.start + 30).min(fmt.end).max(fmt.start + 1))
    };
    st.ranges.insert(id, range);
    range
}

fn shift_node_keys(graph: &mut Graph, id: NodeId, delta: i32) {
    let Some(node) = graph.node_mut(id) else { return };
    for param in &mut node.params {
        for key in &mut param.keys {
            key.frame += delta as f32;
        }
        param.keys.sort_by(|a, b| a.frame.partial_cmp(&b.frame).unwrap());
    }
}

fn trim_node_keys(graph: &mut Graph, id: NodeId, in_frame: i32, out_frame: i32, zone: ClipZone) {
    let Some(node) = graph.node_mut(id) else { return };
    for param in &mut node.params {
        for key in &mut param.keys {
            match zone {
                ClipZone::In => {
                    if key.frame < in_frame as f32 {
                        key.frame = in_frame as f32;
                    }
                }
                ClipZone::Out => {
                    if key.frame > out_frame as f32 {
                        key.frame = out_frame as f32;
                    }
                }
                ClipZone::Body => {}
            }
        }
        param.keys.sort_by(|a, b| a.frame.partial_cmp(&b.frame).unwrap());
    }
}

/// A FileIn clip bar is derived from its sequence parameters, so dragging it
/// must retime the footage too. Without this the dope sheet would suggest a
/// move the renderer never performs: the bar shifts while `seq_start` and the
/// first/last file numbers stay put.
fn retime_sequence_clip(graph: &mut Graph, id: NodeId, zone: ClipZone, applied: i32, new_in: i32) {
    let Some(node) = graph.node_mut(id) else { return };
    if node.kind != NodeKind::FileIn || !node.b("sequence") {
        return;
    }
    let step = node.i("seq_step").max(1);
    let shift = applied.saturating_mul(step);
    let first = node.i("seq_first");
    let last = node.i("seq_last").max(first);
    let updates: Vec<(&'static str, Value)> = match zone {
        ClipZone::Body => vec![(
            "seq_start",
            Value::Int(node.i("seq_start").saturating_add(applied)),
        )],
        // Trimming the in point drops leading files and re-anchors the
        // sequence to the bar's new start, so the visible image does not jump.
        ClipZone::In => vec![
            (
                "seq_first",
                Value::Int(first.saturating_add(shift).min(last)),
            ),
            ("seq_start", Value::Int(new_in)),
        ],
        ClipZone::Out => vec![(
            "seq_last",
            Value::Int(last.saturating_add(shift).max(first)),
        )],
    };
    for (key, value) in updates {
        if let Some(param) = node.param_mut(key) {
            param.value = value;
        }
    }
}

/// Apply an incremental dope-bar drag. Edges trim keys outside the new range;
/// the body slips every key by the same amount.
fn apply_clip_drag(
    st: &mut AnimState,
    project: &mut Project,
    fmt: &Format,
    id: NodeId,
    zone: ClipZone,
    delta: i32,
) -> bool {
    if delta == 0 {
        return false;
    }
    let Some((old_in, old_out)) = st.ranges.get(&id).copied() else {
        return false;
    };
    let (new_in, new_out, applied) = match zone {
        ClipZone::Body => {
            let width = old_out - old_in;
            let max_start = (fmt.end - width).max(fmt.start);
            let ni = crate::util::clamp_i32(old_in + delta, fmt.start, max_start);
            (ni, ni + width, ni - old_in)
        }
        ClipZone::In => {
            let ni = crate::util::clamp_i32(old_in + delta, fmt.start, old_out - 1);
            (ni, old_out, ni - old_in)
        }
        ClipZone::Out => {
            let no = crate::util::clamp_i32(
                old_out + delta,
                old_in + 1,
                fmt.end.max(fmt.start + 1),
            );
            (old_in, no, no - old_out)
        }
    };
    if applied == 0 {
        return false;
    }
    retime_sequence_clip(&mut project.graph, id, zone, applied, new_in);
    match zone {
        ClipZone::Body => shift_node_keys(&mut project.graph, id, applied),
        _ => trim_node_keys(&mut project.graph, id, new_in, new_out, zone),
    }
    st.ranges.insert(id, (new_in, new_out));
    true
}

fn focus_key(project: &mut Project, st: &mut AnimState, target: (NodeId, String, i32)) -> bool {
    let (node, key, frame) = target;
    let index = project
        .graph
        .node(node)
        .and_then(|n| n.param(&key))
        .and_then(|p| p.keys.iter().position(|k| (k.frame - frame as f32).abs() < 0.5));
    let component = project
        .graph
        .node(node)
        .and_then(|n| n.param(&key))
        .map(|p| st.active_component.min(p.value.component_count().saturating_sub(1)))
        .unwrap_or(0);
    let before = project.current_frame;
    project.current_frame = frame;
    st.select_key(node, key, index, component);
    before != frame
}

/// Main entry point. Returns true if the project changed.
pub fn show(ui: &mut egui::Ui, project: &mut Project, st: &mut AnimState) -> bool {
    let mut changed = false;
    let fmt = project.format.clone();
    if st.tab == AnimTab::Dope {
        st.marquee_start = None;
        st.marquee_rect = None;
        // Keep the last Curve Editor geometry: the F shortcut runs before the
        // panels are laid out, so clearing these here would make the first F
        // after switching back to the Curve tab frame against an empty rect.
        // The dope-sheet rect is checked first by the shortcut router, so a
        // stale curve rect cannot steal keys while this tab is visible.
        // The whole panel is the A-key context, not only the key rows.
        st.dope_sheet_rect = ui.clip_rect();
    } else {
        // The whole panel is the F/A-key context, not only the plot area.
        st.dope_sheet_rect = Rect::NOTHING;
        st.curve_editor_rect = ui.clip_rect();
    }

    // ---- toolbar -------------------------------------------------------
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.label(
            RichText::new("ANIMATION")
                .size(theme::scaled(9.0))
                .strong()
                .color(theme::TEXT_FAINT),
        );
        ui.label(
            RichText::new("Ch")
                .size(theme::scaled(9.0))
                .color(theme::TEXT_FAINT),
        );
        for (index, caption) in [(None, "All"), (Some(1), "X/R"), (Some(2), "Y/G"), (Some(3), "Z/B"), (Some(4), "A")] {
            if ui
                .selectable_label(st.component_filter == index, caption)
                .on_hover_text(if index == Some(3) {
                    "Z / Blue channel — includes mask point feather"
                } else {
                    "Show only this scalar channel"
                })
                .clicked()
            {
                st.component_filter = index;
            }
        }
        ui.separator();
        if ui.small_button("−").on_hover_text("Zoom out").clicked() {
            st.zoom = (st.zoom / 1.5).max(1.0);
        }
        ui.label(
            RichText::new(format!("{} px/f", st.zoom.round()))
                .size(theme::scaled(9.0))
                .color(theme::TEXT_FAINT),
        );
        if ui.small_button("+").on_hover_text("Zoom in").clicked() {
            st.zoom = (st.zoom * 1.5).min(MAX_TIME_ZOOM);
        }
        if ui
            .small_button("Fit")
            .on_hover_text("Fit the frame range and reset value zoom")
            .clicked()
        {
            st.scroll = fmt.start as f32;
            st.value_view = None;
        }
        ui.separator();
        let frame = project.current_frame;
        if ui
            .small_button("◀")
            .on_hover_text("Go to the previous key of the selected channel (Shift+K)")
            .clicked()
        {
            if let Some(target) = st.step_key_frame(project, frame as f32, -1) {
                changed |= focus_key(project, st, target);
            }
        }
        if ui
            .small_button("Key Selected")
            .on_hover_text("Key the current frame on the selected channel only (K)")
            .clicked()
        {
            changed |= st.key_selected_channel(project, frame);
        }
        if ui
            .small_button("▶")
            .on_hover_text("Go to the next key of the selected channel")
            .clicked()
        {
            if let Some(target) = st.step_key_frame(project, frame as f32, 1) {
                changed |= focus_key(project, st, target);
            }
        }
        ui.separator();
        ui.label(
            RichText::new("Time scale")
                .size(theme::scaled(9.0))
                .color(theme::TEXT_FAINT),
        );
        ui.add(
            egui::DragValue::new(&mut st.time_scale)
                .speed(0.05)
                .range(0.05..=10.0)
                .suffix("x"),
        );
        if ui
            .small_button("Apply")
            .on_hover_text("Scale key times of the selected channel around the current frame")
            .clicked()
        {
            let target = st.selected.clone();
            for node in &mut project.graph.nodes {
                if let Some((node_id, _)) = &target {
                    if node.id != *node_id {
                        continue;
                    }
                }
                for param in &mut node.params {
                    if !param.is_animated() {
                        continue;
                    }
                    if let Some((_, param_key)) = &target {
                        if param.key != *param_key {
                            continue;
                        }
                    }
                    param.scale_times(frame as f32, st.time_scale);
                    changed = true;
                }
            }
            st.active_key = None;
            st.active_component = 0;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("frame {}  ·  {} fps", frame, fmt.fps))
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_FAINT),
            );
        });
    });
    ui.separator();

    // ---- layout --------------------------------------------------------
    let mut channels = channels(project, st.component_filter);
    if st.tab == AnimTab::Curve && !st.curve_filter.is_empty() {
        let needle = st.curve_filter.to_lowercase();
        channels.retain(|ch| {
            ch.label.to_lowercase().contains(&needle)
                || ch.node_name.to_lowercase().contains(&needle)
        });
    }
    let nodes = animatable_nodes(project);

    let node_w = 112.0;
    let list_w = 150.0;
    let ruler_h = 22.0;
    let row_h = 20.0;
    let available = ui.available_size_before_wrap();
    let area_top = ui.cursor().min;
    let body_left = area_top.x + node_w;
    let body_w = (available.x - node_w).max(40.0);
    let track_left = body_left + list_w;
    let track_w = (body_w - list_w).max(40.0);
    let mut map = FrameMap {
        left: track_left,
        zoom: st.zoom,
        scroll: st.scroll,
    };

    let ruler_rect = Rect::from_min_size(Pos2::new(body_left, area_top.y), Vec2::new(body_w, ruler_h));
    ui.add_space(ruler_h);
    if let Some(f) = draw_ruler(
        ui,
        ruler_rect,
        &fmt,
        project.current_frame,
        &map,
        ui.id().with("ruler"),
    ) {
        if f != project.current_frame {
            project.current_frame = f;
            changed = true;
        }
    }

    let body_h = (ui.available_height() - 4.0).max(40.0);
    let body_rect = Rect::from_min_size(
        Pos2::new(body_left, area_top.y + ruler_h),
        Vec2::new(body_w, body_h),
    );
    let node_rect = Rect::from_min_size(area_top, Vec2::new(node_w, ruler_h + body_h));
    if let Some(id) = draw_node_column(ui, st, &nodes, project.selected, node_rect, ruler_h) {
        if project.selected != Some(id) {
            project.selected = Some(id);
            st.clear_selected_key();
            st.row_scroll = 0.0;
        }
    }
    ui.add_space(body_h);
    let p = ui.painter_at(body_rect);

    // Build the visible row list for this tab.
    let mut rows: Vec<Row> = Vec::new();
    if st.tab == AnimTab::Dope {
        for node in &nodes {
            let has_channels = channels.iter().any(|c| c.node == node.id);
            if !has_channels
                && Some(node.id) != project.selected
                && !st.ranges.contains_key(&node.id)
            {
                continue;
            }
            rows.push(Row::Clip(node.id, node.name.clone()));
            for ch in channels.iter().filter(|c| c.node == node.id) {
                rows.push(Row::Channel(ch.clone()));
            }
        }
    } else {
        let mut last_node = None;
        for ch in &channels {
            if last_node != Some(ch.node) {
                rows.push(Row::NodeHeader(ch.node, ch.node_name.clone()));
                last_node = Some(ch.node);
            }
            rows.push(Row::Channel(ch.clone()));
        }
        // Filter field in the curve editor's channel column header.
        let filter_rect = Rect::from_min_size(
            Pos2::new(body_rect.left() + 2.0, area_top.y + 2.0),
            Vec2::new(list_w - 4.0, ruler_h - 4.0),
        );
        ui.put(
            filter_rect,
            egui::TextEdit::singleline(&mut st.curve_filter).hint_text("Filter"),
        );
    }

    for row in &rows {
        if let Row::Clip(id, _) = row {
            ensure_range(st, project, *id, &fmt);
        }
    }

    let visible_rows = (body_h / row_h).floor() as usize;
    st.row_scroll = st.row_scroll.max(0.0);
    let max_scroll = (rows.len().saturating_sub(visible_rows)) as f32 * row_h;
    st.row_scroll = st.row_scroll.min(max_scroll);

    // Wheel zooms time about the cursor; middle-drag pans time and rows/value,
    // matching the Viewer and Node Graph navigation conventions.
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let raw_scroll = ui.input(|i| i.raw_scroll_delta);
    let middle_down = ui.input(|i| i.pointer.middle_down());
    let pointer_delta = ui.input(|i| i.pointer.delta());
    if let Some(cursor) = pointer.filter(|p| body_rect.contains(*p)) {
        if raw_scroll.y.abs() > 0.0 {
            let (zoom, scroll) = zoom_time_at(&map, cursor.x, raw_scroll.y);
            st.zoom = zoom;
            st.scroll = scroll;
            map.zoom = zoom;
            map.scroll = scroll;
        } else if raw_scroll.x.abs() > 0.0 {
            st.scroll -= raw_scroll.x / st.zoom;
            map.scroll = st.scroll;
        }
        if middle_down && (pointer_delta.x.abs() > 0.0 || pointer_delta.y.abs() > 0.0) {
            st.scroll -= pointer_delta.x / st.zoom;
            map.scroll = st.scroll;
            if st.tab == AnimTab::Curve && st.value_view.is_some() {
                let (lo, hi) = st.value_view.unwrap();
                let span = hi - lo;
                let delta = pointer_delta.y / body_rect.height().max(1.0) * span;
                st.value_view = Some((lo + delta, hi + delta));
            } else {
                st.row_scroll = crate::util::clamp_f32(
                    st.row_scroll - pointer_delta.y,
                    0.0,
                    max_scroll,
                );
            }
        }
    }

    if rows.is_empty() {
        p.text(
            body_rect.center(),
            egui::Align2::CENTER_CENTER,
            if st.tab == AnimTab::Dope {
                "Select a node on the left or in the graph, then add a key from the inspector."
            } else {
                "No matching channels — clear the filter or select an animated node."
            },
            FontId::proportional(theme::scaled(10.0)),
            theme::TEXT_FAINT,
        );
    }

    if st.tab == AnimTab::Dope {
        changed |= show_dope(
            ui,
            &p,
            project,
            st,
            &rows,
            &map,
            &fmt,
            body_rect,
            list_w,
            track_left,
            track_w,
            row_h,
        );
    } else {
        changed |= show_curve(
            ui,
            &p,
            project,
            st,
            &rows,
            &channels,
            &map,
            &fmt,
            body_rect,
            list_w,
            track_left,
            track_w,
            row_h,
        );
    }
    changed
}

#[allow(clippy::too_many_arguments)]
fn show_dope(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    project: &mut Project,
    st: &mut AnimState,
    rows: &[Row],
    map: &FrameMap,
    fmt: &Format,
    body_rect: Rect,
    list_w: f32,
    track_left: f32,
    _track_w: f32,
    row_h: f32,
) -> bool {
    let mut changed = false;

    // ---- drawing -------------------------------------------------------
    for (ri, row) in rows.iter().enumerate() {
        let y = body_rect.top() + ri as f32 * row_h - st.row_scroll;
        if y + row_h < body_rect.top() || y > body_rect.bottom() {
            continue;
        }
        let row_rect = Rect::from_min_size(
            Pos2::new(body_rect.left(), y),
            Vec2::new(body_rect.width(), row_h),
        );
        let bg = if matches!(row, Row::Clip(..)) {
            Color32::from_rgb(38, 42, 46)
        } else if ri % 2 == 0 {
            Color32::from_rgb(44, 44, 44)
        } else {
            Color32::from_rgb(48, 48, 48)
        };
        p.rect_filled(row_rect, 0.0, bg);

        match row {
            Row::Clip(id, name) => {
                let range = st.ranges.get(id).copied().unwrap_or((fmt.start, fmt.end));
                let x0 = map.x(range.0 as f32).max(track_left);
                let x1 = map.x(range.1 as f32).min(body_rect.right()).max(x0 + 2.0);
                let bar = Rect::from_min_max(
                    Pos2::new(x0, y + 3.0),
                    Pos2::new(x1, y + row_h - 3.0),
                );
                let active = st.clip_drag.map(|d| d.0) == Some(*id);
                let fill = if active {
                    Color32::from_rgba_unmultiplied(92, 150, 214, 130)
                } else {
                    Color32::from_rgba_unmultiplied(70, 110, 160, 90)
                };
                p.rect_filled(bar, 2.0, fill);
                p.rect_stroke(bar, 2.0, Stroke::new(1.0_f32, theme::ACCENT));
                p.rect_filled(
                    Rect::from_min_size(bar.min, Vec2::new(5.0, bar.height())),
                    1.0,
                    theme::ACCENT,
                );
                p.rect_filled(
                    Rect::from_min_size(Pos2::new(bar.right() - 5.0, bar.top()), Vec2::new(5.0, bar.height())),
                    1.0,
                    theme::ACCENT,
                );
                if bar.width() > 90.0 {
                    p.text(
                        bar.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("{} → {}", range.0, range.1),
                        FontId::proportional(theme::scaled(8.0)),
                        theme::TEXT,
                    );
                }
                p.text(
                    Pos2::new(body_rect.left() + 6.0, y + row_h * 0.5),
                    egui::Align2::LEFT_CENTER,
                    format!("▾ {}", name),
                    FontId::proportional(theme::scaled(9.0)),
                    theme::TEXT,
                );
            }
            Row::Channel(ch) => {
                let label_rect = Rect::from_min_size(Pos2::new(body_rect.left(), y), Vec2::new(list_w, row_h));
                let selected = st
                    .selected
                    .as_ref()
                    .map(|(n, k)| *n == ch.node && k == &ch.key)
                    .unwrap_or(false);
                if selected {
                    p.rect_filled(
                        row_rect,
                        0.0,
                        Color32::from_rgba_unmultiplied(92, 150, 214, 28),
                    );
                }
                p.text(
                    Pos2::new(label_rect.left() + 14.0, label_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &ch.label,
                    FontId::proportional(theme::scaled(9.0)),
                    if selected { theme::TEXT } else { theme::TEXT_DIM },
                );
                p.text(
                    Pos2::new(label_rect.right() - 4.0, label_rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    &ch.node_name,
                    FontId::proportional(theme::scaled(8.0)),
                    theme::TEXT_FAINT,
                );

                let Some(param) = param_ref(&project.graph, ch) else { continue };
                let cy = y + row_h * 0.5;
                if param.keys.len() > 1 {
                    let mut from_x = map.x(param.keys[0].frame);
                    for key in param.keys.iter().skip(1) {
                        let to_x = map.x(key.frame);
                        p.line_segment(
                            [Pos2::new(from_x, cy), Pos2::new(to_x, cy)],
                            Stroke::new(
                                2.0_f32,
                                Color32::from_rgba_unmultiplied(
                                    ch.color.r(), ch.color.g(), ch.color.b(), 90,
                                ),
                            ),
                        );
                        from_x = to_x;
                    }
                }
                for (ki, key) in param.keys.iter().enumerate() {
                    let kx = map.x(key.frame);
                    if kx < track_left - 4.0 || kx > body_rect.right() + 4.0 {
                        continue;
                    }
                    let is_sel = st.is_key_selected(ch.node, &ch.key, ki, ch.component);
                    draw_dope_key(p, kx, cy, ch.color, is_sel);
                }
            }
            Row::NodeHeader(..) => {}
        }
    }

    // ---- interactions --------------------------------------------------
    for (ri, row) in rows.iter().enumerate() {
        let y = body_rect.top() + ri as f32 * row_h - st.row_scroll;
        if y + row_h < body_rect.top() || y > body_rect.bottom() {
            continue;
        }
        let rect = Rect::from_min_size(
            Pos2::new(body_rect.left(), y),
            Vec2::new(body_rect.width(), row_h),
        );
        let resp = ui.interact(rect, ui.id().with(("animrow", ri)), Sense::click_and_drag());

        match row {
            Row::Clip(id, _) => {
                if resp.drag_started_by(egui::PointerButton::Primary) {
                    if let (Some(px), Some(range)) =
                        (resp.interact_pointer_pos(), st.ranges.get(id).copied())
                    {
                        let x0 = map.x(range.0 as f32);
                        let x1 = map.x(range.1 as f32);
                        let zone = if (px.x - x0).abs() <= 7.0 {
                            ClipZone::In
                        } else if (px.x - x1).abs() <= 7.0 {
                            ClipZone::Out
                        } else {
                            ClipZone::Body
                        };
                        st.clip_drag = Some((*id, zone, map.frame(px.x).round() as i32));
                    }
                }
                let drag = st.clip_drag;
                if let Some((did, zone, last)) = drag {
                    if did == *id && resp.dragged_by(egui::PointerButton::Primary) {
                        if let Some(px) = resp.interact_pointer_pos() {
                            let f = map.frame(px.x).round() as i32;
                            if f != last {
                                changed |= apply_clip_drag(st, project, fmt, did, zone, f - last);
                                st.clip_drag = Some((did, zone, f));
                            }
                        }
                    }
                    if resp.drag_stopped_by(egui::PointerButton::Primary) {
                        st.clip_drag = None;
                    }
                }
            }
            Row::Channel(ch) => {
                let snapshot = param_ref(&project.graph, ch).cloned();
                let snapshot = snapshot.as_ref();

                if resp.clicked() {
                    let key = resp
                        .interact_pointer_pos()
                        .and_then(|px| snapshot.and_then(|pa| nearest_key(pa, map, px.x, 8.0)));
                    st.select_key(ch.node, ch.key.clone(), key, ch.component);
                    if project.selected != Some(ch.node) {
                        project.selected = Some(ch.node);
                    }
                }
                if resp.double_clicked() {
                    if let Some(px) = resp.interact_pointer_pos() {
                        let f = map.frame(px.x).round().max(fmt.start as f32);
                        let idx = if let Some(pa) = param_mut(&mut project.graph, ch) {
                            let v = pa.value_at(f);
                            let interp = pa.key_interp_at(f);
                            pa.set_key(f, v, interp);
                            pa.keys.iter().position(|k| (k.frame - f).abs() < 0.5)
                        } else {
                            None
                        };
                        st.select_key(ch.node, ch.key.clone(), idx, ch.component);
                        changed = true;
                    }
                }

                let key_count = snapshot.map(|pa| pa.keys.len()).unwrap_or(0);
                let row_selected = st
                    .selected
                    .as_ref()
                    .map(|(n, k)| {
                        *n == ch.node && k == &ch.key && ch.component == st.active_component
                    })
                    .unwrap_or(false);
                let hovered_key = ui
                    .input(|i| i.pointer.hover_pos())
                    .and_then(|px| snapshot.and_then(|pa| nearest_key(pa, map, px.x, 10.0)));
                let active = hovered_key.or_else(|| {
                    if row_selected {
                        st.active_key.filter(|&i| i < key_count)
                    } else {
                        None
                    }
                });
                changed |= key_context_menu(resp.clone(), project, ch, st, active);

                if resp.dragged_by(egui::PointerButton::Primary) {
                    if let Some(px) = resp.interact_pointer_pos() {
                        let f = map.frame(px.x).round().max(fmt.start as f32);
                        let idx = st
                            .active_key
                            .filter(|&i| snapshot.map(|pa| i < pa.keys.len()).unwrap_or(false))
                            .or_else(|| snapshot.and_then(|pa| nearest_key(pa, map, px.x, 10.0)));
                        if let Some(i) = idx {
                            let (moved, new_idx) = if let Some(pa) = param_mut(&mut project.graph, ch) {
                                let moved = if let Some(k) = pa.keys.get_mut(i) {
                                    let moved = (k.frame - f).abs() > 0.01;
                                    k.frame = f;
                                    moved
                                } else {
                                    false
                                };
                                pa.keys.sort_by(|a, b| a.frame.partial_cmp(&b.frame).unwrap());
                                (moved, pa.keys.iter().position(|k| (k.frame - f).abs() < 0.01))
                            } else {
                                (false, None)
                            };
                            changed |= moved;
                            st.select_key(ch.node, ch.key.clone(), new_idx, ch.component);
                        }
                    }
                }
            }
            Row::NodeHeader(..) => {}
        }
    }
    changed
}

#[allow(clippy::too_many_arguments)]
fn show_curve(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    project: &mut Project,
    st: &mut AnimState,
    rows: &[Row],
    channels: &[Channel],
    map: &FrameMap,
    fmt: &Format,
    body_rect: Rect,
    list_w: f32,
    track_left: f32,
    track_w: f32,
    row_h: f32,
) -> bool {
    let mut changed = false;
    let plot = Rect::from_min_size(Pos2::new(track_left, body_rect.top()), Vec2::new(track_w, body_rect.height()));
    st.curve_plot_rect = plot;

    // ---- channel tree --------------------------------------------------
    for (ri, row) in rows.iter().enumerate() {
        let y = body_rect.top() + ri as f32 * row_h - st.row_scroll;
        if y + row_h < body_rect.top() || y > body_rect.bottom() {
            continue;
        }
        let rect = Rect::from_min_size(Pos2::new(body_rect.left(), y), Vec2::new(list_w, row_h));
        match row {
            Row::NodeHeader(_, name) => {
                p.rect_filled(rect, 0.0, Color32::from_rgb(52, 52, 54));
                p.text(
                    Pos2::new(rect.left() + 4.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    format!("▾ {}", name),
                    FontId::proportional(theme::scaled(9.0)),
                    theme::TEXT,
                );
            }
            Row::Channel(ch) => {
                let selected = st
                    .selected
                    .as_ref()
                    .map(|(n, k)| *n == ch.node && k == &ch.key)
                    .unwrap_or(false);
                let bg = if selected {
                    Color32::from_rgb(214, 132, 24)
                } else {
                    Color32::from_rgb(44, 44, 44)
                };
                p.rect_filled(rect, 0.0, bg);
                p.rect_filled(
                    Rect::from_min_size(rect.min, Vec2::new(3.0, row_h)),
                    0.0,
                    ch.color,
                );
                p.text(
                    Pos2::new(rect.left() + 20.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &ch.label,
                    FontId::proportional(theme::scaled(9.0)),
                    if selected {
                        Color32::from_rgb(24, 24, 24)
                    } else {
                        theme::TEXT_DIM
                    },
                );
            }
            Row::Clip(..) => {}
        }
    }

    // ---- graph paper ---------------------------------------------------
    p.rect_filled(plot, 0.0, Color32::from_rgb(22, 28, 22));
    if let Some(rect) = st.marquee_rect {
        p.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(92, 150, 214, 36));
        p.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(150, 205, 255, 200)),
        );
    }
    let selected_ch = st.selected.as_ref().and_then(|(id, key)| {
        channels
            .iter()
            .find(|ch| {
                ch.node == *id && ch.key == *key && ch.component == st.active_component
            })
            .or_else(|| {
                channels
                    .iter()
                    .find(|ch| ch.node == *id && ch.key == *key)
            })
    });
    let automatic_values = selected_ch
        .map(|ch| {
            project
                .graph
                .node(ch.node)
                .and_then(|n| n.param(&ch.key))
                .map(|pa| value_range(pa, ch.component))
                .unwrap_or((0.0, 1.0))
        })
        .unwrap_or((0.0, 1.0));
    let (vmin, vmax) = st.value_view.unwrap_or(automatic_values);
    let show_value_labels = st.value_view.is_some() || selected_ch.is_some();

    let step = if map.zoom >= 8.0 { 1 } else if map.zoom >= 3.0 { 5 } else { 10 };
    let first = (map.scroll / step as f32).ceil() as i32;
    let minor = Stroke::new(1.0_f32, CURVE_GRID_MINOR);
    let major = Stroke::new(1.0_f32, CURVE_GRID_MAJOR);
    for f in first.. {
        let x = map.x(f as f32);
        if x > plot.right() { break; }
        if x < plot.left() { continue; }
        let s = if f % (step * 5) == 0 { major } else { minor };
        p.line_segment([Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())], s);
    }
    for i in 0..=8 {
        let y = plot.top() + plot.height() * i as f32 / 8.0;
        p.line_segment([Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)], minor);
        if show_value_labels {
            let v = vmax - (vmax - vmin) * i as f32 / 8.0;
            p.text(
                Pos2::new(plot.left() + 3.0, y + 1.0),
                egui::Align2::LEFT_TOP,
                format!("{:.3}", v),
                FontId::proportional(theme::scaled(7.5)),
                Color32::from_rgb(78, 140, 88),
            );
        }
    }
    let play_x = map.x(project.current_frame as f32);
    if play_x >= plot.left() && play_x <= plot.right() {
        p.line_segment(
            [Pos2::new(play_x, plot.top()), Pos2::new(play_x, plot.bottom())],
            Stroke::new(1.5_f32, Color32::from_rgb(230, 148, 28)),
        );
        p.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(play_x - 4.0, plot.top()),
                Pos2::new(play_x + 4.0, plot.top()),
                Pos2::new(play_x, plot.top() + 6.0),
            ],
            Color32::from_rgb(230, 148, 28),
            Stroke::NONE,
        ));
    }

    // ---- curves and keys ----------------------------------------------
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let mut hovered: Option<(usize, usize)> = None; // (channel index, key index)
    for (ci, ch) in channels.iter().enumerate() {
        let Some(param) = param_ref(&project.graph, ch) else { continue };
        let (lo, hi) = st.curve_value_range(param, ch.component);
        let is_selected = selected_ch
            .map(|sel| sel.node == ch.node && sel.key == ch.key && sel.component == ch.component)
            .unwrap_or(false);
        let samples = (track_w / 3.0).max(2.0) as usize;
        let mut pts = Vec::with_capacity(samples + 1);
        for s in 0..=samples {
            let fx = track_left + s as f32 * track_w / samples as f32;
            let f = map.frame(fx);
            let v = param.value_at(f).component(ch.component);
            pts.push(Pos2::new(fx, value_to_y(v, lo, hi, plot.top(), plot.height())));
        }
        p.add(egui::Shape::line(
            pts,
            Stroke::new(
                if is_selected { 2.0_f32 } else { 1.2_f32 },
                ch.color,
            ),
        ));

        // Channel label near the left edge of its curve.
        let v_now = param.value_at(project.current_frame as f32).component(ch.component);
        let ly = crate::util::clamp_f32(
            value_to_y(v_now, lo, hi, plot.top(), plot.height()),
            plot.top() + 8.0,
            plot.bottom() - 4.0,
        );
        p.text(
            Pos2::new(plot.left() + 6.0, ly),
            egui::Align2::LEFT_CENTER,
            ch.label.clone(),
            FontId::proportional(theme::scaled(8.0)),
            ch.color,
        );

        for (ki, key) in param.keys.iter().enumerate() {
            let kx = map.x(key.frame);
            if kx < plot.left() - 6.0 || kx > plot.right() + 6.0 { continue; }
            let value = key.value.component(ch.component);
            let ky = value_to_y(value, lo, hi, plot.top(), plot.height());
            if ky < plot.top() - 6.0 || ky > plot.bottom() + 6.0 { continue; }
            let active = st.is_key_selected(ch.node, &ch.key, ki, ch.component);
            draw_curve_key(p, kx, ky, ch.color, active);
            if let Some(px) = pointer {
                if plot.contains(px) && px.distance(Pos2::new(kx, ky)) <= 8.0 {
                    hovered = Some((ci, ki));
                }
            }
        }
    }

    // Selected key guides, Bezier handles and hover readout.
    if let (Some(ch), Some(ki)) = (selected_ch, st.active_key) {
        if let Some(param) = param_ref(&project.graph, ch) {
            if let Some(key) = param.keys.get(ki) {
                let (lo, hi) = st.curve_value_range(param, ch.component);
                let value = key.value.component(ch.component);
                let kx = map.x(key.frame);
                let ky = value_to_y(value, lo, hi, plot.top(), plot.height());
                let guide = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(230, 148, 28, 170));
                p.line_segment([Pos2::new(kx, plot.top()), Pos2::new(kx, plot.bottom())], guide);
                p.line_segment([Pos2::new(plot.left(), ky), Pos2::new(plot.right(), ky)], guide);

                if key.interp == Interp::Bezier {
                    if let Some(next) = param.keys.get(ki + 1) {
                        let span = (next.frame - key.frame).max(1e-6);
                        let next_v = next.value.component(ch.component);
                        let out = key.out();
                        let hx = map.x(key.frame + out[0] * span);
                        let hy = value_to_y(
                            key_v_mix(value, next_v, out[1]), lo, hi, plot.top(), plot.height(),
                        );
                        p.line_segment([Pos2::new(kx, ky), Pos2::new(hx, hy)], Stroke::new(1.0_f32, ch.color));
                        let hsel = st.handle.as_ref().map(|h| h.0 == ch.node && h.1 == ch.key && h.2 == ki && !h.3).unwrap_or(false);
                        draw_handle(p, Pos2::new(hx, hy), ch.color, hsel);
                    }
                }
                // The incoming handle drives the previous segment, so it is
                // only meaningful when that segment is Bezier interpolated.
                if ki > 0 && param.keys[ki - 1].interp == Interp::Bezier {
                    let prev = &param.keys[ki - 1];
                    let span = (key.frame - prev.frame).max(1e-6);
                    let prev_v = prev.value.component(ch.component);
                    let incoming = key.incoming();
                    let hx = map.x(key.frame + incoming[0] * span);
                    let hy = value_to_y(
                        key_v_mix(prev_v, value, incoming[1]), lo, hi, plot.top(), plot.height(),
                    );
                    p.line_segment([Pos2::new(kx, ky), Pos2::new(hx, hy)], Stroke::new(1.0_f32, ch.color));
                    let hsel = st.handle.as_ref().map(|h| h.0 == ch.node && h.1 == ch.key && h.2 == ki && h.3).unwrap_or(false);
                    draw_handle(p, Pos2::new(hx, hy), ch.color, hsel);
                }
            }
        }
    }

    if let Some((ci, ki)) = hovered {
        let ch = &channels[ci];
        if let Some(param) = param_ref(&project.graph, ch) {
            if let Some(key) = param.keys.get(ki) {
                let value = key.value.component(ch.component);
                let text = format!("x: {}, y: {:.5}", key.frame.round() as i32, value);
                let (lo, hi) = st.curve_value_range(param, ch.component);
                let anchor = Pos2::new(
                    map.x(key.frame) + 10.0,
                    value_to_y(value, lo, hi, plot.top(), plot.height()) + 12.0,
                );
                p.text(
                    anchor,
                    egui::Align2::LEFT_TOP,
                    text,
                    FontId::proportional(theme::scaled(8.5)),
                    Color32::from_rgb(236, 236, 220),
                );
            }
        }
    }

    // ---- interactions --------------------------------------------------
    for (ri, row) in rows.iter().enumerate() {
        let y = body_rect.top() + ri as f32 * row_h - st.row_scroll;
        if y + row_h < body_rect.top() || y > body_rect.bottom() { continue; }
        let rect = Rect::from_min_size(Pos2::new(body_rect.left(), y), Vec2::new(list_w, row_h));
        match row {
            Row::Channel(ch) => {
                let resp = ui.interact(rect, ui.id().with(("curvechan", ri)), Sense::click());
                if resp.clicked() {
                    st.select_key(ch.node, ch.key.clone(), None, ch.component);
                    if project.selected != Some(ch.node) {
                        project.selected = Some(ch.node);
                    }
                }
            }
            Row::NodeHeader(id, _) => {
                let resp = ui.interact(rect, ui.id().with(("curvenode", ri)), Sense::click());
                if resp.clicked() && project.selected != Some(*id) {
                    project.selected = Some(*id);
                    st.clear_selected_key();
                    changed = true;
                }
            }
            Row::Clip(..) => {}
        }
    }

    let resp = ui.interact(plot, ui.id().with("curveplot"), Sense::click_and_drag());
    // Double-clicking the plot before picking a channel adds to the first one.
    let Some(sel) = selected_ch.cloned().or_else(|| channels.first().cloned()) else {
        return changed;
    };
    let Some((sel_param, _)) = (project.graph.node(sel.node).and_then(|n| n.param(&sel.key)))
        .map(|pa| (pa.clone(), ()))
    else {
        return changed;
    };
    let (lo, hi) = st.curve_value_range(&sel_param, sel.component);

    // Bezier handle dragging for the selected key.
    let mut handle_drag_active = false;
    if let Some(ki) = st
        .active_key
        .filter(|i| selected_ch.is_some() && *i < sel_param.keys.len())
    {
        let key = &sel_param.keys[ki];
        let key_v = key.value.component(sel.component);
        let mut handles = Vec::new();
        if key.interp == Interp::Bezier {
            if let Some(next) = sel_param.keys.get(ki + 1) {
                let span = (next.frame - key.frame).max(1e-6);
                let out = key.out();
                let next_v = next.value.component(sel.component);
                handles.push((
                    false,
                    span,
                    Pos2::new(map.x(key.frame + out[0] * span), value_to_y(key_v_mix(key_v, next_v, out[1]), lo, hi, plot.top(), plot.height())),
                ));
            }
        }
        // The incoming handle belongs to this key but controls the previous
        // segment, so only expose it when that segment is Bezier interpolated.
        if ki > 0 && sel_param.keys[ki - 1].interp == Interp::Bezier {
            let prev = &sel_param.keys[ki - 1];
            let span = (key.frame - prev.frame).max(1e-6);
            let incoming = key.incoming();
            let prev_v = prev.value.component(sel.component);
            handles.push((
                true,
                span,
                Pos2::new(map.x(key.frame + incoming[0] * span), value_to_y(key_v_mix(prev_v, key_v, incoming[1]), lo, hi, plot.top(), plot.height())),
            ));
        }
        for (incoming, span, hpos) in handles {
            let hrect = Rect::from_center_size(hpos, Vec2::splat(12.0));
            let hresp = ui.interact(hrect, ui.id().with(("bezier-handle", sel.node, &sel.key, ki, incoming)), Sense::click_and_drag());
            if hresp.hovered() || hresp.dragged() {
                st.handle = Some((sel.node, sel.key.clone(), ki, incoming));
            }
            if hresp.dragged_by(egui::PointerButton::Primary) {
                handle_drag_active = true;
                if let Some(px) = hresp.interact_pointer_pos() {
                    let xf = ((map.frame(px.x) - key.frame) / span).clamp(if incoming { -1.0 } else { 0.0 }, if incoming { 0.0 } else { 1.0 });
                    let value = y_to_value(px.y, plot.top(), plot.height(), lo, hi);
                    let (base, target) = if incoming {
                        let prev = &sel_param.keys[ki - 1];
                        (prev.value.component(sel.component), key_v)
                    } else {
                        let next = &sel_param.keys[ki + 1];
                        (key_v, next.value.component(sel.component))
                    };
                    let yf = if (target - base).abs() > 1e-6 {
                        // Allow the handle to travel well past either key so a
                        // curve can visibly overshoot before settling.
                        ((value - base) / (target - base)).clamp(-1.0, 2.0)
                    } else {
                        if incoming { key.incoming()[1] } else { key.out()[1] }
                    };
                    if let Some(pa) = param_mut(&mut project.graph, &sel) {
                        set_bezier_handle(pa, ki, incoming, xf, yf);
                    }
                    changed = true;
                }
            }
        }
    }

    let mut marquee_active = st.marquee_start.is_some();
    if !handle_drag_active && resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some(px) = resp.interact_pointer_pos() {
            if let Some((ci, ki)) =
                hovered_from(&project.graph, channels, map, px, plot, st.value_view)
            {
                st.select_key(
                    channels[ci].node,
                    channels[ci].key.clone(),
                    Some(ki),
                    channels[ci].component,
                );
                if project.selected != Some(channels[ci].node) {
                    project.selected = Some(channels[ci].node);
                }
            } else {
                st.marquee_start = Some(px);
                st.marquee_rect = Some(Rect::from_min_size(px, Vec2::ZERO));
                marquee_active = true;
            }
        }
    }
    // A plain click selects a key even when the pointer did not move far
    // enough to start a drag. Clicking empty plot space clears the selection.
    if !handle_drag_active && !marquee_active && resp.clicked() && !resp.double_clicked() {
        if let Some(px) = resp
            .interact_pointer_pos()
            .or_else(|| pointer.filter(|p| plot.contains(*p)))
        {
            if let Some((ci, ki)) =
                hovered_from(&project.graph, channels, map, px, plot, st.value_view)
            {
                st.select_key(
                    channels[ci].node,
                    channels[ci].key.clone(),
                    Some(ki),
                    channels[ci].component,
                );
                if project.selected != Some(channels[ci].node) {
                    project.selected = Some(channels[ci].node);
                }
            } else {
                st.clear_selected_key();
            }
        }
    }
    if marquee_active {
        if let (Some(start), Some(px)) = (st.marquee_start, resp.interact_pointer_pos()) {
            let rect = Rect::from_two_pos(start, px);
            st.marquee_rect = Some(rect);
            st.set_selected_keys(keys_in_marquee(
                project,
                channels,
                map,
                plot,
                rect,
                st.value_view,
            ));
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            st.marquee_start = None;
            st.marquee_rect = None;
            marquee_active = false;
        }
    }
    if !handle_drag_active && !marquee_active && resp.dragged_by(egui::PointerButton::Primary) {
        if let Some(px) = resp.interact_pointer_pos() {
            let f = map.frame(px.x).round().max(fmt.start as f32);
            let v = y_to_value(px.y, plot.top(), plot.height(), lo, hi);
            let idx = st
                .active_key
                .filter(|i| selected_ch.is_some() && *i < sel_param.keys.len())
                .or_else(|| nearest_key(&sel_param, map, px.x, 10.0));
            if let Some(i) = idx {
                let (moved, new_idx) = if let Some(pa) = param_mut(&mut project.graph, &sel) {
                    let moved = if let Some(k) = pa.keys.get_mut(i) {
                        let old_frame = k.frame;
                        let old_value = k.value.clone();
                        k.frame = f;
                        k.value = old_value.with_component(sel.component, v);
                        (old_frame - f).abs() > 0.01 || old_value != k.value
                    } else { false };
                    pa.keys.sort_by(|a, b| a.frame.partial_cmp(&b.frame).unwrap());
                    (moved, pa.keys.iter().position(|k| (k.frame - f).abs() < 0.01))
                } else { (false, None) };
                changed |= moved;
                st.select_key(sel.node, sel.key.clone(), new_idx, sel.component);
            }
        }
    }
    if !handle_drag_active && !marquee_active && resp.double_clicked() {
        if let Some(px) = resp.interact_pointer_pos() {
            let f = map.frame(px.x).round().max(fmt.start as f32);
            let v = y_to_value(px.y, plot.top(), plot.height(), lo, hi);
            let idx = if let Some(pa) = param_mut(&mut project.graph, &sel) {
                let value = pa.value_at(f).with_component(sel.component, v);
                let interp = pa.key_interp_at(f);
                pa.set_key(f, value, interp);
                pa.keys.iter().position(|k| (k.frame - f).abs() < 0.5)
            } else { None };
            st.select_key(sel.node, sel.key.clone(), idx, sel.component);
            changed = true;
        }
    }

    let hovered_key = pointer
        .filter(|px| plot.contains(*px))
        .and_then(|px| nearest_key(&sel_param, map, px.x, 10.0))
        .or_else(|| {
            st.active_key
                .filter(|i| selected_ch.is_some() && *i < sel_param.keys.len())
        });
    changed |= key_context_menu(resp, project, &sel, st, hovered_key);

    changed
}

fn key_v_mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Store a dragged Bezier handle on the key that owns the segment it shapes.
/// The incoming handle belongs to `index` but controls the segment from
/// `index - 1`, so that previous key must become Bezier for the edit to show.
fn set_bezier_handle(p: &mut Param, index: usize, incoming: bool, xf: f32, yf: f32) {
    if incoming {
        if index > 0 {
            if let Some(prev) = p.keys.get_mut(index - 1) {
                prev.interp = Interp::Bezier;
            }
        }
        if let Some(k) = p.keys.get_mut(index) {
            k.in_handle = Some([xf, yf]);
        }
    } else if let Some(k) = p.keys.get_mut(index) {
        k.interp = Interp::Bezier;
        k.out_handle = Some([xf, yf]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MaskPoint, NodeKind, Param};

    #[test]
    fn wheel_zoom_keeps_the_frame_under_the_cursor() {
        let map = FrameMap {
            left: 100.0,
            zoom: 10.0,
            scroll: 5.0,
        };
        for raw in [-120.0_f32, -40.0, 40.0, 120.0] {
            let (zoom, scroll) = zoom_time_at(&map, 300.0, raw);
            let after = scroll + (300.0 - map.left) / zoom;
            assert!((after - map.frame(300.0)).abs() < 0.01);
            assert!(zoom >= 1.0 && zoom <= MAX_TIME_ZOOM);
        }
    }

    #[test]
    fn framing_two_close_keys_fills_the_plot() {
        let (scroll, zoom) = framed_time_view(10.0, 11.0, 600.0);
        assert!(scroll < 10.0 && scroll > 9.9, "small proportional margin: {scroll}");
        assert!(zoom > 500.0, "two adjacent keys must still fill the plot: {zoom}");
        let right_px = (11.0 - scroll) * zoom.min(MAX_TIME_ZOOM);
        assert!(right_px / 600.0 > 0.95, "last key near the right edge: {right_px}");
    }

    #[test]
    fn selection_tracks_the_component_chosen_in_the_editor() {
        let mut st = AnimState::default();
        st.select_key(7, "color".into(), Some(2), 3);
        assert_eq!(st.selected, Some((7, "color".into())));
        assert_eq!(st.active_key, Some(2));
        assert_eq!(st.active_component, 3);

        st.clear_selected_key();
        assert_eq!(st.selected, None);
        assert_eq!(st.active_key, None);
        assert_eq!(st.active_component, 0);
    }

    #[test]
    fn curve_marquee_selects_keys_and_f_frames_them() {
        let (project, id, mut st) = keyed_project();
        let channels = channels(&project, None);
        assert!(channels
            .iter()
            .any(|ch| ch.node == id && ch.key == "radius"));
        let map = FrameMap {
            left: 0.0,
            zoom: 10.0,
            scroll: 0.0,
        };
        let plot = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0));
        let (lo, hi) = value_range(project.graph.node(id).unwrap().param("radius").unwrap(), 0);
        let key_y = value_to_y(1.0, lo, hi, plot.top(), plot.height());
        let marquee = Rect::from_min_size(
            Pos2::new(95.0, key_y - 8.0),
            Vec2::new(10.0, 16.0),
        );

        let selected = keys_in_marquee(&project, &channels, &map, plot, marquee, None);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].index, 0);
        st.set_selected_keys(selected);
        assert!(st.is_key_selected(id, "radius", 0, 0));
        assert!(!st.is_key_selected(id, "radius", 1, 0));

        st.set_selected_keys(vec![
            AnimKeyRef { node: id, key: "radius".into(), index: 0, component: 0 },
            AnimKeyRef { node: id, key: "radius".into(), index: 1, component: 0 },
        ]);
        assert_eq!(st.frame_selected_keys(&project, plot), 2);
        assert!((st.scroll - 9.8).abs() < 0.01, "2% margin before first key");
        assert!((st.zoom - 400.0 / 10.4).abs() < 0.01, "keys fill 96% of 400 px");

        let (lo, hi) = st.value_view.expect("F framing sets a value view");
        assert!((lo - 0.359).abs() < 0.01, "framed value view adds a small lower pad");
        assert!((hi - 9.641).abs() < 0.01, "framed value view adds a small upper pad");
        let param = project.graph.node(id).unwrap().param("radius").unwrap();
        assert_eq!(st.curve_value_range(param, 0), (lo, hi));
    }

    #[test]
    fn f_framing_keeps_bezier_overshoot_inside_the_value_view() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::Blur, [0.0, 0.0]);
        let param = project.graph.node_mut(id).unwrap().param_mut("radius").unwrap();
        param.set_key(10.0, Value::Float(1.0), Interp::Bezier);
        param.keys[0].out_handle = Some([0.5, 1.5]);
        param.set_key(20.0, Value::Float(2.0), Interp::Linear);

        let mut st = AnimState::default();
        st.set_selected_keys(vec![
            AnimKeyRef { node: id, key: "radius".into(), index: 0, component: 0 },
        ]);
        let plot = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0));
        assert_eq!(st.frame_selected_keys(&project, plot), 1);
        let (lo, hi) = st.value_view.unwrap();
        assert!(lo < 1.0, "lower pad");
        assert!(hi > 2.5, "Bezier overshoot at 1.0 + 1.5 * (2.0 - 1.0) = 2.5");
    }

    #[test]
    fn automatic_value_range_includes_bezier_overshoot() {
        let mut p = Param::float("x", "X", 0.0, 0.0, 10.0);
        p.set_key(0.0, Value::Float(0.0), Interp::Bezier);
        p.set_key(10.0, Value::Float(10.0), Interp::Bezier);
        set_bezier_handle(&mut p, 1, true, -0.35, 1.5);
        let (lo, hi) = value_range(&p, 0);
        assert!(lo < 0.0, "lower handle should widen the view: {}", lo);
        assert!(hi > 15.0, "upper handle should not be clipped: {}", hi);
    }

    #[test]
    fn incoming_handle_drag_switches_the_previous_segment_to_bezier() {
        let mut p = Param::float("x", "X", 0.0, 0.0, 10.0);
        p.set_key(0.0, Value::Float(0.0), Interp::Smooth);
        p.set_key(10.0, Value::Float(10.0), Interp::Bezier);
        assert_eq!(p.keys[0].interp, Interp::Smooth);

        set_bezier_handle(&mut p, 1, true, -0.35, 1.5);

        assert_eq!(p.keys[0].interp, Interp::Bezier);
        let v = p.value_at(7.5).as_f32();
        assert!(v > 10.0, "dragged incoming handle must overshoot: {}", v);
    }

    #[test]
    fn f_framing_a_flat_channel_still_produces_a_usable_value_range() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::Blur, [0.0, 0.0]);
        let param = project.graph.node_mut(id).unwrap().param_mut("radius").unwrap();
        param.set_key(10.0, Value::Float(0.0), Interp::Linear);

        let mut st = AnimState::default();
        st.set_selected_keys(vec![
            AnimKeyRef { node: id, key: "radius".into(), index: 0, component: 0 },
        ]);
        assert_eq!(
            st.frame_selected_keys(&project, Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0))),
            1
        );
        let (lo, hi) = st.value_view.unwrap();
        assert!(lo < 0.0 && hi > 0.0 && (hi - lo).abs() > 0.5);
    }

    #[test]
    fn menu_key_edit_keeps_interpolation_and_handles() {
        let mut p = Param::float("x", "X", 0.0, 0.0, 10.0);
        p.set_key(10.0, Value::Float(1.0), Interp::Bezier);
        p.keys[0].out_handle = Some([0.25, 0.75]);
        p.keys[0].in_handle = Some([-0.25, 0.25]);

        assert!(set_key_component(&mut p, 0, 0, 4.5));

        let key = &p.keys[0];
        assert_eq!(key.value.as_f32(), 4.5);
        assert_eq!(key.interp, Interp::Bezier);
        assert_eq!(key.out_handle, Some([0.25, 0.75]));
        assert_eq!(key.in_handle, Some([-0.25, 0.25]));
        assert!(!set_key_component(&mut p, 0, 0, 4.5));
        assert!(!replace_key_value(&mut p, 5, Value::Float(1.0)));
    }

    fn keyed_project() -> (Project, NodeId, AnimState) {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::Blur, [0.0, 0.0]);
        let param = project.graph.node_mut(id).unwrap().param_mut("radius").unwrap();
        param.set_key(10.0, Value::Float(1.0), Interp::Linear);
        param.set_key(20.0, Value::Float(9.0), Interp::Linear);
        (project, id, AnimState::default())
    }

    #[test]
    fn stale_clip_range_drag_does_not_panic() {
        let (mut project, id, mut st) = keyed_project();
        let fmt = project.format.clone();
        let stale = (fmt.start - 5, fmt.start - 4);
        st.ranges.insert(id, stale);

        let changed = apply_clip_drag(&mut st, &mut project, &fmt, id, ClipZone::In, 1);

        assert!(!changed, "a stale range must not retime anything");
        assert_eq!(st.ranges.get(&id).copied(), Some(stale));
    }

    #[test]
    fn select_all_keys_selects_every_visible_curve_key() {
        let (project, id, mut st) = keyed_project();
        assert_eq!(st.select_all_keys(&project, AnimTab::Curve), 2);
        assert_eq!(st.selected_keys.len(), 2);
        assert!(st.is_key_selected(id, "radius", 0, 0));
        assert!(st.is_key_selected(id, "radius", 1, 0));

        st.curve_filter = "missing".into();
        assert_eq!(st.select_all_keys(&project, AnimTab::Curve), 0);
        assert!(st.selected_keys.is_empty());
        // A stale Curve Editor filter must not hide keys from the Dope Sheet.
        assert_eq!(st.select_all_keys(&project, AnimTab::Dope), 2);
    }

    #[test]
    fn key_and_step_the_selected_channel_only() {
        let (mut project, id, mut st) = keyed_project();
        st.select_key(id, "radius".into(), Some(0), 0);
        project.current_frame = 30;

        assert!(st.key_selected_channel(&mut project, 30));
        let param = project.graph.node(id).unwrap().param("radius").unwrap();
        assert_eq!(param.keys.len(), 3);
        assert_eq!(param.keys[2].frame, 30.0);
        assert!(project.graph.node(id).unwrap().param("passes").is_some_and(|p| p.keys.is_empty()));

        let target = st
            .step_key_frame(&project, 30.0, -1)
            .expect("previous key exists");
        assert_eq!(target, (id, "radius".to_string(), 20));
    }

    #[test]
    fn dope_clip_body_slips_all_keys() {
        let (mut project, id, mut st) = keyed_project();
        let fmt = project.format.clone();
        assert_eq!(ensure_range(&mut st, &project, id, &fmt), (10, 20));
        assert!(apply_clip_drag(&mut st, &mut project, &fmt, id, ClipZone::Body, 5));
        let keys = &project.graph.node(id).unwrap().param("radius").unwrap().keys;
        assert_eq!(keys[0].frame, 15.0);
        assert_eq!(keys[1].frame, 25.0);
        assert_eq!(st.ranges[&id], (15, 25));
    }

    #[test]
    fn dope_clip_edges_trim_keys_to_the_new_boundary() {
        let (mut project, id, mut st) = keyed_project();
        let fmt = project.format.clone();
        ensure_range(&mut st, &project, id, &fmt);
        assert!(apply_clip_drag(&mut st, &mut project, &fmt, id, ClipZone::In, 4));
        let keys = &project.graph.node(id).unwrap().param("radius").unwrap().keys;
        assert_eq!(keys[0].frame, 14.0, "earlier keys are trimmed to the in point");
        assert_eq!(keys[1].frame, 20.0);
        assert_eq!(st.ranges[&id], (14, 20));

        assert!(apply_clip_drag(&mut st, &mut project, &fmt, id, ClipZone::Out, -3));
        let keys = &project.graph.node(id).unwrap().param("radius").unwrap().keys;
        assert_eq!(keys[1].frame, 17.0, "later keys are trimmed to the out point");
        assert_eq!(st.ranges[&id], (14, 17));
    }

    #[test]
    fn file_in_sequence_clip_bar_spans_every_loaded_frame() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let node = project.graph.node_mut(id).unwrap();
        for (key, value) in [
            ("path", Value::Text("shot.########.exr".into())),
            ("sequence", Value::Bool(true)),
            ("seq_first", Value::Int(108000)),
            ("seq_last", Value::Int(108608)),
            ("seq_step", Value::Int(1)),
            ("seq_start", Value::Int(0)),
        ] {
            node.param_mut(key).unwrap().value = value;
        }
        project.format.start = 0;
        project.format.end = 608;
        let mut st = AnimState::default();
        let fmt = project.format.clone();
        assert_eq!(ensure_range(&mut st, &project, id, &fmt), (0, 608));
    }

    fn sequence_clip_project(start: i32, first: i32, last: i32) -> (Project, NodeId) {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let node = project.graph.node_mut(id).unwrap();
        for (key, value) in [
            ("path", Value::Text("shot.####.exr".into())),
            ("sequence", Value::Bool(true)),
            ("seq_first", Value::Int(first)),
            ("seq_last", Value::Int(last)),
            ("seq_step", Value::Int(1)),
            ("seq_start", Value::Int(start)),
        ] {
            node.param_mut(key).unwrap().value = value;
        }
        (project, id)
    }

    #[test]
    fn dragging_a_sequence_clip_to_frame_zero_retimes_the_footage() {
        // The old importer anchored a detected sequence to the playhead (18).
        let (mut project, id) = sequence_clip_project(18, 108000, 108608);
        project.format.start = 0;
        project.format.end = 626;
        let fmt = project.format.clone();
        let mut st = AnimState::default();
        assert_eq!(ensure_range(&mut st, &project, id, &fmt), (18, 626));

        assert!(apply_clip_drag(
            &mut st, &mut project, &fmt, id, ClipZone::Body, -18
        ));
        assert_eq!(st.ranges[&id], (0, 608));
        let node = project.graph.node(id).unwrap();
        assert_eq!(node.i("seq_start"), 0);
        assert_eq!(
            crate::engine::file_in_path(node, 0),
            "shot.108000.exr"
        );
    }

    #[test]
    fn trimming_a_sequence_clip_tracks_the_first_and_last_loaded_files() {
        let (mut project, id) = sequence_clip_project(0, 100, 110);
        let fmt = project.format.clone();
        let mut st = AnimState::default();
        assert_eq!(ensure_range(&mut st, &project, id, &fmt), (0, 10));

        assert!(apply_clip_drag(&mut st, &mut project, &fmt, id, ClipZone::In, 3));
        let node = project.graph.node(id).unwrap();
        assert_eq!(node.i("seq_first"), 103);
        assert_eq!(node.i("seq_start"), 3);
        assert_eq!(crate::engine::file_in_path(node, 3), "shot.0103.exr");
        // A fresh dope-sheet session recomputes exactly the dragged bar.
        st.ranges.clear();
        assert_eq!(ensure_range(&mut st, &project, id, &fmt), (3, 10));

        assert!(apply_clip_drag(&mut st, &mut project, &fmt, id, ClipZone::Out, -2));
        assert_eq!(project.graph.node(id).unwrap().i("seq_last"), 108);
        st.ranges.clear();
        assert_eq!(ensure_range(&mut st, &project, id, &fmt), (3, 8));
    }

    #[test]
    fn every_node_and_text_parameter_is_available_to_the_animation_editor() {
        let mut project = Project::default();
        let file = project.graph.add_node(NodeKind::FileIn, [0.0, 0.0]);
        let out = project.graph.add_node(NodeKind::FileOut, [0.0, 0.0]);
        let text = project.graph.add_node(NodeKind::Text, [0.0, 0.0]);
        let ofx = project.graph.add_node(NodeKind::Ofx, [0.0, 0.0]);
        for (id, key, value) in [
            (file, "path", Value::Text("shot.####.png".into())),
            (out, "fps", Value::Float(24.0)),
            (text, "text", Value::Text("Shot 1".into())),
            (ofx, "plugin", Value::Text("plugin.id".into())),
        ] {
            project
                .graph
                .node_mut(id)
                .unwrap()
                .param_mut(key)
                .unwrap()
                .set_key(1.0, value, Interp::Constant);
        }

        let keys: Vec<_> = channels(&project, None)
            .into_iter()
            .map(|ch| (ch.node, ch.key))
            .collect();
        assert!(keys.contains(&(file, "path".to_string())));
        assert!(keys.contains(&(out, "fps".to_string())));
        assert!(keys.contains(&(text, "text".to_string())));
        assert!(keys.contains(&(ofx, "plugin".to_string())));

        let node_ids: Vec<_> = animatable_nodes(&project)
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        assert!(node_ids.contains(&file));
        assert!(node_ids.contains(&out));
    }

    #[test]
    fn mask_points_are_listed_as_individual_animation_channels() {
        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::Roto, [0.0, 0.0]);
        project.selected = Some(id);
        let node = project.graph.node_mut(id).unwrap();
        *node.param_mut("points").unwrap() = Param::points(
            "points",
            "Points",
            vec![
                MaskPoint::new([0.2, 0.3], 0.05),
                MaskPoint::new([0.8, 0.7], 0.0),
            ],
        );

        let all: Vec<Channel> = channels(&project, None)
            .into_iter()
            .filter(|ch| ch.key == "points")
            .collect();
        assert_eq!(all.len(), 6);
        assert_eq!(all[0].label, "Points P1 X");
        assert_eq!(all[4].label, "Points P2 Y");
        assert_eq!(all[5].label, "Points P2 Feather");

        let y_only: Vec<Channel> = channels(&project, Some(2))
            .into_iter()
            .filter(|ch| ch.key == "points")
            .collect();
        assert_eq!(y_only.len(), 2);
        assert_eq!(y_only[0].label, "Points P1 Y");
    }

    #[test]
    fn axis_channels_are_pure_red_green_blue() {
        let vec2 = Param::vec2("offset", "Offset", [0.0, 0.0]);
        assert_eq!(channel_color(&vec2, 0), AXIS_X_COLOR);
        assert_eq!(channel_color(&vec2, 1), AXIS_Y_COLOR);
        let colour = Param::color("tint", "Tint", [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(channel_color(&colour, 0), AXIS_X_COLOR);
        assert_eq!(channel_color(&colour, 1), AXIS_Y_COLOR);
        assert_eq!(channel_color(&colour, 2), AXIS_Z_COLOR);
        assert_ne!(channel_color(&colour, 3), AXIS_Z_COLOR);

        let mut project = Project::default();
        let id = project.graph.add_node(NodeKind::Roto, [0.0, 0.0]);
        project.selected = Some(id);
        let node = project.graph.node_mut(id).unwrap();
        node.params = vec![
            Param::float("translate_x", "Translate X", 0.0, -1.0, 1.0),
            Param::float("translate_y", "Translate Y", 0.0, -1.0, 1.0),
            Param::float("translate_z", "Translate Z", 0.0, -1.0, 1.0),
            Param::float("scale_x", "X Scale", 1.0, 0.0, 2.0),
            Param::float("scale_y", "Y Scale", 1.0, 0.0, 2.0),
            Param::float("mix", "Mix", 0.0, 0.0, 1.0),
            Param::bool("use_z", "Use Z Buffer", false),
            Param::points(
                "points",
                "Points",
                vec![MaskPoint::new([0.2, 0.3], 0.05)],
            ),
        ];

        let find = |key: &str| {
            channels(&project, None)
                .into_iter()
                .find(|ch| ch.key == key)
                .unwrap()
        };
        assert_eq!(find("translate_x").color, AXIS_X_COLOR);
        assert_eq!(find("translate_y").color, AXIS_Y_COLOR);
        assert_eq!(find("translate_z").color, AXIS_Z_COLOR);
        assert_eq!(find("scale_x").color, AXIS_X_COLOR);
        assert_eq!(find("scale_y").color, AXIS_Y_COLOR);
        // Plain scalars and discrete toggles are not axis curves. In particular
        // "mix" must not turn red just because its name ends in "x".
        assert_ne!(find("mix").color, AXIS_X_COLOR);
        assert_ne!(find("mix").color, AXIS_Y_COLOR);
        assert_ne!(find("mix").color, AXIS_Z_COLOR);
        assert_ne!(find("use_z").color, AXIS_Z_COLOR);

        let points: Vec<Channel> = channels(&project, None)
            .into_iter()
            .filter(|ch| ch.key == "points")
            .collect();
        assert_eq!(points[0].color, AXIS_X_COLOR);
        assert_eq!(points[1].color, AXIS_Y_COLOR);
        assert_eq!(points[2].color, AXIS_Z_COLOR);

        let keys = |filter: Option<usize>| -> Vec<String> {
            channels(&project, filter)
                .into_iter()
                .map(|ch| ch.key)
                .collect()
        };
        let x_only = keys(Some(1));
        assert!(x_only.contains(&"translate_x".to_string()));
        assert!(x_only.contains(&"scale_x".to_string()));
        assert!(!x_only.contains(&"translate_y".to_string()));
        assert!(!x_only.contains(&"translate_z".to_string()));
        assert!(!x_only.contains(&"mix".to_string()));
        assert!(!x_only.contains(&"use_z".to_string()));
        let z_only = keys(Some(3));
        assert!(z_only.contains(&"translate_z".to_string()));
        assert!(z_only.contains(&"points".to_string()));
        assert!(!z_only.contains(&"translate_x".to_string()));
        assert!(!z_only.contains(&"mix".to_string()));
        assert!(!z_only.contains(&"use_z".to_string()));
    }
}

fn hovered_from(
    graph: &Graph,
    channels: &[Channel],
    map: &FrameMap,
    p: Pos2,
    plot: Rect,
    value_view: Option<(f32, f32)>,
) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize, f32)> = None;
    for (ci, ch) in channels.iter().enumerate() {
        let Some(param) = graph.node(ch.node).and_then(|n| n.param(&ch.key)) else { continue };
        let (lo, hi) = value_view.unwrap_or_else(|| value_range(param, ch.component));
        for (ki, key) in param.keys.iter().enumerate() {
            let kx = map.x(key.frame);
            let ky = value_to_y(key.value.component(ch.component), lo, hi, plot.top(), plot.height());
            if kx < plot.left() || kx > plot.right() || ky < plot.top() || ky > plot.bottom() { continue; }
            let d = Pos2::new(kx, ky).distance(p);
            if d <= 10.0 && best.map(|b| d < b.2).unwrap_or(true) {
                best = Some((ci, ki, d));
            }
        }
    }
    best.map(|(ci, ki, _)| (ci, ki))
}
