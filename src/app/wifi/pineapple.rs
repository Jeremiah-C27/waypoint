use super::*;
mod alerts;
mod analytics;
mod inventory;
mod reports;
use crate::network::pineapple::{self, Issue, Reading};

const FILE: &str = "pineapple.json";
const INTERVAL: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Settings {
    Https,
    UsbHttp,
}

impl Settings {
    fn url(self) -> &'static str {
        match self {
            Self::Https => "https://172.16.42.1:1471/",
            Self::UsbHttp => "http://172.16.42.1:1471/",
        }
    }
}

#[derive(Default, PartialEq, Debug)]
enum Approval {
    #[default]
    Idle,
    Checking(Settings),
    Opened,
    Away,
}

#[derive(PartialEq)]
enum Action {
    None,
    Open(Settings),
    #[cfg(windows)]
    SignIn,
    #[cfg(windows)]
    Forget,
    Approve(pineapple::Fingerprint),
    Retry,
}

#[derive(Default)]
struct Presence {
    job: Job<(Instant, Option<String>)>,
    result: Option<(Instant, Option<String>)>,
}

impl Presence {
    fn tick(&mut self, ctx: &Context, visible: bool, now: Instant) {
        if !visible {
            self.result = None;
            self.job.poll();
            return;
        }
        if let Some(result) = self.job.poll() {
            self.result = Some(result);
        }
        let age = self
            .result
            .as_ref()
            .map(|(at, _)| now.saturating_duration_since(*at));
        if age.is_some_and(|elapsed| elapsed > INTERVAL * 2) {
            self.result = None;
        }
        if !self.job.busy() && age.is_none_or(|elapsed| elapsed >= INTERVAL) {
            let repaint = ctx.clone();
            self.job.start(move || {
                let adapter = pineapple::local_adapter();
                let at = Instant::now();
                repaint.request_repaint();
                (at, adapter)
            });
        }
        ctx.request_repaint_after(if self.job.busy() {
            Duration::from_millis(500)
        } else {
            INTERVAL.saturating_sub(age.unwrap_or_default())
        });
    }

    fn status(&self) -> String {
        match &self.result {
            None => "Checking USB Ethernet…".into(),
            Some((_, None)) => "Waiting for USB Ethernet on 172.16.42.x".into(),
            Some((_, Some(adapter))) => format!("USB adapter detected · {adapter}"),
        }
    }
}

#[derive(Default)]
pub(super) struct Sensor {
    enabled: Option<bool>,
    analytics: analytics::Analytics,
    alerts: alerts::Alerts,
    reports: reports::Reports,
    identity: Option<pineapple::Fingerprint>,
    pub(super) notifications: Vec<&'static str>,
    #[cfg(windows)]
    reconnect: Option<pineapple::Fingerprint>,
    #[cfg(windows)]
    password: zeroize::Zeroizing<String>,
    #[cfg(windows)]
    remember: bool,
    #[cfg(windows)]
    session: Option<pineapple::session::Session>,
    presence: Presence,
    approval: Approval,
    approved: Option<pineapple::Fingerprint>,
    setup_error: Option<String>,
    job: Job<(Instant, Result<Reading, Issue>)>,
    next: Option<Instant>,
    last: Option<Result<Reading, Issue>>,
    traces: std::collections::BTreeMap<String, VecDeque<Point>>,
}

fn frequency(mhz: u32) -> (String, Option<u32>) {
    match mhz {
        2412..=2472 if (mhz - 2407).is_multiple_of(5) => ("2.4 GHz".into(), Some((mhz - 2407) / 5)),
        2484 => ("2.4 GHz".into(), Some(14)),
        5955..=7115 if mhz.is_multiple_of(5) => ("6 GHz".into(), Some((mhz - 5950) / 5)),
        5005..=5900 if mhz.is_multiple_of(5) => ("5 GHz".into(), Some((mhz - 5000) / 5)),
        _ => (format!("{mhz} MHz"), None),
    }
}

impl Sensor {
    pub(super) fn tick(&mut self, ctx: &Context, visible: bool) {
        self.tick_at(ctx, visible, Instant::now());
    }

