use eframe::egui::*;
use std::sync::Arc;
pub const TEXT: Color32 = Color32::from_rgb(245, 245, 249);
pub const MUTED: Color32 = Color32::from_rgb(181, 181, 195);
pub const ACCENT: Color32 = Color32::from_rgb(113, 106, 228);
pub const LINE: Color32 = Color32::from_rgb(61, 61, 73);
pub fn setup(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    for (name, data, family) in [
        (
            "Inter",
            include_bytes!("../../../assets/fonts/Inter-Regular.ttf").as_slice(),
            FontFamily::Proportional,
        ),
        (
            "Semi",
            include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf").as_slice(),
            FontFamily::Name("Semi".into()),
        ),
        (
            "Mono",
            include_bytes!("../../../assets/fonts/JetBrainsMono-Regular.ttf").as_slice(),
            FontFamily::Monospace,
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_static(data)));
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, name.into());
    }
    ctx.set_fonts(fonts);
    ctx.set_visuals(Visuals::dark());
}
pub fn bold(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s)
        .font(FontId::new(size, FontFamily::Name("Semi".into())))
        .color(TEXT)
}
pub fn muted(s: impl Into<String>) -> RichText {
    RichText::new(s).size(13.).color(MUTED)
}
pub fn button(ui: &mut Ui, name: &str, width: f32, primary: bool) -> Response {
    let b = Button::new(bold(name, 14.))
        .corner_radius(8)
        .min_size(vec2(width, 40.));
    ui.add_sized(
        [width, 40.],
        if primary {
            b.fill(ACCENT).stroke(Stroke::NONE)
        } else {
            b.fill(Color32::from_rgb(32, 32, 40))
                .stroke(Stroke::new(1_f32, LINE))
        },
    )
}
pub fn page(ctx: &Context, left: bool, title: &str, remaining: u64, render: impl FnOnce(&mut Ui)) {
    if ctx.data_mut(|d| {
        let sent = d.get_temp_mut_or_default::<bool>(Id::new("placed"));
        !std::mem::replace(sent, true)
    }) && let Some(size) = ctx.input(|i| i.viewport().monitor_size)
        && size.x >= 1000.
        && size.y >= 560.
    {
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos2(
            size.x / 2. + if left { -470. } else { 10. },
            size.y / 2. - 225.,
        )));
    }
    CentralPanel::default()
        .frame(
            Frame::new()
                .fill(Color32::from_rgb(16, 16, 21))
                .inner_margin(26),
        )
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(8., 5.);
            ui.visuals_mut().override_text_color = Some(TEXT);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(26., 26.), Sense::hover());
                ui.painter().rect_filled(rect, 7., ACCENT);
                ui.painter().add(Shape::line(
                    [(6., 9.), (9.5, 18.), (13., 11.), (16.5, 18.), (20., 9.)]
                        .into_iter()
                        .map(|(x, y)| rect.min + vec2(x, y))
                        .collect(),
                    Stroke::new(2.2_f32, Color32::WHITE),
                ));
                ui.label(bold("Waypoint", 15.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    Frame::new()
                        .corner_radius(6)
                        .fill(Color32::from_rgb(41, 38, 68))
                        .inner_margin(Margin::symmetric(9, 4))
                        .show(ui, |ui| {
                            ui.label(
                                bold("Synthetic preview", 12.)
                                    .color(Color32::from_rgb(202, 197, 255)),
                            );
                        });
                });
            });
            ui.add_space(15.);
            ui.horizontal(|ui| {
                ui.label(bold(title, 23.));
                if remaining > 0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(muted(format!(
                            "{:02}:{:02} left",
                            remaining / 60,
                            remaining % 60
                        )));
                    });
                }
            });
            ui.add_space(8.);
            render(ui);
        });
}
pub fn details(ui: &mut Ui, scope: &str, conversation: &str) {
    Frame::new()
        .fill(Color32::from_rgb(26, 26, 34))
        .stroke(Stroke::new(1_f32, LINE))
        .corner_radius(10)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold(scope, 15.));
            ui.label(muted(format!("{conversation}   /   Read only")));
        });
    ui.add_space(9.);
}
