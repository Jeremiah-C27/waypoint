//! Read-only, account-scoped data returned by the local helper.
use super::{Console, Deserialize, HashSet, Ipv4Addr};
use std::collections::HashMap;

pub const SLOTS: u8 = 8;

#[derive(Deserialize)]
pub struct NetworkLink {
    #[serde(default)]
    pub network_server: bool,
    pub id: String,
    pub host: String,
    pub reference: String,
    pub saved: bool,
}

#[derive(Deserialize, Default)]
pub struct LanCounts {
    eligible: u32,
    unscoped: u32,
    no_flag: u32,
    denied: u32,
    excluded: u32,
}

impl LanCounts {
    fn summary(&self, source: &str) -> String {
        format!(
            "{source} LAN entries · Eligible {} · No site reference {} · No routing flag {} · Routing disabled {} · Other exclusions {}",
            self.eligible, self.unscoped, self.no_flag, self.denied, self.excluded
        )
    }
}

#[derive(Deserialize, Default)]
pub struct Inventory {
    #[serde(skip)]
    pub cache: super::background::Cache,
    #[serde(default)]
    pub vpn_lans: LanCounts,
    #[serde(default)]
    pub account_lans: LanCounts,
    #[serde(default)]
    pub remote_lans: LanCounts,
    #[serde(default)]
    pub links: Vec<NetworkLink>,
    #[serde(default)]
    pub saved_links: usize,
    #[serde(default)]
    pub link_issue: bool,
    #[serde(default)]
    pub subject: String,
    pub vpn: usize,
    pub account: usize,
    pub account_rows: Option<usize>,
    #[serde(default)]
    pub host_pages: usize,
    #[serde(default)]
    pub remote_rows: usize,
    #[serde(default)]
    pub remote_pages: usize,
    #[serde(default)]
    pub remote_added: usize,
    #[serde(default)]
    pub remote_unreadable: usize,
    #[serde(default)]
    pub remote_named: usize,
    #[serde(default)]
    pub remote_mixed: usize,
    #[serde(default)]
    pub remote_single_missing: usize,
    pub remote_issue: Option<Issue>,
    #[serde(default)]
    pub unreadable: usize,
    #[serde(default)]
    pub blocked: usize,
    #[serde(default)]
    pub other: usize,
    pub managed: usize,
    pub vpn_issue: Option<Issue>,
    pub account_issue: Option<Issue>,
    pub scopes: Vec<Scope>,
    pub switches: Vec<Switch>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Issue {
    Denied,
    Limited,
    Unavailable,
}

impl Issue {
    pub fn label(self) -> &'static str {
        match self {
            Self::Denied => "access denied",
            Self::Limited => "rate limited",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Deserialize)]
pub struct Scope {
    pub slot: u8,
    pub kind: Option<KeyKind>,
    #[serde(default)]
    pub consoles: usize,
    #[serde(default)]
    pub skipped: usize,
    pub network: Option<bool>,
    pub network_hosts: Option<u32>,
    pub sites: usize,
    pub switches: usize,
    pub site_issue: Option<Issue>,
    pub device_issue: Option<Issue>,
    #[serde(default)]
    pub partial: bool,
}

#[derive(Deserialize, Copy, Clone)]
#[serde(rename_all = "lowercase")]
pub enum KeyKind {
    Personal,
    Organization,
}

#[derive(Deserialize, Clone, Copy, Default, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    #[default]
    Switch,
    Ap,
    Gateway,
}
impl DeviceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Switch => "Switch",
            Self::Ap => "Access point",
            Self::Gateway => "Gateway",
        }
    }
}
#[derive(Deserialize, Clone)]
pub struct Switch {
    #[serde(default)]
    pub kind: DeviceKind,
    #[serde(skip)]
    pub console_read: Option<std::time::Instant>,
    pub host: String,
    pub console: String,
    pub site: Option<String>,
    pub id: String,
    pub mac: Option<String>,
    pub name: String,
    pub model: String,
    pub address: Option<Ipv4Addr>,
    pub status: Status,
    pub version: Option<String>,
}

