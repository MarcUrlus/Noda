//! Project-level parameters, docked in the inspector's Project tab (`B` with no node selected).
//!
//! These settings describe the composition rather than a node: its name, the
//! file used to save it, output geometry, frame rate and timeline range.

use std::path::PathBuf;

use egui::{DragValue, RichText, TextEdit};

use crate::model::{Format, Project};
use crate::ui::theme;

/// Draw project settings inside the inspector. Returns true when project data
/// changed. `colour_error` is the reason colour management is not doing what
/// the comp asks for, if the app already found one.
pub fn show(
    ui: &mut egui::Ui,
    project: &mut Project,
    path: &mut Option<PathBuf>,
    colour_error: Option<String>,
) -> bool {
    let mut changed = false;
    egui::ScrollArea::vertical()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.label(
                RichText::new("PROJECT")
                    .size(theme::scaled(9.0))
                    .strong()
                    .color(theme::TEXT_FAINT),
            );

            egui::Grid::new("project-settings-grid")
                .num_columns(2)
                .spacing([10.0, 5.0])
                .show(ui, |ui| {
                    ui.label(header("Name"));
                    if ui
                        .add(TextEdit::singleline(&mut project.name).font(egui::TextStyle::Body))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.end_row();

                    ui.label(header("Save to"));
                    ui.horizontal(|ui| {
                        let mut text = path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default();
                        if ui
                            .add(TextEdit::singleline(&mut text).desired_width(150.0))
                            .changed()
                        {
                            *path = if text.trim().is_empty() {
                                None
                            } else {
                                Some(PathBuf::from(text))
                            };
                        }
                        if ui.small_button("…").on_hover_text("Choose project file").clicked() {
                            if let Some(p) = rfd::FileDialog::new()
                                .add_filter(
                                    "Noda project",
                                    &["noda", "slt", "slate", "shk", "cfp", "json"],
                                )
                                .set_file_name(suggested_filename(&project.name))
                                .save_file()
                            {
                                *path = Some(p);
                            }
                        }
                    });
                    ui.end_row();

                    ui.separator();
                    ui.separator();
                    ui.end_row();

                    let fmt = &mut project.format;
                    if fmt.start > fmt.end {
                        fmt.end = fmt.start;
                        changed = true;
                    }

                    ui.label(header("Format"));
                    let preset = fmt.preset_name().to_string();
                    egui::ComboBox::from_id_salt("project-settings-preset")
                        .width(180.0)
                        .selected_text(preset.clone())
                        .show_ui(ui, |ui| {
                            let names: Vec<&str> = std::iter::once("Custom")
                                .chain(Format::PRESETS.iter().map(|(n, _, _)| *n))
                                .collect();
                            for name in names {
                                if ui.selectable_label(preset == name, name).clicked() {
                                    if name != "Custom" {
                                        changed |= fmt.apply_preset(name);
                                    }
                                    ui.close_menu();
                                }
                            }
                        });
                    ui.end_row();

                    ui.label(header("Resolution"));
                    ui.horizontal(|ui| {
                        ui.label("W");
                        if ui
                            .add(
                                DragValue::new(&mut fmt.width)
                                    .speed(1.0)
                                    .range(16..=16384),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.label("H");
                        if ui
                            .add(
                                DragValue::new(&mut fmt.height)
                                    .speed(1.0)
                                    .range(16..=16384),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.label(
                            RichText::new(format!("{} mp", megapixels(fmt)))
                                .size(theme::scaled(9.0))
                                .color(theme::TEXT_FAINT),
                        );
                    });
                    ui.end_row();

                    ui.label(header("Frame rate"));
                    changed |= fps_selector(ui, "project-fps", &mut fmt.fps);
                    ui.end_row();

                    ui.label(header("Timeline"));
                    ui.horizontal(|ui| {
                        ui.label("In");
                        if ui
                            .add(DragValue::new(&mut fmt.start).speed(1.0))
                            .changed()
                        {
                            if fmt.start > fmt.end {
                                fmt.end = fmt.start;
                            }
                            changed = true;
                        }
                        ui.label("Out");
                        if ui
                            .add(DragValue::new(&mut fmt.end).speed(1.0))
                            .changed()
                        {
                            if fmt.end < fmt.start {
                                fmt.start = fmt.end;
                            }
                            changed = true;
                        }
                        ui.label("Frames");
                        let mut count = (fmt.end - fmt.start + 1).max(1);
                        if ui
                            .add(
                                DragValue::new(&mut count)
                                    .speed(1.0)
                                    .range(1..=1_000_000),
                            )
                            .changed()
                        {
                            fmt.end = fmt.start + count - 1;
                            changed = true;
                        }
                    });
                    ui.end_row();

                    ui.label(header("Render range"));
                    ui.horizontal(|ui| {
                        let mut limited = project.render_range.is_some();
                        if ui.checkbox(&mut limited, "Limit").changed() {
                            project.render_range = if limited {
                                Some((fmt.start, fmt.end))
                            } else {
                                None
                            };
                            changed = true;
                        }
                        if let Some((start, end)) = project.render_range.as_mut() {
                            ui.label("In");
                            if ui.add(DragValue::new(start).speed(1.0)).changed() {
                                changed = true;
                            }
                            ui.label("Out");
                            if ui.add(DragValue::new(end).speed(1.0)).changed() {
                                changed = true;
                            }
                            *start = (*start).clamp(fmt.start, fmt.end);
                            *end = (*end).clamp(*start, fmt.end);
                        } else {
                            ui.label(
                                RichText::new("Whole timeline")
                                    .size(theme::scaled(9.5))
                                    .color(theme::TEXT_FAINT),
                            );
                        }
                    });
                    ui.end_row();

                    ui.label(header("Duration"));
                    ui.label(
                        RichText::new(format!(
                            "{:.3} s",
                            (fmt.end - fmt.start + 1) as f32 / fmt.fps.max(0.001)
                        ))
                        .color(theme::TEXT_DIM),
                    );
                    ui.end_row();
                });

            ui.add_space(8.0);
            ui.separator();
            if colour_section(ui, &mut project.colour, colour_error.as_deref()) {
                changed = true;
            }

            ui.add_space(8.0);
            ui.separator();
            ui.label(
                RichText::new("Ctrl+S saves to the path above. Changes affect renders and playback immediately.")
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_FAINT),
            );
        });

    changed
}

