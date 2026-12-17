use egui::RichText;

use crate::engine::roto_brush;
use crate::model::{Node, Value};
use crate::ui::theme;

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
    if before == value {
        return;
    }
    param.value = value.clone();
    if auto_key || param.is_animated() {
        let interp = param.key_interp_at(frame as f32);
        param.set_key(frame as f32, value, interp);
    }
    *changed = true;
}

fn float_slider(
    ui: &mut egui::Ui,
    node: &mut Node,
    key: &str,
    label: &str,
    range: std::ops::RangeInclusive<f32>,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    let mut value = node.f(key);
    ui.label(label);
    if ui
        .add(egui::Slider::new(&mut value, range).text(""))
        .changed()
    {
        edit_value(node, key, frame, auto_key, Value::Float(value), changed);
    }
}

/// Dedicated WizaM inspector. The generic parameter grid still owns the
/// segmentation, matte, temporal, Mask and Strength controls; this panel owns
/// the paint mode and the stroke table that a slider cannot express.
pub fn show(ui: &mut egui::Ui, node: &mut Node, frame: i32, auto_key: bool, changed: &mut bool) {
    theme::section_label(ui, "WizaM");

    ui.label(
        RichText::new(
            "Drag on the viewer to paint green foreground and red background strokes. Each frame keeps its own constraints; segmentation runs locally with no model or network access.",
        )
        .size(theme::scaled(9.0))
        .color(theme::TEXT_DIM),
    );

    let mode = node.e("brush_mode");
    ui.horizontal(|ui| {
        ui.label("Paint");
        if ui
            .selectable_label(mode == 0, "Foreground")
            .on_hover_text("Constrain these pixels to the extracted subject")
            .clicked()
        {
            edit_value(node, "brush_mode", frame, auto_key, Value::Enum(0), changed);
        }
        if ui
            .selectable_label(mode == 1, "Background")
            .on_hover_text("Constrain these pixels to the rejected area")
            .clicked()
        {
            edit_value(node, "brush_mode", frame, auto_key, Value::Enum(1), changed);
        }
    });

    egui::Grid::new(("roto-brush-paint", node.id))
        .num_columns(2)
        .spacing([8.0, 4.0])
        .min_col_width(78.0)
        .show(ui, |ui| {
            float_slider(
                ui,
                node,
                "brush_size",
                "Size",
                1.0..=400.0,
                frame,
                auto_key,
                changed,
            );
            ui.end_row();
            float_slider(
                ui,
                node,
                "brush_hardness",
                "Hardness",
                0.0..=1.0,
                frame,
                auto_key,
                changed,
            );
            ui.end_row();
            float_slider(
                ui,
                node,
                "brush_spacing",
                "Spacing",
                0.02..=1.0,
                frame,
                auto_key,
                changed,
            );
            ui.end_row();
        });

    let count = roto_brush::stamp_count(node, frame);
    let total = roto_brush::decode(node).len();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("Frame {frame}: {count} stamps · {total} total"))
                .size(theme::scaled(9.0))
                .color(theme::TEXT_DIM),
        );
        if ui
            .small_button("Clear frame")
            .on_hover_text("Remove every constraint stamp on this frame")
            .clicked()
            && roto_brush::clear_frame(node, frame)
        {
            *changed = true;
        }
        if ui
            .small_button("Clear all")
            .on_hover_text("Remove constraints on every frame")
            .clicked()
            && roto_brush::clear_all(node)
        {
            *changed = true;
        }
    });

    ui.add_space(2.0);
    theme::section_label(ui, "Temporal");
    ui.horizontal(|ui| {
        if ui
            .small_button("Source = current")
            .on_hover_text("Use this frame as the propagation reference")
            .clicked()
        {
            edit_value(
                node,
                "propagate_source",
                frame,
                auto_key,
                Value::Int(frame),
                changed,
            );
        }
        let source = node.i("propagate_source");
        ui.label(
            RichText::new(format!("Reference frame: {source}"))
                .size(theme::scaled(9.0))
                .color(theme::TEXT_DIM),
        );
    });
    ui.label(
        RichText::new(
            "Enable Propagate below to warp the reference matte into frames without their own strokes, then re-cut it against the new plate.",
        )
        .size(theme::scaled(9.0))
        .color(theme::TEXT_DIM),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NodeKind;

    #[test]
    fn managed_paint_params_are_hidden_from_the_generic_grid() {
        assert!(roto_brush::is_managed_param("brush_size"));
        assert!(roto_brush::is_managed_param("brush_mode"));
        assert!(!roto_brush::is_managed_param("iterations"));
    }

    #[test]
    fn clear_frame_only_removes_constraints_for_that_frame() {
        let mut node = Node::new(1, NodeKind::RotoBrush, "RotoBrush1".into(), [0.0, 0.0]);
        for param in NodeKind::RotoBrush.default_params() {
            node.params.push(param);
        }
        roto_brush::begin_stroke(&mut node, [0.4, 0.4], [1920, 1080], 10, false);
        roto_brush::begin_stroke(&mut node, [0.6, 0.6], [1920, 1080], 11, false);
        assert!(roto_brush::clear_frame(&mut node, 10));
        assert!(!roto_brush::frame_has_strokes(&node, 10));
        assert!(roto_brush::frame_has_strokes(&node, 11));
    }
}
