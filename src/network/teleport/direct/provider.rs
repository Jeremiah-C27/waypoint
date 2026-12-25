//! Read-only Site Manager health from inventory Waypoint already holds.
//! It makes no request and never reads a key, a route or tunnel state.
pub mod record;

use super::{
    Console,
    background::Read,
    inventory::{DeviceKind, Inventory, Status},
};
use record::{Binding, Fault, Link, Node, Outcome, Record};

pub fn export(
    inventory: &Inventory,
    sites: &[Console],
    account: &str,
    binding: Binding<'_>,
) -> Outcome {
    collect(inventory, sites, account, binding).map_or_else(Outcome::Fault, Outcome::Record)
}

fn collect(
    inventory: &Inventory,
    sites: &[Console],
    account: &str,
    binding: Binding<'_>,
) -> Result<Record, Fault> {
    if account.is_empty() || inventory.subject != account || !binding.complete() {
        return Err(Fault::Mismatch);
    }
    let site = sites
        .iter()
        .find(|s| s.id == binding.site)
        .ok_or(Fault::Missing)?;
    if site.host != binding.console || site.reference.is_empty() {
        return Err(Fault::Mismatch);
    }
    if inventory.cache.problem.is_some() {
        return Err(Fault::Unavailable);
    }
    let entry = inventory.cache.get(&site.id).ok_or(Fault::Missing)?;
    if !entry.matches_site(site) {
        return Err(Fault::Mismatch);
    }
    let managed = entry.managed.as_ref().ok_or(Fault::Unverified)?;
    if managed.org != binding.org {
        return Err(Fault::Mismatch);
    }
    match entry.state.map(|(_, devices)| devices) {
        Some(Read::Complete) => {}
        Some(Read::Denied | Read::NoGrant) => return Err(Fault::Denied),
        Some(Read::Expired) => return Err(Fault::Expired),
        Some(Read::Limited) => return Err(Fault::Limited),
        Some(Read::Absent | Read::Missing | Read::Unresolved) => return Err(Fault::Missing),
        Some(Read::Unavailable | Read::Queued) | None => return Err(Fault::Unavailable),
    }
    let node = |id: &str, gateway: bool| {
        inventory
            .switches
            .iter()
            .find(|d| {
                d.id == id
                    && d.host == site.host
                    && d.site.as_deref() == Some(site.id.as_str())
                    && (!gateway || d.kind == DeviceKind::Gateway)
            })
            .map(|d| Node {
                id: d.id.clone(),
                link: match d.status {
                    Status::Online => Link::Online,
                    Status::Offline => Link::Offline,
                    Status::Unknown => Link::Unknown,
                },
            })
    };
    Ok(Record {
        org: managed.org.clone(),
        console: site.host.clone(),
        site: site.id.clone(),
        observed_at: managed.read_at,
        site_link: Link::Unknown,
        gateway: node(binding.gateway, true),
        device: node(binding.device, false),
    })
}

#[cfg(test)]
mod tests {
    use super::{record::decode, *};
    use crate::network::teleport::direct::background::Snapshot;
    use serde_json::{Value, json};
    use std::time::{SystemTime, UNIX_EPOCH};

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

    fn clock() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn account() -> String {
        "a".repeat(64)
    }

    fn sites() -> Vec<Console> {
        let site = |id: &str| json!({"id":id,"host":id,"reference":"default","source":"manager","name":"Office","online":false,"routes":[]});
        serde_json::from_value(json!([site("con-n"), site("con-s")])).unwrap()
    }

    fn device(host: &str, id: &str, kind: &str, status: &str) -> Value {
        json!({"host":host,"site":host,"id":id,"kind":kind,"status":status,"console":"Office","name":"private-name","model":"private-model","address":"10.20.0.8","version":"7.7.7"})
    }

    fn reply(at: u64) -> Value {
        let row = |id: &str, org: &str| json!({"id":id,"host":id,"reference":"default","network_state":"read","device_state":"read","networks":[{"name":"private-lan","subnet":"10.20.0.0/24"}],"managed":{"org":org,"read_at":at}});
        json!({
            "subject":account(),"truncated":false,
            "rows":[row("con-n","org-n"),row("con-s","org-s")],
            "switches":[
                device("con-n","gw-n","gateway","online"),
                device("con-n","dev-n","switch","online"),
                device("con-s","gw-s","gateway","online"),
                device("con-s","dev-s","switch","offline")
            ]
        })
    }

    fn update(inventory: &mut Inventory, reply: Value) -> bool {
        inventory.update_snapshot(serde_json::from_value::<Snapshot>(reply).unwrap(), &sites())
    }

    fn loaded_for(reply: Value, sites: &[Console]) -> Inventory {
        let mut inventory = Inventory {
            subject: account(),
            ..Default::default()
        };
        assert!(inventory.update_snapshot(serde_json::from_value(reply).unwrap(), sites));
        inventory
    }

    fn loaded(reply: Value) -> Inventory {
        loaded_for(reply, &sites())
    }

