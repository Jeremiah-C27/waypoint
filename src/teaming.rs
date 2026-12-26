#[cfg(not(windows))]
mod vlans;
use crate::{
    monitor::{Monitor, Tone},
    network::{
        Job, NmError, Outcome,
        lldp::Map,
        teaming::{
            self, Adapter, Hash, Health, Ipv4, LacpRate, Mode, Options, Removal, Snapshot, Spec,
            SwitchNeed, Team,
        },
    },
    theme::*,
    widgets::{self, Button, Icon, Size, field, kbd, label, mono_text, pill, text},
};
use eframe::egui::{
    self, Align, Align2, Color32, Context, Frame, Id, Key, Layout, Margin, Modifiers, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
enum IpChoice {
    Auto,
    Manual,
    Disabled,
    Keep,
}

impl IpChoice {
    fn summary(self, creating: bool) -> &'static str {
        match (self, creating) {
            (Self::Auto, true) => "IPv4 automatic (DHCP) · IPv6 automatic",
            (Self::Manual, true) => "IPv4 manual · IPv6 automatic",
            (Self::Disabled, true) => {
                "Link only, IPv4 and IPv6 disabled. The team gets no IP address."
            }
            (Self::Auto, false) => "IPv4 automatic (DHCP) · IPv6 unchanged",
            (Self::Manual, false) => "IPv4 manual · IPv6 unchanged",
            (Self::Disabled, false) => "IPv4 disabled · IPv6 unchanged",
            (Self::Keep, _) => "IPv4 and IPv6 unchanged",
        }
    }
}

struct Dialog {
    edit: Option<String>,
    name: String,
    interface: String,
    options: Options,
    original_options: Options,
    miimon: String,
    members: Vec<String>,
    ip: IpChoice,
    original: Ipv4,
    address: String,
    gateway: String,
    dns: String,
    error: Option<String>,
}

impl Dialog {
    fn ipv4(&self) -> Option<Ipv4> {
        match self.ip {
            IpChoice::Auto => Some(Ipv4::Auto),
            IpChoice::Disabled => Some(Ipv4::Disabled),
            IpChoice::Manual => Some(Ipv4::Manual {
                addresses: self
                    .address
                    .split(',')
                    .map(|a| a.trim().to_owned())
                    .collect(),
                gateway: Some(self.gateway.trim().to_owned()).filter(|g| !g.is_empty()),
                dns: self
                    .dns
                    .split([',', ' '])
                    .filter(|d| !d.is_empty())
                    .map(str::to_owned)
                    .collect(),
            }),
            IpChoice::Keep => None,
        }
    }

    fn check(&mut self, snap: &Snapshot) -> Option<(Options, Option<Ipv4>)> {
        self.error = None;
        let mut options = self.options.clone();
        match self.miimon.trim().parse() {
            Ok(n) => options.miimon = n,
            Err(_) => {
                self.error = Some("Link check interval must be a number of milliseconds.".into());
                return None;
            }
        }
        if !options.uses_primary() {
            options.primary = None;
        }
        let ipv4 = self.ipv4();
        let result = match &self.edit {
            None => teaming::validate(
                &Spec {
                    name: self.name.clone(),
                    interface: self.interface.clone(),
                    options: options.clone(),
                    ipv4: ipv4.clone().unwrap_or(Ipv4::Auto),
                    members: self.members.clone(),
                },
                snap,
            ),
            Some(uuid) => {
                let members: Vec<String> = snap
                    .team(uuid)
                    .map(|t| t.members.iter().map(|m| m.device.clone()).collect())
                    .unwrap_or_default();
                teaming::validate_options(&options, &members)
                    .and_then(|()| ipv4.as_ref().map_or(Ok(()), Ipv4::validate))
            }
        };
        match result {
            Ok(()) => Some((options, ipv4)),
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }
}

enum Confirm {
    Delete {
        uuid: String,
        name: String,
    },
    Remove {
        loading: Job<Result<Removal, String>>,
        review: Option<Result<Box<Removal>, String>>,
        acknowledged: bool,
    },
    Add {
        uuid: String,
        team: String,
        device: String,
    },
    Leftover {
        uuid: String,
        name: String,
    },
}

fn port_description(port: &str, active: bool) -> String {
    let state = if active { "Active" } else { "Inactive" };
    format!("{state} port profile  ·  {port}")
}

fn removal_details(review: &Removal) -> String {
    let (live, standby) = review.remaining();
    let mut lines = vec![port_description(&review.port, review.port_active)];
    lines.push(format!(
        "Remaining forwarding links  ·  {}",
        if live.is_empty() {
            "none confirmed".into()
        } else {
            live.join(", ")
        }
    ));
    if !standby.is_empty() {
        lines.push(format!("Linked standby  ·  {}", standby.join(", ")));
    }
    if review.minimum() > 1 {
        lines.push(format!(
            "LACP requires at least {} links.",
            review.minimum()
        ));
    }
    #[cfg(not(windows))]
    {
        let vlans = review
            .vlans
            .iter()
            .map(|p| {
                let status = if p.route {
                    "default route"
                } else if p.active {
                    "active"
                } else {
                    "saved"
                };
                format!("{} ({}, {status})", p.tag, p.name)
            })
            .collect::<Vec<_>>();
        lines.push(format!(
            "Dependent VLANs  ·  {}",
            if vlans.is_empty() {
                "none found".into()
            } else {
                vlans.join(", ")
            }
        ));
    }
    if review.default_route {
        lines.push("This team carries a default route.".into());
    }
    lines.join("\n")
}

#[derive(Default)]
pub struct TeamingPage {
    #[cfg(not(windows))]
    vlans: vlans::Panel,
    snap: Option<Snapshot>,
    error: Option<NmError>,
    loading: Job<Result<Snapshot, NmError>>,
    loaded_at: Option<Instant>,
    op: Job<Outcome>,
    working: Option<String>,
    cursor: Option<String>,
    dialog: Option<Dialog>,
    confirm: Option<Confirm>,
    scroll: bool,
}

pub fn speed(mbps: u32) -> String {
    if mbps >= 1000 {
        let g = mbps as f32 / 1000.;
        if (g - g.round()).abs() < 0.05 {
            format!("{} Gb/s", g.round())
        } else {
            format!("{g:.1} Gb/s")
        }
    } else {
        format!("{mbps} Mb/s")
    }
}

fn health_view(h: Health) -> (Color32, String) {
    match h {
        Health::Up => (SUCCESS, "Up".into()),
        Health::Degraded { up, total } => (WARNING, format!("Degraded · {up} of {total} carrying")),
        Health::Waiting => (WARNING, "LACP unconfirmed".into()),
        Health::Down => (DANGER, "Down".into()),
        Health::Inactive => (TEXT_3, "Inactive".into()),
        Health::Active => (SUCCESS, "Active".into()),
    }
}

fn switch_text(m: Mode) -> &'static str {
    match m.switch() {
        SwitchNeed::None => "Any switch",
        SwitchNeed::Lacp => "Switch with LACP",
        SwitchNeed::Static => "Static switch group",
    }
}

