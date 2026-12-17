use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use super::{ops, Format, Image, TrackPointMap};
use crate::model::{MaskPoint, Node, NodeId, NodeKind, Value};

pub const SHAPE_OPTIONS: &[&str] = &["Spline", "Rectangle", "Ellipse"];
pub const FALLOFF_OPTIONS: &[&str] = &[
    "Linear",
    "PLinear",
    "Ease-in",
    "Ease-out",
    "Smooth",
];
pub const OPERATOR_OPTIONS: &[&str] = &[
    "Over",
    "Add",
    "Subtract",
    "Multiply",
    "Screen",
    "Max",
    "Min",
];
pub const LIFETIME_OPTIONS: &[&str] = &[
    "All",
    "Single",
    "From Start",
    "To End",
    "Custom",
];
pub const OUTPUT_COMPONENTS_OPTIONS: &[&str] = &["Alpha", "RGBA"];
/// Output format modes. `Project` preserves the historical behaviour and is
/// the default for old comps; `Input` follows the connected Source resolution.
pub const OUTPUT_FORMAT_OPTIONS: &[&str] = &["Project", "Input", "Custom"];
pub const OUTPUT_FORMAT_PROJECT: usize = 0;
pub const OUTPUT_FORMAT_INPUT: usize = 1;
pub const OUTPUT_FORMAT_CUSTOM: usize = 2;
/// Item families kept in the shared item table. Existing shape items store 0;
/// paint items store one of the `ITEM_*` brush values below.
pub const ITEM_SHAPE: usize = 0;
#[cfg_attr(not(test), allow(dead_code))]
pub const ITEM_BRUSH: usize = 1;
pub const ITEM_ERASER: usize = 2;
pub const ITEM_CLONE: usize = 3;
pub const ITEM_REVEAL: usize = 4;
/// Reveal's own erase mode. It is a modifier item, like ITEM_ERASER, but only
/// reduces Reveal coverage so brush strokes and the source plate stay intact.
pub const ITEM_REVEAL_ERASER: usize = 5;
/// Tools shown as top-level selections. Reveal Eraser is a mode inside the
/// Reveal tab, not a sixth toolbar entry.
pub const PAINT_TOOL_OPTIONS: &[&str] = &["Layers", "Brush", "Eraser", "Clone", "Reveal"];
/// Labels for every item type, including modifier-only paint items.
pub const PAINT_ITEM_LABELS: &[&str] = &[
    "Layers",
    "Brush",
    "Eraser",
    "Clone",
    "Reveal",
    "Reveal Eraser",
];
pub const CLONE_FILTER_OPTIONS: &[&str] = &["Bilinear", "Nearest"];
pub const SHAPES_PARAM: &str = "shapes";
/// Layer table: names, parent links and the transform owned by each layer.
/// Items still own their local transform; the renderer composes both.
pub const LAYERS_PARAM: &str = "layers";
pub const ACTIVE_PARAM: &str = "active";
pub const FEATHER_ENABLED_PARAM: &str = "feather_enabled";
/// Width restored when feathering is switched on for a hard-edged shape.
pub const DEFAULT_FEATHER: f32 = 8.0;

/// One sampled brush position. Positions are normalised so a stroke keeps its
/// place when the viewer switches between proxy and full resolution. Size and
/// hardness are copied per stamp, each paint event keeping the settings that
/// were active when it was drawn.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct RotoPaintStamp {
    pub pos: [f32; 2],
    pub size: f32,
    pub hardness: f32,
    pub opacity: f32,
}

/// A single drawable Roto item. Layers are a grouping label; render order is
/// the order of the array, matching Natron's item table.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct RotoShapeData {
    pub label: String,
    pub layer: String,
    /// Optional parent shape label. Parenting stays inside one layer and only
    /// changes the inherited transform, not the item's blend order.
    pub parent: Option<String>,
    pub item_type: usize,
    pub kind: usize,
    pub feather: f32,
    pub falloff: usize,
    pub opacity: f32,
    pub color: [f32; 4],
    pub operator: usize,
    pub invert: bool,
    pub visible: bool,
    pub locked: bool,
    /// Whether this item is used. Unticked strokes are hidden and cannot be
    /// erased. Legacy items predate this flag and default to true.
    pub used: bool,
    pub lifetime: usize,
    pub lifetime_frame: i32,
    /// Normalised image-space transform, matching the rest of Noda's Vec2 knobs.
    pub translate: [f32; 2],
    pub rotate: f32,
    pub scale: [f32; 2],
    pub pivot: [f32; 2],
    pub points: Vec<MaskPoint>,
    /// Bezier shapes drawn in the viewer stay open until the artist returns
    /// to the first point. Open shapes are guides and produce no matte.
    pub closed: bool,
    /// Brush/clone/reveal samples in item order.
    pub stroke: Vec<RotoPaintStamp>,
    /// Clone and Reveal read the Source input at this frame offset.
    pub time_offset: i32,
    /// Clone source transform in normalised image space.
    pub clone_translate: [f32; 2],
    pub clone_rotate: f32,
    pub clone_scale: [f32; 2],
    pub clone_center: [f32; 2],
    pub clone_filter: usize,
    pub black_outside: bool,
}

/// One row of the Roto layer hierarchy. A layer owns a transform that is
/// inherited by every item inside it; items keep their own local transform.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct RotoLayerData {
    pub name: String,
    pub parent: Option<String>,
    pub translate: [f32; 2],
    pub rotate: f32,
    pub scale: [f32; 2],
    pub pivot: [f32; 2],
}

impl Default for RotoLayerData {
    fn default() -> Self {
        Self {
            name: "Layer 1".into(),
            parent: None,
            translate: [0.0, 0.0],
            rotate: 0.0,
            scale: [1.0, 1.0],
            pivot: [0.5, 0.5],
        }
    }
}

impl Default for RotoShapeData {
    fn default() -> Self {
        Self {
            label: "Bezier 1".into(),
            layer: "Layer 1".into(),
            parent: None,
            item_type: ITEM_SHAPE,
            kind: 0,
            feather: 0.0,
            falloff: 4,
            opacity: 1.0,
            color: [1.0, 1.0, 1.0, 1.0],
            operator: 0,
            invert: false,
            visible: true,
            locked: false,
            // Legacy item tables predate this flag; keep old comps visible.
            used: true,
            lifetime: 0,
            lifetime_frame: 1,
            translate: [0.0, 0.0],
            rotate: 0.0,
            scale: [1.0, 1.0],
            pivot: [0.5, 0.5],
            points: default_points(0),
            closed: true,
            stroke: Vec::new(),
            time_offset: 0,
            clone_translate: [0.0, 0.0],
            clone_rotate: 0.0,
            clone_scale: [1.0, 1.0],
            clone_center: [0.5, 0.5],
            clone_filter: 0,
            black_outside: false,
        }
    }
}

pub fn default_points(kind: usize) -> Vec<MaskPoint> {
    if kind == 2 {
        // An ellipse needs automatic smooth tangents to stay round.
        let mut points = Vec::with_capacity(8);
        for i in 0..8 {
            let a = (i as f32 / 8.0) * std::f32::consts::TAU;
            points.push(MaskPoint::new(
                [0.5 + a.cos() * 0.25, 0.5 + a.sin() * 0.25],
                0.0,
            ));
        }
        return points;
    }
    // Splines and rectangles start as linear corners; `Z` smooths them later.
    vec![
        MaskPoint::linear([0.25, 0.25], 0.0),
        MaskPoint::linear([0.75, 0.25], 0.0),
        MaskPoint::linear([0.75, 0.75], 0.0),
        MaskPoint::linear([0.25, 0.75], 0.0),
    ]
}

pub fn default_shapes_json() -> String {
    "[]".into()
}

pub fn default_layers_json() -> String {
    "[]".into()
}

/// Feathering is opt-in for new Rotos. Older files without the knob keep their
/// stored softness so a migration does not visibly change existing comps.
pub fn feather_enabled(node: &Node) -> bool {
    node.param(FEATHER_ENABLED_PARAM)
        .map(|p| p.value.as_bool())
        .unwrap_or(true)
}

pub fn set_feather_enabled(node: &mut Node, enabled: bool) {
    if let Some(p) = node.param_mut(FEATHER_ENABLED_PARAM) {
        p.value = Value::Bool(enabled);
    }
}

fn without_falloff(points: Vec<MaskPoint>) -> Vec<MaskPoint> {
    points
        .into_iter()
        .map(|mut p| {
            p.falloff = 0.0;
            p
        })
        .collect()
}

fn value_text(node: &Node, key: &str) -> Option<String> {
    match node.param(key).map(|p| &p.value) {
        Some(Value::Text(s)) => Some(s.clone()),
        _ => None,
    }
}

pub fn decode(node: &Node) -> Vec<RotoShapeData> {
    let mut shapes = match value_text(node, SHAPES_PARAM) {
        // An explicitly empty item table is a new Roto waiting for shapes.
        Some(json) => serde_json::from_str::<Vec<RotoShapeData>>(&json)
            .unwrap_or_else(|_| vec![RotoShapeData::default()]),
        // Older nodes had no table; give them the legacy single shape.
        None => vec![RotoShapeData::default()],
    };
    normalise_shape_parents(&mut shapes);
    shapes
}

pub fn encode(node: &mut Node, shapes: &[RotoShapeData]) {
    let json = serde_json::to_string(shapes).unwrap_or_else(|_| "[]".into());
    node.set_text(SHAPES_PARAM, &json);
}

/// Decode the layer table. Older comps have no table; an empty table is
/// normalised from the item layer names before rendering.
pub fn decode_layers(node: &Node) -> Vec<RotoLayerData> {
    match value_text(node, LAYERS_PARAM) {
        Some(json) => serde_json::from_str::<Vec<RotoLayerData>>(&json).unwrap_or_default(),
        None => Vec::new(),
    }
}

pub fn encode_layers(node: &mut Node, layers: &[RotoLayerData]) {
    let json = serde_json::to_string(layers).unwrap_or_else(|_| "[]".into());
    node.set_text(LAYERS_PARAM, &json);
}

pub fn layer_index(layers: &[RotoLayerData], name: &str) -> Option<usize> {
    layers.iter().position(|layer| layer.name == name)
}

fn is_descendant(layers: &[RotoLayerData], candidate: &str, ancestor: &str) -> bool {
    let mut current = Some(candidate);
    for _ in 0..=layers.len() {
        let Some(name) = current else { return false };
        if name == ancestor {
            return true;
        }
        current = layer_index(layers, name)
            .and_then(|i| layers[i].parent.as_deref());
    }
    // A malformed loaded tree can still be cyclic; treat it as a descendant
    // so the UI never offers a parent that would close another loop.
    true
}

pub fn layer_parent(layers: &[RotoLayerData], name: &str) -> Option<String> {
    layer_index(layers, name).and_then(|i| layers[i].parent.clone())
}

/// Number of ancestors above a layer. Zero means a root layer.
pub fn layer_depth(layers: &[RotoLayerData], name: &str) -> usize {
    let mut current = name.to_string();
    let mut depth = 0;
    while let Some(parent) = layer_parent(layers, &current) {
        depth += 1;
        if depth > layers.len() {
            return 0;
        }
        current = parent;
    }
    depth
}

/// Parent choices for a layer row: every other layer except its descendants.
pub fn parent_candidates(layers: &[RotoLayerData], name: &str) -> Vec<String> {
    layers
        .iter()
        .filter(|layer| layer.name != name && !is_descendant(layers, &layer.name, name))
        .map(|layer| layer.name.clone())
        .collect()
}

/// Set a layer parent, rejecting self-parenting and cycles.
pub fn set_layer_parent(layers: &mut [RotoLayerData], name: &str, parent: Option<String>) -> bool {
    let Some(index) = layer_index(layers, name) else {
        return false;
    };
    if let Some(candidate) = parent.as_deref() {
        if candidate == name || is_descendant(layers, candidate, name) {
            return false;
        }
    }
    layers[index].parent = parent;
    true
}

/// Keep parent references valid when a layer is renamed.
pub fn rename_layer(layers: &mut [RotoLayerData], old: &str, new: &str) {
    if let Some(index) = layer_index(layers, old) {
        layers[index].name = new.to_string();
    }
    for layer in layers.iter_mut() {
        if layer.parent.as_deref() == Some(old) {
            layer.parent = Some(new.to_string());
        }
        if layer.name == new && layer.parent.as_deref() == Some(new) {
            layer.parent = None;
        }
    }
}

/// Ensure the table covers every referenced layer, drops invalid parents and
/// breaks loaded cycles deterministically. Identity layers never change old
/// comps because no parent is invented here.
pub fn normalise_layers(mut layers: Vec<RotoLayerData>, shapes: &[RotoShapeData]) -> Vec<RotoLayerData> {
    for shape in shapes {
        if layer_index(&layers, &shape.layer).is_none() {
            layers.push(RotoLayerData {
                name: shape.layer.clone(),
                ..RotoLayerData::default()
            });
        }
    }
    for layer in layers.iter_mut() {
        if layer.parent.as_deref() == Some(layer.name.as_str()) {
            layer.parent = None;
        }
    }
    for index in 0..layers.len() {
        let parent = layers[index].parent.clone();
        if let Some(name) = parent {
            if layer_index(&layers, &name).is_none() {
                layers[index].parent = None;
            }
        }
    }
    // Clear the parent of any layer whose chain returns to itself. Walking by
    // table index keeps the repair stable across loads.
    for index in 0..layers.len() {
        let name = layers[index].name.clone();
        let mut seen = HashSet::new();
        let mut current = Some(name.as_str());
        let mut cyclic = false;
        while let Some(node) = current {
            if !seen.insert(node.to_string()) {
                cyclic = true;
                break;
            }
            let next = layer_index(&layers, node).and_then(|i| layers[i].parent.as_deref());
            current = next;
        }
        if cyclic {
            layers[index].parent = None;
        }
    }
    layers
}

