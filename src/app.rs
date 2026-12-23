mod accounts;
mod destination;
mod graph;
mod history;
mod input;
mod intersite;
mod ipmi;
pub(crate) mod lock;
mod routes;
mod switches;
mod tailnets;
mod teleport;
mod updates;
mod wifi;
#[cfg(windows)]
mod windows;

#[cfg(feature = "dev-vault")]
use crate::vault::VaultPage;
use crate::{
    chart,
    config::{self, Interval, Settings},
    monitor::{CheckRecord, Inventory, Monitor, Op, SpeedState, Toast, Tone, Undo},
    network::{
        Checks, Job, Link, LinkKind, Probe, Sample, Site, Speed, SpeedPhase, Tunnel, Verdict,
        VpnKind, format_ago, format_pct, format_rate,
    },
    palette::{self, Cmd, Item},
    system,
    teaming::TeamingPage,
    theme::*,
    tray::{self, verdict_color, verdict_text},
    widgets::{self, Button, Icon, Size, card, kbd, label, mono_text, nav_row, pill, text},
};
use eframe::egui::{
    self, Align, Align2, Color32, Context, Frame, Id, Key, KeyboardShortcut, Layout, Margin,
    Modifiers, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder,
    ViewportCommand, pos2, vec2,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

#[derive(Clone, PartialEq, Debug, Hash)]
pub enum Page {
    Home,
    Vpns,
    Tailscale,
    Teleport,
    Vpn(String),
    Teaming,
    #[cfg(windows)]
    Adapters,
    Switches,
    Ipmi,
    Wifi,
    History,
    Diagnostics,
    Destination,
    InterSite,
    Settings,
    #[cfg(feature = "dev-vault")]
    Vault,
}

struct View {
    link: Link,
    samples: Vec<Sample>,
    latest: Option<Sample>,
    checks: Option<Checks>,
    checking: bool,
    verdict: Option<Verdict>,
    sites: Vec<Site>,
    inventory: Inventory,
    tunnels: HashMap<String, Tunnel>,
    since: HashMap<String, Instant>,
    busy: HashSet<String>,
    failures: HashMap<String, String>,
    toasts: VecDeque<Toast>,
    last_undo: Option<Undo>,
    speed: SpeedState,
    speeds: VecDeque<(SystemTime, Speed)>,
    history: VecDeque<CheckRecord>,
    check_count: usize,
    settings: Settings,
    tray: bool,
    tailscale: crate::monitor::TailscaleState,
    changing: bool,
    revision: u64,
    quitting: bool,
}

impl View {
    fn active(&self) -> impl Iterator<Item = &Site> {
        self.sites.iter().filter(|s| s.active)
    }
    fn site(&self, uuid: &str) -> Option<&Site> {
        self.sites.iter().find(|s| s.uuid == uuid)
    }
}

struct PaletteState {
    query: String,
    selected: Option<Cmd>,
    focus: bool,
}

struct ImportDialog {
    path: String,
    picking: Job<Option<std::path::PathBuf>>,
}

pub struct Desktop {
    app_lock: lock::Panel,
    showing_lock: bool,
    wifi: wifi::Panel,
    history: history::Panel,
    repair_pending: bool,
    #[cfg(windows)]
    native_tray: Option<tray::NativeTray>,
    m: Arc<Monitor>,
    page: Page,
    form_input: input::FormInput,
    palette: Option<PaletteState>,
    recent: Vec<Cmd>,
    sheet: bool,
    sheet_shown: bool,
    import: Option<ImportDialog>,
    onboarding: bool,
    filter: String,
    cursor: Option<String>,
    g_prefix: Option<Instant>,
    #[cfg(feature = "dev-vault")]
    vault: Option<VaultPage>,
    teaming: TeamingPage,
    #[cfg(windows)]
    adapters: windows::Adapters,
    #[cfg(windows)]
    win_teams: windows::Teams,
    switches: switches::Switches,
    ipmi: ipmi::Panel,
    destination: destination::DestinationPage,
    intersite: intersite::Panel,
    hidden: bool,
    start_at_login: config::Login,
    running_file: Option<std::path::PathBuf>,
    teleport: teleport::Panel,
    tailnets: tailnets::Panel,
    tailscale_install: Option<accounts::InstallWatch>,
    #[cfg(target_os = "linux")]
    operator_request: Job<Result<(), &'static str>>,
    nm_editor: bool,
    updates: updates::Updates,
    curl: bool,
    picker: bool,
    frames: u32,
    start_hidden: bool,
    graph_expanded: bool,
}

const FILTER_ID: &str = "vpn-filter";
const PALETTE_ID: &str = "palette-input";

fn shortcut(m: Modifiers, k: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(m, k)
}

impl Desktop {
    pub fn new(cc: &eframe::CreationContext<'_>, _dev_vault: bool, start_hidden: bool) -> Self {
        install(&cc.egui_ctx);
        let app_lock = lock::Panel::default();
        let settings = Settings::load();
        let onboarding = !settings.onboarded;
        let m = Monitor::spawn(cc.egui_ctx.clone(), settings);
        let destination = destination::DestinationPage::new(&m);
        #[cfg(not(windows))]
        {
            let ctx = cc.egui_ctx.clone();
            let monitor = m.clone();
            std::thread::spawn(move || {
                tray::start(ctx.clone(), &monitor);
                ctx.request_repaint();
            });
        }
        #[cfg(windows)]
        let native_tray = tray::NativeTray::start(cc, &m);
        #[cfg(windows)]
        crate::handoff::listen(cc.egui_ctx.clone(), &m);
        Self {
            app_lock,
            showing_lock: false,
            wifi: Default::default(),
            history: Default::default(),
            repair_pending: false,
            m,
            #[cfg(windows)]
            native_tray,
            page: Page::Home,
            form_input: input::FormInput::default(),
            palette: None,
            recent: Vec::new(),
            sheet: false,
            sheet_shown: false,
            import: None,
            onboarding,
            filter: String::new(),
            cursor: None,
            g_prefix: None,
            #[cfg(feature = "dev-vault")]
            vault: _dev_vault.then(VaultPage::default),
            teaming: TeamingPage::default(),
            #[cfg(windows)]
            adapters: windows::Adapters::default(),
            #[cfg(windows)]
            win_teams: windows::Teams::default(),
            switches: switches::Switches::default(),
            ipmi: ipmi::Panel::default(),
            destination,
            intersite: Default::default(),
            hidden: false,
            start_at_login: config::start_at_login(),
            running_file: std::env::current_exe().ok(),
            teleport: teleport::Panel::default(),
            tailnets: tailnets::Panel::new(&cc.egui_ctx),
            tailscale_install: None,
            #[cfg(target_os = "linux")]
            operator_request: Job::default(),
            nm_editor: system::on_path("nm-connection-editor"),
            updates: updates::Updates::default(),
            curl: system::on_path("curl"),
            picker: system::file_picker_available(),
            frames: 0,
            start_hidden,
            graph_expanded: false,
        }
    }

    fn view(&self, visible: bool) -> View {
        let mut s = self.m.lock();
        // Sampling continues in the background. Only copy the graph window and
        // schedule frame-rate redraws when the dashboard can actually be seen.
        s.dashboard_visible = visible && self.page == Page::Home && !self.app_lock.is_locked();
        View {
            link: s.link.clone(),
            samples: if s.dashboard_visible {
                s.traffic.window(Instant::now(), s.settings.graph_history)
            } else {
                Vec::new()
            },
            latest: s.traffic.latest().copied(),
            checks: s.checks.clone(),
            checking: s.checking,
            verdict: s.verdict.clone(),
            sites: s.sites.clone(),
            inventory: s.inventory.clone(),
            tunnels: s.tunnels.clone(),
            since: s.since.clone(),
            busy: s.busy.clone(),
            failures: s.failures.clone(),
            toasts: s.toasts.clone(),
            last_undo: s.last_undo.clone(),
            speed: s.speed.clone(),
            speeds: s.speeds.clone(),
            history: if self.page == Page::Diagnostics {
                s.history.iter().take(12).cloned().collect()
            } else {
                VecDeque::new()
            },
            check_count: s.history.len(),
            settings: s.settings.clone(),
            tray: s.tray,
            tailscale: s.tailscale.clone(),
            changing: s.changing,
            revision: s.revision,
            quitting: s.quitting,
        }
    }

    fn go(&mut self, page: Page) {
        if self.page != page {
            if self.page == Page::Teleport {
                self.teleport.leave();
            }
            if page == Page::Ipmi {
                self.ipmi.focus();
            }
            if page == Page::Tailscale && self.m.lock().tailscale.problem.is_some() {
                self.m.refresh_tailscale(true);
            }
            if page == Page::Teleport {
                self.teleport.enter();
            }
            if page == Page::Settings {
                self.start_at_login = config::start_at_login();
            }
            self.page = page;
            self.cursor = None;
        }
    }

    fn hide(&mut self, ctx: &Context) {
        self.hidden = true;
        self.m.lock().dashboard_visible = false;
        if system::wayland() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn toggle_vpn(&self, v: &View, uuid: &str) {
        if let Some(s) = v.site(uuid) {
            self.m.op(if s.active {
                Op::Disconnect(uuid.to_owned())
            } else {
                Op::Connect(uuid.to_owned())
            });
        }
    }

    fn exec(&mut self, ctx: &Context, v: &View, cmd: Cmd) {
        self.recent.retain(|c| c != &cmd);
        self.recent.insert(0, cmd.clone());
        self.recent.truncate(4);
        match cmd {
            Cmd::ProfileResult(id) => {
                self.go(Page::Tailscale);
                self.tailnets.open_profile(&id);
            }
            Cmd::SiteResult(_, name) => {
                self.go(Page::Teleport);
                self.teleport.search_sites(name);
            }
            Cmd::DeviceResult(_, site, name) => {
                self.go(Page::Switches);
                self.switches.search_inventory(site, name);
            }
            Cmd::Home => self.go(Page::Home),
            Cmd::Vpns => self.go(Page::Vpns),
            Cmd::Tailscale => self.go(Page::Tailscale),
            Cmd::Teleport => self.go(Page::Teleport),
            Cmd::SwitchAccount(request) => self.m.request_switch(request),
            Cmd::UniFi => {
                self.switches.open_unifi();
                self.go(Page::Switches);
            }
            Cmd::Switches | Cmd::Snmp => {
                self.switches.open(cmd == Cmd::Snmp);
                self.go(Page::Switches);
            }
            Cmd::Ipmi => self.go(Page::Ipmi),
            Cmd::SwitchVlans => {
                self.switches.open_policy();
                self.go(Page::Switches);
            }
            Cmd::Teaming => self.go(Page::Teaming),
            #[cfg(not(windows))]
            Cmd::Vlans => {
                self.teaming.open_vlans();
                self.go(Page::Teaming);
            }
            #[cfg(windows)]
            Cmd::Adapters => self.go(Page::Adapters),
            Cmd::NewTeam => {
                self.go(Page::Teaming);
                if cfg!(windows) {
                    #[cfg(windows)]
                    self.win_teams.new_team();
                } else {
                    self.teaming.open_new();
                }
            }
            Cmd::Wifi => self.go(Page::Wifi),
            Cmd::History => self.go(Page::History),
            Cmd::Diagnostics => self.go(Page::Diagnostics),
            Cmd::Destination => {
                self.destination.focus = true;
                self.go(Page::Destination);
            }
            Cmd::Settings => self.go(Page::Settings),
            #[cfg(feature = "dev-vault")]
            Cmd::Vault => self.go(Page::Vault),
            Cmd::OpenVpn(u) => self.go(Page::Vpn(u)),
            Cmd::Connect(u) => {
                self.m.op(Op::Connect(u));
            }
            Cmd::Disconnect(u) => {
                self.m.op(Op::Disconnect(u));
            }
            Cmd::Switch(u) => {
                self.m.op(Op::Switch(u));
            }
            Cmd::DisconnectAll => {
                self.m.op(Op::DisconnectAll);
            }
            Cmd::Undo => match v.last_undo.clone() {
                Some(u) => {
                    self.m.op(Op::Undo(u));
                }
                None => self.m.info("Nothing to undo", Tone::Info),
            },
            Cmd::RunChecks => self.m.run_checks(),
            Cmd::SpeedTest => {
                self.go(Page::Diagnostics);
                self.m.speed_test();
            }
            Cmd::Refresh => match self.page {
                Page::Tailscale => self.m.refresh_tailscale(true),
                Page::Teleport => self.teleport.refresh(),
                #[cfg(windows)]
                Page::Adapters => self.adapters.refresh(),
                #[cfg(windows)]
                Page::Teaming => self.win_teams.refresh(),
                Page::Switches => self.switches.refresh(&mut self.teleport),
                Page::Ipmi => self.ipmi.refresh(&self.m),
                Page::Destination => self.destination.run(&self.m),
                _ => self.m.refresh(),
            },
            Cmd::AddVpn => {
                if !system::edit_connections(None) {
                    self.m.info(
                        if cfg!(windows) {
                            "Windows could not open VPN settings."
                        } else {
                            "Install nm-connection-editor to add VPNs, or import a WireGuard file"
                        },
                        Tone::Error,
                    );
                }
            }
            Cmd::Import => {
                self.import = Some(ImportDialog {
                    path: String::new(),
                    picking: Job::default(),
                })
            }
            Cmd::CopyText(t, what) => {
                system::copy_to_clipboard(ctx, &t);
                self.m.info(format!("Copied {what}"), Tone::Info);
            }
            Cmd::Shortcuts => self.sheet = true,
            Cmd::HideToTray => {
                if v.tray {
                    self.hide(ctx)
                } else {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true))
                }
            }
            Cmd::Quit => tray::quit(ctx, &self.m),
        }
    }

    fn palette_items(&self, v: &View) -> Vec<Item> {
        let mut items = Vec::new();
        let mut sites: Vec<&Site> = v.sites.iter().collect();
        sites.sort_by_key(|s| !s.active);
        let others_active = |u: &str| v.active().any(|a| a.uuid != u);
        for s in &sites {
            let kind = kind_name(s.kind);
            if s.active {
                items.push(Item {
                    icon: Icon::Power,
                    title: format!("Disconnect {}", s.name),
                    subtitle: format!("{kind} · Active"),
                    group: "VPNs",
                    hint: None,
                    cmd: Cmd::Disconnect(s.uuid.clone()),
                });
            } else {
                items.push(Item {
                    icon: Icon::Shield,
                    title: format!("Connect {}", s.name),
                    subtitle: kind.into(),
                    group: "VPNs",
                    hint: None,
                    cmd: Cmd::Connect(s.uuid.clone()),
                });
                if others_active(&s.uuid) {
                    items.push(Item {
                        icon: Icon::Shield,
                        title: format!("Switch to {}", s.name),
                        subtitle: "Disconnect other VPNs first".into(),
                        group: "VPNs",
                        hint: None,
                        cmd: Cmd::Switch(s.uuid.clone()),
                    });
                }
            }
            items.push(Item {
                icon: Icon::Chevron,
                title: format!("Open {}", s.name),
                subtitle: "VPN details".into(),
                group: "VPNs",
                hint: None,
                cmd: Cmd::OpenVpn(s.uuid.clone()),
            });
        }
        if let Some(t) = v.tailscale.current() {
            for account in t.accounts.iter().filter(|a| !a.selected) {
                items.push(Item {
                    icon: Icon::Account,
                    title: format!("Switch Tailscale to {}", account.name()),
                    subtitle: account.label(),
                    group: "Tailscale",
                    hint: None,
                    cmd: Cmd::SwitchAccount(t.switch_to(account)),
                });
            }
        }
        let mut action = |icon, title: &str, subtitle: &str, hint, cmd| {
            items.push(Item {
                icon,
                title: title.into(),
                subtitle: subtitle.into(),
                group: "Actions",
                hint,
                cmd,
            })
        };
        action(
            Icon::Refresh,
            "Run checks",
            "Gateway, resolver and internet",
            Some("R"),
            Cmd::RunChecks,
        );
        action(
            Icon::Team,
            "New team",
            if cfg!(windows) {
                "Windows LBFO · Combine Ethernet adapters"
            } else {
                "Combine Ethernet adapters"
            },
            None,
            Cmd::NewTeam,
        );
        action(
            Icon::Gauge,
            "Run speed test",
            "Download and upload via Cloudflare",
            None,
            Cmd::SpeedTest,
        );
        if v.active().next().is_some() {
            action(
                Icon::Power,
                "Disconnect all VPNs",
                "",
                Some("Ctrl ⇧ D"),
                Cmd::DisconnectAll,
            );
        }
        if v.last_undo.is_some() {
            action(
                Icon::Undo,
                "Undo last VPN change",
                "",
                Some("Ctrl Z"),
                Cmd::Undo,
            );
        }
        if let Some(Probe::Ok(ip)) = v.checks.as_ref().and_then(|c| c.public_ip.clone()) {
            action(
                Icon::Copy,
                "Copy public IP",
                &ip,
                None,
                Cmd::CopyText(ip.clone(), "public IP"),
            );
        }
        if let Some(a) = v.link.address4.clone() {
            action(
                Icon::Copy,
                "Copy local IP",
                &a,
                None,
                Cmd::CopyText(a.clone(), "local IP"),
            );
        }
        action(
            Icon::Plus,
            "Add VPN",
            if cfg!(windows) {
                "Open Windows VPN settings"
            } else {
                "Open the NetworkManager editor"
            },
            None,
            Cmd::AddVpn,
        );
        if !cfg!(windows) {
            action(
                Icon::Import,
                "Import WireGuard configuration",
                ".conf file",
                None,
                Cmd::Import,
            );
        }
        action(
            Icon::Globe,
            "UniFi Teleport VPN",
            "UI Account sign-in, MFA and Teleport invitations",
            Some("Ctrl 0"),
            Cmd::Teleport,
        );
        action(
            Icon::Refresh,
            "Refresh",
            "Reload VPNs and link",
            Some("Ctrl R"),
            Cmd::Refresh,
        );
        action(
            Icon::Keyboard,
            "Keyboard shortcuts",
            "",
            Some("?"),
            Cmd::Shortcuts,
        );
        if v.tray {
            action(
                Icon::Close,
                "Hide to tray",
                "",
                Some("Ctrl W"),
                Cmd::HideToTray,
            );
        }
        action(Icon::Close, "Quit Waypoint", "", Some("Ctrl Q"), Cmd::Quit);
        let mut nav = |icon, title: &str, hint, cmd| {
            items.push(Item {
                icon,
                title: title.into(),
                subtitle: String::new(),
                group: "Go to",
                hint,
                cmd,
            })
        };
        nav(Icon::Home, "Home", Some("G H"), Cmd::Home);
        nav(Icon::Shield, "VPNs", Some("G V"), Cmd::Vpns);
        nav(
            Icon::Team,
            if cfg!(windows) {
                "Teaming · Windows LBFO and VLANs"
            } else {
                "Teaming"
            },
            Some("G T"),
            Cmd::Teaming,
        );
        #[cfg(windows)]
        nav(Icon::Ethernet, "Adapters", None, Cmd::Adapters);
        nav(
            Icon::Account,
            "Tailscale accounts",
            Some("Ctrl 6"),
            Cmd::Tailscale,
        );
        nav(
            Icon::Ethernet,
            if cfg!(windows) {
                "Switches"
            } else {
                "Switches and cable map"
            },
            Some("Ctrl 7"),
            Cmd::Switches,
        );
        nav(Icon::Gauge, "SNMPv3 switch port monitor", None, Cmd::Snmp);
        nav(Icon::Ethernet, "UniFi switch port map", None, Cmd::UniFi);
        #[cfg(not(windows))]
        nav(
            Icon::Team,
            "VLAN interfaces on Ethernet and teams",
            None,
            Cmd::Vlans,
        );
        nav(
            Icon::Ethernet,
            "Switch VLANs, trunks and LACP",
            None,
            Cmd::SwitchVlans,
        );
        nav(Icon::Server, "IPMI servers", Some("Ctrl 9"), Cmd::Ipmi);
        nav(Icon::Wifi, "Wi-Fi", None, Cmd::Wifi);
        nav(Icon::Pulse, "Monitoring", None, Cmd::History);
        nav(Icon::Pulse, "Diagnostics", Some("G D"), Cmd::Diagnostics);
        nav(
            Icon::Globe,
            "Check destination",
            Some("Ctrl 8"),
            Cmd::Destination,
        );
        nav(Icon::Gear, "Settings", Some("Ctrl ,"), Cmd::Settings);
        #[cfg(feature = "dev-vault")]
        if self.vault.is_some() {
            nav(Icon::Vault, "Vault sandbox", None, Cmd::Vault);
        }
        let recent: Vec<Item> = self
            .recent
            .iter()
            .filter_map(|c| items.iter().find(|i| &i.cmd == c))
            .map(|i| Item {
                group: "Recent",
                ..i.clone()
            })
            .collect();
        items.retain(|item| !self.recent.contains(&item.cmd));
        recent.into_iter().chain(items).collect()
    }

    fn overlay_open(&self, v: &View) -> bool {
        self.palette.is_some()
            || self.graph_expanded
            || self.sheet
            || self.import.is_some()
            || self.onboarding
            || self.ipmi.overlay()
            || self.teaming.overlay()
            || v.tailscale.pending.is_some()
    }

    fn keys(&mut self, ctx: &Context, v: &View) {
        let typing = ctx.wants_keyboard_input();
        if self.graph_expanded
            || self.ipmi.overlay()
            || self.teaming.overlay()
            || v.tailscale.pending.is_some()
        {
            return;
        }
        let cmd = Modifiers::COMMAND;
        let consume = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));
        if consume(shortcut(cmd, Key::K)) {
            self.palette = match self.palette {
                Some(_) => None,
                None => Some(PaletteState {
                    query: String::new(),
                    selected: None,
                    focus: true,
                }),
            };
            return;
        }
        if self.overlay_open(v) {
            return;
        }
        if consume(shortcut(cmd, Key::Q)) {
            return self.exec(ctx, v, Cmd::Quit);
        }
        if !typing && consume(shortcut(cmd, Key::W)) {
            return self.exec(ctx, v, Cmd::HideToTray);
        }
        if consume(shortcut(cmd, Key::R)) {
            return self.exec(ctx, v, Cmd::Refresh);
        }
        if consume(shortcut(cmd, Key::Comma)) {
            return self.go(Page::Settings);
        }
        if !typing && consume(shortcut(cmd | Modifiers::SHIFT, Key::D)) {
            return self.exec(ctx, v, Cmd::DisconnectAll);
        }
        for (k, p) in [
            (Key::Num1, Page::Home),
            (Key::Num2, Page::Vpns),
            (Key::Num3, Page::Teaming),
            (Key::Num4, Page::Diagnostics),
            (Key::Num5, Page::Settings),
            (Key::Num6, Page::Tailscale),
            (Key::Num7, Page::Switches),
            (Key::Num8, Page::Destination),
            (Key::Num9, Page::Ipmi),
            (Key::Num0, Page::Teleport),
        ] {
            if consume(shortcut(cmd, k)) {
                if p == Page::Destination {
                    self.destination.focus = true;
                }
                return self.go(p);
            }
        }
        #[cfg(windows)]
        if self.page == Page::Teaming && consume(shortcut(cmd, Key::N)) {
            return self.win_teams.new_team();
        }
        #[cfg(feature = "dev-vault")]
        if self.page == Page::Vault {
            return;
        }
        if !typing && consume(shortcut(cmd, Key::Z)) {
            return self.exec(ctx, v, Cmd::Undo);
        }
        if typing {
            if ctx.input(|i| i.key_pressed(Key::Escape)) && self.page == Page::Vpns {
                self.filter.clear();
                ctx.memory_mut(|m| m.surrender_focus(Id::new(FILTER_ID)));
            }
            return;
        }
        let plain = |k: Key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if let Some(t) = self.g_prefix {
            if t.elapsed() < Duration::from_millis(1200) {
                for (k, p) in [
                    (Key::H, Page::Home),
                    (Key::V, Page::Vpns),
                    (Key::T, Page::Teaming),
                    (Key::D, Page::Diagnostics),
                    (Key::S, Page::Settings),
                ] {
                    if plain(k) {
                        self.g_prefix = None;
                        return self.go(p);
                    }
                }
            } else {
                self.g_prefix = None;
            }
        }
        if plain(Key::G) {
            self.g_prefix = Some(Instant::now());
            return;
        }
        if ctx.input_mut(|i| {
            i.consume_key(Modifiers::SHIFT, Key::Questionmark)
                || i.consume_key(Modifiers::NONE, Key::Questionmark)
        }) {
            self.sheet = true;
            return;
        }
        if plain(Key::R) {
            #[cfg(windows)]
            if matches!(self.page, Page::Teaming | Page::Adapters) {
                return self.exec(ctx, v, Cmd::Refresh);
            }
            if self.page == Page::Ipmi {
                return self.ipmi.refresh(&self.m);
            }
            if self.page == Page::Switches {
                return self.switches.refresh(&mut self.teleport);
            }
            if self.page == Page::Tailscale {
                return self.m.refresh_tailscale(true);
            }
            if self.page == Page::Teleport {
                return self.teleport.refresh();
            }
            if self.page == Page::Destination {
                return self.destination.run(&self.m);
            }
            return self.exec(ctx, v, Cmd::RunChecks);
        }
        if plain(Key::Escape) {
            match &self.page {
                Page::Vpn(_) | Page::Teleport => self.go(Page::Vpns),
                Page::Destination | Page::InterSite => self.go(Page::Diagnostics),
                Page::Vpns => self.filter.clear(),
                #[cfg(not(windows))]
                Page::Teaming => {
                    self.teaming.close_vlans();
                }
                _ => {}
            }
            return;
        }
        if plain(Key::Slash) && matches!(self.page, Page::Vpns | Page::Vpn(_)) {
            self.go(Page::Vpns);
            ctx.memory_mut(|m| m.request_focus(Id::new(FILTER_ID)));
            return;
        }
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        match &self.page {
            Page::Vpns => {
                if !ctx.input(|i| {
                    i.events
                        .iter()
                        .any(|event| matches!(event, egui::Event::Key { pressed: true, .. }))
                }) {
                    return;
                }
                let list = self.visible_sites(v);
                let next = plain(Key::ArrowDown) || plain(Key::J);
                let prev = plain(Key::ArrowUp) || plain(Key::K);
                if next || prev {
                    self.cursor =
                        widgets::move_selection(&list, self.cursor.as_deref(), next, |s| &s.uuid);
                }
                if let Some(uuid) = self
                    .cursor
                    .clone()
                    .filter(|id| list.iter().any(|s| &s.uuid == id))
                {
                    if plain(Key::Enter) {
                        self.go(Page::Vpn(uuid));
                    } else if plain(Key::Space) || consume(shortcut(cmd, Key::Enter)) {
                        self.toggle_vpn(v, &uuid);
                    }
                }
            }
            Page::Vpn(u) => {
                let u = u.clone();
                if plain(Key::Space) || consume(shortcut(cmd, Key::Enter)) {
                    self.toggle_vpn(v, &u);
                }
            }
            _ => {}
        }
    }

    fn visible_sites<'a>(&self, v: &'a View) -> Vec<&'a Site> {
        let mut list: Vec<_> = v
            .sites
            .iter()
            .filter(|s| self.filter.is_empty() || palette::score(&self.filter, &s.name).is_some())
            .collect();
        list.sort_by_key(|s| !s.active);
        list
    }

    fn sidebar(&mut self, ui: &mut Ui, v: &View) {
        let ctx = ui.ctx().clone();
        ui.spacing_mut().item_spacing.y = 1.;
        ui.horizontal(|ui| {
            ui.add_space(6.);
            let (r, _) = ui.allocate_exact_size(vec2(22., 22.), Sense::hover());
            logo(ui, r);
            ui.add_space(2.);
            label(ui, text("Waypoint", 14., Weight::Semibold, TEXT));
            pill(
                ui,
                concat!("v", env!("CARGO_PKG_VERSION")),
                ACCENT_TEXT,
                false,
            )
            .on_hover_text("Open Settings to check the running file and startup command.");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let resp = Button::ghost("")
                    .icon(Icon::Search)
                    .size(Size::Small)
                    .tooltip("Search and commands (Ctrl K)")
                    .show(ui);
                if resp.clicked() {
                    self.palette = Some(PaletteState {
                        query: String::new(),
                        selected: None,
                        focus: true,
                    });
                }
            });
        });
        ui.add_space(10.);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::click());
        {
            let p = ui.painter();
            p.rect_filled(r, R_MD, if resp.hovered() { white(9) } else { white(5) });
            p.rect_stroke(
                r,
                R_MD,
                Stroke::new(1.0_f32, BORDER_SUBTLE),
                StrokeKind::Inside,
            );
            widgets::icon(
                ui,
                Rect::from_min_size(pos2(r.left() + 9., r.center().y - 7.), vec2(14., 14.)),
                Icon::Search,
                TEXT_3,
            );
            p.text(
                pos2(r.left() + 30., r.center().y),
                Align2::LEFT_CENTER,
                "Search…",
                font(13., Weight::Regular),
                TEXT_3,
            );
            let g = p.layout_no_wrap("Ctrl K".into(), font(11., Weight::Medium), TEXT_2);
            let kr = Rect::from_min_size(
                pos2(r.right() - g.size().x - 16., r.center().y - 9.),
                vec2(g.size().x + 10., 18.),
            );
            p.rect_filled(kr, R_SM, white(8));
            p.rect_stroke(kr, R_SM, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
            p.galley(kr.center() - g.size() / 2., g, TEXT_2);
        }
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Search or run a command")
        });
        if resp.clicked() {
            self.palette = Some(PaletteState {
                query: String::new(),
                selected: None,
                focus: true,
            });
        }
        ui.add_space(12.);
        let active_count = v.active().count();
        let count = active_count.to_string();
        let team_count = if cfg!(windows) {
            #[cfg(windows)]
            {
                self.win_teams.summary()
            }
            #[cfg(not(windows))]
            {
                None
            }
        } else {
            self.teaming.summary().map(|(n, c)| (n.to_string(), c))
        };
        let nav = [
            (Icon::Home, "Home", Page::Home, None),
            (
                Icon::Shield,
                "VPNs",
                Page::Vpns,
                (active_count > 0).then_some((count.as_str(), SUCCESS)),
            ),
            (
                Icon::Account,
                "Tailscale",
                Page::Tailscale,
                (v.tailscale.connected() || self.tailnets.connected() > 0)
                    .then_some(("On", SUCCESS)),
            ),
            (
                Icon::Globe,
                "UniFi Teleport",
                Page::Teleport,
                self.teleport.summary(),
            ),
            (
                Icon::Team,
                "Teaming & VLANs",
                Page::Teaming,
                team_count.as_ref().map(|(n, c)| (n.as_str(), *c)),
            ),
            #[cfg(windows)]
            (Icon::Ethernet, "Adapters", Page::Adapters, None),
            (
                Icon::Ethernet,
                "Switches",
                Page::Switches,
                self.switches.summary(),
            ),
            (Icon::Server, "IPMI", Page::Ipmi, self.ipmi.badge()),
            (Icon::Wifi, "Wi-Fi", Page::Wifi, None),
            (Icon::Pulse, "Monitoring", Page::History, None),
            (Icon::Pulse, "Diagnostics", Page::Diagnostics, None),
        ];
        ScrollArea::vertical()
            .id_salt("navigation")
            .max_height((ui.available_height() - 48.).max(90.))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (icon, title, page, trailing) in nav {
                    let selected = self.page == page
                        || (page == Page::Diagnostics
                            && matches!(self.page, Page::Destination | Page::InterSite))
                        || (page == Page::Vpns && matches!(self.page, Page::Vpn(_)));
                    if nav_row(ui, Some(icon), title, selected, trailing, None)
                        .response
                        .clicked()
                    {
                        self.go(page);
                    }
                }
                #[cfg(windows)]
                self.windows_shortcuts(ui, v);
                if !cfg!(windows) {
                    widgets::sidebar_heading(ui, "Saved VPNs", None);
                    let list_h = (ui.available_height() - 110.).max(60.);
                    ScrollArea::vertical()
                        .id_salt("side-vpns")
                        .max_height(list_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 1.;
                            match &v.inventory {
                                Inventory::Loading if v.sites.is_empty() => {
                                    ui.horizontal(|ui| {
                                        ui.add_space(8.);
                                        label(ui, text("Loading…", 12., Weight::Regular, TEXT_3));
                                    });
                                }
                                Inventory::Failed(e) => {
                                    ui.horizontal(|ui| {
                                        ui.add_space(8.);
                                        label(
                                            ui,
                                            text(
                                                "NetworkManager unavailable",
                                                12.,
                                                Weight::Regular,
                                                TEXT_3,
                                            ),
                                        )
                                        .on_hover_text(e.message());
                                    });
                                }
                                _ if v.sites.is_empty() => {
                                    ui.horizontal(|ui| {
                                        ui.add_space(8.);
                                        label(
                                            ui,
                                            text("No saved VPNs", 12., Weight::Regular, TEXT_3),
                                        );
                                    });
                                }
                                _ => {}
                            }
                            for s in &v.sites {
                                let selected = self.page == Page::Vpn(s.uuid.clone());
                                let busy = v.busy.contains(&s.uuid);
                                let row = nav_row(
                                    ui,
                                    None,
                                    &s.name,
                                    selected,
                                    busy.then_some(("…", TEXT_3)),
                                    Some(if s.active {
                                        SUCCESS
                                    } else if v.failures.contains_key(&s.uuid) {
                                        DANGER
                                    } else {
                                        white(40)
                                    }),
                                );
                                if row.response.clicked() {
                                    self.go(Page::Vpn(s.uuid.clone()));
                                }
                            }
                        });
                    if let Inventory::Stale(_) = &v.inventory {
                        ui.horizontal(|ui| {
                            ui.add_space(8.);
                            widgets::icon(
                                ui,
                                Rect::from_min_size(ui.cursor().min + vec2(0., 2.), vec2(12., 12.)),
                                Icon::Alert,
                                WARNING,
                            );
                            ui.add_space(16.);
                            label(
                                ui,
                                text("List may be out of date", 11., Weight::Regular, WARNING),
                            );
                        });
                    }
                    if !matches!(v.inventory, Inventory::Failed(_))
                        && nav_row(ui, Some(Icon::Plus), "Add VPN", false, None, None)
                            .response
                            .clicked()
                    {
                        self.exec(&ctx, v, Cmd::AddVpn);
                    }
                }
            });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 1.;
            if nav_row(
                ui,
                Some(Icon::Gear),
                "Settings",
                self.page == Page::Settings,
                self.updates.badge(),
                None,
            )
            .response
            .clicked()
            {
                self.go(Page::Settings);
            }
            #[cfg(feature = "dev-vault")]
            if self.vault.is_some()
                && nav_row(
                    ui,
                    Some(Icon::Vault),
                    "Vault sandbox",
                    self.page == Page::Vault,
                    Some(("Dev", TEXT_3)),
                    None,
                )
                .response
                .clicked()
            {
                self.go(Page::Vault);
            }
        });
    }

    fn breadcrumb(&self, v: &View) -> Vec<String> {
        match &self.page {
            Page::Home => vec!["Home".into()],
            Page::Vpns => vec!["VPNs".into()],
            Page::Tailscale => vec!["Tailscale".into()],
            Page::Teleport => vec!["VPNs".into(), "UniFi Teleport".into()],
            Page::Teaming => vec!["Teaming & VLANs".into()],
            #[cfg(windows)]
            Page::Adapters => vec!["Adapters".into()],
            Page::Switches => vec!["Switches".into()],
            Page::Ipmi => vec!["IPMI".into()],
            Page::Vpn(u) => vec![
                "VPNs".into(),
                v.site(u)
                    .map_or_else(|| "Unavailable".into(), |s| s.name.clone()),
            ],
            Page::Wifi => vec!["Wi-Fi".into()],
            Page::History => vec!["Monitoring".into()],
            Page::Diagnostics => vec!["Diagnostics".into()],
            Page::Destination => vec!["Diagnostics".into(), "Destination".into()],
            Page::InterSite => vec!["Diagnostics".into(), "Inter-site".into()],
            Page::Settings => vec!["Settings".into()],
            #[cfg(feature = "dev-vault")]
            Page::Vault => vec!["Developer".into(), "Vault sandbox".into()],
        }
    }

    fn topbar(&mut self, ui: &mut Ui, v: &View) {
        let ctx = ui.ctx().clone();
        let bar_rect = ui.max_rect();
        if cfg!(windows) {
            let drag = ui.interact(
                bar_rect,
                ui.id().with("titlebar-drag"),
                Sense::click_and_drag(),
            );
            if drag.double_clicked() {
                let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_max));
            } else if drag.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
        }
        ui.horizontal_centered(|ui| {
            ui.add_space(20.);
            let crumbs = self.breadcrumb(v);
            let last = crumbs.len() - 1;
            for (i, c) in crumbs.iter().enumerate() {
                if i == last {
                    let width = (ui.available_width() - 157.).max(80.);
                    ui.scope(|ui| {
                        ui.set_max_width(width);
                        label(ui, text(c, 15., Weight::Semibold, TEXT)).on_hover_text(c);
                    });
                } else {
                    let r = ui.add(
                        egui::Label::new(text(c, 13., Weight::Regular, TEXT_3))
                            .sense(Sense::click())
                            .selectable(false),
                    );
                    if r.clicked() && c == "Diagnostics" {
                        self.go(Page::Diagnostics);
                    }
                    if r.clicked() && c == "VPNs" {
                        self.go(Page::Vpns);
                    }
                    label(ui, text("/", 13., Weight::Regular, TEXT_DISABLED));
                }
            }
            if self.page == Page::Tailscale {
                ui.add_space(12.);
                let compact = ui.available_width() < 520.;
                widgets::segmented(
                    ui,
                    &mut self.tailnets.parallel,
                    &[
                        (false, "System client"),
                        (
                            true,
                            if compact {
                                "Parallel"
                            } else {
                                "Simultaneous accounts"
                            },
                        ),
                    ],
                );
                if self.tailnets.parallel && !self.tailnets.add_form_open() {
                    ui.add_space(12.);
                    if Button::primary("Add account")
                        .icon(Icon::Plus)
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                    {
                        self.tailnets.adding = true;
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                #[cfg(windows)]
                {
                    let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    let win_btn = |ui: &mut Ui, glyph: &str, hover_bg: Color32, tip: &str| {
                        let (r, resp) = ui.allocate_exact_size(vec2(42., TOPBAR_H), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(r, 0, hover_bg);
                        }
                        let fg = if resp.hovered() { TEXT } else { TEXT_2 };
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            glyph,
                            font(12., Weight::Regular),
                            fg,
                        );
                        resp.on_hover_text(tip).clicked()
                    };
                    if win_btn(ui, "×", DANGER, "Close") {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    if win_btn(
                        ui,
                        if is_max { "❐" } else { "□" },
                        HOVER,
                        if is_max { "Restore" } else { "Maximize" },
                    ) {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_max));
                    }
                    if win_btn(ui, "—", HOVER, "Minimize") {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                    ui.add_space(4.);
                }
                #[cfg(not(windows))]
                ui.add_space(12.);
                match self.page.clone() {
                    Page::Home | Page::Diagnostics => {
                        if Button::new("Run checks")
                            .icon(Icon::Refresh)
                            .size(Size::Small)
                            .busy(v.checking)
                            .shortcut("R")
                            .show(ui)
                            .clicked()
                        {
                            self.exec(&ctx, v, Cmd::RunChecks);
                        }
                        if self.page == Page::Home {
                            for (name, icon, cmd) in [
                                ("VLANs & LACP", Icon::Team, Cmd::SwitchVlans),
                                ("UniFi port map", Icon::Ethernet, Cmd::UniFi),
                                ("UniFi Teleport", Icon::Globe, Cmd::Teleport),
                            ] {
                                if ui.available_width() < 146. {
                                    break;
                                }
                                if Button::new(name)
                                    .icon(icon)
                                    .size(Size::Small)
                                    .show(ui)
                                    .clicked()
                                {
                                    self.exec(&ctx, v, cmd);
                                }
                            }
                        }
                    }
                    Page::Switches => {
                        self.switches.refresh_button(ui, &mut self.teleport);
                        if self.teleport.directory().is_none()
                            && Button::new("Sign in to UniFi")
                                .size(Size::Small)
                                .icon(Icon::Account)
                                .show(ui)
                                .clicked()
                        {
                            self.teleport.open_directory();
                            self.go(Page::Teleport);
                        }
                    }
                    Page::Teleport => self.teleport.refresh_button(ui),
                    Page::Ipmi => self.ipmi.refresh_button(ui, &self.m),
                    Page::Tailscale if self.tailnets.parallel => {}
                    Page::Tailscale => {
                        if Button::new("Refresh")
                            .icon(Icon::Refresh)
                            .size(Size::Small)
                            .busy(v.tailscale.refreshing)
                            .enabled(!v.tailscale.switching)
                            .show(ui)
                            .clicked()
                        {
                            self.m.refresh_tailscale(true);
                        }
                    }
                    #[cfg(windows)]
                    Page::Teaming => self.win_teams.refresh_button(ui),
                    #[cfg(not(windows))]
                    Page::Teaming => self.teaming.actions(ui),
                    #[cfg(windows)]
                    Page::Adapters => {
                        if Button::new("Refresh")
                            .icon(Icon::Refresh)
                            .size(Size::Small)
                            .show(ui)
                            .clicked()
                        {
                            self.adapters.refresh();
                        }
                    }
                    Page::Vpns if !cfg!(windows) => {
                        let ready = !matches!(v.inventory, Inventory::Failed(_));
                        if Button::new("Import")
                            .icon(Icon::Import)
                            .size(Size::Small)
                            .enabled(ready)
                            .show(ui)
                            .clicked()
                        {
                            self.exec(&ctx, v, Cmd::Import);
                        }
                        if Button::new("Add VPN")
                            .icon(Icon::Plus)
                            .size(Size::Small)
                            .enabled(ready)
                            .show(ui)
                            .clicked()
                        {
                            self.exec(&ctx, v, Cmd::AddVpn);
                        }
                    }
                    Page::Vpn(u) => {
                        if let Some(s) = v.site(&u) {
                            let busy = v.busy.contains(&u);
                            let b = if s.active {
                                Button::new("Disconnect").icon(Icon::Power)
                            } else {
                                Button::primary("Connect").icon(Icon::Power)
                            };
                            if b.size(Size::Small)
                                .busy(busy)
                                .shortcut("Space")
                                .show(ui)
                                .clicked()
                            {
                                self.toggle_vpn(v, &u);
                            }
                            if !s.active
                                && v.active().any(|a| a.uuid != u)
                                && Button::new("Switch to this VPN")
                                    .size(Size::Small)
                                    .enabled(!busy)
                                    .tooltip("Disconnect other VPNs, then connect this one")
                                    .show(ui)
                                    .clicked()
                            {
                                self.m.op(Op::Switch(u.clone()));
                            }
                        }
                    }
                    _ => {}
                }
            });
        });
    }

    fn statusbar(&mut self, ui: &mut Ui, v: &View) {
        let ctx = ui.ctx().clone();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            ui.add_space(16.);
            let c = verdict_color(v.verdict.as_ref());
            let (r, _) = ui.allocate_exact_size(vec2(8., 8.), Sense::hover());
            ui.painter().circle_filled(r.center(), 3.5, c);
            label(
                ui,
                text(
                    format!(
                        "Internet {}",
                        verdict_text(v.verdict.as_ref()).to_lowercase()
                    ),
                    12.,
                    Weight::Medium,
                    TEXT_2,
                ),
            );
            if self.page == Page::Tailscale && self.tailnets.parallel {
                let count = self.tailnets.connected();
                label(ui, text("·", 12., Weight::Regular, TEXT_3));
                label(
                    ui,
                    text(
                        format!(
                            "{count} {} connected",
                            if count == 1 { "account" } else { "accounts" }
                        ),
                        12.,
                        Weight::Medium,
                        if count > 0 { SUCCESS } else { TEXT_2 },
                    ),
                );
            }
            if !v.link.device.is_empty() && ui.available_width() > 350. {
                label(ui, text("·", 12., Weight::Regular, TEXT_3));
                label(ui, mono_text(&v.link.device, 11.5, TEXT_3)).on_hover_text(&v.link.device);
            }
            if ui.available_width() > 270.
                && let Some(c) = &v.checks
            {
                label(ui, text("·", 12., Weight::Regular, TEXT_3));
                label(
                    ui,
                    text(
                        if v.checking {
                            "Checking…".to_owned()
                        } else {
                            format!("Checked {}", format_ago(c.at.elapsed()))
                        },
                        12.,
                        Weight::Regular,
                        TEXT_3,
                    ),
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.);
                let r = Button::ghost("Shortcuts")
                    .size(Size::Small)
                    .shortcut("?")
                    .show(ui);
                if r.clicked() {
                    self.exec(&ctx, v, Cmd::Shortcuts);
                }
            });
        });
        // Background workers wake us immediately on changes. Only refresh
        // relative timestamps periodically when the page is otherwise idle.
        ctx.request_repaint_after(Duration::from_secs(
            if matches!(
                self.page,
                Page::Diagnostics
                    | Page::Destination
                    | Page::InterSite
                    | Page::Tailscale
                    | Page::Teleport
                    | Page::Switches
                    | Page::Ipmi
                    | Page::Teaming
                    | Page::Vpn(_)
            ) {
                1
            } else {
                30
            },
        ));
    }

    fn page(&mut self, ui: &mut Ui, v: &View) {
        match self.page.clone() {
            Page::Home => self.home(ui, v),
            #[cfg(windows)]
            Page::Vpns => self.windows_vpns(ui, v),
            #[cfg(not(windows))]
            Page::Vpns => self.vpns(ui, v),
            Page::Tailscale => self.accounts(ui, v),
            Page::Teleport => {
                if let Some(adapter) = self.teleport.show(
                    ui,
                    &self.m,
                    !self.destination.busy(),
                    !v.changing && !self.overlay_open(v),
                ) {
                    self.destination.for_tunnel(adapter);
                    self.go(Page::Destination);
                } else if let Some(site) = self.teleport.switch_request() {
                    self.switches.open_inventory(site);
                    self.go(Page::Switches);
                }
            }
            Page::Vpn(u) => self.vpn(ui, v, &u),
            #[cfg(windows)]
            Page::Adapters => self.windows_adapters(ui, v),
            Page::Teaming => {
                if cfg!(windows) {
                    #[cfg(windows)]
                    self.win_teams
                        .show(ui, &self.m, !v.changing && !self.overlay_open(v));
                } else {
                    self.teaming.show(ui, &self.m, self.switches.cables());
                }
            }
            Page::Switches => {
                if self.switches.show(
                    ui,
                    &self.m,
                    !v.changing && !self.overlay_open(v),
                    self.teleport.directory(),
                ) {
                    self.teleport.open_directory();
                    self.go(Page::Teleport);
                }
            }
            Page::Ipmi => self
                .ipmi
                .show(ui, &self.m, !v.changing && !self.overlay_open(v)),
            Page::Diagnostics | Page::Destination | Page::InterSite => {
                self.diagnostics_tabs(ui);
                match self.page {
                    Page::Destination => self.destination(ui, v),
                    Page::InterSite => {
                        let enabled = !v.changing && !self.overlay_open(v);
                        self.intersite.show(ui, &self.m, enabled);
                    }
                    _ => self.diagnostics(ui, v),
                }
            }
            Page::Wifi => self.wifi.show(ui, &v.link, v.checks.as_ref()),
            Page::History => self.history.show(ui),
            Page::Settings => self.settings(ui, v),
            #[cfg(feature = "dev-vault")]
            Page::Vault => {
                if let Some(vault) = &mut self.vault {
                    vault.show(ui, &self.m);
                }
            }
        }
    }

    fn today() -> u64 {
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            / 86400
    }

    fn home(&mut self, ui: &mut Ui, v: &View) {
        if v.settings.review_day != 0 && v.settings.review_day <= Self::today() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(WARNING, "Saved credential review due");
                if ui.button("Review reminder").clicked() {
                    self.go(Page::Settings);
                }
            });
        }
        let ctx = ui.ctx().clone();
        if self.start_at_login == config::Login::Different {
            ui.horizontal_wrapped(|ui| {
                label(
                    ui,
                    text(
                        "A different Waypoint startup command is saved.",
                        13.,
                        Weight::Medium,
                        WARNING,
                    ),
                );
                if Button::new("Review startup")
                    .size(Size::Small)
                    .show(ui)
                    .clicked()
                {
                    self.go(Page::Settings);
                }
            });
            ui.add_space(10.);
        }
        let (title, color, icon, reason) = match &v.verdict {
            Some(Verdict::Online) => (
                "You're online".to_owned(),
                SUCCESS,
                Icon::Check,
                online_line(v),
            ),
            Some(Verdict::Degraded(why)) => (
                "Connection degraded".to_owned(),
                WARNING,
                Icon::Alert,
                why.clone(),
            ),
            Some(Verdict::Offline(why)) => (
                "You're offline".to_owned(),
                DANGER,
                Icon::Alert,
                why.clone(),
            ),
            None => (
                "Checking your connection…".to_owned(),
                TEXT_3,
                Icon::Pulse,
                "Testing gateway, resolver and internet reachability.".to_owned(),
            ),
        };
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(40., 40.), Sense::hover());
                ui.painter().rect_filled(r, R_LG, tint(color, 34));
                ui.painter().rect_stroke(
                    r,
                    R_LG,
                    Stroke::new(1.0_f32, tint(color, 70)),
                    StrokeKind::Inside,
                );
                if v.verdict.is_none() {
                    widgets::spinner(ui, r.center(), 8., color);
                } else {
                    widgets::icon_at(ui, r.center(), icon, 18., color);
                }
                ui.add_space(6.);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    label(ui, text(&title, 20., Weight::Semibold, TEXT));
                    description(ui, &reason);
                });
            });
            ui.add_space(14.);
            widgets::divider(ui);
            ui.add_space(12.);
            let c = v.checks.as_ref();
            let ip = match c.and_then(|c| c.public_ip.as_ref()) {
                _ if !v.settings.public_ip => "Off".into(),
                Some(Probe::Ok(ip)) => ip.clone(),
                Some(Probe::Failed(_)) => "Unavailable".into(),
                None => "—".into(),
            };
            let cells = [
                (
                    "Internet",
                    c.map_or("—".into(), |c| probe_ms(&c.internet_ms)),
                    probe_color(c.map(|c| &c.internet_ms)),
                ),
                (
                    "Gateway",
                    c.map_or("—".into(), |c| ping_text(&c.gateway)),
                    probe_color_ping(c.map(|c| &c.gateway)),
                ),
                (
                    "Resolver",
                    c.map_or("—".into(), |c| probe_ms(&c.dns_ms)),
                    probe_color(c.map(|c| &c.dns_ms)),
                ),
                ("Public IP", ip, TEXT),
            ];
            let n = if ui.available_width() < 680. { 2 } else { 4 };
            for row in cells.chunks(n) {
                ui.columns(n, |cols| {
                    for (col, (caption, value, color)) in cols.iter_mut().zip(row) {
                        label(col, text(*caption, 12., Weight::Regular, TEXT_3));
                        col.add(egui::Label::new(mono_text(value, 13., *color)).wrap());
                    }
                });
            }
        });
        let link = &v.link;
        if !link.device.is_empty()
            || link.wifi.is_some()
            || link.address4.is_some()
            || link.address6.is_some()
            || link.route6.is_some()
            || link.gateway4.is_some()
            || link.speed_mbps.is_some()
        {
            ui.add_space(12.);
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let (icon, name) = match (&v.link.kind, &v.link.wifi) {
                        (LinkKind::Wifi, Some(w)) => (Icon::Wifi, w.ssid.clone()),
                        (LinkKind::Wifi, None) => (Icon::Wifi, "Wi-Fi".into()),
                        (LinkKind::Ethernet, _) => (Icon::Ethernet, "Ethernet".into()),
                        _ if v.link.device.is_empty() => (Icon::Globe, "Network details".into()),
                        _ => (Icon::Globe, v.link.device.clone()),
                    };
                    let (r, _) = ui.allocate_exact_size(vec2(16., 20.), Sense::hover());
                    widgets::icon_at(ui, r.center(), icon, 16., TEXT_2);
                    label(ui, text(&name, 14., Weight::Semibold, TEXT));
                    if !v.link.device.is_empty() && name != v.link.device {
                        label(ui, mono_text(&v.link.device, 12., TEXT_3));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(sig) = v.link.wifi.as_ref().and_then(|w| w.signal_pct) {
                            signal_bars(ui, sig);
                        }
                    });
                });
                ui.add_space(10.);
                let l = &v.link;
                let mut rows: Vec<(&str, String)> = vec![
                    ("IPv4", l.address4.clone().unwrap_or_else(|| "—".into())),
                    (
                        "Gateway",
                        l.gateway4.map_or_else(|| "—".into(), |g| g.to_string()),
                    ),
                ];
                if let Some(a6) = &l.address6 {
                    rows.push(("IPv6", a6.clone()));
                }
                if let Some(route) = &l.route6 {
                    if route.device != l.device {
                        rows.push(("IPv6 adapter", route.device.clone()));
                    }
                    if let Some(gateway) = route.gateway {
                        rows.push(("IPv6 gateway", gateway.to_string()));
                    }
                }
                if let Some(w) = &l.wifi {
                    rows.push((
                        "Band",
                        match (w.band, w.channel) {
                            (Some(b), Some(c)) => format!("{b} · Channel {c}"),
                            (Some(b), None) => b.into(),
                            (None, Some(c)) => format!("Channel {c}"),
                            _ => "—".into(),
                        },
                    ));
                    rows.push((
                        "Signal",
                        match (w.signal_pct, w.dbm) {
                            (Some(p), Some(d)) => format!("{p}% · {d} dBm"),
                            (Some(p), None) => format!("{p}%"),
                            (None, Some(d)) => format!("{d} dBm"),
                            _ => "—".into(),
                        },
                    ));
                    if let Some(rate) = w.rate_mbps {
                        rows.push(("Link rate", format!("{rate} Mbps")));
                    }
                    if !w.security.is_empty() {
                        rows.push(("Security", w.security.clone()));
                    }
                }
                if let Some(sp) = l.speed_mbps {
                    rows.push((
                        "Link speed",
                        if sp >= 1000 {
                            format!("{} Gbps", sp as f32 / 1000.)
                        } else {
                            format!("{sp} Mbps")
                        },
                    ));
                }
                grid(ui, &rows);
            });
        }
        ui.add_space(12.);
        card(ui, |ui| self.throughput(ui, v, None));
        ui.add_space(12.);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                label(ui, text("VPN", 14., Weight::Semibold, TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if Button::ghost("All VPNs")
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                    {
                        self.go(Page::Vpns);
                    }
                });
            });
            ui.add_space(6.);
            let parallel_rows = self.tailnets.connected_summaries();
            if cfg!(windows) {
                let sys_account = v.tailscale.current().and_then(|s| {
                    s.selected()
                        .map(|a| (a.name().to_owned(), s.connection.label()))
                });
                let mut shown = false;
                if let Some((name, state)) = sys_account {
                    shown = true;
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(10., 18.), Sense::hover());
                        ui.painter().circle_filled(
                            r.center(),
                            3.5,
                            if v.tailscale.connected() {
                                SUCCESS
                            } else {
                                TEXT_3
                            },
                        );
                        label(
                            ui,
                            text(format!("Tailscale · {name}"), 13., Weight::Medium, TEXT),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            label(
                                ui,
                                text(
                                    state,
                                    12.,
                                    Weight::Regular,
                                    if v.tailscale.connected() {
                                        SUCCESS
                                    } else {
                                        TEXT_2
                                    },
                                ),
                            );
                        });
                    });
                }
                let mut open_id = None;
                for (id, name, detail, color) in parallel_rows {
                    if shown {
                        widgets::divider(ui);
                    }
                    shown = true;
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(10., 18.), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.5, color);
                        label(ui, text(&name, 13., Weight::Medium, TEXT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if Button::ghost("Open").size(Size::Small).show(ui).clicked() {
                                open_id = Some(id.clone());
                            }
                            label(ui, text(&detail, 12., Weight::Regular, color));
                        });
                    });
                }
                if let Some(id) = open_id {
                    self.tailnets.parallel = true;
                    self.tailnets.open_profile(&id);
                    self.go(Page::Tailscale);
                }
                if !shown {
                    description(
                        ui,
                        "Open VPNs for Windows connections and Tailscale accounts.",
                    );
                }
                return;
            }
            let active: Vec<Site> = v.active().cloned().collect();
            if active.is_empty() {
                match &v.inventory {
                    Inventory::Failed(e) => {
                        label(ui, text(e.message(), 13., Weight::Regular, TEXT_2));
                    }
                    _ if v.sites.is_empty() => {
                        label(ui, text("No saved VPNs yet.", 13., Weight::Regular, TEXT_2));
                        ui.add_space(6.);
                        ui.horizontal(|ui| {
                            if Button::new("Add VPN").icon(Icon::Plus).show(ui).clicked() {
                                self.exec(&ctx, v, Cmd::AddVpn);
                            }
                            if Button::new("Import WireGuard file")
                                .icon(Icon::Import)
                                .show(ui)
                                .clicked()
                            {
                                self.exec(&ctx, v, Cmd::Import);
                            }
                        });
                    }
                    _ => {
                        label(
                            ui,
                            text("Not connected to a VPN.", 13., Weight::Regular, TEXT_2),
                        );
                        ui.add_space(4.);
                        for s in v.sites.iter().take(3) {
                            self.site_row(ui, v, s);
                        }
                    }
                }
            } else {
                for s in &active {
                    self.site_row(ui, v, s);
                }
            }
            if !parallel_rows.is_empty() {
                ui.add_space(6.);
                let mut open_id = None;
                for (id, name, detail, color) in parallel_rows {
                    widgets::divider(ui);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(10., 18.), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.5, color);
                        label(ui, text(&name, 13., Weight::Medium, TEXT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if Button::ghost("Open").size(Size::Small).show(ui).clicked() {
                                open_id = Some(id.clone());
                            }
                            label(ui, text(&detail, 12., Weight::Regular, color));
                        });
                    });
                }
                if let Some(id) = open_id {
                    self.tailnets.parallel = true;
                    self.tailnets.open_profile(&id);
                    self.go(Page::Tailscale);
                }
            }
        });
    }

    fn site_row(&mut self, ui: &mut Ui, v: &View, s: &Site) {
        let busy = v.busy.contains(&s.uuid);
        let width = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 40.), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(rect, R_MD, HOVER);
        }
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(rect.shrink2(vec2(10., 0.)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        let (d, _) = child.allocate_exact_size(vec2(10., 10.), Sense::hover());
        child
            .painter()
            .circle_filled(d.center(), 3.5, if s.active { SUCCESS } else { white(40) });
        label(&mut child, text(&s.name, 13., Weight::Medium, TEXT));
        label(
            &mut child,
            text(kind_name(s.kind), 12., Weight::Regular, TEXT_3),
        );
        failure_note(&mut child, v, s);
        if let Some(t) = v.since.get(&s.uuid) {
            label(
                &mut child,
                text(
                    format!("· connected {}", format_ago(t.elapsed())),
                    12.,
                    Weight::Regular,
                    TEXT_3,
                ),
            );
        }
        child.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let b = if s.active {
                Button::new("Disconnect")
            } else {
                Button::new("Connect")
            };
            if b.size(Size::Small)
                .busy(busy)
                .min_width(92.)
                .show(ui)
                .clicked()
            {
                self.toggle_vpn(v, &s.uuid);
            }
        });
        if resp.clicked() {
            self.go(Page::Vpn(s.uuid.clone()));
        }
    }

    #[cfg(not(windows))]
    fn vpns(&mut self, ui: &mut Ui, v: &View) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.set_max_width(320.);
            widgets::search_field(
                ui,
                &mut self.filter,
                "Filter VPNs",
                Some("/"),
                Id::new(FILTER_ID),
            );
        });
        ui.add_space(12.);
        if let Inventory::Stale(e) = &v.inventory {
            banner(
                ui,
                WARNING,
                &format!("Showing the last known list. {}", e.message()),
            );
            ui.add_space(8.);
        }
        let list = self.visible_sites(v);
        if self
            .cursor
            .as_ref()
            .is_some_and(|id| !list.iter().any(|s| &s.uuid == id))
        {
            self.cursor = None;
        }
        if list.is_empty() {
            card(ui, |ui| {
                widgets::align_center(ui, |ui| {
                    ui.add_space(16.);
                    let (title, body) = match &v.inventory {
                        Inventory::Loading => ("Loading VPNs…", "Reading NetworkManager profiles."),
                        Inventory::Failed(_) => (
                            "NetworkManager unavailable",
                            "Waypoint lists VPNs from NetworkManager. Network checks still work.",
                        ),
                        _ if !self.filter.is_empty() => (
                            "No matches",
                            "Try a different name, or press Esc to clear the filter.",
                        ),
                        _ => (
                            "No saved VPNs",
                            "Add a VPN in NetworkManager, or import a WireGuard configuration.",
                        ),
                    };
                    label(ui, text(title, 15., Weight::Semibold, TEXT));
                    label(ui, text(body, 13., Weight::Regular, TEXT_2));
                    if let Inventory::Failed(e) = &v.inventory {
                        label(ui, mono_text(e.message(), 12., TEXT_3));
                    }
                    ui.add_space(8.);
                    if matches!(v.inventory, Inventory::Failed(_)) {
                        if Button::new("Try again")
                            .icon(Icon::Refresh)
                            .show(ui)
                            .clicked()
                        {
                            self.m.refresh();
                        }
                    } else if self.filter.is_empty() && !matches!(v.inventory, Inventory::Loading) {
                        ui.horizontal(|ui| {
                            let w = 280.;
                            ui.add_space(((ui.available_width() - w) / 2.).max(0.));
                            if Button::primary("Add VPN")
                                .icon(Icon::Plus)
                                .show(ui)
                                .clicked()
                            {
                                self.exec(&ctx, v, Cmd::AddVpn);
                            }
                            if Button::new("Import .conf")
                                .icon(Icon::Import)
                                .show(ui)
                                .clicked()
                            {
                                self.exec(&ctx, v, Cmd::Import);
                            }
                        });
                    }
                    ui.add_space(16.);
                });
            });
            return;
        }
        let active_n = list.iter().filter(|s| s.active).count();
        for (group, range) in [("Active", 0..active_n), ("Saved", active_n..list.len())] {
            if range.is_empty() {
                continue;
            }
            label(
                ui,
                text(
                    format!("{group}  {}", range.len()),
                    12.,
                    Weight::Medium,
                    TEXT_3,
                ),
            );
            ui.add_space(4.);
            Frame::new()
                .fill(RAISED)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(R_LG)
                .inner_margin(Margin::same(4))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.;
                    for i in range {
                        let s = list[i];
                        let focused = self.cursor.as_ref() == Some(&s.uuid);
                        let busy = v.busy.contains(&s.uuid);
                        let width = ui.available_width();
                        let (rect, resp) = ui.allocate_exact_size(vec2(width, 44.), Sense::click());
                        resp.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &s.name)
                        });
                        if focused {
                            ui.painter().rect_filled(rect, R_MD, SELECTED);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, R_MD, HOVER);
                        }
                        let mut row = ui.new_child(
                            UiBuilder::new()
                                .max_rect(rect.shrink2(vec2(12., 0.)))
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        let (d, _) = row.allocate_exact_size(vec2(10., 10.), Sense::hover());
                        row.painter().circle_filled(
                            d.center(),
                            3.5,
                            if s.active { SUCCESS } else { white(40) },
                        );
                        row.add_space(2.);
                        label(&mut row, text(&s.name, 13., Weight::Medium, TEXT));
                        label(
                            &mut row,
                            text(kind_name(s.kind), 12., Weight::Regular, TEXT_3),
                        );
                        if s.kind == VpnKind::WireGuard && s.autoconnect {
                            label(&mut row, text("· Auto", 12., Weight::Regular, TEXT_3));
                        }
                        failure_note(&mut row, v, s);
                        row.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let b = if s.active {
                                Button::new("Disconnect")
                            } else {
                                Button::new("Connect")
                            };
                            if b.size(Size::Small)
                                .busy(busy)
                                .min_width(92.)
                                .show(ui)
                                .clicked()
                            {
                                self.toggle_vpn(v, &s.uuid);
                            }
                            if let (true, Some(t)) = (s.active, v.since.get(&s.uuid)) {
                                label(
                                    ui,
                                    text(
                                        format_ago(t.elapsed()).replace(" ago", ""),
                                        12.,
                                        Weight::Regular,
                                        TEXT_3,
                                    ),
                                );
                            }
                        });
                        if resp.clicked() {
                            self.go(Page::Vpn(s.uuid.clone()));
                        }
                    }
                });
            ui.add_space(14.);
        }
    }

    fn vpn(&mut self, ui: &mut Ui, v: &View, uuid: &str) {
        let ctx = ui.ctx().clone();
        let Some(s) = v.site(uuid).cloned() else {
            card(ui, |ui| {
                label(
                    ui,
                    text(
                        "This VPN is no longer available",
                        15.,
                        Weight::Semibold,
                        TEXT,
                    ),
                );
                label(
                    ui,
                    text(
                        "It may have been removed or renamed in NetworkManager.",
                        13.,
                        Weight::Regular,
                        TEXT_2,
                    ),
                );
                ui.add_space(8.);
                if Button::new("Back to VPNs").show(ui).clicked() {
                    self.go(Page::Vpns);
                }
            });
            return;
        };
        let busy = v.busy.contains(uuid);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(40., 40.), Sense::hover());
            ui.painter().rect_filled(
                r,
                R_LG,
                if s.active {
                    tint(SUCCESS, 34)
                } else {
                    white(8)
                },
            );
            ui.painter()
                .rect_stroke(r, R_LG, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
            widgets::icon_at(
                ui,
                r.center(),
                Icon::Shield,
                18.,
                if s.active { SUCCESS } else { TEXT_2 },
            );
            ui.add_space(4.);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.;
                label(ui, text(&s.name, 20., Weight::Semibold, TEXT));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.;
                    if busy {
                        pill(ui, "Changing…", ACCENT_TEXT, true);
                    } else if s.active {
                        pill(ui, "Connected", SUCCESS, true);
                    } else {
                        pill(ui, "Disconnected", TEXT_2, true);
                    }
                    pill(ui, kind_name(s.kind), TEXT_2, false);
                    if let Some(t) = v.since.get(uuid) {
                        label(
                            ui,
                            text(
                                format!("Connected {}", format_ago(t.elapsed())),
                                12.,
                                Weight::Regular,
                                TEXT_3,
                            ),
                        );
                    }
                });
            });
        });
        ui.add_space(16.);
        if !s.active
            && !busy
            && let Some(why) = v.failures.get(uuid)
        {
            banner(
                ui,
                DANGER,
                &format!("Last connection attempt failed. {why}"),
            );
            ui.add_space(12.);
        }
        card(ui, |ui| {
            label(ui, text("Tunnel", 14., Weight::Semibold, TEXT));
            ui.add_space(8.);
            if let (true, Some(t)) = (s.active, v.tunnels.get(uuid)) {
                let mut rows: Vec<(&str, String)> = vec![
                    (
                        "Interface",
                        t.device
                            .clone()
                            .or(s.device.clone())
                            .unwrap_or_else(|| "—".into()),
                    ),
                    ("Address", t.address4.clone().unwrap_or_else(|| "—".into())),
                ];
                if let Some(a6) = &t.address6 {
                    rows.push(("IPv6", a6.clone()));
                }
                if let Some(g) = &t.gateway {
                    rows.push(("Gateway", g.clone()));
                }
                rows.push((
                    "DNS",
                    if t.dns.is_empty() {
                        "System default".into()
                    } else {
                        t.dns.join(", ")
                    },
                ));
                if let Some(e) = &t.endpoint {
                    rows.push(("Endpoint", e.clone()));
                }
                rows.push(("IPv4 routing", t.routes4.label().into()));
                rows.push(("IPv6 routing", t.routes6.label().into()));
                if let (Some(rx), Some(tx)) = (t.rx_bytes, t.tx_bytes) {
                    rows.push(("Transferred", format!("↓ {}  ↑ {}", bytes(rx), bytes(tx))));
                }
                grid(ui, &rows);
            } else if s.active {
                label(
                    ui,
                    text("Reading tunnel details…", 13., Weight::Regular, TEXT_2),
                );
            } else {
                label(
                    ui,
                    text(
                        "Connect to see the tunnel address, DNS servers and routing.",
                        13.,
                        Weight::Regular,
                        TEXT_2,
                    ),
                );
            }
        });
        ui.add_space(12.);
        card(ui, |ui| {
            label(ui, text("Profile", 14., Weight::Semibold, TEXT));
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(150., 22.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(150.);
                        label(
                            ui,
                            text("Connect automatically", 13., Weight::Regular, TEXT_3),
                        );
                    },
                );
                if s.kind == VpnKind::WireGuard {
                    let mut on = s.autoconnect;
                    if widgets::toggle(ui, &mut on, "Connect automatically").changed() {
                        self.m.op(Op::Autoconnect(uuid.to_owned(), on));
                    }
                } else {
                    label(
                        ui,
                        text(
                            "Set on the base connection in NetworkManager",
                            12.,
                            Weight::Regular,
                            TEXT_2,
                        ),
                    );
                }
            });
            ui.add_space(4.);
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(150., 22.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(150.);
                        label(ui, text("Profile ID", 13., Weight::Regular, TEXT_3));
                    },
                );
                label(ui, mono_text(uuid, 12., TEXT_2));
                if Button::ghost("")
                    .icon(Icon::Copy)
                    .size(Size::Small)
                    .tooltip("Copy profile ID")
                    .show(ui)
                    .clicked()
                {
                    self.exec(&ctx, v, Cmd::CopyText(uuid.to_owned(), "profile ID"));
                }
            });
            ui.add_space(10.);
            ui.horizontal(|ui| {
                if Button::new("Edit in NetworkManager")
                    .icon(Icon::External)
                    .enabled(self.nm_editor)
                    .tooltip(if self.nm_editor {
                        "Opens nm-connection-editor"
                    } else {
                        "Install nm-connection-editor to edit profiles"
                    })
                    .show(ui)
                    .clicked()
                    && !system::edit_connections(Some(uuid))
                {
                    self.m
                        .info("Could not open nm-connection-editor", Tone::Error);
                }
            });
        });
        ui.add_space(10.);
        label(
            ui,
            text(
                "Routes can vary by destination. Use Diagnostics to check which interface a particular service uses.",
                12.,
                Weight::Regular,
                TEXT_3,
            ),
        );
    }

    fn diagnostics(&mut self, ui: &mut Ui, v: &View) {
        let ctx = ui.ctx().clone();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                label(ui, text("Connection checks", 14., Weight::Semibold, TEXT));
                if let Some(c) = &v.checks {
                    label(
                        ui,
                        text(
                            format!("· {}", format_ago(c.at.elapsed())),
                            12.,
                            Weight::Regular,
                            TEXT_3,
                        ),
                    );
                }
            });
            ui.add_space(8.);
            let c = v.checks.as_ref();
            let gw = v.link.gateway_target().map_or_else(
                || "No gateway on this route".to_owned(),
                |gw| format!("ICMP to {gw}"),
            );
            let rows: Vec<(&str, String, String, Color32)> = vec![
                (
                    "Internet",
                    c.and_then(|c| c.internet_target).map_or_else(
                        || "TCP reachability on port 443".into(),
                        |addr| format!("TCP to {addr}"),
                    ),
                    c.map_or("—".into(), |c| probe_ms(&c.internet_ms)),
                    status_color(c.map(|c| &c.internet_ms)),
                ),
                (
                    "Gateway",
                    gw,
                    c.map_or("—".into(), |c| ping_text(&c.gateway)),
                    match c.map(|c| &c.gateway) {
                        Some(Probe::Ok(p)) if p.loss_pct < 20. => SUCCESS,
                        // Many gateways ignore ping, so silence alone isn't an outage.
                        Some(_) if v.link.gateway_target().is_some() => WARNING,
                        _ => TEXT_3,
                    },
                ),
                (
                    "Resolver",
                    "System resolver lookup, includes cache".into(),
                    c.map_or("—".into(), |c| probe_ms(&c.dns_ms)),
                    status_color(c.map(|c| &c.dns_ms)),
                ),
                (
                    "Public IP",
                    if v.settings.public_ip {
                        "api.ipify.org".into()
                    } else {
                        "Turned off in Settings".into()
                    },
                    match c.and_then(|c| c.public_ip.as_ref()) {
                        Some(Probe::Ok(ip)) => ip.clone(),
                        Some(Probe::Failed(e)) => e.clone(),
                        None => "—".into(),
                    },
                    status_color(
                        c.and_then(|c| c.public_ip.as_ref())
                            .filter(|_| v.settings.public_ip),
                    ),
                ),
            ];
            for (i, (name, detail, value, color)) in rows.into_iter().enumerate() {
                if i > 0 {
                    widgets::divider(ui);
                }
                if ui.available_width() < 665. || value.chars().count() > 38 {
                    ui.horizontal_wrapped(|ui| {
                        pill(ui, name, color, true);
                        description(ui, &detail);
                    });
                    if value != "—"
                        && !(value == "No gateway" && detail == "No gateway on this route")
                    {
                        ui.add(egui::Label::new(mono_text(&value, 12.5, TEXT)).wrap());
                    }
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(38.);
                    let (r, _) = ui.allocate_exact_size(vec2(10., 10.), Sense::hover());
                    ui.painter().circle_filled(r.center(), 3.5, color);
                    ui.allocate_ui_with_layout(
                        vec2(110., 20.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(110.);
                            label(ui, text(name, 13., Weight::Medium, TEXT));
                        },
                    );
                    label(ui, text(detail, 12., Weight::Regular, TEXT_3));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        label(ui, mono_text(value, 12.5, TEXT));
                    });
                });
            }
        });
        ui.add_space(12.);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                label(ui, text("Speed test", 14., Weight::Semibold, TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let running = matches!(v.speed, SpeedState::Running(_));
                    if Button::new(if running { "Testing…" } else { "Start" })
                        .icon(Icon::Gauge)
                        .size(Size::Small)
                        .busy(running)
                        .enabled(self.curl)
                        .tooltip(if self.curl {
                            "Downloads about 50 MB and uploads 20 MB"
                        } else {
                            "Install curl to run speed tests"
                        })
                        .show(ui)
                        .clicked()
                    {
                        self.exec(&ctx, v, Cmd::SpeedTest);
                    }
                });
            });
            ui.add_space(10.);
            let last = v.speeds.front().map(|(_, s)| *s);
            let phase = match &v.speed {
                SpeedState::Running(p) => Some(*p),
                _ => None,
            };
            ui.columns(3, |cols| {
                for (i, (name, val, active)) in [
                    (
                        "Download",
                        last.map(|s| format_rate(s.down_mbps)),
                        phase == Some(SpeedPhase::Download),
                    ),
                    (
                        "Upload",
                        last.map(|s| format_rate(s.up_mbps)),
                        phase == Some(SpeedPhase::Upload),
                    ),
                    (
                        "Latency",
                        last.map(|s| format!("{:.0} ms", s.latency_ms)),
                        phase == Some(SpeedPhase::Latency),
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    let ui = &mut cols[i];
                    label(
                        ui,
                        text(
                            name,
                            12.,
                            Weight::Regular,
                            if active { ACCENT_TEXT } else { TEXT_3 },
                        ),
                    );
                    if active {
                        let (r, _) = ui.allocate_exact_size(vec2(24., 28.), Sense::hover());
                        widgets::spinner(ui, r.center(), 8., ACCENT_TEXT);
                    } else {
                        label(
                            ui,
                            RichText::new(val.unwrap_or_else(|| "—".into()))
                                .font(mono(20.))
                                .color(TEXT),
                        );
                    }
                }
            });
            if let SpeedState::Failed(e) = &v.speed {
                ui.add_space(8.);
                banner(ui, DANGER, e);
            }
            if v.speeds.len() > 1 {
                ui.add_space(10.);
                widgets::divider(ui);
                ui.add_space(6.);
                for (at, s) in v.speeds.iter().skip(1).take(5) {
                    ui.horizontal(|ui| {
                        label(
                            ui,
                            text(
                                format_ago(at.elapsed().unwrap_or_default()),
                                12.,
                                Weight::Regular,
                                TEXT_3,
                            ),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            label(
                                ui,
                                mono_text(
                                    format!(
                                        "↓ {}   ↑ {}   {:.0} ms",
                                        format_rate(s.down_mbps),
                                        format_rate(s.up_mbps),
                                        s.latency_ms
                                    ),
                                    12.,
                                    TEXT_2,
                                ),
                            );
                        });
                    });
                }
            }
        });
        ui.add_space(12.);
        card(ui, |ui| {
            label(ui, text("History", 14., Weight::Semibold, TEXT));
            ui.add_space(6.);
            if v.history.is_empty() {
                label(ui, text("No checks yet.", 13., Weight::Regular, TEXT_2));
                return;
            }
            if ui.available_width() < 660. {
                for rec in v.history.iter().take(12) {
                    ui.horizontal_wrapped(|ui| {
                        pill(
                            ui,
                            verdict_text(Some(&rec.verdict)),
                            verdict_color(Some(&rec.verdict)),
                            true,
                        );
                        description(ui, &format_ago(rec.at.elapsed().unwrap_or_default()));
                    });
                    description(
                        ui,
                        &format!(
                            "Internet {}  ·  Gateway {}  ·  Resolver {}",
                            probe_ms(&rec.checks.internet_ms),
                            ping_text(&rec.checks.gateway),
                            probe_ms(&rec.checks.dns_ms)
                        ),
                    );
                }
                return;
            }
            let value_w =
                ((ui.available_width() - 200. - 4. * ui.spacing().item_spacing.x) / 3.).max(100.);
            ui.horizontal(|ui| {
                for (w, h) in [
                    (90., "When"),
                    (110., "Status"),
                    (value_w, "Internet"),
                    (value_w, "Gateway"),
                    (value_w, "Resolver"),
                ] {
                    ui.allocate_ui_with_layout(
                        vec2(w, 18.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(w);
                            label(ui, text(h, 12., Weight::Medium, TEXT_3));
                        },
                    );
                }
            });
            for rec in v.history.iter().take(12) {
                ui.horizontal(|ui| {
                    let cells: [(f32, String, Color32, bool); 5] = [
                        (
                            90.,
                            format_ago(rec.at.elapsed().unwrap_or_default()),
                            TEXT_3,
                            false,
                        ),
                        (
                            110.,
                            verdict_text(Some(&rec.verdict)).into(),
                            verdict_color(Some(&rec.verdict)),
                            false,
                        ),
                        (value_w, probe_ms(&rec.checks.internet_ms), TEXT_2, true),
                        (value_w, ping_text(&rec.checks.gateway), TEXT_2, true),
                        (value_w, probe_ms(&rec.checks.dns_ms), TEXT_2, true),
                    ];
                    for (w, t, c, m) in cells {
                        ui.allocate_ui_with_layout(
                            vec2(w, 20.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_min_width(w);
                                if m {
                                    label(ui, mono_text(t, 12., c));
                                } else {
                                    label(ui, text(t, 12., Weight::Regular, c));
                                }
                            },
                        );
                    }
                });
            }
        });
    }

    fn login_setting(&mut self, ui: &mut Ui) {
        use config::Login;
        let mut enabled = matches!(self.start_at_login, Login::Current | Login::Different);
        let detail = match self.start_at_login {
            Login::Off => "Launch this copy in the background when you sign in.",
            Login::Current => "This copy is set to launch when you sign in.",
            Login::Different => "Another startup command is saved for Waypoint.",
            Login::Unreadable => "Unable to read the startup setting.",
        };
        let change = setting_row(
            ui,
            "Start at login",
            detail,
            &mut enabled,
            self.start_at_login != Login::Unreadable,
        );
        let replace = self.start_at_login == Login::Different
            && !change
            && Button::new("Use this copy")
                .size(Size::Small)
                .tooltip("Replace the saved startup command with the running copy of Waypoint.")
                .show(ui)
                .clicked();
        if change || replace {
            match config::set_start_at_login(enabled) {
                Ok(()) => self.start_at_login = config::start_at_login(),
                Err(e) => self
                    .m
                    .info(format!("Could not update autostart: {e}"), Tone::Error),
            }
        }
    }

    fn settings(&mut self, ui: &mut Ui, v: &View) {
        self.updates.settings(ui);
        let mut s = v.settings.clone();
        let mut changed = false;
        card(ui, |ui| {
            label(ui, text("Privacy", 14., Weight::Semibold, TEXT));
            self.app_lock.settings(ui);
            widgets::divider(ui);
            config::privacy::settings(ui);
            widgets::divider(ui);
            widgets::collapsing(ui, "Credential review reminder", |ui| {
                let left = s.review_day.saturating_sub(Self::today());
                ui.label(if s.review_day == 0 {
                    "Off".into()
                } else if left == 0 {
                    "Review due".into()
                } else {
                    format!("Due in {left} days")
                });
                ui.weak("Review saved logins in Switches, IPMI and VPN accounts. This local reminder never changes or expires a password.");
                ui.horizontal_wrapped(|ui| {
                    for days in [30, 60, 90, 0] {
                        if ui
                            .button(if days == 0 {
                                "Off".into()
                            } else {
                                format!("In {days} days")
                            })
                            .clicked()
                        {
                            s.review_day = if days == 0 { 0 } else { Self::today() + days };
                            changed = true;
                        }
                    }
                });
            });
        });
        ui.add_space(12.);
        card(ui, |ui| {
            label(ui, text("General", 14., Weight::Semibold, TEXT));
            ui.add_space(6.);
            if let Some(path) = &self.running_file {
                label(
                    ui,
                    text(
                        format!("Running {}", crate::DISPLAY_NAME),
                        13.,
                        Weight::Medium,
                        TEXT,
                    ),
                );
                ui.add(
                    egui::Label::new(mono_text(path.to_string_lossy(), 12., TEXT_2))
                        .wrap()
                        .selectable(true),
                );
                ui.add_space(8.);
                widgets::divider(ui);
            }
            self.login_setting(ui);
            widgets::divider(ui);
            changed |= setting_row(
                ui,
                "Close to tray",
                if v.tray {
                    "Keep monitoring from the system tray when the window closes."
                } else {
                    "No system tray is available in this session."
                },
                &mut s.close_to_tray,
                v.tray,
            );
            widgets::divider(ui);
            changed |= setting_row(
                ui,
                "Notifications",
                if crate::app::lock::ui_locked() {
                    "Suppressed while App Lock is enabled."
                } else {
                    "Alert when the internet drops or a VPN disconnects unexpectedly."
                },
                &mut s.notifications,
                !crate::app::lock::ui_locked(),
            );
        });
        ui.add_space(12.);
        card(ui, |ui| {
            label(ui, text("Monitoring", 14., Weight::Semibold, TEXT));
            ui.add_space(6.);
            ui.horizontal(|ui| {
                ui.set_min_height(44.);
                widgets::row_text(ui, |ui| {
                    label(ui, text("Check interval", 13., Weight::Medium, TEXT));
                    label(
                        ui,
                        text(
                            "Also checks on network changes.",
                            12.,
                            Weight::Regular,
                            TEXT_3,
                        ),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    changed |= widgets::segmented(
                        ui,
                        &mut s.interval,
                        &[
                            (Interval::Manual, "Manual"),
                            (Interval::Secs30, "30s"),
                            (Interval::Min1, "1m"),
                            (Interval::Min5, "5m"),
                        ],
                    );
                });
            });
            widgets::divider(ui);
            changed |= setting_row(
                ui,
                "Look up public IP",
                "Asks api.ipify.org for your public address during checks.",
                &mut s.public_ip,
                true,
            );
        });
        ui.add_space(12.);
        self.repair_settings(ui, v);
        card(ui, |ui| {
            label(ui, text("Integrations", 14., Weight::Semibold, TEXT));
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                if Button::new("UniFi Teleport")
                    .size(Size::Small)
                    .icon(Icon::Globe)
                    .show(ui)
                    .clicked()
                {
                    self.go(Page::Teleport);
                }
                description(ui, "Connect with a UI Account or invitation link");
            });
            ui.add_space(6.);
            widgets::divider(ui);
            for (name, ok, detail) in [
                #[cfg(not(windows))]
                (
                    "NetworkManager",
                    !matches!(v.inventory, Inventory::Failed(_)),
                    "Lists and switches VPN profiles",
                ),
                #[cfg(not(windows))]
                (
                    "Connection editor",
                    self.nm_editor,
                    "nm-connection-editor for adding and editing VPNs",
                ),
                (
                    "Tailscale",
                    v.tailscale.current().is_some(),
                    "Saved accounts and account switching",
                ),
                ("curl", self.curl, "Public IP lookup and speed tests"),
                (
                    "IPMI",
                    crate::network::ipmi::helper().is_some(),
                    "Server health and chassis controls",
                ),
                (
                    "System tray",
                    v.tray,
                    if cfg!(windows) {
                        "Windows notification area"
                    } else {
                        "StatusNotifierItem host"
                    },
                ),
            ] {
                ui.horizontal(|ui| {
                    ui.set_min_height(30.);
                    widgets::icon_at(
                        ui,
                        ui.cursor().min + vec2(7., 15.),
                        if ok { Icon::Check } else { Icon::Close },
                        12.,
                        if ok { SUCCESS } else { TEXT_3 },
                    );
                    ui.add_space(20.);
                    ui.allocate_ui_with_layout(
                        vec2(140., 20.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(140.);
                            label(ui, text(name, 13., Weight::Regular, TEXT));
                        },
                    );
                    label(ui, text(detail, 12., Weight::Regular, TEXT_3));
                });
            }
        });
        ui.add_space(12.);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                label(ui, text("Keyboard shortcuts", 13., Weight::Medium, TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if Button::new("View all")
                        .size(Size::Small)
                        .shortcut("?")
                        .show(ui)
                        .clicked()
                    {
                        self.sheet = true;
                    }
                });
            });
        });
        ui.add_space(10.);
        label(ui, text(crate::DISPLAY_NAME, 12., Weight::Regular, TEXT_3));
        if changed {
            self.m.update_settings(|t| *t = s);
        }
    }

    fn overlays(&mut self, ctx: &Context, v: &View) {
        if let Some(request) = &v.tailscale.pending {
            self.confirm_account(ctx, request);
            return;
        }
        if self.ipmi.overlay() {
            self.ipmi.modal(ctx, &self.m, !v.changing);
            return;
        }
        if self.graph_expanded {
            self.expanded_graph(ctx, v);
            return;
        }
        if let Some(mut p) = self.palette.take() {
            let mut close = false;
            let mut run: Option<Cmd> = None;
            let id = Id::new("palette");
            let modal = egui::Modal::new(id)
                .area(egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0., 88.)))
                .backdrop_color(Color32::from_black_alpha(120))
                .frame(
                    Frame::new()
                        .fill(ELEVATED)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(R_XL)
                        .shadow(ctx.style().visuals.window_shadow),
                )
                .show(ctx, |ui| {
                    ui.set_width(580.);
                    let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
                    let movement =
                        i32::from(pressed(Key::ArrowDown)) - i32::from(pressed(Key::ArrowUp));
                    let enter = pressed(Key::Enter);
                    Frame::new()
                        .inner_margin(Margin {
                            left: 14,
                            right: 14,
                            top: 12,
                            bottom: 10,
                        })
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                widgets::icon_at(
                                    ui,
                                    ui.cursor().min + vec2(8., 12.),
                                    Icon::Search,
                                    15.,
                                    TEXT_3,
                                );
                                ui.add_space(22.);
                                let before = p.query.clone();
                                let r = ui.add(crate::widgets::edit(
                                    egui::TextEdit::singleline(&mut p.query)
                                        .id(Id::new(PALETTE_ID))
                                        .hint_text(
                                            RichText::new("Type a command or VPN name…")
                                                .color(TEXT_3),
                                        )
                                        .font(font(15., Weight::Regular))
                                        .frame(false)
                                        .desired_width(f32::INFINITY)
                                        .margin(Margin::symmetric(0, 4)),
                                ));
                                if p.focus {
                                    r.request_focus();
                                    p.focus = false;
                                }
                                if p.query != before {
                                    p.selected = None;
                                }
                            });
                        });
                    let mut items = self.palette_items(v);
                    let q = p.query.trim();
                    if !q.is_empty() {
                        for (id, name) in self.tailnets.searchable() {
                            items.push(Item {
                                title: name.into(),
                                subtitle: "Parallel account".into(),
                                group: "Tailscale",
                                hint: None,
                                icon: Icon::Account,
                                cmd: Cmd::ProfileResult(id.into()),
                            });
                        }
                    }
                    let items = if let Some(dir) = self.teleport.directory() {
                        palette::rank_with_inventory(q, items, dir.sites, &dir.data.switches)
                    } else {
                        palette::rank(q, items)
                    };
                    let selected = palette::selection(&items, &mut p.selected, movement);
                    if enter && let Some(index) = selected {
                        run = Some(items[index].cmd.clone());
                    }
                    widgets::divider(ui);
                    if selected.is_none() && !items.is_empty() {
                        description(ui, "That action changed. Select a command to continue.");
                    }
                    ScrollArea::vertical()
                        .max_height(380.)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            Frame::new().inner_margin(Margin::same(6)).show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.;
                                if items.is_empty() {
                                    ui.add_space(18.);
                                    widgets::align_center(ui, |ui| {
                                        label(ui, text("No results", 13., Weight::Regular, TEXT_3))
                                    });
                                    ui.add_space(18.);
                                }
                                let mut group = "";
                                for (i, it) in items.iter().enumerate() {
                                    if it.group != group && p.query.trim().is_empty() {
                                        group = it.group;
                                        ui.add_space(if i == 0 { 2. } else { 8. });
                                        ui.horizontal(|ui| {
                                            ui.add_space(10.);
                                            label(ui, text(group, 11., Weight::Medium, TEXT_3));
                                        });
                                        ui.add_space(4.);
                                    }
                                    let sel = selected == Some(i);
                                    let w = ui.available_width();
                                    let (rect, resp) =
                                        ui.allocate_exact_size(vec2(w, 36.), Sense::click());
                                    if sel {
                                        ui.painter().rect_filled(rect, R_MD, SELECTED);
                                        ui.scroll_to_rect(rect, None);
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(rect, R_MD, HOVER);
                                    }
                                    if resp.hovered()
                                        && ui.input(|i| i.pointer.delta().length() > 0.)
                                    {
                                        p.selected = Some(it.cmd.clone());
                                    }
                                    widgets::icon_at(
                                        ui,
                                        pos2(rect.left() + 18., rect.center().y),
                                        it.icon,
                                        14.,
                                        if sel { TEXT } else { TEXT_3 },
                                    );
                                    let mut x = rect.left() + 36.;
                                    let g = ui.painter().layout_no_wrap(
                                        it.title.clone(),
                                        font(13., Weight::Medium),
                                        TEXT,
                                    );
                                    let gw = g.size().x;
                                    ui.painter().galley(
                                        pos2(x, rect.center().y - g.size().y / 2.),
                                        g,
                                        TEXT,
                                    );
                                    x += gw + 10.;
                                    if !it.subtitle.is_empty() {
                                        let job = egui::text::LayoutJob {
                                            wrap: egui::text::TextWrapping::truncate_at_width(
                                                (rect.right() - 110. - x).max(10.),
                                            ),
                                            ..egui::text::LayoutJob::single_section(
                                                it.subtitle.clone(),
                                                egui::TextFormat::simple(
                                                    font(12., Weight::Regular),
                                                    TEXT_3,
                                                ),
                                            )
                                        };
                                        let g = ui.fonts(|f| f.layout_job(job));
                                        ui.painter().galley(
                                            pos2(x, rect.center().y - g.size().y / 2.),
                                            g,
                                            TEXT_3,
                                        );
                                    }
                                    if let Some(h) = it.hint {
                                        let mut right = rect.right() - 10.;
                                        for part in h.split(' ').rev() {
                                            let g = ui.painter().layout_no_wrap(
                                                part.to_owned(),
                                                font(11., Weight::Medium),
                                                TEXT_2,
                                            );
                                            let kr = Rect::from_min_size(
                                                pos2(
                                                    right - g.size().x - 10.,
                                                    rect.center().y - 9.,
                                                ),
                                                vec2((g.size().x + 10.).max(18.), 18.),
                                            );
                                            let kr = kr.translate(vec2(right - kr.right(), 0.));
                                            ui.painter().rect_filled(kr, R_SM, white(8));
                                            ui.painter().rect_stroke(
                                                kr,
                                                R_SM,
                                                Stroke::new(1.0_f32, BORDER),
                                                StrokeKind::Inside,
                                            );
                                            ui.painter().galley(
                                                kr.center() - g.size() / 2.,
                                                g,
                                                TEXT_2,
                                            );
                                            right = kr.left() - 4.;
                                        }
                                    }
                                    if resp.clicked() {
                                        run = Some(it.cmd.clone());
                                    }
                                }
                            });
                        });
                    widgets::divider(ui);
                    Frame::new()
                        .inner_margin(Margin::symmetric(14, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.;
                                for (k, what) in
                                    [("↑↓", "navigate"), ("↵", "run"), ("Esc", "close")]
                                {
                                    kbd(ui, k);
                                    label(ui, text(what, 11., Weight::Regular, TEXT_3));
                                    ui.add_space(8.);
                                }
                            });
                        });
                });
            if modal.should_close() {
                close = true;
            }
            if let Some(c) = run {
                close = true;
                self.exec(ctx, v, c);
            }
            if !close {
                self.palette = Some(p);
            }
        }
        let reopened = self.sheet && !self.sheet_shown;
        self.sheet_shown = self.sheet;
        if self.sheet {
            let r = egui::Modal::new(Id::new("shortcuts"))
                .backdrop_color(Color32::from_black_alpha(120))
                .frame(
                    Frame::new()
                        .fill(ELEVATED)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(R_XL)
                        .inner_margin(Margin::same(20))
                        .shadow(ctx.style().visuals.window_shadow),
                )
                .show(ctx, |ui| {
                    ui.set_width(520.);
                    widgets::fill_height(ui);
                    ui.horizontal(|ui| {
                        label(ui, text("Keyboard shortcuts", 16., Weight::Semibold, TEXT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if Button::ghost("")
                                .icon(Icon::Close)
                                .size(Size::Small)
                                .tooltip("Close")
                                .show(ui)
                                .clicked()
                            {
                                self.sheet = false;
                            }
                        });
                    });
                    ui.add_space(10.);
                    let groups: [(&str, &[(&str, &str)]); 4] = [
                        (
                            "General",
                            &[
                                ("Ctrl K", "Search and commands"),
                                ("?", "Show shortcuts"),
                                ("Ctrl ,", "Settings"),
                                ("Ctrl R", "Refresh"),
                                ("R", "Run checks"),
                                ("Ctrl W", "Hide to tray"),
                                ("Ctrl Q", "Quit"),
                            ],
                        ),
                        (
                            "Navigation",
                            &[
                                ("G H", "Home"),
                                ("G V", "VPNs"),
                                ("G T", "Teaming"),
                                ("G D", "Diagnostics"),
                                ("Ctrl 1-5", "Switch section"),
                                ("Ctrl 6", "Tailscale"),
                                ("Ctrl 7", "Switches"),
                                ("Ctrl 8", "Check destination"),
                                ("Ctrl 9", "IPMI servers"),
                                ("Ctrl 0", "UniFi Teleport"),
                                ("Esc", "Back or clear"),
                            ],
                        ),
                        #[cfg(windows)]
                        (
                            "IPMI",
                            &[
                                ("Ctrl ↵", "Connect"),
                                ("Alt 1-4", "Switch view"),
                                ("Ctrl R", "Refresh"),
                            ],
                        ),
                        #[cfg(not(windows))]
                        (
                            "VPNs",
                            &[
                                ("/", "Filter list"),
                                ("J K", "Move selection"),
                                ("↵", "Open VPN"),
                                ("Space", "Connect or disconnect"),
                                ("Ctrl Z", "Undo last change"),
                                ("Ctrl ⇧ D", "Disconnect all"),
                            ],
                        ),
                        #[cfg(windows)]
                        (
                            "Diagnostics",
                            &[("Ctrl 8", "Check destination"), ("↵", "Run check")],
                        ),
                        #[cfg(not(windows))]
                        (
                            "Teaming",
                            &[
                                ("Ctrl N", "New team"),
                                ("J K", "Select team"),
                                ("E", "Edit team"),
                                ("Del", "Delete team"),
                                ("Alt 1-9", "Pick adapters"),
                                ("Alt ↑ ↓", "Change mode"),
                                ("Ctrl ↵", "Create or save"),
                            ],
                        ),
                    ];
                    let mut list = ScrollArea::vertical()
                        .id_salt("shortcuts-scroll")
                        .max_height((ctx.screen_rect().height() - 140.).max(180.))
                        .auto_shrink([false, true]);
                    if reopened {
                        list = list.vertical_scroll_offset(0.);
                    }
                    list.show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.;
                        ui.columns(2, |cols| {
                            for (gi, (g, rows)) in groups.iter().enumerate() {
                                let ui = &mut cols[if gi == 0 || gi == 3 { 0 } else { 1 }];
                                label(ui, text(*g, 12., Weight::Medium, TEXT_3));
                                ui.add_space(2.);
                                for (k, what) in rows.iter() {
                                    ui.horizontal(|ui| {
                                        ui.set_min_height(24.);
                                        label(ui, text(*what, 13., Weight::Regular, TEXT_2));
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.x = 3.;
                                                for part in k.split(' ').rev() {
                                                    kbd(ui, part);
                                                }
                                            },
                                        );
                                    });
                                }
                                ui.add_space(10.);
                            }
                        })
                    });
                });
            if r.should_close() {
                self.sheet = false;
            }
        }
        if let Some(mut d) = self.import.take() {
            let mut keep = true;
            let r = egui::Modal::new(Id::new("import"))
                .backdrop_color(Color32::from_black_alpha(120))
                .frame(
                    Frame::new()
                        .fill(ELEVATED)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(R_XL)
                        .inner_margin(Margin::same(20))
                        .shadow(ctx.style().visuals.window_shadow),
                )
                .show(ctx, |ui| {
                    ui.set_width(460.);
                    label(
                        ui,
                        text(
                            "Import WireGuard configuration",
                            16.,
                            Weight::Semibold,
                            TEXT,
                        ),
                    );
                    label(
                        ui,
                        text(
                            "NetworkManager stores the keys. Waypoint never reads them.",
                            13.,
                            Weight::Regular,
                            TEXT_2,
                        ),
                    );
                    ui.add_space(12.);
                    ui.horizontal(|ui| {
                        let w = ui.available_width() - if self.picker { 92. } else { 0. };
                        ui.add_sized(
                            vec2(w, 30.),
                            crate::widgets::edit(
                                egui::TextEdit::singleline(&mut d.path)
                                    .hint_text(RichText::new("/path/to/wg0.conf").color(TEXT_3))
                                    .font(mono(12.5))
                                    .margin(Margin::symmetric(8, 7)),
                            ),
                        );
                        if let Some(Some(p)) = d.picking.poll() {
                            d.path = p.display().to_string();
                        }
                        if self.picker
                            && Button::new("Browse…")
                                .busy(d.picking.busy())
                                .show(ui)
                                .clicked()
                        {
                            d.picking.start(system::pick_file);
                        }
                    });
                    ui.add_space(16.);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ok = !d.path.trim().is_empty();
                        if Button::primary("Import").enabled(ok).show(ui).clicked()
                            || (ok && ui.input(|i| i.key_pressed(Key::Enter)))
                        {
                            self.m.op(Op::Import(d.path.trim().into()));
                            keep = false;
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
                self.import = Some(d);
            }
        }
        if self.onboarding {
            let r = egui::Modal::new(Id::new("welcome"))
                .backdrop_color(Color32::from_black_alpha(140))
                .frame(
                    Frame::new()
                        .fill(ELEVATED)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(R_XL)
                        .inner_margin(Margin::same(24))
                        .shadow(ctx.style().visuals.window_shadow),
                )
                .show(ctx, |ui| {
                    ui.set_width(440.);
                    let (r, _) = ui.allocate_exact_size(vec2(36., 36.), Sense::hover());
                    logo(ui, r);
                    ui.add_space(10.);
                    label(
                        ui,
                        text(
                            format!("Welcome to {}", crate::DISPLAY_NAME),
                            20.,
                            Weight::Semibold,
                            TEXT,
                        ),
                    );
                    label(
                        ui,
                        text(
                            "A fast network monitor and VPN switcher for your desktop.",
                            13.,
                            Weight::Regular,
                            TEXT_2,
                        ),
                    );
                    ui.add_space(14.);
                    for (ok, title, detail) in [
                        #[cfg(windows)]
                        (
                            crate::network::ipmi::helper().is_some(),
                            "IPMI",
                            "Server monitoring and power controls".to_owned(),
                        ),
                        #[cfg(not(windows))]
                        (
                            !matches!(v.inventory, Inventory::Failed(_)),
                            "NetworkManager",
                            match &v.inventory {
                                Inventory::Failed(e) => e.message(),
                                Inventory::Loading => "Checking…".into(),
                                _ => format!("{} VPN profiles found", v.sites.len()),
                            },
                        ),
                        (
                            v.tray,
                            "System tray",
                            if v.tray {
                                "Waypoint keeps watch from the tray".into()
                            } else {
                                "Not available here. Closing the window quits.".to_string()
                            },
                        ),
                    ] {
                        ui.horizontal(|ui| {
                            ui.set_min_height(28.);
                            widgets::icon_at(
                                ui,
                                ui.cursor().min + vec2(7., 14.),
                                if ok { Icon::Check } else { Icon::Alert },
                                13.,
                                if ok { SUCCESS } else { WARNING },
                            );
                            ui.add_space(20.);
                            label(ui, text(title, 13., Weight::Medium, TEXT));
                            label(ui, text(detail, 12., Weight::Regular, TEXT_3));
                        });
                    }
                    ui.add_space(8.);
                    widgets::divider(ui);
                    ui.add_space(4.);
                    self.login_setting(ui);
                    ui.add_space(14.);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        label(ui, text("Press", 12., Weight::Regular, TEXT_3));
                        kbd(ui, "Ctrl");
                        kbd(ui, "K");
                        label(
                            ui,
                            text(
                                "anywhere to search and run commands.",
                                12.,
                                Weight::Regular,
                                TEXT_3,
                            ),
                        );
                    });
                    ui.add_space(16.);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        Button::primary("Get started")
                            .size(Size::Large)
                            .show(ui)
                            .clicked()
                    })
                    .inner
                });
            if r.inner || r.should_close() {
                self.onboarding = false;
                self.m.update_settings(|s| s.onboarded = true);
            }
        }
    }

    fn toasts(&mut self, ctx: &Context, v: &View) {
        let now = Instant::now();
        for t in &v.toasts {
            let ttl = if t.tone == Tone::Error {
                10
            } else if t.undo.is_some() {
                8
            } else {
                5
            };
            if now.duration_since(t.at) > Duration::from_secs(ttl) {
                self.m.dismiss(t.id);
            }
        }
        if v.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        egui::Area::new(Id::new("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-20., -(STATUSBAR_H + 20.)))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                for t in v.toasts.iter().rev() {
                    let color = match t.tone {
                        Tone::Info => TEXT_2,
                        Tone::Success => SUCCESS,
                        Tone::Error => DANGER,
                    };
                    Frame::new()
                        .fill(ELEVATED)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(R_LG)
                        .inner_margin(Margin {
                            left: 12,
                            right: 8,
                            top: 8,
                            bottom: 8,
                        })
                        .shadow(ctx.style().visuals.popup_shadow)
                        .show(ui, |ui| {
                            ui.set_max_width(380.);
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(14., 20.), Sense::hover());
                                widgets::icon_at(
                                    ui,
                                    r.center(),
                                    match t.tone {
                                        Tone::Error => Icon::Alert,
                                        Tone::Success => Icon::Check,
                                        Tone::Info => Icon::Dot,
                                    },
                                    14.,
                                    color,
                                );
                                ui.add(
                                    egui::Label::new(text(&t.text, 13., Weight::Regular, TEXT))
                                        .wrap()
                                        .selectable(false),
                                );
                                if let Some(u) = &t.undo
                                    && Button::ghost("Undo")
                                        .icon(Icon::Undo)
                                        .size(Size::Small)
                                        .shortcut("Ctrl Z")
                                        .show(ui)
                                        .clicked()
                                {
                                    self.m.op(Op::Undo(u.clone()));
                                    self.m.dismiss(t.id);
                                }
                                if Button::ghost("")
                                    .icon(Icon::Close)
                                    .size(Size::Small)
                                    .tooltip("Dismiss")
                                    .show(ui)
                                    .clicked()
                                {
                                    self.m.dismiss(t.id);
                                }
                            });
                        });
                }
            });
    }
}

