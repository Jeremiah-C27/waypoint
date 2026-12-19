// A separate, supervised userspace node per saved account. Native profile
// switching and its route-change handling remain the system client's concern.
mod hosts;
mod session;
use super::*;
use hosts::{HostBook, ViewMode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use session::{Event, Link, Session, Status};

const FILE: &str = "tailnets.json";

#[derive(Clone, Serialize, Deserialize)]
struct Profile {
    id: String,
    name: String,
    auto: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hosts: Vec<std::net::Ipv4Addr>,
}

#[derive(Default)]
struct Node {
    session: Option<Session>,
    crashed: bool,
    retried: bool,
    status: Status,
    links: Vec<Link>,
    problem: String,
    last: Option<(Instant, u64, u64)>,
    speeds: VecDeque<(f32, f32)>,
    watch: String,
    path: String,
    latency: VecDeque<f32>,
    inventory: Option<hosts::Snapshot>,
}

impl Node {
    fn indicator(&self) -> (&'static str, Color32) {
        match &self.session {
            None => ("Disconnected", TEXT_3),
            Some(s) if s.writer.is_none() => ("Stopping…", TEXT_2),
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
                ..Default::default()
            };
        }
    }
    fn clear_ping(&mut self) {
        self.watch.clear();
        self.path.clear();
        self.latency.clear();
    }
    fn reset_samples(&mut self) {
        self.inventory = None;
        self.clear_ping();
        self.last = None;
        self.speeds.clear();
    }
    fn disconnect(&mut self) {
        if let Some(s) = &mut self.session {
            s.stop()
        }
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
                    self.disconnect();
                    self.session = None;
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
                Ok(Event::Error { error }) => {
                    if self.problem.is_empty() {
                        self.problem = error
                    }
                }
                Ok(Event::Status(st)) => {
                    if st.state != "Running" {
                        self.links.clear();
                        self.reset_samples();
                    } else if let Some((then, rx, tx)) =
                        self.last.replace((Instant::now(), st.rx, st.tx))
                    {
                        let scale = 8e-6 / then.elapsed().as_secs_f32().max(0.5);
                        self.speeds.push_back((
                            st.rx.saturating_sub(rx) as f32 * scale,
                            st.tx.saturating_sub(tx) as f32 * scale,
                        ));
                        if self.speeds.len() > 60 {
                            self.speeds.pop_front();
                        }
                    }
                    if st.state == "Running" && self.status.state != "Running" {
                        self.problem.clear();
                    }
                    if self.inventory.as_ref().is_some_and(|snapshot| {
                        !st.peers.iter().any(|peer| {
                            peer.ip == snapshot.router && peer.routes.contains(&snapshot.network)
                        })
                    }) {
                        self.inventory = None;
                    }
                    self.status = st;
                }
                Ok(Event::Link(f)) => self.links.push(f),
                Ok(Event::Closed { closed }) => self.links.retain(|l| l.local != closed),
                Ok(Event::Inventory {
                    inventory,
                    router,
                    hosts,
                    problem,
                }) => {
                    if let Some(snapshot) = &mut self.inventory
                        && snapshot.network == inventory
                        && snapshot.router == router
                    {
                        snapshot.rows = hosts.unwrap_or_default();
                        snapshot.problem = problem;
                        snapshot.loading = false;
                    }
                }
                Ok(Event::Stopped { watch_stopped }) => {
                    if watch_stopped {
                        self.clear_ping();
                    }
                }
                Ok(Event::Ping { ping, path, ms }) => {
                    if self.watch == ping {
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

#[derive(Default)]
pub(super) struct Panel {
    pub parallel: bool,
    book: HostBook,
    mode: ViewMode,
    pub(super) adding: bool,
    active_routes: HashSet<([u8; 32], std::net::IpAddr)>,
    profiles: Vec<Profile>,
    nodes: HashMap<String, Node>,
    selected: String,
    name: String,
    search: String,
    target: String,
    service: usize,
    port: u16,
    confirm: String,
    route_confirm: Option<(String, std::net::Ipv4Addr, String)>,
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
    pub(super) fn stop_links(&mut self) {
        for node in self.nodes.values_mut().filter(|node| node.running()) {
            node.send(json!({"op":"close_all"}));
        }
        self.route_confirm = None;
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

    pub fn new(ctx: &Context) -> Self {
        let mut panel = Self {
            port: 8006,
            ..Default::default()
        };
        match config::load_inventory::<Vec<Profile>>(FILE) {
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
                if let Some(p) = panel.profiles.first() {
                    panel.parallel = true;
                    panel.selected = p.id.clone()
                }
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
        if let Some(n) = self.nodes.get_mut(&self.selected) {
            n.inventory = None;
        }
        self.selected = id.into();
        self.book = HostBook::default();
        self.search.clear();
        self.mode = ViewMode::Routes;
        self.route_confirm = None;
        self.target.clear();
        self.confirm.clear();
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
                        if self.selected == id {
                            self.select(
                                &self
                                    .profiles
                                    .first()
                                    .map(|p| p.id.clone())
                                    .unwrap_or_default(),
                            )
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
            }
        }
        if !self.nodes.get(&self.selected).is_some_and(Node::running) {
            self.target.clear();
            self.mode = ViewMode::Routes;
        }
        if !visible || !self.parallel || !self.nodes.get(&self.selected).is_some_and(Node::running)
        {
            self.route_confirm = None;
            self.book = HostBook::default();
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

    fn accounts(&mut self, ui: &mut Ui) {
        let mut choice = self.selected.clone();
        let mut auto = None;
        let mut remove = None;
        let indicators: Vec<_> = self
            .profiles
            .iter()
            .map(|p| self.nodes[&p.id].indicator().0)
            .collect();
        if let Some(p) = self.profiles.iter().find(|p| p.id == self.selected) {
            let n = self.nodes.get_mut(&p.id).unwrap();
            let (status, color) = n.indicator();
            let wide = ui.available_width() >= 815.;
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 220.).clamp(152., 226.);
                egui::ComboBox::from_id_salt("account-picker")
                    .width(width)
                    .truncate()
                    .selected_text(&p.name)
                    .show_ui(ui, |ui| {
                        for (profile, status) in self.profiles.iter().zip(indicators) {
                            ui.selectable_value(
                                &mut choice,
                                profile.id.clone(),
                                format!("{}  ·  {status}", profile.name),
                            );
                        }
                    });
                if wide {
                    pill(ui, status, color, true);
                    let mut value = p.auto;
                    if ui.checkbox(&mut value, "Connect on startup").changed() {
                        auto = Some((p.id.clone(), value));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.pending_removal.as_ref() == Some(&p.id) {
                        ui.spinner();
                    } else if let Some(session) = &n.session {
                        if Button::new("Disconnect")
                            .enabled(session.writer.is_some())
                            .show(ui)
                            .clicked()
                        {
                            n.disconnect();
                        }
                        if n.status.login.starts_with("https://login.tailscale.com/")
                            && Button::primary("Sign in")
                                .icon(Icon::External)
                                .show(ui)
                                .clicked()
                        {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&n.status.login));
                        }
                    } else {
                        if Button::primary("Connect").show(ui).clicked() {
                            n.connect(&p.id, ui.ctx());
                        }
                        if Button::ghost("Remove")
                            .enabled(!self.removing.busy())
                            .show(ui)
                            .clicked()
                        {
                            self.confirm = p.id.clone()
                        }
                    }
                });
            });
            if !wide {
                ui.horizontal_wrapped(|ui| {
                    pill(ui, status, color, true);
                    let mut value = p.auto;
                    if ui.checkbox(&mut value, "Connect on startup").changed() {
                        auto = Some((p.id.clone(), value));
                    }
                });
            }
            if n.running() {
                let details = format!(
                    "{}  ·  {}  ·  {}",
                    n.status.user, n.status.network, n.status.ip
                );
                label(ui, text(&details, 13., Weight::Regular, TEXT_2)).on_hover_text(details);
            }
            if !n.problem.is_empty() {
                banner(ui, WARNING, &n.problem);
            }
            if self.confirm == p.id && n.session.is_none() {
                description(
                    ui,
                    "Remove this local sign-in? The device stays registered in Tailscale.",
                );
                ui.horizontal_wrapped(|ui| {
                    if Button::danger("Remove from Waypoint")
                        .enabled(!self.removing.busy())
                        .show(ui)
                        .clicked()
                    {
                        remove = Some(p.id.clone())
                    }
                    if Button::ghost("Cancel").show(ui).clicked() {
                        self.confirm.clear()
                    }
                });
            }
        }
        if choice != self.selected {
            self.select(&choice);
            ui.ctx().request_discard("Selected account changed");
        }
        if let Some((id, value)) = auto {
            let mut rows = self.profiles.clone();
            for p in &mut rows {
                if p.id == id {
                    p.auto = value
                }
            }
            self.save(rows);
        }
        if let Some(id) = remove {
            self.pending_removal = Some(id.clone());
            self.confirm.clear();
            self.removing.start(move || {
                let result = session::forget(&id);
                (id, result)
            });
        }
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
    let (rx, tx) = n.speeds.back().copied().unwrap_or_default();
    ui.columns(3, |cols| {
        caption(&mut cols[0], &format!("Receive   {}", format_rate(rx)));
        spark(&mut cols[0], n.speeds.iter().map(|v| v.0), SUCCESS);
        caption(&mut cols[1], &format!("Send   {}", format_rate(tx)));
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
    fn show(&mut self, ui: &mut Ui) -> Option<(String, u16)> {
        if !self.active_routes.is_empty() {
            card(ui, |ui| {
                label(
                    ui,
                    text("Active Windows routes", 15., Weight::Semibold, TEXT),
                );

                for p in &self.profiles {
                    let n = self.nodes.get_mut(&p.id).unwrap();
                    let mut close = None;
                    for f in n.links.iter().filter(|f| f.service == "Windows") {
                        ui.push_id((&p.id, f.local), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                label(ui, mono_text(format!("{}/32", f.target), 13., TEXT));
                                label(ui, text(&p.name, 13., Weight::Medium, TEXT_2));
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
                }
            });
            ui.add_space(10.);
        }
        if self.add_form_open() {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let input = ui.add(
                        egui::TextEdit::singleline(&mut self.name)
                            .hint_text("Account label")
                            .char_limit(48)
                            .desired_width(200.),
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
        if self.profiles.is_empty() {
            return None;
        }
        self.accounts(ui);
        if !self.nodes.get(&self.selected).is_some_and(Node::running) {
            return None;
        }
        ui.add_space(8.);
        widgets::divider(ui);
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            if widgets::segmented(
                ui,
                &mut self.mode,
                &[
                    (ViewMode::Routes, "Private routes"),
                    (ViewMode::Peers, "Devices"),
                    (ViewMode::Traffic, "Traffic"),
                ],
            ) {
                self.route_confirm = None;
            }
            if self.mode == ViewMode::Peers {
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Filter devices and routes")
                        .desired_width(245.)
                        .char_limit(160),
                );
            }
            if self.mode == ViewMode::Routes
                && Button::new(if self.book.open {
                    "Close import"
                } else {
                    "Import IPs"
                })
                .size(Size::Small)
                .show(ui)
                .clicked()
            {
                self.book.open = !self.book.open;
            }
        });
        ui.add_space(5.);
        match self.mode {
            ViewMode::Peers => {
                self.devices(ui);
                None
            }
            ViewMode::Traffic => {
                let n = self.nodes.get_mut(&self.selected).unwrap();
                if !n.watch.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        if Button::new(&format!("Stop ping · {}", n.watch))
                            .size(Size::Small)
                            .show(ui)
                            .clicked()
                        {
                            n.send(json!({"op":"unwatch"}));
                            n.clear_ping();
                        }
                    });
                }
                traffic(ui, n);
                None
            }
            ViewMode::Routes => {
                self.hosts(ui);
                let entry = ui.next_widget_position();
                let result = self.detail(ui);
                self.saved_list(ui, entry);
                result
            }
        }
    }
    fn detail(&mut self, ui: &mut Ui) -> Option<(String, u16)> {
        let mut tool = None;
        card(ui, |ui| {
            if let Some(p) = self.profiles.iter().find(|p| p.id == self.selected)
                && let Some(n) = self.nodes.get_mut(&p.id)
                && n.running()
            {
                ui.horizontal_wrapped(|ui| {
                    let input = egui::TextEdit::singleline(&mut self.target)
                        .hint_text("Private IP or peer name");
                    ui.add(input.desired_width(208.).char_limit(254));
                    let before = self.service;
                    egui::ComboBox::from_id_salt("tailnet-service")
                        .width(96.)
                        .selected_text(SERVICES[before].0)
                        .show_ui(ui, |ui| {
                            for (idx, (s, _)) in SERVICES.iter().enumerate() {
                                ui.selectable_value(&mut self.service, idx, *s);
                            }
                        });
                    if before != self.service {
                        self.port = SERVICES[self.service].1;
                    }
                    ui.add(
                        egui::DragValue::new(&mut self.port)
                            .range(1..=65535)
                            .prefix("Port "),
                    );
                    if Button::primary("Create shortcut")
                        .tooltip(
                            "Other programs on this computer can use the shortcut until closed.",
                        )
                        .enabled(hosts::can_open(
                            &n.status,
                            self.target.trim(),
                            &self.book.filter,
                        ))
                        .show(ui)
                        .clicked()
                    {
                        let service = SERVICES[self.service].0;
                        let target = self.target.trim();
                        let subnet = target.parse().ok().and_then(|ip| hosts::route(&n.status,ip)).map(|(cidr,_)|cidr);
                        n.send(
                            json!({"op":"open","target":target,"service":service,"port":self.port,"subnet":subnet}),
                        );
                    }
                });
                let host = self
                    .target
                    .trim()
                    .parse::<std::net::Ipv4Addr>()
                    .ok()
                    .filter(|ip| {
                        hosts::route(&n.status, *ip).is_some_and(|(cidr, _)| {
                            self.book.filter.is_empty() || self.book.filter == cidr
                        })
                    });
                let can_open = hosts::can_open(&n.status, self.target.trim(), &self.book.filter);

                if let Some(ip) = host {
                    if let Some((cidr, router)) = hosts::route(&n.status, ip) {
                        label(
                            ui,
                            text(
                                format!("{cidr}   ·   {router}"),
                                12.,
                                Weight::Medium,
                                TEXT_2,
                            ),
                        );
                    }
                } else if !can_open && !self.target.trim().is_empty() {
                    description(ui, "No matching route in the selected subnet.");
                }
                if self.route_confirm.as_ref().is_some_and(|(id, a, subnet)| {
                    id != &p.id
                        || Some(*a) != host
                        || hosts::route(&n.status, *a).is_none_or(|(route, _)| route != subnet)
                }) {
                    self.route_confirm = None;
                }
                ui.horizontal_wrapped(|ui| {
                    if let Some(ip) = host
                        && !p.hosts.contains(&ip)
                        && Button::new("Save IP").show(ui).clicked()
                    {
                        self.book.save = Some(ip);
                    }
                    if Button::new("Ping host")
                        .enabled(host.is_some())
                        .show(ui)
                        .clicked()
                        && let Some(ip) = host
                    {
                        let subnet = hosts::route(&n.status, ip).map(|(cidr, _)| cidr);
                        let ip = ip.to_string();
                        if n.send(json!({"op":"icmp","target":ip,"subnet":subnet})) {
                            self.mode = ViewMode::Traffic;
                            n.watch = ip;
                            n.latency.clear();
                            n.path.clear();
                        }
                    }
                    if cfg!(windows)
                        && Button::new("Route in Windows")
                            .enabled(host.is_some())
                            .show(ui)
                            .clicked()
                        && let Some(ip) = host
                        && let Some((subnet, _)) = hosts::route(&n.status, ip)
                    {
                        self.route_confirm = Some((p.id.clone(), ip, subnet.to_owned()));
                    }
                });
                if let Some((_, ip, subnet)) = self.route_confirm.clone() {
                    let warning = format!(
                        "Route {ip}/32 through {} for all programs on this PC? Requires administrator access. TCP and ping only. Other protocols to this IP will be unavailable until you remove the route.",
                        p.name
                    );
                    banner(ui, WARNING, &warning);
                    ui.horizontal(|ui| {
                        if Button::primary("Add host route").show(ui).clicked() {
                            n.send(json!({"op":"open","service":"Windows","target":ip,"subnet":subnet}));
                            self.route_confirm = None;
                        }
                        if Button::ghost("Cancel").show(ui).clicked() {
                            self.route_confirm = None;
                        }
                    });
                }
                if n.links.iter().any(|f| f.service != "Windows") {
                    description(
                        ui,
                        "Other local programs can use these shortcuts until closed.",
                    );
                }
                let mut close = None;
                for f in n.links.iter().filter(|f| f.service != "Windows") {
                    ui.push_id(f.local, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let detail =
                                format!("{}  ·  {}  ·  port {}", f.service, f.target, f.port);
                            label(ui, text(detail, 13., Weight::Semibold, TEXT));
                            let endpoint = format!("127.0.0.1:{}", f.local);
                            if Button::ghost(&endpoint)
                                .tooltip("Copy local endpoint")
                                .show(ui)
                                .clicked()
                            {
                                ui.ctx().copy_text(endpoint.clone())
                            }
                            if Button::new("Open").show(ui).clicked() {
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
                                    "IPMI" | "SNMP" => tool = Some((f.service.clone(), f.local)),
                                    _ => {
                                        let alias =
                                            format!("waypoint-{}-{}-{}", p.id, f.target, f.port);
                                        if !system::tailnet_client(&f.service, f.local, &alias) {
                                            n.problem =
                                                "Copy the endpoint to use your preferred client."
                                                    .into();
                                        }
                                    }
                                }
                            }
                            if Button::ghost("Close").show(ui).clicked() {
                                close = Some(f.local)
                            }
                        });
                    });
                }
                if let Some(port) = close {
                    n.send(json!({"op":"close","port":port}));
                }
                if n.links
                    .iter()
                    .any(|f| f.service.starts_with("HTTP") || f.service == "Proxmox")
                {
                    description(
                        ui,
                        "Use a separate browser profile per account. Redirects can leave the shortcut. If the certificate name differs, stop and use the site’s trusted address.",
                    );
                }
            }
        });
        if let Some(ip) = self.book.save.take() {
            self.save_hosts([ip]);
        }
        tool
    }
    fn devices(&mut self, ui: &mut Ui) {
        let query = self.search.trim().to_lowercase();
        let mut choice = None;
        let mut count = 0;
        for p in &self.profiles {
            let n = self.nodes.get_mut(&p.id).unwrap();
            if p.id != self.selected || !n.running() {
                continue;
            }
            for d in &n.status.peers {
                let routes = d.routes.join(", ");
                if !query.is_empty()
                    && ![&p.name, &d.name, &d.ip, &routes, &n.status.network]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&query))
                {
                    continue;
                }
                count += 1;
                ui.add_space(4.);
                widgets::divider(ui);
                ui.push_id((&p.id, &d.ip), |ui| {
                    let wide = ui.available_width() >= 720.;
                    ui.horizontal(|ui| {
                        let cell = |ui: &mut Ui, width: f32, value: RichText, tip: &str| {
                            ui.allocate_ui_with_layout(
                                vec2(width, 26.),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    label(ui, value).on_hover_text(tip);
                                },
                            );
                        };
                        let width = ui.available_width();

                        let name = (width - if wide { 407. } else { 287. }).max(68.);
                        let (r, _) = ui.allocate_exact_size(vec2(8., 8.), Sense::hover());
                        ui.painter().circle_filled(
                            r.center(),
                            3.5,
                            if d.online { SUCCESS } else { TEXT_3 },
                        );
                        cell(
                            ui,
                            name,
                            text(&d.name, 13., Weight::Semibold, TEXT),
                            &format!(
                                "{} · {}",
                                d.name,
                                if d.online { "Online" } else { "Offline" }
                            ),
                        );
                        cell(ui, 115., mono_text(&d.ip, 12., TEXT_2), &d.ip);
                        if wide {
                            let path = if !d.online {
                                "Offline"
                            } else if d.path.is_empty() {
                                "Online"
                            } else {
                                &d.path
                            };
                            cell(ui, 112., text(path, 12., Weight::Regular, TEXT_2), path);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if Button::new("Use").size(Size::Small).show(ui).clicked() {
                                choice = Some((p.id.clone(), d.ip.clone(), false));
                            }
                            if Button::ghost("Ping").size(Size::Small).show(ui).clicked() {
                                choice = Some((p.id.clone(), d.ip.clone(), true));
                            }
                        });
                    });
                    if !routes.is_empty() {
                        description(ui, &format!("Private routes  ·  {routes}"))
                    }
                });
            }
        }
        if count == 0 {
            description(ui, "No matching devices from connected accounts.")
        }
        if let Some((id, ip, ping)) = choice {
            self.select(&id);
            self.target.clone_from(&ip);
            let n = self.nodes.get_mut(&id).unwrap();
            if ping && n.send(json!({"op":"watch","target":ip})) {
                self.mode = ViewMode::Traffic;
                n.watch = ip;
                n.latency.clear();
                n.path.clear();
            }
            ui.scroll_to_rect(
                egui::Rect::from_min_size(ui.min_rect().min, vec2(1., 1.)),
                Some(Align::Min),
            );
        }
    }
}
impl Desktop {
    pub(super) fn parallel_accounts(&mut self, ui: &mut Ui) {
        if let Some((kind, port)) = self.tailnets.show(ui) {
            if kind == "SNMP" && self.switches.shortcut(port) {
                self.go(Page::Switches)
            } else if kind == "IPMI" && self.ipmi.shortcut(port) {
                self.go(Page::Ipmi)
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
            panel.selected = id.clone();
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
        for (mode, import) in [
            (ViewMode::Routes, false),
            (ViewMode::Routes, true),
            (ViewMode::Traffic, false),
            (ViewMode::Peers, false),
        ] {
            panel.mode = mode;
            panel.book.open = import;
            panel.book.filter = "10.42.0.0/16".into();
            panel.book.paste = "10.42.0.8".into();
            panel.profiles[1].hosts = vec!["10.42.0.10".parse().unwrap()];
            panel.target = "10.42.0.10".into();
            for width in [470., 620., 799., 800., 880., 1200., 1440.] {
                let mut heights = vec![];
                for speed in [0., 12345.] {
                    let n = panel.nodes.get_mut(&panel.selected).unwrap();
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
            serde_json::from_str::<Event>(r#"{"WatchStopped":true}"#),
            Ok(Event::Stopped {
                watch_stopped: true
            })
        ));
    }
    #[test]
    fn helper_protocol() {
        let ev:Event=serde_json::from_str(r#"{"State":"Running","Login":"","Network":"office","IP":"100.64.0.2","User":"tester","Peers":[{"Name":"peer","IP":"100.64.0.3","Online":true,"Routes":[],"Path":"Direct"}],"Rx":10,"Tx":15}"#).unwrap();
        assert!(matches!(ev,Event::Status(s) if s.peers[0].online));
        assert!(matches!(
            serde_json::from_str::<Event>(
                r#"{"Local":32142,"Port":22,"Service":"SSH","Target":"100.64.0.3"}"#
            ),
            Ok(Event::Link(_))
        ));
    }
}
