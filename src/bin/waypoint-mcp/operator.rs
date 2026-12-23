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
struct Notice(Zeroizing<String>, Instant);
impl eframe::App for Notice {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.1.elapsed() >= Duration::from_secs(60) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Waypoint pairing");
            ui.label("Synthetic data only. Match the conversation and scope in Waypoint.");
            ui.separator();
            if let Some((scope, code)) = self.0.split_once("\n\n") {
                ui.monospace(scope);
                ui.collapsing("Show pairing code", |ui| {
                    ui.monospace(code);
                });
            }
            ui.separator();
            ui.label("Enter this code only in the Waypoint preview. Never send it to an agent.");
        });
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
            viewport: egui::ViewportBuilder::default().with_inner_size([360., 220.]),
            ..Default::default()
        },
        Box::new(move |_| Ok(Box::new(Notice(text, Instant::now())))),
    )
    .map_err(|_| io::Error::other("operator unavailable"))
}
