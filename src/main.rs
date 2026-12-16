#![forbid(unsafe_code)]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use eframe::egui::{self, Color32, RichText, Vec2};
use std::time::{Duration, Instant};
use waypoint::{Device, Kind, Profile, Result, Vault};

const BASE: Color32 = Color32::from_rgb(15, 22, 31);
const PANEL: Color32 = Color32::from_rgb(25, 36, 49);
const MINT: Color32 = Color32::from_rgb(104, 232, 194);
const MUTED: Color32 = Color32::from_rgb(166, 184, 204);

fn main() -> eframe::Result<()> {
    eframe::run_native(
        "Waypoint",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([900., 570.])
                .with_min_inner_size([740., 500.]),
            ..Default::default()
        },
        Box::new(|cc| {
            let mut style = (*cc.egui_ctx.style()).clone();
            style.visuals = egui::Visuals::dark();
            style.visuals.panel_fill = BASE;
            style.visuals.override_text_color = Some(Color32::from_rgb(234, 240, 248));
            style.visuals.selection.bg_fill = Color32::from_rgb(34, 75, 77);
            style.spacing.item_spacing = Vec2::new(10., 10.);
            style.spacing.button_padding = Vec2::new(15., 10.);
            cc.egui_ctx.set_style(style);
            Ok(Box::new(App::default()))
        }),
    )
}

fn open() -> Result<Vault> {
    let dirs = directories::ProjectDirs::from("com", "Astra", "Waypoint")
        .ok_or("No application data directory.")?;
    let dir = dirs.data_local_dir();
    std::fs::create_dir_all(dir).map_err(|_| "Cannot create application directory.")?;
    Vault::open(&dir.join("profiles.sqlite3"), &Device::new()?)
}

#[derive(Default)]
struct App {
    vault: Option<Vault>,
    sites: Vec<(String, String)>,
    selected: usize,
    notice: &'static str,
    confirm: bool,
    activity: Option<Instant>,
}

fn primary(ui: &mut egui::Ui, label: &str) -> bool {
    ui.add(
        egui::Button::new(RichText::new(label).strong().color(BASE))
            .fill(MINT)
            .corner_radius(8),
    )
    .clicked()
}

impl App {
    fn refresh(&mut self) -> Result<()> {
        self.confirm = false;
        let vault = self.vault.as_ref().ok_or("Locked")?;
        self.sites = vault
            .ids()?
            .into_iter()
            .map(|id| {
                let label = vault.read(&id, Kind::Account)?;
                let label =
                    std::str::from_utf8(label.expose()).map_err(|_| "Invalid profile label.")?;
                Ok((id, label.to_owned()))
            })
            .collect::<Result<_>>()?;
        self.selected = self.selected.min(self.sites.len().saturating_sub(1));
        Ok(())
    }

    fn unlock(&mut self) -> Result<()> {
        self.vault = Some(open()?);
        self.refresh()?;
        self.activity = Some(Instant::now());
        self.notice = "Vault unlocked";
        Ok(())
    }

