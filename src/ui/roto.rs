use egui::RichText;

use crate::engine::{roto, RotoLayerData, RotoShapeData};
use crate::model::{Format, Node, NodeId, Value};
use crate::ui::{params::auto_key_edit, theme};

// ---------------------------------------------------------------------------
// Roto drawers
// ---------------------------------------------------------------------------
// The Roto inspector is hand-written, so it does not go through the parameter
// grid's drawer code. These helpers reuse the same fold marker and title style
// as 3D Camera, with their own per-node state.

fn roto_drawer_id(node: NodeId, section: &str) -> egui::Id {
    egui::Id::new(("noda-roto-drawer", node, section.to_string()))
}

fn roto_drawer_open(ui: &egui::Ui, node: NodeId, section: &str) -> bool {
    ui.data_mut(|data| {
        *data.get_temp_mut_or_insert_with(roto_drawer_id(node, section), || {
            !matches!(section, "Planar Track")
        })
    })
}

fn set_roto_drawer_open(ui: &egui::Ui, node: NodeId, section: &str, open: bool) {
    ui.data_mut(|data| data.insert_temp(roto_drawer_id(node, section), open));
}

fn layer_transform_id(node: NodeId, layer: &str) -> egui::Id {
    egui::Id::new(("noda-roto-layer-transform", node, layer.to_string()))
}

fn layer_transform_open(ui: &egui::Ui, node: NodeId, layer: &str) -> bool {
    ui.data(|data| data.get_temp::<bool>(layer_transform_id(node, layer)).unwrap_or(false))
}

fn set_layer_transform_open(ui: &egui::Ui, node: NodeId, layer: &str, open: bool) {
    ui.data_mut(|data| data.insert_temp(layer_transform_id(node, layer), open));
}

fn roto_drawer_help(section: &str) -> String {
    let help = match section {
        "Items" => "The layer stack, front item first. Use the Parent menu on a shape row to build a hierarchy inside that layer; child shapes are indented and inherit the parent shape's transform. TF opens the layer's container transform.",
        "Active Item" => "Shape, feather, opacity, colour and compositing operator of the item selected in Items. Click an item there to edit it here.",
        "Transform" => "Image-space translate, rotate, scale and pivot of the active item. Values are fractions of the image, so 0.5 is its centre.",
        "Output & Motion Blur" => "What the Roto node writes and how many sub-samples its moving matte takes. Raise samples only for final renders.",
        "Brush" => "Brush size, hardness and spacing for the active brush stroke. Drag on the viewer to paint a matte.",
        "Clone" => "Clone defaults for new clone stamps. Time Offset samples the Source input at another frame.",
        "Reveal" => "Reveal defaults. Reveal paints back the original footage through a matte; Reveal Eraser removes what Reveal added.",
        "Planar Track" => "Attach a CameraTracker3D node to move paint items with a tracked plane instead of keying them by hand.",
        _ => "",
    };
    if help.is_empty() {
        format!("{section} controls for this Roto node. Click the title to fold or unfold them.")
    } else {
        format!("{help}\nClick the title to fold or unfold this section.")
    }
}

/// A drawer header matching the parameter grid's foldable groups: triangle,
/// faint strong title, hover text, state kept in egui temp data per node and
/// title. Returns whether the body should be drawn this frame.
fn roto_drawer_header(ui: &mut egui::Ui, node: NodeId, section: &str) -> bool {
    let open = roto_drawer_open(ui, node, section);
    let mut toggled = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (icon_rect, icon) =
            ui.allocate_exact_size(egui::vec2(9.0, 9.0), egui::Sense::click());
        crate::ui::params::paint_drawer_triangle(ui, icon_rect, open);
        let label = ui.add(
            egui::Label::new(
                RichText::new(section)
                    .size(theme::scaled(theme::DRAWER_TITLE))
                    .color(theme::TEXT_FAINT)
                    .strong(),
            )
            .sense(egui::Sense::click()),
        );
        toggled = icon.clicked() || label.clicked();
        icon.union(label).on_hover_text(roto_drawer_help(section));
    });
    if toggled {
        let next = !open;
        set_roto_drawer_open(ui, node, section, next);
        next
    } else {
        open
    }
}

fn edit_value(
    node: &mut Node,
    key: &str,
    frame: i32,
    auto_key: bool,
    value: Value,
    changed: &mut bool,
) {
    let Some(param) = node.param_mut(key) else { return };
    let before = param.value.clone();
    let value_changed = before != value;
    param.value = value;
    if value_changed {
        // A real edit must invalidate the viewer even with AutoKey off.
        // `auto_key_edit` only reports key creation, not value changes.
        *changed = true;
        auto_key_edit(param, frame, auto_key, &before);
    }
}

/// A non-white item tint is only visible when the Roto outputs RGBA. Switching
/// Components here makes the swatch behave as labelled without ever touching
/// the matte alpha, and leaves an Alpha output white until the artist picks a
/// colour explicitly.
fn enable_rgba_tint(node: &mut Node, frame: i32, auto_key: bool, changed: &mut bool) {
    edit_value(
        node,
        "output_components",
        frame,
        auto_key,
        Value::Enum(1),
        changed,
    );
}

fn sync_canonical(node: &mut Node, shape: &RotoShapeData, frame: i32, auto_key: bool, changed: &mut bool) {
    edit_value(
        node,
        "shape",
        frame,
        auto_key,
        Value::Enum(shape.kind),
        changed,
    );
    edit_value(
        node,
        "softness",
        frame,
        auto_key,
        Value::Float(shape.feather),
        changed,
    );
    edit_value(
        node,
        "invert",
        frame,
        auto_key,
        Value::Bool(shape.invert),
        changed,
    );
    // Clone knobs appear twice: as node defaults and on the active item.
    // Keep the node values pointing at the item the artist is actually
    // editing, otherwise the defaults panel would silently go stale.
    if matches!(shape.item_type, roto::ITEM_CLONE | roto::ITEM_REVEAL) {
        edit_value(
            node,
            "clone_time_offset",
            frame,
            auto_key,
            Value::Int(shape.time_offset),
            changed,
        );
        edit_value(
            node,
            "clone_translate",
            frame,
            auto_key,
            Value::Vec2(shape.clone_translate),
            changed,
        );
        edit_value(
            node,
            "clone_rotate",
            frame,
            auto_key,
            Value::Float(shape.clone_rotate),
            changed,
        );
        edit_value(
            node,
            "clone_scale",
            frame,
            auto_key,
            Value::Vec2(shape.clone_scale),
            changed,
        );
        edit_value(
            node,
            "clone_center",
            frame,
            auto_key,
            Value::Vec2(shape.clone_center),
            changed,
        );
        edit_value(
            node,
            "clone_filter",
            frame,
            auto_key,
            Value::Enum(shape.clone_filter),
            changed,
        );
        edit_value(
            node,
            "black_outside",
            frame,
            auto_key,
            Value::Bool(shape.black_outside),
            changed,
        );
    }
}

fn write_shapes(
    node: &mut Node,
    shapes: &[RotoShapeData],
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    let json = serde_json::to_string(shapes).unwrap_or_else(|_| "[]".into());
    edit_value(
        node,
        roto::SHAPES_PARAM,
        frame,
        auto_key,
        Value::Text(json),
        changed,
    );
}

fn write_layers(
    node: &mut Node,
    layers: &[RotoLayerData],
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    let json = serde_json::to_string(layers).unwrap_or_else(|_| "[]".into());
    edit_value(
        node,
        roto::LAYERS_PARAM,
        frame,
        auto_key,
        Value::Text(json),
        changed,
    );
}

fn update_shape(
    node: &mut Node,
    index: usize,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
    edit: impl FnOnce(&mut RotoShapeData),
) {
    roto::commit_active(node);
    let mut shapes = roto::decode(node);
    let Some(shape) = shapes.get_mut(index) else { return };
    let old_layer = shape.layer.clone();
    let old_label = shape.label.clone();
    edit(shape);
    let new_label = shapes[index].label.clone();
    if old_label != new_label {
        roto::rename_shape(&mut shapes, &old_label, &new_label);
    }
    let new_layer = shapes[index].layer.clone();
    write_shapes(node, &shapes, frame, auto_key, changed);
    if old_layer != new_layer {
        let mut layers = roto::normalise_layers(roto::decode_layers(node), &shapes);
        roto::rename_layer(&mut layers, &old_layer, &new_layer);
        write_layers(node, &layers, frame, auto_key, changed);
    }
    if index == roto::active_index(node, shapes.len()) {
        if let Some(shape) = shapes.get(index) {
            sync_canonical(node, shape, frame, auto_key, changed);
        }
    }
}

