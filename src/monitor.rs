pub mod switch;
mod tailscale;
#[cfg(any(windows, test))]
mod windows_wifi;
use crate::{
    config::Settings,
    network::{
        self, Checks, Link, NmError, Outcome, Site, Speed, SpeedPhase, Traffic, Tunnel, Verdict,
    },
};
use eframe::egui::Context;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime},
};
pub use tailscale::TailscaleState;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Info,
    Success,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum QuitRequest {
    Immediate,
    AfterChange,
}

pub use crate::network::vpn::{Op, Undo};

#[derive(Clone, Debug)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub tone: Tone,
    pub at: Instant,
    pub undo: Option<Undo>,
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
    pub revision: u64,
    pub at: SystemTime,
    pub verdict: Verdict,
    pub checks: Checks,
}

#[derive(Clone, Debug)]
pub enum SettingsError {
    Read(String),
    Write(String),
}

pub struct State {
    pub link: Link,
    last_ssid: Option<String>,
    #[cfg(any(windows, test))]
    wifi_poll: windows_wifi::Poll,
    loss_notified: bool,
    pub traffic: Traffic,
    pub dashboard_visible: bool,
    pub checks: Option<Checks>,
    pub checking: bool,
    pub changing: bool,
    routes_changing: bool,
    pub revision: u64,
    pub verdict: Option<Verdict>,
    pub sites: Vec<Site>,
    pub inventory: Inventory,
    pub inventory_checked: Option<Instant>,
    pub tunnels: HashMap<String, Tunnel>,
    pub since: HashMap<String, Instant>,
    pub busy: HashSet<String>,
    /// Why the last connection attempt failed, by profile. Outlives the toast.
    pub failures: HashMap<String, String>,
    pub toasts: VecDeque<Toast>,
    pub last_undo: Option<Undo>,
    pub vpn_undo_expired: bool,
    pub speed: SpeedState,
    pub speeds: VecDeque<(SystemTime, Speed)>,
    pub history: VecDeque<CheckRecord>,
    pub settings: Settings,
    saved_settings: Settings,
    pub settings_error: Option<SettingsError>,
    pub tray: bool,
    pub tailscale: TailscaleState,
    pub destinations: Vec<crate::network::destination::Target>,
    pub tailnet_menu: Vec<(String, String, bool)>,
    pub tailnet_request: Option<(String, bool)>,
    pub requested_destination: Option<crate::network::destination::Target>,
    pub quit_request: Option<QuitRequest>,
    pub vpn_outcome: Option<String>,
    pub quitting: bool,
    next_toast: u64,
    requested_down: HashSet<String>,
    confirmed_down: HashSet<String>,
}

impl State {
    fn public_lookup(&self) -> bool {
        self.settings.onboarded && self.settings.public_ip
    }