impl eframe::App for Desktop {
    fn raw_input_hook(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        self.form_input.wheel(input);
        if self.form_input.order(input) {
            ctx.request_repaint();
        }
    }

    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.form_input.apply_wheel(ctx);
        if ctx.input(|i| i.focused) {
            self.hidden = false;
        }
        let visible = !self.hidden
            && ctx
                .input(|i| i.viewport().minimized != Some(true) && !i.viewport().close_requested());
        let v = self.view(visible);
        #[cfg(windows)]
        if let Some(tray) = &mut self.native_tray {
            tray.update(&self.m)
        }
        self.frames = self.frames.saturating_add(1);
        #[cfg(debug_assertions)]
        if std::env::var_os("WAYPOINT_FRAME_TIMING").is_some() {
            eprintln!("Frame {:?} {:?}", Instant::now(), ctx.repaint_causes());
        }
        if self.start_hidden && self.frames == 2 {
            if v.tray {
                self.hide(ctx);
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !v.quitting
            && v.tray
            && v.settings.close_to_tray
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide(ctx);
        }
        #[cfg(feature = "dev-vault")]
        if let Some(vault) = &mut self.vault {
            vault.tick(ctx, &self.m);
        }
        if !cfg!(windows) {
            self.teaming.tick(ctx, &self.m, self.page == Page::Teaming);
        }
        #[cfg(windows)]
        self.win_teams
            .tick(ctx, &self.m, self.page == Page::Teaming);
        if self
            .tailnets
            .tick(ctx, &self.m, self.page == Page::Tailscale)
        {
            self.go(Page::Tailscale);
        }
        self.updates.tick(ctx);
        self.check_installation(ctx, &v);
        self.teleport.poll_actions(ctx, &self.m);
        self.tick_destination(ctx, &v);
        self.ipmi.tick(
            ctx,
            &self.m,
            !self.showing_lock
                && !self.hidden
                && self.page == Page::Ipmi
                && v.tailscale.pending.is_none()
                && !ctx.input(|i| {
                    i.viewport().minimized == Some(true) || i.viewport().close_requested()
                }),
        );
        self.switches.tick(
            ctx,
            &self.m,
            matches!(self.page, Page::Switches | Page::Teaming),
        );
        self.switches.signed_in(self.teleport.directory());
        self.record_history(ctx, &v);
        if self.app_lock.enabled()
            && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::L))
        {
            self.app_lock.lock();
            ctx.request_repaint();
        }
        let was_enabled = self.app_lock.enabled();
        let locked = self.app_lock.blocked(ctx);
        if was_enabled != self.app_lock.enabled() {
            self.m.publish();
        }
        if locked && !self.showing_lock {
            self.m.lock().dashboard_visible = false;
            self.form_input = input::FormInput::default();
            self.wifi.lock();
            self.teleport.leave();
            self.tailnets.dismiss();
            self.ipmi.lock_inputs();
            self.switches.lock_inputs();
            #[cfg(feature = "dev-vault")]
            if let Some(vault) = &mut self.vault {
                *vault = VaultPage::default();
            }
        }
        self.showing_lock = locked;
        if locked {
            return;
        }
        self.wifi.tick(ctx, self.page == Page::Wifi && !self.hidden);
        self.wifi.observe(
            &v.link,
            v.checks.as_ref(),
            &self.m,
            v.settings.notifications,
        );
        self.keys(ctx, &v);
        egui::SidePanel::left("sidebar")
            .exact_width(SIDEBAR_W)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(APP).inner_margin(Margin {
                left: 10,
                right: 10,
                top: 12,
                bottom: 10,
            }))
            .show(ctx, |ui| self.sidebar(ui, &v));
        egui::CentralPanel::default()
            .frame(Frame::new().fill(APP).inner_margin(Margin {
                left: 0,
                right: 8,
                top: 8,
                bottom: 8,
            }))
            .show(ctx, |ui| {
                let outer = ui.max_rect();
                ui.painter().rect_filled(outer, R_LG + 2, SURFACE);
                ui.painter().rect_stroke(
                    outer,
                    R_LG + 2,
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                    StrokeKind::Inside,
                );
                let top = Rect::from_min_size(outer.min, vec2(outer.width(), TOPBAR_H));
                let bottom =
                    Rect::from_min_max(pos2(outer.left(), outer.bottom() - STATUSBAR_H), outer.max);
                let middle = Rect::from_min_max(
                    pos2(outer.left(), top.bottom()),
                    pos2(outer.right(), bottom.top()),
                );
                ui.painter().hline(
                    outer.x_range(),
                    top.bottom(),
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                );
                ui.painter().hline(
                    outer.x_range(),
                    bottom.top(),
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                );
                ui.scope_builder(UiBuilder::new().max_rect(top), |ui| self.topbar(ui, &v));
                ui.scope_builder(UiBuilder::new().max_rect(bottom), |ui| {
                    self.statusbar(ui, &v)
                });
                ui.scope_builder(UiBuilder::new().max_rect(middle.shrink(1.)), |ui| {
                    #[cfg(feature = "dev-vault")]
                    if self.page == Page::Vault {
                        Frame::new().inner_margin(Margin::same(24)).show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            self.page(ui, &v);
                        });
                        return;
                    }
                    ScrollArea::vertical()
                        .id_salt((
                            &self.page,
                            self.page == Page::Tailscale && self.tailnets.parallel,
                        ))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let w = ui.available_width();
                            let max = if self.page == Page::Switches {
                                CONTENT_WIDE_W
                            } else {
                                CONTENT_MAX_W
                            };
                            let cw = (w - if w < 720. { 28. } else { 44. }).min(max);
                            ui.add_space(18.);
                            ui.horizontal(|ui| {
                                ui.add_space(((w - cw) / 2.).max(0.));
                                ui.vertical(|ui| {
                                    ui.set_width(cw);
                                    ui.spacing_mut().item_spacing.y = 6.;
                                    self.page(ui, &v);
                                });
                            });
                            ui.add_space(32.);
                        });
                });
            });
        self.overlays(ctx, &v);
        self.toasts(ctx, &v);
    }
}