fn update_active(
    node: &mut Node,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
    edit: impl FnOnce(&mut RotoShapeData),
) {
    roto::commit_active(node);
    let index = {
        let shapes = roto::decode(node);
        roto::active_index(node, shapes.len())
    };
    update_shape(node, index, frame, auto_key, changed, edit);
}

/// The Clone panel on the node is the most direct way to edit the active
/// clone layer. Copy those knobs into the item so the renderer sees them;
/// without this, the panel only changed defaults for future layers.
fn sync_node_clone_to_active(
    node: &mut Node,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    if !matches!(
        roto::active_item_type(node),
        roto::ITEM_CLONE | roto::ITEM_REVEAL
    ) {
        return;
    }
    let time_offset = node.i("clone_time_offset");
    let translate = node.v2("clone_translate");
    let rotate = node.f("clone_rotate");
    let scale = node.v2("clone_scale");
    let center = node.v2("clone_center");
    let filter = node.e("clone_filter");
    let black = node.b("black_outside");
    update_active(node, frame, auto_key, changed, |item| {
        item.time_offset = time_offset;
        item.clone_translate = translate;
        item.clone_rotate = rotate;
        item.clone_scale = scale;
        item.clone_center = center;
        item.clone_filter = filter;
        item.black_outside = black;
    });
}

fn show_clone_controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    shape: &RotoShapeData,
    fmt: &Format,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    let mut offset = shape.time_offset;
    ui.label("Time Offset");
    if ui.add(egui::DragValue::new(&mut offset).speed(1).range(-200..=200)).changed() {
        update_active(node, frame, auto_key, changed, |s| s.time_offset = offset);
    }
    ui.end_row();

    let mut filter = shape.clone_filter;
    if enum_row(ui, "Filter", &mut filter, &[0, 1], roto::CLONE_FILTER_OPTIONS) {
        update_active(node, frame, auto_key, changed, |s| s.clone_filter = filter);
    }
    ui.end_row();

    let mut translate = shape.clone_translate;
    if clone_vec2_row_pixels(ui, "Translate", &mut translate, fmt) {
        update_active(node, frame, auto_key, changed, |s| s.clone_translate = translate);
    }
    ui.end_row();

    let mut rotate = shape.clone_rotate;
    ui.label("Rotate");
    if ui.add(egui::DragValue::new(&mut rotate).speed(0.5).range(-720.0..=720.0)).changed() {
        update_active(node, frame, auto_key, changed, |s| s.clone_rotate = rotate);
    }
    ui.end_row();

    let mut scale = shape.clone_scale;
    if vec2_row(ui, "Scale", &mut scale, 8.0) {
        update_active(node, frame, auto_key, changed, |s| s.clone_scale = scale);
    }
    ui.end_row();

    let mut center = shape.clone_center;
    if clone_vec2_row_pixels(ui, "Center", &mut center, fmt) {
        update_active(node, frame, auto_key, changed, |s| s.clone_center = center);
    }
    ui.end_row();

    let mut black = shape.black_outside;
    ui.label("Black Outside");
    if ui.checkbox(&mut black, "").changed() {
        update_active(node, frame, auto_key, changed, |s| s.black_outside = black);
    }
    ui.end_row();
}

fn enum_row<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    selected: &mut T,
    options: &[T],
    labels: &[&str],
) -> bool {
    let mut changed = false;
    egui::ComboBox::from_label(label).selected_text(
        options
            .iter()
            .position(|v| *v == *selected)
            .and_then(|i| labels.get(i).copied())
            .unwrap_or(""),
    ).show_ui(ui, |ui| {
        for (value, text) in options.iter().zip(labels.iter()) {
            changed |= ui.selectable_value(selected, *value, *text).clicked();
        }
    });
    changed
}

fn vec2_row(ui: &mut egui::Ui, label: &str, value: &mut [f32; 2], range: f32) -> bool {
    let mut changed = false;
    ui.label(label);
    ui.horizontal(|ui| {
        changed |= ui
            .add(egui::DragValue::new(&mut value[0]).speed(0.01).range(-range..=range))
            .changed();
        changed |= ui
            .add(egui::DragValue::new(&mut value[1]).speed(0.01).range(-range..=range))
            .changed();
    });
    changed
}

/// Translate is an image-space offset, so a fixed maximum is arbitrary: a
/// useful shift depends entirely on the plate size. Leave it unbounded.
fn vec2_row_unbounded(
    ui: &mut egui::Ui,
    label: impl Into<egui::WidgetText>,
    value: &mut [f32; 2],
) -> bool {
    let mut changed = false;
    ui.label(label);
    ui.horizontal(|ui| {
        changed |= ui
            .add(egui::DragValue::new(&mut value[0]).speed(0.01))
            .changed();
        changed |= ui
            .add(egui::DragValue::new(&mut value[1]).speed(0.01))
            .changed();
    });
    changed
}

/// Clone knobs are authored in pixels like Nuke, but stored as fractions of
/// the source plate so every format keeps the same sampling behaviour.
fn clone_to_pixels(normalized: [f32; 2], fmt: &Format) -> [f32; 2] {
    [
        normalized[0] * fmt.width.max(1) as f32,
        normalized[1] * fmt.height.max(1) as f32,
    ]
}

fn clone_from_pixels(pixels: [f32; 2], fmt: &Format) -> [f32; 2] {
    [
        pixels[0] / fmt.width.max(1) as f32,
        pixels[1] / fmt.height.max(1) as f32,
    ]
}

fn clone_vec2_row_pixels(
    ui: &mut egui::Ui,
    label: &str,
    normalized: &mut [f32; 2],
    fmt: &Format,
) -> bool {
    let mut pixels = clone_to_pixels(*normalized, fmt);
    let changed = vec2_row_unbounded(ui, format!("{} (px)", label), &mut pixels);
    if changed {
        *normalized = clone_from_pixels(pixels, fmt);
    }
    changed
}

fn choose_paint_tool(
    node: &mut Node,
    tool: usize,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    let before = node
        .param("paint_tool")
        .map(|p| p.value.clone())
        .unwrap_or(Value::Enum(0));
    roto::set_paint_tool(node, tool);
    if let Some(p) = node.param_mut("paint_tool") {
        p.value = Value::Enum(tool);
        *changed |= auto_key_edit(p, frame, auto_key, &before);
    }
    *changed = true;
}

fn show_brush_controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    changed: &mut bool,
    frame: i32,
    auto_key: bool,
) {
    let tool = node.e("paint_tool");
    let reveal_mode = matches!(tool, roto::ITEM_REVEAL | roto::ITEM_REVEAL_ERASER);
    theme::section_label(ui, if reveal_mode { "Reveal Brush" } else { "Brush" });
    if matches!(tool, roto::ITEM_BRUSH | roto::ITEM_ERASER) {
        let mut eraser = tool == roto::ITEM_ERASER;
        ui.horizontal(|ui| {
            if ui.checkbox(&mut eraser, "Eraser").changed() {
                let next = if eraser {
                    roto::ITEM_ERASER
                } else {
                    roto::ITEM_BRUSH
                };
                choose_paint_tool(node, next, frame, auto_key, changed);
            }
            ui.label(if eraser {
                "erases brush strokes"
            } else {
                "paints brush strokes"
            });
        });
    }
    if reveal_mode {
        let mut eraser = tool == roto::ITEM_REVEAL_ERASER;
        ui.horizontal(|ui| {
            if ui.checkbox(&mut eraser, "Eraser").changed() {
                let next = if eraser {
                    roto::ITEM_REVEAL_ERASER
                } else {
                    roto::ITEM_REVEAL
                };
                choose_paint_tool(node, next, frame, auto_key, changed);
            }
            ui.label(if eraser {
                "erases reveal strokes"
            } else {
                "paints reveal strokes"
            });
        });
    }
    egui::Grid::new(("roto-brush", node.id))
        .num_columns(2)
        .spacing([8.0, 3.0])
        .min_col_width(72.0)
        .show(ui, |ui| {
            let mut size = node.f("brush_size");
            ui.label("Size");
            if ui.add(egui::Slider::new(&mut size, 1.0..=400.0)).changed() {
                edit_value(node, "brush_size", frame, auto_key, Value::Float(size), changed);
            }
            ui.end_row();

            let mut hardness = node.f("brush_hardness");
            ui.label("Hardness");
            if ui.add(egui::Slider::new(&mut hardness, 0.0..=1.0)).changed() {
                edit_value(node, "brush_hardness", frame, auto_key, Value::Float(hardness), changed);
            }
            ui.end_row();

            let mut spacing = node.f("brush_spacing");
            ui.label("Spacing");
            if ui.add(egui::Slider::new(&mut spacing, 0.01..=1.0)).changed() {
                edit_value(node, "brush_spacing", frame, auto_key, Value::Float(spacing), changed);
            }
            ui.end_row();

            let mut opacity = node.f("brush_opacity");
            ui.label("Stroke Opacity");
            if ui.add(egui::Slider::new(&mut opacity, 0.0..=1.0)).changed() {
                edit_value(node, "brush_opacity", frame, auto_key, Value::Float(opacity), changed);
            }
            ui.end_row();

            let mut snap = node.f("edge_snap");
            ui.label("Edge Snap");
            if ui
                .add(egui::Slider::new(&mut snap, 0.0..=1.0))
                .on_hover_text("Pull each stamp onto the nearest image edge; 0 paints freehand")
                .changed()
            {
                edit_value(node, "edge_snap", frame, auto_key, Value::Float(snap), changed);
            }
            ui.end_row();

            for (key, label) in [
                ("build_up", "Build Up"),
                ("pressure_opacity", "Pressure Opacity"),
                ("pressure_size", "Pressure Size"),
                ("pressure_hardness", "Pressure Hardness"),
            ] {
                let mut value = node.b(key);
                ui.label(label);
                if ui.checkbox(&mut value, "").changed() {
                    edit_value(node, key, frame, auto_key, Value::Bool(value), changed);
                }
                ui.end_row();
            }
        });
}

