// A separate, supervised userspace node per saved account. Native profile
// switching and its route-change handling remain the system client's concern.
mod devices;
mod hosts;
mod recovery;
mod session;
use super::*;
use hosts::{HostBook, ViewMode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use session::{Event, Link, Session, Status};

const FILE: &str = "tailnets.json";

enum Tool {
    Snmp(u16),
    Ipmi(ipmi::Shortcut),
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Profile {
    id: String,
    name: String,
    auto: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hosts: Vec<std::net::Ipv4Addr>,
}

fn filter_text(value: &str) -> String {
    // A prefix can end in a Greek sigma that is medial in the full name.
    let lower = value.to_lowercase();
    if lower.contains('ς') {
        lower.replace('ς', "σ")
    } else {
        lower
    }
}

impl Profile {
    fn matches(&self, node: &Node, filter: &str) -> bool {
        filter.is_empty()
            || [
                &self.name,
                &node.status.user,
                &node.status.network,
                &node.status.ip,
            ]
            .iter()
            .any(|field| filter_text(field).contains(filter))
    }
}

#[derive(Default)]
struct Node {
    editor: Option<Editor>,
    expanded: bool,
    session: Option<Session>,
    crashed: bool,
    retried: bool,
    status: Status,
    links: Vec<Link>,
    interrupted: Vec<recovery::Interrupted>,
    reopen_id: u64,
    problem: String,
    watch_id: u64,
    speeds: VecDeque<(f32, f32)>,
    watch: String,
    path: String,
    latency: VecDeque<f32>,
    inventory: Option<hosts::Snapshot>,
    inventory_id: u64,
}

impl Node {
    fn sync_editor(&mut self, visible: bool) {
        let running = self.running();
        if let Some(edit) = &mut self.editor {
            if !running {
                edit.target.clear();
                edit.mode = ViewMode::Routes;
                edit.book = HostBook::default();
                edit.route_confirm = None;
            }
            if !visible || !self.expanded {
                edit.dismiss();
            } else if self.session.is_some() {
                edit.confirm = false;
            }
        }
    }

    fn indicator(&self) -> (&'static str, Color32) {
        match &self.session {
            None => ("Disconnected", TEXT_3),
            Some(s) if s.writer.is_none() => ("Stopping…", TEXT_2),
            _ if self.running() && !self.interrupted.is_empty() => {
                ("Connected · links interrupted", WARNING)
            }
            _ if self.running() => ("Connected", SUCCESS),
            _ => match self.status.state.as_str() {
                "NeedsLogin" if self.status.login.is_empty() => {
                    ("Waiting for sign-in link…", WARNING)
                }
                "NeedsLogin" => ("Sign-in required", WARNING),
                "NeedsMachineAuth" => ("Awaiting approval", WARNING),
                "Unavailable" | "Stopped" => ("Unavailable", WARNING),
                _ => ("Connecting…", ACCENT),
            },
        }
    }

    fn running(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.writer.is_some()) && self.status.state == "Running"
    }
    fn connect(&mut self, id: &str, ctx: &Context) {
        if self.session.is_none() {
            *self = Self {
                session: Some(Session::start(id.to_owned(), ctx.clone())),
                expanded: self.expanded,
                interrupted: std::mem::take(&mut self.interrupted),
                ..Default::default()
            };
        }
    }
    fn start_ping(&mut self, ip: &str, mut command: serde_json::Value) -> bool {
        let id = self.watch_id.wrapping_add(1);
        command["WatchID"] = json!(id);
        if !self.send(command) {
            return false;
        }
        self.clear_ping();
        self.watch_id = id;
        self.watch.push_str(ip);
        true
    }
    fn clear_ping(&mut self) {
        self.watch.clear();
        self.path.clear();
        self.latency.clear();
    }
    fn reset_samples(&mut self) {
        self.editor = None;
        self.inventory = None;
        self.clear_ping();
        self.speeds.clear();
    }
    fn disconnect(&mut self) {
        if let Some(s) = &mut self.session {
            s.stop()
        }
        self.interrupted.clear();
        self.status = Status::default();
        self.reset_samples();
    }
    fn send(&mut self, cmd: serde_json::Value) -> bool {
        let mut msg = cmd.to_string().into_bytes();
        msg.push(b'\n');
        if self
            .session
            .as_ref()
            .and_then(|s| s.writer.as_ref())
            .is_some_and(|w| w.try_send(msg).is_ok())
        {
            self.problem.clear();
            true
        } else {
            self.problem = "Account busy. Try again.".into();
            false
        }
    }
    fn can_restart(&self, auto: bool) -> bool {
        self.crashed && self.running() && auto && !self.retried
    }
    fn tick(&mut self, profile: &Profile, ctx: &Context) {
        while let Some(s) = &self.session {
            match s.events.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(_) => {
                    // Retry only a crashed, previously running, opted-in helper once.
                    // Never replay temporary routes or commands into the new process.
                    let recover = self.can_restart(profile.auto);
                    if s.writer.is_some() {
                        self.interrupt_links();
                        self.reset_reopens();
                    }
                    self.session = None;
                    self.status = Status::default();
                    self.reset_samples();
                    self.links.clear();
                    if recover {
                        self.connect(&profile.id, ctx);
                        self.retried = true;
                        self.problem =
                            "Restarting account. Reopen temporary links once connected.".into();
                    }
                    break;
                }
                Ok(_) if s.writer.is_none() => continue,
                Ok(Event::Crashed) => {
                    self.crashed = true;
                    self.problem = "The Tailscale helper stopped. Reconnect this account.".into();
                }
                Ok(Event::Error { request_id, error }) => {
                    if let Some(id) = request_id {
                        self.reopen_failed(id);
                    }
                    if !self.crashed {
                        self.problem = error
                    }
                }
                Ok(Event::Status(st)) => {
                    if st.state != "Running" {
                        self.interrupt_links();
                        self.reset_samples();
                    } else if let Some([rx, tx]) = st.rates {
                        self.speeds.push_back((rx, tx));
                        if self.speeds.len() > 60 {
                            self.speeds.pop_front();
                        }
                    }
                    if st.state == "Running" && self.status.state != "Running" {
                        self.problem.clear();
                    }
                    if self
                        .inventory
                        .as_ref()
                        .is_some_and(|snapshot| !snapshot.current(&st))
                    {
                        self.inventory = None;
                    }
                    self.status = st;
                }
                Ok(Event::Link(f)) => self.link_opened(f),
                Ok(Event::Closed {
                    closed,
                    interrupted,
                }) => self.link_closed(closed, interrupted),
                Ok(Event::Inventory {
                    request_id,
                    router_id,
                    inventory,
                    router,
                    hosts,
                    problem,
                }) => {
                    if let Some(snapshot) = &mut self.inventory
                        && snapshot.loading
                        && request_id == self.inventory_id
                        && snapshot.router_id == router_id
                        && snapshot.network == inventory
                        && snapshot.router == router
                    {
                        snapshot.rows = hosts.unwrap_or_default();
                        snapshot.problem = problem;
                        snapshot.loading = false;
                    }
                }
                Ok(Event::Stopped {
                    watch_stopped,
                    watch_id,
                }) => {
                    if watch_stopped && watch_id == self.watch_id {
                        self.clear_ping();
                    }
                }
                Ok(Event::Ping {
                    ping,
                    path,
                    ms,
                    watch_id,
                }) => {
                    if self.watch_id == watch_id && self.watch == ping {
                        self.path = path;
                        self.latency.push_back(ms as f32);
                        if self.latency.len() > 60 {
                            self.latency.pop_front();
                        }
                    }
                }
            }
        }
    }
}

struct RouteReview {
    router: String,
    ip: std::net::Ipv4Addr,
    subnet: String,
    recovered: bool,
}

struct Editor {
    book: HostBook,
    mode: ViewMode,
    search: String,
    device_page: usize,
    target: String,
    service: usize,
    port: u16,
    confirm: bool,
    route_confirm: Option<RouteReview>,
}

