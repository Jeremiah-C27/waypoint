use super::*;
use std::time::Duration;

fn demo() -> Login {
    Login {
        profile: Profile::Standard,
        address: "127.0.0.1".into(),
        port: "1161".into(),
        username: "waypoint".into(),
        auth: "test-only-auth-18".into(),
        privacy: "test-only-priv-29".into(),
        indices: "1".into(),
    }
}

#[test]
fn requests_stay_on_one_explicit_device_and_selected_interfaces() {
    let mut form = demo();
    assert_eq!(form.endpoint().unwrap(), "127.0.0.1:1161".parse().unwrap());
    for invalid in [
        "",
        "10.0.0.0/24",
        "224.0.0.1",
        "0.0.0.0",
        "host:123",
        "255.255.255.255",
        "::ffff:255.255.255.255",
        "::ffff:224.0.0.1",
        "::ffff:0.0.0.0",
    ] {
        form.address = invalid.into();
        assert!(form.endpoint().is_err());
    }
    form.address = "::1".into();
    assert!(form.endpoint().is_ok());
    form.privacy = "short".into();
    assert!(form.endpoint().is_err());
    let mut form = demo();
    for invalid in [
        "",
        "1,0",
        "1-9",
        "5,,7",
        "5, 5",
        "2147483648",
        "1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17",
    ] {
        form.indices = invalid.into();
        assert!(form.indices().is_err(), "{invalid}");
    }
    form.indices = "101, 7, 5".into();
    assert_eq!(form.indices().unwrap(), vec![101, 7, 5]);
}

pub(crate) fn baseline() -> Port {
    Port {
        details: Default::default(),
        index: 19,
        name: "Gi1/0/19".into(),
        description: "Ethernet".into(),
        alias: "Desk".into(),
        admin: Some(1),
        oper: Some(1),
        speed: Some(1_000_000_000),
        at: Instant::now(),
        uptime: Some(300_000),
        last_change: Some(0),
        discontinuity: Some(5000),
        octets: [Some(Counter::High(8_000_000_000)), Some(Counter::High(123))],
        errors: [Some(10), Some(6)],
        discards: [Some(15), Some(17)],
    }
}

fn next(p: &Port) -> Port {
    let mut current = p.clone();
    current.at += Duration::from_secs(10);
    current.uptime = Some(301_000);
    current.octets = [
        Some(Counter::High(8_010_000_000)),
        Some(Counter::High(5_000_123)),
    ];
    current.errors = [Some(11), Some(6)];
    current.discards = [Some(15), Some(21)];
    current
}

#[test]
fn derives_bits_per_second_and_highlights_new_errors_and_discards() {
    let a = baseline();
    let b = next(&a);
    let delta = b.delta(&a).unwrap();
    assert_eq!(delta.mbps, [Some(8.), Some(4.)]);
    assert_eq!(delta.errors, [Some(1), Some(0)]);
    assert_eq!(delta.discards, [Some(0), Some(4)]);
    assert!(delta.has_loss());
}

#[test]
fn invalid_samples_and_discontinuities_never_turn_into_idle_or_spikes() {
    let a = baseline();
    for change in [
        |b: &mut Port| b.index += 1,
        |b: &mut Port| b.name = "different".into(),
        |b: &mut Port| b.uptime = Some(4),
        |b: &mut Port| b.uptime = None,
        |b: &mut Port| b.last_change = Some(300_001),
        |b: &mut Port| b.discontinuity = Some(300_001),
        |b: &mut Port| b.oper = Some(2),
        |b: &mut Port| b.at += Duration::from_secs(100),
    ] {
        let mut b = next(&a);
        change(&mut b);
        assert!(b.delta(&a).is_none(), "{b:?}");
    }
    let mut b = next(&a);
    b.octets = [Some(Counter::High(1)), None];
    assert_eq!(b.delta(&a).unwrap().mbps, [None, None]);
}

