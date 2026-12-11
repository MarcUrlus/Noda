//! Application preferences window, opened from the Edit menu.

use std::path::PathBuf;

use egui::{DragValue, RichText, TextEdit};

use crate::model::Preferences;
use crate::ui::theme;

/// Draw the Preferences window body. Returns true when a setting changed.
pub fn show(ui: &mut egui::Ui, prefs: &mut Preferences) -> bool {
    let mut changed = false;
    egui::ScrollArea::vertical()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.label(header("AUTOSAVE"));
            egui::Grid::new("preferences-autosave-grid")
                .num_columns(2)
                .spacing([10.0, 5.0])
                .show(ui, |ui| {
                    ui.label(label("Enabled"));
                    changed |= ui.checkbox(&mut prefs.autosave_enabled, "").changed();
                    ui.end_row();

                    ui.label(label("Interval"));
                    ui.horizontal(|ui| {
                        let response = ui.add_enabled(
                            prefs.autosave_enabled,
                            DragValue::new(&mut prefs.autosave_interval_secs)
                                .speed(1.0)
                                .range(10..=3600)
                                .suffix(" s"),
                        );
                        changed |= response.changed();
                        ui.label(
                            RichText::new("minimum 10 s, maximum 1 h")
                                .size(theme::scaled(9.0))
                                .color(theme::TEXT_FAINT),
                        );
                    });
                    ui.end_row();
                });

            ui.add_space(8.0);
            ui.separator();
            ui.label(header("PARAMETERS"));
            egui::Grid::new("preferences-parameters-grid")
                .num_columns(2)
                .spacing([10.0, 5.0])
                .show(ui, |ui| {
                    ui.label(label("Parameter tooltips"));
                    changed |= ui.checkbox(&mut prefs.param_tooltips, "").changed();
                    ui.end_row();
                });
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Hover a parameter title in the inspector to read what it does. Disable this if the hover text gets in your way while scrubbing controls.",
                )
                .size(theme::scaled(9.5))
                .color(theme::TEXT_FAINT),
            );

            ui.add_space(8.0);
            ui.separator();
            ui.label(header("BACKUPS"));
            egui::Grid::new("preferences-backup-grid")
                .num_columns(2)
                .spacing([10.0, 5.0])
                .show(ui, |ui| {
                    ui.label(label("Keep"));
                    ui.horizontal(|ui| {
                        changed |= ui
                            .add(
                                DragValue::new(&mut prefs.backup_count)
                                    .speed(1.0)
                                    .range(0..=50)
                                    .suffix(" files"),
                            )
                            .changed();
                        ui.label(
                            RichText::new("0 disables rotating backups")
                                .size(theme::scaled(9.0))
                                .color(theme::TEXT_FAINT),
                        );
                    });
                    ui.end_row();

                    ui.label(label("On manual save"));
                    changed |= ui.checkbox(&mut prefs.backup_on_manual_save, "").changed();
                    ui.end_row();

                    ui.label(label("Folder"));
                    ui.horizontal(|ui| {
                        let mut text = prefs
                            .backup_dir
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default();
                        let response = ui.add(
                            TextEdit::singleline(&mut text)
                                .desired_width(220.0)
                                .hint_text("Same folder as the project"),
                        );
                        if response.changed() {
                            prefs.backup_dir = if text.trim().is_empty() {
                                None
                            } else {
                                Some(PathBuf::from(text))
                            };
                            changed = true;
                        }
                        if ui
                            .small_button("…")
                            .on_hover_text("Choose a backup folder")
                            .clicked()
                        {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                prefs.backup_dir = Some(dir);
                                changed = true;
                            }
                        }
                        if ui
                            .small_button("Default")
                            .on_hover_text("Store backups beside each project")
                            .clicked()
                        {
                            prefs.backup_dir = None;
                            changed = true;
                        }
                    });
                    ui.end_row();
                });

            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Backups are timestamped .nodabckp copies of the previous saved version. \
                     Only the newest files for each project are kept. Noda's existing .bak \
                     recovery copy is unchanged.",
                )
                .size(theme::scaled(9.5))
                .color(theme::TEXT_FAINT),
            );
        });

    if changed {
        prefs.normalise();
    }
    changed
}

fn header(text: &str) -> RichText {
    RichText::new(text)
        .size(theme::scaled(9.0))
        .strong()
        .color(theme::TEXT_FAINT)
}

fn label(text: &str) -> RichText {
    RichText::new(text)
        .size(theme::scaled(10.0))
        .strong()
        .color(theme::TEXT_DIM)
}