fn ipv4_text(ip: &Ipv4) -> String {
    match ip {
        Ipv4::Auto => "Automatic (DHCP)".into(),
        Ipv4::Disabled => "Disabled".into(),
        Ipv4::Manual { addresses, .. } => addresses.join(", "),
        Ipv4::Other(m) if m == "external" => "Managed elsewhere".into(),
        Ipv4::Other(m) => format!("NetworkManager: {m}"),
    }
}

fn cell<R>(ui: &mut Ui, w: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(vec2(w, 28.), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(w);
        add(ui)
    })
    .inner
}

fn dot(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(8., 8.), Sense::hover());
    ui.painter().circle_filled(r.center(), 3.5, color);
}

fn warning_line(ui: &mut Ui, msg: &str, color: Color32) {
    ui.horizontal_wrapped(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(14., 16.), Sense::hover());
        widgets::icon(
            ui,
            egui::Rect::from_center_size(r.center(), vec2(13., 13.)),
            Icon::Alert,
            color,
        );
        ui.add(egui::Label::new(text(msg, 12.5, Weight::Regular, TEXT_2)).wrap());
    });
}

fn modal_frame(ctx: &Context) -> Frame {
    Frame::new()
        .fill(ELEVATED)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(R_XL)
        .inner_margin(Margin::same(20))
        .shadow(ctx.style().visuals.window_shadow)
}

impl TeamingPage {
    pub fn overlay(&self) -> bool {
        #[cfg(not(windows))]
        if self.vlans.modal_open() {
            return true;
        }
        self.dialog.is_some() || self.confirm.is_some()
    }

    /// Leaves the VLAN view. False when the team list is already showing.
    #[cfg(not(windows))]
    pub fn close_vlans(&mut self) -> bool {
        if !self.vlans.open || self.op.busy() {
            return false;
        }
        self.vlans.clear_review();
        self.vlans.open = false;
        true
    }

    /// Page actions, shown in the top bar.
    #[cfg(not(windows))]
    pub fn actions(&mut self, ui: &mut Ui) {
        if self.vlans.open {
            self.vlans.actions(ui, self.op.busy());
            return;
        }
        if Button::new("Refresh")
            .icon(Icon::Refresh)
            .size(Size::Small)
            .busy(self.loading.busy())
            .show(ui)
            .clicked()
        {
            self.loaded_at = None;
        }
        if Button::primary("New team")
            .icon(Icon::Plus)
            .size(Size::Small)
            .shortcut("Ctrl N")
            .enabled(self.snap.is_some())
            .show(ui)
            .clicked()
        {
            self.open_new();
        }
    }

    pub fn summary(&self) -> Option<(usize, Color32)> {
        let snap = self.snap.as_ref()?;
        let active: Vec<&Team> = snap.teams.iter().filter(|t| t.active).collect();
        if active.is_empty() {
            return None;
        }
        let bad = active.iter().any(|t| {
            matches!(
                t.health(),
                Health::Degraded { .. } | Health::Down | Health::Waiting
            )
        });
        Some((active.len(), if bad { WARNING } else { SUCCESS }))
    }

