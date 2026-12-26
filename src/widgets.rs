use crate::theme::*;
use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, Rect, Response, RichText,
    Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2,
};
use std::borrow::Cow;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Home,
    Shield,
    Pulse,
    Gear,
    Search,
    Plus,
    #[cfg(feature = "dev-vault")]
    Lock,
    #[cfg(feature = "dev-vault")]
    Key,
    Account,
    #[cfg(feature = "dev-vault")]
    Session,
    #[cfg(feature = "dev-vault")]
    Pair,
    Check,
    Alert,
    Close,
    Refresh,
    External,
    Wifi,
    Ethernet,
    Globe,
    Gauge,
    Server,
    Power,
    Undo,
    Copy,
    Chevron,
    Down,
    Keyboard,
    Import,
    #[cfg(feature = "dev-vault")]
    Vault,
    Team,
    Dot,
}

pub fn icon(ui: &Ui, rect: Rect, which: Icon, color: Color32) {
    let p = ui.painter_at(rect.expand(2.));
    let s = rect.width() / 16.;
    let o = rect.min;
    let at = |x: f32, y: f32| pos2(o.x + x * s, o.y + y * s);
    let st = Stroke::new(1.5 * s.max(0.9), color);
    let poly = |pts: &[(f32, f32)]| {
        p.add(Shape::line(
            pts.iter().map(|&(x, y)| at(x, y)).collect(),
            st,
        ));
        for &(x, y) in [pts[0], pts[pts.len() - 1]].iter() {
            p.circle_filled(at(x, y), st.width / 2., color);
        }
    };
    let closed = |pts: &[(f32, f32)]| {
        p.add(Shape::closed_line(
            pts.iter().map(|&(x, y)| at(x, y)).collect(),
            st,
        ));
    };
    let ring = |x: f32, y: f32, r: f32| {
        p.circle_stroke(at(x, y), r * s, st);
    };
    let rrect = |x: f32, y: f32, w: f32, h: f32, r: u8| {
        p.rect_stroke(
            Rect::from_min_max(at(x, y), at(x + w, y + h)),
            r,
            st,
            StrokeKind::Middle,
        );
    };
    let arc = |cx: f32, cy: f32, r: f32, a0: f32, a1: f32| {
        let n = 18;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = a0 + (a1 - a0) * i as f32 / n as f32;
                at(cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        let ends = [pts[0], pts[n]];
        p.add(Shape::line(pts, st));
        for e in ends {
            p.circle_filled(e, st.width / 2., color);
        }
    };
    use std::f32::consts::PI;
    match which {
        Icon::Home => {
            closed(&[(2.5, 7.), (8., 2.5), (13.5, 7.), (13.5, 13.5), (2.5, 13.5)]);
            poly(&[(6.5, 13.5), (6.5, 9.5), (9.5, 9.5), (9.5, 13.5)]);
        }
        Icon::Shield => {
            closed(&[
                (8., 1.8),
                (13.2, 3.8),
                (13.2, 8.),
                (8., 14.2),
                (2.8, 8.),
                (2.8, 3.8),
            ]);
        }
        Icon::Pulse => poly(&[
            (1.5, 8.5),
            (4.5, 8.5),
            (6.5, 3.5),
            (9.5, 12.5),
            (11.5, 8.5),
            (14.5, 8.5),
        ]),
        Icon::Gear => {
            ring(8., 8., 2.2);
            for i in 0..8 {
                let a = i as f32 * PI / 4.;
                let (c, sn) = (a.cos(), a.sin());
                poly(&[(8. + 4.4 * c, 8. + 4.4 * sn), (8. + 6. * c, 8. + 6. * sn)]);
            }
            ring(8., 8., 4.6);
        }
        Icon::Search => {
            ring(7., 7., 4.5);
            poly(&[(10.4, 10.4), (14., 14.)]);
        }
        Icon::Plus => {
            poly(&[(8., 3.), (8., 13.)]);
            poly(&[(3., 8.), (13., 8.)]);
        }
        #[cfg(feature = "dev-vault")]
        Icon::Lock => {
            rrect(3., 7., 10., 7., 2);
            arc(8., 7., 3., PI, 2. * PI);
            poly(&[(5., 7.), (5., 5.5)]);
            poly(&[(11., 7.), (11., 5.5)]);
        }
        #[cfg(feature = "dev-vault")]
        Icon::Key => {
            ring(5., 11., 3.);
            poly(&[(7.2, 8.8), (13.5, 2.5)]);
            poly(&[(11., 5.), (13., 7.)]);
        }
        Icon::Account => {
            ring(8., 5.5, 3.);
            arc(8., 15., 5.5, PI * 1.08, PI * 1.92);
        }
        #[cfg(feature = "dev-vault")]
        Icon::Session => {
            rrect(1.5, 2.5, 13., 9., 2);
            poly(&[(5., 14.), (11., 14.)]);
        }
        #[cfg(feature = "dev-vault")]
        Icon::Pair => {
            ring(4.5, 8., 2.5);
            ring(11.5, 8., 2.5);
            poly(&[(7., 8.), (9., 8.)]);
        }
        Icon::Check => poly(&[(3., 8.5), (6.5, 12.), (13., 4.5)]),
        Icon::Alert => {
            closed(&[(8., 2.), (14.5, 13.5), (1.5, 13.5)]);
            poly(&[(8., 6.5), (8., 9.5)]);
            p.circle_filled(at(8., 11.7), st.width * 0.6, color);
        }
        Icon::Close => {
            poly(&[(4., 4.), (12., 12.)]);
            poly(&[(12., 4.), (4., 12.)]);
        }
        Icon::Refresh => {
            arc(8., 8., 5.5, -PI * 0.35, PI * 1.45);
            poly(&[(10.2, 1.8), (12.6, 3.2), (11.2, 5.6)]);
        }
        Icon::External => {
            poly(&[(9., 2.5), (13.5, 2.5), (13.5, 7.)]);
            poly(&[(13.5, 2.5), (7.5, 8.5)]);
            poly(&[
                (11.5, 9.5),
                (11.5, 13.5),
                (2.5, 13.5),
                (2.5, 4.5),
                (6.5, 4.5),
            ]);
        }
        Icon::Wifi => {
            arc(8., 13., 10., -PI * 0.75, -PI * 0.25);
            arc(8., 13., 6.5, -PI * 0.75, -PI * 0.25);
            arc(8., 13., 3., -PI * 0.75, -PI * 0.25);
            p.circle_filled(at(8., 13.), st.width * 0.7, color);
        }
        Icon::Ethernet => {
            rrect(2., 3., 12., 9., 2);
            poly(&[(5., 12.), (5., 14.5)]);
            poly(&[(11., 12.), (11., 14.5)]);
            poly(&[(5.5, 6.5), (5.5, 8.5)]);
            poly(&[(8., 6.5), (8., 8.5)]);
            poly(&[(10.5, 6.5), (10.5, 8.5)]);
        }
        Icon::Globe => {
            ring(8., 8., 6.);
            poly(&[(2., 8.), (14., 8.)]);
            arc(8., 8., 6., -PI / 2., PI / 2.);
            let pts: Vec<(f32, f32)> = (0..=12)
                .map(|i| {
                    let a = -PI / 2. + PI * i as f32 / 12.;
                    (8. + 2.6 * a.cos(), 8. + 6. * a.sin())
                })
                .collect();
            poly(&pts);
            let pts: Vec<(f32, f32)> = (0..=12)
                .map(|i| {
                    let a = -PI / 2. + PI * i as f32 / 12.;
                    (8. - 2.6 * a.cos(), 8. + 6. * a.sin())
                })
                .collect();
            poly(&pts);
        }
        Icon::Gauge => {
            arc(8., 10., 6., PI, 2. * PI);
            poly(&[(8., 10.), (11., 6.)]);
            p.circle_filled(at(8., 10.), st.width * 0.8, color);
        }
        Icon::Server => {
            for y in [2., 9.] {
                p.rect_stroke(
                    Rect::from_min_max(at(1.5, y), at(14.5, y + 5.)),
                    1.,
                    st,
                    StrokeKind::Inside,
                );
                p.circle_filled(at(4.25, y + 2.5), 0.8 * s, color);
                poly(&[(9.5, y + 2.5), (12., y + 2.5)]);
            }
        }
        Icon::Power => {
            arc(8., 8.5, 5.5, -PI * 0.3, PI * 1.3);
            poly(&[(8., 1.8), (8., 7.)]);
        }
        Icon::Undo => {
            poly(&[(5., 3.5), (2.5, 6.), (5., 8.5)]);
            poly(&[(2.5, 6.), (10., 6.)]);
            arc(10., 9.5, 3.5, -PI / 2., PI / 2.);
            poly(&[(10., 13.), (6., 13.)]);
        }
        Icon::Copy => {
            rrect(5., 5., 9., 9., 2);
            poly(&[(11., 2.), (2., 2.), (2., 11.)]);
        }
        Icon::Down => poly(&[(3.5, 6.), (8., 10.5), (12.5, 6.)]),
        Icon::Chevron => poly(&[(6., 3.5), (10.5, 8.), (6., 12.5)]),
        Icon::Keyboard => {
            rrect(1.5, 3.5, 13., 9., 2);
            for x in [4.5, 7., 9.5, 12.] {
                p.circle_filled(at(x - 0.5, 6.5), st.width * 0.55, color);
            }
            poly(&[(5., 9.5), (11., 9.5)]);
        }
        Icon::Import => {
            poly(&[(8., 2.), (8., 10.)]);
            poly(&[(4.5, 6.5), (8., 10.), (11.5, 6.5)]);
            poly(&[(2.5, 11.), (2.5, 14.), (13.5, 14.), (13.5, 11.)]);
        }
        #[cfg(feature = "dev-vault")]
        Icon::Vault => {
            rrect(2., 2.5, 12., 11., 2);
            ring(8., 8., 2.6);
            poly(&[(8., 5.4), (8., 4.4)]);
        }
        Icon::Team => {
            ring(3., 3.5, 1.5);
            ring(3., 12.5, 1.5);
            poly(&[(4.5, 3.8), (8.5, 8.)]);
            poly(&[(4.5, 12.2), (8.5, 8.)]);
            poly(&[(2., 8.), (14., 8.)]);
            p.circle_filled(at(14., 8.), 1.6 * s, color);
        }
        Icon::Dot => {
            p.circle_filled(at(8., 8.), 3.5 * s, color);
        }
    }
}

pub fn icon_at(ui: &Ui, center: Pos2, which: Icon, size: f32, color: Color32) {
    icon(
        ui,
        Rect::from_center_size(center, Vec2::splat(size)),
        which,
        color,
    );
}

pub fn focus_ring(ui: &Ui, rect: Rect, radius: u8) {
    ui.painter().rect_stroke(
        rect.expand(2.),
        radius + 2,
        Stroke::new(2.0_f32, FOCUS),
        StrokeKind::Outside,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Small,
    Medium,
    Large,
}

pub struct Button<'a> {
    label: &'a str,
    kind: Kind,
    size: Size,
    icon: Option<Icon>,
    enabled: bool,
    busy: bool,
    shortcut: Option<&'a str>,
    min_width: f32,
    tooltip: Option<&'a str>,
}

struct ButtonLayout {
    width: f32,
    height: f32,
    icon_w: f32,
    kbd_w: f32,
    galley: std::sync::Arc<egui::Galley>,
    kbd: Option<std::sync::Arc<egui::Galley>>,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str) -> Self {
        Self {
            label,
            kind: Kind::Secondary,
            size: Size::Medium,
            icon: None,
            enabled: true,
            busy: false,
            shortcut: None,
            min_width: 0.,
            tooltip: None,
        }
    }
    pub fn primary(label: &'a str) -> Self {
        Self::new(label).kind(Kind::Primary)
    }
    pub fn ghost(label: &'a str) -> Self {
        Self::new(label).kind(Kind::Ghost)
    }
    pub fn danger(label: &'a str) -> Self {
        Self::new(label).kind(Kind::Danger)
    }
    pub fn kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }
    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
    pub fn shortcut(mut self, s: &'a str) -> Self {
        self.shortcut = Some(s);
        self
    }
    pub fn min_width(mut self, w: f32) -> Self {
        self.min_width = w;
        self
    }
    pub fn tooltip(mut self, t: &'a str) -> Self {
        self.tooltip = Some(t);
        self
    }

    fn layout(&self, ui: &Ui) -> ButtonLayout {
        let (h, pad, fs) = match self.size {
            Size::Small => (24., 8., 12.),
            Size::Medium => (28., 12., 13.),
            Size::Large => (32., 14., 13.),
        };
        let label_font = font(fs, Weight::Medium);
        let galley = ui.painter().layout_no_wrap(
            self.label.to_owned(),
            label_font.clone(),
            Color32::PLACEHOLDER,
        );
        let kbd = self.shortcut.map(|s| {
            ui.painter().layout_no_wrap(
                s.to_owned(),
                font(11., Weight::Regular),
                Color32::PLACEHOLDER,
            )
        });
        let icon_w = if self.icon.is_some() || self.busy {
            14. + if self.label.is_empty() { 0. } else { 6. }
        } else {
            0.
        };
        let kbd_w = kbd.as_ref().map_or(0., |g| g.size().x + 14.);
        let width = if self.label.is_empty() {
            h
        } else {
            (pad * 2. + icon_w + galley.size().x + kbd_w).max(self.min_width)
        };
        ButtonLayout {
            width,
            height: h,
            icon_w,
            kbd_w,
            galley,
            kbd,
        }
    }

    pub fn width(&self, ui: &Ui) -> f32 {
        self.layout(ui).width
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let ButtonLayout {
            width,
            height: h,
            icon_w,
            kbd_w,
            galley,
            kbd,
        } = self.layout(ui);
        let enabled = self.enabled && !self.busy;
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, mut resp) = ui.allocate_exact_size(vec2(width, h), sense);
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, self.label));
        if ui.is_rect_visible(rect) {
            let hot = enabled && resp.hovered();
            let down = enabled && resp.is_pointer_button_down_on();
            let (bg, border, fg) = match self.kind {
                Kind::Primary => (
                    if down {
                        PRIMARY_PRESSED
                    } else if hot {
                        PRIMARY_HOVER
                    } else {
                        PRIMARY
                    },
                    Color32::TRANSPARENT,
                    Color32::WHITE,
                ),
                Kind::Secondary => (
                    if down {
                        PRESSED
                    } else if hot {
                        white(14)
                    } else {
                        white(7)
                    },
                    if hot { BORDER_HOVER } else { BORDER },
                    TEXT,
                ),
                Kind::Ghost => (
                    if down {
                        PRESSED
                    } else if hot {
                        HOVER
                    } else {
                        Color32::TRANSPARENT
                    },
                    Color32::TRANSPARENT,
                    if hot { TEXT } else { TEXT_2 },
                ),
                Kind::Danger => (
                    if down {
                        tint(DANGER, 70)
                    } else if hot {
                        tint(DANGER, 46)
                    } else {
                        tint(DANGER, 28)
                    },
                    tint(DANGER, 90),
                    DANGER_HOVER,
                ),
            };
            let alpha = if enabled || self.busy { 1. } else { 0.4 };
            let p = ui.painter();
            p.rect_filled(rect, R_MD, bg.gamma_multiply(alpha));
            if border != Color32::TRANSPARENT {
                p.rect_stroke(
                    rect,
                    R_MD,
                    Stroke::new(1.0_f32, border.gamma_multiply(alpha)),
                    StrokeKind::Inside,
                );
            }
            let fg = fg.gamma_multiply(alpha);
            let mut x = if self.label.is_empty() {
                rect.center().x - 7.
            } else {
                let content = icon_w + galley.size().x + kbd_w;
                rect.center().x - content / 2.
            };
            if self.busy {
                spinner(ui, pos2(x + 7., rect.center().y), 6., fg);
                x += icon_w;
            } else if let Some(i) = self.icon {
                icon(
                    ui,
                    Rect::from_min_size(pos2(x, rect.center().y - 7.), Vec2::splat(14.)),
                    i,
                    fg,
                );
                x += icon_w;
            }
            if !self.label.is_empty() {
                let gs = galley.size();
                p.galley(pos2(x, rect.center().y - gs.y / 2.), galley, fg);
                x += gs.x;
            }
            if let Some(k) = kbd {
                let kc = if self.kind == Kind::Primary {
                    fg
                } else {
                    TEXT_3
                };
                let ks = k.size();
                p.galley(pos2(x + 10., rect.center().y - ks.y / 2.), k, kc);
            }
            if resp.has_focus() {
                focus_ring(ui, rect, R_MD);
            }
        }
        if let Some(t) = self.tooltip {
            resp = resp.on_hover_text(t);
        }
        if enabled {
            resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        resp
    }
}

