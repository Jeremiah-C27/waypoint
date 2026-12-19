//! Desktop model for a single IPMI 2.0 controller. Only a Profile is
//! serializable to settings. A Login stays in memory while connected.
mod transport;
use serde::{Deserialize, Serialize};
use std::{
    net::IpAddr,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub cipher: u8,
    #[serde(default)]
    pub id: String,
}

impl Profile {
    pub fn new(
        name: &str,
        host: &str,
        port: &str,
        user: &str,
        cipher: u8,
    ) -> Result<Self, &'static str> {
        let host = host
            .trim()
            .parse::<IpAddr>()
            .map(|ip| ip.to_canonical().to_string())
            .unwrap_or_else(|_| host.trim().to_ascii_lowercase());
        let value = Self {
            name: if name.trim().is_empty() {
                host.clone()
            } else {
                name.trim().into()
            },
            host,
            port: port
                .trim()
                .parse()
                .map_err(|_| "Use a UDP port between 1 and 65535.")?,
            user: user.trim().into(),
            cipher,
            id: String::new(),
        };
        value.validate()?;
        Ok(value)
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if !super::destination::valid_host(&self.host) || self.host.len() > 254 {
            return Err(
                "Enter a single management hostname or IP address, without a URL or subnet.",
            );
        }
        if self.port == 0 {
            return Err("Use a UDP port between 1 and 65535.");
        }
        if self.name.trim().is_empty()
            || (self.name != self.host && self.name.chars().count() > 64)
            || self.name.chars().any(char::is_control)
        {
            return Err("Enter a server name of up to 64 characters.");
        }
        if self.user.trim().is_empty()
            || self.user.len() > 16
            || self.user.chars().any(char::is_control)
        {
            return Err("The IPMI username must be 1 to 16 bytes.");
        }
        if !matches!(self.cipher, 3 | 17) {
            return Err("Select an encrypted IPMI cipher suite.");
        }
        if !self.id.is_empty() && !valid_id(&self.id) {
            return Err("The saved controller ID is invalid.");
        }
        Ok(())
    }

    pub fn account(&self) -> String {
        use std::fmt::Write;
        // Credential Manager compares target names without regard to case,
        // while the BMC can distinguish two usernames that differ by case.
        let mut target = format!("[{}]:{}/{}/", self.host, self.port, self.cipher);
        for byte in self.user.bytes() {
            let _ = write!(target, "{byte:02x}");
        }
        target
    }
    pub fn endpoint(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        format!("{}@{}:{}", self.user, host, self.port)
    }
    pub fn label(&self) -> String {
        format!("{} · {}", self.name, self.endpoint())
    }
}

pub fn invalid_password(secret: &str) -> bool {
    secret.is_empty() || secret.len() > 20 || secret.chars().any(char::is_control)
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && !id.bytes().all(|b| b == b'0')
        && !id.bytes().all(|b| b == b'f')
}

pub struct Login {
    pub profile: Profile,
    password: Zeroizing<String>,
}
impl Login {
    pub fn new(profile: Profile, password: Zeroizing<String>) -> Result<Self, &'static str> {
        profile.validate()?;
        if invalid_password(&password) {
            return Err("Enter an IPMI password of 1 to 20 bytes without control characters.");
        }
        Ok(Self { profile, password })
    }
    pub fn save_password(&self) -> Result<(), &'static str> {
        entry(&self.profile)?
            .set_password(&self.password)
            .map_err(|_| KEYRING)?;
        if !load_password(&self.profile).is_ok_and(|saved| saved == self.password) {
            return Err("Could not verify the saved IPMI password. Check the system keyring.");
        }
        Ok(())
    }
}
const KEYRING: &str = "Unlock the system keyring or Windows Credential Manager and try again.";
fn entry(p: &Profile) -> Result<keyring::Entry, &'static str> {
    p.validate()?;
    keyring::Entry::new("com.astra.waypoint.ipmi.v1", &p.account()).map_err(|_| KEYRING)
}
pub fn load_password(p: &Profile) -> Result<Zeroizing<String>, &'static str> {
    let pw = Zeroizing::new(entry(p)?.get_password().map_err(|e| match e {
        keyring::Error::NoEntry => "There is no saved password for this account.",
        _ => KEYRING,
    })?);
    if invalid_password(&pw) {
        return Err("The saved password is invalid. Enter it again.");
    }
    Ok(pw)
}
pub fn forget_password(p: &Profile) -> Result<(), &'static str> {
    match entry(p)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(KEYRING),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tab {
    #[default]
    Overview,
    Sensors,
    Events,
    Inventory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    On,
    Soft,
    Off,
    Cycle,
    Reset,
    Identify,
}

impl Action {
    pub fn allowed(self, s: &Summary) -> bool {
        valid_id(&s.id)
            && match self {
                Self::Identify => true,
                Self::On => !s.on,
                _ => s.on,
            }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::On => "Power on",
            Self::Soft => "Graceful shutdown",
            Self::Off => "Force off",
            Self::Cycle => "Power cycle",
            Self::Reset => "Hard reset",
            Self::Identify => "Identify for 15s",
        }
    }
    pub fn detail(self) -> &'static str {
        match self {
            Self::On => "Start this server.",
            Self::Soft => {
                "Ask the operating system to shut down. The OS must handle the power button event."
            }
            Self::Off => {
                "Cut power immediately. Unsaved work will be lost and files may be damaged."
            }
            Self::Cycle => {
                "Cut power and turn the server back on. Unsaved work will be lost and files may be damaged."
            }
            Self::Reset => {
                "Reset immediately without shutting down the OS. Unsaved work will be lost."
            }
            Self::Identify => {
                "Ask the chassis to signal its location for 15 seconds. The server stays in its current power state."
            }
        }
    }
    pub fn disruptive(self) -> bool {
        matches!(self, Self::Off | Self::Cycle | Self::Reset)
    }
}

