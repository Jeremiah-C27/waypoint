mod view;

use super::*;
use crate::network::ipmi::{
    self, Action, Confirmation, Login, Operation, Problem, Profile, Reply, Summary, Tab,
};
use std::{
    net::{IpAddr, SocketAddr},
    sync::atomic::{AtomicBool, Ordering},
};
use zeroize::Zeroizing;

const FILE: &str = "ipmi-servers.json";
const LIMIT: usize = 64;
const IDLE: Duration = Duration::from_secs(15 * 60);

#[derive(PartialEq, Eq)]
pub(super) struct Shortcut {
    pub account_id: String,
    pub account: String,
    pub remote: SocketAddr,
    pub local: u16,
}

impl Shortcut {
    fn label(&self) -> String {
        format!(
            "IPMI · {} · Tailscale {} ({:.8})",
            self.remote, self.account, self.account_id
        )
    }
}

struct Form {
    shortcut: Option<Shortcut>,
    shortcut_controller_id: String,
    name: String,
    host: String,
    port: String,
    user: String,
    password: Zeroizing<String>,
    cipher: u8,
    save: bool,
    remember: bool,
    loaded: bool,
}
impl Default for Form {
    fn default() -> Self {
        Self {
            shortcut: None,
            shortcut_controller_id: String::new(),
            name: String::new(),
            host: String::new(),
            port: "623".into(),
            user: String::new(),
            password: Zeroizing::new(String::new()),
            cipher: 17,
            save: false,
            remember: false,
            loaded: false,
        }
    }
}
impl Form {
    fn profile(&self) -> Result<Profile, &'static str> {
        if let Some(link) = &self.shortcut {
            return Profile::new(
                &link.account,
                "127.0.0.1",
                &link.local.to_string(),
                &self.user,
                self.cipher,
            );
        }
        Profile::new(&self.name, &self.host, &self.port, &self.user, self.cipher)
    }

    fn clear_secret(&mut self) {
        self.password = Zeroizing::new(String::new());
        self.loaded = false;
        self.remember = false;
    }
}

struct Connected {
    shortcut: Option<Shortcut>,
    target: Profile,
    login: Arc<Login>,
    address: IpAddr,
    revision: u64,
    summary: Summary,
    checked: Instant,
    partial: bool,
    stale: bool,
}

impl Connected {
    fn label(&self) -> String {
        match &self.shortcut {
            Some(link) => link.label(),
            None => self.target.label(),
        }
    }

    fn confirmation(&self, action: Action) -> Confirmation {
        Confirmation::new(action, &self.target, &self.summary)
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Task {
    Connect(u64),
    Read,
    Control(Action),
    Load,
    Save,
    Remove,
}

impl Task {
    fn label(self) -> &'static str {
        match self {
            Self::Connect(_) => "Reading chassis status…",
            Self::Read => "Reading the controller…",
            Self::Control(_) => "Checking the controller and sending the request…",
            Self::Load => "Opening the system keyring…",
            Self::Save => "Saving the password…",
            Self::Remove => "Removing the saved password…",
        }
    }
}

enum Update {
    Open(Result<(Arc<Login>, IpAddr, Reply), Problem>),
    Read(Tab, Result<Reply, Problem>),
    Control(Action, Result<Reply, Problem>),
    Load(Result<Zeroizing<String>, &'static str>),
    Save(Result<(), &'static str>),
    Remove(Profile, bool, Result<(), &'static str>),
}

enum Dialog {
    Control(Confirmation, String),
    Remove(Profile, bool),
}

pub(super) struct Panel {
    form: Form,
    servers: Vec<Profile>,
    storage_error: Option<String>,
    focus: bool,
    job: Job<Update>,
    cancelled: Arc<AtomicBool>,
    session: Option<Connected>,
    tab: Tab,
    detail: Option<(Reply, Instant)>,
    message: Option<(String, Color32)>,
    uncertain: Option<String>,
    dialog: Option<Dialog>,
    search: String,
    attention_only: bool,
    last_input: Instant,
    auto: bool,
    next_check: Option<(Instant, Action)>,
    task: Option<Task>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            form: Form::default(),
            servers: Vec::new(),
            storage_error: None,
            focus: true,
            job: Job::default(),
            cancelled: Arc::default(),
            session: None,
            tab: Tab::Overview,
            detail: None,
            message: None,
            uncertain: None,
            dialog: None,
            search: String::new(),
            attention_only: false,
            last_input: Instant::now(),
            auto: false,
            next_check: None,
            task: None,
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release)
    }
}

impl Panel {
    pub(super) fn load() -> Result<Vec<Profile>, String> {
        config::load_json::<Vec<Profile>>(FILE).and_then(|servers| {
            let mut accounts = HashSet::new();
            if servers.len() > LIMIT
                || servers
                    .iter()
                    .any(|p| p.validate().is_err() || !accounts.insert(p.account()))
            {
                return Err("Check the saved IPMI server list before making changes.".into());
            }
            Ok(servers)
        })
    }