    pub fn tick(&mut self, ctx: &Context, m: &Monitor, visible: bool) {
        #[cfg(not(windows))]
        self.vlans.poll(ctx);
        if let Some(r) = self.loading.poll() {
            match r {
                Ok(s) => {
                    if let Some(key) = &self.cursor
                        && !s.teams.iter().any(|t| t.key() == key)
                    {
                        self.cursor = None;
                    }
                    self.snap = Some(s);
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(o) = self.op.poll() {
            let tone = match o {
                Outcome::Done(_) => Tone::Success,
                Outcome::Failed(_) => Tone::Error,
            };
            m.info(o.message(), tone);
            self.working = None;
            self.loaded_at = None;
            #[cfg(not(windows))]
            if self.vlans.open {
                self.vlans.refresh();
            }
            m.refresh();
        }
        let due = match self.loaded_at {
            None => true,
            Some(t) => t.elapsed() >= Duration::from_secs(if visible { 3 } else { 30 }),
        };
        if due && !self.loading.busy() && self.loading.start(teaming::snapshot) {
            self.loaded_at = Some(Instant::now());
        }
        if visible || self.loading.busy() || self.op.busy() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn run(
        &mut self,
        m: &Arc<Monitor>,
        key: String,
        f: impl FnOnce() -> Outcome + Send + 'static,
    ) -> bool {
        let Some(permit) = m.begin_change(true) else {
            return false;
        };
        if self.op.start(move || {
            let _permit = permit;
            f()
        }) {
            self.working = Some(key);
            true
        } else {
            m.info("Another team change is still running", Tone::Info);
            false
        }
    }

    #[cfg(not(windows))]
    pub fn open_vlans(&mut self) {
        if !self.overlay() && !self.op.busy() && !self.vlans.open {
            self.vlans.open = true;
            self.vlans.refresh();
        }
    }

    pub fn open_new(&mut self) {
        let Some(snap) = &self.snap else { return };
        #[cfg(not(windows))]
        {
            self.vlans.open = false;
        }
        self.dialog = Some(Dialog {
            edit: None,
            name: snap.next_name(),
            interface: snap.next_interface(),
            options: Options::new(Mode::Alb),
            original_options: Options::new(Mode::Alb),
            miimon: "100".into(),
            members: Vec::new(),
            ip: IpChoice::Auto,
            original: Ipv4::Auto,
            address: String::new(),
            gateway: String::new(),
            dns: String::new(),
            error: None,
        });
    }

    fn open_edit(&mut self, t: &Team) {
        let Some(uuid) = t.uuid.clone() else { return };
        let (ip, address, gateway, dns) = match &t.ipv4 {
            Ipv4::Auto => (IpChoice::Auto, String::new(), String::new(), String::new()),
            Ipv4::Disabled => (
                IpChoice::Disabled,
                String::new(),
                String::new(),
                String::new(),
            ),
            Ipv4::Manual {
                addresses,
                gateway,
                dns,
            } => (
                IpChoice::Manual,
                addresses.join(", "),
                gateway.clone().unwrap_or_default(),
                dns.join(", "),
            ),
            Ipv4::Other(_) => (IpChoice::Keep, String::new(), String::new(), String::new()),
        };
        self.dialog = Some(Dialog {
            edit: Some(uuid),
            name: t.name.clone(),
            interface: t.interface.clone(),
            options: t.options.clone(),
            original_options: t.options.clone(),
            miimon: t.options.miimon.to_string(),
            members: t.members.iter().map(|m| m.device.clone()).collect(),
            ip,
            original: t.ipv4.clone(),
            address,
            gateway,
            dns,
            error: None,
        });
    }

    fn keys(&mut self, ui: &Ui) {
        if self.overlay() || ui.ctx().wants_keyboard_input() {
            return;
        }
        let Some(snap) = self.snap.clone() else {
            return;
        };
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N)) {
            self.open_new();
            return;
        }
        if ui.memory(|m| m.focused().is_some()) {
            return;
        }
        let plain = |k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        let next = plain(Key::ArrowDown) || plain(Key::J);
        if next || plain(Key::ArrowUp) || plain(Key::K) {
            self.cursor =
                widgets::move_selection(&snap.teams, self.cursor.as_deref(), next, Team::key);
            self.scroll = true;
        }
        let Some(t) = snap
            .teams
            .iter()
            .find(|t| Some(t.key()) == self.cursor.as_deref())
        else {
            return;
        };
        let Some(uuid) = t.uuid.clone() else { return };
        if plain(Key::E) || plain(Key::Enter) {
            self.open_edit(t);
        } else if plain(Key::Delete) || plain(Key::Backspace) {
            self.confirm = Some(Confirm::Delete {
                uuid,
                name: t.name.clone(),
            });
        }
    }

    pub fn show(&mut self, ui: &mut Ui, m: &Arc<Monitor>, cables: Option<&Map>) {
        #[cfg(not(windows))]
        {
            let mut vlans = self.vlans.open;
            ui.add_enabled_ui(!self.op.busy(), |ui| {
                if widgets::segmented(ui, &mut vlans, &[(false, "Teams"), (true, "VLANs")]) {
                    if vlans {
                        self.open_vlans();
                    } else {
                        self.close_vlans();
                    }
                }
            });
            ui.add_space(6.);
            if self.vlans.open {
                if let Some(change) = self.vlans.show(ui, self.op.busy())
                    && self.run(m, "VLAN".into(), move || change.apply())
                {
                    self.vlans.clear_review();
                }
                return;
            }
        }
        self.keys(ui);
        let snap = self.snap.clone();
        ui.add(
            egui::Label::new(text(
                "Combine Ethernet adapters into one link for more bandwidth or automatic failover.",
                13.,
                Weight::Regular,
                TEXT_2,
            ))
            .wrap(),
        );
        ui.add_space(12.);
        let Some(snap) = snap else {
            match &self.error {
                Some(e) => self.unavailable(ui, e),
                None => {
                    label(ui, text("Loading teams…", 13., Weight::Regular, TEXT_3));
                }
            }
            return;
        };
        if let Some(e) = &self.error {
            warning_line(
                ui,
                &format!("Showing the last known state. {}", e.message()),
                WARNING,
            );
            ui.add_space(8.);
        }
        if snap.teams.is_empty() {
            self.empty(ui, &snap);
        }
        for t in &snap.teams {
            self.team_card(
                ui,
                m,
                t,
                self.cursor.as_deref() == Some(t.key()),
                &snap,
                cables,
            );
            ui.add_space(12.);
        }
        if !snap.orphans.is_empty() {
            self.leftovers(ui, &snap);
            ui.add_space(12.);
        }
        self.adapters(ui, &snap, cables);
        self.dialogs(ui.ctx(), m, &snap);
    }

    fn unavailable(&self, ui: &mut Ui, e: &NmError) {
        widgets::card(ui, |ui| {
            label(
                ui,
                text("Teaming isn't available", 15., Weight::Semibold, TEXT),
            );
            ui.add_space(4.);
            let msg = match e {
                NmError::NotInstalled if cfg!(windows) => {
                    "Windows teaming support depends on which teaming stack this PC has. Run scripts/teaming-probe.ps1 in PowerShell and share the result."
                        .to_owned()
                }
                NmError::NotInstalled => {
                    "Teaming uses NetworkManager. Install NetworkManager with nmcli to create and manage teams."
                        .to_owned()
                }
                other => other.message(),
            };
            ui.add(egui::Label::new(text(msg, 13., Weight::Regular, TEXT_2)).wrap());
        });
    }

    fn empty(&self, ui: &mut Ui, snap: &Snapshot) {
        widgets::card(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(36., 36.), Sense::hover());
                ui.painter().rect_filled(r, R_LG, ACCENT_SUBTLE);
                widgets::icon_at(ui, r.center(), Icon::Team, 18., ACCENT_TEXT);
                ui.add_space(6.);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.;
                    label(ui, text("No teams yet", 15., Weight::Semibold, TEXT));
                    let free = snap.free().count();
                    label(
                        ui,
                        text(
                            match free {
                                0 => "No free Ethernet adapters were found.".to_owned(),
                                1 => "1 Ethernet adapter is free. A team with one adapter is ready for more later.".to_owned(),
                                n => format!("{n} Ethernet adapters are free to combine."),
                            },
                            13.,
                            Weight::Regular,
                            TEXT_2,
                        ),
                    );
                });
            });
        });
        ui.add_space(12.);
    }

    fn team_card(
        &mut self,
        ui: &mut Ui,
        m: &Arc<Monitor>,
        t: &Team,
        selected: bool,
        snap: &Snapshot,
        cables: Option<&Map>,
    ) {
        let busy = t.uuid.is_some() && self.working.as_deref() == t.uuid.as_deref();
        let (color, status) = health_view(t.health());
        let frame = Frame::new()
            .fill(RAISED)
            .stroke(Stroke::new(
                1.0_f32,
                if selected {
                    tint(ACCENT, 160)
                } else {
                    BORDER_SUBTLE
                },
            ))
            .corner_radius(R_LG)
            .inner_margin(Margin::same(16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let narrow = ui.available_width() < 620.;
                ui.horizontal(|ui| {
                    dot(ui, color);
                    label(ui, text(&t.name, 15., Weight::Semibold, TEXT));
                    label(ui, mono_text(&t.interface, 12., TEXT_3));
                    pill(ui, t.mode().title(), ACCENT_TEXT, false);
                    if !narrow {
                        if !t.managed() {
                            pill(ui, "Outside NetworkManager", TEXT_3, false);
                        }
                        self.team_actions(ui, m, t, snap, busy);
                    }
                });
                if narrow {
                    ui.horizontal(|ui| {
                        if !t.managed() {
                            pill(ui, "Outside NetworkManager", TEXT_3, false);
                        }
                        self.team_actions(ui, m, t, snap, busy);
                    });
                }
                ui.add_space(12.);
                let capacity = t.capacity().map_or_else(|| "—".into(), speed);
                let address = ipv4_text(&t.ipv4);
                let stats = [
                    ("Status", status.as_str(), color),
                    ("Capacity", capacity.as_str(), TEXT),
                    ("Needs", switch_text(t.mode()), TEXT),
                    ("IPv4", address.as_str(), TEXT),
                ];
                let columns = if narrow { 2 } else { 4 };
                for row in stats.chunks(columns) {
                    ui.columns(columns, |cols| {
                        for (col, (caption, value, color)) in cols.iter_mut().zip(row) {
                            widgets::stat(col, caption, value, false, *color);
                        }
                    });
                }
                ui.add_space(12.);
                if t.mode() == Mode::Lacp
                    && let Some(k) = &t.kernel
                {
                    ui.horizontal_wrapped(|ui| {
                        if let Some(group) = k.aggregator {
                            label(
                                ui,
                                text(format!("LACP group {group}"), 13., Weight::Medium, TEXT_2),
                            );
                        }
                        if let Some(mac) = k.partner_mac.as_deref() {
                            if mac == "00:00:00:00:00:00" {
                                pill(ui, "No LACP partner", WARNING, true);
                            } else {
                                label(ui, mono_text(format!("Partner  {mac}"), 12., TEXT_2));
                            }
                        }
                        let links = t.carrying_members().count();
                        label(
                            ui,
                            text(
                                format!("{links} of {} links forwarding", t.adapter_count()),
                                13.,
                                Weight::Medium,
                                TEXT_2,
                            ),
                        );
                    });
                    ui.add_space(6.);
                }
                self.members(ui, t, busy, cables);
                let warnings = t.warnings();
                if !warnings.is_empty() {
                    ui.add_space(8.);
                    for w in &warnings {
                        warning_line(ui, w, WARNING);
                    }
                }
            });
        if selected && self.scroll {
            frame.response.scroll_to_me(None);
            self.scroll = false;
        }
    }

    fn team_actions(
        &mut self,
        ui: &mut Ui,
        m: &Arc<Monitor>,
        t: &Team,
        snap: &Snapshot,
        busy: bool,
    ) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let Some(uuid) = t.uuid.clone() else { return };
            if Button::ghost("")
                .icon(Icon::Close)
                .size(Size::Small)
                .tooltip("Delete team")
                .enabled(!busy)
                .show(ui)
                .clicked()
            {
                self.confirm = Some(Confirm::Delete {
                    uuid: uuid.clone(),
                    name: t.name.clone(),
                });
            }
            if Button::new("Edit")
                .size(Size::Small)
                .enabled(!busy)
                .show(ui)
                .clicked()
            {
                self.open_edit(t);
            }
            let free: Vec<&Adapter> = snap.free().collect();
            ui.add_enabled_ui(!busy && !free.is_empty(), |ui| {
                ui.menu_button(
                    RichText::new("Add adapter").font(font(12., Weight::Medium)),
                    |ui| {
                        for a in &free {
                            let label = match a.sys.speed {
                                Some(s) => format!("{}  ·  {}", a.device, speed(s)),
                                None => a.device.clone(),
                            };
                            if ui.button(label).clicked() {
                                if a.default_route {
                                    self.confirm = Some(Confirm::Add {
                                        uuid: uuid.clone(),
                                        team: t.name.clone(),
                                        device: a.device.clone(),
                                    });
                                } else {
                                    let (u, d) = (uuid.clone(), a.device.clone());
                                    self.run(m, uuid.clone(), move || teaming::add_member(&u, &d));
                                }
                                ui.close_menu();
                            }
                        }
                    },
                );
            });
            if busy {
                let (r, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
                widgets::spinner(ui, r.center(), 6., TEXT_2);
            }
        });
    }

    fn members(&mut self, ui: &mut Ui, t: &Team, busy: bool, cables: Option<&Map>) {
        let narrow = ui.available_width() < 660.;
        let cols = if narrow {
            [96., 80., 66., 110., 0.]
        } else {
            [150., 110., 100., 150., 80.]
        };
        ui.horizontal(|ui| {
            for (w, h) in cols
                .iter()
                .zip(["Adapter", "Link", "Speed", "Role", "Failures"])
            {
                if *w > 0. {
                    cell(ui, *w, |ui| label(ui, text(h, 12., Weight::Medium, TEXT_3)));
                }
            }
        });
        widgets::divider(ui);
        if t.members.is_empty() {
            ui.add_space(6.);
            label(ui, text("No adapters", 13., Weight::Regular, TEXT_3));
        }
        for (i, mem) in t.members.iter().enumerate() {
            if i > 0 {
                widgets::divider(ui);
            }
            ui.horizontal(|ui| {
                cell(ui, cols[0], |ui| {
                    let device = label(ui, mono_text(&mem.device, 12.5, TEXT));
                    if let (true, Some(f)) = (narrow, mem.failures) {
                        device.on_hover_text(format!("Link failures: {f}"));
                    }
                });
                cell(ui, cols[1], |ui| {
                    let (c, s) = match mem.link {
                        Some(true) => (SUCCESS, "Up"),
                        Some(false) => (DANGER, "No link"),
                        None => (TEXT_3, "—"),
                    };
                    dot(ui, c);
                    label(ui, text(s, 13., Weight::Regular, TEXT_2));
                });
                cell(ui, cols[2], |ui| {
                    label(
                        ui,
                        text(
                            mem.speed
                                .filter(|_| mem.link == Some(true))
                                .map_or_else(|| "—".into(), speed),
                            13.,
                            Weight::Regular,
                            TEXT_2,
                        ),
                    )
                });
                cell(ui, cols[3], |ui| {
                    let role = match (t.mode(), mem.link, &t.kernel) {
                        _ if !mem.port_active => "Saved only",
                        (_, _, None) => "—",
                        (_, Some(false), _) => "Waiting for link",
                        (Mode::ActiveBackup, _, _) if mem.current => "Active",
                        (Mode::ActiveBackup, _, _) => "Standby",
                        (Mode::Lacp, _, _) if t.carrying(mem) => "Forwarding",
                        (Mode::Lacp, _, Some(k))
                            if k.aggregator.is_some() && mem.aggregator != k.aggregator =>
                        {
                            "Outside group"
                        }
                        (Mode::Lacp, _, _) => "LACP unconfirmed",
                        _ => "Sharing load",
                    };
                    label(ui, text(role, 13., Weight::Regular, TEXT_2))
                });
                if !narrow {
                    cell(ui, cols[4], |ui| {
                        label(
                            ui,
                            mono_text(
                                mem.failures.map_or_else(|| "—".into(), |f| f.to_string()),
                                12.5,
                                TEXT_2,
                            ),
                        )
                    });
                }
                if let (Some(uuid), Some(port)) = (&t.uuid, &mem.port) {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Button::ghost("Remove")
                            .size(Size::Small)
                            .enabled(!busy)
                            .show(ui)
                            .clicked()
                        {
                            let (uuid, device, port) =
                                (uuid.clone(), mem.device.clone(), port.clone());
                            let mut loading = Job::default();
                            loading.start(move || Removal::review(&uuid, &device, &port));
                            self.confirm = Some(Confirm::Remove {
                                loading,
                                review: None,
                                acknowledged: false,
                            });
                        }
                    });
                }
            });
            if let Some(port) = &mem.port
                && t.members
                    .iter()
                    .any(|other| other.device == mem.device && other.port != mem.port)
            {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(12.);
                    ui.add(
                        egui::Label::new(mono_text(
                            port_description(port, mem.port_active),
                            12.,
                            TEXT_2,
                        ))
                        .wrap(),
                    );
                });
            }
            cable_hint(ui, cables, &mem.device);
        }
    }

    fn leftovers(&mut self, ui: &mut Ui, snap: &Snapshot) {
        widgets::card(ui, |ui| {
            label(ui, text("Leftover team ports", 14., Weight::Semibold, TEXT));
            label(
                ui,
                text(
                    "These port profiles point at a team that no longer exists. They can take over their adapter at the next boot.",
                    12.5,
                    Weight::Regular,
                    TEXT_3,
                ),
            );
            ui.add_space(6.);
            for o in &snap.orphans {
                ui.horizontal(|ui| {
                    cell(ui, 260., |ui| {
                        label(ui, text(&o.name, 13., Weight::Regular, TEXT))
                    });
                    cell(ui, 110., |ui| {
                        label(
                            ui,
                            mono_text(o.device.as_deref().unwrap_or("—"), 12.5, TEXT_2),
                        )
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Button::ghost("Delete")
                            .size(Size::Small)
                            .enabled(!self.op.busy())
                            .show(ui)
                            .clicked()
                        {
                            self.confirm = Some(Confirm::Leftover {
                                uuid: o.uuid.clone(),
                                name: o.name.clone(),
                            });
                        }
                    });
                });
            }
        });
    }

    fn adapters(&mut self, ui: &mut Ui, snap: &Snapshot, cables: Option<&Map>) {
        widgets::card(ui, |ui| {
            label(ui, text("Ethernet adapters", 14., Weight::Semibold, TEXT));
            ui.add_space(8.);
            if snap.adapters.is_empty() {
                label(
                    ui,
                    text(
                        "NetworkManager doesn't manage any Ethernet adapters on this computer.",
                        13.,
                        Weight::Regular,
                        TEXT_3,
                    ),
                );
                return;
            }
            let narrow = ui.available_width() < 620.;
            let cols = if narrow {
                [100., 90., 70., 0.]
            } else {
                [110., 100., 90., 150.]
            };
            ui.horizontal(|ui| {
                for (w, h) in cols.iter().zip(["Adapter", "Link", "Speed", "MAC address"]) {
                    if *w > 0. {
                        cell(ui, *w, |ui| label(ui, text(h, 12., Weight::Medium, TEXT_3)));
                    }
                }
                label(ui, text("Used by", 12., Weight::Medium, TEXT_3));
            });
            for a in &snap.adapters {
                widgets::divider(ui);
                ui.horizontal(|ui| {
                    cell(ui, cols[0], |ui| {
                        let device = label(ui, mono_text(&a.device, 12.5, TEXT));
                        if let (true, Some(mac)) = (narrow, &a.sys.mac) {
                            device.on_hover_text(mac);
                        }
                    });
                    cell(ui, cols[1], |ui| {
                        let (c, s) = match a.sys.carrier {
                            Some(true) => (SUCCESS, "Link"),
                            Some(false) => (TEXT_3, "No cable"),
                            None => (TEXT_3, "—"),
                        };
                        dot(ui, c);
                        label(ui, text(s, 13., Weight::Regular, TEXT_2));
                    });
                    cell(ui, cols[2], |ui| {
                        label(
                            ui,
                            text(
                                a.sys.speed.map_or_else(|| "—".into(), speed),
                                13.,
                                Weight::Regular,
                                TEXT_2,
                            ),
                        )
                    });
                    if !narrow {
                        cell(ui, cols[3], |ui| {
                            label(
                                ui,
                                mono_text(a.sys.mac.as_deref().unwrap_or("—"), 12., TEXT_3),
                            )
                        });
                    }
                    if a.default_route {
                        pill(ui, "Internet", WARNING, true);
                    }
                    if let Some(team) = a.team.as_deref().or(a.sys.master.as_deref()) {
                        pill(ui, &format!("In {team}"), ACCENT_TEXT, false);
                    } else if let Some(c) = &a.connection {
                        label(ui, text(c, 12.5, Weight::Regular, TEXT_3));
                    } else if !a.default_route {
                        label(ui, text("—", 12.5, Weight::Regular, TEXT_3));
                    }
                });
                cable_hint(ui, cables, &a.device);
            }
        });
    }

    fn dialogs(&mut self, ctx: &Context, m: &Arc<Monitor>, snap: &Snapshot) {
        if let Some(mut c) = self.confirm.take() {
            let mut keep = true;
            let (title, body, action) = match &mut c {
                Confirm::Delete { uuid, name } => (
                    format!("Delete {name}?"),
                    if snap.team(uuid).is_some_and(|t| snap.carries_internet(t)) {
                        "This team carries your internet connection. You'll be offline until an adapter reconnects on its own profile.".to_owned()
                    } else {
                        "Its adapters go back to their own connections. Traffic on the team stops for a few seconds.".to_owned()
                    },
                    "Delete team",
                ),
                Confirm::Remove {
                    loading, review, ..
                } => {
                    if let Some(result) = loading.poll() {
                        *review = Some(result.map(Box::new));
                    }
                    let (title, body) = match review {
                        Some(Ok(r)) => {
                            let title = if r.port_active {
                                format!("Remove {} from {}?", r.device, r.team.name)
                            } else {
                                format!("Remove saved port for {} from {}?", r.device, r.team.name)
                            };
                            (title, removal_details(r))
                        }
                        Some(Err(e)) => ("Cannot review removal".into(), e.clone()),
                        None if loading.busy() => {
                            ctx.request_repaint_after(Duration::from_millis(100));
                            (
                                "Remove adapter".into(),
                                "Checking links and dependent VLANs…".into(),
                            )
                        }
                        None => (
                            "Cannot review removal".into(),
                            "Refresh and try again.".into(),
                        ),
                    };
                    let action = if matches!(review, Some(Ok(r)) if !r.port_active) {
                        "Remove profile"
                    } else {
                        "Remove adapter"
                    };
                    (title, body, action)
                }
                Confirm::Add { team, device, .. } => (
                    format!("Add {device} to {team}?"),
                    format!(
                        "{device} carries your internet connection. It leaves its current connection and uses {team}'s addressing, so expect a short drop."
                    ),
                    "Add adapter",
                ),
                Confirm::Leftover { name, .. } => (
                    format!("Delete {name}?"),
                    "This port profile points at a team that no longer exists.".to_owned(),
                    "Delete profile",
                ),
            };
            let r = egui::Modal::new(Id::new("team-confirm"))
                .backdrop_color(Color32::from_black_alpha(120))
                .frame(modal_frame(ctx))
                .show(ctx, |ui| {
                    ui.set_width(400.);
                    label(ui, text(&title, 16., Weight::Semibold, TEXT));
                    ui.add_space(4.);
                    ScrollArea::vertical().max_height(180.).show(ui, |ui| {
                        ui.add(egui::Label::new(text(&body, 13., Weight::Regular, TEXT_2)).wrap());
                    });
                    let mut enabled = true;
                    if let Confirm::Remove { review, acknowledged, .. } = &mut c {
                        enabled = match review {
                            Some(Ok(r)) if r.needs_acknowledgment() => {
                                let warning = if r.port_active && r.team.adapter_count() == 1 {
                                    "This is the last adapter. Team traffic will stop and you may lose remote access."
                                } else {
                                    "Continuity is uncertain. The team and its VLANs may lose connectivity, including remote access."
                                };
                                warning_line(ui, warning, DANGER);
                                widgets::checkbox(ui, acknowledged, "I can recover locally if this disconnects me.");
                                *acknowledged
                            }
                            Some(Ok(_)) => {
                                warning_line(ui, "Traffic may pause. Verify the remaining switch ports and VLANs.", WARNING);
                                true
                            }
                            _ => false,
                        };
                    }
                    ui.add_space(16.);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let enter = ui.memory(|mem| mem.focused().is_none())
                            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                        if Button::danger(action).enabled(enabled).shortcut("↵").show(ui).clicked() || (enter && enabled) {
                            let started = match &c {
                                Confirm::Delete { uuid, .. } => {
                                    let u = uuid.clone();
                                    self.run(m, uuid.clone(), move || teaming::remove(&u))
                                }
                                Confirm::Remove { review, acknowledged, .. } => {
                                    let Some(Ok(r)) = review else { return };
                                    let (r, confirmed) = (r.clone(), *acknowledged);
                                    self.run(m, r.team.key().into(), move || r.apply(confirmed))
                                }
                                Confirm::Add { uuid, device, .. } => {
                                    let (u, d) = (uuid.clone(), device.clone());
                                    self.run(m, uuid.clone(), move || teaming::add_member(&u, &d))
                                }
                                Confirm::Leftover { uuid, .. } => {
                                    let u = uuid.clone();
                                    self.run(m, uuid.clone(), move || teaming::delete_leftover(&u))
                                }
                            };
                            keep = !started;
                        }
                        if Button::new("Cancel").show(ui).clicked() {
                            keep = false;
                        }
                    });
                });
            if r.should_close() {
                keep = false;
            }
            if keep {
                self.confirm = Some(c);
            }
        }
        if let Some(mut d) = self.dialog.take() {
            let mut keep = true;
            let r = egui::Modal::new(Id::new("team-dialog"))
                .backdrop_color(Color32::from_black_alpha(120))
                .frame(modal_frame(ctx))
                .show(ctx, |ui| {
                    ui.set_width(560.);
                    widgets::fill_height(ui);
                    keep = self.dialog_body(ui, m, &mut d, snap);
                });
            if escaped(ctx, &r) {
                keep = false;
            }
            if keep {
                self.dialog = Some(d);
            }
        }
    }

    fn dialog_body(
        &mut self,
        ui: &mut Ui,
        m: &Arc<Monitor>,
        d: &mut Dialog,
        snap: &Snapshot,
    ) -> bool {
        let creating = d.edit.is_none();
        let alt = |k: Key| ui.input_mut(|i| i.consume_key(Modifiers::ALT, k));
        let modes = Mode::ALL;
        let idx = modes.iter().position(|x| *x == d.options.mode).unwrap_or(0);
        if alt(Key::ArrowDown) {
            d.options.mode = modes[(idx + 1).min(modes.len() - 1)];
        }
        if alt(Key::ArrowUp) {
            d.options.mode = modes[idx.saturating_sub(1)];
        }
        let free: Vec<Adapter> = snap.free().cloned().collect();
        if creating {
            for (i, k) in [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
                Key::Num9,
            ]
            .into_iter()
            .enumerate()
            {
                if alt(k)
                    && let Some(a) = free.get(i)
                {
                    toggle_member(&mut d.members, &a.device);
                    let digit = (i + 1).to_string();
                    ui.input_mut(|inp| {
                        inp.events
                            .retain(|e| !matches!(e, egui::Event::Text(t) if *t == digit))
                    });
                }
            }
        }
        label(
            ui,
            text(
                if creating {
                    "New team".to_owned()
                } else {
                    format!("Edit {}", d.name)
                },
                16.,
                Weight::Semibold,
                TEXT,
            ),
        );
        label(
            ui,
            text(
                "NetworkManager keeps the team across restarts.",
                13.,
                Weight::Regular,
                TEXT_2,
            ),
        );
        ui.add_space(12.);
        let max_h = (ui.ctx().screen_rect().height() - 220.).max(200.);
        ScrollArea::vertical()
            .max_height(max_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if creating {
                    ui.horizontal(|ui| {
                        field(ui, "Name", &mut d.name, "Team 1", 300.);
                        field(ui, "Interface", &mut d.interface, "bond0", 160.);
                    });
                    ui.add_space(14.);
                }
                if creating {
                    ui.horizontal(|ui| {
                        label(ui, text("Adapters", 12., Weight::Medium, TEXT_2));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            kbd(ui, "Alt 1–9");
                        });
                    });
                    ui.add_space(4.);
                    if free.is_empty() {
                        label(
                            ui,
                            text("No free Ethernet adapters.", 13., Weight::Regular, TEXT_3),
                        );
                    }
                    for (i, a) in free.iter().enumerate() {
                        adapter_row(ui, i, a, &mut d.members);
                    }
                    for a in free.iter().filter(|a| a.default_route && d.members.contains(&a.device)) {
                        warning_line(
                            ui,
                            &format!(
                                "{} carries your internet connection. Moving it to the team may disconnect you.",
                                a.device
                            ),
                            WARNING,
                        );
                    }
                    ui.add_space(14.);
                }
                ui.horizontal(|ui| {
                    label(ui, text("Mode", 12., Weight::Medium, TEXT_2));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        kbd(ui, "Alt ↑↓");
                    });
                });
                ui.add_space(4.);
                for mode in Mode::ALL {
                    mode_row(ui, &mut d.options.mode, mode);
                }
                ui.add_space(10.);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.;
                    if d.options.mode == Mode::Lacp {
                        ui.vertical(|ui| {
                            label(ui, text("LACP rate", 12., Weight::Medium, TEXT_2));
                            widgets::segmented(
                                ui,
                                &mut d.options.lacp_rate,
                                &[(LacpRate::Slow, "Slow"), (LacpRate::Fast, "Fast")],
                            );
                        });
                    }
                    if d.options.mode.hashed() {
                        ui.vertical(|ui| {
                            label(ui, text("Hash", 12., Weight::Medium, TEXT_2));
                            widgets::segmented(
                                ui,
                                &mut d.options.hash,
                                &[
                                    (Hash::Layer2, "MAC"),
                                    (Hash::Layer23, "MAC + IP"),
                                    (Hash::Layer34, "IP + port"),
                                ],
                            );
                        });
                    }
                    if d.options.uses_primary() {
                        ui.vertical(|ui| {
                            label(ui, text("Primary", 12., Weight::Medium, TEXT_2));
                            let current = d.options.primary.clone().unwrap_or_else(|| "Any".into());
                            egui::ComboBox::from_id_salt("team-primary")
                    .icon(crate::widgets::dropdown_icon)
                                .selected_text(current)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut d.options.primary, None, "Any");
                                    for mm in d.members.clone() {
                                        ui.selectable_value(
                                            &mut d.options.primary,
                                            Some(mm.clone()),
                                            mm,
                                        );
                                    }
                                });
                        });
                    }
                    field(ui, "Link check (ms)", &mut d.miimon, "100", 110.);
                });
                ui.add_space(14.);
                label(ui, text(if creating { "Addressing" } else { "IPv4 addressing" }, 12., Weight::Medium, TEXT_2));
                ui.add_space(4.);
                let mut choices = vec![
                    (IpChoice::Auto, "Automatic"),
                    (IpChoice::Manual, "Manual"),
                    (IpChoice::Disabled, if creating { "Link only" } else { "Disabled" }),
                ];
                if let Ipv4::Other(_) = d.original {
                    choices.push((IpChoice::Keep, "Keep current"));
                }
                widgets::segmented(ui, &mut d.ip, &choices);
                if d.ip == IpChoice::Manual {
                    ui.add_space(8.);
                    ui.horizontal(|ui| {
                        field(ui, "IPv4 addresses", &mut d.address, "IP/prefix, IP/prefix", 190.);
                        field(ui, "Gateway", &mut d.gateway, "Optional", 150.);
                        field(ui, "DNS", &mut d.dns, "1.1.1.1, 9.9.9.9", 170.);
                    });
                }
                if d.options.mode.switch() != SwitchNeed::None {
                    ui.add_space(10.);
                    warning_line(
                        ui,
                        match d.options.mode.switch() {
                            SwitchNeed::Lacp => {
                                "Set the switch ports to one LACP (802.3ad) group, or the team falls back to a single adapter."
                            }
                            _ => "Set the switch ports to one static link aggregation group first.",
                        },
                        TEXT_3,
                    );
                }
            });
        ui.add_space(8.);
        let summary = d.ip.summary(creating);
        if creating && d.ip == IpChoice::Disabled {
            warning_line(ui, summary, WARNING);
        } else {
            label(ui, text(summary, 13., Weight::Medium, TEXT_2));
        }
        if let Some(e) = &d.error {
            ui.add_space(8.);
            warning_line(ui, e, DANGER);
        }
        ui.add_space(16.);
        let mut keep = true;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let submit = Button::primary(if creating { "Create team" } else { "Save" })
                .shortcut("Ctrl ↵")
                .show(ui)
                .clicked()
                || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
            if Button::new("Cancel").show(ui).clicked() {
                keep = false;
            }
            if submit && let Some((options, ipv4)) = d.check(snap) {
                match d.edit.clone() {
                    None => {
                        let spec = Spec {
                            name: d.name.trim().to_owned(),
                            interface: d.interface.trim().to_owned(),
                            options,
                            ipv4: ipv4.unwrap_or(Ipv4::Auto),
                            members: d.members.clone(),
                        };
                        keep = !self.run(m, "new".into(), move || teaming::create(&spec));
                    }
                    Some(uuid) => {
                        let changed_ip = ipv4.filter(|ip| *ip != d.original);
                        let u = uuid.clone();
                        let before = (d.original_options.clone(), d.original.clone());
                        keep = !self.run(m, uuid, move || {
                            teaming::update(
                                &u,
                                &options,
                                changed_ip.as_ref(),
                                Some((&before.0, &before.1)),
                            )
                        });
                    }
                }
            }
        });
        keep
    }
}