/// Find a shape by its displayed label. Labels are the parent keys shown in
/// the item menu, so user edits never have to remember array indices.
pub fn shape_index(shapes: &[RotoShapeData], label: &str) -> Option<usize> {
    shapes.iter().position(|shape| shape.label == label)
}

pub fn shape_parent(shapes: &[RotoShapeData], label: &str) -> Option<String> {
    shape_index(shapes, label).and_then(|index| shapes[index].parent.clone())
}

fn is_shape_descendant(
    shapes: &[RotoShapeData],
    candidate: &str,
    label: &str,
) -> bool {
    let mut current = Some(candidate.to_string());
    let mut seen = HashSet::new();
    while let Some(name) = current {
        if name == label {
            return true;
        }
        if !seen.insert(name.clone()) {
            return true;
        }
        current = shape_parent(shapes, &name);
    }
    false
}

pub fn shape_depth(shapes: &[RotoShapeData], label: &str) -> usize {
    let mut depth = 0;
    let mut current = shape_parent(shapes, label);
    while let Some(parent) = current {
        depth += 1;
        current = shape_parent(shapes, &parent);
        if depth > shapes.len() {
            break;
        }
    }
    depth
}

/// Parent candidates for one shape row. Only other shape items in the same
/// layer are offered: brush, clone and reveal strokes keep their own stack,
/// and cross-layer parenting would reintroduce the old ambiguous hierarchy.
pub fn shape_parent_candidates(shapes: &[RotoShapeData], label: &str) -> Vec<String> {
    let Some(index) = shape_index(shapes, label) else {
        return Vec::new();
    };
    let layer = &shapes[index].layer;
    shapes
        .iter()
        .filter(|shape| {
            shape.label != label
                && shape.layer == *layer
                && shape.item_type == ITEM_SHAPE
                && !is_shape_descendant(shapes, &shape.label, label)
        })
        .map(|shape| shape.label.clone())
        .collect()
}

/// Set a shape parent, rejecting self-parenting, cycles, strokes and shapes
/// from another layer. Returns false when the hierarchy must stay unchanged.
pub fn set_shape_parent(
    shapes: &mut [RotoShapeData],
    label: &str,
    parent: Option<String>,
) -> bool {
    let Some(index) = shape_index(shapes, label) else {
        return false;
    };
    if let Some(candidate) = parent.as_deref() {
        if candidate == label || is_shape_descendant(shapes, candidate, label) {
            return false;
        }
        let Some(parent_index) = shape_index(shapes, candidate) else {
            return false;
        };
        if shapes[parent_index].item_type != ITEM_SHAPE
            || shapes[parent_index].layer != shapes[index].layer
        {
            return false;
        }
    }
    shapes[index].parent = parent;
    true
}

/// Keep child references valid when a shape label is edited.
pub fn rename_shape(shapes: &mut [RotoShapeData], old: &str, new: &str) {
    for shape in shapes.iter_mut() {
        if shape.parent.as_deref() == Some(old) {
            shape.parent = Some(new.to_string());
        }
    }
    if let Some(index) = shape_index(shapes, old) {
        shapes[index].label = new.to_string();
        if shapes[index].parent.as_deref() == Some(new) {
            shapes[index].parent = None;
        }
    }
}

/// Repair loaded parent references: unknown labels, cross-layer links, strokes
/// and cycles are dropped. Old comps had no shape parents and stay unchanged.
pub fn normalise_shape_parents(shapes: &mut [RotoShapeData]) {
    for index in 0..shapes.len() {
        let parent = shapes[index].parent.clone();
        let Some(name) = parent else { continue };
        let valid = shape_index(shapes, &name).is_some_and(|parent_index| {
            parent_index != index
                && shapes[parent_index].item_type == ITEM_SHAPE
                && shapes[parent_index].layer == shapes[index].layer
        });
        if !valid {
            shapes[index].parent = None;
        }
    }
    for index in 0..shapes.len() {
        let label = shapes[index].label.clone();
        let mut current = shapes[index].parent.clone();
        let mut seen = HashSet::new();
        seen.insert(label.clone());
        let mut cyclic = false;
        while let Some(name) = current {
            if !seen.insert(name.clone()) {
                cyclic = true;
                break;
            }
            current = shape_parent(shapes, &name);
        }
        if cyclic {
            shapes[index].parent = None;
        }
    }
}

/// Convert a legacy DrawMask into one Roto shape. The old shape, softness,
/// invert and animated points remain the node's canonical viewer parameters,
/// so existing keys and expressions keep working; the item table mirrors them.
pub fn migrate_draw_mask(node: &mut Node) {
    if node.kind != NodeKind::DrawMask {
        return;
    }
    let kind = node.e("shape").min(SHAPE_OPTIONS.len() - 1);
    let feather = node.f("softness");
    let invert = node.b("invert");
    let points = node.points("points");
    let mask_link = node.inputs.first().copied().flatten();

    node.kind = NodeKind::Roto;
    // Roto gained a Source clip for paint; the legacy Mask socket stays last.
    node.inputs = vec![None, mask_link];
    for param in NodeKind::Roto.default_params() {
        if node.param(&param.key).is_none() {
            node.params.push(param);
        }
    }
    if feather > 0.0 {
        set_feather_enabled(node, true);
    }

    let label = match kind {
        1 => "Rectangle 1",
        2 => "Ellipse 1",
        _ => "Bezier 1",
    };
    let item = RotoShapeData {
        label: label.into(),
        kind,
        feather,
        invert,
        points,
        ..RotoShapeData::default()
    };
    encode(node, &[item]);
}

pub fn active_index(node: &Node, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    node.i(ACTIVE_PARAM).max(0) as usize % len
}

/// Copy the active shape's canonical viewer params into the item table. The
/// inspector/viewer edit `shape`, `softness`, `invert` and `points` directly so
/// the existing point overlay and AutoKey path keep working unchanged.
pub fn commit_active(node: &mut Node) {
    let mut shapes = decode(node);
    let index = active_index(node, shapes.len());
    if let Some(item) = shapes.get_mut(index) {
        // Paint items own their samples; vector shapes and clone selections
        // mirror the shared viewer controls used by the spline overlay.
        if matches!(item.item_type, ITEM_SHAPE | ITEM_CLONE) {
            item.kind = node.e("shape").min(SHAPE_OPTIONS.len() - 1);
            item.feather = node.f("softness");
            item.invert = node.b("invert");
            item.points = node.points("points");
        }
    }
    encode(node, &shapes);
}

/// Seed an item when the user starts drawing directly in the viewer. A new
/// Roto has an empty item table, and after painting the active item may be a
/// stroke; in both cases the clicked points need a vector item or the renderer
/// would ignore them and the downstream Mask input would stay empty.
pub fn ensure_viewer_shape(node: &mut Node) {
    let shapes = decode(node);
    let index = active_index(node, shapes.len());
    if shapes.get(index).is_some_and(|s| s.item_type == ITEM_SHAPE) {
        return;
    }

    let kind = node.e("shape").min(SHAPE_OPTIONS.len() - 1);
    let base = match kind {
        1 => "Rectangle",
        2 => "Ellipse",
        _ => "Bezier",
    };
    let item = RotoShapeData {
        label: format!("{} {}", base, shapes.len() + 1),
        item_type: ITEM_SHAPE,
        kind,
        feather: node.f("softness"),
        invert: node.b("invert"),
        points: node.points("points"),
        closed: false,
        ..RotoShapeData::default()
    };
    let mut shapes = shapes;
    shapes.push(item);
    let index = shapes.len() - 1;
    encode(node, &shapes);
    load_active(node, index);
}

/// Clone now draws a closed selection instead of brush stamps. Seed a clone
/// item when the tool is active and there is no selection to extend yet.
pub fn ensure_viewer_clone(node: &mut Node) {
    let shapes = decode(node);
    let index = active_index(node, shapes.len());
    if shapes.get(index).is_some_and(|s| s.item_type == ITEM_CLONE) {
        return;
    }
    commit_active(node);
    let mut shapes = decode(node);
    let layer = shapes
        .get(index)
        .map(|s| s.layer.clone())
        .unwrap_or_else(|| "Layer 1".into());
    let count = shapes.iter().filter(|s| s.item_type == ITEM_CLONE).count() + 1;
    let mut item = RotoShapeData {
        label: format!("Clone {}", count),
        layer,
        item_type: ITEM_CLONE,
        kind: 0,
        points: Vec::new(),
        closed: false,
        ..RotoShapeData::default()
    };
    copy_clone_params(&mut item, node);
    shapes.push(item);
    let index = shapes.len() - 1;
    encode(node, &shapes);
    load_active(node, index);
}

/// True while the active vector item is a viewer-drawn shape that has not
/// been closed on its first point yet.
pub fn active_is_open(node: &Node) -> bool {
    let shapes = decode(node);
    shapes
        .get(active_index(node, shapes.len()))
        .is_some_and(|s| matches!(s.item_type, ITEM_SHAPE | ITEM_CLONE) && !s.closed)
}

/// Close the active open shape. Callers only do this when the pointer returns
/// to the first point, so an unfinished spline never becomes a mask.
pub fn close_active(node: &mut Node) -> bool {
    let mut shapes = decode(node);
    let index = active_index(node, shapes.len());
    let Some(item) = shapes.get_mut(index) else {
        return false;
    };
    if !matches!(item.item_type, ITEM_SHAPE | ITEM_CLONE)
        || item.closed
        || item.points.len() < 3
    {
        return false;
    }
    item.closed = true;
    encode(node, &shapes);
    true
}

fn load_active(node: &mut Node, index: usize) {
    let shapes = decode(node);
    let Some(item) = shapes.get(index) else { return };
    if matches!(item.item_type, ITEM_SHAPE | ITEM_CLONE) {
        node.param_mut("shape")
            .map(|p| p.value = Value::Enum(item.kind));
        node.set_f("softness", item.feather);
        node.param_mut("invert")
            .map(|p| p.value = Value::Bool(item.invert));
        node.set_points("points", item.points.clone());
        if item.item_type == ITEM_CLONE {
            load_clone_params(node, item);
        }
    } else {
        // A paint item has no spline handles. Clearing the shared points stops
        // the viewer drawing the previous shape over the new stroke layer.
        node.set_points("points", Vec::new());
    }
    node.param_mut(ACTIVE_PARAM)
        .map(|p| p.value = Value::Int(index as i32));
}

/// Item family currently selected in the Roto item table.
pub fn active_item_type(node: &Node) -> usize {
    let shapes = decode(node);
    shapes
        .get(active_index(node, shapes.len()))
        .map(|s| s.item_type)
        .unwrap_or(ITEM_SHAPE)
}

pub fn activate(node: &mut Node, index: usize) {
    commit_active(node);
    load_active(node, index);
}

pub fn add_shape(node: &mut Node, kind: usize, label: &str) -> usize {
    commit_active(node);
    let mut shapes = decode(node);
    let mut shape = RotoShapeData {
        label: label.to_string(),
        item_type: ITEM_SHAPE,
        kind: kind.min(SHAPE_OPTIONS.len() - 1),
        ..RotoShapeData::default()
    };
    shape.points = default_points(shape.kind);
    let layer = shapes
        .get(active_index(node, shapes.len()))
        .map(|s| s.layer.clone())
        .unwrap_or_else(|| "Layer 1".into());
    shape.layer = layer;
    shapes.push(shape);
    let index = shapes.len() - 1;
    encode(node, &shapes);
    load_active(node, index);
    index
}

/// Add an empty, open Bezier. Unlike `add_shape(0, ...)`, which seeds a
/// convenient default quad, this starts with no points so the artist builds
/// the outline click by click in the viewer.
pub fn add_empty_spline(node: &mut Node, label: &str) -> usize {
    let index = add_shape(node, 0, label);
    let mut shapes = decode(node);
    shapes[index].points.clear();
    shapes[index].closed = false;
    encode(node, &shapes);
    load_active(node, index);
    index
}

/// Persist the item table, honouring AutoKey the same way the inspector does.
fn write_shapes_auto(node: &mut Node, shapes: &[RotoShapeData], frame: i32, auto_key: bool) {
    let json = serde_json::to_string(shapes).unwrap_or_else(|_| "[]".into());
    if let Some(p) = node.param_mut(SHAPES_PARAM) {
        if auto_key || p.is_animated() {
            let interp = p.key_interp_at(frame as f32);
            p.set_key(frame as f32, Value::Text(json), interp);
        } else {
            p.value = Value::Text(json);
        }
    }
}