fn show_clone_defaults(
    ui: &mut egui::Ui,
    node: &mut Node,
    fmt: &Format,
    changed: &mut bool,
    frame: i32,
    auto_key: bool,
) {
    theme::section_label(ui, "Clone / Reveal Defaults");
    let mut clone_changed = false;
    egui::Grid::new(("roto-clone-defaults", node.id))
        .num_columns(2)
        .spacing([8.0, 3.0])
        .min_col_width(72.0)
        .show(ui, |ui| {
            let mut offset = node.i("clone_time_offset");
            ui.label("Time Offset");
            if ui.add(egui::DragValue::new(&mut offset).speed(1).range(-200..=200)).changed() {
                edit_value(node, "clone_time_offset", frame, auto_key, Value::Int(offset), changed);
                clone_changed = true;
            }
            ui.end_row();

            let mut translate = node.v2("clone_translate");
            if clone_vec2_row_pixels(ui, "Translate", &mut translate, fmt) {
                edit_value(node, "clone_translate", frame, auto_key, Value::Vec2(translate), changed);
                clone_changed = true;
            }
            ui.end_row();

            let mut rotate = node.f("clone_rotate");
            ui.label("Rotate");
            if ui.add(egui::DragValue::new(&mut rotate).speed(0.5).range(-720.0..=720.0)).changed() {
                edit_value(node, "clone_rotate", frame, auto_key, Value::Float(rotate), changed);
                clone_changed = true;
            }
            ui.end_row();

            let mut scale = node.v2("clone_scale");
            if vec2_row(ui, "Scale", &mut scale, 8.0) {
                edit_value(node, "clone_scale", frame, auto_key, Value::Vec2(scale), changed);
                clone_changed = true;
            }
            ui.end_row();

            let mut center = node.v2("clone_center");
            if clone_vec2_row_pixels(ui, "Center", &mut center, fmt) {
                edit_value(node, "clone_center", frame, auto_key, Value::Vec2(center), changed);
                clone_changed = true;
            }
            ui.end_row();

            let mut filter = node.e("clone_filter");
            if enum_row(ui, "Filter", &mut filter, &[0, 1], roto::CLONE_FILTER_OPTIONS) {
                edit_value(node, "clone_filter", frame, auto_key, Value::Enum(filter), changed);
                clone_changed = true;
            }
            ui.end_row();

            let mut black = node.b("black_outside");
            ui.label("Black Outside");
            if ui.checkbox(&mut black, "").changed() {
                edit_value(node, "black_outside", frame, auto_key, Value::Bool(black), changed);
                clone_changed = true;
            }
            ui.end_row();
        });
    if clone_changed {
        sync_node_clone_to_active(node, frame, auto_key, changed);
    }
}

fn show_planar_track(
    ui: &mut egui::Ui,
    node: &mut Node,
    changed: &mut bool,
    frame: i32,
    auto_key: bool,
) {
    egui::Grid::new(("roto-track", node.id))
        .num_columns(2)
        .spacing([8.0, 3.0])
        .min_col_width(72.0)
        .show(ui, |ui| {
            let mut enabled = node.b("track_enable");
            ui.label("Track Paint");
            if ui.checkbox(&mut enabled, "").changed() {
                edit_value(node, "track_enable", frame, auto_key, Value::Bool(enabled), changed);
            }
            ui.end_row();

            let mut auto = node.b("track_auto");
            ui.label("Auto Tracker");
            if ui
                .checkbox(&mut auto, "")
                .on_hover_text("Use the first 2D / Planar Tracker in the graph when no name is given")
                .changed()
            {
                edit_value(node, "track_auto", frame, auto_key, Value::Bool(auto), changed);
            }
            ui.end_row();

            let mut name = node.t("track_node");
            ui.label("Tracker Node");
            if ui
                .add_enabled(!auto, egui::TextEdit::singleline(&mut name))
                .on_hover_text("Exact name of the tracker node; leave empty with Auto Tracker on")
                .changed()
            {
                edit_value(node, "track_node", frame, auto_key, Value::Text(name), changed);
            }
            ui.end_row();
        });
}

/// Erasers are modes of their parent tabs, not separate tabs.
const TOOL_TABS: [usize; 4] = [
    roto::ITEM_SHAPE,
    roto::ITEM_BRUSH,
    roto::ITEM_CLONE,
    roto::ITEM_REVEAL,
];

fn tool_tab_index(tool: usize) -> usize {
    if tool == roto::ITEM_ERASER {
        return 1;
    }
    if tool == roto::ITEM_REVEAL_ERASER {
        return 3;
    }
    TOOL_TABS
        .iter()
        .position(|tab| *tab == tool)
        .unwrap_or(1)
}

// ---------------------------------------------------------------------------
// Layer stack
// ---------------------------------------------------------------------------

fn item_type_name(item_type: usize) -> &'static str {
    match item_type {
        roto::ITEM_BRUSH => "Brush",
        roto::ITEM_ERASER => "Eraser",
        roto::ITEM_CLONE => "Clone",
        roto::ITEM_REVEAL => "Reveal",
        roto::ITEM_REVEAL_ERASER => "Reveal Eraser",
        _ => "Shape",
    }
}

fn layer_stack_help(
    layer: &str,
    count: usize,
    order: usize,
    total: usize,
) -> String {
    let position = if order == 0 {
        "frontmost — drawn over every layer below it"
    } else if order + 1 == total {
        "backmost — drawn under every layer above it"
    } else {
        "between the layers above and below it"
    };
    format!(
        "Layer '{layer}' · {count} item{}.\nPosition {} of {total} from the front: {position}.\nUse the Parent menu on a shape row to inherit another shape's transform.\nItems higher in this window composite over items lower down.",
        if count == 1 { "" } else { "s" },
        order + 1
    )
}

fn shape_stack_help(
    shapes: &[RotoShapeData],
    shape: &RotoShapeData,
    index: usize,
    position: usize,
    in_layer: usize,
    order: usize,
    layers: usize,
) -> String {
    let operator = roto::OPERATOR_OPTIONS
        .get(shape.operator)
        .copied()
        .unwrap_or("Over");
    let kind = roto::SHAPE_OPTIONS.get(shape.kind).copied().unwrap_or("Spline");
    let item = item_type_name(shape.item_type);
    let visibility = if shape.visible { "visible" } else { "hidden" };
    let protection = if shape.locked { "locked" } else { "unlocked" };
    let hierarchy = match shape.parent.as_deref() {
        Some(parent) => format!(
            "Parent '{parent}' · depth {} — inherits that shape's transform.",
            roto::shape_depth(shapes, &shape.label)
        ),
        None => "No shape parent — root in this layer.".to_string(),
    };
    format!(
        "{label} — {kind} {item}, item {position} of {in_layer} in layer '{layer}' (layer {order_of} of {layers}, stored item #{stored}).\nOpacity {opacity:.0}% · operator {operator} · {visibility} · {protection}.\n{hierarchy}\nClick to make it the active item for the controls below.",
        label = shape.label,
        layer = shape.layer,
        order_of = order + 1,
        stored = index + 1,
        opacity = shape.opacity * 100.0,
    )
}

