mod finder;
mod ports;
use super::*;
use crate::{
    monitor::switch::{INTERVAL, Reading, Status, Watch, credentials},
    network::snmp::{Cable, Interfaces, Login, MAX_PORTS, Problem, Profile, Session},
};

#[derive(Default)]
pub(super) struct Panel {
    form: Login,
    pub(super) target: Option<inventory::Target>,
    ports: ports::View,
    remember: bool,
    saved_revision: Option<u64>,
    pub(super) focus: bool,
    focus_user: bool,
    cable: Option<Cable>,
    cable_vlan: String,
    discovered: Option<(Discovery, u64)>,
    work: Job<Action>,
    discard_reply_secrets: bool,
    watch: Option<Watch>,
    finder: Option<finder::Finder>,
    message: Option<Notice>,
}

enum Notice {
    Text(&'static str, Color32),
    Paused { subject: String, reason: String },
    Problem(Problem),
}

fn show_problem(ui: &mut Ui, problem: Problem, profile: Profile) -> bool {
    banner(ui, WARNING, problem.message_for(profile));
    problem.suggest_unifi(profile) &&
        Button::new("Switch to UniFi").size(Size::Small)
            .tooltip("Keep the switch and username. Clear passphrases and enter the UniFi SNMPv3 password.")
            .show(ui).clicked()
}

enum Discovery {
    Map(Box<Status>),
    Names(Interfaces, Option<Problem>),
}

fn read_map(session: &mut Session, current: impl Fn() -> bool) -> Result<Discovery, Problem> {
    match session.poll(&[], &current).and_then(Status::snapshot) {
        Ok(state) => Ok(Discovery::Map(Box::new(state))),
        // Keep name selection available on agents with a restricted IF-MIB.
        Err(
            error @ (Problem::Format | Problem::Missing | Problem::NoInterfaces | Problem::Denied),
        ) if current() => session
            .interfaces(current)
            .map(|names| Discovery::Names(names, Some(error))),
        Err(error) => Err(error),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadReason {
    PickDevice,
    Resume,
    Explicit,
}

fn restore_selection(current: &Login, loaded: &mut Login, reason: LoadReason, cable: bool) {
    if cable {
        // Reconfirm the learned port after monitoring stops.
        loaded.indices.clear();
    } else if reason == LoadReason::Resume
        && current.address == loaded.address
        && current.port == loaded.port
        && current.profile == loaded.profile
        && current.username == loaded.username
    {
        // Site logins intentionally have no indices. Keep this device's local
        // selection instead of silently widening the next poll to every port.
        loaded.indices.clone_from(&current.indices);
    }
}

enum Action {
    List(
        Login,
        Result<Discovery, Problem>,
        u64,
        Option<Result<(), &'static str>>,
    ),
    Load(Result<Login, &'static str>, u64, LoadReason),
    Save(Login, Result<(), &'static str>, u64),
    Forget(Result<(), &'static str>),
}

impl Panel {
    pub(super) fn lock_inputs(&mut self) {
        self.discard_reply_secrets = self.work.busy();
        self.ports.lock_inputs();
        self.clear_login();
    }

    fn clear_login(&mut self) {
        if !self.form.auth.is_empty() || !self.form.privacy.is_empty() {
            self.message = Some(Notice::Text(
                "Login cleared on lock. Load saved or enter it again.",
                TEXT_2,
            ));
        }
        self.form.clear_passwords();
        self.saved_revision = None;
        self.remember = false;
    }

    fn poll_work(&mut self) -> Option<Action> {
        let reply = self.work.poll();
        if self.work.busy() || !std::mem::take(&mut self.discard_reply_secrets) {
            return reply;
        }
        match reply {
            Some(Action::Load(Ok(_), _, _)) => {
                self.message = Some(Notice::Text(
                    "Login cleared on lock. Choose Load saved.",
                    TEXT_2,
                ));
                None
            }
            other => other,
        }
    }

    pub(super) fn shortcut(&mut self, port: u16) {
        *self = Self::default();
        self.form.address = "127.0.0.1".into();
        self.form.port = port.to_string();
        self.focus_user = true;
        self.message = Some(Notice::Text(
            "Temporary Tailscale shortcut. Keep it open during monitoring. Do not save this temporary address.",
            TEXT_2,
        ));
    }
    pub(super) fn empty(&self) -> bool {
        self.can_prepare()
            && self.form.address.is_empty()
            && self.form.username.is_empty()
            && self.form.auth.is_empty()
            && self.form.privacy.is_empty()
            && self.cable.is_none()
            && self.discovered.is_none()
    }

    pub(super) fn can_prepare(&self) -> bool {
        self.watch.is_none() && !self.work.busy()
    }

    pub(super) fn check_target(
        &mut self,
        dir: Option<&teleport::Directory<'_>>,
        extra: &[crate::network::teleport::direct::inventory::Switch],
    ) {
        use inventory::TargetState;
        // The pause notice can contain site names and private addresses.
        if let Some(Notice::Paused { subject, .. }) = &self.message
            && dir.is_none_or(|d| *subject != d.data.subject)
        {
            self.message = None;
        }
        let Some(target) = &self.target else { return };
        if self.work.busy() {
            return;
        }
        let state = dir.map_or(TargetState::Unconfirmed, |d| target.check(d, extra));
        let message = match state {
            TargetState::Current => return,
            TargetState::Unconfirmed if self.watch.is_some() => return,
            TargetState::Changed(reason) if self.watch.is_some() => Notice::Paused {
                subject: dir.map(|d| d.data.subject.clone()).unwrap_or_default(),
                reason: format!(
                    "Monitoring paused. {reason} Select the switch again in UniFi devices before restarting."
                ),
            },
            _ => Notice::Text(
                "The UniFi site, switch or tunnel changed. Select the switch again before reading it.",
                WARNING,
            ),
        };
        // Dropping the watch disconnects the worker and invalidates its
        // in-flight poll. Never reuse this login or port selection at a new IP.
        *self = Self {
            message: Some(message),
            ..Self::default()
        };
    }

    pub(super) fn paused(&self) -> Option<&str> {
        match &self.message {
            Some(Notice::Paused { reason, .. }) => Some(reason),
            _ => None,
        }
    }

    pub(super) fn prepare(&mut self, ip: std::net::Ipv4Addr, shared: bool) -> bool {
        if !self.can_prepare() || !ip.is_private() {
            return false;
        }
        // A different location may use exactly the same address. Discard the
        // entire old form, cached port map and credentials even in that case.
        *self = Self::default();
        self.form.profile = Profile::UniFi;
        self.form.address = ip.to_string();
        self.focus_user = true;
        self.message = Some(if shared {
            Notice::Text(
                "Multiple switches use this IP. Confirm the site and route, then choose Load saved or enter the login.",
                WARNING,
            )
        } else {
            Notice::Text(
                "Switch address filled from UniFi. Confirm the route to this site and enter its SNMPv3 login.",
                TEXT_2,
            )
        });
        true
    }

    fn site_login(&self) -> bool {
        self.form.profile == Profile::UniFi && self.target.as_ref().is_some_and(|t| t.has_site())
    }

    fn slot(&self) -> credentials::Slot {
        self.target.as_ref().map_or(credentials::Slot::Manual, |t| {
            t.login_slot(self.form.profile)
        })
    }

    fn save_request(&self) -> credentials::Save {
        credentials::Save {
            slot: self.slot(),
            cable: self.cable.is_some(),
        }
    }

    pub(super) fn set_target(&mut self, target: inventory::Target, m: &Monitor) {
        let restore = target.can_restore();
        self.target = Some(target);
        if restore {
            self.load_login(m, LoadReason::PickDevice);
        }
    }

    fn load_login(&mut self, m: &Monitor, reason: LoadReason) {
        let slot = self.slot();
        let revision = m.lock().revision;
        self.work
            .start(move || Action::Load(slot.load(), revision, reason));
    }

    fn save_login(&mut self, m: &Monitor) {
        if self.work.busy() {
            return;
        }
        if let Err(e) = self.form.endpoint().and_then(|_| self.form.selection()) {
            self.message = Some(Notice::Problem(e));
            return;
        }
        let revision = m.lock().revision;
        let save = self.save_request();
        let mut form = std::mem::take(&mut self.form);
        self.work.start(move || {
            let result = save.run(&mut form);
            Action::Save(form, result, revision)
        });
    }

    fn saved(&mut self, result: Result<(), &'static str>, revision: u64) {
        self.remember = false;
        self.saved_revision = result.is_ok().then_some(revision);
        self.message = Some(match result {
            Ok(()) => Notice::Text(
                if self.site_login() {
                    "Saved and verified the UniFi site login. Devices at this site share it."
                } else {
                    "Saved and verified this switch login in the system keyring."
                },
                SUCCESS,
            ),
            Err(msg) => Notice::Text(msg, WARNING),
        });
    }

    pub(super) fn open_policy(&mut self) {
        self.ports.switch_view(true);
    }

    pub(super) fn select_unifi(&mut self) {
        if self.watch.is_none() && self.can_find() && self.form.profile != Profile::UniFi {
            self.form.profile = Profile::UniFi;
            self.reset_profile();
        }
    }

    fn reset_profile(&mut self) {
        self.saved_revision = None;
        self.form.clear_passwords();
        self.form.indices.clear();
        self.remember = false;
        self.discovered = None;
        self.message = None;
        self.focus = true;
    }

    pub(super) fn can_find(&self) -> bool {
        !self.work.busy() && self.watch.as_ref().is_none_or(Watch::can_locate)
    }

    pub(super) fn find(&mut self, cable: Cable) {
        if self.watch.is_some() {
            self.finder = Some(finder::Finder::for_adapter(cable));
            return;
        }
        self.cable = Some(cable);
        self.cable_vlan.clear();
        self.form.indices.clear();
        self.discovered = None;
        self.message = None;
    }

    pub(super) fn can_refresh(&self) -> bool {
        self.watch.as_ref().is_some_and(Watch::can_refresh)
    }

    pub(super) fn refresh(&self) {
        if let Some(watch) = &self.watch {
            watch.refresh();
        }
    }

    pub(super) fn health(&self) -> Option<super::Health> {
        let state = self.watch.as_ref()?.status();
        if state.stopped || state.last_poll.is_none() {
            return None;
        }
        let affected = state
            .ports
            .iter()
            .filter(|port| port.delta.as_ref().is_some_and(|delta| delta.has_loss()))
            .count();
        Some(if affected > 0 {
            super::Health::Loss(affected)
        } else if state.needs_attention() {
            super::Health::Attention
        } else {
            super::Health::Healthy
        })
    }

    pub(super) fn summary(&self) -> Option<(&'static str, Color32)> {
        let watch = self.watch.as_ref()?;
        let state = watch.status();
        Some(if state.stopped {
            ("Stopped", WARNING)
        } else if state.needs_attention() {
            ("Check", WARNING)
        } else if state.last_poll.is_none() {
            ("…", TEXT_2)
        } else {
            ("Live", SUCCESS)
        })
    }

    pub(super) fn tick(&mut self, ctx: &Context, m: &Arc<Monitor>) {
        if self
            .saved_revision
            .is_some_and(|rev| !m.current_network(rev))
        {
            self.saved_revision = None;
            self.form.clear_passwords();
            self.message = Some(Notice::Problem(Problem::Changed));
        }
        if self
            .discovered
            .as_ref()
            .is_some_and(|(_, rev)| !m.current_network(*rev))
        {
            self.discovered = None;
            self.ports.new_session();
            self.form.indices.clear();
            self.form.clear_passwords();
            self.message = Some(Notice::Problem(Problem::Changed));
        }
        let before_lock = self.discard_reply_secrets;
        if let Some(update) = self.poll_work() {
            match update {
                Action::List(form, result, revision, saved) => {
                    self.form = form;
                    if !m.current_network(revision) {
                        self.form.clear_passwords();
                        self.message = Some(Notice::Problem(Problem::Changed));
                    } else {
                        match result {
                            Ok(discovery) => {
                                self.message = match &discovery {
                                    Discovery::Map(_) => {
                                        self.ports.new_session();
                                        None
                                    }
                                    Discovery::Names(list, problem) => {
                                        if let Some(learned) = &list.learned {
                                            self.form.indices = learned.index.to_string();
                                            Some(Notice::Text(
                                                "The switch learned this adapter on the selected port. Check the result below. It may be an uplink or a team.",
                                                SUCCESS,
                                            ))
                                        } else {
                                            problem.map(Notice::Problem)
                                        }
                                    }
                                };
                                self.discovered = Some((discovery, revision));
                                if let Some(result) = saved {
                                    self.saved(result, revision);
                                }
                            }
                            Err(e) => self.message = Some(Notice::Problem(e)),
                        }
                    }
                }
                Action::Save(form, result, revision) => {
                    self.form = form;
                    if m.current_network(revision) {
                        self.saved(result, revision);
                    } else {
                        self.form.clear_passwords();
                        self.message = Some(Notice::Problem(Problem::Changed));
                    }
                }
                Action::Load(Ok(mut form), revision, reason) => {
                    if !m.current_network(revision) {
                        self.message = Some(Notice::Problem(Problem::Changed));
                    } else if reason == LoadReason::Resume
                        && self.target.is_none()
                        && (self.form.address != form.address
                            || self.form.port != form.port
                            || self.form.profile != form.profile
                            || self.form.username != form.username)
                    {
                        self.message = Some(Notice::Text(
                            "The manual keyring login changed. Review it with Load saved.",
                            WARNING,
                        ));
                    } else {
                        self.saved_revision = Some(revision);
                        self.focus_user = false;
                        self.remember = false;
                        restore_selection(&self.form, &mut form, reason, self.cable.is_some());
                        self.form = form;
                        self.discovered = None;
                        self.message = Some(Notice::Text(
                            "Loaded the saved switch login. Review the destination before starting.",
                            SUCCESS,
                        ));
                    }
                }
                Action::Forget(Ok(())) => {
                    self.saved_revision = None;
                    let profile = self.form.profile;
                    self.form = Login::default();
                    self.form.profile = profile;
                    if let Some(target) = &self.target {
                        self.form.address = target.ip.to_string();
                    }
                    self.remember = false;
                    self.discovered = None;
                    self.message = Some(Notice::Text(
                        "Removed the saved login from the system keyring.",
                        SUCCESS,
                    ));
                }
                Action::Load(
                    Err(credentials::MISSING),
                    _,
                    LoadReason::Resume | LoadReason::PickDevice,
                ) => {}
                Action::Forget(Err(e)) | Action::Load(Err(e), _, _) => {
                    self.message = Some(Notice::Text(e, WARNING))
                }
            }
        }
        if before_lock && !self.work.busy() {
            // List and save return ownership of the original form.
            let notice = self.message.take();
            self.clear_login();
            self.message = notice;
        }
        if self.work.busy() {
            ctx.request_repaint_after(Duration::from_millis(200));
        } else {
            self.check_cable_match(ctx, Instant::now());
        }
        if self
            .watch
            .as_ref()
            .is_some_and(|w| !m.current_network(w.revision))
        {
            self.watch = None;
            self.finder = None;
            self.ports.new_session();
            self.message = Some(Notice::Problem(Problem::Changed));
        }
    }

    fn list(&mut self, m: &Arc<Monitor>, find: bool) {
        if self.work.busy() {
            return;
        }
        if let Err(e) = self.form.endpoint() {
            self.message = Some(Notice::Problem(e));
            return;
        }
        self.message = None;
        self.discovered = None;
        if find || self.cable.is_some() {
            // A preview exits cable mode. Do not turn a temporary match into
            // a permanent manual selection when its expiry is discarded.
            self.form.indices.clear();
        }
        if !find {
            self.cable = None;
        }
        let vlan = if find && !self.cable_vlan.trim().is_empty() {
            let Some(id) = crate::network::vlan_id(&self.cable_vlan) else {
                self.message = Some(Notice::Problem(Problem::Vlan));
                return;
            };
            Some(id)
        } else {
            None
        };
        let save = self.remember.then(|| self.save_request());
        let cable = self.cable.clone();
        let revision = m.lock().revision;
        let mut form = std::mem::take(&mut self.form);
        let m = m.clone();
        self.work.start(move || {
            let current = || m.current_network(revision);
            let result = if current() {
                Session::open(&form).and_then(|mut session| match cable {
                    Some(device) => session
                        .learned_port(device.mac, vlan, || current() && device.current())
                        .map(|names| Discovery::Names(names, None)),
                    None => read_map(&mut session, current),
                })
            } else {
                Err(Problem::Changed)
            };
            let saved = save
                .filter(|_| result.is_ok() && current())
                .map(|request| request.run(&mut form));
            Action::List(form, result, revision, saved)
        });
    }

    fn check_cable_match(&mut self, ctx: &Context, now: Instant) {
        if let Some((Discovery::Names(list, _), _)) = &self.discovered
            && let Some(port) = &list.learned
        {
            let remaining = finder::remaining(port, now);
            if remaining.is_zero() {
                self.discovered = None;
                self.form.indices.clear();
                self.message = Some(Notice::Text(finder::EXPIRED, WARNING));
            } else {
                ctx.request_repaint_after(remaining);
            }
        }
    }

    fn cable_selected(&self) -> bool {
        let Some((Discovery::Names(interfaces, _), _)) = &self.discovered else {
            return false;
        };
        let Some(port) = &interfaces.learned else {
            return false;
        };
        !finder::remaining(port, Instant::now()).is_zero()
            && matches!(
                (interfaces.ports.as_slice(), self.form.indices()),
                ([(index, _)], Ok(indices)) if *index == port.index && indices == [*index]
            )
    }

    fn start(&mut self, m: &Arc<Monitor>) {
        if self.work.busy() || self.watch.is_some() {
            return;
        }
        if self.cable.is_some() && !self.cable_selected() {
            self.message = Some(Notice::Text(
                "Find and select this cable’s switch port, or clear the adapter to choose other ports.",
                WARNING,
            ));
            return;
        }
        let form = &mut self.form;
        if let Err(e) = form.endpoint().and_then(|_| form.selection()) {
            self.message = Some(Notice::Problem(e));
            return;
        }
        let login = Login {
            profile: form.profile,
            address: form.address.clone(),
            port: form.port.clone(),
            username: form.username.clone(),
            indices: form.indices.clone(),
            auth: std::mem::take(&mut form.auth),
            privacy: std::mem::take(&mut form.privacy),
        };
        self.discovered = None;
        self.message = None;
        match m.watch_switch(login, self.remember.then(|| self.save_request())) {
            Ok(watch) => {
                self.ports.new_session();
                self.watch = Some(watch);
            }
            Err(e) => self.message = Some(Notice::Problem(e)),
        }
        self.remember = false;
    }

    pub(super) fn show(&mut self, ui: &mut Ui, m: &Arc<Monitor>, allowed: bool) {
        if let Some(w) = &self.watch {
            let state = w.status();
            if let Some(profile) =
                progress(ui, w, &state, &mut self.ports, &mut self.finder, allowed)
            {
                let reload = profile == w.profile
                    && (self.saved_revision == Some(w.revision) || state.keyring == Some(Ok(())))
                    && m.current_network(w.revision);
                self.watch = None;
                self.finder = None;
                self.ports.new_session();
                self.message = None;
                if profile == Profile::UniFi {
                    self.select_unifi();
                }
                if reload {
                    self.load_login(m, LoadReason::Resume);
                }
            }
            return;
        }
        if let Some((Discovery::Map(state), _)) = &self.discovered {
            if let Some(Notice::Text(msg, color)) = &self.message {
                banner(ui, *color, msg);
            }
            let (back, start) = preview(
                ui,
                state,
                &mut self.form,
                &mut self.ports,
                self.remember,
                allowed,
            );
            if back {
                self.discovered = None;
                self.ports.new_session();
            } else if start {
                self.start(m);
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            label(ui, text("SNMPv3", 14., Weight::Semibold, TEXT));
            if !self.work.busy()
                && widgets::segmented(
                    ui,
                    &mut self.form.profile,
                    &[(Profile::Standard, "Standard"), (Profile::UniFi, "UniFi")],
                )
            {
                self.reset_profile();
            }
        });
        if !self.work.busy() {
            match self.form.profile {
                Profile::Standard => description(ui, "Read-only · SHA-256 / AES-128"),
                Profile::UniFi => {
                    description(
                        ui,
                        "Enable SNMPv3 in UniFi Network → CyberSecure → Traffic Logging. Use the switch IP.",
                    );
                    description(
                        ui,
                        "UniFi uses SHA-1 and AES-128 with one password. USW Flex and Ultra switches don’t support SNMP.",
                    );
                }
            }
        }
        if cfg!(windows) && self.cable.is_none() {
            description(ui, "Cable lookup is under Adapters → Find switch port.");
        }
        ui.add_space(6.);
        if let Some(target) = &self.target {
            label(ui, text(&target.label, 13., Weight::Medium, ACCENT_TEXT));
        }
        // Keep the form's widget IDs stable when typing dismisses a notice.
        ui.scope(|ui| match &self.message {
            Some(Notice::Text(msg, color)) => banner(ui, *color, msg),
            Some(Notice::Paused { reason, .. }) => banner(ui, WARNING, reason),
            Some(Notice::Problem(issue))
                if !self.work.busy() && show_problem(ui, *issue, self.form.profile) =>
            {
                self.select_unifi()
            }
            _ => {}
        });
        if self.work.busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                description(ui, "Waiting for the switch or system keyring…");
            });
            return;
        }
        let mut start = false;
        let mut list = false;
        let mut find = false;
        let site_login = self.site_login();
        card(ui, |ui| {
            let f = &mut self.form;
            let mut edited = false;
            let width = ui.available_width();
            ui.horizontal_wrapped(|ui| {
                let w = ((width - 125.) / 2.).max(134.);
                let host = widgets::field(ui, "Switch IP", &mut f.address, "192.0.2.1", w);
                if self.focus {
                    host.request_focus();
                    self.focus = false;
                }
                if host.changed() {
                    self.target = None;
                    edited = true;
                }
                edited |= widgets::field(ui, "UDP port", &mut f.port, "161", 88.).changed();
                let username = widgets::field(ui, "Username", &mut f.username, "Read-only user", w);
                if std::mem::take(&mut self.focus_user) {
                    username.request_focus();
                }
                edited |= username.changed();
            });
            if edited {
                f.indices.clear();
                f.clear_passwords();
                self.remember = false;
            }
            if f.profile == Profile::UniFi {
                edited |= widgets::password(
                    ui,
                    "UniFi SNMPv3 password",
                    &mut f.auth,
                    "At least 8 bytes",
                    width.min(410.),
                );
            } else {
                ui.horizontal_wrapped(|ui| {
                    let w = ((width - 16.) / 2.).max(150.);
                    edited |= widgets::password(
                        ui,
                        "Authentication passphrase",
                        &mut f.auth,
                        "At least 8 bytes",
                        w,
                    );
                    edited |= widgets::password(
                        ui,
                        "Privacy passphrase",
                        &mut f.privacy,
                        "At least 8 bytes",
                        w,
                    );
                });
            }
            if edited {
                self.saved_revision = None;
                if self.cable.is_some() {
                    f.indices.clear();
                }
                self.discovered = None;
                self.message = None;
            }
            ui.horizontal_wrapped(|ui| {
                widgets::field(
                    ui,
                    "Interface indices (optional)",
                    &mut f.indices,
                    if self.cable.is_some() {
                        "Find and select the learned port"
                    } else {
                        "All interfaces"
                    },
                    (width - 185.).max(160.),
                );
                ui.vertical(|ui| {
                    ui.add_space(20.);
                    list = Button::new("Preview port map")
                        .tooltip(
                            "Read all interfaces once. Monitoring starts only when you choose it.",
                        )
                        .enabled(allowed)
                        .show(ui)
                        .clicked();
                });
            });
            if let Some(cable) = &self.cable {
                let label_text = cable.label();
                if widgets::field(
                    ui,
                    "Lookup VLAN (optional)",
                    &mut self.cable_vlan,
                    "1–4094",
                    186.,
                )
                .changed()
                {
                    self.discovered = None;
                    self.message = None;
                    f.indices.clear();
                }
                ui.horizontal_wrapped(|ui| {
                    label(ui, text(label_text, 13., Weight::Medium, TEXT));
                    find = Button::new("Find switch port")
                        .enabled(allowed)
                        .show(ui)
                        .clicked();
                    if Button::ghost("Clear adapter").show(ui).clicked() {
                        self.cable = None;
                        self.cable_vlan.clear();
                        f.indices.clear();
                        self.discovered = None;
                        self.message = None;
                    }
                });
                description(
                    ui,
                    "Leave the VLAN blank for the bridge table. Enter an ID to look up this MAC in the VLAN’s forwarding table. A switch can share a table across VLANs.",
                );
            }
            if let Some((Discovery::Names(interfaces, _), _)) = &self.discovered {
                if let Some(port) = &interfaces.learned {
                    widgets::divider(ui);
                    finder::learned(ui, port);
                } else {
                    description(
                        ui,
                        "Only names were available. Choose interfaces to monitor individually.",
                    );
                }
                interface_picker(
                    ui,
                    interfaces
                        .ports
                        .iter()
                        .map(|(index, name)| (*index, name.as_str())),
                    interfaces.capped,
                    &mut f.indices,
                );
            }
            ui.add_space(4.);
            let save_label = if site_login {
                "Share login across this UniFi site after a successful read"
            } else if self.target.is_some() {
                "Save this switch login after a successful read"
            } else {
                "Replace the saved manual login after a successful read"
            };
            ui.horizontal(|ui| {
                widgets::toggle(ui, &mut self.remember, save_label);
                description(ui, save_label);
            });
            ui.add_space(4.);
            ui.horizontal_wrapped(|ui| {
                start = Button::primary(if self.form.indices.is_empty() && self.cable.is_none() {
                    "Monitor all ports"
                } else {
                    "Start monitoring"
                })
                .enabled(allowed && (self.cable.is_none() || self.cable_selected()))
                .icon(Icon::Pulse)
                .shortcut("Ctrl ↵")
                .show(ui)
                .clicked();
                if Button::new(if site_login {
                    "Save site login"
                } else {
                    "Save login"
                })
                .tooltip("Save the form in the system keyring now. No network request.")
                .enabled(allowed)
                .show(ui)
                .clicked()
                {
                    self.save_login(m);
                }
                if Button::new("Load saved").show(ui).clicked() {
                    self.load_login(m, LoadReason::Explicit);
                }
                if Button::ghost(if site_login {
                    "Forget site login"
                } else {
                    "Forget saved"
                })
                .show(ui)
                .clicked()
                {
                    let slot = self.slot();
                    self.work.start(move || Action::Forget(slot.forget()));
                }
                if self.cable.is_none()
                    && !self.form.indices.is_empty()
                    && Button::ghost("Use all interfaces")
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                {
                    self.form.indices.clear();
                    self.discovered = None;
                }
                if Button::ghost("Clear").show(ui).clicked() {
                    self.target = None;
                    self.saved_revision = None;
                    self.form = Login::default();
                    self.cable = None;
                    self.discovered = None;
                    self.remember = false;
                    self.message = None;
                }
            });
        });
        description(
            ui,
            "Polls every 15 seconds in the tray. Changing networks stops monitoring.",
        );
        if allowed && (start || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter))) {
            self.start(m);
        } else if allowed && (list || find) {
            self.list(m, find);
        }
    }
}

fn preview(
    ui: &mut Ui,
    state: &Status,
    form: &mut Login,
    ports: &mut ports::View,
    remember: bool,
    allowed: bool,
) -> (bool, bool) {
    let valid = form.selection().is_ok();
    let mut back = false;
    let mut start = false;
    ui.horizontal_wrapped(|ui| {
        label(
            ui,
            text(
                if state.device.name.is_empty() {
                    "Port map"
                } else {
                    &state.device.name
                },
                20.,
                Weight::Semibold,
                TEXT,
            ),
        );
        pill(ui, "Snapshot", ACCENT_TEXT, false);
        label(ui, mono_text(&form.address, 13., TEXT_2));
        if let Some(at) = state.last_poll {
            description(ui, &format!("Read {}", format_ago(at.elapsed())));
        }
    });
    ui.horizontal_wrapped(|ui| {
        start = Button::primary(if form.indices.is_empty() {
            "Monitor all ports"
        } else {
            "Monitor selected"
        })
        .icon(Icon::Pulse)
        .shortcut("Ctrl ↵")
        .enabled(allowed && valid)
        .show(ui)
        .clicked();
        back = Button::new("Back to setup").show(ui).clicked();
        if !form.indices.is_empty() {
            label(
                ui,
                mono_text(format!("ifIndex {}", form.indices), 12., TEXT_2),
            );
            if Button::ghost("Use all interfaces")
                .size(Size::Small)
                .show(ui)
                .clicked()
            {
                form.indices.clear();
            }
        }
    });
    if !valid {
        banner(ui, WARNING, Problem::Indices.message());
    }
    description(
        ui,
        if remember {
            "Monitoring updates every 15 seconds and saves the login after a successful poll."
        } else {
            "Select a square for details. Start monitoring for live traffic and history."
        },
    );
    crate::widgets::collapsing(ui, "Choose up to 16 interfaces to monitor", |ui| {
        interface_picker(
            ui,
            state.ports.iter().map(|row| {
                (
                    row.index,
                    row.last.as_ref().map_or("Unavailable", |p| p.label()),
                )
            }),
            state.capped,
            &mut form.indices,
        );
    });
    ports.unifi_address(form.profile, form.endpoint().ok());
    readings(ui, state, ports);
    (
        back,
        allowed
            && valid
            && (start || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter))),
    )
}