    fn tick_at(&mut self, ctx: &Context, visible: bool, now: Instant) {
        self.reports.prune(now);
        #[cfg(windows)]
        if !visible && !self.password.is_empty() {
            self.password = Default::default();
        }
        if self.enabled.is_none() && self.setup_error.is_none() {
            match config::load_json::<bool>(FILE) {
                Ok(enabled) => self.enabled = Some(enabled),
                Err(error) => self.setup_error = Some(error),
            }
        }
        #[cfg(windows)]
        if self.session.is_some() {
            while let Some((at, event)) = self.session.as_ref().and_then(|session| session.poll()) {
                if event.is_err() {
                    if matches!(
                        event,
                        Err(Issue::Usb | Issue::Transport | Issue::SessionEnded)
                    ) && (matches!(self.last, Some(Ok(_))) || self.identity.is_some())
                        && self.alerts.reconnect()
                    {
                        self.reconnect = self.identity;
                    }
                    self.session = None;
                }
                self.record(at, event);
                ctx.request_repaint();
            }
            if self.session.is_some() {
                ctx.request_repaint_after(Duration::from_secs(1));
                return;
            }
        }
        let focused = ctx.input(|i| i.focused);
        self.returned(focused);
        if let Some((at, result)) = self.job.poll() {
            if self.enabled == Some(true) && now.saturating_duration_since(at) <= INTERVAL {
                self.record(at, result);
                if let Some(settings) = self.should_open(visible && focused) {
                    ctx.open_url(egui::OpenUrl::new_tab(settings.url()));
                }
            } else {
                self.approval = Approval::Idle;
            }
        }
        #[cfg(windows)]
        if !self.alerts.reconnect() {
            self.reconnect = None;
        }
        #[cfg(windows)]
        if let Some(pin) = self.reconnect {
            self.presence.tick(ctx, true, now);
            if let Some((at, Some(_))) = &self.presence.result
                && self.next.is_some_and(|t| *at >= t)
            {
                self.retry();
                self.session = Some(pineapple::session::Session::start(
                    ctx.clone(),
                    pineapple::session::Login::Reconnect(pin),
                ));
                ctx.request_repaint();
            }
            return;
        }
        let local_only = self.enabled != Some(true) || self.paused();
        self.presence.tick(ctx, visible && local_only, now);
        if local_only {
            return;
        }
        if self
            .next
            .is_some_and(|t| now.saturating_duration_since(t) > INTERVAL * 2)
        {
            self.last = None;
        }
        if !self.job.busy() && self.next.is_none_or(|deadline| now >= deadline) {
            let repaint = ctx.clone();
            let approved = self.approved.take();
            let settings = matches!(self.approval, Approval::Checking(_));
            self.job.start(move || {
                let result = pineapple::read(approved, settings);
                repaint.request_repaint();
                (Instant::now(), result)
            });
        }
        ctx.request_repaint_after(if self.job.busy() {
            Duration::from_millis(500)
        } else {
            self.next.unwrap_or(now).saturating_duration_since(now)
        });
    }

    fn record(&mut self, now: Instant, result: Result<Reading, Issue>) {
        if let Ok(r) = &result
            && r.identity != self.identity
        {
            self.identity = r.identity;
            self.analytics = Default::default();
            self.traces.clear();
            self.reports.reset_device();
            self.notifications.clear();
            self.alerts
                .select(&self.identity.map(|id| id.label()).unwrap_or_default());
        }
        let sample = result.as_ref().ok();
        if let (Some(Ok(previous)), Some(next)) = (&self.last, sample)
            && next.uptime < previous.uptime
        {
            self.traces.clear();
        }
        self.analytics.record(now, sample);
        let cpu = self.analytics.cpu();
        self.reports.record(now, sample, cpu);
        if matches!(self.last, Some(Ok(_))) {
            match &result {
                Err(Issue::Usb) => self.reports.event_at(now, "USB disconnected"),
                Err(Issue::ChangedHost) => self.reports.event_at(now, "Device identity changed"),

                _ => {}
            }
        }
        for alert in self.alerts.record(now, sample, cpu) {
            self.reports.event_at(now, alert);
            if now.elapsed() <= Duration::from_secs(10) && !self.notifications.contains(&alert) {
                self.notifications.push(alert);
            }
        }
        let links = result.as_ref().map_or(&[][..], |r| r.links.as_slice());
        for link in links {
            self.traces.entry(link.adapter.clone()).or_default();
        }
        self.traces.retain(|name, trace| {
            while trace
                .front()
                .is_some_and(|p| now.duration_since(p.at) > Duration::from_secs(300))
            {
                trace.pop_front();
            }
            let link = links.iter().find(|l| &l.adapter == name);
            let value = link.map(|l| l.dbm);
            let (band, channel) = link.map(|l| frequency(l.mhz)).unwrap_or_default();
            if value.is_none() && !trace.iter().any(|p| p.value.is_some()) {
                return false;
            }
            trace.push_back(Point {
                at: now,
                value,
                changed_ap: false,
                channel,
                band,
                rx: link.and_then(|l| l.rx),
                tx: link.and_then(|l| l.tx),
            });
            true
        });
        self.next = Some(now + INTERVAL);
        self.last = Some(result);
    }