/// Three offset cards: the front card takes the accent colour so the stacking
/// direction reads without adding text to an already narrow inspector.
fn paint_stack_icon(ui: &egui::Ui, rect: egui::Rect, front: bool) {
    let side = rect.width().min(rect.height()).max(6.0);
    for i in 0..3 {
        let offset = (2 - i) as f32 * 2.0;
        let card = egui::Rect::from_min_size(
            rect.left_top() + egui::vec2(offset, offset),
            egui::vec2(side - 5.0, side - 5.0),
        );
        let colour = if front && i == 2 {
            theme::ACCENT
        } else {
            theme::TEXT_DIM
        };
        ui.painter().rect_filled(card, 1.0, colour);
    }
}

/// The Layers tab's Items sub-menu. Layers are drawn as stacked cards in a
/// bounded scroll window, front first, so a deep stack cannot push the rest of
/// the inspector off screen. egui shows the scrollbar only when it is needed.
fn show_layer_stack(
    ui: &mut egui::Ui,
    node: &mut Node,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) -> Option<(f32, f32)> {
    let shapes = roto::decode(node);
    if shapes.is_empty() {
        ui.label(
            RichText::new("No shapes yet.")
                .size(theme::scaled(9.5))
                .color(theme::TEXT_FAINT),
        );
        return None;
    }
    let active = roto::active_index(node, shapes.len());
    let mut layer_data = roto::normalise_layers(roto::decode_layers(node), &shapes);
    // Show the stack the way it composites: newest layer is the foreground on
    // top, older layers sit behind it. Rendering still walks stored order.
    // The table order is the authored layer order; reverse it for display.
    layer_data.reverse();
    let layer_rows: Vec<String> = layer_data.iter().map(|layer| layer.name.clone()).collect();

    let mut measured = None;
    egui::Frame::none()
        .fill(theme::BG_DARK)
        .stroke(egui::Stroke::new(1.0_f32, theme::BG_PANEL))
        .inner_margin(egui::Margin::symmetric(4.0, 3.0))
        .show(ui, |ui| {
            let out = egui::ScrollArea::vertical()
                .id_salt(("roto-layer-stack", node.id))
                .max_height(theme::scaled(190.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for (order, layer) in layer_rows.iter().enumerate() {
                        let data_index = roto::layer_index(&layer_data, layer).unwrap_or(order);
                        let count = shapes.iter().filter(|s| s.layer == *layer).count();
                        let help = layer_stack_help(layer, count, order, layer_rows.len());
                        let items: Vec<(usize, &RotoShapeData)> = shapes
                            .iter()
                            .enumerate()
                            .rev()
                            .filter(|(_, shape)| shape.layer == *layer)
                            .collect();
                        // Layers are flat containers now; indentation inside
                        // the row follows each shape's own parent chain.
                        let indent = 5.0;
                        egui::Frame::none()
                            .fill(theme::NODE_BODY)
                            .stroke(egui::Stroke::new(
                                1.0_f32,
                                if order == 0 {
                                    theme::ACCENT_DIM
                                } else {
                                    theme::BG_PANEL
                                },
                            ))
                            .inner_margin(egui::Margin {
                                left: indent,
                                right: 4.0,
                                top: 3.0,
                                bottom: 3.0,
                            })
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    let (rect, icon) = ui.allocate_exact_size(
                                        egui::vec2(14.0, 12.0),
                                        egui::Sense::hover(),
                                    );
                                    paint_stack_icon(ui, rect, order == 0);
                                    icon.on_hover_text(help.clone());
                                    ui.label(
                                        RichText::new(layer)
                                            .size(theme::scaled(theme::PARAM_LABEL))
                                            .strong()
                                            .color(if order == 0 {
                                                theme::ACCENT
                                            } else {
                                                theme::TEXT
                                            }),
                                    )
                                    .on_hover_text(help.clone());
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let badge = if order == 0 {
                                                "FRONT"
                                            } else if order + 1 == layer_rows.len() {
                                                "BACK"
                                            } else {
                                                ""
                                            };
                                            if !badge.is_empty() {
                                                ui.label(
                                                    RichText::new(badge)
                                                        .size(theme::scaled(8.0))
                                                        .color(theme::TEXT_FAINT),
                                                )
                                                .on_hover_text(help.clone());
                                            }
                                            ui.label(
                                                RichText::new(count.to_string())
                                                    .size(theme::scaled(8.5))
                                                    .color(theme::TEXT_DIM),
                                            )
                                            .on_hover_text(format!(
                                                "{count} item{} in '{layer}'",
                                                if count == 1 { "" } else { "s" }
                                            ));

                                            let open = layer_transform_open(ui, node.id, layer);
                                            if ui
                                                .button(if open { "Hide TF" } else { "TF" })
                                                .on_hover_text(
                                                    "Show the container transform applied to every item in this layer.",
                                                )
                                                .clicked()
                                            {
                                                set_layer_transform_open(ui, node.id, layer, !open);
                                            }

                                        },
                                    );
                                });
                                for (position, (index, shape)) in items.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;
                                        let depth = if shape.item_type == roto::ITEM_SHAPE {
                                            roto::shape_depth(&shapes, &shape.label).min(6)
                                        } else {
                                            0
                                        };
                                        if depth > 0 {
                                            ui.add_space(depth as f32 * 9.0);
                                        }
                                        let mut visible = shape.visible;
                                        if ui
                                            .checkbox(&mut visible, "")
                                            .on_hover_text(if visible {
                                                "Visible — included in the resulting matte. Click to hide."
                                            } else {
                                                "Hidden — excluded from the result. Click to show."
                                            })
                                            .changed()
                                        {
                                            update_shape(node, *index, frame, auto_key, changed, |s| {
                                                s.visible = visible
                                            });
                                        }
                                        let mut locked = shape.locked;
                                        if ui
                                            .checkbox(&mut locked, "")
                                            .on_hover_text(if locked {
                                                "Locked — viewer edits are ignored. Click to unlock."
                                            } else {
                                                "Unlocked — points can be dragged in the viewer. Click to protect this item."
                                            })
                                            .changed()
                                        {
                                            update_shape(node, *index, frame, auto_key, changed, |s| {
                                                s.locked = locked
                                            });
                                        }
                                        if matches!(
                                            shape.item_type,
                                            roto::ITEM_BRUSH | roto::ITEM_REVEAL
                                        ) {
                                            let mut used = shape.used;
                                            if ui
                                                .checkbox(&mut used, "")
                                                .on_hover_text("Use — untick to hide this pass; disabled passes cannot be erased")
                                                .changed()
                                            {
                                                roto::set_stroke_used(node, *index, used);
                                                *changed = true;
                                            }
                                        }
                                        let item_help = shape_stack_help(
                                            &shapes,
                                            shape,
                                            *index,
                                            position + 1,
                                            items.len(),
                                            order,
                                            layer_rows.len(),
                                        );
                                        if ui
                                            .selectable_label(*index == active, &shape.label)
                                            .on_hover_text(item_help)
                                            .clicked()
                                        {
                                            roto::activate(node, *index);
                                            *changed = true;
                                        }
                                        let mut operator = shape.operator;
                                        let selected = roto::OPERATOR_OPTIONS
                                            .get(operator)
                                            .copied()
                                            .unwrap_or("Over");
                                        egui::ComboBox::from_id_salt(format!(
                                            "roto-layer-op-{}",
                                            index
                                        ))
                                        .selected_text(selected)
                                        .width(68.0)
                                        .show_ui(ui, |ui| {
                                            for (i, label) in
                                                roto::OPERATOR_OPTIONS.iter().enumerate()
                                            {
                                                if ui.selectable_value(&mut operator, i, *label).clicked()
                                                {
                                                    update_shape(
                                                        node,
                                                        *index,
                                                        frame,
                                                        auto_key,
                                                        changed,
                                                        |s| s.operator = operator,
                                                    );
                                                }
                                            }
                                        })
                                        .response
                                        .on_hover_text(
                                            "How this item combines with items below it",
                                        );
                                        if shape.item_type == roto::ITEM_SHAPE {
                                            let mut selected = shape.parent.clone();
                                            let mut parent_changed = false;
                                            let candidates =
                                                roto::shape_parent_candidates(&shapes, &shape.label);
                                            egui::ComboBox::from_id_salt(format!(
                                                "roto-shape-parent-{}",
                                                index
                                            ))
                                            .selected_text(selected.as_deref().unwrap_or("None"))
                                            .width(theme::scaled(84.0))
                                            .show_ui(ui, |ui| {
                                                if ui
                                                    .selectable_value(&mut selected, None, "None")
                                                    .clicked()
                                                {
                                                    parent_changed = true;
                                                }
                                                for candidate in &candidates {
                                                    let value = Some(candidate.clone());
                                                    if ui
                                                        .selectable_value(
                                                            &mut selected,
                                                            value,
                                                            candidate,
                                                        )
                                                        .clicked()
                                                    {
                                                        parent_changed = true;
                                                    }
                                                }
                                            })
                                            .response
                                            .on_hover_text(
                                                "Parent shape in this layer. Children inherit its transform; blend order stays unchanged.",
                                            );
                                            if parent_changed {
                                                let mut updated = shapes.clone();
                                                if roto::set_shape_parent(
                                                    &mut updated,
                                                    &shape.label,
                                                    selected,
                                                ) {
                                                    write_shapes(
                                                        node,
                                                        &updated,
                                                        frame,
                                                        auto_key,
                                                        changed,
                                                    );
                                                }
                                            }
                                            // RGB tint for this shape, beside the
                                            // parent link that shares its row.
                                            // Alpha is not exposed: the matte is
                                            // authoritative and stays untouched.
                                            let mut tint = egui::Rgba::from_rgba_unmultiplied(
                                                shape.color[0],
                                                shape.color[1],
                                                shape.color[2],
                                                1.0,
                                            );
                                            if egui::color_picker::color_edit_button_rgba(
                                                ui,
                                                &mut tint,
                                                egui::color_picker::Alpha::Opaque,
                                            )
                                            .on_hover_text(
                                                "RGB tint for this shape. Picking a colour switches Components to RGBA; the matte alpha is never changed.",
                                            )
                                            .changed()
                                            {
                                                let c = tint.to_array();
                                                update_shape(
                                                    node,
                                                    *index,
                                                    frame,
                                                    auto_key,
                                                    changed,
                                                    |s| {
                                                        s.color = [
                                                            c[0],
                                                            c[1],
                                                            c[2],
                                                            s.color[3],
                                                        ]
                                                    },
                                                );
                                                enable_rgba_tint(node, frame, auto_key, changed);
                                            }
                                        }
                                    });
                                }
                                if layer_transform_open(ui, node.id, layer) {
                                    ui.separator();
                                    ui.label(
                                        RichText::new("Layer transform")
                                            .size(theme::scaled(8.5))
                                            .color(theme::TEXT_FAINT),
                                    );
                                    let mut dirty = false;

                                    let mut translate = layer_data[data_index].translate;
                                    if vec2_row_unbounded(ui, "Translate", &mut translate) {
                                        layer_data[data_index].translate = translate;
                                        dirty = true;
                                    }

                                    let mut rotate = layer_data[data_index].rotate;
                                    let mut rotate_changed = false;
                                    ui.horizontal(|ui| {
                                        ui.label("Rotate");
                                        rotate_changed |= ui
                                            .add(egui::DragValue::new(&mut rotate).speed(0.5))
                                            .changed();
                                    });
                                    if rotate_changed {
                                        layer_data[data_index].rotate = rotate;
                                        dirty = true;
                                    }

                                    let mut scale = layer_data[data_index].scale;
                                    if vec2_row(ui, "Scale", &mut scale, 8.0) {
                                        layer_data[data_index].scale = scale;
                                        dirty = true;
                                    }

                                    let mut pivot = layer_data[data_index].pivot;
                                    if vec2_row(ui, "Pivot", &mut pivot, 2.0) {
                                        layer_data[data_index].pivot = pivot;
                                        dirty = true;
                                    }

                                    if dirty {
                                        write_layers(
                                            node,
                                            &layer_data,
                                            frame,
                                            auto_key,
                                            changed,
                                        );
                                    }
                                }
                            });
                    }
                });
            measured = Some((out.inner_rect.height(), out.content_size.y));
        });
    measured
}

