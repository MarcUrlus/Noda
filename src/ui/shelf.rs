use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use egui::{Color32, FontId, Pos2, Rect, RichText, Sense, Vec2};

use crate::model::custools::{self, LibraryEntry};
use crate::model::{Category, NodeKind};
use crate::ui::{theme, Action};

/// Shelf artwork was too small to read at the default zoom. The multiplier is
/// a persisted preference so the artist can compare sizes without a rebuild;
/// the tile, artwork, inset, accent strip and fallback glyph all scale by it.
const BASE_TILE_WIDTH: f32 = 64.0;
const BASE_TILE_HEIGHT: f32 = 58.0;
const BASE_ICON_HEIGHT: f32 = 36.0;
const BASE_LABEL_OFFSET: f32 = 44.0;
const BASE_ICON_INSET: f32 = 2.0;
const BASE_GLYPH_SIZE: f32 = 13.0;

/// `(tile size, icon area height, label baseline offset, image inset, glyph size)`.
fn scaled_tile_geometry(icon_scale: f32) -> (Vec2, f32, f32, f32, f32) {
    let scale = icon_scale.clamp(1.0, 3.0);
    let icon_h = BASE_ICON_HEIGHT * scale;
    let size = Vec2::new(
        BASE_TILE_WIDTH * scale,
        icon_h + (BASE_TILE_HEIGHT - BASE_ICON_HEIGHT),
    );
    (
        size,
        icon_h,
        BASE_LABEL_OFFSET + (icon_h - BASE_ICON_HEIGHT),
        BASE_ICON_INSET * scale,
        BASE_GLYPH_SIZE * scale,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OfxGroupMode {
    Vendor,
    Type,
    Flat,
}

impl OfxGroupMode {
    fn label(self) -> &'static str {
        match self {
            OfxGroupMode::Vendor => "Vendor",
            OfxGroupMode::Type => "Type",
            OfxGroupMode::Flat => "Flat",
        }
    }
}

#[derive(Clone)]
pub struct ShelfState {
    pub category: Category,
    pub ofx_filter: String,
    pub show_custools: bool,
    ofx_group: OfxGroupMode,
    custools: Vec<LibraryEntry>,
    custools_scanned: bool,
    custools_project: Option<PathBuf>,
    icons: HashMap<NodeKind, egui::TextureHandle>,
}

impl Default for ShelfState {
    fn default() -> Self {
        ShelfState {
            category: Category::Color,
            ofx_filter: String::new(),
            show_custools: false,
            ofx_group: OfxGroupMode::Vendor,
            custools: Vec::new(),
            custools_scanned: false,
            custools_project: None,
            icons: HashMap::new(),
        }
    }
}

pub fn show(
    ui: &mut egui::Ui,
    st: &mut ShelfState,
    actions: &mut Vec<Action>,
    project_dir: Option<&Path>,
    icon_scale: f32,
) {
    // ---- category tabs --------------------------------------------------
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for cat in Category::ALL {
            let selected = st.category == cat;
            let text = egui::RichText::new(cat.name())
                .size(theme::scaled(10.5))
                .color(if selected {
                    Color32::WHITE
                } else {
                    theme::TEXT_DIM
                });
            let resp = ui
                .add(
                    egui::Button::new(text)
                        .fill(if selected {
                            theme::cat_color(cat)
                        } else {
                            Color32::from_rgb(50, 50, 50)
                        })
                        .min_size(Vec2::new(0.0, 20.0)),
                )
                .on_hover_text(format!("{} tools", cat.name()));
            if resp.clicked() {
                st.category = cat;
                st.show_custools = false;
            }
        }
        let selected = st.show_custools;
        let text = egui::RichText::new("Custools")
            .size(theme::scaled(10.5))
            .color(if selected {
                Color32::WHITE
            } else {
                theme::TEXT_DIM
            });
        if ui
            .add(
                egui::Button::new(text)
                    .fill(if selected {
                        theme::cat_color(Category::Other)
                    } else {
                        Color32::from_rgb(50, 50, 50)
                    })
                    .min_size(Vec2::new(0.0, 20.0)),
            )
            .on_hover_text("Reusable custom tools saved as .custools files")
            .clicked()
        {
            st.show_custools = !st.show_custools;
        }
    });

    // Icon size is a preference, not a build option: try the presets here and
    // the choice survives restarts in %APPDATA%\Noda\preferences.json.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.label(
            RichText::new("Icons")
                .size(theme::scaled(9.5))
                .color(theme::TEXT_DIM),
        );
        for preset in [1.0_f32, 1.5, 2.0, 3.0] {
            if ui
                .selectable_label(
                    (icon_scale - preset).abs() < 0.01,
                    RichText::new(format!("{preset}×")).size(theme::scaled(9.5)),
                )
                .on_hover_text(format!("Tool icons at {preset}× the original size"))
                .clicked()
            {
                actions.push(Action::SetToolIconScale(preset));
            }
        }
    });

    if st.show_custools {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Custom tool library")
                    .size(theme::scaled(10.0))
                    .color(theme::TEXT_DIM),
            );
            if ui.small_button("Reload").clicked() {
                st.custools_scanned = false;
            }
        });
    } else if st.category == Category::Ofx {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Filter")
                    .size(theme::scaled(10.0))
                    .color(theme::TEXT_DIM),
            );
            ui.add_sized(
                [180.0, 20.0],
                egui::TextEdit::singleline(&mut st.ofx_filter)
                    .hint_text("plugin name or identifier"),
            );
            ui.label(
                RichText::new("Group")
                    .size(theme::scaled(10.0))
                    .color(theme::TEXT_DIM),
            );
            egui::ComboBox::from_id_salt("ofx-group")
                .width(64.0)
                .selected_text(st.ofx_group.label())
                .show_ui(ui, |ui| {
                    for mode in [OfxGroupMode::Vendor, OfxGroupMode::Type, OfxGroupMode::Flat] {
                        ui.selectable_value(&mut st.ofx_group, mode, mode.label());
                    }
                });
        });
    }

    // ---- tool grid ------------------------------------------------------
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(2.0, 3.0);
            if st.show_custools {
                let current_project = project_dir.map(Path::to_path_buf);
                if st.custools_project != current_project {
                    st.custools_project = current_project;
                    st.custools_scanned = false;
                }
                if !st.custools_scanned {
                    st.custools = custools::scan(project_dir);
                    st.custools_scanned = true;
                }
                if st.custools.is_empty() {
                    ui.label(
                        RichText::new(
                            "No .custools files found. Use Edit > Save selection as Custool..., then place the file in a custools folder next to the project or in %APPDATA%\\Noda\\custools.",
                        )
                        .size(theme::scaled(9.5))
                        .color(theme::TEXT_DIM),
                    );
                } else {
                    ui.horizontal_wrapped(|ui| {
                        for entry in &st.custools {
                            let hover = if entry.description.trim().is_empty() {
                                entry.path.to_string_lossy().into_owned()
                            } else {
                                entry.description.clone()
                            };
                            if named_tile(
                                ui,
                                icon_scale,
                                &entry.name,
                                hover,
                                theme::cat_color(Category::Other),
                                None,
                            )
                            .clicked()
                            {
                                actions.push(Action::AddCustools(entry.path.clone()));
                            }
                        }
                    });
                }
            } else if st.category == Category::Ofx {
                let filter = st.ofx_filter.to_ascii_lowercase();
                let plugins: Vec<(String, String)> = crate::ofx::plugin_list()
                    .into_iter()
                    .filter(|(id, label)| {
                        filter.is_empty()
                            || id.to_ascii_lowercase().contains(&filter)
                            || label.to_ascii_lowercase().contains(&filter)
                    })
                    .collect();
                if plugins.is_empty() {
                    ui.label(
                        RichText::new(
                            "No OFX plugins found. Install plugins to the system OFX folder (e.g. C:\\Program Files\\Common Files\\OFX) or set OFX_PLUGIN_PATH.",
                        )
                        .size(theme::scaled(9.5))
                        .color(theme::TEXT_DIM),
                    );
                } else {
                    let groups = group_plugins(plugins, st.ofx_group);
                    for (name, items) in groups {
                        if st.ofx_group == OfxGroupMode::Flat {
                            plugin_buttons(ui, &items, actions, icon_scale);
                        } else {
                            let header = RichText::new(format!("{}  ({})", name, items.len()))
                                .size(theme::scaled(10.0))
                                .color(theme::TEXT);
                            egui::CollapsingHeader::new(header)
                                .id_salt(format!("ofx-group-{}", name))
                                .default_open(true)
                                .show(ui, |ui| plugin_buttons(ui, &items, actions, icon_scale));
                        }
                    }
                }
            } else {
                ui.horizontal_wrapped(|ui| {
                    for kind in NodeKind::creatable_of_category(st.category) {
                        if tile(ui, &mut st.icons, kind, icon_scale).clicked() {
                            actions.push(Action::AddNodeAuto(kind));
                        }
                    }
                });
            }
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "Click a tool to add it at the centre of the node view, or right-click empty canvas in the node view to add one where you point. Double-click a node to send it to the viewer.",
                )
                .size(theme::scaled(9.0))
                .color(Color32::from_rgb(104, 104, 104)),
            );
        });
}