pub struct Confirmation {
    pub action: Action,
    profile: Profile,
    id: String,
    on: bool,
    created: Instant,
}
impl Confirmation {
    pub fn new(action: Action, profile: &Profile, s: &Summary) -> Self {
        Self {
            action,
            profile: profile.clone(),
            id: s.id.clone(),
            on: s.on,
            created: Instant::now(),
        }
    }
    pub fn expired(&self) -> bool {
        self.created.elapsed() >= Duration::from_secs(60)
    }
    pub fn matches(&self, p: &Profile, s: &Summary, typed: &str) -> bool {
        !self.expired()
            && &self.profile == p
            && self.action.allowed(s)
            && self.id == s.id
            && self.on == s.on
            && (!self.action.disruptive() || typed.trim().eq_ignore_ascii_case(&p.host))
    }
}

#[derive(Serialize, Clone, Copy)]
#[serde(untagged)]
pub enum Operation {
    Read(Tab),
    Control(Action),
}

#[derive(Default, Deserialize)]
pub struct Summary {
    pub id: String,
    pub on: bool,
    pub faults: Vec<String>,
    pub fields: Vec<Field>,
}
#[derive(Deserialize)]
pub struct Field {
    pub name: String,
    pub value: String,
}
#[derive(Deserialize)]
pub struct Sensor {
    pub name: String,
    pub kind: String,
    pub value: String,
    pub status: String,
}
impl Sensor {
    pub fn attention(&self) -> bool {
        matches!(
            self.status.as_str(),
            "lnc" | "lcr" | "lnr" | "unc" | "ucr" | "unr"
        )
    }
}
#[derive(Deserialize)]
pub struct Event {
    pub id: u16,
    pub time: String,
    pub source: String,
    pub detail: String,
    pub severity: String,
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Reply {
    error: Option<Problem>,
    view: Option<Tab>,
    pub summary: Option<Summary>,
    pub sensors: Vec<Sensor>,
    pub events: Vec<Event>,
    pub inventory: Vec<Field>,
    pub partial: bool,
    pub accepted: bool,
}

impl Reply {
    fn parse(raw: &[u8], committed: bool, op: Operation) -> Result<Self, Problem> {
        let invalid = if committed {
            Problem::Uncertain
        } else {
            Problem::InvalidResponse
        };
        let result: Self = serde_json::from_slice(raw).map_err(|_| invalid)?;
        if let Some(e) = result.error {
            return Err(
                if committed && !matches!(e, Problem::Permission | Problem::Unsupported) {
                    Problem::Uncertain
                } else {
                    e
                },
            );
        }
        let expected = match op {
            Operation::Read(tab) => Some(tab),
            Operation::Control(_) => None,
        };
        if expected != result.view
            || committed != expected.is_none()
            || result.accepted != committed
            || result.summary.is_some() != (expected == Some(Tab::Overview))
            || (!result.sensors.is_empty() && expected != Some(Tab::Sensors))
            || (!result.events.is_empty() && expected != Some(Tab::Events))
            || result.inventory.is_empty() == (expected == Some(Tab::Inventory))
            || result.sensors.len() > 512
            || result.events.len() > 64
            || result
                .summary
                .as_ref()
                .is_some_and(|s| !s.id.is_empty() && !valid_id(&s.id))
        {
            return Err(invalid);
        }
        Ok(result)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    Invalid,
    Missing,
    InvalidResponse,
    Dns,
    Permission,
    Cipher,
    Authentication,
    Unreachable,
    Timeout,
    Unsupported,
    Read,
    Changed,
    Cancelled,
    Network,
    Inventory,
    Uncertain,
}
impl Problem {
    pub fn message(self) -> &'static str {
        match self {
            Self::Invalid => "Check the controller address, username, password and cipher suite.",
            Self::Dns => "The management hostname did not resolve to a usable IP address.",
            Self::Missing => {
                "The IPMI component is missing or has changed. Extract the complete Waypoint package beside the application."
            }
            Self::InvalidResponse => {
                "The IPMI component returned an unexpected response. Check the installed build."
            }
            Self::Permission => {
                "The controller denied this operation. Check IPMI user privileges and LAN access."
            }
            Self::Cipher => {
                "Could not negotiate the selected cipher. Check the suites enabled on the controller. Use Suite 3 only if the server requires it."
            }
            Self::Authentication => {
                "The controller rejected sign-in. Check the username, password and IPMI LAN access."
            }
            Self::Unreachable => {
                "Cannot reach the management address. Check the management network, VPN and UDP port."
            }
            Self::Timeout => {
                "The controller timed out. Check the BMC address, UDP port and IPMI over LAN setting."
            }
            Self::Unsupported => "The controller does not support this operation.",
            Self::Read => {
                "The controller did not complete this request. Check IPMI 2.0 support and account privileges."
            }
            Self::Changed => {
                "The controller ID or power state changed. Reconnect and review this server before continuing."
            }
            Self::Network => "The network changed. Reconnect to the server to continue.",
            Self::Cancelled => "Request cancelled.",
            Self::Inventory => {
                "This controller returned no built-in FRU inventory. The other views remain available."
            }
            Self::Uncertain => {
                "The controller might have received the power or identify request. Check the server before retrying. Waypoint did not repeat it."
            }
        }
    }
}

pub use transport::{helper, request, resolve};

#[cfg(test)]
mod tests;