pub fn spinner(ui: &Ui, center: Pos2, r: f32, color: Color32) {
    if !ui.is_rect_visible(Rect::from_center_size(center, Vec2::splat(2. * r + 2.))) {
        return;
    }
    let start = ui.input(|i| (i.time * 5. % std::f64::consts::TAU) as f32);
    let pts: Vec<Pos2> = (0..=20)
        .map(|i| {
            let a = start + i as f32 / 20. * 4.4;
            center + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    ui.painter()
        .add(Shape::line(pts, Stroke::new(1.5_f32, color)));
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
}

pub fn kbd(ui: &mut Ui, keys: &str) -> Response {
    let g = ui.painter().layout_no_wrap(
        keys.to_owned(),
        font(11., Weight::Medium),
        Color32::PLACEHOLDER,
    );
    let size = vec2((g.size().x + 10.).max(18.), 18.);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, R_SM, white(8));
    p.rect_stroke(rect, R_SM, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
    p.galley(rect.center() - g.size() / 2., g, TEXT_2);
    resp
}

pub fn pill(ui: &mut Ui, text: &str, color: Color32, dot: bool) -> Response {
    let g = ui.painter().layout_no_wrap(
        text.to_owned(),
        font(12., Weight::Medium),
        Color32::PLACEHOLDER,
    );
    let dot_w = if dot { 12. } else { 0. };
    let size = vec2(g.size().x + 16. + dot_w, 22.);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(11), tint(color, 30));
    p.rect_stroke(
        rect,
        CornerRadius::same(11),
        Stroke::new(1.0_f32, tint(color, 60)),
        StrokeKind::Inside,
    );
    if dot {
        p.circle_filled(pos2(rect.left() + 12., rect.center().y), 3., color);
    }
    p.galley(
        pos2(rect.left() + 8. + dot_w, rect.center().y - g.size().y / 2.),
        g,
        color,
    );
    resp
}

pub fn text(s: impl Into<String>, size: f32, weight: Weight, color: Color32) -> RichText {
    let rt = RichText::new(s).font(font(size, weight)).color(color);
    if size >= 20. {
        rt.extra_letter_spacing(-0.3)
    } else {
        rt
    }
}
pub fn mono_text(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(mono(size)).color(color)
}

/// Keep names distinguishable even on systems without a font for their script.
/// Escapes are for painting only. Keep the original for actions and accessibility.
pub fn display_name<'a>(ui: &Ui, name: &'a str, font: &egui::FontId) -> Cow<'a, str> {
    if name.is_ascii() && !name.contains("[U+") {
        return Cow::Borrowed(name);
    }
    ui.fonts(|fonts| {
        let mut output = String::new();
        let mut start = 0;
        for (index, ch) in name.char_indices() {
            // Encode the opening bracket of a literal escape as well. A name
            // such as "[U+6771]" must remain distinct from the glyph 東.
            if (ch == '[' && name[index..].starts_with("[U+"))
                || (!ch.is_ascii() && !fonts.has_glyph(font, ch))
            {
                output.push_str(&name[start..index]);
                output.push_str(&format!("[U+{:04X}]", ch as u32));
                start = index + ch.len_utf8();
            }
        }
        if start == 0 {
            Cow::Borrowed(name)
        } else {
            output.push_str(&name[start..]);
            Cow::Owned(output)
        }
    })
}