fn plugin_buttons(
    ui: &mut egui::Ui,
    plugins: &[(String, String)],
    actions: &mut Vec<Action>,
    icon_scale: f32,
) {
    ui.horizontal_wrapped(|ui| {
        for (id, label) in plugins {
            let caption = if label.is_empty() {
                id.clone()
            } else {
                label.clone()
            };
            if named_tile(
                ui,
                icon_scale,
                &caption,
                id.clone(),
                theme::cat_color(Category::Other),
                None,
            )
            .clicked()
            {
                actions.push(Action::AddOfx(id.clone()));
            }
        }
    });
}

fn group_plugins(
    plugins: Vec<(String, String)>,
    mode: OfxGroupMode,
) -> Vec<(String, Vec<(String, String)>)> {
    let mut groups: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (id, label) in plugins {
        let name = match mode {
            OfxGroupMode::Vendor => ofx_vendor(&id),
            OfxGroupMode::Type => ofx_type(&id, &label),
            OfxGroupMode::Flat => String::new(),
        };
        groups.entry(name).or_default().push((id, label));
    }
    let mut out: Vec<_> = groups.into_iter().collect();
    for (_, items) in &mut out {
        items.sort_by(|a, b| {
            let a_label = if a.1.is_empty() { &a.0 } else { &a.1 };
            let b_label = if b.1.is_empty() { &b.0 } else { &b.1 };
            a_label.cmp(b_label).then(a.0.cmp(&b.0))
        });
    }
    out
}

