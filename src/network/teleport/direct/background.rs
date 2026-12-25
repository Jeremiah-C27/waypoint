//! Site inventory is separate from route approval. Imported suggestions
//! require an explicit selection. Disk switch labels cannot target SNMP.
use super::{
    Console,
    inventory::{Inventory, Switch},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Deserialize, Serialize)]
pub struct Network {
    pub name: String,
    pub subnet: Option<String>,
    pub vlan: Option<u16>,
}

impl Network {
    fn valid(&self) -> bool {
        self.name.len() <= 256
            && !self.name.chars().any(char::is_control)
            && (self.subnet.is_some() || self.vlan.is_some())
            && self.subnet.as_deref().is_none_or(super::valid_route)
            && self.vlan.is_none_or(|v| (1..=4094).contains(&v))
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Read {
    #[serde(rename = "read")]
    Complete,
    Absent,
    Missing,
    Unresolved,
    Denied,
    NoGrant,
    Unavailable,
    Limited,
    Queued,
    Expired,
}

impl Read {
    pub fn label(self) -> &'static str {
        match self {
            Self::Complete => "checked",
            Self::Absent => "not supplied by UniFi",
            Self::Missing => "site not returned · resync sites",
            Self::Unresolved => "site link needed",
            Self::Denied => "access denied · check the account or organization grant",
            Self::NoGrant => "Network read access missing for this key",
            Self::Unavailable => "read failed · retry scheduled",
            Self::Limited => "rate limited · retry scheduled",
            Self::Queued => "queued for another pass",
            Self::Expired => "session expired · sign in again",
        }
    }
    pub fn transient(self) -> bool {
        matches!(self, Self::Unavailable | Self::Limited | Self::Queued)
    }
}

/// The helper may send this only when one Site Manager key was the sole
/// source of the row's device read, whether that read succeeded or failed.
/// `read_at` is when that device read finished.
#[derive(Deserialize)]
pub struct Managed {
    pub org: String,
    pub read_at: u64,
}

#[derive(Deserialize)]
struct Row {
    id: String,
    host: String,
    reference: String,
    network_state: Read,
    device_state: Read,
    #[serde(default)]
    networks: Vec<Network>,
    managed: Option<Managed>,
}

#[derive(Deserialize)]
pub struct Snapshot {
    subject: String,
    rows: Vec<Row>,
    switches: Vec<Switch>,
    truncated: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Entry {
    host: String,
    reference: String,
    pub networks: Vec<Network>,
    pub devices: Vec<String>,
    #[serde(default)]
    imported: Vec<String>,
    #[serde(default)]
    imported_at: u64,
    pub networks_at: u64,
    pub devices_at: u64,
    #[serde(skip)]
    pub state: Option<(Read, Read)>,
    #[serde(skip)]
    pub managed: Option<Managed>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Entry {
    pub fn matches_site(&self, s: &Console) -> bool {
        self.host == s.host && self.reference == s.reference && !self.reference.is_empty()
    }
    fn valid(&self, s: &Console, at: u64) -> bool {
        self.matches_site(s)
            && self.networks.len() <= 512
            && self.networks.iter().all(Network::valid)
            && self.devices.len() <= 4096
            && self
                .devices
                .iter()
                .all(|d| d.len() <= 530 && !d.chars().any(char::is_control))
            && [self.networks_at, self.devices_at]
                .iter()
                .all(|&t| t == 0 || (t <= at && at - t < 86400))
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Disk {
    enabled: bool,
    subject: String,
    entries: HashMap<String, Entry>,
}

#[derive(Default)]
pub struct Cache {
    data: Disk,
    pub refreshing: bool,
    pub problem: Option<&'static str>,
    pub storage_error: bool,
    pub checked: Option<u64>,
}

fn candidate(s: &str) -> bool {
    super::valid_route(s) && !s.ends_with("/31") && !s.ends_with("/32")
}
impl Cache {
    pub fn clear_entries(&mut self) {
        self.data.entries.clear();
        self.save();
    }
    pub fn enabled(&self) -> bool {
        self.data.enabled
    }
    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.data.entries.get(id)
    }
    pub fn clear_managed(&mut self, id: &str) {
        if let Some(entry) = self.data.entries.get_mut(id) {
            entry.managed = None;
        }
    }
    pub fn suggestions(&self, site: &Console) -> (Vec<String>, bool) {
        if !site.manual() {
            return Default::default();
        }
        let Some(entry) = self.get(&site.id).filter(|e| e.valid(site, now())) else {
            return Default::default();
        };
        let mut rows = Vec::new();
        if matches!(entry.state, Some((Read::Complete, _))) && self.problem.is_none() {
            for n in &entry.networks {
                if n.name.trim().eq_ignore_ascii_case("teleport") {
                    continue;
                }
                if let Some(cidr) = &n.subnet
                    && candidate(cidr)
                    && !rows.contains(cidr)
                    && rows.len() < 128
                {
                    rows.push(cidr.clone());
                }
            }
        }
        if !rows.is_empty() {
            return (rows, false);
        }
        if entry.imported_at > 0
            && (entry.imported_at..entry.imported_at.saturating_add(86400)).contains(&now())
            && entry.imported.len() <= 128
            && entry.imported.iter().all(|r| candidate(r))
        {
            return (entry.imported.clone(), true);
        }
        Default::default()
    }
    pub fn remember_import(&mut self, site: &Console, rows: Vec<String>) {
        if !site.manual()
            || site.reference.is_empty()
            || rows.len() > 128
            || !rows.iter().all(|r| candidate(r))
        {
            return;
        }
        let e = self.data.entries.entry(site.id.clone()).or_default();
        e.host = site.host.clone();
        e.reference = site.reference.clone();
        e.imported_at = if rows.is_empty() { 0 } else { now() };
        e.imported = rows;
        self.save();
    }

    pub fn age(timestamp: u64) -> std::time::Duration {
        std::time::Duration::from_secs(now().saturating_sub(timestamp))
    }
    fn filename(subject: &str) -> Option<String> {
        (subject.len() == 64 && subject.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| format!("unifi-inventory-{subject}.json"))
    }
    pub fn open(&mut self, subject: &str, sites: &[Console]) {
        let Some(file) = Self::filename(subject) else {
            return;
        };
        match crate::config::load_inventory::<Disk>(&file) {
            Ok(d) if d.enabled && d.subject == subject => self.data = d,
            Err(_) => self.storage_error = true,
            _ => {}
        }
        self.data.subject = subject.to_owned();
        self.retain(sites);
    }
    pub fn invalidate_managed(&mut self) {
        for entry in self.data.entries.values_mut() {
            entry.managed = None;
        }
    }
    pub fn retain(&mut self, sites: &[Console]) {
        let before = self.data.entries.len();
        if before == 0 {
            return;
        }
        self.invalidate_managed();
        let current: HashMap<_, _> = sites.iter().map(|s| (&s.id, s)).collect();
        let at = now();
        self.data
            .entries
            .retain(|id, e| current.get(id).is_some_and(|s| e.valid(s, at)));
        if before != self.data.entries.len() {
            self.save();
        }
    }
    pub fn persist(&mut self, enabled: bool) {
        self.data.enabled = enabled;
        if enabled {
            self.save();
        } else if let Some(file) = Self::filename(&self.data.subject) {
            self.storage_error = crate::config::remove_inventory(&file).is_err();
        }
    }
    fn save(&mut self) {
        if self.data.enabled
            && let Some(file) = Self::filename(&self.data.subject)
        {
            self.storage_error = crate::config::save_json(&file, &self.data).is_err();
        }
    }
}

impl Inventory {
    pub fn update_snapshot(&mut self, mut snapshot: Snapshot, sites: &[Console]) -> bool {
        if snapshot.subject != self.subject
            || self.subject.is_empty()
            || snapshot.rows.len() != sites.len()
        {
            return false;
        }
        let current: HashMap<_, _> = sites.iter().map(|s| (&s.id, s)).collect();
        let mut seen = HashSet::new();
        for r in &snapshot.rows {
            if !seen.insert(&r.id)
                || current
                    .get(&r.id)
                    .is_none_or(|s| s.host != r.host || s.reference != r.reference)
                || r.networks.len() > 512
                || !r.networks.iter().all(Network::valid)
                || (r.reference.is_empty() && !r.networks.is_empty())
                || r.managed.as_ref().is_some_and(|m| !super::identity(&m.org))
            {
                return false;
            }
        }
        std::mem::swap(&mut self.switches, &mut snapshot.switches);
        if !self.valid(sites) {
            std::mem::swap(&mut self.switches, &mut snapshot.switches);
            return false;
        }
        // A directory pass started before Review may have no device details.
        // Preserve recent console replies only for the same site and account.
        let sparse: HashSet<_> = self
            .switches
            .iter()
            .filter(|d| d.address.is_none())
            .filter_map(|d| d.site.as_deref())
            .collect();
        let missing: HashSet<_> = snapshot
            .rows
            .iter()
            .filter(|r| {
                r.device_state == Read::Absent
                    || r.device_state.transient()
                    || (r.device_state == Read::Complete && sparse.contains(r.id.as_str()))
            })
            .map(|r| r.id.as_str())
            .collect();
        let mut recent = HashMap::<String, Vec<Switch>>::new();
        for d in snapshot.switches {
            if let Some(id) = d.site.as_ref()
                && missing.contains(id.as_str())
                && d.console_read.is_some_and(|t| t.elapsed().as_secs() < 300)
            {
                recent.entry(id.clone()).or_default().push(d);
            }
        }
        let mixed: HashSet<String> = recent.keys().cloned().collect();
        for (id, rows) in recent {
            self.use_console_devices(sites, &id, rows);
        }
        self.truncated = snapshot.truncated;
        let at = now();
        let mut devices: HashMap<&str, Vec<String>> = HashMap::new();
        for d in &self.switches {
            if let Some(id) = &d.site {
                devices
                    .entry(id)
                    .or_default()
                    .push(format!("{} · {}", d.name, d.model));
            }
        }
        for r in snapshot.rows {
            let entry = self.cache.data.entries.entry(r.id.clone()).or_default();
            let keep = entry.valid(current[&r.id], at);
            if !keep
                || matches!(
                    r.network_state,
                    Read::Denied | Read::Expired | Read::Missing | Read::Unresolved
                )
                || entry.imported_at > at
                || at.saturating_sub(entry.imported_at) >= 86400
            {
                entry.imported.clear();
                entry.imported_at = 0;
            }
            entry.host = r.host;
            entry.reference = r.reference;
            entry.state = Some((r.network_state, r.device_state));
            entry.managed = r.managed.filter(|_| !mixed.contains(&r.id));
            if !keep || !r.network_state.transient() || !r.networks.is_empty() {
                entry.networks = r.networks;
                entry.networks_at = at;
            }
            let names = devices.remove(r.id.as_str()).unwrap_or_default();
            if !keep || !r.device_state.transient() || !names.is_empty() {
                entry.devices = names;
                entry.devices_at = at;
            }
        }
        self.cache.checked = Some(at);
        self.cache.problem = None;
        self.cache.save();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn site() -> Console {
        serde_json::from_value(json!({"id":"gw","host":"gw","reference":"default","name":"HQ","routes":[],"online":false})).unwrap()
    }
    fn snapshot(state: &str) -> Snapshot {
        let mut s:Snapshot=serde_json::from_value(json!({"subject":"a".repeat(64),"truncated":false,"rows":[{"host":"gw","id":"gw","reference":"default","network_state":state,"device_state":state}],"switches":[]})).unwrap();
        if state == "read" {
            s.rows[0].networks.push(Network {
                name: "Guest".into(),
                vlan: Some(7),
                subnet: Some("10.0.7.0/24".into()),
            });
            s.switches.push(serde_json::from_value(json!({"host":"gw","site":"gw","id":"abc","name":"Edge","model":"USW","console":"HQ","address":"10.0.7.5","status":"online"})).unwrap());
        }
        s
    }
    #[test]
    fn console_devices_survive_a_directory_race_but_never_a_denial() {
        let sites = [site()];
        let mut inv = Inventory {
            subject: "a".repeat(64),
            ..Default::default()
        };
        let gateway = |id: &str| {
            serde_json::from_value(json!({"host":"gw","site":"gw","id":id,"kind":"gateway","name":"Gateway","model":"UDM","console":"HQ","status":"unknown"})).unwrap()
        };
        inv.switches.push(gateway("console-gateway"));
        assert!(!inv.use_console_devices(&sites, "different", vec![gateway("real")]));
        assert!(inv.use_console_devices(&sites, "gw", vec![gateway("real")]));
        assert_eq!(inv.switches.len(), 1);
        let mut partial = snapshot("absent");
        partial.switches.push(gateway("console-gateway"));
        assert!(inv.update_snapshot(partial, &sites));
        assert_eq!(inv.switches.len(), 1);
        assert_eq!(inv.switches[0].id, "real");
        assert!(inv.update_snapshot(snapshot("denied"), &sites));
        assert!(inv.switches.is_empty());
    }

    #[test]
    fn cache_is_site_scoped_and_never_becomes_a_live_target() {
        let sites = [site()];
        let mut inv = Inventory {
            subject: "a".repeat(64),
            ..Default::default()
        };
        assert!(inv.update_snapshot(snapshot("read"), &sites));
        assert_eq!(inv.switches.len(), 1);
        assert!(sites[0].routes.is_empty());
        let disk = serde_json::to_string(&inv.cache.data).unwrap();
        assert!(disk.contains("Edge") && !disk.contains("10.0.7.5"));
        let mut wrong = snapshot("read");
        wrong.subject = "b".repeat(64);
        assert!(!inv.update_snapshot(wrong, &sites));
        let mut wrong = snapshot("read");
        wrong.rows[0].reference = "west".into();
        assert!(!inv.update_snapshot(wrong, &sites));
        assert!(inv.update_snapshot(snapshot("limited"), &sites));
        assert!(inv.switches.is_empty());
        let cached = inv.cache.get("gw").unwrap();
        assert_eq!(cached.devices.len(), 1);
        assert_eq!(cached.networks.len(), 1);
        assert!(!cached.valid(&sites[0], now() + 86400));
        assert!(inv.update_snapshot(snapshot("denied"), &sites));
        let e = inv.cache.get("gw").unwrap();
        assert!(e.networks.is_empty() && e.devices.is_empty());
        inv.cache.retain(&[]);
        assert!(inv.cache.get("gw").is_none());
    }
    #[test]
    fn reject_wrong_vlan_or_network_and_clear_a_successful_empty_read() {
        let sites = [site()];
        let mut inv = Inventory {
            subject: "a".repeat(64),
            ..Default::default()
        };
        assert!(inv.update_snapshot(snapshot("read"), &sites));
        let mut bad = snapshot("read");
        bad.rows[0].networks[0].vlan = Some(4095);
        assert!(!inv.update_snapshot(bad, &sites));
        let mut bad = snapshot("read");
        bad.rows[0].networks[0].subnet = Some("0.0.0.0/0".into());
        assert!(!inv.update_snapshot(bad, &sites));
        let mut empty = snapshot("read");
        empty.rows[0].networks.clear();
        empty.switches.clear();
        assert!(inv.update_snapshot(empty, &sites));
        assert!(inv.cache.get("gw").unwrap().networks.is_empty());
        assert!(inv.switches.is_empty());
    }

    #[test]
    fn confirmed_subnets_survive_refresh_only_for_the_matching_manual_site() {
        let mut s = site();
        s.source = super::super::Source::Account;
        let mut inv = Inventory {
            subject: "a".repeat(64),
            ..Default::default()
        };
        let rows = vec![String::from("10.77.0.0/24")];
        inv.cache.remember_import(&s, rows.clone());
        assert!(inv.update_snapshot(snapshot("absent"), std::slice::from_ref(&s)));
        inv.cache.data =
            serde_json::from_slice(&serde_json::to_vec(&inv.cache.data).unwrap()).unwrap();
        assert_eq!(inv.cache.suggestions(&s), (rows.clone(), true));
        for change in ["host", "site", "id", "permission"] {
            let mut other = s.clone();
            match change {
                "host" => other.host.push('x'),
                "site" => other.reference.push('x'),
                "id" => other.id.push('x'),
                _ => other.account_networks = true,
            }
            assert!(inv.cache.suggestions(&other).0.is_empty());
        }
        inv.cache.data.entries.get_mut(&s.id).unwrap().imported_at = now() - 86400;
        assert!(inv.cache.suggestions(&s).0.is_empty());
        inv.cache.remember_import(&s, rows.clone());
        inv.cache.remember_import(&s, vec![]);
        assert!(inv.cache.suggestions(&s).0.is_empty());
        inv.cache.remember_import(&s, rows);
        assert!(inv.update_snapshot(snapshot("read"), std::slice::from_ref(&s)));
        assert_eq!(
            inv.cache.suggestions(&s),
            (vec!["10.0.7.0/24".to_owned()], false)
        );
        assert!(s.routes.is_empty());
        assert!(inv.update_snapshot(snapshot("denied"), std::slice::from_ref(&s)));
        assert!(inv.cache.suggestions(&s).0.is_empty());
    }
}
