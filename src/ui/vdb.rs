//! VDB Volume inspector panel: look presets, source-grid menus, placement
//! actions and preview status.
//!
//! The generic parameter grid below renders the detailed Smoke, Fire and
//! Preview drawers. This panel first puts the choices that do not map to one
//! slider: a starting look, the scalar grids actually present in the current
//! frame, and the stage-2 placement actions.

use std::path::Path;

use egui::RichText;

use crate::engine::scene::CubeReference;
use crate::model::{Node, Value};

use super::params::{
    apply_vdb_placement, auto_key_edit, set_node_float, set_node_text, vdb_fit_target,
    vdb_placement_editable, vdb_reference_grid,
};
use super::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VolumePreset {
    Neutral,
    Smoke,
    FireSmoke,
}

impl VolumePreset {
    fn label(self) -> &'static str {
        match self {
            Self::Neutral => "Neutral",
            Self::Smoke => "Smoke",
            Self::FireSmoke => "Fire + Smoke",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Neutral => {
                "Neutral grey smoke and white fire: a plain base for grading. Placement, \
                 density and opacity are unchanged."
            }
            Self::Smoke => {
                "Grey smoke with emission switched off. Placement, density and opacity are \
                 unchanged."
            }
            Self::FireSmoke => {
                "The legacy warm fire tint with smoke visible around it. Placement, density \
                 and opacity are unchanged."
            }
        }
    }
}

/// Apply a starting look. Placement, density scale, normalization and quality
/// are deliberately untouched: a preset changes tint and emission only.
pub(crate) fn apply_preset(
    node: &mut Node,
    preset: VolumePreset,
    frame: i32,
    auto_key: bool,
) -> bool {
    let (smoke, fire, gain, intensity) = match preset {
        VolumePreset::Neutral => (
            [0.5, 0.5, 0.5, 1.0],
            [1.0, 1.0, 1.0, 1.0],
            1.0,
            1.0,
        ),
        VolumePreset::Smoke => (
            [0.35, 0.37, 0.40, 1.0],
            [1.0, 0.42, 0.09, 1.0],
            0.0,
            0.0,
        ),
        VolumePreset::FireSmoke => (
            [0.18, 0.20, 0.24, 1.0],
            [1.0, 0.42, 0.09, 1.0],
            2.0,
            1.0,
        ),
    };
    let mut changed = false;
    changed |= set_enum(node, "emission_mode", 0, frame, auto_key);
    changed |= set_color(node, "smoke_color", smoke, frame, auto_key);
    changed |= set_color(node, "fire_color", fire, frame, auto_key);
    changed |= set_node_float(node, "emission_gain", gain, frame, auto_key);
    changed |= set_node_float(node, "fire_intensity", intensity, frame, auto_key);
    changed
}

fn set_enum(node: &mut Node, key: &str, value: usize, frame: i32, auto_key: bool) -> bool {
    if let Some(p) = node.param_mut(key) {
        if p.value == Value::Enum(value) {
            return false;
        }
        let before = p.value.clone();
        p.value = Value::Enum(value);
        let _ = auto_key_edit(p, frame, auto_key, &before);
        true
    } else {
        false
    }
}

fn set_color(node: &mut Node, key: &str, value: [f32; 4], frame: i32, auto_key: bool) -> bool {
    if let Some(p) = node.param_mut(key) {
        if p.value == Value::Color(value) {
            return false;
        }
        let before = p.value.clone();
        p.value = Value::Color(value);
        let _ = auto_key_edit(p, frame, auto_key, &before);
        true
    } else {
        false
    }
}

/// Header-only grid descriptor used by the source-grid menus. Trees are not
/// decoded here, so switching frames stays cheap even for large sequences.
#[derive(Clone, Debug)]
struct GridEntry {
    name: String,
    kind: String,
    /// True for scalar and vector float grids, the ones the raymarcher decodes.
    sampled: bool,
    /// True for a three-component grid such as `velocity`.
    vector: bool,
}

fn probe_grids(path: &str) -> Result<Vec<GridEntry>, String> {
    let metas = vdb::io::read_grid_metadata(path).map_err(|error| error.to_string())?;
    Ok(metas
        .into_iter()
        .map(|meta| {
            let kind = meta
                .descriptor
                .value_type()
                .unwrap_or(meta.descriptor.grid_type.as_str())
                .to_string();
            let vector = matches!(
                meta.descriptor.grid_type.as_str(),
                "Tree_vec3s_5_4_3" | "Tree_vec3d_5_4_3" | "Tree_vec3i_5_4_3"
            );
            let sampled = meta.descriptor.grid_type == "Tree_float_5_4_3" || vector;
            let name = match meta.metadata.get("name") {
                Some(vdb::MetaValue::String(name)) if !name.is_empty() => name.clone(),
                _ => meta.descriptor.grid_name.clone(),
            };
            GridEntry {
                name,
                kind,
                sampled,
                vector,
            }
        })
        .collect())
}

