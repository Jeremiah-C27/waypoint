use crate::{
    config::Settings,
    network::{
        self, Checks, Link, NmError, Outcome, Site, Speed, SpeedPhase, Traffic, Tunnel, Verdict,
    },
};
use eframe::egui::Context;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Info,
    Success,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    Reconnect(String),
    Disconnect(String),
    Restore { up: Vec<String>, down: String },
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub tone: Tone,
    pub at: Instant,
    pub undo: Option<Undo>,
}

#[derive(Clone, Debug)]
pub enum Op {
    Connect(String),
    Disconnect(String),
    Switch(String),
    DisconnectAll,
    Autoconnect(String, bool),
    Import(PathBuf),
    Undo(Undo),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inventory {
    Loading,
    Ready,
    Stale(NmError),
    Failed(NmError),
}

#[derive(Clone, Debug)]
pub enum SpeedState {
    Idle,
    Running(SpeedPhase),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct CheckRecord {
    pub at: SystemTime,
    pub verdict: Verdict,
    pub checks: Checks,
}

pub struct State {
    pub link: Link,
    pub traffic: Traffic,
    pub checks: Option<Checks>,
    pub checking: bool,
    pub verdict: Option<Verdict>,
    pub sites: Vec<Site>,
    pub inventory: Inventory,
    pub tunnels: HashMap<String, Tunnel>,
    pub since: HashMap<String, Instant>,
    pub busy: HashSet<String>,
    pub toasts: VecDeque<Toast>,
    pub last_undo: Option<Undo>,
    pub speed: SpeedState,
    pub speeds: VecDeque<(SystemTime, Speed)>,
    pub history: VecDeque<CheckRecord>,
    pub settings: Settings,
    pub tray: bool,
    pub quitting: bool,
    next_toast: u64,
    expected: HashSet<String>,
}

impl State {
    pub fn site(&self, uuid: &str) -> Option<&Site> {
        self.sites.iter().find(|s| s.uuid == uuid)
    }
    pub fn active(&self) -> impl Iterator<Item = &Site> {
        self.sites.iter().filter(|s| s.active)
    }
    fn toast(&mut self, text: impl Into<String>, tone: Tone, undo: Option<Undo>) {
        self.next_toast += 1;
        self.toasts.push_back(Toast {
            id: self.next_toast,
            text: text.into(),
            tone,
            at: Instant::now(),
            undo,
        });
        while self.toasts.len() > 4 {
            if let Some(old) = self.toasts.pop_front()
                && old.undo.is_some()
                && old.undo == self.last_undo
            {
                self.last_undo = None;
            }
        }
    }
    fn name(&self, uuid: &str) -> String {
        self.site(uuid)
            .map_or_else(|| "VPN".to_owned(), |s| s.name.clone())
    }
}

#[derive(Default)]
struct Wake {
    profiles: bool,
    checks: bool,
}

pub type ChangeHook = Box<dyn Fn(&Monitor) + Send>;

pub struct Monitor {
    state: Mutex<State>,
    wake: Mutex<Wake>,
    signal: Condvar,
    ctx: Context,
    refreshing: Mutex<()>,
    pub on_change: Mutex<Option<ChangeHook>>,
}

fn notify(summary: &str, body: &str) {
    let (summary, body) = (summary.to_owned(), body.to_owned());
    std::thread::spawn(move || {
        let _ = notify_rust::Notification::new()
            .appname("Waypoint")
            .summary(&summary)
            .body(&body)
            .icon("network-vpn")
            .show();
    });
}

impl Monitor {
    pub fn spawn(ctx: Context, settings: Settings) -> Arc<Self> {
        let m = Arc::new(Self {
            state: Mutex::new(State {
                link: Link::default(),
                traffic: Traffic::default(),
                checks: None,
                checking: false,
                verdict: None,
                sites: Vec::new(),
                inventory: Inventory::Loading,
                tunnels: HashMap::new(),
                since: HashMap::new(),
                busy: HashSet::new(),
                toasts: VecDeque::new(),
                last_undo: None,
                speed: SpeedState::Idle,
                speeds: VecDeque::new(),
                history: VecDeque::new(),
                settings,
                tray: false,
                quitting: false,
                next_toast: 0,
                expected: HashSet::new(),
            }),
            wake: Mutex::new(Wake {
                profiles: true,
                checks: true,
            }),
            signal: Condvar::new(),
            ctx,
            refreshing: Mutex::new(()),
            on_change: Mutex::new(None),
        });
        let worker = Arc::clone(&m);
        std::thread::Builder::new()
            .name("waypoint-monitor".into())
            .spawn(move || worker.run())
            .expect("monitor thread");
        m
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn changed(&self) {
        self.ctx.request_repaint();
    }

    fn publish(&self) {
        if let Some(f) = self
            .on_change
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            f(self);
        }
    }

