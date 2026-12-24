use super::session::{Check, Health, Site};

const FRESH: u64 = 300;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    Open,
    Limited,
    Denied,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Link {
    Up,
    Down,
}

#[derive(Clone, Copy)]
struct Node {
    org: &'static str,
    console: &'static str,
    id: &'static str,
    gateway: bool,
    link: Link,
}

#[derive(Clone, Copy)]
struct Snap {
    org: &'static str,
    console: &'static str,
    device: &'static str,
    age: u64,
    gate: u16,
    link: Link,
    nodes: &'static [Node],
}

const NORTH_NODES: &[Node] = &[
    Node {
        org: "org-n",
        console: "con-n",
        id: "gw-n",
        gateway: true,
        link: Link::Up,
    },
    Node {
        org: "org-n",
        console: "con-n",
        id: "dev-n",
        gateway: false,
        link: Link::Up,
    },
    Node {
        org: "org-s",
        console: "con-s",
        id: "dev-s",
        gateway: false,
        link: Link::Down,
    },
];
const SOUTH_NODES: &[Node] = &[
    Node {
        org: "org-s",
        console: "con-s",
        id: "gw-s",
        gateway: true,
        link: Link::Up,
    },
    Node {
        org: "org-s",
        console: "con-s",
        id: "dev-s",
        gateway: false,
        link: Link::Up,
    },
    Node {
        org: "org-n",
        console: "con-n",
        id: "dev-n",
        gateway: false,
        link: Link::Down,
    },
];
const NORTH: Snap = Snap {
    org: "org-n",
    console: "con-n",
    device: "dev-n",
    age: 12,
    gate: 200,
    link: Link::Up,
    nodes: NORTH_NODES,
};
const SOUTH: Snap = Snap {
    org: "org-s",
    console: "con-s",
    device: "dev-s",
    age: 18,
    gate: 200,
    link: Link::Up,
    nodes: SOUTH_NODES,
};

pub(super) fn observation_time(site: Site) -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs()
        .checked_sub(fixture(site).age)
}

fn fixture(site: Site) -> Snap {
    match site {
        Site::FixtureNorth => NORTH,
        Site::FixtureSouth => SOUTH,
    }
}

fn scoped(snap: Snap, org: &str, console: &str) -> bool {
    snap.org == org && snap.console == console
}

fn node(snap: Snap, org: &str, console: &str, id: &str) -> Option<Node> {
    snap.nodes
        .iter()
        .copied()
        .find(|n| n.org == org && n.console == console && n.id == id)
}

fn grade(gate: u16, age: u64, link: Link) -> Health {
    let gate = match gate {
        200 => Gate::Open,
        401 | 403 => Gate::Denied,
        429 => Gate::Limited,
        _ => return Health::Unavailable,
    };
    match (gate, age > FRESH, link) {
        (Gate::Denied, _, _) => Health::Unauthorized,
        (Gate::Limited, _, _) => Health::RateLimited,
        (Gate::Open, true, _) => Health::Stale,
        (Gate::Open, false, Link::Down) => Health::Offline,
        (Gate::Open, false, Link::Up) => Health::Healthy,
    }
}

fn site_health(snap: Snap, org: &str, console: &str) -> Health {
    if scoped(snap, org, console) {
        grade(snap.gate, snap.age, snap.link)
    } else {
        Health::Unavailable
    }
}

fn gateway_health(snap: Snap, org: &str, console: &str) -> Health {
    if !scoped(snap, org, console) {
        return Health::Unavailable;
    }
    snap.nodes
        .iter()
        .copied()
        .find(|n| n.gateway && n.org == org && n.console == console)
        .map(|n| grade(snap.gate, snap.age, n.link))
        .unwrap_or(Health::Unavailable)
}

fn device_health(snap: Snap, org: &str, console: &str, id: &str) -> Health {
    if !scoped(snap, org, console) {
        return Health::Unavailable;
    }
    node(snap, org, console, id)
        .map(|n| grade(snap.gate, snap.age, n.link))
        .unwrap_or(Health::Unavailable)
}

