//! Inspector editor for the Natron-style Color Lookup curves.
//!
//! Curves live in the node as JSON text parameters so they survive project
//! reloads and can be scripted like any other parameter. This module owns the
//! interactive plot: channel list, draggable points, source/target readouts and
//! the copy/reset actions around it.

use egui::{Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};

use crate::engine::color_lookup::{Curve, CurveInterp, CurvePoint, CURVE_KEYS, CURVE_LABELS};
use crate::model::{Node, Value};
use crate::ui::theme;

const PLOT_H: f32 = 218.0;
const LIST_W: f32 = 78.0;
/// Larger than the drawn point so a nearby press starts a drag instead of
/// dropping a new point or missing the click entirely.
const POINT_HIT: f32 = 12.0;
/// Breathing room between the ramp plot and the panel border.
const PLOT_MARGIN: f32 = 10.0;

/// Lightweight transient editor state, stored in egui's id map per node.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct EditorState {
    active: usize,
    drag: Option<usize>,
    selected: Option<usize>,
}

fn state_id(node_id: u64) -> egui::Id {
    egui::Id::new(("color_lookup_editor", node_id))
}

fn load_state(ctx: &egui::Context, node_id: u64) -> EditorState {
    ctx.data(|data| data.get_temp::<EditorState>(state_id(node_id)))
        .unwrap_or_default()
}

fn save_state(ctx: &egui::Context, node_id: u64, state: EditorState) {
    ctx.data_mut(|data| data.insert_temp(state_id(node_id), state));
}