pub fn label(ui: &mut Ui, rt: RichText) -> Response {
    copyable_label(ui, rt, egui::TextWrapMode::Truncate, None)
}

pub fn wrapped_label(ui: &mut Ui, rt: RichText) -> Response {
    copyable_label(ui, rt, egui::TextWrapMode::Wrap, None)
}

pub fn row_label(ui: &mut Ui, rt: RichText, row: &Response) -> Response {
    copyable_label(ui, rt, egui::TextWrapMode::Truncate, Some(row))
}

fn copyable_label(
    ui: &mut Ui,
    rt: RichText,
    wrap: egui::TextWrapMode,
    row: Option<&Response>,
) -> Response {
    let mut job = egui::WidgetText::from(rt.clone()).into_layout_job(
        ui.style(),
        egui::FontSelection::Default,
        ui.text_valign(),
    );
    // RichText always produces one section, including for empty labels.
    let section = &mut job.sections[0];
    let escaped = if let Cow::Owned(name) = display_name(ui, rt.text(), &section.format.font_id) {
        section.byte_range = 0..name.len();
        job.text = name;
        true
    } else {
        false
    };
    // Native text selection copies the painted bytes. Treat a fallback name
    // as one selectable value, and leave clickable rows in charge of input.
    let selectable = !escaped && row.is_none();
    let mut label = egui::Label::new(job).wrap_mode(wrap).selectable(selectable);
    if escaped && row.is_none() {
        label = label.sense(Sense::click_and_drag());
    }
    let response = ui.add(label);
    if escaped {
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_value(rt.text()));
        if row.is_none() && response.is_pointer_button_down_on() {
            response.request_focus();
        }
    }
    let target = row.unwrap_or(&response);
    if !selectable && target.has_focus() && ui.input(|i| i.events.contains(&egui::Event::Copy)) {
        ui.ctx().copy_text(rt.text().to_owned());
    }
    if target.secondary_clicked() || target.context_menu_opened() {
        target.context_menu(|ui| {
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(rt.text().to_owned());
                ui.close_menu();
            }
        });
    }
    response
}