fn cable_hint(ui: &mut Ui, map: Option<&Map>, device: &str) {
    let Some(cable) = map.and_then(|m| m.cables.iter().find(|c| c.device == device)) else {
        return;
    };
    for neighbor in &cable.neighbors {
        let source = if cable.info.carrier == Some(false) {
            "Cached LLDP"
        } else {
            "LLDP"
        };
        ui.horizontal(|ui| {
            ui.add_space(12.);
            label(
                ui,
                text(
                    format!("↳ {source} · {}", neighbor.label()),
                    12.,
                    Weight::Regular,
                    TEXT_2,
                ),
            );
        });
    }
}

fn toggle_member(members: &mut Vec<String>, device: &str) {
    if let Some(i) = members.iter().position(|m| m == device) {
        members.remove(i);
    } else {
        members.push(device.to_owned());
    }
}

/// Escape closes a dialog; a stray click outside must not discard the form.
/// `should_close` consumes the key, so read it first.
fn escaped<T>(ctx: &Context, r: &egui::ModalResponse<T>) -> bool {
    ctx.input(|i| i.key_pressed(Key::Escape)) && r.should_close()
}

fn mode_row(ui: &mut Ui, value: &mut Mode, mode: Mode) {
    let sel = *value == mode;
    let w = ui.available_width();
    let mut job = egui::text::LayoutJob::simple(
        mode.summary().to_owned(),
        font(12., Weight::Regular),
        TEXT_3,
        w - 44.,
    );
    job.wrap.max_rows = 3;
    let summary = ui.fonts(|f| f.layout_job(job));
    let height = (summary.size().y + 30.).max(46.);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, height), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, sel, mode.title())
    });
    if resp.clicked() {
        *value = mode;
    }
    let p = ui.painter();
    if sel {
        p.rect_filled(rect, R_MD, ACCENT_SUBTLE);
        p.rect_stroke(
            rect,
            R_MD,
            Stroke::new(1.0_f32, tint(ACCENT, 140)),
            StrokeKind::Inside,
        );
    } else if resp.hovered() {
        p.rect_filled(rect, R_MD, HOVER);
    }
    let c = pos2(rect.left() + 16., rect.top() + 15.);
    p.circle_stroke(
        c,
        6.,
        Stroke::new(1.5_f32, if sel { ACCENT } else { TEXT_3 }),
    );
    if sel {
        p.circle_filled(c, 3., ACCENT);
    }
    p.text(
        pos2(rect.left() + 32., rect.top() + 15.),
        Align2::LEFT_CENTER,
        mode.title(),
        font(13., Weight::Medium),
        TEXT,
    );
    let tag = switch_text(mode);
    let tag_color = match mode.switch() {
        SwitchNeed::None => SUCCESS,
        _ => TEXT_3,
    };
    p.text(
        pos2(rect.right() - 10., rect.top() + 15.),
        Align2::RIGHT_CENTER,
        tag,
        font(11.5, Weight::Medium),
        tag_color,
    );
    ui.painter()
        .galley(pos2(rect.left() + 32., rect.top() + 24.), summary, TEXT_3);
    if resp.has_focus() {
        widgets::focus_ring(ui, rect, R_MD);
    }
    resp.on_hover_text(mode.summary());
}