fn show_tool_tabs(
    ui: &mut egui::Ui,
    node: &mut Node,
    changed: &mut bool,
    frame: i32,
    auto_key: bool,
) {
    let active = tool_tab_index(node.e("paint_tool"));
    // The global text scale makes the default button row shorter than the
    // glyphs, which clips the tab names. Give this row its own taller metrics.
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = theme::scaled(18.0);
        ui.spacing_mut().button_padding = egui::vec2(theme::scaled(3.0), theme::scaled(4.0));
        ui.horizontal(|ui| {
            let labels = ["Layers", "Brush", "Clone", "Reveal"];
            for (i, (tool, label)) in TOOL_TABS.iter().zip(labels.iter()).enumerate() {
                if ui
                    .add(egui::Button::new(*label).selected(active == i))
                    .clicked()
                {
                    choose_paint_tool(node, *tool, frame, auto_key, changed);
                }
            }
        });
    });
}

fn show_paint_toolbar(
    ui: &mut egui::Ui,
    node: &mut Node,
    fmt: &Format,
    changed: &mut bool,
    frame: i32,
    auto_key: bool,
) {
    let tool = node.e("paint_tool");
    if matches!(
        tool,
        roto::ITEM_BRUSH
            | roto::ITEM_ERASER
            | roto::ITEM_REVEAL
            | roto::ITEM_REVEAL_ERASER
    ) {
        show_brush_controls(ui, node, changed, frame, auto_key);
    }
    if matches!(tool, roto::ITEM_CLONE | roto::ITEM_REVEAL) {
        show_clone_defaults(ui, node, fmt, changed, frame, auto_key);
    }
    if matches!(
        tool,
        roto::ITEM_CLONE | roto::ITEM_REVEAL | roto::ITEM_REVEAL_ERASER
    ) && node.inputs.first().copied().flatten().is_none()
    {
        ui.label(
            RichText::new("Source input is not connected.")
                .size(theme::scaled(9.5))
                .color(egui::Color32::from_rgb(232, 190, 64)),
        );
    }
    if tool == 0 {
        show_planar_track(ui, node, changed, frame, auto_key);
    }
}

fn show_paint_item(
    ui: &mut egui::Ui,
    node: &mut Node,
    fmt: &Format,
    shape: &RotoShapeData,
    changed: &mut bool,
    frame: i32,
    auto_key: bool,
) {
    egui::Grid::new(("roto-paint-item", node.id))
        .num_columns(2)
        .spacing([8.0, 3.0])
        .min_col_width(72.0)
        .show(ui, |ui| {
            let mut label = shape.label.clone();
            ui.label("Label");
            if ui.text_edit_singleline(&mut label).changed() {
                update_active(node, frame, auto_key, changed, |s| s.label = label.clone());
            }
            ui.end_row();

            let mut layer = shape.layer.clone();
            ui.label("Layer");
            if ui.text_edit_singleline(&mut layer).changed() {
                update_active(node, frame, auto_key, changed, |s| s.layer = layer.clone());
            }
            ui.end_row();

            ui.label("Samples");
            ui.label(format!("{}", shape.stroke.len()));
            ui.end_row();

            let mut opacity = shape.opacity;
            ui.label("Opacity");
            if ui.add(egui::Slider::new(&mut opacity, 0.0..=1.0)).changed() {
                update_active(node, frame, auto_key, changed, |s| s.opacity = opacity);
            }
            ui.end_row();

            let mut color = egui::Rgba::from_rgba_unmultiplied(
                shape.color[0],
                shape.color[1],
                shape.color[2],
                1.0,
            );
            ui.label("Colour");
            if egui::color_picker::color_edit_button_rgba(
                ui,
                &mut color,
                egui::color_picker::Alpha::Opaque,
            )
            .on_hover_text("RGB tint only. Picking a colour switches Components to RGBA; the matte alpha is unchanged")
            .changed()
            {
                let c = color.to_array();
                update_active(node, frame, auto_key, changed, |s| {
                    s.color = [c[0], c[1], c[2], s.color[3]]
                });
                enable_rgba_tint(node, frame, auto_key, changed);
            }
            ui.end_row();

            let mut operator = shape.operator;
            if enum_row(
                ui,
                "Operator",
                &mut operator,
                &[0, 1, 2, 3, 4, 5, 6],
                roto::OPERATOR_OPTIONS,
            ) {
                update_active(node, frame, auto_key, changed, |s| s.operator = operator);
            }
            ui.end_row();

            if matches!(shape.item_type, roto::ITEM_CLONE | roto::ITEM_REVEAL) {
                show_clone_controls(ui, node, shape, fmt, frame, auto_key, changed);
            }

            let mut lifetime = shape.lifetime;
            if enum_row(ui, "Lifetime", &mut lifetime, &[0, 1, 2, 3, 4], roto::LIFETIME_OPTIONS) {
                update_active(node, frame, auto_key, changed, |s| s.lifetime = lifetime);
            }
            ui.end_row();

            let mut lifetime_frame = shape.lifetime_frame;
            ui.label("Frame");
            if ui.add(egui::DragValue::new(&mut lifetime_frame).speed(1)).changed() {
                update_active(node, frame, auto_key, changed, |s| s.lifetime_frame = lifetime_frame);
            }
            ui.end_row();

            ui.label("Clear");
            if ui.button("Clear Stroke").clicked() {
                update_active(node, frame, auto_key, changed, |s| s.stroke.clear());
            }
            ui.end_row();
        });
}