/// Reserve a stable column in a wrapping row. Keep the full value available on hover.
pub fn name_cell(ui: &mut Ui, name: &str, width: f32) {
    ui.allocate_ui_with_layout(
        vec2(width, 24.),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_width(width);
            label(ui, text(name, 14., Weight::Semibold, TEXT)).on_hover_text(name);
        },
    );
}

/// Bound layout work independently of inventory size. Navigate before slicing so a
/// click cannot leave the previous page's actions visible under the new range.
pub fn pagination(
    ui: &mut Ui,
    page: &mut usize,
    total: usize,
    size: usize,
) -> std::ops::Range<usize> {
    let last = total.saturating_sub(1) / size;
    *page = (*page).min(last);
    if last > 0 {
        ui.horizontal_wrapped(|ui| {
            if Button::new("Previous")
                .size(Size::Small)
                .enabled(*page > 0)
                .show(ui)
                .clicked()
            {
                *page -= 1;
            }
            if Button::new("Next")
                .size(Size::Small)
                .enabled(*page < last)
                .show(ui)
                .clicked()
            {
                *page += 1;
            }
            let first = *page * size;
            let end = first.saturating_add(size).min(total);
            label(
                ui,
                text(
                    format!("{}–{end} of {total}", first + 1),
                    13.,
                    Weight::Regular,
                    TEXT_2,
                ),
            );
        });
    }
    let first = *page * size;
    first..first.saturating_add(size).min(total)
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(RAISED)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(R_LG)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn divider(ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    let y = rect.top();
    ui.painter().hline(
        rect.left()..=rect.right(),
        y,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
    );
    ui.add_space(1.);
}

pub struct RowOut {
    pub response: Response,
}

pub fn nav_row(
    ui: &mut Ui,
    ic: Option<Icon>,
    title: &str,
    selected: bool,
    trailing: Option<(&str, Color32)>,
    dot: Option<Color32>,
) -> RowOut {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, title));
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if selected {
            p.rect_filled(rect, R_MD, SELECTED);
        } else if resp.hovered() {
            p.rect_filled(rect, R_MD, HOVER);
        }
        let fg = if selected || resp.hovered() {
            TEXT
        } else {
            TEXT_2
        };
        let mut x = rect.left() + 8.;
        if let Some(i) = ic {
            icon(
                ui,
                Rect::from_min_size(pos2(x, rect.center().y - 7.), Vec2::splat(14.)),
                i,
                if selected { TEXT } else { TEXT_3 },
            );
            x += 22.;
        }
        let mut right = rect.right() - 8.;
        if let Some((t, c)) = trailing {
            let g = ui
                .painter()
                .layout_no_wrap(t.to_owned(), font(12., Weight::Regular), c);
            right -= g.size().x;
            ui.painter()
                .galley(pos2(right, rect.center().y - g.size().y / 2.), g, c);
            right -= 8.;
        }
        if let Some(c) = dot {
            ui.painter()
                .circle_filled(pos2(right - 3., rect.center().y), 3.5, c);
            right -= 14.;
        }
        let title_font = font(13., Weight::Medium);
        let display = display_name(ui, title, &title_font);
        let escaped = matches!(display, Cow::Owned(_));
        let job = egui::text::LayoutJob {
            wrap: egui::text::TextWrapping::truncate_at_width((right - x).max(10.)),
            ..egui::text::LayoutJob::single_section(
                display.into_owned(),
                egui::TextFormat::simple(title_font, fg),
            )
        };
        let g = ui.fonts(|f| f.layout_job(job));
        if escaped && g.elided {
            resp.clone().on_hover_text(g.text());
        }
        ui.painter()
            .galley(pos2(x, rect.center().y - g.size().y / 2.), g, fg);
        if resp.has_focus() {
            focus_ring(ui, rect, R_MD);
        }
    }
    RowOut {
        response: resp.on_hover_cursor(egui::CursorIcon::PointingHand),
    }
}

pub fn sidebar_heading(ui: &mut Ui, title: &str, trailing: Option<&str>) {
    ui.add_space(12.);
    ui.horizontal(|ui| {
        ui.add_space(8.);
        label(ui, text(title, 12., Weight::Medium, TEXT_3));
        if let Some(t) = trailing {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.);
                label(ui, text(t, 12., Weight::Regular, TEXT_3));
            });
        }
    });
    ui.add_space(2.);
}

pub fn checkbox(ui: &mut Ui, checked: &mut bool, label_text: &str) -> Response {
    let box_size = 14.;
    let gap = 7.;
    let galley = ui.painter().layout(
        label_text.to_owned(),
        font(12.5, Weight::Regular),
        Color32::PLACEHOLDER,
        (ui.max_rect().width() - box_size - gap).max(120.),
    );
    let total = vec2(box_size + gap + galley.size().x, galley.size().y.max(22.));
    let (rect, mut resp) = ui.allocate_exact_size(total, Sense::click());
    if resp.clicked() && ui.is_enabled() {
        *checked = !*checked;
        resp.mark_changed();
    }
    let val = *checked;
    resp.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), val, label_text)
    });
    if ui.is_rect_visible(rect) {
        let dim = if ui.is_enabled() { 1. } else { 0.45 };
        let hot = ui.is_enabled() && resp.hovered();
        let bx = Rect::from_min_size(
            pos2(rect.left(), rect.center().y - box_size * 0.5),
            Vec2::splat(box_size),
        );
        let p = ui.painter();
        if *checked {
            p.rect_filled(bx, R_SM, ACCENT.gamma_multiply(dim));
            icon(
                ui,
                bx.shrink(2.),
                Icon::Check,
                Color32::WHITE.gamma_multiply(dim),
            );
        } else {
            p.rect_filled(
                bx,
                R_SM,
                if hot { ELEVATED } else { INPUT }.gamma_multiply(dim),
            );
            p.rect_stroke(
                bx,
                R_SM,
                Stroke::new(
                    1.0_f32,
                    if hot { white(130) } else { BORDER_STRONG }.gamma_multiply(dim),
                ),
                StrokeKind::Inside,
            );
        }
        let fg = if *checked || hot { TEXT } else { TEXT_2 }.gamma_multiply(dim);
        p.galley(
            pos2(bx.right() + gap, rect.center().y - galley.size().y * 0.5),
            galley,
            fg,
        );
        if resp.has_focus() {
            focus_ring(ui, bx, R_SM);
        }
    }
    if ui.is_enabled() {
        resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    resp
}