fn curve_color(index: usize, active: bool) -> Color32 {
    let (r, g, b) = match index {
        0 => (226, 226, 226),
        1 => (232, 82, 72),
        2 => (94, 206, 94),
        3 => (88, 138, 236),
        _ => (176, 176, 176),
    };
    let a = if active { 235 } else { 110 };
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn set_value(
    node: &mut Node,
    key: &str,
    next: Value,
    changed: &mut bool,
    frame: i32,
    auto_key: bool,
) {
    if let Some(p) = node.param_mut(key) {
        if p.value != next {
            let before = p.value.clone();
            p.value = next;
            *changed = true;
            let _ = crate::ui::params::auto_key_edit(p, frame, auto_key, &before);
        }
    }
}

fn set_bool(node: &mut Node, key: &str, value: bool, changed: &mut bool, frame: i32, auto_key: bool) {
    set_value(node, key, Value::Bool(value), changed, frame, auto_key);
}

fn set_float(node: &mut Node, key: &str, value: f32, changed: &mut bool, frame: i32, auto_key: bool) {
    set_value(node, key, Value::Float(value), changed, frame, auto_key);
}

fn set_enum(node: &mut Node, key: &str, value: usize, changed: &mut bool, frame: i32, auto_key: bool) {
    set_value(node, key, Value::Enum(value), changed, frame, auto_key);
}

fn read_curves(node: &Node) -> [Curve; 5] {
    std::array::from_fn(|i| Curve::from_json(&node.t(CURVE_KEYS[i])))
}

fn write_curves(node: &mut Node, curves: &[Curve; 5], changed: &mut bool, frame: i32, auto_key: bool) {
    for (key, curve) in CURVE_KEYS.iter().zip(curves.iter()) {
        set_value(
            node,
            key,
            Value::Text(curve.to_json()),
            changed,
            frame,
            auto_key,
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CopyTarget {
    Master,
    Rgb,
    Rgba,
    Alpha,
}

fn copy_curve(curves: &mut [Curve; 5], active: usize, target: CopyTarget) {
    let source = curves[active].clone();
    match target {
        CopyTarget::Master => curves[0] = source,
        CopyTarget::Rgb => {
            curves[1] = source.clone();
            curves[2] = source.clone();
            curves[3] = source;
        }
        CopyTarget::Rgba => {
            for curve in curves.iter_mut().skip(1) {
                *curve = source.clone();
            }
        }
        CopyTarget::Alpha => curves[4] = source,
    }
}

/// Insert a point and keep the curve endpoints pinned to 0 and 1.
fn add_point(curve: &mut Curve, x: f32, y: f32) -> usize {
    let mut points = curve.points().to_vec();
    points.push(CurvePoint::new(x, y));
    *curve = Curve::from_points(points);
    let x = x.clamp(0.0, 1.0);
    curve
        .points()
        .iter()
        .enumerate()
        .min_by(|a, b| {
            (a.1 .0 - x)
                .abs()
                .total_cmp(&(b.1 .0 - x).abs())
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

fn nearest_point(curve: &Curve, plot: Rect, pointer: Pos2) -> Option<usize> {
    let mut best = None;
    for (i, point) in curve.points().iter().enumerate() {
        let pos = curve_pos(*point, plot);
        let d = pos.distance(pointer);
        if d <= POINT_HIT && best.map(|(_, bd)| d < bd).unwrap_or(true) {
            best = Some((i, d));
        }
    }
    best.map(|(i, _)| i)
}

fn curve_pos(point: CurvePoint, plot: Rect) -> Pos2 {
    Pos2::new(
        plot.left() + point.0 * plot.width(),
        plot.bottom() - point.1 * plot.height(),
    )
}

fn pointer_value(pos: Pos2, plot: Rect) -> (f32, f32) {
    (
        ((pos.x - plot.left()) / plot.width()).clamp(0.0, 1.0),
        ((plot.bottom() - pos.y) / plot.height()).clamp(0.0, 1.0),
    )
}

fn draw_channel_list(
    ui: &mut egui::Ui,
    rect: Rect,
    active: usize,
    node_id: u64,
) -> usize {
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, theme::BG_DARK);
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, theme::TEXT_FAINT));
    let row_h = rect.height() / CURVE_LABELS.len() as f32;
    let mut selected = active;
    for (i, label) in CURVE_LABELS.iter().enumerate() {
        let row = Rect::from_min_max(
            Pos2::new(rect.left(), rect.top() + i as f32 * row_h),
            Pos2::new(rect.right(), rect.top() + (i + 1) as f32 * row_h),
        );
        let is_active = i == active;
        if is_active {
            painter.rect_filled(row, 0.0, Color32::from_rgb(196, 104, 24));
        }
        painter.text(
            Pos2::new(row.left() + 8.0, row.center().y),
            egui::Align2::LEFT_CENTER,
            *label,
            FontId::proportional(theme::scaled(10.0)),
            if is_active {
                Color32::WHITE
            } else {
                theme::TEXT
            },
        );
        let resp = ui.interact(row, ui.id().with(("clut-channel", node_id, i)), Sense::click());
        if resp.clicked() {
            selected = i;
        }
    }
    selected
}

fn draw_plot_background(
    painter: &egui::Painter,
    plot: Rect,
    curves: &[Curve; 5],
    enabled: [bool; 5],
    display: usize,
) {
    painter.rect_filled(plot, 0.0, theme::BG_VIEWER);
    let columns = 180usize;
    for i in 0..columns {
        let x0 = plot.left() + plot.width() * i as f32 / columns as f32;
        let x1 = plot.left() + plot.width() * (i + 1) as f32 / columns as f32;
        let t = i as f32 / columns as f32;
        let sample = |i: usize| -> f32 {
            if enabled[i] {
                curves[i].eval(t)
            } else {
                t
            }
        };
        let col = match display {
            1 => {
                let third = plot.height() / 3.0;
                let y = plot.top() + i as f32 / columns as f32 * plot.height();
                if y < plot.top() + third {
                    Color32::from_rgba_unmultiplied(220, 40, 40, 80)
                } else if y < plot.top() + third * 2.0 {
                    Color32::from_rgba_unmultiplied(40, 220, 40, 80)
                } else {
                    Color32::from_rgba_unmultiplied(40, 80, 220, 80)
                }
            }
            2 => {
                let v = (sample(0) * 0.2126 + sample(1) * 0.7152 + sample(2) * 0.0722)
                    .mul_add(255.0, 0.0) as u8;
                Color32::from_rgba_unmultiplied(v, v, v, 90)
            }
            _ => {
                let r = (sample(1) * 255.0) as u8;
                let g = (sample(2) * 255.0) as u8;
                let b = (sample(3) * 255.0) as u8;
                Color32::from_rgba_unmultiplied(r, g, b, 74)
            }
        };
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(x0, plot.top()), Pos2::new(x1, plot.bottom())),
            0.0,
            col,
        );
    }

    let grid = Color32::from_rgba_unmultiplied(90, 210, 90, 58);
    let axis = Color32::from_rgba_unmultiplied(110, 230, 110, 130);
    for i in 0..=10 {
        let t = i as f32 / 10.0;
        let x = plot.left() + plot.width() * t;
        let y = plot.bottom() - plot.height() * t;
        let stroke = Stroke::new(1.0_f32, if i == 0 || i == 10 { axis } else { grid });
        painter.line_segment([Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())], stroke);
        painter.line_segment([Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)], stroke);
    }
}