    fn poke(&self, profiles: bool, checks: bool) {
        let mut w = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        w.profiles |= profiles;
        w.checks |= checks;
        self.signal.notify_all();
    }

    pub fn refresh(&self) {
        self.poke(true, true);
    }
    pub fn run_checks(&self) {
        self.poke(false, true);
    }

    pub fn dismiss(&self, id: u64) {
        let mut s = self.lock();
        if let Some(t) = s.toasts.iter().find(|t| t.id == id)
            && t.undo.is_some()
            && t.undo == s.last_undo
        {
            s.last_undo = None;
        }
        s.toasts.retain(|t| t.id != id);
        drop(s);
        self.ctx.request_repaint();
    }

    pub fn info(&self, text: impl Into<String>, tone: Tone) {
        self.lock().toast(text, tone, None);
        self.ctx.request_repaint();
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut Settings)) {
        let snapshot = {
            let mut s = self.lock();
            f(&mut s.settings);
            s.settings.clone()
        };
        if let Err(e) = snapshot.save() {
            self.info(format!("Could not save settings: {e}"), Tone::Error);
        }
        self.changed();
    }

    pub fn set_tray(&self, ok: bool) {
        self.lock().tray = ok;
    }

    fn run(self: Arc<Self>) {
        let mut last_link = Instant::now() - Duration::from_secs(60);
        let mut last_profiles = Instant::now() - Duration::from_secs(60);
        let mut last_checks: Option<Instant> = None;
        loop {
            let (want_profiles, want_checks) = {
                let w = self.wake.lock().unwrap_or_else(|e| e.into_inner());
                let mut w = self
                    .signal
                    .wait_timeout_while(w, Duration::from_secs(1), |w| !w.profiles && !w.checks)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                let r = (w.profiles, w.checks);
                *w = Wake::default();
                r
            };
            if self.lock().quitting {
                return;
            }
            let now = Instant::now();
            if now.duration_since(last_link) >= Duration::from_secs(3) || want_checks {
                last_link = now;
                let link = network::link();
                let mut s = self.lock();
                let route_changed = s.link.device != link.device
                    || s.link.gateway4 != link.gateway4
                    || s.link.address4 != link.address4;
                if s.link != link {
                    s.link = link;
                }
                if route_changed && last_checks.is_some() {
                    last_checks = None;
                }
            }
            {
                let mut s = self.lock();
                let device = s.link.device.clone();
                s.traffic.sample(&device);
            }
            if want_profiles || now.duration_since(last_profiles) >= Duration::from_secs(5) {
                last_profiles = now;
                self.refresh_profiles();
            }
            let interval = self.lock().settings.interval.secs();
            let due = match (last_checks, interval) {
                (None, _) => true,
                (Some(t), Some(i)) => now.duration_since(t) >= Duration::from_secs(i),
                (Some(_), None) => false,
            };
            if (want_checks || due) && !self.lock().checking {
                last_checks = Some(now);
                self.start_checks();
            }
            self.changed();
            self.publish();
        }
    }

    fn refresh_profiles(self: &Arc<Self>) {
        let _serial = self.refreshing.lock().unwrap_or_else(|e| e.into_inner());
        self.refresh_profiles_serialized();
    }

