mod view;

use super::*;
use crate::network::ipmi::{
    self, Action, Confirmation, Login, Operation, Problem, Profile, Reply, Summary, Tab,
};
use std::{
    net::IpAddr,
    sync::atomic::{AtomicBool, Ordering},
};
use zeroize::Zeroizing;

const FILE: &str = "ipmi-servers.json";
const LIMIT: usize = 64;
const IDLE: Duration = Duration::from_secs(15 * 60);

struct Form {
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
        Profile::new(&self.name, &self.host, &self.port, &self.user, self.cipher)
    }

    fn clear_secret(&mut self) {
        self.password = Zeroizing::new(String::new());
        self.loaded = false;
        self.remember = false;
    }
}

struct Connected {
    login: Arc<Login>,
    address: IpAddr,
    revision: u64,
    summary: Summary,
    checked: Instant,
    partial: bool,
    stale: bool,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Task {
    Connect(u64),
    Read,
    Control,
    Load,
    Save,
    Remove,
}

impl Task {
    fn label(self) -> &'static str {
        match self {
            Self::Connect(_) => "Reading chassis status…",
            Self::Read => "Reading the controller…",
            Self::Control => "Checking the controller and sending the request…",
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
    dialog: Option<Dialog>,
    search: String,
    attention_only: bool,
    last_input: Instant,
    auto: bool,
    next_check: Option<Instant>,
    task: Option<Task>,
}

impl Default for Panel {
    fn default() -> Self {
        let saved = config::load_json::<Vec<Profile>>(FILE).and_then(|servers| {
            let mut accounts = HashSet::new();
            if servers.len() > LIMIT
                || servers
                    .iter()
                    .any(|p| p.validate().is_err() || !accounts.insert(p.account()))
            {
                return Err("Check the saved IPMI server list before making changes.".into());
            }
            Ok(servers)
        });
        let (servers, storage_error) = match saved {
            Ok(v) => (v, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        Self {
            form: Form::default(),
            servers,
            storage_error,
            focus: true,
            job: Job::default(),
            cancelled: Arc::default(),
            session: None,
            tab: Tab::Overview,
            detail: None,
            message: None,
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

    pub(super) fn shortcut(&mut self, port: u16) -> bool {
        if self.job.busy() || self.session.is_some() || self.dialog.is_some() {
            return false;
        }
        self.form = Form {
            host: "127.0.0.1".into(),
            port: port.to_string(),
            ..Default::default()
        };
        self.note("Temporary Tailscale shortcut. Keep it open for this session. Do not save this temporary address.");
        true
    }
    pub(super) fn overlay(&self) -> bool {
        self.dialog.is_some()
    }
    pub(super) fn focus(&mut self) {
        self.focus = true;
    }
    pub(super) fn badge(&self) -> Option<(&'static str, Color32)> {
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
        self.session = None;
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
    fn connect(&mut self, m: &Arc<Monitor>) {
        if self.job.busy() || self.session.is_some() {
            return;
        }
        let mut profile = match self.form.profile() {
            Ok(p) => p,
            Err(e) => return self.warn(e),
        };
        if let Some(saved) = self.saved() {
            profile.id = saved.id.clone()
        } else if self.form.save && self.servers.len() >= LIMIT {
            return self.warn("Remove a saved server before adding another. The limit is 64.");
        }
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
            && (s.stale || !a.allowed(&s.summary))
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
            Operation::Control(_) => Task::Control,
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
        if !self.job.busy() && self.dialog.is_none() {
            if self.tab == Tab::Overview {
                self.next_check = None;
            }
            self.message = None;
            self.request(m, Operation::Read(self.tab));
        }
    }
    fn opened(&mut self, login: Arc<Login>, address: IpAddr, mut reply: Reply, revision: u64) {
        let Some(summary) = reply.summary.take() else {
            return self.warn(Problem::InvalidResponse.message());
        };
        let save = self.form.save;
        let remember = save && self.form.remember;
        self.form.clear_secret();
        self.form.save = false;
        let saved_id = summary.id.clone();
        self.session = Some(Connected {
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
                        self.next_check = Some(Instant::now() + Duration::from_secs(2));
                        if let Some(s) = &mut self.session {
                            s.stale = true;
                        }
                    }
                    Err(e) => {
                        if matches!(
                            e,
                            Problem::Changed | Problem::Network | Problem::Authentication
                        ) {
                            self.disconnect()
                        }
                        if e == Problem::Uncertain
                            && let Some(s) = &mut self.session
                        {
                            s.stale = true;
                        }
                        self.warn(e.message());
                    }
                }
            }
        }
    }

    pub(super) fn tick(&mut self, ctx: &Context, m: &Arc<Monitor>, visible: bool) {
        if visible && ctx.input(|i| !i.events.is_empty() && i.focused) {
            self.last_input = Instant::now();
        }
        if let Some(update) = self.job.poll() {
            self.receive(m, update)
        } else if !self.job.busy()
            && let Some(task) = self.task.take()
        {
            // A worker that exits without a reply must not leave power controls enabled.
            self.disconnect();
            self.warn(
                if task == Task::Control {
                    Problem::Uncertain
                } else {
                    Problem::InvalidResponse
                }
                .message(),
            );
        }
        if self.job.busy() {
            ctx.request_repaint_after(Duration::from_millis(130))
        }
        if self
            .session
            .as_ref()
            .is_some_and(|s| !m.current_network(s.revision))
        {
            let uncertain = self.task == Some(Task::Control) || self.next_check.is_some();
            self.disconnect();
            self.warn(
                if uncertain {
                    Problem::Uncertain
                } else {
                    Problem::Network
                }
                .message(),
            );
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
        if self.session.is_none() || self.job.busy() || self.dialog.is_some() {
            return;
        }
        if self.next_check.is_some_and(|at| at <= Instant::now()) {
            self.next_check = None;
            self.message = None;
            self.request(m, Operation::Read(Tab::Overview));
        } else if visible
            && ctx.input(|i| i.focused)
            && self.auto
            && matches!(self.tab, Tab::Overview | Tab::Sensors)
        {
            let at = if self.tab == Tab::Overview {
                self.session.as_ref().map(|s| s.checked)
            } else {
                self.detail.as_ref().map(|(_, t)| *t)
            };
            if at.is_some_and(|t| t.elapsed() >= Duration::from_secs(30)) {
                self.refresh(m)
            }
        }
    }
}