fn draw_curve_lines(painter: &egui::Painter, plot: Rect, curves: &[Curve; 5], active: usize) {
    for i in (0..5).rev() {
        if i != active && curves[i].is_identity() {
            continue;
        }
        let samples = 140;
        let mut pts = Vec::with_capacity(samples + 1);
        for s in 0..=samples {
            let x = s as f32 / samples as f32;
            pts.push(Pos2::new(
                plot.left() + x * plot.width(),
                plot.bottom() - curves[i].eval(x) * plot.height(),
            ));
        }
        painter.add(egui::Shape::line(
            pts,
            Stroke::new(
                if i == active { 2.0_f32 } else { 1.2_f32 },
                curve_color(i, i == active),
            ),
        ));
    }
}

/// Draw the whole custom Color Lookup control block. Returns nothing; edits
/// write straight back into the node and set `changed`.
pub fn show(ui: &mut egui::Ui, node: &mut Node, changed: &mut bool, frame: i32, auto_key: bool) {
    let node_id = node.id;
    let ctx = ui.ctx().clone();
    let mut st = load_state(&ctx, node_id);
    st.active = st.active.min(4);
    let mut curves = read_curves(node);

    let mut master = node.b("channel_master");
    let mut ch = [
        node.b("channel_r"),
        node.b("channel_g"),
        node.b("channel_b"),
        node.b("channel_a"),
    ];
    let mut range_min = node.f("range_min");
    let mut range_max = node.f("range_max");
    let mut display = node.e("display");
    let mut master_mode = node.e("master_mode");
    let mut luma_math = node.e("luma_math");
    let mut clamp_black = node.b("clamp_black");
    let mut clamp_white = node.b("clamp_white");
    let mut unpremult = node.b("unpremult");
    let mut mix = node.f("mix");

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Channels")
                .color(theme::TEXT_DIM)
                .size(theme::scaled(theme::PARAM_LABEL)),
        );
        ui.add_space(4.0);
        let mut values = [master, ch[0], ch[1], ch[2], ch[3]];
        let labels = ["M", "R", "G", "B", "A"];
        for index in 0..values.len() {
            let color = curve_color(index, true);
            let text = egui::RichText::new(labels[index]).color(color).strong();
            let value = &mut values[index];
            if ui.selectable_label(*value, text).clicked() {
                *value = !*value;
                *changed = true;
            }
        }
        master = values[0];
        ch = [values[1], values[2], values[3], values[4]];
    });
    ui.horizontal(|ui| {
        ui.label("Range min");
        if ui
            .add(egui::DragValue::new(&mut range_min).speed(0.01))
            .changed()
        {
            *changed = true;
        }
        ui.label("max");
        if ui
            .add(egui::DragValue::new(&mut range_max).speed(0.01))
            .changed()
        {
            *changed = true;
        }
        if range_max <= range_min + 0.01 {
            range_max = range_min + 0.01;
            *changed = true;
        }
    });

    let enabled = [master, ch[0], ch[1], ch[2], ch[3]];
    let plot_h = PLOT_H - PLOT_MARGIN;
    let plot_w = (ui.available_width() - LIST_W - 8.0 - PLOT_MARGIN).max(220.0);
    ui.add_space(PLOT_MARGIN * 0.5);
    ui.horizontal_top(|ui| {
        let list_rect = Rect::from_min_size(ui.cursor().min, Vec2::new(LIST_W, plot_h));
        ui.allocate_rect(list_rect, Sense::hover());
        st.active = draw_channel_list(ui, list_rect, st.active, node_id);
        ui.add_space(8.0);
        let (plot, response) = ui.allocate_exact_size(Vec2::new(plot_w, plot_h), Sense::click_and_drag());
        let painter = ui.painter();
        draw_plot_background(painter, plot, &curves, enabled, display);
        draw_curve_lines(painter, plot, &curves, st.active);

        let active_curve = &curves[st.active];
        for (i, point) in active_curve.points().iter().enumerate() {
            let pos = curve_pos(*point, plot);
            let radius = if st.selected == Some(i) { 4.2 } else { 3.2 };
            painter.circle_filled(pos, radius, curve_color(st.active, true));
            if st.selected == Some(i) {
                painter.circle_stroke(pos, radius + 2.0, Stroke::new(1.0_f32, Color32::WHITE));
            }
        }
        if let Some(i) = st.selected {
            if let Some(point) = active_curve.points().get(i) {
                let pos = curve_pos(*point, plot);
                let guide = Color32::from_rgba_unmultiplied(230, 148, 28, 150);
                painter.line_segment([Pos2::new(pos.x, plot.top()), Pos2::new(pos.x, plot.bottom())], Stroke::new(1.0_f32, guide));
                painter.line_segment([Pos2::new(plot.left(), pos.y), Pos2::new(plot.right(), pos.y)], Stroke::new(1.0_f32, guide));
            }
        }
        if let Some(pointer) = response.hover_pos() {
            if plot.contains(pointer) {
                let (x, y) = pointer_value(pointer, plot);
                painter.text(
                    Pos2::new(pointer.x + 8.0, pointer.y + 10.0),
                    egui::Align2::LEFT_TOP,
                    format!("in {:.3}  out {:.3}", x, y),
                    FontId::proportional(theme::scaled(9.0)),
                    Color32::from_rgb(236, 236, 220),
                );
            }
        }

        if response.drag_started() {
            if let Some(pointer) = response.interact_pointer_pos() {
                if let Some(i) = nearest_point(active_curve, plot, pointer) {
                    st.drag = Some(i);
                    st.selected = Some(i);
                }
            }
        }
        if let (Some(i), Some(pointer)) = (st.drag, response.interact_pointer_pos()) {
            let (mut x, y) = pointer_value(pointer, plot);
            let points = curves[st.active].points_mut();
            if i == 0 {
                // Endpoints are pinned by Curve::from_points; moving them in x
                // only makes the point snap back on the next read.
                x = 0.0;
            } else if i + 1 == points.len() {
                x = 1.0;
            } else {
                let lo = points[i - 1].0 + 0.001;
                let hi = points[i + 1].0 - 0.001;
                x = if hi > lo {
                    x.clamp(lo, hi)
                } else {
                    (lo + hi) * 0.5
                };
            }
            let interp = points.get(i).map(|p| p.2).unwrap_or_default();
            points[i] = CurvePoint::with_interp(x, y, interp);
            *changed = true;
        }
        if st.drag.is_some() && (response.drag_stopped() || (!response.dragged() && !response.drag_started())) {
            st.drag = None;
        }
        if response.clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                if let Some(i) = nearest_point(&curves[st.active], plot, pointer) {
                    st.selected = Some(i);
                } else {
                    let (x, y) = pointer_value(pointer, plot);
                    st.selected = Some(add_point(&mut curves[st.active], x, y));
                    *changed = true;
                }
            }
        }
        if response.secondary_clicked() {
            if let Some(pointer) = response.interact_pointer_pos() {
                if let Some(i) = nearest_point(&curves[st.active], plot, pointer) {
                    if curves[st.active].points().len() > 2 && i != 0 && i + 1 != curves[st.active].points().len() {
                        curves[st.active].points_mut().remove(i);
                        st.selected = None;
                        *changed = true;
                    }
                }
            }
        }
    });
    ui.add_space(PLOT_MARGIN * 0.5);

    ui.horizontal(|ui| {
        if ui.button("Reset").clicked() {
            curves[st.active] = Curve::identity();
            st.selected = None;
            *changed = true;
        }
        ui.add_space(6.0);
        ui.label("Display");
        egui::ComboBox::from_id_salt(("clut-display", node_id))
            .selected_text(["Color Ramp", "RGB", "Luminance"].get(display).copied().unwrap_or("Color Ramp"))
            .show_ui(ui, |ui| {
                for (i, label) in ["Color Ramp", "RGB", "Luminance"].iter().enumerate() {
                    if ui.selectable_label(display == i, *label).clicked() {
                        display = i;
                        *changed = true;
                    }
                }
            });
    });

    let (mut source, mut target, mut point_interp) = st
        .selected
        .and_then(|i| curves[st.active].points().get(i).copied())
        .map(|p| (p.0, p.1, p.2))
        .unwrap_or((0.0, 0.0, CurveInterp::Bezier));
    ui.horizontal(|ui| {
        ui.label("Source");
        if ui.add(egui::DragValue::new(&mut source).speed(0.005)).changed() {
            if let Some(i) = st.selected {
                if let Some(point) = curves[st.active].points_mut().get_mut(i) {
                    point.0 = source.clamp(0.0, 1.0);
                }
            }
            *changed = true;
        }
        ui.label("Target");
        if ui.add(egui::DragValue::new(&mut target).speed(0.005)).changed() {
            if let Some(i) = st.selected {
                if let Some(point) = curves[st.active].points_mut().get_mut(i) {
                    point.1 = target.clamp(0.0, 1.0);
                }
            }
            *changed = true;
        }
        ui.label("Point");
        egui::ComboBox::from_id_salt(("clut-point-interp", node_id))
            .selected_text(point_interp.label())
            .show_ui(ui, |ui| {
                for mode in [CurveInterp::Bezier, CurveInterp::Linear] {
                    if ui.selectable_label(point_interp == mode, mode.label()).clicked() {
                        point_interp = mode;
                        if let Some(i) = st.selected {
                            if let Some(point) = curves[st.active].points_mut().get_mut(i) {
                                point.2 = mode;
                            }
                        }
                        *changed = true;
                    }
                }
            });
    });

    ui.horizontal(|ui| {
        if ui.button("Set Master").clicked() {
            copy_curve(&mut curves, st.active, CopyTarget::Master);
            *changed = true;
        }
        if ui.button("Set RGB").clicked() {
            copy_curve(&mut curves, st.active, CopyTarget::Rgb);
            *changed = true;
        }
        if ui.button("Set RGBA").clicked() {
            copy_curve(&mut curves, st.active, CopyTarget::Rgba);
            *changed = true;
        }
        if ui.button("Set A").clicked() {
            copy_curve(&mut curves, st.active, CopyTarget::Alpha);
            *changed = true;
        }
    });

    ui.horizontal(|ui| {
        ui.label("Master Curve Mode");
        egui::ComboBox::from_id_salt(("clut-master-mode", node_id))
            .selected_text(["Standard", "Luminance"].get(master_mode).copied().unwrap_or("Standard"))
            .show_ui(ui, |ui| {
                for (i, label) in ["Standard", "Luminance"].iter().enumerate() {
                    if ui.selectable_label(master_mode == i, *label).clicked() {
                        master_mode = i;
                        *changed = true;
                    }
                }
            });
    });
    ui.horizontal(|ui| {
        ui.label("Luminance Math");
        egui::ComboBox::from_id_salt(("clut-luma-math", node_id))
            .selected_text(["Rec. 709", "Rec. 601"].get(luma_math).copied().unwrap_or("Rec. 709"))
            .show_ui(ui, |ui| {
                for (i, label) in ["Rec. 709", "Rec. 601"].iter().enumerate() {
                    if ui.selectable_label(luma_math == i, *label).clicked() {
                        luma_math = i;
                        *changed = true;
                    }
                }
            });
    });
    ui.horizontal(|ui| {
        if ui.checkbox(&mut clamp_black, "Clamp Black").changed() {
            *changed = true;
        }
        if ui.checkbox(&mut clamp_white, "Clamp White").changed() {
            *changed = true;
        }
        if ui.checkbox(&mut unpremult, "(Un)premultiply").changed() {
            *changed = true;
        }
    });
    ui.horizontal(|ui| {
        let response = ui.add(egui::Slider::new(&mut mix, 0.0..=1.0).text("Mix"));
        if response.changed() {
            *changed = true;
        }
    });

    set_bool(node, "channel_master", master, changed, frame, auto_key);
    set_bool(node, "channel_r", ch[0], changed, frame, auto_key);
    set_bool(node, "channel_g", ch[1], changed, frame, auto_key);
    set_bool(node, "channel_b", ch[2], changed, frame, auto_key);
    set_bool(node, "channel_a", ch[3], changed, frame, auto_key);
    set_float(node, "range_min", range_min, changed, frame, auto_key);
    set_float(node, "range_max", range_max, changed, frame, auto_key);
    set_enum(node, "display", display, changed, frame, auto_key);
    set_enum(node, "master_mode", master_mode, changed, frame, auto_key);
    set_enum(node, "luma_math", luma_math, changed, frame, auto_key);
    set_bool(node, "clamp_black", clamp_black, changed, frame, auto_key);
    set_bool(node, "clamp_white", clamp_white, changed, frame, auto_key);
    set_bool(node, "unpremult", unpremult, changed, frame, auto_key);
    set_float(node, "mix", mix, changed, frame, auto_key);
    write_curves(node, &curves, changed, frame, auto_key);
    save_state(&ctx, node_id, st);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NodeKind;

    #[test]
    fn copy_actions_duplicate_the_selected_curve() {
        let identity = Curve::identity();
        let lifted = Curve::from_points(vec![
            CurvePoint::new(0.0, 0.0),
            CurvePoint::new(0.5, 0.9),
            CurvePoint::new(1.0, 1.0),
        ]);
        let mut curves = [identity.clone(), lifted.clone(), identity.clone(), identity.clone(), identity.clone()];
        copy_curve(&mut curves, 1, CopyTarget::Rgb);
        assert_eq!(curves[1], lifted);
        assert_eq!(curves[2], lifted);
        assert_eq!(curves[3], lifted);
        assert_ne!(curves[4], lifted);
        copy_curve(&mut curves, 1, CopyTarget::Alpha);
        assert_eq!(curves[4], lifted);
    }

    #[test]
    fn added_points_stay_sorted_and_endpoints_pinned() {
        let mut curve = Curve::identity();
        let index = add_point(&mut curve, 0.35, 0.8);
        assert!(index > 0 && index + 1 < curve.points().len());
        assert_eq!(curve.points()[0].0, 0.0);
        assert_eq!(curve.points().last().unwrap().0, 1.0);
        assert!(curve.points().windows(2).all(|p| p[0].0 < p[1].0));
    }

    #[test]
    fn curve_edits_can_auto_key() {
        let mut node = Node::new(8, NodeKind::ColorLookup, "ColorLookup2".into(), [0.0, 0.0]);
        let mut changed = false;
        set_value(
            &mut node,
            "curve_master",
            Value::Text("custom".into()),
            &mut changed,
            7,
            true,
        );
        let param = node.param("curve_master").unwrap();
        assert!(changed);
        assert!(param.is_animated());
        assert_eq!(param.key_at(7.0).unwrap().value.as_text(), "custom");
    }

    #[test]
    fn color_lookup_inspector_can_be_drawn() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let mut node = Node::new(7, NodeKind::ColorLookup, "ColorLookup1".into(), [0.0, 0.0]);
        let mut changed = false;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show(ui, &mut node, &mut changed, 1, false);
            });
        });
        assert!(!changed, "drawing must not edit the node");
    }
}