#[test]
fn low_capacity_fallback_refuses_ambiguous_wraps() {
    let mut a = baseline();
    let mut b = next(&a);
    a.octets[0] = Some(Counter::Low(1000));
    b.octets[0] = Some(Counter::Low(10_001_000));
    assert_eq!(b.delta(&a).unwrap().mbps[0], Some(8.));
    a.speed = Some(10_000_000_000);
    b.speed = a.speed;
    assert_eq!(b.delta(&a).unwrap().mbps[0], None);
}

#[test]
#[ignore = "requires the isolated Net-SNMP loopback fixture"]
fn real_snmpv3_if_mib() {
    assert_eq!(
        std::env::var("WAYPOINT_SNMP_TEST").as_deref(),
        Ok("loopback")
    );
    let form = demo();
    let mut session = Session::open(&form).unwrap();
    let interfaces = session.interfaces(|| true).unwrap();
    assert!(
        interfaces
            .ports
            .iter()
            .any(|(i, name)| *i == 1 && name == "lo"),
        "{interfaces:?}"
    );
    let a = session.read(1).unwrap();
    assert_eq!(a.name, "lo");
    assert_eq!(a.admin, Some(1));
    assert_eq!(a.oper, Some(1));
    assert!(a.octets.iter().all(|c| matches!(c, Some(Counter::High(_)))));
    assert_eq!(a.errors, [Some(0), Some(0)]);
    assert_eq!(a.discards, [Some(0), Some(0)]);
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let packet = [0; 8192];
    socket
        .send_to(&packet, socket.local_addr().unwrap())
        .unwrap();
    socket.recv_from(&mut [0; 8192]).unwrap();
    // Net-SNMP caches interface counters. Require the new traffic to appear.
    let mut readings = Vec::new();
    for _ in 0..8 {
        std::thread::sleep(Duration::from_secs(3));
        let b = session.read(1).unwrap();
        let rates = b.delta(&a).unwrap().mbps;
        readings.push((b.octets, rates));
        if rates.iter().all(|r| r.is_some_and(|v| v > 0.)) {
            break;
        }
    }
    assert!(
        readings
            .last()
            .unwrap()
            .1
            .iter()
            .all(|r| r.is_some_and(|v| v > 0.)),
        "{a:?} {readings:?}"
    );
    assert_eq!(session.read(2147483647).unwrap_err(), Problem::Missing);
    assert_eq!(session.interfaces(|| false).unwrap_err(), Problem::Changed);
}

#[test]
#[ignore = "requires the isolated Net-SNMP bridge fixture"]
fn real_snmpv3_learned_port_uses_ifindex_and_rejects_static_entries() {
    assert_eq!(
        std::env::var("WAYPOINT_SNMP_TEST").as_deref(),
        Ok("loopback")
    );
    let mut session = Session::open(&demo()).unwrap();
    let found = session
        .learned_port([2, 0, 0, 0, 0, 1], None, || true)
        .unwrap();
    assert_eq!(found.ports, [(1, "lo".to_owned())]);
    for mac in [[2, 0, 0, 0, 0, 2], [2, 0, 0, 0, 0, 3]] {
        assert!(matches!(
            session.learned_port(mac, None, || true),
            Err(Problem::NotLearned)
        ));
    }
    assert!(matches!(
        session.learned_port([2, 0, 0, 0, 0, 1], None, || false),
        Err(Problem::Changed)
    ));
}

#[test]
fn a_cable_requires_an_individual_hardware_address() {
    assert!(Cable::new("Ethernet", [0; 6]).is_none());
    assert!(Cable::new("Ethernet", [255; 6]).is_none());
    assert!(Cable::new("Ethernet", [1, 0, 0, 0, 0, 5]).is_none());
    let adapter = Cable::new("Ethernet 2", [2, 0, 0, 0, 0, 17]).unwrap();
    assert_eq!(adapter.label(), "Ethernet 2 · 02:00:00:00:00:11");
}