    pub(super) fn set_saved(&mut self, profiles: Result<Vec<Profile>, String>) {
        match profiles {
            Ok(servers) => {
                self.servers = servers;
                self.storage_error = None;
            }
            Err(e) => self.storage_error = Some(e),
        }
    }

    pub(super) fn lock_inputs(&mut self) {
        self.dialog = None;
        if self.task == Some(Task::Load) {
            // Drop the receiver so a late keyring reply cannot refill this form.
            self.job = Job::default();
            self.task = None;
        }
        if self.form.loaded || !self.form.password.is_empty() {
            self.form.clear_secret();
            self.message = None;
        }
    }

    pub(super) fn shortcut(&mut self, shortcut: Shortcut) -> bool {
        if self.job.busy() || self.session.is_some() || self.dialog.is_some() {
            return false;
        }
        if self.form.shortcut.as_ref() == Some(&shortcut) {
            self.form.clear_secret();
        } else {
            self.form = Form {
                shortcut: Some(shortcut),
                ..Default::default()
            };
        }
        self.message = None;
        true
    }
    pub(super) fn overlay(&self) -> bool {
        self.dialog.is_some()
    }
    pub(super) fn focus(&mut self) {
        self.focus = true;
    }
    pub(super) fn badge(&self) -> Option<(&'static str, Color32)> {
        if self.uncertain.is_some() {
            return Some(("Check", WARNING));
        }
        let s = self.session.as_ref()?;
        Some(if s.stale {
            ("Stale", WARNING)
        } else if !s.summary.faults.is_empty() {
            ("Check", WARNING)
        } else if s.summary.on {
            ("On", SUCCESS)
        } else {
            ("Off", TEXT_2)
        })
    }
    fn warn(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), WARNING))
    }
    fn note(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), TEXT_2))
    }
    fn mark_uncertain(&mut self, action: Action) {
        if let Some(s) = &mut self.session {
            s.stale = true;
            self.uncertain = Some(format!(
                "{} · {}. {}",
                action.title(),
                s.label(),
                Problem::Uncertain.message()
            ));
        }
    }
    fn controls_enabled(&self) -> bool {
        self.uncertain.is_none() && self.session.as_ref().is_some_and(|s| !s.stale)
    }
    fn interrupted(&mut self, reason: &str) {
        if let Some(Task::Control(action)) = self.task {
            self.mark_uncertain(action);
        } else if let Some((_, action)) = self.next_check {
            self.mark_uncertain(action);
        }
        self.disconnect();
        self.warn(reason);
    }
    fn select(&mut self, p: &Profile) {
        self.form = Form {
            name: p.name.clone(),
            host: p.host.clone(),
            port: p.port.to_string(),
            user: p.user.clone(),
            cipher: p.cipher,
            ..Default::default()
        };
        self.message = None;
    }
    fn saved(&self) -> Option<&Profile> {
        if self.form.shortcut.is_some() {
            return None;
        }
        let p = self.form.profile().ok()?;
        self.servers.iter().find(|s| s.account() == p.account())
    }
    fn save_servers(&mut self, rows: Vec<Profile>) -> bool {
        if self.storage_error.is_some() {
            return false;
        }
        match config::save_json(FILE, &rows) {
            Ok(()) => {
                self.servers = rows;
                true
            }
            Err(e) => {
                self.warn(e);
                false
            }
        }
    }
    fn start(&mut self, task: Task, work: impl FnOnce() -> Update + Send + 'static) {
        if self.job.start(work) {
            self.task = Some(task);
        }
    }
    fn disconnect(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(session) = self.session.take()
            && let Some(link) = session.shortcut
        {
            // Reconnect only to the controller already seen through this shortcut.
            self.form.shortcut = Some(link);
            self.form.shortcut_controller_id = session.summary.id;
        }
        self.dialog = None;
        self.detail = None;
        self.message = None;
        self.auto = false;
        self.next_check = None;
        self.form.clear_secret();
        self.tab = Tab::Overview;
        self.search.clear();
        self.attention_only = false;
    }
    fn connection_profile(&self) -> Result<Profile, &'static str> {
        let mut profile = self.form.profile()?;
        if self.form.shortcut.is_some() {
            profile.id.clone_from(&self.form.shortcut_controller_id);
        } else if let Some(saved) = self.saved() {
            profile.id.clone_from(&saved.id);
        } else if self.form.save && self.servers.len() >= LIMIT {
            return Err("Remove a saved server before adding another. The limit is 64.");
        }
        Ok(profile)
    }
    fn connect(&mut self, m: &Arc<Monitor>) {
        if self.job.busy() || self.session.is_some() {
            return;
        }
        let profile = match self.connection_profile() {
            Ok(p) => p,
            Err(e) => return self.warn(e),
        };
        let password = std::mem::take(&mut self.form.password);
        self.form.loaded = false;
        let login = match Login::new(profile, password) {
            Ok(l) => Arc::new(l),
            Err(e) => return self.warn(e),
        };
        self.message = None;
        self.last_input = Instant::now();
        self.cancelled = Arc::default();
        let cancel = self.cancelled.clone();
        let m = m.clone();
        let revision = m.lock().revision;
        self.start(Task::Connect(revision), move || {
            Update::Open((|| {
                let current = || !cancel.load(Ordering::Acquire) && m.current_network(revision);
                if !current() {
                    return Err(Problem::Network);
                }
                let address = ipmi::resolve(&login.profile.host)?;
                let reply = ipmi::request(
                    &login,
                    address,
                    Operation::Read(Tab::Overview),
                    &login.profile.id,
                    None,
                    current,
                )?;
                Ok((login, address, reply))
            })())
        });
    }

    fn request(&mut self, m: &Arc<Monitor>, op: Operation) {
        let Some(s) = &self.session else { return };
        if self.job.busy() || self.dialog.is_some() {
            return;
        }
        if let Operation::Control(a) = op
            && (!self.controls_enabled() || !a.allowed(&s.summary))
        {
            return;
        }
        self.cancelled = Arc::default();
        let cancel = self.cancelled.clone();
        let (login, address, revision) = (s.login.clone(), s.address, s.revision);
        let id = s.summary.id.clone();
        let on = s.summary.on;
        let m = m.clone();
        let task = match op {
            Operation::Read(_) => Task::Read,
            Operation::Control(action) => Task::Control(action),
        };
        self.start(task, move || {
            let result = ipmi::request(
                &login,
                address,
                op,
                &id,
                matches!(op, Operation::Control(_)).then_some(on),
                || !cancel.load(Ordering::Acquire) && m.current_network(revision),
            );
            match op {
                Operation::Read(tab) => Update::Read(tab, result),
                Operation::Control(action) => Update::Control(action, result),
            }
        });
    }
    pub(super) fn refresh(&mut self, m: &Arc<Monitor>) {
        if self.session.is_some() && !self.job.busy() && self.dialog.is_none() {
            let op = self.prepare_read(self.tab);
            self.request(m, op);
        }
    }
    fn prepare_read(&mut self, tab: Tab) -> Operation {
        if tab == Tab::Overview {
            self.next_check = None;
        }
        self.message = None;
        Operation::Read(tab)
    }
    fn opened(&mut self, login: Arc<Login>, address: IpAddr, mut reply: Reply, revision: u64) {
        let Some(summary) = reply.summary.take() else {
            return self.warn(Problem::InvalidResponse.message());
        };
        let save = self.form.shortcut.is_none() && self.form.save;
        let remember = save && self.form.remember;
        self.form.clear_secret();
        self.form.save = false;
        let saved_id = summary.id.clone();
        let mut target = login.profile.clone();
        if let Some(link) = &self.form.shortcut {
            // Bind confirmation to the account even when different networks reuse the same IP.
            target.name.clone_from(&link.account_id);
            target.host = link.remote.ip().to_string();
            target.port = link.remote.port();
        }
        self.session = Some(Connected {
            shortcut: self.form.shortcut.take(),
            target,
            login: login.clone(),
            address,
            revision,
            summary,
            checked: Instant::now(),
            partial: reply.partial,
            stale: false,
        });
        self.tab = Tab::Overview;
        if save {
            let mut p = login.profile.clone();
            p.id = saved_id;
            let mut rows = self.servers.clone();
            rows.retain(|old| old.account() != p.account());
            rows.push(p);
            rows.sort_by_key(|p| p.name.to_lowercase());
            if self.save_servers(rows) {
                if remember {
                    self.start(Task::Save, move || Update::Save(login.save_password()));
                } else {
                    self.note("Server saved.")
                }
            }
        }
    }

    fn receive(&mut self, m: &Arc<Monitor>, update: Update) {
        let task = self.task.take();
        match update {
            Update::Open(result) => {
                let Some(Task::Connect(revision)) = task else {
                    return;
                };
                if self.cancelled.load(Ordering::Acquire) {
                    return;
                }
                if !m.current_network(revision) {
                    self.disconnect();
                    self.warn(Problem::Network.message());
                    return;
                }
                match result {
                    Ok((login, address, reply)) => self.opened(login, address, reply, revision),
                    Err(e) => self.warn(e.message()),
                }
            }
            Update::Load(Ok(password)) => {
                self.form.password = password;
                self.form.loaded = true;
                self.note("Password loaded for this server. Check the address before connecting.");
            }
            Update::Save(_) if self.session.is_none() => {}
            Update::Save(Ok(())) => {
                self.note("Server saved. The system keyring holds the password.")
            }
            Update::Load(Err(e)) | Update::Save(Err(e)) | Update::Remove(_, _, Err(e)) => {
                self.warn(e)
            }
            Update::Remove(p, remove, Ok(())) => {
                self.form.clear_secret();
                if remove {
                    let mut rows = self.servers.clone();
                    rows.retain(|old| old.account() != p.account());
                    if self.save_servers(rows) {
                        self.form = Form::default();
                        self.note("Server and saved password removed.")
                    }
                } else {
                    self.note("Password removed from the system keyring.")
                }
            }
            Update::Read(tab, result) => {
                let Some(s) = &mut self.session else { return };
                if self.cancelled.load(Ordering::Acquire) {
                    return;
                }
                match result {
                    Ok(mut reply) if tab == Tab::Overview => {
                        if let Some(summary) = reply.summary.take() {
                            s.summary = summary;
                            s.checked = Instant::now();
                            s.stale = false;
                            s.partial = reply.partial;
                        }
                    }
                    Ok(reply) => self.detail = Some((reply, Instant::now())),
                    Err(e) => {
                        if tab == Tab::Overview {
                            s.stale = true;
                        } else {
                            self.detail = None;
                        }
                        if matches!(
                            e,
                            Problem::Network | Problem::Changed | Problem::Authentication
                        ) {
                            self.disconnect()
                        }
                        self.auto = false;
                        self.warn(e.message());
                    }
                }
            }
            Update::Control(action, result) => {
                if self.session.is_none() || self.cancelled.load(Ordering::Acquire) {
                    return;
                }
                self.next_check = None;
                match result {
                    Ok(_) => {
                        self.note(format!(
                            "{} requested. Checking the latest power state…",
                            action.title()
                        ));
                        self.next_check = Some((Instant::now() + Duration::from_secs(2), action));
                        if let Some(s) = &mut self.session {
                            s.stale = true;
                        }
                    }
                    Err(Problem::Uncertain) => self.mark_uncertain(action),
                    Err(e) => {
                        if matches!(
                            e,
                            Problem::Changed | Problem::Network | Problem::Authentication
                        ) {
                            self.disconnect()
                        }
                        self.warn(e.message());
                    }
                }
            }
        }
    }

    pub(super) fn tick(
        &mut self,
        ctx: &Context,
        m: &Arc<Monitor>,
        tailnets: &tailnets::Panel,
        visible: bool,
    ) {
        if visible && ctx.input(|i| !i.events.is_empty() && i.focused) {
            self.last_input = Instant::now();
        }
        let link = self
            .session
            .as_ref()
            .and_then(|s| s.shortcut.as_ref())
            .or(self.form.shortcut.as_ref());
        if link.is_some_and(|link| !tailnets.has_ipmi_shortcut(link)) {
            self.interrupted("Tailscale shortcut closed. Open a new shortcut to reconnect.");
            self.form = Form::default();
        }
        if let Some(update) = self.job.poll() {
            self.receive(m, update)
        } else if !self.job.busy() && self.task.is_some() {
            // A worker that exits without a reply must not leave power controls enabled.
            self.interrupted(Problem::InvalidResponse.message());
            self.task = None;
        }
        if self.job.busy() {
            ctx.request_repaint_after(Duration::from_millis(130))
        }
        if self
            .session
            .as_ref()
            .is_some_and(|s| !m.current_network(s.revision))
        {
            self.interrupted(Problem::Network.message());
        }
        if self.last_input.elapsed() >= IDLE
            && (self.session.is_some() || !self.form.password.is_empty())
            && !self.job.busy()
        {
            self.disconnect();
            self.note("Disconnected after 15 minutes of inactivity.");
        }
        if !visible {
            self.dialog = None
        }
        if let Some(op) = self.scheduled_read(Instant::now(), visible && ctx.input(|i| i.focused)) {
            self.request(m, op);
        }
    }

    fn scheduled_read(&mut self, now: Instant, focused: bool) -> Option<Operation> {
        let s = self.session.as_ref()?;
        if self.job.busy() || self.dialog.is_some() {
            return None;
        }
        if self.next_check.is_some_and(|(at, _)| at <= now) {
            return Some(self.prepare_read(Tab::Overview));
        }
        if !focused || !self.auto {
            return None;
        }
        let checked = match self.tab {
            Tab::Overview => s.checked,
            Tab::Sensors => self.detail.as_ref()?.1,
            _ => return None,
        };
        (now.duration_since(checked) >= Duration::from_secs(30))
            .then(|| self.prepare_read(self.tab))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overview() -> Reply {
        let mut reply = Reply::default();
        reply.summary = Some(Summary {
            on: true,
            id: "00112233445566778899aabbccddeeff".into(),
            ..Default::default()
        });
        reply
    }

    fn link(account: &str, remote: &str) -> Shortcut {
        Shortcut {
            account_id: if account == "North" { "a" } else { "b" }.repeat(32),
            account: account.into(),
            remote: remote.parse().unwrap(),
            local: 41234,
        }
    }

    fn connected(account: &str, remote: &str) -> Panel {
        let mut panel = Panel::default();
        assert!(panel.shortcut(link(account, remote)));
        panel.form.user = "tech".into();
        let transport = panel.form.profile().unwrap();
        assert_eq!(transport.endpoint(), "tech@127.0.0.1:41234");
        panel.servers.push(transport.clone());
        assert!(panel.saved().is_none());
        let login = Login::new(transport, Zeroizing::new("fixture".into())).unwrap();
        panel.opened(Arc::new(login), "127.0.0.1".parse().unwrap(), overview(), 0);
        panel
    }

    #[test]
    fn shortcut_confirmation_binds_the_remote_host_account_and_service_port() {
        let north = connected("North", "192.0.2.10:623");
        let south = connected("South", "192.0.2.11:1623");
        let a = north.session.as_ref().unwrap();
        let b = south.session.as_ref().unwrap();
        assert!(
            a.label()
                .contains("IPMI · 192.0.2.10:623 · Tailscale North")
        );
        assert!(
            b.label()
                .contains("IPMI · 192.0.2.11:1623 · Tailscale South")
        );
        let first = a.confirmation(Action::Cycle);
        let second = b.confirmation(Action::Cycle);
        assert!(!first.matches(&a.target, &a.summary, "127.0.0.1"));
        assert!(first.matches(&a.target, &a.summary, "192.0.2.10"));
        assert!(!second.matches(&b.target, &b.summary, "192.0.2.10"));
        assert!(second.matches(&b.target, &b.summary, "192.0.2.11"));
        for panel in [
            connected("South", "192.0.2.10:623"),
            connected("North", "192.0.2.10:624"),
        ] {
            let other = panel.session.as_ref().unwrap();
            assert!(!first.matches(&other.target, &other.summary, "192.0.2.10"));
        }
    }

    #[test]
    fn disconnect_keeps_the_shortcut_and_controller_id_only_while_the_link_exists() {
        let mut panel = connected("North", "192.0.2.10:1623");
        let session = panel.session.as_ref().unwrap();
        let controller = session.summary.id.clone();
        let label = session.label();
        panel.disconnect();
        assert_eq!(panel.form.shortcut.as_ref().unwrap().label(), label);
        assert!(panel.form.password.is_empty());
        assert!(panel.saved().is_none());
        let profile = panel.connection_profile().unwrap();
        assert_eq!(profile.endpoint(), "tech@127.0.0.1:41234");
        assert_eq!(profile.id, controller);
        assert!(panel.shortcut(link("North", "192.0.2.10:1623")));
        assert_eq!(panel.connection_profile().unwrap().id, controller);

        let ctx = Context::default();
        let m = Monitor::without_workers(ctx.clone());
        panel.tick(&ctx, &m, &tailnets::Panel::default(), true);
        assert!(panel.form.shortcut.is_none());
        assert!(panel.connection_profile().is_err());
        assert!(panel.shortcut(link("South", "192.0.2.10:1623")));
        panel.form.user = "tech".into();
        assert!(panel.connection_profile().unwrap().id.is_empty());
    }

    #[test]
    fn uncertain_result_survives_refresh_due_on_the_same_tick() {
        let mut panel = connected("North", "192.0.2.10:623");
        let m = Monitor::without_workers(Context::default());
        let checked = panel.session.as_ref().unwrap().checked;
        panel.auto = true;
        panel.task = Some(Task::Control(Action::Cycle));
        assert!(
            panel
                .scheduled_read(checked + Duration::from_secs(29), true)
                .is_none()
        );
        panel.receive(&m, Update::Control(Action::Cycle, Err(Problem::Uncertain)));
        assert!(panel.session.as_ref().unwrap().stale);
        assert!(matches!(
            panel.scheduled_read(checked + Duration::from_secs(30), true),
            Some(Operation::Read(Tab::Overview))
        ));
        let warning = panel.uncertain.clone().unwrap();
        assert!(warning.contains("Power cycle") && warning.contains("192.0.2.10"));
        panel.receive(&m, Update::Read(Tab::Overview, Ok(overview())));
        assert!(!panel.session.as_ref().unwrap().stale);
        assert!(!panel.controls_enabled());
        assert_eq!(panel.uncertain.as_ref(), Some(&warning));
        panel.prepare_read(Tab::Sensors);
        panel.receive(&m, Update::Read(Tab::Sensors, Err(Problem::Timeout)));
        panel.disconnect();
        assert_eq!(panel.uncertain.as_ref(), Some(&warning));
    }

    #[test]
    fn vanished_shortcut_invalidates_a_pending_control_without_losing_its_target() {
        let mut panel = connected("North", "192.0.2.10:623");
        let ctx = Context::default();
        let m = Monitor::without_workers(ctx.clone());
        panel.task = Some(Task::Control(Action::Reset));
        panel.tick(&ctx, &m, &tailnets::Panel::default(), false);
        assert!(panel.session.is_none());
        let warning = panel.uncertain.as_ref().unwrap();
        assert!(warning.contains("Hard reset") && warning.contains("Tailscale North"));
    }

    #[test]
    fn refreshed_power_state_still_requires_explicit_acknowledgement() {
        let mut panel = connected("North", "192.0.2.10:623");
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let m = Monitor::without_workers(ctx.clone());
        panel.mark_uncertain(Action::Reset);
        panel.receive(&m, Update::Read(Tab::Overview, Ok(overview())));
        let mut render = |events| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Default::default(), vec2(800., 720.))),
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| panel.show(ui, &m, true, true));
            })
        };
        let frame = render(vec![]);
        let mut acknowledge = None;
        let mut shown = false;
        for shape in frame.shapes {
            if let egui::Shape::Text(t) = shape.shape {
                let label = t.galley.text();
                assert!(!label.contains("127.0.0.1"));
                shown |= label.contains(Problem::Uncertain.message());
                if label == "Acknowledge" {
                    acknowledge = Some(t.pos + t.galley.size() / 2.);
                }
            }
        }
        assert!(shown);
        let pos = acknowledge.unwrap();
        for pressed in [true, false] {
            render(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]);
        }
        assert!(panel.uncertain.is_none() && panel.controls_enabled());
        assert!(!panel.job.busy());
    }
}