/// Derive a human-friendly vendor from a reverse-DNS OFX identifier.
/// `fr.inria.openfx.ReadMisc` becomes `Inria`.
fn ofx_vendor(identifier: &str) -> String {
    let parts: Vec<&str> = identifier.split('.').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return "Other".into();
    }
    let lowered: Vec<String> = parts.iter().map(|p| p.to_ascii_lowercase()).collect();
    let marker = lowered
        .iter()
        .position(|p| matches!(p.as_str(), "openfx" | "ofx" | "plugins" | "plugin"));
    let raw = if let Some(pos) = marker {
        if pos > 0 {
            lowered[pos - 1].as_str()
        } else {
            lowered[0].as_str()
        }
    } else {
        let candidate = lowered
            .iter()
            .rev()
            .nth(1)
            .map(String::as_str)
            .unwrap_or(lowered[0].as_str());
        let generic = [
            "com", "net", "org", "fr", "eu", "uk", "de", "io", "sf", "www",
        ];
        if generic.contains(&candidate) {
            lowered[0].as_str()
        } else {
            candidate
        }
    };
    display_vendor(raw)
}

fn display_vendor(raw: &str) -> String {
    match raw {
        "cimg" => "CImg".into(),
        "fxarena" => "FXarena".into(),
        "gmic" => "GMIC".into(),
        "inria" => "Inria".into(),
        "sf" => "SourceForge".into(),
        "" => "Other".into(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => "Other".into(),
            }
        }
    }
}

/// Coarse heuristic used only for the optional Type folder view.
fn ofx_type(identifier: &str, label: &str) -> String {
    let text = format!("{} {}", identifier, label).to_ascii_lowercase();
    let rules: &[(&str, &str)] = &[
        ("text", "Text"),
        ("read", "Input"),
        ("reader", "Input"),
        ("loader", "Input"),
        ("import", "Input"),
        ("write", "Output"),
        ("export", "Output"),
        ("key", "Key"),
        ("matte", "Key"),
        ("chroma", "Key"),
        ("luma", "Key"),
        ("hue", "Color"),
        ("color", "Color"),
        ("colour", "Color"),
        ("gamma", "Color"),
        ("grade", "Color"),
        ("satur", "Color"),
        ("level", "Color"),
        ("modulate", "Color"),
        ("invert", "Color"),
        ("bright", "Color"),
        ("contrast", "Color"),
        ("hist", "Color"),
        ("curve", "Color"),
        ("balance", "Color"),
        ("transform", "Transform"),
        ("rotate", "Transform"),
        ("scale", "Transform"),
        ("resize", "Transform"),
        ("crop", "Transform"),
        ("flip", "Transform"),
        ("mirror", "Transform"),
        ("corner", "Transform"),
        ("perspective", "Transform"),
        ("tile", "Transform"),
        ("reflect", "Transform"),
        ("blur", "Filter"),
        ("sharpen", "Filter"),
        ("smooth", "Filter"),
        ("median", "Filter"),
        ("edge", "Filter"),
        ("plasma", "Filter"),
        ("noise", "Filter"),
        ("texture", "Filter"),
        ("swirl", "Filter"),
        ("wave", "Filter"),
        ("roll", "Filter"),
        ("polar", "Filter"),
        ("implode", "Filter"),
        ("charcoal", "Filter"),
        ("oilpaint", "Filter"),
        ("sketch", "Filter"),
        ("inpaint", "Filter"),
        ("matrix", "Filter"),
        ("guided", "Filter"),
    ];
    for (needle, name) in rules {
        if text.contains(needle) {
            return (*name).into();
        }
    }
    "Other".into()
}

