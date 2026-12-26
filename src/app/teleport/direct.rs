pub(super) mod directory;
mod invite;
mod keys;
mod lan_import;
use super::*;
use crate::monitor::NetworkChange;
use crate::network::teleport::direct::inventory::{Inventory, SLOTS};
use crate::network::teleport::direct::{self, Console, Event, LinkInfo, Request, Session, Source};
use zeroize::{Zeroize, Zeroizing};

#[derive(Default)]
enum Screen {
    #[default]
    Login,
    Mfa(Instant),
    Sites,
    Paired,
    Connected(LinkInfo, Instant),
}

#[derive(PartialEq, Eq, Copy, Clone)]
enum Action {
    Pair,
    Resume,
    Login,
    Verify,
    Push,
    Reload,
    Import,
    ClearLinks,
    DeleteSite,
    Restore(u8),
    Forget(u8),
    Networks,
    ConsoleLans,
    ConsoleDevices,
    Connect,
    Status,
    Disconnect,
    Logout,
}

struct Pending {
    action: Action,
    since: Instant,
    caption: &'static str,
    _change: Option<NetworkChange>,
    save: Option<keys::Secret>,
}

#[derive(Default)]
pub(super) struct Direct {
    screen: Screen,
    email: String,
    password: Zeroizing<String>,
    code: Zeroizing<String>,
    session: Option<Session>,
    pending: Option<Pending>,
    sites: Vec<Console>,
    inventory: Inventory,
    keys: keys::Keys,
    pub(super) open_switches: Option<Option<String>>,
    invite: invite::Invite,
    pub(super) loaded_at: Option<Instant>,
    copied_at: Option<Instant>,
    more: bool,
    use_key: bool,
    manager_key: Zeroizing<String>,
    links: Zeroizing<String>,
    remember_links: bool,
    nickname: String,
    rename_site: Option<String>,
    network_server: bool,
    confirm_defaults: bool,
    confirm_clear_links: bool,
    delete_site: Option<String>,
    private_lans: String,
    console_lans: Option<direct::ConsoleLans>,
    lan_import: lan_import::Import,
    #[cfg(windows)]
    auto_network_page: bool,
    #[cfg(windows)]
    page_attempted: bool,
    filter: String,
    site_page: usize,
    selected: Option<String>,
    awaiting_lans: bool,
    reveal_site: bool,
    pub(super) routes: Vec<String>,
    problem: Option<&'static str>,
    failed_step: Option<(&'static str, u64)>,
    handshake: Option<direct::HandshakeReport>,
    details_copied: Option<Instant>,
    focus: bool,
}

impl Direct {
    pub(super) fn clear_inputs(&mut self) {
        self.invite.clear_inputs();
        self.password.zeroize();
        self.code.zeroize();
        self.manager_key.zeroize();
        self.keys.remember = false;
        self.links.zeroize();
        self.remember_links = false;
        self.nickname.clear();
        self.rename_site = None;
        self.network_server = false;
        self.confirm_defaults = false;
        self.confirm_clear_links = false;
        self.delete_site = None;
    }

    pub(super) fn enter(&mut self) {
        self.focus = matches!(self.screen, Screen::Login);
    }

    pub(super) fn busy(&self) -> bool {
        self.tunnel_busy() || self.invite.store.busy()
    }

    fn tunnel_busy(&self) -> bool {
        self.pending.is_some() || self.keys.busy()
    }

    pub(super) fn connected(&self) -> bool {
        matches!(self.screen, Screen::Connected(..))
    }

    pub(super) fn disconnecting(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.action == Action::Disconnect)
    }

    pub(super) fn pairing_exit(&self) -> PairingExit {
        if !self.invite.open {
            return PairingExit::Clear;
        }
        match self.pending.as_ref().map(|p| p.action) {
            Some(Action::Pair) => PairingExit::Unsaved,
            Some(Action::Logout) => PairingExit::Clear,
            _ if self.invite.saved || self.invite.credential.is_empty() => PairingExit::Clear,
            _ if self.invite.store.busy() => PairingExit::Saving,
            _ => PairingExit::Unsaved,
        }
    }

    pub(super) fn show_pairing(&mut self) {
        if self.pairing_exit() == PairingExit::Unsaved {
            self.invite.show_pairing();
        }
    }

    pub(super) fn pill(&self) -> Option<(&'static str, Color32)> {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| matches!(p.action, Action::Connect | Action::Disconnect))
        {
            return Some(("…", TEXT_2));
        }
        if let Screen::Connected(_, at) = self.screen {
            return Some(if at.elapsed() < Duration::from_secs(15) {
                ("On", SUCCESS)
            } else {
                ("Check", WARNING)
            });
        }
        None
    }

    // Losing a tunnel or its helper must not consume a single-use pairing.
    fn interrupted(&mut self, message: Option<&'static str>) {
        if self.invite.open
            && !self.invite.credential.is_empty()
            && matches!(self.screen, Screen::Paired | Screen::Connected(..))
        {
            self.session = None;
            self.pending = None;
            self.clear_inputs();
            self.screen = Screen::Paired;
            self.problem = message;
            self.handshake = None;
            self.failed_step = None;
        } else {
            self.reset(message);
        }
    }

    fn reset(&mut self, message: Option<&'static str>) {
        let email = if message.is_some() {
            std::mem::take(&mut self.email)
        } else {
            String::new()
        };
        let invitation = self.invite.open;
        *self = Self {
            email,
            problem: message,
            ..Self::default()
        };
        self.invite.open = invitation;
    }