    fn refresh_profiles_serialized(self: &Arc<Self>) {
        let result = network::profiles();
        let active: Vec<String> = match &result {
            Ok(rows) => rows
                .iter()
                .filter(|s| s.active)
                .map(|s| s.uuid.clone())
                .collect(),
            Err(_) => Vec::new(),
        };
        let tunnels: HashMap<String, Tunnel> = active
            .iter()
            .filter_map(|u| network::tunnel(u).map(|t| (u.clone(), t)))
            .collect();
        let mut dropped = Vec::new();
        {
            let mut s = self.lock();
            match result {
                Ok(rows) => {
                    let loaded = s.inventory != Inventory::Loading;
                    for row in &rows {
                        let was = s.site(&row.uuid).map(|p| p.active);
                        if row.active && was != Some(true) && loaded {
                            s.since.insert(row.uuid.clone(), Instant::now());
                        }
                        if !row.active {
                            s.since.remove(&row.uuid);
                        }
                        if was == Some(true)
                            && !row.active
                            && !s.expected.contains(&row.uuid)
                            && !s.busy.contains(&row.uuid)
                        {
                            dropped.push(row.name.clone());
                        }
                    }
                    let busy = s.busy.clone();
                    s.expected.retain(|u| busy.contains(u));
                    s.sites = rows;
                    s.inventory = Inventory::Ready;
                    s.tunnels = tunnels;
                }
                Err(e) => {
                    s.inventory = match s.inventory {
                        Inventory::Ready | Inventory::Stale(_) if !s.sites.is_empty() => {
                            Inventory::Stale(e)
                        }
                        _ => Inventory::Failed(e),
                    };
                }
            }
            if s.settings.notifications {
                for name in &dropped {
                    notify("VPN disconnected", &format!("{name} is no longer active."));
                }
            }
            for name in dropped {
                s.toast(
                    format!("{name} disconnected unexpectedly"),
                    Tone::Error,
                    None,
                );
            }
        }
        self.changed();
    }

