//! Read-only IF-MIB and BRIDGE-MIB checks on one explicitly selected SNMPv3 agent.
mod agent;
mod policy;
pub use agent::{Poll, Session};
pub use policy::{Aggregation, LagNotice, LagSource, Membership};
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, SocketAddr},
    time::Instant,
};
use zeroize::Zeroize;

pub const MAX_PORTS: usize = 16;
pub const TABLE_LIMIT: usize = 512;

#[derive(Default, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    #[default]
    Standard,
    UniFi,
}

impl Profile {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "SNMPv3 · SHA-256 / AES-128",
            Self::UniFi => "UniFi · SHA / AES-128",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Address,
    Port,
    Username,
    Password,
    UniFiPassword,
    Indices,
    Vlan,
    Transport,
    Timeout,
    Authentication,
    Engine,
    Denied,
    Format,
    Missing,
    NoInterfaces,
    NotLearned,
    Changed,
}

impl Problem {
    pub fn suggest_unifi(self, profile: Profile) -> bool {
        profile == Profile::Standard && matches!(self, Self::Authentication | Self::Timeout)
    }

    pub fn message_for(self, profile: Profile) -> &'static str {
        match (self, profile) {
            (Self::Authentication, Profile::Standard) => {
                "Could not verify SNMPv3 with SHA-256 and AES-128. Check both passphrases. For a UniFi switch, choose UniFi and use its single SNMPv3 password."
            }
            (Self::Authentication, Profile::UniFi) => {
                "Could not verify UniFi SNMPv3. Use the SNMPv3 username and one password from UniFi Network. Check that the address belongs to the switch and SNMPv3 is enabled."
            }
            (Self::Timeout, Profile::Standard) => {
                "No SNMPv3 reply. Check the address, UDP port and allowed management network. For a UniFi switch, choose the UniFi profile."
            }
            (Self::Timeout, Profile::UniFi) => {
                "No UniFi SNMPv3 reply. Check the switch IP, UDP port and management network. Confirm SNMPv3 is enabled and the switch supports it."
            }
            _ => self.message(),
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::Address => "Enter one switch IP address.",
            Self::Port => "Enter a UDP port from 1 to 65535.",
            Self::Username => "Enter an SNMPv3 username of 1 to 32 bytes.",
            Self::UniFiPassword => "Enter the UniFi SNMPv3 password (at least 8 bytes).",
            Self::Password => "Both SNMPv3 passphrases must contain at least 8 bytes.",
            Self::Vlan => "Enter a VLAN ID from 1 through 4094, or leave the VLAN blank.",
            Self::Indices => "Select up to 16 distinct interface indices, separated by commas.",
            Self::Transport => {
                "Could not reach this switch. Check the address, VPN and network path."
            }
            Self::Timeout => {
                "No SNMPv3 reply. Check the switch address, UDP port, credentials and allowed management network."
            }
            Self::Engine => {
                "The switch’s SNMP engine identity or clock changed. Confirm the switch address, then reconnect to synchronize the session."
            }
            Self::Authentication => {
                "SNMPv3 verification failed. Check the username, password and profile. For UniFi use SHA / AES-128."
            }
            Self::Denied => {
                "The agent denied the request. Check read access to IF-MIB and sysUpTime."
            }
            Self::Format => "The agent returned an incomplete or unexpected response.",
            Self::NoInterfaces => {
                "The switch did not expose a usable interface list. Check IF-MIB access and device support, or enter a known ifIndex."
            }
            Self::Missing => {
                "No data for this interface. Verify the index and IF-MIB read permissions."
            }
            Self::NotLearned => {
                "No learned port for this adapter in the selected table. Check recent traffic and BRIDGE-MIB access. For per-VLAN tables, enter the VLAN ID and allow Q-BRIDGE-MIB reads."
            }
            Self::Changed => "The network changed. Check the switch address and reconnect.",
        }
    }
}

// This type can be serialized only for the system credential store. It must
// never be included in ordinary settings, diagnostic reports or debug logs.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    #[serde(default)]
    pub profile: Profile,
    pub address: String,
    pub port: String,
    pub username: String,
    pub auth: String,
    pub privacy: String,
    pub indices: String,
}

