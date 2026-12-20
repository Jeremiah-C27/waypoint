use crate::{
    monitor::{Monitor, Tone},
    network::Job,
    theme::*,
    widgets::{self, Button, Icon, Size, card, label, mono_text, nav_row, text},
};
use eframe::egui::{
    self, Align, Id, Key, Layout, Modifiers, ScrollArea, Sense, Ui, UiBuilder, vec2,
};
use std::time::{Duration, Instant};
use waypoint::{Device, Kind, Profile, Result, Vault};

#[derive(Default)]
pub struct VaultPage {
    vault: Option<Vault>,
    opening: Job<Result<Vault>>,
    sites: Vec<(String, String)>,
    selected: usize,
    confirm: bool,
    activity: Option<Instant>,
    query: String,
    verified: bool,
    error: Option<&'static str>,
}

fn open() -> Result<Vault> {
    let dirs = directories::ProjectDirs::from("com", "Astra", "Waypoint")
        .ok_or("No application data directory.")?;
    let dir = dirs.data_local_dir();
    crate::config::create_private_dir(dir).map_err(|_| "Cannot create application directory.")?;
    let db = dir.join("profiles.sqlite3");
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .open(&db);
    }
    Vault::open(&db, &Device::new()?)
}

impl VaultPage {
    fn lock(&mut self) {
        *self = Self::default();
    }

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

    pub fn tick(&mut self, ctx: &egui::Context, m: &Monitor) {
        if let Some(last) = self.activity {
            let elapsed = last.elapsed();
            if elapsed >= Duration::from_secs(300) {
                self.lock();
                m.info("Vault locked after 5 minutes of inactivity", Tone::Info);
            } else {
                ctx.request_repaint_after(Duration::from_secs(300).saturating_sub(elapsed));
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, m: &Monitor) {
        if let Some(r) = self.opening.poll() {
            match r {
                Ok(v) => {
                    self.vault = Some(v);
                    self.activity = Some(Instant::now());
                    self.error = None;
                    if let Err(e) = self.refresh() {
                        self.lock();
                        self.error = Some(e);
                    } else {
                        m.info("Vault unlocked", Tone::Success);
                    }
                }
                Err(e) => self.error = Some(e),
            }
        }
        if self.activity.is_some() && ui.input(|i| !i.events.is_empty()) {
            self.activity = Some(Instant::now());
        }
        if self.vault.is_some() {
            let typing = ui.ctx().wants_keyboard_input();
            let esc = !typing && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            if esc || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L)) {
                self.lock();
                m.info("Vault locked", Tone::Info);
                return;
            }
        }
        if self.vault.is_none() {
            if !ui.ctx().wants_keyboard_input()
                && !self.opening.busy()
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
            {
                self.error = None;
                self.opening.start(open);
            }
            self.locked(ui);
            return;
        }
        if let Err(e) = self.unlocked(ui, m) {
            self.lock();
            self.error = Some(e);
            m.info(format!("Vault locked: {e}"), Tone::Error);
        }
    }

