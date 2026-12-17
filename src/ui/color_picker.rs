//! Shared colour swatch and picker used by every colour parameter.
//!
//! The popup follows the familiar Nuke-style layout: a hue wheel with a
//! saturation/value triangle, numeric RGB or HSV rows with sliders, a hex
//! field, and a grid of saved colours. Grade keeps its linear HDR range in the
//! numeric rows; the wheel and hex field always work in display 0..1 space.

use egui::{epaint::Vertex, Color32, Mesh, Pos2, Rect, RichText, Shape, Stroke, Vec2};

use crate::ui::theme;

const PRESET_LIMIT: usize = 20;
const PRESET_COLUMNS: usize = 5;
const WHEEL_SIZE: f32 = 132.0;
const TAB_ID: &str = "tab";
const HEX_ID: &str = "hex";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Rgb,
    Hsv,
    Hex,
}

impl Tab {
    fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Hsv,
            2 => Self::Hex,
            _ => Self::Rgb,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::Hsv => "HSV",
            Self::Hex => "Hex",
        }
    }
}

/// Convert hue (degrees), saturation and value (0..1) to RGB (0..1).
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s.clamp(0.0, 1.0);
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h.floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m]
}

/// Convert RGB (0..1) to hue (degrees), saturation and value (0..1).
pub fn rgb_to_hsv([r, g, b]: [f32; 3]) -> [f32; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let h = if delta <= 1e-6 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let s = if max <= 1e-6 { 0.0 } else { delta / max };
    [h.rem_euclid(360.0), s, max]
}

/// Parse `#RRGGBB` (or bare `RRGGBB`) into display-referred RGB.
pub fn parse_hex(text: &str) -> Option<[f32; 3]> {
    let raw = text.trim().trim_start_matches('#');
    if raw.len() != 6 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |a: u8, b: u8| -> Option<u8> {
        let digit = |c: u8| -> Option<u8> {
            match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                b'A'..=b'F' => Some(c - b'A' + 10),
                _ => None,
            }
        };
        Some(digit(a)? * 16 + digit(b)?)
    };
    Some([
        byte(raw.as_bytes()[0], raw.as_bytes()[1])? as f32 / 255.0,
        byte(raw.as_bytes()[2], raw.as_bytes()[3])? as f32 / 255.0,
        byte(raw.as_bytes()[4], raw.as_bytes()[5])? as f32 / 255.0,
    ])
}

/// Format display-referred RGB as `#RRGGBB`.
pub fn format_hex([r, g, b]: [f32; 3]) -> String {
    let byte = |v: f32| -> u8 { (v.clamp(0.0, 1.0) * 255.0).round() as u8 };
    format!("#{:02X}{:02X}{:02X}", byte(r), byte(g), byte(b))
}