fn install(ctx: &Context) {
    crate::theme::install(ctx);
}

pub fn logo(ui: &Ui, r: Rect) {
    let p = ui.painter();
    p.rect_filled(r, (r.width() * 0.24) as u8, ACCENT);
    let s = r.width();
    let pts = [
        (0.24, 0.34),
        (0.37, 0.70),
        (0.5, 0.42),
        (0.63, 0.70),
        (0.76, 0.34),
    ]
    .map(|(x, y)| pos2(r.left() + x * s, r.top() + y * s));
    p.add(egui::Shape::line(
        pts.to_vec(),
        Stroke::new(s * 0.085, Color32::WHITE),
    ));
}

fn failure_note(ui: &mut Ui, v: &View, s: &Site) {
    if !s.active
        && !v.busy.contains(&s.uuid)
        && let Some(why) = v.failures.get(&s.uuid)
    {
        label(ui, text("· Connect failed", 12., Weight::Medium, DANGER)).on_hover_text(why);
    }
}

fn kind_name(k: VpnKind) -> &'static str {
    match k {
        VpnKind::WireGuard => "WireGuard",
        VpnKind::Vpn => "VPN",
    }
}

fn probe_ms(p: &Probe<f32>) -> String {
    match p {
        Probe::Ok(ms) => format!("{ms:.0} ms"),
        Probe::Failed(e) => e.clone(),
    }
}

