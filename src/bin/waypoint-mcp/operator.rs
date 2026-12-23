use eframe::egui;
use std::{
    io::{self, Read, Write},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
pub struct Window(Child);
impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Window {
    pub fn open(message: &str) -> super::Result<Self> {
        let err = "operator_unavailable";
        let mut window = Self(
            Command::new(std::env::current_exe().map_err(|_| err)?)
                .arg("--operator")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| err)?,
        );
        window
            .0
            .stdin
            .take()
            .ok_or(err)?
            .write_all(message.as_bytes())
            .map_err(|_| err)?;
        Ok(window)
    }
}
#[path = "../consent/mod.rs"]
mod consent;
struct Notice(Zeroizing<String>, Instant, bool);
impl eframe::App for Notice {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.1.elapsed() >= Duration::from_secs(60) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        use consent::*;
        page(
            ctx,
            true,
            "1. Match your request",
            60_u64.saturating_sub(self.1.elapsed().as_secs()),
            |ui| {
                if let Some((scope, code)) = self.0.split_once("\n\n")
                    && let Some((conversation, check)) = scope.split_once('\n')
                {
                    details(ui, &check.replace(" · ", "  ·  "), conversation);
                    ui.label(bold("Confirm the site and conversation", 14.));
                    ui.label(muted("Both windows should show the same request."));
                    ui.add_space(5.);
                    if self.2 {
                        ui.horizontal(|ui| {
                            ui.label(bold(code, 23.));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if button(ui, "Hide code", 104., false).clicked() {
                                        self.2 = false;
                                    }
                                },
                            );
                        });
                    } else if button(ui, "Show pairing code", ui.available_width(), true).clicked()
                    {
                        self.2 = true;
                    }
                    ui.add_space(10.);
                    ui.label(muted(
                        "Use this code only in Waypoint. Keep it out of chat.",
                    ));
                }
            },
        );
    }
}
pub fn show() -> io::Result<()> {
    let mut text = Zeroizing::new(String::new());
    io::stdin().take(256).read_to_string(&mut text)?;
    if text.len() >= 256 || text.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    eframe::run_native(
        "Waypoint pairing",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([460., 385.])
                .with_min_inner_size([460., 385.]),
            ..Default::default()
        },
        Box::new(move |cc| {
            consent::setup(&cc.egui_ctx);
            Ok(Box::new(Notice(text, Instant::now(), false)))
        }),
    )
    .map_err(|_| io::Error::other("operator unavailable"))
}