fn interface_picker<'a>(
    ui: &mut Ui,
    rows: impl Iterator<Item = (u32, &'a str)>,
    capped: bool,
    indices: &mut String,
) {
    let mut selected = indices
        .split(',')
        .filter_map(|s| s.trim().parse::<u32>().ok())
        .collect::<Vec<_>>();
    ScrollArea::vertical()
        .id_salt("interface-picker")
        .max_height(135.)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (index, name) in rows {
                let mut checked = selected.contains(&index);
                let choice = crate::widgets::check(&mut checked, format!("{index}  ·  {name}"));
                if ui
                    .add_enabled(
                        selected.len() < MAX_PORTS || selected.contains(&index),
                        choice,
                    )
                    .changed()
                {
                    selected.retain(|i| *i != index);
                    if checked {
                        selected.push(index);
                    }
                    *indices = selected
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", ");
                }
            }
        });
    if capped {
        description(
            ui,
            "The list was limited. You can also enter a known interface index directly.",
        );
    }
}

fn readings(ui: &mut Ui, state: &Status, ports: &mut ports::View) {
    if state.device.incomplete {
        description(
            ui,
            "Some optional switch readings timed out. The interface list is current.",
        );
    }
    if state.capped {
        banner(
            ui,
            WARNING,
            "Showing the first 512 interfaces. Specify an ifIndex to check another interface.",
        );
    }
    if !state.ports.is_empty() {
        ports.show(ui, state);
    }
}