fn ping_text(p: &Probe<crate::network::Ping>) -> String {
    match p {
        Probe::Ok(p) if p.loss_pct > 0. => {
            format!("{:.1} ms · {} loss", p.avg_ms, format_pct(p.loss_pct))
        }
        Probe::Ok(p) if p.avg_ms < 0.1 => "<0.1 ms".into(),
        Probe::Ok(p) => format!("{:.1} ms", p.avg_ms),
        Probe::Failed(e) => e.clone(),
    }
}

fn probe_color(p: Option<&Probe<f32>>) -> Color32 {
    match p {
        Some(Probe::Ok(_)) => TEXT,
        Some(Probe::Failed(_)) => DANGER,
        None => TEXT_3,
    }
}

/// For status dots and pills: a pass, a failure, or nothing measured.
fn status_color<T>(p: Option<&Probe<T>>) -> Color32 {
    match p {
        Some(Probe::Ok(_)) => SUCCESS,
        Some(Probe::Failed(_)) => DANGER,
        None => TEXT_3,
    }
}

fn probe_color_ping(p: Option<&Probe<crate::network::Ping>>) -> Color32 {
    match p {
        Some(Probe::Ok(p)) if p.loss_pct >= 20. => WARNING,
        Some(Probe::Ok(_)) => TEXT,
        Some(Probe::Failed(_)) => TEXT_2,
        None => TEXT_3,
    }
}

