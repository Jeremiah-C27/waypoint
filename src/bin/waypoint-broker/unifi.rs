//! Synthetic source for the Site Manager health contract. The preview has
//! no live source, network client or credential path.
#[path = "../../network/teleport/direct/provider/record.rs"]
mod record;

use super::session::{Check, Health, Site};
use record::{Binding, Fault, Link, Node, Outcome, Record, decode};

const NORTH: Binding<'static> = Binding {
    org: "org-n",
    console: "con-n",
    site: "con-n",
    gateway: "gw-n",
    device: "dev-n",
};
const SOUTH: Binding<'static> = Binding {
    org: "org-s",
    console: "con-s",
    site: "con-s",
    gateway: "gw-s",
    device: "dev-s",
};

fn fixture(site: Site) -> (Binding<'static>, u64) {
    match site {
        Site::FixtureNorth => (NORTH, 12),
        Site::FixtureSouth => (SOUTH, 18),
    }
}

fn synthetic(site: Site, now: u64) -> Vec<u8> {
    let (binding, age) = fixture(site);
    let online = |id: &str| {
        Some(Node {
            id: id.to_owned(),
            link: Link::Online,
        })
    };
    serde_json::to_vec(&Outcome::Record(Record {
        org: binding.org.to_owned(),
        console: binding.console.to_owned(),
        site: binding.site.to_owned(),
        observed_at: now.saturating_sub(age),
        site_link: Link::Online,
        gateway: online(binding.gateway),
        device: online(binding.device),
    }))
    .unwrap_or_default()
}

fn observe(site: Site) -> Result<Record, Fault> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Fault::Clock)?
        .as_secs();
    decode(&synthetic(site, now), fixture(site).0, now)
}

fn grade(record: &Record, check: Check) -> Result<Health, Fault> {
    let link = match check {
        Check::SiteHealth => record.site_link,
        Check::GatewayHealth => record.gateway.as_ref().ok_or(Fault::Missing)?.link,
        Check::DeviceHealth => record.device.as_ref().ok_or(Fault::Missing)?.link,
        _ => return Err(Fault::Unavailable),
    };
    Ok(match link {
        Link::Online => Health::Healthy,
        Link::Offline => Health::Offline,
        Link::Unknown => Health::Unavailable,
    })
}

fn health(result: Result<Record, Fault>, check: Check) -> Health {
    result
        .and_then(|record| grade(&record, check))
        .unwrap_or_else(|fault| match fault {
            Fault::Denied | Fault::Expired => Health::Unauthorized,
            Fault::Limited => Health::RateLimited,
            Fault::Stale => Health::Stale,
            Fault::Unavailable
            | Fault::Missing
            | Fault::Mismatch
            | Fault::Unverified
            | Fault::Clock
            | Fault::Malformed => Health::Unavailable,
        })
}

pub(super) fn observation_time(site: Site) -> Option<u64> {
    observe(site).ok().map(|record| record.observed_at)
}

pub(super) fn preview(site: Site, check: Check) -> Health {
    health(observe(site), check)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const NOW: u64 = 1_700_000_000;
    const CHECKS: [Check; 3] = [Check::SiteHealth, Check::GatewayHealth, Check::DeviceHealth];

    fn north() -> Value {
        serde_json::from_slice(&synthetic(Site::FixtureNorth, NOW)).unwrap()
    }

    fn read(value: &Value) -> Result<Record, Fault> {
        decode(value.to_string().as_bytes(), NORTH, NOW)
    }

    #[test]
    fn preview_keeps_both_sites_healthy_and_rejects_other_checks() {
        for site in [Site::FixtureNorth, Site::FixtureSouth] {
            for check in CHECKS {
                assert_eq!(preview(site, check), Health::Healthy);
            }
            for check in [
                Check::ServiceHealth,
                Check::ConnectionHealth,
                Check::RouteStatus,
            ] {
                assert_eq!(preview(site, check), Health::Unavailable);
            }
            assert!(observation_time(site).is_some());
        }
        assert_eq!(read(&north()).unwrap().observed_at, NOW - 12);
    }

    #[test]
    fn records_stay_bound_to_organization_console_site_and_device_ids() {
        assert_eq!(
            decode(&synthetic(Site::FixtureSouth, NOW), NORTH, NOW),
            Err(Fault::Mismatch)
        );
        for path in [
            "/record/org",
            "/record/console",
            "/record/site",
            "/record/gateway/id",
            "/record/device/id",
        ] {
            let mut value = north();
            *value.pointer_mut(path).unwrap() = json!("other");
            assert_eq!(read(&value), Err(Fault::Mismatch), "{path}");
        }
        let mut value = north();
        value["record"]["org"] = json!("");
        assert_eq!(
            decode(
                value.to_string().as_bytes(),
                Binding { org: "", ..NORTH },
                NOW
            ),
            Err(Fault::Mismatch)
        );
    }

    #[test]
    fn records_reject_unapproved_fields_and_oversized_input() {
        for field in ["name", "address", "mac", "model", "networks", "key"] {
            for parent in ["/record", "/record/gateway", "/record/device"] {
                let mut value = north();
                value.pointer_mut(parent).unwrap()[field] = json!("fixture");
                assert_eq!(read(&value), Err(Fault::Malformed), "{parent}/{field}");
            }
        }
        let mut value = north();
        value["fault"] = json!("denied");
        assert_eq!(read(&value), Err(Fault::Malformed));
        assert_eq!(read(&json!({"fault":"server text"})), Err(Fault::Malformed));
        let mut padded = synthetic(Site::FixtureNorth, NOW);
        padded.resize(4097, b' ');
        assert_eq!(decode(&padded, NORTH, NOW), Err(Fault::Malformed));
    }

    #[test]
    fn freshness_is_checked_when_the_broker_reads() {
        for (observed, expected) in [
            (NOW - 300, Health::Healthy),
            (NOW - 301, Health::Stale),
            (NOW + 1, Health::Unavailable),
        ] {
            let mut value = north();
            value["record"]["observed_at"] = json!(observed);
            assert_eq!(health(read(&value), Check::SiteHealth), expected);
        }
    }

    #[test]
    fn typed_faults_never_look_like_a_device_state() {
        for (fault, expected) in [
            ("denied", Health::Unauthorized),
            ("expired", Health::Unauthorized),
            ("limited", Health::RateLimited),
            ("stale", Health::Stale),
            ("unavailable", Health::Unavailable),
            ("missing", Health::Unavailable),
            ("mismatch", Health::Unavailable),
            ("unverified", Health::Unavailable),
            ("clock", Health::Unavailable),
            ("malformed", Health::Unavailable),
        ] {
            for check in CHECKS {
                assert_eq!(health(read(&json!({"fault":fault})), check), expected);
            }
        }
    }

    #[test]
    fn links_are_reported_per_node() {
        for (link, expected) in [
            ("offline", Health::Offline),
            ("unknown", Health::Unavailable),
        ] {
            let mut value = north();
            value["record"]["gateway"]["link"] = json!(link);
            assert_eq!(health(read(&value), Check::SiteHealth), Health::Healthy);
            value["record"]["site_link"] = json!(link);
            assert_eq!(health(read(&value), Check::SiteHealth), expected);
            assert_eq!(health(read(&value), Check::GatewayHealth), expected);
            assert_eq!(health(read(&value), Check::DeviceHealth), Health::Healthy);
        }
        let mut value = north();
        value["record"]["device"] = Value::Null;
        assert_eq!(
            health(read(&value), Check::DeviceHealth),
            Health::Unavailable
        );
        assert_eq!(health(read(&value), Check::GatewayHealth), Health::Healthy);
    }
}