fn progress(
    ui: &mut Ui,
    watch: &Watch,
    state: &Status,
    ports: &mut ports::View,
    finder: &mut Option<finder::Finder>,
    allowed: bool,
) -> Option<Profile> {
    let address = watch.address;
    let device = &state.device;
    let heading = if device.name.is_empty() {
        "Switch port monitor"
    } else {
        &device.name
    };
    let header = ui.horizontal_wrapped(|ui| {
        label(ui, text(heading, 20., Weight::Semibold, TEXT)).on_hover_ui(|ui| {
            ui.set_max_width(380.);
            label(ui, text(watch.profile.label(), 13., Weight::Medium, TEXT));
            if !device.description.is_empty() {
                description(ui, &device.description);
            }
            description(ui, &format!("Polling every {} seconds", INTERVAL.as_secs()));
        });
        if !device.model.is_empty() {
            pill(ui, &device.model, ACCENT_TEXT, false);
        }
        if !device.firmware.is_empty() {
            label(ui, mono_text(&device.firmware, 12., TEXT_2));
        }
        if !device.location.is_empty() {
            label(ui, text(&device.location, 13., Weight::Regular, TEXT_2));
        }
    });
    let mut stop = false;
    ui.horizontal_wrapped(|ui| {
        label(ui, mono_text(address.to_string(), 13., TEXT_2));
        let (caption, color) = if state.stopped {
            ("Stopped", WARNING)
        } else if state.last_poll.is_none() {
            ("Connecting…", TEXT_2)
        } else if state.failures > 0 {
            ("Retrying", WARNING)
        } else if state.needs_attention() {
            ("Check ports", WARNING)
        } else {
            ("Monitoring", SUCCESS)
        };
        pill(ui, caption, color, true);
        if let Some(at) = state.last_poll {
            label(
                ui,
                text(
                    format!("Polled {}", format_ago(at.elapsed())),
                    12.,
                    Weight::Regular,
                    TEXT_3,
                ),
            );
        }
        if let Some(uptime) = device.uptime {
            label(
                ui,
                text(
                    format!("Uptime {}", ports::duration(uptime)),
                    12.,
                    Weight::Regular,
                    TEXT_2,
                ),
            );
        }
        stop = Button::new(if state.stopped {
            "Back to setup"
        } else {
            "Stop monitoring"
        })
        .show(ui)
        .clicked();
        if finder.is_none()
            && !state.stopped
            && Button::new("Find cable")
                .enabled(allowed && watch.can_locate())
                .tooltip("Look up one local Ethernet adapter on this switch")
                .show(ui)
                .clicked()
        {
            *finder = Some(finder::Finder::choose());
        }
    });
    if state.stopped || stop {
        *finder = None;
    } else if let Some(view) = finder
        && view.show(ui, watch, state, ports, allowed)
    {
        ui.scroll_to_rect(header.response.rect, None);
        *finder = None;
    }
    if let Some(result) = &state.keyring {
        match result {
            Ok(()) => description(ui, "Saved this login in the system keyring."),
            Err(msg) => banner(ui, WARNING, msg),
        }
    }
    if let Some(problem) = state.problem
        && show_problem(ui, problem, watch.profile)
    {
        return Some(Profile::UniFi);
    }
    if state.stopped {
        description(
            ui,
            "Monitoring stopped. Review the connection and port settings before restarting.",
        );
    } else if state.last_poll.is_none() {
        ui.spinner();
        description(
            ui,
            if state.all {
                "Reading the switch interface table…"
            } else {
                "Reading selected interfaces…"
            },
        );
        return stop.then_some(watch.profile);
    }
    ports.unifi_address(watch.profile, (!stop && !state.stopped).then_some(address));
    readings(ui, state, ports);
    ui.horizontal_wrapped(|ui| {
        label(
            ui,
            text(
                format!(
                    "{}  ·  {}  ·  Poll every {}s",
                    watch.profile.label(),
                    if state.all {
                        "All interfaces"
                    } else {
                        "Selected interfaces"
                    },
                    INTERVAL.as_secs()
                ),
                12.,
                Weight::Regular,
                TEXT_2,
            ),
        );
        if !device.description.is_empty() {
            label(ui, text(&device.description, 12., Weight::Regular, TEXT_2))
                .on_hover_text(&device.description);
        }
    });
    stop.then_some(watch.profile)
}