/// `checkbox` as a widget, for `ui.add_enabled`.
pub fn check<'a>(checked: &'a mut bool, label_text: impl Into<String>) -> impl egui::Widget + 'a {
    let label_text = label_text.into();
    move |ui: &mut Ui| checkbox(ui, checked, &label_text)
}

pub fn dropdown_icon(
    ui: &Ui,
    rect: Rect,
    visuals: &egui::style::WidgetVisuals,
    is_open: bool,
    _above_or_below: egui::AboveOrBelow,
) {
    let color = if is_open {
        TEXT
    } else {
        visuals.fg_stroke.color.linear_multiply(0.75)
    };
    let s = 11.;
    let cx = rect.center().x;
    let cy = rect.center().y;
    let pts = if is_open {
        vec![
            pos2(cx - s * 0.34, cy + s * 0.16),
            pos2(cx, cy - s * 0.18),
            pos2(cx + s * 0.34, cy + s * 0.16),
        ]
    } else {
        vec![
            pos2(cx - s * 0.34, cy - s * 0.16),
            pos2(cx, cy + s * 0.18),
            pos2(cx + s * 0.34, cy - s * 0.16),
        ]
    };
    ui.painter()
        .add(Shape::line(pts, Stroke::new(1.35_f32, color)));
}

fn select_layout(ui: &Ui, current: &str) -> (std::sync::Arc<egui::Galley>, f32) {
    let g = ui.painter().layout_no_wrap(
        current.to_owned(),
        font(12.5, Weight::Medium),
        Color32::PLACEHOLDER,
    );
    let width = (g.size().x + 36.).max(88.);
    (g, width)
}

pub fn select_width(ui: &Ui, current: &str) -> f32 {
    select_layout(ui, current).1
}

pub fn select<T: PartialEq + Copy>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    value: &mut T,
    options: &[(T, String)],
) -> bool {
    let id = ui.make_persistent_id(id_salt);
    let current = options
        .iter()
        .find(|(v, _)| v == value)
        .map_or("", |(_, label)| label.as_str());
    let (g, btn_w) = select_layout(ui, current);
    let (rect, resp) = ui.allocate_exact_size(vec2(btn_w, 28.), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, ui.is_enabled(), current));
    let is_open = ui.memory(|m| m.is_popup_open(id));
    if resp.clicked() && ui.is_enabled() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    let hot = ui.is_enabled() && resp.hovered();
    let dim = if ui.is_enabled() { 1. } else { 0.45 };
    let p = ui.painter();
    let bg = if is_open || hot { ELEVATED } else { RAISED }.gamma_multiply(dim);
    let border = if is_open || hot { BORDER_HOVER } else { BORDER }.gamma_multiply(dim);
    p.rect_filled(rect, R_MD, bg);
    p.rect_stroke(rect, R_MD, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    if resp.has_focus() {
        focus_ring(ui, rect, R_MD);
    }
    p.galley(
        pos2(rect.left() + 10., rect.center().y - g.size().y * 0.5),
        g,
        TEXT.gamma_multiply(dim),
    );
    let chev = Rect::from_center_size(pos2(rect.right() - 12., rect.center().y), vec2(12., 12.));
    icon(
        ui,
        chev,
        Icon::Down,
        if is_open || hot { TEXT } else { TEXT_3 }.gamma_multiply(dim),
    );
    let mut changed = false;
    egui::popup_below_widget(
        ui,
        id,
        &resp,
        egui::PopupCloseBehavior::CloseOnClick,
        |ui| {
            ui.set_min_width(btn_w.max(132.));
            ui.spacing_mut().item_spacing.y = 2.;
            for (opt, label_text) in options {
                let selected = *opt == *value;
                let og = ui.painter().layout_no_wrap(
                    label_text.clone(),
                    font(
                        12.5,
                        if selected {
                            Weight::Medium
                        } else {
                            Weight::Regular
                        },
                    ),
                    Color32::PLACEHOLDER,
                );
                let (row_r, row_resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::click());
                row_resp.widget_info(|| {
                    WidgetInfo::selected(
                        WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        selected,
                        label_text,
                    )
                });
                if row_resp.has_focus() {
                    focus_ring(ui, row_r.shrink(3.), R_SM);
                }
                if row_resp.hovered() {
                    ui.painter().rect_filled(row_r, R_SM, HOVER);
                } else if selected {
                    ui.painter().rect_filled(row_r, R_SM, white(8));
                }
                ui.painter().galley(
                    pos2(row_r.left() + 8., row_r.center().y - og.size().y * 0.5),
                    og,
                    if selected || row_resp.hovered() {
                        TEXT
                    } else {
                        TEXT_2
                    },
                );
                if selected {
                    icon_at(
                        ui,
                        pos2(row_r.right() - 12., row_r.center().y),
                        Icon::Check,
                        12.,
                        ACCENT_TEXT,
                    );
                }
                if row_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    if !selected {
                        *value = *opt;
                        changed = true;
                    }
                    ui.memory_mut(|m| m.close_popup());
                }
            }
        },
    );
    if ui.is_enabled() {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    changed
}

/// Title-and-hint block of a settings row. A horizontal row top-aligns a block
/// it can't measure in advance, so pad it away from the dividers.
pub fn row_text(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.;
        ui.add_space(8.);
        add(ui);
        ui.add_space(8.);
    });
}

/// Leave enough room to read the hint, or move the controls below it.
pub fn setting_controls(
    ui: &mut Ui,
    controls_width: f32,
    description: impl FnOnce(&mut Ui),
    controls: impl FnOnce(&mut Ui),
) {
    let text_width = ui.available_width() - controls_width.ceil() - ui.spacing().item_spacing.x;
    if controls_width == 0. {
        row_text(ui, description);
    } else if text_width < 220. {
        row_text(ui, description);
        ui.horizontal_wrapped(controls);
        ui.add_space(6.);
    } else {
        ui.horizontal(|ui| {
            row_text(ui, |ui| {
                ui.set_width(text_width);
                description(ui);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), controls);
        });
    }
}

#[cfg(test)]
pub(crate) fn check_setting_layout(mut draw: impl FnMut(&mut Ui), hint: &str, controls: &[&str]) {
    let ctx = egui::Context::default();
    crate::theme::install(&ctx);
    let mut available = Rect::NOTHING;
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760., 540.))),
            ..Default::default()
        },
        |ctx| {
            egui::SidePanel::left("sidebar")
                .exact_width(SIDEBAR_W)
                .show(ctx, |_| {});
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_width(ui.available_width() - 28.);
                card(ui, |ui| {
                    available = ui.max_rect();
                    draw(ui);
                });
            });
        },
    );
    let bounds = |name: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(t) if t.galley.text().starts_with(name) => {
                    assert!(!t.galley.elided, "{name}");
                    let rect = Rect::from_min_size(t.pos, t.galley.size());
                    assert!(
                        available.expand(1.).contains_rect(rect),
                        "{name} {rect:?} {available:?}"
                    );
                    Some(rect)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {name}"))
    };
    let hint = bounds(hint);
    for name in controls {
        assert!(!hint.intersects(bounds(name)), "{name} covers the hint");
    }
}

