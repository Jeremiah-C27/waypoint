use super::observation::{
    PeerObservation, StatusObservation, is_usable_tailscale_ip, valid_identifier,
};
use crate::session::Health;
use std::net::{IpAddr, Ipv4Addr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ipv4Prefix {
    base: Ipv4Addr,
    bits: u8,
}

impl Ipv4Prefix {
    pub(super) fn parse(cidr: &str) -> Option<Self> {
        let (ip, bits) = cidr.split_once('/')?;
        let ip = ip.parse::<Ipv4Addr>().ok()?;
        let bits = bits.parse::<u8>().ok()?;
        let minimum = match ip.octets() {
            [10, ..] => 8,
            [172, 16..=31, ..] => 12,
            [192, 168, ..] => 16,
            _ => return None,
        };
        if !(minimum..=32).contains(&bits) {
            return None;
        }
        let mask = u32::MAX << (32 - bits);
        let raw = u32::from(ip);
        if raw & mask != raw {
            return None;
        }
        let last = Ipv4Addr::from(raw | !mask);
        if !last.is_private() {
            return None;
        }
        Some(Self { base: ip, bits })
    }

    fn mask(self) -> u32 {
        u32::MAX << (32 - self.bits)
    }

    pub(super) fn contains(self, ip: Ipv4Addr) -> bool {
        (u32::from(ip) & self.mask()) == u32::from(self.base)
    }

    pub(super) fn contains_host(self, ip: Ipv4Addr) -> bool {
        if !ip.is_private() || !self.contains(ip) {
            return false;
        }
        if self.bits < 31 {
            let host_mask = u32::MAX >> self.bits;
            let offset = u32::from(ip) & host_mask;
            if offset == 0 || offset == host_mask {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RouteScope {
    pub(super) subnet: Ipv4Prefix,
    pub(super) router_id: String,
    pub(super) target: Ipv4Addr,
}

impl RouteScope {
    pub(super) fn is_valid(&self) -> bool {
        valid_identifier(&self.router_id) && self.subnet.contains_host(self.target)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrefixClaim {
    Online(usize),
    Offline(usize),
    Invalid,
    Contested,
}

impl PrefixClaim {
    fn owned_by(self, peer_idx: usize) -> bool {
        matches!(self, Self::Online(owner) | Self::Offline(owner) if owner == peer_idx)
    }
}

fn longest_match(
    status: &StatusObservation,
    target: Ipv4Addr,
) -> Option<(Ipv4Prefix, PrefixClaim)> {
    let mut best: Option<(Ipv4Prefix, PrefixClaim)> = None;
    for (index, peer) in status.peers.iter().enumerate() {
        for route in &peer.routes {
            let Some(prefix) = Ipv4Prefix::parse(route) else {
                continue;
            };
            if !prefix.contains(target) {
                continue;
            }
            if let Some((current, owner)) = &mut best {
                if current.bits == prefix.bits && !owner.owned_by(index) {
                    *owner = PrefixClaim::Contested;
                }
                if current.bits >= prefix.bits {
                    continue;
                }
            }
            let claim = if !valid_identifier(&peer.router_id) {
                PrefixClaim::Invalid
            } else if peer.online {
                PrefixClaim::Online(index)
            } else {
                PrefixClaim::Offline(index)
            };
            best = Some((prefix, claim));
        }
    }
    best
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AttributedRoute {
    pub(super) subnet: Ipv4Prefix,
    pub(super) router_id: String,
    pub(super) router_ip: IpAddr,
    pub(super) account_ip: IpAddr,
    pub(super) target: Ipv4Addr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RouteError {
    RouterOffline,
    Unavailable,
}

impl RouteError {
    pub(super) fn into_health(self) -> Health {
        match self {
            Self::RouterOffline => Health::Offline,
            Self::Unavailable => Health::Unavailable,
        }
    }
}

fn peer_ips(peer: &PeerObservation) -> Vec<IpAddr> {
    let mut ips = Vec::new();
    for &addr in &peer.addresses {
        let canonical = addr.to_canonical();
        if !ips.contains(&canonical) {
            ips.push(canonical);
        }
    }
    if let Ok(primary) = peer.ip.parse::<IpAddr>() {
        let canonical = primary.to_canonical();
        if !ips.contains(&canonical) {
            ips.push(canonical);
        }
    }
    ips
}

fn unique_router_identity(status: &StatusObservation, peer_idx: usize) -> bool {
    let router = &status.peers[peer_idx];
    let router_ips = peer_ips(router);
    if router_ips.is_empty() {
        return false;
    }
    if let Ok(self_ip) = status.ip.parse::<IpAddr>()
        && router_ips.contains(&self_ip.to_canonical())
    {
        return false;
    }
    for (idx, other) in status.peers.iter().enumerate() {
        if idx == peer_idx {
            continue;
        }
        if other.router_id == router.router_id {
            return false;
        }
        if router_ips.iter().any(|&ip| other.claims_ip(ip)) {
            return false;
        }
    }
    true
}

pub(super) fn attribute_route(
    status: &StatusObservation,
    scope: &RouteScope,
) -> Result<AttributedRoute, RouteError> {
    if !scope.is_valid() {
        return Err(RouteError::Unavailable);
    }
    let target_ip = IpAddr::V4(scope.target);
    if status
        .ip
        .parse::<IpAddr>()
        .is_ok_and(|ip| ip.to_canonical() == target_ip)
    {
        return Err(RouteError::Unavailable);
    }
    if status.peers.iter().any(|peer| peer.claims_ip(target_ip)) {
        return Err(RouteError::Unavailable);
    }
    let Some((matched_prefix, claim)) = longest_match(status, scope.target) else {
        return Err(RouteError::Unavailable);
    };
    match claim {
        PrefixClaim::Contested | PrefixClaim::Invalid => Err(RouteError::Unavailable),
        PrefixClaim::Offline(peer_idx) => {
            let router = &status.peers[peer_idx];
            if matched_prefix == scope.subnet
                && router.router_id == scope.router_id
                && unique_router_identity(status, peer_idx)
            {
                Err(RouteError::RouterOffline)
            } else {
                Err(RouteError::Unavailable)
            }
        }
        PrefixClaim::Online(peer_idx) => {
            let router = &status.peers[peer_idx];
            let Some(router_ip) = router.primary_ip() else {
                return Err(RouteError::Unavailable);
            };
            if !is_usable_tailscale_ip(router_ip)
                || matched_prefix != scope.subnet
                || router.router_id != scope.router_id
                || !unique_router_identity(status, peer_idx)
            {
                return Err(RouteError::Unavailable);
            }
            Ok(AttributedRoute {
                subnet: matched_prefix,
                router_id: router.router_id.clone(),
                router_ip,
                account_ip: status.ip.parse().map_err(|_| RouteError::Unavailable)?,
                target: scope.target,
            })
        }
    }
}
