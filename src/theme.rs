use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow,
    Stroke, Visuals, style::WidgetVisuals,
};
use std::sync::Arc;

pub const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
const fn from_rgb([r, g, b]: [u8; 3]) -> Color32 {
    rgb(r, g, b)
}
pub const fn white(alpha: u8) -> Color32 {
    Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha)
}

pub const APP: Color32 = rgb(11, 12, 14);
pub const SURFACE: Color32 = rgb(17, 18, 20);
pub const RAISED: Color32 = rgb(23, 24, 27);
pub const ELEVATED: Color32 = rgb(27, 28, 32);
pub const INPUT: Color32 = rgb(14, 15, 17);

pub const HOVER: Color32 = white(10);
pub const SELECTED: Color32 = white(18);
pub const PRESSED: Color32 = white(24);
pub const BORDER_SUBTLE: Color32 = white(15);
pub const BORDER: Color32 = white(23);
pub const BORDER_STRONG: Color32 = white(36);
pub const GRID: Color32 = white(10);

pub const TEXT: Color32 = rgb(237, 238, 240);
pub const TEXT_2: Color32 = rgb(161, 164, 173);
pub const TEXT_3: Color32 = from_rgb(crate::icon::CHECKING);
pub const TEXT_DISABLED: Color32 = rgb(75, 78, 86);

pub const ACCENT: Color32 = from_rgb(crate::icon::ACCENT);
pub const ACCENT_HOVER: Color32 = rgb(124, 120, 234);
pub const ACCENT_PRESSED: Color32 = rgb(97, 93, 208);
pub const ACCENT_TEXT: Color32 = rgb(176, 173, 255);
pub const ACCENT_SUBTLE: Color32 = Color32::from_rgba_premultiplied(15, 15, 31, 36);
pub const FOCUS: Color32 = Color32::from_rgba_premultiplied(60, 58, 123, 140);

pub const SUCCESS: Color32 = from_rgb(crate::icon::ONLINE);
pub const WARNING: Color32 = from_rgb(crate::icon::DEGRADED);
pub const DANGER: Color32 = from_rgb(crate::icon::OFFLINE);
pub const DANGER_HOVER: Color32 = rgb(238, 94, 99);

pub const SERIES_DOWN: Color32 = rgb(142, 138, 247);
pub const SERIES_UP: Color32 = rgb(78, 195, 207);

pub const SIDEBAR_W: f32 = 240.;
pub const ROW_H: f32 = 28.;
pub const TOPBAR_H: f32 = 48.;
pub const STATUSBAR_H: f32 = 30.;
pub const CONTENT_MAX_W: f32 = 1440.;

pub const R_SM: u8 = 4;
pub const R_MD: u8 = 6;
pub const R_LG: u8 = 8;
pub const R_XL: u8 = 12;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
}

pub fn font(size: f32, weight: Weight) -> FontId {
    FontId::new(
        size,
        match weight {
            Weight::Regular => FontFamily::Proportional,
            Weight::Medium => FontFamily::Name("medium".into()),
            Weight::Semibold => FontFamily::Name("semibold".into()),
        },
    )
}
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn tint(c: Color32, alpha: u8) -> Color32 {
    let a = alpha as u16;
    let m = |v: u8| ((v as u16 * a) / 255) as u8;
    Color32::from_rgba_premultiplied(m(c.r()), m(c.g()), m(c.b()), alpha)
}

fn fonts() -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        defs.font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    };
    add("inter", include_bytes!("../assets/fonts/Inter-Regular.ttf"));
    add(
        "inter-medium",
        include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    );
    add(
        "inter-semibold",
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    );
    add(
        "jbm",
        include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    );
    let cjk = [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
    ]
    .iter()
    .find_map(|p| std::fs::read(p).ok());
    if let Some(bytes) = cjk {
        defs.font_data
            .insert("cjk".into(), Arc::new(FontData::from_owned(bytes)));
    }
    let fallback: Vec<String> = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let family = |first: &str| {
        let mut v = vec![first.to_owned()];
        v.extend(fallback.iter().cloned());
        if defs.font_data.contains_key("cjk") {
            v.push("cjk".into());
        }
        v
    };
    let regular = family("inter");
    let medium = family("inter-medium");
    let semibold = family("inter-semibold");
    let mut mono = vec!["jbm".to_owned()];
    mono.extend(regular.iter().skip(1).cloned());
    defs.families.insert(FontFamily::Proportional, regular);
    defs.families
        .insert(FontFamily::Name("medium".into()), medium);
    defs.families
        .insert(FontFamily::Name("semibold".into()), semibold);
    defs.families.insert(FontFamily::Monospace, mono);
    defs
}

fn widget(bg: Color32, stroke: Color32, fg: Color32) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: bg,
        bg_stroke: Stroke::new(1.0_f32, stroke),
        corner_radius: CornerRadius::same(R_MD),
        fg_stroke: Stroke::new(1.0_f32, fg),
        expansion: 0.,
    }
}

pub fn install(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_fonts(fonts());
    let mut v = Visuals::dark();
    v.override_text_color = None;
    v.panel_fill = APP;
    v.window_fill = ELEVATED;
    v.extreme_bg_color = INPUT;
    v.faint_bg_color = RAISED;
    v.code_bg_color = RAISED;
    v.window_stroke = Stroke::new(1.0_f32, BORDER);
    v.window_corner_radius = CornerRadius::same(R_XL);
    v.menu_corner_radius = CornerRadius::same(R_LG);
    v.window_shadow = Shadow {
        offset: [0, 12],
        blur: 40,
        spread: 0,
        color: Color32::from_black_alpha(140),
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(110),
    };
    v.hyperlink_color = ACCENT_TEXT;
    v.warn_fg_color = WARNING;
    v.error_fg_color = DANGER;
    v.selection.bg_fill = tint(ACCENT, 110);
    v.selection.stroke = Stroke::new(1.0_f32, TEXT);
    v.text_cursor.stroke = Stroke::new(1.5_f32, ACCENT_TEXT);
    v.widgets.noninteractive = widget(SURFACE, BORDER_SUBTLE, TEXT_2);
    v.widgets.inactive = widget(RAISED, BORDER, TEXT);
    v.widgets.hovered = widget(ELEVATED, BORDER_STRONG, TEXT);
    v.widgets.active = widget(ELEVATED, ACCENT, TEXT);
    v.widgets.open = widget(ELEVATED, BORDER_STRONG, TEXT);
    v.striped = false;
    v.indent_has_left_vline = false;
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        use egui::TextStyle::*;
        s.text_styles = [
            (Small, font(11., Weight::Regular)),
            (Body, font(13., Weight::Regular)),
            (Button, font(13., Weight::Medium)),
            (Heading, font(20., Weight::Semibold)),
            (Monospace, mono(12.)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8., 8.);
        s.spacing.button_padding = egui::vec2(12., 6.);
        s.spacing.interact_size.y = 28.;
        s.spacing.window_margin = Margin::same(16);
        s.spacing.menu_margin = Margin::same(6);
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.interaction.tooltip_delay = 0.35;
        s.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    });
}
