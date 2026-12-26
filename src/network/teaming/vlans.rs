//! Reviewed 802.1Q changes. Read the complete list only when the VLAN panel
//! opens or a change is reviewed or made. Never identify a profile by its display name.
use super::*;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parent {
    pub name: String,
    pub profile: Option<String>,
    mac: Option<String>,
    pub bond: bool,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub parent: Parent,
    pub tag: u16,
    pub interface: String,
    pub address: Ipv4,
    pub activate: bool,
}

impl Spec {
    fn arguments(&self) -> Vec<String> {
        let mut args = strs(&[
            "connection",
            "add",
            "type",
            "vlan",
            "ifname",
            &self.interface,
            "con-name",
            &format!("Waypoint VLAN {} on {}", self.tag, self.parent.name),
            "dev",
            &self.parent.name,
            "id",
            &self.tag.to_string(),
            "connection.autoconnect",
            "no",
            "ipv6.method",
            "disabled",
        ]);
        args.extend(self.address.args());
        // Keep the parent connection in charge of routing and name resolution.
        args.extend(strs(&[
            "ipv4.never-default",
            "yes",
            "ipv4.ignore-auto-dns",
            "yes",
            "ipv4.ignore-auto-routes",
            "yes",
        ]));
        args
    }
}

type Fields = HashMap<String, String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub uuid: String,
    pub name: String,
    pub parent: String,
    pub tag: u16,
    pub interface: String,
    pub active: bool,
    pub route: bool,
    settings: Fields,
}

impl Profile {
    fn read(row: &ConnRow, fields: &Fields, defaults: &HashSet<String>) -> Result<Self, String> {
        let tag = field(fields, &["vlan.id"])
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|n| *n <= 4094)
            .ok_or("NetworkManager returned an invalid VLAN ID.")?;
        let interface = field(fields, &["connection.interface-name"])
            .or(row.device.as_deref())
            .unwrap_or_default()
            .to_string();
        Ok(Self {
            uuid: row.uuid.clone(),
            name: row.name.clone(),
            parent: field(fields, &["vlan.parent"]).unwrap_or_default().into(),
            tag,
            route: row.active && defaults.contains(row.device.as_ref().unwrap_or(&interface)),
            interface,
            active: row.active,
            settings: fields.clone(),
        })
    }

    pub fn ipv4(&self) -> &str {
        field(&self.settings, &["ipv4.addresses", "ipv4.method"]).unwrap_or("Unknown")
    }

    pub fn protocol(&self) -> &str {
        field(&self.settings, &["vlan.protocol"]).unwrap_or("802.1Q")
    }

    fn managed(&self) -> bool {
        !self.parent.is_empty()
            && self.tag > 0
            && valid_ifname(&self.interface)
            && field(
                &self.settings,
                &["connection.master", "connection.controller"],
            )
            .is_none()
            && self.protocol().eq_ignore_ascii_case("802.1q")
    }
}

#[derive(Default)]
pub struct Inventory {
    pub parents: Vec<Parent>,
    pub profiles: Vec<Profile>,
    taken: HashSet<String>,
    aliases: HashMap<String, String>,
}

impl Inventory {
    fn new(s: &Snapshot) -> Self {
        let mut parents = Vec::new();
        let mut aliases = HashMap::new();
        for team in &s.teams {
            let Some(uuid) = team.uuid.as_ref().filter(|_| valid_ifname(&team.interface)) else {
                continue;
            };
            aliases.insert(uuid.clone(), team.interface.clone());
            if team.active {
                parents.push(Parent {
                    name: team.interface.clone(),
                    profile: Some(uuid.clone()),
                    mac: None,
                    bond: true,
                    active: true,
                });
            }
        }
        for nic in s.free() {
            parents.push(Parent {
                name: nic.device.clone(),
                profile: nic.profile.clone(),
                mac: nic.sys.mac.clone(),
                bond: false,
                active: nic.profile.is_some(),
            });
        }
        for standalone in &s.standalone {
            if let Some(name) = &standalone.interface {
                aliases.insert(standalone.uuid.clone(), name.clone());
            }
        }
        Self {
            parents,
            taken: s.taken.clone(),
            aliases,
            ..Self::default()
        }
    }

    pub fn parent_name<'a>(&'a self, p: &'a Profile) -> &'a str {
        self.parents
            .iter()
            .find(|n| n.profile.as_deref() == Some(p.parent.as_str()))
            .map(|n| n.name.as_str())
            .or_else(|| self.aliases.get(&p.parent).map(String::as_str))
            .unwrap_or(&p.parent)
    }