impl Editor {
    fn dismiss(&mut self) {
        self.confirm = false;
        self.route_confirm = None;
        self.book.dismiss();
    }
}
impl Default for Editor {
    fn default() -> Self {
        Self {
            book: HostBook::default(),
            mode: ViewMode::default(),
            search: String::new(),
            device_page: 0,
            target: String::new(),
            service: 0,
            port: SERVICES[0].1,
            confirm: false,
            route_confirm: None,
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    pub parallel: bool,
    pub(super) adding: bool,
    active_routes: HashSet<([u8; 32], std::net::IpAddr)>,
    profiles: Vec<Profile>,
    nodes: HashMap<String, Node>,
    reveal: Option<String>,
    name: String,
    query: String,
    error: String,
    invalid: bool,
    removing: Job<(String, Result<(), &'static str>)>,
    pending_removal: Option<String>,
    migration: Job<Result<(), &'static str>>,
}

fn valid(profiles: &[Profile]) -> bool {
    let mut ids = HashSet::new();
    profiles.iter().all(|p| {
        p.id.len() == 32
            && p.id
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            && ids.insert(&p.id)
            && !p.name.trim().is_empty()
            && p.name.chars().count() <= 48
            && !p.name.chars().any(char::is_control)
    })
}

impl Panel {
    pub(super) fn dismiss(&mut self) {
        for edit in self.nodes.values_mut().filter_map(|n| n.editor.as_mut()) {
            edit.dismiss();
        }
    }
    pub(super) fn stop_links(&mut self) {
        for node in self.nodes.values_mut().filter(|node| node.running()) {
            node.send(json!({"op":"close_all"}));
        }
        for edit in self
            .nodes
            .values_mut()
            .filter_map(|node| node.editor.as_mut())
        {
            edit.route_confirm = None;
        }
    }

    fn running_profiles(&self) -> impl Iterator<Item = (&Profile, &Node)> {
        self.profiles.iter().filter_map(|profile| {
            self.nodes
                .get(&profile.id)
                .filter(|node| node.running())
                .map(|node| (profile, node))
        })
    }

    pub(super) fn route_views(&self) -> Vec<(String, String, String, bool)> {
        let mut rows = Vec::new();
        for (profile, node) in self.running_profiles() {
            for peer in &node.status.peers {
                let router = if peer.name.is_empty() {
                    &peer.ip
                } else {
                    &peer.name
                };
                for route in &peer.routes {
                    rows.push((
                        profile.name.clone(),
                        router.clone(),
                        route.clone(),
                        peer.online,
                    ));
                }
            }
        }
        rows
    }

    pub(super) fn relayed_peers(&self) -> usize {
        self.running_profiles()
            .flat_map(|(_, node)| &node.status.peers)
            .filter(|peer| peer.path.contains("DERP") || peer.path.contains("relay"))
            .count()
    }

    pub(super) fn windows_routes(&self) -> impl Iterator<Item = (&str, std::net::IpAddr)> {
        self.profiles.iter().flat_map(|profile| {
            self.nodes
                .get(&profile.id)
                .into_iter()
                .flat_map(|node| &node.links)
                .filter(|link| link.service == "Windows")
                .map(move |link| (profile.name.as_str(), link.target))
        })
    }

    pub(super) fn load() -> Result<Vec<Profile>, String> {
        config::load_inventory(FILE)
    }

    pub(super) fn from_saved(ctx: &Context, saved: Result<Vec<Profile>, String>) -> Self {
        let mut panel = Self::default();
        match saved {
            Ok(rows) if valid(&rows) => {
                panel.profiles = rows;
                let dormant: Vec<_> = panel
                    .profiles
                    .iter()
                    .filter(|p| !p.auto)
                    .map(|p| p.id.clone())
                    .collect();
                if !dormant.is_empty() {
                    panel.migration.start(move || {
                        let mut result = Ok(());
                        for id in dormant {
                            if let Err(e) = session::migrate(&id) {
                                result = Err(e)
                            }
                        }
                        result
                    });
                }
                for p in &panel.profiles {
                    let mut n = Node::default();
                    if p.auto {
                        n.connect(&p.id, ctx)
                    }
                    panel.nodes.insert(p.id.clone(), n);
                }
                panel.parallel = !panel.profiles.is_empty();
            }
            _ => {
                panel.invalid = true;
                panel.error="Could not read saved Tailscale accounts. Check tailnets.json before making changes.".into()
            }
        }
        panel
    }
    fn save(&mut self, rows: Vec<Profile>) -> bool {
        if self.invalid || !valid(&rows) {
            return false;
        }
        if let Err(e) = config::save_json(FILE, &rows) {
            self.error = e;
            return false;
        }
        self.profiles = rows;
        if self.profiles.is_empty() {
            self.query.clear();
        }
        self.error.clear();
        true
    }
    pub(super) fn searchable(&self) -> impl Iterator<Item = (&str, &str)> {
        self.profiles
            .iter()
            .map(|p| (p.id.as_str(), p.name.as_str()))
    }

    pub(super) fn open_profile(&mut self, id: &str) {
        if self.profiles.iter().any(|p| p.id == id) {
            self.parallel = true;
            self.select(id);
        }
    }

    fn select(&mut self, id: &str) {
        if let Some(node) = self.nodes.get_mut(id) {
            if !self.query.is_empty()
                && let Some(profile) = self.profiles.iter().find(|p| p.id == id)
                && !profile.matches(node, &filter_text(self.query.trim()))
            {
                self.query.clear();
            }
            node.expanded = true;
            node.editor.get_or_insert_default();
            self.reveal = Some(id.into());
        }
    }
    fn add(&mut self, ctx: &Context) {
        let name = self.name.trim();
        if name.is_empty()
            || name.chars().any(char::is_control)
            || self
                .profiles
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(name))
        {
            self.error = "Use a unique account label.".into();
            return;
        }
        let mut bytes = [0u8; 16];
        if getrandom::fill(&mut bytes).is_err() {
            self.error = "Could not create a new account ID.".into();
            return;
        }
        let id = format!("{:032x}", u128::from_be_bytes(bytes));
        let mut rows = self.profiles.clone();
        rows.push(Profile {
            id: id.clone(),
            name: name.into(),
            auto: false,
            hosts: vec![],
        });
        if self.save(rows) {
            self.nodes.entry(id.clone()).or_default().connect(&id, ctx);
            self.select(&id);
            self.name.clear();
            self.adding = false;
        }
    }
    pub fn tick(&mut self, ctx: &Context, m: &Monitor, visible: bool) -> bool {
        if let Some(Err(e)) = self.migration.poll() {
            self.error = format!("An older account may still be unencrypted. {e}")
        }
        if let Some((id, result)) = self.removing.poll() {
            self.pending_removal = None;
            match result {
                Err(e) => self.error = e.into(),
                Ok(()) => {
                    let mut rows = self.profiles.clone();
                    rows.retain(|p| p.id != id);
                    if self.save(rows) {
                        self.nodes.remove(&id);
                        if self.reveal.as_ref() == Some(&id) {
                            self.reveal = None;
                        }
                    }
                }
            }
        }
        if self.removing.busy() || self.migration.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        for profile in &self.profiles {
            if let Some(node) = self.nodes.get_mut(&profile.id) {
                node.tick(profile, ctx);
                node.sync_editor(visible && self.parallel);
            }
        }
        let routes = self.nodes.iter().flat_map(|(id, n)| {
            n.links
                .iter()
                .filter(|f| f.service == "Windows")
                .map(move |f| {
                    (
                        *id.as_bytes()
                            .first_chunk::<32>()
                            .expect("validated account ID"),
                        f.target,
                    )
                })
        });
        let changed = routes.clone().count() != self.active_routes.len()
            || routes
                .clone()
                .any(|route| !self.active_routes.contains(&route));
        if changed {
            self.active_routes.clear();
            self.active_routes.extend(routes);
        }
        let mut state = m.lock();
        if changed {
            state.invalidate_checks();
        }
        let menu_changed = state.tailnet_menu.len() != self.profiles.len()
            || self
                .profiles
                .iter()
                .zip(&state.tailnet_menu)
                .any(|(p, (id, name, live))| {
                    p.id != *id || p.name != *name || self.nodes[&p.id].session.is_some() != *live
                });
        if menu_changed {
            state.tailnet_menu = self
                .profiles
                .iter()
                .map(|p| {
                    (
                        p.id.clone(),
                        p.name.clone(),
                        self.nodes[&p.id].session.is_some(),
                    )
                })
                .collect();
        }
        let request = state.tailnet_request.take();
        drop(state);
        if menu_changed {
            m.publish();
        }
        if changed {
            m.run_checks();
        }
        if let Some((id, connect)) = request
            && self.pending_removal.as_ref() != Some(&id)
            && let Some(n) = self.nodes.get_mut(&id)
        {
            if connect {
                n.connect(&id, ctx)
            } else {
                n.disconnect()
            }
            self.parallel = true;
            self.select(&id);
            return true;
        }
        false
    }
    pub(super) fn add_form_open(&self) -> bool {
        self.adding || self.profiles.is_empty()
    }
    pub(super) fn connected(&self) -> usize {
        self.nodes.values().filter(|node| node.running()).count()
    }
    pub(super) fn connected_summaries(&self) -> Vec<(String, String, String, Color32)> {
        self.profiles
            .iter()
            .filter_map(|p| {
                let n = self.nodes.get(&p.id)?;
                n.session.as_ref()?;
                let (state, color) = n.indicator();
                let detail = if n.running() && !n.status.ip.is_empty() {
                    format!("{}  ·  {state}", n.status.ip)
                } else {
                    state.to_owned()
                };
                Some((p.id.clone(), p.name.clone(), detail, color))
            })
            .collect()
    }

    pub(super) fn has_ipmi_shortcut(&self, shortcut: &ipmi::Shortcut) -> bool {
        self.nodes.get(&shortcut.account_id).is_some_and(|node| {
            node.running()
                && node.links.iter().any(|link| {
                    link.service == "IPMI"
                        && link.local == shortcut.local
                        && link.target == shortcut.remote.ip()
                        && link.port == shortcut.remote.port()
                })
        })
    }

    fn account(&mut self, ui: &mut Ui, index: usize) -> Option<Tool> {
        let p = &self.profiles[index];
        let id = p.id.clone();
        let n = self.nodes.get_mut(&id).unwrap();
        let (status, color) = n.indicator();
        let pending = self.pending_removal.as_ref() == Some(&id);
        let opened = n.expanded;
        let login = n.status.login.starts_with("https://login.tailscale.com/");
        let header = ui
            .horizontal(|ui| {
                let width = ui.available_width();
                let action = if login { 190. } else { 106. };
                let show_ip = n.running()
                    && width >= 550.
                    && n.status.ip.len() <= 15
                    && !n.status.ip.is_empty();
                let summary = if show_ip && width >= 710. {
                    format!(
                        "{}   ·   {} {}   ·   {status}",
                        n.status.ip,
                        n.status.peers.len(),
                        if n.status.peers.len() == 1 {
                            "device"
                        } else {
                            "devices"
                        }
                    )
                } else if show_ip {
                    format!("{}   ·   {status}", n.status.ip)
                } else {
                    status.to_owned()
                };
                let arrow = if opened { Icon::Down } else { Icon::Chevron };
                let row = ui
                    .allocate_ui_with_layout(
                        vec2(width - action, 30.),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(width - action);
                            nav_row(
                                ui,
                                Some(arrow),
                                &p.name,
                                opened,
                                Some((&summary, color)),
                                Some(color),
                            )
                            .response
                        },
                    )
                    .inner;
                if row.on_hover_text(&p.name).clicked() {
                    n.expanded = !opened;
                    if let Some(edit) = &mut n.editor {
                        edit.dismiss();
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pending {
                        ui.spinner();
                    } else if let Some(session) = &n.session {
                        if Button::new("Disconnect")
                            .size(Size::Small)
                            .enabled(session.writer.is_some())
                            .show(ui)
                            .clicked()
                        {
                            n.disconnect();
                        } else if login
                            && Button::primary("Sign in")
                                .size(Size::Small)
                                .icon(Icon::External)
                                .show(ui)
                                .clicked()
                        {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&n.status.login));
                        }
                    } else if Button::new("Connect").size(Size::Small).show(ui).clicked() {
                        n.connect(&id, ui.ctx());
                        if let Some(edit) = &mut n.editor {
                            edit.confirm = false;
                        }
                    }
                });
            })
            .response;
        if self.reveal.as_ref() == Some(&id) {
            header.scroll_to_me(Some(Align::Min));
            self.reveal = None;
        }
        if !n.problem.is_empty() {
            banner(ui, WARNING, &n.problem);
        }
        n.recovery(ui);
        let mut close = None;
        for f in n.links.iter().filter(|f| f.service == "Windows") {
            ui.push_id(f.local, |ui| {
                ui.horizontal_wrapped(|ui| {
                    label(ui, mono_text(format!("{}/32", f.target), 13., TEXT));

                    if Button::new("Open Proxmox")
                        .enabled(n.running())
                        .show(ui)
                        .clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(format!(
                            "https://{}:8006/",
                            f.target
                        )));
                    }
                    if Button::ghost(if n.running() {
                        "Remove route"
                    } else {
                        "Stopping…"
                    })
                    .enabled(n.running())
                    .show(ui)
                    .clicked()
                    {
                        close = Some(f.local)
                    }
                });
            });
        }
        if let Some(port) = close {
            n.send(json!({"op":"close","port":port}));
        }

        if !n.expanded {
            return None;
        }
        let running = n.running();
        let mut edit = n.editor.take().unwrap_or_default();
        let profile_name = p.name.clone();
        // A recovered route has its own target. Keep any in-progress import
        // and its subnet selection independent of the confirmation.
        if let Some(review) = &edit.route_confirm
            && review.recovered
            && n.confirm_route(ui, &profile_name, review)
        {
            edit.route_confirm = None;
        }
        let prev_auto = p.auto;
        let mut auto = prev_auto;
        let user = n.status.user.clone();
        let network = n.status.network.clone();
        let has_session = n.session.is_some();
        let result = egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 22,
                right: 0,
                top: 2,
                bottom: 4,
            })
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(!pending, |ui| {
                        widgets::checkbox(ui, &mut auto, "Connect on startup");
                    });
                    if running {
                        let info = if !user.is_empty() && !user.eq_ignore_ascii_case(&profile_name)
                        {
                            format!("Signed in as {user}  ·  {network}")
                        } else {
                            network.clone()
                        };
                        if !info.is_empty() {
                            ui.add_space(6.);
                            label(ui, text(&info, 12., Weight::Regular, TEXT_2))
                                .on_hover_text(&info);
                        }
                    } else if !has_session
                        && Button::ghost("Remove")
                            .size(Size::Small)
                            .enabled(!self.removing.busy() && !pending)
                            .show(ui)
                            .clicked()
                    {
                        edit.confirm = true;
                    }
                });
                ui.add_space(4.);
                if edit.confirm && !has_session {
                    description(
                        ui,
                        "Remove this local sign-in and saved IPs? The device stays registered in Tailscale.",
                    );
                    ui.horizontal_wrapped(|ui| {
                        if Button::danger("Remove from Waypoint")
                            .enabled(!self.removing.busy())
                            .show(ui)
                            .clicked()
                        {
                            self.pending_removal = Some(id.clone());
                            edit.confirm = false;
                            let key = id.clone();
                            self.removing
                                .start(move || (key.clone(), session::forget(&key)));
                        }
                        if Button::ghost("Cancel").show(ui).clicked() {
                            edit.confirm = false;
                        }
                    });
                }
                if auto != prev_auto {
                    let mut rows = self.profiles.clone();
                    rows[index].auto = auto;
                    self.save(rows);
                }
                if running {
                    self.tools(ui, &id, &mut edit)
                } else {
                    None
                }
            })
            .inner;
        self.nodes.get_mut(&id).unwrap().editor = Some(edit);
        result
    }
}

