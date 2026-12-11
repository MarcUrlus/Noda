use egui::{Color32, Context, FontId, Rounding, Stroke, TextStyle, Vec2};

pub const BG_PANEL: Color32 = Color32::from_rgb(66, 66, 66);
pub const BG_DARK: Color32 = Color32::from_rgb(50, 50, 50);
pub const BG_CANVAS: Color32 = Color32::from_rgb(42, 42, 42);
pub const BG_VIEWER: Color32 = Color32::from_rgb(24, 24, 24);
pub const NODE_BODY: Color32 = Color32::from_rgb(46, 46, 48);
pub const TEXT: Color32 = Color32::from_rgb(216, 216, 216);
pub const TEXT_DIM: Color32 = Color32::from_rgb(148, 148, 148);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(110, 110, 110);
pub const ACCENT: Color32 = Color32::from_rgb(92, 150, 214);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(60, 92, 130);
/// Light blue used for animation keys in the dope sheet and curve editor.
pub const ANIM_KEY: Color32 = Color32::from_rgb(120, 190, 240);
pub const GOOD: Color32 = Color32::from_rgb(122, 196, 122);
pub const RED: Color32 = Color32::from_rgb(196, 78, 78);
pub const PORT: Color32 = Color32::from_rgb(180, 180, 186);
/// Node port roles, matching the colours used by common compositors.
pub const PORT_FOREGROUND: Color32 = Color32::from_rgb(236, 198, 72);
pub const PORT_BACKGROUND: Color32 = Color32::from_rgb(216, 86, 86);
pub const PORT_OUTPUT: Color32 = Color32::from_rgb(96, 204, 116);
pub const PORT_MASK: Color32 = Color32::from_rgb(90, 156, 232);

/// Global text scale. Every font size in the app is multiplied by this value,
/// so changing it here scales all text consistently.
pub const TEXT_SCALE: f32 = 1.6;

/// Scale a font size by the global text scale.
pub fn scaled(size: f32) -> f32 {
    size * TEXT_SCALE
}

/// Size of a parameter name in the inspector. Every node draws its controls at
/// this size, including the hand-written panels (Roto, Retime, ColorLookup).
pub const PARAM_LABEL: f32 = 10.5;
/// Drawer titles sit two points above the parameter names, so the fold
/// structure reads before the controls inside it.
pub const DRAWER_TITLE: f32 = PARAM_LABEL + 2.0;

pub fn install_fonts(ctx: &Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "eurofurence".to_owned(),
        egui::FontData::from_static(include_bytes!("../../assets/Eurofurence-Medium.ttf")),
    );
    // Eurofurence by Tobias Benjamin Köhler, freeware (see assets/Eurofurence-License.txt).
    // Keep egui's built-in fonts as fallbacks for glyphs the face lacks.
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, "eurofurence".to_owned());
    }
    ctx.set_fonts(fonts);
}

pub fn install(ctx: &Context) {
    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::dark();

    v.panel_fill = BG_PANEL;
    v.window_fill = BG_PANEL;
    v.extreme_bg_color = BG_DARK;
    v.faint_bg_color = Color32::from_rgb(76, 76, 76);
    v.code_bg_color = BG_DARK;
    v.selection.bg_fill = ACCENT_DIM;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.hyperlink_color = ACCENT;
    v.window_stroke = Stroke::new(1.0_f32, Color32::from_rgb(30, 30, 30));
    v.window_shadow = egui::epaint::Shadow {
        offset: egui::vec2(3.0, 4.0),
        blur: 10.0,
        spread: 0.0,
        color: Color32::from_black_alpha(120),
    };
    v.popup_shadow = v.window_shadow;

    let r = Rounding::same(2.0);
    v.widgets.noninteractive.bg_fill = BG_PANEL;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(44, 44, 44));
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.noninteractive.rounding = r;
    v.widgets.inactive.bg_fill = Color32::from_rgb(86, 86, 86);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(78, 78, 78);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(44, 44, 44));
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.inactive.rounding = r;
    v.widgets.hovered.bg_fill = Color32::from_rgb(104, 104, 104);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(96, 96, 96);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(120, 120, 120));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.hovered.rounding = r;
    v.widgets.active.bg_fill = ACCENT_DIM;
    v.widgets.active.weak_bg_fill = ACCENT_DIM;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.active.rounding = r;
    v.widgets.open.bg_fill = Color32::from_rgb(96, 96, 96);
    v.widgets.open.weak_bg_fill = Color32::from_rgb(96, 96, 96);
    v.widgets.open.rounding = r;
    style.visuals = v;

    style.spacing.item_spacing = Vec2::new(4.0, 3.0);
    style.spacing.button_padding = Vec2::new(5.0, 2.0);
    style.spacing.menu_margin = egui::Margin::same(4.0);
    style.spacing.indent = 12.0;
    style.spacing.slider_width = 90.0;
    style.spacing.interact_size = Vec2::new(28.0, 18.0);
    style.spacing.scroll = egui::style::ScrollStyle::solid();

    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(scaled(11.5)));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(scaled(11.5)));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(scaled(10.0)));
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(scaled(13.0)));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(scaled(11.0)));

    ctx.set_style(style);
}

pub fn cat_color(cat: crate::model::Category) -> Color32 {
    let [r, g, b] = cat.rgb();
    Color32::from_rgb(r, g, b)
}

pub fn panel_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(BG_PANEL)
        .inner_margin(egui::Margin::symmetric(10.0, 8.0))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(36, 36, 36)))
}

pub fn strip(ui: &mut egui::Ui, text: &str) {
    let h = 19.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, Color32::from_rgb(48, 48, 48));
    p.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0_f32, Color32::from_rgb(32, 32, 32)),
    );
    p.text(
        rect.left_center() + Vec2::new(7.0, 0.0),
        egui::Align2::LEFT_CENTER,
        text,
        FontId::proportional(scaled(10.5)),
        TEXT_DIM,
    );
}

pub fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.add_space(3.0);
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .size(scaled(9.0))
            .color(TEXT_FAINT)
            .strong(),
    );
    ui.add_space(1.0);
}