/// Copy the node-level Clone knobs into a clone item when it is created or
/// edited through the shared viewer controls.
fn copy_clone_params(item: &mut RotoShapeData, node: &Node) {
    item.time_offset = node.i("clone_time_offset");
    item.clone_translate = node.v2("clone_translate");
    item.clone_rotate = node.f("clone_rotate");
    item.clone_scale = node.v2("clone_scale");
    item.clone_center = node.v2("clone_center");
    item.clone_filter = node.e("clone_filter").min(CLONE_FILTER_OPTIONS.len() - 1);
    item.black_outside = node.b("black_outside");
}

fn load_clone_params(node: &mut Node, item: &RotoShapeData) {
    node.set_vec2("clone_translate", item.clone_translate);
    node.set_f("clone_rotate", item.clone_rotate);
    node.set_vec2("clone_scale", item.clone_scale);
    node.set_vec2("clone_center", item.clone_center);
    if let Some(p) = node.param_mut("clone_filter") {
        p.value = Value::Enum(item.clone_filter);
    }
    if let Some(p) = node.param_mut("black_outside") {
        p.value = Value::Bool(item.black_outside);
    }
    if let Some(p) = node.param_mut("clone_time_offset") {
        p.value = Value::Int(item.time_offset);
    }
}

/// Create an empty brush/eraser/clone/reveal layer and make it active.
pub fn add_paint_item(node: &mut Node, item_type: usize) -> usize {
    commit_active(node);
    let mut shapes = decode(node);
    let layer = shapes
        .get(active_index(node, shapes.len()))
        .map(|s| s.layer.clone())
        .unwrap_or_else(|| "Layer 1".into());
    let base = PAINT_ITEM_LABELS
        .get(item_type)
        .copied()
        .unwrap_or("Paint");
    let number = shapes.iter().filter(|s| s.item_type == item_type).count() + 1;
    let label = format!("{} {}", base, number);
    let overlay = node
        .param("overlay_color")
        .map(|p| p.value.as_color())
        .unwrap_or([1.0, 1.0, 1.0, 1.0]);
    let mut item = RotoShapeData {
        label,
        item_type,
        layer,
        points: Vec::new(),
        // Clone selections are drawn open and closed on the first point;
        // other paint layers simply ignore this flag.
        closed: false,
        // A brush stroke is a paint layer, so it starts fully opaque and uses
        // the viewer overlay colour the way Natron's selected stroke does.
        feather: 0.0,
        color: [overlay[0], overlay[1], overlay[2], 1.0],
        ..RotoShapeData::default()
    };
    // New items start enabled; the inspector checkbox can hide/disable them.
    item.used = true;
    item.time_offset = node.i("clone_time_offset");
    item.clone_translate = node.v2("clone_translate");
    item.clone_rotate = node.f("clone_rotate");
    item.clone_scale = node.v2("clone_scale");
    item.clone_center = node.v2("clone_center");
    item.clone_filter = node.e("clone_filter").min(CLONE_FILTER_OPTIONS.len() - 1);
    item.black_outside = node.b("black_outside");
    shapes.push(item);
    let index = shapes.len() - 1;
    encode(node, &shapes);
    load_active(node, index);
    index
}

/// Select a paint tool from the viewer toolbar. Selecting a tool creates a
/// fresh stroke layer unless the active item is already that tool, so each
/// brush/clone/reveal pass stays separately editable and keyable.
pub fn set_paint_tool(node: &mut Node, tool: usize) {
    let tool = tool.min(ITEM_REVEAL_ERASER);
    if let Some(p) = node.param_mut("paint_tool") {
        p.value = Value::Enum(tool);
    }
    if tool == 0 {
        return;
    }
    let shapes = decode(node);
    let index = active_index(node, shapes.len());
    if shapes
        .get(index)
        .is_some_and(|item| item.item_type != tool || item.stroke.is_empty())
    {
        add_paint_item(node, tool);
    }
}

fn paint_number(node: &Node, key: &str, default: f32) -> f32 {
    node.param(key).map(|p| p.value.as_f32()).unwrap_or(default)
}

/// Stamp spacing and size are stored on the item, so later brush-knob changes
/// do not retroactively reshape an existing stroke.
pub fn append_paint_stamp(
    node: &mut Node,
    pos: [f32; 2],
    full_size: [usize; 2],
    frame: i32,
    auto_key: bool,
) -> bool {
    let tool = node.e("paint_tool");
    if tool == 0 {
        return false;
    }
    if active_item_type(node) != tool {
        add_paint_item(node, tool);
    }
    commit_active(node);
    let mut shapes = decode(node);
    let index = active_index(node, shapes.len());
    let size = paint_number(node, "brush_size", 28.0).max(1.0);
    let hardness = paint_number(node, "brush_hardness", 0.5).clamp(0.0, 1.0);
    let spacing = paint_number(node, "brush_spacing", 0.15).clamp(0.01, 1.0);
    let opacity = paint_number(node, "brush_opacity", 1.0).clamp(0.0, 1.0);
    let Some(item) = shapes.get_mut(index) else {
        return false;
    };
    if item.item_type != tool {
        item.item_type = tool;
    }
    let step = (size * spacing).max(1.0);
    let w = full_size[0].max(1) as f32;
    let h = full_size[1].max(1) as f32;
    let last = item.stroke.last().map(|s| s.pos);
    let mut added = false;
    let mut push = |p: [f32; 2], target: &mut Vec<RotoPaintStamp>| {
        target.push(RotoPaintStamp {
            pos: [p[0].clamp(-0.2, 1.2), p[1].clamp(-0.2, 1.2)],
            size,
            hardness,
            opacity,
        });
        added = true;
    };
    if let Some(last) = last {
        let dx = (pos[0] - last[0]) * w;
        let dy = (pos[1] - last[1]) * h;
        let dist = dx.hypot(dy);
        if dist >= step {
            let count = ((dist / step).floor() as usize).min(256);
            for i in 1..=count {
                let t = i as f32 / count as f32;
                push([last[0] + (pos[0] - last[0]) * t, last[1] + (pos[1] - last[1]) * t], &mut item.stroke);
            }
        }
    } else {
        push(pos, &mut item.stroke);
    }
    if !added {
        return false;
    }
    write_shapes_auto(node, &shapes, frame, auto_key);
    true
}

/// Start a fresh stroke for a new viewer drag. Reusing the empty item created
/// by `set_paint_tool` avoids a stray blank layer, but a second drag on the
/// same tool always gets its own item so strokes stack like layers.
pub fn begin_paint_stroke(
    node: &mut Node,
    pos: [f32; 2],
    full_size: [usize; 2],
    frame: i32,
    auto_key: bool,
) -> bool {
    let tool = node.e("paint_tool");
    if tool == 0 {
        return false;
    }
    let shapes = decode(node);
    let index = active_index(node, shapes.len());
    if shapes
        .get(index)
        .is_some_and(|item| item.item_type == tool && !item.stroke.is_empty())
    {
        add_paint_item(node, tool);
    }
    append_paint_stamp(node, pos, full_size, frame, auto_key)
}

/// Enable or disable one item. Disabled strokes are hidden and cannot be
/// erased; multiple strokes may stay enabled at the same time.
pub fn set_stroke_used(node: &mut Node, index: usize, used: bool) {
    commit_active(node);
    let mut shapes = decode(node);
    if let Some(shape) = shapes.get_mut(index) {
        shape.used = used;
    }
    encode(node, &shapes);
}

pub fn duplicate_active(node: &mut Node) -> usize {
    commit_active(node);
    let mut shapes = decode(node);
    let index = active_index(node, shapes.len());
    let mut copy = shapes[index].clone();
    copy.label = format!("{} copy", copy.label);
    copy.used = true;
    copy.translate[0] += 0.02;
    copy.translate[1] += 0.02;
    shapes.insert(index + 1, copy);
    encode(node, &shapes);
    load_active(node, index + 1);
    index + 1
}

pub fn remove_active(node: &mut Node) {
    commit_active(node);
    let mut shapes = decode(node);
    let index = active_index(node, shapes.len());
    shapes.remove(index);
    if shapes.is_empty() {
        shapes.push(RotoShapeData::default());
    }
    encode(node, &shapes);
    load_active(node, index.min(shapes.len() - 1));
}

pub fn active_is_locked(node: &Node) -> bool {
    let shapes = decode(node);
    shapes
        .get(active_index(node, shapes.len()))
        .is_some_and(|s| s.locked || !s.visible)
}

/// Parameters owned by the custom Roto inspector. The generic grid hides
/// these so the Natron-style item table is the single editor.
pub fn is_managed_param(key: &str) -> bool {
    matches!(
        key,
        SHAPES_PARAM
            | LAYERS_PARAM
            | ACTIVE_PARAM
            | "shape"
            | FEATHER_ENABLED_PARAM
            | "softness"
            | "invert"
            | "points"
            | "output_components"
            | "output_format"
            | "output_width"
            | "output_height"
            | "mix"
            | "motion_blur_samples"
            | "motion_blur_shutter"
            | "motion_blur_offset"
            | "overlay_color"
            | "paint_tool"
            | "brush_size"
            | "brush_hardness"
            | "brush_spacing"
            | "brush_opacity"
            | "edge_snap"
            | "build_up"
            | "pressure_opacity"
            | "pressure_size"
            | "pressure_hardness"
            | "clone_time_offset"
            | "clone_translate"
            | "clone_rotate"
            | "clone_scale"
            | "clone_center"
            | "clone_filter"
            | "black_outside"
            | "track_enable"
            | "track_auto"
            | "track_node"
    )
}

fn param_f(node: &Node, key: &str, default: f32) -> f32 {
    node.param(key).map(|p| p.value.as_f32()).unwrap_or(default)
}

fn paint_luma(img: &Image, x: usize, y: usize) -> f32 {
    let p = img.pixel_at(x, y);
    p[0] * 0.2126 + p[1] * 0.7152 + p[2] * 0.0722
}

/// Move a normalised paint position onto the strongest luminance edge in a
/// small pixel neighbourhood. `pos` is expressed in the image's own normalised
/// space, so it works unchanged with proxy previews. Returns `None` on a flat
/// plate, where there is no edge to snap to.
pub fn snap_paint_position(img: &Image, pos: [f32; 2], radius: usize) -> Option<[f32; 2]> {
    if img.w < 3 || img.h < 3 || radius == 0 {
        return None;
    }
    let cx = (pos[0] * img.w as f32).round() as i32;
    let cy = (pos[1] * img.h as f32).round() as i32;
    let r = radius as i32;
    let (mut best, mut best_dist, mut bx, mut by) = (-1.0f32, f32::INFINITY, cx, cy);
    for y in (cy - r).max(1)..=(cy + r).min(img.h as i32 - 2) {
        for x in (cx - r).max(1)..=(cx + r).min(img.w as i32 - 2) {
            let gx = paint_luma(img, x as usize + 1, y as usize)
                - paint_luma(img, x as usize - 1, y as usize);
            let gy = paint_luma(img, x as usize, y as usize + 1)
                - paint_luma(img, x as usize, y as usize - 1);
            let magnitude = gx * gx + gy * gy;
            let distance = ((x - cx) * (x - cx) + (y - cy) * (y - cy)) as f32;
            // Ties are common on a straight edge: pick the candidate closest
            // to the pointer so a vertical edge does not drag the stamp up.
            if magnitude > best + 1.0e-6 || (magnitude >= best - 1.0e-6 && distance < best_dist) {
                best = magnitude;
                best_dist = distance;
                bx = x;
                by = y;
            }
        }
    }
    // A perfectly flat neighbourhood has no meaningful edge. The threshold is
    // tiny because Noda images are linear float and gradients can be subtle.
    if best <= 1e-6 {
        return None;
    }
    Some([
        (bx as f32 + 0.5) / img.w as f32,
        (by as f32 + 0.5) / img.h as f32,
    ])
}

/// Images and tracking data needed by the paint renderers. Source frames are
/// keyed by their offset from the current frame so Clone and Reveal can sample
/// a moving plate without the Roto node owning a render graph of its own.
pub struct RotoRenderContext<'a> {
    pub source: Option<&'a Image>,
    pub offset_sources: &'a HashMap<i32, Arc<Image>>,
    pub tracker: Option<&'a TrackPointMap>,
    /// Preview renders use a smaller format; brush sizes are authored at full
    /// resolution and scaled here so the proxy looks like the final frame.
    pub preview_scale: f32,
}

fn map_point(map: Option<&TrackPointMap>, p: [f32; 2]) -> [f32; 2] {
    map.map(|m| m.apply(p)).filter(|p| p[0].is_finite() && p[1].is_finite()).unwrap_or(p)
}

fn apply_tracker_to_points(points: &[MaskPoint], map: Option<&TrackPointMap>) -> Vec<MaskPoint> {
    let Some(map) = map else { return points.to_vec() };
    points
        .iter()
        .map(|p| {
            let pos = map_point(Some(map), p.pos);
            let offset = |h: [f32; 2]| -> [f32; 2] {
                let tip = map_point(Some(map), [p.pos[0] + h[0], p.pos[1] + h[1]]);
                [tip[0] - pos[0], tip[1] - pos[1]]
            };
            MaskPoint {
                pos,
                in_handle: offset(p.in_handle),
                out_handle: offset(p.out_handle),
                ..p.clone()
            }
        })
        .collect()
}