const SERVICES: [(&str, u16); 7] = [
    ("Proxmox", 8006),
    ("HTTPS", 443),
    ("HTTP", 80),
    ("SSH", 22),
    ("RDP", 3389),
    ("SNMP", 161),
    ("IPMI", 623),
];

fn spark(ui: &mut Ui, values: impl Iterator<Item = f32>, color: Color32) {
    let samples: Vec<_> = values.collect();
    let peak = samples.iter().copied().fold(0.001_f32, f32::max);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().max(1.), 36.), Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.bottom(), Stroke::new(1_f32, TEXT_3));
    let mut last = None;
    for (i, v) in samples.iter().enumerate() {
        if *v < 0. {
            last = None;
            continue;
        }
        let pt = pos2(
            rect.right() - (samples.len() - i - 1) as f32 * rect.width() / 60.,
            rect.bottom() - v * 32. / peak,
        );
        if let Some(start) = last {
            ui.painter()
                .line_segment([start, pt], Stroke::new(1.5_f32, color));
        } else {
            ui.painter().circle_filled(pt, 2., color);
        }
        last = Some(pt)
    }
}

fn traffic(ui: &mut Ui, n: &Node) {
    fn caption(ui: &mut Ui, value: &str) {
        ui.add(egui::Label::new(text(value, 13., Weight::Regular, TEXT_2)).truncate())
            .on_hover_text(value);
    }
    let rate = |i: usize| {
        n.speeds
            .back()
            .map_or_else(|| "—".into(), |&(rx, tx)| format_rate([rx, tx][i]))
    };
    ui.columns(3, |cols| {
        caption(&mut cols[0], &format!("Receive   {}", rate(0)));
        spark(&mut cols[0], n.speeds.iter().map(|v| v.0), SUCCESS);
        caption(&mut cols[1], &format!("Send   {}", rate(1)));
        spark(&mut cols[1], n.speeds.iter().map(|v| v.1), ACCENT);
        let ms = match n.latency.back() {
            Some(v) if *v >= 0. => format!("{v:.1} ms  {}", n.path),
            Some(_) => "No reply".into(),
            None => "Waiting…".into(),
        };
        caption(
            &mut cols[2],
            if n.watch.is_empty() {
                "Ping a host or peer"
            } else {
                &ms
            },
        );
        if !n.watch.is_empty() {
            spark(&mut cols[2], n.latency.iter().copied(), WARNING);
        }
    });
}

