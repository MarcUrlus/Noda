use std::collections::{HashMap, HashSet};
use std::path::Path;

use egui::{
    epaint::CubicBezierShape, Align2, Color32, FontId, Pos2, Rect, Rounding, Sense, Shape, Stroke,
    Vec2,
};

use crate::model::custools;
use crate::model::graph::NULL_NODE_SIZE;
use crate::model::{
    multimerge_fg_mask_slot, multimerge_foreground_count, Category, Graph, Node,
    NodeId, NodeKind, MATERIAL_COLOR_SLOT, MATERIAL_CUTOFF_SLOT, MATERIAL_HEIGHT_SLOT,
    MATERIAL_METAL_SLOT, MATERIAL_ROUGH_SLOT,
};
use crate::ui::{grouping, theme, Action};

/// Alt only suppresses a node drag when the pointer is over a port, where
/// Alt+click means unlink. Elsewhere a stuck Alt must not freeze the canvas.
fn can_start_node_drag(space: bool, alt: bool, over_port: bool, ctrl: bool) -> bool {
    !space && !(alt && over_port) && !ctrl
}

/// Toggle one node in a multi-selection: adds it when absent, removes it when
/// present (Ctrl/Cmd-click or Shift-click). Returns true while the selection
/// remains non-empty.
fn toggle_node_selection(selection: &mut Vec<NodeId>, id: NodeId) -> bool {
    if let Some(pos) = selection.iter().position(|x| *x == id) {
        selection.remove(pos);
    } else {
        selection.push(id);
    }
    !selection.is_empty()
}

/// The app owns selection. GraphView historically kept a second private copy
/// that was only written by graph gestures, so a selection changed elsewhere
/// (Backdrop creation, inspector, timeline, script) stayed stale and the next
/// drag moved the old set instead of the node under the pointer.
fn sync_selection_from_app(
    st: &mut GraphViewState,
    selected: Option<NodeId>,
    selection: &[NodeId],
) {
    if st.drag.is_some()
        || st.marquee.is_some()
        || st.resize.is_some()
        || st.link.is_some()
        || st.rev_link.is_some()
    {
        return;
    }
    let authoritative: Vec<NodeId> = if selection.is_empty() {
        selected.into_iter().collect()
    } else {
        selection.to_vec()
    };
    if st.selection != authoritative {
        st.selection = authoritative;
    }
}

/// egui reports `primary_down == false` on the frame that also reports a
/// primary release. The end-drag block later in `show()` still needs the
/// gesture state on that frame to finish links, marquees, shakes and drops, so
/// stale-gesture cleanup must skip it.
fn should_clear_pointer_gesture(primary_down: bool, primary_released: bool) -> bool {
    !primary_down && !primary_released
}

/// Release is sometimes delivered outside the graph widget (for example when
/// the pointer is released over a panel or the OS window edge). Without this
/// fallback the previous gesture stayed latched and swallowed later drags.
fn clear_pointer_gesture(st: &mut GraphViewState) {
    st.drag = None;
    st.drag_link = None;
    st.shake = None;
    st.resize = None;
    st.link = None;
    st.link_snap = None;
    st.rev_link = None;
    st.rev_link_snap = None;
    st.marquee = None;
    st.null_latch = false;
}

/// A shake is a fast, mostly horizontal back-and-forth gesture while a node
/// is being dragged. Values are in screen points and seconds.
const SHAKE_MIN_SAMPLES: usize = 5;
const SHAKE_MAX_DURATION: f64 = 1.1;
const SHAKE_MIN_RUN: f32 = 14.0;
const SHAKE_MIN_TRAVEL: f32 = 70.0;
const SHAKE_MAX_VERTICAL_RATIO: f32 = 0.35;
const SHAKE_MIN_REVERSALS: usize = 3;

#[derive(Clone, Debug, Default)]
struct ShakeTrack {
    samples: Vec<(f64, Vec2)>,
    disconnect: Option<NodeId>,
}

fn shake_detected(samples: &[(f64, Vec2)]) -> bool {
    if samples.len() < SHAKE_MIN_SAMPLES {
        return false;
    }
    let duration = samples.last().unwrap().0 - samples.first().unwrap().0;
    if duration <= 0.0 || duration > SHAKE_MAX_DURATION {
        return false;
    }

    let mut horizontal = 0.0f32;
    let mut vertical = 0.0f32;
    let mut direction = 0i8;
    let mut run = 0.0f32;
    let mut reversals = 0usize;

    for pair in samples.windows(2) {
        let dx = pair[1].1.x - pair[0].1.x;
        let dy = pair[1].1.y - pair[0].1.y;
        horizontal += dx.abs();
        vertical += dy.abs();

        // Ignore tiny jitter; a real shake has long left/right runs.
        if dx.abs() < 1.0 {
            continue;
        }
        let dir = if dx > 0.0 { 1i8 } else { -1i8 };
        if direction == 0 {
            direction = dir;
            run = dx.abs();
        } else if dir == direction {
            run += dx.abs();
        } else {
            if run >= SHAKE_MIN_RUN {
                reversals += 1;
            }
            direction = dir;
            run = dx.abs();
        }
    }

    horizontal >= SHAKE_MIN_TRAVEL
        && vertical <= horizontal * SHAKE_MAX_VERTICAL_RATIO
        && reversals >= SHAKE_MIN_REVERSALS
}

/// A saved graph location. Bookmarks are session UI state, like the workspace
/// choice, and are deliberately not written into `.noda` projects.
#[derive(Clone, Debug, PartialEq)]
struct GraphBookmark {
    name: String,
    center: [f32; 2],
    zoom: f32,
}

/// Screen-space mapping for the small overview in the lower-right corner.
#[derive(Clone, Copy, Debug)]
struct FinderView {
    panel: Rect,
    inner: Rect,
    scale: f32,
    offset: Vec2,
}

impl FinderView {
    fn new(canvas: Rect, bounds: ([f32; 2], [f32; 2])) -> Self {
        let size = Vec2::new(214.0, 96.0);
        let panel = Rect::from_min_size(
            Pos2::new(
                (canvas.right() - size.x - 12.0).max(canvas.left() + 4.0),
                (canvas.bottom() - size.y - 24.0).max(canvas.top() + 4.0),
            ),
            size,
        );
        let inner = panel.shrink(7.0);
        let pad_x = (bounds.1[0] - bounds.0[0]) * 0.06 + 30.0;
        let pad_y = (bounds.1[1] - bounds.0[1]) * 0.06 + 30.0;
        let map_min = [bounds.0[0] - pad_x, bounds.0[1] - pad_y];
        let span = [
            (bounds.1[0] + pad_x - map_min[0]).max(1.0),
            (bounds.1[1] + pad_y - map_min[1]).max(1.0),
        ];
        let scale = (inner.width() / span[0])
            .min(inner.height() / span[1])
            .max(0.0001);
        let used = Vec2::new(span[0] * scale, span[1] * scale);
        let offset = Vec2::new(
            inner.left() - map_min[0] * scale + (inner.width() - used.x) * 0.5,
            inner.top() - map_min[1] * scale + (inner.height() - used.y) * 0.5,
        );
        Self {
            panel,
            inner,
            scale,
            offset,
        }
    }

    fn point(&self, world: [f32; 2]) -> Pos2 {
        Pos2::new(
            self.offset.x + world[0] * self.scale,
            self.offset.y + world[1] * self.scale,
        )
    }

    fn world_at(&self, p: Pos2) -> [f32; 2] {
        [
            (p.x - self.offset.x) / self.scale,
            (p.y - self.offset.y) / self.scale,
        ]
    }

    fn rect(&self, r: Rect) -> Rect {
        Rect::from_min_max(
            self.point([r.left(), r.top()]),
            self.point([r.right(), r.bottom()]),
        )
    }
}

/// Bounds used by the finder. Open Backdrops are drawn in the overview but do
/// not decide when it appears; a large frame around visible nodes is not
/// "offscreen". A closed group is real content and counts like any node.
fn graph_content_bounds(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
) -> Option<([f32; 2], [f32; 2])> {
    let mut it = graph
        .nodes
        .iter()
        .filter(|n| !hidden.contains(&n.id))
        .filter(|n| n.kind != NodeKind::Backdrop || n.collapsed);
    let first = it.next()?;
    let r = world_rect(first);
    let mut min = [r.left(), r.top()];
    let mut max = [r.right(), r.bottom()];
    for n in it {
        let r = world_rect(n);
        min[0] = min[0].min(r.left());
        min[1] = min[1].min(r.top());
        max[0] = max[0].max(r.right());
        max[1] = max[1].max(r.bottom());
    }
    Some((min, max))
}

/// The finder appears as soon as real graph content extends past the visible
/// rectangle, with a small tolerance so a node half on screen does not flicker.
fn content_outside_view(bounds: ([f32; 2], [f32; 2]), view: Rect, zoom: f32) -> bool {
    let margin = 12.0 / zoom.max(0.01);
    bounds.0[0] < view.left() - margin
        || bounds.0[1] < view.top() - margin
        || bounds.1[0] > view.right() + margin
        || bounds.1[1] > view.bottom() + margin
}

/// Pan that puts a world-space point at the centre of the canvas.
fn pan_for_center(canvas: Rect, center: [f32; 2], zoom: f32) -> Vec2 {
    canvas.center() - canvas.min - Vec2::new(center[0], center[1]) * zoom
}

/// How connections are drawn in the node graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoodleStyle {
    Curved,
    Straight,
}

#[derive(Clone, Debug)]
pub struct GraphViewState {
    /// Connection shape, toggled by the two icons in the graph header.
    pub noodle_style: NoodleStyle,
    pub pan: Vec2,
    pub zoom: f32,
    /// Offsets for every node being dragged, so a multi-selection moves as one.
    pub drag: Option<Vec<(NodeId, Vec2)>>,
    /// Connection under the pointer while dragging a node. Dropping there
    /// inserts the dragged node between the two existing ends.
    pub drag_link: Option<(NodeId, usize, NodeId)>,
    /// Pointer samples for the shake-to-remove gesture on a single node.
    shake: Option<ShakeTrack>,
    resize: Option<(NodeId, Vec2)>,
    pub link: Option<(NodeId, Pos2)>,
    /// Nearest compatible input port while dragging a noodle from an output.
    pub link_snap: Option<(NodeId, usize)>,
    /// Reverse drag from a Mask/Matte dot: (target, slot, free end). The free
    /// end is the pointer, or the snapped source output during the drag.
    pub rev_link: Option<(NodeId, usize, Pos2)>,
    /// Nearest compatible source output while dragging backwards from a mask.
    pub rev_link_snap: Option<NodeId>,
    pub menu: Option<(NodeId, Pos2)>,
    /// Node whose title is being edited in place: `(id, draft name)`.
    rename: Option<(NodeId, String)>,
    /// Screen position of the "add tool" menu opened on empty canvas.
    pub add_menu: Option<Pos2>,
    /// Incremented on every opening so egui does not reuse the last, possibly
    /// one-result, popup size for the next full menu.
    pub add_menu_epoch: u64,
    /// Text typed into the Add Tool menu's search field.
    pub add_menu_search: String,
    /// Secondary selection used for marquee selection and framing.
    pub selection: Vec<NodeId>,
    /// Screen-space marquee being dragged: start, current.
    pub marquee: Option<(Pos2, Pos2)>,
    pub needs_fit: bool,
    pub canvas: Rect,
    /// Last pointer position over the graph, in world coordinates. Creation
    /// actions that arrive from the shelf, Tools menu or shortcuts use this so
    /// a new node appears where the artist last pointed on the graph.
    pub last_pointer_world: Option<[f32; 2]>,
    /// Latch so a held Ctrl+Click inserts only one Null.
    null_latch: bool,
    /// Nuke-style saved graph locations and the J menu's screen position.
    bookmarks: Vec<GraphBookmark>,
    bookmark_next: usize,
    bookmark_menu: Option<Pos2>,
}

impl GraphViewState {
    /// True while a gesture is changing graph layout or connections. The app
    /// defers viewer rebuilds during these gestures: node positions and live
    /// noodles do not affect the rendered image, and re-decoding footage on
    /// every pointer-move frame made large stills impossible to drag.
    /// True only for pointer gestures that must defer rendering and autosave.
    /// The rename editor is a text transaction, not a canvas gesture: counting
    /// it here kept `request_repaint()` hot while the Viewer image was frozen.
    pub fn is_interacting(&self) -> bool {
        self.drag.is_some()
            || self.drag_link.is_some()
            || self.link.is_some()
            || self.rev_link.is_some()
            || self.resize.is_some()
    }

    /// True while an in-graph text editor owns keyboard input. The app uses
    /// this before consuming Tab so the tool menu does not steal focus from a
    /// node rename or its own search field.
    pub fn is_text_entry_active(&self) -> bool {
        self.rename.is_some() || self.add_menu.is_some()
    }
}

impl Default for GraphViewState {
    fn default() -> Self {
        GraphViewState {
            noodle_style: NoodleStyle::Curved,
            pan: Vec2::new(30.0, 30.0),
            zoom: 0.85,
            drag: None,
            drag_link: None,
            shake: None,
            resize: None,
            link: None,
            link_snap: None,
            rev_link: None,
            rev_link_snap: None,
            menu: None,
            rename: None,
            add_menu: None,
            add_menu_epoch: 0,
            add_menu_search: String::new(),
            selection: Vec::new(),
            marquee: None,
            needs_fit: true,
            canvas: Rect::NOTHING,
            last_pointer_world: None,
            null_latch: false,
            bookmarks: Vec::new(),
            bookmark_next: 1,
            bookmark_menu: None,
        }
    }
}

impl GraphViewState {
    fn apply_bounds(&mut self, bounds: Option<([f32; 2], [f32; 2])>, rect: Rect) {
        if let Some((min, max)) = bounds {
            let pad = 46.0;
            let w = (max[0] - min[0] + pad * 2.0).max(1.0);
            let h = (max[1] - min[1] + pad * 2.0).max(1.0);
            let z = (rect.width() / w).min(rect.height() / h).clamp(0.2, 1.35);
            self.zoom = z;
            self.pan = Vec2::new(10.0, 10.0) - Vec2::new(min[0] - pad, min[1] - pad) * z;
        }
    }

    pub fn fit(&mut self, graph: &Graph, rect: Rect) {
        self.apply_bounds(graph.bounds(), rect);
    }

    /// Frame a set of nodes, or the whole graph when the set is empty.
    pub fn fit_ids(&mut self, graph: &Graph, ids: &[NodeId], rect: Rect) {
        let mut bounds: Option<([f32; 2], [f32; 2])> = None;
        for id in ids {
            let Some(n) = graph.node(*id) else { continue };
            let r = world_rect(n);
            let next = ([r.left(), r.top()], [r.right(), r.bottom()]);
            bounds = Some(match bounds {
                None => next,
                Some((min, max)) => (
                    [min[0].min(next.0[0]), min[1].min(next.0[1])],
                    [max[0].max(next.1[0]), max[1].max(next.1[1])],
                ),
            });
        }
        if bounds.is_none() {
            self.fit(graph, rect);
        } else {
            self.apply_bounds(bounds, rect);
        }
    }

    pub fn center_world(&self) -> [f32; 2] {
        let c = (self.canvas.center() - self.canvas.min - self.pan) / self.zoom.max(0.01);
        [c.x, c.y]
    }

    /// Placement point for nodes created away from the canvas itself. The most
    /// recent graph cursor wins; before any graph hover, the canvas centre is
    /// the only sensible location.
    pub fn creation_world(&self) -> [f32; 2] {
        self.last_pointer_world.unwrap_or_else(|| self.center_world())
    }

    /// Convert a screen position from the last painted graph frame to world
    /// coordinates. Used when files are dropped into the window: eframe gives
    /// a pointer position but no graph-space information.
    pub fn world_at_screen(&self, p: Pos2) -> [f32; 2] {
        let world = tw(p, self.canvas, self.zoom, self.pan);
        [world.x, world.y]
    }

    /// Pick the node painted under a screen position, honouring collapsed
    /// Backdrops and the same draw order as mouse clicks.
    pub fn node_at_screen(&self, graph: &Graph, p: Pos2) -> Option<NodeId> {
        if !self.canvas.contains(p) {
            return None;
        }
        let hidden = graph.hidden_ids();
        hit_node(graph, &hidden, p, self.canvas, self.zoom, self.pan)
    }

    /// Closing must also clear the filter: leaving it would reopen a tiny
    /// one-result menu the next time the user right-clicks.
    fn close_add_menu(&mut self) {
        self.add_menu = None;
        self.add_menu_search.clear();
    }

    /// Save the current graph centre and zoom. Ctrl+J uses this.
    fn add_bookmark(&mut self) {
        let center = self.center_world();
        self.bookmarks.push(GraphBookmark {
            name: format!("Bookmark {}", self.bookmark_next),
            center,
            zoom: self.zoom,
        });
        self.bookmark_next += 1;
    }

    /// Recall a bookmark so its saved world point lands at the canvas centre.
    fn recall_bookmark(&mut self, index: usize) {
        let Some(bookmark) = self.bookmarks.get(index).cloned() else {
            return;
        };
        self.zoom = bookmark.zoom;
        self.pan = pan_for_center(self.canvas, bookmark.center, bookmark.zoom);
    }

    fn remove_bookmark(&mut self, index: usize) {
        if index < self.bookmarks.len() {
            self.bookmarks.remove(index);
        }
    }
}

/// Draw the small Nuke-style overview. Returns a world-space centre when the
/// artist clicked or dragged inside it, so the caller can pan the canvas.
fn draw_finder(
    ui: &mut egui::Ui,
    canvas: Rect,
    finder: &FinderView,
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    selected: Option<NodeId>,
    selection: &[NodeId],
    zoom: f32,
    pan: Vec2,
) -> Option<[f32; 2]> {
    let gold = Color32::from_rgb(232, 190, 64);
    let mut navigate = None;
    egui::Area::new(egui::Id::new("graph_finder"))
        .fixed_pos(finder.panel.min)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            let (r, response) =
                ui.allocate_exact_size(finder.panel.size(), Sense::click_and_drag());
            let p = ui.painter();
            p.rect_filled(r, Rounding::same(3.0), Color32::from_rgb(84, 84, 84));
            p.rect_stroke(r, Rounding::same(3.0), Stroke::new(1.5_f32, gold));
            p.rect_filled(finder.inner, 0.0, Color32::from_rgb(72, 72, 72));

            for n in &graph.nodes {
                if hidden.contains(&n.id) {
                    continue;
                }
                let nr = finder.rect(world_rect(n));
                let (color, min) = if n.kind == NodeKind::Backdrop && !n.collapsed {
                    (Color32::from_white_alpha(42), Vec2::new(2.0, 1.0))
                } else if selected == Some(n.id) || selection.contains(&n.id) {
                    (gold, Vec2::new(3.0, 2.0))
                } else {
                    (Color32::from_rgb(218, 218, 226), Vec2::new(2.0, 1.5))
                };
                let mark = Rect::from_center_size(
                    nr.center(),
                    Vec2::new(nr.width().max(min.x), nr.height().max(min.y)),
                );
                p.rect_filled(mark, 0.0, color);
            }

            let vmin = tw(canvas.min, canvas, zoom, pan);
            let vmax = tw(canvas.max, canvas, zoom, pan);
            let view = Rect::from_min_max(
                finder.point([vmin.x, vmin.y]),
                finder.point([vmax.x, vmax.y]),
            );
            let clipped = view.intersect(finder.inner);
            if clipped.width() > 0.0 && clipped.height() > 0.0 {
                p.rect_filled(
                    clipped,
                    0.0,
                    Color32::from_rgba_unmultiplied(232, 190, 64, 36),
                );
                p.rect_stroke(clipped, 0.0, Stroke::new(1.5_f32, gold));
            }

            if response.clicked() || response.dragged() {
                if let Some(pos) = response.interact_pointer_pos() {
                    navigate = Some(finder.world_at(pos));
                }
            }
            response.on_hover_text("Graph finder — click or drag to move the view");
        });
    navigate
}