    pub fn operable(&self, p: &Profile) -> bool {
        p.managed()
            && !self.profiles.iter().any(|other| {
                p.parent == other.uuid
                    || p.parent == other.interface
                    || other.parent == p.uuid
                    || other.parent == p.interface
            })
    }

    pub(super) fn dependents(&self, team: &Team) -> Vec<Profile> {
        let mut parents = HashSet::from([team.key(), team.interface.as_str()]);
        let mut found = Vec::new();
        // Stacked VLANs can in turn refer to a parent VLAN by either UUID or interface.
        // Keep UUIDs exact, since multiple saved bonds can share one interface name.
        loop {
            let count = found.len();
            for p in &self.profiles {
                if !p.parent.is_empty()
                    && (team.active || !p.active)
                    && parents.contains(p.parent.as_str())
                    && parents.insert(p.uuid.as_str())
                {
                    parents.insert(p.interface.as_str());
                    found.push(p.clone());
                }
            }
            if count == found.len() {
                return found;
            }
        }
    }

    pub(super) fn check_parent(&self, key: &str) -> Result<(), String> {
        let name = self.aliases.get(key).map_or(key, String::as_str);
        if let Some(p) = self.profiles.iter().find(|p| {
            if !valid_uuid(key) {
                return self.parent_name(p) == name;
            }
            p.parent == key
                || (p.parent == name
                    && (!p.active
                        || self
                            .parents
                            .iter()
                            .any(|n| n.profile.as_deref() == Some(key))))
        }) {
            return Err(format!(
                "{name} has a saved VLAN {} profile. Move or remove that VLAN before reassigning its parent.",
                p.tag
            ));
        }
        Ok(())
    }

    pub fn can_start(&self, p: &Profile) -> bool {
        self.operable(p)
            && !p.active
            && !self.taken.contains(&p.interface)
            && self.parents.iter().any(|n| {
                n.active && (n.name == p.parent || n.profile.as_deref() == Some(p.parent.as_str()))
            })
    }

    fn available(&self, name: &str) -> bool {
        valid_ifname(name)
            && !self.taken.contains(name)
            && !self.profiles.iter().any(|p| p.interface == name)
    }

    pub fn suggest(&self, parent: &Parent, tag: u16) -> String {
        let conventional = format!("{}.{tag}", parent.name);
        if self.available(&conventional) {
            return conventional;
        }
        (0..)
            .map(|i| format!("wpv{tag}-{i}"))
            .find(|n| self.available(n))
            .unwrap_or_default()
    }

    pub fn validate(&self, spec: &Spec) -> Result<(), String> {
        if !(1..=4094).contains(&spec.tag) {
            return Err("Enter a VLAN ID from 1 through 4094.".into());
        }
        let parent = &spec.parent;
        if !valid_ifname(&parent.name)
            || !self.parents.contains(parent)
            || self
                .parents
                .iter()
                .filter(|n| n.name == parent.name)
                .count()
                != 1
        {
            return Err("The parent interface changed. Refresh and choose it again.".into());
        }
        if spec.activate && !parent.active {
            return Err("Connect the parent interface before activating a VLAN.".into());
        }
        if self
            .profiles
            .iter()
            .any(|p| p.tag == spec.tag && self.parent_name(p) == parent.name)
        {
            return Err("This parent already has a profile for that VLAN.".into());
        }
        if !self.available(&spec.interface) {
            return Err("This interface name is already in use or invalid.".into());
        }
        match &spec.address {
            Ipv4::Manual {
                addresses,
                gateway: None,
                dns,
            } if addresses.len() == 1 && dns.is_empty() => spec.address.validate(),
            Ipv4::Auto | Ipv4::Disabled => Ok(()),
            _ => Err("Use DHCP, one local IPv4 address, or link only.".into()),
        }
    }

    fn matches(&self, p: &Profile) -> bool {
        let mut found = self.profiles.iter().filter(|row| row.uuid == p.uuid);
        valid_uuid(&p.uuid) && found.next() == Some(p) && found.next().is_none()
    }
}

fn parse_settings(output: &str) -> Result<HashMap<String, Fields>, String> {
    let mut result = HashMap::new();
    let mut current: Option<&mut Fields> = None;
    let bad = "Incomplete VLAN settings. Refresh before making changes.";
    for line in output.lines().filter(|l| !l.is_empty()) {
        let parts = split_escaped(line);
        if parts.len() < 2 {
            return Err(bad.into());
        }
        let key = &parts[0];
        let value = parts[1..].join(":");
        if key == "connection.uuid" {
            if !valid_uuid(&value) || result.contains_key(&value) {
                return Err(bad.into());
            }
            current = Some(result.entry(value).or_default());
        } else {
            let row = current.as_mut().ok_or(bad)?;
            if row.insert(key.to_string(), value).is_some() {
                return Err(bad.into());
            }
        }
    }
    Ok(result)
}