impl Default for Login {
    fn default() -> Self {
        Self {
            profile: Profile::default(),
            address: String::new(),
            port: "161".into(),
            username: String::new(),
            auth: String::new(),
            privacy: String::new(),
            indices: String::new(),
        }
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.clear_passwords();
    }
}

impl Login {
    pub fn endpoint(&self) -> Result<SocketAddr, Problem> {
        let address: IpAddr = self.address.trim().parse().map_err(|_| Problem::Address)?;
        if !super::unicast(address) {
            return Err(Problem::Address);
        }
        let port = self
            .port
            .trim()
            .parse()
            .ok()
            .filter(|p| *p != 0)
            .ok_or(Problem::Port)?;
        if self.username.trim().is_empty()
            || self.username.len() > 32
            || self.username.chars().any(char::is_control)
        {
            return Err(Problem::Username);
        }
        match self.profile {
            Profile::UniFi if self.auth.len() < 8 => return Err(Problem::UniFiPassword),
            Profile::Standard if self.auth.len() < 8 || self.privacy.len() < 8 => {
                return Err(Problem::Password);
            }
            _ => {}
        }
        Ok(SocketAddr::new(address.to_canonical(), port))
    }

    // An empty selection means to follow the agent's entire interface table.
    // A malformed explicit selection must never expand to include other ports.
    pub fn selection(&self) -> Result<Vec<u32>, Problem> {
        if self.indices.is_empty() {
            return Ok(Vec::new());
        }
        self.indices()
    }