/// First row of the Roto inspector. Project keeps the historical behaviour,
/// Input follows the connected Source plate, and Custom uses Width/Height.
fn show_output_format_row(ui: &mut egui::Ui, node: &mut Node, changed: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new("Format").size(theme::scaled(9.5)));
        let current = node
            .e("output_format")
            .min(roto::OUTPUT_FORMAT_OPTIONS.len() - 1);
        let mut selected = current;
        egui::ComboBox::from_id_salt(("roto-output-format", node.id))
            .selected_text(roto::OUTPUT_FORMAT_OPTIONS[current])
            .show_ui(ui, |ui| {
                for (index, label) in roto::OUTPUT_FORMAT_OPTIONS.iter().enumerate() {
                    ui.selectable_value(&mut selected, index, *label);
                }
            });
        if selected != current {
            node.param_mut("output_format").unwrap().value = Value::Enum(selected);
            *changed = true;
        }
        if selected == roto::OUTPUT_FORMAT_CUSTOM {
            let mut width = node.i("output_width").clamp(1, 16384);
            let mut height = node.i("output_height").clamp(1, 16384);
            ui.label(RichText::new("W").size(theme::scaled(9.0)));
            if ui
                .add(
                    egui::DragValue::new(&mut width)
                        .speed(1.0)
                        .range(1..=16384),
                )
                .changed()
            {
                node.param_mut("output_width").unwrap().value = Value::Int(width);
                *changed = true;
            }
            ui.label(RichText::new("H").size(theme::scaled(9.0)));
            if ui
                .add(
                    egui::DragValue::new(&mut height)
                        .speed(1.0)
                        .range(1..=16384),
                )
                .changed()
            {
                node.param_mut("output_height").unwrap().value = Value::Int(height);
                *changed = true;
            }
        }
        ui.label(
            RichText::new(match selected {
                roto::OUTPUT_FORMAT_INPUT => "matches the connected Source clip",
                roto::OUTPUT_FORMAT_CUSTOM => "source is fitted to these dimensions",
                _ => "uses the project format",
            })
            .size(theme::scaled(8.5))
            .color(theme::TEXT_FAINT),
        );
    });
}

