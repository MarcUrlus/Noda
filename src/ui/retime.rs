//! Warp-curve editor for the native Retime node.
//!
//! The curve is stored as a `Points` parameter so it survives project reloads
//! and is scriptable. X is normalized source time, Y is normalized remapped
//! time; the identity curve is a straight line from (0,0) to (1,1).
//!
//! Legacy curves have zero handle offsets and stay linear. An artist can
//! promote any point to Bezier exactly as with a Roto point, then drag its
//! incoming/outgoing handles. The renderer uses the same cubic segments.

use egui::{Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};

use crate::engine;
use crate::model::{MaskPoint, Node};
use crate::ui::theme;

const PLOT_H: f32 = 180.0;
const POINT_HIT: f32 = 11.0;
const HANDLE_HIT: f32 = 9.0;
const HANDLE_RADIUS: f32 = 3.0;
const MARGIN: f32 = 10.0;
const SAMPLES_PER_SEGMENT: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HandleKind {
    Point,
    Incoming,
    Outgoing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct EditorState {
    drag: Option<(usize, HandleKind)>,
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

fn curve_pos(value: [f32; 2], plot: Rect) -> Pos2 {
    Pos2::new(
        plot.left() + value[0].clamp(0.0, 1.0) * plot.width(),
        plot.bottom() - value[1].clamp(0.0, 1.0) * plot.height(),
    )
}

fn point_pos(point: &MaskPoint, plot: Rect) -> Pos2 {
    curve_pos(point.pos, plot)
}

/// Sorted view carrying original indices. Dragging a point past its neighbour
/// must not make the editor silently edit a different authored point.
fn sorted_view(points: &[MaskPoint]) -> Vec<(usize, MaskPoint)> {
    let mut view: Vec<(usize, MaskPoint)> = points.iter().cloned().enumerate().collect();
    view.sort_by(|a, b| {
        a.1.pos[0]
            .partial_cmp(&b.1.pos[0])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    view
}

/// Give a point Roto-style tangents, but store them explicitly. Legacy Warp
/// curves have zero offsets and therefore remain linear after this change.
fn promote_to_bezier(points: &mut [MaskPoint], index: usize) -> bool {
    if index >= points.len() {
        return false;
    }
    let prev = if index > 0 {
        points[index - 1].pos
    } else {
        points[index].pos
    };
    let next = if index + 1 < points.len() {
        points[index + 1].pos
    } else {
        points[index].pos
    };
    let (incoming, outgoing) = points[index].effective_handles(prev, next);
    points[index].smooth = true;
    points[index].in_handle = incoming;
    points[index].out_handle = outgoing;
    true
}

fn linearize_point(points: &mut [MaskPoint], index: usize) -> bool {
    let Some(point) = points.get_mut(index) else {
        return false;
    };
    if !engine::retime_point_is_bezier(point) {
        return false;
    }
    point.make_corner();
    true
}

fn commit(node: &mut Node, points: &[MaskPoint], changed: &mut bool) {
    node.set_points("warp", points.to_vec());
    *changed = true;
}

fn apply_drag(
    points: &mut [MaskPoint],
    index: usize,
    kind: HandleKind,
    pointer: Pos2,
    plot: Rect,
) -> bool {
    let Some(point) = points.get_mut(index) else {
        return false;
    };
    let value = normalized(pointer, plot);
    match kind {
        HandleKind::Point => {
            if point.pos == value {
                return false;
            }
            point.pos = value;
        }
        HandleKind::Incoming => {
            let offset = [value[0] - point.pos[0], value[1] - point.pos[1]];
            if point.smooth && point.in_handle == offset {
                return false;
            }
            point.smooth = true;
            point.in_handle = offset;
        }
        HandleKind::Outgoing => {
            let offset = [value[0] - point.pos[0], value[1] - point.pos[1]];
            if point.smooth && point.out_handle == offset {
                return false;
            }
            point.smooth = true;
            point.out_handle = offset;
        }
    }
    true
}

fn hit_test(
    points: &[MaskPoint],
    ordered: &[(usize, MaskPoint)],
    pointer: Pos2,
    plot: Rect,
    selected: Option<usize>,
) -> Option<(usize, HandleKind)> {
    if let Some(index) = selected {
        if let Some(slot) = ordered.iter().position(|(original, _)| *original == index) {
            let point = &ordered[slot].1;
            if points.get(index).is_some_and(engine::retime_point_is_bezier) {
                let prev = if slot > 0 {
                    ordered[slot - 1].1.pos
                } else {
                    point.pos
                };
                let next = if slot + 1 < ordered.len() {
                    ordered[slot + 1].1.pos
                } else {
                    point.pos
                };
                let (incoming, outgoing) = point.effective_handles(prev, next);
                let in_pos = curve_pos(
                    [point.pos[0] + incoming[0], point.pos[1] + incoming[1]],
                    plot,
                );
                let out_pos = curve_pos(
                    [point.pos[0] + outgoing[0], point.pos[1] + outgoing[1]],
                    plot,
                );
                if in_pos.distance(pointer) <= HANDLE_HIT {
                    return Some((index, HandleKind::Incoming));
                }
                if out_pos.distance(pointer) <= HANDLE_HIT {
                    return Some((index, HandleKind::Outgoing));
                }
            }
        }
    }
    for (index, point) in ordered {
        if point_pos(point, plot).distance(pointer) <= POINT_HIT {
            return Some((*index, HandleKind::Point));
        }
    }
    None
}

/// Draw the Warp curve editor. Point edits write straight back to the node.
pub fn show(ui: &mut egui::Ui, node: &mut Node, changed: &mut bool) {
    let ctx = ui.ctx().clone();
    let mut state = load_state(&ctx, node.id);
    let mut points = node.points("warp");
    if points.len() < 2 {
        points = crate::model::node::retime_identity_warp();
        commit(node, &points, changed);
    }
    if state.selected.is_some_and(|index| index >= points.len()) {
        state.selected = None;
        state.drag = None;
    }

    let selected_is_bezier = state
        .selected
        .and_then(|index| points.get(index))
        .is_some_and(engine::retime_point_is_bezier);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Warp Curve")
                .color(theme::TEXT_DIM)
                .size(theme::scaled(theme::PARAM_LABEL)),
        );
        if ui
            .add_enabled(
                state.selected.is_some() && !selected_is_bezier,
                egui::Button::new("Bezier"),
            )
            .on_hover_text("Give the selected point editable Roto-style tangents")
            .clicked()
        {
            if let Some(index) = state.selected {
                if promote_to_bezier(&mut points, index) {
                    commit(node, &points, changed);
                }
            }
        }
        if ui
            .add_enabled(selected_is_bezier, egui::Button::new("Linear"))
            .on_hover_text("Remove the selected point's tangents and return to straight segments")
            .clicked()
        {
            if let Some(index) = state.selected {
                if linearize_point(&mut points, index) {
                    commit(node, &points, changed);
                }
            }
        }
        if ui.small_button("Reset").clicked() {
            points = crate::model::node::retime_identity_warp();
            commit(node, &points, changed);
            state.selected = None;
            state.drag = None;
        }
        let can_remove = state.selected.is_some() && points.len() > 2;
        if ui.small_button("Remove point").clicked() && can_remove {
            if let Some(index) = state.selected {
                points.remove(index);
                commit(node, &points, changed);
                state.selected = None;
                state.drag = None;
            }
        }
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

    let ordered = sorted_view(&points);
    let samples: Vec<Pos2> = engine::retime_warp_samples(&points, SAMPLES_PER_SEGMENT)
        .into_iter()
        .map(|p| curve_pos(p, plot))
        .collect();
    if samples.len() > 1 {
        painter.add(egui::Shape::line(
            samples,
            Stroke::new(1.8_f32, Color32::from_rgb(230, 148, 28)),
        ));
    }

    // Like Roto, only the selected point exposes its tangents.
    if let Some(index) = state.selected {
        if let Some(slot) = ordered.iter().position(|(original, _)| *original == index) {
            let point = &ordered[slot].1;
            if engine::retime_point_is_bezier(point) {
                let prev = if slot > 0 {
                    ordered[slot - 1].1.pos
                } else {
                    point.pos
                };
                let next = if slot + 1 < ordered.len() {
                    ordered[slot + 1].1.pos
                } else {
                    point.pos
                };
                let (incoming, outgoing) = point.effective_handles(prev, next);
                let center = point_pos(point, plot);
                let in_pos = curve_pos(
                    [point.pos[0] + incoming[0], point.pos[1] + incoming[1]],
                    plot,
                );
                let out_pos = curve_pos(
                    [point.pos[0] + outgoing[0], point.pos[1] + outgoing[1]],
                    plot,
                );
                let handle_line = Stroke::new(
                    1.0_f32,
                    Color32::from_rgba_unmultiplied(235, 235, 235, 150),
                );
                painter.line_segment([center, in_pos], handle_line);
                painter.line_segment([center, out_pos], handle_line);
                painter.circle_filled(in_pos, HANDLE_RADIUS, Color32::from_rgb(120, 205, 232));
                painter.circle_filled(out_pos, HANDLE_RADIUS, Color32::from_rgb(120, 205, 232));
            }
        }
    }

    for (index, point) in &ordered {
        let pos = point_pos(point, plot);
        let is_selected = state.selected == Some(*index);
        let radius = if is_selected { 4.5 } else { 3.2 };
        painter.circle_filled(pos, radius, Color32::from_rgb(230, 148, 28));
        if is_selected {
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

    if response.drag_started() {
        if let Some(pointer) = response.interact_pointer_pos().filter(|p| plot.contains(*p)) {
            state.drag = hit_test(&points, &ordered, pointer, plot, state.selected);
            if let Some((index, _)) = state.drag {
                state.selected = Some(index);
            }
        }
    }
    if response.dragged() {
        if let (Some((index, kind)), Some(pointer)) = (state.drag, response.interact_pointer_pos()) {
            if apply_drag(&mut points, index, kind, pointer, plot) {
                commit(node, &points, changed);
            }
        }
    }
    if response.clicked() && state.drag.is_none() {
        if let Some(pointer) = response.interact_pointer_pos().filter(|p| plot.contains(*p)) {
            let value = normalized(pointer, plot);
            points.push(MaskPoint::linear(value, 0.0));
            state.selected = Some(points.len() - 1);
            commit(node, &points, changed);
        }
    }
    if response.drag_stopped() {
        state.drag = None;
    }
    save_state(&ctx, node.id, state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retime_bezier_promotion_and_linearization_stay_local() {
        let mut points = vec![
            MaskPoint::new([0.0, 0.0], 0.0),
            MaskPoint::new([0.5, 0.5], 0.0),
            MaskPoint::new([1.0, 1.0], 0.0),
        ];
        assert!(promote_to_bezier(&mut points, 1));
        assert!(engine::retime_point_is_bezier(&points[1]));
        assert!(!engine::retime_point_is_bezier(&points[0]));
        assert!(points[1].in_handle[0] < 0.0 && points[1].out_handle[0] > 0.0);

        assert!(linearize_point(&mut points, 1));
        assert!(!engine::retime_point_is_bezier(&points[1]));
        assert_eq!(points[1].in_handle, [0.0, 0.0]);
        assert_eq!(points[1].out_handle, [0.0, 0.0]);
    }

    #[test]
    fn retime_handle_hit_takes_priority_over_the_point() {
        let mut points = vec![
            MaskPoint::new([0.0, 0.0], 0.0),
            MaskPoint::new([0.5, 0.5], 0.0),
            MaskPoint::new([1.0, 1.0], 0.0),
        ];
        promote_to_bezier(&mut points, 1);
        let ordered = sorted_view(&points);
        let plot = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
        let point = &points[1];
        let (incoming, _) = point.effective_handles(points[0].pos, points[2].pos);
        let handle = curve_pos(
            [point.pos[0] + incoming[0], point.pos[1] + incoming[1]],
            plot,
        );
        assert_eq!(
            hit_test(&points, &ordered, handle, plot, Some(1)),
            Some((1, HandleKind::Incoming))
        );
        assert_eq!(
            hit_test(&points, &ordered, point_pos(point, plot), plot, Some(1)),
            Some((1, HandleKind::Point))
        );
    }

    #[test]
    fn retime_handle_drag_updates_only_the_grabbed_tangent() {
        let mut points = vec![
            MaskPoint::new([0.0, 0.0], 0.0),
            MaskPoint::new([0.5, 0.5], 0.0),
            MaskPoint::new([1.0, 1.0], 0.0),
        ];
        promote_to_bezier(&mut points, 1);
        let plot = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
        let target = curve_pos([0.35, 0.8], plot);
        assert!(apply_drag(
            &mut points,
            1,
            HandleKind::Outgoing,
            target,
            plot
        ));
        let out = points[1].out_handle;
        assert!((out[0] + 0.15).abs() < 1e-5 && (out[1] - 0.3).abs() < 1e-5);
        assert_eq!(points[0], MaskPoint::new([0.0, 0.0], 0.0));
    }
}