fn adapter_row(ui: &mut Ui, i: usize, a: &Adapter, members: &mut Vec<String>) {
    let sel = members.contains(&a.device);
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 32.), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, sel, &a.device)
    });
    if resp.clicked() {
        toggle_member(members, &a.device);
    }
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, R_MD, HOVER);
    }
    let bx = egui::Rect::from_center_size(pos2(rect.left() + 16., rect.center().y), vec2(14., 14.));
    if sel {
        p.rect_filled(bx, R_SM, ACCENT);
        widgets::icon(ui, bx.shrink(1.), Icon::Check, Color32::WHITE);
    } else {
        p.rect_stroke(
            bx,
            R_SM,
            Stroke::new(1.0_f32, BORDER_STRONG),
            StrokeKind::Inside,
        );
    }
    let p = ui.painter();
    p.text(
        pos2(rect.left() + 34., rect.center().y),
        Align2::LEFT_CENTER,
        &a.device,
        mono(12.5),
        TEXT,
    );
    let mut detail = Vec::new();
    match a.sys.carrier {
        Some(true) => detail.push("Link".to_owned()),
        Some(false) => detail.push("No cable".to_owned()),
        None => {}
    }
    if let Some(s) = a.sys.speed {
        detail.push(speed(s));
    }
    if let Some(c) = &a.connection {
        detail.push(c.clone());
    }
    if a.default_route {
        detail.push("Internet".into());
    }
    p.text(
        pos2(rect.left() + 130., rect.center().y),
        Align2::LEFT_CENTER,
        detail.join("  ·  "),
        font(12., Weight::Regular),
        if a.default_route { WARNING } else { TEXT_3 },
    );
    if i < 9 {
        let key = format!("Alt {}", i + 1);
        let g = p.layout_no_wrap(key, font(11., Weight::Medium), TEXT_3);
        p.galley(
            pos2(
                rect.right() - g.size().x - 10.,
                rect.center().y - g.size().y / 2.,
            ),
            g,
            TEXT_3,
        );
    }
    if resp.has_focus() {
        widgets::focus_ring(ui, rect, R_MD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_distinguishes_link_only_creation_from_disabling_ipv4_on_edit() {
        for choice in [IpChoice::Auto, IpChoice::Manual] {
            assert!(choice.summary(true).contains("IPv6 automatic"));
        }
        assert!(
            IpChoice::Disabled
                .summary(true)
                .contains("Link only, IPv4 and IPv6 disabled")
        );
        for choice in [
            IpChoice::Auto,
            IpChoice::Manual,
            IpChoice::Disabled,
            IpChoice::Keep,
        ] {
            assert!(choice.summary(false).contains("IPv6 unchanged"));
        }
    }

    #[test]
    fn escape_closes_a_dialog_and_a_click_outside_does_not() {
        let ctx = Context::default();
        let draw = |events| {
            let mut closed = false;
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(pos2(0., 0.), vec2(800., 600.))),
                    ..Default::default()
                },
                |ctx| {
                    let r = egui::Modal::new(Id::new("dialog")).show(ctx, |ui| {
                        ui.label("form");
                    });
                    closed = escaped(ctx, &r);
                },
            );
            closed
        };
        draw(vec![]);
        draw(vec![]);
        let outside = pos2(5., 5.);
        let button = |pressed| egui::Event::PointerButton {
            pos: outside,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        assert!(!draw(vec![
            egui::Event::PointerMoved(outside),
            button(true)
        ]));
        assert!(!draw(vec![button(false)]));
        assert!(draw(vec![egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]));
    }
}