/// Resolve this frame's file and read its grid descriptors, cached per node
/// and resolved path so the inspector does not re-open the header every paint.
fn grids_for_frame(
    ui: &egui::Ui,
    node: &Node,
    frame: i32,
) -> (String, Result<Vec<GridEntry>, String>) {
    let resolved = crate::engine::scene::vdb_frame_path(
        &node.t("path"),
        node.b("sequence"),
        node.i("seq_first"),
        node.i("seq_last"),
        node.i("seq_step").max(1),
        node.i("seq_start"),
        frame,
    );
    let id = egui::Id::new(("vdb_grid_probe", node.id));
    if let Some((cached_path, cached)) =
        ui.data(|data| data.get_temp::<(String, Result<Vec<GridEntry>, String>)>(id))
    {
        if cached_path == resolved {
            return (resolved, cached);
        }
    }
    let result = if resolved.trim().is_empty() {
        Err("No VDB file selected.".to_string())
    } else {
        probe_grids(&resolved)
    };
    ui.data_mut(|data| data.insert_temp(id, (resolved.clone(), result.clone())));
    (resolved, result)
}

#[allow(clippy::too_many_arguments)]
fn grid_combo(
    ui: &mut egui::Ui,
    node: &mut Node,
    key: &str,
    label: &str,
    options: &[&GridEntry],
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
) {
    let current = node.t(key);
    let mut selected = current.clone();
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(theme::scaled(9.0)));
        egui::ComboBox::from_id_salt(("vdb-grid", node.id, key))
            .width(150.0)
            .selected_text(if current.is_empty() {
                "(none)"
            } else {
                current.as_str()
            })
            .show_ui(ui, |ui| {
                if ui.selectable_label(current.is_empty(), "(none)").clicked() {
                    selected.clear();
                }
                for entry in options {
                    if ui
                        .selectable_label(current == entry.name, &entry.name)
                        .clicked()
                    {
                        selected = entry.name.clone();
                    }
                }
            });
    });
    if selected != current && set_node_text(node, key, selected, frame, auto_key) {
        *changed = true;
    }
}