    pub fn request_quit(&mut self) {
        self.quit_request.get_or_insert(if self.changing {
            QuitRequest::AfterChange
        } else {
            QuitRequest::Immediate
        });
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
            self.toasts.pop_front();
        }
    }
    fn clear_undo(&mut self, expired: bool) {
        self.vpn_undo_expired = expired;
        self.last_undo = None;
        for toast in &mut self.toasts {
            toast.undo = None;
        }
    }

    fn validate_undo(&mut self) {
        if self.inventory == Inventory::Ready
            && self
                .last_undo
                .as_ref()
                .is_some_and(|u| !u.still_applies(&self.sites))
        {
            self.clear_undo(true);
        }
    }

    // A partial recovery may have brought some requested disconnects back up.
    // Only carry verified removals into the next successful inventory read.
    fn confirm_disconnects(&mut self, tone: Tone, undo: Option<&Undo>) {
        self.confirmed_down = std::mem::take(&mut self.requested_down);
        if tone == Tone::Error {
            self.confirmed_down
                .retain(|id| undo.is_some_and(|u| u.expects_inactive(id)));
        }
    }

    // Reconcile the two active sets, including profiles removed entirely
    // between refreshes. Inactive profiles never need a per-row lookup.
    fn reconcile_active(&mut self, rows: &[Site], dropped: &mut Vec<String>) -> bool {
        let confirmed_down = std::mem::take(&mut self.confirmed_down);
        let previous = network::vpn::active(&self.sites);
        let current = network::vpn::active(rows);
        if previous == current {
            return false;
        }
        self.since.retain(|uuid, _| current.contains(uuid));
        let now = Instant::now();
        for uuid in current.difference(&previous) {
            self.since.insert(uuid.clone(), now);
        }
        for site in self.sites.iter().filter(|site| site.active) {
            if !current.contains(&site.uuid)
                && !self.requested_down.remove(&site.uuid)
                && !confirmed_down.contains(&site.uuid)
            {
                dropped.push(site.name.clone());
            }
        }
        true
    }

    // Missing radio readings don't confirm a switch. Keep the last known
    // identity across gaps without showing stale radio data in the UI.
    fn observe_ssid(&mut self, ssid: &str) -> bool {
        if ssid.is_empty() || self.last_ssid.as_deref() == Some(ssid) {
            return false;
        }
        self.last_ssid.replace(ssid.to_owned()).is_some()
    }

    fn update_link(&mut self, link: Link) -> bool {
        let changed_adapter = self.link.device != link.device || self.link.kind != link.kind;
        #[cfg(windows)]
        let changed_adapter = changed_adapter || self.link.interface_index != link.interface_index;
        if changed_adapter {
            self.traffic = Traffic::dashboard();
            self.last_ssid = None;
            #[cfg(any(windows, test))]
            self.wifi_poll.reset();
        }
        let ssid_changed = link
            .wifi
            .as_ref()
            .is_some_and(|w| self.observe_ssid(&w.ssid));
        let route_changed = changed_adapter
            || ssid_changed
            || self.link.gateway4 != link.gateway4
            || self.link.address4 != link.address4
            || self.link.address6 != link.address6
            || self.link.route6 != link.route6
            || self.link.has_ipv4 != link.has_ipv4;
        self.link = link;
        if route_changed {
            self.invalidate_checks();
        }
        route_changed
    }

    fn connection_notice(&mut self, verdict: &Verdict) -> Option<(&'static str, String)> {
        if !self.settings.notifications || crate::app::lock::ui_locked() {
            self.loss_notified = false;
            return None;
        }
        // A route change clears the live verdict immediately. Compare with
        // the last completed check so loss and recovery still get announced.
        match (self.history.front().map(|record| &record.verdict), verdict) {
            (Some(Verdict::Online | Verdict::Degraded(_)), Verdict::Offline(why)) => {
                self.loss_notified = true;
                Some(("Internet connection lost", why.clone()))
            }
            (_, Verdict::Online) if self.loss_notified => {
                self.loss_notified = false;
                Some((
                    "Back online",
                    "Your internet connection was restored.".into(),
                ))
            }
            (_, Verdict::Degraded(why)) if self.loss_notified => {
                self.loss_notified = false;
                Some(("Internet reachable again, but degraded", why.clone()))
            }
            _ => None,
        }
    }

    pub(crate) fn invalidate_checks(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.checks = None;
        self.verdict = None;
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

pub(crate) fn notify(summary: &str, body: &str) {
    if crate::app::lock::ui_locked() {
        return;
    }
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

// One route-changing operation at a time, including work started in the tray.
// Releasing the guard on every exit path also invalidates in-flight observations.
pub struct NetworkChange {
    monitor: Arc<Monitor>,
    routes: bool,
}

impl Drop for NetworkChange {
    fn drop(&mut self) {
        let mut s = self.monitor.lock();
        s.busy.clear();
        s.requested_down.clear();
        s.changing = false;
        s.routes_changing = false;
        if self.routes {
            s.invalidate_checks();
        }
        drop(s);
        self.monitor.changed();
        self.monitor.publish();
        self.monitor.poke(true, self.routes);
    }
}

impl Monitor {
    pub fn current_network(&self, revision: u64) -> bool {
        let s = self.lock();
        !s.routes_changing && !s.quitting && s.revision == revision
    }

    pub fn begin_change(self: &Arc<Self>, routes: bool) -> Option<NetworkChange> {
        self.begin_checked_change(routes, None)
    }

    fn begin_checked_change(
        self: &Arc<Self>,
        routes: bool,
        vpn: Option<&Op>,
    ) -> Option<NetworkChange> {
        let mut s = self.lock();
        if s.quitting || s.quit_request.is_some() {
            return None;
        }
        if s.changing {
            s.toast("A network change is still in progress.", Tone::Info, None);
            drop(s);
            self.changed();
            return None;
        }
        if let Some(op) = vpn {
            if s.inventory != Inventory::Ready && !matches!(op, Op::Import(_)) {
                s.toast(
                    "VPN status unavailable. Refresh NetworkManager and try again.",
                    Tone::Info,
                    None,
                );
                drop(s);
                self.changed();
                self.poke(true, false);
                return None;
            }
            if let Op::Undo(undo) = op
                && s.last_undo.as_ref() != Some(undo)
            {
                s.toast(
                    "VPNs changed. Review the active connections.",
                    Tone::Info,
                    None,
                );
                drop(s);
                self.changed();
                return None;
            }
            if routes {
                s.clear_undo(false);
            }
            if let Op::Connect(u) | Op::Disconnect(u) | Op::Switch(u) = op {
                s.failures.remove(u);
            }
            s.busy = match op {
                Op::Connect(u) | Op::Disconnect(u) | Op::Autoconnect(u, _) => {
                    HashSet::from([u.clone()])
                }
                Op::Import(_) => HashSet::from(["import".into()]),
                _ => s.sites.iter().map(|s| s.uuid.clone()).collect(),
            };
        }
        s.vpn_outcome = None;
        s.changing = true;
        s.routes_changing = routes;
        if routes {
            s.invalidate_checks();
        }
        drop(s);
        let permit = NetworkChange {
            monitor: self.clone(),
            routes,
        };
        self.changed();
        self.publish();
        Some(permit)
    }

    #[cfg(test)]
    pub(crate) fn without_workers(ctx: Context) -> Arc<Self> {
        Self::new(ctx, Settings::default())
    }

    fn new(ctx: Context, settings: Settings) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                link: Link::default(),
                last_ssid: None,
                #[cfg(any(windows, test))]
                wifi_poll: windows_wifi::Poll::default(),
                loss_notified: false,
                traffic: Traffic::dashboard(),
                dashboard_visible: true,
                checks: None,
                checking: false,
                changing: false,
                routes_changing: false,
                revision: 0,
                verdict: None,
                sites: Vec::new(),
                inventory: Inventory::Loading,
                inventory_checked: None,
                tunnels: HashMap::new(),
                since: HashMap::new(),
                busy: HashSet::new(),
                failures: HashMap::new(),
                toasts: VecDeque::new(),
                last_undo: None,
                vpn_undo_expired: false,
                speed: SpeedState::Idle,
                speeds: VecDeque::new(),
                history: VecDeque::new(),
                saved_settings: settings.clone(),
                settings,
                settings_error: None,
                tray: false,
                tailscale: TailscaleState::default(),
                destinations: Vec::new(),
                tailnet_menu: Vec::new(),
                tailnet_request: None,
                requested_destination: None,
                quit_request: None,
                vpn_outcome: None,
                quitting: false,
                next_toast: 0,
                requested_down: HashSet::new(),
                confirmed_down: HashSet::new(),
            }),
            wake: Mutex::new(Wake {
                profiles: true,
                checks: true,
            }),
            signal: Condvar::new(),
            ctx,
            refreshing: Mutex::new(()),
            on_change: Mutex::new(None),
        })
    }

    pub fn spawn(ctx: Context, settings: Result<Settings, String>) -> Arc<Self> {
        let m = Self::new(ctx, Settings::default());
        m.apply_loaded_settings(settings);
        let sampler = Arc::clone(&m);
        std::thread::Builder::new()
            .name("waypoint-traffic".into())
            .spawn(move || sampler.sample_traffic())
            .expect("counter thread");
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

    pub(crate) fn publish(&self) {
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

    pub fn set_destinations(&self, destinations: Vec<crate::network::destination::Target>) {
        self.lock().destinations = destinations;
        self.publish();
    }

    pub fn refresh(&self) {
        self.poke(true, true);
    }
    pub fn run_checks(&self) {
        self.poke(false, true);
    }

    // Fresh readings on the Wi-Fi screen also defer the next background read.
    #[cfg(any(windows, test))]
    pub fn observe_wifi(&self, adapter: &str, ssid: &str) -> bool {
        let mut s = self.lock();
        if s.link.kind != network::LinkKind::Wifi
            || s.link.device != adapter
            || !s.record_wifi(ssid, Instant::now())
        {
            return false;
        }
        drop(s);
        self.changed();
        self.publish();
        self.run_checks();
        true
    }

    pub fn dismiss(&self, id: u64) {
        let mut s = self.lock();
        s.toasts.retain(|t| t.id != id);
        drop(s);
        self.ctx.request_repaint();
    }

    pub fn info(&self, text: impl Into<String>, tone: Tone) {
        self.lock().toast(text, tone, None);
        self.ctx.request_repaint();
    }

    fn apply_loaded_settings(&self, loaded: Result<Settings, String>) {
        let mut s = self.lock();
        match loaded {
            Ok(settings) => {
                s.saved_settings = settings.clone();
                s.settings = settings;
                s.settings_error = None;
                if s.public_lookup() {
                    self.poke(false, true);
                }
            }
            Err(error) => {
                s.settings = Settings {
                    interval: crate::config::Interval::Manual,
                    notifications: false,
                    ..Settings::default()
                };
                s.settings_error = Some(SettingsError::Read(error));
            }
        }
        drop(s);
        self.changed();
    }

    pub fn retry_settings(&self) {
        self.retry_settings_with(Settings::load, Settings::save);
    }

    fn retry_settings_with(
        &self,
        load: impl FnOnce() -> Result<Settings, String>,
        save: impl FnOnce(&Settings, &Settings) -> Result<Settings, String>,
    ) {
        let issue = self.lock().settings_error.clone();
        match issue {
            Some(SettingsError::Read(_)) => self.apply_loaded_settings(load()),
            Some(SettingsError::Write(_)) => self.update_settings_with(|_| {}, save),
            None => {}
        }
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut Settings)) {
        self.update_settings_with(f, Settings::save);
    }

    fn update_settings_with(
        &self,
        f: impl FnOnce(&mut Settings),
        save: impl FnOnce(&Settings, &Settings) -> Result<Settings, String>,
    ) {
        let (snapshot, baseline) = {
            let mut s = self.lock();
            // A failed read must never let UI changes overwrite the original file.
            if matches!(s.settings_error, Some(SettingsError::Read(_))) {
                return;
            }
            self.edit_settings(&mut s, f);
            (s.settings.clone(), s.saved_settings.clone())
        };
        let result = save(&snapshot, &baseline);
        let mut s = self.lock();
        match result {
            Ok(saved) => {
                s.saved_settings = saved.clone();
                s.settings_error = None;
                self.edit_settings(&mut s, |settings| *settings = saved);
            }
            Err(error) => s.settings_error = Some(SettingsError::Write(error)),
        }
        drop(s);
        self.changed();
    }

    fn edit_settings(&self, s: &mut State, f: impl FnOnce(&mut Settings)) {
        let was_public = s.public_lookup();
        f(&mut s.settings);
        if !s.settings.notifications {
            s.loss_notified = false;
        }
        if s.public_lookup() != was_public {
            if let Some(checks) = &mut s.checks {
                checks.public_ip = None;
            }
            for record in &mut s.history {
                record.checks.public_ip = None;
            }
            if s.public_lookup() {
                self.poke(false, true);
            }
        }
    }

    pub fn set_tray(&self, ok: bool) {
        self.lock().tray = ok;
    }

    // Collect local byte counters independently of route, profile and internet
    // checks. Never hold the monitor lock while reading operating system data.
    fn sample_traffic(self: Arc<Self>) {
        loop {
            let (link, revision, rate, active) = {
                let s = self.lock();
                if s.quitting {
                    return;
                }
                // Visibility controls redraws only. Keep the same history in the tray.
                (
                    s.link.clone(),
                    s.revision,
                    s.settings.sample_rate,
                    s.dashboard_visible,
                )
            };
            #[cfg(windows)]
            let counters = network::windows::counters_by_index(link.interface_index);
            #[cfg(not(windows))]
            let counters = network::counters(&link.device);
            let mut redraw = false;
            {
                let mut s = self.lock();
                if s.revision == revision && !s.routes_changing && s.link.device == link.device {
                    let old = s.traffic.latest().copied();
                    s.traffic.set_rate(rate);
                    s.traffic.push(Instant::now(), &link.device, counters);
                    redraw = traffic_redraw(old.as_ref(), s.traffic.latest());
                }
            }
            if active && redraw {
                self.changed();
            }
            std::thread::sleep(rate.interval());
        }
    }

    fn run(self: Arc<Self>) {
        let mut pending_checks = false;
        let mut last_link: Option<Instant> = None;
        let mut last_profiles: Option<Instant> = None;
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
            self.refresh_tailscale(want_profiles);
            let now = Instant::now();
            let mut link_changed = false;
            if last_link.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(3))
                || want_checks
            {
                last_link = Some(now);
                let link = network::link();
                let mut s = self.lock();
                if s.link != link {
                    link_changed = true;
                    if s.update_link(link) {
                        last_checks = None;
                    }
                }
            }
            #[cfg(windows)]
            if self
                .lock()
                .poll_wifi(now, network::windows_wifi::current_ssid)
            {
                link_changed = true;
                last_checks = None;
            }
            if !cfg!(windows)
                && (want_profiles
                    || last_profiles
                        .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(5)))
            {
                last_profiles = Some(now);
                // Profile details may require several nmcli calls. Keep sampling
                // link changes and traffic even when one of those calls stalls.
                let m = self.clone();
                std::thread::spawn(move || m.refresh_profiles());
            }
            let interval = self.lock().settings.interval.secs();
            let due = match (last_checks, interval) {
                (None, _) => true,
                (Some(t), Some(i)) => now.duration_since(t) >= Duration::from_secs(i),
                (Some(_), None) => false,
            };
            pending_checks |= want_checks || due;
            if pending_checks && self.start_checks() {
                pending_checks = false;
                last_checks = Some(now);
            }
            if link_changed || want_profiles || want_checks {
                self.changed();
                self.publish();
            }
        }
    }

    fn refresh_profiles(self: &Arc<Self>) {
        let Ok(serial) = self.refreshing.try_lock() else {
            return;
        };
        let changed = self.refresh_profiles_serialized();
        drop(serial);
        if changed {
            self.publish();
        }
    }

    fn refresh_profiles_serialized(self: &Arc<Self>) -> bool {
        let result = network::profiles();
        let checked = Instant::now();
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
        let mut rerun = false;
        let changed;
        {
            let mut s = self.lock();
            match result {
                Ok(rows) => {
                    changed =
                        s.inventory != Inventory::Ready || s.sites != rows || s.tunnels != tunnels;
                    let loaded = s.inventory != Inventory::Loading;
                    if loaded && s.reconcile_active(&rows, &mut dropped) && !s.routes_changing {
                        s.invalidate_checks();
                        rerun = true;
                    }
                    s.sites = rows;
                    s.inventory = Inventory::Ready;
                    s.inventory_checked = Some(checked);
                    s.validate_undo();
                    s.tunnels = tunnels;
                }
                Err(e) => {
                    let inventory = match s.inventory {
                        Inventory::Ready | Inventory::Stale(_) if !s.sites.is_empty() => {
                            Inventory::Stale(e)
                        }
                        _ => Inventory::Failed(e),
                    };
                    changed = s.inventory != inventory;
                    s.inventory = inventory;
                    s.since.clear();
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
        if rerun {
            self.poke(false, true);
        }
        if changed {
            self.changed();
        }
        changed
    }

    fn start_checks(self: &Arc<Self>) -> bool {
        let (link, public_ip, revision) = {
            let mut s = self.lock();
            if s.routes_changing || s.checking {
                return false;
            }
            s.checking = true;
            (s.link.clone(), s.public_lookup(), s.revision)
        };
        self.ctx.request_repaint();
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let checks = network::checks(&link, public_ip);
            let verdict = network::verdict(&link, &checks);
            me.finish_checks(revision, checks, verdict);
        });
        true
    }

    fn finish_checks(&self, revision: u64, mut checks: Checks, verdict: Verdict) {
        let mut s = self.lock();
        s.checking = false;
        if s.revision != revision {
            drop(s);
            self.poke(false, true);
            return;
        }
        if !s.public_lookup() {
            checks.public_ip = None;
        }
        let notice = s.connection_notice(&verdict);
        s.history.push_front(CheckRecord {
            revision,
            at: SystemTime::now(),
            verdict: verdict.clone(),
            checks: checks.clone(),
        });
        s.history.truncate(50);
        s.checks = Some(checks);
        s.verdict = Some(verdict);
        drop(s);
        if let Some((title, message)) = notice {
            notify(title, &message);
        }
        self.changed();
        self.publish();
    }

    pub fn speed_test(self: &Arc<Self>) {
        const CHANGED: &str = "The network changed during the speed test. Run it again.";
        let revision = {
            let mut s = self.lock();
            if matches!(s.speed, SpeedState::Running(_)) {
                return;
            }
            if s.routes_changing {
                s.toast("Wait for the network change to finish.", Tone::Info, None);
                return;
            }
            s.speed = SpeedState::Running(SpeedPhase::Latency);
            s.revision
        };
        self.ctx.request_repaint();
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let result = network::speed_test(|phase| {
                let mut s = me.lock();
                if s.revision != revision || s.quitting {
                    return Err(CHANGED.into());
                }
                s.speed = SpeedState::Running(phase);
                drop(s);
                me.ctx.request_repaint();
                Ok(())
            });
            let mut s = me.lock();
            let result = if s.revision == revision {
                result
            } else {
                Err(CHANGED.into())
            };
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
        let routes = op.changes_connections();
        let Some(permit) = self.begin_checked_change(routes, Some(&op)) else {
            return false;
        };
        let me = self.clone();
        let attempted = match &op {
            Op::Connect(u) | Op::Switch(u) => Some(u.clone()),
            _ => None,
        };
        let undoing = matches!(op, Op::Undo(_));
        std::thread::spawn(move || {
            let (text, tone, undo) = me.execute(op);
            let _serial = me.refreshing.lock().unwrap_or_else(|e| e.into_inner());
            if routes {
                me.lock().confirm_disconnects(tone, undo.as_ref());
            }
            me.refresh_profiles_serialized();
            {
                let mut s = me.lock();
                if routes {
                    s.vpn_undo_expired = undoing && tone == Tone::Error && undo.is_none();
                    s.last_undo = undo;
                    s.validate_undo();
                }
                if let (Some(u), Tone::Error) = (attempted, tone) {
                    s.failures.insert(u, text.clone());
                }
                s.vpn_outcome = Some(text.clone());
                let action = if routes { s.last_undo.clone() } else { None };
                s.toast(text, tone, action);
            }
            drop(permit);
        });
        true
    }

    fn execute(&self, op: Op) -> (String, Tone, Option<Undo>) {
        let (outcome, undo) = network::vpn::execute(op, |uuid| {
            self.lock().requested_down.insert(uuid.to_owned());
        });
        let tone = match outcome {
            Outcome::Done(_) => Tone::Success,
            Outcome::Failed(_) => Tone::Error,
        };
        (outcome.message().to_owned(), tone, undo)
    }
}

#[cfg(test)]
mod tests;

// Continue recording every sample in the background. A flat zero series
// needs a redraw on entry and on the first new byte, not on every tick.
fn traffic_redraw(before: Option<&network::Sample>, after: Option<&network::Sample>) -> bool {
    match (before, after) {
        (Some(a), Some(b)) => {
            a.at != b.at
                && (b.gap_before
                    || a.down_mbps != 0.
                    || a.up_mbps != 0.
                    || b.down_mbps != 0.
                    || b.up_mbps != 0.)
        }
        (None, None) => false,
        _ => true,
    }
}
#[test]
fn idle_traffic_still_shows_transitions() {
    let a = network::Sample {
        at: Instant::now(),
        down_mbps: 0.,
        up_mbps: 0.,
        gap_before: false,
    };
    let b = network::Sample {
        at: a.at + Duration::from_millis(100),
        ..a
    };
    let busy = network::Sample { up_mbps: 1., ..b };
    assert!(!traffic_redraw(None, None));
    assert!(!traffic_redraw(Some(&a), Some(&b)));
    assert!(traffic_redraw(Some(&a), Some(&busy)));
    assert!(traffic_redraw(Some(&busy), Some(&a)));
    assert!(traffic_redraw(Some(&a), None));
}
