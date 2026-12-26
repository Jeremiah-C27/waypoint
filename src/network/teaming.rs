use super::{NmError, Outcome, nmcli, present, run, split_escaped, valid_ifname, valid_uuid};
use std::{
    collections::{HashMap, HashSet},
    net::Ipv4Addr,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Mode {
    Lacp,
    ActiveBackup,
    Alb,
    Tlb,
    Xor,
    RoundRobin,
    Broadcast,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SwitchNeed {
    None,
    Lacp,
    Static,
}

impl Mode {
    pub const ALL: [Mode; 7] = [
        Mode::Lacp,
        Mode::Alb,
        Mode::ActiveBackup,
        Mode::Tlb,
        Mode::Xor,
        Mode::RoundRobin,
        Mode::Broadcast,
    ];

    pub fn nm(self) -> &'static str {
        match self {
            Mode::Lacp => "802.3ad",
            Mode::ActiveBackup => "active-backup",
            Mode::Alb => "balance-alb",
            Mode::Tlb => "balance-tlb",
            Mode::Xor => "balance-xor",
            Mode::RoundRobin => "balance-rr",
            Mode::Broadcast => "broadcast",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        Some(match s.trim() {
            "802.3ad" | "4" => Mode::Lacp,
            "active-backup" | "1" => Mode::ActiveBackup,
            "balance-alb" | "6" => Mode::Alb,
            "balance-tlb" | "5" => Mode::Tlb,
            "balance-xor" | "2" => Mode::Xor,
            "balance-rr" | "0" => Mode::RoundRobin,
            "broadcast" | "3" => Mode::Broadcast,
            _ => return None,
        })
    }

    pub fn from_kernel(text: &str) -> Option<Mode> {
        let t = text.to_ascii_lowercase();
        Some(if t.contains("802.3ad") {
            Mode::Lacp
        } else if t.contains("active-backup") || t.contains("fault-tolerance (active") {
            Mode::ActiveBackup
        } else if t.contains("adaptive load balancing") {
            Mode::Alb
        } else if t.contains("transmit load balancing") {
            Mode::Tlb
        } else if t.contains("xor") {
            Mode::Xor
        } else if t.contains("round-robin") || t.contains("balance-rr") {
            Mode::RoundRobin
        } else if t.contains("broadcast") {
            Mode::Broadcast
        } else {
            return None;
        })
    }

    pub fn title(self) -> &'static str {
        match self {
            Mode::Lacp => "LACP (802.3ad)",
            Mode::ActiveBackup => "Failover",
            Mode::Alb => "Adaptive load balancing",
            Mode::Tlb => "Transmit load balancing",
            Mode::Xor => "Static (XOR hash)",
            Mode::RoundRobin => "Round robin",
            Mode::Broadcast => "Broadcast",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Mode::Lacp => {
                "Combines bandwidth in both directions with a switch that negotiates LACP. Best when your switch supports it."
            }
            Mode::ActiveBackup => {
                "One adapter carries traffic and another takes over if it fails. Works with any switch."
            }
            Mode::Alb => {
                "Spreads traffic in both directions across adapters. No switch setup needed."
            }
            Mode::Tlb => "Spreads outgoing traffic across adapters. No switch setup needed.",
            Mode::Xor => {
                "Spreads traffic by address hash. Needs a static link aggregation group on the switch."
            }
            Mode::RoundRobin => {
                "Sends packets on each adapter in turn. Needs a static group on the switch and can reorder packets."
            }
            Mode::Broadcast => {
                "Sends every packet on every adapter. Only for special redundancy setups."
            }
        }
    }

    pub fn switch(self) -> SwitchNeed {
        match self {
            Mode::Lacp => SwitchNeed::Lacp,
            Mode::Xor | Mode::RoundRobin | Mode::Broadcast => SwitchNeed::Static,
            Mode::ActiveBackup | Mode::Alb | Mode::Tlb => SwitchNeed::None,
        }
    }

    pub fn hashed(self) -> bool {
        matches!(self, Mode::Lacp | Mode::Xor | Mode::Tlb)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LacpRate {
    Slow,
    Fast,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hash {
    Layer2,
    Layer23,
    Layer34,
}

impl Hash {
    pub fn nm(self) -> &'static str {
        match self {
            Hash::Layer2 => "layer2",
            Hash::Layer23 => "layer2+3",
            Hash::Layer34 => "layer3+4",
        }
    }
    fn parse(s: &str) -> Option<Hash> {
        Some(match s {
            "layer2" | "0" => Hash::Layer2,
            "layer2+3" | "2" => Hash::Layer23,
            "layer3+4" | "1" => Hash::Layer34,
            _ => return None,
        })
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Options {
    pub mode: Mode,
    pub miimon: u32,
    pub lacp_rate: LacpRate,
    pub hash: Hash,
    pub primary: Option<String>,
    extra: Vec<(String, String)>,
    extra_mode: Mode,
    extra_hash: Hash,
}

const MANAGED: [&str; 4] = ["mode", "miimon", "lacp_rate", "primary"];

impl Options {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            miimon: 100,
            lacp_rate: LacpRate::Slow,
            hash: Hash::Layer2,
            primary: None,
            extra: Vec::new(),
            extra_mode: mode,
            extra_hash: Hash::Layer2,
        }
    }

    pub fn uses_primary(&self) -> bool {
        matches!(self.mode, Mode::ActiveBackup | Mode::Alb | Mode::Tlb)
    }

    pub fn parse(text: &str) -> Self {
        let pairs: Vec<(String, String)> = text
            .split(',')
            .filter_map(|kv| {
                let (k, v) = kv.split_once('=')?;
                let k = k.trim();
                (!k.is_empty()).then(|| (k.to_owned(), v.trim().to_owned()))
            })
            .collect();
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        let mode = get("mode")
            .and_then(Mode::parse)
            .unwrap_or(Mode::RoundRobin);
        let known_hash = get("xmit_hash_policy").and_then(Hash::parse);
        let hash = known_hash.unwrap_or(Hash::Layer2);
        let arp = get("arp_interval").is_some_and(|v| v != "0");
        Self {
            mode,
            miimon: get("miimon")
                .and_then(|v| v.parse().ok())
                .unwrap_or(if arp { 0 } else { 100 }),
            lacp_rate: match get("lacp_rate") {
                Some("fast" | "1") => LacpRate::Fast,
                _ => LacpRate::Slow,
            },
            hash,
            primary: get("primary").and_then(present),
            extra: pairs
                .iter()
                .filter(|(k, _)| {
                    !MANAGED.contains(&k.as_str())
                        && !(k == "xmit_hash_policy" && known_hash.is_some())
                })
                .cloned()
                .collect(),
            extra_mode: mode,
            extra_hash: hash,
        }
    }

    pub fn to_nm(&self) -> String {
        let mut out = vec![format!("mode={}", self.mode.nm())];
        if self.miimon > 0 {
            out.push(format!("miimon={}", self.miimon));
        }
        let keep_extra = self.mode == self.extra_mode;
        let raw_hash = keep_extra
            && self.hash == self.extra_hash
            && self.extra.iter().any(|(k, _)| k == "xmit_hash_policy");
        if self.mode == Mode::Lacp {
            out.push(format!(
                "lacp_rate={}",
                match self.lacp_rate {
                    LacpRate::Slow => "slow",
                    LacpRate::Fast => "fast",
                }
            ));
        }
        if self.mode.hashed() && !raw_hash {
            out.push(format!("xmit_hash_policy={}", self.hash.nm()));
        }
        if self.uses_primary()
            && let Some(p) = &self.primary
        {
            out.push(format!("primary={p}"));
        }
        if keep_extra {
            out.extend(
                self.extra
                    .iter()
                    .filter(|(k, _)| raw_hash || k != "xmit_hash_policy")
                    .map(|(k, v)| format!("{k}={v}")),
            );
        }
        out.join(",")
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Ipv4 {
    Auto,
    Manual {
        addresses: Vec<String>,
        gateway: Option<String>,
        dns: Vec<String>,
    },
    Disabled,
    Other(String),
}

fn usable_host(ip: Ipv4Addr, mask: u32) -> bool {
    let host_mask = !mask;
    let host = u32::from(ip) & host_mask;
    !ip.is_unspecified()
        && !ip.is_broadcast()
        && !ip.is_multicast()
        && (host_mask <= 1 || (host != 0 && host != host_mask))
}

impl Ipv4 {
    fn from_fields(f: &HashMap<String, String>) -> Self {
        let get = |k: &str| f.get(k).and_then(|v| present(v));
        match get("ipv4.method").as_deref() {
            Some("auto") | None => Ipv4::Auto,
            Some("disabled") => Ipv4::Disabled,
            Some("manual") => Ipv4::Manual {
                addresses: get("ipv4.addresses")
                    .map(|a| a.split(',').map(|ip| ip.trim().to_owned()).collect())
                    .unwrap_or_default(),
                gateway: get("ipv4.gateway"),
                dns: get("ipv4.dns")
                    .map(|d| {
                        d.split([',', ' '])
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            Some(other) => Ipv4::Other(other.to_owned()),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let Ipv4::Manual {
            addresses,
            gateway,
            dns,
        } = self
        else {
            return Ok(());
        };
        if addresses.is_empty() {
            return Err("Enter at least one IPv4 address and prefix.".into());
        }
        let mut hosts = HashSet::new();
        let mut networks = Vec::new();
        for address in addresses {
            let (ip, prefix) = address
                .trim()
                .split_once('/')
                .ok_or("Enter each address with a prefix, like 192.168.1.20/24.")?;
            let ip: Ipv4Addr = ip
                .parse()
                .map_err(|_| format!("{ip} is not an IPv4 address."))?;
            let prefix: u8 = prefix
                .parse()
                .ok()
                .filter(|p| (1..=32).contains(p))
                .ok_or("The prefix must be between 1 and 32.")?;
            let mask = u32::MAX << (32 - prefix);
            if !usable_host(ip, mask) {
                return Err(format!("{ip}/{prefix} can't be assigned to an interface."));
            }
            if !hosts.insert(ip) {
                return Err(format!("Address {ip} appears more than once."));
            }
            networks.push((u32::from(ip) & mask, mask));
        }
        if let Some(g) = gateway {
            let gw = g
                .trim()
                .parse::<Ipv4Addr>()
                .map_err(|_| format!("Gateway {g} is not an IPv4 address."))?;
            if hosts.contains(&gw)
                || !networks.iter().any(|&(net, mask)| {
                    (mask == u32::MAX || u32::from(gw) & mask == net) && usable_host(gw, mask)
                })
            {
                return Err(format!(
                    "Gateway {gw} isn't reachable from the configured addresses."
                ));
            }
        }
        for d in dns {
            d.trim()
                .parse::<Ipv4Addr>()
                .map_err(|_| format!("DNS server {d} is not an IPv4 address."))?;
        }
        Ok(())
    }

    // A DNS or gateway edit must not replace NetworkManager's address list
    // (including address attributes that nmcli doesn't print in terse mode).
    fn changes_from(&self, previous: &Self) -> Vec<String> {
        let (
            Self::Manual {
                addresses,
                gateway,
                dns,
            },
            Self::Manual {
                addresses: old_addresses,
                gateway: old_gateway,
                dns: old_dns,
            },
        ) = (self, previous)
        else {
            return self.args();
        };
        let mut args = Vec::new();
        if addresses != old_addresses {
            args.extend(["ipv4.addresses".into(), addresses.join(",")]);
        }
        if gateway != old_gateway {
            args.extend(["ipv4.gateway".into(), gateway.clone().unwrap_or_default()]);
        }
        if dns != old_dns {
            args.extend(["ipv4.dns".into(), dns.join(",")]);
        }
        args
    }

    fn args(&self) -> Vec<String> {
        let v = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        match self {
            Ipv4::Auto => v(&[
                "ipv4.method",
                "auto",
                "ipv4.addresses",
                "",
                "ipv4.gateway",
                "",
                "ipv4.dns",
                "",
            ]),
            Ipv4::Disabled => v(&[
                "ipv4.method",
                "disabled",
                "ipv4.addresses",
                "",
                "ipv4.gateway",
                "",
                "ipv4.dns",
                "",
            ]),
            Ipv4::Manual {
                addresses,
                gateway,
                dns,
            } => vec![
                "ipv4.method".into(),
                "manual".into(),
                "ipv4.addresses".into(),
                addresses.join(","),
                "ipv4.gateway".into(),
                gateway.as_deref().unwrap_or("").trim().into(),
                "ipv4.dns".into(),
                dns.iter().map(|d| d.trim()).collect::<Vec<_>>().join(","),
            ],
            Ipv4::Other(_) => Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct SysInfo {
    pub mac: Option<String>,
    pub speed: Option<u32>,
    pub carrier: Option<bool>,
    pub master: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Adapter {
    pub device: String,
    pub state: String,
    pub connection: Option<String>,
    pub sys: SysInfo,
    pub default_route: bool,
    pub team: Option<String>,
    pub profile: Option<String>,
}

impl Adapter {
    pub fn free(&self) -> bool {
        self.team.is_none() && self.sys.master.is_none()
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Slave {
    pub device: String,
    pub up: bool,
    pub speed: Option<u32>,
    pub duplex: Option<String>,
    pub failures: u32,
    pub aggregator: Option<u32>,
    actor_state: Option<u8>,
    partner_state: Option<u8>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Kernel {
    pub mode: Option<Mode>,
    pub up: Option<bool>,
    pub active: Option<String>,
    pub aggregator: Option<u32>,
    min_links: Option<usize>,
    pub lacp_rate: Option<String>,
    pub partner_mac: Option<String>,
    pub hash: Option<String>,
    pub slaves: Vec<Slave>,
}

pub fn parse_proc(text: &str) -> Kernel {
    let mut k = Kernel::default();
    let mut slave: Option<Slave> = None;
    let mut partner_pdu = false;
    let mut seen: HashSet<String> = HashSet::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key == "Slave Interface" {
            if let Some(s) = slave.take() {
                k.slaves.push(s);
            }
            seen.clear();
            slave = Some(Slave {
                device: value.to_owned(),
                up: false,
                speed: None,
                duplex: None,
                failures: 0,
                aggregator: None,
                actor_state: None,
                partner_state: None,
            });
            partner_pdu = false;
            continue;
        }
        if let Some(s) = &mut slave {
            match key {
                "details actor lacp pdu" => partner_pdu = false,
                "details partner lacp pdu" => partner_pdu = true,
                "port state" => {
                    let target = if partner_pdu {
                        &mut s.partner_state
                    } else {
                        &mut s.actor_state
                    };
                    *target = value.parse().ok();
                    continue;
                }
                _ => {}
            }
        }
        if !seen.insert(key.to_owned()) {
            continue;
        }
        match &mut slave {
            Some(s) => match key {
                "MII Status" => s.up = value == "up",
                "Speed" => s.speed = value.split_whitespace().next().and_then(|n| n.parse().ok()),
                "Duplex" => {
                    s.duplex = present(value).filter(|d| !d.eq_ignore_ascii_case("unknown"))
                }
                "Link Failure Count" => s.failures = value.parse().unwrap_or(0),
                "Aggregator ID" => s.aggregator = value.parse().ok(),
                _ => {}
            },
            None => match key {
                "Bonding Mode" => k.mode = Mode::from_kernel(value),
                "MII Status" => {
                    k.up = match value {
                        "up" => Some(true),
                        "down" => Some(false),
                        _ => None,
                    }
                }
                "Currently Active Slave" => k.active = present(value).filter(|v| v != "None"),
                "Aggregator ID" => k.aggregator = value.parse().ok(),
                "Min links" => k.min_links = value.parse().ok(),
                "LACP rate" => k.lacp_rate = present(value),
                "Partner Mac Address" => k.partner_mac = present(value),
                "Transmit Hash Policy" => {
                    k.hash = value.split_whitespace().next().map(str::to_owned);
                }
                _ => {}
            },
        }
    }
    if let Some(s) = slave {
        k.slaves.push(s);
    }
    k
}

#[derive(Clone, PartialEq, Debug)]
pub struct Member {
    pub device: String,
    pub port: Option<String>,
    pub by_uuid: bool,
    pub port_active: bool,
    master: Option<String>,
    pub link: Option<bool>,
    pub speed: Option<u32>,
    pub failures: Option<u32>,
    pub aggregator: Option<u32>,
    pub current: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Team {
    pub uuid: Option<String>,
    pub name: String,
    pub interface: String,
    pub options: Options,
    pub ipv4: Ipv4,
    pub active: bool,
    pub members: Vec<Member>,
    unbound_ports: Vec<(String, bool)>,
    device_conflict: bool,
    pub kernel: Option<Kernel>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Health {
    Inactive,
    Active,
    Waiting,
    Up,
    Degraded { up: usize, total: usize },
    Down,
}

impl Team {
    pub fn key(&self) -> &str {
        self.uuid.as_deref().unwrap_or(&self.interface)
    }

    pub fn managed(&self) -> bool {
        self.uuid.is_some()
    }

    pub fn mode(&self) -> Mode {
        self.kernel
            .as_ref()
            .and_then(|k| k.mode)
            .unwrap_or(self.options.mode)
    }

    fn master_mismatch(&self, m: &Member) -> bool {
        m.master
            .as_ref()
            .is_some_and(|name| name != &self.interface)
    }

    pub fn carrying(&self, m: &Member) -> bool {
        if self.device_conflict || !m.port_active || self.master_mismatch(m) || m.link != Some(true)
        {
            return false;
        }
        if self.mode() != Mode::Lacp {
            return true;
        }
        let Some(k) = &self.kernel else {
            return false;
        };
        if !self.active
            || k.up != Some(true)
            || k.aggregator.is_none_or(|id| id == 0)
            || m.aggregator != k.aggregator
            || k.partner_mac.as_deref() == Some("00:00:00:00:00:00")
        {
            return false;
        }
        let Some(link) = k.slaves.iter().find(|s| s.device == m.device) else {
            return false;
        };
        // Kernel LACP bit numbers use the least significant bit first,
        // unlike the wire representation of an SNMP BITS value.
        const AGGREGATING_SYNCED: u8 = 0x04 | 0x08;
        const COLLECT_DISTRIBUTE: u8 = 0x10 | 0x20;
        const DEFAULTED_EXPIRED: u8 = 0x40 | 0x80;
        let required = AGGREGATING_SYNCED | COLLECT_DISTRIBUTE;
        [link.actor_state, link.partner_state]
            .into_iter()
            .all(|state| state.is_some_and(|v| v & (required | DEFAULTED_EXPIRED) == required))
    }

    pub fn adapter_count(&self) -> usize {
        self.members
            .iter()
            .map(|m| &m.device)
            .collect::<HashSet<_>>()
            .len()
    }

    pub fn carrying_members(&self) -> impl Iterator<Item = &Member> {
        // Multiple saved port profiles for one adapter share a single physical link.
        let mut counted = HashSet::new();
        self.members
            .iter()
            .filter(move |m| self.carrying(m) && counted.insert(m.device.as_str()))
    }

    pub fn health(&self) -> Health {
        if !self.active {
            return Health::Inactive;
        }
        match self.kernel.as_ref().and_then(|k| k.up) {
            Some(false) => return Health::Down,
            None => return Health::Active,
            Some(true) => {}
        }
        let total = self.adapter_count() + self.unbound_ports.len();
        let up = self.carrying_members().count();
        match up {
            0 if self.mode() == Mode::Lacp && self.members.iter().any(|m| m.link == Some(true)) => {
                Health::Waiting
            }
            0 => Health::Down,
            n if n == total => Health::Up,
            n => Health::Degraded { up: n, total },
        }
    }

    pub fn capacity(&self) -> Option<u32> {
        if matches!(
            self.health(),
            Health::Inactive | Health::Active | Health::Down | Health::Waiting
        ) {
            return None;
        }
        let mut carrying = self.carrying_members();
        let speed = |m: &Member| m.speed.filter(|s| *s > 0);
        if self.mode() == Mode::ActiveBackup {
            return carrying.find(|m| m.current).and_then(speed);
        }
        let first = speed(carrying.next()?)?;
        let broadcast = self.mode() == Mode::Broadcast;
        carrying.try_fold(first, |capacity, member| {
            let mbps = speed(member)?;
            if broadcast {
                Some(capacity.min(mbps))
            } else {
                capacity.checked_add(mbps)
            }
        })
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.active {
            return out;
        }
        if self.kernel.as_ref().and_then(|k| k.up) == Some(false) {
            out.push(
                "The team has no carrier. Check the active group and minimum link count.".into(),
            );
        }
        if !self.unbound_ports.is_empty() {
            out.push("Some port profiles are waiting for a matching adapter.".into());
        } else if self.members.is_empty() {
            out.push("This team has no adapters. Add one to bring it up.".into());
        }
        for m in &self.members {
            if self.managed() && m.port.is_some() && !m.port_active {
                out.push(format!(
                    "{} isn't attached. Its team port profile is inactive.",
                    m.device
                ));
            } else if m.link == Some(false) {
                out.push(format!(
                    "{} has no link. Check the cable and switch port.",
                    m.device
                ));
            } else if self.mode() == Mode::Lacp && m.link == Some(true) && !self.carrying(m) {
                if self
                    .kernel
                    .as_ref()
                    .is_some_and(|k| k.aggregator.is_some() && m.aggregator != k.aggregator)
                {
                    out.push(format!(
                        "{} is up but outside the LACP aggregate. Check the switch port group.",
                        m.device
                    ));
                } else {
                    out.push(format!("{} has link. LACP forwarding is unconfirmed. Check the partner and the switch group.",m.device));
                }
            }
        }
        if self.mode() == Mode::Lacp {
            let speeds: HashSet<u32> = self
                .members
                .iter()
                .filter(|m| m.link == Some(true))
                .filter_map(|m| m.speed)
                .collect();
            if speeds.len() > 1 {
                out.push(
                    "Adapters run at different speeds. LACP only aggregates ports of the same speed."
                        .into(),
                );
            }
        }
        out
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Snapshot {
    pub teams: Vec<Team>,
    pub adapters: Vec<Adapter>,
    pub taken: HashSet<String>,
    pub orphans: Vec<Orphan>,
    pub standalone: Vec<Standalone>,
    pub default_devices: HashSet<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Standalone {
    pub uuid: String,
    pub interface: Option<String>,
    pub mac: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Orphan {
    pub uuid: String,
    pub name: String,
    pub device: Option<String>,
}

impl Snapshot {
    pub fn carries_internet(&self, t: &Team) -> bool {
        t.active && self.default_devices.contains(&t.interface)
    }

    fn restorable(&self, device: &str) -> bool {
        let mac = self
            .adapters
            .iter()
            .find(|a| a.device == device)
            .and_then(|a| a.sys.mac.as_deref())
            .map(str::to_ascii_lowercase);
        self.standalone.iter().any(|p| {
            p.interface.as_deref().is_none_or(|i| i == device)
                && p.mac.as_deref().is_none_or(|m| Some(m) == mac.as_deref())
        })
    }

    pub fn team(&self, key: &str) -> Option<&Team> {
        self.teams
            .iter()
            .find(|t| t.uuid.as_deref() == Some(key) || t.interface == key)
    }

    pub fn free(&self) -> impl Iterator<Item = &Adapter> {
        self.adapters.iter().filter(|a| a.free())
    }

    pub fn next_interface(&self) -> String {
        (0..)
            .map(|n| format!("bond{n}"))
            .find(|n| !self.teams.iter().any(|t| &t.interface == n) && !self.taken.contains(n))
            .unwrap_or_else(|| "bond0".into())
    }

    pub fn next_name(&self) -> String {
        (1..)
            .map(|n| format!("Team {n}"))
            .find(|n| !self.teams.iter().any(|t| &t.name == n))
            .unwrap_or_else(|| "Team".into())
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct DeviceRow {
    pub device: String,
    pub kind: String,
    pub state: String,
    pub connection: Option<String>,
}

pub fn parse_devices(text: &str) -> Vec<DeviceRow> {
    text.lines()
        .filter_map(|line| {
            let f = split_escaped(line);
            let [device, kind, state, connection @ ..] = f.as_slice() else {
                return None;
            };
            valid_ifname(device).then(|| DeviceRow {
                device: device.clone(),
                kind: kind.clone(),
                state: state.clone(),
                connection: present(&connection.join(":")),
            })
        })
        .collect()
}

#[derive(Clone, PartialEq, Debug)]
pub struct ConnRow {
    pub uuid: String,
    pub kind: String,
    pub active: bool,
    pub device: Option<String>,
    pub name: String,
}

pub fn parse_connections(text: &str) -> Vec<ConnRow> {
    text.lines()
        .filter_map(|line| {
            let f = split_escaped(line);
            let [uuid, kind, active, device, name @ ..] = f.as_slice() else {
                return None;
            };
            (valid_uuid(uuid) && !name.is_empty()).then(|| ConnRow {
                uuid: uuid.clone(),
                kind: kind.clone(),
                active: active == "yes",
                device: present(device),
                name: name.join(":"),
            })
        })
        .collect()
}

pub fn parse_fields(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect()
}

pub fn parse_default_devices(text: &str) -> HashSet<String> {
    text.lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            words.find(|w| *w == "dev")?;
            words.next().map(str::to_owned)
        })
        .collect()
}

pub fn parse_added(text: &str) -> Option<String> {
    text.split(['(', ')'])
        .find(|s| valid_uuid(s.trim()))
        .map(|s| s.trim().to_owned())
}

pub(super) fn is_ethernet_type(kind: &str) -> bool {
    matches!(kind, "802-3-ethernet" | "ethernet")
}

fn field<'a>(f: &'a HashMap<String, String>, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .filter_map(|n| f.get(*n))
        .map(String::as_str)
        .find(|v| !v.is_empty() && *v != "--")
}

pub struct Raw {
    pub devices: Vec<DeviceRow>,
    pub connections: Vec<ConnRow>,
    pub details: HashMap<String, HashMap<String, String>>,
    pub kernel: HashMap<String, Kernel>,
    pub sys: HashMap<String, SysInfo>,
    pub kernel_bonds: Vec<String>,
    pub default_devices: HashSet<String>,
}

pub fn assemble(raw: &Raw) -> Snapshot {
    let empty = HashMap::new();
    let details = |uuid: &str| raw.details.get(uuid).unwrap_or(&empty);
    let mut teams: Vec<Team> = raw
        .connections
        .iter()
        .filter(|c| c.kind == "bond")
        .map(|c| {
            let d = details(&c.uuid);
            let interface = field(d, &["connection.interface-name"])
                .map(str::to_owned)
                .or_else(|| c.device.clone())
                .unwrap_or_default();
            Team {
                uuid: Some(c.uuid.clone()),
                name: c.name.clone(),
                options: Options::parse(field(d, &["bond.options"]).unwrap_or("")),
                ipv4: Ipv4::from_fields(d),
                active: c.active,
                device_conflict: c.active && c.device.as_ref() != Some(&interface),
                kernel: c
                    .active
                    .then(|| raw.kernel.get(&interface).cloned())
                    .flatten(),
                interface,
                members: Vec::new(),
                unbound_ports: Vec::new(),
            }
        })
        .collect();
    let mut orphans = Vec::new();
    let mut standalone = Vec::new();
    for c in raw.connections.iter().filter(|c| is_ethernet_type(&c.kind)) {
        let d = details(&c.uuid);
        let port_type = field(d, &["connection.port-type", "connection.slave-type"]);
        let Some(controller) = field(d, &["connection.controller", "connection.master"]) else {
            if !d.is_empty() {
                standalone.push(Standalone {
                    uuid: c.uuid.clone(),
                    interface: field(d, &["connection.interface-name"]).map(str::to_owned),
                    mac: field(d, &["802-3-ethernet.mac-address"]).map(|m| m.to_ascii_lowercase()),
                });
            }
            continue;
        };
        if port_type.is_some_and(|t| t != "bond") {
            continue;
        }
        let device = field(d, &["connection.interface-name"])
            .map(str::to_owned)
            .or_else(|| c.device.clone());
        let by_uuid = teams
            .iter()
            .position(|t| t.uuid.as_deref() == Some(controller));
        let by_name = || {
            let named: Vec<usize> = teams
                .iter()
                .enumerate()
                .filter(|(_, t)| t.interface == controller)
                .map(|(i, _)| i)
                .collect();
            named
                .iter()
                .copied()
                .find(|i| teams[*i].active)
                .or_else(|| (named.len() == 1).then(|| named[0]))
        };
        let Some(i) = by_uuid.or_else(by_name) else {
            if teams.iter().any(|t| t.interface == controller) {
                continue; // Ambiguous controller, never offer to delete this profile.
            }
            orphans.push(Orphan {
                uuid: c.uuid.clone(),
                name: c.name.clone(),
                device,
            });
            continue;
        };
        if c.active && c.device != device {
            // The saved binding and the active device can diverge after a profile edit.
            // The kernel may list the very same port again under its current name.
            teams[i].device_conflict = true;
        }
        let Some(device) = device else {
            teams[i]
                .unbound_ports
                .push((c.uuid.clone(), by_uuid.is_some()));
            continue;
        };
        teams[i].members.push(Member {
            master: raw.sys.get(&device).and_then(|s| s.master.clone()),
            device,
            port: Some(c.uuid.clone()),
            by_uuid: by_uuid.is_some(),
            port_active: c.active,
            link: None,
            speed: None,
            failures: None,
            aggregator: None,
            current: false,
        });
    }
    for name in &raw.kernel_bonds {
        if teams.iter().any(|t| t.active && &t.interface == name) {
            continue;
        }
        let Some(k) = raw.kernel.get(name).filter(|k| !k.slaves.is_empty()) else {
            continue;
        };
        teams.push(Team {
            uuid: None,
            name: name.clone(),
            interface: name.clone(),
            options: Options::new(k.mode.unwrap_or(Mode::RoundRobin)),
            ipv4: Ipv4::Other("external".into()),
            active: true,
            members: Vec::new(),
            unbound_ports: Vec::new(),
            device_conflict: false,
            kernel: Some(k.clone()),
        });
    }
    for t in &mut teams {
        // sysfs is sampled after /proc. A carrier loss in either reading
        // precludes reporting useful capacity on this refresh.
        if t.active && raw.sys.get(&t.interface).and_then(|s| s.carrier) == Some(false) {
            t.kernel.get_or_insert_default().up = Some(false);
        }
        let Some(k) = &t.kernel else { continue };
        for s in &k.slaves {
            if !t.members.iter().any(|m| m.device == s.device) {
                t.members.push(Member {
                    device: s.device.clone(),
                    master: raw.sys.get(&s.device).and_then(|sys| sys.master.clone()),
                    port: None,
                    by_uuid: false,
                    port_active: true,
                    link: None,
                    speed: None,
                    failures: None,
                    aggregator: None,
                    current: false,
                });
            }
        }
        for m in t.members.iter_mut().filter(|m| m.port_active) {
            match k.slaves.iter().find(|s| s.device == m.device) {
                Some(s) => {
                    m.link = Some(
                        s.up && raw.sys.get(&m.device).and_then(|sys| sys.carrier) != Some(false),
                    );
                    m.speed = s.speed;
                    m.failures = Some(s.failures);
                    m.aggregator = s.aggregator;
                    m.current = k.active.as_deref() == Some(m.device.as_str());
                }
                None if m.port_active => m.link = Some(false),
                None => {}
            }
            if m.speed.is_none() {
                m.speed = raw.sys.get(&m.device).and_then(|s| s.speed);
            }
        }
    }
    teams.sort_by_cached_key(|t| (t.name.to_lowercase(), t.interface.clone()));
    let mut adapters: Vec<Adapter> = raw
        .devices
        .iter()
        .filter(|d| matches!(d.kind.as_str(), "ethernet" | "veth") && d.state != "unmanaged")
        .map(|d| Adapter {
            device: d.device.clone(),
            state: d.state.clone(),
            connection: d.connection.clone(),
            sys: raw.sys.get(&d.device).cloned().unwrap_or_default(),
            default_route: raw.default_devices.contains(&d.device),
            profile: raw
                .connections
                .iter()
                .find(|c| c.active && c.device.as_deref() == Some(d.device.as_str()))
                .map(|c| c.uuid.clone()),
            team: teams
                .iter()
                .find(|t| t.members.iter().any(|m| m.device == d.device))
                .map(|t| t.interface.clone()),
        })
        .collect();
    adapters.sort_by(|a, b| a.device.cmp(&b.device));
    let taken = raw
        .devices
        .iter()
        .map(|d| d.device.clone())
        .chain(raw.kernel_bonds.iter().cloned())
        .collect();
    Snapshot {
        teams,
        adapters,
        taken,
        orphans,
        standalone,
        default_devices: raw.default_devices.clone(),
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Spec {
    pub name: String,
    pub interface: String,
    pub options: Options,
    pub ipv4: Ipv4,
    pub members: Vec<String>,
}

impl Spec {
    fn arguments(&self) -> Vec<String> {
        let mut args = strs(&[
            "connection",
            "add",
            "type",
            "bond",
            "con-name",
            self.name.trim(),
            "ifname",
            self.interface.trim(),
            "bond.options",
            &self.options.to_nm(),
            "connection.autoconnect",
            "yes",
            "ipv6.method",
            if self.ipv4 == Ipv4::Disabled {
                "disabled"
            } else {
                "auto"
            },
        ]);
        args.extend(self.ipv4.args());
        args
    }
}

pub fn validate(spec: &Spec, snap: &Snapshot) -> Result<(), String> {
    if spec.name.trim().is_empty() {
        return Err("Give the team a name.".into());
    }
    if snap.teams.iter().any(|t| t.name == spec.name.trim()) {
        return Err(format!("A team named {} already exists.", spec.name.trim()));
    }
    let iface = spec.interface.trim();
    if !valid_ifname(iface)
        || !iface
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err(
            "Interface names are 1 to 15 letters, digits, dots, dashes or underscores.".into(),
        );
    }
    if snap.teams.iter().any(|t| t.interface == iface) || snap.taken.contains(iface) {
        return Err(format!("{iface} is already in use."));
    }
    if spec.members.is_empty() {
        return Err("Choose at least one adapter.".into());
    }
    for m in &spec.members {
        match snap.adapters.iter().find(|a| &a.device == m) {
            None => return Err(format!("{m} is no longer available.")),
            Some(a) if !a.free() => {
                return Err(format!(
                    "{m} already belongs to {}.",
                    a.team
                        .as_deref()
                        .or(a.sys.master.as_deref())
                        .unwrap_or("a team")
                ));
            }
            Some(_) => {}
        }
    }
    let unique: HashSet<&String> = spec.members.iter().collect();
    if unique.len() != spec.members.len() {
        return Err("An adapter is listed twice.".into());
    }
    validate_options(&spec.options, &spec.members)?;
    spec.ipv4.validate()
}

pub fn validate_options(o: &Options, members: &[String]) -> Result<(), String> {
    if o.uses_primary()
        && let Some(p) = &o.primary
        && !members.contains(p)
    {
        return Err(format!("Primary adapter {p} isn't in this team."));
    }
    Ok(())
}

fn nm_owned(args: &[String]) -> Result<String, String> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    nmcli(&refs).map_err(|e| e.message())
}

fn strs(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

fn add_port(team_uuid: &str, team_name: &str, device: &str) -> Result<String, String> {
    if !valid_ifname(device) {
        return Err(format!("{device} is not a valid adapter name."));
    }
    let out = nm_owned(&strs(&[
        "connection",
        "add",
        "type",
        "ethernet",
        "con-name",
        &format!("{team_name} port {device}"),
        "ifname",
        device,
        "master",
        team_uuid,
        "slave-type",
        "bond",
        "connection.autoconnect",
        "yes",
        "connection.autoconnect-priority",
        "10",
    ]))?;
    parse_added(&out).ok_or_else(|| "NetworkManager didn't report the new port profile.".into())
}

fn delete(uuid: &str) -> Result<(), String> {
    if !valid_uuid(uuid) {
        return Err("Invalid profile id".into());
    }
    nmcli(&["connection", "delete", "uuid", uuid])
        .map(drop)
        .map_err(|e| e.message())
}

fn up(uuid: &str) -> Result<(), String> {
    nmcli(&["-w", "23", "connection", "up", "uuid", uuid])
        .map(drop)
        .map_err(|e| e.message())
}

fn restore(snap: &Snapshot, device: &str, previous: Option<&str>) -> Result<(), String> {
    let result = if let Some(p) = previous.filter(|p| valid_uuid(p)) {
        nmcli(&["-w", "10", "connection", "up", "uuid", p])
    } else if valid_ifname(device) && snap.restorable(device) {
        nmcli(&["-w", "10", "device", "connect", device])
    } else {
        return Ok(());
    };
    result
        .map(drop)
        .map_err(|e| format!("Could not reconnect {device}. {}", e.message()))
}

const PRIMARY_DROPPED: &str =
    " NetworkManager on this system didn't keep the primary adapter setting.";

fn primary_note(wanted: &Options, team: Option<&Team>) -> &'static str {
    let kept = team.and_then(|t| t.options.primary.as_deref());
    if wanted.uses_primary() && wanted.primary.is_some() && kept != wanted.primary.as_deref() {
        PRIMARY_DROPPED
    } else {
        ""
    }
}

fn load() -> Result<Snapshot, Outcome> {
    snapshot().map_err(|e| Outcome::Failed(e.message()))
}

// A team change can strand a stopped VLAN as well as an active one.
// Resolve both UUID and interface references from the same profile list.
fn load_reassigning<'a>(parents: impl IntoIterator<Item = &'a str>) -> Result<Snapshot, Outcome> {
    let raw = raw_snapshot().map_err(|e| Outcome::Failed(e.message()))?;
    let snap = assemble(&raw);
    #[cfg(not(windows))]
    if raw.connections.iter().any(|row| row.kind == "vlan") {
        let inv = vlans::from_raw(&raw, &snap).map_err(Outcome::Failed)?;
        for key in parents {
            inv.check_parent(key).map_err(Outcome::Failed)?;
        }
    }
    #[cfg(windows)]
    let _ = parents;
    Ok(snap)
}

fn managed_team(snap: &Snapshot, uuid: &str) -> Result<Team, Outcome> {
    snap.team(uuid)
        .filter(|t| t.managed())
        .cloned()
        .ok_or_else(|| Outcome::Failed("Team not found. Refresh and try again.".into()))
}

pub fn create(spec: &Spec) -> Outcome {
    let snap = match load_reassigning(spec.members.iter().map(String::as_str)) {
        Ok(s) => s,
        Err(o) => return o,
    };
    if let Err(e) = validate(spec, &snap) {
        return Outcome::Failed(e);
    }
    let previous: Vec<Option<String>> = spec
        .members
        .iter()
        .map(|m| {
            snap.adapters
                .iter()
                .find(|a| &a.device == m)
                .and_then(|a| a.profile.clone())
        })
        .collect();
    let name = spec.name.trim();
    let team = match nm_owned(&spec.arguments()).and_then(|o| {
        parse_added(&o).ok_or_else(|| "NetworkManager didn't report the new team.".into())
    }) {
        Ok(u) => u,
        Err(e) => return Outcome::Failed(format!("Could not create {name}: {e}")),
    };
    let mut ports = Vec::new();
    let mut problem = None;
    for m in &spec.members {
        match add_port(&team, name, m) {
            Ok(p) => ports.push(p),
            Err(e) => {
                problem = Some(format!("Could not add {m} to {name}: {e}"));
                break;
            }
        }
    }
    let activated = problem.is_none();
    if activated {
        let failed: Vec<String> = ports
            .iter()
            .zip(&spec.members)
            .filter_map(|(p, m)| up(p).err().map(|e| format!("{m}: {e}")))
            .collect();
        if !failed.is_empty() {
            problem = Some(format!("{name} didn't come up. {}", failed.join(" ")));
        }
    }
    if problem.is_none() {
        let mut state = Err(NmError::Unavailable(String::new()));
        for _ in 0..3 {
            state = snapshot();
            if state.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        let Ok(state) = state else {
            return Outcome::Failed(format!(
                "Created {name}, but couldn't read its state back. Check it on the Teaming page."
            ));
        };
        match state.team(&team).cloned() {
            Some(t) if t.active => {
                return Outcome::Done(format!(
                    "Created {name} ({}) with {} adapter{}.{}",
                    t.interface,
                    spec.members.len(),
                    if spec.members.len() == 1 { "" } else { "s" },
                    primary_note(&spec.options, Some(&t))
                ));
            }
            _ => problem = Some(format!("{name} didn't become active.")),
        }
    }
    let mut message = problem.unwrap_or_default();
    let mut failed = Vec::new();
    for (port, device) in ports.iter().zip(&spec.members) {
        if let Err(e) = delete(port) {
            failed.push(format!("{device}: {e}"));
        }
    }
    // Keep the controller when a member couldn't be removed. Otherwise the
    // failed member would become an orphan and lose its team association.
    if failed.is_empty()
        && let Err(e) = delete(&team)
    {
        failed.push(e);
    }
    if failed.is_empty() {
        message.push_str(" The new team was removed.");
    } else {
        message.push_str(&format!(
            " Cleanup incomplete. Check the Teaming page. {}",
            failed.join(" ")
        ));
    }
    if activated {
        for (m, prev) in spec.members.iter().zip(&previous) {
            if let Err(e) = restore(&snap, m, prev.as_deref()) {
                message.push_str(&format!(" {e}"));
            }
        }
    }
    Outcome::Failed(message)
}

pub fn update(
    uuid: &str,
    options: &Options,
    ipv4: Option<&Ipv4>,
    original: Option<(&Options, &Ipv4)>,
) -> Outcome {
    let snap = match load() {
        Ok(s) => s,
        Err(o) => return o,
    };
    let team = match managed_team(&snap, uuid) {
        Ok(t) => t,
        Err(o) => return o,
    };
    if let Some((before_options, before_ip)) = original
        && (before_options != &team.options || (ipv4.is_some() && before_ip != &team.ipv4))
    {
        return Outcome::Failed(
            "The profile changed while you were editing it. Reopen the editor and try again."
                .into(),
        );
    }
    let members: Vec<String> = team.members.iter().map(|m| m.device.clone()).collect();
    if let Err(e) = validate_options(options, &members) {
        return Outcome::Failed(e);
    }
    if let Some(ip) = ipv4
        && let Err(e) = ip.validate()
    {
        return Outcome::Failed(e);
    }
    let bond_changed = options.to_nm() != team.options.to_nm();
    let ip_changed = ipv4.is_some_and(|ip| *ip != team.ipv4);
    if !bond_changed && !ip_changed {
        return Outcome::Done(format!("{} is unchanged", team.name));
    }
    let mut args = strs(&["connection", "modify", "uuid", uuid]);
    if bond_changed {
        args.push("bond.options".into());
        args.push(options.to_nm());
    }
    if let Some(ip) = ipv4.filter(|_| ip_changed) {
        args.extend(ip.changes_from(&team.ipv4));
    }
    if let Err(e) = nm_owned(&args) {
        return Outcome::Failed(format!("Could not update {}: {e}", team.name));
    }
    if team.active {
        if let Err(e) = up(uuid) {
            return Outcome::Failed(format!("Saved, but {} didn't restart: {e}", team.name));
        }
        let failed: Vec<String> = team
            .members
            .iter()
            .filter(|m| m.port_active)
            .filter_map(|m| {
                let p = m.port.as_deref()?;
                up(p).err().map(|e| format!("{}: {e}", m.device))
            })
            .collect();
        if !failed.is_empty() {
            return Outcome::Failed(format!(
                "Saved, but some adapters didn't rejoin. {}",
                failed.join(" ")
            ));
        }
    }
    let Some(after) = snapshot().ok().and_then(|s| s.team(uuid).cloned()) else {
        return Outcome::Failed(format!(
            "Saved {}, but could not confirm the settings. Refresh the team.",
            team.name
        ));
    };
    if ipv4.unwrap_or(&team.ipv4) != &after.ipv4 {
        return Outcome::Failed(format!(
            "Saved {}, but the IPv4 settings differ. Review the team before continuing.",
            team.name
        ));
    }
    Outcome::Done(format!(
        "Updated {}.{}",
        team.name,
        primary_note(options, Some(&after))
    ))
}

pub fn add_member(uuid: &str, device: &str) -> Outcome {
    let snap = match load_reassigning([device]) {
        Ok(s) => s,
        Err(o) => return o,
    };
    let team = match managed_team(&snap, uuid) {
        Ok(t) => t,
        Err(o) => return o,
    };
    let Some(adapter) = snap.free().find(|a| a.device == device).cloned() else {
        return Outcome::Failed(format!("{device} isn't available."));
    };
    let port = match add_port(uuid, &team.name, device) {
        Ok(p) => p,
        Err(e) => return Outcome::Failed(format!("Could not add {device}: {e}")),
    };
    match up(&port) {
        Ok(()) => Outcome::Done(format!("Added {device} to {}", team.name)),
        Err(e) => {
            let mut message = format!("{device} couldn't join {}: {e}", team.name);
            if let Err(e) = delete(&port) {
                message.push_str(&format!(" Cleanup incomplete. {e}"));
            }
            if let Err(e) = restore(&snap, device, adapter.profile.as_deref()) {
                message.push_str(&format!(" {e}"));
            }
            Outcome::Failed(message)
        }
    }
}

mod removal;
pub use removal::Removal;

pub fn remove(uuid: &str) -> Outcome {
    let snap = match load_reassigning([uuid]) {
        Ok(s) => s,
        Err(o) => return o,
    };
    let team = match managed_team(&snap, uuid) {
        Ok(t) => t,
        Err(o) => return o,
    };
    let unique = snap
        .teams
        .iter()
        .filter(|t| t.interface == team.interface)
        .count()
        == 1;
    let mut failed = Vec::new();
    let mut detached = Vec::new();
    for m in team.members.iter().filter(|m| m.by_uuid || unique) {
        if let Some(p) = &m.port {
            match delete(p) {
                Ok(()) => detached.push(m.device.clone()),
                Err(e) => failed.push(format!("{}: {e}", m.device)),
            }
        }
    }
    for (uuid, by_uuid) in &team.unbound_ports {
        if (*by_uuid || unique)
            && let Err(e) = delete(uuid)
        {
            failed.push(e);
        }
    }
    let gone = failed.is_empty() && delete(uuid).map_err(|e| failed.push(e)).is_ok();
    for d in &detached {
        if let Err(e) = restore(&snap, d, None) {
            failed.push(e);
        }
    }
    if !gone {
        return Outcome::Failed(format!(
            "Could not fully delete {}. {}",
            team.name,
            failed.join(" ")
        ));
    }
    if failed.is_empty() {
        Outcome::Done(format!("Deleted {}", team.name))
    } else {
        Outcome::Failed(format!("Deleted {}. {}", team.name, failed.join(" ")))
    }
}

pub fn delete_leftover(uuid: &str) -> Outcome {
    let snap = match load() {
        Ok(s) => s,
        Err(o) => return o,
    };
    let Some(o) = snap.orphans.iter().find(|o| o.uuid == uuid).cloned() else {
        return Outcome::Failed("That profile is gone. Refresh and try again.".into());
    };
    match delete(uuid) {
        Ok(()) => {
            if let Some(d) = &o.device
                && let Err(e) = restore(&snap, d, None)
            {
                return Outcome::Failed(format!("Deleted {}. {e}", o.name));
            }
            Outcome::Done(format!("Deleted {}", o.name))
        }
        Err(e) => Outcome::Failed(format!("Could not delete {}: {e}", o.name)),
    }
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn perm_mac(base: &str) -> Option<String> {
    for rel in ["bonding_slave/perm_hwaddr", "perm_addr", "address"] {
        if let Some(mac) = read(&format!("{base}/{rel}"))
            .and_then(|s| present(&s))
            .filter(|s| s != "00:00:00:00:00:00")
        {
            return Some(mac);
        }
    }
    None
}

pub(super) fn sys_info(device: &str) -> SysInfo {
    let base = format!("/sys/class/net/{device}");
    SysInfo {
        mac: perm_mac(&base),
        speed: read(&format!("{base}/speed"))
            .and_then(|s| s.trim().parse::<i64>().ok())
            .filter(|s| *s > 0)
            .and_then(|s| u32::try_from(s).ok()),
        carrier: read(&format!("{base}/carrier")).and_then(|s| match s.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        }),
        master: std::fs::read_link(format!("{base}/master"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())),
    }
}

pub fn snapshot() -> Result<Snapshot, NmError> {
    raw_snapshot().map(|raw| assemble(&raw))
}

fn raw_snapshot() -> Result<Raw, NmError> {
    let devices = parse_devices(&nmcli(&[
        "-t",
        "-e",
        "yes",
        "-f",
        "DEVICE,TYPE,STATE,CONNECTION",
        "device",
        "status",
    ])?);
    let connections = parse_connections(&nmcli(&[
        "-t",
        "-e",
        "yes",
        "-f",
        "UUID,TYPE,ACTIVE,DEVICE,NAME",
        "connection",
        "show",
    ])?);
    let mut details = HashMap::new();
    for c in &connections {
        let fields = if c.kind == "bond" {
            "connection,bond,ipv4"
        } else if is_ethernet_type(&c.kind) {
            "connection,802-3-ethernet"
        } else {
            continue;
        };
        let text = nmcli(&[
            "-t",
            "-e",
            "no",
            "-f",
            fields,
            "connection",
            "show",
            "uuid",
            &c.uuid,
        ])?;
        let values = parse_fields(&text);
        if values.is_empty() {
            return Err(NmError::Unavailable(format!(
                "Incomplete profile for {}. Refresh before editing.",
                c.name
            )));
        }
        details.insert(c.uuid.clone(), values);
    }
    let kernel_bonds: Vec<String> = read("/sys/class/net/bonding_masters")
        .map(|s| {
            s.split_whitespace()
                .filter(|n| valid_ifname(n))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut names: HashSet<String> = kernel_bonds.iter().cloned().collect();
    for c in connections.iter().filter(|c| c.kind == "bond") {
        if let Some(i) = details
            .get(&c.uuid)
            .and_then(|d| field(d, &["connection.interface-name"]))
        {
            names.insert(i.to_owned());
        }
    }
    let kernel = names
        .iter()
        .filter(|n| valid_ifname(n))
        .filter_map(|n| {
            read(&format!("/proc/net/bonding/{n}")).map(|t| {
                let mut k = parse_proc(&t);
                if k.mode == Some(Mode::Lacp) {
                    // /proc hides PDU records from unprivileged applications.
                    // The read-only bonding attributes expose each port's state.
                    let numeric =
                        |path: String| read(&path).and_then(|v| v.trim().parse::<u32>().ok());
                    if k.aggregator.is_none() {
                        k.aggregator = numeric(format!("/sys/class/net/{n}/bonding/ad_aggregator"))
                            .filter(|id| *id > 0);
                    }
                    for slave in k.slaves.iter_mut().filter(|s| valid_ifname(&s.device)) {
                        let base = format!("/sys/class/net/{}/bonding_slave", slave.device);
                        let state = |name| {
                            numeric(format!("{base}/ad_{name}_oper_port_state"))
                                .and_then(|s| u8::try_from(s).ok())
                        };
                        slave.actor_state = state("actor").or(slave.actor_state);
                        slave.partner_state = state("partner").or(slave.partner_state);
                        slave.aggregator =
                            numeric(format!("{base}/ad_aggregator_id")).or(slave.aggregator);
                    }
                }
                (n.clone(), k)
            })
        })
        .collect();
    let sys = devices
        .iter()
        .map(|d| (d.device.clone(), sys_info(&d.device)))
        .collect();
    let mut default_devices = HashSet::new();
    for family in ["-4", "-6"] {
        if let Ok(t) = run("ip", &[family, "-o", "route", "show", "default"]) {
            default_devices.extend(parse_default_devices(&t));
        }
    }
    Ok(Raw {
        devices,
        connections,
        details,
        kernel,
        sys,
        kernel_bonds,
        default_devices,
    })
}

#[cfg(test)]
mod tests;

#[cfg(not(windows))]
pub mod vlans;
