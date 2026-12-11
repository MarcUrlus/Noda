use egui::{Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::model::time::{format as format_time, parse};
use crate::model::{Format, NodeId, Project, TimeDisplay};
use crate::ui::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RangeHandle {
    In,
    Out,
}

#[derive(Clone, Debug)]
pub struct TimelineState {
    pub inc: i32,
    pub playing: bool,
    /// Whether the ruler and current-frame field use frames or SMPTE.
    pub display: TimeDisplay,
    /// In-progress timecode text, kept while the field has focus.
    pub tc_buffer: String,
    pub tc_editing: bool,
    /// Optional in/out sub-range inside the project range. `None` means all.
    range: Option<(i32, i32)>,
    /// Visible ruler span after framing a selection. `None` means all.
    view: Option<(i32, i32)>,
    /// Which marker is being dragged in the ruler.
    range_drag: Option<RangeHandle>,
    /// Panel rectangle from the last frame, used for context-sensitive `F`.
    pub panel_rect: Rect,
}

impl TimelineState {
    /// Effective in/out range: the project range until the user sets a marker.
    pub fn selection(&self, fmt: &Format) -> (i32, i32) {
        self.range.unwrap_or((fmt.start, fmt.end))
    }

    /// Clear the in/out markers and the zoomed view.
    pub fn reset_selection(&mut self) {
        self.range = None;
        self.view = None;
    }

    /// Zoom the ruler to the current in/out range and return it.
    pub fn frame_selection(&mut self, fmt: &Format) -> (i32, i32) {
        let sel = self.selection(fmt);
        self.view = Some(sel);
        sel
    }

    /// Start or stop playback. Starting from outside the in/out range moves
    /// the playhead to the in point, so playback never walks through frames
    /// the user excluded. Starting inside the range keeps the current frame.
    /// Returns true when the playhead moved, so the caller can rebuild.
    pub fn toggle_playback(&mut self, fmt: &Format, current: &mut i32) -> bool {
        let mut moved = false;
        if !self.playing {
            let (in_frame, out_frame) = self.selection(fmt);
            if *current < in_frame || *current > out_frame {
                *current = in_frame;
                moved = true;
            }
        }
        self.playing = !self.playing;
        moved
    }
}

impl Default for TimelineState {
    fn default() -> Self {
        TimelineState {
            inc: 1,
            playing: false,
            display: TimeDisplay::Frames,
            tc_buffer: String::new(),
            tc_editing: false,
            range: None,
            view: None,
            range_drag: None,
            panel_rect: Rect::NOTHING,
        }
    }
}

/// Fill behind the selected in/out span. Kept very faint so the frame ticks,
/// key bars and playhead stay readable over the whole ruler.
fn selected_range_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(150, 190, 160, 7)
}

/// Keep a sub-range inside the project range and ordered.
fn clamp_range(range: Option<(i32, i32)>, fmt: &Format) -> Option<(i32, i32)> {
    range.map(|(a, b)| {
        let a = a.clamp(fmt.start, fmt.end);
        let b = b.clamp(fmt.start, fmt.end);
        (a.min(b), a.max(b))
    })
}

/// Unique key frames owned by the given nodes, rounded to whole frames.
///
/// The main timeline only needs a compact summary, so several parameters with
/// a key on the same frame collapse into one marker.
pub fn key_frames(project: &Project, ids: &[NodeId]) -> Vec<i32> {
    let mut frames = Vec::new();
    for id in ids {
        let Some(node) = project.graph.node(*id) else { continue };
        for param in &node.params {
            for key in &param.keys {
                let frame = key.frame.round() as i32;
                if !frames.contains(&frame) {
                    frames.push(frame);
                }
            }
        }
    }
    frames.sort_unstable();
    frames
}

/// Advance one frame, looping at the selected out point.
///
/// A playhead outside the selection is snapped back to the in point instead of
/// walking through excluded frames. This matters when the in/out markers move
/// while playback is already running, as well as on the first tick after
/// starting from frame 0.
pub fn next_playback_frame(current: i32, fmt: &Format, sel: (i32, i32)) -> i32 {
    if current < sel.0 || current > sel.1 {
        return sel.0.clamp(fmt.start, fmt.end);
    }
    let next = current + 1;
    if next > sel.1 {
        sel.0.clamp(fmt.start, fmt.end)
    } else {
        next.clamp(fmt.start, fmt.end)
    }
}