/// egui starts a new modal 400px tall and then keeps the size it had. Call this
/// first so a tall dialog can use the window.
pub fn fill_height(ui: &mut Ui) {
    let height = ui.ctx().screen_rect().height() - 80.;
    ui.set_max_height(height);
}

pub fn collapsing<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    collapsing_with(ui, title, title, false, add)
}

/// For titles that change, such as ones carrying a count or a reading, and for
/// sections that start open.
pub fn collapsing_with<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    title: &str,
    default_open: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let id = ui.make_persistent_id(("wp-collapse", id_salt));
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(id, default_open));
    let mut job = egui::text::LayoutJob::simple_singleline(
        title.to_owned(),
        font(13., Weight::Medium),
        Color32::PLACEHOLDER,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((ui.available_width() - 26.).max(40.));
    let g = ui.fonts(|f| f.layout_job(job));
    let elided = g.elided;
    let (rect, mut resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::CollapsingHeader, ui.is_enabled(), title));
    if elided {
        resp = resp.on_hover_text(title);
    }
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_persisted(id, open));
    }
    if resp.hovered() {
        ui.painter().rect_filled(rect, R_SM, HOVER);
    }
    let ic_rect = Rect::from_center_size(pos2(rect.left() + 8., rect.center().y), vec2(12., 12.));
    icon(
        ui,
        ic_rect,
        if open { Icon::Down } else { Icon::Chevron },
        if open || resp.hovered() { TEXT } else { TEXT_3 },
    );
    ui.painter().galley(
        pos2(rect.left() + 22., rect.center().y - g.size().y * 0.5),
        g,
        if open || resp.hovered() { TEXT } else { TEXT_2 },
    );
    if resp.has_focus() {
        focus_ring(ui, rect, R_SM);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if open {
        Some(
            Frame::new()
                .inner_margin(Margin {
                    left: 22,
                    right: 0,
                    top: 4,
                    bottom: 4,
                })
                .show(ui, add)
                .inner,
        )
    } else {
        None
    }
}

pub fn toggle(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(32., 18.), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let value = *on;
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, value, name));
    let t = ui.ctx().animate_bool(resp.id, *on);
    let p = ui.painter();
    let dim = if ui.is_enabled() { 1. } else { 0.4 };
    let bg = if *on { ACCENT } else { white(28) }.gamma_multiply(dim);
    p.rect_filled(rect, CornerRadius::same(9), bg);
    let x = egui::lerp(rect.left() + 9.0..=rect.right() - 9., t);
    p.circle_filled(
        pos2(x, rect.center().y),
        7.,
        Color32::WHITE.gamma_multiply(dim),
    );
    if resp.has_focus() {
        focus_ring(ui, rect, 9);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn segmented_width<T>(ui: &Ui, options: &[(T, &str)]) -> f32 {
    let natural: f32 = options
        .iter()
        .map(|(_, name)| {
            let g = ui.painter().layout_no_wrap(
                (*name).to_owned(),
                font(12., Weight::Medium),
                Color32::PLACEHOLDER,
            );
            (g.size().x + 18.).max(52.) + 3.
        })
        .sum();
    natural + 6.
}

pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    // Wrap only when the control can't fit on a row of its own.
    let wrap = segmented_width(ui, options) > ui.max_rect().width();
    Frame::new()
        .fill(INPUT)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(R_MD)
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(3., 3.);
            let layout = Layout::left_to_right(Align::Center).with_main_wrap(wrap);
            let layout = if ui.layout().prefer_right_to_left() {
                Layout::right_to_left(Align::Center).with_main_wrap(wrap)
            } else {
                layout
            };
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 24.), layout, |ui| {
                let rtl = ui.layout().prefer_right_to_left();
                for index in 0..options.len() {
                    let (v, name) = &options[if rtl {
                        options.len() - 1 - index
                    } else {
                        index
                    }];
                    let sel = *value == *v;
                    let g = ui.painter().layout_no_wrap(
                        (*name).to_owned(),
                        font(12., Weight::Medium),
                        Color32::PLACEHOLDER,
                    );
                    let width = (g.size().x + 18.).max(52.);
                    let (rect, resp) = ui.allocate_exact_size(vec2(width, 24.), Sense::click());
                    resp.widget_info(|| {
                        WidgetInfo::selected(WidgetType::RadioButton, true, sel, *name)
                    });
                    if sel {
                        ui.painter().rect_filled(rect, R_SM, ELEVATED);
                        ui.painter().rect_stroke(
                            rect,
                            R_SM,
                            Stroke::new(1.0_f32, BORDER),
                            StrokeKind::Inside,
                        );
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, R_SM, HOVER);
                    }
                    ui.painter().galley(
                        rect.center() - g.size() / 2.,
                        g,
                        if sel { TEXT } else { TEXT_2 },
                    );
                    if resp.has_focus() {
                        focus_ring(ui, rect, R_SM);
                    }
                    if resp.clicked() && !sel {
                        *value = *v;
                        changed = true;
                    }
                }
            });
        });
    changed
}

#[cfg(any(not(windows), feature = "dev-vault"))]
pub fn search_field(
    ui: &mut Ui,
    query: &mut String,
    hint: &str,
    shortcut: Option<&str>,
    id: egui::Id,
) -> Response {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 30.), Sense::hover());
    let has_focus = ui.memory(|m| m.has_focus(id));
    let p = ui.painter();
    p.rect_filled(rect, R_MD, INPUT);
    p.rect_stroke(
        rect,
        R_MD,
        Stroke::new(1.0_f32, if has_focus { FOCUS } else { BORDER_STRONG }),
        StrokeKind::Inside,
    );
    icon(
        ui,
        Rect::from_min_size(
            pos2(rect.left() + 9., rect.center().y - 7.),
            Vec2::splat(14.),
        ),
        Icon::Search,
        TEXT_3,
    );
    let mut right = rect.right() - 6.;
    if let (Some(s), true) = (shortcut, query.is_empty() && !has_focus) {
        let g = ui
            .painter()
            .layout_no_wrap(s.to_owned(), font(11., Weight::Medium), TEXT_2);
        let kr = Rect::from_min_size(
            pos2(right - g.size().x - 10., rect.center().y - 9.),
            vec2(g.size().x + 10., 18.),
        );
        ui.painter().rect_filled(kr, R_SM, white(8));
        ui.painter()
            .rect_stroke(kr, R_SM, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
        ui.painter().galley(kr.center() - g.size() / 2., g, TEXT_2);
        right = kr.left() - 4.;
    }
    let edit = Rect::from_min_max(
        pos2(rect.left() + 30., rect.top() + 1.),
        pos2(right, rect.bottom() - 1.),
    );
    ui.put(
        edit,
        crate::widgets::edit(
            egui::TextEdit::singleline(query)
                .id(id)
                .hint_text(RichText::new(hint).color(TEXT_3))
                .font(font(13., Weight::Regular))
                .frame(false)
                .text_color(TEXT)
                .vertical_align(Align::Center)
                .margin(Margin::symmetric(0, 6)),
        ),
    )
}

