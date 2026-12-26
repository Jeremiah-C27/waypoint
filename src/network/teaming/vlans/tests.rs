use super::*;

const NIC: &str = "aaaa0000-0000-0000-0000-000000000001";
const SAVED: &str = "aaaa0000-0000-0000-0000-000000000002";
const OTHER: &str = "aaaa0000-0000-0000-0000-000000000003";

fn local() -> Inventory {
    let parent = Parent {
        name: "eth0".into(),
        profile: Some(NIC.into()),
        mac: Some("12:34:56:00:00:01".into()),
        bond: false,
        active: true,
    };
    Inventory {
        parents: vec![parent],
        ..Default::default()
    }
}

fn spec(state: &Inventory) -> Spec {
    Spec {
        parent: state.parents[0].clone(),
        tag: 300,
        interface: "eth0.300".into(),
        address: Ipv4::Auto,
        activate: false,
    }
}

#[test]
fn vlan_create_requires_unique_parent_and_tag_and_preserves_default_routes() {
    let mut state = local();
    let mut add = spec(&state);
    let args = add.arguments();
    for pair in [
        ["connection.autoconnect", "no"],
        ["ipv4.never-default", "yes"],
        ["ipv4.ignore-auto-dns", "yes"],
        ["ipv6.method", "disabled"],
        ["dev", "eth0"],
        ["id", "300"],
    ] {
        assert!(args.windows(2).any(|w| w == pair), "{pair:?}");
    }
    assert!(state.validate(&add).is_ok());
    state.taken.insert("eth0.300".into());
    assert!(state.validate(&add).is_err());
    state.taken.clear();
    for invalid in [0, 4095, 65535] {
        add.tag = invalid;
        assert!(state.validate(&add).is_err());
    }
    add.tag = 300;
    add.parent.mac = None;
    assert!(state.validate(&add).is_err());
    add.parent = state.parents[0].clone();
    state.parents.push(add.parent.clone());
    assert!(state.validate(&add).is_err());
    state.parents.pop();
    add.activate = true;
    state.parents[0].active = false;
    add.parent.active = false;
    assert!(state.validate(&add).is_err());
    add.activate = false;
    assert!(state.validate(&add).is_ok());
}

#[test]
fn vlan_parse_multiple_profiles_and_reject_duplicates_by_uuid_or_device() {
    let text = format!(
        "connection.uuid:{SAVED}\nconnection.interface-name:lan300\nvlan.id:300\nvlan.parent:{NIC}\nipv4.method:auto\nipv4.addresses:\n\nconnection.uuid:{OTHER}\nconnection.interface-name:lab\nvlan.id:31\nvlan.parent:eth0\nipv4.method:manual\nipv4.addresses:192.0.2.1/24\n"
    );
    let details = parse_settings(&text).unwrap();
    let mut state = local();
    let add = spec(&state);
    for (tag, uuid, interface) in [(300, SAVED, "lan300"), (31, OTHER, "lab")] {
        let row = ConnRow {
            uuid: uuid.into(),
            device: None,
            kind: "vlan".into(),
            active: false,
            name: "Existing VLAN".into(),
        };
        let profile = Profile::read(&row, &details[uuid], &HashSet::new()).unwrap();
        assert_eq!((profile.interface.as_str(), profile.tag), (interface, tag));
        if tag == 300 {
            assert_eq!(profile.ipv4(), "auto");
        }
        state.profiles.push(profile.clone());
        assert!(state.validate(&Spec { tag, ..add.clone() }).is_err());
        assert!(state.matches(&profile));
        state.profiles.last_mut().unwrap().name = "Replaced".to_owned();
        assert!(!state.matches(&profile));
    }
    assert!(parse_settings(&text.repeat(2)).is_err());
    assert!(parse_settings("vlan.id:10\n").is_err());
    assert!(parse_settings("connection.uuid:bad\nvlan.id:42\n").is_err());
}

#[test]
fn ethernet_members_are_excluded_and_long_names_fit_the_kernel_limit() {
    let mut s = Snapshot::default();
    for (name, master) in [("enp000s001f1np0", None), ("eth2", Some("bond0"))] {
        s.adapters.push(Adapter {
            device: name.into(),
            state: "connected".into(),
            connection: None,
            sys: SysInfo {
                master: master.map(str::to_owned),
                ..Default::default()
            },
            default_route: false,
            team: None,
            profile: Some(NIC.into()),
        });
    }
    let state = Inventory::new(&s);
    assert_eq!(state.parents.len(), 1);
    assert!(valid_ifname(&state.suggest(&state.parents[0], 4094)));
    assert_eq!(state.suggest(&local().parents[0], 17), "eth0.17");
}

