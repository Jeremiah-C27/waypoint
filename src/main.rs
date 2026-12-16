#![forbid(unsafe_code)]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod desktop;
mod network;

use eframe::egui::{self, *};
use std::time::{Duration, Instant};
use waypoint::{Device, Kind, Profile, Result, Vault};

const BG: Color32 = rgb(20, 21, 24);
const SIDE: Color32 = rgb(26, 27, 31);
const LINE: Color32 = rgb(48, 49, 55);
const HOVER: Color32 = rgb(41, 42, 49);
const WHITE: Color32 = rgb(235, 235, 241);
const DIM: Color32 = rgb(158, 160, 173);
const ACCENT: Color32 = rgb(109, 104, 220);
const LILAC: Color32 = rgb(173, 167, 255);
const GREEN: Color32 = rgb(100, 204, 164);
const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn main() -> eframe::Result<()> {
    eframe::run_native(
        "Waypoint",
        eframe::NativeOptions {
            viewport: ViewportBuilder::default()
                .with_inner_size([1140., 740.])
                .with_min_inner_size([880., 620.]),
            ..Default::default()
        },
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(Visuals::dark());
            Ok(Box::new(desktop::Desktop::default()))
        }),
    )
}

fn area(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
fn label(ui: &Ui, x: f32, y: f32, s: &str, size: f32, color: Color32) {
    ui.painter().text(
        pos2(x, y),
        Align2::LEFT_CENTER,
        s,
        FontId::proportional(size),
        color,
    );
}
fn line(ui: &Ui, x: f32, y: f32, end: f32) {
    ui.painter().hline(x..=end, y, Stroke::new(1_f32, LINE));
}
fn logo(ui: &Ui, x: f32, y: f32) {
    let p = ui.painter();
    p.rect_filled(area(x, y, 26., 26.), 7, ACCENT);
    for i in 0..3 {
        let dx = x + 5. + i as f32 * 5.;
        p.line_segment(
            [pos2(dx, y + 17.), pos2(dx + 5., y + 8.)],
            Stroke::new(2.6_f32, WHITE),
        );
    }
}
fn icon(ui: &Ui, x: f32, y: f32, name: &str, c: Color32) {
    let p = ui.painter();
    let st = Stroke::new(1.35_f32, c);
    let seg = |a, b, d, e| {
        p.line_segment([pos2(x + a, y + b), pos2(x + d, y + e)], st);
    };
    let ring = |a, b, r| {
        p.circle_stroke(pos2(x + a, y + b), r, st);
    };
    let box_ = |a, b, w, h| {
        p.rect_stroke(area(x + a, y + b, w, h), 2, st, StrokeKind::Inside);
    };
    match name {
        "search" => {
            ring(6.5, 6.5, 5.);
            seg(10., 10., 15., 15.);
        }
        "lock" => {
            box_(2., 7., 12., 9.);
            box_(4., 1., 8., 9.);
            p.rect_filled(area(x + 4., y + 8., 8., 3.), 0, SIDE);
            seg(8., 10., 8., 13.);
        }
        "key" => {
            ring(5., 5., 4.);
            seg(8., 8., 15., 15.);
            seg(13., 13., 15., 11.);
        }
        "account" => {
            ring(8., 4., 3.);
            seg(2., 15., 2., 13.);
            seg(2., 13., 5., 10.);
            seg(5., 10., 11., 10.);
            seg(11., 10., 14., 13.);
            seg(14., 13., 14., 15.);
        }
        "session" => {
            box_(0., 2., 16., 11.);
            seg(5., 15., 11., 15.);
        }
        "pair" => {
            ring(4., 8., 3.5);
            ring(12., 8., 3.5);
            seg(4., 8., 12., 8.);
        }
        "check" => {
            ring(8., 8., 7.);
            seg(4., 8., 7., 11.);
            seg(7., 11., 12., 5.);
        }
        _ => {
            box_(1., 1., 14., 6.);
            box_(1., 9., 14., 6.);
            seg(4., 4., 6., 4.);
            seg(4., 12., 6., 12.);
        }
    }
}

fn action(ui: &Ui, r: Rect, name: &str, primary: bool) -> bool {
    let response = ui
        .interact(r, ui.id().with(name), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let hot = response.hovered() || response.has_focus();
    let bg = match (primary, hot) {
        (true, true) => rgb(124, 119, 238),
        (true, false) => ACCENT,
        (false, true) => HOVER,
        _ => SIDE,
    };
    ui.painter().rect_filled(r, 6, bg);
    if !primary {
        ui.painter().rect_stroke(
            r,
            6,
            Stroke::new(1_f32, rgb(60, 61, 69)),
            StrokeKind::Inside,
        );
    }
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        name,
        FontId::proportional(13.),
        if name == "Delete" {
            rgb(245, 141, 147)
        } else {
            WHITE
        },
    );
    response.clicked()
}

#[derive(Default)]
struct App {
    vault: Option<Vault>,
    sites: Vec<(String, String)>,
    selected: usize,
    notice: &'static str,
    confirm: bool,
    activity: Option<Instant>,
    query: String,
    verified: bool,
}
fn open() -> Result<Vault> {
    let dirs = directories::ProjectDirs::from("com", "Astra", "Waypoint")
        .ok_or("No application data directory.")?;
    let dir = dirs.data_local_dir();
    std::fs::create_dir_all(dir).map_err(|_| "Cannot create application directory.")?;
    Vault::open(&dir.join("profiles.sqlite3"), &Device::new()?)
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

    fn show(&mut self, ui: &mut Ui) -> Result<()> {
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L)) {
            *self = Self::default();
        }
        let w = ui.available_width();
        let h = ui.available_height();
        let key = |k| ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, k));
        let find = key(Key::K);
        let add = key(Key::N);
        let Some(vault) = &self.vault else {
            let x = w / 2. - 155.;
            let y = h / 2. - 96.;
            logo(ui, x, y);
            label(ui, x + 36., y + 13., "Waypoint", 17., WHITE);
            label(ui, x, y + 63., "Local credential vault", 25., WHITE);
            label(
                ui,
                x,
                y + 98.,
                "Synthetic profiles only  /  No live connections",
                14.,
                DIM,
            );
            if action(
                ui,
                area(x, y + 128., 310., 36.),
                "Open with OS keychain",
                true,
            ) {
                self.unlock()?;
            }
            label(ui, x, y + 196., self.notice, 12., DIM);
            return Ok(());
        };
        let side = 230.;
        ui.painter().rect_filled(area(0., 0., side, h), 0, SIDE);
        ui.painter().vline(side, 0. ..=h, Stroke::new(1_f32, LINE));
        logo(ui, 16., 15.);
        label(ui, 52., 28., "Waypoint", 16., WHITE);
        let search = area(12., 61., 206., 32.);
        ui.painter().rect_filled(search, 6, BG);
        ui.painter()
            .rect_stroke(search, 6, Stroke::new(1_f32, LINE), StrokeKind::Inside);
        icon(ui, 22., 69., "search", DIM);
        let response = ui.put(
            area(43., 66., 143., 22.),
            TextEdit::singleline(&mut self.query)
                .hint_text("Search sites")
                .frame(false)
                .text_color(WHITE),
        );
        if find {
            response.request_focus();
        }
        label(
            ui,
            189.,
            77.,
            if cfg!(target_os = "macos") {
                "⌘K"
            } else {
                "Ctrl K"
            },
            11.,
            DIM,
        );
        if action(ui, area(12., 104., 206., 31.), "+   Add sample site", true) || add {
            let number = (1..)
                .find(|i| {
                    !self
                        .sites
                        .iter()
                        .any(|(_, n)| n == &format!("Studio {i:02}"))
                })
                .unwrap();
            vault.add(Profile::sample(&format!("Studio {number:02}"))?)?;
            self.query.clear();
            self.selected = self.sites.len();
            self.verified = false;
            self.notice = "Sample profile created";
            self.refresh()?;
            return Ok(());
        }
        label(ui, 20., 165., "Sites", 13., DIM);
        label(ui, 195., 165., &self.sites.len().to_string(), 12., DIM);
        let query = self.query.to_lowercase();
        ui.scope_builder(
            UiBuilder::new().max_rect(area(12., 184., 206., h - 249.)),
            |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.;
                    let mut found = false;
                    for (i, (_, name)) in self.sites.iter().enumerate() {
                        if !name.to_lowercase().contains(&query) {
                            continue;
                        }
                        found = true;
                        let (r, resp) = ui.allocate_exact_size(vec2(200., 32.), Sense::click());
                        if resp.clicked() {
                            self.selected = i;
                            self.confirm = false;
                            self.verified = false;
                            self.notice = "";
                        }
                        if i == self.selected || resp.hovered() {
                            ui.painter().rect_filled(
                                r,
                                5,
                                if i == self.selected {
                                    rgb(51, 50, 70)
                                } else {
                                    HOVER
                                },
                            );
                        }
                        icon(
                            ui,
                            r.left() + 10.,
                            r.top() + 8.,
                            "site",
                            if i == self.selected { LILAC } else { DIM },
                        );
                        label(ui, r.left() + 36., r.center().y, name, 14., WHITE);
                        resp.on_hover_cursor(CursorIcon::PointingHand);
                    }
                    if !found {
                        ui.label(if query.is_empty() {
                            "No sites yet"
                        } else {
                            "No matches"
                        });
                    }
                });
            },
        );
        line(ui, 12., h - 58., 218.);
        icon(ui, 22., h - 37., "lock", DIM);
        if action(ui, area(50., h - 44., 116., 30.), "Lock vault", false) {
            *self = Self::default();
            return Ok(());
        }
        label(ui, 188., h - 29., "Esc", 12., DIM);
        label(ui, side + 24., 28., "Vault", 14., DIM);
        label(ui, side + 70., 28., "/", 14., DIM);
        label(ui, side + 90., 28., "Site profiles", 14., WHITE);
        ui.painter()
            .rect_filled(area(w - 139., 16., 115., 24.), 6, rgb(48, 44, 69));
        label(ui, w - 126., 28., "Synthetic data", 13., LILAC);
        line(ui, side, 56., w);
        let left = side + ((w - side - 720.) / 2.).max(34.);
        let right = w - (left - side);
        let Some((id, name)) = self.sites.get(self.selected) else {
            label(ui, left, 132., "Your vault is empty", 24., WHITE);
            label(
                ui,
                left,
                175.,
                "Add a sample site to try encrypted storage with generated credentials.",
                14.,
                DIM,
            );
            return Ok(());
        };
        let top = if h > 640. { 115. } else { 95. };
        ui.painter()
            .rect_filled(area(left, top - 19., 40., 40.), 10, rgb(48, 44, 69));
        icon(ui, left + 12., top - 7., "site", LILAC);
        label(ui, left + 54., top, name, 26., WHITE);
        if action(ui, area(right - 94., top - 15., 94., 31.), "Verify", true) {
            vault.verify(id)?;
            self.notice = "All four fields authenticated";
            self.verified = true;
        }
        label(
            ui,
            left,
            top + 48.,
            "Local profile   /   AES-256-GCM   /   OS keychain",
            14.,
            DIM,
        );
        label(ui, left, top + 102., "Credentials", 16., WHITE);
        if self.verified {
            icon(ui, right - 82., top + 94., "check", GREEN);
            label(ui, right - 58., top + 102., "Verified", 13., GREEN);
        }
        let y = top + 128.;
        let table = area(left, y, right - left, 200.);
        ui.painter().rect_filled(table, 8, SIDE);
        ui.painter()
            .rect_stroke(table, 8, Stroke::new(1_f32, LINE), StrokeKind::Inside);
        for (i, (symbol, field)) in [
            ("account", "Account settings"),
            ("session", "UniFi session"),
            ("pair", "Teleport pairing"),
            ("key", "WireGuard private key"),
        ]
        .iter()
        .enumerate()
        {
            let cy = y + 25. + 50. * i as f32;
            if i > 0 {
                line(ui, left + 16., cy - 25., right - 16.);
            }
            icon(ui, left + 18., cy - 8., symbol, DIM);
            label(ui, left + 49., cy, field, 14., WHITE);
            label(ui, right - 218., cy, "••••  ••••  ••••", 14., DIM);
            icon(ui, right - 106., cy - 8., "lock", DIM);
            label(ui, right - 81., cy, "Encrypted", 13., DIM);
        }
        let ay = y + 222.;
        if self.confirm {
            label(ui, left, ay + 15., "Delete this local profile?", 14., WHITE);
            if action(ui, area(right - 164., ay, 76., 30.), "Cancel", false) {
                self.confirm = false;
            }
            if action(ui, area(right - 78., ay, 78., 30.), "Delete", false) {
                vault.remove(id)?;
                self.notice = "Site deleted";
                self.verified = false;
                self.refresh()?;
            }
        } else {
            if action(ui, area(left, ay, 153., 30.), "Regenerate sample", false) {
                vault.verify(id)?;
                vault.replace(id, Profile::sample(name)?)?;
                self.verified = false;
                self.notice = "Sample credentials replaced";
            }
            if action(ui, area(right - 88., ay, 88., 30.), "Delete…", false) {
                self.confirm = true;
            }
        }
        line(ui, side, h - 38., w);
        ui.painter()
            .circle_filled(pos2(side + 24., h - 19.), 3., GREEN);
        label(ui, side + 35., h - 19., "Local only", 12., DIM);
        label(ui, side + 139., h - 19., self.notice, 12., DIM);
        label(ui, w - 162., h - 19., "Auto-lock after 5 min", 12., DIM);
        Ok(())
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if let Some(last) = self.activity {
            if last.elapsed() >= Duration::from_secs(300)
                || ctx.input(|i| i.key_pressed(Key::Escape))
            {
                *self = Self::default();
                self.notice = "Vault locked";
            } else if ctx.input(|i| !i.events.is_empty()) {
                self.activity = Some(Instant::now());
            }
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG))
            .show(ctx, |ui| {
                if let Err(e) = self.show(ui) {
                    *self = Self::default();
                    self.notice = e;
                }
            });
    }
}