    #[cfg(windows)]
    pub(super) fn stop_session(&mut self) {
        self.password = Default::default();
        self.reconnect = None;
        if self.session.take().is_some() {
            self.last = Some(Err(Issue::SessionEnded));
            self.traces.clear();
        }
    }

    fn paused(&self) -> bool {
        matches!(self.last, Some(Err(issue)) if issue.needs_action())
    }

    // Only open settings after a fresh USB and host identity check.
    fn should_open(&mut self, active: bool) -> Option<Settings> {
        let Approval::Checking(settings) = self.approval else {
            return None;
        };
        if active && matches!(self.last, Some(Err(issue)) if issue.rejected()) {
            self.approval = Approval::Opened;
            Some(settings)
        } else {
            self.approval = Approval::Idle;
            None
        }
    }

    fn returned(&mut self, focused: bool) {
        match (&self.approval, focused) {
            (Approval::Opened, false) => self.approval = Approval::Away,
            (Approval::Away, true) => self.retry(),
            _ => {}
        }
    }

    fn retry(&mut self) {
        #[cfg(windows)]
        {
            self.reconnect = None;
        }
        self.approval = Approval::Idle;
        self.approved = None;
        self.last = None;
        self.next = None;
    }

    fn set_enabled(&mut self, enabled: bool) {
        if let Err(error) = config::save_json(FILE, &enabled) {
            self.setup_error = Some(error);
            return;
        }
        self.reset_connection(enabled);
    }

    fn reset_connection(&mut self, enabled: bool) {
        if !enabled {
            self.reports.disconnected();
        }
        *self = Self {
            identity: self.identity,
            alerts: std::mem::take(&mut self.alerts),
            reports: std::mem::take(&mut self.reports),
            enabled: Some(enabled),
            ..Default::default()
        };
    }