fn tracker_scale_at(map: Option<&TrackPointMap>, pos: [f32; 2]) -> f32 {
    let Some(map) = map else { return 1.0 };
    let base = map_point(Some(map), pos);
    let dx = map_point(Some(map), [pos[0] + 0.01, pos[1]]);
    let dy = map_point(Some(map), [pos[0], pos[1] + 0.01]);
    let sx = (dx[0] - base[0]).hypot(dx[1] - base[1]) / 0.01;
    let sy = (dy[0] - base[0]).hypot(dy[1] - base[1]) / 0.01;
    ((sx + sy) * 0.5).clamp(0.05, 20.0)
}

fn paint_source<'a>(item: &RotoShapeData, ctx: &'a RotoRenderContext<'a>) -> Option<&'a Image> {
    if !matches!(item.item_type, ITEM_CLONE | ITEM_REVEAL) {
        return None;
    }
    if item.time_offset == 0 {
        ctx.source
    } else {
        ctx.offset_sources
            .get(&item.time_offset)
            .map(|img| img.as_ref())
            .or(ctx.source)
    }
}

fn sample_paint_source(
    src: &Image,
    item: &RotoShapeData,
    dest: [f32; 2],
    inverse: Option<&TrackPointMap>,
) -> [f32; 4] {
    // Undo the tracked plane first, then the clone transform: the sampled
    // content follows the same surface as the painted stamp.
    let plane = map_point(inverse, dest);
    let c = item.clone_center;
    let d = [plane[0] - c[0], plane[1] - c[1]];
    let a = item.clone_rotate.to_radians();
    let (cos, sin) = (a.cos(), a.sin());
    let unrotated = [d[0] * cos + d[1] * sin, -d[0] * sin + d[1] * cos];
    let p = [
        c[0] + unrotated[0] / item.clone_scale[0].abs().max(0.01) + item.clone_translate[0],
        c[1] + unrotated[1] / item.clone_scale[1].abs().max(0.01) + item.clone_translate[1],
    ];
    if item.black_outside && (p[0] < 0.0 || p[0] > 1.0 || p[1] < 0.0 || p[1] > 1.0) {
        return [0.0; 4];
    }
    let x = p[0].clamp(0.0, 1.0) * (src.w.saturating_sub(1)) as f32;
    let y = p[1].clamp(0.0, 1.0) * (src.h.saturating_sub(1)) as f32;
    if item.clone_filter == 1 {
        src.get_clamped(x.round() as isize, y.round() as isize)
    } else {
        src.sample(x, y, false)
    }
}

fn stroke_coverage(
    item: &RotoShapeData,
    fmt: &Format,
    map: Option<&TrackPointMap>,
    preview_scale: f32,
    build_up: bool,
    transform: &RotoAffine,
) -> Vec<f32> {
    let w = fmt.width.max(1) as usize;
    let h = fmt.height.max(1) as usize;
    let mut coverage = vec![0.0f32; w * h];
    for stamp in &item.stroke {
        let local = stamp.pos;
        let moved = transform.apply_point(local);
        let pos = map_point(map, moved);
        let radius = (
            stamp.size
                * preview_scale
                * transform.scale_at(local)
                * tracker_scale_at(map, moved)
                * 0.5
        ).max(0.5);
        let cx = pos[0] * (w.saturating_sub(1)) as f32;
        let cy = pos[1] * (h.saturating_sub(1)) as f32;
        let x0 = (cx - radius).floor().max(0.0) as usize;
        let x1 = (cx + radius).ceil().min(w.saturating_sub(1) as f32) as usize;
        let y0 = (cy - radius).floor().max(0.0) as usize;
        let y1 = (cy + radius).ceil().min(h.saturating_sub(1) as f32) as usize;
        let hardness = stamp.hardness.clamp(0.0, 0.999);
        // Stamps stay serial so `build_up` accumulates in stroke order. Each
        // stamp writes disjoint rows in parallel.
        coverage
            .par_chunks_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                if y < y0 || y > y1 {
                    return;
                }
                for x in x0..=x1 {
                    let d = ((x as f32 - cx).hypot(y as f32 - cy) / radius).clamp(0.0, 1.0);
                    // Full opacity out to the hardness radius, then a linear
                    // fade to zero at the outer edge. The old formula faded
                    // inward and produced a hard disc rather than a soft
                    // circular brush.
                    let edge = if d <= hardness {
                        1.0
                    } else {
                        ((1.0 - d) / (1.0 - hardness)).clamp(0.0, 1.0)
                    };
                    let a = edge * stamp.opacity.clamp(0.0, 1.0);
                    if a <= 0.0 {
                        continue;
                    }
                    row[x] = if build_up {
                        row[x] + a * (1.0 - row[x])
                    } else {
                        row[x].max(a)
                    };
                }
            });
    }
    coverage
}

/// `Node::at_frame` is integer-only; motion blur needs subframe evaluation of
/// keyed values, so resolve every parameter at a fractional time here.
fn at_subframe(node: &Node, frame: f32) -> Node {
    let mut out = node.clone();
    for param in &mut out.params {
        param.value = param.value_at(frame);
    }
    out
}

fn falloff_curve(t: f32, mode: usize) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match mode {
        0 => t,
        1 => {
            if t <= 0.0031308 {
                t * 12.92
            } else {
                1.055 * t.powf(1.0 / 2.4) - 0.055
            }
        }
        2 => t * t,
        3 => 1.0 - (1.0 - t) * (1.0 - t),
        _ => t * t * (3.0 - 2.0 * t),
    }
}

/// Affine transform in normalised image coordinates. It encodes exactly the
/// aspect-correct rotate/scale that Roto already used, but can be composed so
/// a parent layer, its child layer and the item all share one transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RotoAffine {
    m: [[f32; 3]; 2],
}

impl RotoAffine {
    pub fn identity() -> Self {
        Self { m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] }
    }

    /// Same pixel-space rotate/scale as the original Roto control, stored as
    /// a 2x3 matrix so parent and child transforms can be multiplied.
    pub fn from_transform(
        translate: [f32; 2],
        rotate: f32,
        scale: [f32; 2],
        pivot: [f32; 2],
        aspect: f32,
    ) -> Self {
        let (sin, cos) = rotate.to_radians().sin_cos();
        let aspect = aspect.max(1e-6);
        let m00 = scale[0] * cos;
        let m01 = -scale[1] * sin / aspect;
        let m10 = aspect * scale[0] * sin;
        let m11 = scale[1] * cos;
        Self {
            m: [
                [
                    m00,
                    m01,
                    pivot[0] - m00 * pivot[0] - m01 * pivot[1] + translate[0],
                ],
                [
                    m10,
                    m11,
                    pivot[1] - m10 * pivot[0] - m11 * pivot[1] + translate[1],
                ],
            ],
        }
    }

    /// Apply `parent` after `child`: a point is first moved by its own layer,
    /// then by each ancestor on the way to the root.
    pub fn compose(parent: Self, child: Self) -> Self {
        let p = parent.m;
        let c = child.m;
        Self {
            m: [
                [
                    p[0][0] * c[0][0] + p[0][1] * c[1][0],
                    p[0][0] * c[0][1] + p[0][1] * c[1][1],
                    p[0][0] * c[0][2] + p[0][1] * c[1][2] + p[0][2],
                ],
                [
                    p[1][0] * c[0][0] + p[1][1] * c[1][0],
                    p[1][0] * c[0][1] + p[1][1] * c[1][1],
                    p[1][0] * c[0][2] + p[1][1] * c[1][2] + p[1][2],
                ],
            ],
        }
    }

    pub fn apply_point(&self, p: [f32; 2]) -> [f32; 2] {
        [
            self.m[0][0] * p[0] + self.m[0][1] * p[1] + self.m[0][2],
            self.m[1][0] * p[0] + self.m[1][1] * p[1] + self.m[1][2],
        ]
    }

    /// Handles are offsets, so they take only the linear part.
    pub fn apply_direction(&self, d: [f32; 2]) -> [f32; 2] {
        [
            self.m[0][0] * d[0] + self.m[0][1] * d[1],
            self.m[1][0] * d[0] + self.m[1][1] * d[1],
        ]
    }

    /// Average linear scale, used to resize brush stamps under a layer
    /// transform. Clamped the same way as the planar tracker's scale.
    pub fn scale_at(&self, _pos: [f32; 2]) -> f32 {
        let sx = self.m[0][0].hypot(self.m[1][0]);
        let sy = self.m[0][1].hypot(self.m[1][1]);
        ((sx + sy) * 0.5).clamp(0.05, 20.0)
    }

    pub fn inverse(&self) -> Option<Self> {
        let a = self.m[0][0];
        let b = self.m[0][1];
        let c = self.m[1][0];
        let d = self.m[1][1];
        let tx = self.m[0][2];
        let ty = self.m[1][2];
        let det = a * d - b * c;
        if det.abs() < 1e-8 {
            return None;
        }
        Some(Self {
            m: [
                [d / det, -b / det, (b * ty - d * tx) / det],
                [-c / det, a / det, (c * tx - a * ty) / det],
            ],
        })
    }
}

/// The layer transform is now a flat container transform. Legacy layer parent
/// fields remain in saved files for compatibility but no longer affect render.
pub fn layer_transform(layers: &[RotoLayerData], name: &str, aspect: f32) -> RotoAffine {
    let Some(index) = layer_index(layers, name) else {
        return RotoAffine::identity();
    };
    let layer = &layers[index];
    RotoAffine::from_transform(
        layer.translate,
        layer.rotate,
        layer.scale,
        layer.pivot,
        aspect,
    )
}

fn shape_parent_transform(
    shapes: &[RotoShapeData],
    item: &RotoShapeData,
    aspect: f32,
) -> RotoAffine {
    let mut result = RotoAffine::identity();
    let mut current = item.parent.clone();
    for _ in 0..=shapes.len() {
        let Some(label) = current else { break };
        let Some(index) = shape_index(shapes, &label) else { break };
        let parent = &shapes[index];
        if parent.layer != item.layer || parent.item_type != ITEM_SHAPE {
            break;
        }
        let local = RotoAffine::from_transform(
            parent.translate,
            parent.rotate,
            parent.scale,
            parent.pivot,
            aspect,
        );
        result = RotoAffine::compose(local, result);
        current = parent.parent.clone();
    }
    result
}

/// Parent shape chain, then the item's own transform, then the layer. The
/// layer only supplies container space; shape parenting is the visible
/// hierarchy in the item stack.
pub fn effective_item_transform(
    item: &RotoShapeData,
    shapes: &[RotoShapeData],
    layers: &[RotoLayerData],
    aspect: f32,
) -> RotoAffine {
    let layer = layer_transform(layers, &item.layer, aspect);
    let ancestors = shape_parent_transform(shapes, item, aspect);
    let local = RotoAffine::from_transform(
        item.translate,
        item.rotate,
        item.scale,
        item.pivot,
        aspect,
    );
    RotoAffine::compose(layer, RotoAffine::compose(ancestors, local))
}

fn transform_points_affine(points: &[MaskPoint], transform: &RotoAffine) -> Vec<MaskPoint> {
    points
        .iter()
        .map(|p| MaskPoint {
            pos: transform.apply_point(p.pos),
            in_handle: transform.apply_direction(p.in_handle),
            out_handle: transform.apply_direction(p.out_handle),
            ..p.clone()
        })
        .collect()
}

/// Rotate and scale in square pixels rather than in raw 0..1 coordinates.
/// `aspect` is width / height; one unit of normalised x covers `aspect` units
/// of normalised y in pixels, so rotating the raw coordinates shears a matte
/// on any non-square frame.
#[cfg_attr(not(test), allow(dead_code))]
fn transform_points(points: &[MaskPoint], shape: &RotoShapeData, aspect: f32) -> Vec<MaskPoint> {
    transform_points_affine(points, &effective_item_transform(shape, &[], &[], aspect))
}

fn shape_is_live(shape: &RotoShapeData, frame: f32, fmt: &Format) -> bool {
    let at = shape.lifetime_frame as f32;
    match shape.lifetime {
        1 => (frame - at).abs() < 0.5,
        2 => (frame as f32) >= fmt.start as f32 && frame <= at,
        3 => frame >= at && frame <= fmt.end as f32,
        _ => true,
    }
}

/// Collect one modifier family's stamps into a coverage matte. Brush and
/// Reveal erasers use the same radial stamps but target different item types.
fn eraser_matte_for(
    shapes: &[RotoShapeData],
    layers: &[RotoLayerData],
    aspect: f32,
    item_type: usize,
    frame: f32,
    fmt: &Format,
    ctx: &RotoRenderContext<'_>,
) -> Option<Vec<f32>> {
    let w = fmt.width.max(1) as usize;
    let h = fmt.height.max(1) as usize;
    let mut matte: Option<Vec<f32>> = None;
    for item in shapes {
        if item.item_type != item_type
            || item.stroke.is_empty()
            || !item.visible
            || !item.used
            || !shape_is_live(item, frame, fmt)
        {
            continue;
        }
        let transform = effective_item_transform(item, shapes, layers, aspect);
        let coverage = stroke_coverage(item, fmt, ctx.tracker, ctx.preview_scale, false, &transform);
        let opacity = item.opacity.clamp(0.0, 1.0);
        let m = matte.get_or_insert_with(|| vec![0.0; w * h]);
        m.par_iter_mut()
            .zip(coverage.par_iter())
            .for_each(|(dst, &a)| {
                *dst = dst.max(a * opacity);
            });
    }
    matte
}

