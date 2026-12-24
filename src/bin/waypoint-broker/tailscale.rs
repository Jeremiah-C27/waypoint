use super::session::{Check, Health, Site};

type Id = (&'static str, &'static str, u32);
type Claim = (u32, u8, &'static str);

struct View {
    pinned: Id,
    live: Id,
    target: u32,
    approved: Claim,
    up: bool,
    cancelled: bool,
    claims: &'static [Claim],
    service: Health,
}

const PREFIX: u32 = 0x0a14_0000;
const HOST: u32 = 0x0a14_0008;
const NORTH: &[Claim] = &[(PREFIX, 16, "north")];
const SOUTH: &[Claim] = &[(PREFIX, 16, "south")];

fn view(site: Site) -> View {
    match site {
        Site::FixtureNorth => View {
            pinned: ("n-node", "n-net", 1),
            live: ("n-node", "n-net", 1),
            target: HOST,
            approved: (PREFIX, 16, "north"),
            up: true,
            cancelled: false,
            claims: NORTH,
            service: Health::Healthy,
        },
        Site::FixtureSouth => View {
            pinned: ("s-node", "s-net", 2),
            live: ("s-node", "s-net", 2),
            target: HOST,
            approved: (PREFIX, 16, "south"),
            up: true,
            cancelled: false,
            claims: SOUTH,
            service: Health::Unavailable,
        },
    }
}

fn covers((net, bits, _): Claim, ip: u32) -> bool {
    (1..=32).contains(&bits) && (ip ^ net) & (u32::MAX << (32 - bits)) == 0
}

fn bound(view: &View) -> bool {
    if view.target != HOST || view.pinned != view.live || view.cancelled || !view.up {
        return false;
    }
    let mut owner = None;
    for claim in view.claims {
        if covers(*claim, view.target) {
            if owner.is_some() {
                return false;
            }
            owner = Some(*claim);
        }
    }
    owner == Some(view.approved)
}

fn health(view: &View, check: Check) -> Health {
    if !bound(view) {
        return Health::Unavailable;
    }
    match check {
        Check::ConnectionHealth | Check::RouteStatus => Health::Healthy,
        Check::ServiceHealth => view.service,
        _ => Health::Unavailable,
    }
}

pub(super) fn preview(
    site: super::session::Site,
    check: super::session::Check,
) -> super::session::Health {
    health(&view(site), check)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_fixture_networks_bind_and_fail_closed() {
        for check in [
            Check::ConnectionHealth,
            Check::RouteStatus,
            Check::ServiceHealth,
        ] {
            assert_eq!(preview(Site::FixtureNorth, check), Health::Healthy);
        }
        assert_eq!(
            preview(Site::FixtureSouth, Check::ConnectionHealth),
            Health::Healthy
        );
        assert_eq!(
            preview(Site::FixtureSouth, Check::RouteStatus),
            Health::Healthy
        );
        assert_eq!(
            preview(Site::FixtureSouth, Check::ServiceHealth),
            Health::Unavailable
        );
        assert_eq!(
            preview(Site::FixtureNorth, Check::SiteHealth),
            Health::Unavailable
        );
        let mut north = view(Site::FixtureNorth);
        north.live = view(Site::FixtureSouth).live;
        assert_eq!(health(&north, Check::ConnectionHealth), Health::Unavailable);
        north = view(Site::FixtureNorth);
        north.claims = SOUTH;
        assert_eq!(health(&north, Check::RouteStatus), Health::Unavailable);
        north = view(Site::FixtureNorth);
        north.claims = &[];
        assert_eq!(health(&north, Check::RouteStatus), Health::Unavailable);
        north = view(Site::FixtureNorth);
        north.approved = (PREFIX, 16, "south");
        assert_eq!(health(&north, Check::ServiceHealth), Health::Unavailable);
        north = view(Site::FixtureNorth);
        north.cancelled = true;
        assert_eq!(health(&north, Check::ConnectionHealth), Health::Unavailable);
        north = view(Site::FixtureNorth);
        north.up = false;
        assert_eq!(health(&north, Check::ConnectionHealth), Health::Unavailable);
        const OVERLAP: &[Claim] = &[(PREFIX, 16, "north"), (PREFIX, 16, "south")];
        north = view(Site::FixtureNorth);
        north.claims = OVERLAP;
        assert_eq!(health(&north, Check::RouteStatus), Health::Unavailable);
    }
}