pub fn stat(ui: &mut Ui, caption: &str, value: &str, mono_value: bool, color: Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.;
        label(ui, text(caption, 12., Weight::Regular, TEXT_3));
        if mono_value {
            label(ui, mono_text(value, 13., color));
        } else {
            label(ui, text(value, 13., Weight::Medium, color));
        }
    });
}

pub fn kv_row(ui: &mut Ui, key: &str, value: &str, mono_value: bool) -> Response {
    ui.horizontal(|ui| {
        ui.set_min_height(22.);
        ui.allocate_ui_with_layout(
            vec2(104., 22.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_width(104.);
                label(ui, text(key, 13., Weight::Regular, TEXT_3))
            },
        );
        if mono_value {
            label(ui, mono_text(value, 12.5, TEXT))
        } else {
            label(ui, text(value, 13., Weight::Regular, TEXT))
        }
    })
    .inner
}

pub fn align_center<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.with_layout(Layout::top_down(Align::Center), add).inner
}

pub fn edit(field: egui::TextEdit<'_>) -> impl egui::Widget + '_ {
    editor(field, false)
}

fn private_edit(field: egui::TextEdit<'_>) -> impl egui::Widget + '_ {
    editor(field.password(true), true)
}

fn editor(field: egui::TextEdit<'_>, private: bool) -> impl egui::Widget + '_ {
    move |ui: &mut Ui| {
        // egui moves the caret on any pointer press, including a context click.
        let previous = if ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary)) {
            ui.memory(|m| m.focused()).and_then(|id| {
                let range = egui::TextEdit::load_state(ui.ctx(), id)?
                    .cursor
                    .char_range()?;
                (range.primary.index != range.secondary.index).then_some((id, range))
            })
        } else {
            None
        };
        let resting = ui.visuals().widgets.inactive.bg_stroke;
        ui.visuals_mut().widgets.inactive.bg_stroke.color = BORDER_STRONG;
        let mut output = field.show(ui);
        ui.visuals_mut().widgets.inactive.bg_stroke = resting;
        let response = output.response;
        if !response.enabled() {
            return response;
        }
        if let Some((id, range)) = previous
            && id == response.id
            && response.hovered()
        {
            output.state.cursor.set_char_range(Some(range));
            output.state.clone().store(ui.ctx(), id);
        }
        if response.secondary_clicked() {
            response.request_focus();
        }
        response.context_menu(|ui| {
            use egui::ViewportCommand::*;
            ui.set_min_width(146.);
            let selected = output
                .state
                .cursor
                .range(&output.galley)
                .is_some_and(|r| !r.is_empty());
            for (name, shortcut, cmd) in [
                ("Cut", "Ctrl+X", RequestCut),
                ("Copy", "Ctrl+C", RequestCopy),
                ("Paste", "Ctrl+V", RequestPaste),
            ] {
                let paste = matches!(cmd, RequestPaste);
                if private && !paste {
                    continue;
                }
                if ui
                    .add_enabled(
                        paste || selected,
                        egui::Button::new(name).shortcut_text(shortcut),
                    )
                    .clicked()
                {
                    ui.close_menu();
                    response.request_focus();
                    ui.ctx().send_viewport_cmd(cmd);
                    ui.ctx().request_repaint();
                }
            }
            ui.separator();
            if ui
                .add_enabled(
                    !output.galley.text().is_empty(),
                    egui::Button::new("Select all").shortcut_text("Ctrl+A"),
                )
                .clicked()
            {
                output
                    .state
                    .cursor
                    .set_range(Some(egui::text::CursorRange::select_all(&output.galley)));
                output.state.clone().store(ui.ctx(), response.id);
                ui.close_menu();
                response.request_focus();
            }
        });
        response
    }
}

pub fn password(ui: &mut Ui, caption: &str, value: &mut String, hint: &str, width: f32) -> bool {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.;
        let caption = label(ui, text(caption, 12., Weight::Medium, TEXT_2));
        let field = ui
            .add_sized(
                vec2(width, 30.),
                private_edit(
                    egui::TextEdit::singleline(value)
                        .hint_text(hint)
                        .font(font(13., Weight::Regular))
                        .margin(Margin::symmetric(8, 6)),
                ),
            )
            .labelled_by(caption.id);
        // Don't leave old passphrases in the text editor's undo history.
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field.id) {
            state.clear_undoer();
            egui::TextEdit::store_state(ui.ctx(), field.id, state);
        }
        field.changed()
    })
    .inner
}

pub fn field(ui: &mut Ui, caption: &str, value: &mut String, hint: &str, w: f32) -> Response {
    labelled_field(ui, caption, egui::TextEdit::singleline(value), hint, w)
}

pub fn field_with_id(
    ui: &mut Ui,
    id: egui::Id,
    caption: &str,
    value: &mut String,
    hint: &str,
    w: f32,
) -> Response {
    labelled_field(
        ui,
        caption,
        egui::TextEdit::singleline(value).id(id),
        hint,
        w,
    )
}

fn labelled_field(
    ui: &mut Ui,
    caption: &str,
    field: egui::TextEdit<'_>,
    hint: &str,
    w: f32,
) -> Response {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.;
        let caption = label(ui, text(caption, 12., Weight::Medium, TEXT_2));
        ui.add_sized(
            vec2(w, 30.),
            edit(
                field
                    .hint_text(RichText::new(hint).color(TEXT_3))
                    .font(font(13., Weight::Regular))
                    .margin(Margin::symmetric(8, 6)),
            ),
        )
        .labelled_by(caption.id)
    })
    .inner
}