fn composite_pixel(dst: &mut [f32; 4], src: [f32; 4], operator: usize) {
    let a = src[3].clamp(0.0, 1.0);
    for c in 0..3 {
        let s = src[c];
        let b = dst[c];
        let v = match operator {
            1 => (s + b).min(1.0),
            2 => b * (1.0 - a),
            3 => s * b,
            4 => 1.0 - (1.0 - s) * (1.0 - b),
            5 => s.max(b),
            6 => s.min(b),
            _ => s + b * (1.0 - a),
        };
        dst[c] = v.clamp(0.0, 1.0);
    }
    dst[3] = match operator {
        2 => (dst[3] * (1.0 - a)).clamp(0.0, 1.0),
        _ => (a + dst[3] * (1.0 - a)).clamp(0.0, 1.0),
    };
}

/// One bounded Bezier/rectangle/ellipse raster. The image covers only
/// `bounds`; composite code maps full-frame coordinates into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ShapeRasterKey {
    node: NodeId,
    index: usize,
    width: usize,
    height: usize,
    signature: u64,
}

struct CachedShapeRaster {
    bounds: ops::MaskBounds,
    image: Arc<Image>,
}

struct ShapeRasterCache {
    entries: HashMap<ShapeRasterKey, Arc<CachedShapeRaster>>,
    order: VecDeque<ShapeRasterKey>,
}

/// 14 shapes at 4K can use well over a gigabyte if every frame keeps a
/// full-size raster. Bounded rasters are much smaller, but the cache is still
/// capped so long sessions cannot grow without limit.
const MAX_SHAPE_RASTER_ENTRIES: usize = 96;

fn shape_raster_cache() -> &'static Mutex<ShapeRasterCache> {
    static CACHE: OnceLock<Mutex<ShapeRasterCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(ShapeRasterCache {
            entries: HashMap::new(),
            order: VecDeque::new(),
        })
    })
}