    pub(super) fn health_reports(&mut self, ui: &mut Ui) {
        self.reports.show(ui);
    }
    pub(super) fn show(&mut self, ui: &mut Ui, tab: Tab) {
        card(ui, |ui| {
            let enabled = self.enabled == Some(true);
            ui.horizontal_wrapped(|ui| {
                label(
                    ui,
                    text(
                        if self.alerts.name().is_empty() || !matches!(self.last, Some(Ok(_))) {
                            "WiFi Pineapple Mark VII"
                        } else {
                            self.alerts.name()
                        },
                        15.,
                        Weight::Semibold,
                        TEXT,
                    ),
                );
                if self.enabled.is_some()
                    && Button::ghost(if enabled { "Disconnect" } else { "Pair device" })
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                {
                    self.set_enabled(!enabled);
                    ui.ctx().request_repaint();
                }
            });
            if !enabled || self.paused() {
                description(ui, &self.presence.status());
            }
            if let Some(error) = &self.setup_error {
                description(ui, error);
                if Button::ghost("Retry settings").show(ui).clicked() {
                    self.setup_error = None;
                    self.enabled = None;
                    ui.ctx().request_repaint();
                }
            }
            if self.enabled != Some(true) {
                return;
            }
            #[cfg(windows)]
            if self.session.is_some() && self.last.is_none() {
                description(ui, "Connecting…");
                return;
            }
            #[cfg(windows)]
            if self.reconnect.is_some() {
                ui.horizontal_wrapped(|ui| {
                    description(ui, "Waiting for USB · Reconnect enabled");
                    if Button::ghost("Cancel").size(Size::Small).show(ui).clicked() {
                        self.reconnect = None;
                        self.last = Some(Err(Issue::SessionEnded));
                    }
                });
                return;
            }
            match self.last.as_ref() {
                None => description(ui, "Checking USB connection…"),
                Some(Err(issue)) => {
                    let waiting = matches!(self.approval, Approval::Opened | Approval::Away);
                    if issue.needs_action() && !matches!(self.presence.result, Some((_, Some(_)))) {
                        return;
                    }
                    #[cfg(windows)]
                    let action = if matches!(
                        issue,
                        Issue::NoKey
                            | Issue::Authentication
                            | Issue::Rejected(_)
                            | Issue::UnlockKey
                            | Issue::Statistics
                            | Issue::SessionEnded
                            | Issue::NoSaved
                            | Issue::Removed
                            | Issue::Store
                    ) {
                        login_form(ui, *issue, &mut self.password, &mut self.remember)
                    } else {
                        setup(ui, *issue, waiting)
                    };
                    #[cfg(not(windows))]
                    let action = setup(ui, *issue, waiting);
                    if action != Action::None {
                        self.retry();
                        #[cfg(windows)]
                        {
                            use pineapple::session::{Login, Session};
                            let password = std::mem::take(&mut self.password);
                            let login = match action {
                                Action::Forget => Some(Login::Forget),
                                Action::SignIn if password.is_empty() => Some(Login::Saved),
                                Action::SignIn => Some(Login::Password(password, self.remember)),
                                _ => None,
                            };
                            if let Some(login) = login {
                                self.session = Some(Session::start(ui.ctx().clone(), login));
                            }
                        }
                        if let Action::Approve(pin) = action {
                            self.approved = Some(pin);
                        }
                        if let Action::Open(settings) = action {
                            self.approval = Approval::Checking(settings);
                        }
                        ui.ctx().request_repaint();
                    }
                }
                Some(Ok(reading)) => {
                    #[cfg(windows)]
                    let temporary = self.session.is_some();
                    #[cfg(not(windows))]
                    let temporary = false;
                    ui.horizontal_wrapped(|ui| {
                        pill(ui, "Connected", SUCCESS, true);
                        description(
                            ui,
                            &format!(
                                "Up {}h {}m   ·   {} s refresh",
                                reading.uptime / 3600,
                                reading.uptime / 60 % 60,
                                if temporary { 1 } else { INTERVAL.as_secs() }
                            ),
                        );
                    });
                    ui.add_space(6.);
                    match tab {
                        Tab::Overview => {
                            for link in &reading.links {
                                let (band, ch) = frequency(link.mhz);
                                let channel = ch.map(|v| format!(" · Ch {v}")).unwrap_or_default();
                                let title = format!(
                                    "{}    {} dBm   ·   {band}{channel}",
                                    link.adapter, link.dbm
                                );
                                crate::widgets::collapsing_with(
                                    ui,
                                    ("overview-signal", &link.adapter),
                                    &title,
                                    false,
                                    |ui| {
                                        if let Some(trace) = self.traces.get(&link.adapter) {
                                            history(ui, trace, true, 300.);
                                        }
                                    },
                                );
                            }
                            description(ui, "Device health · Last 5 minutes");
                            self.analytics.overview(ui);
                            widgets::divider(ui);
                            inventory::overview(ui, reading);
                        }
                        Tab::Interfaces => {
                            description(ui, "Interface activity · Last 5 minutes");
                            self.analytics.interfaces(ui, reading, &self.traces);
                        }
                        Tab::Diagnostics => inventory::diagnostics(ui, reading),
                        Tab::Quality | Tab::Security | Tab::Reports => {}
                    }
                }
            }
        });
        if tab == Tab::Diagnostics && self.identity.is_some() && self.enabled == Some(true) {
            ui.add_space(10.);
            card(ui, |ui| self.alerts.show(ui));
        }
        ui.add_space(10.);
    }
}