    fn locked(&mut self, ui: &mut Ui) {
        ui.add_space((ui.available_height() / 2. - 140.).max(0.));
        ui.vertical_centered(|ui| {
            ui.set_max_width(380.);
            card(ui, |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(36., 36.), Sense::hover());
                ui.painter().rect_filled(r, R_LG, ACCENT_SUBTLE);
                widgets::icon_at(ui, r.center(), Icon::Vault, 18., ACCENT_TEXT);
                ui.add_space(8.);
                label(ui, text("Vault sandbox", 18., Weight::Semibold, TEXT));
                label(
                    ui,
                    text(
                        "Developer test area. Synthetic profiles only, sealed with the OS keychain.",
                        13.,
                        Weight::Regular,
                        TEXT_2,
                    ),
                );
                ui.add_space(14.);
                let busy = self.opening.busy();
                if Button::primary(if busy { "Unlocking…" } else { "Unlock with OS keychain" })
                    .icon(Icon::Lock)
                    .shortcut("↵")
                    .size(Size::Large)
                    .busy(busy)
                    .min_width(ui.available_width())
                    .show(ui)
                    .clicked()
                {
                    self.error = None;
                    self.opening.start(open);
                }
                if let Some(e) = self.error {
                    ui.add_space(8.);
                    label(ui, text(e, 12., Weight::Regular, DANGER));
                }
            });
        });
    }

    fn unlocked(&mut self, ui: &mut Ui, m: &Monitor) -> Result<()> {
        let add = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N));
        let find = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F));
        let full = ui.available_rect_before_wrap();
        let list_rect = egui::Rect::from_min_size(full.min, vec2(240., full.height()));
        let detail_rect =
            egui::Rect::from_min_max(egui::pos2(list_rect.right() + 24., full.top()), full.max);
        ui.painter().vline(
            list_rect.right() + 12.,
            full.y_range(),
            egui::Stroke::new(1.0_f32, BORDER_SUBTLE),
        );
        let mut select: Option<usize> = None;
        let mut created = false;
        ui.scope_builder(UiBuilder::new().max_rect(list_rect), |ui| -> Result<()> {
            ui.spacing_mut().item_spacing.y = 6.;
            let id = Id::new("vault-search");
            widgets::search_field(ui, &mut self.query, "Search samples", Some("Ctrl F"), id);
            if find {
                ui.memory_mut(|mem| mem.request_focus(id));
            }
            if Button::primary("Add sample site")
                .icon(Icon::Plus)
                .shortcut("Ctrl N")
                .min_width(ui.available_width())
                .show(ui)
                .clicked()
                || add
            {
                let vault = self.vault.as_ref().ok_or("Locked")?;
                let number = (1..)
                    .find(|i| {
                        !self
                            .sites
                            .iter()
                            .any(|(_, n)| n == &format!("Studio {i:02}"))
                    })
                    .unwrap_or(1);
                vault.add(Profile::sample(&format!("Studio {number:02}"))?)?;
                created = true;
            }
            ui.add_space(4.);
            let q = self.query.to_lowercase();
            ScrollArea::vertical().id_salt("vault-list").show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.;
                let mut any = false;
                for (i, (_, name)) in self.sites.iter().enumerate() {
                    if !name.to_lowercase().contains(&q) {
                        continue;
                    }
                    any = true;
                    if nav_row(ui, Some(Icon::Key), name, i == self.selected, None, None)
                        .response
                        .clicked()
                    {
                        select = Some(i);
                    }
                }
                if !any {
                    label(
                        ui,
                        text(
                            if q.is_empty() {
                                "No sample sites yet"
                            } else {
                                "No matches"
                            },
                            12.,
                            Weight::Regular,
                            TEXT_3,
                        ),
                    );
                }
            });
            Ok(())
        })
        .inner?;
        if created {
            self.query.clear();
            self.selected = self.sites.len();
            self.verified = false;
            self.refresh()?;
            m.info("Sample profile created", Tone::Success);
            return Ok(());
        }
        if let Some(i) = select {
            self.selected = i;
            self.confirm = false;
            self.verified = false;
        }
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(detail_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        self.detail(&mut child, m)
    }

    fn detail(&mut self, ui: &mut Ui, m: &Monitor) -> Result<()> {
        ui.horizontal(|ui| {
            label(ui, text("Synthetic data", 12., Weight::Medium, ACCENT_TEXT));
            label(
                ui,
                text(
                    "· AES-256-GCM · OS keychain · Auto-locks after 5 min",
                    12.,
                    Weight::Regular,
                    TEXT_3,
                ),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if Button::ghost("Lock")
                    .icon(Icon::Lock)
                    .size(Size::Small)
                    .shortcut("Esc")
                    .show(ui)
                    .clicked()
                {
                    self.lock();
                    m.info("Vault locked", Tone::Info);
                }
            });
        });
        if self.vault.is_none() {
            return Ok(());
        }
        ui.add_space(12.);
        let Some((id, name)) = self.sites.get(self.selected).cloned() else {
            label(ui, text("Your vault is empty", 18., Weight::Semibold, TEXT));
            label(
                ui,
                text(
                    "Add a sample site to try encrypted storage with generated credentials.",
                    13.,
                    Weight::Regular,
                    TEXT_2,
                ),
            );
            return Ok(());
        };
        let vault = self.vault.as_ref().ok_or("Locked")?;
        ui.horizontal(|ui| -> Result<()> {
            label(ui, text(&name, 20., Weight::Semibold, TEXT));
            if self.verified {
                widgets::pill(ui, "Verified", SUCCESS, true);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| -> Result<()> {
                if Button::new("Verify")
                    .icon(Icon::Check)
                    .size(Size::Small)
                    .show(ui)
                    .clicked()
                {
                    vault.verify(&id)?;
                    self.verified = true;
                    m.info("All four fields authenticated", Tone::Success);
                }
                Ok(())
            })
            .inner
        })
        .inner?;
        ui.add_space(12.);
        card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            for (i, (ic, field)) in [
                (Icon::Account, "Account settings"),
                (Icon::Session, "UniFi session"),
                (Icon::Pair, "Teleport pairing"),
                (Icon::Key, "WireGuard private key"),
            ]
            .into_iter()
            .enumerate()
            {
                if i > 0 {
                    widgets::divider(ui);
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(40.);
                    let (r, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
                    widgets::icon_at(ui, r.center(), ic, 14., TEXT_3);
                    label(ui, text(field, 13., Weight::Medium, TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        label(ui, text("Encrypted", 12., Weight::Regular, TEXT_3));
                        let (r, _) = ui.allocate_exact_size(vec2(14., 14.), Sense::hover());
                        widgets::icon_at(ui, r.center(), Icon::Lock, 12., TEXT_3);
                        ui.add_space(12.);
                        label(ui, mono_text("•••• •••• ••••", 12., TEXT_3));
                    });
                });
            }
        });
        ui.add_space(12.);
        let mut removed = false;
        ui.horizontal(|ui| -> Result<()> {
            if self.confirm {
                label(
                    ui,
                    text("Delete this sample profile?", 13., Weight::Medium, TEXT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| -> Result<()> {
                    if Button::danger("Delete")
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                    {
                        vault.remove(&id)?;
                        removed = true;
                    }
                    if Button::new("Cancel").size(Size::Small).show(ui).clicked() {
                        self.confirm = false;
                    }
                    Ok(())
                })
                .inner
            } else {
                if Button::new("Regenerate")
                    .icon(Icon::Refresh)
                    .size(Size::Small)
                    .show(ui)
                    .clicked()
                {
                    vault.verify(&id)?;
                    vault.replace(&id, Profile::sample(&name)?)?;
                    self.verified = false;
                    m.info("Sample credentials replaced", Tone::Success);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if Button::ghost("Delete…")
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                    {
                        self.confirm = true;
                    }
                });
                Ok(())
            }
        })
        .inner?;
        if removed {
            self.verified = false;
            self.refresh()?;
            m.info("Sample deleted", Tone::Success);
        }
        Ok(())
    }
}