fn placement_controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    frame: i32,
    auto_key: bool,
    changed: &mut bool,
    fit_reference: Option<&CubeReference>,
) {
    let status_id = egui::Id::new(("vdb_reference_status", node.id));
    let placement_editable = vdb_placement_editable(node);
    let (target, target_label, from_cube) =
        vdb_fit_target(fit_reference, node.f("vdb_fit_size"));
    let density_editable = ["vdb_density_mode", "vdb_density_reference"]
        .iter()
        .all(|key| {
            node.param(key)
                .is_some_and(|p| p.keys.is_empty() && p.expression.is_none())
        });
    let (mut fit, mut density_ref) = (false, false);
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                placement_editable,
                egui::Button::new("Keep Source Scale").small(),
            )
            .on_hover_text(
                "Reset unanimated Scale to 1 and Translate to 0; keep the selected up axis.",
            )
            .clicked()
        {
            apply_vdb_placement(node, None, frame, target, &target_label, false);
            *changed = true;
            ui.data_mut(|d| d.insert_temp(status_id, String::new()));
        }
        fit = ui
            .add_enabled(placement_editable, egui::Button::new("Fit to Scene").small())
            .on_hover_text(format!(
                "Centre a non-empty reference frame near scene origin at the scene \
                 reference size ({target_label}). Save its pivot for the whole sequence."
            ))
            .clicked();
        density_ref = ui
            .add_enabled(
                density_editable,
                egui::Button::new("Use Frame Density Peak").small(),
            )
            .on_hover_text(
                "Capture one frame's density peak. Later frames are not renormalized \
                 individually.",
            )
            .clicked();
    });
    if fit || density_ref {
        let status = match vdb_reference_grid(node, frame) {
            Some((reference, grid)) if fit => {
                apply_vdb_placement(
                    node,
                    Some((&grid, reference)),
                    frame,
                    target,
                    &target_label,
                    from_cube,
                );
                *changed = true;
                format!("Fit from timeline frame {reference} · {target_label}")
            }
            Some((reference, grid)) => match grid
                .min_max()
                .map(|(_, p)| p)
                .filter(|p| p.is_finite() && *p > 1e-8)
            {
                Some(peak) => {
                    node.param_mut("vdb_density_mode").unwrap().value = Value::Enum(1);
                    set_node_float(node, "vdb_density_reference", peak, frame, false);
                    *changed = true;
                    format!("Density peak {peak:.5} from timeline frame {reference}")
                }
                None => "Reference grid has no positive density peak".into(),
            },
            None => {
                "No readable non-empty density grid at or just after this frame. Try a later \
                 frame."
                    .into()
            }
        };
        ui.data_mut(|d| d.insert_temp(status_id, status));
    }
    match fit_reference {
        Some(cube) => {
            ui.label(
                RichText::new(format!("Import target: {} · {:.2} units", cube.name, cube.size))
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_DIM),
            );
        }
        None => {
            ui.label(
                RichText::new(format!(
                    "Import target: {target_label} (no visible Cube Model3D in the scene)"
                ))
                .size(theme::scaled(9.0))
                .color(theme::TEXT_DIM),
            );
        }
    }
    if node.e("vdb_placement") == 2 {
        let reference = node.t("vdb_fit_reference");
        if !reference.is_empty() {
            ui.label(
                RichText::new(format!("Fit reference: {reference}"))
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_DIM),
            );
        }
    }
    if !placement_editable {
        ui.label(
            RichText::new(
                "Placement actions are disabled on animated or expression-driven transforms.",
            )
            .size(theme::scaled(9.0))
            .color(theme::TEXT_DIM),
        );
    }
    if let Some(status) = ui
        .data(|d| d.get_temp::<String>(status_id))
        .filter(|s| !s.is_empty())
    {
        ui.label(
            RichText::new(status)
                .size(theme::scaled(9.0))
                .color(theme::TEXT_DIM),
        );
    }
    // `auto_key` is accepted for symmetry with the other VDB actions; the
    // placement buttons write plain values because they are one-shot resets.
    let _ = auto_key;
}

