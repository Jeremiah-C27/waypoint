use serde::Deserialize;
use std::net::IpAddr;

pub(super) const MAX_OBSERVATION_AGE_SECS: u64 = 7;
const MAX_IDENTIFIER_LEN: usize = 128;
const MAX_NAME_LEN: usize = 256;
const MAX_ROUTE_LEN: usize = 64;
const MAX_STATUS_JSON_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AccountIdentity {
    pub(super) account_id: String,
    pub(super) node_id: String,
    pub(super) tailnet_id: String,
    pub(super) user_id: u64,
}

impl AccountIdentity {
    pub(super) fn is_valid(&self) -> bool {
        valid_account_id(&self.account_id)
            && valid_identifier(&self.node_id)
            && valid_identifier(&self.tailnet_id)
            && self.user_id != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BackendState {
    Running,
    Stopped,
    NeedsLogin,
    NeedsMachineAuth,
    Starting,
    InUseOtherUser,
    Unavailable,
}

impl BackendState {
    pub(super) fn parse(value: &str) -> Self {
        match value {
            "Running" => Self::Running,
            "Stopped" => Self::Stopped,
            "NeedsLogin" => Self::NeedsLogin,
            "NeedsMachineAuth" => Self::NeedsMachineAuth,
            "Starting" | "NoState" => Self::Starting,
            "InUseOtherUser" => Self::InUseOtherUser,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct PeerObservation {
    #[serde(default)]
    pub(super) addresses: Vec<IpAddr>,
    #[serde(default, rename = "RouterID")]
    pub(super) router_id: String,
    #[serde(default)]
    pub(super) name: String,
    #[serde(default, rename = "IP")]
    pub(super) ip: String,
    pub(super) online: bool,
    #[serde(default)]
    pub(super) path: String,
    #[serde(default)]
    pub(super) routes: Vec<String>,
}

impl PeerObservation {
    pub(super) fn is_valid(&self) -> bool {
        let text_ok = valid_optional_text(&self.router_id, MAX_IDENTIFIER_LEN)
            && valid_optional_text(&self.name, MAX_NAME_LEN)
            && valid_optional_text(&self.path, MAX_IDENTIFIER_LEN)
            && self
                .routes
                .iter()
                .all(|r| valid_optional_text(r, MAX_ROUTE_LEN));
        if !text_ok || !self.addresses.iter().copied().all(is_usable_tailscale_ip) {
            return false;
        }
        if !self.ip.is_empty() {
            let Some(canonical) = parse_usable_ip(&self.ip) else {
                return false;
            };
            let listed = self.addresses.iter().any(|a| a.to_canonical() == canonical);
            if !self.addresses.is_empty() && !listed {
                return false;
            }
        }
        true
    }

    pub(super) fn primary_ip(&self) -> Option<IpAddr> {
        if !self.ip.is_empty() {
            self.ip.parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
        } else {
            self.addresses.first().copied().map(|ip| ip.to_canonical())
        }
    }

    pub(super) fn claims_ip(&self, ip: IpAddr) -> bool {
        let target = ip.to_canonical();
        let in_addresses = self.addresses.iter().any(|a| a.to_canonical() == target);
        let primary = self.ip.parse::<IpAddr>().ok().map(|ip| ip.to_canonical());
        in_addresses || primary == Some(target)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct StatusObservation {
    pub(super) state: String,
    #[serde(default)]
    pub(super) network: String,
    #[serde(default, rename = "IP")]
    pub(super) ip: String,
    #[serde(default)]
    pub(super) peers: Vec<PeerObservation>,
}

impl StatusObservation {
    pub(super) fn is_valid(&self) -> bool {
        valid_optional_text(&self.state, MAX_IDENTIFIER_LEN)
            && valid_optional_text(&self.network, MAX_NAME_LEN)
            && valid_optional_text(&self.ip, MAX_ROUTE_LEN)
            && (self.ip.is_empty() || parse_usable_ip(&self.ip).is_some())
            && self.peers.iter().all(PeerObservation::is_valid)
    }

    pub(super) fn has_running_endpoints(&self) -> bool {
        !self.network.is_empty() && parse_usable_ip(&self.ip).is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AccountObservation {
    pub(super) identity: AccountIdentity,
    pub(super) session_active: bool,
    pub(super) crashed: bool,
    pub(super) observed_at: u64,
    pub(super) status: StatusObservation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ObservationError {
    Unavailable,
    Malformed,
}

impl AccountObservation {
    pub(super) fn from_helper_json(
        identity: AccountIdentity,
        session_active: bool,
        crashed: bool,
        observed_at: u64,
        raw_status_json: &str,
    ) -> Result<Self, ObservationError> {
        if raw_status_json.len() > MAX_STATUS_JSON_BYTES {
            return Err(ObservationError::Malformed);
        }
        let Ok(status) = serde_json::from_str::<StatusObservation>(raw_status_json) else {
            return Err(ObservationError::Malformed);
        };
        Ok(Self {
            identity,
            session_active,
            crashed,
            observed_at,
            status,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ParallelSnapshot {
    pub(super) captured_at: u64,
    pub(super) accounts: Vec<AccountObservation>,
}

pub(super) fn is_usable_tailscale_ip(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && !matches!(ip, IpAddr::V4(v4) if v4.is_broadcast() || v4.is_link_local())
}

fn parse_usable_ip(value: &str) -> Option<IpAddr> {
    value
        .parse::<IpAddr>()
        .ok()
        .map(|ip| ip.to_canonical())
        .filter(|&ip| is_usable_tailscale_ip(ip))
}

pub(super) fn valid_account_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_IDENTIFIER_LEN
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn valid_optional_text(value: &str, max_len: usize) -> bool {
    value.len() <= max_len && !value.chars().any(char::is_control)
}

pub(super) fn select_account<'a>(
    accounts: &'a [AccountObservation],
    pinned: &AccountIdentity,
) -> Option<&'a AccountObservation> {
    let mut matched = None;
    for observation in accounts {
        let same_account = observation.identity.account_id == pinned.account_id;
        let same_node = observation.identity.node_id == pinned.node_id;
        if same_account || same_node {
            if observation.identity != *pinned || matched.is_some() {
                return None;
            }
            matched = Some(observation);
        }
    }
    matched
}