fn display_color(c: [f32; 4], linear_swatch: bool) -> Color32 {
    if linear_swatch {
        let byte = |v: f32| -> u8 {
            (crate::engine::linear_to_srgb(v).clamp(0.0, 1.0) * 255.0).round() as u8
        };
        Color32::from_rgba_unmultiplied(byte(c[0]), byte(c[1]), byte(c[2]), 255)
    } else {
        Color32::from_rgba_unmultiplied(
            (c[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (c[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (c[2].clamp(0.0, 1.0) * 255.0).round() as u8,
            (c[3].clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }
}

fn triangle_vertices(center: Pos2, radius: f32) -> [Pos2; 3] {
    [
        Pos2::new(center.x, center.y - radius),
        Pos2::new(center.x - radius * 0.866, center.y + radius * 0.5),
        Pos2::new(center.x + radius * 0.866, center.y + radius * 0.5),
    ]
}

fn barycentric(p: Pos2, [a, b, c]: [Pos2; 3]) -> [f32; 3] {
    let denom = (b.y - c.y) * (a.x - c.x) + (c.x - b.x) * (a.y - c.y);
    if denom.abs() < 1e-6 {
        return [1.0, 0.0, 0.0];
    }
    let w_a = ((b.y - c.y) * (p.x - c.x) + (c.x - b.x) * (p.y - c.y)) / denom;
    let w_b = ((c.y - a.y) * (p.x - c.x) + (a.x - c.x) * (p.y - c.y)) / denom;
    [w_a, w_b, 1.0 - w_a - w_b]
}

fn triangle_point(hsv: [f32; 3], vertices: [Pos2; 3]) -> Pos2 {
    let [a, b, c] = vertices;
    let [_h, s, v] = hsv;
    let mix = Pos2::new(a.x + (c.x - a.x) * (1.0 - s), a.y + (c.y - a.y) * (1.0 - s));
    Pos2::new(b.x + (mix.x - b.x) * v, b.y + (mix.y - b.y) * v)
}

fn paint_wheel(painter: &egui::Painter, rect: Rect, h: f32, s: f32, v: f32) {
    let center = rect.center();
    let outer = WHEEL_SIZE * 0.46;
    let inner = outer * 0.72;
    for i in 0..120 {
        let a0 = (i as f32 * 3.0).to_radians();
        let a1 = ((i + 1) as f32 * 3.0).to_radians();
        let p0 = center + Vec2::new(a0.cos() * (outer + inner) * 0.5, a0.sin() * (outer + inner) * 0.5);
        let p1 = center + Vec2::new(a1.cos() * (outer + inner) * 0.5, a1.sin() * (outer + inner) * 0.5);
        let rgb = hsv_to_rgb(i as f32 * 3.0, 1.0, 1.0);
        painter.line_segment(
            [p0, p1],
            Stroke::new(outer - inner + 1.0, display_color([rgb[0], rgb[1], rgb[2], 1.0], false)),
        );
    }
    let vertices = triangle_vertices(center, inner);
    let mut mesh = Mesh::default();
    let steps = 24u32;
    let point = |vi: u32, si: u32| -> Pos2 {
        let v = vi as f32 / steps as f32;
        let s = si as f32 / steps as f32;
        triangle_point([h, s, v], vertices)
    };
    for vi in 0..steps {
        for si in 0..steps {
            let p00 = point(vi, si);
            let p10 = point(vi + 1, si);
            let p11 = point(vi + 1, si + 1);
            let p01 = point(vi, si + 1);
            let rgb = hsv_to_rgb(h, si as f32 / steps as f32, (vi + 1) as f32 / steps as f32);
            let color = display_color([rgb[0], rgb[1], rgb[2], 1.0], false);
            let start = mesh.vertices.len() as u32;
            for p in [p00, p10, p11, p01] {
                mesh.vertices.push(Vertex {
                    pos: p,
                    uv: Pos2::ZERO,
                    color,
                });
            }
            mesh.indices.extend([start, start + 1, start + 2, start, start + 2, start + 3]);
        }
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::circle_stroke(center, outer, Stroke::new(1.0_f32, theme::TEXT_FAINT)));
    painter.add(Shape::circle_stroke(center, inner, Stroke::new(1.0_f32, theme::TEXT_FAINT)));

    let angle = h.to_radians();
    let hue_pos = center + Vec2::new(angle.cos() * (outer + inner) * 0.5, angle.sin() * (outer + inner) * 0.5);
    painter.add(Shape::circle_filled(hue_pos, 4.0, Color32::WHITE));
    painter.add(Shape::circle_stroke(hue_pos, 4.0, Stroke::new(1.0_f32, Color32::BLACK)));
    let sv_pos = triangle_point([h, s, v], vertices);
    painter.add(Shape::circle_filled(sv_pos, 4.0, Color32::WHITE));
    painter.add(Shape::circle_stroke(sv_pos, 4.0, Stroke::new(1.0_f32, Color32::BLACK)));
}

fn apply_wheel_pointer(p: Pos2, rect: Rect, c: &mut [f32; 4], changed: &mut bool) {
    let center = rect.center();
    let outer = WHEEL_SIZE * 0.46;
    let inner = outer * 0.72;
    let delta = p - center;
    let distance = delta.length();
    let mut hsv = rgb_to_hsv([c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0)]);
    let weights = barycentric(p, triangle_vertices(center, inner));
    if weights.iter().all(|w| *w >= -0.02) {
        // The triangle's corners touch the inner ring, so test its interior
        // first; otherwise a pure hue or white corner would only change hue.
        let sum = (weights[0] + weights[2]).max(1e-5);
        hsv[1] = (weights[0] / sum).clamp(0.0, 1.0);
        hsv[2] = (weights[0] + weights[2]).clamp(0.0, 1.0);
    } else if distance >= inner * 0.9 && distance <= outer + 8.0 {
        hsv[0] = delta.y.atan2(delta.x).to_degrees().rem_euclid(360.0);
    } else {
        return;
    }
    let rgb = hsv_to_rgb(hsv[0], hsv[1], hsv[2]);
    *c = [rgb[0], rgb[1], rgb[2], c[3]];
    *changed = true;
}

fn channel_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    step: f32,
    changed: &mut bool,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .size(theme::scaled(9.5))
                .color(theme::TEXT_FAINT),
        );
        let mut numeric = *value;
        if ui
            .add_sized(
                [46.0, 18.0],
                egui::DragValue::new(&mut numeric)
                    .speed(step.max(0.001))
                    .min_decimals(1)
                    .max_decimals(3),
            )
            .changed()
        {
            *value = numeric;
            *changed = true;
        }
        let mut slider = value.clamp(min, max);
        if ui
            .add_sized([104.0, 14.0], egui::Slider::new(&mut slider, min..=max).show_value(false))
            .changed()
        {
            *value = slider;
            *changed = true;
        }
    });
}

/// Draw a colour swatch. Clicking opens the shared wheel/preset picker.
///
/// `linear_swatch` keeps Grade's scene-linear values visually encoded in sRGB;
/// all other parameters keep their existing display-referred interpretation.
pub fn color_button(
    ui: &mut egui::Ui,
    id: egui::Id,
    c: &mut [f32; 4],
    linear_swatch: bool,
    min: f32,
    max: f32,
    step: f32,
    presets: &mut Vec<[f32; 4]>,
    presets_dirty: &mut bool,
    changed: &mut bool,
) {
    let popup_id = id.with("popup");
    let (rect, response) = ui.allocate_exact_size(Vec2::new(22.0, 14.0), egui::Sense::click());
    ui.painter().rect_filled(rect, 2.0, display_color(*c, linear_swatch));
    ui.painter()
        .rect_stroke(rect, 2.0, Stroke::new(1.0_f32, theme::TEXT_FAINT));
    if response.clicked() {
        ui.memory_mut(|mem| mem.toggle_popup(popup_id));
    }
    if ui.memory(|mem| mem.is_popup_open(popup_id))
        && ui.input(|i| i.key_pressed(egui::Key::Escape))
    {
        ui.memory_mut(|mem| mem.toggle_popup(popup_id));
    }
    let response = response.on_hover_text("Click to pick a colour, add presets or enter hex");

    egui::popup_below_widget(
        ui,
        popup_id,
        &response,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_min_width(196.0);
            ui.set_max_width(220.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Colour")
                        .size(theme::scaled(10.0))
                        .color(theme::TEXT_FAINT),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("×")
                        .on_hover_text("Close (Esc)")
                        .clicked()
                    {
                        ui.memory_mut(|mem| mem.toggle_popup(popup_id));
                    }
                });
            });
            let tab_index = ui.memory_mut(|mem| {
                mem.data.get_temp::<usize>(id.with(TAB_ID)).unwrap_or(0)
            });
            let mut tab = Tab::from_index(tab_index);

            ui.vertical_centered(|ui| {
                let (rect, resp) = ui.allocate_exact_size(
                    Vec2::new(WHEEL_SIZE, WHEEL_SIZE),
                    egui::Sense::click_and_drag(),
                );
                let hsv = rgb_to_hsv([
                    c[0].clamp(0.0, 1.0),
                    c[1].clamp(0.0, 1.0),
                    c[2].clamp(0.0, 1.0),
                ]);
                paint_wheel(ui.painter(), rect, hsv[0], hsv[1], hsv[2]);
                if resp.clicked() || resp.dragged() {
                    if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                        apply_wheel_pointer(p, rect, c, changed);
                    }
                }
            });
            ui.horizontal(|ui| {
                for candidate in [Tab::Rgb, Tab::Hsv, Tab::Hex] {
                    if ui.selectable_label(tab == candidate, candidate.label()).clicked() {
                        tab = candidate;
                    }
                }
            });
            match tab {
                Tab::Rgb => {
                    for (label, index) in [("R", 0), ("G", 1), ("B", 2), ("A", 3)] {
                        channel_row(ui, label, &mut c[index], min, max, step, changed);
                    }
                }
                Tab::Hsv => {
                    let hsv = rgb_to_hsv([
                        c[0].clamp(0.0, 1.0),
                        c[1].clamp(0.0, 1.0),
                        c[2].clamp(0.0, 1.0),
                    ]);
                    let mut h = hsv[0];
                    let mut s = hsv[1];
                    let mut v = hsv[2];
                    let mut alpha = c[3];
                    channel_row(ui, "H", &mut h, 0.0, 360.0, 1.0, &mut false);
                    channel_row(ui, "S", &mut s, 0.0, 1.0, 0.01, &mut false);
                    channel_row(ui, "V", &mut v, 0.0, 1.0, 0.01, &mut false);
                    channel_row(ui, "A", &mut alpha, min, max, step, &mut false);
                    if h != hsv[0] || s != hsv[1] || v != hsv[2] || alpha != c[3] {
                        let rgb = hsv_to_rgb(h, s, v);
                        *c = [rgb[0], rgb[1], rgb[2], alpha];
                        *changed = true;
                    }
                }
                Tab::Hex => {
                    let hex_id = id.with(HEX_ID);
                    let mut buffer = ui.memory_mut(|mem| {
                        mem.data
                            .get_temp::<String>(hex_id)
                            .unwrap_or_else(|| format_hex([c[0], c[1], c[2]]))
                    });
                    if ui.text_edit_singleline(&mut buffer).changed() {
                        if let Some(rgb) = parse_hex(&buffer) {
                            *c = [rgb[0], rgb[1], rgb[2], c[3]];
                            *changed = true;
                        }
                    }
                    ui.memory_mut(|mem| mem.data.insert_temp(hex_id, buffer));
                    channel_row(ui, "A", &mut c[3], min, max, step, changed);
                }
            }
            ui.memory_mut(|mem| mem.data.insert_temp(id.with(TAB_ID), tab as usize));

            ui.separator();
            ui.horizontal(|ui| {
                if ui.small_button("Add").on_hover_text("Save the current colour here").clicked()
                    && presets.len() < PRESET_LIMIT
                {
                    presets.push(*c);
                    *presets_dirty = true;
                }
                if ui.small_button("Clear").on_hover_text("Remove all saved colours").clicked()
                    && !presets.is_empty()
                {
                    presets.clear();
                    *presets_dirty = true;
                }
                ui.label(
                    RichText::new(format!("{}/{}", presets.len(), PRESET_LIMIT))
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_FAINT),
                );
            });
            for row in 0..PRESET_LIMIT / PRESET_COLUMNS {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for column in 0..PRESET_COLUMNS {
                        let index = row * PRESET_COLUMNS + column;
                        let (rect, resp) = ui.allocate_exact_size(
                            Vec2::new(34.0, 12.0),
                            egui::Sense::click(),
                        );
                        let color = presets
                            .get(index)
                            .map(|preset| display_color(*preset, linear_swatch))
                            .unwrap_or(Color32::from_gray(28));
                        ui.painter().rect_filled(rect, 2.0, color);
                        ui.painter().rect_stroke(
                            rect,
                            2.0,
                            Stroke::new(1.0_f32, theme::TEXT_FAINT),
                        );
                        if resp.clicked() {
                            if let Some(preset) = presets.get(index) {
                                *c = *preset;
                                *changed = true;
                            } else if presets.len() < PRESET_LIMIT {
                                presets.push(*c);
                                *presets_dirty = true;
                            }
                        }
                        if resp.secondary_clicked() && presets.get(index).is_some() {
                            presets.remove(index);
                            *presets_dirty = true;
                        }
                        resp.on_hover_text(if presets.get(index).is_some() {
                            "Apply · right-click removes"
                        } else {
                            "Save the current colour here"
                        });
                    }
                });
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trip_keeps_primaries_and_greys() {
        for (rgb, hsv) in [
            ([1.0, 0.0, 0.0], [0.0, 1.0, 1.0]),
            ([0.0, 1.0, 0.0], [120.0, 1.0, 1.0]),
            ([0.0, 0.0, 1.0], [240.0, 1.0, 1.0]),
            ([0.5, 0.5, 0.5], [0.0, 0.0, 0.5]),
        ] {
            let converted = rgb_to_hsv(rgb);
            assert!((converted[0] - hsv[0]).abs() < 0.01);
            assert!((converted[1] - hsv[1]).abs() < 0.01);
            assert!((converted[2] - hsv[2]).abs() < 0.01);
            let back = hsv_to_rgb(converted[0], converted[1], converted[2]);
            for i in 0..3 {
                assert!((back[i] - rgb[i]).abs() < 0.01, "channel {i}: {back:?}");
            }
        }
    }

    #[test]
    fn hex_round_trip_and_rejection() {
        assert_eq!(format_hex([1.0, 0.0, 0.0]), "#FF0000");
        assert_eq!(parse_hex("#FF0000"), Some([1.0, 0.0, 0.0]));
        assert_eq!(parse_hex("00ff80"), Some([0.0, 1.0, 128.0 / 255.0]));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#GG0000"), None);
    }

    #[test]
    fn wheel_pointer_maps_triangle_and_ring_separately() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(WHEEL_SIZE));
        let center = rect.center();
        let outer = WHEEL_SIZE * 0.46;
        let inner = outer * 0.72;
        let mut c = [0.3, 0.3, 0.3, 1.0];
        let mut changed = false;

        // The top corner of the triangle is pure hue, not a ring click.
        apply_wheel_pointer(
            Pos2::new(center.x, center.y - inner * 0.96),
            rect,
            &mut c,
            &mut changed,
        );
        assert!(changed);
        assert!(c[0] > 0.9 && c[1] < 0.1 && c[2] < 0.1, "swatch was {c:?}");

        // The bottom of the outer ring is 90 degrees: yellow-green.
        changed = false;
        apply_wheel_pointer(
            Pos2::new(center.x, center.y + (outer + inner) * 0.5),
            rect,
            &mut c,
            &mut changed,
        );
        assert!(changed);
        assert!(c[1] > 0.9 && c[0] > 0.4 && c[0] < 0.6, "swatch was {c:?}");
    }

    #[test]
    fn triangle_barycentric_maps_hsv_extremes() {
        let vertices = triangle_vertices(Pos2::new(0.0, 0.0), 10.0);
        let white = triangle_point([0.0, 0.0, 1.0], vertices);
        assert!((white - vertices[2]).length() < 0.01);
        let black = triangle_point([0.0, 1.0, 0.0], vertices);
        assert!((black - vertices[1]).length() < 0.01);
        let pure = triangle_point([0.0, 1.0, 1.0], vertices);
        assert!((pure - vertices[0]).length() < 0.01);
    }
}