    fn selected_site(&self) -> Option<&Console> {
        let id = self.selected.as_ref()?;
        self.sites.iter().find(|s| s.id == *id)
    }

    fn select(&mut self, id: &str) {
        self.console_lans = None;
        #[cfg(windows)]
        {
            self.page_attempted = false;
        }
        self.clear_inputs();
        self.more = false;
        self.private_lans.clear();
        self.lan_import = Default::default();
        self.selected = Some(id.to_owned());
        self.awaiting_lans = self.selected_site().is_some_and(|s| s.routes.is_empty());
        self.network_server = self.selected_site().is_some_and(|s| s.network_server);
        self.failed_step = None;
        self.handshake = None;
        self.details_copied = None;
        self.routes = self
            .selected_site()
            .filter(|s| s.reviewable())
            .map(|s| {
                s.routes
                    .iter()
                    .filter(|r| !s.conflicts.contains(r))
                    .take(128)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        self.problem = None;
    }

    fn leave_review(&mut self) {
        self.selected = None;
        self.awaiting_lans = false;
        self.routes.clear();
        self.private_lans.clear();
        self.lan_import = Default::default();
        self.console_lans = None;
        self.problem = None;
    }

    pub(super) fn syncing(&self) -> bool {
        self.keys.busy()
            || self
                .pending
                .as_ref()
                .is_some_and(|p| p.action != Action::Status)
    }

    pub(super) fn active_site(&self) -> Option<&str> {
        self.selected.as_deref().filter(|_| self.connected())
    }

    pub(super) fn active_routes(&self) -> Option<(&str, &[String])> {
        if !self.connected() {
            return None;
        }
        let name = if self.invite.open {
            self.invite.title()
        } else {
            &self.selected_site()?.name
        };
        Some((name, &self.routes))
    }

    pub(super) fn sync_problem(&self) -> Option<&'static str> {
        self.keys.problem.or(self.problem)
    }

    pub(super) fn directory_data(&self) -> Option<(&Inventory, &[Console])> {
        (!self.invite.open && self.refreshable()).then_some((&self.inventory, &self.sites))
    }

    fn review_site(&mut self, id: &str) -> Option<Action> {
        self.select(id);
        self.selected_site()
            .is_some_and(|s| s.can_load_lans && s.routes.is_empty() && s.reviewable())
            .then_some(Action::Networks)
    }

    pub(super) fn open_site(&mut self, id: &str) -> Result<(), &'static str> {
        if self.connected() && self.active_site() != Some(id) {
            return Err("Disconnect the current Teleport tunnel before opening another site.");
        }
        if !self.connected() {
            if self.busy() {
                return Err(
                    "Wait for the current Teleport request to finish, then select the site again.",
                );
            }
            let missing = "This site is no longer available. Refresh the Teleport directory.";
            if !matches!(self.screen, Screen::Sites) {
                return Err(missing);
            }
            let site = self.sites.iter().find(|s| s.id == id);
            if !site.is_some_and(|s| s.reviewable() || s.can_match) {
                let problem = match site {
                    None => missing,
                    Some(s) if s.source == Source::Unresolved => {
                        "Add the site’s Network link in Teleport before opening it."
                    }
                    Some(_) => "This site is offline. Refresh the directory once it is online.",
                };
                self.filter = site.map(|s| s.host.clone()).unwrap_or_default();
                self.site_page = 0;
                self.leave_review();
                self.reveal_site = true;
                return Err(problem);
            }
            if self.selected.as_deref() != Some(id)
                && let Some(action) = self.review_site(id)
            {
                self.start(action, None);
            }
        }
        self.reveal_site = true;
        Ok(())
    }

    fn eligible_route(site: &Console, route: &str) -> bool {
        (site.manual() || site.routes.iter().any(|r| r == route))
            && !site.conflicts.iter().any(|r| r == route)
    }

    fn can_connect(&self, site: &Console) -> bool {
        site.reviewable()
            && !self.lan_import.open()
            && directory::valid_lans(&self.routes)
            && self.routes.iter().all(|r| Self::eligible_route(site, r))
    }

    pub(super) fn open_sync(&mut self) {
        if matches!(self.screen, Screen::Sites) && !self.busy() {
            self.selected = None;
            self.private_lans.clear();
            self.lan_import = Default::default();
            self.routes.clear();
            self.clear_inputs();
            self.use_key = true;
            self.more = true;
        }
    }

    fn free_slot(&self) -> Option<u8> {
        (0..SLOTS).find(|slot| {
            !self.keys.slots.contains(slot)
                && !self.inventory.scopes.iter().any(|s| s.slot == *slot)
        })
    }