#[cfg(windows)]
fn login_form(ui: &mut Ui, issue: Issue, password: &mut String, remember: &mut bool) -> Action {
    use Issue::*;
    let message = match issue {
        Statistics => "Couldn’t read device health. Reconnect or retry your key.",
        SessionEnded => "Session ended. Check the password and USB connection.",
        NoSaved => "No saved password for this device.",
        Removed => "Saved password removed.",
        Store => "Credential Manager unavailable. Try without saving.",
        _ => "",
    };
    if !message.is_empty() {
        description(ui, message);
    }
    widgets::password(
        ui,
        "Device password",
        password,
        "Enter password",
        ui.available_width().min(320.),
    );
    let action = ui
        .horizontal_wrapped(|ui| {
            if !password.is_empty() {
                crate::widgets::checkbox(ui, remember, "Remember on this PC");
            }
            if Button::ghost(if password.is_empty() {
                "Use saved"
            } else {
                "Connect"
            })
            .size(Size::Small)
            .show(ui)
            .clicked()
            {
                return Action::SignIn;
            }
            if password.is_empty()
                && Button::ghost("Forget saved")
                    .size(Size::Small)
                    .show(ui)
                    .clicked()
            {
                return Action::Forget;
            }
            if Button::ghost("Retry key")
                .size(Size::Small)
                .show(ui)
                .clicked()
            {
                return Action::Retry;
            }
            Action::None
        })
        .inner;
    if issue.rejected() && action == Action::None {
        return ui
            .collapsing("Device settings", |ui| setup(ui, issue, false))
            .body_returned
            .unwrap_or(Action::None);
    }
    action
}