#[test]
fn member_review_binds_active_and_saved_vlans_by_interface_and_profile() {
    let snap = assemble(&super::super::tests::raw());
    let team = snap.team("bond0").unwrap();
    let member = &team.members[0];
    let review = |inv: &Inventory| {
        Removal::from_snapshot(
            &snap,
            team.key(),
            &member.device,
            member.port.as_deref().unwrap(),
            inv,
        )
        .unwrap()
    };
    let mut inv = Inventory::new(&snap);
    let original = review(&inv);
    for (id, parent, tag, active) in [
        ("aaaa0000-0000-0000-0000-000000000004", "lan40", 60, true),
        (SAVED, team.key(), 30, false),
        (OTHER, "bond0", 40, true),
        (NIC, "eth3", 50, true),
    ] {
        let row = ConnRow {
            uuid: id.into(),
            device: Some(format!("lan{tag}")),
            kind: "vlan".into(),
            active,
            name: format!("VLAN {tag}"),
        };
        let fields = Fields::from([
            ("vlan.parent".into(), parent.into()),
            ("vlan.id".into(), tag.to_string()),
        ]);
        inv.profiles
            .push(Profile::read(&row, &fields, &HashSet::from(["lan40".into()])).unwrap());
    }
    let fresh = review(&inv);
    assert_eq!(fresh.vlans.len(), 3);
    assert_eq!(fresh.vlans[0].tag, 30);
    assert!(!fresh.vlans[0].active);
    assert_eq!(fresh.vlans[1].tag, 40);
    assert!(fresh.vlans[1].route);
    assert_eq!(fresh.vlans[2].tag, 60);
    assert!(original.preflight(&fresh, true).is_err());
}

#[test]
fn vlan_parents_are_protected_by_name_or_saved_profile() {
    let mut inv = local();
    let row = ConnRow {
        uuid: SAVED.into(),
        device: None,
        kind: "vlan".into(),
        active: false,
        name: "Guest".into(),
    };
    let outer = Profile::read(
        &row,
        &Fields::from([
            ("vlan.parent".into(), NIC.into()),
            ("vlan.id".into(), "300".into()),
            ("connection.interface-name".into(), "eth0.300".into()),
        ]),
        &HashSet::new(),
    )
    .unwrap();
    inv.profiles.push(outer.clone());
    assert!(inv.operable(&outer));
    assert!(inv.check_parent("eth9").is_ok());
    assert!(inv.check_parent("eth0").unwrap_err().contains("VLAN 300"));
    for parent in ["eth0.300", SAVED] {
        let mut inner = outer.clone();
        inner.interface = "inner".into();
        inner.uuid = OTHER.into();
        inner.parent = parent.into();
        inv.profiles.push(inner.clone());
        assert!(!inv.operable(&inner));
        assert!(!inv.operable(&outer));
        assert!(!inv.can_start(&outer));
        inv.profiles.pop();
    }
    inv.aliases.insert(SAVED.into(), "bond1".into());
    inv.profiles[0].parent = "bond1".into();
    assert!(inv.check_parent(SAVED).is_err());
    inv.profiles[0].parent = SAVED.into();
    assert!(inv.check_parent("bond1").is_err());
}

#[test]
fn bonds_sharing_an_interface_keep_distinct_vlan_and_route_ownership() {
    let mut raw = super::super::tests::raw();
    raw.default_devices.insert("bond0".into());
    let mut snap = assemble(&raw);
    let active = snap.teams[0].clone();
    let mut inactive = active.clone();
    inactive.uuid = Some(NIC.into());
    inactive.active = false;
    inactive.kernel = None;
    inactive.members[0].port_active = false;
    inactive.members[0].port = Some(OTHER.into());
    snap.teams.push(inactive.clone());
    let mut inv = Inventory::new(&snap);
    let review = |team: &Team, inventory: &Inventory| {
        let m = &team.members[0];
        Removal::from_snapshot(
            &snap,
            team.key(),
            &m.device,
            m.port.as_deref().unwrap(),
            inventory,
        )
        .unwrap()
    };
    for (parent, running) in [
        (active.key(), true),
        ("bond0", true),
        (active.key(), false),
        (inactive.key(), false),
    ] {
        let row = ConnRow {
            uuid: SAVED.into(),
            kind: "vlan".into(),
            device: Some("lan30".into()),
            active: running,
            name: "Guest".into(),
        };
        let fields = Fields::from([
            ("vlan.id".into(), "30".into()),
            ("vlan.parent".into(), parent.into()),
        ]);
        inv.profiles =
            vec![Profile::read(&row, &fields, &HashSet::from(["lan30".into()])).unwrap()];
        for team in [&active, &inactive] {
            let result = review(team, &inv);
            let owns_vlan = parent == team.key() || (parent == "bond0" && team.active);
            assert_eq!(result.default_route, team.active);
            assert_eq!(!result.vlans.is_empty(), owns_vlan);
            assert_eq!(inv.check_parent(team.key()).is_err(), owns_vlan);
        }
    }
}