    fn start(&mut self, action: Action, monitor: Option<&Arc<Monitor>>) {
        if self.pending.is_some() || (self.keys.busy() && !matches!(action, Action::Restore(_))) {
            return;
        }
        let mut save = None;
        let (request, caption) = match action {
            Action::Pair | Action::Resume => {
                self.session = Some(Session::open());
                if action == Action::Pair {
                    (
                        Request::Pair {
                            links: self.invite.link.trim(),
                        },
                        "Pairing with the gateway…",
                    )
                } else {
                    (
                        Request::Resume {
                            key: &self.invite.credential,
                        },
                        "Restoring pairing…",
                    )
                }
            }
            Action::Login => {
                self.session = Some(Session::open());
                (
                    Request::Login {
                        user: self.email.trim(),
                        password: &self.password,
                    },
                    "Signing in to UI Account…",
                )
            }
            Action::Verify => (
                Request::Verify {
                    code: self.code.trim(),
                },
                "Verifying your code…",
            ),
            Action::Push => (Request::Push, "Approve this sign-in in UniFi Verify…"),
            Action::Reload => (Request::Reload, "Resyncing your UniFi sites…"),
            Action::ClearLinks => (Request::ClearLinks, "Removing Network links…"),
            Action::DeleteSite => {
                let Some(id) = self.delete_site.as_deref().filter(|id| {
                    self.sites.iter().any(|s| s.id == *id)
                        || self.inventory.links.iter().any(|l| l.id == *id)
                }) else {
                    return;
                };
                (Request::DeleteSite { id }, "Deleting site from Waypoint…")
            }
            Action::Import => {
                let mut slot = 0;
                if self.use_key {
                    let Some(free) = self.free_slot() else { return };
                    slot = free;
                    if self.keys.remember {
                        save = Some((slot, Zeroizing::new(self.manager_key.trim().to_owned())));
                    }
                }
                (
                    Request::Import {
                        slot,
                        key: if self.use_key {
                            self.manager_key.trim()
                        } else {
                            ""
                        },
                        links: if self.use_key { "" } else { self.links.trim() },
                        remember: !self.use_key && self.remember_links,
                    },
                    if self.use_key {
                        "Syncing sites and switches…"
                    } else {
                        "Adding Network links…"
                    },
                )
            }
            Action::Restore(slot) => (
                Request::Import {
                    slot,
                    key: &self.manager_key,
                    links: "",
                    remember: false,
                },
                "Syncing saved Site Manager keys…",
            ),
            Action::Forget(slot) => (
                Request::Forget { slot },
                "Removing this key and its inventory…",
            ),
            Action::ConsoleDevices => {
                let Some(site) = self.selected_site().filter(|s| s.can_read_devices()) else {
                    return;
                };
                (
                    Request::ConsoleDevices { id: &site.id },
                    "Reading device addresses from this UniFi console…",
                )
            }
            Action::ConsoleLans => {
                let Some(site) = self.selected_site().filter(|s| s.needs_console_lans()) else {
                    return;
                };
                (
                    Request::ConsoleLans { id: &site.id },
                    "Reading private networks from the selected UniFi console…",
                )
            }
            Action::Networks => {
                let Some(site) = self.selected_site().filter(|s| s.can_load_lans) else {
                    return;
                };
                (Request::Networks { id: &site.id }, "Reading LANs…")
            }
            Action::Connect if matches!(self.screen, Screen::Paired) => {
                if !directory::valid_lans(&self.routes) {
                    return;
                }
                (
                    Request::Connect {
                        id: "invitation",
                        routes: &self.routes,
                    },
                    "Checking private routes…",
                )
            }
            Action::Connect => {
                let Some(site) = self.selected_site().filter(|s| self.can_connect(s)) else {
                    return;
                };
                (
                    Request::Connect {
                        id: &site.id,
                        routes: &self.routes,
                    },
                    "Checking the site…",
                )
            }
            Action::Disconnect => (Request::Disconnect, "Disconnecting and removing routes…"),
            Action::Logout if self.session.is_none() => {
                self.reset(None);
                return;
            }
            Action::Logout => (Request::Logout, "Signing out…"),
            Action::Status => (Request::Status, "Checking connection…"),
        };
        let guard = if matches!(action, Action::Connect | Action::Disconnect) {
            let Some(guard) = monitor.and_then(|m| m.begin_change(true)) else {
                return;
            };
            Some(guard)
        } else {
            None
        };
        let result = self
            .session
            .as_ref()
            .ok_or("Sign in again.")
            .and_then(|s| s.send(request));
        if action == Action::DeleteSite {
            self.delete_site = None;
            self.confirm_clear_links = false;
        } else {
            self.clear_inputs();
        }
        if let Err(e) = result {
            self.interrupted(Some(e));
            return;
        }
        self.problem = None;
        self.failed_step = None;
        self.handshake = None;
        self.details_copied = None;
        self.pending = Some(Pending {
            action,
            since: Instant::now(),
            caption,
            _change: guard,
            save,
        });
    }

    pub(super) fn refresh(&mut self) {
        match self.screen {
            Screen::Sites => self.start(Action::Reload, None),
            Screen::Connected(..) => self.start(Action::Status, None),
            _ => {}
        }
    }

    pub(super) fn refreshable(&self) -> bool {
        matches!(self.screen, Screen::Sites | Screen::Connected(..))
    }

    pub(super) fn refresh_inventory(&mut self) {
        if !self.invite.open
            && self.refreshable()
            && !self.inventory.cache.refreshing
            && let Some(session) = &self.session
        {
            if session.send(Request::RefreshInventory).is_ok() {
                self.inventory.cache.refreshing = true;
            } else {
                self.inventory.cache.problem =
                    Some("Could not start inventory refresh. Try again.");
            }
        }
    }