/// J opens this popup; Ctrl+J adds the current view. Clicking a bookmark
/// recalls it, and the small cross removes one.
fn draw_bookmark_menu(ui: &mut egui::Ui, st: &mut GraphViewState) -> bool {
    let menu_id = egui::Id::new("graph_bookmark_menu");
    let mut close = false;
    let mut add = false;
    let mut recall = None;
    let mut remove = None;
    let pos = st
        .bookmark_menu
        .unwrap_or_else(|| ui.ctx().screen_rect().center());
    egui::Area::new(menu_id)
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(216.0);
                ui.label(
                    egui::RichText::new("Graph Bookmarks")
                        .size(theme::scaled(10.5))
                        .color(theme::TEXT_DIM)
                        .strong(),
                );
                ui.separator();
                if st.bookmarks.is_empty() {
                    ui.label(
                        egui::RichText::new("No bookmarks yet")
                            .size(theme::scaled(10.0))
                            .color(theme::TEXT_DIM),
                    );
                    ui.label(
                        egui::RichText::new("Ctrl+J saves this view")
                            .size(theme::scaled(9.0))
                            .color(theme::TEXT_FAINT),
                    );
                } else {
                    for (i, bookmark) in st.bookmarks.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.button(&bookmark.name).clicked() {
                                recall = Some(i);
                            }
                            if ui.small_button("×").on_hover_text("Remove bookmark").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                }
                ui.separator();
                if ui.button("Add Bookmark  (Ctrl+J)").clicked() {
                    add = true;
                }
            });
        });

    if add {
        st.add_bookmark();
    }
    if let Some(i) = recall {
        st.recall_bookmark(i);
        close = true;
    }
    if let Some(i) = remove {
        st.remove_bookmark(i);
    }
    if dismiss_popup(ui, menu_id) {
        close = true;
    }
    close
}

/// A fresh egui Area id for each opening. egui keeps an Area's last size while
/// it exists, so reusing one id after a filtered search reopened the menu at
/// that tiny height.
fn add_menu_id(epoch: u64) -> egui::Id {
    egui::Id::new(("graph_add_menu", epoch))
}

fn world_rect(n: &Node) -> Rect {
    let s = n.size();
    Rect::from_min_size(Pos2::new(n.pos[0], n.pos[1]), Vec2::new(s[0], s[1]))
}

/// `f32::clamp` panics when `min > max`. At low zoom a node's on-screen height
/// can be smaller than the preferred 12 px title strip (a 34 px Switch at the
/// 0.18 minimum is only 6.12 px tall), so lower the floor to the space that
/// actually exists instead of letting a wheel zoom-out close the application.
fn clamp_header_height(value: f32, available: f32) -> f32 {
    crate::util::clamp_f32(value, 12.0, available.max(0.0))
}

/// Preferred title-strip height in graph space. 3D Scene is a socket hub, so
/// its header grows with the tile instead of staying a thin 21 px ribbon; a
/// default scene keeps the usual compact strip.
fn header_height_world(n: &Node) -> f32 {
    let two_line = n.name.contains('\n');
    let base: f32 = if two_line { 32.0 } else { 21.0 };
    if n.kind == NodeKind::Scene3D {
        base.max((n.size()[1] * 0.46).min(54.0))
    } else {
        base
    }
}

/// Screen-space title strip of a node. Double-clicking here edits the node
/// name; double-clicking the body keeps the older Send-to-Viewer behaviour.
fn node_header_rect(n: &Node, r: Rect, zoom: f32) -> Rect {
    let hh = clamp_header_height(header_height_world(n) * zoom, r.height());
    Rect::from_min_size(r.min, Vec2::new(r.width(), hh))
}

fn null_radius(r: Rect) -> f32 {
    (r.width() * 0.43).max(3.0)
}