/// Natron-style Roto inspector: the only mask editor now, with item tree,
/// layer grouping, drawable tools and per-shape shape/transform controls.
pub fn show(
    ui: &mut egui::Ui,
    node: &mut Node,
    fmt: &Format,
    changed: &mut bool,
    frame: i32,
    auto_key: bool,
) {
    show_output_format_row(ui, node, changed);
    ui.separator();
    show_tool_tabs(ui, node, changed, frame, auto_key);
    let tab = tool_tab_index(node.e("paint_tool"));
    ui.separator();

    if tab == 0 {
        if roto_drawer_header(ui, node.id, "Items") {
            show_layer_stack(ui, node, frame, auto_key, changed);
            ui.horizontal(|ui| {
                if ui
                    .button("+ Bezier")
                    .on_hover_text("Add an empty Bezier spline to the active layer. Drag its points in the viewer to draw a matte.")
                    .clicked()
                {
                    roto::add_empty_spline(node, "Bezier");
                    *changed = true;
                }
                if ui
                    .button("+ Rect")
                    .on_hover_text("Add a rectangle shape to the active layer.")
                    .clicked()
                {
                    roto::add_shape(node, 1, "Rectangle");
                    *changed = true;
                }
                if ui
                    .button("+ Ellipse")
                    .on_hover_text("Add an ellipse shape to the active layer.")
                    .clicked()
                {
                    roto::add_shape(node, 2, "Ellipse");
                    *changed = true;
                }
            });
            ui.horizontal(|ui| {
                if ui
                    .button("+ Layer")
                    .on_hover_text("Start a new layer and move the active item into it. Layers stack front to back in the Items window.")
                    .clicked()
                {
                    let layer = format!("Layer {}", {
                        let layers = roto::decode(node);
                        layers
                            .iter()
                            .filter(|s| s.layer.starts_with("Layer "))
                            .count()
                            + 1
                    });
                    update_active(node, frame, auto_key, changed, |s| s.layer = layer);
                    roto::add_empty_spline(node, "Bezier");
                    *changed = true;
                }
                if ui
                    .button("Duplicate")
                    .on_hover_text("Copy the active item into the same layer, including its points and transform.")
                    .clicked()
                {
                    roto::duplicate_active(node);
                    *changed = true;
                }
                if ui
                    .button("Remove")
                    .on_hover_text("Delete the active item. Its layer disappears when its last item is removed.")
                    .clicked()
                {
                    roto::remove_active(node);
                    *changed = true;
                }
            });
        }
        if roto_drawer_header(ui, node.id, "Planar Track") {
            show_planar_track(ui, node, changed, frame, auto_key);
        }
    } else {
        let section = match tab {
            1 => "Brush",
            2 => "Clone",
            3 => "Reveal",
            _ => "Paint",
        };
        if roto_drawer_header(ui, node.id, section) {
            show_paint_toolbar(ui, node, fmt, changed, frame, auto_key);
        }
    }
    let shapes = roto::decode(node);
    let active = roto::active_index(node, shapes.len());
    let Some(shape) = shapes.get(active).cloned() else { return };
    if roto_drawer_header(ui, node.id, "Active Item") {
        ui.label(
            RichText::new(format!("ACTIVE  ·  {}", shape.label))
                .size(theme::scaled(9.0))
                .color(theme::TEXT_FAINT)
                .strong(),
        );
        if shape.item_type != roto::ITEM_SHAPE && shape.item_type != roto::ITEM_CLONE {
            show_paint_item(ui, node, fmt, &shape, changed, frame, auto_key);
        } else {
        egui::Grid::new(("roto-active", node.id))
            .num_columns(2)
            .spacing([8.0, 3.0])
            .min_col_width(72.0)
            .show(ui, |ui| {
                let mut label = shape.label.clone();
                ui.label("Label");
                if ui.text_edit_singleline(&mut label).changed() {
                    update_active(node, frame, auto_key, changed, |s| s.label = label.clone());
                }
                ui.end_row();

                let mut layer = shape.layer.clone();
                ui.label("Layer");
                if ui.text_edit_singleline(&mut layer).changed() {
                    update_active(node, frame, auto_key, changed, |s| s.layer = layer.clone());
                }
                ui.end_row();

                let mut kind = shape.kind;
                if enum_row(ui, "Shape", &mut kind, &[0, 1, 2], roto::SHAPE_OPTIONS) {
                    update_active(node, frame, auto_key, changed, |s| {
                        s.kind = kind;
                        s.points = roto::default_points(kind);
                    });
                }
                ui.end_row();

                let mut feather_enabled = node.b(roto::FEATHER_ENABLED_PARAM);
                ui.label("Feather");
                if ui.checkbox(&mut feather_enabled, "Enable").changed() {
                    edit_value(
                        node,
                        roto::FEATHER_ENABLED_PARAM,
                        frame,
                        auto_key,
                        Value::Bool(feather_enabled),
                        changed,
                    );
                    // Switching on a hard-edged shape should make the feature
                    // visible immediately, but never discard a width the artist
                    // had already stored.
                    if feather_enabled
                        && shape.feather <= 0.0
                        && shape.points.iter().all(|p| p.falloff <= 0.0)
                    {
                        update_active(node, frame, auto_key, changed, |s| {
                            s.feather = roto::DEFAULT_FEATHER
                        });
                    }
                }
                ui.end_row();

                // Show the value the renderer actually uses. The old fallback
                // displayed DEFAULT_FEATHER for a stored width of 0, so the slider
                // only committed after the artist first changed it to another
                // value and back. Enabling feather persists the default above;
                // from then on the stored value is the single source of truth.
                let mut feather = shape.feather;
                ui.label("Width");
                if ui
                    .add_enabled(
                        feather_enabled,
                        egui::Slider::new(&mut feather, 0.0..=200.0),
                    )
                    .changed()
                {
                    update_active(node, frame, auto_key, changed, |s| s.feather = feather);
                }
                ui.end_row();

                let mut falloff = shape.falloff;
                if enum_row(
                    ui,
                    "Fall-off",
                    &mut falloff,
                    &[0, 1, 2, 3, 4],
                    roto::FALLOFF_OPTIONS,
                ) {
                    update_active(node, frame, auto_key, changed, |s| s.falloff = falloff);
                }
                ui.end_row();

                if shape.item_type == roto::ITEM_CLONE {
                    show_clone_controls(ui, node, &shape, fmt, frame, auto_key, changed);
                }

                let mut opacity = shape.opacity;
                ui.label("Opacity");
                if ui
                    .add(egui::Slider::new(&mut opacity, 0.0..=1.0))
                    .changed()
                {
                    update_active(node, frame, auto_key, changed, |s| s.opacity = opacity);
                }
                ui.end_row();

                let mut color = egui::Rgba::from_rgba_unmultiplied(
                    shape.color[0],
                    shape.color[1],
                    shape.color[2],
                    1.0,
                );
                ui.label("Colour");
                if egui::color_picker::color_edit_button_rgba(
                    ui,
                    &mut color,
                    egui::color_picker::Alpha::Opaque,
                )
                .on_hover_text("RGB tint only; the shape's matte alpha is unchanged")
                .changed()
                {
                    let c = color.to_array();
                    update_active(node, frame, auto_key, changed, |s| {
                        s.color = [c[0], c[1], c[2], s.color[3]]
                    });
                }
                ui.end_row();

                let mut operator = shape.operator;
                if enum_row(
                    ui,
                    "Operator",
                    &mut operator,
                    &[0, 1, 2, 3, 4, 5, 6],
                    roto::OPERATOR_OPTIONS,
                ) {
                    update_active(node, frame, auto_key, changed, |s| s.operator = operator);
                }
                ui.end_row();

                let mut lifetime = shape.lifetime;
                if enum_row(
                    ui,
                    "Lifetime",
                    &mut lifetime,
                    &[0, 1, 2, 3, 4],
                    roto::LIFETIME_OPTIONS,
                ) {
                    update_active(node, frame, auto_key, changed, |s| s.lifetime = lifetime);
                }
                ui.end_row();

                let mut lifetime_frame = shape.lifetime_frame;
                ui.label("Frame");
                if ui.add(egui::DragValue::new(&mut lifetime_frame).speed(1)).changed() {
                    update_active(node, frame, auto_key, changed, |s| {
                        s.lifetime_frame = lifetime_frame
                    });
                }
                ui.end_row();

                let mut invert = shape.invert;
                ui.label("Invert");
                if ui.checkbox(&mut invert, "").changed() {
                    update_active(node, frame, auto_key, changed, |s| s.invert = invert);
                }
                ui.end_row();
            });

    }

    if roto_drawer_header(ui, node.id, "Transform") {
        egui::Grid::new(("roto-transform", node.id))
            .num_columns(2)
            .spacing([8.0, 3.0])
            .min_col_width(72.0)
            .show(ui, |ui| {
                let mut translate = shape.translate;
                if vec2_row_unbounded(ui, "Translate", &mut translate) {
                    update_active(node, frame, auto_key, changed, |s| s.translate = translate);
                }
                ui.end_row();

                let mut rotate = shape.rotate;
                ui.label("Rotate");
                if ui
                    .add(egui::DragValue::new(&mut rotate).speed(0.5).range(-720.0..=720.0))
                    .changed()
                {
                    update_active(node, frame, auto_key, changed, |s| s.rotate = rotate);
                }
                ui.end_row();

                let mut scale = shape.scale;
                if vec2_row(ui, "Scale", &mut scale, 8.0) {
                    update_active(node, frame, auto_key, changed, |s| s.scale = scale);
                }
                ui.end_row();

                let mut pivot = shape.pivot;
                if vec2_row(ui, "Pivot", &mut pivot, 2.0) {
                    update_active(node, frame, auto_key, changed, |s| s.pivot = pivot);
                }
                ui.end_row();

                if ui.button("Reset Transform").clicked() {
                    update_active(node, frame, auto_key, changed, |s| {
                        s.translate = [0.0, 0.0];
                        s.rotate = 0.0;
                        s.scale = [1.0, 1.0];
                        s.pivot = [0.5, 0.5];
                    });
                }
                ui.end_row();
            });
        }

    }

    if roto_drawer_header(ui, node.id, "Output & Motion Blur") {
        egui::Grid::new(("roto-output", node.id))
            .num_columns(2)
            .spacing([8.0, 3.0])
            .min_col_width(72.0)
            .show(ui, |ui| {
                let mut components = node.e("output_components");
                if enum_row(
                    ui,
                    "Components",
                    &mut components,
                    &[0, 1],
                    roto::OUTPUT_COMPONENTS_OPTIONS,
                ) {
                    edit_value(
                        node,
                        "output_components",
                        frame,
                        auto_key,
                        Value::Enum(components),
                        changed,
                    );
                }
                ui.end_row();

                let mut mix = node.f("mix");
                ui.label("Mix");
                if ui.add(egui::Slider::new(&mut mix, 0.0..=1.0)).changed() {
                    edit_value(node, "mix", frame, auto_key, Value::Float(mix), changed);
                }
                ui.end_row();

                let mut samples = node.i("motion_blur_samples");
                ui.label("Motion Blur");
                if ui.add(egui::DragValue::new(&mut samples).speed(1).range(1..=16)).changed() {
                    edit_value(
                        node,
                        "motion_blur_samples",
                        frame,
                        auto_key,
                        Value::Int(samples),
                        changed,
                    );
                }
                ui.end_row();

                let mut shutter = node.f("motion_blur_shutter");
                ui.label("Shutter");
                if ui.add(egui::Slider::new(&mut shutter, 0.0..=2.0)).changed() {
                    edit_value(
                        node,
                        "motion_blur_shutter",
                        frame,
                        auto_key,
                        Value::Float(shutter),
                        changed,
                    );
                }
                ui.end_row();

                let mut offset = node.f("motion_blur_offset");
                ui.label("Shutter Offset");
                if ui.add(egui::DragValue::new(&mut offset).speed(0.05).range(-1.0..=1.0)).changed() {
                    edit_value(
                        node,
                        "motion_blur_offset",
                        frame,
                        auto_key,
                        Value::Float(offset),
                        changed,
                    );
                }
                ui.end_row();

                let mut overlay = egui::Rgba::from_rgba_unmultiplied(
                    node.param("overlay_color")
                        .map(|p| p.value.as_color())
                        .unwrap_or([0.35, 0.8, 1.0, 1.0])[0],
                    node.param("overlay_color")
                        .map(|p| p.value.as_color())
                        .unwrap_or([0.35, 0.8, 1.0, 1.0])[1],
                    node.param("overlay_color")
                        .map(|p| p.value.as_color())
                        .unwrap_or([0.35, 0.8, 1.0, 1.0])[2],
                    1.0,
                );
                ui.label("Overlay");
                if egui::color_picker::color_edit_button_rgba(
                    ui,
                    &mut overlay,
                    egui::color_picker::Alpha::Opaque,
                )
                .changed()
                {
                    let c = overlay.to_array();
                    edit_value(
                        node,
                        "overlay_color",
                        frame,
                        auto_key,
                        Value::Color([c[0], c[1], c[2], 1.0]),
                        changed,
                    );
                }
                ui.end_row();
            });
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NodeKind;

    #[test]
    fn roto_inspector_can_be_drawn_without_editing() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        theme::install(&ctx);
        let mut node = Node::new(7, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        let fmt = Format { width: 2160, height: 3840, ..Default::default() };
        let mut changed = false;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show(ui, &mut node, &fmt, &mut changed, 1, false);
            });
        });
        assert!(!changed, "drawing must not edit the node");
    }

    #[test]
    fn picking_a_roto_tint_enables_rgba_output() {
        let mut node = Node::new(9, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        assert_eq!(node.e("output_components"), 0);
        let mut changed = false;
        enable_rgba_tint(&mut node, 1, false, &mut changed);
        assert_eq!(node.e("output_components"), 1);
        assert!(changed, "swatch edit must invalidate the viewer");
    }

    #[test]
    fn roto_inspector_draws_paint_items_without_editing() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        theme::install(&ctx);
        let mut node = Node::new(8, NodeKind::Roto, "RotoPaint1".into(), [0.0, 0.0]);
        roto::set_paint_tool(&mut node, roto::ITEM_BRUSH);
        node.set_f("brush_size", 18.0);
        roto::append_paint_stamp(&mut node, [0.4, 0.4], [64, 64], 1, false);
        let fmt = Format { width: 2160, height: 3840, ..Default::default() };
        let mut changed = false;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show(ui, &mut node, &fmt, &mut changed, 1, false);
            });
        });
        assert!(!changed, "drawing paint controls must not edit the node");
    }

    #[test]
    fn node_clone_knobs_drive_the_active_clone_item() {
        let mut node = Node::new(9, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        roto::add_paint_item(&mut node, roto::ITEM_CLONE);
        let mut changed = false;
        edit_value(
            &mut node,
            "clone_translate",
            1,
            false,
            Value::Vec2([4.0, 5.0]),
            &mut changed,
        );
        edit_value(
            &mut node,
            "clone_rotate",
            1,
            false,
            Value::Float(30.0),
            &mut changed,
        );
        edit_value(
            &mut node,
            "clone_scale",
            1,
            false,
            Value::Vec2([2.0, 3.0]),
            &mut changed,
        );
        sync_node_clone_to_active(&mut node, 1, false, &mut changed);

        let shapes = roto::decode(&node);
        let index = roto::active_index(&node, shapes.len());
        let item = &shapes[index];
        assert_eq!(item.clone_translate, [4.0, 5.0]);
        assert_eq!(item.clone_rotate, 30.0);
        assert_eq!(item.clone_scale, [2.0, 3.0]);
    }

    #[test]
    fn active_clone_knobs_mirror_back_to_the_node() {
        let mut node = Node::new(10, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        roto::add_paint_item(&mut node, roto::ITEM_CLONE);
        let mut changed = false;
        update_active(&mut node, 1, false, &mut changed, |item| {
            item.clone_translate = [4.0, 5.0];
            item.clone_rotate = 30.0;
            item.clone_scale = [2.0, 3.0];
        });

        assert_eq!(node.v2("clone_translate"), [4.0, 5.0]);
        assert_eq!(node.f("clone_rotate"), 30.0);
        assert_eq!(node.v2("clone_scale"), [2.0, 3.0]);
    }

    #[test]
    fn erasers_live_inside_their_parent_tabs() {
        assert_eq!(tool_tab_index(roto::ITEM_SHAPE), 0);
        assert_eq!(tool_tab_index(roto::ITEM_BRUSH), 1);
        assert_eq!(tool_tab_index(roto::ITEM_ERASER), 1);
        assert_eq!(tool_tab_index(roto::ITEM_CLONE), 2);
        assert_eq!(tool_tab_index(roto::ITEM_REVEAL), 3);
        assert_eq!(tool_tab_index(roto::ITEM_REVEAL_ERASER), 3);
        assert_eq!(tool_tab_index(99), 1);
    }

    #[test]
    fn roto_inspector_draws_clone_tab_without_editing() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        theme::install(&ctx);
        let mut node = Node::new(11, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        node.param_mut("paint_tool").unwrap().value = Value::Enum(roto::ITEM_CLONE);
        let fmt = Format { width: 2160, height: 3840, ..Default::default() };
        let mut changed = false;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show(ui, &mut node, &fmt, &mut changed, 1, false);
            });
        });
        assert!(!changed, "drawing the Clone tab must not edit the node");
    }

    #[test]
    fn roto_edit_marks_viewer_dirty_without_auto_key() {
        let mut node = Node::new(12, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        let mut changed = false;
        edit_value(
            &mut node,
            "clone_translate",
            1,
            false,
            Value::Vec2([80.0 / 2160.0, 50.0 / 3840.0]),
            &mut changed,
        );
        assert!(changed, "a Roto value edit must rebuild the viewer");
        assert_eq!(node.v2("clone_translate"), [80.0 / 2160.0, 50.0 / 3840.0]);
    }

    #[test]
    fn clone_pixel_helpers_round_trip() {
        let fmt = Format { width: 2160, height: 3840, ..Default::default() };
        let pixels = [540.0_f32, 960.0];
        let normalized = clone_from_pixels(pixels, &fmt);
        assert_eq!(normalized, [0.25, 0.25]);
        let back = clone_to_pixels(normalized, &fmt);
        assert!((back[0] - pixels[0]).abs() < 0.001);
        assert!((back[1] - pixels[1]).abs() < 0.001);
    }

    #[test]
    fn roto_drawer_state_is_per_node_and_per_section() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        theme::install(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!(roto_drawer_open(ui, 1, "Items"));
                assert!(roto_drawer_open(ui, 1, "Transform"));
                assert!(!roto_drawer_open(ui, 1, "Planar Track"));
                set_roto_drawer_open(ui, 1, "Items", false);
                assert!(!roto_drawer_open(ui, 1, "Items"));
                assert!(roto_drawer_open(ui, 2, "Items"), "another node keeps its fold");
                assert!(roto_drawer_open(ui, 1, "Transform"), "another section keeps its fold");
                assert!(roto_drawer_help("Items").contains("front item first"));
            });
        });
    }

    #[test]
    fn layer_help_names_the_front_and_back_of_the_stack() {
        let front = layer_stack_help("Foreground", 3, 0, 4);
        let back = layer_stack_help("Background", 1, 3, 4);
        assert!(front.contains("Foreground") && front.contains("3 items"));
        assert!(front.contains("1 of 4") && front.contains("frontmost"));
        assert!(back.contains("1 item") && back.contains("4 of 4") && back.contains("backmost"));
        assert!(front.contains("Parent menu on a shape row"));
    }

    #[test]
    fn item_help_names_the_shape_parent_and_depth() {
        let parent = RotoShapeData { label: "Parent".into(), ..RotoShapeData::default() };
        let child = RotoShapeData {
            label: "Child".into(),
            parent: Some("Parent".into()),
            ..RotoShapeData::default()
        };
        let shapes = vec![parent, child];
        let help = shape_stack_help(&shapes, &shapes[1], 1, 2, 2, 0, 1);
        assert!(help.contains("Parent 'Parent'"));
        assert!(help.contains("depth 1"));
        assert!(help.contains("inherits that shape's transform"));
    }

    #[test]
    fn item_help_carries_the_stacking_and_flag_details() {
        let mut shape = RotoShapeData::default();
        shape.label = "Keyed matte".into();
        shape.layer = "Foreground".into();
        shape.opacity = 0.25;
        shape.visible = false;
        shape.locked = true;
        shape.item_type = roto::ITEM_BRUSH;
        shape.operator = 1;
        let shapes = vec![shape.clone()];
        let help = shape_stack_help(&shapes, &shape, 6, 2, 3, 0, 4);
        assert!(help.contains("Brush") && help.contains("Keyed matte"));
        assert!(help.contains("item 2 of 3") && help.contains("layer 1 of 4"));
        assert!(help.contains("stored item #7"));
        assert!(help.contains("25%") && help.contains("hidden") && help.contains("locked"));
        assert!(help.contains(roto::OPERATOR_OPTIONS[1]));
    }

    #[test]
    fn a_deep_layer_stack_stays_inside_its_scroll_window() {
        let mut node = Node::new(13, NodeKind::Roto, "Roto1".into(), [0.0, 0.0]);
        let mut changed = false;
        for layer in 0..12 {
            for item in 0..2 {
                roto::add_empty_spline(&mut node, "Bezier");
                update_active(&mut node, 1, false, &mut changed, |shape| {
                    shape.layer = format!("Layer {layer:02}");
                    shape.label = format!("Item {item}");
                });
            }
        }
        changed = false;
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        theme::install(&ctx);
        let mut measured = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_max_width(260.0);
                measured = show_layer_stack(ui, &mut node, 1, false, &mut changed);
            });
        });
        assert_eq!(roto::decode(&node).len(), 24, "drawing must not add shapes");
        assert!(!changed, "drawing the stack must not edit the node");
        let (visible, content) = measured.expect("a populated stack reports its geometry");
        assert!(
            content > visible,
            "24 items must need scrolling: {content} inside {visible}"
        );
        assert!(
            visible <= theme::scaled(190.0) + 1.0,
            "the window must stay bounded: {visible}"
        );
    }
}