/// Colour management, stored in the composition rather than in a local
/// preference so the picture is reproducible. The viewer toolbar exposes the
/// display and view for quick switching; this section owns the config file.
fn colour_section(
    ui: &mut egui::Ui,
    colour: &mut crate::engine::ocio::ColourSettings,
    error: Option<&str>,
) -> bool {
    let mut changed = false;
    ui.label(
        RichText::new("COLOUR MANAGEMENT")
            .size(theme::scaled(9.0))
            .strong()
            .color(theme::TEXT_FAINT),
    );
    ui.spacing_mut().item_spacing.y = 5.0;
    egui::Grid::new("colour-settings-grid")
        .num_columns(2)
        .spacing([10.0, 5.0])
        .show(ui, |ui| {
            ui.label(header("OpenColorIO"));
            if ui
                .checkbox(&mut colour.ocio, "Use display transform")
                .changed()
            {
                changed = true;
            }
            ui.end_row();

            ui.label(header("Config"));
            ui.horizontal(|ui| {
                let mut text = colour.config.clone().unwrap_or_default();
                let hint = if text.trim().is_empty() {
                    "Bundled ACES CG config".to_string()
                } else {
                    text.clone()
                };
                if ui
                    .add(
                        TextEdit::singleline(&mut text)
                            .desired_width(150.0)
                            .hint_text(hint),
                    )
                    .changed()
                {
                    colour.config = if text.trim().is_empty() {
                        None
                    } else {
                        Some(text)
                    };
                    changed = true;
                }
                if ui.small_button("…").on_hover_text("Choose .ocio config").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("OpenColorIO config", &["ocio"])
                        .pick_file()
                    {
                        colour.config = Some(p.display().to_string());
                        changed = true;
                    }
                }
                if ui
                    .small_button("Reload")
                    .on_hover_text("Re-read the config from disk")
                    .clicked()
                {
                    crate::engine::ocio::invalidate_config(colour.config.as_deref());
                    changed = true;
                }
                if colour.config.is_some() && ui.small_button("Bundled").clicked() {
                    colour.config = None;
                    changed = true;
                }
            });
            ui.end_row();

            ui.label(header("Working space"));
            ui.label(
                RichText::new(colour.scene_space.clone())
                    .size(theme::scaled(10.0))
                    .color(theme::TEXT_DIM),
            );
            ui.end_row();

            ui.label(header("Display"));
            ui.label(
                RichText::new(format!("{} / {}", colour.display, colour.view))
                    .size(theme::scaled(10.0))
                    .color(theme::TEXT_DIM),
            );
            ui.end_row();
        });

    if let Some(error) = error {
        ui.label(
            RichText::new(format!("Display falls back to gamma: {error}"))
                .size(theme::scaled(9.0))
                .color(theme::RED),
        );
    } else if colour.ocio {
        ui.label(
            RichText::new(
                "Display and view are switchable from the viewer toolbar. \
                 EXR output stays scene-linear; PNG, TIFF, TGA, DPX and movies use this transform.",
            )
            .size(theme::scaled(9.0))
            .color(theme::TEXT_FAINT),
        );
    } else {
        ui.label(
            RichText::new("Off: the viewer and 8-bit output use the built-in sRGB curve and gamma.")
                .size(theme::scaled(9.0))
                .color(theme::TEXT_FAINT),
        );
    }

    if changed {
        colour.normalise();
    }
    changed
}