    fn fault(inventory: &Inventory, binding: Binding<'_>) -> Fault {
        match export(inventory, &sites(), &account(), binding) {
            Outcome::Fault(fault) => fault,
            Outcome::Record(record) => panic!("unexpected record: {record:?}"),
        }
    }

    #[test]
    fn only_approved_fields_for_the_bound_site_leave_the_inventory() {
        let at = clock() - 10;
        let inventory = loaded(reply(at));
        for (binding, link) in [(NORTH, Link::Online), (SOUTH, Link::Offline)] {
            let bytes =
                serde_json::to_vec(&export(&inventory, &sites(), &account(), binding)).unwrap();
            let record = decode(&bytes, binding, at + 10).unwrap();
            assert_eq!(record.observed_at, at);
            assert_eq!(record.site_link, Link::Unknown);
            assert_eq!(record.gateway.unwrap().link, Link::Online);
            assert_eq!(record.device.unwrap().link, link);
            let text = String::from_utf8(bytes).unwrap();
            for private in ["private-", "Office", "10.20", "7.7.7", "aaaa"] {
                assert!(!text.contains(private), "{private}");
            }
        }
        let bytes = serde_json::to_vec(&export(&inventory, &sites(), &account(), NORTH)).unwrap();
        assert_eq!(decode(&bytes, SOUTH, at), Err(Fault::Mismatch));
        assert_eq!(decode(&bytes, NORTH, at + 301), Err(Fault::Stale));
        assert_eq!(decode(&bytes, NORTH, at - 1), Err(Fault::Clock));
        assert_eq!(decode(b"{}", NORTH, at), Err(Fault::Malformed));
    }

    #[test]
    fn identity_changes_never_fall_back_to_a_matching_label() {
        let inventory = loaded(reply(clock()));
        for (binding, expected) in [
            (
                Binding {
                    org: "org-s",
                    ..NORTH
                },
                Fault::Mismatch,
            ),
            (
                Binding {
                    console: "con-s",
                    ..NORTH
                },
                Fault::Mismatch,
            ),
            (
                Binding {
                    site: "Office",
                    ..NORTH
                },
                Fault::Missing,
            ),
        ] {
            assert_eq!(fault(&inventory, binding), expected);
        }
        assert_eq!(
            export(&inventory, &sites(), &"b".repeat(64), NORTH),
            Outcome::Fault(Fault::Mismatch)
        );
        let Outcome::Record(record) = export(
            &inventory,
            &sites(),
            &account(),
            Binding {
                gateway: "dev-n",
                device: "dev-s",
                ..NORTH
            },
        ) else {
            panic!("expected a record")
        };
        assert!(record.gateway.is_none() && record.device.is_none());
    }

    #[test]
    fn read_failures_keep_their_type_and_carry_no_device_state() {
        for (state, expected) in [
            ("denied", Fault::Denied),
            ("no_grant", Fault::Denied),
            ("expired", Fault::Expired),
            ("limited", Fault::Limited),
            ("unavailable", Fault::Unavailable),
            ("queued", Fault::Unavailable),
            ("absent", Fault::Missing),
            ("missing", Fault::Missing),
            ("unresolved", Fault::Missing),
        ] {
            let mut data = reply(clock());
            data["rows"][0]["device_state"] = state.into();
            assert_eq!(fault(&loaded(data), NORTH), expected, "{state}");
        }
        let mut inventory = loaded(reply(clock()));
        inventory.cache.problem = Some("Refresh failed.");
        assert_eq!(fault(&inventory, NORTH), Fault::Unavailable);
        let empty = Inventory {
            subject: account(),
            ..Default::default()
        };
        assert_eq!(fault(&empty, NORTH), Fault::Missing);
    }

    #[test]
    fn provenance_is_settled_before_any_read_result() {
        let clears: [fn(&mut Inventory); 3] = [
            |i| i.cache.invalidate_managed(),
            |i| i.cache.retain(&sites()),
            |i| {
                let row = serde_json::from_value(device("con-n", "gw-n", "gateway", "online"));
                assert!(i.use_console_devices(&sites(), "con-n", vec![row.unwrap()]));
            },
        ];
        for state in [
            "read",
            "denied",
            "no_grant",
            "expired",
            "limited",
            "unavailable",
            "queued",
            "absent",
            "missing",
            "unresolved",
        ] {
            let mut data = reply(clock());
            data["rows"][0]["device_state"] = state.into();

            let mut other = data.clone();
            other["rows"][0]["managed"]["org"] = "org-s".into();
            assert_eq!(fault(&loaded(other), NORTH), Fault::Mismatch, "{state}");

            let mut unproven = data.clone();
            unproven["rows"][0]
                .as_object_mut()
                .unwrap()
                .remove("managed");
            assert_eq!(
                fault(&loaded(unproven), NORTH),
                Fault::Unverified,
                "{state}"
            );

            for clear in clears {
                let mut inventory = loaded(data.clone());
                clear(&mut inventory);
                assert_eq!(fault(&inventory, NORTH), Fault::Unverified, "{state}");
            }
        }
    }