fn fnv_u64(hash: u64, bytes: &[u8]) -> u64 {
    let mut hash = hash;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn fnv_f32(hash: u64, value: f32) -> u64 {
    fnv_u64(hash, &value.to_bits().to_le_bytes())
}

/// Geometry signature of the raster itself. Falloff curve and opacity are
/// applied after rasterisation, so they do not belong here; point falloff does
/// because it widens the feather while the edge is being sampled.
fn selection_raster_signature(
    points: &[MaskPoint],
    kind: usize,
    feather: f32,
    invert: bool,
    steps_per_segment: usize,
) -> u64 {
    let mut hash = fnv_u64(0xcbf29ce484222325, &kind.to_le_bytes());
    hash = fnv_u64(hash, &steps_per_segment.to_le_bytes());
    hash = fnv_f32(hash, feather);
    hash = fnv_u64(hash, &[invert as u8]);
    for p in points {
        hash = fnv_f32(hash, p.pos[0]);
        hash = fnv_f32(hash, p.pos[1]);
        hash = fnv_f32(hash, p.falloff);
        hash = fnv_f32(hash, p.in_handle[0]);
        hash = fnv_f32(hash, p.in_handle[1]);
        hash = fnv_f32(hash, p.out_handle[0]);
        hash = fnv_f32(hash, p.out_handle[1]);
        hash = fnv_u64(hash, &[p.smooth as u8]);
    }
    hash
}

fn cached_selection_raster(
    node_id: NodeId,
    index: usize,
    w: usize,
    h: usize,
    kind: usize,
    feather: f32,
    invert: bool,
    points: &[MaskPoint],
    steps_per_segment: usize,
) -> Arc<CachedShapeRaster> {
    let key = ShapeRasterKey {
        node: node_id,
        index,
        width: w,
        height: h,
        signature: selection_raster_signature(
            points,
            kind,
            feather,
            invert,
            steps_per_segment,
        ),
    };
    if let Some(hit) = shape_raster_cache()
        .lock()
        .ok()
        .and_then(|cache| cache.entries.get(&key).cloned())
    {
        return hit;
    }

    let bounds = ops::mask_shape_bounds_with_steps(
        w,
        h,
        kind,
        feather,
        invert,
        points,
        steps_per_segment,
    )
    .unwrap_or_else(ops::MaskBounds::empty);
    let image = if bounds.is_empty() {
        Image::new(0, 0)
    } else {
        ops::mask_shape_bounded_with_steps(
            w,
            h,
            bounds,
            kind,
            feather,
            invert,
            points,
            steps_per_segment,
        )
    };
    let entry = Arc::new(CachedShapeRaster {
        bounds,
        image: Arc::new(image),
    });

    if let Ok(mut cache) = shape_raster_cache().lock() {
        if !cache.entries.contains_key(&key) {
            cache.entries.insert(key, entry.clone());
            cache.order.push_back(key);
            while cache.order.len() > MAX_SHAPE_RASTER_ENTRIES {
                if let Some(old) = cache.order.pop_front() {
                    cache.entries.remove(&old);
                }
            }
        }
    }
    entry
}

fn render_single(node: &Node, frame: f32, fmt: &Format, ctx: &RotoRenderContext<'_>) -> Image {
    let (w, h) = (fmt.width as usize, fmt.height as usize);
    let aspect = w as f32 / h.max(1) as f32;
    // Proxy frames use half the Bezier spans. Full renders keep the original
    // twelve samples so exported pixels and golden images are unchanged.
    let steps_per_segment = if ctx.preview_scale < 1.0 {
        ops::MASK_PROXY_STEPS
    } else {
        ops::MASK_FULL_STEPS
    };
    let feather_on = feather_enabled(node);
    let mut shapes = decode(node);
    let active_index = active_index(node, shapes.len());
    if let Some(active) = shapes.get_mut(active_index) {
        if matches!(active.item_type, ITEM_SHAPE | ITEM_CLONE) {
            active.kind = node.e("shape").min(SHAPE_OPTIONS.len() - 1);
            active.feather = node.f("softness");
            active.invert = node.b("invert");
            active.points = node.points("points");
        }
    }
    let rgba = node.e("output_components") == 1;
    // With a Source connected the node behaves like Natron's RotoPaint: paint
    // lands on the plate. Without one it keeps the original matte behaviour.
    let baseline = ctx.source.filter(|img| img.w == w && img.h == h);
    let mut out = baseline
        .cloned()
        .unwrap_or_else(|| Image::new(w, h));
    let build_up = node.b("build_up");
    let inverse = ctx.tracker.and_then(|m| m.inverse());
    let layers = normalise_layers(decode_layers(node), &shapes);
    let shape_table = shapes.clone();

    // Eraser strokes are modifiers, not composited layers. The Brush eraser
    // only reduces enabled Brush coverage, and the Reveal eraser only reduces
    // enabled Reveal coverage. The source plate, vector shapes, disabled
    // strokes and Clone passes are untouched by both.
    let eraser_matte = eraser_matte_for(&shapes, &layers, aspect, ITEM_ERASER, frame, fmt, ctx);
    let reveal_eraser_matte =
        eraser_matte_for(&shapes, &layers, aspect, ITEM_REVEAL_ERASER, frame, fmt, ctx);

    for (layer_index, item) in shapes.into_iter().enumerate() {
        if !item.visible || !item.used || !shape_is_live(&item, frame, fmt) {
            continue;
        }
        // An unfinished viewer-drawn spline is only a guide: it must not cut
        // a hole in the comp before the artist closes it on the first point.
        let selection_item = item.item_type == ITEM_SHAPE
            || (item.item_type == ITEM_CLONE && !item.points.is_empty());
        if selection_item && !item.closed {
            continue;
        }
        if matches!(item.item_type, ITEM_ERASER | ITEM_REVEAL_ERASER) {
            continue;
        }
        if item.item_type == ITEM_SHAPE {
            let points = if feather_on {
                item.points.clone()
            } else {
                without_falloff(item.points.clone())
            };
            let transform = effective_item_transform(&item, &shape_table, &layers, aspect);
            let points = apply_tracker_to_points(
                &transform_points_affine(&points, &transform),
                ctx.tracker,
            );
            let feather = if feather_on { item.feather } else { 0.0 };
            let raster = cached_selection_raster(
                node.id,
                layer_index,
                w,
                h,
                item.kind,
                feather,
                item.invert,
                &points,
                steps_per_segment,
            );
            let bounds = raster.bounds;
            let opacity = item.opacity.clamp(0.0, 1.0);
            // A shape's colour swatch is an RGB tint. The matte stays
            // authoritative: the stored colour alpha is legacy data and must
            // never scale the shape's coverage.
            let color_a = 1.0;
            let rgb = if rgba {
                [item.color[0], item.color[1], item.color[2]]
            } else {
                [1.0, 1.0, 1.0]
            };
            let local_w = raster.image.w;
            let raster_px = &raster.image.px;
            out.px
                .par_chunks_mut(w)
                .enumerate()
                .for_each(|(y, row)| {
                    if y < bounds.y || y >= bounds.y + bounds.h {
                        return;
                    }
                    for x in bounds.x..bounds.x + bounds.w {
                        let src = raster_px[(y - bounds.y) * local_w + (x - bounds.x)];
                        let a = falloff_curve(src[3], item.falloff) * opacity * color_a;
                        if a <= 0.0 {
                            continue;
                        }
                        let fg = [
                            (rgb[0] * a).clamp(0.0, 1.0),
                            (rgb[1] * a).clamp(0.0, 1.0),
                            (rgb[2] * a).clamp(0.0, 1.0),
                            a,
                        ];
                        composite_pixel(&mut row[x], fg, item.operator);
                    }
                });
            continue;
        }
        if item.item_type == ITEM_CLONE && item.points.len() >= 2 {
            // The selection is authored in destination space; the clone knobs
            // choose where the replacement pixels are sampled from.
            let points = if feather_on {
                item.points.clone()
            } else {
                without_falloff(item.points.clone())
            };
            let transform = effective_item_transform(&item, &shape_table, &layers, aspect);
            let points = apply_tracker_to_points(
                &transform_points_affine(&points, &transform),
                ctx.tracker,
            );
            let feather = if feather_on { item.feather } else { 0.0 };
            let raster = cached_selection_raster(
                node.id,
                layer_index,
                w,
                h,
                item.kind,
                feather,
                item.invert,
                &points,
                steps_per_segment,
            );
            let bounds = raster.bounds;
            let source = paint_source(&item, ctx);
            let source_inverse = layer_transform(&layers, &item.layer, aspect).inverse();
            let local_w = raster.image.w;
            let raster_px = &raster.image.px;
            out.px
                .par_chunks_mut(w)
                .enumerate()
                .for_each(|(y, row)| {
                    if y < bounds.y || y >= bounds.y + bounds.h {
                        return;
                    }
                    let Some(source) = source else { return };
                    for x in bounds.x..bounds.x + bounds.w {
                        let src = raster_px[(y - bounds.y) * local_w + (x - bounds.x)];
                        let a =
                            falloff_curve(src[3], item.falloff) * item.opacity.clamp(0.0, 1.0);
                        if a <= 0.0 {
                            continue;
                        }
                        let norm = [
                            x as f32 / w.saturating_sub(1).max(1) as f32,
                            y as f32 / h.saturating_sub(1).max(1) as f32,
                        ];
                        let local_dest = source_inverse
                            .map(|m| m.apply_point(norm))
                            .unwrap_or(norm);
                        let s = sample_paint_source(source, &item, local_dest, inverse.as_ref());
                        composite_pixel(
                            &mut row[x],
                            [s[0] * a, s[1] * a, s[2] * a, s[3] * a],
                            item.operator,
                        );
                    }
                });
            continue;
        }
        if item.stroke.is_empty() {
            continue;
        }
        let transform = effective_item_transform(&item, &shape_table, &layers, aspect);
        let mut coverage = stroke_coverage(
            &item,
            fmt,
            ctx.tracker,
            ctx.preview_scale,
            build_up,
            &transform,
        );
        let modifier = match item.item_type {
            ITEM_BRUSH => eraser_matte.as_ref(),
            ITEM_REVEAL => reveal_eraser_matte.as_ref(),
            _ => None,
        };
        if let Some(erase) = modifier {
            coverage
                .par_iter_mut()
                .zip(erase.par_iter())
                .for_each(|(a, &e)| {
                    *a *= 1.0 - e.clamp(0.0, 1.0);
                });
        }
        let source = paint_source(&item, ctx);
        let source_inverse = layer_transform(&layers, &item.layer, aspect).inverse();
        let rgb = if rgba {
            [item.color[0], item.color[1], item.color[2]]
        } else {
            [1.0, 1.0, 1.0]
        };
        out.px
            .par_iter_mut()
            .zip(coverage.par_iter())
            .enumerate()
            .for_each(|(index, (dst, &a))| {
                let a = a * item.opacity.clamp(0.0, 1.0);
                if a <= 0.0 {
                    return;
                }
                let fg = if matches!(item.item_type, ITEM_CLONE | ITEM_REVEAL) {
                    if let Some(src) = source {
                        let x = index % w;
                        let y = index / w;
                        let norm = [
                            x as f32 / w.saturating_sub(1).max(1) as f32,
                            y as f32 / h.saturating_sub(1).max(1) as f32,
                        ];
                        let local_dest = source_inverse
                            .map(|m| m.apply_point(norm))
                            .unwrap_or(norm);
                        let s = sample_paint_source(src, &item, local_dest, inverse.as_ref());
                        [s[0] * a, s[1] * a, s[2] * a, s[3] * a]
                    } else {
                        [0.0, 0.0, 0.0, 0.0]
                    }
                } else {
                    [
                        (rgb[0] * a).clamp(0.0, 1.0),
                        (rgb[1] * a).clamp(0.0, 1.0),
                        (rgb[2] * a).clamp(0.0, 1.0),
                        a,
                    ]
                };
                composite_pixel(dst, fg, item.operator);
            });
    }
    let mix = param_f(node, "mix", 1.0).clamp(0.0, 1.0);
    if mix < 1.0 {
        if let Some(before) = baseline {
            out.px
                .par_iter_mut()
                .zip(before.px.par_iter())
                .for_each(|(dst, p)| {
                    *dst = ops::lerp4(*p, *dst, mix);
                });
        } else {
            out.px.par_iter_mut().for_each(|p| {
                for c in 0..4 {
                    p[c] *= mix;
                }
            });
        }
    }
    out
}

/// Render a Roto node. Motion blur re-evaluates the original node at subframe
/// times so keyed points and transforms create a real temporal smear.
pub fn render(base: &Node, frame: i32, fmt: &Format, ctx: &RotoRenderContext<'_>) -> Image {
    let samples = base.i("motion_blur_samples").clamp(1, 16).max(1) as usize;
    let shutter = base.f("motion_blur_shutter").max(0.0);
    if samples == 1 || shutter <= 0.0 {
        return render_single(&at_subframe(base, frame as f32), frame as f32, fmt, ctx);
    }
    let offset = base.f("motion_blur_offset");
    // Subframe renders are independent, so run them in parallel and collect
    // in sample order. The reduction stays serial to keep the exact floating
    // point accumulation of the previous implementation.
    let frames: Vec<Image> = (0..samples)
        .into_par_iter()
        .map(|i| {
            let u = (i as f32 + 0.5) / samples as f32 - 0.5;
            let sub = frame as f32 + offset + shutter * u;
            render_single(&at_subframe(base, sub), sub, fmt, ctx)
        })
        .collect();
    let mut acc = Image::new(fmt.width as usize, fmt.height as usize);
    for img in &frames {
        for (a, b) in acc.px.iter_mut().zip(img.px.iter()) {
            for c in 0..4 {
                a[c] += b[c];
            }
        }
    }
    let inv = 1.0 / samples as f32;
    acc.px.par_iter_mut().for_each(|p| {
        for c in 0..4 {
            p[c] *= inv;
        }
    });
    acc
}

/// Standalone render path used by tests and any caller without a Source clip.
#[cfg_attr(not(test), allow(dead_code))]
pub fn render_node(base: &Node, frame: i32, fmt: &Format) -> Image {
    let empty = HashMap::new();
    let ctx = RotoRenderContext {
        source: None,
        offset_sources: &empty,
        tracker: None,
        preview_scale: 1.0,
    };
    render(base, frame, fmt, &ctx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NodeKind, Project};

    #[test]
    fn supplied_project_bounded_mattes_match_full_frame_raster() {
        let Ok(path) = std::env::var("NODA_CRASH_PROJECT") else {
            return;
        };
        let project = Project::load(std::path::Path::new(&path)).expect("project loads");
        let fmt = project.format;
            let (w, h) = (fmt.width as usize, fmt.height as usize);
            let aspect = w as f32 / h.max(1) as f32;
            for node in &project.graph.nodes {
            if node.kind != NodeKind::Roto {
                continue;
            }
            let mut shapes = decode(node);
            let active = active_index(node, shapes.len());
            if let Some(item) = shapes.get_mut(active) {
                if matches!(item.item_type, ITEM_SHAPE | ITEM_CLONE) {
                    item.kind = node.e("shape").min(SHAPE_OPTIONS.len() - 1);
                    item.feather = node.f("softness");
                    item.invert = node.b("invert");
                    item.points = node.points("points");
                }
            }
            for (index, item) in shapes.iter().enumerate() {
                if item.item_type != ITEM_SHAPE || !item.closed || !item.visible || !item.used {
                    continue;
                }
                let points = transform_points(&item.points, item, aspect);
                let full = ops::mask_shape(w, h, item.kind, item.feather, item.invert, &points);
                let bounds = ops::mask_shape_bounds(
                    w,
                    h,
                    item.kind,
                    item.feather,
                    item.invert,
                    &points,
                )
                .unwrap_or_else(ops::MaskBounds::empty);
                let local = ops::mask_shape_bounded(
                    w,
                    h,
                    bounds,
                    item.kind,
                    item.feather,
                    item.invert,
                    &points,
                );
                for y in 0..h {
                    for x in 0..w {
                        let expected = full.pixel_at(x, y)[3];
                        let actual = if x >= bounds.x
                            && y >= bounds.y
                            && x < bounds.x + bounds.w
                            && y < bounds.y + bounds.h
                        {
                            local.pixel_at(x - bounds.x, y - bounds.y)[3]
                        } else {
                            0.0
                        };
                        assert!(
                            (expected - actual).abs() < 1.0e-5,
                            "{} shape {} pixel ({x},{y}) bounds {:?}: {expected} != {actual}",
                            node.name,
                            index,
                            bounds
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn selection_rasters_are_bounded_and_reused_until_geometry_changes() {
        let points = vec![
            MaskPoint::linear([0.42, 0.42], 0.0),
            MaskPoint::linear([0.58, 0.42], 0.0),
            MaskPoint::linear([0.58, 0.58], 0.0),
            MaskPoint::linear([0.42, 0.58], 0.0),
        ];
        let first = cached_selection_raster(990_001, 0, 64, 64, 0, 4.0, false, &points, ops::MASK_FULL_STEPS);
        assert!(
            first.bounds.w * first.bounds.h < 64 * 64 / 2,
            "a small Bezier must not allocate a full-frame raster"
        );

        let same = cached_selection_raster(990_001, 0, 64, 64, 0, 4.0, false, &points, ops::MASK_FULL_STEPS);
        assert!(Arc::ptr_eq(&first, &same), "unchanged geometry must hit the cache");

        let mut moved = points.clone();
        moved[0].pos[0] += 0.01;
        let changed = cached_selection_raster(990_001, 0, 64, 64, 0, 4.0, false, &moved, ops::MASK_FULL_STEPS);
        assert!(!Arc::ptr_eq(&first, &changed), "moved points must miss the cache");
    }

    fn empty_roto_node() -> Node {
        Node::new(1, NodeKind::Roto, "Roto1".into(), [0.0, 0.0])
    }

    fn roto_node() -> Node {
        let mut node = empty_roto_node();
        add_shape(&mut node, 0, "Bezier");
        node
    }

    fn fmt() -> Format {
        Format {
            width: 64,
            height: 64,
            ..Format::default()
        }
    }

    #[test]
    fn adding_a_bezier_layer_starts_as_an_empty_open_spline() {
        let mut node = empty_roto_node();
        let index = add_empty_spline(&mut node, "Bezier");
        let shapes = decode(&node);
        assert_eq!(shapes.len(), 1);
        assert_eq!(active_index(&node, 1), index);
        assert!(shapes[index].points.is_empty());
        assert!(!shapes[index].closed);
        assert!(node.points("points").is_empty());
    }

    #[test]
    fn new_roto_starts_empty_and_renders_nothing() {
        let node = empty_roto_node();
        assert!(decode(&node).is_empty());
        assert!(node.points("points").is_empty());
        let img = render_node(&node, 1, &fmt());
        assert!(img.pixel_at(32, 32)[3] < 0.01);
    }

    #[test]
    fn first_bezier_outputs_a_white_alpha_matte() {
        let node = roto_node();
        let img = render_node(&node, 1, &fmt());
        assert!(img.pixel_at(32, 32)[3] > 0.99);
        assert!(img.pixel_at(0, 0)[3] < 0.01);
        assert!(img.pixel_at(32, 32)[0] > 0.99);
    }

    #[test]
    fn feathering_is_off_by_default_but_keeps_the_saved_width() {
        let node = roto_node();
        assert!(!feather_enabled(&node));
        assert_eq!(node.f("softness"), 0.0);
    }

    #[test]
    fn disabling_feather_ignores_both_global_and_local_width() {
        let mut node = roto_node();
        node.set_f("softness", 20.0);
        let mut points = node.points("points");
        for p in &mut points {
            p.falloff = 0.2;
        }
        node.set_points("points", points);

        fn soft_pixels(img: &Image) -> usize {
            img.px
                .iter()
                .filter(|p| p[3] > 0.01 && p[3] < 0.99)
                .count()
        }

        set_feather_enabled(&mut node, false);
        let hard = render_node(&node, 1, &fmt());
        set_feather_enabled(&mut node, true);
        let soft = render_node(&node, 1, &fmt());

        assert!(
            soft_pixels(&soft) > soft_pixels(&hard) + 10,
            "enabled feather should add a visible gradient"
        );
        assert_eq!(node.f("softness"), 20.0, "the width survives the toggle");
    }

    #[test]
    fn new_spline_points_are_linear_corners() {
        let node = roto_node();
        assert!(decode(&node)[0]
            .points
            .iter()
            .all(|p| !p.smooth && p.in_handle == [0.0, 0.0] && p.out_handle == [0.0, 0.0]));
        let ellipse = default_points(2);
        assert!(ellipse.iter().all(|p| p.smooth));
    }

    #[test]
    fn roto_layers_composite_in_order_and_respect_visibility() {
        let mut node = roto_node();
        let mut shapes = decode(&node);
        shapes[0].opacity = 0.5;
        let mut second = RotoShapeData::default();
        second.label = "Bezier 2".into();
        second.layer = "Layer 2".into();
        second.operator = 1;
        second.points = default_points(2);
        shapes.push(second);
        encode(&mut node, &shapes);

        let both = render_node(&node, 1, &fmt());
        let mut hidden = node.clone();
        let mut shapes = decode(&hidden);
        shapes[1].visible = false;
        encode(&mut hidden, &shapes);
        let one = render_node(&hidden, 1, &fmt());
        assert!(both.pixel_at(32, 32)[3] > one.pixel_at(32, 32)[3]);
    }

    #[test]
    fn active_shape_edits_survive_layer_switching() {
        let mut node = roto_node();
        node.param_mut("shape").unwrap().value = Value::Enum(2);
        node.param_mut("points").unwrap().value = Value::Points(vec![
            MaskPoint::new([0.1, 0.1], 0.0),
            MaskPoint::new([0.9, 0.9], 0.0),
        ]);
        add_shape(&mut node, 1, "Rectangle 1");
        let shapes = decode(&node);
        assert_eq!(shapes[0].kind, 2);
        assert_eq!(shapes[0].points.len(), 2);
        assert_eq!(shapes[1].label, "Rectangle 1");
        assert_eq!(active_index(&node, shapes.len()), 1);
    }

    #[test]
    fn motion_blur_samples_keyed_points_at_subframes() {
        let mut node = roto_node();
        let points = node.points("points");
        let mut param = node.param_mut("points").unwrap().clone();
        param.set_key(1.0, Value::Points(points.clone()), crate::model::Interp::Linear);
        let moved: Vec<MaskPoint> = points
            .iter()
            .map(|p| MaskPoint::new([p.pos[0] + 0.2, p.pos[1]], 0.0))
            .collect();
        param.set_key(3.0, Value::Points(moved), crate::model::Interp::Linear);
        let index = node.params.iter().position(|p| p.key == "points").unwrap();
        node.params[index] = param;
        node.set_f("motion_blur_shutter", 1.0);
        node.param_mut("motion_blur_samples")
            .unwrap()
            .value = Value::Int(4);

        let img = render_node(&node, 2, &fmt());
        let empty = HashMap::new();
        let ctx = RotoRenderContext {
            source: None,
            offset_sources: &empty,
            tracker: None,
            preview_scale: 1.0,
        };
        let sharp = render_single(&at_subframe(&node, 2.0), 2.0, &fmt(), &ctx);
        // Sample the whole row: the old default feather used to push the
        // difference into the left margin, but a hard-edged shape moves it
        // with the shape.
        let width = fmt().width as usize;
        let edge = (0..width)
            .map(|x| img.pixel_at(x, 32)[3] - sharp.pixel_at(x, 32)[3])
            .fold(0.0, |a, b| a + b.abs());
        assert!(edge > 0.01, "subframe sampling should change the matte");
    }

    #[test]
    fn brush_stamps_paint_a_soft_coloured_stroke() {
        let mut node = roto_node();
        set_paint_tool(&mut node, ITEM_BRUSH);
        node.set_f("brush_size", 24.0);
        node.set_f("brush_hardness", 1.0);
        assert!(append_paint_stamp(&mut node, [0.5, 0.5], [64, 64], 1, false));

        let img = render_node(&node, 1, &fmt());
        assert!(img.pixel_at(32, 32)[3] > 0.9);
        assert!(img.pixel_at(0, 0)[3] < 0.01);
        assert!(img.pixel_at(32, 32)[2] > 0.5, "stroke should use overlay colour");
    }

    #[test]
    fn brush_coverage_is_radially_symmetric_with_a_soft_edge() {
        // Use an empty node: the default rectangle in `roto_node()` would
        // already saturate these pixels and hide the brush falloff.
        let mut node = empty_roto_node();
        set_paint_tool(&mut node, ITEM_BRUSH);
        node.set_f("brush_size", 32.0);
        node.set_f("brush_hardness", 0.5);
        append_paint_stamp(&mut node, [0.5, 0.5], [64, 64], 1, false);

        let img = render_node(&node, 1, &fmt());
        let center = img.pixel_at(32, 32)[3];
        // Radius is 16 px and hardness is 0.5, so these samples sit in the
        // soft band: ~12.5 px right/down, and a matched diagonal at ~12 px.
        let right = img.pixel_at(44, 32)[3];
        let down = img.pixel_at(32, 44)[3];
        let diagonal = img.pixel_at(40, 40)[3];
        assert!(center > 0.9, "brush centre should stay opaque");
        assert!((right - down).abs() < 0.02, "brush must be circular in x and y");
        assert!((right - diagonal).abs() < 0.08, "diagonal must follow the same radial falloff");
        assert!(
            right < center && right > 0.05,
            "hardness should produce a soft edge: center={center}, right={right}, down={down}, diagonal={diagonal}"
        );
    }

    #[test]
    fn eraser_stroke_only_removes_brush_strokes_not_the_source() {
        let mut node = roto_node();
        if let Some(p) = node.param_mut("overlay_color") {
            p.value = Value::Color([1.0, 0.0, 0.0, 1.0]);
        }
        set_paint_tool(&mut node, ITEM_BRUSH);
        node.set_f("brush_size", 24.0);
        node.set_f("brush_hardness", 1.0);
        append_paint_stamp(&mut node, [0.5, 0.5], [64, 64], 1, false);

        let painted = render_node(&node, 1, &fmt());
        assert!(painted.pixel_at(32, 32)[0] > 0.9, "brush should paint red before erasing");

        set_paint_tool(&mut node, ITEM_ERASER);
        append_paint_stamp(&mut node, [0.5, 0.5], [64, 64], 1, false);

        let source = Image::filled(64, 64, [1.0, 1.0, 1.0, 1.0]);
        let empty = HashMap::new();
        let ctx = RotoRenderContext {
            source: Some(&source),
            offset_sources: &empty,
            tracker: None,
            preview_scale: 1.0,
        };
        let img = render(&node, 1, &fmt(), &ctx);
        assert!(img.pixel_at(32, 32)[3] > 0.9, "source must survive erasing");
        assert!(img.pixel_at(32, 32)[0] > 0.9, "erased brush should reveal white plate");
        assert!(img.pixel_at(0, 0)[3] > 0.9);
    }

    #[test]
    fn each_drag_creates_a_new_enabled_brush_stroke() {
        let mut node = empty_roto_node();
        set_paint_tool(&mut node, ITEM_BRUSH);
        node.set_f("brush_size", 12.0);
        node.set_f("brush_hardness", 1.0);
        assert!(begin_paint_stroke(&mut node, [0.3, 0.5], [64, 64], 1, false));
        assert!(begin_paint_stroke(&mut node, [0.7, 0.5], [64, 64], 1, false));

        let shapes = decode(&node);
        assert_eq!(shapes.len(), 2, "each drag should own one stroke item");
        assert_eq!(shapes[0].label, "Brush 1");
        assert_eq!(shapes[1].label, "Brush 2");
        assert!(shapes[0].used && shapes[1].used, "both strokes start enabled");
        assert_eq!(active_index(&node, shapes.len()), 1, "newest stroke is active");

        let img = render_node(&node, 1, &fmt());
        assert!(img.pixel_at(19, 32)[3] > 0.9, "first stroke should still paint");
        assert!(img.pixel_at(44, 32)[3] > 0.9, "second stroke should stack on top");
    }

    #[test]
    fn disabled_brush_strokes_are_hidden_and_cannot_be_erased() {
        let mut node = empty_roto_node();
        if let Some(p) = node.param_mut("output_components") {
            p.value = Value::Enum(1);
        }
        if let Some(p) = node.param_mut("overlay_color") {
            p.value = Value::Color([1.0, 0.0, 0.0, 1.0]);
        }
        set_paint_tool(&mut node, ITEM_BRUSH);
        node.set_f("brush_size", 12.0);
        node.set_f("brush_hardness", 1.0);
        begin_paint_stroke(&mut node, [0.3, 0.5], [64, 64], 1, false);
        begin_paint_stroke(&mut node, [0.7, 0.5], [64, 64], 1, false);

        let source = Image::filled(64, 64, [0.0, 1.0, 0.0, 1.0]);
        let empty = HashMap::new();
        let render_with = |node: &Node| {
            let ctx = RotoRenderContext {
                source: Some(&source),
                offset_sources: &empty,
                tracker: None,
                preview_scale: 1.0,
            };
            render(node, 1, &fmt(), &ctx)
        };

        // Unticking hides the stroke without deleting its stamps.
        set_stroke_used(&mut node, 0, false);
        let img = render_with(&node);
        let first = img.pixel_at(19, 32);
        let second = img.pixel_at(44, 32);
        assert!(first[1] > 0.9 && first[0] < 0.2, "disabled stroke should reveal plate");
        assert!(second[0] > 0.8 && second[1] < 0.2, "enabled stroke should still paint");

        // Erase over the disabled stroke: it must stay immune until re-enabled.
        set_paint_tool(&mut node, ITEM_ERASER);
        node.set_f("brush_size", 12.0);
        node.set_f("brush_hardness", 1.0);
        begin_paint_stroke(&mut node, [0.3, 0.5], [64, 64], 1, false);
        let img = render_with(&node);
        let first = img.pixel_at(19, 32);
        assert!(first[1] > 0.9 && first[0] < 0.2, "disabled stroke cannot be erased");

        // Once enabled again the stored eraser pass applies normally.
        set_stroke_used(&mut node, 0, true);
        let img = render_with(&node);
        let first = img.pixel_at(19, 32);
        assert!(first[1] > 0.9 && first[0] < 0.2, "enabled stroke should now be erased");
        assert!(img.pixel_at(44, 32)[0] > 0.8, "other stroke stays untouched");
    }

    #[test]
    fn reveal_eraser_only_removes_reveal_strokes() {
        let mut node = empty_roto_node();
        if let Some(p) = node.param_mut("output_components") {
            p.value = Value::Enum(1);
        }
        set_paint_tool(&mut node, ITEM_REVEAL);
        node.set_f("brush_size", 24.0);
        node.set_f("brush_hardness", 1.0);
        append_paint_stamp(&mut node, [0.5, 0.5], [64, 64], 1, false);
        let reveal_index = active_index(&node, decode(&node).len());
        let mut shapes = decode(&node);
        shapes[reveal_index].time_offset = 1;
        encode(&mut node, &shapes);

        let base = Image::filled(64, 64, [1.0, 0.0, 0.0, 1.0]);
        let clean = Image::filled(64, 64, [0.0, 1.0, 0.0, 1.0]);
        let mut offsets = HashMap::new();
        offsets.insert(1, Arc::new(clean));
        let render_with = |node: &Node| {
            let ctx = RotoRenderContext {
                source: Some(&base),
                offset_sources: &offsets,
                tracker: None,
                preview_scale: 1.0,
            };
            render(node, 1, &fmt(), &ctx)
        };

        let revealed = render_with(&node);
        assert!(revealed.pixel_at(32, 32)[1] > 0.9, "reveal should sample the green frame");
        assert!(revealed.pixel_at(0, 0)[0] > 0.9, "outside the stroke stays the base plate");

        set_paint_tool(&mut node, ITEM_ERASER);
        node.set_f("brush_size", 24.0);
        node.set_f("brush_hardness", 1.0);
        append_paint_stamp(&mut node, [0.5, 0.5], [64, 64], 1, false);
        let img = render_with(&node);
        assert!(img.pixel_at(32, 32)[1] > 0.9, "brush eraser must not erase reveal");

        set_paint_tool(&mut node, ITEM_REVEAL_ERASER);
        node.set_f("brush_size", 24.0);
        node.set_f("brush_hardness", 1.0);
        append_paint_stamp(&mut node, [0.5, 0.5], [64, 64], 1, false);
        let img = render_with(&node);
        assert!(img.pixel_at(32, 32)[0] > 0.9, "reveal eraser should restore the base plate");
        assert!(img.pixel_at(32, 32)[1] < 0.2);
    }

    #[test]
    fn reveal_eraser_does_not_mutate_disabled_reveal_strokes() {
        let mut node = empty_roto_node();
        if let Some(p) = node.param_mut("output_components") {
            p.value = Value::Enum(1);
        }
        set_paint_tool(&mut node, ITEM_REVEAL);
        node.set_f("brush_size", 24.0);
        node.set_f("brush_hardness", 1.0);
        append_paint_stamp(&mut node, [0.5, 0.5], [64, 64], 1, false);
        let reveal_index = active_index(&node, decode(&node).len());
        let mut shapes = decode(&node);
        shapes[reveal_index].time_offset = 1;
        encode(&mut node, &shapes);

        let base = Image::filled(64, 64, [1.0, 0.0, 0.0, 1.0]);
        let clean = Image::filled(64, 64, [0.0, 1.0, 0.0, 1.0]);
        let mut offsets = HashMap::new();
        offsets.insert(1, Arc::new(clean));
        let render_with = |node: &Node| {
            let ctx = RotoRenderContext {
                source: Some(&base),
                offset_sources: &offsets,
                tracker: None,
                preview_scale: 1.0,
            };
            render(node, 1, &fmt(), &ctx)
        };

        let stamps_before = decode(&node)[reveal_index].stroke.len();
        set_stroke_used(&mut node, reveal_index, false);
        set_paint_tool(&mut node, ITEM_REVEAL_ERASER);
        node.set_f("brush_size", 24.0);
        node.set_f("brush_hardness", 1.0);
        append_paint_stamp(&mut node, [0.5, 0.5], [64, 64], 1, false);
        set_stroke_used(&mut node, reveal_index, true);

        assert_eq!(
            decode(&node)[reveal_index].stroke.len(),
            stamps_before,
            "the eraser must not delete stamps from a disabled reveal stroke"
        );
        let img = render_with(&node);
        assert!(
            img.pixel_at(32, 32)[0] > 0.9,
            "the stored eraser applies once the stroke is re-enabled"
        );
    }

    #[test]
    fn clone_stroke_samples_the_source_at_its_time_offset() {
        let mut node = empty_roto_node();
        set_paint_tool(&mut node, ITEM_CLONE);
        ensure_viewer_clone(&mut node);
        node.set_f("brush_size", 24.0);
        node.set_f("brush_hardness", 1.0);
        let index = active_index(&node, decode(&node).len());
        let mut shapes = decode(&node);
        shapes[index].time_offset = 1;
        encode(&mut node, &shapes);
        append_paint_stamp(&mut node, [0.5, 0.5], [64, 64], 1, false);

        let current = Image::filled(64, 64, [1.0, 0.0, 0.0, 1.0]);
        let future = Image::filled(64, 64, [0.0, 1.0, 0.0, 1.0]);
        let mut offsets = HashMap::new();
        offsets.insert(1, Arc::new(future));
        let ctx = RotoRenderContext {
            source: Some(&current),
            offset_sources: &offsets,
            tracker: None,
            preview_scale: 1.0,
        };
        let img = render(&node, 1, &fmt(), &ctx);
        let p = img.pixel_at(32, 32);
        assert!(p[1] > 0.8 && p[0] < 0.2, "clone should show the offset frame");
    }

    #[test]
    fn clone_selection_sources_pixels_from_the_translate_offset() {
        let mut node = empty_roto_node();
        set_paint_tool(&mut node, ITEM_CLONE);
        ensure_viewer_clone(&mut node);
        node.set_points(
            "points",
            vec![
                MaskPoint::linear([0.05, 0.05], 0.0),
                MaskPoint::linear([0.45, 0.05], 0.0),
                MaskPoint::linear([0.45, 0.95], 0.0),
                MaskPoint::linear([0.05, 0.95], 0.0),
            ],
        );
        commit_active(&mut node);
        assert!(close_active(&mut node));
        let mut shapes = decode(&node);
        let index = active_index(&node, shapes.len());
        shapes[index].clone_translate = [0.5, 0.0];
        encode(&mut node, &shapes);
        assert_eq!(active_item_type(&node), ITEM_CLONE);

        let mut source = Image::new(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                source.px[y * 64 + x] = if x < 32 {
                    [1.0, 0.0, 0.0, 1.0]
                } else {
                    [0.0, 0.0, 1.0, 1.0]
                };
            }
        }
        let empty = HashMap::new();
        let ctx = RotoRenderContext {
            source: Some(&source),
            offset_sources: &empty,
            tracker: None,
            preview_scale: 1.0,
        };
        let img = render(&node, 1, &fmt(), &ctx);

        // The left selection now samples the right half of the plate, while
        // pixels outside the closed selection stay untouched.
        assert!(img.pixel_at(16, 32)[2] > 0.9, "selection shows source pixels");
        assert!(img.pixel_at(48, 32)[2] > 0.9, "outside stays unchanged");
        assert!(img.pixel_at(16, 32)[0] < 0.1, "red plate was replaced");
    }

    #[test]
    fn planar_tracker_moves_paint_stamps_with_the_plate() {
        let mut node = roto_node();
        set_paint_tool(&mut node, ITEM_BRUSH);
        node.set_f("brush_size", 12.0);
        node.set_f("brush_hardness", 1.0);
        append_paint_stamp(&mut node, [0.3, 0.5], [64, 64], 1, false);

        let map = TrackPointMap::translation([0.2, 0.0]);
        let empty = HashMap::new();
        let ctx = RotoRenderContext {
            source: None,
            offset_sources: &empty,
            tracker: Some(&map),
            preview_scale: 1.0,
        };
        let img = render(&node, 1, &fmt(), &ctx);
        assert!(img.pixel_at(31, 32)[3] > 0.9);
        assert!(img.pixel_at(18, 32)[3] < 0.1);
    }

    #[test]
    fn rotation_is_isotropic_in_square_pixels() {
        let aspect = 16.0 / 9.0;
        let raw = vec![
            MaskPoint::linear([0.20, 0.20], 0.0),
            MaskPoint::linear([0.60, 0.20], 0.0),
            MaskPoint::linear([0.60, 0.60], 0.0),
            MaskPoint::linear([0.20, 0.60], 0.0),
        ];
        let mut shape = RotoShapeData::default();
        shape.pivot = [0.40, 0.40];
        shape.rotate = 41.0;
        let turned = transform_points(&raw, &shape, aspect);
        let distances = |pts: &[MaskPoint]| -> Vec<f32> {
            let mut out = Vec::new();
            for i in 0..pts.len() {
                for j in (i + 1)..pts.len() {
                    out.push(
                        ((pts[i].pos[0] - pts[j].pos[0]) * 1920.0).hypot(
                            (pts[i].pos[1] - pts[j].pos[1]) * 1080.0,
                        ),
                    );
                }
            }
            out
        };
        for (a, b) in distances(&raw).iter().zip(distances(&turned).iter()) {
            assert!(
                (a - b).abs() / a.max(1.0) < 1e-4,
                "rotation must not shear the rasterised matte: {a} vs {b}"
            );
        }
    }

    #[test]
    fn rectangle_and_ellipse_mattes_follow_their_transform() {
        fn transform_test_points(points: Vec<MaskPoint>, scale: [f32; 2], angle: f32) -> Vec<MaskPoint> {
            let (sin, cos) = angle.to_radians().sin_cos();
            points
                .into_iter()
                .map(|mut p| {
                    let x = (p.pos[0] - 0.5) * scale[0];
                    let y = (p.pos[1] - 0.5) * scale[1];
                    p.pos = [0.5 + x * cos - y * sin, 0.5 + x * sin + y * cos];
                    p
                })
                .collect()
        }

        fn render_item(kind: usize, points: Vec<MaskPoint>) -> Image {
            let mut node = empty_roto_node();
            node.param_mut("shape").unwrap().value = Value::Enum(kind);
            node.set_points("points", points.clone());
            let mut item = RotoShapeData {
                kind,
                points,
                ..RotoShapeData::default()
            };
            item.closed = true;
            encode(&mut node, &[item]);
            render_node(&node, 1, &fmt())
        }

        let rect = render_item(1, transform_test_points(default_points(1), [1.0, 1.0], 45.0));
        assert!(rect.pixel_at(32, 32)[3] > 0.9, "rotated rectangle keeps its centre");
        assert!(rect.pixel_at(32, 13)[3] > 0.9, "rotated top tip stays opaque");
        assert!(
            rect.pixel_at(44, 19)[3] < 0.1,
            "the old axis-aligned reconstruction filled this corner"
        );

        let ellipse = render_item(2, transform_test_points(default_points(2), [1.8, 0.6], 45.0));
        assert!(ellipse.pixel_at(32, 32)[3] > 0.9);
        assert!(ellipse.pixel_at(49, 49)[3] > 0.9, "scaled long axis must stay covered");
        assert!(
            ellipse.pixel_at(11, 52)[3] < 0.1,
            "short axis must not inherit the long radius"
        );
    }

    #[test]
    fn shape_colour_tints_rgb_without_scaling_the_matte() {
        let mut node = empty_roto_node();
        node.param_mut("output_components").unwrap().value = Value::Enum(1);
        let points = default_points(1);
        node.set_points("points", points.clone());
        let mut item = RotoShapeData {
            kind: 1,
            color: [1.0, 0.0, 0.0, 0.1],
            points,
            ..RotoShapeData::default()
        };
        item.closed = true;
        encode(&mut node, &[item]);

        let img = render_node(&node, 1, &fmt());
        let centre = img.pixel_at(32, 32);
        assert!(centre[3] > 0.9, "stored colour alpha must not scale coverage: {centre:?}");
        assert!(centre[0] > 0.8, "shape tint should reach RGB: {centre:?}");
        assert!(centre[1] < 0.2 && centre[2] < 0.2, "tint should stay red: {centre:?}");
    }

    #[test]
    fn layer_hierarchy_rejects_cycles_and_renames_parents() {
        let mut layers = vec![
            RotoLayerData { name: "A".into(), ..RotoLayerData::default() },
            RotoLayerData { name: "B".into(), parent: Some("A".into()), ..RotoLayerData::default() },
            RotoLayerData { name: "C".into(), parent: Some("B".into()), ..RotoLayerData::default() },
        ];
        assert_eq!(layer_depth(&layers, "C"), 2);
        assert_eq!(parent_candidates(&layers, "B"), vec!["A".to_string()]);
        assert!(!set_layer_parent(&mut layers, "A", Some("C".into())));
        assert!(!set_layer_parent(&mut layers, "B", Some("C".into())));
        assert!(set_layer_parent(&mut layers, "C", Some("A".into())));
        assert_eq!(layer_depth(&layers, "C"), 1);

        rename_layer(&mut layers, "A", "Root");
        assert_eq!(layer_parent(&layers, "B"), Some("Root".into()));
        assert_eq!(layer_parent(&layers, "C"), Some("Root".into()));

        let shapes = vec![
            RotoShapeData { layer: "A".into(), ..RotoShapeData::default() },
            RotoShapeData { layer: "B".into(), ..RotoShapeData::default() },
        ];
        let fixed = normalise_layers(
            vec![
                RotoLayerData { name: "A".into(), parent: Some("B".into()), ..RotoLayerData::default() },
                RotoLayerData { name: "B".into(), parent: Some("A".into()), ..RotoLayerData::default() },
            ],
            &shapes,
        );
        assert_eq!(layer_parent(&fixed, "A"), None, "a loaded cycle must be broken");
    }

    #[test]
    fn layer_transform_composes_parent_before_child() {
        let parent = RotoAffine::from_transform(
            [0.1, -0.05],
            23.0,
            [1.2, 0.8],
            [0.45, 0.55],
            16.0 / 9.0,
        );
        let child = RotoAffine::from_transform(
            [-0.07, 0.03],
            -11.0,
            [0.7, 1.4],
            [0.6, 0.4],
            16.0 / 9.0,
        );
        let composed = RotoAffine::compose(parent, child);
        for p in [[0.2, 0.3], [0.75, 0.4]] {
            let expected = parent.apply_point(child.apply_point(p));
            let actual = composed.apply_point(p);
            assert!(
                (actual[0] - expected[0]).abs() < 1e-5
                    && (actual[1] - expected[1]).abs() < 1e-5,
                "composed matrix must equal parent(child(p)): {:?} vs {:?}",
                actual,
                expected
            );
        }
    }

    #[test]
    fn child_shape_inherits_the_parent_shape_transform() {
        let mut node = empty_roto_node();
        node.param_mut("shape").unwrap().value = Value::Enum(1);
        let points = vec![
            MaskPoint::linear([0.45, 0.45], 0.0),
            MaskPoint::linear([0.55, 0.45], 0.0),
            MaskPoint::linear([0.55, 0.55], 0.0),
            MaskPoint::linear([0.45, 0.55], 0.0),
        ];
        node.set_points("points", points.clone());
        let mut parent = RotoShapeData {
            label: "Parent".into(),
            kind: 1,
            points: points.clone(),
            translate: [0.2, 0.0],
            ..RotoShapeData::default()
        };
        parent.closed = true;
        let mut child = RotoShapeData {
            label: "Child".into(),
            parent: Some("Parent".into()),
            kind: 1,
            points,
            translate: [0.05, 0.0],
            ..RotoShapeData::default()
        };
        child.closed = true;
        encode(&mut node, &[parent, child]);

        let img = render_node(&node, 1, &fmt());
        assert!(img.pixel_at(48, 32)[3] > 0.9, "parent + item translate should land here");
        assert!(img.pixel_at(32, 32)[3] < 0.1, "the original centre is now outside");
    }

    #[test]
    fn paint_still_moves_with_its_layer_transform() {
        let mut node = empty_roto_node();
        set_paint_tool(&mut node, ITEM_BRUSH);
        node.set_f("brush_size", 12.0);
        node.set_f("brush_hardness", 1.0);
        append_paint_stamp(&mut node, [0.5, 0.5], [64, 64], 1, false);
        encode_layers(
            &mut node,
            &[RotoLayerData {
                name: "Layer 1".into(),
                translate: [0.2, 0.0],
                ..RotoLayerData::default()
            }],
        );

        let img = render_node(&node, 1, &fmt());
        assert!(img.pixel_at(45, 32)[3] > 0.9, "brush should inherit the layer translate");
        assert!(img.pixel_at(32, 32)[3] < 0.1);
    }

    #[test]
    fn shape_parents_reject_cycles_and_follow_renames() {
        let mut shapes = vec![
            RotoShapeData { label: "A".into(), ..RotoShapeData::default() },
            RotoShapeData { label: "B".into(), parent: Some("A".into()), ..RotoShapeData::default() },
            RotoShapeData { label: "C".into(), parent: Some("B".into()), ..RotoShapeData::default() },
        ];
        assert_eq!(shape_depth(&shapes, "C"), 2);
        assert_eq!(shape_parent_candidates(&shapes, "B"), vec!["A".to_string()]);
        assert!(!set_shape_parent(&mut shapes, "A", Some("C".into())));
        assert!(!set_shape_parent(&mut shapes, "B", Some("C".into())));
        assert!(!set_shape_parent(&mut shapes, "A", Some("B".into())));
        assert!(set_shape_parent(&mut shapes, "C", Some("A".into())));
        assert_eq!(shape_depth(&shapes, "C"), 1);

        rename_shape(&mut shapes, "A", "Root");
        assert_eq!(shape_parent(&shapes, "B"), Some("Root".into()));
        assert_eq!(shape_parent(&shapes, "C"), Some("Root".into()));
        assert_eq!(shape_index(&shapes, "Root"), Some(0));
    }

    #[test]
    fn loaded_shape_parents_are_normalised_to_their_layer() {
        let mut shapes = vec![
            RotoShapeData { label: "A".into(), layer: "One".into(), ..RotoShapeData::default() },
            RotoShapeData {
                label: "B".into(),
                layer: "One".into(),
                parent: Some("A".into()),
                ..RotoShapeData::default()
            },
            RotoShapeData {
                label: "C".into(),
                layer: "Two".into(),
                parent: Some("A".into()),
                ..RotoShapeData::default()
            },
            RotoShapeData { label: "D".into(), layer: "One".into(), parent: Some("Missing".into()), ..RotoShapeData::default() },
        ];
        normalise_shape_parents(&mut shapes);
        assert_eq!(shape_parent(&shapes, "B"), Some("A".into()));
        assert_eq!(shape_parent(&shapes, "C"), None, "cross-layer parent must be dropped");
        assert_eq!(shape_parent(&shapes, "D"), None, "unknown parent must be dropped");
    }

    #[test]
    fn legacy_item_json_defaults_to_a_shape_item() {
        let shapes: Vec<RotoShapeData> =
            serde_json::from_str(r#"[{"label":"Old Bezier","layer":"Layer 1"}]"#).unwrap();
        assert_eq!(shapes[0].item_type, ITEM_SHAPE);
        assert!(shapes[0].stroke.is_empty());
        assert_eq!(shapes[0].clone_scale, [1.0, 1.0]);
        assert_eq!(shapes[0].time_offset, 0);
    }

    #[test]
    fn edge_snap_moves_a_stamp_onto_a_nearby_luminance_edge() {
        let mut img = Image::new(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                let v = if x >= 32 { 1.0 } else { 0.0 };
                img.px[y * 64 + x] = [v, v, v, 1.0];
            }
        }
        let snapped = snap_paint_position(&img, [0.42, 0.5], 8).expect("edge in range");
        assert!(
            (snapped[0] - 0.5).abs() <= 2.0 / 64.0,
            "snapped to {:?}",
            snapped
        );
        assert!((snapped[1] - 0.5).abs() <= 2.0 / 64.0);
        assert!(
            snap_paint_position(&img, [0.1, 0.5], 2).is_none(),
            "an edge outside the search radius must not pull the stamp"
        );
    }

    #[test]
    fn edge_snap_ignores_a_flat_plate() {
        let mut img = Image::new(32, 32);
        for px in img.px.iter_mut() {
            *px = [0.5, 0.5, 0.5, 1.0];
        }
        assert_eq!(snap_paint_position(&img, [0.5, 0.5], 8), None);
    }
}