/// The thick open/close arrow lives in the title strip of every Backdrop: the
/// frame's own header while it is open, the group tile's header once closed.
fn hit_group_arrow(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<NodeId> {
    graph.nodes.iter().rev().find_map(|n| {
        if n.kind != NodeKind::Backdrop || hidden.contains(&n.id) {
            return None;
        }
        let r = sr(world_rect(n), rect, zoom, pan);
        let header = if n.collapsed {
            node_header_rect(n, r, zoom)
        } else {
            grouping::frame_header_rect(r, zoom)
        };
        grouping::arrow_hit_rect(header, zoom)
            .contains(p)
            .then_some(n.id)
    })
}

/// The fold arrow in a source node's title strip. It shares the Backdrop
/// arrow's geometry and hit area, so the gesture is familiar and forgiving.
fn hit_preview_arrow(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<NodeId> {
    graph.nodes.iter().rev().find_map(|n| {
        if !n.kind.shows_source_thumbnail() || hidden.contains(&n.id) {
            return None;
        }
        let r = sr(world_rect(n), rect, zoom, pan);
        let header = node_header_rect(n, r, zoom);
        grouping::arrow_hit_rect(header, zoom)
            .contains(p)
            .then_some(n.id)
    })
}

/// Ids a drag must actually move. A closed group carries its frozen contents,
/// exactly like dragging the open frame does.
fn drag_set(graph: &Graph, ids: &[NodeId]) -> Vec<NodeId> {
    let mut out: Vec<NodeId> = ids.to_vec();
    for id in ids {
        let Some(n) = graph.node(*id) else { continue };
        if !n.is_collapsed_group() {
            continue;
        }
        for m in &n.members {
            if !out.contains(m) && graph.node(*m).is_some() {
                out.push(*m);
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PortSide {
    Top,
    Left,
    Right,
}

/// The Viewer's A and B buffers both enter from the top. B is hidden until
/// comparison is enabled, because without it there is nothing to compare.
fn viewer_port_visible(n: &Node, i: usize) -> bool {
    n.kind != NodeKind::Viewer || i == 0 || n.b("compare")
}

fn input_side(label: &str) -> PortSide {
    match label {
        // The primary In entry always enters from above, including FileOut
        // and Null. Source is the OFX equivalent of Input.
        "Input" | "Source" | "Background" | "B" | "CAM" => PortSide::Top,
        "Mask" | "Matte" => PortSide::Right,
        _ => PortSide::Left,
    }
}

/// 3D Material keeps its stored socket order for project compatibility, but
/// the graph draws DISP last: alpha first, then the PBR channels, displacement
/// at the bottom where it reads as the final modifier.
fn material_visual_rank(i: usize) -> Option<usize> {
    match i {
        MATERIAL_CUTOFF_SLOT => Some(0),
        MATERIAL_COLOR_SLOT => Some(1),
        MATERIAL_METAL_SLOT => Some(2),
        MATERIAL_ROUGH_SLOT => Some(3),
        MATERIAL_HEIGHT_SLOT => Some(4),
        _ => None,
    }
}

fn input_port(n: &Node, i: usize) -> (PortSide, Pos2) {
    let r = world_rect(n);
    let labels = n.input_labels();
    let label = labels.get(i).map(String::as_str).unwrap_or("Input");
    // Switch fans its numbered inputs across the top so up to ten of them
    // stay distinguishable without stacking on one edge.
    let side_of = |l: &str| {
        if n.kind == NodeKind::MultiMerge {
            if l == "Background" {
                PortSide::Top
            } else if l.starts_with("Mask") {
                PortSide::Right
            } else {
                PortSide::Left
            }
        } else if matches!(
            n.kind,
            NodeKind::Switch | NodeKind::Viewer | NodeKind::ContactSheet
        ) {
            PortSide::Top
        } else {
            input_side(l)
        }
    };
    let side = side_of(label);
    let same_side: Vec<usize> = labels
        .iter()
        .enumerate()
        .filter(|(_, l)| side_of(l) == side)
        .map(|(idx, _)| idx)
        .collect();
    let rank = if n.kind == NodeKind::Material3D {
        material_visual_rank(i)
            .unwrap_or_else(|| same_side.iter().position(|idx| *idx == i).unwrap_or(0))
    } else {
        same_side.iter().position(|idx| *idx == i).unwrap_or(0)
    };
    let k = same_side.len().max(1) as f32;
    let pos = match side {
        PortSide::Top => Pos2::new(
            r.left() + r.width() * (rank as f32 + 1.0) / (k + 1.0),
            r.top(),
        ),
        PortSide::Right => Pos2::new(
            r.right(),
            r.top() + r.height() * (rank as f32 + 1.0) / (k + 1.0),
        ),
        PortSide::Left => Pos2::new(
            r.left(),
            r.top() + r.height() * (rank as f32 + 1.0) / (k + 1.0),
        ),
    };
    (side, pos)
}

fn port_in_world(n: &Node, i: usize) -> Pos2 {
    input_port(n, i).1
}

fn port_out_world(n: &Node) -> Pos2 {
    let r = world_rect(n);
    Pos2::new(r.center().x, r.bottom())
}

fn port_caption(n: &Node, i: usize) -> String {
    if n.kind == NodeKind::MultiMerge {
        return match n.input_labels().get(i).map(String::as_str) {
            Some("Background") => "BG".into(),
            Some(label) if label.starts_with("Mask") => {
                format!("M{}", label.trim_start_matches("Mask"))
            }
            Some(label) => label.to_string(),
            None => "IN".into(),
        };
    }
    // Speck, SpeckColor and 3D Material have many differently named inputs.
    // Their captions must name the actual socket; collapsing them all to "IN"
    // makes the node impossible to wire correctly.
    if matches!(
        n.kind,
        NodeKind::Speck | NodeKind::SpeckColor | NodeKind::Material3D
    ) {
        return n
            .input_labels()
            .get(i)
            .cloned()
            .unwrap_or_else(|| "IN".into());
    }
    if matches!(n.kind, NodeKind::Switch | NodeKind::ContactSheet) {
        return (i + 1).to_string();
    }
    if n.kind == NodeKind::Viewer {
        return n.input_labels().get(i).cloned().unwrap_or_else(|| "A".into());
    }
    let labels = n.input_labels();
    match labels.get(i).map(String::as_str).unwrap_or("") {
        "Background" | "B" => "BG".into(),
        "Mask" | "Matte" => "M".into(),
        "Foreground" | "A" | "Source" => "FG".into(),
        "CAM" => "CAM".into(),
        // Defocus and Relight 2D take a real depth pass; collapsing it to
        // "IN" makes the Z socket indistinguishable from the beauty input.
        "Z" => "Z".into(),
        _ => "IN".into(),
    }
}

fn ts(p: Pos2, rect: Rect, zoom: f32, pan: Vec2) -> Pos2 {
    rect.min + (p.to_vec2() * zoom + pan)
}

fn tw(p: Pos2, rect: Rect, zoom: f32, pan: Vec2) -> Pos2 {
    let v = (p - rect.min - pan) / zoom.max(0.01);
    Pos2::new(v.x, v.y)
}

fn sr(r: Rect, rect: Rect, zoom: f32, pan: Vec2) -> Rect {
    Rect::from_min_size(
        ts(r.min, rect, zoom, pan),
        Vec2::new(r.width() * zoom, r.height() * zoom),
    )
}

/// A closed Backdrop is a real node on the canvas: it is picked, dragged and
/// renamed like any other tile. An open frame stays behind its contents.
fn picks_as_node(n: &Node) -> bool {
    n.kind != NodeKind::Backdrop || n.collapsed
}

fn hit_node(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<NodeId> {
    graph
        .nodes
        .iter()
        .rev()
        .filter(|n| !hidden.contains(&n.id))
        .find(|n| picks_as_node(n) && sr(world_rect(n), rect, zoom, pan).contains(p))
        .map(|n| n.id)
}

fn hit_header(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<NodeId> {
    graph.nodes.iter().rev().find_map(|n| {
        if hidden.contains(&n.id) || !picks_as_node(n) {
            return None;
        }
        let r = sr(world_rect(n), rect, zoom, pan);
        node_header_rect(n, r, zoom).contains(p).then_some(n.id)
    })
}

/// Backdrops are behind the nodes they group, so they are picked only when no
/// regular node is under the pointer. A closed group is a tile, not a frame,
/// and is picked by `hit_node` instead.
fn hit_backdrop(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<NodeId> {
    graph
        .nodes
        .iter()
        .rev()
        .filter(|n| !hidden.contains(&n.id))
        .find(|n| {
            n.kind == NodeKind::Backdrop
                && !n.collapsed
                && sr(world_rect(n), rect, zoom, pan).contains(p)
        })
        .map(|n| n.id)
}

/// An open Backdrop is selected (click or drag) only through its title bar.
/// Its body stays canvas so a marquee drawn inside the frame selects the nodes
/// it holds; the bottom-right corner remains reserved for resizing.
fn hit_backdrop_title(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<NodeId> {
    graph
        .nodes
        .iter()
        .rev()
        .filter(|n| !hidden.contains(&n.id))
        .find(|n| {
            n.kind == NodeKind::Backdrop
                && !n.collapsed
                && grouping::frame_header_rect(
                    sr(world_rect(n), rect, zoom, pan),
                    zoom,
                )
                .contains(p)
        })
        .map(|n| n.id)
}

fn hit_backdrop_resize(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<(NodeId, Vec2)> {
    for n in graph.nodes.iter().rev() {
        if n.kind != NodeKind::Backdrop || n.collapsed || hidden.contains(&n.id) {
            continue;
        }
        let corner = world_rect(n).right_bottom();
        if ts(corner, rect, zoom, pan).distance(p) <= 14.0 {
            return Some((n.id, tw(p, rect, zoom, pan).to_vec2() - corner.to_vec2()));
        }
    }
    None
}

/// Original dots were `(4 * zoom).clamp(2.5, 5.0)`. Show 1.5x that size so
/// ports stay easy to see without the oversized 2x dots from the last pass.
fn port_dot_radius(zoom: f32) -> f32 {
    (6.0 * zoom).clamp(3.75, 7.5)
}

fn hit_port(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<NodeId> {
    graph
        .nodes
        .iter()
        .rev()
        .find(|n| {
            !n.kind.is_output()
                && n.kind != NodeKind::Backdrop
                && !hidden.contains(&n.id)
                && ts(port_out_world(n), rect, zoom, pan).distance(p) <= 18.0
        })
        .map(|n| n.id)
}

/// The blue Mask/Matte dot is small on screen and sits on the node's right
/// edge where it is easy to confuse with the node body. Give it a noticeably
/// wider grab area than the other input dots.
fn input_hit_radius(n: &Node, slot: usize) -> f32 {
    let labels = n.input_labels();
    let label = labels.get(slot).map(String::as_str).unwrap_or("");
    if matches!(label, "Mask" | "Matte") {
        24.0
    } else {
        17.0
    }
}

fn is_mask_input(n: &Node, slot: usize) -> bool {
    matches!(
        n.input_labels().get(slot).map(String::as_str).unwrap_or(""),
        "Mask" | "Matte"
    )
}

fn hit_input_port(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<(NodeId, usize)> {
    for n in graph.nodes.iter().rev() {
        if hidden.contains(&n.id) {
            continue;
        }
        for (i, _) in n.inputs.iter().enumerate() {
            if !viewer_port_visible(n, i) {
                continue;
            }
            if ts(port_in_world(n, i), rect, zoom, pan).distance(p) <= input_hit_radius(n, i) {
                return Some((n.id, i));
            }
        }
    }
    None
}

/// Pick only a Mask/Matte dot. Used to start a reverse connection drag; the
/// ordinary input hit test is still used for Alt+click disconnect.
fn hit_mask_port(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<(NodeId, usize)> {
    for n in graph.nodes.iter().rev() {
        if hidden.contains(&n.id) {
            continue;
        }
        for (i, _) in n.inputs.iter().enumerate() {
            if !viewer_port_visible(n, i) || !is_mask_input(n, i) {
                continue;
            }
            if ts(port_in_world(n, i), rect, zoom, pan).distance(p) <= input_hit_radius(n, i) {
                return Some((n.id, i));
            }
        }
    }
    None
}

/// Find the closest input port within a generous magnetic radius. Only ports
/// that can legally receive `from` are considered.
fn nearest_input_port(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
    from: NodeId,
    radius: f32,
) -> Option<(NodeId, usize, Pos2)> {
    let mut best: Option<(NodeId, usize, Pos2, f32)> = None;
    for n in &graph.nodes {
        if hidden.contains(&n.id) || !picks_as_node(n) || !graph.can_connect(from, n.id) {
            continue;
        }
        for (slot, _) in n.inputs.iter().enumerate() {
            if !viewer_port_visible(n, slot) {
                continue;
            }
            let sp = ts(port_in_world(n, slot), rect, zoom, pan);
            let dist = sp.distance(p);
            if dist <= radius
                && best
                    .as_ref()
                    .map(|(_, _, _, best_dist)| dist < *best_dist)
                    .unwrap_or(true)
            {
                best = Some((n.id, slot, sp, dist));
            }
        }
    }
    best.map(|(id, slot, sp, _)| (id, slot, sp))
}

/// Mirror of `nearest_input_port`: while dragging backwards from an input,
/// find the closest output that could legally feed it.
fn nearest_output_port(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
    to: NodeId,
    radius: f32,
) -> Option<(NodeId, Pos2)> {
    let mut best: Option<(NodeId, Pos2, f32)> = None;
    for n in &graph.nodes {
        if n.kind.is_output()
            || n.kind == NodeKind::Backdrop
            || hidden.contains(&n.id)
            || !graph.can_connect(n.id, to)
        {
            continue;
        }
        let sp = ts(port_out_world(n), rect, zoom, pan);
        let dist = sp.distance(p);
        if dist <= radius
            && best
                .as_ref()
                .map(|(_, _, best_dist)| dist < *best_dist)
                .unwrap_or(true)
        {
            best = Some((n.id, sp, dist));
        }
    }
    best.map(|(id, sp, _)| (id, sp))
}

/// While dragging backwards from a mask dot, dropping on a source node's body
/// is as valid as hitting its green output dot. This is the reverse of the
/// existing "drop a mask node on a body" shortcut.
fn reverse_source_target(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    to: NodeId,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<(NodeId, Pos2)> {
    let from = hit_node(graph, hidden, p, rect, zoom, pan)?;
    let source = graph.node(from)?;
    if source.kind.is_output()
        || source.kind == NodeKind::Backdrop
        || !graph.can_connect(from, to)
    {
        return None;
    }
    Some((from, ts(port_out_world(source), rect, zoom, pan)))
}

/// Dropping a mask-source node onto another node's body targets its Mask
/// input, so a matte can be wired without hunting for the small side port.
fn mask_drop_target(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    from: NodeId,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<(NodeId, usize, Pos2)> {
    if !graph.node(from)?.kind.is_mask_source() {
        return None;
    }
    let to = hit_node(graph, hidden, p, rect, zoom, pan)?;
    if !graph.can_connect(from, to) {
        return None;
    }
    let target = graph.node(to)?;
    let slot = if target.kind == NodeKind::MultiMerge {
        // MultiMerge has one matte per FG. Dropping a Roto on the tile body
        // fills the first free numbered matte rather than a removed global one.
        let pairs = multimerge_foreground_count(target.inputs.len());
        (0..pairs)
            .map(multimerge_fg_mask_slot)
            .find(|slot| target.inputs.get(*slot).copied().flatten().is_none())?
    } else {
        let slot = target.kind.mask_slot();
        if slot == usize::MAX || slot >= target.inputs.len() {
            return None;
        }
        slot
    };
    let sp = ts(port_in_world(target, slot), rect, zoom, pan);
    Some((to, slot, sp))
}

/// Offsets from the drag pointer to each node's top-left. Applying the same
/// pointer position to all offsets later preserves the selection's layout.
fn drag_offsets(
    graph: &Graph,
    ids: &[NodeId],
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Vec<(NodeId, Vec2)> {
    let world = tw(p, rect, zoom, pan).to_vec2();
    ids.iter()
        .filter_map(|id| {
            graph
                .node(*id)
                .map(|n| (*id, world - world_rect(n).min.to_vec2()))
        })
        .collect()
}

fn set_backdrop_size(n: &mut Node, w: f32, h: f32) {
    let w = w.clamp(120.0, 4000.0);
    let h = h.clamp(100.0, 4000.0);
    if let Some(p) = n.param_mut("width") {
        p.value = crate::model::Value::Float(w);
    }
    if let Some(p) = n.param_mut("height") {
        p.value = crate::model::Value::Float(h);
    }
}

/// Nodes whose centre sits inside a Backdrop move when the Backdrop moves.
/// Nested Backdrops are not treated as content, so frames never fight over a
/// node when dragged.
fn nodes_in_backdrop(graph: &Graph, backdrop: NodeId) -> Vec<NodeId> {
    let Some(frame) = graph.node(backdrop) else {
        return Vec::new();
    };
    if frame.kind != NodeKind::Backdrop {
        return Vec::new();
    }
    let area = world_rect(frame);
    graph
        .nodes
        .iter()
        .filter(|n| {
            n.id != backdrop
                && n.kind != NodeKind::Backdrop
                && area.contains(world_rect(n).center())
        })
        .map(|n| n.id)
        .collect()
}

fn port_color(node: &Node, slot: usize) -> Color32 {
    let labels = node.input_labels();
    let label = labels.get(slot).map(String::as_str).unwrap_or("");
    // MultiMerge has numbered FG/Mask pairs instead of Merge's named sockets.
    // Reuse Merge's colours so an FG always reads yellow and a matte blue.
    if node.kind == NodeKind::MultiMerge {
        return if label.starts_with("Mask") {
            theme::PORT_MASK
        } else if label.starts_with("FG") {
            theme::PORT_FOREGROUND
        } else if label == "Background" {
            theme::PORT_BACKGROUND
        } else {
            theme::PORT
        };
    }
    match label {
        "Foreground" | "A" | "Source" => theme::PORT_FOREGROUND,
        "Background" | "B" => theme::PORT_BACKGROUND,
        "Mask" | "Matte" => theme::PORT_MASK,
        // The camera socket of a 3D Scene hub is data, not another object.
        "CAM" => Color32::from_rgb(255, 214, 92),
        _ => theme::PORT,
    }
}

/// Established noodles are deliberately neutral grey. Socket roles stay on
/// the port dots, so a wire entering a red Background socket cannot be
/// mistaken for an error indicator.
fn noodle_color(_node: &Node, _slot: usize) -> Color32 {
    theme::PORT
}

pub fn show(
    ui: &mut egui::Ui,
    st: &mut GraphViewState,
    graph: &mut Graph,
    selected: Option<NodeId>,
    selection: &[NodeId],
    viewer: Option<NodeId>,
    thumbs: &HashMap<NodeId, egui::TextureHandle>,
    actions: &mut Vec<Action>,
    project_dir: Option<&Path>,
) {
    let rect = ui.available_rect_before_wrap();
    st.canvas = rect;
    if rect.width() < 20.0 || rect.height() < 20.0 {
        return;
    }
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::BG_CANVAS);

    if st.needs_fit {
        st.fit(graph, rect);
        st.needs_fit = false;
    }

    let (pointer, press_origin, primary_down, primary_released) = ui.input(|i| {
        (
            i.pointer.hover_pos(),
            i.pointer.press_origin(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
        )
    });
    // click_and_drag starts after egui's motion threshold. By then the
    // pointer may have left the pressed node, especially on a slow UI frame.
    let drag_origin = press_origin.or(pointer);

    // Make graph gestures follow the app's authoritative selection, and drop
    // any gesture whose pointer-up event was delivered outside this widget.
    // The release frame itself is left for the end-drag block below.
    if should_clear_pointer_gesture(primary_down, primary_released) {
        clear_pointer_gesture(st);
    }
    sync_selection_from_app(st, selected, selection);

    // Contents of every closed group. Membership is frozen when a frame is
    // closed, so this set stays stable while nodes are dragged.
    let hidden = graph.hidden_ids();

    // The finder lives in the lower-right corner and only appears when real
    // graph content extends beyond the visible rectangle.
    let content_bounds = graph_content_bounds(graph, &hidden);
    let finder = content_bounds.map(|b| FinderView::new(rect, b));
    let view_world = Rect::from_min_max(
        tw(rect.min, rect, st.zoom, st.pan),
        tw(rect.max, rect, st.zoom, st.pan),
    );
    let finder_visible = content_bounds
        .map(|b| content_outside_view(b, view_world, st.zoom))
        .unwrap_or(false);
    let finder_hit = finder_visible
        && pointer.map_or(false, |p| finder.is_some_and(|f| f.panel.contains(p)));

    // The app consumes Tab before the menu bar so a button there cannot keep
    // focus and steal the key. This is the in-canvas fallback for contexts
    // that draw the graph without going through the main shortcuts pass.
    // J opens the bookmark menu; Ctrl/Cmd+J saves the current view.
    let focused = ui.ctx().memory(|m| m.focused().is_some());
    let tab_key = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab));
    if tab_key {
        let at = pointer
            .filter(|p| rect.contains(*p) && !finder_hit)
            .unwrap_or_else(|| Pos2::new(rect.center().x, rect.top() + 120.0));
        open_add_tool_menu(st, at);
    }
    let bookmark_key = ui.input(|i| i.key_pressed(egui::Key::J));
    if !focused && bookmark_key {
        let command = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
        let alt = ui.input(|i| i.modifiers.alt);
        let at = pointer
            .filter(|p| rect.contains(*p))
            .unwrap_or_else(|| Pos2::new(rect.center().x, rect.bottom() - 260.0));
        let at = Pos2::new(
            at.x.min(rect.right() - 226.0).max(rect.left() + 4.0),
            at.y.min(rect.bottom() - 260.0).max(rect.top() + 4.0),
        );
        if command && !alt {
            st.add_bookmark();
            st.bookmark_menu = Some(at);
        } else if !command && !alt {
            st.bookmark_menu = if st.bookmark_menu.is_some() {
                None
            } else {
                Some(at)
            };
        }
    }

    // Ctrl/Cmd+Space is the fullscreen viewer shortcut. A held Space with any
    // modifier must not pan the graph if a key-up event is swallowed.
    let space = ui.input(|i| {
        i.key_down(egui::Key::Space)
            && !i.modifiers.alt
            && !i.modifiers.ctrl
            && !i.modifiers.command
    });
    let mut null_inserted = false;
    // Check the held button rather than a one-frame click event: modified
    // clicks are routed differently across hosts. The latch avoids inserting
    // more than one Null while the button stays down.
    let ctrl_down = ui.input(|i| {
        i.modifiers.ctrl && i.pointer.button_down(egui::PointerButton::Primary)
    });
    if !ctrl_down || finder_hit {
        st.null_latch = false;
    } else if !st.null_latch {
        if let Some(p) = pointer {
            null_inserted = insert_null(graph, &hidden, st, actions, (p, rect, st.zoom, st.pan));
        }
        st.null_latch = true;
    }

    // ---- background grid ------------------------------------------------
    let mut zoom = st.zoom;
    let mut pan = st.pan;
    let step = 40.0 * zoom;
    if step > 7.0 {
        let dot = Color32::from_rgb(58, 58, 58);
        let start_x = rect.left() + pan.x.rem_euclid(step);
        let start_y = rect.top() + pan.y.rem_euclid(step);
        let mut y = start_y;
        let mut ny = 0;
        while y < rect.bottom() && ny < 200 {
            let mut x = start_x;
            let mut nx = 0;
            while x < rect.right() && nx < 200 {
                painter.circle_filled(Pos2::new(x, y), 0.9, dot);
                x += step;
                nx += 1;
            }
            y += step;
            ny += 1;
        }
    }

    // ---- zoom about the cursor -----------------------------------------
    if resp.hovered() && !finder_hit {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll.abs() > 0.0 {
            if let Some(p) = pointer {
                let old = zoom;
                let new = (old * (1.0 + scroll * 0.0018)).clamp(0.18, 3.0);
                let world = tw(p, rect, old, pan);
                st.pan = p - rect.min - world.to_vec2() * new;
                st.zoom = new;
                zoom = new;
                pan = st.pan;
            }
        }
    }

    // ---- pan ------------------------------------------------------------
    if !finder_hit
        && (resp.dragged_by(egui::PointerButton::Middle)
            || (resp.dragged_by(egui::PointerButton::Primary) && space))
    {
        st.pan += resp.drag_delta();
        pan = st.pan;
    }

    if resp.hovered() && !finder_hit {
        if let Some(p) = pointer {
            let world = tw(p, rect, zoom, pan);
            st.last_pointer_world = Some([world.x, world.y]);
        }
    }

    // ---- begin drag -----------------------------------------------------
    // Alt-click only means "unlink" while the pointer is on a port. A stuck
    // Alt modifier must not stop nodes from being dragged on the canvas.
    let alt = ui.input(|i| i.modifiers.alt);
    let over_port = drag_origin.map_or(false, |p| {
        hit_port(graph, &hidden, p, rect, zoom, pan).is_some()
            || hit_mask_port(graph, &hidden, p, rect, zoom, pan).is_some()
            || hit_input_port(graph, &hidden, p, rect, zoom, pan).is_some()
    });
    let finder_start_hit = finder_visible
        && drag_origin.map_or(false, |p| finder.is_some_and(|f| f.panel.contains(p)));
    let ctrl = ui.input(|i| i.modifiers.ctrl);
    if resp.drag_started_by(egui::PointerButton::Primary)
        && can_start_node_drag(space, alt, over_port, ctrl)
        && !finder_start_hit
    {
        // A text field in the inspector keeps keyboard focus after an edit.
        // Clicking the canvas must give it back, otherwise the global
        // shortcuts (including Ctrl+C / Ctrl+V) all early-out on focus.
        if let Some(focused) = ui.memory(|m| m.focused()) {
            ui.memory_mut(|m| m.surrender_focus(focused));
        }
        st.drag_link = None;
        st.shake = None;
        if let Some(p) = drag_origin {
            if let Some(id) = hit_port(graph, &hidden, p, rect, zoom, pan) {
                st.link = Some((id, p));
                st.link_snap = None;
            } else if let Some((target, slot)) = hit_mask_port(graph, &hidden, p, rect, zoom, pan) {
                // Dragging from the blue dot builds the same connection in
                // reverse: pick a source output, then drop on it.
                st.rev_link = Some((target, slot, p));
                st.rev_link_snap = None;
            } else if let Some((id, off)) =
                hit_backdrop_resize(graph, &hidden, p, rect, zoom, pan)
            {
                st.resize = Some((id, off));
            } else if hit_group_arrow(graph, &hidden, p, rect, zoom, pan).is_some()
                || hit_preview_arrow(graph, &hidden, p, rect, zoom, pan).is_some()
            {
                // These act on click; pressing them must not drag the node.
            } else if let Some(id) = hit_node(graph, &hidden, p, rect, zoom, pan) {
                let shift = ui.input(|i| i.modifiers.shift);
                // Dragging any node in a multi-selection keeps the whole
                // selection's relative layout. A plain click on an unselected
                // node still reduces the selection to that node.
                let ids = if st.selection.contains(&id) && st.selection.len() > 1 {
                    st.selection.clone()
                } else {
                    if shift {
                        if let Some(pos) = st.selection.iter().position(|x| *x == id) {
                            st.selection.remove(pos);
                        } else {
                            st.selection.push(id);
                        }
                    } else {
                        st.selection.clear();
                        st.selection.push(id);
                    }
                    vec![id]
                };
                st.drag = Some(drag_offsets(graph, &drag_set(graph, &ids), p, rect, zoom, pan));
                let shakeable = graph.node(id).is_some_and(|n| {
                    n.kind != NodeKind::Backdrop && n.kind != NodeKind::Viewer
                });
                if ids.len() == 1 && shakeable {
                    st.shake = Some(ShakeTrack::default());
                }
                if st.selection.len() > 1 {
                    actions.push(Action::SelectMany(st.selection.clone()));
                } else {
                    actions.push(Action::Select(id));
                }
            } else if let Some(id) = hit_backdrop_title(graph, &hidden, p, rect, zoom, pan) {
                // The title bar grabs the frame and everything it contains;
                // the body stays canvas for marquee selection of its nodes.
                let mut ids = vec![id];
                ids.extend(nodes_in_backdrop(graph, id));
                st.drag = Some(drag_offsets(graph, &ids, p, rect, zoom, pan));
                st.selection.clear();
                st.selection.push(id);
                actions.push(Action::Select(id));
            } else {
                st.marquee = Some((p, p));
                if !ui.input(|i| i.modifiers.shift) {
                    st.selection.clear();
                }
            }
        }
    }

    // ---- update drag ----------------------------------------------------
    if resp.dragged_by(egui::PointerButton::Primary)
        || resp.drag_stopped_by(egui::PointerButton::Primary)
    {
        // Apply the final release position too: movement and release can be
        // delivered together, when dragged_by() is already false.
        if let (Some(drag), Some(p)) = (st.drag.as_ref(), pointer) {
            for &(id, off) in drag {
                let wp = tw(p, rect, zoom, pan) - off;
                if let Some(n) = graph.node_mut(id) {
                    n.pos = [wp.x, wp.y];
                }
            }
        }
        let dragged_id = st
            .drag
            .as_ref()
            .and_then(|drag| drag.first().map(|(id, _)| *id));
        let now = ui.input(|i| i.time);
        if let (Some(track), Some(p)) = (st.shake.as_mut(), pointer) {
            track.samples.push((now, p.to_vec2()));
            if track.samples.len() > 48 {
                let excess = track.samples.len() - 48;
                track.samples.drain(..excess);
            }
            if track.disconnect.is_none() && shake_detected(&track.samples) {
                if let Some(id) = dragged_id {
                    track.disconnect = Some(id);
                }
            }
            if track.disconnect.is_some() {
                painter.text(
                    p + Vec2::new(12.0, -18.0),
                    Align2::LEFT_BOTTOM,
                    "release to disconnect",
                    FontId::proportional(theme::scaled(11.0)),
                    theme::PORT_FOREGROUND,
                );
            }
        }

        // A dragged node can be dropped onto an existing noodle. Ignore the
        // noodles touching the dragged nodes so they cannot insert into
        // themselves.
        if let Some(drag) = st.drag.as_ref() {
            let excluded: Vec<NodeId> = drag.iter().map(|(id, _)| *id).collect();
            st.drag_link = pointer.and_then(|p| {
                hit_noodle_excluding(graph, &hidden, p, rect, zoom, pan, &excluded, st.noodle_style)
            });
        }
        if let (Some((id, off)), Some(p)) = (st.resize, pointer) {
            let wp = tw(p, rect, zoom, pan) - off;
            if let Some(n) = graph.node_mut(id) {
                let origin = n.pos;
                set_backdrop_size(n, wp.x - origin[0], wp.y - origin[1]);
            }
        }
        if let Some((id, _)) = st.link {
            if let Some(p) = pointer {
                let snap = nearest_input_port(graph, &hidden, p, rect, zoom, pan, id, 28.0)
                    .or_else(|| mask_drop_target(graph, &hidden, id, p, rect, zoom, pan));
                st.link_snap = snap.map(|(to, slot, _)| (to, slot));
                let end = snap.map(|(_, _, sp)| sp).unwrap_or(p);
                st.link = Some((id, end));
            }
        }
        if let Some((target, slot, _)) = st.rev_link {
            if let Some(p) = pointer {
                let snap = nearest_output_port(graph, &hidden, p, rect, zoom, pan, target, 28.0)
                    .or_else(|| reverse_source_target(graph, &hidden, target, p, rect, zoom, pan));
                st.rev_link_snap = snap.map(|(from, _)| from);
                let end = snap.map(|(_, sp)| sp).unwrap_or(p);
                st.rev_link = Some((target, slot, end));
            }
        }
        if let (Some((start, _)), Some(p)) = (st.marquee, pointer) {
            st.marquee = Some((start, p));
        }
    }

    // ---- end drag -------------------------------------------------------
    if resp.drag_stopped_by(egui::PointerButton::Primary) {
        if let Some((from, _)) = st.link {
            if let Some((to, slot)) = st.link_snap {
                if graph.can_connect(from, to) {
                    actions.push(Action::Connect(from, to, slot));
                }
            } else if let Some(p) = pointer {
                if let Some((to, slot, _)) = mask_drop_target(graph, &hidden, from, p, rect, zoom, pan)
                {
                    actions.push(Action::Connect(from, to, slot));
                } else if let Some(to) = hit_node(graph, &hidden, p, rect, zoom, pan) {
                    if graph.can_connect(from, to) {
                        let slot = graph.free_input(to);
                        actions.push(Action::Connect(from, to, slot));
                    }
                }
            }
        }
        if let Some((to, slot, _)) = st.rev_link {
            if let Some(from) = st.rev_link_snap {
                if graph.can_connect(from, to) {
                    actions.push(Action::Connect(from, to, slot));
                }
            } else if let Some(p) = pointer {
                if let Some((from, _)) = reverse_source_target(graph, &hidden, to, p, rect, zoom, pan)
                {
                    actions.push(Action::Connect(from, to, slot));
                }
            }
        }
        if let Some((a, b)) = st.marquee {
            let box_rect = Rect::from_two_pos(a, b);
            let add = ui.input(|i| i.modifiers.shift);
            let mut ids: Vec<NodeId> = if add { st.selection.clone() } else { Vec::new() };
            for n in &graph.nodes {
                if hidden.contains(&n.id) {
                    continue;
                }
                // An open Backdrop is a frame, not a node: a marquee drawn
                // inside it selects the nodes it holds, never the frame
                // itself, which is only picked through its title bar.
                if n.kind == NodeKind::Backdrop && !n.collapsed {
                    continue;
                }
                let nr = sr(world_rect(n), rect, zoom, pan);
                if box_rect.intersects(nr) && !ids.contains(&n.id) {
                    ids.push(n.id);
                }
            }
            ids.sort_unstable();
            st.selection = ids.clone();
            if !ids.is_empty() {
                actions.push(Action::SelectMany(ids));
            } else if !add {
                // An empty marquee is an explicit "select nothing" gesture.
                // The local clear alone is overwritten by the next
                // sync_selection_from_app unless the app is told as well.
                actions.push(Action::DeselectAll);
            }
        }
        let shake_disconnect = st.shake.as_ref().and_then(|track| track.disconnect);
        if let Some(id) = shake_disconnect {
            actions.push(Action::ShakeDisconnect(id));
        } else if let (Some(drag), Some((to, slot, from))) = (st.drag.clone(), st.drag_link) {
            if let Some((id, _)) = drag.first() {
                actions.push(Action::InsertNodeIntoConnection(*id, from, to, slot));
            }
        }
        st.drag = None;
        st.drag_link = None;
        st.shake = None;
        st.resize = None;
        st.link = None;
        st.link_snap = None;
        st.rev_link = None;
        st.rev_link_snap = None;
        st.marquee = None;
    }

    // ---- click / double click ------------------------------------------
    if resp.clicked() && !space && !null_inserted && !finder_hit {
        if let Some(id) = pointer.and_then(|p| hit_group_arrow(graph, &hidden, p, rect, zoom, pan)) {
            // The arrow is the whole point of the tile: one click opens or
            // closes the frame without touching the selection.
            let collapsed = graph.node(id).map(|n| n.collapsed).unwrap_or(false);
            actions.push(Action::SetBackdropCollapsed(id, !collapsed));
        } else if let Some(id) =
            pointer.and_then(|p| hit_preview_arrow(graph, &hidden, p, rect, zoom, pan))
        {
            let collapsed = graph.node(id).map(|n| n.preview_collapsed).unwrap_or(false);
            actions.push(Action::SetPreviewCollapsed(id, !collapsed));
        } else if let Some(p) = pointer {
            let alt = ui.input(|i| i.modifiers.alt);
            let mut unlinked = false;
            if alt {
                if let Some((id, slot)) = hit_input_port(graph, &hidden, p, rect, zoom, pan) {
                    actions.push(Action::Disconnect(id, slot));
                    unlinked = true;
                } else if let Some(source) = hit_port(graph, &hidden, p, rect, zoom, pan) {
                    let links: Vec<(NodeId, usize)> = graph
                        .nodes
                        .iter()
                        .flat_map(|n| {
                            n.inputs
                                .iter()
                                .enumerate()
                                .filter_map(move |(slot, link)| {
                                    if *link == Some(source) {
                                        Some((n.id, slot))
                                    } else {
                                        None
                                    }
                                })
                        })
                        .collect();
                    for (id, slot) in links {
                        actions.push(Action::Disconnect(id, slot));
                    }
                    unlinked = true;
                }
            }
            if !unlinked {
                let shift = ui.input(|i| i.modifiers.shift);
                let toggle = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
                match hit_node(graph, &hidden, p, rect, zoom, pan) {
                    Some(id) => {
                        if shift || toggle {
                            if toggle_node_selection(&mut st.selection, id) {
                                actions.push(Action::SelectMany(st.selection.clone()));
                            } else {
                                actions.push(Action::DeselectAll);
                            }
                        } else {
                            st.selection.clear();
                            actions.push(Action::Select(id));
                        }
                        if resp.double_clicked() {
                            let on_header = pointer
                                .and_then(|p| hit_header(graph, &hidden, p, rect, zoom, pan))
                                == Some(id);
                            if on_header {
                                st.rename = graph
                                    .node(id)
                                    .map(|n| (id, n.name.clone()));
                            } else if graph
                                .node(id)
                                .is_some_and(|n| n.kind.can_send_to_viewer())
                            {
                                actions.push(Action::SendToViewer(id));
                            }
                        }
                    }
                    None => {
                        if let Some(id) =
                            hit_backdrop_title(graph, &hidden, p, rect, zoom, pan)
                        {
                            st.selection.clear();
                            st.selection.push(id);
                            actions.push(Action::Select(id));
                        } else {
                            st.selection.clear();
                            st.menu = None;
                            // Match the app on an empty-space click too; otherwise
                            // the next frame restores the old selected node.
                            actions.push(Action::DeselectAll);
                        }
                    }
                }
            }
        }
    }

    // ---- context menu ---------------------------------------------------
    // The add-tool menu needs to know whether it was already open before this
    // frame's click, so the click that opens it cannot also dismiss it.
    let add_menu_was_open = st.add_menu.is_some();
    if resp.secondary_clicked() && !finder_hit {
        if let Some(p) = pointer {
            // egui may report Ctrl+Click as a secondary click on some hosts.
            if ui.input(|i| i.modifiers.ctrl) && !null_inserted {
                null_inserted = insert_null(graph, &hidden, st, actions, (p, rect, zoom, pan));
            }
            if !null_inserted {
                open_context_menu(st, graph, &hidden, p, rect, zoom, pan);
            } else {
                st.menu = None;
                st.add_menu = None;
            }
        }
    }

    // ---- backdrops ------------------------------------------------------
    // Drawn before noodles and nodes so a frame always sits behind its group.
    // A closed frame is not a frame any more: it is a tile and is painted with
    // the nodes below.
    let hovered_arrow = pointer.and_then(|p| hit_group_arrow(graph, &hidden, p, rect, zoom, pan));
    let hovered_preview_arrow =
        pointer.and_then(|p| hit_preview_arrow(graph, &hidden, p, rect, zoom, pan));
    for n in &graph.nodes {
        if n.kind != NodeKind::Backdrop || n.collapsed || hidden.contains(&n.id) {
            continue;
        }
        let r = sr(world_rect(n), rect, zoom, pan);
        let c = n.c("color");
        let rgb = |scale: f32| {
            Color32::from_rgba_unmultiplied(
                (c[0].clamp(0.0, 1.0) * 255.0) as u8,
                (c[1].clamp(0.0, 1.0) * 255.0) as u8,
                (c[2].clamp(0.0, 1.0) * 255.0) as u8,
                ((c[3].clamp(0.0, 1.0) * scale * 255.0).round() as u8).max(1),
            )
        };
        painter.rect_filled(r, Rounding::same(4.0), rgb(0.20));
        let header = grouping::frame_header_rect(r, zoom);
        painter.rect_filled(header, Rounding::same(4.0), rgb(0.48));
        painter.rect_stroke(r, Rounding::same(4.0), Stroke::new(1.0_f32, rgb(0.85)));
        let label = n.t("label");
        for (line, text) in label.lines().enumerate() {
            painter.text(
                r.min + Vec2::new(8.0, 4.0 + line as f32 * 13.0),
                Align2::LEFT_TOP,
                text,
                FontId::proportional(theme::scaled(11.0)),
                Color32::from_rgb(238, 238, 244),
            );
        }
        // The thick arrow closes the frame into a group; pointing up means the
        // frame is open, so the same control reads the same way in both states.
        grouping::draw_arrow(
            &painter,
            header,
            zoom,
            true,
            hovered_arrow == Some(n.id),
        );
        if selected == Some(n.id) || selection.contains(&n.id) {
            painter.rect_stroke(r.expand(1.0), Rounding::same(5.0), Stroke::new(1.5_f32, theme::ACCENT));
        }
        painter.circle_filled(r.right_bottom(), 4.0, rgb(0.9));
    }

    // ---- connections ----------------------------------------------------
    // Links that cross a closed group's border are shortened to its ports so
    // the canvas still reads as a wired graph instead of dangling curves.
    let boundary = grouping::boundary(graph, &hidden);
    for n in &graph.nodes {
        if hidden.contains(&n.id) {
            continue;
        }
        for (i, slot) in n.inputs.iter().enumerate() {
            if !viewer_port_visible(n, i) {
                continue;
            }
            let Some(from) = slot else { continue };
            let p1 = ts(port_in_world(n, i), rect, zoom, pan);
            let p0 = if hidden.contains(from) {
                let Some(port) = boundary.output_port(*from) else { continue };
                ts(port, rect, zoom, pan)
            } else {
                let Some(f) = graph.node(*from) else { continue };
                ts(port_out_world(f), rect, zoom, pan)
            };
            draw_noodle(
                &painter,
                p0,
                p1,
                noodle_color(n, i),
                zoom,
                st.noodle_style,
            );
        }
    }
    for g in &boundary.groups {
        for (source, port) in &g.inputs {
            let Some(f) = graph.node(*source) else { continue };
            draw_noodle(
                &painter,
                ts(port_out_world(f), rect, zoom, pan),
                ts(*port, rect, zoom, pan),
                theme::PORT,
                zoom,
                st.noodle_style,
            );
        }
    }
    if let Some((to, slot, from)) = st.drag_link {
        if let (Some(f), Some(t)) = (graph.node(from), graph.node(to)) {
            let p0 = ts(port_out_world(f), rect, zoom, pan);
            let p1 = ts(port_in_world(t, slot), rect, zoom, pan);
            draw_noodle_with(&painter, p0, p1, theme::GOOD, zoom, 3.0, st.noodle_style);
        }
    }

    // ---- nodes ----------------------------------------------------------
    for n in &graph.nodes {
        if hidden.contains(&n.id) {
            continue;
        }
        // An open Backdrop was already painted in the background pass. Drawing
        // it again here would put its frame over the nodes it holds.
        if n.kind == NodeKind::Backdrop && !n.collapsed {
            continue;
        }
        let r = sr(world_rect(n), rect, zoom, pan);
        if !rect.intersects(r) {
            continue;
        }
        if n.is_collapsed_group() {
            // A closed group is a tile, not a frame: same box, title strip and
            // selection ring as any node, plus the arrow that reopens it.
            let header = node_header_rect(n, r, zoom);
            grouping::draw_tile(
                &painter,
                n,
                r,
                header,
                zoom,
                selected == Some(n.id) || selection.contains(&n.id),
                hovered_arrow == Some(n.id),
            );
            continue;
        }
        let round = (6.0 * zoom).clamp(3.0, 7.0);
        if n.kind == NodeKind::Null {
            // A Null is deliberately just a yellow circle: no header, label or
            // thumbnail, only its one input and one output port.
            let c = r.center();
            let radius = null_radius(r);
            painter.circle_filled(c, radius, Color32::from_rgb(232, 190, 64));
            painter.circle_stroke(
                c,
                radius,
                Stroke::new(1.2_f32, Color32::from_rgb(120, 92, 24)),
            );
        } else {
            let cat = theme::cat_color(n.kind.category());
            let head_col = if n.bypass {
                cat.gamma_multiply(0.45)
            } else {
                cat
            };

            painter.rect_filled(
                r.translate(Vec2::new(2.0, 2.0)),
                round,
                Color32::from_black_alpha(80),
            );
            painter.rect_filled(r, round, theme::NODE_BODY);

            // Generated Matchmover / Stabilizer nodes carry their role on a
            // second line, so give those headers room for both lines.
            let two_line = n.name.contains('\n');
            let head = node_header_rect(n, r, zoom);
            painter.rect_filled(
                head,
                Rounding {
                    nw: round,
                    ne: round,
                    sw: 0.0,
                    se: 0.0,
                },
                head_col,
            );

            // Instance badge: Nuke marks clones with a visible "C"; Noda uses
            // a small amber "I" so shared knobs are obvious before editing.
            if n.instance_of.is_some() {
                let size = (13.0 * zoom).clamp(8.0, 13.0);
                let center = Pos2::new(head.right() - 3.0 * zoom - size * 0.5, head.center().y);
                let box_rect = Rect::from_center_size(center, Vec2::splat(size));
                painter.rect_filled(box_rect, 2.0, theme::PORT_FOREGROUND);
                painter.text(
                    box_rect.center(),
                    Align2::CENTER_CENTER,
                    "I",
                    FontId::proportional(theme::scaled((9.0 * zoom).clamp(6.0, 9.0))),
                    Color32::from_rgb(25, 20, 10),
                );
            }

            if n.kind.shows_source_thumbnail() {
                grouping::draw_arrow(
                    &painter,
                    head,
                    zoom,
                    !n.preview_collapsed,
                    hovered_preview_arrow == Some(n.id),
                );
            }

            if zoom > 0.42 {
                if two_line {
                    let mut lines = n.name.split('\n');
                    let first = lines.next().unwrap_or("");
                    let second = lines.next().unwrap_or("");
                    painter.text(
                        Pos2::new(head.center().x, head.top() + 3.0 * zoom),
                        Align2::CENTER_TOP,
                        first,
                        FontId::proportional(theme::scaled((11.0 * zoom).clamp(7.5, 13.5))),
                        Color32::from_rgb(242, 242, 242),
                    );
                    painter.text(
                        Pos2::new(head.center().x, head.top() + 17.0 * zoom),
                        Align2::CENTER_TOP,
                        second,
                        FontId::proportional(theme::scaled((9.0 * zoom).clamp(6.5, 10.5))),
                        Color32::from_rgb(190, 205, 220),
                    );
                } else {
                    painter.text(
                        head.center(),
                        Align2::CENTER_CENTER,
                        &n.name,
                        FontId::proportional(theme::scaled((11.0 * zoom).clamp(7.5, 13.5))),
                        Color32::from_rgb(242, 242, 242),
                    );
                }
            }

            // Camera, Model and 3D Material are data/scene nodes with no image
            // to preview. They keep the compact body used by Transform 3D and
            // 3D Card rather than showing an empty black thumbnail square.
            if n.kind.shows_source_thumbnail() && !n.preview_collapsed {
                if let Some(t) = thumbs.get(&n.id) {
                    let pad = 5.0 * zoom;
                    let tr = Rect::from_min_max(
                        r.min + Vec2::new(pad, head.height() + pad),
                        r.max - Vec2::splat(pad),
                    );
                    if tr.width() > 8.0 && tr.height() > 8.0 {
                        painter.rect_filled(tr, 1.0, Color32::from_rgb(20, 20, 20));
                        painter.image(
                            t.id(),
                            tr,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                }
            }

            if n.bypass {
                painter.line_segment(
                    [r.left_top(), r.right_bottom()],
                    Stroke::new(1.0_f32, Color32::from_rgb(190, 120, 120)),
                );
            }
        }

        let dense_ports = matches!(n.kind, NodeKind::Speck | NodeKind::SpeckColor);
        let caption_size = if dense_ports {
            (10.0 * zoom).clamp(8.0, 11.0)
        } else {
            7.5
        };
        let caption_color = if dense_ports {
            Color32::from_rgb(205, 205, 212)
        } else {
            Color32::from_rgb(150, 150, 150)
        };
        let pr = port_dot_radius(zoom);
        for i in 0..n.inputs.len() {
            if !viewer_port_visible(n, i) {
                continue;
            }
            let (side, world) = input_port(n, i);
            let p = ts(world, rect, zoom, pan);
            painter.circle_filled(p, pr, port_color(n, i));
            painter.circle_stroke(p, pr, Stroke::new(1.0_f32, Color32::from_rgb(30, 30, 30)));
            if zoom > 0.55 {
                let gap = pr + if dense_ports { 7.0 } else { 4.0 };
                let offset = match side {
                    PortSide::Top => Vec2::new(0.0, -gap),
                    PortSide::Left => Vec2::new(-gap, 0.0),
                    PortSide::Right => Vec2::new(gap, 0.0),
                };
                painter.text(
                    p + offset,
                    Align2::CENTER_CENTER,
                    port_caption(n, i),
                    FontId::proportional(theme::scaled(caption_size)),
                    caption_color,
                );
            }
        }
        if !n.kind.is_output() {
            let op = ts(port_out_world(n), rect, zoom, pan);
            painter.circle_filled(op, pr, theme::PORT_OUTPUT);
            painter.circle_stroke(op, pr, Stroke::new(1.0_f32, Color32::from_rgb(30, 30, 30)));
            if zoom > 0.55 {
                painter.text(
                    op + Vec2::new(0.0, pr + if dense_ports { 7.0 } else { 4.0 }),
                    Align2::CENTER_CENTER,
                    "OUT",
                    FontId::proportional(theme::scaled(caption_size)),
                    caption_color,
                );
            }
        }

        if selected == Some(n.id) || selection.contains(&n.id) {
            if n.kind == NodeKind::Null {
                painter.circle_stroke(
                    r.center(),
                    null_radius(r) + 2.0,
                    Stroke::new(1.5_f32, theme::ACCENT),
                );
            } else {
                painter.rect_stroke(r.expand(1.0), round, Stroke::new(1.5_f32, theme::ACCENT));
            }
        }
        if viewer == Some(n.id) {
            painter.circle_filled(r.right_top() + Vec2::new(-7.0, 7.0), 3.0, theme::GOOD);
        }
    }

    // ---- group boundary ports -------------------------------------------
    // Small dots on a closed group's edges, so the tile reads as a wired node
    // rather than a box with noodles floating at it. They are drawn after the
    // nodes so they are never hidden by a neighbouring tile.
    let port_radius = (8.0 * zoom).clamp(5.0, 10.0);
    for g in &boundary.groups {
        for (_, port) in &g.inputs {
            let p = ts(*port, rect, zoom, pan);
            painter.circle_filled(p, port_radius, theme::PORT);
            painter.circle_stroke(
                p,
                port_radius,
                Stroke::new(1.0_f32, Color32::from_rgb(30, 30, 30)),
            );
        }
        for (_, port) in &g.outputs {
            let p = ts(*port, rect, zoom, pan);
            painter.circle_filled(p, port_radius, theme::PORT_OUTPUT);
            painter.circle_stroke(
                p,
                port_radius,
                Stroke::new(1.0_f32, Color32::from_rgb(30, 30, 30)),
            );
        }
    }

    // ---- live link ------------------------------------------------------
    if let Some((to, slot)) = st.link_snap {
        if let Some(n) = graph.node(to) {
            let sp = ts(port_in_world(n, slot), rect, zoom, pan);
            painter.circle_filled(sp, 10.0, Color32::from_rgba_unmultiplied(110, 200, 130, 60));
            painter.circle_stroke(sp, 10.0, Stroke::new(2.0_f32, theme::GOOD));
        }
    }
    if let Some((from, p1)) = st.link {
        if let Some(n) = graph.node(from) {
            let color = if st.link_snap.is_some() {
                theme::GOOD
            } else {
                theme::ACCENT
            };
            draw_noodle(
                &painter,
                ts(port_out_world(n), rect, zoom, pan),
                p1,
                color,
                zoom,
                st.noodle_style,
            );
        }
    }
    if let Some((p0, p1)) = rev_link_endpoints(graph, st, rect, zoom, pan) {
        let color = if st.rev_link_snap.is_some() {
            theme::GOOD
        } else {
            theme::ACCENT
        };
        draw_noodle(&painter, p0, p1, color, zoom, st.noodle_style);
    }
    if let Some(from) = st.rev_link_snap {
        if let Some(n) = graph.node(from) {
            let sp = ts(port_out_world(n), rect, zoom, pan);
            painter.circle_filled(sp, 10.0, Color32::from_rgba_unmultiplied(110, 200, 130, 60));
            painter.circle_stroke(sp, 10.0, Stroke::new(2.0_f32, theme::GOOD));
        }
    }

    if let Some((a, b)) = st.marquee {
        let box_rect = Rect::from_two_pos(a, b);
        painter.rect_filled(box_rect, 0.0, Color32::from_rgba_unmultiplied(92, 150, 214, 28));
        painter.rect_stroke(box_rect, 0.0, Stroke::new(1.0_f32, theme::ACCENT));
    }

    if finder_visible {
        if let Some(finder) = finder {
            if let Some(centre) =
                draw_finder(ui, rect, &finder, graph, &hidden, selected, selection, zoom, pan)
            {
                st.pan = pan_for_center(rect, centre, zoom);
                pan = st.pan;
            }
        }
    }

    painter.text(
        rect.left_bottom() + Vec2::new(7.0, -5.0),
        Align2::LEFT_BOTTOM,
        "Tab adds a tool · ▸ on an image node sends it to Viewer · drag nodes/selection · Ctrl+C / Ctrl+V copy / paste · Alt+I create instance · drop a node on a noodle to insert it · drag a backdrop to move its group · drag its corner to resize · right-click a node for its menu · F frames selection · drag output or mask dot to connect · Ctrl+click noodle to add Null · Alt+click port to unlink · J bookmarks · Ctrl+J add bookmark · wheel zoom",
        FontId::proportional(theme::scaled(9.0)),
        Color32::from_rgb(92, 92, 92),
    );

    // ---- popup ----------------------------------------------------------
    if let Some((id, pos)) = st.menu {
        let mut close = false;
        egui::Area::new(egui::Id::new("graph_node_menu"))
            .fixed_pos(pos)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(140.0);
                    let name = graph.node(id).map(|n| n.name.clone()).unwrap_or_default();
                    ui.label(
                        egui::RichText::new(name)
                            .size(theme::scaled(10.0))
                            .color(theme::TEXT_DIM)
                            .strong(),
                    );
                    ui.separator();
                    if graph
                        .node(id)
                        .is_some_and(|n| n.kind.can_send_to_viewer())
                        && ui.button("Send to Viewer").clicked()
                    {
                        actions.push(Action::SendToViewer(id));
                        close = true;
                    }
                    if ui.button("Backdrop Selection").clicked() {
                        let ids = if st.selection.is_empty() {
                            vec![id]
                        } else {
                            st.selection.clone()
                        };
                        actions.push(Action::AddBackdrop(ids));
                        close = true;
                    }
                    if ui.button("Save selection as Custool...").clicked() {
                        let ids = if st.selection.is_empty() {
                            vec![id]
                        } else {
                            st.selection.clone()
                        };
                        actions.push(Action::ExportCustools(ids));
                        close = true;
                    }
                    if ui.button("Copy").clicked() {
                        actions.push(Action::CopyNodes);
                        close = true;
                    }
                    if ui.button("Duplicate").clicked() {
                        actions.push(Action::Duplicate(id));
                        close = true;
                    }
                    if ui.button("Create Instance").clicked() {
                        let ids = if st.selection.is_empty() {
                            vec![id]
                        } else {
                            st.selection.clone()
                        };
                        actions.push(Action::CreateInstances(ids));
                        close = true;
                    }
                    if graph.is_instance(id) && ui.button("Detach Instance").clicked() {
                        actions.push(Action::DecloneInstance(id));
                        close = true;
                    }
                    if ui.button("Disconnect Inputs").clicked() {
                        actions.push(Action::Disconnect(id, usize::MAX));
                        close = true;
                    }
                    if ui.button("Delete").clicked() {
                        actions.push(Action::Delete(id));
                        close = true;
                    }
                });
            });
        if close {
            st.menu = None;
        }
    }

    // ---- add tool menu --------------------------------------------------
    if let Some(pos) = st.add_menu {
        let centre = tw(pos, rect, zoom, pan);
        let menu_id = add_menu_id(st.add_menu_epoch);
        let close = add_tool_menu(
            ui,
            menu_id,
            pos,
            [centre.x, centre.y],
            &mut st.add_menu_search,
            actions,
            project_dir,
        );
        let dismissed = add_menu_was_open && dismiss_popup(ui, menu_id);
        if close || dismissed {
            st.close_add_menu();
            ui.memory_mut(|m| m.surrender_focus(egui::Id::new("graph_add_menu_search")));
        }
    }

    // ---- in-place node rename ------------------------------------------
    draw_rename_editor(ui, st, graph, rect, zoom, pan, actions);

    // ---- bookmarks ------------------------------------------------------
    if st.bookmark_menu.is_some() && draw_bookmark_menu(ui, st) {
        st.bookmark_menu = None;
    }
}

/// Small in-place editor over a node's title strip. Enter or focus loss
/// commits, Escape cancels. The commit is routed through an Action so undo
/// history and expression-reference rewriting stay in the app layer.
fn draw_rename_editor(
    ui: &mut egui::Ui,
    st: &mut GraphViewState,
    graph: &Graph,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
    actions: &mut Vec<Action>,
) {
    let Some((id, _)) = st.rename else {
        return;
    };
    let Some(node) = graph.node(id) else {
        st.rename = None;
        return;
    };

    let r = sr(world_rect(node), rect, zoom, pan);
    let head = node_header_rect(node, r, zoom);
    let pos = Pos2::new(head.left() + 2.0, head.top() + 1.0);
    let width = head.width().max(140.0).min(360.0);
    let text_id = egui::Id::new(("graph_node_rename", id));
    ui.memory_mut(|m| m.request_focus(text_id));

    let mut commit = None;
    let mut cancel = false;
    egui::Area::new(egui::Id::new(("graph_node_rename_area", id)))
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            egui::Frame::none()
                .fill(theme::BG_PANEL)
                .stroke(Stroke::new(1.0_f32, theme::ACCENT))
                .rounding(Rounding::same(3.0))
                .inner_margin(egui::vec2(2.0, 1.0))
                .show(ui, |ui| {
                    let draft = &mut st
                        .rename
                        .as_mut()
                        .expect("rename editor opened with a draft")
                        .1;
                    let resp = ui.add(
                        egui::TextEdit::singleline(draft)
                            .id(text_id)
                            .desired_width(width)
                            .font(egui::TextStyle::Button),
                    );
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
                    let lost = resp.lost_focus();
                    if escape {
                        cancel = true;
                    } else if enter || lost {
                        commit = Some(draft.clone());
                    }
                });
        });

    if cancel {
        st.rename = None;
    }
    if let Some(name) = commit {
        st.rename = None;
        actions.push(Action::RenameNode(id, name));
    }
}

/// A secondary click only opens the node/backdrop menu. The tool list moved to
/// Tab, matching other compositing applications; empty canvas right-click no
/// longer turns into an Add Tool menu.
fn open_context_menu(
    st: &mut GraphViewState,
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    p: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) {
    let target = hit_node(graph, hidden, p, rect, zoom, pan)
        .or_else(|| hit_backdrop(graph, hidden, p, rect, zoom, pan));
    st.menu = target.map(|id| (id, p));
    st.add_menu = None;
}

/// Open the compositing-style Add Tool menu at a screen position. Each opening
/// starts with an empty filter and a new popup epoch so egui cannot reuse a
/// stale popup size from the last search.
pub fn open_add_tool_menu(st: &mut GraphViewState, p: Pos2) {
    st.add_menu_search.clear();
    st.menu = None;
    st.add_menu = Some(p);
    st.add_menu_epoch = st.add_menu_epoch.wrapping_add(1);
}

/// The Add Tool menu's sections: one dim category header followed by its
/// tools in the same column, matching the reference menu. OFX is appended
/// separately because its entries come from installed plugins, not NodeKind.
fn add_menu_sections() -> Vec<(Category, Vec<NodeKind>)> {
    Category::ALL
        .iter()
        .copied()
        .filter(|cat| *cat != Category::Ofx)
        .map(|cat| (cat, NodeKind::creatable_of_category(cat)))
        .collect()
}

/// Menu captions show at most 15 letters; longer names gain an ellipsis. The
/// full name stays available as a tooltip so nothing is actually lost.
const MENU_LABEL_LIMIT: usize = 17;

fn menu_label(name: &str) -> String {
    let name = name.trim();
    if name.chars().count() <= MENU_LABEL_LIMIT {
        name.to_owned()
    } else {
        let mut short: String = name.chars().take(MENU_LABEL_LIMIT).collect();
        short.push_str("...");
        short
    }
}

/// Case-insensitive search over any of the supplied full names. An empty
/// query matches everything, which is how the unfiltered menu is built.
fn menu_matches(query: &str, fields: &[&str]) -> bool {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return true;
    }
    fields
        .iter()
        .any(|field| field.to_ascii_lowercase().contains(&query))
}

/// One tool row inside the Add Tool menu. The button claims the whole width of
/// the scroll area, so the list does not bunch up on the left with a dead
/// gutter and a scroll bar floating in the middle of the popup.
fn add_menu_row(
    ui: &mut egui::Ui,
    caption: &str,
    hover: &str,
    size: f32,
) -> egui::Response {
    const INDENT: f32 = 10.0;
    ui.horizontal(|ui| {
        ui.add_space(INDENT);
        // Measure after the indent so egui's item spacing is already
        // accounted for and the row never exceeds the scroll viewport.
        let row_width = ui.available_width().max(24.0);
        ui.add(
            egui::Button::new(
                egui::RichText::new(caption)
                    .size(theme::scaled(size))
                    .color(theme::TEXT),
            )
            .frame(false)
            .min_size(egui::vec2(row_width, 0.0)),
        )
        .on_hover_text(hover)
    })
    .inner
}

/// Tab menu over the Node Graph: every tool the shelf offers in one scrollable
/// column, with a search field, dim category headers and indented tool rows.
/// The node lands where the user pointed or where Tab was pressed.
fn add_tool_menu(
    ui: &mut egui::Ui,
    menu_id: egui::Id,
    pos: Pos2,
    centre: [f32; 2],
    search: &mut String,
    actions: &mut Vec<Action>,
    project_dir: Option<&Path>,
) -> bool {
    let mut chosen = false;
    let screen = ui.ctx().screen_rect();
    let width = 190.0_f32;
    let max_height = (screen.height() * 0.60).clamp(220.0, 480.0);
    let pos = Pos2::new(
        pos.x.min(screen.right() - width - 8.0).max(screen.left() + 4.0),
        pos.y
            .min(screen.bottom() - max_height - 8.0)
            .max(screen.top() + 4.0),
    );

    let sections: Vec<(Category, Vec<NodeKind>)> = add_menu_sections()
        .into_iter()
        .map(|(cat, kinds)| {
            let kinds: Vec<NodeKind> = kinds
                .into_iter()
                .filter(|kind| {
                    menu_matches(
                        search.as_str(),
                        &[kind.class_name(), kind.display_name(), kind.shelf_label()],
                    )
                })
                .collect();
            (cat, kinds)
        })
        .filter(|(_, kinds)| !kinds.is_empty())
        .collect();
    let ofx_rows: Vec<(String, String, String)> = crate::ofx::plugin_list()
        .into_iter()
        .filter_map(|(id, label)| {
            let full = if label.trim().is_empty() {
                id.clone()
            } else {
                label.clone()
            };
            if !menu_matches(search.as_str(), &[&id, &full]) {
                return None;
            }
            let caption = menu_label(&full);
            Some((id, full, caption))
        })
        .collect();
    let custools_rows: Vec<_> = custools::scan(project_dir)
        .into_iter()
        .filter(|entry| {
            menu_matches(search.as_str(), &[&entry.name, &entry.description, &entry.category])
        })
        .map(|entry| {
            let caption = menu_label(&entry.name);
            (entry.path, entry.name, caption)
        })
        .collect();
    let empty = sections.is_empty() && ofx_rows.is_empty() && custools_rows.is_empty();
    let searching = !search.trim().is_empty();

    egui::Area::new(menu_id)
        .fixed_pos(pos)
        .default_size([width, max_height])
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            // Force a stable width even when a filter leaves only one row;
            // otherwise the popup remembers a narrow, shrunken shape.
            ui.set_min_width(width);
            ui.set_width(width);
            let search_id = egui::Id::new("graph_add_menu_search");
            ui.memory_mut(|m| m.request_focus(search_id));
            ui.add(
                egui::TextEdit::singleline(search)
                    .id(search_id)
                    .hint_text("Search tools")
                    .desired_width(width - 12.0),
            );
                ui.separator();
                // Keep the scroll viewport as wide as the popup. With egui's
                // default auto-shrink it collapses to the longest label, which
                // leaves the content bunched on the left and the scroll bar
                // floating halfway across the menu.
                egui::ScrollArea::vertical()
                    .max_height(max_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                    if empty {
                        ui.label(
                            egui::RichText::new("No matching tools")
                                .size(theme::scaled(10.5))
                                .color(theme::TEXT_DIM),
                        );
                        return;
                    }
                    for (cat, kinds) in sections {
                        ui.label(
                            egui::RichText::new(cat.name())
                                .size(theme::scaled(10.5))
                                .color(theme::TEXT_FAINT),
                        );
                        for kind in kinds {
                            let full = kind.display_name();
                            let caption = menu_label(kind.shelf_label());
                            if add_menu_row(ui, &caption, full, 11.0).clicked() {
                                actions.push(Action::AddNodeAt(kind, centre));
                                chosen = true;
                            }
                        }
                        ui.add_space(2.0);
                    }
                    if !custools_rows.is_empty() {
                        ui.label(
                            egui::RichText::new("Custools")
                                .size(theme::scaled(10.5))
                                .color(theme::TEXT_FAINT),
                        );
                        for (path, name, caption) in custools_rows {
                            if add_menu_row(ui, &caption, &name, 10.5).clicked() {
                                actions.push(Action::AddCustoolsAt(path, centre));
                                chosen = true;
                            }
                        }
                    }
                    if !ofx_rows.is_empty() || !searching {
                        ui.label(
                            egui::RichText::new(Category::Ofx.name())
                                .size(theme::scaled(10.5))
                                .color(theme::TEXT_FAINT),
                        );
                        if ofx_rows.is_empty() {
                            ui.horizontal(|ui| {
                                ui.add_space(10.0);
                                ui.label(
                                    egui::RichText::new("No OFX plugins found")
                                        .size(theme::scaled(10.0))
                                        .color(theme::TEXT_DIM),
                                );
                            });
                        } else {
                            for (id, full, caption) in ofx_rows {
                                if add_menu_row(ui, &caption, &full, 10.5).clicked() {
                                    actions.push(Action::AddOfxAt(id, centre));
                                    chosen = true;
                                }
                            }
                        }
                    }
                });
            });
        });
    chosen
}

/// True when the user pressed Escape or clicked outside the top-most popup,
/// which is how the add-tool menu is dismissed.
fn dismiss_popup(ui: &egui::Ui, menu_id: egui::Id) -> bool {
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        return true;
    }
    if !ui.input(|i| i.pointer.primary_clicked()) {
        return false;
    }
    // A click that landed on a menu button closes the menu through the action
    // itself; anything else is an outside click.
    let Some(p) = ui.input(|i| i.pointer.interact_pos()) else {
        return false;
    };
    ui.ctx()
        .layer_id_at(p)
        .map(|layer| layer != egui::LayerId::new(egui::Order::Foreground, menu_id))
        .unwrap_or(true)
}

fn noodle_points(p0: Pos2, p1: Pos2, zoom: f32) -> [Pos2; 4] {
    let dx = p1.x - p0.x;
    let dy = p1.y - p0.y;
    let (c0, c1) = if dy.abs() > dx.abs() {
        let d = (dy.abs() * 0.5).max(36.0 * zoom);
        (
            Pos2::new(p0.x, p0.y + d.copysign(dy)),
            Pos2::new(p1.x, p1.y - d.copysign(dy)),
        )
    } else {
        let d = (dx.abs() * 0.5).max(36.0 * zoom);
        (
            Pos2::new(p0.x + d.copysign(dx), p0.y),
            Pos2::new(p1.x - d.copysign(dx), p1.y),
        )
    };
    [p0, c0, c1, p1]
}

fn cubic_at(p: &[Pos2; 4], t: f32) -> Pos2 {
    let u = 1.0 - t;
    let a = u * u * u;
    let b = 3.0 * u * u * t;
    let c = 3.0 * u * t * t;
    let d = t * t * t;
    Pos2::new(
        p[0].x * a + p[1].x * b + p[2].x * c + p[3].x * d,
        p[0].y * a + p[1].y * b + p[2].y * c + p[3].y * d,
    )
}

/// Hit-test the drawn noodles. Returns (target node, target slot, source node).
fn hit_noodle(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    pointer: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
    style: NoodleStyle,
) -> Option<(NodeId, usize, NodeId)> {
    hit_noodle_excluding(graph, hidden, pointer, rect, zoom, pan, &[], style)
}

/// Same as `hit_noodle`, but skips links attached to any excluded node. Used
/// while dragging nodes so a node cannot be inserted into its own connection.
/// Links that disappear into a closed group are not insertable either: their
/// ends are hidden, so a Null dropped there would land somewhere invisible.
fn hit_noodle_excluding(
    graph: &Graph,
    hidden: &HashSet<NodeId>,
    pointer: Pos2,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
    excluded: &[NodeId],
    style: NoodleStyle,
) -> Option<(NodeId, usize, NodeId)> {
    for n in &graph.nodes {
        if excluded.contains(&n.id) || hidden.contains(&n.id) {
            continue;
        }
        for (slot, link) in n.inputs.iter().enumerate() {
            let Some(from) = link else { continue };
            if excluded.contains(from) || hidden.contains(from) {
                continue;
            }
            let Some(f) = graph.node(*from) else { continue };
            let p0 = ts(port_out_world(f), rect, zoom, pan);
            let p1 = ts(port_in_world(n, slot), rect, zoom, pan);
            if noodle_distance(pointer, p0, p1, zoom, style) <= 12.0 {
                return Some((n.id, slot, *from));
            }
        }
    }
    None
}

/// Insert a pass-through Null at the midpoint of the clicked connection.
fn insert_null(
    graph: &mut Graph,
    hidden: &HashSet<NodeId>,
    st: &mut GraphViewState,
    actions: &mut Vec<Action>,
    (pointer, rect, zoom, pan): (Pos2, Rect, f32, Vec2),
) -> bool {
    let Some((to, slot, from)) = hit_noodle(graph, hidden, pointer, rect, zoom, pan, st.noodle_style) else {
        return false;
    };
    let Some(p0) = graph
        .node(from)
        .map(|n| ts(port_out_world(n), rect, zoom, pan))
    else {
        return false;
    };
    let p1 = ts(port_in_world(graph.node(to).unwrap(), slot), rect, zoom, pan);
    let mid = Pos2::new((p0.x + p1.x) * 0.5, (p0.y + p1.y) * 0.5);
    let mut world = tw(mid, rect, zoom, pan);
    world -= Vec2::splat(NULL_NODE_SIZE * 0.5);
    let id = graph.add_node_named(NodeKind::Null, "Null", [world.x, world.y]);
    let _ = graph.connect(from, id, 0);
    let _ = graph.connect(id, to, slot);
    st.selection.clear();
    actions.push(Action::Select(id));
    true
}

/// Endpoints for a mask-port drag. One end must remain anchored to the mask
/// input even before a source is found, otherwise the live noodle collapses to
/// a zero-length curve at the cursor.
fn rev_link_endpoints(
    graph: &Graph,
    st: &GraphViewState,
    rect: Rect,
    zoom: f32,
    pan: Vec2,
) -> Option<(Pos2, Pos2)> {
    let (to, slot, free_end) = st.rev_link?;
    let mask_end = graph
        .node(to)
        .map(|n| ts(port_in_world(n, slot), rect, zoom, pan))?;
    let source_end = st
        .rev_link_snap
        .and_then(|from| graph.node(from))
        .map(|n| ts(port_out_world(n), rect, zoom, pan))
        .unwrap_or(free_end);
    Some((source_end, mask_end))
}

fn draw_noodle(
    painter: &egui::Painter,
    p0: Pos2,
    p1: Pos2,
    color: Color32,
    zoom: f32,
    style: NoodleStyle,
) {
    draw_noodle_with(painter, p0, p1, color, zoom, 1.25, style);
}

fn draw_noodle_with(
    painter: &egui::Painter,
    p0: Pos2,
    p1: Pos2,
    color: Color32,
    zoom: f32,
    width: f32,
    style: NoodleStyle,
) {
    let stroke = Stroke::new(width, color);
    if style == NoodleStyle::Straight {
        painter.line_segment([p0, p1], stroke);
        return;
    }
    let shape = CubicBezierShape::from_points_stroke(
        noodle_points(p0, p1, zoom),
        false,
        Color32::TRANSPARENT,
        stroke,
    );
    painter.add(Shape::CubicBezier(shape));
}

/// Smallest distance from `pointer` to the drawn connection.
fn noodle_distance(
    pointer: Pos2,
    p0: Pos2,
    p1: Pos2,
    zoom: f32,
    style: NoodleStyle,
) -> f32 {
    if style == NoodleStyle::Straight {
        let d = p1 - p0;
        let len2 = d.length_sq();
        let t = if len2 > 0.0 {
            (((pointer - p0).dot(d)) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        return (p0 + d * t).distance(pointer);
    }
    let curve = noodle_points(p0, p1, zoom);
    (0..=32)
        .map(|s| cubic_at(&curve, s as f32 / 32.0).distance(pointer))
        .fold(f32::INFINITY, f32::min)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::multimerge_fg_slot;

    /// No closed groups: every node is on the canvas.
    fn none() -> HashSet<NodeId> {
        HashSet::new()
    }

    #[test]
    fn rename_hit_area_is_the_title_strip_only() {
        let mut graph = Graph::new();
        let id = graph.add_node(NodeKind::Blur, [100.0, 100.0]);
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let zoom = 1.0;
        let pan = Vec2::ZERO;
        let node = graph.node(id).expect("node was just added");
        let r = sr(world_rect(node), canvas, zoom, pan);
        let header = node_header_rect(node, r, zoom);
        assert_eq!(
            hit_header(&graph, &none(), header.center(), canvas, zoom, pan),
            Some(id)
        );
        assert_eq!(
            hit_header(
                &graph,
                &none(),
                Pos2::new(header.center().x, r.bottom() - 3.0),
                canvas,
                zoom,
                pan,
            ),
            None
        );
    }

    #[test]
    fn zooming_out_to_the_minimum_does_not_panic_on_short_nodes() {
        // The reported crash: f32::clamp(12.0, 11.179016) while drawing a
        // node header after a wheel zoom-out. The minimum zoom is 0.18, so a
        // normal node is only ~11 px high on screen.
        let ctx = egui::Context::default();
        let mut graph = Graph::new();
        // Switch nodes are 34 px tall: 34 * 0.18 = 6.12 px on screen.
        let id = graph.add_node(NodeKind::Switch, [120.0, 120.0]);
        let mut selected = Some(id);
        let mut state = GraphViewState::default();
        state.zoom = 0.18;
        state.needs_fit = false;
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.0, vec![]);
        assert_eq!(state.zoom, 0.18);
    }

    #[test]
    fn alt_does_not_freeze_node_drags_away_from_ports() {
        assert!(can_start_node_drag(false, false, false, false));
        assert!(can_start_node_drag(false, true, false, false));
        assert!(!can_start_node_drag(false, true, true, false));
        assert!(!can_start_node_drag(true, false, false, false));
        assert!(!can_start_node_drag(false, false, false, true));
    }

    #[test]
    fn rapid_horizontal_back_and_forth_is_a_shake() {
        let samples = vec![
            (0.00, Vec2::new(0.0, 100.0)),
            (0.08, Vec2::new(30.0, 100.0)),
            (0.16, Vec2::new(0.0, 100.0)),
            (0.24, Vec2::new(30.0, 100.0)),
            (0.32, Vec2::new(0.0, 100.0)),
            (0.40, Vec2::new(30.0, 100.0)),
        ];
        assert!(shake_detected(&samples));
    }

    #[test]
    fn slow_vertical_or_jittery_motion_is_not_a_shake() {
        let slow = vec![
            (0.0, Vec2::new(0.0, 100.0)),
            (0.5, Vec2::new(30.0, 100.0)),
            (1.0, Vec2::new(0.0, 100.0)),
            (1.5, Vec2::new(30.0, 100.0)),
            (2.0, Vec2::new(0.0, 100.0)),
            (2.5, Vec2::new(30.0, 100.0)),
        ];
        assert!(!shake_detected(&slow), "a slow drag must not bypass a node");

        let vertical = vec![
            (0.0, Vec2::new(10.0, 0.0)),
            (0.1, Vec2::new(10.0, 30.0)),
            (0.2, Vec2::new(10.0, 0.0)),
            (0.3, Vec2::new(10.0, 30.0)),
            (0.4, Vec2::new(10.0, 0.0)),
            (0.5, Vec2::new(10.0, 30.0)),
        ];
        assert!(!shake_detected(&vertical), "vertical motion is not a shake");

        let jitter = vec![
            (0.0, Vec2::new(0.0, 100.0)),
            (0.1, Vec2::new(5.0, 100.0)),
            (0.2, Vec2::new(0.0, 100.0)),
            (0.3, Vec2::new(5.0, 100.0)),
            (0.4, Vec2::new(0.0, 100.0)),
            (0.5, Vec2::new(5.0, 100.0)),
        ];
        assert!(!shake_detected(&jitter), "small jitter must not bypass a node");
    }

    #[test]
    fn finder_appears_only_when_graph_content_leaves_the_view() {
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        assert!(!content_outside_view(
            ([0.0, 0.0], [200.0, 100.0]),
            view,
            1.0
        ));
        assert!(content_outside_view(
            ([0.0, -50.0], [200.0, 100.0]),
            view,
            1.0
        ));
        assert!(content_outside_view(
            ([0.0, 0.0], [200.0, 700.0]),
            view,
            1.0
        ));
        assert!(content_outside_view(
            ([900.0, 0.0], [1100.0, 100.0]),
            view,
            1.0
        ));
    }

    #[test]
    fn finder_mapping_round_trips_and_stays_inside_the_canvas() {
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let finder = FinderView::new(canvas, ([0.0, 0.0], [1000.0, 800.0]));
        assert!(finder.panel.right() <= canvas.right());
        assert!(finder.panel.bottom() <= canvas.bottom());
        let world = [320.0, 240.0];
        let p = finder.point(world);
        assert!(finder.inner.contains(p));
        let back = finder.world_at(p);
        assert!((back[0] - world[0]).abs() < 0.01);
        assert!((back[1] - world[1]).abs() < 0.01);
    }

    #[test]
    fn bookmarks_save_and_recall_the_graph_centre() {
        let mut st = GraphViewState::default();
        st.canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        st.zoom = 0.75;
        st.pan = Vec2::new(10.0, 20.0);
        let before = st.center_world();

        st.add_bookmark();
        assert_eq!(st.bookmarks[0].name, "Bookmark 1");
        assert!((st.bookmarks[0].center[0] - before[0]).abs() < 0.01);

        st.pan = Vec2::new(-500.0, -300.0);
        st.zoom = 1.2;
        st.recall_bookmark(0);
        assert!((st.zoom - 0.75).abs() < 0.001);
        let after = st.center_world();
        assert!((after[0] - before[0]).abs() < 0.01);
        assert!((after[1] - before[1]).abs() < 0.01);

        st.remove_bookmark(0);
        st.add_bookmark();
        assert_eq!(st.bookmarks[0].name, "Bookmark 2");
    }

    #[test]
    fn creation_point_uses_the_last_graph_cursor() {
        let mut st = GraphViewState::default();
        st.canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
        st.pan = Vec2::ZERO;
        st.zoom = 1.0;

        // Before the pointer has entered the graph, the canvas is the only
        // known location.
        assert_eq!(st.creation_world(), [100.0, 50.0]);

        st.last_pointer_world = Some([37.5, 62.5]);
        assert_eq!(st.creation_world(), [37.5, 62.5]);
    }

    #[test]
    fn secondary_click_only_opens_the_node_menu() {
        let mut graph = Graph::new();
        let node = graph.add_node(NodeKind::Background, [50.0, 50.0]);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let zoom = 1.0;
        let pan = Vec2::ZERO;
        let mut st = GraphViewState::default();
        let epoch = st.add_menu_epoch;

        // Over the node: the node menu, and no add-tool menu.
        let on_node = sr(world_rect(graph.node(node).unwrap()), rect, zoom, pan).center();
        open_context_menu(&mut st, &graph, &none(), on_node, rect, zoom, pan);
        assert_eq!(st.menu.map(|(id, _)| id), Some(node));
        assert!(st.add_menu.is_none());
        assert_eq!(st.add_menu_epoch, epoch);

        // Empty canvas right-click no longer opens the tool list.
        st.menu = Some((node, on_node));
        let empty = Pos2::new(700.0, 500.0);
        open_context_menu(&mut st, &graph, &none(), empty, rect, zoom, pan);
        assert!(st.menu.is_none());
        assert!(st.add_menu.is_none());
        assert_eq!(st.add_menu_epoch, epoch);
    }

    #[test]
    fn tab_opens_the_add_tool_menu_with_a_fresh_filter() {
        let mut st = GraphViewState::default();
        let epoch = st.add_menu_epoch;
        st.add_menu_search = "blur".to_owned();
        let at = Pos2::new(220.0, 180.0);
        open_add_tool_menu(&mut st, at);
        assert!(st.menu.is_none());
        assert_eq!(st.add_menu, Some(at));
        assert_eq!(st.add_menu_search, "");
        assert_eq!(st.add_menu_epoch, epoch + 1);
        assert_ne!(add_menu_id(epoch), add_menu_id(st.add_menu_epoch));
    }

    #[test]
    fn closing_add_menu_clears_the_search_filter() {
        let mut st = GraphViewState::default();
        st.add_menu = Some(Pos2::new(10.0, 10.0));
        st.add_menu_search = "blur".into();
        st.close_add_menu();
        assert!(st.add_menu.is_none());
        assert!(st.add_menu_search.is_empty());
    }

    #[test]
    fn add_tool_menu_reaches_every_tool_the_shelf_offers() {
        // The single-column menu is built from these sections; this catches a
        // tool that a new category or kind would otherwise leave unreachable.
        let sections = add_menu_sections();
        assert_eq!(sections.len(), Category::ALL.len() - 1);
        let mut offered: Vec<NodeKind> = Vec::new();
        for (index, (cat, kinds)) in sections.iter().enumerate() {
            assert_eq!(cat.name(), Category::ALL[index].name());
            assert!(!kinds.is_empty(), "category {} has no tools", cat.name());
            offered.extend(kinds.iter().copied());
        }
        for kind in NodeKind::ALL {
            if kind == NodeKind::Ofx || !kind.is_creatable() {
                continue;
            }
            assert!(
                offered.contains(&kind),
                "{:?} is not reachable from the add tool menu",
                kind
            );
        }
    }

    #[test]
    fn add_tool_labels_cap_long_names_but_keep_short_ones() {
        assert_eq!(menu_label("Blur"), "Blur");
        assert_eq!(menu_label(" ColorCorrect "), "ColorCorrect");
        assert_eq!(menu_label("Channels Manager"), "Channels Manager");
        assert_eq!(menu_label(NodeKind::DepthMap.shelf_label()), "Depth Map Gen");
        assert_eq!(menu_label(NodeKind::NormalMap.shelf_label()), "Normal Map Gen");
        assert_eq!(menu_label("ABCDEFGHIJKLMNOPQRST"), "ABCDEFGHIJKLMNOPQ...");
        assert_eq!(menu_label("Blackmagic Design Ultra Studio"), "Blackmagic Design...");
    }

    #[test]
    fn add_menu_rows_claim_the_full_popup_width() {
        // A short label used to shrink the whole scroll area to its own text
        // width, leaving a floating scroll bar and a dead gutter on the right.
        egui::__run_test_ui(|ui| {
            ui.set_width(190.0);
            let available = ui.available_width();
            let row = add_menu_row(ui, "FileIn", "FileIn", 11.0);
            assert!(
                row.rect.width() > available - 24.0,
                "short labels must still claim the row: {} of {}",
                row.rect.width(),
                available
            );
            assert!(
                row.rect.width() <= available,
                "the row must not overflow the popup: {} of {}",
                row.rect.width(),
                available
            );
        });
    }

    #[test]
    fn add_tool_search_matches_full_names_case_insensitively() {
        assert!(menu_matches("", &["Transform"]));
        assert!(menu_matches("  ", &["Transform"]));
        assert!(menu_matches("tra", &["Transform"]));
        assert!(menu_matches("blackmagic", &["com.blackmagic.renderer", "Fusion Renderer"]));
        assert!(!menu_matches("key", &["Transform"]));
        assert!(!menu_matches("unrelated", &["com.blackmagic.renderer", "Fusion Renderer"]));
    }

    #[test]
    fn material_sockets_use_a_and_disp_with_disp_at_the_bottom() {
        let node = Node::new(
            1,
            NodeKind::Material3D,
            "3D Material".into(),
            [0.0, 0.0],
        );
        let captions: Vec<_> = (0..node.inputs.len())
            .map(|i| port_caption(&node, i))
            .collect();
        assert_eq!(
            captions,
            vec!["DISP", "COLOR", "METAL", "ROUGH", "A"]
        );
        assert_eq!(material_visual_rank(MATERIAL_CUTOFF_SLOT), Some(0));
        assert_eq!(material_visual_rank(MATERIAL_HEIGHT_SLOT), Some(4));
    }

    #[test]
    fn viewer_a_and_b_ports_are_labelled_and_b_hides_until_compare() {
        let mut node = Node::new(1, NodeKind::Viewer, "Viewer1".into(), [0.0, 0.0]);
        assert_eq!(port_caption(&node, 0), "A");
        assert_eq!(port_caption(&node, 1), "B");
        assert_eq!(input_port(&node, 0).0, PortSide::Top);
        assert_eq!(input_port(&node, 1).0, PortSide::Top);
        assert!(viewer_port_visible(&node, 0));
        assert!(!viewer_port_visible(&node, 1));

        node.param_mut("compare").unwrap().value = crate::model::Value::Bool(true);
        assert!(viewer_port_visible(&node, 1));
    }

    #[test]
    fn port_dots_are_one_and_a_half_times_the_original_size() {
        assert!((port_dot_radius(1.0) - 6.0).abs() < 1e-6);
        assert!((port_dot_radius(0.25) - 3.75).abs() < 1e-6);
        assert!((port_dot_radius(4.0) - 7.5).abs() < 1e-6);
    }

    #[test]
    fn noodles_are_one_neutral_grey_for_every_socket() {
        for kind in [NodeKind::Merge, NodeKind::MultiMerge, NodeKind::Viewer] {
            let node = Node::new(1, kind, "N".into(), [0.0, 0.0]);
            for slot in 0..node.inputs.len() {
                assert_eq!(
                    noodle_color(&node, slot),
                    theme::PORT,
                    "{kind:?} socket {slot} must not tint the wire"
                );
            }
        }
    }

    #[test]
    fn multimerge_uses_merge_port_colours_and_numbered_pairs() {
        let mut node = Node::new(1, NodeKind::MultiMerge, "MultiMerge1".into(), [0.0, 0.0]);
        assert_eq!(node.input_labels(), vec!["Background", "FG0", "Mask0"]);
        assert_eq!(port_caption(&node, 0), "BG");
        assert_eq!(port_caption(&node, 1), "FG0");
        assert_eq!(port_caption(&node, 2), "M0");
        assert_eq!(input_port(&node, 0).0, PortSide::Top);
        assert_eq!(input_port(&node, 1).0, PortSide::Left);
        assert_eq!(input_port(&node, 2).0, PortSide::Right);

        // Exact Merge port-dot colours: yellow FGs, blue mattes, red BG.
        // Wires themselves stay neutral grey (see the test above).
        assert_eq!(port_color(&node, 0), theme::PORT_BACKGROUND);
        assert_eq!(port_color(&node, 1), theme::PORT_FOREGROUND);
        assert_eq!(port_color(&node, 2), theme::PORT_MASK);

        assert!(node.set_multimerge_inputs(12));
        assert_eq!(port_caption(&node, 19), "FG9");
        assert_eq!(port_caption(&node, 20), "M9");
        assert_eq!(port_color(&node, 19), theme::PORT_FOREGROUND);
        assert_eq!(port_color(&node, 20), theme::PORT_MASK);
        assert_eq!(node.size()[1], 200.0);
        let foreground_ys: Vec<f32> = (0..10)
            .map(|i| input_port(&node, multimerge_fg_slot(i)).1.y)
            .collect();
        assert!(foreground_ys.windows(2).all(|w| w[1] > w[0]));
        assert!(foreground_ys.iter().all(|y| *y > 0.0 && *y <= 200.0));
        let matte_ys: Vec<f32> = (0..10)
            .map(|i| input_port(&node, multimerge_fg_mask_slot(i)).1.y)
            .collect();
        assert!(matte_ys.windows(2).all(|w| w[1] > w[0]));
        assert!(matte_ys.iter().all(|y| *y > 0.0 && *y <= 200.0));
        assert_eq!(
            multimerge_foreground_count(node.inputs.len()),
            crate::model::MULTIMERGE_MAX_FOREGROUNDS
        );
    }

    #[test]
    fn scene_3d_header_and_object_ports_follow_the_growing_tile() {
        let mut node = Node::new(1, NodeKind::Scene3D, "Scene3D1".into(), [0.0, 0.0]);
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let zoom = 1.0;
        let pan = Vec2::ZERO;
        let r = sr(world_rect(&node), canvas, zoom, pan);
        assert_eq!(r.height(), 60.0);
        assert!((node_header_rect(&node, r, zoom).height() - 27.6).abs() < 0.01);

        // Five object sockets: CAM stays on top, each object gets a left-edge
        // row, and the title strip grows into the tall header from the mockup.
        assert!(node.set_scene_inputs(6));
        let r = sr(world_rect(&node), canvas, zoom, pan);
        assert_eq!(r.height(), 120.0);
        assert_eq!(node_header_rect(&node, r, zoom).height(), 54.0);

        assert_eq!(input_port(&node, 0).0, PortSide::Top);
        let ys: Vec<f32> = (1..6).map(|i| input_port(&node, i).1.y).collect();
        assert_eq!(ys, vec![20.0, 40.0, 60.0, 80.0, 100.0]);
        assert!(ys.iter().all(|y| *y >= 0.0 && *y <= 120.0));
    }

    #[test]
    fn toggle_node_selection_adds_and_removes_members() {
        let mut selection = vec![1, 2, 3];
        assert!(toggle_node_selection(&mut selection, 2));
        assert_eq!(selection, vec![1, 3]);
        assert!(toggle_node_selection(&mut selection, 2));
        assert_eq!(selection, vec![1, 3, 2]);
        assert!(toggle_node_selection(&mut selection, 1));
        assert!(toggle_node_selection(&mut selection, 3));
        assert!(!toggle_node_selection(&mut selection, 2));
        assert!(selection.is_empty());
    }

    #[test]
    fn ctrl_click_hit_test_inserts_null_into_connection() {
        let mut graph = Graph::new();
        let source = graph.add_node(NodeKind::Background, [50.0, 50.0]);
        let target = graph.add_node(NodeKind::Blur, [350.0, 50.0]);
        graph.connect(source, target, 0).unwrap();

        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let zoom = 1.0;
        let pan = Vec2::ZERO;
        let p0 = ts(port_out_world(graph.node(source).unwrap()), rect, zoom, pan);
        let p1 = ts(port_in_world(graph.node(target).unwrap(), 0), rect, zoom, pan);
        let on_curve = cubic_at(&noodle_points(p0, p1, zoom), 0.5);

        assert_eq!(
            hit_noodle(&graph, &none(), on_curve, rect, zoom, pan, NoodleStyle::Curved),
            Some((target, 0, source))
        );

        let mut st = GraphViewState::default();
        let mut actions = Vec::new();
        assert!(insert_null(
            &mut graph,
            &none(),
            &mut st,
            &mut actions,
            (on_curve, rect, zoom, pan)
        ));
        let null = graph.node(target).unwrap().inputs[0].unwrap();
        assert_eq!(graph.node(null).unwrap().kind, NodeKind::Null);
        assert_eq!(graph.node(null).unwrap().inputs[0], Some(source));
        assert_eq!(actions.len(), 1);
    }

    #[test]
    fn dragging_a_node_ignores_noodles_attached_to_it() {
        let mut graph = Graph::new();
        let source = graph.add_node(NodeKind::Background, [50.0, 50.0]);
        let dragged = graph.add_node(NodeKind::Blur, [350.0, 50.0]);
        graph.connect(source, dragged, 0).unwrap();

        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let (zoom, pan) = (1.0, Vec2::ZERO);
        let p0 = ts(port_out_world(graph.node(source).unwrap()), rect, zoom, pan);
        let p1 = ts(port_in_world(graph.node(dragged).unwrap(), 0), rect, zoom, pan);
        let on_curve = cubic_at(&noodle_points(p0, p1, zoom), 0.5);

        assert_eq!(
            hit_noodle(&graph, &none(), on_curve, rect, zoom, pan, NoodleStyle::Curved),
            Some((dragged, 0, source))
        );
        assert_eq!(
            hit_noodle_excluding(&graph, &none(), on_curve, rect, zoom, pan, &[dragged], NoodleStyle::Curved),
            None,
            "a dragged node must not insert itself into its own connection"
        );
    }

    #[test]
    fn straight_noodles_hit_test_along_the_segment() {
        let mut graph = Graph::new();
        let source = graph.add_node(NodeKind::Background, [50.0, 50.0]);
        let target = graph.add_node(NodeKind::Blur, [250.0, 350.0]);
        graph.connect(source, target, 0).unwrap();

        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let (zoom, pan) = (1.0, Vec2::ZERO);
        let p0 = ts(port_out_world(graph.node(source).unwrap()), rect, zoom, pan);
        let p1 = ts(port_in_world(graph.node(target).unwrap(), 0), rect, zoom, pan);
        // A symmetric cubic shares its midpoint with the straight segment, so
        // compare a quarter of the way along where the bow is visible.
        let t = 0.25;
        let straight_point = p0.lerp(p1, t);
        let curved_point = cubic_at(&noodle_points(p0, p1, zoom), t);

        assert!(curved_point.distance(straight_point) > 8.0);
        assert!(noodle_distance(straight_point, p0, p1, zoom, NoodleStyle::Straight) < 0.01);
        assert!(noodle_distance(curved_point, p0, p1, zoom, NoodleStyle::Straight) > 8.0);
        assert_eq!(
            hit_noodle(&graph, &none(), straight_point, rect, zoom, pan, NoodleStyle::Straight),
            Some((target, 0, source))
        );
        assert_eq!(
            hit_noodle(&graph, &none(), curved_point, rect, zoom, pan, NoodleStyle::Straight),
            None
        );
    }

    #[test]
    fn noodle_style_defaults_to_curved() {
        assert_eq!(GraphViewState::default().noodle_style, NoodleStyle::Curved);
    }

    #[test]
    fn open_rename_field_does_not_force_continuous_repaint() {
        let mut state = GraphViewState::default();
        state.rename = Some((1, "draft".into()));
        assert!(!state.is_interacting());
    }

    #[test]
    fn graph_interaction_is_reported_for_layout_gestures() {
        let mut state = GraphViewState::default();
        assert!(!state.is_interacting());
        state.drag = Some(Vec::new());
        assert!(state.is_interacting());
        state.drag = None;
        state.link = Some((1, Pos2::ZERO));
        assert!(state.is_interacting());
    }

    #[test]
    fn app_selection_replaces_stale_graph_selection_when_idle() {
        let mut state = GraphViewState::default();
        state.selection = vec![1, 2, 3];
        sync_selection_from_app(&mut state, Some(9), &[9]);
        assert_eq!(state.selection, vec![9]);

        state.selection = vec![1, 2, 3];
        sync_selection_from_app(&mut state, None, &[4, 5]);
        assert_eq!(state.selection, vec![4, 5]);

        state.selection = vec![1, 2, 3];
        sync_selection_from_app(&mut state, Some(7), &[]);
        assert_eq!(state.selection, vec![7]);
    }

    #[test]
    fn an_active_gesture_keeps_its_own_selection_until_release() {
        let mut state = GraphViewState::default();
        state.selection = vec![1, 2];
        state.drag = Some(Vec::new());
        sync_selection_from_app(&mut state, Some(9), &[9]);
        assert_eq!(state.selection, vec![1, 2]);
        clear_pointer_gesture(&mut state);
        assert!(!state.is_interacting());
        sync_selection_from_app(&mut state, Some(9), &[9]);
        assert_eq!(state.selection, vec![9]);
    }

    /// Drive the real canvas with egui input, rather than testing only the
    /// coordinate helpers. Selection actions are applied just like the app.
    fn pointer_frame(
        ctx: &egui::Context,
        state: &mut GraphViewState,
        graph: &mut Graph,
        selected: &mut Option<NodeId>,
        time: f64,
        events: Vec<egui::Event>,
    ) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let selection = state.selection.clone();
        let mut actions = Vec::new();
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::none())
                .show(ctx, |ui| {
                    show(ui, state, graph, *selected, &selection, None,
                        &HashMap::new(), &mut actions, None);
                });
        });
        for action in actions {
            match action {
                Action::Select(id) => *selected = Some(id),
                Action::SelectMany(ids) => {
                    *selected = ids.first().copied();
                    state.selection = ids;
                }
                Action::DeselectAll => {
                    *selected = None;
                    state.selection.clear();
                }
                _ => {}
            }
        }
    }

    fn mouse_button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn fast_drag_uses_pressed_node_even_when_pointer_reaches_another_node() {
        let ctx = egui::Context::default();
        let mut graph = Graph::new();
        let first = graph.add_node(NodeKind::Background, [100.0, 100.0]);
        let other = graph.add_node(NodeKind::Background, [500.0, 100.0]);
        let mut state = GraphViewState {
            zoom: 1.0, pan: Vec2::ZERO, needs_fit: false,
            ..Default::default()
        };
        let mut selected = None;
        let start = Pos2::new(130.0, 112.0);
        let end = start + Vec2::new(400.0, 0.0);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.0,
            vec![egui::Event::PointerMoved(start)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.02,
            vec![mouse_button(start, true)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.04,
            vec![egui::Event::PointerMoved(end)]);
        assert_eq!(selected, Some(first), "pick must use the mouse-down position");
        assert_eq!(graph.node(first).unwrap().pos, [500.0, 100.0]);
        assert_eq!(graph.node(other).unwrap().pos, [500.0, 100.0]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.06,
            vec![mouse_button(end, false)]);
        assert!(state.drag.is_none());
    }

    #[test]
    fn long_drags_repeat_without_an_idle_frame_at_multiple_zoom_levels() {
        for zoom in [0.5, 1.0, 1.5] {
            let ctx = egui::Context::default();
            let mut graph = Graph::new();
            let id = graph.add_node(NodeKind::Background, [100.0, 100.0]);
            let mut state = GraphViewState {
                zoom, pan: Vec2::ZERO, needs_fit: false,
                ..Default::default()
            };
            let mut selected = None;
            let mut time = 0.0;
            pointer_frame(&ctx, &mut state, &mut graph, &mut selected, time, vec![]);
            for delta in [Vec2::new(350.0, 110.0), Vec2::new(-300.0, 70.0),
                          Vec2::new(450.0, -60.0)] {
                let before = graph.node(id).unwrap().pos;
                let start = ts(Pos2::new(before[0] + 35.0, before[1] + 12.0),
                    state.canvas, zoom, state.pan);
                let end = start + delta;
                time += 0.02;
                pointer_frame(&ctx, &mut state, &mut graph, &mut selected, time,
                    vec![egui::Event::PointerMoved(start), mouse_button(start, true)]);
                time += 0.02;
                pointer_frame(&ctx, &mut state, &mut graph, &mut selected, time,
                    vec![egui::Event::PointerMoved(end)]);
                let after = graph.node(id).unwrap().pos;
                assert!((after[0] - before[0] - delta.x / zoom).abs() < 0.001);
                assert!((after[1] - before[1] - delta.y / zoom).abs() < 0.001);
                time += 0.02;
                pointer_frame(&ctx, &mut state, &mut graph, &mut selected, time,
                    vec![mouse_button(end, false)]);
                assert!(state.drag.is_none(), "release must allow the next drag immediately");
            }
        }
    }

    #[test]
    fn supplied_project_draws_every_node_at_minimum_zoom() {
        let Some(path) = std::env::var_os("NODA_INTERACTION_PROJECT") else {
            return;
        };
        let path = std::path::PathBuf::from(path);
        let mut project = crate::model::Project::load(&path).unwrap();
        let ctx = egui::Context::default();
        let mut selected = None;
        let centres: Vec<_> = project
            .graph
            .nodes
            .iter()
            .map(|n| (n.pos[0], n.pos[1]))
            .collect();
        for (i, centre) in centres.into_iter().enumerate() {
            let mut state = GraphViewState {
                zoom: 0.18,
                pan: Vec2::new(600.0 - centre.0 * 0.18, 400.0 - centre.1 * 0.18),
                needs_fit: false,
                ..Default::default()
            };
            pointer_frame(
                &ctx,
                &mut state,
                &mut project.graph,
                &mut selected,
                i as f64 * 0.01,
                vec![],
            );
        }
    }

    #[test]
    fn supplied_project_accepts_repeated_drags_without_changing_other_nodes() {
        let Some(path) = std::env::var_os("NODA_INTERACTION_PROJECT") else { return };
        let path = std::path::PathBuf::from(path);
        let original = std::fs::read(&path).unwrap();
        let mut project = crate::model::Project::load(&path).unwrap();
        let id = project.graph.nodes.iter()
            .find(|n| n.kind == NodeKind::FileIn).unwrap().id;
        let others: Vec<_> = project.graph.nodes.iter()
            .filter(|n| n.id != id).map(|n| (n.id, n.pos)).collect();
        let pos = project.graph.node(id).unwrap().pos;
        let ctx = egui::Context::default();
        let mut state = GraphViewState {
            zoom: 1.0, pan: Vec2::new(100.0 - pos[0], 100.0 - pos[1]),
            needs_fit: false, ..Default::default()
        };
        let mut selected = None;
        let mut time = 0.0;
        pointer_frame(&ctx, &mut state, &mut project.graph, &mut selected, time, vec![]);
        for delta in [Vec2::new(400.0, 100.0), Vec2::new(-300.0, 60.0)] {
            let before = project.graph.node(id).unwrap().pos;
            let start = ts(Pos2::new(before[0] + 35.0, before[1] + 12.0),
                state.canvas, state.zoom, state.pan);
            let end = start + delta;
            time += 0.02;
            pointer_frame(&ctx, &mut state, &mut project.graph, &mut selected, time,
                vec![egui::Event::PointerMoved(start), mouse_button(start, true)]);
            time += 0.02;
            pointer_frame(&ctx, &mut state, &mut project.graph, &mut selected, time,
                vec![egui::Event::PointerMoved(end)]);
            let after = project.graph.node(id).unwrap().pos;
            assert!((after[0] - before[0] - delta.x).abs() < 0.001);
            assert!((after[1] - before[1] - delta.y).abs() < 0.001);
            time += 0.02;
            pointer_frame(&ctx, &mut state, &mut project.graph, &mut selected, time,
                vec![mouse_button(end, false)]);
            assert!(state.drag.is_none());
        }
        for (other, pos) in others {
            assert_eq!(project.graph.node(other).unwrap().pos, pos);
        }
        assert_eq!(std::fs::read(&path).unwrap(), original, "reference must stay read-only");
    }

    #[test]
    fn stale_gesture_cleanup_skips_the_release_frame() {
        assert!(!should_clear_pointer_gesture(true, false));
        assert!(!should_clear_pointer_gesture(false, true));
        assert!(should_clear_pointer_gesture(false, false));
    }

    #[test]
    fn clicking_empty_space_clears_the_app_selection() {
        let ctx = egui::Context::default();
        let mut graph = Graph::new();
        let id = graph.add_node(NodeKind::Background, [100.0, 100.0]);
        let mut state = GraphViewState {
            zoom: 1.0, pan: Vec2::ZERO, needs_fit: false,
            selection: vec![id], ..Default::default()
        };
        let mut selected = Some(id);
        let p = Pos2::new(600.0, 600.0);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.0,
            vec![egui::Event::PointerMoved(p)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.02,
            vec![mouse_button(p, true)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.04,
            vec![mouse_button(p, false)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.06, vec![]);
        assert_eq!(selected, None, "click on empty space must reach the app");
        assert!(state.selection.is_empty());
    }

    #[test]
    fn empty_marquee_drag_clears_the_app_selection() {
        let ctx = egui::Context::default();
        let mut graph = Graph::new();
        let id = graph.add_node(NodeKind::Background, [100.0, 100.0]);
        let mut state = GraphViewState {
            zoom: 1.0, pan: Vec2::ZERO, needs_fit: false,
            selection: vec![id], ..Default::default()
        };
        let mut selected = Some(id);
        let start = Pos2::new(600.0, 600.0);
        let end = Pos2::new(660.0, 650.0);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.0,
            vec![egui::Event::PointerMoved(start)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.02,
            vec![mouse_button(start, true)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.04,
            vec![egui::Event::PointerMoved(end)]);
        assert!(state.marquee.is_some(), "the empty drag must start a marquee");
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.06,
            vec![mouse_button(end, false)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.08, vec![]);
        assert_eq!(selected, None, "empty marquee must reach the app");
        assert!(state.selection.is_empty());
        assert!(state.marquee.is_none());
    }

    #[test]
    fn backdrop_body_starts_a_marquee_while_the_title_bar_selects_and_drags() {
        let ctx = egui::Context::default();
        let mut graph = Graph::new();
        let frame = graph.add_node(NodeKind::Backdrop, [0.0, 0.0]);
        graph.node_mut(frame).unwrap().set_f("width", 600.0);
        graph.node_mut(frame).unwrap().set_f("height", 400.0);
        let inside = graph.add_node(NodeKind::Blur, [120.0, 120.0]);
        let mut state = GraphViewState {
            zoom: 1.0, pan: Vec2::ZERO, needs_fit: false,
            ..Default::default()
        };
        let mut selected = None;
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.0, vec![]);

        // Drag inside the body: a marquee starts, selects the node it holds
        // and leaves the frame where it was.
        let start = ts(Pos2::new(20.0, 80.0), state.canvas, state.zoom, state.pan);
        let end = ts(Pos2::new(520.0, 380.0), state.canvas, state.zoom, state.pan);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.02,
            vec![egui::Event::PointerMoved(start)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.04,
            vec![mouse_button(start, true)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.06,
            vec![egui::Event::PointerMoved(end)]);
        assert!(state.marquee.is_some(), "the backdrop body must start a marquee");
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.08,
            vec![mouse_button(end, false)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.10, vec![]);
        assert_eq!(state.selection, vec![inside]);
        assert_eq!(graph.node(frame).unwrap().pos, [0.0, 0.0]);

        // Dragging the title bar still grabs the frame and its contents.
        let title = ts(Pos2::new(60.0, 10.0), state.canvas, state.zoom, state.pan);
        let moved = title + Vec2::new(30.0, 20.0);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.12,
            vec![egui::Event::PointerMoved(title)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.14,
            vec![mouse_button(title, true)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.16,
            vec![egui::Event::PointerMoved(moved)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.18,
            vec![mouse_button(moved, false)]);
        pointer_frame(&ctx, &mut state, &mut graph, &mut selected, 0.20, vec![]);
        assert_eq!(state.selection, vec![frame]);
        assert_eq!(graph.node(frame).unwrap().pos, [30.0, 20.0]);
        assert_eq!(graph.node(inside).unwrap().pos, [150.0, 140.0]);
    }

    #[test]
    fn primary_in_ports_are_on_top_for_every_node() {
        for (i, kind) in NodeKind::ALL.iter().enumerate() {
            let node = Node::new(i as NodeId + 1, *kind, format!("{kind:?}"), [0.0, 0.0]);
            for (slot, label) in node.input_labels().iter().enumerate() {
                let primary = label == "Input"
                    || label.starts_with("Input ")
                    || label == "Source"
                    || label == "Background"
                    || label == "B";
                if !primary {
                    continue;
                }
                let (side, pos) = input_port(&node, slot);
                assert_eq!(side, PortSide::Top, "{kind:?} slot {slot}");
                assert!((pos.y - world_rect(&node).top()).abs() < 1e-6);
            }
        }

        let file_out = Node::new(900, NodeKind::FileOut, "FileOut".into(), [0.0, 0.0]);
        assert_eq!(input_port(&file_out, 0).0, PortSide::Top);
        let null = Node::new(901, NodeKind::Null, "Null1".into(), [0.0, 0.0]);
        assert_eq!(input_port(&null, 0).0, PortSide::Top);
    }

    #[test]
    fn multi_input_nodes_keep_foreground_left_and_mask_right() {
        let node = Node::new(1, NodeKind::Merge, "Merge1".into(), [0.0, 0.0]);
        assert_eq!(input_port(&node, 0).0, PortSide::Left);
        assert_eq!(input_port(&node, 1).0, PortSide::Top);
        assert_eq!(input_port(&node, 2).0, PortSide::Right);
    }

    #[test]
    fn depth_inputs_are_captioned_z_on_the_node() {
        let defocus = Node::new(1, NodeKind::Defocus, "Defocus1".into(), [0.0, 0.0]);
        let captions: Vec<String> = (0..defocus.inputs.len())
            .map(|i| port_caption(&defocus, i))
            .collect();
        assert_eq!(captions, vec!["IN", "Z", "M"]);
        assert_eq!(input_port(&defocus, 1).0, PortSide::Left);

        let relight = Node::new(2, NodeKind::Relight2D, "Relight2D1".into(), [0.0, 0.0]);
        assert_eq!(port_caption(&relight, 2), "Z");
    }

    #[test]
    fn speck_inputs_are_named_and_spaced_for_reading() {
        let node = Node::new(1, NodeKind::Speck, "Speck1".into(), [0.0, 0.0]);
        let captions: Vec<String> = (0..node.inputs.len())
            .map(|i| port_caption(&node, i))
            .collect();
        assert_eq!(
            captions,
            vec!["Fg", "PFg", "C", "Bg", "InM", "OutM", "Mask"]
        );

        let size = node.size();
        assert!(size[1] >= 100.0, "Speck needs room for six left inputs");
        let mut ys: Vec<f32> = (0..6).map(|i| port_in_world(&node, i).y).collect();
        ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
        for pair in ys.windows(2) {
            assert!(
                pair[1] - pair[0] >= 14.0,
                "Speck input captions would overlap"
            );
        }

        let color = Node::new(2, NodeKind::SpeckColor, "SpeckColor1".into(), [0.0, 0.0]);
        let color_captions: Vec<String> = (0..color.inputs.len())
            .map(|i| port_caption(&color, i))
            .collect();
        assert_eq!(color_captions, vec!["Source", "InM", "Mask"]);
        assert!(color.size()[1] >= 56.0);
    }

    #[test]
    fn dragging_near_an_input_snaps_to_it() {
        let mut graph = Graph::new();
        let source = graph.add_node(NodeKind::Background, [50.0, 50.0]);
        let target = graph.add_node(NodeKind::Blur, [350.0, 50.0]);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let zoom = 1.0;
        let pan = Vec2::ZERO;
        let port = ts(
            port_in_world(graph.node(target).unwrap(), 0),
            rect,
            zoom,
            pan,
        );

        let snap = nearest_input_port(
            &graph,
            &none(),
            port + Vec2::new(22.0, 12.0),
            rect,
            zoom,
            pan,
            source,
            28.0,
        );
        assert_eq!(snap.map(|(id, slot, _)| (id, slot)), Some((target, 0)));
    }

    #[test]
    fn dropping_a_mask_node_on_a_body_targets_the_mask_input() {
        let mut graph = Graph::new();
        let mask = graph.add_node(NodeKind::Roto, [50.0, 50.0]);
        let target = graph.add_node(NodeKind::Blur, [350.0, 50.0]);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let zoom = 1.0;
        let pan = Vec2::ZERO;
        let center = sr(world_rect(graph.node(target).unwrap()), rect, zoom, pan).center();

        let snap = mask_drop_target(&graph, &none(), mask, center, rect, zoom, pan);
        assert_eq!(
            snap.map(|(id, slot, _)| (id, slot)),
            Some((target, NodeKind::Blur.mask_slot()))
        );

        let plain = graph.add_node(NodeKind::Background, [50.0, 300.0]);
        assert!(mask_drop_target(&graph, &none(), plain, center, rect, zoom, pan).is_none());
    }

    #[test]
    fn mask_dot_has_a_generous_grab_area() {
        let mut graph = Graph::new();
        let target = graph.add_node(NodeKind::Blur, [350.0, 50.0]);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let zoom = 1.0;
        let pan = Vec2::ZERO;
        let slot = NodeKind::Blur.mask_slot();
        let mask_port = ts(
            port_in_world(graph.node(target).unwrap(), slot),
            rect,
            zoom,
            pan,
        );
        // Outside the old 9 px hit area, inside the new 16 px mask area.
        let near = mask_port + Vec2::new(12.0, 8.0);
        assert_eq!(hit_mask_port(&graph, &none(), near, rect, zoom, pan), Some((target, slot)));

        let primary = ts(
            port_in_world(graph.node(target).unwrap(), 0),
            rect,
            zoom,
            pan,
        );
        assert!(hit_mask_port(&graph, &none(), primary, rect, zoom, pan).is_none());
    }

    #[test]
    fn reverse_link_noodle_stays_anchored_to_the_mask_port() {
        let mut graph = Graph::new();
        let mask = graph.add_node(NodeKind::Roto, [50.0, 50.0]);
        let target = graph.add_node(NodeKind::Blur, [350.0, 50.0]);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let zoom = 1.0;
        let pan = Vec2::ZERO;
        let slot = NodeKind::Blur.mask_slot();
        let mask_port = ts(
            port_in_world(graph.node(target).unwrap(), slot),
            rect,
            zoom,
            pan,
        );
        let pointer = Pos2::new(120.0, 300.0);
        let mut st = GraphViewState::default();
        st.rev_link = Some((target, slot, pointer));

        let (start, end) = rev_link_endpoints(&graph, &st, rect, zoom, pan).unwrap();
        assert_eq!(end, mask_port);
        assert_eq!(start, pointer);
        assert!(start.distance(end) > 20.0, "live noodle must have length");

        st.rev_link_snap = Some(mask);
        let (start, end) = rev_link_endpoints(&graph, &st, rect, zoom, pan).unwrap();
        assert_eq!(start, ts(port_out_world(graph.node(mask).unwrap()), rect, zoom, pan));
        assert_eq!(end, mask_port);
    }

    #[test]
    fn dragging_backwards_from_a_mask_finds_a_source_or_its_body() {
        let mut graph = Graph::new();
        let mask = graph.add_node(NodeKind::Roto, [50.0, 50.0]);
        let target = graph.add_node(NodeKind::Blur, [350.0, 50.0]);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let zoom = 1.0;
        let pan = Vec2::ZERO;

        let out = ts(port_out_world(graph.node(mask).unwrap()), rect, zoom, pan);
        let snap = nearest_output_port(
            &graph,
            &none(),
            out + Vec2::new(18.0, -6.0),
            rect,
            zoom,
            pan,
            target,
            28.0,
        );
        assert_eq!(snap.map(|(id, _)| id), Some(mask));

        let body = sr(world_rect(graph.node(mask).unwrap()), rect, zoom, pan).center();
        assert_eq!(
            reverse_source_target(&graph, &none(), target, body, rect, zoom, pan).map(|(id, _)| id),
            Some(mask)
        );
    }

    #[test]
    fn dragging_a_selection_preserves_relative_positions() {
        let mut graph = Graph::new();
        let a = graph.add_node(NodeKind::Blur, [100.0, 100.0]);
        let b = graph.add_node(NodeKind::Gamma, [300.0, 100.0]);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let zoom = 1.0;
        let pan = Vec2::ZERO;
        let pointer = ts(Pos2::new(110.0, 110.0), rect, zoom, pan);

        let offsets = drag_offsets(&graph, &[a, b], pointer, rect, zoom, pan);
        assert_eq!(offsets.len(), 2);
        let moved_pointer = pointer + Vec2::new(40.0, 60.0);
        for (id, off) in offsets {
            let world = tw(moved_pointer, rect, zoom, pan) - off;
            graph.node_mut(id).unwrap().pos = [world.x, world.y];
        }
        let a_pos = graph.node(a).unwrap().pos;
        let b_pos = graph.node(b).unwrap().pos;
        assert_eq!(a_pos, [140.0, 160.0]);
        assert_eq!(b_pos, [340.0, 160.0]);
        assert_eq!(b_pos[0] - a_pos[0], 200.0);
    }

    #[test]
    fn backdrop_content_and_resize_are_hit_testable() {
        let mut graph = Graph::new();
        let frame = graph.add_node(NodeKind::Backdrop, [0.0, 0.0]);
        let inside = graph.add_node(NodeKind::Blur, [100.0, 80.0]);
        let outside = graph.add_node(NodeKind::Gamma, [800.0, 80.0]);
        let nested = graph.add_node(NodeKind::Backdrop, [20.0, 20.0]);
        graph.node_mut(nested).unwrap().set_f("width", 100.0);
        graph.node_mut(nested).unwrap().set_f("height", 80.0);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let zoom = 1.0;
        let pan = Vec2::ZERO;

        let content = nodes_in_backdrop(&graph, frame);
        assert!(content.contains(&inside));
        assert!(!content.contains(&outside));
        assert!(!content.contains(&nested));

        let corner = world_rect(graph.node(frame).unwrap()).right_bottom();
        let hit = hit_backdrop_resize(&graph, &none(), ts(corner, rect, zoom, pan), rect, zoom, pan);
        assert_eq!(hit.map(|(id, _)| id), Some(frame));
        set_backdrop_size(graph.node_mut(frame).unwrap(), 900.0, 50.0);
        assert_eq!(graph.node(frame).unwrap().size(), [900.0, 100.0]);

        // A real node inside the frame still takes priority over the frame.
        let inside_center = sr(world_rect(graph.node(inside).unwrap()), rect, zoom, pan).center();
        assert_eq!(hit_node(&graph, &none(), inside_center, rect, zoom, pan), Some(inside));
        assert!(hit_backdrop(&graph, &none(), inside_center, rect, zoom, pan).is_some());

        // Only the title bar picks an open frame; its body is canvas.
        let frame_rect = world_rect(graph.node(frame).unwrap());
        let header_pt = ts(frame_rect.min + Vec2::new(40.0, 8.0), rect, zoom, pan);
        assert_eq!(
            hit_backdrop_title(&graph, &none(), header_pt, rect, zoom, pan),
            Some(frame)
        );
        assert_eq!(
            hit_backdrop_title(&graph, &none(), inside_center, rect, zoom, pan),
            None
        );

        // A Backdrop has no output dot even though its rectangle has a bottom
        // edge, so noodles can never start from the frame itself.
        let bottom = Pos2::new(frame_rect.center().x, frame_rect.bottom());
        assert!(hit_port(&graph, &none(), ts(bottom, rect, zoom, pan), rect, zoom, pan).is_none());
    }

    /// A frame holding one Blur, closed into a group.
    fn closed_group() -> (Graph, NodeId, NodeId) {
        let mut graph = Graph::new();
        let frame = graph.add_node(NodeKind::Backdrop, [0.0, 0.0]);
        graph.node_mut(frame).unwrap().set_f("width", 400.0);
        graph.node_mut(frame).unwrap().set_f("height", 300.0);
        let inside = graph.add_node(NodeKind::Blur, [60.0, 60.0]);
        let members = graph.frame_members(frame);
        let n = graph.node_mut(frame).unwrap();
        n.members = members;
        n.collapsed = true;
        (graph, frame, inside)
    }

    #[test]
    fn a_closed_group_is_picked_as_a_node_and_hides_its_contents() {
        let (graph, frame, inside) = closed_group();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let (zoom, pan) = (1.0, Vec2::ZERO);
        let hidden = graph.hidden_ids();
        assert!(hidden.contains(&inside));

        let tile = sr(world_rect(graph.node(frame).unwrap()), rect, zoom, pan);
        assert_eq!(tile.size(), Vec2::new(172.0, 34.0));
        assert_eq!(
            hit_node(&graph, &hidden, tile.center(), rect, zoom, pan),
            Some(frame)
        );
        assert_eq!(
            hit_header(&graph, &hidden, tile.center(), rect, zoom, pan),
            Some(frame)
        );

        // A group tile is not a frame: it has no resize corner and no output.
        let out = ts(
            port_out_world(graph.node(frame).unwrap()),
            rect,
            zoom,
            pan,
        );
        assert!(hit_port(&graph, &hidden, out, rect, zoom, pan).is_none());
        assert!(hit_backdrop(&graph, &hidden, tile.center(), rect, zoom, pan).is_none());

        // The contents are off the canvas: no hover, no click, no marquee.
        let inside_center = ts(Pos2::new(135.0, 77.0), rect, zoom, pan);
        assert_eq!(hit_node(&graph, &hidden, inside_center, rect, zoom, pan), None);
        assert_eq!(hit_header(&graph, &hidden, inside_center, rect, zoom, pan), None);
        assert!(hit_input_port(&graph, &hidden, inside_center, rect, zoom, pan).is_none());
    }

    #[test]
    fn the_arrow_is_the_only_way_in_and_out_of_a_closed_group() {
        let (graph, frame, _) = closed_group();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let (zoom, pan) = (1.0, Vec2::ZERO);
        let hidden = graph.hidden_ids();
        let tile = sr(world_rect(graph.node(frame).unwrap()), rect, zoom, pan);
        let header = node_header_rect(graph.node(frame).unwrap(), tile, zoom);
        let arrow = grouping::arrow_hit_rect(header, zoom);

        assert_eq!(
            hit_group_arrow(&graph, &hidden, arrow.center(), rect, zoom, pan),
            Some(frame)
        );
        // The body below the title strip still selects the tile.
        assert_eq!(
            hit_group_arrow(
                &graph,
                &hidden,
                Pos2::new(tile.center().x, tile.bottom() - 3.0),
                rect,
                zoom,
                pan
            ),
            None
        );

        // An open frame carries the same arrow in its own header, pointing up.
        let mut open = graph;
        open.node_mut(frame).unwrap().collapsed = false;
        let open_hidden = open.hidden_ids();
        let frame_rect = sr(world_rect(open.node(frame).unwrap()), rect, zoom, pan);
        let open_header = grouping::frame_header_rect(frame_rect, zoom);
        let open_arrow = grouping::arrow_hit_rect(open_header, zoom);
        assert_eq!(
            hit_group_arrow(&open, &open_hidden, open_arrow.center(), rect, zoom, pan),
            Some(frame)
        );
        assert!(open_hidden.is_empty(), "reopening brings the contents back");
    }

    #[test]
    fn a_source_preview_arrow_folds_only_the_thumbnail() {
        let mut graph = Graph::new();
        let file = graph.add_node(NodeKind::FileIn, [20.0, 30.0]);
        let other = graph.add_node(NodeKind::Blur, [220.0, 30.0]);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let (zoom, pan) = (1.0, Vec2::ZERO);
        let hidden = graph.hidden_ids();

        let r = sr(world_rect(graph.node(file).unwrap()), rect, zoom, pan);
        let header = node_header_rect(graph.node(file).unwrap(), r, zoom);
        let arrow = grouping::arrow_hit_rect(header, zoom);
        assert_eq!(
            hit_preview_arrow(&graph, &hidden, arrow.center(), rect, zoom, pan),
            Some(file)
        );
        assert_eq!(
            hit_preview_arrow(
                &graph,
                &hidden,
                Pos2::new(r.center().x, r.bottom() - 2.0),
                rect,
                zoom,
                pan
            ),
            None,
            "the body still belongs to the node"
        );
        assert_eq!(
            hit_preview_arrow(&graph, &hidden, arrow.center(), rect, zoom, pan),
            Some(file),
            "the arrow stays in place when the preview is folded"
        );

        graph.node_mut(file).unwrap().preview_collapsed = true;
        assert_eq!(world_rect(graph.node(file).unwrap()).height(), 34.0);
        let folded = sr(world_rect(graph.node(file).unwrap()), rect, zoom, pan);
        let folded_header = node_header_rect(graph.node(file).unwrap(), folded, zoom);
        let folded_arrow = grouping::arrow_hit_rect(folded_header, zoom);
        assert_eq!(
            hit_preview_arrow(&graph, &hidden, folded_arrow.center(), rect, zoom, pan),
            Some(file)
        );

        // A normal filter has no preview to fold.
        let other_r = sr(world_rect(graph.node(other).unwrap()), rect, zoom, pan);
        let other_header = node_header_rect(graph.node(other).unwrap(), other_r, zoom);
        let other_arrow = grouping::arrow_hit_rect(other_header, zoom);
        assert_eq!(
            hit_preview_arrow(&graph, &hidden, other_arrow.center(), rect, zoom, pan),
            None
        );
    }

    #[test]
    fn dragging_a_closed_group_carries_its_contents() {
        let (graph, frame, inside) = closed_group();
        let ids = drag_set(&graph, &[frame]);
        assert!(ids.contains(&frame));
        assert!(ids.contains(&inside), "the tile must move its group");

        // A regular node drags alone.
        assert_eq!(drag_set(&graph, &[inside]), vec![inside]);
    }

    #[test]
    fn noodles_that_vanish_into_a_group_are_not_clickable() {
        let mut graph = Graph::new();
        let frame = graph.add_node(NodeKind::Backdrop, [0.0, 0.0]);
        graph.node_mut(frame).unwrap().set_f("width", 400.0);
        graph.node_mut(frame).unwrap().set_f("height", 300.0);
        let source = graph.add_node(NodeKind::Background, [-300.0, 40.0]);
        let inside = graph.add_node(NodeKind::Blur, [60.0, 60.0]);
        graph.connect(source, inside, 0).unwrap();

        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0));
        let (zoom, pan) = (1.0, Vec2::ZERO);
        let p0 = ts(port_out_world(graph.node(source).unwrap()), rect, zoom, pan);
        let p1 = ts(port_in_world(graph.node(inside).unwrap(), 0), rect, zoom, pan);
        let on_curve = cubic_at(&noodle_points(p0, p1, zoom), 0.5);
        assert_eq!(
            hit_noodle(&graph, &none(), on_curve, rect, zoom, pan, NoodleStyle::Curved),
            Some((inside, 0, source))
        );

        let members = graph.frame_members(frame);
        let n = graph.node_mut(frame).unwrap();
        n.members = members;
        n.collapsed = true;
        let hidden = graph.hidden_ids();
        assert_eq!(
            hit_noodle(&graph, &hidden, on_curve, rect, zoom, pan, NoodleStyle::Curved),
            None,
            "a hidden link must not swallow clicks"
        );
    }

    #[test]
    fn marquee_and_framing_ignore_closed_group_contents() {
        let (mut graph, frame, inside) = closed_group();
        graph.node_mut(inside).unwrap().pos = [-800.0, -800.0];
        let hidden = graph.hidden_ids();
        let bounds = graph_content_bounds(&graph, &hidden).expect("the tile is content");
        assert_eq!(bounds.0[0], 0.0, "a hidden node must not stretch the finder");
        assert!(graph_content_bounds(&graph, &hidden).is_some());
        assert!(!hidden.contains(&frame));
    }

    #[test]
    fn screen_drop_positions_map_to_world_and_pick_the_painted_node() {
        let mut graph = Graph::new();
        let id = graph.add_node(NodeKind::FileIn, [40.0, 20.0]);
        let state = GraphViewState {
            canvas: Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0)),
            pan: Vec2::new(30.0, 10.0),
            zoom: 2.0,
            ..Default::default()
        };
        assert_eq!(state.world_at_screen(Pos2::new(110.0, 50.0)), [40.0, 20.0]);
        assert_eq!(state.node_at_screen(&graph, Pos2::new(130.0, 60.0)), Some(id));
        assert_eq!(state.node_at_screen(&graph, Pos2::new(390.0, 290.0)), None);
        assert_eq!(state.node_at_screen(&graph, Pos2::new(-10.0, 0.0)), None);
    }
}