#[derive(Deserialize, Copy, Clone, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Online,
    Offline,
    Unknown,
}

impl Scope {
    pub fn network_access(&self) -> String {
        match (self.network, self.network_hosts) {
            (Some(true), Some(1)) => "Network access on 1 console".into(),
            (Some(true), Some(n)) => format!("Network access on {n} consoles"),
            (Some(true), None) => "Network access granted".into(),
            (Some(false), _) => "No Network connector access".into(),
            _ => "Network access unknown".into(),
        }
    }
}

impl Inventory {
    pub fn use_console_devices(
        &mut self,
        sites: &[Console],
        id: &str,
        mut rows: Vec<Switch>,
    ) -> bool {
        let Some(site) = sites.iter().find(|s| s.id == id) else {
            return false;
        };
        if rows.len() > 4096
            || rows
                .iter()
                .any(|d| d.site.as_deref() != Some(id) || d.host != site.host)
        {
            return false;
        }
        let mut next = self.switches.clone();
        let gateway = rows.iter().any(|d| d.kind == DeviceKind::Gateway);
        next.retain(|d| {
            d.site.as_deref() != Some(id)
                || !(d.console_read.is_some() || gateway && d.id == "console-gateway")
        });
        let mut keys = std::collections::HashSet::new();
        for d in &mut rows {
            if !keys.insert(d.id.as_str()) {
                return false;
            }
            if let Some(prev) = next.iter_mut().find(|e| e.host == d.host && e.id == d.id) {
                if prev.site.as_deref() != Some(id)
                    || prev.kind != d.kind
                    || (prev.address.is_some() && d.address.is_some() && prev.address != d.address)
                {
                    prev.address = None;
                } else {
                    if d.status != Status::Unknown {
                        prev.status = d.status;
                    }
                    if let Some(version) = &d.version {
                        prev.version = Some(version.clone());
                    }
                    if prev.address.is_some() || d.address.is_none() {
                        continue;
                    }
                    prev.address = d.address;
                    prev.console_read =
                        Some(*d.console_read.get_or_insert_with(std::time::Instant::now));
                }
            } else {
                d.console_read.get_or_insert_with(std::time::Instant::now);
                next.push(d.clone());
            }
        }
        let old = std::mem::replace(&mut self.switches, next);
        if !self.valid(sites) {
            self.switches = old;
            return false;
        }
        self.cache.clear_managed(id);
        true
    }

