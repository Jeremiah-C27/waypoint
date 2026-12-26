//! Local Windows team inventory and explicit, reviewed LBFO operations.
//! Windows edition is descriptive. A configured provider can be present on a
//! workstation and a server can have missing tools or insufficient privileges.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Lbfo,
    Set,
    Switch,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Ready,
    Missing,
    Denied,
    Error,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Registered,
    Missing,
    Partial,
    #[default]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Ethernet {
    pub name: String,
    pub id: String,
    pub model: String,
    pub up: Option<bool>,
    pub speed: Option<u32>,
    #[serde(default)]
    pub vlan: Option<u16>,
    pub claimed: bool,
    pub primary: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Member {
    pub name: String,
    pub id: String,
    pub up: Option<bool>,
    pub speed: Option<u32>,
    pub role: String,
    pub status: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Team {
    pub name: String,
    pub kind: Kind,
    pub mode: String,
    pub balance: String,
    pub status: String,
    pub primary: bool,
    pub members: Vec<Member>,
    #[serde(default)]
    pub interfaces: Option<Vec<TeamNic>>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct TeamNic {
    pub name: String,
    pub id: String,
    pub vlan: u16,
    pub protected: bool,
    pub route: bool,
}

impl Team {
    pub fn active_members(&self) -> impl Iterator<Item = &Member> {
        let online =
            self.kind == Kind::Lbfo && matches!(self.status.as_str(), "Up" | "Degraded" | "OK");
        self.members.iter().filter(move |m| {
            online
                && !m.id.is_empty()
                && m.up == Some(true)
                && matches!(m.role.as_str(), "Active" | "Standby")
                && m.status == "Active"
        })
    }

    pub fn active_speed(&self) -> Option<u32> {
        self.active_members()
            .try_fold(0_u32, |total, m| total.checked_add(m.speed?))
            .filter(|n| *n > 0)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Inventory {
    pub os: String,
    pub admin: bool,
    pub create: bool,
    pub edit: bool,
    pub remove: bool,
    #[serde(default)]
    pub set_vlan: bool,
    #[serde(default)]
    pub add_member: bool,
    #[serde(default)]
    pub detach_member: bool,
    #[serde(default)]
    pub set_role: bool,
    #[serde(default)]
    pub add_vlan: bool,
    #[serde(default)]
    pub detach_vlan: bool,
    pub lbfo: Access,
    pub hyperv: Access,
    pub switch: Access,
    pub ethernet: Option<Vec<Ethernet>>,
    pub teams: Vec<Team>,
    #[serde(default)]
    pub provider: Provider,
    #[serde(default)]
    pub driver: String,
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub bindings: Option<u32>,
    #[serde(default)]
    pub route_known: bool,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    #[serde(rename = "SwitchIndependent")]
    Independent,
    #[serde(rename = "LACP")]
    Lacp,
    Static,
}
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Balance {
    #[default]
    Dynamic,
    TransportPorts,
    IPAddresses,
    MacAddresses,
    HyperVPort,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Action {
    Create,
    Edit,
    Remove,
    Add,
    Detach { id: String },
    Activate { id: String },
    Standby { id: String },
    AddVlan { vlan: u16 },
    DetachVlan { vlan: u16 },
    Tag { vlan: u16 },
    Untag,
}

#[derive(Serialize, Clone, Debug)]
pub struct Change {
    #[serde(flatten)]
    pub action: Action,
    pub name: String,
    pub mode: Mode,
    pub balance: Balance,
    pub members: Vec<Ethernet>,
    pub previous: Option<Team>,
}

impl Change {
    pub fn new(name: &str, mode: Mode, balance: Balance, members: Vec<Ethernet>) -> Self {
        Self {
            action: Action::Create,
            name: name.into(),
            mode,
            balance,
            members,
            previous: None,
        }
    }

    pub fn edit(team: &Team, mode: Mode, balance: Balance) -> Self {
        Self {
            action: Action::Edit,
            name: team.name.clone(),
            mode,
            balance,
            members: vec![],
            previous: Some(team.clone()),
        }
    }

    pub fn remove(team: &Team) -> Self {
        Self::on(team, Action::Remove)
    }

    pub fn on(team: &Team, action: Action) -> Self {
        Self {
            action,
            ..Self::edit(team, Mode::default(), Balance::default())
        }
    }

    pub fn add(team: &Team, member: &Ethernet) -> Self {
        Self {
            members: vec![member.clone()],
            ..Self::on(team, Action::Add)
        }
    }

    pub fn adapter(nic: &Ethernet, action: Action) -> Self {
        Self {
            action,
            ..Self::new(
                &nic.name,
                Mode::default(),
                Balance::default(),
                vec![nic.clone()],
            )
        }
    }

    pub fn affects_route(&self) -> bool {
        self.members.iter().any(|m| m.primary)
            || self
                .previous
                .as_ref()
                .is_some_and(|t| t.primary || t.interfaces.iter().flatten().any(|nic| nic.route))
    }
}

fn literal(name: &str) -> bool {
    !name.trim().is_empty()
        && name.trim() == name
        && name.chars().count() <= 128
        && !name.contains(['*', '?', '[', ']', '`'])
        && !name.chars().any(char::is_control)
}

impl Inventory {
    pub fn validate(&self, change: &Change) -> Result<(), &'static str> {
        let adapter = matches!(change.action, Action::Tag { .. } | Action::Untag);
        if !adapter && self.lbfo != Access::Ready {
            return Err(
                "Windows could not read LBFO. Refresh and check the provider and permissions.",
            );
        }
        if !self.admin {
            return Err("Run Waypoint as administrator to apply network changes.");
        }
        if !literal(&change.name) {
            return Err(
                "Use a team name of 1–128 characters without wildcards or surrounding spaces.",
            );
        }
        let stale =
            "The selected team or adapters changed. Refresh and review the selection again.";
        let unavailable = "The requested LBFO command is unavailable.";
        if change.action != Action::Create && !adapter {
            let old = change.previous.as_ref().ok_or(stale)?;
            if old.kind != Kind::Lbfo
                || old.name != change.name
                || old.members.is_empty()
                || self
                    .teams
                    .iter()
                    .filter(|t| t.kind == Kind::Lbfo && t.name.eq_ignore_ascii_case(&old.name))
                    .count()
                    != 1
                || !self.teams.contains(old)
            {
                return Err(stale);
            }
        }
        match &change.action {
            Action::Tag { .. } | Action::Untag => {
                if !self.set_vlan
                    || !matches!(self.lbfo, Access::Ready | Access::Missing)
                    || !matches!(self.switch, Access::Ready | Access::Missing)
                {
                    return Err(
                        "Refresh to check the adapter, teaming status and Set-NetAdapter support.",
                    );
                }
                let [nic] = change.members.as_slice() else {
                    return Err(stale);
                };
                if nic.name != change.name || change.previous.is_some() {
                    return Err(stale);
                }
                self.check_members(&change.members, None)?;
                let old = nic
                    .vlan
                    .filter(|v| *v <= 4094)
                    .ok_or("This driver did not report a VLAN ID.")?;
                let tag = match change.action {
                    Action::Tag { vlan } if (1..=4094).contains(&vlan) => vlan,
                    Action::Untag => 0,
                    _ => return Err("Enter a VLAN ID from 1 through 4094."),
                };
                if old == tag {
                    return Err("This setting is already applied.");
                }
            }
            Action::Create => {
                if self.provider == Provider::Missing {
                    return Err(
                        "Install the LBFO provider on this computer before creating a team.",
                    );
                }
                if !self.create {
                    return Err("The New-NetLbfoTeam command is unavailable.");
                }
                if change.members.is_empty() || change.members.len() > 32 {
                    return Err("Select 1–32 Ethernet adapters. Use at least two for failover.");
                }
                if self
                    .teams
                    .iter()
                    .any(|t| t.name.eq_ignore_ascii_case(&change.name))
                {
                    return Err("A team with this name already exists.");
                }
                self.check_members(&change.members, None)?;
            }
            Action::Edit if !self.edit => return Err(unavailable),
            Action::Remove if !self.remove => return Err(unavailable),
            Action::Edit | Action::Remove => {}
            Action::Add => {
                let team = change.previous.as_ref().ok_or(stale)?;
                if !self.add_member {
                    return Err(unavailable);
                }
                if team.members.len() >= 32 || change.members.len() != 1 {
                    return Err("Choose one available adapter. LBFO accepts up to 32 members.");
                }
                self.check_members(&change.members, Some(team))?;
            }
            Action::Detach { id } | Action::Activate { id } | Action::Standby { id } => {
                let team = change.previous.as_ref().ok_or(stale)?;
                let mut selected = team
                    .members
                    .iter()
                    .filter(|m| !id.is_empty() && &m.id == id);
                let member = selected.next().ok_or(stale)?;
                if selected.next().is_some() || !literal(&member.name) {
                    return Err(stale);
                }
                // A promoted standby carries traffic now but may revert after a change.
                if !matches!(change.action, Action::Activate { .. })
                    && !team
                        .active_members()
                        .any(|m| m.role == "Active" && !m.id.eq_ignore_ascii_case(id))
                {
                    return Err(
                        "No other connected, operationally active adapter would remain. Restore another link first to avoid losing remote access.",
                    );
                }
                match &change.action {
                    Action::Detach { .. } if !self.detach_member => return Err(unavailable),
                    Action::Detach { .. } => {}
                    _ if !self.set_role => return Err(unavailable),
                    Action::Standby { .. }
                        if member.role != "Active"
                            || team.members.iter().any(|m| m.role == "Standby") =>
                    {
                        return Err("Keep an active adapter and at most one standby adapter.");
                    }
                    Action::Activate { .. } if member.role != "Standby" => return Err(stale),
                    _ => {}
                }
            }
            Action::AddVlan { vlan } | Action::DetachVlan { vlan } => {
                let rows = change
                    .previous
                    .as_ref()
                    .and_then(|t| t.interfaces.as_deref())
                    .filter(|n| !n.is_empty())
                    .ok_or("Refresh to read the team's network interfaces.")?;
                if !(1..=4094).contains(vlan) {
                    return Err("Enter a tagged VLAN from 1 through 4094.");
                }
                let mut found = rows.iter().filter(|item| item.vlan == *vlan);
                if matches!(change.action, Action::AddVlan { .. }) {
                    if !self.add_vlan {
                        return Err(unavailable);
                    }
                    if found.next().is_some() {
                        return Err("This VLAN is already on the team.");
                    }
                } else {
                    if !self.detach_vlan {
                        return Err(unavailable);
                    }
                    let nic = found.next().ok_or(stale)?;
                    if found.next().is_some()
                        || nic.protected
                        || nic.id.is_empty()
                        || rows.len() < 2
                    {
                        return Err(
                            "Keep the primary and default team interfaces. Only uniquely identified tagged interfaces can be removed.",
                        );
                    }
                }
            }
        }
        Ok(())
    }

    fn check_members(&self, members: &[Ethernet], team: Option<&Team>) -> Result<(), &'static str> {
        let stale = "The team or adapters changed. Refresh and review the selection again.";
        let rows = self
            .ethernet
            .as_deref()
            .ok_or("Windows could not read physical Ethernet adapters.")?;
        let mut speed = team.and_then(|t| {
            t.members
                .iter()
                .filter(|m| m.up == Some(true))
                .find_map(|m| m.speed)
        });
        let mut selected = std::collections::HashSet::new();
        for member in members {
            let mut candidates = rows
                .iter()
                .filter(|row| row.id.eq_ignore_ascii_case(&member.id));
            let current = candidates.next().ok_or(stale)?;
            if candidates.next().is_some()
                || member.id.is_empty()
                || !literal(&member.name)
                || !selected.insert(member.id.to_ascii_lowercase())
                || member.claimed
                || current.claimed
                || current.name != member.name
                || current.primary != member.primary
                || current.vlan != member.vlan
                || self.teams.iter().flat_map(|t| &t.members).any(|m| {
                    m.id.eq_ignore_ascii_case(&member.id)
                        || m.name.eq_ignore_ascii_case(&member.name)
                })
            {
                return Err(stale);
            }
            if current.up == Some(true)
                && let Some(rate) = current.speed
            {
                if speed.is_some_and(|s| s != rate) {
                    return Err("Choose adapters with matching link speeds for LBFO.");
                }
                speed = Some(rate);
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
pub fn inventory() -> Result<Inventory, String> {
    execute(None)
}

#[cfg(windows)]
pub fn execute(change: Option<&Change>) -> Result<Inventory, String> {
    #[derive(Deserialize)]
    struct Response {
        inventory: Option<Inventory>,
        error: Option<String>,
    }
    let unavailable = if change.is_some() {
        "Windows did not confirm the change. Refresh before trying again."
    } else {
        "Unable to read Windows teaming. Check that Windows PowerShell and the networking tools are available."
    };
    let bytes = super::desktop_helper(
        include_str!("windows_teaming.ps1"),
        &serde_json::json!({"change":change}),
        if change.is_some() { 90 } else { 30 },
    )
    .map_err(|_| unavailable)?;
    let response: Response = serde_json::from_slice(&bytes).map_err(|_| unavailable)?;
    if let Some(e) = response.error {
        return Err(e.chars().filter(|c| !c.is_control()).take(400).collect());
    }
    response.inventory.ok_or_else(|| unavailable.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc() -> Inventory {
        serde_json::from_str(r#"{
            "os":"Microsoft Windows 11 Pro","admin":true,"create":true,"edit":true,"remove":true,
            "lbfo":"ready","hyperv":"denied","switch":"ready","teams":[],
            "ethernet":[
              {"name":"Ethernet 1","id":"before","model":"USB GbE","up":true,"speed":1000,"claimed":false,"primary":true},
              {"name":"Ethernet 2","id":"two","model":"USB GbE","up":false,"speed":10000,"claimed":false,"primary":false}
            ]
        }"#).unwrap()
    }

    #[test]
    fn standalone_tag_needs_a_known_free_adapter_and_an_explicit_clear() {
        let mut state = pc();
        state.set_vlan = true;
        state.lbfo = Access::Missing;
        state.provider = Provider::Missing;
        let nic = &mut state.ethernet.as_mut().unwrap()[0];
        nic.vlan = Some(0);
        let original = nic.clone();
        let request = Change::adapter(&original, Action::Tag { vlan: 300 });
        assert!(state.validate(&request).is_ok());
        assert!(request.affects_route());
        for vlan in [0, 4095] {
            assert!(
                state
                    .validate(&Change::adapter(&original, Action::Tag { vlan }))
                    .is_err()
            );
        }
        assert!(
            state
                .validate(&Change::adapter(&original, Action::Untag))
                .is_err()
        );
        state.ethernet.as_mut().unwrap()[0].vlan = Some(300);
        assert!(state.validate(&request).is_err());
        let current = &state.ethernet.as_ref().unwrap()[0];
        let clear = Change::adapter(current, Action::Untag);
        assert!(state.validate(&clear).is_ok());
        assert!(
            state
                .validate(&Change::adapter(current, Action::Tag { vlan: 300 }))
                .is_err()
        );
        state.ethernet.as_mut().unwrap()[0].claimed = true;
        assert!(state.validate(&clear).is_err());
        state.ethernet.as_mut().unwrap()[0].vlan = None;
        assert!(state.validate(&clear).is_err());
    }

    #[test]
    fn windows_11_lbfo_uses_actual_providers_and_ethernet_not_edition() {
        let mut inv = pc();
        let requested = Change::new(
            "Desk",
            Mode::Independent,
            Balance::Dynamic,
            inv.ethernet.clone().unwrap(),
        );
        assert_eq!(inv.validate(&requested), Ok(()));
        assert!(requested.affects_route());
        inv.admin = false;
        assert!(inv.validate(&requested).is_err());
        inv.admin = true;
        inv.hyperv = Access::Ready;
        inv.lbfo = Access::Denied;
        assert!(inv.validate(&requested).is_err());
        inv.lbfo = Access::Ready;
        inv.create = false;
        assert!(inv.validate(&requested).is_err());
    }

    #[test]
    fn replaced_duplicate_claimed_and_renamed_members_and_wildcards_are_rejected() {
        let mut inv = pc();
        let mut change = Change::new(
            "Desk",
            Mode::Lacp,
            Balance::Dynamic,
            inv.ethernet.clone().unwrap(),
        );
        assert!(inv.validate(&change).is_ok());
        for name in ["", "hi?", "My*", "group[1]", "data\n", "x`*"] {
            change.name = name.into();
            assert!(inv.validate(&change).is_err(), "{name}");
        }
        change.name = "Desk".into();
        let rows = inv.ethernet.as_mut().unwrap();
        rows[0].id = "replaced".into();
        assert!(inv.validate(&change).is_err());
        inv = pc();
        inv.ethernet.as_mut().unwrap()[1].claimed = true;
        assert!(inv.validate(&change).is_err());
        let mut inv = pc();
        inv.ethernet.as_mut().unwrap()[1].up = Some(true);
        assert!(inv.validate(&change).is_err());
        change.members[1] = change.members[0].clone();
        assert!(pc().validate(&change).is_err());
    }

    #[test]
    fn down_team_and_standby_or_offline_members_never_inflate_capacity() {
        let mut team:Team=serde_json::from_str(r#"{
            "name":"Team 1","kind":"lbfo","mode":"LACP","balance":"Dynamic","status":"Down",
            "primary":false,"members":[
               {"name":"Ethernet","id":"a","up":true,"speed":10000,"role":"Active","status":"Active"},
               {"name":"Ethernet 2","id":"b","up":false,"speed":10000,"role":"Active","status":"Failed"},
               {"name":"Backup","id":"c","up":true,"speed":10000,"role":"Standby","status":"Standby"}
            ]}"#).unwrap();
        assert_eq!(team.active_speed(), None);
        team.status = "Degraded".into();
        assert_eq!(team.active_speed(), Some(10_000));
        team.members[0].up = None;
        assert_eq!(team.active_speed(), None);
    }

    #[test]
    fn promoted_standby_reports_traffic_but_cannot_authorize_a_detach_or_role_change() {
        let mut inv = pc();
        inv.detach_member = true;
        inv.set_role = true;
        let team: Team = serde_json::from_str(r#"{
            "name":"Lab","kind":"lbfo","mode":"LACP","balance":"Dynamic","status":"Degraded",
            "primary":true,"members":[
                {"name":"Ethernet 1","id":"a","up":false,"speed":1000,"role":"Active","status":"Failed"},
                {"name":"Backup","id":"b","up":true,"speed":2500,"role":"Standby","status":"Active"}
            ]}"#).unwrap();
        assert_eq!(team.active_speed(), Some(2500));
        assert_eq!(team.active_members().next().unwrap().name, "Backup");
        inv.teams = vec![team.clone()];
        for action in [
            Action::Detach { id: "a".into() },
            Action::Standby { id: "a".into() },
        ] {
            assert!(
                inv.validate(&Change::on(&team, action))
                    .unwrap_err()
                    .contains("remote access")
            );
        }
    }

    #[test]
    fn detach_and_standby_require_another_operational_link_even_on_degraded_lbfo() {
        let mut inv = pc();
        inv.detach_member = true;
        inv.set_role = true;
        let mut team: Team = serde_json::from_str(r#"{
            "name":"Lab","kind":"lbfo","mode":"LACP","balance":"Dynamic","status":"Degraded",
            "primary":true,"members":[
                {"name":"Ethernet 1","id":"a","up":true,"speed":1000,"role":"Active","status":"Active"},
                {"name":"Ethernet 2","id":"b","up":true,"speed":1000,"role":"Active","status":"Active"}
            ]}"#).unwrap();
        for action in [
            Action::Detach { id: "a".into() },
            Action::Standby { id: "a".into() },
        ] {
            team.members[1].up = Some(true);
            team.members[1].status = "Active".into();
            inv.teams = vec![team.clone()];
            let reviewed = Change::on(&team, action.clone());
            assert_eq!(inv.validate(&reviewed), Ok(()));
            for (up, status) in [
                (Some(false), "Active"),
                (None, "Active"),
                (Some(true), "Failed"),
                (Some(true), ""),
            ] {
                team.members[1].up = up;
                team.members[1].status = status.into();
                inv.teams = vec![team.clone()];
                assert!(inv.validate(&reviewed).is_err());
                let unsafe_change = Change::on(&team, action.clone());
                assert!(
                    inv.validate(&unsafe_change)
                        .unwrap_err()
                        .contains("remote access")
                );
                assert!(
                    inv.validate(&Change::on(&team, Action::Detach { id: "b".into() }))
                        .is_ok()
                );
            }
        }
    }

    #[test]
    fn additions_and_removals_protect_the_primary_and_validate_member_identity() {
        let mut inv = pc();
        inv.add_member = true;
        inv.detach_member = true;
        inv.set_role = true;
        inv.add_vlan = true;
        inv.detach_vlan = true;
        let mut t:Team=serde_json::from_str(r#"{
            "name":"Team 1","kind":"lbfo","mode":"SwitchIndependent","balance":"Dynamic","status":"Up",
            "primary":true,"members":[
            {"name":"Ethernet 1","id":"before","up":true,"speed":1000,"role":"Active","status":"Active"},
            {"name":"Ethernet 2","id":"two","up":false,"speed":null,"role":"Active","status":"Failed"}],
            "interfaces":[
            {"name":"Team 1","id":"base","vlan":0,"protected":true,"route":true},
            {"name":"Management","id":"main","vlan":30,"protected":true,"route":false},
            {"name":"Voice","id":"aux","vlan":60,"protected":false,"route":false}]
        }"#).unwrap();
        inv.teams.push(t.clone());
        for id in [0, 30, 60, 4095] {
            assert!(
                inv.validate(&Change::on(&t, Action::AddVlan { vlan: id }))
                    .is_err()
            );
        }
        for id in [1, 10, 4094] {
            let ch = Change::on(&t, Action::AddVlan { vlan: id });
            assert!(inv.validate(&ch).is_ok());
            let request = serde_json::to_value(ch).unwrap();
            assert_eq!(request["action"], "addvlan");
            assert_eq!(request["vlan"], id);
        }
        for id in [0, 30, 100] {
            assert!(
                inv.validate(&Change::on(&t, Action::DetachVlan { vlan: id }))
                    .is_err()
            );
        }
        let detach = Change::on(&t, Action::DetachVlan { vlan: 60 });
        assert!(inv.validate(&detach).is_ok());
        inv.teams[0].interfaces.as_mut().unwrap()[2].id = "replaced".into();
        assert!(inv.validate(&detach).is_err());
        inv.teams[0] = t.clone();
        let active = Change::on(&t, Action::Standby { id: "two".into() });
        assert!(inv.validate(&active).is_ok());
        assert!(
            inv.validate(&Change::on(
                &t,
                Action::Detach {
                    id: "missing".into()
                }
            ))
            .is_err()
        );
        assert!(
            inv.validate(&Change::on(&t, Action::Detach { id: "two".into() }))
                .is_ok()
        );
        let mut nic = inv.ethernet.clone().unwrap()[0].clone();
        assert!(inv.validate(&Change::add(&t, &nic)).is_err());
        nic.name = "USB".into();
        nic.id = "three".into();
        inv.ethernet.as_mut().unwrap().push(nic.clone());
        assert!(inv.validate(&Change::add(&t, &nic)).is_ok());
        nic.speed = Some(10000);
        inv.ethernet.as_mut().unwrap()[2] = nic.clone();
        assert!(inv.validate(&Change::add(&t, &nic)).is_err());
        t.members[1].role = "Standby".into();
        inv.teams[0] = t.clone();
        assert!(inv.validate(&active).is_err());
        assert!(
            inv.validate(&Change::on(&t, Action::Activate { id: "two".into() }))
                .is_ok()
        );
        assert!(
            inv.validate(&Change::on(
                &t,
                Action::Standby {
                    id: "before".into()
                }
            ))
            .is_err()
        );
        assert!(
            inv.validate(&Change::on(
                &t,
                Action::Detach {
                    id: "before".into()
                }
            ))
            .is_err()
        );
    }

    #[test]
    fn lbfo_removal_or_edit_is_bound_to_the_reviewed_team_only() {
        let mut inv = pc();
        let team:Team=serde_json::from_str(r#"{
            "name":"Team 1","kind":"lbfo","mode":"LACP","balance":"Dynamic","status":"Up",
            "primary":true,"members":[
               {"name":"Ethernet 1","id":"before","up":true,"speed":1000,"role":"Active","status":"Active"}
            ]}"#).unwrap();
        inv.teams.push(team.clone());
        let change = Change::remove(&team);
        assert!(change.affects_route());
        assert!(inv.validate(&change).is_ok());
        inv.teams[0].mode = "Static".into();
        assert!(inv.validate(&change).is_err());
        inv.teams[0] = team.clone();
        inv.teams[0].members[0].id = "replaced".into();
        assert!(inv.validate(&change).is_err());
        inv.teams[0].kind = Kind::Set;
        assert!(inv.validate(&Change::remove(&inv.teams[0])).is_err());
    }
}

#[cfg(test)]
#[test]
fn all_editor_options_are_windows_lbfo_values() {
    let modes = [Mode::Independent, Mode::Lacp, Mode::Static];
    let algorithms = [
        Balance::Dynamic,
        Balance::TransportPorts,
        Balance::IPAddresses,
        Balance::MacAddresses,
        Balance::HyperVPort,
    ];
    assert_eq!(
        serde_json::json!(modes),
        serde_json::json!(["SwitchIndependent", "LACP", "Static"])
    );
    assert_eq!(
        serde_json::json!(algorithms),
        serde_json::json!([
            "Dynamic",
            "TransportPorts",
            "IPAddresses",
            "MacAddresses",
            "HyperVPort"
        ])
    );
}
