mod direct;
pub(super) use direct::directory::site_inventory;
mod sites;
use super::*;
use crate::network::{
    self, Traffic,
    teleport::{self, Adapter},
};
use crate::system::wifiman::download;
use std::path::PathBuf;

const DOWNLOAD: &str = "https://ui.com/download/app/wifiman-desktop";
const SITE_MANAGER: &str = "https://unifi.ui.com/";
const HELP: &str = "https://help.ui.com/hc/en-us/articles/5246403561495-UniFi-Gateway-Teleport-VPN";

struct Reading {
    client: Option<system::WiFiman>,
    rows: Option<Vec<Adapter>>,
    counters: Option<[u64; 2]>,
    at: Instant,
    pin: Option<String>,
}

impl Reading {
    fn read(pin: Option<String>) -> Self {
        let client = system::WiFiman::find();
        let rows = teleport::adapters();
        let counters = rows
            .as_deref()
            .and_then(|r| teleport::select(r, pin.as_deref()))
            .filter(|a| a.up != Some(false))
            .and_then(|a| network::counters(&a.name));
        Self {
            client,
            rows,
            counters,
            at: Instant::now(),
            pin,
        }
    }

    fn adapter(&self) -> Option<&Adapter> {
        teleport::select(self.rows.as_deref()?, self.pin.as_deref())
    }
}

pub(super) struct Directory<'a> {
    pub data: &'a teleport::direct::inventory::Inventory,
    pub sites: &'a [teleport::direct::Console],
    pub active: Option<&'a str>,
    pub routes: &'a [String],
    pub loaded: Option<Instant>,
    pub busy: bool,
    pub problem: Option<&'static str>,
}

#[derive(Default)]
pub(super) struct Panel {
    wifiman: bool,
    load_sites: bool,
    direct: direct::Direct,
    reading: Option<Reading>,
    sites: sites::Sites,
    job: Job<Reading>,
    traffic: Traffic,
    pin: Option<String>,
    invitation: bool,
    download: Job<Result<PathBuf, &'static str>>,
    saved: Option<Result<PathBuf, &'static str>>,
    #[cfg(windows)]
    picker: Job<Result<Option<system::WiFiman>, String>>,
}