    #[test]
    fn every_approved_identifier_is_required() {
        let inventory = loaded(reply(clock()));
        for binding in [
            Binding { org: "", ..NORTH },
            Binding {
                console: "",
                ..NORTH
            },
            Binding { site: "", ..NORTH },
            Binding {
                gateway: "",
                ..NORTH
            },
            Binding {
                device: "",
                ..NORTH
            },
        ] {
            assert_eq!(fault(&inventory, binding), Fault::Mismatch);
        }
    }

    #[test]
    fn cached_rows_must_match_the_current_site_link() {
        let inventory = loaded(reply(clock()));
        for (host, reference) in [("con-n", "west"), ("con-x", "default"), ("con-n", "")] {
            let mut current = sites();
            current[0].host = host.into();
            current[0].reference = reference.into();
            let binding = Binding {
                console: host,
                ..NORTH
            };
            assert_eq!(
                export(&inventory, &current, &account(), binding),
                Outcome::Fault(Fault::Mismatch),
                "{host}/{reference}"
            );
        }

        let mut current = sites();
        current[0].reference.clear();
        let mut data = reply(clock());
        data["rows"][0]["reference"] = "".into();
        data["rows"][0]["networks"] = json!([]);
        let inventory = loaded_for(data, &current);
        assert_eq!(
            export(&inventory, &current, &account(), NORTH),
            Outcome::Fault(Fault::Mismatch)
        );
    }

    #[test]
    fn sites_sharing_a_console_stay_separate() {
        const WEST: Binding<'static> = Binding {
            site: "site-w",
            gateway: "gw-w",
            device: "dev-w",
            ..NORTH
        };
        let mut current = sites();
        let mut west = current[0].clone();
        west.id = "site-w".into();
        west.reference = "west".into();
        current.push(west);
        for site in &mut current {
            site.online = true;
        }

        let mut data = reply(clock());
        let mut row = data["rows"][0].clone();
        row["id"] = "site-w".into();
        row["reference"] = "west".into();
        data["rows"].as_array_mut().unwrap().push(row);
        for (id, kind, status, site) in [
            ("gw-w", "gateway", "offline", Some("site-w")),
            ("dev-w", "switch", "unknown", Some("site-w")),
            ("dev-u", "switch", "online", None),
        ] {
            let mut row = device("con-n", id, kind, status);
            row["site"] = site.into();
            data["switches"].as_array_mut().unwrap().push(row);
        }
        let inventory = loaded_for(data, &current);
        let record = |binding| match export(&inventory, &current, &account(), binding) {
            Outcome::Record(record) => record,
            Outcome::Fault(fault) => panic!("unexpected fault: {fault:?}"),
        };

        for (binding, gateway, device) in [
            (NORTH, Link::Online, Link::Online),
            (WEST, Link::Offline, Link::Unknown),
        ] {
            let record = record(binding);
            assert_eq!(record.console, "con-n");
            assert_eq!(record.site, binding.site);
            assert_eq!(record.site_link, Link::Unknown);
            assert_eq!(record.gateway.unwrap().link, gateway);
            assert_eq!(record.device.unwrap().link, device);
        }
        for device in ["dev-n", "dev-u"] {
            assert!(record(Binding { device, ..WEST }).device.is_none());
        }
        let gateway = "gw-n";
        assert!(record(Binding { gateway, ..WEST }).gateway.is_none());
    }

    #[test]
    fn health_requires_unmixed_site_manager_provenance() {
        let mut data = reply(clock());
        data["rows"][0].as_object_mut().unwrap().remove("managed");
        assert_eq!(fault(&loaded(data), NORTH), Fault::Unverified);

        let mut inventory = loaded(reply(clock()));
        let console =
            serde_json::from_value(device("con-n", "gw-n", "gateway", "offline")).unwrap();
        assert!(inventory.use_console_devices(&sites(), "con-n", vec![console]));
        assert_eq!(fault(&inventory, NORTH), Fault::Unverified);
        assert!(matches!(
            export(&inventory, &sites(), &account(), SOUTH),
            Outcome::Record(_)
        ));

        inventory.cache.retain(&sites());
        assert_eq!(fault(&inventory, SOUTH), Fault::Unverified);

        let mut data = reply(clock());
        data["rows"][0]["managed"]["org"] = "org/n".into();
        assert!(!update(&mut inventory, data));
    }

    #[test]
    fn retained_console_replies_do_not_inherit_site_manager_provenance() {
        let mut inventory = loaded(reply(clock()));
        let extra = serde_json::from_value(device("con-n", "console-only", "switch", "online"));
        assert!(inventory.use_console_devices(&sites(), "con-n", vec![extra.unwrap()]));
        let mut data = reply(clock());
        data["switches"][1]
            .as_object_mut()
            .unwrap()
            .remove("address");
        assert!(update(&mut inventory, data));
        assert!(inventory.switches.iter().any(|d| d.id == "console-only"));
        assert_eq!(fault(&inventory, NORTH), Fault::Unverified);
        assert!(update(&mut inventory, reply(clock())));
        assert!(matches!(
            export(&inventory, &sites(), &account(), NORTH),
            Outcome::Record(_)
        ));
    }
}