// Store a stable identity across refreshes. Derive the row only while handling
// an arrow key so that a resort cannot redirect a later action.
pub fn move_selection<T>(
    list: &[T],
    selected: Option<&str>,
    next: bool,
    key: impl Fn(&T) -> &str,
) -> Option<String> {
    let last = list.len().checked_sub(1)?;
    let current = list.iter().position(|row| Some(key(row)) == selected);
    let i = if next {
        current.map_or(0, |i| (i + 1).min(last))
    } else {
        current.map_or(last, |i| i.saturating_sub(1))
    };
    Some(key(&list[i]).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_identify_inputs_with_shared_placeholders_after_validation() {
        use egui::accesskit::Role;

        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.enable_accesskit();
        for invalid in [false, true] {
            let out = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut port = if invalid {
                        "invalid".into()
                    } else {
                        String::new()
                    };
                    field(ui, "TCP port", &mut port, "Optional", 96.);
                    if invalid {
                        ui.label("Invalid port");
                    }
                    let id = egui::Id::new("required-interface");
                    let response = field_with_id(
                        ui,
                        id,
                        "Required interface",
                        &mut String::new(),
                        "Optional",
                        168.,
                    );
                    assert_eq!(response.id, id);
                    password(
                        ui,
                        "Password",
                        &mut String::from("sample"),
                        "Optional",
                        168.,
                    );
                });
            });
            let nodes = out.platform_output.accesskit_update.unwrap().nodes;
            let mut names = Vec::new();
            for (_, input) in &nodes {
                if matches!(input.role(), Role::TextInput | Role::PasswordInput) {
                    assert_eq!(input.labelled_by().len(), 1);
                    let (_, caption) = nodes
                        .iter()
                        .find(|(id, _)| *id == input.labelled_by()[0])
                        .unwrap();
                    assert_eq!(caption.role(), Role::Label);
                    names.push((input.role(), caption.value().unwrap()));
                }
            }
            assert_eq!(names.len(), 3);
            assert!(names.contains(&(Role::TextInput, "TCP port")));
            assert!(names.contains(&(Role::TextInput, "Required interface")));
            assert!(names.contains(&(Role::PasswordInput, "Password")));
        }
    }

    #[test]
    fn missing_glyphs_have_distinct_visible_codes_and_preserve_accessible_names() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        // Use only egui's bundled fonts so the test also covers machines with CJK fonts installed.
        let mut fonts = egui::FontDefinitions::default();
        let regular = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts
            .families
            .insert(egui::FontFamily::Name("medium".into()), regular);
        ctx.set_fonts(fonts);
        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                nav_row(ui, None, "東京", false, None, None);
                nav_row(ui, None, "大阪", false, None, None);
                label(ui, text("[U+6771]京", 13., Weight::Regular, TEXT));
                label(ui, text("[U+6771]", 13., Weight::Regular, TEXT));
                label(ui, text("Wi-Fi 한글", 13., Weight::Regular, TEXT));
                label(ui, text("Café", 13., Weight::Regular, TEXT));
            });
        });
        let painted: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect();
        assert!(painted.contains(&"[U+6771][U+4EAC]"));
        assert!(painted.contains(&"[U+5927][U+962A]"));
        assert!(painted.contains(&"[U+005B]U+6771][U+4EAC]"));
        assert!(painted.contains(&"[U+005B]U+6771]"));
        assert!(painted.contains(&"Wi-Fi [U+D55C][U+AE00]"));
        assert!(painted.contains(&"Café"));
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        assert!(nodes.iter().any(|(_, n)| n.label() == Some("東京")));
        assert!(nodes.iter().any(|(_, n)| n.value() == Some("Wi-Fi 한글")));
    }

    #[test]
    fn fallback_labels_copy_original_names_and_rows_keep_their_primary_action() {
        use egui::{Event, OutputCommand, PointerButton, RawInput};
        let press = |pos, button, pressed| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Default::default(),
                },
            ]
        };
        let center = |out: &egui::FullOutput, name: &str| {
            out.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == name => Some(t.pos + t.galley.size() / 2.),
                    _ => None,
                })
                .unwrap()
        };
        for row in [false, true] {
            let ctx = egui::Context::default();
            let draw = |events| {
                let mut clicked = false;
                let out = ctx.run(
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let name = text("東京", 13., Weight::Regular, TEXT);
                            if row {
                                let (rect, response) =
                                    ui.allocate_exact_size(vec2(260., 44.), Sense::click());
                                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                                row_label(&mut child, name, &response);
                                clicked |= response.clicked();
                            } else {
                                wrapped_label(ui, name);
                            }
                        });
                    },
                );
                (out, clicked)
            };
            let pos = center(&draw(vec![]).0, "[U+6771][U+4EAC]");
            draw(press(pos, PointerButton::Primary, true));
            assert_eq!(draw(press(pos, PointerButton::Primary, false)).1, row);
            let copied = OutputCommand::CopyText("東京".into());
            if !row {
                assert_eq!(
                    draw(vec![Event::Copy]).0.platform_output.commands,
                    std::slice::from_ref(&copied)
                );
            }
            draw(press(pos, PointerButton::Secondary, true));
            assert!(!draw(press(pos, PointerButton::Secondary, false)).1);
            draw(vec![]);
            let copy = center(&draw(vec![]).0, "Copy");
            draw(press(copy, PointerButton::Primary, true));
            let (out, clicked) = draw(press(copy, PointerButton::Primary, false));
            assert!(!clicked);
            assert_eq!(out.platform_output.commands, [copied]);
        }
    }

    #[test]
    fn context_menu_paste_targets_the_clicked_field_and_respects_passwords() {
        use egui::{Event, PointerButton, RawInput, ViewportCommand};
        for private in [false, true] {
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let mut value = String::from("office");
            let mut other = String::from("unchanged");
            let mut draw = |events| {
                ctx.run(
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let field = egui::TextEdit::singleline(&mut value);
                            if private {
                                ui.add(private_edit(field));
                            } else {
                                ui.add(edit(field));
                            }
                            ui.add(edit(egui::TextEdit::singleline(&mut other)));
                        });
                    },
                )
            };
            let button = |pos, button, pressed| {
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: Default::default(),
                    },
                ]
            };
            let pos = pos2(72., 18.);
            draw(vec![]);
            draw(button(pos, PointerButton::Primary, true));
            draw(button(pos, PointerButton::Primary, false));
            draw(vec![Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }]);
            draw(button(pos, PointerButton::Secondary, true));
            draw(button(pos, PointerButton::Secondary, false));
            draw(vec![]);
            let out = draw(vec![]);
            let item = |name: &str| {
                out.shapes.iter().find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == name => Some(t.pos + vec2(4., 5.)),
                    _ => None,
                })
            };
            assert_eq!(item("Copy").is_some(), !private);
            assert_eq!(item("Cut").is_some(), !private);
            assert!(item("Select all").is_some());
            let paste = item("Paste").unwrap();
            draw(button(paste, PointerButton::Primary, true));
            let out = draw(button(paste, PointerButton::Primary, false));
            assert!(out.viewport_output.values().any(|o| {
                o.commands
                    .iter()
                    .any(|c| matches!(c, ViewportCommand::RequestPaste))
            }));
            draw(vec![Event::Paste("ℤ".into())]);
            assert_eq!(value, "ℤ");
            assert_eq!(other, "unchanged");
        }
    }

    #[test]
    fn inventory_controls_fit_narrow_windows_and_clamp_after_deletes() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 600.))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let width = ui.available_width();
                let mut page = usize::MAX;
                assert_eq!(pagination(ui, &mut page, 10001, 25), 10000..10001);
                assert_eq!(pagination(ui, &mut page, 10000, 25), 9975..10000);
                assert_eq!(pagination(ui, &mut page, 0, 25), 0..0);
                assert_eq!(page, 0);
                ui.horizontal_wrapped(|ui| {
                    name_cell(ui, &"Long name ".repeat(32), 150.);
                    Button::new("Use in SNMP").size(Size::Small).show(ui);
                });
                assert!(ui.min_rect().width() <= width + 1.);
            });
        });
    }

    #[test]
    fn navigation_follows_the_selected_identity_when_rows_move() {
        let rows = ["a", "b", "c"];
        let selected = move_selection(&rows, Some("a"), true, |row| row).unwrap();
        assert_eq!(selected, "b");
        let ordered = ["b", "a", "c"];
        assert_eq!(
            move_selection(&ordered, Some(&selected), true, |row| row).as_deref(),
            Some("a")
        );
        assert_eq!(
            move_selection(&ordered, Some(&selected), false, |row| row).as_deref(),
            Some("b")
        );
        assert!(move_selection::<&str>(&[], Some(&selected), true, |row| row).is_none());
    }
}