/// One shelf tile with artwork or fallback initials. OFX plugins and
/// Custools entries go through the same layout as native tools, so changing
/// the icon-size preference affects every tool in the shelf.
fn named_tile(
    ui: &mut egui::Ui,
    icon_scale: f32,
    name: &str,
    hover: String,
    accent: Color32,
    texture: Option<&egui::TextureHandle>,
) -> egui::Response {
    let (size, icon_h, label_offset, inset, glyph_size) = scaled_tile_geometry(icon_scale);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter_at(rect);
    let icon = Rect::from_min_size(rect.min, Vec2::new(rect.width(), icon_h));

    let bg = if resp.is_pointer_button_down_on() {
        accent.gamma_multiply(0.9)
    } else if resp.hovered() {
        Color32::from_rgb(84, 84, 84)
    } else {
        Color32::from_rgb(52, 52, 52)
    };
    let scale = inset / BASE_ICON_INSET;
    p.rect_filled(icon, inset, bg);
    p.rect_filled(
        Rect::from_min_size(icon.min, Vec2::new(3.0 * scale, icon.height())),
        1.0,
        accent,
    );
    p.rect_stroke(
        icon,
        inset,
        egui::Stroke::new(1.0_f32, Color32::from_rgb(34, 34, 34)),
    );

    // The category letter used to be drawn here as a hotkey badge, but no
    // key was ever bound to it. An interface that advertises shortcuts that
    // do nothing erodes trust, so the badge is gone until a real binding is
    // added deliberately (the single-letter node shortcuts are already used).

    if let Some(texture) = texture {
        p.image(
            texture.id(),
            icon.shrink(inset),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        // Fallback for tools without supplied artwork: initials from the name.
        let glyph = glyph_for(name);
        p.text(
            Pos2::new(icon.center().x, icon.center().y + 2.0),
            egui::Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(theme::scaled(glyph_size)),
            Color32::from_rgb(238, 238, 238),
        );
    }

    // label
    let short: String = if name.chars().count() > 16 {
        let mut clipped: String = name.chars().take(15).collect();
        clipped.push('…');
        clipped
    } else {
        name.to_string()
    };
    p.text(
        Pos2::new(rect.center().x, rect.top() + label_offset),
        egui::Align2::CENTER_CENTER,
        short,
        FontId::proportional(theme::scaled(8.8)),
        theme::TEXT_DIM,
    );

    resp.on_hover_text(hover)
}

fn tile(
    ui: &mut egui::Ui,
    icons: &mut HashMap<NodeKind, egui::TextureHandle>,
    kind: NodeKind,
    icon_scale: f32,
) -> egui::Response {
    let name = kind.shelf_label().to_string();
    let hover = format!("{}\n{}", kind.display_name(), kind.describe());
    let accent = theme::cat_color(kind.category());
    let texture = icon_texture(ui.ctx(), icons, kind);
    named_tile(ui, icon_scale, &name, hover, accent, texture)
}

/// User-supplied tool artwork, embedded so the shelf works from any directory.
/// Some legacy filenames keep their original spelling (`Chekerboard`,
/// `IDistord`, `HeatDistorsion`).
fn icon_bytes(kind: NodeKind) -> Option<&'static [u8]> {
    match kind {
        NodeKind::Add => Some(include_bytes!("../../assets/Add.png")),
        NodeKind::AdjustHSV => Some(include_bytes!("../../assets/AdjustHSV.png")),
        NodeKind::Backdrop => Some(include_bytes!("../../assets/Backdrop.png")),
        NodeKind::Background => Some(include_bytes!("../../assets/Background.png")),
        NodeKind::Blur => Some(include_bytes!("../../assets/Blur.png")),
        NodeKind::Brightness => Some(include_bytes!("../../assets/Brightness.png")),
        NodeKind::Camera3D => Some(include_bytes!("../../assets/Camera3D.png")),
        NodeKind::CameraTracker3D => Some(include_bytes!("../../assets/CameraTracker3D.png")),
        NodeKind::Projector3D => Some(include_bytes!("../../assets/3D Projector.png")),
        NodeKind::Scene3D => Some(include_bytes!("../../assets/Scene3D.png")),
        NodeKind::ScanlineRender => Some(include_bytes!("../../assets/ScanlineRender.png")),
        NodeKind::RaytraceRender => Some(include_bytes!("../../assets/RaytraceRender.png")),
        NodeKind::Model3D => Some(include_bytes!("../../assets/Modele3D.png")),
        NodeKind::Material3D => Some(include_bytes!("../../assets/Material3D.png")),
        NodeKind::Card3D => Some(include_bytes!("../../assets/Card3D.png")),
        NodeKind::Checkerboard => Some(include_bytes!("../../assets/Chekerboard.png")),
        NodeKind::ChromaKey => Some(include_bytes!("../../assets/ChromaKey.png")),
        NodeKind::Clamp => Some(include_bytes!("../../assets/Clamp.png")),
        NodeKind::ColorCorrect => Some(include_bytes!("../../assets/ColorCorrect.png")),
        NodeKind::ColorLookup => Some(include_bytes!("../../assets/ColorLookup.png")),
        NodeKind::ColorSpace => Some(include_bytes!("../../assets/ColorSpace.png")),
        NodeKind::ColorSuppress => Some(include_bytes!("../../assets/ColorSuppress.png")),
        NodeKind::ColorWheel => Some(include_bytes!("../../assets/ColorWheel.png")),
        NodeKind::Compress => Some(include_bytes!("../../assets/Compress.png")),
        NodeKind::ContactSheet => Some(include_bytes!("../../assets/ContactSheets.png")),
        NodeKind::ContrastLum => Some(include_bytes!("../../assets/ContrastLum.png")),
        NodeKind::ContrastRGB => Some(include_bytes!("../../assets/ContrastRGB.png")),
        NodeKind::CornerPin => Some(include_bytes!("../../assets/CornerPin.png")),
        NodeKind::Crop => Some(include_bytes!("../../assets/Crop.png")),
        NodeKind::Cryptomatte => Some(include_bytes!("../../assets/Cryptomatte.png")),
        NodeKind::Custools => Some(include_bytes!("../../assets/Custools.png")),
        NodeKind::Defocus => Some(include_bytes!("../../assets/Defocus.png")),
        NodeKind::DeepToFlat => Some(include_bytes!("../../assets/DeepToFlat.png")),
        NodeKind::DeepFromFlat => Some(include_bytes!("../../assets/DeepFromFlat.png")),
        NodeKind::DeepMerge => Some(include_bytes!("../../assets/DeepMerge.png")),
        NodeKind::DeepCompress => Some(include_bytes!("../../assets/DeepCompress.png")),
        NodeKind::DeepHoldout => Some(include_bytes!("../../assets/DeepHoldout.png")),
        NodeKind::DeepTransform => Some(include_bytes!("../../assets/DeepTransform.png")),
        NodeKind::DeepBlur => Some(include_bytes!("../../assets/DeepBlur.png")),
        NodeKind::Degrain => Some(include_bytes!("../../assets/Degrain.png")),
        NodeKind::DepthMap => Some(include_bytes!("../../assets/DepthMap.png")),
        NodeKind::DiffKey => Some(include_bytes!("../../assets/DiffKey.png")),
        NodeKind::DrawMask => Some(include_bytes!("../../assets/DrawMask.png")),
        NodeKind::DirectionalBlur => Some(include_bytes!("../../assets/DirectionalBlur.png")),
        NodeKind::EdgeDetect => Some(include_bytes!("../../assets/EdgeDetect.png")),
        NodeKind::Erode => Some(include_bytes!("../../assets/Erode.png")),
        NodeKind::Expand => Some(include_bytes!("../../assets/Expand.png")),
        NodeKind::Fade => Some(include_bytes!("../../assets/Fade.png")),
        NodeKind::FileIn => Some(include_bytes!("../../assets/FileIn.png")),
        NodeKind::FileOut => Some(include_bytes!("../../assets/FileOut.png")),
        NodeKind::FilmLook => Some(include_bytes!("../../assets/FilmLook.png")),
        NodeKind::FrameHold => Some(include_bytes!("../../assets/FrameHold.png")),
        NodeKind::Gamma => Some(include_bytes!("../../assets/Gamma.png")),
        NodeKind::Godray => Some(include_bytes!("../../assets/GodRay.png")),
        NodeKind::Grade => Some(include_bytes!("../../assets/Grade.png")),
        NodeKind::Glow => Some(include_bytes!("../../assets/Glow.png")),
        NodeKind::GridWarp => Some(include_bytes!("../../assets/GridWarp.png")),
        NodeKind::Deform => Some(include_bytes!("../../assets/Deform.png")),
        NodeKind::HeatDistortion => Some(include_bytes!("../../assets/HeatDistorsion.png")),
        NodeKind::IDistort => Some(include_bytes!("../../assets/IDistord.png")),
        NodeKind::Invert => Some(include_bytes!("../../assets/Invert.png")),
        NodeKind::KeyMix => Some(include_bytes!("../../assets/KeyMix.png")),
        // The supplied artwork keeps its original "Distrosion" spelling.
        NodeKind::LensDistorsion => Some(include_bytes!("../../assets/LensDistrosion.png")),
        NodeKind::STMap => Some(include_bytes!("../../assets/STMap.png")),
        NodeKind::Light3D => Some(include_bytes!("../../assets/Light3D.png")),
        NodeKind::Lightwrap => Some(include_bytes!("../../assets/LightWrap.png")),
        NodeKind::LumaKey => Some(include_bytes!("../../assets/LumaKey.png")),
        NodeKind::Merge => Some(include_bytes!("../../assets/Merge.png")),
        NodeKind::MultiMerge => Some(include_bytes!("../../assets/MultiMerge.png")),
        NodeKind::Noise => Some(include_bytes!("../../assets/Noise.png")),
        NodeKind::Normalize => Some(include_bytes!("../../assets/Normalize.png")),
        NodeKind::NormalMap => Some(include_bytes!("../../assets/Normal Map Generator.png")),
        NodeKind::PlanarTracker => Some(include_bytes!("../../assets/PlanarTracker.png")),
        NodeKind::Precomp => Some(include_bytes!("../../assets/Precomp.png")),
        NodeKind::Premult => Some(include_bytes!("../../assets/Premult.png")),
        NodeKind::Ramp => Some(include_bytes!("../../assets/Ramp.png")),
        NodeKind::Relight2D => Some(include_bytes!("../../assets/Relight2D.png")),
        NodeKind::Relight3D => Some(include_bytes!("../../assets/Relight3D.png")),
        NodeKind::Reformat => Some(include_bytes!("../../assets/Reformat.png")),
        NodeKind::Retime => Some(include_bytes!("../../assets/Retime.png")),
        NodeKind::Roto => Some(include_bytes!("../../assets/Roto.png")),
        NodeKind::RotoBrush => Some(include_bytes!("../../assets/Wizam.png")),
        NodeKind::Saturation => Some(include_bytes!("../../assets/Saturation.png")),
        NodeKind::Sharpen => Some(include_bytes!("../../assets/Sharpen.png")),
        NodeKind::ChannelsManager => Some(include_bytes!("../../assets/ChannelsManager.png")),
        NodeKind::Soften => Some(include_bytes!("../../assets/Soften.png")),
        NodeKind::Speck => Some(include_bytes!("../../assets/Speck.png")),
        NodeKind::SpeckColor => Some(include_bytes!("../../assets/SpeckColor.png")),
        NodeKind::Switch => Some(include_bytes!("../../assets/Switch.png")),
        NodeKind::Text => Some(include_bytes!("../../assets/Text.png")),
        NodeKind::Text3D => Some(include_bytes!("../../assets/Text3D.png")),
        NodeKind::Particle3D => Some(include_bytes!("../../assets/Particle3D.png")),
        NodeKind::Tracking2D => Some(include_bytes!("../../assets/Tracking2D.png")),
        NodeKind::Transform => Some(include_bytes!("../../assets/Transform.png")),
        NodeKind::Transform3D => Some(include_bytes!("../../assets/Transform3D.png")),
        NodeKind::Unpremult => Some(include_bytes!("../../assets/Unpremult.png")),
        NodeKind::VdbIn => Some(include_bytes!("../../assets/VDB.png")),
        NodeKind::Viewer => Some(include_bytes!("../../assets/Viewer.png")),
        NodeKind::ZCompose => Some(include_bytes!("../../assets/ZCompose.png")),
        _ => None,
    }
}