/// Draw the VDB panel above the generic parameter grid.
pub(crate) fn inspector(
    ui: &mut egui::Ui,
    node: &mut Node,
    frame: i32,
    auto_key: &mut bool,
    changed: &mut bool,
    status: Option<&str>,
    fit_reference: Option<&CubeReference>,
) {
    ui.add_space(4.0);

    theme::section_label(ui, "Volume Look");
    ui.horizontal_wrapped(|ui| {
        for preset in [
            VolumePreset::Neutral,
            VolumePreset::Smoke,
            VolumePreset::FireSmoke,
        ] {
            if ui
                .small_button(preset.label())
                .on_hover_text(preset.help())
                .clicked()
                && apply_preset(node, preset, frame, *auto_key)
            {
                *changed = true;
            }
        }
    });

    theme::section_label(ui, "Source Grids");
    let (resolved, grids) = grids_for_frame(ui, node, frame);
    let file_name = Path::new(&resolved)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(resolved.as_str());
    ui.label(
        RichText::new(format!("Frame {frame}: {file_name}"))
            .size(theme::scaled(9.0))
            .color(theme::TEXT_DIM),
    );
    match &grids {
        Ok(entries) => {
            let summary = entries
                .iter()
                .map(|grid| {
                    let mut text = format!("{} · {}", grid.name, grid.kind);
                    if !grid.sampled {
                        text.push_str(" (not sampled)");
                    }
                    text
                })
                .collect::<Vec<_>>()
                .join(", ");
            ui.label(
                RichText::new(summary)
                    .size(theme::scaled(8.5))
                    .color(theme::TEXT_FAINT),
            );
            let scalar: Vec<&GridEntry> = entries
                .iter()
                .filter(|grid| grid.sampled && !grid.vector)
                .collect();
            let vector: Vec<&GridEntry> = entries
                .iter()
                .filter(|grid| grid.sampled && grid.vector)
                .collect();
            grid_combo(
                ui,
                node,
                "density_grid",
                "Density Grid",
                &scalar,
                frame,
                *auto_key,
                changed,
            );
            grid_combo(
                ui,
                node,
                "emission_grid",
                "Emission Grid",
                &scalar,
                frame,
                *auto_key,
                changed,
            );
            match node.e("emission_mode") {
                1 => {
                    grid_combo(
                        ui,
                        node,
                        "temperature_grid",
                        "Temperature Grid",
                        &scalar,
                        frame,
                        *auto_key,
                        changed,
                    );
                }
                2 => {
                    grid_combo(
                        ui,
                        node,
                        "red_grid",
                        "Red Grid",
                        &scalar,
                        frame,
                        *auto_key,
                        changed,
                    );
                    grid_combo(
                        ui,
                        node,
                        "green_grid",
                        "Green Grid",
                        &scalar,
                        frame,
                        *auto_key,
                        changed,
                    );
                    grid_combo(
                        ui,
                        node,
                        "blue_grid",
                        "Blue Grid",
                        &scalar,
                        frame,
                        *auto_key,
                        changed,
                    );
                }
                _ => {}
            }
            if !vector.is_empty() {
                grid_combo(
                    ui,
                    node,
                    "vdb_vector_grid",
                    "Velocity Grid",
                    &vector,
                    frame,
                    *auto_key,
                    changed,
                );
            }
            let has_scalar = |name: &str| scalar.iter().any(|grid| grid.name.eq_ignore_ascii_case(name));
            let density = node.t("density_grid");
            if !has_scalar(&density) {
                ui.label(
                    RichText::new(format!(
                        "Density grid '{density}' is missing or not a scalar float grid; the \
                         volume will be empty."
                    ))
                    .size(theme::scaled(9.0))
                    .color(theme::RED),
                );
            }
            let emission = node.t("emission_grid");
            if !emission.trim().is_empty() && !has_scalar(&emission) {
                ui.label(
                    RichText::new(format!(
                        "Emission grid '{emission}' not found; smoke only."
                    ))
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_DIM),
                );
            }
            if node.e("emission_mode") == 1 {
                let temperature = node.t("temperature_grid");
                if !has_scalar(&temperature) {
                    ui.label(
                        RichText::new(format!(
                            "Temperature grid '{temperature}' not found; Heat tint fallback."
                        ))
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_DIM),
                    );
                }
            }
            if node.e("emission_mode") == 2
                && ["red_grid", "green_grid", "blue_grid"]
                    .iter()
                    .any(|key| !has_scalar(&node.t(key)))
            {
                ui.label(
                    RichText::new("RGB Grids needs three scalar grids; Heat tint fallback.")
                        .size(theme::scaled(9.0))
                        .color(theme::TEXT_DIM),
                );
            }
        }
        Err(error) => {
            ui.label(
                RichText::new(error)
                    .size(theme::scaled(9.0))
                    .color(theme::RED),
            );
        }
    }

    theme::section_label(ui, "Placement");
    placement_controls(ui, node, frame, *auto_key, changed, fit_reference);

    theme::section_label(ui, "Render Status");
    match status {
        Some(status) if !status.trim().is_empty() => {
            ui.label(
                RichText::new(status)
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_DIM),
            );
        }
        _ => {
            ui.label(
                RichText::new("No VDB render status yet; render the scene once.")
                    .size(theme::scaled(9.0))
                    .color(theme::TEXT_FAINT),
            );
        }
    }
    ui.label(
        RichText::new(
            "Smoke is lit by scene lights and HDRI when Scene Light Response is above 0, \
             self-shadowed by its own density, and blocked by shadow-casting meshes. Fire \
             emission stays self-lit. Opaque geometry occludes the volume. A newly chosen \
             VDB file is fitted to the scene's visible Cube Model3D (or 2 units without one) \
             when Auto Fit on Import is on.",
        )
        .size(theme::scaled(8.5))
        .color(theme::TEXT_FAINT),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NodeKind;

    #[test]
    fn presets_change_tint_and_emission_but_not_placement_or_density() {
        let mut node = Node::new(1, NodeKind::VdbIn, "Smoke".into(), [0.0, 0.0]);
        for (key, value) in [
            ("density_scale", Value::Float(14.0)),
            ("scale", Value::Float(0.25)),
            ("translate_x", Value::Float(3.0)),
            ("vdb_density_mode", Value::Enum(1)),
        ] {
            node.param_mut(key).unwrap().value = value;
        }
        assert!(apply_preset(&mut node, VolumePreset::Smoke, 0, false));
        assert_eq!(node.e("emission_mode"), 0);
        assert_eq!(node.f("emission_gain"), 0.0);
        assert_eq!(node.f("fire_intensity"), 0.0);
        assert_eq!(node.c("smoke_color"), [0.35, 0.37, 0.40, 1.0]);
        assert_eq!(node.f("density_scale"), 14.0, "preset must not change opacity");
        assert_eq!(node.f("scale"), 0.25, "preset must not rescale the volume");
        assert_eq!(node.f("translate_x"), 3.0);
        assert_eq!(node.e("vdb_density_mode"), 1);

        assert!(apply_preset(&mut node, VolumePreset::FireSmoke, 0, false));
        assert_eq!(node.c("fire_color"), [1.0, 0.42, 0.09, 1.0]);
        assert_eq!(node.f("emission_gain"), 2.0);
        assert_eq!(node.f("fire_intensity"), 1.0);
        // Applying the same preset again is a no-op for the dirty flag.
        assert!(!apply_preset(&mut node, VolumePreset::FireSmoke, 0, false));
    }

    #[test]
    fn fit_to_scene_uses_the_cube_reference_size() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/vdb/smallCampfire_0000.vdb");
        let frame = crate::engine::scene::volume::load_frame(&path, 0).expect("fixture reads");
        let grid = frame.grid("density").expect("density grid");
        let mut node = Node::new(1, NodeKind::VdbIn, "Smoke".into(), [0.0, 0.0]);
        assert!(node.b("vdb_auto_fit"), "auto fit is on by default");
        node.param_mut("coordinate_system").unwrap().value = Value::Enum(1);

        let cube = CubeReference { name: "Cube1".into(), size: 6.0 };
        let (target, label, from_cube) = vdb_fit_target(Some(&cube), node.f("vdb_fit_size"));
        assert_eq!(target, 6.0);
        assert_eq!(label, "Cube1 (6.00 u)");
        assert!(from_cube);
        apply_vdb_placement(&mut node, Some((grid, 3)), 0, target, &label, from_cube);
        assert_eq!(node.e("vdb_placement"), 2);
        assert_eq!(node.t("vdb_fit_reference"), "timeline frame 3 · Cube1 (6.00 u)");
        assert_eq!(node.f("vdb_fit_size"), 6.0, "the Cube size is remembered");
        let expected = crate::engine::scene::volume::import_fit_to(
            &grid.transform, grid.bbox_min, grid.bbox_max, 1, 6.0,
        );
        assert!((node.f("scale") - expected.0).abs() < 1e-6, "{}", node.f("scale"));

        // The Cube can now leave the scene: the stored reference size keeps
        // deciding the standard size.
        let (remembered, remembered_label, from_cube) =
            vdb_fit_target(None, node.f("vdb_fit_size"));
        assert_eq!(remembered, 6.0);
        assert_eq!(remembered_label, "reference 6.00 u");
        assert!(!from_cube);
        apply_vdb_placement(&mut node, Some((grid, 4)), 0, remembered, &remembered_label, false);
        assert_eq!(node.t("vdb_fit_reference"), "timeline frame 4 · reference 6.00 u");
        assert_eq!(node.f("scale"), expected.0);

        // A fresh node without a Cube uses the legacy 2-unit default.
        let fresh = Node::new(2, NodeKind::VdbIn, "Smoke2".into(), [0.0, 0.0]);
        let (fallback, fallback_label, from_cube) = vdb_fit_target(None, fresh.f("vdb_fit_size"));
        assert_eq!(fallback, crate::engine::scene::volume::IMPORT_TARGET_SIZE);
        assert_eq!(fallback_label, "default 2.00 u");
        assert!(!from_cube);
        apply_vdb_placement(&mut node, Some((grid, 0)), 0, fallback, &fallback_label, false);
        assert_eq!(node.t("vdb_fit_reference"), "timeline frame 0 · default 2.00 u");
        assert!(
            node.f("scale") < expected.0,
            "2 units must shrink the volume more than a 6-unit Cube"
        );

        // Keep Source Scale clears the reference note.
        apply_vdb_placement(&mut node, None, 0, target, &label, false);
        assert_eq!(node.e("vdb_placement"), 1);
        assert_eq!(node.f("scale"), 1.0);
        assert_eq!(node.t("vdb_fit_reference"), "");
        assert_eq!(node.f("vdb_fit_size"), 6.0, "resets never forget the size");
    }

    #[test]
    fn grid_probe_lists_the_campfire_grids_and_marks_them_scalar() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/vdb/smallCampfire_0000.vdb");
        let grids = probe_grids(&path.to_string_lossy()).expect("fixture metadata reads");
        let names: Vec<&str> = grids.iter().map(|grid| grid.name.as_str()).collect();
        assert!(names.contains(&"density"), "{names:?}");
        assert!(names.contains(&"flames"), "{names:?}");
        assert!(grids.iter().all(|grid| grid.sampled));
    }
}