fn online_line(v: &View) -> String {
    let mut parts = Vec::new();
    match (&v.link.kind, &v.link.wifi) {
        (LinkKind::Wifi, Some(w)) => parts.push(format!("Wi-Fi {}", w.ssid)),
        (LinkKind::Ethernet, _) => parts.push("Ethernet".into()),
        _ if !v.link.device.is_empty() => parts.push(v.link.device.clone()),
        _ => {}
    }
    let active: Vec<String> = v.active().map(|s| s.name.clone()).collect();
    if !active.is_empty() {
        parts.push(format!("VPN active · {}", active.join(", ")));
    }
    if let Some(Probe::Ok(ms)) = v.checks.as_ref().map(|c| &c.internet_ms) {
        parts.push(format!("{ms:.0} ms to the internet"));
    }
    if parts.is_empty() {
        "Internet reachable".into()
    } else {
        parts.join(" · ")
    }
}

fn bytes(n: u64) -> String {
    let n = n as f64;
    if n >= 1e9 {
        format!("{:.2} GB", n / 1e9)
    } else if n >= 1e6 {
        format!("{:.1} MB", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.0} kB", n / 1e3)
    } else {
        format!("{n:.0} B")
    }
}

fn grid(ui: &mut Ui, rows: &[(&str, String)]) {
    if ui.available_width() < 650. {
        for (key, value) in rows {
            widgets::kv_row(ui, key, value, true);
        }
        return;
    }
    let half = rows.len().div_ceil(2);
    ui.columns(2, |cols| {
        for (i, (k, val)) in rows.iter().enumerate() {
            let col = &mut cols[if i < half { 0 } else { 1 }];
            widgets::kv_row(col, k, val, true);
        }
    });
}