    pub(crate) fn valid(&self, sites: &[Console]) -> bool {
        let mut slots = HashSet::new();
        let mut devices = HashSet::new();
        let mut links = HashSet::new();
        let hosts: HashMap<_, _> = sites.iter().map(|s| (s.id.as_str(), s)).collect();
        let label =
            |s: &str| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control);
        (self.subject.is_empty()
            || (self.subject.len() == 64 && self.subject.bytes().all(|b| b.is_ascii_hexdigit())))
            && self.host_pages <= 64
            && self.remote_pages <= 64
            && self.remote_rows <= 4096
            && self.remote_added <= self.remote_rows
            && self.remote_unreadable <= self.remote_rows
            && self.remote_named <= self.remote_rows
            && self.remote_mixed <= self.remote_rows
            && self.remote_single_missing <= self.remote_rows
            && self.vpn <= 4096
            && self.saved_links <= 128
            && self.links.len() <= 4096
            && self.saved_links == self.links.iter().filter(|l| l.saved).count()
            && self.links.iter().all(|l| {
                super::identity(&l.id)
                    && super::identity(&l.host)
                    && links.insert(&l.id)
                    && (1..=64).contains(&l.reference.len())
                    && l.reference
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                    && hosts
                        .get(l.id.as_str())
                        .is_none_or(|site| site.host == l.host && site.reference == l.reference)
            })
            && self.account <= 4096
            && self.managed <= 4096
            && self.account_rows.unwrap_or(0) <= 4096
            && self
                .unreadable
                .saturating_add(self.blocked)
                .saturating_add(self.other)
                <= self.account_rows.unwrap_or(0)
            && self.scopes.len() <= usize::from(SLOTS)
            && self.scopes.iter().all(|s| {
                s.slot < SLOTS
                    && slots.insert(s.slot)
                    && s.sites <= 4096
                    && s.switches <= 4096
                    && s.consoles <= s.sites
                    && s.skipped <= 8192
                    && s.network_hosts
                        .is_none_or(|n| n <= 1_000_000 && s.network == Some(true))
            })
            && self.switches.len() <= 4096
            && self.switches.iter().all(|d| {
                super::identity(&d.id)
                    && super::identity(&d.host)
                    && devices.insert((&d.host, &d.id))
                    && d.site
                        .as_ref()
                        .is_none_or(|id| hosts.get(id.as_str()).is_some_and(|s| s.host == d.host))
                    && d.address.is_none_or(|ip| ip.is_private())
                    && d.mac.as_deref().is_none_or(|mac| {
                        mac.len() == 12 && mac.bytes().all(|b| b.is_ascii_hexdigit()) && d.id == mac
                    })
                    && label(&d.console)
                    && label(&d.name)
                    && label(&d.model)
                    && d.version.as_deref().is_none_or(label)
            })
    }

    pub fn summary(&self) -> String {
        let source = |count: usize, issue: Option<Issue>| {
            issue.map_or_else(|| count.to_string(), |i| i.label().to_owned())
        };
        let mut counts = format!(
            "VPN directory {}  ·  Account directory {}",
            source(self.vpn, self.vpn_issue),
            if self.account == 0 {
                source(self.account, self.account_issue)
            } else {
                self.account.to_string()
            }
        );
        if !self.scopes.is_empty() {
            counts.push_str(&format!("  ·  Site Manager {}", self.managed));
        }
        counts
    }

    pub fn directory_status(&self) -> String {
        let status = |count: usize, issue: Option<Issue>| {
            issue.map_or_else(|| count.to_string(), |i| i.label().to_owned())
        };
        format!(
            "Account records {} · Remote consoles {} · {} additional",
            status(self.account_rows.unwrap_or(0), self.account_issue),
            status(self.remote_rows, self.remote_issue),
            self.remote_added
        )
    }

    pub fn offer_sync(&self, sites: &[Console]) -> bool {
        self.scopes.is_empty()
            && (self.switches.is_empty()
                || sites
                    .iter()
                    .filter(|s| !s.reference.is_empty())
                    .take(2)
                    .count()
                    < 2)
    }

    pub fn account_detail(&self) -> Option<String> {
        if self.account_issue.is_some() {
            return None;
        }
        let rows = self.account_rows?;
        if rows == 0 && self.scopes.is_empty() && self.remote_rows == 0 {
            return Some("UniFi returned no consoles in the account directory.".into());
        }
        let mut reasons = Vec::new();
        if self.unreadable > 0 {
            reasons.push(format!("{} unreadable", self.unreadable))
        }
        if self.blocked > 0 {
            reasons.push(format!("{} blocked", self.blocked))
        }
        if self.other > 0 {
            reasons.push(format!("{} without Network details", self.other))
        }
        (!reasons.is_empty()).then(|| {
            format!(
                "Account records received {rows}  ·  {}",
                reasons.join("  ·  ")
            )
        })
    }

    /// All text is constructed locally. Do not serialize the inventory,
    /// credential store identifier, network addresses or cloud error bodies.
    pub fn diagnostics(&self, sites: &[Console]) -> String {
        let unresolved = sites.iter().filter(|s| s.reference.is_empty()).count();
        let unmatched = self.switches.iter().filter(|d| d.site.is_none()).count();
        let mut lines = vec![
            format!("Waypoint {} · UniFi discovery", env!("CARGO_PKG_VERSION")),
            self.summary(),
            self.directory_status(),
            format!(
                "Account pages {} · Remote pages {} · Remote unreadable {}",
                self.host_pages, self.remote_pages, self.remote_unreadable
            ),
            format!(
                "Remote names {} · Network with other apps {} · Single site without path {}",
                self.remote_named, self.remote_mixed, self.remote_single_missing
            ),
            format!(
                "Sites {} · Unresolved {unresolved} · Devices {} · Unassigned {unmatched}",
                sites.len() - unresolved,
                self.switches.len()
            ),
        ];
        if let Some(n) = self.account_rows
            && self.account_issue.is_none()
        {
            lines.push(format!(
                "Account records {n} · Unreadable {} · Blocked {} · Other {}",
                self.unreadable, self.blocked, self.other
            ));
        }
        lines.push(format!(
            "Standalone candidates {} · Network links {} · Saved {} · Read error {}",
            sites.iter().filter(|s| s.can_match).count(),
            self.links.len(),
            self.saved_links,
            self.link_issue
        ));
        for (source, counts, issue) in [
            ("VPN", &self.vpn_lans, self.vpn_issue),
            ("Account", &self.account_lans, self.account_issue),
            ("Remote", &self.remote_lans, self.remote_issue),
        ] {
            if let Some(issue) = issue {
                lines.push(format!("{source} LAN entries · {}", issue.label()));
            } else {
                lines.push(counts.summary(source));
            }
        }
        let from_account = sites
            .iter()
            .filter(|s| s.account_networks && !s.routes.is_empty());
        let matched = from_account.clone().filter(|s| s.online).count();
        lines.push(format!(
            "Sites using account LANs {} · Matched to online VPN sites {matched}",
            from_account.count()
        ));
        let empty = sites
            .iter()
            .filter(|s| s.online && s.missing_networks && s.routes.is_empty())
            .count();
        let filtered = sites
            .iter()
            .filter(|s| s.online && !s.missing_networks && s.routes.is_empty())
            .count();
        lines.push(format!(
            "Online VPN sites without advertised LANs {empty} · No eligible LANs {filtered}"
        ));
        for scope in &self.scopes {
            let role = match scope.kind {
                Some(KeyKind::Organization) => "organization",
                Some(KeyKind::Personal) => "personal",
                None => "unknown",
            };
            let sites = scope.site_issue.map_or("ok", Issue::label);
            let devices = scope.device_issue.map_or("ok", Issue::label);
            let detail = if scope.partial {
                " · partial Network data"
            } else {
                ""
            };
            lines.push(format!(
                "Key {} ({role}) · Sites {} ({sites}) · Consoles {} · Skipped {} · Devices {} (device list {devices}) · {}{detail}",
                scope.slot + 1,
                scope.sites,
                scope.consoles,
                scope.skipped,
                scope.switches,
                scope.network_access()
            ));
        }
        if self.truncated {
            lines.push("Device limit reached".to_owned());
        }
        lines.join("\n")
    }

    pub fn notice(&self) -> Option<&'static str> {
        if self.truncated {
            Some("Showing the first 4,096 devices. Remove a key to narrow the list.")
        } else if self
            .scopes
            .iter()
            .any(|s| s.device_issue == Some(Issue::Denied))
        {
            Some(
                "UniFi denied the cloud device list for a key. Check the owner or super admin role. Switches from permitted Network reads still appear.",
            )
        } else if self
            .scopes
            .iter()
            .any(|s| s.device_issue.is_some() || s.site_issue.is_some())
        {
            Some(
                "A Site Manager read was incomplete. Open Sync Site Manager for details, then refresh.",
            )
        } else if self.scopes.iter().any(|s| s.skipped > 0) {
            Some(
                "Waypoint skipped some invalid site or device records. Copy counts shows how many.",
            )
        } else if self.scopes.iter().any(|s| s.partial) {
            Some(
                "Some consoles could not provide extra Network details. The available Site Manager inventory is shown.",
            )
        } else if self.switches.is_empty() && !self.scopes.is_empty() {
            Some(
                "UniFi returned no managed devices. Check which sites the key covers and whether you have device access.",
            )
        } else {
            None
        }
    }
}