    fn finish(&mut self, event: Event, m: &Monitor) {
        // These events share the pipe but never complete a VPN request.
        if let Event::InventoryUpdate { snapshot, error } = event {
            self.inventory.cache.refreshing = false;
            if !snapshot.is_some_and(|data| self.inventory.update_snapshot(*data, &self.sites)) {
                self.inventory.cache.problem = Some(match error.as_deref() {
                    Some("expired") => "Inventory session expired. Sign in again to refresh.",
                    Some("large") => {
                        "Inventory exceeds the display limit. Showing the previous results."
                    }
                    _ => "Inventory changed during refresh. Resync sites to update the list.",
                });
            }
            return;
        }
        if matches!(event, Event::InventoryRefreshing) {
            self.inventory.cache.refreshing = true;
            return;
        }

        if let Event::Progress { stage } = event {
            if let Some(p) = &mut self.pending {
                p.caption = direct::progress(&stage)
            }
            return;
        }
        let Some(pending) = self.pending.take() else {
            self.interrupted(Some("Unexpected Teleport reply. Sign in again."));
            return;
        };
        let op = pending.action;
        if op != Action::Logout
            && self.pairing_exit() != PairingExit::Clear
            && !matches!(event, Event::Connected { .. } | Event::Paired { .. })
        {
            self.interrupted(Some(
                "Unexpected Teleport reply. Restore the pairing to retry.",
            ));
            return;
        }
        match event {
            Event::Paired {
                pairing,
                error,
                wireguard,
            } => {
                if !self.invite.open
                    || !matches!(
                        op,
                        Action::Pair
                            | Action::Resume
                            | Action::Connect
                            | Action::Disconnect
                            | Action::Status
                    )
                {
                    self.interrupted(Some("Unexpected pairing response."));
                    return;
                }
                if let Some(key) = pairing {
                    self.invite.credential = Zeroizing::new(key);
                    if op == Action::Pair {
                        self.invite.saved = false;
                    }
                }
                if self.invite.credential.is_empty() {
                    self.reset(Some("No pairing received."));
                    return;
                }
                if self.connected()
                    && let Some(reason) = error.as_deref()
                {
                    m.info(direct::message(reason), Tone::Error);
                }
                self.screen = Screen::Paired;
                self.problem = error.as_deref().map(direct::message);
                self.handshake = wireguard;
                if op == Action::Connect && error.is_some() {
                    self.failed_step = Some((pending.caption, pending.since.elapsed().as_secs()));
                }
            }
            Event::ConsoleLans { mut console } => {
                if !matches!(op, Action::ConsoleLans | Action::ConsoleDevices)
                    || (op == Action::ConsoleDevices)
                        != (console.status == direct::LanStatus::Devices)
                    || !self
                        .selected_site()
                        .is_some_and(|site| console.matches(&self.inventory.subject, site))
                {
                    self.reset(Some(
                        "The console reply did not match your account and site. Sign in again.",
                    ));
                    return;
                }
                if !self.inventory.use_console_devices(
                    &self.sites,
                    &console.id,
                    std::mem::take(&mut console.devices),
                ) {
                    console.device_state = Some("unavailable".into());
                }
                self.console_lans = Some(console);
            }
            Event::InventoryUpdate { .. } | Event::InventoryRefreshing | Event::Progress { .. } => {
                unreachable!()
            }
            Event::Groups { .. } => self.reset(Some("Unexpected switch response. Sign in again.")),
            Event::SignedOut { error } => self.reset(error.as_deref().map(direct::message)),
            Event::Mfa { error } => {
                self.screen = Screen::Mfa(Instant::now());
                self.problem = error.as_deref().map(direct::message);
            }
            Event::Sites {
                sites,
                inventory,
                wireguard,
                error,
            } => {
                if !self.inventory.subject.is_empty() && self.inventory.subject != inventory.subject
                {
                    self.reset(Some("Your UniFi account changed. Sign in again."));
                    return;
                }
                let first_directory =
                    self.inventory.subject.is_empty() && !inventory.subject.is_empty();
                let reviewed_host = self
                    .selected_site()
                    .filter(|s| {
                        s.can_match && op == Action::Import && !self.use_key && error.is_none()
                    })
                    .map(|s| s.host.clone());
                let mut next = *inventory;
                next.cache = std::mem::take(&mut self.inventory.cache);
                if first_directory {
                    next.cache.open(&next.subject, &sites);
                    if let Some(session) = &self.session {
                        if session.send(Request::Watch).is_ok() {
                            next.cache.refreshing = true;
                        } else {
                            next.cache.problem = Some(
                                "Could not start automatic inventory. Use Refresh in Switches.",
                            );
                        }
                    }
                } else if matches!(
                    op,
                    Action::Networks | Action::Disconnect | Action::Status | Action::Connect
                ) {
                    next.cache.invalidate_managed();
                    if next.cache.checked.is_some() {
                        std::mem::swap(&mut next.switches, &mut self.inventory.switches);
                        if !next.valid(&sites) {
                            std::mem::swap(&mut next.switches, &mut self.inventory.switches);
                        }
                    }
                } else {
                    if matches!(op, Action::Forget(_)) {
                        next.cache.clear_entries();
                    }
                    next.cache.retain(&sites);
                    next.cache.refreshing = true;
                }
                self.inventory = next;
                let synced = matches!(
                    op,
                    Action::Login
                        | Action::Verify
                        | Action::Push
                        | Action::Reload
                        | Action::Restore(_)
                ) || (op == Action::Import && self.use_key);
                if error.is_none() && synced {
                    self.loaded_at = Some(Instant::now());
                }
                if first_directory {
                    self.keys.load(self.inventory.subject.clone());
                } else if error.is_none() {
                    if let Some(secret) = pending.save
                        && self.inventory.scopes.iter().any(|s| s.slot == secret.0)
                    {
                        self.keys.save(self.inventory.subject.clone(), secret);
                    }
                    if let Action::Forget(slot) = op {
                        self.keys.forget(self.inventory.subject.clone(), slot);
                    }
                } else if matches!(op, Action::Restore(_)) {
                    self.keys.problem = Some(
                        "A saved key couldn’t sync. Open Sync Site Manager to check or forget it.",
                    );
                }
                let was_connected = self.connected();
                self.screen = Screen::Sites;
                self.sites = sites;
                if matches!(op, Action::Connect | Action::Networks) && error.is_some() {
                    self.failed_step = Some((pending.caption, pending.since.elapsed().as_secs()));
                    self.handshake = wireguard;
                }
                let keep_review = op == Action::Networks
                    || (op == Action::Connect
                        && matches!(
                            error.as_deref(),
                            Some(
                                "overlap"
                                    | "routes"
                                    | "access"
                                    | "approval"
                                    | "signaling"
                                    | "nat"
                                    | "handshake"
                                    | "handshake_changed_endpoint"
                                    | "handshake_reply_only"
                                    | "adapter"
                                    | "driver"
                            )
                        ));
                if keep_review
                    && let Some(site) = self
                        .sites
                        .iter()
                        .find(|s| Some(&s.id) == self.selected.as_ref())
                    && site.reviewable()
                {
                    // A temporary empty inventory must not reset a reviewed selection.
                    if op == Action::Networks
                        && error.is_none()
                        && self.awaiting_lans
                        && self.routes.is_empty()
                        && self.private_lans.trim().is_empty()
                    {
                        let id = site.id.clone();
                        self.select(&id);
                    } else {
                        if !site.routes.is_empty() {
                            self.awaiting_lans = false;
                        }
                        self.routes.retain(|r| Self::eligible_route(site, r));
                        if op == Action::Networks && error.is_none() {
                            self.failed_step = None;
                            self.handshake = None;
                            self.details_copied = None;
                        }
                    }
                } else {
                    self.leave_review();
                }
                if op == Action::Reload && error.is_none() {
                    self.more = false;
                    self.filter.clear();
                    self.site_page = 0;
                }
                if op == Action::DeleteSite && error.is_none() {
                    self.filter.clear();
                    self.site_page = 0;
                    m.info(
                        "Deleted from Waypoint. Resync restores sites your account returns.",
                        Tone::Success,
                    );
                }
                if matches!(op, Action::Import | Action::Restore(_)) && error.is_none() {
                    self.more = false;
                    self.filter.clear();
                    self.site_page = 0;
                    if let Some(host) = reviewed_host
                        && let Some(site) = self
                            .sites
                            .iter()
                            .find(|s| s.host == host && s.reference == "default" && s.reviewable())
                    {
                        let id = site.id.clone();
                        self.select(&id);
                    }
                }
                self.problem = match error.as_deref() {
                    Some("not_found" | "no_lans")
                        if op == Action::Networks
                            && self.selected_site().is_some_and(|site| !site.manual()) =>
                    {
                        Some(
                            "UniFi returned no usable LANs for this gateway. Check Network access or enter a verified private network.",
                        )
                    }
                    other => other.map(direct::message),
                };
                if was_connected {
                    if let Some(problem) = self.problem {
                        m.info(problem, Tone::Error);
                    } else {
                        m.info(
                            "Teleport disconnected. Waypoint removed its routes.",
                            Tone::Success,
                        );
                    }
                }
            }
            Event::Connected { id, link } => {
                if !matches!(op, Action::Connect | Action::Status)
                    || if self.invite.open {
                        id != "invitation"
                    } else {
                        self.selected_site().is_none_or(|s| s.id != id)
                    }
                    || matches!(&self.screen,Screen::Connected(old,_) if old.adapter!=link.adapter || old.client!=link.client)
                {
                    self.interrupted(Some(
                        "The connection identity changed. Waypoint closed the session.",
                    ));
                    return;
                }
                self.screen = Screen::Connected(link, Instant::now());
                if op == Action::Connect {
                    m.info(
                        "Teleport connected. WireGuard handshake verified.",
                        Tone::Success,
                    );
                }
            }
        }
    }

