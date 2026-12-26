use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow,
    Stroke, Visuals, style::WidgetVisuals,
};
use std::{path::PathBuf, sync::Arc};

pub const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
const fn from_rgb([r, g, b]: [u8; 3]) -> Color32 {
    rgb(r, g, b)
}
pub const fn white(alpha: u8) -> Color32 {
    Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha)
}

pub const APP: Color32 = rgb(9, 9, 11);
pub const SURFACE: Color32 = rgb(13, 13, 16);
pub const RAISED: Color32 = rgb(19, 19, 22);
pub const ELEVATED: Color32 = rgb(26, 26, 31);
pub const INPUT: Color32 = rgb(12, 12, 15);

pub const HOVER: Color32 = white(12);
pub const SELECTED: Color32 = white(20);
pub const PRESSED: Color32 = white(28);
pub const BORDER_SUBTLE: Color32 = white(20);
pub const BORDER: Color32 = white(34);
pub const BORDER_HOVER: Color32 = white(56);
/// Outlines that identify a control (text fields, checkboxes). At least 3:1
/// against every surface.
pub const BORDER_STRONG: Color32 = white(90);
pub const GRID: Color32 = white(12);

pub const TEXT: Color32 = rgb(244, 244, 245);
pub const TEXT_2: Color32 = rgb(174, 174, 182);
pub const TEXT_3: Color32 = rgb(138, 138, 148);
pub const TEXT_DISABLED: Color32 = rgb(88, 88, 98);

pub const ACCENT: Color32 = from_rgb(crate::icon::ACCENT);
pub const PRIMARY: Color32 = rgb(97, 93, 208);
pub const PRIMARY_HOVER: Color32 = rgb(105, 101, 220);
pub const PRIMARY_PRESSED: Color32 = rgb(93, 88, 201);
pub const ACCENT_TEXT: Color32 = rgb(176, 173, 255);
pub const ACCENT_SUBTLE: Color32 = Color32::from_rgba_premultiplied(15, 15, 31, 36);
pub const FOCUS: Color32 = rgb(138, 135, 242);

pub const SUCCESS: Color32 = from_rgb(crate::icon::ONLINE);
pub const WARNING: Color32 = from_rgb(crate::icon::DEGRADED);
pub const DANGER: Color32 = from_rgb(crate::icon::OFFLINE);
pub const DANGER_HOVER: Color32 = rgb(238, 94, 99);

pub const SERIES_DOWN: Color32 = rgb(142, 138, 247);
pub const SERIES_UP: Color32 = rgb(78, 195, 207);

pub const SIDEBAR_W: f32 = 228.;
pub const ROW_H: f32 = 28.;
pub const TOPBAR_H: f32 = 44.;
pub const STATUSBAR_H: f32 = 28.;
/// Keeps a row's name and its action within one glance on wide windows.
pub const CONTENT_MAX_W: f32 = 980.;
/// For pages built around wide tables and port diagrams.
pub const CONTENT_WIDE_W: f32 = 1440.;