    fn contents(&mut self, ui: &mut egui::Ui) -> Result<()> {
        ui.horizontal(|ui| {
            ui.heading(RichText::new("WAYPOINT").color(MINT).strong());
            ui.label(RichText::new("  /  Local vault").color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.vault.is_some() && ui.button("Lock vault").clicked() {
                    *self = Self::default();
                }
                ui.label(RichText::new("SYNTHETIC DATA").small().color(MUTED));
            });
        });
        ui.separator();
        ui.add_space(12.);
        let Some(v) = &self.vault else {
            ui.vertical_centered(|ui| -> Result<()> {
                ui.add_space(84.);
                ui.label(RichText::new("Your device vault").size(32.).strong());
                ui.label(
                    RichText::new("Explore encrypted UniFi profiles using generated test data.")
                        .color(MUTED),
                );
                ui.add_space(12.);
                if primary(ui, "Open with OS keychain") {
                    self.unlock()?;
                }
                ui.label("No account sign-in or VPN connection.");
                Ok(())
            })
            .inner?;
            return Ok(());
        };
        let mut refresh = false;
        ui.horizontal_top(|ui| -> Result<()> {
            ui.allocate_ui_with_layout(
                Vec2::new(222., 340.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| -> Result<()> {
                    ui.label(
                        RichText::new(format!("SITES    {}", self.sites.len()))
                            .small()
                            .color(MUTED),
                    );
                    if primary(ui, "+   Add sample site") {
                        let number = (1..)
                            .find(|i| {
                                !self
                                    .sites
                                    .iter()
                                    .any(|(_, n)| n == &format!("Studio {i:02}"))
                            })
                            .unwrap();
                        v.add(Profile::sample(&format!("Studio {number:02}"))?)?;
                        self.selected = self.sites.len();
                        self.notice = "Four fields encrypted and saved";
                        refresh = true;
                    }
                    egui::ScrollArea::vertical()
                        .max_height(252.)
                        .show(ui, |ui| {
                            for (i, (_, label)) in self.sites.iter().enumerate() {
                                if ui
                                    .add_sized(
                                        [205., 36.],
                                        egui::Button::new(label.as_str())
                                            .selected(self.selected == i),
                                    )
                                    .clicked()
                                {
                                    self.selected = i;
                                    self.confirm = false;
                                    self.notice = "";
                                }
                            }
                        });
                    Ok(())
                },
            )
            .inner?;
            ui.vertical(|ui| -> Result<()> {
                egui::Frame::new()
                    .inner_margin(22)
                    .fill(PANEL)
                    .corner_radius(14)
                    .show(ui, |ui| -> Result<()> {
                        ui.set_min_size(Vec2::new(ui.available_width(), 292.));
                        let Some((id, label)) = self.sites.get(self.selected) else {
                            ui.add_space(60.);
                            ui.heading("No saved sites");
                            ui.label("Add a sample site to create four encrypted records.");
                            ui.label("Lock and reopen the vault to check persistence.");
                            return Ok(());
                        };
                        ui.label(RichText::new(label).size(26.).strong());
                        ui.label(RichText::new("AES-256-GCM    /    Device keychain").color(MINT));
                        ui.separator();
                        for field in [
                            "Account settings",
                            "UniFi session",
                            "Teleport pairing",
                            "WireGuard private key",
                        ] {
                            ui.horizontal(|ui| {
                                ui.label(field);
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(RichText::new("••••  ••••  ••••").color(MUTED));
                                    },
                                );
                            });
                        }
                        ui.add_space(10.);
                        ui.horizontal_wrapped(|ui| -> Result<()> {
                            if self.confirm {
                                if ui.button("Delete this site").clicked() {
                                    v.remove(id)?;
                                    refresh = true;
                                    self.notice = "Site deleted";
                                }
                                if ui.button("Cancel").clicked() {
                                    self.confirm = false;
                                }
                            } else {
                                if primary(ui, "Verify") {
                                    v.verify(id)?;
                                    self.notice = "All four fields decrypted and authenticated";
                                }
                                if ui.button("Regenerate").clicked() {
                                    v.verify(id)?;
                                    v.replace(id, Profile::sample(label)?)?;
                                    self.notice = "Sample credentials replaced";
                                }
                                if ui.button("Delete…").clicked() {
                                    self.confirm = true;
                                }
                            }
                            Ok(())
                        })
                        .inner
                    })
                    .inner
            })
            .inner
        })
        .inner?;
        if refresh {
            self.refresh()?;
        }
        Ok(())
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(last) = self.activity {
            if last.elapsed() >= Duration::from_secs(300)
                || ctx.input(|i| i.key_pressed(egui::Key::Escape))
            {
                *self = Self::default();
                self.notice = "Vault locked";
            } else if ctx.input(|i| !i.events.is_empty()) {
                self.activity = Some(Instant::now());
            }
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(24).fill(BASE))
            .show(ctx, |ui| {
                if let Err(e) = self.contents(ui) {
                    *self = Self::default();
                    self.notice = e;
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.label(RichText::new(self.notice).color(MUTED));
                    ui.separator();
                });
            });
    }
}