impl Panel {
    pub(super) fn directory(&self) -> Option<Directory<'_>> {
        let (data, sites) = self.direct.directory_data()?;
        Some(Directory {
            data,
            sites,
            active: self.direct.active_site(),
            routes: &self.direct.routes,
            loaded: self.direct.loaded_at,
            busy: self.direct.syncing(),
            problem: self.direct.sync_problem(),
        })
    }

    pub(super) fn switch_request(&mut self) -> Option<Option<String>> {
        self.direct.open_switches.take()
    }

    pub(super) fn search_sites(&mut self, name: String) {
        self.wifiman = false;
        self.direct.search_sites(name);
    }

    pub(super) fn open_directory(&mut self) {
        self.wifiman = false;
        self.direct.open_sync();
    }

    pub(super) fn sync_directory(&mut self) {
        self.direct.refresh_inventory();
    }

    pub(super) fn summary(&self) -> Option<(&'static str, Color32)> {
        self.direct.pill().or_else(|| self.sites.pill())
    }

    pub(super) fn enter(&mut self) {
        if !self.wifiman {
            self.direct.enter();
            return;
        }
        self.reading = None;
        self.traffic = Traffic::default();
        self.refresh();
    }

    pub(super) fn refresh(&mut self) {
        if !self.wifiman {
            self.direct.refresh();
            return;
        }
        let pin = self.pin.clone();
        self.job.start(move || Reading::read(pin));
    }

    pub(super) fn refresh_button(&mut self, ui: &mut Ui) {
        if !self.wifiman && !self.direct.refreshable() {
            return;
        }
        if Button::new("Refresh")
            .icon(Icon::Refresh)
            .size(Size::Small)
            .busy(if self.wifiman {
                self.job.busy()
            } else {
                self.direct.busy()
            })
            .show(ui)
            .clicked()
        {
            self.refresh();
        }
    }

    pub(super) fn poll_actions(&mut self, ctx: &Context, m: &Monitor) {
        self.direct.poll(ctx, m);
        self.sites.poll(ctx, m);
        if let Some(result) = self.download.poll() {
            match &result {
                Ok(path) => m.info(
                    format!("WiFiman saved to {}", path.display()),
                    Tone::Success,
                ),
                Err(e) => m.info(*e, Tone::Error),
            }
            self.saved = Some(result);
        }
        if self.download.busy() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        #[cfg(windows)]
        {
            if let Some(result) = self.picker.poll() {
                match result {
                    Ok(Some(_)) => {
                        self.refresh();
                        m.info("WiFiman Desktop location saved.", Tone::Success);
                    }
                    Ok(None) => {}
                    Err(e) => m.info(e, Tone::Error),
                }
            }
            if self.picker.busy() {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }
    }

    pub(super) fn leave(&mut self) {
        self.load_sites = false;
        self.direct.clear_inputs();
    }

    fn tick(&mut self, ctx: &Context) {
        if let Some(reading) = self.job.poll()
            && reading.pin == self.pin
            && reading.at.elapsed() < Duration::from_secs(3)
        {
            let name = reading.adapter().map_or("", |a| a.name.as_str());
            self.traffic.push(reading.at, name, reading.counters);
            self.reading = Some(reading);
        }
        if self
            .reading
            .as_ref()
            .is_none_or(|r| r.at.elapsed() >= Duration::from_secs(1))
        {
            self.refresh();
        }
        ctx.request_repaint_after(if self.job.busy() {
            Duration::from_millis(80)
        } else {
            Duration::from_secs(1)
        });
    }

    fn access(&mut self, ui: &mut Ui, m: &Monitor) {
        let client = self.reading.as_ref().and_then(|r| r.client.clone());
        ui.horizontal_wrapped(|ui| {
            label(ui, text("WiFiman Desktop", 15., Weight::Semibold, TEXT));
            match (client.is_some(), self.reading.is_some()) {
                (true, _) => {
                    pill(ui, "Installed", SUCCESS, true);
                }
                (_, true) => {
                    pill(ui, "Not detected", TEXT_2, true);
                }
                _ => {
                    ui.spinner();
                }
            }
        });
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            if let Some(client) = &client
                && Button::primary("Open WiFiman")
                    .icon(Icon::External)
                    .show(ui)
                    .on_hover_text(client.path().display().to_string())
                    .clicked()
                && !client.open()
            {
                m.info("Could not launch WiFiman Desktop. Check its location.", Tone::Error);
            }
            #[cfg(windows)]
            if Button::new("Locate app")
                .busy(self.picker.busy())
                .tooltip("Choose the installed WiFiman Desktop executable")
                .show(ui).clicked() {
                self.picker.start(system::WiFiman::choose);
            }
            let button = if client.is_some() {
                Button::new("Download WiFiman")
            } else {
                Button::primary("Download WiFiman")
            };
            if button
                .icon(Icon::Import)
                .tooltip(if cfg!(windows) {
                    "Save WiFiman Desktop 1.3.3 for Windows x64 to Downloads. Run the installer yourself."
                } else {
                    "Save Ubiquiti’s WiFiman Desktop 1.3.3 Debian package for Linux x64 to Downloads."
                })
                .busy(self.download.busy()).show(ui).clicked() {
                self.saved = None;
                self.download.start(download::download);
            }
            if Button::ghost("Official downloads").icon(Icon::External).show(ui).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(DOWNLOAD));
            }
        });
        if self.download.busy() {
            description(
                ui,
                "Downloading WiFiman Desktop from Ubiquiti and verifying SHA-256…",
            );
        } else if let Some(result) = &self.saved {
            match result {
                Ok(path) => {
                    ui.horizontal_wrapped(|ui| {
                        pill(ui, "Verified", SUCCESS, true);
                        if Button::new("Open Downloads")
                            .size(Size::Small)
                            .show(ui)
                            .clicked()
                            && !download::show_folder(path)
                        {
                            m.info("Could not open the Downloads folder.", Tone::Error);
                        }
                    });
                    ui.add(
                        egui::Label::new(mono_text(path.display().to_string(), 12., TEXT))
                            .selectable(true)
                            .wrap(),
                    );
                    description(
                        ui,
                        "Open the saved installer to finish setup. Waypoint checks for WiFiman automatically.",
                    );
                }
                Err(message) => banner(ui, WARNING, message),
            }
        }
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            widgets::segmented(
                ui,
                &mut self.invitation,
                &[(false, "UI Account"), (true, "Invitation")],
            );
            for (caption, url) in [("UniFi Site Manager", SITE_MANAGER), ("Setup guide", HELP)] {
                if Button::ghost(caption)
                    .size(Size::Small)
                    .icon(Icon::External)
                    .show(ui)
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            }
        });
        ui.add_space(5.);
        if self.invitation {
            description(
                ui,
                "Open a Teleport invitation on this computer or paste it into Add New in WiFiman while disconnected. Invitations are limited to one device and expire after 24 hours.",
            );
        } else {
            description(
                ui,
                "Choose Log In in WiFiman and finish UI Account verification in your browser. WiFiman handles sign-in and keeps your credentials.",
            );
        }
    }

    fn tunnel(&mut self, ui: &mut Ui, can_check: bool) -> Option<String> {
        let mut check = None;
        let Some(reading) = &self.reading else {
            description(ui, "Checking local adapters…");
            return None;
        };
        let Some(rows) = &reading.rows else {
            banner(
                ui,
                WARNING,
                if cfg!(windows) {
                    "Could not read Windows network adapters."
                } else {
                    "Could not read local adapters. Check that iproute2 is installed."
                },
            );
            return None;
        };
        let row = reading.adapter();
        let mut pin = self.pin.clone();
        ui.horizontal_wrapped(|ui| {
            label(ui, text("Tunnel adapter", 15., Weight::Semibold, TEXT));
            let (status, color) = match row {
                Some(a) if a.up == Some(true) => ("Adapter up", SUCCESS),
                Some(a) if a.up == Some(false) => ("Adapter down", TEXT_2),
                Some(_) => ("State unknown", TEXT_2),
                None if self.pin.is_some() => ("Adapter missing", WARNING),
                None => ("No unique match", TEXT_2),
            };
            pill(ui, status, color, true);
            if let Some(row) = row
                && Button::new("Check destination")
                    .size(Size::Small)
                    .icon(Icon::Pulse)
                    .enabled(can_check && row.up != Some(false))
                    .show(ui)
                    .clicked()
            {
                check = Some(row.name.clone());
            }
        });
        ui.add_space(6.);
        egui::ComboBox::from_id_salt("teleport-adapter")
            .width(ui.available_width().min(410.))
            .truncate()
            .selected_text(pin.as_deref().unwrap_or("Automatic · WiFiman or Teleport"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut pin, None, "Automatic · WiFiman or Teleport");
                for a in rows {
                    let caption = match a.model.as_deref() {
                        Some(model) if a.name != model => format!("{} · {model}", a.name),
                        _ => a.name.clone(),
                    };
                    ui.selectable_value(&mut pin, Some(a.name.clone()), caption);
                }
            });
        if self.pin != pin {
            self.pin = pin;
            self.enter();
            return None;
        }
        ui.add_space(6.);
        if let Some(row) = row {
            ui.horizontal_wrapped(|ui| {
                label(ui, mono_text(&row.name, 13., TEXT));
                for address in &row.addresses {
                    label(ui, mono_text(address, 13., TEXT_2));
                }
            });
            if row.up != Some(false) && reading.counters.is_some() {
                ui.horizontal_wrapped(|ui| chart::legend(ui, self.traffic.latest()));
                let samples: Vec<_> = self.traffic.series().iter().copied().collect();
                chart::plot(ui, 120., &samples);
            }
            description(
                ui,
                "Check a server to verify its route through this adapter. Adapter status alone cannot confirm a WiFiman session.",
            );
        } else {
            description(
                ui,
                if self.pin.is_some() {
                    "Waiting for the selected adapter to return. Choose another adapter to monitor a different tunnel."
                } else {
                    "Connect in WiFiman. If the tunnel uses a different name or there are multiple matches, choose its adapter above."
                },
            );
        }
        check
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        m: &Arc<Monitor>,
        can_check: bool,
        allowed: bool,
    ) -> Option<String> {
        ui.horizontal_wrapped(|ui| {
            if self.direct.connected() || self.direct.busy() {
                pill(ui, "Direct", ACCENT_TEXT, false);
            } else if widgets::segmented(
                ui,
                &mut self.wifiman,
                &[(false, "Direct"), (true, "WiFiman")],
            ) {
                self.leave();
                self.enter();
            }
        });
        ui.add_space(8.);
        if !self.wifiman {
            let check = self.direct.show(ui, m, allowed, can_check);
            if std::mem::take(&mut self.direct.open_wifiman) {
                self.leave();
                self.wifiman = true;
                self.load_sites = true;
                self.enter();
                ui.ctx().request_repaint();
            }
            return check;
        }
        self.tick(ui.ctx());
        description(
            ui,
            "Connect to a UniFi gateway with WiFiman and verify the tunnel here.",
        );
        ui.add_space(12.);
        card(ui, |ui| self.access(ui, m));
        ui.add_space(12.);
        if self.load_sites
            && let Some(reading) = &self.reading
        {
            self.load_sites = false;
            if let Some(client) = &reading.client {
                self.sites.load(m, client);
            }
        }
        if let Some(client) = self.reading.as_ref().and_then(|r| r.client.as_ref()) {
            card(ui, |ui| self.sites.show(ui, m, client, allowed));
            ui.add_space(12.);
        }
        card(ui, |ui| self.tunnel(ui, can_check && allowed))
    }
}