    fn start_checks(self: &Arc<Self>) {
        let (link, public_ip) = {
            let mut s = self.lock();
            s.checking = true;
            (s.link.clone(), s.settings.public_ip)
        };
        self.ctx.request_repaint();
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let checks = network::checks(&link, public_ip);
            let verdict = network::verdict(&link, &checks);
            let mut s = me.lock();
            let prev = s.verdict.clone();
            s.checking = false;
            s.history.push_front(CheckRecord {
                at: SystemTime::now(),
                verdict: verdict.clone(),
                checks: checks.clone(),
            });
            s.history.truncate(50);
            s.checks = Some(checks);
            s.verdict = Some(verdict.clone());
            if s.settings.notifications {
                match (&prev, &verdict) {
                    (Some(Verdict::Online | Verdict::Degraded(_)), Verdict::Offline(why)) => {
                        notify("Internet connection lost", why)
                    }
                    (Some(Verdict::Offline(_)), Verdict::Online) => {
                        notify("Back online", "Your internet connection was restored.")
                    }
                    _ => {}
                }
            }
            drop(s);
            me.changed();
        });
    }

    pub fn speed_test(self: &Arc<Self>) {
        {
            let mut s = self.lock();
            if matches!(s.speed, SpeedState::Running(_)) {
                return;
            }
            s.speed = SpeedState::Running(SpeedPhase::Latency);
        }
        self.ctx.request_repaint();
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let progress = {
                let me = Arc::clone(&me);
                move |phase| {
                    me.lock().speed = SpeedState::Running(phase);
                    me.ctx.request_repaint();
                }
            };
            let result = network::speed_test(progress);
            let mut s = me.lock();
            match result {
                Ok(speed) => {
                    s.speed = SpeedState::Idle;
                    s.speeds.push_front((SystemTime::now(), speed));
                    s.speeds.truncate(20);
                }
                Err(e) => s.speed = SpeedState::Failed(e),
            }
            drop(s);
            me.changed();
        });
    }

    pub fn op(self: &Arc<Self>, op: Op) -> bool {
        let keys: Vec<String> = match &op {
            Op::Connect(u) | Op::Disconnect(u) | Op::Autoconnect(u, _) => vec![u.clone()],
            Op::Switch(u) => {
                let mut v: Vec<String> = self
                    .lock()
                    .active()
                    .filter(|s| &s.uuid != u)
                    .map(|s| s.uuid.clone())
                    .collect();
                v.push(u.clone());
                v
            }
            Op::DisconnectAll => self.lock().active().map(|s| s.uuid.clone()).collect(),
            Op::Import(_) => vec!["import".into()],
            Op::Undo(Undo::Reconnect(u) | Undo::Disconnect(u)) => vec![u.clone()],
            Op::Undo(Undo::Restore { up, down }) => {
                let mut v = up.clone();
                if !down.is_empty() {
                    v.push(down.clone());
                }
                v
            }
        };
        {
            let mut s = self.lock();
            if keys.is_empty() {
                s.toast("No VPN is active", Tone::Info, None);
                drop(s);
                self.ctx.request_repaint();
                return false;
            }
            if keys.iter().any(|k| s.busy.contains(k)) {
                s.toast(
                    "That VPN is still changing. Try again in a moment.",
                    Tone::Info,
                    None,
                );
                drop(s);
                self.ctx.request_repaint();
                return false;
            }
            for k in &keys {
                s.busy.insert(k.clone());
                s.expected.insert(k.clone());
            }
            if matches!(op, Op::Undo(_)) {
                s.last_undo = None;
            }
        }
        self.changed();
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let (text, tone, undo) = me.execute(op);
            let serial = me.refreshing.lock().unwrap_or_else(|e| e.into_inner());
            {
                let mut s = me.lock();
                for k in &keys {
                    s.busy.remove(k);
                }
                s.last_undo = undo.clone();
                s.toast(text, tone, undo);
            }
            me.refresh_profiles_serialized();
            drop(serial);
            me.poke(false, true);
        });
        true
    }

    fn execute(&self, op: Op) -> (String, Tone, Option<Undo>) {
        let name = |u: &str| self.lock().name(u);
        let fail = |o: Outcome| {
            let tone = if matches!(o, Outcome::Done(_)) {
                Tone::Success
            } else {
                Tone::Error
            };
            (o.message().to_owned(), tone, None)
        };
        let was_active = |u: &str| self.lock().site(u).map(|s| s.active);
        match op {
            Op::Connect(u) if was_active(&u) == Some(true) => (
                format!("{} is already connected", name(&u)),
                Tone::Info,
                None,
            ),
            Op::Disconnect(u) if was_active(&u) == Some(false) => (
                format!("{} is already disconnected", name(&u)),
                Tone::Info,
                None,
            ),
            Op::Connect(u) => match network::connect(&u) {
                Outcome::Done(_) => (
                    format!("Connected to {}", name(&u)),
                    Tone::Success,
                    Some(Undo::Disconnect(u)),
                ),
                o => fail(o),
            },
            Op::Disconnect(u) => match network::disconnect(&u) {
                Outcome::Done(_) => (
                    format!("Disconnected from {}", name(&u)),
                    Tone::Success,
                    Some(Undo::Reconnect(u)),
                ),
                o => fail(o),
            },
            Op::Switch(u) => {
                let up: Vec<String> = self
                    .lock()
                    .active()
                    .filter(|s| s.uuid != u)
                    .map(|s| s.uuid.clone())
                    .collect();
                let down = if was_active(&u) == Some(true) {
                    String::new()
                } else {
                    u.clone()
                };
                match network::switch_to(&u) {
                    Outcome::Done(_) => (
                        format!("Switched to {}", name(&u)),
                        Tone::Success,
                        Some(Undo::Restore { up, down }),
                    ),
                    o => fail(o),
                }
            }
            Op::DisconnectAll => {
                let active: Vec<String> = self.lock().active().map(|s| s.uuid.clone()).collect();
                let mut errors = Vec::new();
                let mut done = Vec::new();
                for u in active {
                    match network::disconnect(&u) {
                        Outcome::Failed(m) => errors.push(m),
                        Outcome::Done(_) => done.push(u),
                    }
                }
                let undo = (!done.is_empty()).then(|| Undo::Restore {
                    up: done,
                    down: String::new(),
                });
                if errors.is_empty() {
                    ("Disconnected all VPNs".into(), Tone::Success, undo)
                } else {
                    (errors.join("; "), Tone::Error, undo)
                }
            }
            Op::Autoconnect(u, on) => match network::set_autoconnect(&u, on) {
                Outcome::Done(_) => (
                    format!(
                        "{} will {}connect automatically",
                        name(&u),
                        if on { "" } else { "not " }
                    ),
                    Tone::Success,
                    None,
                ),
                o => fail(o),
            },
            Op::Import(p) => fail(network::import_wireguard(&p)),
            Op::Undo(Undo::Reconnect(u)) => fail(network::connect(&u)),
            Op::Undo(Undo::Disconnect(u)) => fail(network::disconnect(&u)),
            Op::Undo(Undo::Restore { up, down }) => {
                let mut errors = Vec::new();
                if !down.is_empty()
                    && let Outcome::Failed(m) = network::disconnect(&down)
                {
                    errors.push(m);
                }
                for u in &up {
                    if let Outcome::Failed(m) = network::connect(u) {
                        errors.push(m);
                    }
                }
                if errors.is_empty() {
                    ("Restored previous VPNs".into(), Tone::Success, None)
                } else {
                    (errors.join("; "), Tone::Error, None)
                }
            }
        }
    }
}