pub(super) fn preview(
    site: super::session::Site,
    check: super::session::Check,
) -> super::session::Health {
    project(site, fixture(site), check)
}
fn project(site: Site, snap: Snap, check: Check) -> Health {
    let expected = fixture(site);
    if !scoped(snap, expected.org, expected.console) || expected.device != snap.device {
        return Health::Unavailable;
    }
    match check {
        Check::SiteHealth => site_health(snap, snap.org, snap.console),
        Check::GatewayHealth => gateway_health(snap, snap.org, snap.console),
        Check::DeviceHealth => device_health(snap, snap.org, snap.console, snap.device),
        _ => Health::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORTH_NAME: &str = "Office";
    const SOUTH_NAME: &str = "Office";
    static DOWN_NODES: [Node; 2] = [
        Node {
            org: "org-n",
            console: "con-n",
            id: "gw-n",
            gateway: true,
            link: Link::Down,
        },
        Node {
            org: "org-n",
            console: "con-n",
            id: "dev-n",
            gateway: false,
            link: Link::Down,
        },
    ];

    #[test]
    fn preview_keeps_north_and_south_sites_healthy_and_rejects_other_checks() {
        for site in [Site::FixtureNorth, Site::FixtureSouth] {
            assert_eq!(preview(site, Check::SiteHealth), Health::Healthy);
            assert_eq!(preview(site, Check::GatewayHealth), Health::Healthy);
            assert_eq!(preview(site, Check::DeviceHealth), Health::Healthy);
            assert_eq!(preview(site, Check::ServiceHealth), Health::Unavailable);
        }
    }

    #[test]
    fn duplicate_names_stay_isolated_by_organization_console_and_device_ids() {
        assert_eq!(NORTH_NAME, SOUTH_NAME);
        assert_eq!(
            project(Site::FixtureNorth, SOUTH, Check::SiteHealth),
            Health::Unavailable
        );
        assert_ne!(NORTH.org, SOUTH.org);
        assert_ne!(NORTH.console, SOUTH.console);
        assert_ne!(NORTH.device, SOUTH.device);
        assert!(node(NORTH, SOUTH.org, SOUTH.console, SOUTH.device).is_some());
        assert_eq!(
            site_health(NORTH, SOUTH.org, SOUTH.console),
            Health::Unavailable
        );
        assert_eq!(
            gateway_health(NORTH, SOUTH.org, SOUTH.console),
            Health::Unavailable
        );
        assert_eq!(
            device_health(NORTH, SOUTH.org, SOUTH.console, SOUTH.device),
            Health::Unavailable
        );
        assert_eq!(
            device_health(NORTH, NORTH.org, NORTH.console, SOUTH.device),
            Health::Unavailable
        );
        assert_eq!(
            device_health(SOUTH, SOUTH.org, SOUTH.console, NORTH.device),
            Health::Unavailable
        );
        assert_eq!(
            preview(Site::FixtureNorth, Check::DeviceHealth),
            Health::Healthy
        );
        assert_eq!(
            preview(Site::FixtureSouth, Check::DeviceHealth),
            Health::Healthy
        );
    }

    #[test]
    fn health_reports_freshness_and_access_failures() {
        let mut snap = NORTH;
        snap.age = FRESH + 1;
        assert_eq!(site_health(snap, snap.org, snap.console), Health::Stale);
        snap = NORTH;
        snap.gate = 429;
        assert_eq!(
            gateway_health(snap, snap.org, snap.console),
            Health::RateLimited
        );
        snap.gate = 403;
        assert_eq!(
            device_health(snap, snap.org, snap.console, snap.device),
            Health::Unauthorized
        );
        snap = NORTH;
        snap.link = Link::Down;
        assert_eq!(site_health(snap, snap.org, snap.console), Health::Offline);
        snap.nodes = &DOWN_NODES;
        assert_eq!(
            gateway_health(snap, snap.org, snap.console),
            Health::Offline
        );
        assert_eq!(
            device_health(snap, snap.org, snap.console, snap.device),
            Health::Offline
        );
        assert_eq!(
            device_health(NORTH, NORTH.org, NORTH.console, "missing"),
            Health::Unavailable
        );
    }
}