pub const R_SM: u8 = 4;
pub const R_MD: u8 = 6;
pub const R_LG: u8 = 8;
pub const R_XL: u8 = 12;

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: [f32; 3]) -> f32 {
        let [r, g, b] = c.map(|v| {
            let v = v / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn contrast(foreground: Color32, background: Color32) -> f32 {
        let over = |f: u8, b: u8| f as f32 + b as f32 * (1. - foreground.a() as f32 / 255.);
        let f = luminance([
            over(foreground.r(), background.r()),
            over(foreground.g(), background.g()),
            over(foreground.b(), background.b()),
        ]);
        let b = luminance([
            background.r() as f32,
            background.g() as f32,
            background.b() as f32,
        ]);
        (f.max(b) + 0.05) / (f.min(b) + 0.05)
    }

    #[test]
    fn quiet_text_and_control_outlines_stay_readable() {
        for surface in [APP, SURFACE, RAISED, ELEVATED, INPUT] {
            assert!(contrast(TEXT_3, surface) >= 4.5);
            assert!(contrast(BORDER_STRONG, surface) >= 3.);
            assert!(contrast(FOCUS, surface) >= 3.);
        }
    }

    #[test]
    fn primary_buttons_stay_readable_in_every_state() {
        for fill in [PRIMARY, PRIMARY_HOVER, PRIMARY_PRESSED] {
            assert!(contrast(Color32::WHITE, fill) >= 4.5);
            for surface in [APP, SURFACE, RAISED, ELEVATED, INPUT] {
                assert!(contrast(fill, surface) >= 3.);
            }
        }
    }
}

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

#[cfg(windows)]
fn cjk_paths() -> impl Iterator<Item = PathBuf> {
    let system = std::env::var_os("SystemRoot").map(|p| PathBuf::from(p).join("Fonts"));
    let local = directories::BaseDirs::new()
        .map(|dirs| dirs.data_local_dir().join("Microsoft/Windows/Fonts"));
    [system, local].into_iter().flatten().flat_map(|root| {
        [
            "YuGothM.ttc",
            "meiryo.ttc",
            "msgothic.ttc",
            "malgun.ttf",
            "msyh.ttc",
            "msjh.ttc",
            "simsun.ttc",
        ]
        .into_iter()
        .map(move |name| root.join(name))
    })
}

#[cfg(not(windows))]
fn cjk_paths() -> impl Iterator<Item = PathBuf> {
    let mut roots = vec![
        PathBuf::from("/usr/share/fonts"),
        PathBuf::from("/usr/local/share/fonts"),
    ];
    if let Some(dirs) = directories::BaseDirs::new() {
        roots.push(dirs.data_dir().join("fonts"));
        roots.push(dirs.home_dir().join(".fonts"));
    }
    roots.into_iter().flat_map(|root| {
        [
            "opentype/noto/NotoSansCJK-Regular.ttc",
            "noto-cjk/NotoSansCJK-Regular.ttc",
            "google-noto-cjk/NotoSansCJK-Regular.ttc",
            "noto/NotoSansCJK-Regular.ttc",
            "NotoSansCJK-Regular.ttc",
            "truetype/droid/DroidSansFallbackFull.ttf",
            "truetype/wqy/wqy-microhei.ttc",
            "wenquanyi/wqy-microhei/wqy-microhei.ttc",
            "truetype/nanum/NanumGothic.ttf",
        ]
        .into_iter()
        .map(move |name| root.join(name))
    })
}

fn add_cjk_fonts(defs: &mut FontDefinitions, paths: impl Iterator<Item = PathBuf>) -> Vec<String> {
    use ab_glyph::{Font, FontRef};
    let mut names = Vec::new();
    // A single Noto collection can cover all three languages. Windows often
    // installs separate fonts, so keep looking until each script is covered.
    let mut missing = vec!['東', 'あ', '한', '简'];
    for path in paths {
        if !path.is_file() {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        // egui panics when asked to load a malformed font.
        let Ok(font) = FontRef::try_from_slice(&bytes) else {
            continue;
        };
        let before = missing.len();
        missing.retain(|&ch| font.glyph_id(ch).0 == 0);
        if missing.len() < before {
            let name = format!("cjk-{}", names.len());
            defs.font_data
                .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
            names.push(name);
        }
        if missing.is_empty() {
            break;
        }
    }
    names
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
    let mut fallback: Vec<String> = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    fallback.extend(add_cjk_fonts(&mut defs, cjk_paths()));
    let family = |first: &str| {
        let mut v = vec![first.to_owned()];
        v.extend(fallback.iter().cloned());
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
    v.widgets.hovered = widget(ELEVATED, BORDER_HOVER, TEXT);
    v.widgets.active = widget(ELEVATED, ACCENT, TEXT);
    v.widgets.open = widget(ELEVATED, BORDER_HOVER, TEXT);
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
        // Show a thin handle at rest, so content below the fold isn't hidden.
        s.spacing.scroll.floating_width = 4.;
        // Keep that handle off the content beside it.
        s.spacing.scroll.floating_allocated_width = 8.;
        s.spacing.scroll.dormant_handle_opacity = 0.35;
        s.interaction.tooltip_delay = 0.35;
        s.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    });
}