fn description(ui: &mut Ui, value: &str) {
    ui.add(egui::Label::new(text(value, 13., Weight::Regular, TEXT_2)).wrap());
}

fn banner(ui: &mut Ui, color: Color32, msg: &str) {
    Frame::new()
        .fill(tint(color, 22))
        .stroke(Stroke::new(1.0_f32, tint(color, 70)))
        .corner_radius(R_MD)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(14., 18.), Sense::hover());
                widgets::icon_at(ui, r.center(), Icon::Alert, 14., color);
                ui.add(
                    egui::Label::new(text(msg, 13., Weight::Regular, TEXT))
                        .wrap()
                        .selectable(false),
                );
            });
        });
}

fn signal_bars(ui: &mut Ui, pct: u8) {
    let (r, resp) = ui.allocate_exact_size(vec2(22., 16.), Sense::hover());
    let lit = match pct {
        0..=24 => 1,
        25..=49 => 2,
        50..=74 => 3,
        _ => 4,
    };
    for i in 0..4 {
        let h = 4. + i as f32 * 3.5;
        let bar = Rect::from_min_size(
            pos2(r.left() + i as f32 * 5.5, r.bottom() - h),
            vec2(3.5, h),
        );
        ui.painter()
            .rect_filled(bar, 1, if i < lit { TEXT } else { white(40) });
    }
    resp.on_hover_text(format!("Signal {pct}%"));
}

fn setting_row(ui: &mut Ui, title: &str, detail: &str, on: &mut bool, enabled: bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.set_min_height(48.);
        let width = (ui.available_width() - 48.).max(1.);
        widgets::row_text(ui, |ui| {
            ui.set_max_width(width);
            label(
                ui,
                text(
                    title,
                    13.,
                    Weight::Medium,
                    if enabled { TEXT } else { TEXT_DISABLED },
                ),
            );
            ui.add(egui::Label::new(text(detail, 12., Weight::Regular, TEXT_3)).wrap());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                changed = widgets::toggle(ui, on, title).changed();
            });
        });
    });
    changed
}