    pub fn indices(&self) -> Result<Vec<u32>, Problem> {
        let mut ports = Vec::new();
        for part in self.indices.split(',') {
            let index = part
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|i| (1..=i32::MAX as u32).contains(i))
                .ok_or(Problem::Indices)?;
            if ports.len() >= MAX_PORTS || ports.contains(&index) {
                return Err(Problem::Indices);
            }
            ports.push(index);
        }
        Ok(ports)
    }

    pub fn clear_passwords(&mut self) {
        self.auth.zeroize();
        self.privacy.zeroize();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cable {
    pub device: String,
    pub mac: [u8; 6],
}

impl Cable {
    #[cfg(windows)]
    pub fn local() -> Result<Vec<Self>, String> {
        Ok(super::windows::adapters()
            .into_iter()
            .filter_map(|a| a.cable)
            .collect())
    }

    #[cfg(not(windows))]
    pub fn local() -> Result<Vec<Self>, String> {
        Ok(super::lldp::read()?
            .cables
            .iter()
            .filter_map(|a| Self::from_info(&a.device, &a.info))
            .collect())
    }

    pub fn new(device: &str, mac: [u8; 6]) -> Option<Self> {
        (mac != [0; 6] && mac[0] & 1 == 0).then(|| Self {
            device: device.to_owned(),
            mac,
        })
    }
    pub fn label(&self) -> String {
        let [a, b, c, d, e, f] = self.mac;
        format!(
            "{} · {a:02X}:{b:02X}:{c:02X}:{d:02X}:{e:02X}:{f:02X}",
            self.device
        )
    }
    #[cfg(not(windows))]
    pub fn from_info(device: &str, info: &super::teaming::SysInfo) -> Option<Self> {
        if info.carrier != Some(true) || info.master.is_some() || !super::valid_ifname(device) {
            return None;
        }
        let bytes = info
            .mac
            .as_deref()?
            .split(':')
            .map(|s| u8::from_str_radix(s, 16))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        Self::new(device, bytes.try_into().ok()?)
    }
    #[cfg(not(windows))]
    pub fn current(&self) -> bool {
        Self::from_info(&self.device, &super::teaming::sys_info(&self.device)).as_ref()
            == Some(self)
    }
    #[cfg(windows)]
    pub fn current(&self) -> bool {
        super::windows::adapters()
            .iter()
            .any(|a| a.cable.as_ref() == Some(self))
    }
}

#[derive(Debug)]
pub struct Interfaces {
    pub learned: Option<Box<Port>>,
    pub ports: Vec<(u32, String)>,
    pub capped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counter {
    High(u64),
    Low(u32),
}

#[derive(Clone, Debug, Default)]
pub struct Device {
    pub incomplete: bool,
    pub name: String,
    pub description: String,
    pub location: String,
    pub model: String,
    pub firmware: String,
    pub uptime: Option<u32>,
    pub power: Vec<Power>,
    pub vlans: std::collections::BTreeMap<u16, String>,
}

#[derive(Clone, Debug)]
pub struct Power {
    pub group: u32,
    pub budget: u32,
    pub used: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    pub kind: Option<u32>,
    pub mtu: Option<u32>,
    pub mac: Option<[u8; 6]>,
    pub connector: Option<bool>,
    pub duplex: Option<&'static str>,
    pub pvid: Option<u16>,
    pub vlans: Membership,
    pub lag: Aggregation,
    pub lag_members: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct Port {
    pub details: Details,
    pub index: u32,
    pub name: String,
    pub description: String,
    pub alias: String,
    pub admin: Option<i64>,
    pub oper: Option<i64>,
    pub speed: Option<u64>,
    pub at: Instant,
    pub uptime: Option<u32>,
    pub last_change: Option<u32>,
    pub discontinuity: Option<u32>,
    pub octets: [Option<Counter>; 2],
    pub errors: [Option<u32>; 2],
    pub discards: [Option<u32>; 2],
}

#[derive(Debug, Clone)]
pub struct Delta {
    pub mbps: [Option<f32>; 2],
    pub errors: [Option<u32>; 2],
    pub discards: [Option<u32>; 2],
}

impl Delta {
    pub fn has_loss(&self) -> bool {
        self.errors
            .iter()
            .chain(&self.discards)
            .flatten()
            .any(|n| *n > 0)
    }
}

fn rate(old: Counter, new: Counter, secs: f64, speed: Option<u64>) -> Option<f32> {
    let bytes = match (old, new) {
        (Counter::High(a), Counter::High(b)) => b.checked_sub(a)?,
        (Counter::Low(a), Counter::Low(b)) => {
            // A full wrap between two increasing 32-bit samples is otherwise invisible.
            if speed? as f64 * secs >= (u32::MAX as f64 + 1.) * 8. {
                return None;
            }
            u64::from(b.checked_sub(a)?)
        }
        _ => return None,
    };
    Some((bytes as f64 * 8. / secs / 1e6) as f32)
}

impl Port {
    pub fn delta(&self, old: &Self) -> Option<Delta> {
        let seconds = self.at.checked_duration_since(old.at)?.as_secs_f64();
        let elapsed = self.uptime?.checked_sub(old.uptime?)? as f64 / 100.;
        if !(0.5..=30.).contains(&seconds)
            || elapsed <= 0.
            || (elapsed - seconds).abs() > 2.
            || self.index != old.index
            || self.name != old.name
            || self.description != old.description
            || self.speed != old.speed
            || self.admin != old.admin
            || self.oper != old.oper
            || self.last_change != old.last_change
            || self.discontinuity != old.discontinuity
        {
            return None;
        }
        Some(Delta {
            mbps: std::array::from_fn(|i| {
                rate(old.octets[i]?, self.octets[i]?, elapsed, self.speed)
            }),
            errors: std::array::from_fn(|i| self.errors[i]?.checked_sub(old.errors[i]?)),
            discards: std::array::from_fn(|i| self.discards[i]?.checked_sub(old.discards[i]?)),
        })
    }

    pub fn is_up(&self) -> bool {
        self.oper == Some(1) && self.admin != Some(2)
    }

    pub fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.description
        } else {
            &self.name
        }
    }

    pub fn status(&self) -> &'static str {
        if self.admin == Some(2) {
            return "Disabled";
        }
        self.oper_label()
    }

    pub fn oper_label(&self) -> &'static str {
        match self.oper {
            Some(1) => "Up",
            Some(2) => "Down",
            Some(3) => "Testing",
            Some(5) => "Dormant",
            Some(6) => "Absent",
            Some(7) => "Lower layer down",
            _ => "Unknown",
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