pub fn load() -> Result<Inventory, String> {
    let raw = raw_snapshot().map_err(|e| e.message())?;
    from_raw(&raw, &assemble(&raw))
}

pub(super) fn from_raw(raw: &Raw, snap: &Snapshot) -> Result<Inventory, String> {
    let mut result = Inventory::new(snap);
    let rows: Vec<_> = raw
        .connections
        .iter()
        .filter(|c| c.kind == "vlan")
        .collect();
    for batch in rows.chunks(32) {
        let mut args = vec![
            "-t",
            "-e",
            "yes",
            "-f",
            "connection.uuid,connection.interface-name,connection.autoconnect,connection.master,vlan,ipv4,ipv6",
            "connection",
            "show",
        ];
        for row in batch {
            args.extend(["uuid", &row.uuid]);
        }
        let details = parse_settings(&nmcli(&args).map_err(|e| e.message())?)?;
        for row in batch {
            let fields = details
                .get(&row.uuid)
                .ok_or("A VLAN profile disappeared. Refresh to try again.")?;
            result
                .profiles
                .push(Profile::read(row, fields, &raw.default_devices)?);
        }
    }
    result
        .profiles
        .sort_by(|a, b| (&a.parent, a.tag, &a.name).cmp(&(&b.parent, b.tag, &b.name)));
    Ok(result)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Add(Spec),
    Start(Profile),
    Stop(Profile),
    Remove(Profile),
}

impl Change {
    pub fn apply(&self) -> Outcome {
        match self.commit() {
            Ok(message) => Outcome::Done(message),
            Err(message) => Outcome::Failed(message),
        }
    }

    fn commit(&self) -> Result<String, String> {
        let before = load()?;
        let (uuid, expected, message) = match self {
            Change::Add(spec) => {
                before.validate(spec)?;
                let out = nm_owned(&spec.arguments())?;
                let uuid = parse_added(&out).ok_or(
                    "NetworkManager did not identify the new profile. Refresh before trying again.",
                )?;
                let saved = load()
                    .map_err(|e| format!("VLAN saved. Could not check the new profile. {e}"))?;
                let profile = saved
                    .profiles
                    .iter()
                    .find(|p| {
                        p.uuid == uuid
                            && p.tag == spec.tag
                            && p.interface == spec.interface
                            && p.parent == spec.parent.name
                            && p.managed()
                    })
                    .ok_or("VLAN saved. Refresh to check its settings before activating it.")?;
                if !spec.activate {
                    return Ok(format!("Saved {}.", profile.name));
                }
                if !saved.parents.contains(&spec.parent) || !saved.can_start(profile) {
                    return Err(
                        "VLAN saved. Check the parent and activate the VLAN separately.".into(),
                    );
                }
                up(&uuid).map_err(|e| format!("VLAN saved. Activation was not confirmed. {e}"))?;
                (uuid, Some(true), format!("Activated {}.", profile.name))
            }
            Self::Start(p) | Self::Stop(p) | Self::Remove(p) => {
                if !before.operable(p) || !before.matches(p) {
                    return Err(
                        "The selected VLAN profile changed. Refresh and review it again.".into(),
                    );
                }
                let (state, label) = match self {
                    Self::Start(_) if before.can_start(p) => {
                        up(&p.uuid)?;
                        (Some(true), "Activated")
                    }
                    Self::Stop(_) if p.active => {
                        nmcli(&["-w", "15", "connection", "down", "uuid", &p.uuid])
                            .map_err(|e| e.message())?;
                        (Some(false), "Stopped")
                    }
                    Self::Remove(_) => {
                        delete(&p.uuid)?;
                        (None, "Removed")
                    }
                    _ => return Err("Check the current VLAN and its parent, then refresh.".into()),
                };
                (p.uuid.clone(), state, format!("{label} {}.", p.name))
            }
        };
        let after = load().map_err(|e| format!("Could not confirm the VLAN change. {e}"))?;
        if after
            .profiles
            .iter()
            .find(|p| p.uuid == uuid)
            .map(|p| p.active)
            == expected
        {
            Ok(message)
        } else {
            Err(
                "NetworkManager did not confirm the VLAN change. Refresh before trying again."
                    .into(),
            )
        }
    }
}
