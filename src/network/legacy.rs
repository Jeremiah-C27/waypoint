use super::{Checks, Outcome, Probe, format_pct};
pub use super::{Job, Site};
use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr},
    time::Instant,
};

pub fn profiles() -> Option<Vec<Site>> {
    super::profiles().ok()
}

pub fn toggle(site: Site) -> &'static str {
    let outcome = if site.active {
        super::disconnect(&site.uuid)
    } else {
        super::connect(&site.uuid)
    };
    match (outcome, site.active) {
        (Outcome::Done(_), true) => "VPN deactivated",
        (Outcome::Done(_), false) => "VPN activated",
        (Outcome::Failed(_), _) => "Request failed. Check permissions and your VPN settings.",
    }
}

#[derive(Clone, Default)]
pub struct Link {
    pub device: String,
    pub address: String,
    pub gateway: Option<Ipv4Addr>,
    pub wifi: Option<String>,
}

pub fn link() -> Link {
    let link = super::link();
    Link {
        address: link.address4.unwrap_or_default(),
        gateway: match link.gateway4 {
            Some(IpAddr::V4(gw)) => Some(gw),
            _ => None,
        },
        wifi: link.wifi.and_then(|w| w.dbm).map(|d| format!("{d} dBm")),
        device: link.device,
    }
}

#[derive(Default)]
pub struct Traffic {
    inner: super::Traffic,
    pub samples: VecDeque<(Instant, [f32; 2])>,
}

impl Traffic {
    pub fn sample(&mut self, device: &str) {
        self.inner.sample(device);
        self.samples = self
            .inner
            .series()
            .iter()
            .map(|s| (s.at, [s.down_mbps, s.up_mbps]))
            .collect();
    }
}

#[derive(Default)]
pub struct Report {
    pub latency: String,
    pub loss: String,
    pub dns: String,
}

pub fn diagnose(gateway: Option<Ipv4Addr>) -> Report {
    let link = super::Link {
        gateway4: gateway.map(IpAddr::V4),
        ..super::Link::default()
    };
    let Checks {
        gateway, dns_ms, ..
    } = super::checks(&link, false);
    let (latency, loss) = match gateway {
        Probe::Ok(p) => (format!("{:.1} ms", p.avg_ms), format_pct(p.loss_pct)),
        Probe::Failed(e) => (e, "Unavailable".into()),
    };
    Report {
        latency,
        loss,
        dns: match dns_ms {
            Probe::Ok(ms) => format!("{ms:.0} ms"),
            Probe::Failed(_) => "Unavailable".into(),
        },
    }
}