/// Move just off the current preset so the Custom row becomes active and its
/// numeric field is shown. The tolerance in `fps_preset_name` is 0.001, so a
/// hundredth is enough without changing the apparent frame rate.
fn custom_fps_value(fps: f32) -> f32 {
    let fps = fps.clamp(1.0, 120.0);
    if fps + 0.01 <= 120.0 {
        fps + 0.01
    } else {
        fps - 0.01
    }
}

/// Shared FPS menu: standard delivery rates plus a numeric Custom entry.
pub fn fps_selector(ui: &mut egui::Ui, id: impl std::hash::Hash, fps: &mut f32) -> bool {
    let mut changed = false;
    let name = Format::fps_preset_name(*fps).to_string();
    egui::ComboBox::from_id_salt(id)
        .width(150.0)
        .selected_text(name.clone())
        .show_ui(ui, |ui| {
            let is_custom = name == "Custom";
            if ui.selectable_label(is_custom, "Custom").clicked() {
                if !is_custom {
                    *fps = custom_fps_value(*fps);
                    changed = true;
                }
                ui.close_menu();
            }
            for (label, value) in Format::FPS_PRESETS {
                if ui.selectable_label(name == *label, *label).clicked() {
                    *fps = *value;
                    changed = true;
                    ui.close_menu();
                }
            }
        });
    if name == "Custom"
        && ui
            .add(
                DragValue::new(fps)
                    .speed(0.1)
                    .range(1.0..=120.0)
                    .suffix(" fps"),
            )
            .changed()
    {
        changed = true;
    }
    changed
}

fn header(text: &str) -> RichText {
    RichText::new(text)
        .size(theme::scaled(10.0))
        .strong()
        .color(theme::TEXT_DIM)
}

fn megapixels(fmt: &Format) -> String {
    format!("{:.2}", fmt.width as f32 * fmt.height as f32 / 1_000_000.0)
}

fn suggested_filename(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{}.noda", if stem.is_empty() { "project" } else { &stem })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_custom_fps_reveals_the_numeric_field() {
        for preset in Format::FPS_PRESETS {
            let custom = custom_fps_value(preset.1);
            assert_eq!(Format::fps_preset_name(custom), "Custom");
            assert!((custom - preset.1).abs() <= 0.02);
        }
        assert_eq!(Format::fps_preset_name(custom_fps_value(47.25)), "Custom");
    }

    #[test]
    fn suggested_file_names_are_safe() {
        assert_eq!(suggested_filename("Shot 01"), "Shot_01.noda");
        assert_eq!(suggested_filename(""), "project.noda");
        assert_eq!(suggested_filename("a/b"), "a_b.noda");
    }
}