    pub(super) fn poll(&mut self, ctx: &Context, m: &Monitor) {
        if self.invite.store.busy() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if let Some(result) = self.invite.store.poll() {
            match result {
                Ok(Some(key)) => {
                    self.invite.credential = key;
                    self.invite.saved = true;
                    self.start(Action::Resume, None);
                }
                Ok(None) => {
                    if self.invite.credential.is_empty() {
                        self.problem = None;
                    }
                    self.invite.save_error = None;
                    self.invite.saved = true;
                }
                Err(msg) if !self.invite.credential.is_empty() => {
                    self.invite.save_error = Some(msg)
                }
                Err(msg) => self.problem = Some(msg),
            }
        }
        while let Some(event) = self.session.as_ref().and_then(Session::poll) {
            match event {
                Ok(event) => self.finish(event, m),
                Err(reason) => {
                    if self.connected() {
                        m.info(reason, Tone::Error);
                    }
                    self.interrupted(Some(reason));
                    break;
                }
            }
        }
        if self.refreshable() {
            ctx.request_repaint_after(Duration::from_secs(if self.inventory.cache.refreshing {
                1
            } else {
                5
            }));
        }
        if self.pending.is_none() && self.keys.busy() {
            if let Some((slot, key)) = self.keys.poll() {
                self.manager_key = key;
                self.start(Action::Restore(slot), None);
            }
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if let Some(task) = &self.pending {
            let limit = match task.action {
                Action::Connect => 300,
                Action::Push | Action::Pair => 175,
                Action::Status => 15,
                _ => 75,
            };
            if task.since.elapsed() > Duration::from_secs(limit) {
                self.interrupted(Some(
                    "The Teleport request timed out. The session was closed.",
                ));
                return;
            }
            ctx.request_repaint_after(Duration::from_millis(150));
        } else {
            match self.screen {
                Screen::Connected(_, at) => {
                    if at.elapsed() >= Duration::from_secs(4) {
                        self.refresh()
                    }
                    ctx.request_repaint_after(Duration::from_secs(1));
                }
                Screen::Mfa(at) => {
                    if at.elapsed() >= Duration::from_secs(120) {
                        self.reset(Some(direct::message("expired")))
                    }
                    ctx.request_repaint_after(Duration::from_secs(1));
                }
                _ => {}
            }
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        m: &Arc<Monitor>,
        allowed: bool,
        can_check: bool,
    ) -> Option<String> {
        if std::mem::take(&mut self.reveal_site) {
            ui.scroll_to_cursor(Some(Align::Min));
        }
        if let Some(p) = self.problem {
            banner(ui, WARNING, p);
            if let Some((step, seconds)) = self.failed_step {
                description(ui, &format!("Stopped after {seconds}s · {step}"));
                if let Some(handshake) = self.handshake {
                    description(ui, handshake.outcome());
                    description(ui, &handshake.summary());
                }
            }
        }
        if let Some(p) = self.keys.problem {
            banner(ui, WARNING, p);
        }
        if self.keys.busy() && self.pending.is_none() {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                description(ui, "Checking the system keyring for this account…");
                if Button::ghost("Cancel and sign out").show(ui).clicked() {
                    self.reset(None);
                }
            });
            return None;
        }
        if let Some(p) = &self.pending
            && p.action != Action::Status
        {
            let mut cancel = false;
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    label(ui, text(p.caption, 14., Weight::Medium, TEXT));
                    if !matches!(p.action, Action::Disconnect | Action::Logout) {
                        cancel = Button::ghost(if self.invite.open {
                            "Cancel"
                        } else {
                            "Cancel and sign out"
                        })
                        .show(ui)
                        .clicked();
                    }
                });
                if p.action == Action::Pair {
                    description(ui, "Cancelling now may use up this invitation.");
                }
                if p.action == Action::Push {
                    description(
                        ui,
                        "Approve only the request you just started. Waypoint waits up to two minutes.",
                    );
                }
            });
            if cancel {
                self.interrupted(None)
            }
            return None;
        }
        let mut action = None;
        let mut check = None;
        let mut switches = false;
        match &self.screen {
            Screen::Paired => {
                action = self.invite.review(
                    ui,
                    allowed,
                    self.session.is_some(),
                    &mut self.private_lans,
                    &mut self.routes,
                )
            }
            Screen::Login => {
                if ui
                    .add_enabled_ui(!self.invite.store.busy(), |ui| {
                        widgets::segmented(
                            ui,
                            &mut self.invite.open,
                            &[(false, "UI Account"), (true, "Invitation")],
                        )
                    })
                    .inner
                {
                    self.clear_inputs();
                    self.problem = None;
                    self.focus = !self.invite.open;
                }
                ui.add_space(8.);
                if self.invite.open {
                    action = self.invite.login(ui, allowed);
                } else {
                    card(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            label(ui, text("UI Account", 16., Weight::Semibold, TEXT));
                            pill(ui, "Experimental", WARNING, false);
                        });
                        description(ui, "Load sites and consoles without an API key.");
                        ui.add_space(8.);
                        let width = ui.available_width().min(390.);
                        let email = widgets::field(
                            ui,
                            "Email or username",
                            &mut self.email,
                            "UI Account",
                            width,
                        );
                        if std::mem::take(&mut self.focus) {
                            email.request_focus();
                        }
                        widgets::password(
                            ui,
                            "Password",
                            &mut self.password,
                            "Account password",
                            width,
                        );
                        ui.add_space(8.);
                        let ready =
                            allowed && !self.email.trim().is_empty() && !self.password.is_empty();
                        if Button::primary("Sign in")
                            .icon(Icon::Account)
                            .enabled(ready)
                            .show(ui)
                            .clicked()
                            || ready && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
                        {
                            action = Some(Action::Login)
                        }
                        ui.add_space(5.);
                        description(
                            ui,
                            "Sign-in goes to Ubiquiti over HTTPS. Credentials stay in memory until sign-out or exit.",
                        );
                    });
                    ui.add_space(8.);
                    description(ui, "Sign-in uses an unofficial UniFi integration.");
                }
            }
            Screen::Mfa(at) => {
                card(ui, |ui| {
                    label(ui, text("Verify your sign-in", 16., Weight::Semibold, TEXT));
                    description(
                        ui,
                        &format!(
                            "{}  ·  {}s remaining",
                            self.email,
                            120_u64.saturating_sub(at.elapsed().as_secs())
                        ),
                    );
                    ui.add_space(6.);
                    if Button::primary("Wait for push approval")
                        .icon(Icon::Shield)
                        .enabled(allowed)
                        .show(ui)
                        .clicked()
                    {
                        action = Some(Action::Push)
                    }
                    ui.add_space(8.);
                    widgets::password(
                        ui,
                        "Or enter your authenticator code",
                        &mut self.code,
                        "6 digits",
                        210.,
                    );
                    let ready = allowed
                        && self.code.trim().len() == 6
                        && self.code.trim().bytes().all(|v| v.is_ascii_digit());
                    ui.horizontal_wrapped(|ui| {
                        if Button::new("Verify code").enabled(ready).show(ui).clicked()
                            || ready && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
                        {
                            action = Some(Action::Verify)
                        }
                        if Button::ghost("Cancel").show(ui).clicked() {
                            action = Some(Action::Logout)
                        }
                    });
                });
            }
            Screen::Sites => action = self.directory(ui, allowed),
            Screen::Connected(link, at) => {
                let fresh = at.elapsed() < Duration::from_secs(15);
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let name = self
                            .selected_site()
                            .map_or_else(|| self.invite.title(), |s| s.name.as_str());
                        label(ui, text(name, 17., Weight::Semibold, TEXT));
                        if fresh {
                            pill(ui, "Connected", SUCCESS, true)
                        } else {
                            pill(ui, "Checking", WARNING, false)
                        }
                    });
                    ui.add_space(6.);
                    let elapsed = SystemTime::now()
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs()
                        .saturating_sub(link.handshake);
                    grid(
                        ui,
                        &[
                            ("Tunnel", format!("{}  ·  {}", link.adapter, link.client)),
                            ("Handshake", format_ago(Duration::from_secs(elapsed))),
                            ("Received", bytes(link.received)),
                            ("Sent", bytes(link.sent)),
                        ],
                    );
                    description(
                        ui,
                        &format!("Routed networks  ·  {}", self.routes.join(", ")),
                    );
                    if let Some(site) = self.selected_site() {
                        directory::site_inventory(ui, &self.inventory.cache, &site.id, true);
                    }
                    ui.add_space(8.);
                    ui.horizontal_wrapped(|ui| {
                        if Button::new("Disconnect")
                            .icon(Icon::Power)
                            .enabled(allowed && !self.tunnel_busy())
                            .show(ui)
                            .clicked()
                        {
                            action = Some(Action::Disconnect)
                        }
                        if !self.invite.open
                            && Button::new("Site switches")
                                .enabled(allowed)
                                .show(ui)
                                .clicked()
                        {
                            switches = true;
                        }
                        if Button::ghost("Check destination")
                            .icon(Icon::Globe)
                            .enabled(can_check && fresh && allowed)
                            .show(ui)
                            .clicked()
                        {
                            check = Some(link.adapter.clone())
                        }
                    });
                });
                ui.add_space(6.);
                description(
                    ui,
                    "Only the selected networks use Teleport. DNS and the default route stay unchanged. Quitting Waypoint disconnects this tunnel.",
                );
                if self.invite.open {
                    self.invite.save_form(ui);
                }
            }
        }
        if switches {
            self.open_switches = Some(self.selected.clone());
        }
        if let Some(op) = action {
            self.start(op, Some(m))
        }
        check
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tunnel() -> Screen {
        Screen::Connected(
            LinkInfo {
                adapter: "wp-tp-00000001".into(),
                client: "10.0.0.4".parse().unwrap(),
                handshake: 1,
                sent: 0,
                received: 0,
            },
            Instant::now(),
        )
    }

    fn pending(action: Action) -> Pending {
        Pending {
            action,
            since: Instant::now(),
            caption: "Checking",
            _change: None,
            save: None,
        }
    }

    fn directory() -> Direct {
        Direct {
            screen: Screen::Sites,
            filter: "Branch".into(),
            site_page: 2,
            sites: serde_json::from_str(r#"[
              {"id":"first","host":"one","reference":"default","name":"Office","online":true,"routes":["10.1.0.0/16"]},
              {"id":"second","host":"two","reference":"default","name":"Office","online":true,"routes":["10.2.0.0/16","192.168.1.0/24"]}
            ]"#).unwrap(),
            ..Default::default()
        }
    }

    #[test]
    fn palette_preserves_directory_and_opens_the_exact_site() {
        let mut d = directory();
        d.open_site("second").unwrap();
        assert_eq!(d.selected_site().unwrap().host, "two");
        assert_eq!(d.filter, "Branch");
        assert_eq!(d.site_page, 2);
        d.routes.pop();
        d.open_site("second").unwrap();
        assert_eq!(d.routes, ["10.2.0.0/16"]);
        assert!(d.open_site("missing").is_err());
        assert!(d.selected_site().is_none() && d.routes.is_empty());
        d.open_site("second").unwrap();
        d.sites[0].online = false;
        assert!(d.open_site("first").is_err());
        assert!(d.selected_site().is_none() && d.routes.is_empty());
        assert_eq!(d.filter, "one");
        d.open_site("second").unwrap();
        d.screen = tunnel();
        assert!(d.open_site("first").unwrap_err().contains("Disconnect"));
        assert_eq!(d.active_site(), Some("second"));
        assert!(d.open_site("second").is_ok());
    }

    #[test]
    fn lan_refresh_never_adds_networks_to_a_reviewed_selection() {
        let m = Monitor::without_workers(Context::default());
        for selected in 0..=2 {
            let mut d = directory();
            d.open_site("second").unwrap();
            d.routes.truncate(selected);
            let mut sites = d.sites.clone();
            sites[1].routes.push("10.3.0.0/16".into());
            sites[1].conflicts.push("192.168.1.0/24".into());
            d.pending = Some(pending(Action::Networks));
            d.finish(
                Event::Sites {
                    sites,
                    inventory: Box::default(),
                    wireguard: None,
                    error: None,
                },
                &m,
            );
            assert_eq!(d.routes, &["10.2.0.0/16"][..selected.min(1)]);
        }
        let mut d = directory();
        let sites = d.sites.clone();
        d.sites[1].routes.clear();
        d.select("second");
        d.pending = Some(pending(Action::Networks));
        d.finish(
            Event::Sites {
                sites,
                inventory: Box::default(),
                wireguard: None,
                error: None,
            },
            &m,
        );
        assert_eq!(d.routes.len(), 2);
        let original = d.sites.clone();
        let mut empty = original.clone();
        empty[1].routes.clear();
        for sites in [empty, original] {
            d.pending = Some(pending(Action::Networks));
            d.finish(
                Event::Sites {
                    sites,
                    inventory: Box::default(),
                    wireguard: None,
                    error: None,
                },
                &m,
            );
            assert!(d.routes.is_empty());
        }
    }

    #[test]
    fn saving_a_pairing_does_not_block_disconnect_or_drop_the_save() {
        let mut d = Direct {
            screen: tunnel(),
            ..Default::default()
        };
        d.invite.open = true;
        d.invite.credential = Zeroizing::new("paired".into());
        d.invite.store.start(|| Ok(None));
        assert!(d.busy());
        assert!(!d.tunnel_busy());
        d.pending = Some(pending(Action::Disconnect));
        let m = Monitor::without_workers(Context::default());
        d.finish(
            Event::Paired {
                pairing: None,
                error: None,
                wireguard: None,
            },
            &m,
        );
        assert!(!d.connected());
        assert_eq!(d.pairing_exit(), PairingExit::Saving);
    }

    #[test]
    fn refreshed_conflicts_leave_only_the_valid_selected_lans() {
        let m = Monitor::without_workers(Context::default());
        let mut d = directory();
        d.open_site("second").unwrap();
        let mut sites = d.sites.clone();
        sites[1].conflicts.push("192.168.1.0/24".into());
        sites[1].routes.push("10.3.0.0/16".into());
        assert!(!d.can_connect(&sites[1]));
        d.pending = Some(pending(Action::Connect));
        d.finish(
            Event::Sites {
                sites,
                inventory: Box::default(),
                wireguard: None,
                error: Some("overlap".into()),
            },
            &m,
        );
        assert_eq!(d.routes, ["10.2.0.0/16"]);
        assert!(d.can_connect(d.selected_site().unwrap()));
        d.routes.clear();
        assert!(!d.can_connect(d.selected_site().unwrap()));
        let revision = m.lock().revision;
        d.start(Action::Connect, Some(&m));
        assert!(m.current_network(revision));
    }

    #[test]
    fn failed_status_send_invalidates_site_and_invitation_results() {
        let m = Monitor::without_workers(Context::default());
        for invitation in [false, true] {
            let mut panel = Panel::default();
            if invitation {
                panel.direct.invite.open = true;
                panel.direct.invite.credential.push_str("fixture");
                panel.direct.routes.push("10.2.0.0/16".into());
            } else {
                panel.direct = directory();
                panel.direct.open_site("second").unwrap();
            }
            panel.direct.screen = tunnel();
            assert_eq!(panel.directory().is_none(), invitation);
            assert_eq!(panel.active_routes().unwrap().1[0], "10.2.0.0/16");
            let revision = m.lock().revision;
            m.lock().verdict = Some(Verdict::Online);
            panel.refresh(&m);
            assert!(!m.current_network(revision));
            assert!(m.lock().verdict.is_none());
            assert!(panel.active_routes().is_none());
            assert_eq!(panel.pairing_exit() == PairingExit::Unsaved, invitation);
        }
    }

    #[test]
    fn invitation_status_loss_preserves_pairing_and_drops_routes() {
        let m = Monitor::without_workers(Context::default());
        let mut panel = Panel::default();
        panel.direct.invite.open = true;
        panel.direct.pending = Some(pending(Action::Pair));
        assert_eq!(panel.pairing_exit(), PairingExit::Unsaved);
        panel.direct.finish(
            Event::Paired {
                pairing: Some("fixture".into()),
                error: None,
                wireguard: None,
            },
            &m,
        );
        panel.direct.screen = tunnel();
        panel.direct.pending = Some(pending(Action::Status));
        let revision = m.lock().revision;
        panel.track_tunnel(&m, |d| {
            d.finish(
                Event::Paired {
                    pairing: None,
                    error: Some("dropped".into()),
                    wireguard: None,
                },
                &m,
            )
        });
        assert!(!m.current_network(revision));
        assert_eq!(panel.pairing_exit(), PairingExit::Unsaved);
        assert!(panel.active_routes().is_none());
        panel.direct.invite.saved = true;
        assert_eq!(panel.pairing_exit(), PairingExit::Clear);
    }

    #[test]
    fn return_to_save_focuses_the_pairing_while_connected() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let m = Monitor::without_workers(ctx.clone());
        let mut panel = Panel::default();
        panel.direct.invite.open = true;
        panel.direct.invite.credential.push_str("fixture");
        panel.direct.screen = tunnel();
        panel.show_pairing();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel.show(ui, &m, true, true);
            });
        });
        assert!(ctx.memory(|m| m.focused().is_some()));
        assert!(panel.direct.connected());
        assert!(panel.direct.invite.store.start(|| Ok(None)));
        assert_eq!(panel.pairing_exit(), PairingExit::Saving);
    }
}