fn setup(ui: &mut Ui, issue: Issue, waiting: bool) -> Action {
    use Issue::*;
    let help = match issue {
        Usb => "Connect the USB cable. Check the 172.16.42.x adapter.",
        Client => "Install or repair OpenSSH.",
        Transport => "No response. Check USB and SSH.",
        Confirm(_) => "Verify the device fingerprint before approving.",
        UnknownHost => "Cannot verify the device key.",
        NoKey => "No SSH key available.",
        UnlockKey => "Unlock your SSH key and retry.",
        ChangedHost => "Device key changed or revoked. Verify the device.",
        Authentication | Rejected(_) if waiting => "Return here after checking settings.",
        Authentication | Rejected(_) => "SSH key rejected.",
        #[cfg(any(windows, test))]
        SessionEnded => "Session ended.",
        #[cfg(windows)]
        Helper => "Extract waypoint-health.exe alongside Waypoint.",
        #[cfg(windows)]
        Store | NoSaved | Removed => "Check saved credentials.",
        Statistics => "Device statistics unavailable.",
    };
    description(ui, help);
    if let Confirm(pin) = issue {
        ui.add(
            egui::Label::new(egui::RichText::new(pin.label()).monospace())
                .wrap()
                .selectable(true),
        );
    }
    if issue.rejected() {
        description(ui, "HTTP is unencrypted. Use only on trusted USB.");
    }
    ui.horizontal_wrapped(|ui| {
        if let Confirm(pin) = issue
            && Button::ghost("Approve device")
                .size(Size::Small)
                .show(ui)
                .clicked()
        {
            return Action::Approve(pin);
        }
        let open = issue.rejected()
            && Button::ghost("Settings · HTTPS")
                .size(Size::Small)
                .show(ui)
                .clicked();
        if issue.rejected()
            && Button::ghost("USB settings · HTTP")
                .size(Size::Small)
                .show(ui)
                .clicked()
        {
            return Action::Open(Settings::UsbHttp);
        }
        let retry = Button::ghost("Check again")
            .size(Size::Small)
            .show(ui)
            .clicked();
        description(
            ui,
            if issue.needs_action() {
                "Sync paused"
            } else {
                "Retrying automatically"
            },
        );
        if open {
            Action::Open(Settings::Https)
        } else if retry {
            Action::Retry
        } else {
            Action::None
        }
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_status_is_independent_of_login_and_clears_on_unplug() {
        let now = Instant::now();
        let mut sensor = Sensor {
            enabled: Some(false),
            ..Default::default()
        };
        sensor.presence.result = Some((now, Some("Ethernet 5 · 172.16.42.108".into())));
        let status = sensor.presence.status();
        assert!(status.contains("Ethernet 5") && !status.contains("verified"));
        sensor.enabled = Some(true);
        sensor.record(now, Err(Issue::Authentication));
        assert_eq!(sensor.presence.status(), status);
        sensor.presence.result = Some((now, None));
        assert!(sensor.presence.status().contains("Waiting"));
        sensor.presence.tick(&egui::Context::default(), false, now);
        assert!(sensor.presence.result.is_none() && !sensor.presence.job.busy());
    }

    #[test]
    fn local_detection_never_starts_an_ssh_job() {
        for enabled in [false, true] {
            let mut sensor = Sensor {
                enabled: Some(enabled),
                ..Default::default()
            };
            if enabled {
                sensor.record(Instant::now(), Err(Issue::Authentication));
            }
            sensor.tick(&egui::Context::default(), true);
            assert!(sensor.presence.job.busy());
            assert!(!sensor.job.busy());
        }
    }

    #[test]
    fn settings_require_fresh_verified_device_and_active_page() {
        for (issue, active) in [
            (Issue::ChangedHost, true),
            (Issue::Usb, true),
            (Issue::UnknownHost, true),
            (Issue::Authentication, false),
        ] {
            let mut sensor = Sensor {
                approval: Approval::Checking(Settings::Https),
                ..Default::default()
            };
            sensor.record(Instant::now(), Err(issue));
            assert_eq!(sensor.should_open(active), None);
            assert_eq!(sensor.approval, Approval::Idle);
        }
    }

    #[test]
    fn http_requires_explicit_choice_and_fresh_host_check() {
        let mut sensor = Sensor::default();
        sensor.record(Instant::now(), Err(Issue::Authentication));
        assert_eq!(sensor.should_open(true), None);
        sensor.approval = Approval::Checking(Settings::UsbHttp);
        sensor.record(Instant::now(), Err(Issue::ChangedHost));
        assert_eq!(sensor.should_open(true), None);
        sensor.approval = Approval::Checking(Settings::UsbHttp);
        sensor.record(Instant::now(), Err(Issue::Authentication));
        assert_eq!(
            sensor.should_open(true).map(Settings::url),
            Some("http://172.16.42.1:1471/")
        );
        assert_eq!(sensor.should_open(true), None);
        assert_eq!(Settings::Https.url(), "https://172.16.42.1:1471/");
    }

    #[test]
    fn return_from_settings_rechecks_once_without_reopening() {
        let mut sensor = Sensor {
            approval: Approval::Checking(Settings::Https),
            ..Default::default()
        };
        sensor.record(Instant::now(), Err(Issue::Authentication));
        assert_eq!(sensor.should_open(true), Some(Settings::Https));
        sensor.returned(true);
        assert!(sensor.paused());
        sensor.returned(false);
        sensor.returned(true);
        assert!(sensor.last.is_none());
        sensor.record(Instant::now(), Err(Issue::Authentication));
        assert_eq!(sensor.should_open(true), None);
        sensor.returned(false);
        sensor.returned(true);
        assert!(sensor.paused());
    }

    #[test]
    fn setup_pauses_for_user_action_and_rechecks_from_usb() {
        let mut sensor = Sensor::default();
        let pin = pineapple::Fingerprint::parse(&format!("SHA256:{}", "a".repeat(43))).unwrap();
        for issue in [
            Issue::Confirm(pin),
            Issue::Rejected(pin),
            Issue::UnlockKey,
            Issue::NoKey,
            Issue::Usb,
            Issue::Client,
            Issue::Transport,
            Issue::UnknownHost,
            Issue::ChangedHost,
            Issue::Authentication,
            Issue::Statistics,
        ] {
            sensor.record(Instant::now(), Err(issue));
            assert_eq!(
                sensor.paused(),
                !matches!(issue, Issue::Usb | Issue::Transport)
            );
            sensor.retry();
            assert!(!sensor.paused() && sensor.next.is_none() && sensor.last.is_none());
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Default::default(), vec2(365., 800.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    setup(ui, issue, false);
                    assert!(ui.min_rect().width() <= 350.);
                });
            });
        }
    }

    fn reading() -> Reading {
        Reading {
            identity: None,
            uptime: 100,
            health: Default::default(),
            links: vec![pineapple::Link {
                adapter: "wlan3".into(),
                dbm: -52,
                mhz: 5180,
                rx: Some(100.),
                tx: None,
            }],
        }
    }

    #[test]
    fn explicit_disconnect_keeps_exportable_samples() {
        let mut sensor = Sensor::default();
        sensor.record(Instant::now(), Ok(reading()));
        sensor.reset_connection(false);
        assert!(sensor.last.is_none() && sensor.traces.is_empty());
        assert_eq!(sensor.reports.len(), 1);
        sensor.reset_connection(true);
        assert_eq!(sensor.reports.len(), 1);
    }

    #[test]
    fn disconnect_breaks_graph_and_old_history_expires() {
        let mut sensor = Sensor::default();
        let start = Instant::now();
        sensor.record(start, Ok(reading()));
        sensor.record(start + INTERVAL, Err(Issue::Usb));
        assert!(matches!(sensor.last, Some(Err(_))));
        sensor.record(start + INTERVAL * 2, Ok(reading()));
        let trace = &sensor.traces["wlan3"];
        assert_eq!(trace[0].channel, Some(36));
        assert_eq!(trace[0].rx, Some(100.));
        assert_eq!(trace[1].channel, None);
        assert_eq!(
            trace.iter().map(|p| p.value).collect::<Vec<_>>(),
            [Some(-52), None, Some(-52)]
        );
        sensor.record(start + Duration::from_secs(307), Err(Issue::Usb));
        assert!(sensor.traces.is_empty());
    }

    #[test]
    fn all_tabs_fit_with_live_telemetry_and_no_host_wifi() {
        for width in [350., 440., 600., 940.] {
            let ctx = egui::Context::default();
            crate::theme::install(&ctx);
            let mut panel = Panel {
                error: Some("Wi-Fi unavailable"),
                ..Default::default()
            };
            panel.sensor.enabled = Some(true);
            let now = Instant::now();
            for i in 0..3 {
                let mut r = reading();
                r.health.cpu = Some((100 + i * 100, 30 + i * 40));
                r.health.ram = Some(35);
                r.health.temperature = Some(43.);
                r.health.firmware = Some("2.1.3".into());
                r.health.radios.push(("wlan0-1".into(), "AP".into()));
                r.health.physical.insert("wlan0-1".into(), 7);
                r.health.physical.insert("wlan3".into(), 7);
                r.health.interfaces.insert(
                    "wlan3".into(),
                    pineapple::InterfaceHealth {
                        bytes: Some((i * 10000, i * 20000)),
                        packets: Some((100, 200)),
                        channel: Some(36),
                        state: "Up",
                        totals: Some((0, 2)),
                    },
                );
                panel.sensor.record(now - Duration::from_secs(2 - i), Ok(r));
            }
            for tab in [
                Tab::Overview,
                Tab::Interfaces,
                Tab::Quality,
                Tab::Diagnostics,
                Tab::Security,
                Tab::Reports,
            ] {
                panel.tab = tab;
                panel.reviews.init_fixture();
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Default::default(), vec2(width, 1600.))),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(Frame::NONE)
                        .show(ctx, |ui| {
                            panel.show(ui, &Link::default(), None);
                            assert!(
                                ui.min_rect().width() <= width + 1.,
                                "{:?} exceeds {width}",
                                ui.min_rect()
                            );
                        });
                });
            }
        }
    }

    #[test]
    fn sensor_visible_even_without_laptop_wifi() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut panel = Panel {
            error: Some("No laptop Wi-Fi"),
            ..Default::default()
        };
        panel.sensor.enabled = Some(true);
        panel.sensor.record(Instant::now(), Ok(reading()));
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Default::default(), vec2(395., 800.))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(Frame::NONE)
                .show(ctx, |ui| {
                    panel.show(ui, &Link::default(), None);
                    assert!(ui.min_rect().width() <= 396., "{:?}", ui.min_rect());
                    assert!(ui.min_rect().height() > 100.);
                });
        });
    }
}