impl Panel {
    fn show(&mut self, ui: &mut Ui) -> Option<Tool> {
        if self.add_form_open() {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let input = ui.add_sized(
                        // The same height as the button beside it.
                        egui::vec2(200., 28.),
                        crate::widgets::edit(
                            egui::TextEdit::singleline(&mut self.name)
                                .hint_text("Account label")
                                .char_limit(48)
                                .margin(egui::Margin::symmetric(8, 6)),
                        ),
                    );
                    if Button::primary("Add account")
                        .enabled(!self.invalid && !self.name.trim().is_empty())
                        .show(ui)
                        .clicked()
                        || (!self.invalid
                            && input.lost_focus()
                            && ui.input(|i| i.key_pressed(Key::Enter)))
                    {
                        self.add(ui.ctx())
                    }
                    if !self.profiles.is_empty() && Button::ghost("Cancel").show(ui).clicked() {
                        self.name.clear();
                        self.adding = false;
                        self.error.clear();
                    }
                });
                description(ui, "Signing in registers a new Tailscale device.");
            });
            ui.add_space(8.);
        }
        if !self.error.is_empty() {
            banner(ui, WARNING, &self.error);
        }
        ui.set_max_width(ui.available_width().min(980.));
        if self.profiles.is_empty() {
            return None;
        }
        let mut action = None;
        let connected = self.connected();
        let total = self.profiles.len();
        if total >= 4 || !self.query.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.add(crate::widgets::edit(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("Filter accounts…")
                        .desired_width(240.)
                        .char_limit(64),
                ));
                if !self.query.is_empty()
                    && Button::ghost("Clear").size(Size::Small).show(ui).clicked()
                {
                    self.query.clear();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    label(
                        ui,
                        text(
                            format!(
                                "{connected} connected  ·  {total} {}",
                                if total == 1 { "account" } else { "accounts" }
                            ),
                            12.,
                            Weight::Regular,
                            TEXT_2,
                        ),
                    );
                });
            });
            ui.add_space(6.);
        }
        let filter = filter_text(self.query.trim());
        let mut shown = 0usize;
        for index in 0..self.profiles.len() {
            let p = &self.profiles[index];
            if !p.matches(&self.nodes[&p.id], &filter) {
                continue;
            }
            let key = ui.make_persistent_id(("tailnet", &p.id));
            let was_expanded = self.nodes.get(&p.id).is_some_and(|n| n.expanded);
            if shown > 0 {
                widgets::divider(ui);
                if was_expanded {
                    ui.add_space(4.);
                }
            }
            shown += 1;
            if let Some(tool) = ui.push_id(key, |ui| self.account(ui, index)).inner {
                action = Some(tool);
            }
            if was_expanded {
                ui.add_space(8.);
            }
        }
        if shown == 0 {
            ui.add_space(8.);
            description(ui, "No accounts match this filter.");
        }
        action
    }
    fn tools(&mut self, ui: &mut Ui, id: &str, edit: &mut Editor) -> Option<Tool> {
        ui.horizontal_wrapped(|ui| {
            if widgets::segmented(
                ui,
                &mut edit.mode,
                &[
                    (ViewMode::Routes, "Private routes"),
                    (ViewMode::Peers, "Devices"),
                    (ViewMode::Traffic, "Traffic"),
                ],
            ) {
                edit.route_confirm = None;
            }
            if edit.mode == ViewMode::Routes {
                ui.add_space(6.);
                if Button::new(if edit.book.open {
                    "Close import"
                } else {
                    "Import IPs"
                })
                .size(Size::Small)
                .show(ui)
                .clicked()
                {
                    edit.book.open = !edit.book.open;
                }
            }
            if edit.mode == ViewMode::Peers {
                ui.add_space(6.);
                let filter = ui.add(crate::widgets::edit(
                    egui::TextEdit::singleline(&mut edit.search)
                        .hint_text("Filter devices and routes")
                        .desired_width(245.)
                        .char_limit(160),
                ));
                if !edit.search.is_empty()
                    && Button::ghost("Clear").size(Size::Small).show(ui).clicked()
                {
                    edit.search.clear();
                    edit.device_page = 0;
                } else if filter.changed() {
                    edit.device_page = 0;
                }
            }
        });
        ui.add_space(6.);
        match edit.mode {
            ViewMode::Peers => {
                self.devices(ui, id, edit);
                None
            }
            ViewMode::Traffic => {
                let n = self.nodes.get_mut(id).unwrap();
                if !n.watch.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        if Button::new(&format!("Stop ping · {}", n.watch))
                            .size(Size::Small)
                            .show(ui)
                            .clicked()
                            && n.send(json!({"op":"unwatch"}))
                        {
                            n.clear_ping();
                        }
                    });
                }
                traffic(ui, n);
                None
            }
            ViewMode::Routes => {
                self.hosts(ui, id, edit);
                let entry = ui.next_widget_position();
                let result = self.detail(ui, id, edit);
                self.saved_list(ui, id, edit, entry);
                result
            }
        }
    }
    fn detail(&mut self, ui: &mut Ui, id: &str, edit: &mut Editor) -> Option<Tool> {
        let mut tool = None;
        card(ui, |ui| {
            if let Some(p) = self.profiles.iter().find(|p| p.id == id)
                && let Some(n) = self.nodes.get_mut(&p.id)
                && n.running()
            {
                let host = edit
                    .target
                    .trim()
                    .parse::<std::net::Ipv4Addr>()
                    .ok()
                    .filter(|ip| {
                        hosts::route(&n.status, *ip).is_some_and(|(cidr, _)| {
                            edit.book.filter.is_empty() || edit.book.filter == cidr
                        })
                    });
                let can_open = hosts::can_open(&n.status, edit.target.trim(), &edit.book.filter);

                ui.horizontal_wrapped(|ui| {
                    let input = egui::TextEdit::singleline(&mut edit.target)
                        .hint_text("Private IP or peer name");
                    ui.add(crate::widgets::edit(input.desired_width(200.).char_limit(254)));
                    let before = edit.service;
                    egui::ComboBox::from_id_salt("tailnet-service")
                    .icon(crate::widgets::dropdown_icon)
                        .width(96.)
                        .selected_text(SERVICES[before].0)
                        .show_ui(ui, |ui| {
                            for (idx, (s, _)) in SERVICES.iter().enumerate() {
                                ui.selectable_value(&mut edit.service, idx, *s);
                            }
                        });
                    if before != edit.service {
                        edit.port = SERVICES[edit.service].1;
                    }
                    ui.add(
                        egui::DragValue::new(&mut edit.port)
                            .range(1..=65535)
                            .prefix("Port "),
                    );
                    if Button::primary("Create shortcut")
                        .tooltip(
                            "Other programs on this computer can use the shortcut until closed.",
                        )
                        .enabled(can_open)
                        .show(ui)
                        .clicked()
                    {
                        let service = SERVICES[edit.service].0;
                        let target = edit.target.trim();
                        let route = target.parse().ok().and_then(|ip| hosts::binding(&n.status, ip));
                        let subnet = route.map(|(cidr, _)| cidr);
                        let router = route.map(|(_, peer)| &peer.router_id);
                        n.send(
                            json!({"op":"open","target":target,"service":service,"port":edit.port,"subnet":subnet,"routerID":router}),
                        );
                    }
                    if let Some(ip) = host
                        && !p.hosts.contains(&ip)
                        && Button::new("Save IP").size(Size::Small).show(ui).clicked()
                    {
                        edit.book.save = Some(ip);
                    }
                    if Button::new("Ping")
                        .size(Size::Small)
                        .enabled(host.is_some())
                        .tooltip("Ping selected host")
                        .show(ui)
                        .clicked()
                        && let Some(ip) = host
                        && let Some((subnet, peer)) = hosts::binding(&n.status, ip)
                    {
                        let ip = ip.to_string();
                        if n.start_ping(&ip,json!({"op":"icmp","target":ip,"subnet":subnet,"routerID":peer.router_id})) {
                            edit.mode = ViewMode::Traffic;
                            edit.route_confirm = None;
                        }
                    }
                    if cfg!(windows)
                        && Button::new("Route in Windows")
                            .size(Size::Small)
                            .enabled(host.is_some())
                            .show(ui)
                            .clicked()
                        && let Some(ip) = host
                        && let Some((subnet, peer)) = hosts::binding(&n.status, ip)
                    {
                        edit.route_confirm = Some(RouteReview {
                            router: peer.router_id.clone(),
                            ip,
                            subnet: subnet.to_owned(),
                            recovered: false,
                        });
                    }
                });
                if let Some(ip) = host {
                    if let Some((cidr, router)) = hosts::route(&n.status, ip) {
                        let route_text = format!("{cidr}  ·  {router}");
                        label(ui, text(&route_text, 12., Weight::Medium, TEXT_2))
                            .on_hover_text(&route_text);
                    }
                } else if !can_open && !edit.target.trim().is_empty() {
                    description(ui, "No available route or online peer matches this target.");
                }
                if let Some(review) = &edit.route_confirm
                    && !review.recovered
                    && (host != Some(review.ip)
                        || edit.target.trim().parse::<std::net::Ipv4Addr>().ok() != Some(review.ip)
                        || n.confirm_route(ui, &p.name, review))
                {
                    edit.route_confirm = None;
                }
                let active_shortcuts = n.links.iter().filter(|f| f.service != "Windows").count();
                if active_shortcuts > 0 {
                    ui.add_space(8.);
                    widgets::divider(ui);
                    ui.add_space(4.);
                    ui.horizontal(|ui| {
                        label(
                            ui,
                            text(
                                format!("Active shortcuts ({active_shortcuts})"),
                                12.,
                                Weight::Semibold,
                                TEXT_2,
                            ),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let hint = if n
                                .links
                                .iter()
                                .any(|f| f.service.starts_with("HTTP") || f.service == "Proxmox")
                            {
                                "Localhost only until closed  ·  Use separate browser profiles"
                            } else {
                                "Localhost only until closed"
                            };
                            label(ui, text(hint, 11., Weight::Regular, TEXT_2)).on_hover_text(
                                "Other local programs can use these shortcuts until closed. Use a separate browser profile per account. Redirects can leave the shortcut. If the certificate name differs, stop and use the site’s trusted address.",
                            );
                        });
                    });
                }
                let mut close = None;
                for f in n.links.iter().filter(|f| f.service != "Windows") {
                    ui.push_id(f.local, |ui| {
                        ui.horizontal(|ui| {
                            let detail =
                                format!("{}  ·  {}  ·  port {}", f.service, f.target, f.port);
                            ui.allocate_ui_with_layout(
                                vec2(260., 28.),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    label(ui, text(detail, 13., Weight::Semibold, TEXT));
                                },
                            );
                            let endpoint = format!("127.0.0.1:{}", f.local);
                            if Button::ghost(&endpoint)
                                .size(Size::Small)
                                .tooltip("Copy local endpoint")
                                .show(ui)
                                .clicked()
                            {
                                ui.ctx().copy_text(endpoint.clone())
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if Button::ghost("Close").size(Size::Small).show(ui).clicked() {
                                    close = Some(f.local)
                                }
                                if Button::new("Open").size(Size::Small).show(ui).clicked() {
                                    match f.service.as_str() {
                                        "Proxmox" | "HTTPS" | "HTTP" => {
                                            let scheme =
                                                if f.service == "HTTP" { "http" } else { "https" };
                                            let account = &p.id[..10];
                                            let port = f.local;
                                            let url = format!(
                                                "{scheme}://wp-{account}-{port}.localhost:{port}/"
                                            );
                                            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                                        }
                                        "SNMP" => tool = Some(Tool::Snmp(f.local)),
                                        "IPMI" => {
                                            tool = Some(Tool::Ipmi(ipmi::Shortcut {
                                                account_id: p.id.clone(),
                                                account: p.name.clone(),
                                                remote: (f.target, f.port).into(),
                                                local: f.local,
                                            }));
                                        }
                                        _ => {
                                            let alias = format!(
                                                "waypoint-{}-{}-{}",
                                                p.id, f.target, f.port
                                            );
                                            if !system::tailnet_client(&f.service, f.local, &alias)
                                            {
                                                n.problem =
                                                    "Copy the endpoint to use your preferred client."
                                                        .into();
                                            }
                                        }
                                    }
                                }
                            });
                        });
                    });
                }
                if let Some(port) = close {
                    n.send(json!({"op":"close","port":port}));
                }
            }
        });
        if let Some(ip) = edit.book.save.take() {
            self.save_hosts(id, edit, [ip]);
        }
        tool
    }
}
impl Desktop {
    pub(super) fn parallel_accounts(&mut self, ui: &mut Ui) {
        if let Some(tool) = self.tailnets.show(ui) {
            let opened = match tool {
                Tool::Snmp(port) => self.switches.shortcut(port).then_some(Page::Switches),
                Tool::Ipmi(shortcut) => self.ipmi.shortcut(shortcut).then_some(Page::Ipmi),
            };
            if let Some(page) = opened {
                self.go(page)
            } else {
                self.m.info(
                    "Finish the active session before changing devices.",
                    Tone::Info,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(ctx: &Context, panel: &mut Panel, events: Vec<egui::Event>) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Default::default(), vec2(470., 600.))),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(Frame::NONE)
                .show(ctx, |ui| {
                    panel.show(ui);
                    assert!(ui.min_rect().width() <= 471.);
                });
        })
    }

    fn row_pos(output: &egui::FullOutput, label: &str, nth: usize) -> egui::Pos2 {
        output
            .shapes
            .iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.job.text == label
                {
                    Some(pos2(
                        t.pos.x + t.galley.size().x * 0.5,
                        t.pos.y + t.galley.size().y * 0.5,
                    ))
                } else {
                    None
                }
            })
            .nth(nth)
            .unwrap_or_else(|| panic!("row label {label:?} #{nth} not found"))
    }

    fn click(ctx: &Context, panel: &mut Panel, pos: egui::Pos2) -> egui::FullOutput {
        for pressed in [true, false] {
            draw(
                ctx,
                panel,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        draw(ctx, panel, vec![])
    }

    #[test]
    fn account_filter_survives_removal_and_reveals_a_hidden_selection() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut panel = Panel {
            query: "north".into(),
            ..Default::default()
        };
        for name in ["East", "West", "South", "North"] {
            panel.profiles.push(Profile {
                id: name.into(),
                name: name.into(),
                auto: false,
                hosts: vec![],
            });
            panel.nodes.insert(name.into(), Node::default());
        }
        let out = draw(&ctx, &mut panel, vec![]);
        row_pos(&out, "North", 0);
        panel.profiles.pop();
        panel.nodes.remove("North");
        let out = draw(&ctx, &mut panel, vec![]);
        row_pos(&out, "No accounts match this filter.", 0);
        let out = click(&ctx, &mut panel, row_pos(&out, "Clear", 0));
        assert!(panel.query.is_empty());
        for name in ["East", "West", "South"] {
            row_pos(&out, name, 0);
        }
        panel.query = "west".into();
        panel.open_profile("West");
        assert_eq!(panel.query, "west");
        panel.open_profile("East");
        assert!(panel.query.is_empty() && panel.nodes["East"].expanded);
        let out = draw(&ctx, &mut panel, vec![]);
        row_pos(&out, "East", 0);
        assert!(panel.reveal.is_none());
    }

    fn peer_status(count: usize) -> Status {
        Status {
            state: "Running".into(),
            network: "example.test".into(),
            peers: (0..count)
                .map(|i| session::Peer {
                    addresses: vec![],
                    router_id: format!("peer-{i}"),
                    name: format!("server-{i:04}.example.test"),
                    ip: format!("100.64.{}.{}", i / 256, i % 256),
                    online: true,
                    path: "Direct".into(),
                    routes: vec![format!("10.{}.{}.0/24", i / 256, i % 256)],
                })
                .collect(),
            ..Default::default()
        }
    }

    fn with_peers(count: usize) -> Panel {
        let mut panel = Panel::default();
        panel.profiles.push(Profile {
            id: "id".into(),
            name: "Office".into(),
            auto: false,
            hosts: vec![],
        });
        panel.nodes.insert(
            "id".into(),
            Node {
                session: Some(Session::fixture()),
                status: peer_status(count),
                ..Default::default()
            },
        );
        panel
    }

    #[test]
    fn greek_prefixes_match_account_and_device_names() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut panel = with_peers(2);
        panel.profiles[0].name = "ΚΟΣΜΟΣ".into();
        panel.query = "ΚΟΣ".into();
        panel.open_profile("id");
        assert_eq!(panel.query, "ΚΟΣ");
        row_pos(&draw(&ctx, &mut panel, vec![]), "Disconnect", 0);

        panel.query.clear();
        panel.profiles[0].name = "Office".into();
        let node = panel.nodes.get_mut("id").unwrap();
        node.status.peers[0].name = "ΚΟΣΜΟΣ".into();
        node.editor.as_mut().unwrap().mode = ViewMode::Peers;
        for query in ["ΚΟΣ", "κος", "κοσ"] {
            panel
                .nodes
                .get_mut("id")
                .unwrap()
                .editor
                .as_mut()
                .unwrap()
                .search = query.into();
            row_pos(&draw(&ctx, &mut panel, vec![]), "100.64.0.0", 0);
        }
    }

    #[test]
    fn device_pages_filter_the_whole_snapshot_and_clamp_after_an_update() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut panel = with_peers(5000);
        panel.select("id");
        let node = panel.nodes.get_mut("id").unwrap();
        node.editor.as_mut().unwrap().mode = ViewMode::Peers;
        let out = draw(&ctx, &mut panel, vec![]);
        row_pos(&out, "1–25 of 5000", 0);
        let out = click(&ctx, &mut panel, row_pos(&out, "Next", 0));
        row_pos(&out, "26–50 of 5000", 0);
        row_pos(&out, "server-0025.example.test", 0);
        let node = panel.nodes.get_mut("id").unwrap();
        node.editor.as_mut().unwrap().search = "10.19.135.0/24".into();
        let out = draw(&ctx, &mut panel, vec![]);
        row_pos(&out, "server-4999.example.test", 0);
        let node = panel.nodes.get_mut("id").unwrap();
        assert_eq!(node.editor.as_ref().unwrap().device_page, 0);
        node.status = Status {
            state: "Running".into(),
            ..Default::default()
        };
        let out = draw(&ctx, &mut panel, vec![]);
        row_pos(&out, "No matching devices.", 0);
    }

    #[test]
    fn only_interrupted_links_can_be_reopened_and_each_waits_for_its_own_reply() {
        let ctx = Context::default();
        let mut panel = with_peers(1);
        let (events, queue) = std::sync::mpsc::sync_channel(8);
        let (commands, rx) = std::sync::mpsc::sync_channel(8);
        let node = panel.nodes.get_mut("id").unwrap();
        let session = node.session.as_mut().unwrap();
        session.events = queue;
        session.writer = Some(commands);
        let send = |message| {
            events
                .send(serde_json::from_value(message).unwrap())
                .unwrap()
        };
        let next_request = || {
            let cmd: serde_json::Value = serde_json::from_slice(&rx.try_recv().unwrap()).unwrap();
            cmd["RequestID"].as_u64().unwrap()
        };
        for local in 32000..32003 {
            send(json!({"Local":local, "Target":"100.64.0.0", "Service":"SSH", "Port":22}));
        }
        send(json!({"Closed":32000}));
        send(json!({"Closed":32001, "Interrupted":true}));
        send(json!({"Closed":32002, "Interrupted":true}));
        let mut offline = peer_status(1);
        offline.peers[0].online = false;
        events.send(Event::Status(offline)).unwrap();
        node.tick(&panel.profiles[0], &ctx);
        assert!(node.running() && node.links.is_empty());
        assert_eq!(node.interrupted.len(), 2);
        node.reopen(0);
        assert!(rx.try_recv().is_err());
        events.send(Event::Status(peer_status(1))).unwrap();
        node.tick(&panel.profiles[0], &ctx);
        node.reopen(0);
        node.reopen(1);
        let first = next_request();
        let second = next_request();
        assert_ne!(first, second);
        send(json!({"Error":"The selected ping route is no longer available."}));
        send(json!({"Error":"Open failed.", "RequestID":first}));
        node.tick(&panel.profiles[0], &ctx);
        node.reopen(1);
        assert!(rx.try_recv().is_err());
        node.reopen(0);
        let retry = next_request();
        send(
            json!({"Local":32003, "Target":"100.64.0.0", "Service":"SSH", "Port":22, "RequestID":second}),
        );
        node.tick(&panel.profiles[0], &ctx);
        assert_eq!(node.interrupted.len(), 1);
        node.reopen(0);
        assert!(rx.try_recv().is_err());
        send(
            json!({"Local":32004, "Target":"100.64.0.0", "Service":"SSH", "Port":22, "RequestID":retry}),
        );
        node.tick(&panel.profiles[0], &ctx);
        assert!(node.interrupted.is_empty());
        assert_eq!(node.links.len(), 2);
    }

    #[test]
    fn reviewing_an_interrupted_route_preserves_an_import_on_another_subnet() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut panel = with_peers(2);
        panel.select("id");
        let node = panel.nodes.get_mut("id").unwrap();
        node.links.push(Link {
            local: 1,
            target: "10.0.0.8".parse().unwrap(),
            service: "Windows".into(),
            port: 8006,
            request_id: None,
        });
        node.link_closed(1, true);
        let edit = node.editor.as_mut().unwrap();
        edit.book.open = true;
        edit.book.filter = "10.0.1.0/24".into();
        edit.book.paste = "10.0.1.8".into();
        edit.target = "10.0.1.9".into();
        let out = draw(&ctx, &mut panel, vec![]);
        let out = click(&ctx, &mut panel, row_pos(&out, "Select all", 0));
        row_pos(&out, "Save selected (1)", 0);
        panel.nodes.get_mut("id").unwrap().reopen(0);
        let out = draw(&ctx, &mut panel, vec![]);
        let out = click(&ctx, &mut panel, row_pos(&out, "Cancel", 0));
        row_pos(&out, "Save selected (1)", 0);
        let edit = panel.nodes["id"].editor.as_ref().unwrap();
        assert!(edit.route_confirm.is_none() && edit.book.open);
        assert_eq!(edit.book.paste, "10.0.1.8");
        assert_eq!(edit.book.filter, "10.0.1.0/24");
        assert_eq!(edit.target, "10.0.1.9");
    }

    #[test]
    fn interrupted_shortcut_and_route_need_individual_reopening() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut panel = with_peers(1);
        let (events, queue) = std::sync::mpsc::sync_channel(8);
        let (commands, rx) = std::sync::mpsc::sync_channel(8);
        let node = panel.nodes.get_mut("id").unwrap();
        let session = node.session.as_mut().unwrap();
        session.events = queue;
        session.writer = Some(commands);
        let shortcut = |local| Link {
            request_id: None,
            local,
            target: "100.64.0.0".parse().unwrap(),
            service: "SSH".into(),
            port: 2222,
        };
        let route = || Link {
            request_id: None,
            local: 1,
            target: "10.0.0.8".parse().unwrap(),
            service: "Windows".into(),
            port: 8006,
        };
        node.links.extend([shortcut(32000), route()]);
        for _ in 0..2 {
            events
                .send(Event::Status(Status {
                    state: "Unavailable".into(),
                    ..Default::default()
                }))
                .unwrap();
        }
        events.send(Event::Status(peer_status(1))).unwrap();
        node.tick(&panel.profiles[0], &ctx);
        assert!(node.running() && node.links.is_empty());
        assert_eq!(node.interrupted.len(), 2);
        assert!(panel.windows_routes().next().is_none());
        let out = draw(&ctx, &mut panel, vec![]);
        row_pos(&out, "Interrupted links", 0);
        row_pos(&out, "Review route", 0);
        assert!(rx.try_recv().is_err());
        click(&ctx, &mut panel, row_pos(&out, "Reopen shortcut", 0));
        let cmd: serde_json::Value = serde_json::from_slice(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(
            cmd,
            json!({
                "op":"open", "target":"100.64.0.0", "service":"SSH", "port":2222,
                "subnet":null, "routerID":null, "RequestID":1
            })
        );
        let node = panel.nodes.get_mut("id").unwrap();
        assert_eq!(node.interrupted.len(), 2);
        node.reopen(0);
        assert!(rx.try_recv().is_err());
        events
            .send(Event::Link(Link {
                request_id: Some(1),
                ..shortcut(32001)
            }))
            .unwrap();
        node.tick(&panel.profiles[0], &ctx);
        assert_eq!(node.interrupted.len(), 1);
        assert_eq!(node.links[0].local, 32001);
        let mut changed = peer_status(1);
        changed.peers[0].router_id = "replacement".into();
        events.send(Event::Status(changed)).unwrap();
        node.tick(&panel.profiles[0], &ctx);
        node.reopen(0);
        assert!(node.editor.as_ref().unwrap().route_confirm.is_none());
        events.send(Event::Status(peer_status(1))).unwrap();
        node.tick(&panel.profiles[0], &ctx);
        node.reopen(0);
        assert!(node.editor.as_ref().unwrap().route_confirm.is_some());
        assert!(rx.try_recv().is_err());
        let out = draw(&ctx, &mut panel, vec![]);
        click(&ctx, &mut panel, row_pos(&out, "Add host route", 0));
        let cmd: serde_json::Value = serde_json::from_slice(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(
            cmd,
            json!({
                "op":"open", "target":"10.0.0.8", "service":"Windows",
                "subnet":"10.0.0.0/24", "routerID":"peer-0"
            })
        );
        events.send(Event::Link(route())).unwrap();
        let node = panel.nodes.get_mut("id").unwrap();
        node.tick(&panel.profiles[0], &ctx);
        assert!(node.interrupted.is_empty());
        assert_eq!(panel.windows_routes().count(), 1);
    }

    #[test]
    fn multiple_account_rows_open_and_collapse_independently() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut panel = Panel::default();
        let first = "a".repeat(32);
        let second = "b".repeat(32);
        for id in [&first, &second] {
            panel.profiles.push(Profile {
                id: id.clone(),
                name: "Same label".into(),
                auto: false,
                hosts: vec![],
            });
            panel.nodes.insert(id.clone(), Node::default());
        }
        let out = draw(&ctx, &mut panel, vec![]);
        assert!(panel.nodes.values().all(|n| !n.expanded));
        let second_pos = row_pos(&out, "Same label", 1);
        let out = click(&ctx, &mut panel, second_pos);
        assert!(
            panel.nodes[&second].expanded,
            "clicking {second_pos:?} did not expand second account"
        );
        panel
            .nodes
            .get_mut(&second)
            .unwrap()
            .editor
            .as_mut()
            .unwrap()
            .search = "storage".into();
        let first_pos = row_pos(&out, "Same label", 0);
        let out = click(&ctx, &mut panel, first_pos);
        assert!(panel.nodes.values().all(|n| n.expanded));
        let edit = panel
            .nodes
            .get_mut(&first)
            .unwrap()
            .editor
            .as_mut()
            .unwrap();
        edit.confirm = true;
        edit.target = "10.2.3.4".into();
        let first_pos = row_pos(&out, "Same label", 0);
        click(&ctx, &mut panel, first_pos);
        assert!(!panel.nodes[&first].expanded);
        assert!(!panel.nodes[&first].editor.as_ref().unwrap().confirm);
        assert!(panel.nodes[&second].expanded);
        assert_eq!(
            panel.nodes[&second].editor.as_ref().unwrap().search,
            "storage"
        );
        panel.open_profile(&first);
        assert_eq!(
            panel.nodes[&first].editor.as_ref().unwrap().target,
            "10.2.3.4"
        );
    }

    #[test]
    fn account_pane_fits_and_does_not_shift_with_live_samples() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut panel = Panel {
            parallel: true,
            ..Default::default()
        };
        for id in ["a".repeat(32), "b".repeat(32)] {
            panel.profiles.push(Profile {
                id: id.clone(),
                name: "Regional office ".repeat(3),
                auto: true,
                hosts: vec![],
            });

            panel.nodes.insert(
                id,
                Node {
                    session: Some(Session::fixture()),
                    status: Status {
                        state: "Running".into(),
                        network: "example.test".into(),
                        ip: "100.64.0.2".into(),
                        user: "user@example.test".into(),
                        peers: vec![session::Peer {
                            addresses: vec![],
                            router_id: "test-peer".into(),
                            name: "proxmox".into(),
                            ip: "100.64.0.5".into(),
                            online: true,
                            path: "Direct".into(),
                            routes: vec!["10.42.0.0/16".into()],
                        }],
                        ..Default::default()
                    },
                    watch: "10.42.0.10".into(),
                    ..Default::default()
                },
            );
        }
        let first = panel.profiles[0].id.clone();
        panel.select(&first);
        panel
            .nodes
            .get_mut(&first)
            .unwrap()
            .editor
            .as_mut()
            .unwrap()
            .mode = ViewMode::Traffic;
        for (mode, import) in [
            (ViewMode::Routes, false),
            (ViewMode::Routes, true),
            (ViewMode::Traffic, false),
            (ViewMode::Peers, false),
        ] {
            let id = panel.profiles[1].id.clone();
            panel.select(&id);
            let editor = panel.nodes.get_mut(&id).unwrap().editor.as_mut().unwrap();
            editor.mode = mode;
            editor.book.open = import;
            editor.book.filter = "10.42.0.0/16".into();
            editor.book.paste = "10.42.0.8".into();
            panel.profiles[1].hosts = vec!["10.42.0.10".parse().unwrap()];
            editor.target = "10.42.0.10".into();
            for width in [470., 620., 799., 800., 880., 1200., 1440.] {
                let mut heights = vec![];
                for speed in [0., 12345.] {
                    let n = panel.nodes.get_mut(&id).unwrap();
                    n.speeds.push_back((speed, speed));
                    n.latency.push_back(speed);
                    n.path = if speed == 0. {
                        "Direct"
                    } else {
                        "DERP · long relay name"
                    }
                    .into();
                    let input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            Default::default(),
                            vec2(width, 1200.),
                        )),
                        ..Default::default()
                    };
                    let _ = ctx.run(input, |ctx| {
                        egui::CentralPanel::default()
                            .frame(Frame::NONE)
                            .show(ctx, |ui| {
                                panel.show(ui);
                                assert!(
                                    ui.min_rect().width() <= width + 1.,
                                    "pane width {width}, used {:?}",
                                    ui.min_rect()
                                );
                                heights.push(ui.min_rect().height());
                            });
                    });
                }
                assert!(
                    (heights.last().unwrap() - heights[0]).abs() < 1.,
                    "{width}: {heights:?}"
                );
            }
        }
    }
    #[test]
    fn reject_duplicate_or_path_ids() {
        let mut p = Profile {
            id: "a".repeat(32),
            name: "Test".into(),
            auto: false,
            hosts: vec![],
        };
        assert!(valid(std::slice::from_ref(&p)));
        assert!(!valid(&[p.clone(), p.clone()]));
        p.id = "../test".into();
        assert!(!valid(&[p]));
    }
    #[test]
    fn helper_restart_requires_opt_in_and_stops_after_one_try() {
        let mut n = Node {
            session: Some(Session::fixture()),
            status: Status {
                state: "Running".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!n.can_restart(true));
        n.crashed = true;
        assert!(!n.can_restart(false));
        assert!(n.can_restart(true));
        n.retried = true;
        assert!(!n.can_restart(true));
        n.retried = false;
        n.disconnect();
        assert!(!n.can_restart(true));
    }

    #[test]
    fn repair_sends_one_command_and_waits_for_link_acknowledgement() {
        let mut panel = Panel::default();
        let mut session = Session::fixture();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        session.writer = Some(tx);
        let profile = Profile {
            id: "a".repeat(32),
            name: "office".into(),
            auto: false,
            hosts: vec![],
        };
        let ip = "10.20.0.2".parse::<std::net::IpAddr>().unwrap();
        panel.nodes.insert(
            profile.id.clone(),
            Node {
                session: Some(session),
                status: Status {
                    state: "Running".into(),
                    ..Default::default()
                },
                links: vec![Link {
                    request_id: None,
                    service: "Windows".into(),
                    local: 1,
                    target: ip,
                    port: 8006,
                }],
                ..Default::default()
            },
        );
        panel.profiles.push(profile);
        panel.stop_links();
        assert_eq!(panel.windows_routes().next(), Some(("office", ip)));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&rx.try_recv().unwrap()).unwrap(),
            json!({"op":"close_all"})
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(panel.connected(), 1);
    }

    #[test]
    fn hiding_dismisses_approvals_without_broadening_the_filter() {
        let mut edit = Editor {
            target: "10.2.3.4".into(),
            confirm: true,
            route_confirm: Some(RouteReview {
                router: "id".into(),
                ip: "10.2.3.4".parse().unwrap(),
                subnet: "10.2.3.0/24".into(),
                recovered: false,
            }),
            ..Default::default()
        };
        edit.book.filter = "10.2.3.0/24".into();
        edit.book.paste = "pasted rows".into();
        edit.dismiss();
        assert!(edit.route_confirm.is_none() && !edit.confirm && edit.book.paste.is_empty());
        assert_eq!(edit.target, "10.2.3.4");
        assert_eq!(edit.book.filter, "10.2.3.0/24");
        let mut n = Node {
            editor: Some(edit),
            ..Default::default()
        };
        n.disconnect();
        assert!(n.editor.is_none());
    }
    #[test]
    fn disconnected_removal_survives_redraws_and_cancels_on_leave() {
        let mut node = Node {
            expanded: true,
            editor: Some(Editor {
                confirm: true,
                target: "10.7.0.1".into(),
                route_confirm: Some(RouteReview {
                    router: "router".into(),
                    ip: "10.7.0.1".parse().unwrap(),
                    subnet: "10.7.0.0/16".into(),
                    recovered: false,
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        for _ in 0..30 {
            node.sync_editor(true);
        }
        let edit = node.editor.as_ref().unwrap();
        assert!(edit.confirm && edit.target.is_empty() && edit.route_confirm.is_none());
        node.sync_editor(false);
        assert!(!node.editor.as_ref().unwrap().confirm);
        node.editor.as_mut().unwrap().confirm = true;
        node.expanded = false;
        node.sync_editor(true);
        assert!(!node.editor.as_ref().unwrap().confirm);
    }
    #[test]
    fn disconnect_resets_charts() {
        let mut n = Node {
            watch: "10.1.2.3".into(),
            path: "ICMP".into(),
            latency: VecDeque::from([5.]),
            speeds: VecDeque::from([(1., 2.)]),
            ..Default::default()
        };
        n.disconnect();
        assert!(
            n.watch.is_empty() && n.path.is_empty() && n.latency.is_empty() && n.speeds.is_empty()
        );
        assert!(matches!(
            serde_json::from_str::<Event>(r#"{"WatchStopped":true,"WatchID":7}"#),
            Ok(Event::Stopped {
                watch_stopped: true,
                watch_id: 7
            })
        ));
    }

    #[test]
    fn stale_inventory_and_previous_errors_cannot_win() {
        let mut session = Session::fixture();
        let (events, queue) = std::sync::mpsc::sync_channel(8);
        session.events = queue;
        let profile = Profile {
            id: "a".repeat(32),
            name: "office".into(),
            auto: false,
            hosts: vec![],
        };
        let mut node = Node {
            session: Some(session),
            inventory_id: 3,
            inventory: Some(hosts::Snapshot {
                router: "100.64.0.2".into(),
                network: "10.1.0.0/16".into(),
                router_id: "r".into(),
                loading: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let reply = |id: u64, router: &str| {
            serde_json::from_value::<Event>(json!({
            "Inventory":"10.1.0.0/16","Router":"100.64.0.2","Hosts":["10.1.1.2"],"Problem":"","RouterID":router,"RequestID":id
        })).unwrap()
        };
        let ctx = Context::default();
        events.send(reply(2, "r")).unwrap();
        events.send(reply(3, "other")).unwrap();
        node.tick(&profile, &ctx);
        assert!(node.inventory.as_ref().unwrap().loading);
        events.send(reply(3, "r")).unwrap();
        for error in ["older", "latest"] {
            events
                .send(Event::Error {
                    request_id: None,
                    error: error.into(),
                })
                .unwrap();
        }
        node.tick(&profile, &ctx);
        assert_eq!(node.inventory.as_ref().unwrap().rows.len(), 1);
        assert_eq!(node.problem, "latest");
    }
    #[test]
    fn queued_ping_events_cannot_replace_a_new_watch() {
        let mut session = Session::fixture();
        let (commands, rx) = std::sync::mpsc::sync_channel(2);
        session.writer = Some(commands);
        let (events, queue) = std::sync::mpsc::sync_channel(8);
        session.events = queue;
        let mut node = Node {
            session: Some(session),
            ..Default::default()
        };
        let profile = Profile {
            id: "a".repeat(32),
            name: "test".into(),
            auto: false,
            hosts: vec![],
        };
        let ip = "100.64.1.2";
        for id in [1, 2] {
            assert!(node.start_ping(ip, json!({"op":"watch","target":ip})));
            let cmd: serde_json::Value = serde_json::from_slice(&rx.try_recv().unwrap()).unwrap();
            assert_eq!(cmd["WatchID"], id);
        }
        for message in [
            json!({"WatchStopped":true,"WatchID":1}),
            json!({"Ping":ip,"WatchID":1,"Path":"Old","Ms":999}),
            json!({"Ping":ip,"WatchID":2,"Path":"Direct","Ms":5}),
        ] {
            events
                .send(serde_json::from_value(message).unwrap())
                .unwrap();
        }
        let ctx = Context::default();
        node.tick(&profile, &ctx);
        assert_eq!(node.watch, ip);
        assert_eq!(node.path, "Direct");
        assert_eq!(node.latency, [5.]);
        events
            .send(Event::Stopped {
                watch_stopped: true,
                watch_id: 2,
            })
            .unwrap();
        node.tick(&profile, &ctx);
        assert!(node.watch.is_empty() && node.latency.is_empty());
    }

    #[test]
    fn queued_traffic_uses_helper_rates_and_ignores_extra_updates() {
        let mut session = Session::fixture();
        let (events, queue) = std::sync::mpsc::sync_channel(80);
        session.events = queue;
        let mut node = Node {
            session: Some(session),
            ..Default::default()
        };
        let profile = Profile {
            id: "a".repeat(32),
            name: "test".into(),
            auto: false,
            hosts: vec![],
        };
        for i in 0..65 {
            events
                .send(Event::Status(Status {
                    state: "Running".into(),
                    rates: Some([i as f32, 2.]),
                    ..Default::default()
                }))
                .unwrap();
        }
        events
            .send(Event::Status(Status {
                state: "Running".into(),
                ..Default::default()
            }))
            .unwrap();
        node.tick(&profile, &Context::default());
        assert_eq!(node.speeds.len(), 60);
        assert_eq!(node.speeds.front(), Some(&(5., 2.)));
        assert_eq!(node.speeds.back(), Some(&(64., 2.)));
    }
    #[test]
    fn helper_protocol() {
        let ev:Event=serde_json::from_str(r#"{"State":"Running","Login":"","Network":"office","IP":"100.64.0.2","User":"tester","Peers":[{"Name":"peer","IP":"100.64.0.3","Online":true,"Routes":[],"Path":"Direct"}],"Rates":[10,15]}"#).unwrap();
        assert!(matches!(ev,Event::Status(s) if s.peers[0].online && s.rates == Some([10.,15.])));
        assert!(matches!(
            serde_json::from_str::<Event>(
                r#"{"Local":32142,"Port":22,"Service":"SSH","Target":"100.64.0.3"}"#
            ),
            Ok(Event::Link(_))
        ));
    }
}