fn port_card(ui: &mut Ui, reading: &Reading) {
    let mut title = format!("ifIndex {}", reading.index);
    if let Some(p) = &reading.last {
        let name = if p.name.is_empty() {
            &p.description
        } else {
            &p.name
        };
        if !name.is_empty() {
            title = format!("{name}  ·  {title}");
        }
    }
    ui.horizontal_wrapped(|ui| {
        label(ui, text(title, 15., Weight::Semibold, TEXT));
        if reading.error.is_some() {
            pill(ui, "Unavailable", WARNING, true);
        } else if let Some(p) = &reading.last {
            let color = match (p.admin, p.oper) {
                (Some(2), _) | (_, None) => TEXT_2,
                (Some(1), Some(1)) => SUCCESS,
                _ => WARNING,
            };
            pill(ui, p.status(), color, true);
            if let Some(bits) = p.speed
                && p.oper == Some(1)
                && p.admin != Some(2)
            {
                label(
                    ui,
                    text(format_rate(bits as f32 / 1e6), 13., Weight::Medium, TEXT_2),
                );
            }
            if reading.delta.as_ref().is_some_and(|d| d.has_loss()) {
                pill(ui, "New errors or discards", WARNING, true);
            }
        }
    });
    if let Some(error) = reading.error {
        description(ui, error.message());
        if let Some(last) = &reading.last {
            description(
                ui,
                &format!(
                    "Last reading {}. A fresh sample is required.",
                    format_ago(last.at.elapsed())
                ),
            );
        }
        return;
    }
    let Some(p) = &reading.last else { return };
    if !p.description.is_empty() && p.description != p.name {
        description(ui, &p.description);
    }
    if !p.alias.is_empty() {
        description(ui, &p.alias);
    }
    ports::details(ui, p);
    let admin = match p.admin {
        Some(1) => "Up",
        Some(2) => "Down",
        Some(3) => "Testing",
        _ => "Unknown",
    };
    let delta = reading.delta.as_ref();
    let format = |total: Option<u32>, change: Option<u32>| match (total, change) {
        (Some(n), Some(d)) if d > 0 => format!("{n} (+{d})"),
        (Some(n), _) => n.to_string(),
        _ => "—".into(),
    };
    ui.horizontal_wrapped(|ui| {
        label(
            ui,
            text(
                format!(
                    "Admin {admin}  ·  Link {}  ·  Read {}",
                    p.oper_label(),
                    format_ago(p.at.elapsed())
                ),
                12.,
                Weight::Regular,
                TEXT_2,
            ),
        );
    });
    ui.columns(2, |cols| {
        for (i, ui) in cols.iter_mut().enumerate() {
            let name = ["Inbound", "Outbound"][i];
            let value = delta
                .filter(|_| p.is_up())
                .and_then(|d| d.mbps[i])
                .map_or_else(|| "—".into(), format_rate);
            widgets::stat(ui, name, &value, false, [SERIES_DOWN, SERIES_UP][i]);
            ports::counter_details(ui, p, i, delta);
            let errors = format(p.errors[i], delta.and_then(|d| d.errors[i]));
            let drops = format(p.discards[i], delta.and_then(|d| d.discards[i]));
            description(ui, &format!("Errors {errors}  ·  Discards {drops}"));
        }
    });
    if reading.samples.len() > 1 {
        let samples = reading.samples.iter().copied().collect::<Vec<_>>();
        chart::plot(ui, 100., &samples);
    }
    if !p.is_up() {
        description(ui, "Live traffic rates require a link that is up.");
    } else if p.uptime.is_none() {
        description(ui, "Allow sysUpTime reads to calculate traffic rates.");
    } else if delta.is_none() {
        description(
            ui,
            "Rates need two consecutive readings from this interface.",
        );
    } else if delta.is_some_and(|d| d.mbps.contains(&None)) {
        description(
            ui,
            "A counter was unavailable, reset or could have wrapped. A dash means no reliable rate.",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::teleport::direct::inventory::Inventory;

    fn directory(data: &Inventory) -> teleport::Directory<'_> {
        teleport::Directory {
            data,
            sites: &[],
            active: None,
            routes: &[],
            loaded: None,
            busy: false,
            problem: None,
        }
    }

    #[test]
    fn imported_watch_follows_the_same_mac_and_pauses_on_replacement() {
        let mut data = Inventory::default();
        let mut imported: crate::network::teleport::direct::inventory::Switch =
            serde_json::from_str(r#"{"host":"h","site":"west","id":"table-10.8.1.2","mac":"001122AABBCC","console":"West","name":"Core","model":"USW","status":"online","address":"10.8.1.2"}"#).unwrap();
        let mut panel = Panel {
            target: inventory::Target::new(&imported, &directory(&data), false),
            watch: Some(Watch::without_worker("10.8.1.2:161".parse().unwrap(), 1)),
            ..Default::default()
        };
        let mut synced = imported.clone();
        synced.id = "controller-id".into();
        synced.mac = Some("001122aabbcc".into());
        data.switches.push(synced);
        panel.check_target(Some(&directory(&data)), &[]);
        assert!(panel.watch.is_some() && panel.paused().is_none());

        data.switches.clear();
        imported.mac = Some("001122AABBDD".into());
        panel.check_target(Some(&directory(&data)), &[imported]);
        assert!(panel.watch.is_none());
        let reason = panel.paused().unwrap();
        assert!(reason.contains("00:11:22:AA:BB:CC") && reason.contains("00:11:22:AA:BB:DD"));
    }

    #[test]
    fn watch_pauses_on_confirmed_move_or_reassignment_without_a_route_change() {
        let ctx = Context::default();
        let monitor = Monitor::without_workers(ctx.clone());
        let revision = monitor.lock().revision;
        for moved in [true, false] {
            let mut data = Inventory::default();
            data.switches.push(serde_json::from_str(r#"{"host":"h","site":"west","id":"core","console":"West","name":"Core","model":"USW","status":"online","address":"10.8.1.2"}"#).unwrap());
            let target =
                inventory::Target::new(&data.switches[0], &directory(&data), false).unwrap();
            let mut switches = Switches::default();
            let panel = &mut switches.panel;
            assert!(panel.prepare(target.ip, false));
            panel.target = Some(target);
            panel.form.indices = "7".into();
            panel.saved_revision = Some(revision);
            panel.watch = Some(Watch::without_worker(
                "10.8.1.2:161".parse().unwrap(),
                revision,
            ));
            switches.signed_in(Some(directory(&data)));
            assert!(switches.panel.watch.is_some());

            data.switches[0].address = None;
            switches.signed_in(Some(directory(&data)));
            assert!(switches.panel.watch.is_some(), "sparse inventory");

            let current = &mut data.switches[0];
            current.name = "Closet".into();
            let ip = if moved {
                "10.8.1.3"
            } else {
                current.id = "replacement".into();
                "10.8.1.2"
            };
            current.address = Some(ip.parse().unwrap());
            switches.signed_in(Some(directory(&data)));
            assert!(monitor.current_network(revision));
            assert_eq!(switches.summary(), Some(("Paused", WARNING)));
            let panel = &mut switches.panel;
            assert!(panel.watch.is_none() && panel.target.is_none());
            assert!(panel.form.address.is_empty() && panel.form.indices.is_empty());
            assert!(panel.saved_revision.is_none() && !panel.work.busy());
            let reason = panel.paused().unwrap();
            for fact in ["Core", "10.8.1.2", "Closet", ip] {
                assert!(reason.contains(fact), "{reason}");
            }
            panel.tick(&ctx, &monitor);
            assert!(panel.watch.is_none() && panel.paused().is_some());
            data.subject = "other".into();
            switches.signed_in(Some(directory(&data)));
            assert!(switches.panel.paused().is_none());
        }
    }

    #[test]
    fn locking_drops_form_secrets_and_pending_login_without_losing_selection() {
        let mut p = Panel::default();
        p.form.auth = "fixture".into();
        p.form.privacy = "fixture".into();
        p.form.indices = "2,4".into();
        p.saved_revision = Some(5);
        p.remember = true;
        p.work
            .start(|| Action::Load(Ok(Login::default()), 5, LoadReason::Resume));
        p.lock_inputs();
        assert!(p.form.auth.is_empty() && p.form.privacy.is_empty());
        assert!(!p.remember && p.saved_revision.is_none());
        assert_eq!(p.form.indices, "2,4");
        let start = Instant::now();
        while p.work.busy() {
            assert!(p.poll_work().is_none());
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        assert!(!p.discard_reply_secrets);
    }

    #[test]
    fn resume_keeps_device_ports_local_to_the_same_login() {
        let mut current = Login::default();
        current.address = "192.0.2.1".into();
        current.profile = Profile::UniFi;
        current.username = "fixture".into();
        current.indices = "1, 4".into();
        let mut loaded = Login::default();
        loaded.profile = current.profile;
        loaded.address.clone_from(&current.address);
        loaded.username.clone_from(&current.username);
        for reason in [LoadReason::PickDevice, LoadReason::Explicit] {
            restore_selection(&current, &mut loaded, reason, false);
            assert!(loaded.indices.is_empty());
        }
        restore_selection(&current, &mut loaded, LoadReason::Resume, false);
        assert_eq!(loaded.indices, "1, 4");
        restore_selection(&current, &mut loaded, LoadReason::Resume, true);
        assert!(loaded.indices.is_empty());
        loaded.address = "192.0.2.2".into();
        restore_selection(&current, &mut loaded, LoadReason::Resume, false);
        assert!(loaded.indices.is_empty());
    }

    #[test]
    fn preparing_a_switch_at_the_same_ip_starts_with_a_fresh_form() {
        let mut p = Panel::default();
        p.form.address = "10.64.1.2".into();
        p.form.username = "old".into();
        p.form.auth = "test-password".into();
        p.form.privacy = "test-privacy".into();
        p.form.indices = "1,2".into();
        p.form.port = "1234".into();
        p.remember = true;
        assert!(!p.prepare("127.0.0.1".parse().unwrap(), false));
        assert_eq!(p.form.port, "1234");
        assert!(p.prepare("10.64.1.2".parse().unwrap(), true));
        assert_eq!(p.form.profile, Profile::UniFi);
        assert_eq!(p.form.address, "10.64.1.2");
        assert_eq!(p.form.port, "161");
        assert!(
            p.form.auth.is_empty()
                && p.form.privacy.is_empty()
                && p.form.username.is_empty()
                && p.form.indices.is_empty()
        );
        assert!(!p.remember && p.discovered.is_none() && p.watch.is_none() && !p.work.busy());
        assert!(p.focus_user && p.message.is_some());
        p.work.start(|| Action::Forget(Ok(())));
        assert!(!p.prepare("10.88.1.6".parse().unwrap(), false));
        assert_eq!(p.form.address, "10.64.1.2");
    }

    #[test]
    fn selecting_a_cable_discards_previous_interface_choices() {
        let mut panel = Panel::default();
        panel.form.indices = "7,9".into();
        panel.form.address = "192.0.2.1".into();
        panel.discovered = Some((
            Discovery::Names(
                Interfaces {
                    learned: None,
                    ports: vec![(7, "Uplink".into())],
                    capped: false,
                },
                Some(Problem::Missing),
            ),
            1,
        ));
        panel.find(Cable::new("Ethernet", [2, 0, 0, 0, 0, 1]).unwrap());

        assert_eq!(panel.form.address, "192.0.2.1");
        assert!(panel.discovered.is_none());
        assert!(panel.form.indices.is_empty());
        panel.form.indices = "7".into();
        assert!(!panel.cable_selected());
        let mut learned = crate::network::snmp::tests::baseline();
        learned.index = 18;
        panel.discovered = Some((
            Discovery::Names(
                Interfaces {
                    learned: Some(Box::new(learned)),
                    ports: vec![(18, "Office".into())],
                    capped: false,
                },
                None,
            ),
            2,
        ));
        assert!(!panel.cable_selected());
        panel.form.indices = "7,18".into();
        assert!(!panel.cable_selected());
        panel.form.indices = "18".into();
        assert!(panel.cable_selected());
        for outcome in [Ok(()), Err("Keyring unavailable")] {
            let request = panel.save_request();
            let result = request.save_with(&mut panel.form, |slot, saved| {
                assert!(matches!(slot, credentials::Slot::Manual));
                assert!(saved.indices.is_empty());
                outcome
            });
            assert_eq!(result, outcome);
            assert!(panel.cable_selected());
        }
        panel.cable = None;
        panel
            .save_request()
            .save_with(&mut panel.form, |_, saved| {
                assert_eq!(saved.indices, "18");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn cable_match_expires_even_on_the_same_network() {
        let ctx = Context::default();
        let monitor = Monitor::without_workers(ctx.clone());
        let revision = monitor.lock().revision;
        let mut panel = Panel::default();
        panel.find(Cable::new("Ethernet", [2, 0, 0, 0, 0, 1]).unwrap());
        let port = crate::network::snmp::tests::baseline();
        let expiry = port.at + INTERVAL * 2;
        panel.form.indices = port.index.to_string();
        panel.discovered = Some((
            Discovery::Names(
                Interfaces {
                    ports: vec![(port.index, port.name.clone())],
                    learned: Some(Box::new(port)),
                    capped: false,
                },
                None,
            ),
            revision,
        ));
        panel.check_cable_match(&ctx, expiry - Duration::from_millis(1));
        assert!(panel.cable_selected());
        panel.check_cable_match(&ctx, expiry);
        assert!(monitor.current_network(revision));
        assert!(panel.form.indices.is_empty() && panel.discovered.is_none());
        assert!(matches!(
            panel.message,
            Some(Notice::Text(finder::EXPIRED, _))
        ));
        panel.form.indices = "19".into();
        assert!(!panel.cable_selected());
        panel.start(&monitor);
        assert!(panel.watch.is_none() && panel.cable.is_some());
        assert!(matches!(panel.message, Some(Notice::Text(_, WARNING))));
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    #[test]
    fn unifi_correction_keeps_endpoint_but_never_retries_standard_secrets() {
        let mut panel = Panel::default();
        panel.form.address = "192.0.2.12".into();
        panel.form.port = "1161".into();
        panel.form.username = "reader".into();
        panel.form.auth = "test-only-auth".into();
        panel.form.privacy = "test-only-private".into();
        panel.form.indices = "1,2".into();
        panel.remember = true;
        panel.select_unifi();
        assert_eq!(panel.form.profile, Profile::UniFi);
        assert_eq!(panel.form.address, "192.0.2.12");
        assert_eq!(panel.form.port, "1161");
        assert_eq!(panel.form.username, "reader");
        assert!(panel.form.indices.is_empty());
        assert!(panel.form.privacy.is_empty() && panel.form.auth.is_empty());
        assert!(!panel.remember && panel.can_find());
    }
}