fn icon_texture<'a>(
    ctx: &egui::Context,
    icons: &'a mut HashMap<NodeKind, egui::TextureHandle>,
    kind: NodeKind,
) -> Option<&'a egui::TextureHandle> {
    if !icons.contains_key(&kind) {
        let bytes = icon_bytes(kind)?;
        let decoded = image::load_from_memory(bytes).ok()?.to_rgba8();
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [decoded.width() as usize, decoded.height() as usize],
            decoded.as_raw(),
        );
        let texture = ctx.load_texture(
            format!("tool-icon-{}", kind.class_name()),
            color,
            egui::TextureOptions::LINEAR,
        );
        icons.insert(kind, texture);
    }
    icons.get(&kind)
}

/// Two-letter badge for a tool tile, derived from the capital letters of the
/// class name (`ColorWheel` → `CW`, `ContrastRGB` → `CR`). Names without a
/// second capital fall back to their first two letters (`Merge` → `ME`).
fn glyph_for(name: &str) -> String {
    let caps: Vec<char> = name.chars().filter(|c| c.is_ascii_uppercase()).collect();
    if caps.len() >= 2 {
        format!("{}{}", caps[0], caps[1])
    } else {
        name.chars().take(2).collect::<String>().to_uppercase()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_icons_scale_from_the_persisted_preference() {
        for scale in [1.0_f32, 1.5, 2.0, 3.0] {
            let (size, icon_h, label_offset, inset, glyph_size) = scaled_tile_geometry(scale);
            assert_eq!(icon_h, BASE_ICON_HEIGHT * scale);
            assert_eq!(size, Vec2::new(BASE_TILE_WIDTH * scale, icon_h + 22.0));
            assert_eq!(label_offset, BASE_LABEL_OFFSET + icon_h - BASE_ICON_HEIGHT);
            assert_eq!(inset, BASE_ICON_INSET * scale);
            assert_eq!(glyph_size, BASE_GLYPH_SIZE * scale);
            // The texture rectangle loses the inset on both sides; the painted
            // artwork is still exactly `scale` times the original image.
            assert_eq!(
                (size.x - 2.0 * inset) / (BASE_TILE_WIDTH - 2.0 * BASE_ICON_INSET),
                scale
            );
            assert_eq!(
                (icon_h - 2.0 * inset) / (BASE_ICON_HEIGHT - 2.0 * BASE_ICON_INSET),
                scale
            );
        }
        // 3x is exactly double the 1.5x default shipped in the previous build.
        let (at_default, default_icon_h, ..) = scaled_tile_geometry(1.5);
        let (at_double, double_icon_h, ..) = scaled_tile_geometry(3.0);
        assert_eq!(at_double.x / at_default.x, 2.0);
        assert_eq!(double_icon_h / default_icon_h, 2.0);
        // The label band is fixed, so tile height is icon area plus 22 px.
        assert_eq!(at_double.y, double_icon_h + 22.0);
        // Hand-edited preferences cannot blow up the shelf layout.
        assert_eq!(scaled_tile_geometry(99.0).0, scaled_tile_geometry(3.0).0);
    }

    #[test]
    fn supplied_icons_are_mapped_and_decodable() {
        use NodeKind::*;
        let mapped = [
            Add, AdjustHSV, Backdrop, Background, Blur, Brightness, Camera3D, CameraTracker3D,
            Card3D, Checkerboard,
            ChannelsManager, ChromaKey, Clamp, ColorCorrect, ColorLookup, ColorSpace, ColorSuppress,
            Projector3D, Scene3D, Model3D,
            ColorWheel, Compress, ContactSheet, ContrastLum, ContrastRGB, CornerPin, Crop,
            Cryptomatte, Custools, Defocus, Degrain, DepthMap, DiffKey, DirectionalBlur, EdgeDetect,
            Erode, Expand, Fade, FileIn, FileOut, FilmLook, FrameHold, Gamma, Godray, Grade, Glow,
            Deform, GridWarp, HeatDistortion, IDistort, Invert, KeyMix, LensDistorsion, STMap,
            Light3D, Lightwrap, LumaKey, Merge, MultiMerge, Noise, Normalize, NormalMap,
            Particle3D,
            PlanarTracker, Precomp, Premult, Ramp,
            Relight2D, Relight3D, Reformat, Retime, Roto, Saturation, Sharpen, Soften, Speck, SpeckColor,
            Switch, Text, Text3D, Tracking2D, Transform, Transform3D, Unpremult, VdbIn,
            Viewer, ZCompose,
        ];
        assert_eq!(mapped.len(), 87, "every supplied PNG should be mapped");
        for kind in mapped {
            let bytes = icon_bytes(kind).unwrap_or_else(|| panic!("{} icon not mapped", kind.class_name()));
            let decoded = image::load_from_memory(bytes)
                .unwrap_or_else(|e| panic!("{} icon: {}", kind.class_name(), e));
            assert!(decoded.width() > 0 && decoded.height() > 0);
        }
        let deep_icons = [
            DeepToFlat, DeepFromFlat, DeepMerge, DeepCompress, DeepHoldout, DeepTransform, DeepBlur,
        ];
        for kind in deep_icons {
            let bytes = icon_bytes(kind).unwrap_or_else(|| panic!("{} icon not mapped", kind.class_name()));
            let decoded = image::load_from_memory(bytes)
                .unwrap_or_else(|e| panic!("{} icon: {}", kind.class_name(), e));
            assert_eq!((decoded.width(), decoded.height()), (512, 295));
        }
        assert!(icon_bytes(NodeKind::Ofx).is_none());
        assert_ne!(
            icon_bytes(NodeKind::CameraTracker3D),
            icon_bytes(NodeKind::Camera3D),
            "the solver must use its own artwork, not the plain camera tile"
        );
        assert_ne!(
            icon_bytes(NodeKind::MultiMerge),
            icon_bytes(NodeKind::Merge),
            "MultiMerge must use its own artwork, not the plain Merge tile"
        );
        assert_ne!(
            icon_bytes(NodeKind::RotoBrush),
            icon_bytes(NodeKind::Roto),
            "WizaM must use its own Wizam.png artwork, not the plain Roto tile"
        );
        assert_ne!(
            icon_bytes(NodeKind::Deform),
            icon_bytes(NodeKind::GridWarp),
            "Deform must use its own Deform.png artwork, not the GridWarp tile"
        );
    }

    #[test]
    fn every_supplied_tool_png_is_mapped() {
        use std::path::Path;

        // A few supplied tiles keep their original or descriptive filenames.
        let exceptions: &[(&str, &str)] = &[
            ("Checkerboard", "Chekerboard"),
            ("ContactSheet", "ContactSheets"),
            ("Godray", "GodRay"),
            ("HeatDistortion", "HeatDistorsion"),
            ("IDistort", "IDistord"),
            ("LensDistorsion", "LensDistrosion"),
            ("Lightwrap", "LightWrap"),
            ("Model3D", "Modele3D"),
            ("NormalMap", "Normal Map Generator"),
            ("Projector3D", "3D Projector"),
            ("WizaM", "Wizam"),
        ];
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        for kind in NodeKind::ALL {
            let class = kind.class_name();
            let stem = exceptions
                .iter()
                .find(|(k, _)| *k == class)
                .map(|(_, v)| *v)
                .unwrap_or(class);
            if assets.join(format!("{}.png", stem)).exists() {
                assert!(
                    icon_bytes(kind).is_some(),
                    "{} has a supplied PNG but no shelf icon mapping",
                    class
                );
            }
        }
    }

    #[test]
    fn vendor_is_extracted_from_reverse_dns_identifiers() {
        assert_eq!(ofx_vendor("fr.inria.openfx.ReadMisc"), "Inria");
        assert_eq!(ofx_vendor("net.fxarena.openfx.Modulate"), "FXarena");
        assert_eq!(ofx_vendor("net.sf.cimg.CImgPlasma"), "CImg");
        assert_eq!(ofx_vendor("eu.cimg.CImgMatrix3x3"), "CImg");
    }

    #[test]
    fn ofx_plugins_are_grouped_and_sorted() {
        let plugins = vec![
            ("net.sf.cimg.CImgPlasma".into(), "PlasmaCImg".into()),
            ("fr.inria.openfx.ReadMisc".into(), "ReadMisc".into()),
            ("net.fxarena.openfx.Modulate".into(), "ModulateOFX".into()),
        ];
        let groups = group_plugins(plugins, OfxGroupMode::Vendor);
        let names: Vec<&str> = groups.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["CImg", "FXarena", "Inria"]);
        assert_eq!(groups[0].1.len(), 1);
    }

    #[test]
    fn type_groups_match_common_plugins() {
        assert_eq!(ofx_type("fr.inria.openfx.ReadMisc", "ReadMisc"), "Input");
        assert_eq!(ofx_type("net.sf.cimg.CImgPlasma", "PlasmaCImg"), "Filter");
        assert_eq!(ofx_type("net.fxarena.openfx.Text", "TextOFX"), "Text");
    }
}
