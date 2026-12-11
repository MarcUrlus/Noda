//! Minimal Warp-curve editor for the native Retime node.
//!
//! The curve is stored as a `Points` parameter so it survives project reloads
//! and is scriptable. X is normalized source time, Y is normalized remapped
//! time; the identity curve is a straight line from (0,0) to (1,1).

use egui::{Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};

use crate::model::{MaskPoint, Node};
use crate::ui::theme;

const PLOT_H: f32 = 180.0;
const POINT_HIT: f32 = 11.0;
const MARGIN: f32 = 10.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct EditorState {
    drag: Option<usize>,
    selected: Option<usize>,
}

fn state_id(node_id: u64) -> egui::Id {
    egui::Id::new(("retime_warp_editor", node_id))
}

fn load_state(ctx: &egui::Context, node_id: u64) -> EditorState {
    ctx.data(|d| d.get_temp::<EditorState>(state_id(node_id)))
        .unwrap_or_default()
}

fn save_state(ctx: &egui::Context, node_id: u64, state: EditorState) {
    ctx.data_mut(|d| d.insert_temp(state_id(node_id), state));
}

fn normalized(pointer: Pos2, plot: Rect) -> [f32; 2] {
    [
        ((pointer.x - plot.left()) / plot.width()).clamp(0.0, 1.0),
        ((plot.bottom() - pointer.y) / plot.height()).clamp(0.0, 1.0),
    ]
}

fn point_pos(point: &MaskPoint, plot: Rect) -> Pos2 {
    Pos2::new(
        plot.left() + point.pos[0].clamp(0.0, 1.0) * plot.width(),
        plot.bottom() - point.pos[1].clamp(0.0, 1.0) * plot.height(),
    )
}

fn sorted(points: &[MaskPoint]) -> Vec<MaskPoint> {
    let mut out = points.to_vec();
    out.sort_by(|a, b| a.pos[0].partial_cmp(&b.pos[0]).unwrap_or(std::cmp::Ordering::Equal));
    out
}

fn commit(node: &mut Node, points: Vec<MaskPoint>, changed: &mut bool) {
    node.set_points("warp", sorted(&points));
    *changed = true;
}

/// Draw the Warp curve editor. Point edits write straight back to the node.
pub fn show(ui: &mut egui::Ui, node: &mut Node, changed: &mut bool) {
    let ctx = ui.ctx().clone();
    let mut state = load_state(&ctx, node.id);
    let mut points = node.points("warp");
    if points.len() < 2 {
        points = crate::model::node::retime_identity_warp();
        commit(node, points.clone(), changed);
    }

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Warp Curve")
                .color(theme::TEXT_DIM)
                .size(theme::scaled(theme::PARAM_LABEL)),
        );
        if ui.small_button("Reset").clicked() {
            points = crate::model::node::retime_identity_warp();
            commit(node, points.clone(), changed);
            state.selected = None;
            state.drag = None;
        }
        let can_remove = state.selected.is_some() && points.len() > 2;
        if ui.small_button("Remove point").clicked() && can_remove {
            if let Some(index) = state.selected {
                points.remove(index);
                commit(node, points.clone(), changed);
                state.selected = None;
            }
        }
        ui.label(
            egui::RichText::new("drag to edit · click to add")
                .color(theme::TEXT_FAINT)
                .size(theme::scaled(8.5)),
        );
    });

    let plot_w = (ui.available_width() - MARGIN * 2.0).max(220.0);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(plot_w, PLOT_H), Sense::click_and_drag());
    let plot = Rect::from_min_max(rect.min, rect.max);
    let painter = ui.painter();

    painter.rect_filled(plot, 2.0, Color32::from_rgb(30, 34, 40));
    for i in 1..4 {
        let x = plot.left() + plot.width() * i as f32 / 4.0;
        let y = plot.top() + plot.height() * i as f32 / 4.0;
        painter.line_segment(
            [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
            Stroke::new(0.5_f32, Color32::from_rgba_unmultiplied(150, 160, 170, 45)),
        );
        painter.line_segment(
            [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
            Stroke::new(0.5_f32, Color32::from_rgba_unmultiplied(150, 160, 170, 45)),
        );
    }
    painter.line_segment(
        [Pos2::new(plot.left(), plot.bottom()), Pos2::new(plot.right(), plot.top())],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(120, 130, 145, 110)),
    );

    let ordered = sorted(&points);
    let line: Vec<Pos2> = ordered.iter().map(|p| point_pos(p, plot)).collect();
    if line.len() > 1 {
        painter.add(egui::Shape::line(
            line,
            Stroke::new(1.8_f32, Color32::from_rgb(230, 148, 28)),
        ));
    }
    for (i, point) in ordered.iter().enumerate() {
        let pos = point_pos(point, plot);
        let radius = if state.selected == Some(i) { 4.5 } else { 3.2 };
        painter.circle_filled(pos, radius, Color32::from_rgb(230, 148, 28));
        if state.selected == Some(i) {
            painter.circle_stroke(pos, radius + 2.0, Stroke::new(1.0_f32, Color32::WHITE));
        }
    }
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            let [x, y] = normalized(pointer, plot);
            painter.text(
                Pos2::new(pointer.x + 8.0, pointer.y + 10.0),
                egui::Align2::LEFT_TOP,
                format!("in {:.3}  out {:.3}", x, y),
                FontId::proportional(theme::scaled(9.0)),
                Color32::from_rgb(236, 236, 220),
            );
        }
    }

    if let Some(pointer) = response.interact_pointer_pos() {
        if !plot.contains(pointer) {
            state.drag = None;
        } else {
            let value = normalized(pointer, plot);
            if response.drag_started() {
                let nearest = points
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (i, point_pos(p, plot).distance(pointer)))
                    .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
                if let Some((index, distance)) = nearest {
                    if distance <= POINT_HIT {
                        state.drag = Some(index);
                        state.selected = Some(index);
                    } else {
                        points.push(MaskPoint::new(value, 0.0));
                        commit(node, points.clone(), changed);
                        state.drag = Some(points.len() - 1);
                        state.selected = state.drag;
                    }
                }
            } else if let Some(index) = state.drag {
                if let Some(point) = points.get_mut(index) {
                    point.pos = value;
                    commit(node, points.clone(), changed);
                }
            }
        }
    }
    if response.drag_stopped() {
        state.drag = None;
    }
    save_state(&ctx, node.id, state);
}