pub fn show(
    ui: &mut egui::Ui,
    fmt: &mut Format,
    current: &mut i32,
    st: &mut TimelineState,
    key_frames: &[i32],
) -> bool {
    let mut changed = false;
    if fmt.start > fmt.end {
        fmt.end = fmt.start;
        changed = true;
    }
    *current = (*current).clamp(fmt.start, fmt.end);
    st.range = clamp_range(st.range, fmt);
    st.view = clamp_range(st.view, fmt);
    let (in_frame, out_frame) = st.selection(fmt);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if ui.small_button("|<").clicked() {
            *current = in_frame;
        }
        if ui.small_button("<").clicked() {
            *current = (*current - st.inc).max(fmt.start);
        }
        let play_label = if st.playing { "STOP" } else { "PLAY" };
        if ui
            .add(
                egui::Button::new(egui::RichText::new(play_label).size(theme::scaled(10.0)))
                    .min_size(Vec2::new(42.0, 18.0)),
            )
            .clicked()
        {
            changed |= st.toggle_playback(fmt, current);
        }
        if ui.small_button(">").clicked() {
            *current = (*current + st.inc).min(fmt.end);
        }
        if ui.small_button(">|").clicked() {
            *current = out_frame;
        }

        ui.separator();
        if ui
            .selectable_label(st.display == TimeDisplay::Frames, "F")
            .on_hover_text("Show timeline in frames")
            .clicked()
        {
            st.display = TimeDisplay::Frames;
        }
        if ui
            .selectable_label(st.display == TimeDisplay::Timecode, "TC")
            .on_hover_text("Show timeline as SMPTE timecode (non-drop)")
            .clicked()
        {
            st.display = TimeDisplay::Timecode;
        }
        match st.display {
            TimeDisplay::Frames => {
                if ui
                    .add(
                        egui::DragValue::new(current)
                            .speed(1.0)
                            .range(fmt.start..=fmt.end),
                    )
                    .changed()
                {
                    changed = true;
                }
            }
            TimeDisplay::Timecode => {
                let formatted = format_time(*current, fmt.fps, st.display);
                if !st.tc_editing {
                    st.tc_buffer = formatted;
                }
                let response = ui.add(
                    egui::TextEdit::singleline(&mut st.tc_buffer)
                        .desired_width(82.0)
                        .font(egui::TextStyle::Monospace),
                );
                if response.gained_focus() {
                    st.tc_editing = true;
                }
                if response.lost_focus() {
                    st.tc_editing = false;
                    st.tc_buffer = format_time(*current, fmt.fps, st.display);
                }
                if response.changed() {
                    if let Some(frame) = parse(&st.tc_buffer, fmt.fps, st.display) {
                        let frame = frame.clamp(fmt.start, fmt.end);
                        if frame != *current {
                            *current = frame;
                            changed = true;
                        }
                    }
                }
            }
        }
        ui.label(
            egui::RichText::new("Inc")
                .size(theme::scaled(10.0))
                .color(theme::TEXT_DIM),
        );
        ui.add(egui::DragValue::new(&mut st.inc).speed(1.0).range(1..=25));
        if ui
            .small_button("Reset")
            .on_hover_text("Reset the in/out selection and ruler zoom")
            .clicked()
        {
            st.reset_selection();
        }

        ui.separator();
        let range_label = if st.range.is_some() {
            format!("{}-{} (B)  ·  sel {}-{}", fmt.start, fmt.end, in_frame, out_frame)
        } else {
            format!("{}-{} (B)", fmt.start, fmt.end)
        };
        ui.label(
            RichText::new(format!(
                "{}×{}  ·  {:.3} fps  ·  {}",
                fmt.width, fmt.height, fmt.fps, range_label
            ))
            .size(theme::scaled(9.5))
            .color(theme::TEXT_FAINT),
        );
    });

    // ---- ruler ----------------------------------------------------------
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::click_and_drag());
    st.panel_rect = ui.min_rect();
    if rect.width() < 10.0 {
        return changed;
    }
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, Color32::from_rgb(34, 34, 34));
    p.line_segment(
        [rect.left_top(), rect.right_top()],
        Stroke::new(1.0_f32, Color32::from_rgb(22, 22, 22)),
    );

    let (vstart, vend) = st.view.unwrap_or((fmt.start, fmt.end));
    let span = (vend - vstart).max(1) as f32;
    let inner = rect.shrink2(Vec2::new(6.0, 0.0));
    let x_of =
        |f: i32| inner.left() + (f - vstart) as f32 / span * inner.width();
    let frame_at = |x: f32| {
        vstart + (((x - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0) * span).round() as i32
    };
    // Marker drags can leave the visible span, so they use the unclamped mapping.
    let drag_frame_at = |x: f32| {
        vstart + ((x - inner.left()) / inner.width().max(1.0) * span).round() as i32
    };
    let x0 = x_of(in_frame).clamp(rect.left(), rect.right());
    let x1 = x_of(out_frame).clamp(rect.left(), rect.right()).max(x0);

    // Selected span behind the ticks.
    p.rect_filled(
        Rect::from_min_max(Pos2::new(x0, rect.top()), Pos2::new(x1, rect.bottom())),
        0.0,
        selected_range_fill(),
    );

    let px_per_frame = inner.width() / span;
    let step = if px_per_frame >= 9.0 {
        1
    } else if px_per_frame >= 4.0 {
        2
    } else if px_per_frame >= 1.6 {
        5
    } else {
        10
    };
    let min_label_px = if st.display == TimeDisplay::Timecode {
        72.0
    } else {
        34.0
    };
    let label_every = if px_per_frame * step as f32 >= min_label_px {
        step
    } else {
        step * 5
    };

    for f in vstart..=vend {
        if f < fmt.start || f > fmt.end || (f - vstart) % step != 0 {
            continue;
        }
        let x = x_of(f);
        let major = (f - vstart) % label_every == 0;
        p.line_segment(
            [Pos2::new(x, rect.bottom() - if major { 9.0 } else { 5.0 }), Pos2::new(x, rect.bottom())],
            Stroke::new(1.0_f32, Color32::from_rgb(if major { 130 } else { 84 }, if major { 130 } else { 84 }, 84)),
        );
        if major {
            p.text(
                Pos2::new(x, rect.top() + 3.0),
                egui::Align2::CENTER_TOP,
                format_time(f, fmt.fps, st.display),
                FontId::proportional(theme::scaled(8.5)),
                theme::TEXT_FAINT,
            );
        }
    }

    // Selected-node animation summary. These are deliberately thin vertical
    // bars rather than Dope Sheet tiles: they mark where this node has keys
    // without competing with the frame ticks or the playhead.
    if !key_frames.is_empty() {
        let bar = Color32::from_rgba_unmultiplied(240, 158, 78, 225);
        for &f in key_frames {
            if f < fmt.start || f > fmt.end || f < vstart || f > vend {
                continue;
            }
            let x = x_of(f);
            p.line_segment(
                [
                    Pos2::new(x, rect.top() + 4.0),
                    Pos2::new(x, rect.bottom() - 2.0),
                ],
                Stroke::new(1.5_f32, bar),
            );
        }
    }

    // playhead
    let x = x_of(*current);
    p.line_segment(
        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
        Stroke::new(1.5_f32, theme::ACCENT),
    );
    p.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(x - 4.0, rect.top()),
            Pos2::new(x + 4.0, rect.top()),
            Pos2::new(x, rect.top() + 6.0),
        ],
        theme::ACCENT,
        Stroke::NONE,
    ));

    // In/out markers, green for the start and red for the end.
    let green = Color32::from_rgb(96, 200, 120);
    let red = Color32::from_rgb(224, 92, 92);
    p.line_segment(
        [Pos2::new(x0, rect.top()), Pos2::new(x0, rect.bottom())],
        Stroke::new(2.0_f32, green),
    );
    p.line_segment(
        [Pos2::new(x1, rect.top()), Pos2::new(x1, rect.bottom())],
        Stroke::new(2.0_f32, red),
    );
    p.rect_filled(
        Rect::from_min_size(Pos2::new(x0 - 3.0, rect.top()), Vec2::new(6.0, 8.0)),
        1.0,
        green,
    );
    p.rect_filled(
        Rect::from_min_size(Pos2::new(x1 - 3.0, rect.top()), Vec2::new(6.0, 8.0)),
        1.0,
        red,
    );

    if resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some(pos) = resp.interact_pointer_pos() {
            if (pos.x - x0).abs() <= 8.0 {
                st.range_drag = Some(RangeHandle::In);
            } else if (pos.x - x1).abs() <= 8.0 {
                st.range_drag = Some(RangeHandle::Out);
            }
        }
    }
    if let Some(handle) = st.range_drag {
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = resp.interact_pointer_pos() {
                let f = drag_frame_at(pos.x);
                let next = match handle {
                    RangeHandle::In => (
                        f.clamp(fmt.start, if out_frame > fmt.start { out_frame - 1 } else { out_frame }),
                        out_frame,
                    ),
                    RangeHandle::Out => (
                        in_frame,
                        f.clamp(if in_frame < fmt.end { in_frame + 1 } else { in_frame }, fmt.end),
                    ),
                };
                if next != (in_frame, out_frame) {
                    st.range = Some(next);
                }
            }
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            st.range_drag = None;
        }
    }

    if st.range_drag.is_none() && (resp.clicked() || resp.dragged()) {
        if let Some(pos) = resp.interact_pointer_pos() {
            let f = frame_at(pos.x);
            *current = f.clamp(fmt.start, fmt.end);
        }
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Interp, NodeKind, Param, Value};

    #[test]
    fn key_frames_summarise_unique_frames_from_selected_nodes() {
        let mut project = Project::default();
        let a = project.graph.add_node(NodeKind::Blur, [0.0, 0.0]);
        let b = project.graph.add_node(NodeKind::Glow, [0.0, 0.0]);
        project
            .graph
            .node_mut(a)
            .unwrap()
            .param_mut("radius")
            .unwrap()
            .set_key(10.4, Value::Float(1.0), Interp::Linear);
        project
            .graph
            .node_mut(a)
            .unwrap()
            .param_mut("radius")
            .unwrap()
            .set_key(20.0, Value::Float(2.0), Interp::Linear);
        project.graph.node_mut(a).unwrap().params.push(Param::float(
            "secondary",
            "Secondary",
            0.0,
            0.0,
            1.0,
        ));
        project
            .graph
            .node_mut(a)
            .unwrap()
            .param_mut("secondary")
            .unwrap()
            .set_key(10.2, Value::Float(0.5), Interp::Linear);
        project
            .graph
            .node_mut(b)
            .unwrap()
            .params
            .push(Param::float("x", "X", 0.0, 0.0, 1.0));
        project
            .graph
            .node_mut(b)
            .unwrap()
            .param_mut("x")
            .unwrap()
            .set_key(40.0, Value::Float(0.5), Interp::Linear);

        assert_eq!(key_frames(&project, &[a]), vec![10, 20]);
        assert_eq!(key_frames(&project, &[a, b]), vec![10, 20, 40]);
        assert!(key_frames(&project, &[]).is_empty());
    }

    #[test]
    fn timeline_can_draw_selected_key_bars() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        crate::ui::theme::install(&ctx);
        let mut fmt = Format::default();
        let mut current = 12;
        let mut st = TimelineState::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show(ui, &mut fmt, &mut current, &mut st, &[10, 12, 20]);
            });
        });
    }

    #[test]
    fn selection_defaults_to_the_project_range_and_can_be_reset() {
        let fmt = Format {
            start: 10,
            end: 50,
            ..Format::default()
        };
        let mut st = TimelineState::default();
        assert_eq!(st.selection(&fmt), (10, 50));
        st.range = Some((20, 30));
        st.view = Some((20, 30));
        assert_eq!(st.selection(&fmt), (20, 30));
        st.reset_selection();
        assert_eq!(st.selection(&fmt), (10, 50));
        assert_eq!(st.view, None);
    }

    #[test]
    fn framing_zooms_to_the_selected_range() {
        let fmt = Format::default();
        let mut st = TimelineState::default();
        st.range = Some((12, 24));
        assert_eq!(st.frame_selection(&fmt), (12, 24));
        assert_eq!(st.view, Some((12, 24)));
        // With no sub-range, framing restores the whole project range.
        st.reset_selection();
        assert_eq!(st.frame_selection(&fmt), (fmt.start, fmt.end));
        assert_eq!(st.view, Some((fmt.start, fmt.end)));
    }

    #[test]
    fn clamped_ranges_stay_inside_the_project_and_in_order() {
        let fmt = Format {
            start: 10,
            end: 50,
            ..Format::default()
        };
        assert_eq!(clamp_range(Some((30, 20)), &fmt), Some((20, 30)));
        assert_eq!(clamp_range(Some((0, 99)), &fmt), Some((10, 50)));
        assert_eq!(clamp_range(None, &fmt), None);
    }

    #[test]
    fn selected_range_overlay_stays_faint_enough_to_read_the_ruler() {
        let fill = selected_range_fill();
        assert_eq!(fill.a(), 7);
        assert!(fill.a() <= 8, "selection fill must not obscure ticks or key bars");
    }

    #[test]
    fn playback_loops_at_the_selected_out_point() {
        let fmt = Format::default();
        assert_eq!(next_playback_frame(19, &fmt, (10, 20)), 20);
        assert_eq!(next_playback_frame(20, &fmt, (10, 20)), 10);
        assert_eq!(next_playback_frame(50, &fmt, (10, 20)), 10);
    }

    #[test]
    fn playback_snaps_a_playhead_outside_the_selection() {
        let fmt = Format::default();
        assert_eq!(next_playback_frame(0, &fmt, (10, 20)), 10);
        assert_eq!(next_playback_frame(9, &fmt, (10, 20)), 10);
        assert_eq!(next_playback_frame(21, &fmt, (10, 20)), 10);
    }

    #[test]
    fn starting_playback_jumps_to_the_selection_in_point() {
        let fmt = Format::default();
        let mut st = TimelineState::default();
        st.range = Some((10, 20));

        let mut current = 0;
        assert!(st.toggle_playback(&fmt, &mut current));
        assert_eq!(current, 10);
        assert!(st.playing);

        assert!(!st.toggle_playback(&fmt, &mut current));
        assert_eq!(current, 10);
        assert!(!st.playing);

        // Starting inside the range keeps the playhead where the user put it.
        current = 15;
        assert!(!st.toggle_playback(&fmt, &mut current));
        assert_eq!(current, 15);
        assert!(st.playing);
    }
}