#[test]
#[ignore = "requires the isolated Net-SNMP UniFi profile"]
fn real_snmpv3_unifi_single_password_reads_interface() {
    assert_eq!(
        std::env::var("WAYPOINT_SNMP_TEST").as_deref(),
        Ok("loopback")
    );
    let mut form = demo();
    form.username = "unifi".into();
    form.auth = "unifi-fixture-92".into();
    form.privacy.clear();
    form.profile = Profile::UniFi;
    let mut session = Session::open(&form).unwrap();
    let port = session.read(1).unwrap();
    assert_eq!(port.name, "lo");
    assert_eq!(port.oper, Some(1));
}

#[test]
fn saved_switch_profiles_preserve_authentication_and_selection() {
    let mut form: Login = serde_json::from_str(r#"{"address":"192.0.2.1","port":"161","username":"test","auth":"fixture12","privacy":"fixture13","indices":"7,9"}"#).unwrap();
    assert_eq!(form.profile, Profile::Standard);
    assert_eq!(form.selection().unwrap(), vec![7, 9]);
    form.privacy.clear();
    assert_eq!(form.endpoint(), Err(Problem::Password));
    form.profile = Profile::UniFi;
    form.indices.clear();
    let saved: Login = serde_json::from_slice(&serde_json::to_vec(&form).unwrap()).unwrap();
    assert_eq!(saved.profile, Profile::UniFi);
    assert!(saved.privacy.is_empty() && saved.endpoint().is_ok());
    assert!(saved.selection().unwrap().is_empty());
    form.indices = " ".into();
    assert_eq!(form.selection(), Err(Problem::Indices));
    form.clear_passwords();
    assert_eq!(form.endpoint(), Err(Problem::UniFiPassword));
}

fn unifi() -> Login {
    let mut form = demo();
    form.username = "unifi".into();
    form.port = "2161".into();
    form.auth = "unifi-fixture-92".into();
    form.indices.clear();
    form.privacy.clear();
    form.profile = Profile::UniFi;
    form
}

#[test]
#[ignore = "requires the isolated 54-interface SNMPv3 agent"]
fn real_snmpv3_unifi_large_table() {
    assert_eq!(
        std::env::var("WAYPOINT_SNMP_TEST").as_deref(),
        Ok("loopback")
    );
    let mut session = Session::open(&unifi()).unwrap();
    let list = session.interfaces(|| true).unwrap();
    assert!(!list.capped);
    assert_eq!(list.ports.len(), 54, "{list:?}");
    assert!(list.learned.is_none());
    let found = session
        .learned_port([2, 0, 0, 0, 0, 49], None, || true)
        .unwrap();
    let uplink = found.learned.unwrap();
    assert_eq!(uplink.index, 1_000_049);
    assert!(uplink.lacp_forwarding());
    assert_eq!(uplink.details.mode(), Some("Trunk"));
    assert_eq!(uplink.details.vlans.tagged, [10, 300]);
    let nic = [2, 0, 0, 0, 0, 2];
    let scoped = session.learned_port(nic, Some(10), || true).unwrap();
    assert_eq!(scoped.learned.unwrap().index, 1_000_002);
    // There is no learned entry for VLAN 300 on this access port, even
    // though VLANs 10 and 300 reference the same forwarding database.
    assert!(matches!(
        session.learned_port(nic, Some(300), || true),
        Err(Problem::NotLearned)
    ));
    assert!(matches!(
        session.learned_port(nic, Some(4095), || true),
        Err(Problem::Vlan)
    ));
    assert!(matches!(
        session.learned_port([2, 0, 0, 0, 0, 49], Some(20), || true),
        Err(Problem::NotLearned)
    ));
    assert_eq!(list.ports[0].0, 1_000_001);
    let one = session.read(1_000_001).unwrap();
    assert_eq!(one.alias, "Lobby AP");
    let split = session.read_sized(1_000_001, 6, || Ok(())).unwrap();
    assert_eq!(split.name, one.name);
    assert_eq!(split.description, one.description);
    assert_eq!(split.alias, one.alias);
    assert_eq!(split.details, one.details);
    assert_eq!(split.speed, one.speed);
    assert_eq!(split.admin, one.admin);
    assert_eq!(one.oper, Some(1));
    assert_eq!(session.read(1_000_006).unwrap().status(), "Disabled");
    assert_eq!(session.read(1_000_049).unwrap().speed, Some(10_000_000_000));
    assert!(matches!(session.poll(&[], || false), Err(Problem::Changed)));
    let table = session.poll(&[], || true).unwrap();
    assert_eq!(table.device.name, "Studio-48");
    assert_eq!(table.device.location, "Lab 2");
    assert!(table.device.model.is_empty() && table.device.firmware.is_empty());
    assert!(table.device.uptime.is_some());
    assert_eq!(table.ports.len(), 54);
    assert!(!table.capped);
    let port = |row: usize| table.ports[row].1.as_ref().unwrap();
    assert_eq!(port(0).details.mtu, Some(1500));
    assert_eq!(port(0).details.mac, Some([2, 0, 0, 0, 1, 1]));
    assert_eq!(port(0).details.pvid, Some(10));
    assert_eq!(port(47).details.pvid, None);
    assert_eq!(port(48).details.pvid, Some(20));
    assert_eq!(port(0).details.vlans.tagged, [20, 300]);
    assert_eq!(port(0).details.vlans.untagged, [10]);
    assert!(port(0).details.vlans.all_reported());
    assert_eq!(port(1).details.mode(), Some("Access"));
    assert_eq!(port(3).details.mode(), Some("Trunk"));
    assert!(!port(3).details.vlans.all_reported());
    assert_eq!(port(3).details.vlans.tagged, [300]);
    assert_eq!(
        table.device.vlans.get(&300).map(String::as_str),
        Some("Guests")
    );
    assert_eq!(port(48).details.lag.group, Some(2_010_003));
    assert!(port(48).details.lag.lacp());
    assert!(port(48).details.lag.forwarding());
    assert_eq!(port(49).details.lag.caption(), Some("LAG"));
    assert!(!port(49).details.lag.lacp());
    assert_eq!(port(51).details.lag.caption(), None);
    assert_eq!(port(0).details.duplex, Some("Full"));
    assert_eq!(port(2).details.duplex, None);
    assert_eq!(port(52).details.kind, Some(161));
    assert_eq!(port(53).details.connector, Some(false));
    let supply = table.device.power.first().unwrap();
    assert_eq!(
        (supply.group, supply.budget, supply.used),
        (1, 400, Some(117))
    );
}

#[test]
fn failed_login_guidance_matches_the_chosen_profile() {
    for problem in [Problem::Authentication, Problem::Timeout] {
        assert!(problem.suggest_unifi(Profile::Standard));
        assert!(!problem.suggest_unifi(Profile::UniFi));
        assert!(problem.message_for(Profile::Standard).contains("UniFi"));
        assert!(problem.message_for(Profile::UniFi).contains("SNMPv3"));
        assert!(!problem.message_for(Profile::UniFi).contains("SHA-256"));
    }
    for problem in [
        Problem::Denied,
        Problem::Changed,
        Problem::Engine,
        Problem::Format,
    ] {
        assert!(!problem.suggest_unifi(Profile::Standard));
    }
    assert!(
        Problem::Authentication
            .message_for(Profile::Standard)
            .contains("SHA-256")
    );
    assert!(
        Problem::Authentication
            .message_for(Profile::UniFi)
            .contains("one password")
    );
}

#[test]
#[ignore = "requires the isolated Net-SNMP switch"]
fn real_snmpv3_selected_ports_show_aggregation_and_tags() {
    assert_eq!(
        std::env::var("WAYPOINT_SNMP_TEST").as_deref(),
        Ok("loopback")
    );
    let mut session = Session::open(&unifi()).unwrap();
    let poll = session.poll(&[1000049], || true).unwrap();
    let details = &poll.ports[0].1.as_ref().unwrap().details;
    assert!(details.lag.forwarding());
    assert_eq!(details.mode(), Some("Trunk"));
    assert_eq!(details.pvid, Some(20));
    assert_eq!(details.vlans.tagged, [10, 300]);
}

#[test]
#[ignore = "requires the isolated Net-SNMP Pro 48 fixture"]
fn real_snmpv3_unifi_lags_without_attached_aggregator_column() {
    assert_eq!(
        std::env::var("WAYPOINT_SNMP_TEST").as_deref(),
        Ok("loopback")
    );
    let mut form = unifi();
    form.port = "3161".into();
    let mut session = Session::open(&form).unwrap();
    for selection in [&[][..], &[2, 45, 46, 49, 50, 51, 52][..]] {
        let poll = session.poll(selection, || true).unwrap();
        assert_eq!(poll.device.name, "Pro-48-PoE");
        let port = |index| {
            poll.ports
                .iter()
                .find(|(id, _)| *id == index)
                .unwrap()
                .1
                .as_ref()
                .unwrap()
        };
        assert_eq!(port(2).details.lag.group, None);
        for (jack, group) in [(49, 66), (50, 66), (51, 67), (52, 67), (45, 68), (46, 68)] {
            assert_eq!(port(jack).details.lag.group, Some(group), "jack {jack}");
            assert!(!port(jack).lacp_forwarding());
        }
        assert_eq!(port(49).details.vlans.via_group, Some(66));
        assert_eq!(port(49).details.pvid, Some(20));
        assert!(port(51).details.lag.inactive);
        assert_eq!(
            port(52).details.lag.source,
            Some(super::LagSource::FastPathIndex)
        );
        assert_eq!(
            port(45).details.lag.source,
            Some(super::LagSource::MemberList)
        );
        assert_eq!(port(50).details.lag.source, Some(super::LagSource::Stack));
        if selection.is_empty() {
            assert_eq!(port(66).aggregation(), Some("LAG"));
            assert_eq!(port(66).details.lag.group, None);
            assert_eq!(port(69).aggregation(), None);
        }
    }
}

#[test]
#[ignore = "requires the isolated Net-SNMP Pro 48 fixture"]
fn real_snmpv3_separate_gigabit_uplinks_do_not_form_a_lag() {
    assert_eq!(
        std::env::var("WAYPOINT_SNMP_TEST").as_deref(),
        Ok("loopback")
    );
    let mut form = unifi();
    form.port = "3161".into();
    let mut session = Session::open(&form).unwrap();
    for selected in [
        &[][..],
        &[1, 2, 4, 7, 9, 13, 14, 16, 17, 18, 21, 22, 24, 26][..],
    ] {
        let poll = session.poll(selected, || true).unwrap();
        let port = |index| {
            poll.ports
                .iter()
                .find(|(id, _)| *id == index)
                .unwrap()
                .1
                .as_ref()
                .unwrap()
        };
        assert_eq!(port(1).speed, Some(1_000_000_000));
        assert_eq!(port(22).speed, port(1).speed);
        for (jack, reason) in [
            (1, LagNotice::SingleMember),
            (2, LagNotice::InvalidParent),
            (9, LagNotice::Individual),
            (13, LagNotice::Individual),
            (14, LagNotice::SingleMember),
            (16, LagNotice::PeerMismatch),
            (21, LagNotice::SelectedOnly),
            (26, LagNotice::KeyMismatch),
        ] {
            assert_eq!(port(jack).details.lag.notice, Some(reason), "jack {jack}");
        }
        for jack in [1, 2, 4, 7, 9, 13, 14, 16, 17, 18, 21, 24, 26] {
            let p = port(jack);
            assert_eq!(p.lag_index(), None, "jack {jack}");
            assert!(
                !p.is_aggregate(),
                "jack {jack} incorrectly became a logical interface"
            );
            assert!(!p.details.lag.lacp(), "jack {jack} is unconfirmed");
            assert!(!p.lacp_forwarding());
            assert_eq!(p.details.vlans.via_group, None);
        }
        assert!(port(22).lacp_forwarding());
        assert_eq!(port(22).lag_index(), Some(74));
        assert_eq!(port(22).details.lag.member_count, 2);
        if selected.is_empty() {
            assert_eq!(port(74).details.lag_members, [22, 23]);
            for slot in [69, 70, 71, 72, 73, 75] {
                assert!(port(slot).is_aggregate());
                assert_eq!(port(slot).lag_index(), None, "unconfirmed slot {slot}");
            }
        }
    }
}
