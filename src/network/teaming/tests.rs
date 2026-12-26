use super::*;

const BOND: &str = "aaaaaaaa-0000-0000-0000-000000000001";
const PORT1: &str = "aaaaaaaa-0000-0000-0000-000000000002";
const PORT2: &str = "aaaaaaaa-0000-0000-0000-000000000003";
const WIRED: &str = "aaaaaaaa-0000-0000-0000-000000000004";

const LACP_PROC: &str = "Ethernet Channel Bonding Driver: v6.8.0

Bonding Mode: IEEE 802.3ad Dynamic link aggregation
Transmit Hash Policy: layer3+4 (1)
MII Status: up
MII Polling Interval (ms): 100
Up Delay (ms): 0
Down Delay (ms): 0
Peer Notification Delay (ms): 0

802.3ad info
LACP active: on
LACP rate: fast
Min links: 0
Aggregator selection policy (ad_select): stable
System priority: 65535
System MAC address: 52:54:00:12:34:56
Active Aggregator Info:
\tAggregator ID: 1
\tNumber of ports: 1
\tActor Key: 9
\tPartner Key: 1
\tPartner Mac Address: 02:00:00:00:00:aa

Slave Interface: eth1
MII Status: up
Speed: 1000 Mbps
Duplex: full
Link Failure Count: 2
Permanent HW addr: 52:54:00:12:34:56
Slave queue ID: 0
Aggregator ID: 1
Actor Churn State: none
details actor lacp pdu:
    system priority: 65535
    port state: 61
details partner lacp pdu:
    system priority: 65535
    port state: 61

Slave Interface: eth2
MII Status: up
Speed: 1000 Mbps
Duplex: full
Link Failure Count: 0
Permanent HW addr: 52:54:00:12:34:57
Slave queue ID: 0
Aggregator ID: 2
details actor lacp pdu:
    port state: 61
details partner lacp pdu:
    port state: 61
";

const AB_PROC: &str = "Ethernet Channel Bonding Driver: v6.8.0

Bonding Mode: fault-tolerance (active-backup)
Primary Slave: eth1 (primary_reselect always)
Currently Active Slave: eth2
MII Status: up
MII Polling Interval (ms): 100

Slave Interface: eth1
MII Status: down
Speed: Unknown
Duplex: Unknown
Link Failure Count: 1

Slave Interface: eth2
MII Status: up
Speed: 2500 Mbps
Duplex: full
Link Failure Count: 0
";

fn fields(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

pub(super) fn raw() -> Raw {
    Raw {
        devices: parse_devices(
            "eth0:ethernet:connected:Wired connection 1\n\
             eth1:ethernet:connected:Team 1 port eth1\n\
             eth2:ethernet:connected:Team 1 port eth2\n\
             eth3:ethernet:disconnected:\n\
             veth9:veth:unmanaged:\n\
             wlan0:wifi:connected:Home\n\
             bond0:bond:connected:Team 1\n",
        ),
        connections: parse_connections(&format!(
            "{BOND}:bond:yes:bond0:Team 1\n\
             {PORT1}:802-3-ethernet:yes:eth1:Team 1 port eth1\n\
             {PORT2}:ethernet:yes:eth2:Team 1 port eth2\n\
             {WIRED}:802-3-ethernet:yes:eth0:Wired connection 1\n"
        )),
        details: HashMap::from([
            (
                BOND.to_owned(),
                fields(&[
                    ("connection.interface-name", "bond0"),
                    (
                        "bond.options",
                        "mode=802.3ad,miimon=100,lacp_rate=fast,xmit_hash_policy=layer3+4",
                    ),
                    ("ipv4.method", "auto"),
                ]),
            ),
            (
                PORT1.to_owned(),
                fields(&[
                    ("connection.interface-name", "eth1"),
                    ("connection.master", BOND),
                    ("connection.slave-type", "bond"),
                ]),
            ),
            (
                PORT2.to_owned(),
                fields(&[
                    ("connection.interface-name", "eth2"),
                    ("connection.controller", "bond0"),
                    ("connection.port-type", "bond"),
                ]),
            ),
            (
                WIRED.to_owned(),
                fields(&[
                    ("connection.interface-name", "eth0"),
                    ("connection.master", "--"),
                ]),
            ),
        ]),
        kernel: HashMap::from([("bond0".to_owned(), parse_proc(LACP_PROC))]),
        sys: HashMap::from([(
            "eth3".to_owned(),
            SysInfo {
                mac: Some("52:54:00:00:00:03".into()),
                speed: Some(1000),
                carrier: Some(true),
                master: None,
            },
        )]),
        kernel_bonds: vec!["bond0".into()],
        default_devices: HashSet::from(["eth0".to_owned()]),
    }
}

#[test]
fn modes_parse_names_and_kernel_numbers() {
    for m in Mode::ALL {
        assert_eq!(Mode::parse(m.nm()), Some(m));
    }
    assert_eq!(Mode::parse("4"), Some(Mode::Lacp));
    assert_eq!(Mode::parse("1"), Some(Mode::ActiveBackup));
    assert_eq!(Mode::parse("6"), Some(Mode::Alb));
    assert_eq!(Mode::parse("bogus"), None);
    assert_eq!(
        Mode::from_kernel("IEEE 802.3ad Dynamic link aggregation"),
        Some(Mode::Lacp)
    );
    assert_eq!(
        Mode::from_kernel("fault-tolerance (active-backup)"),
        Some(Mode::ActiveBackup)
    );
    assert_eq!(
        Mode::from_kernel("adaptive load balancing"),
        Some(Mode::Alb)
    );
    assert_eq!(
        Mode::from_kernel("load balancing (round-robin)"),
        Some(Mode::RoundRobin)
    );
    assert_eq!(Mode::from_kernel("load balancing (xor)"), Some(Mode::Xor));
}

#[test]
fn options_round_trip_keeps_unknown_keys_for_the_same_mode() {
    let o = Options::parse(
        "mode=802.3ad,miimon=200,lacp_rate=fast,xmit_hash_policy=layer3+4,ad_select=bandwidth,min_links=1",
    );
    assert_eq!(o.mode, Mode::Lacp);
    assert_eq!(o.miimon, 200);
    assert_eq!(o.lacp_rate, LacpRate::Fast);
    assert_eq!(o.hash, Hash::Layer34);
    assert_eq!(
        o.to_nm(),
        "mode=802.3ad,miimon=200,lacp_rate=fast,xmit_hash_policy=layer3+4,ad_select=bandwidth,min_links=1"
    );
    assert_eq!(Options::parse(&o.to_nm()), o);
}

#[test]
fn changing_mode_drops_options_that_belong_to_the_old_mode() {
    let mut o = Options::parse("mode=802.3ad,lacp_rate=fast,ad_select=bandwidth");
    o.mode = Mode::ActiveBackup;
    o.primary = Some("eth1".into());
    assert_eq!(o.to_nm(), "mode=active-backup,miimon=100,primary=eth1");
    o.mode = Mode::Alb;
    o.primary = None;
    assert_eq!(o.to_nm(), "mode=balance-alb,miimon=100");
    o.mode = Mode::Tlb;
    assert_eq!(
        o.to_nm(),
        "mode=balance-tlb,miimon=100,xmit_hash_policy=layer2"
    );
}

#[test]
fn options_tolerate_numeric_and_missing_values() {
    let o = Options::parse("mode=1,primary=eth2");
    assert_eq!(o.mode, Mode::ActiveBackup);
    assert_eq!(o.miimon, 100);
    assert_eq!(o.primary.as_deref(), Some("eth2"));
    assert_eq!(Options::parse("").mode, Mode::RoundRobin);
    assert_eq!(
        Options::parse("mode=4,lacp_rate=1").lacp_rate,
        LacpRate::Fast
    );
}

#[test]
fn proc_parser_reads_lacp_aggregates() {
    let k = parse_proc(LACP_PROC);
    assert_eq!(k.mode, Some(Mode::Lacp));
    assert_eq!(k.up, Some(true));
    assert_eq!(k.aggregator, Some(1));
    assert_eq!(k.lacp_rate.as_deref(), Some("fast"));
    assert_eq!(k.hash.as_deref(), Some("layer3+4"));
    assert_eq!(k.slaves.len(), 2);
    assert_eq!(k.slaves[0].device, "eth1");
    assert_eq!(k.slaves[0].speed, Some(1000));
    assert_eq!(k.slaves[0].failures, 2);
    assert_eq!(k.slaves[0].aggregator, Some(1));
    assert_eq!(k.slaves[1].aggregator, Some(2));
}

#[test]
fn proc_parser_reads_active_backup() {
    let k = parse_proc(AB_PROC);
    assert_eq!(k.mode, Some(Mode::ActiveBackup));
    assert_eq!(k.active.as_deref(), Some("eth2"));
    assert!(!k.slaves[0].up);
    assert_eq!(k.slaves[0].speed, None);
    assert_eq!(k.slaves[0].duplex, None);
    assert_eq!(k.slaves[1].speed, Some(2500));
}

#[test]
fn assemble_matches_ports_by_uuid_or_interface() {
    let s = assemble(&raw());
    assert_eq!(s.teams.len(), 1);
    let t = &s.teams[0];
    assert_eq!(t.uuid.as_deref(), Some(BOND));
    assert_eq!(t.interface, "bond0");
    assert_eq!(t.options.mode, Mode::Lacp);
    assert_eq!(t.ipv4, Ipv4::Auto);
    let devices: Vec<&str> = t.members.iter().map(|m| m.device.as_str()).collect();
    assert_eq!(devices, ["eth1", "eth2"]);
    assert_eq!(t.members[0].port.as_deref(), Some(PORT1));
    assert_eq!(t.members[1].port.as_deref(), Some(PORT2));
}

#[test]
fn adapters_list_managed_ethernet_with_team_and_route_flags() {
    let s = assemble(&raw());
    let names: Vec<&str> = s.adapters.iter().map(|a| a.device.as_str()).collect();
    assert_eq!(names, ["eth0", "eth1", "eth2", "eth3"]);
    assert!(s.adapters[0].default_route);
    assert_eq!(s.adapters[1].team.as_deref(), Some("bond0"));
    let free: Vec<&str> = s.free().map(|a| a.device.as_str()).collect();
    assert_eq!(free, ["eth0", "eth3"]);
    assert_eq!(s.adapters[3].sys.speed, Some(1000));
}

#[test]
fn lacp_must_have_a_negotiated_partner_before_counting_the_link() {
    let mut input = raw();
    let original = LACP_PROC.replace("02:00:00:00:00:aa", "00:00:00:00:00:00");
    for proc in [
        original,
        LACP_PROC.replace("port state: 61", "port state: 1"),
        LACP_PROC.replace("port state: 61", "port state: 125"),
        LACP_PROC.replace("port state: 61", "port state: 189"),
        LACP_PROC.replace("port state: 61", "port state: 13"),
    ] {
        input.kernel.insert("bond0".into(), parse_proc(&proc));
        let team = assemble(&input).teams.remove(0);
        assert_eq!(team.capacity(), None, "{proc}");
        assert_ne!(team.health(), Health::Up);
    }
}

#[test]
fn lacp_member_outside_the_aggregate_degrades_the_team() {
    let s = assemble(&raw());
    let t = &s.teams[0];
    assert_eq!(t.health(), Health::Degraded { up: 1, total: 2 });
    assert_eq!(t.capacity(), Some(1000));
    let w = t.warnings();
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].starts_with("eth2 is up but outside the LACP aggregate"));
}

#[test]
fn removal_rechecks_degraded_failover_pairs_and_requires_acknowledgment() {
    let mut input = raw();
    input.kernel.insert("bond0".into(), parse_proc(AB_PROC));
    let active = removing(&input, "eth2", PORT2).unwrap();
    assert!(active.remaining().0.is_empty());
    assert!(active.remaining().1.is_empty());
    assert!(active.preflight(&active, false).is_err());
    assert_eq!(active.preflight(&active, true), Ok(()));
    let disconnected = removing(&input, "eth1", PORT1).unwrap();
    assert_eq!(disconnected.remaining().0, ["eth2"]);
    assert_eq!(disconnected.preflight(&disconnected, false), Ok(()));
    assert!(removing(&input, "eth2", PORT1).is_err());

    input.kernel.get_mut("bond0").unwrap().slaves[0].up = true;
    let failover = removing(&input, "eth2", PORT2).unwrap();
    assert_eq!(failover.remaining().1, ["eth1"]);
    assert!(failover.remaining().0.is_empty());
    assert!(failover.needs_acknowledgment());
    assert!(failover.preflight(&active, true).is_err());
    input.sys.entry("eth2".into()).or_default().carrier = Some(false);
    let lost = removing(&input, "eth1", PORT1).unwrap();
    assert!(lost.needs_acknowledgment());
    assert!(disconnected.preflight(&lost, false).is_err());
    input.kernel.clear();
    assert!(
        removing(&input, "eth1", PORT1)
            .unwrap()
            .needs_acknowledgment()
    );
}

fn removing(data: &Raw, device: &str, port: &str) -> Result<Removal, String> {
    Removal::from_snapshot(
        &assemble(data),
        BOND,
        device,
        port,
        #[cfg(not(windows))]
        &vlans::Inventory::default(),
    )
}

#[test]
fn removal_rejects_saved_bindings_that_disagree_with_the_active_device() {
    let mut input = raw();
    input.kernel.insert("bond0".into(), parse_proc(AB_PROC));
    input
        .details
        .get_mut(PORT2)
        .unwrap()
        .insert("connection.interface-name".into(), "eth3".into());
    // eth2 is still the live port. It must not reappear as a surviving kernel-only link.
    assert!(removing(&input, "eth3", PORT2).is_err());
    assert!(removing(&input, "eth2", PORT2).is_err());
    assert!(removing(&input, "eth1", PORT1).is_err());
    assert_eq!(assemble(&input).team(BOND).unwrap().capacity(), None);
}

#[test]
fn removal_rechecks_the_kernel_master_of_both_selected_and_surviving_ports() {
    let mut input = raw();
    input.kernel.insert("bond0".into(), parse_proc(AB_PROC));
    for device in ["eth1", "eth2"] {
        input.sys.entry(device.into()).or_default().master = Some("bond0".into());
    }
    let reviewed = removing(&input, "eth1", PORT1).unwrap();
    assert_eq!(reviewed.remaining().0, ["eth2"]);
    for device in ["eth1", "eth2"] {
        input.sys.get_mut(device).unwrap().master = Some("bond1".into());
        assert!(removing(&input, "eth1", PORT1).is_err());
        input.sys.get_mut(device).unwrap().master = None;
        let changed = removing(&input, "eth1", PORT1).unwrap();
        assert!(reviewed.preflight(&changed, true).is_err());
        input.sys.get_mut(device).unwrap().master = Some("bond0".into());
    }
}

#[test]
fn duplicate_port_profiles_are_reviewed_by_uuid_and_count_a_device_once() {
    const OTHER: &str = "aaaaaaaa-0000-0000-0000-000000000005";
    let mut input = raw();
    let mut duplicate = input.connections[1].clone();
    duplicate.uuid = OTHER.into();
    duplicate.active = false;
    duplicate.device = None;
    input.connections.insert(1, duplicate);
    input
        .details
        .insert(OTHER.into(), input.details[PORT1].clone());
    let active = removing(&input, "eth1", PORT1).unwrap();
    let saved = removing(&input, "eth1", OTHER).unwrap();
    assert!(active.port_active);
    assert!(!saved.port_active);
    assert!(active.remaining().0.is_empty());
    assert_eq!(saved.remaining().0, ["eth1"]);
    assert!(active.preflight(&saved, true).is_err());
    assert!(removing(&input, "eth2", OTHER).is_err());
    assert_eq!(saved.team.capacity(), Some(1000));
    input.connections[1].active = true;
    input.connections[1].device = Some("eth1".into());
    input.kernel.get_mut("bond0").unwrap().min_links = Some(2);
    let remaining = removing(&input, "eth2", PORT2).unwrap();
    assert_eq!(remaining.remaining().0, ["eth1"]);
    assert_eq!(remaining.team.adapter_count(), 2);
    assert_eq!(remaining.team.capacity(), Some(1000));
    assert!(remaining.needs_acknowledgment());
}

#[test]
fn removal_needs_lacp_forwarding_on_both_ends_and_enough_remaining_links() {
    let mut input = raw();
    let review = |data: &Raw| {
        Removal::from_snapshot(
            &assemble(data),
            BOND,
            "eth1",
            PORT1,
            #[cfg(not(windows))]
            &vlans::Inventory::default(),
        )
        .unwrap()
    };
    assert!(review(&input).needs_acknowledgment());
    input.kernel.get_mut("bond0").unwrap().slaves[1].aggregator = Some(1);
    let healthy = review(&input);
    assert_eq!(healthy.remaining().0, ["eth2"]);
    assert_eq!(healthy.preflight(&healthy, false), Ok(()));
    for (actor, partner) in [(13, 61), (61, 13), (125, 61), (61, 189)] {
        let mut degraded = raw();
        let other = &mut degraded.kernel.get_mut("bond0").unwrap().slaves[1];
        other.aggregator = Some(1);
        other.actor_state = Some(actor);
        other.partner_state = Some(partner);
        let fresh = review(&degraded);
        assert!(fresh.needs_acknowledgment());
        assert!(healthy.preflight(&fresh, true).is_err());
    }
    input.connections[2].active = false;
    assert!(review(&input).needs_acknowledgment());
    input.connections[2].active = true;
    input.kernel.get_mut("bond0").unwrap().min_links = Some(2);
    let limited = review(&input);
    assert_eq!(limited.remaining().0, ["eth2"]);
    assert_eq!(limited.minimum(), 2);
    assert!(limited.needs_acknowledgment());
    assert!(healthy.preflight(&limited, true).is_err());
}

#[test]
fn healthy_lacp_sums_member_speeds() {
    let mut r = raw();
    let mut k = parse_proc(LACP_PROC);
    k.slaves[1].aggregator = Some(1);
    r.kernel.insert("bond0".into(), k);
    let t = assemble(&r).teams.remove(0);
    assert_eq!(t.health(), Health::Up);
    assert_eq!(t.capacity(), Some(2000));
    assert!(t.warnings().is_empty());
}

#[test]
fn mixed_speeds_warn_for_lacp() {
    let mut r = raw();
    let mut k = parse_proc(LACP_PROC);
    k.slaves[1].aggregator = Some(1);
    k.slaves[1].speed = Some(2500);
    r.kernel.insert("bond0".into(), k);
    let t = assemble(&r).teams.remove(0);
    assert!(t.warnings().iter().any(|w| w.contains("different speeds")));
}

#[test]
fn active_backup_capacity_is_the_active_member() {
    let mut r = raw();
    r.details.get_mut(BOND).unwrap().insert(
        "bond.options".into(),
        "mode=active-backup,miimon=100,primary=eth1".into(),
    );
    r.kernel.insert("bond0".into(), parse_proc(AB_PROC));
    let t = assemble(&r).teams.remove(0);
    assert_eq!(t.mode(), Mode::ActiveBackup);
    assert!(t.members[1].current);
    assert_eq!(t.health(), Health::Degraded { up: 1, total: 2 });
    assert_eq!(t.capacity(), Some(2500));
    assert!(
        t.warnings()
            .iter()
            .any(|w| w.starts_with("eth1 has no link"))
    );
}

#[test]
fn inactive_team_reports_inactive_without_warnings() {
    let mut r = raw();
    r.connections[0].active = false;
    r.kernel_bonds.clear();
    r.kernel.clear();
    let s = assemble(&r);
    assert_eq!(s.teams.len(), 1);
    let t = &s.teams[0];
    assert_eq!(t.health(), Health::Inactive);
    assert_eq!(t.capacity(), None);
    assert!(t.warnings().is_empty());
}

#[test]
fn kernel_bond_outside_networkmanager_is_listed_read_only() {
    let mut r = raw();
    r.kernel_bonds.push("bond7".into());
    r.kernel.insert("bond7".into(), parse_proc(AB_PROC));
    let s = assemble(&r);
    let t = s.team("bond7").unwrap();
    assert!(!t.managed());
    assert_eq!(t.mode(), Mode::ActiveBackup);
    let devices: Vec<&str> = t.members.iter().map(|m| m.device.as_str()).collect();
    assert_eq!(devices, ["eth1", "eth2"]);
}

#[test]
fn unmanaged_ports_and_other_port_types_are_ignored() {
    let mut r = raw();
    r.details
        .get_mut(PORT2)
        .unwrap()
        .insert("connection.port-type".into(), "bridge".into());
    let s = assemble(&r);
    let devices: Vec<&str> = s.teams[0]
        .members
        .iter()
        .map(|m| m.device.as_str())
        .collect();
    assert_eq!(devices, ["eth1", "eth2"]);
    assert_eq!(s.teams[0].members[1].port, None);
}

fn spec(members: &[&str]) -> Spec {
    Spec {
        name: "Team 2".into(),
        interface: "bond1".into(),
        options: Options::new(Mode::Alb),
        ipv4: Ipv4::Auto,
        members: members.iter().map(|m| (*m).to_owned()).collect(),
    }
}

#[test]
fn validation_accepts_free_adapters() {
    let s = assemble(&raw());
    assert_eq!(validate(&spec(&["eth3"]), &s), Ok(()));
    assert_eq!(validate(&spec(&["eth0", "eth3"]), &s), Ok(()));
}

#[test]
fn validation_rejects_bad_specs() {
    let s = assemble(&raw());
    let err = |sp: Spec| validate(&sp, &s).unwrap_err();
    assert!(err(spec(&[])).contains("at least one"));
    assert!(err(spec(&["eth1"])).contains("already belongs to bond0"));
    assert!(err(spec(&["eth9"])).contains("no longer available"));
    assert!(err(spec(&["eth3", "eth3"])).contains("twice"));
    let mut sp = spec(&["eth3"]);
    sp.interface = "bond0".into();
    assert!(err(sp).contains("already in use"));
    let mut sp = spec(&["eth3"]);
    sp.interface = "bond 1".into();
    assert!(err(sp).contains("Interface names"));
    let mut sp = spec(&["eth3"]);
    sp.interface = "averyveryverylongname".into();
    assert!(err(sp).contains("Interface names"));
    let mut sp = spec(&["eth3"]);
    sp.name = "Team 1".into();
    assert!(err(sp).contains("already exists"));
    let mut sp = spec(&["eth3"]);
    sp.name = "  ".into();
    assert!(err(sp).contains("name"));
    let mut sp = spec(&["eth3"]);
    sp.options = Options::new(Mode::ActiveBackup);
    sp.options.primary = Some("eth0".into());
    assert!(err(sp).contains("isn't in this team"));
}

#[test]
fn manual_addresses_are_validated() {
    let manual = |a: &str, g: Option<&str>, d: &[&str]| Ipv4::Manual {
        addresses: vec![a.into()],
        gateway: g.map(Into::into),
        dns: d.iter().map(|x| (*x).to_owned()).collect(),
    };
    assert_eq!(
        manual(
            "192.168.1.20/24",
            Some("192.168.1.1"),
            &["1.1.1.1", "9.9.9.9"]
        )
        .validate(),
        Ok(())
    );
    assert!(
        manual("192.168.1.20", None, &[])
            .validate()
            .unwrap_err()
            .contains("prefix")
    );
    assert!(manual("192.168.1.300/24", None, &[]).validate().is_err());
    assert!(
        manual("192.168.1.20/33", None, &[])
            .validate()
            .unwrap_err()
            .contains("between 1 and 32")
    );
    assert!(manual("0.0.0.0/8", None, &[]).validate().is_err());
    assert!(
        manual("10.0.0.2/8", Some("gateway"), &[])
            .validate()
            .unwrap_err()
            .contains("Gateway")
    );
    assert!(
        manual("10.0.0.2/8", None, &["dns.example"])
            .validate()
            .unwrap_err()
            .contains("DNS")
    );
}

#[test]
fn bond_creation_sets_both_address_families_and_edits_preserve_ipv6() {
    let manual = Ipv4::Manual {
        addresses: vec!["192.0.2.10/24".into()],
        gateway: None,
        dns: vec![],
    };
    for (ip, v4, v6) in [
        (Ipv4::Auto, "auto", "auto"),
        (manual, "manual", "auto"),
        (Ipv4::Disabled, "disabled", "disabled"),
    ] {
        let mut bond = spec(&["eth3"]);
        bond.ipv4 = ip;
        let args = bond.arguments();
        for (key, expected) in [("ipv4.method", v4), ("ipv6.method", v6)] {
            let values = args
                .as_chunks::<2>()
                .0
                .iter()
                .filter(|p| p[0] == key)
                .map(|p| p[1].as_str())
                .collect::<Vec<_>>();
            assert_eq!(values, [expected], "{args:?}");
        }
        let edit = bond.ipv4.changes_from(&Ipv4::Other("shared".into()));
        assert!(edit.windows(2).any(|w| w == ["ipv4.method", v4]));
        assert!(!edit.iter().any(|a| a.starts_with("ipv6.")));
    }
}

#[test]
fn ipv4_settings_map_to_nmcli_arguments() {
    assert_eq!(
        Ipv4::Manual {
            addresses: vec!["10.9.0.1/24".into()],
            gateway: None,
            dns: vec!["1.1.1.1".into(), "9.9.9.9".into()],
        }
        .args(),
        [
            "ipv4.method",
            "manual",
            "ipv4.addresses",
            "10.9.0.1/24",
            "ipv4.gateway",
            "",
            "ipv4.dns",
            "1.1.1.1,9.9.9.9",
        ]
    );
    assert_eq!(
        Ipv4::Disabled.args(),
        [
            "ipv4.method",
            "disabled",
            "ipv4.addresses",
            "",
            "ipv4.gateway",
            "",
            "ipv4.dns",
            ""
        ]
    );
    assert!(Ipv4::Auto.args().iter().all(|a| !a.starts_with("ipv6")));
    assert!(Ipv4::Other("shared".into()).args().is_empty());
}

#[test]
fn ipv4_reads_manual_settings_from_nmcli_fields() {
    let f = fields(&[
        ("ipv4.method", "manual"),
        ("ipv4.addresses", "10.9.0.1/24, 10.9.0.2/24"),
        ("ipv4.gateway", "--"),
        ("ipv4.dns", "1.1.1.1,9.9.9.9"),
    ]);
    assert_eq!(
        Ipv4::from_fields(&f),
        Ipv4::Manual {
            addresses: vec!["10.9.0.1/24".into(), "10.9.0.2/24".into()],
            gateway: None,
            dns: vec!["1.1.1.1".into(), "9.9.9.9".into()],
        }
    );
    assert_eq!(
        Ipv4::from_fields(&fields(&[("ipv4.method", "shared")])),
        Ipv4::Other("shared".into())
    );
}

#[test]
fn helpers_parse_nmcli_and_ip_output() {
    assert_eq!(
        parse_added(&format!("Connection 'Team 2' ({BOND}) successfully added.")).as_deref(),
        Some(BOND)
    );
    assert_eq!(parse_added("Error: nope"), None);
    let d = parse_default_devices(
        "default via 10.0.0.1 dev eth0 proto dhcp metric 100\ndefault via fe80::1 dev bond0 proto ra metric 300 pref medium\n",
    );
    assert_eq!(d, HashSet::from(["eth0".to_owned(), "bond0".to_owned()]));
    let c = parse_connections("not-a-uuid:bond:yes::x\n");
    assert!(c.is_empty());
    let devs = parse_devices("en\\:x:ethernet:connected:\n");
    assert!(devs.is_empty());
}

#[test]
fn next_names_skip_used_ones() {
    let s = assemble(&raw());
    assert_eq!(s.next_interface(), "bond1");
    assert_eq!(s.next_name(), "Team 2");
}

#[test]
fn active_team_without_kernel_details_is_reported_active() {
    let mut r = raw();
    r.kernel.clear();
    let t = assemble(&r).teams.remove(0);
    assert_eq!(t.health(), Health::Active);
    assert_eq!(t.capacity(), None);
    assert!(t.members.iter().all(|m| m.link.is_none()));
}

#[test]
fn idle_kernel_bonds_are_hidden_but_reserve_their_name() {
    let mut r = raw();
    r.kernel_bonds.push("bond1".into());
    r.kernel.insert("bond1".into(), Kernel::default());
    let s = assemble(&r);
    assert!(s.team("bond1").is_none());
    assert_eq!(s.next_interface(), "bond2");
    let mut sp = spec(&["eth3"]);
    sp.interface = "bond1".into();
    assert!(validate(&sp, &s).unwrap_err().contains("already in use"));
    sp.interface = "wlan0".into();
    assert!(validate(&sp, &s).unwrap_err().contains("already in use"));
}

fn wait_until(what: &str, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
    for _ in 0..40 {
        let s = snapshot().expect("NetworkManager snapshot");
        if f(&s) {
            return s;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    panic!("timed out waiting for {what}: {:#?}", snapshot());
}

fn done(o: Outcome) {
    assert!(matches!(o, Outcome::Done(_)), "{o:?}");
}

fn remove_member(uuid: &str, device: &str) -> Outcome {
    let snap = snapshot().unwrap();
    let member = snap
        .team(uuid)
        .unwrap()
        .members
        .iter()
        .find(|m| m.device == device)
        .unwrap();
    Removal::review(uuid, device, member.port.as_deref().unwrap())
        .unwrap()
        .apply(true)
}

#[test]
#[ignore = "needs a disposable NetworkManager with spare adapters in WAYPOINT_NM_TEAM_DEVICES"]
fn real_networkmanager_bond_lifecycle() {
    let devs = team_devices();
    let s = snapshot().expect("snapshot");
    for d in &devs {
        assert!(
            s.free().any(|a| &a.device == d),
            "{d} is not free: {:#?}",
            s.adapters
        );
    }
    let mut options = Options::new(Mode::ActiveBackup);
    options.primary = Some(devs[0].clone());
    let ipv4 = Ipv4::Manual {
        addresses: vec!["10.231.0.1/24".into()],
        gateway: None,
        dns: vec!["10.231.0.53".into()],
    };
    done(create(&Spec {
        name: "Waypoint check".into(),
        interface: "wpbond0".into(),
        options,
        ipv4: ipv4.clone(),
        members: devs[..2].to_vec(),
    }));
    let s = wait_until("an active-backup team with two linked members", |s| {
        s.team("wpbond0").is_some_and(|t| {
            t.active
                && t.mode() == Mode::ActiveBackup
                && t.members.len() == 2
                && t.members
                    .iter()
                    .all(|m| m.link == Some(true) && m.port_active)
        })
    });
    let t = s.team("wpbond0").unwrap().clone();
    let uuid = t.uuid.clone().unwrap();
    eprintln!("created: {t:#?}");
    assert_eq!(t.name, "Waypoint check");
    assert_eq!(t.ipv4, ipv4);
    assert_eq!(t.health(), Health::Up);
    assert!(t.capacity().is_some());
    assert!(t.members.iter().any(|m| m.current));
    for d in &devs[..2] {
        let a = s.adapters.iter().find(|a| &a.device == d).unwrap();
        assert_eq!(a.team.as_deref(), Some("wpbond0"));
        assert_eq!(a.sys.master.as_deref(), Some("wpbond0"));
    }

    let mut lacp = Options::new(Mode::Lacp);
    lacp.lacp_rate = LacpRate::Fast;
    lacp.hash = Hash::Layer34;
    done(update(&uuid, &lacp, Some(&Ipv4::Disabled), None));
    let s = wait_until("the team to switch to LACP with both members", |s| {
        s.team("wpbond0").is_some_and(|t| {
            t.kernel.as_ref().and_then(|k| k.mode) == Some(Mode::Lacp)
                && t.members.iter().filter(|m| m.link == Some(true)).count() == 2
        })
    });
    let t = s.team("wpbond0").unwrap();
    eprintln!("lacp: {t:#?}");
    assert_eq!(t.ipv4, Ipv4::Disabled);
    let k = t.kernel.as_ref().unwrap();
    assert_eq!(k.lacp_rate.as_deref(), Some("fast"));
    assert_eq!(k.hash.as_deref(), Some("layer3+4"));

    done(add_member(&uuid, &devs[2]));
    wait_until("the third member to join", |s| {
        s.team("wpbond0")
            .is_some_and(|t| t.members.iter().filter(|m| m.link == Some(true)).count() == 3)
    });
    done(remove_member(&uuid, &devs[2]));
    wait_until("the third member to leave", |s| {
        s.team("wpbond0").is_some_and(|t| t.members.len() == 2)
            && s.free().any(|a| a.device == devs[2])
    });

    done(remove(&uuid));
    let s = wait_until("the team to disappear", |s| {
        s.team("wpbond0").is_none() && devs.iter().all(|d| s.free().any(|a| &a.device == d))
    });
    assert!(s.teams.iter().all(|t| t.name != "Waypoint check"));
}

#[test]
fn manual_addresses_reject_network_broadcast_and_off_subnet_gateways() {
    let manual = |a: &str, g: Option<&str>| Ipv4::Manual {
        addresses: vec![a.into()],
        gateway: g.map(Into::into),
        dns: Vec::new(),
    };
    assert!(manual("192.168.1.0/24", None).validate().is_err());
    assert!(manual("192.168.1.255/24", None).validate().is_err());
    assert_eq!(manual("192.168.1.255/32", None).validate(), Ok(()));
    assert_eq!(manual("10.0.0.1/31", None).validate(), Ok(()));
    assert!(
        manual("192.168.1.20/24", Some("192.168.2.1"))
            .validate()
            .unwrap_err()
            .contains("isn't reachable")
    );
    assert!(
        manual("192.168.1.20/24", Some("192.168.1.20"))
            .validate()
            .is_err()
    );
    let v6dns = Ipv4::Manual {
        addresses: vec!["10.1.0.2/24".into()],
        gateway: None,
        dns: vec!["2606:4700::1111".into()],
    };
    assert!(v6dns.validate().unwrap_err().contains("IPv4"));
}

#[test]
fn unknown_hash_policy_and_arp_monitoring_survive_a_round_trip() {
    let o = Options::parse("mode=802.3ad,xmit_hash_policy=encap3+4,lacp_rate=fast");
    assert_eq!(
        o.to_nm(),
        "mode=802.3ad,miimon=100,lacp_rate=fast,xmit_hash_policy=encap3+4"
    );
    let mut changed = o.clone();
    changed.hash = Hash::Layer34;
    assert_eq!(
        changed.to_nm(),
        "mode=802.3ad,miimon=100,lacp_rate=fast,xmit_hash_policy=layer3+4"
    );
    let arp = Options::parse("mode=active-backup,arp_interval=1000,arp_ip_target=10.0.0.1");
    assert_eq!(arp.miimon, 0);
    assert_eq!(
        arp.to_nm(),
        "mode=active-backup,arp_interval=1000,arp_ip_target=10.0.0.1"
    );
    assert_eq!(validate_options(&arp, &[]), Ok(()));
}

#[test]
fn primary_is_kept_for_load_balancing_modes() {
    let o = Options::parse("mode=balance-alb,primary=eth1");
    assert_eq!(o.primary.as_deref(), Some("eth1"));
    assert_eq!(o.to_nm(), "mode=balance-alb,miimon=100,primary=eth1");
    let x = Options::parse("mode=balance-xor,primary=eth1");
    assert_eq!(
        x.to_nm(),
        "mode=balance-xor,miimon=100,xmit_hash_policy=layer2"
    );
}

#[test]
fn ports_by_interface_prefer_the_active_profile_and_orphans_are_listed() {
    let mut r = raw();
    let stale = "aaaaaaaa-0000-0000-0000-0000000000ff";
    r.connections.insert(
        0,
        ConnRow {
            uuid: stale.into(),
            kind: "bond".into(),
            active: false,
            device: None,
            name: "Old bond0".into(),
        },
    );
    r.details.insert(
        stale.into(),
        fields(&[
            ("connection.interface-name", "bond0"),
            ("bond.options", "mode=1"),
        ]),
    );
    let lost = "aaaaaaaa-0000-0000-0000-0000000000fe";
    r.connections.push(ConnRow {
        uuid: lost.into(),
        kind: "802-3-ethernet".into(),
        active: false,
        device: None,
        name: "Gone port eth3".into(),
    });
    r.details.insert(
        lost.into(),
        fields(&[
            ("connection.interface-name", "eth3"),
            ("connection.master", "aaaaaaaa-0000-0000-0000-00000000dead"),
            ("connection.slave-type", "bond"),
        ]),
    );
    let s = assemble(&r);
    let old = s.team(stale).unwrap();
    assert!(old.members.is_empty(), "{:?}", old.members);
    let live = s.team(BOND).unwrap();
    assert!(live.members[0].by_uuid);
    assert!(!live.members[1].by_uuid);
    assert_eq!(live.members.len(), 2);
    assert_eq!(s.orphans.len(), 1);
    assert_eq!(s.orphans[0].device.as_deref(), Some("eth3"));
    assert!(s.restorable("eth0"));
    assert!(!s.restorable("eth9"));
}

#[test]
fn adapters_remember_their_active_profile() {
    let s = assemble(&raw());
    let eth0 = s.adapters.iter().find(|a| a.device == "eth0").unwrap();
    assert_eq!(eth0.profile.as_deref(), Some(WIRED));
    let eth3 = s.adapters.iter().find(|a| a.device == "eth3").unwrap();
    assert_eq!(eth3.profile, None);
}

fn team_devices() -> Vec<String> {
    let devs: Vec<String> = std::env::var("WAYPOINT_NM_TEAM_DEVICES")
        .expect("WAYPOINT_NM_TEAM_DEVICES")
        .split(',')
        .map(str::to_owned)
        .collect();
    assert_eq!(devs.len(), 3);
    devs
}

fn nm(args: &[&str]) -> String {
    nmcli(args).unwrap_or_else(|e| panic!("nmcli {args:?}: {}", e.message()))
}

#[test]
#[ignore = "needs a disposable NetworkManager with spare adapters in WAYPOINT_NM_TEAM_DEVICES"]
fn real_networkmanager_profile_lifecycle() {
    let devs = team_devices();
    let out = nm(&[
        "connection",
        "add",
        "type",
        "bond",
        "con-name",
        "Waypoint idle",
        "ifname",
        "wpbond1",
        "bond.options",
        "mode=active-backup,miimon=100,primary=wpp1",
        "connection.autoconnect",
        "no",
        "ipv4.method",
        "disabled",
        "ipv6.method",
        "disabled",
    ]);
    let uuid = parse_added(&out).expect("bond uuid");
    for d in &devs[..2] {
        let name = format!("Waypoint idle port {d}");
        nm(&[
            "connection",
            "add",
            "type",
            "ethernet",
            "con-name",
            &name,
            "ifname",
            d,
            "master",
            &uuid,
            "slave-type",
            "bond",
            "connection.autoconnect",
            "no",
        ]);
    }
    let raw_port = nm(&[
        "-t",
        "-e",
        "no",
        "-f",
        "connection",
        "connection",
        "show",
        "id",
        "Waypoint idle port wpp1",
    ]);
    eprintln!("port fields:\n{raw_port}");
    let raw_bond = nm(&[
        "-t",
        "-e",
        "no",
        "-f",
        "bond",
        "connection",
        "show",
        "uuid",
        &uuid,
    ]);
    eprintln!("bond fields:\n{raw_bond}");
    let s = snapshot().expect("snapshot");
    let t = s.team(&uuid).cloned().expect("team listed");
    eprintln!("idle team: {t:#?}");
    assert!(!t.active);
    assert_eq!(t.interface, "wpbond1");
    assert_eq!(t.health(), Health::Inactive);
    assert_eq!(t.options.mode, Mode::ActiveBackup);
    eprintln!("primary read back: {:?}", t.options.primary);
    assert_eq!(t.ipv4, Ipv4::Disabled);
    let mut ab = t.options.clone();
    ab.primary = Some(devs[1].clone());
    let o = update(&uuid, &ab, None, None);
    let kept = snapshot()
        .unwrap()
        .team(&uuid)
        .unwrap()
        .options
        .primary
        .clone();
    eprintln!("primary after update: {kept:?} ({o:?})");
    match (&o, kept.as_deref()) {
        (Outcome::Done(m), Some(p)) if p == devs[1] => assert!(!m.contains("primary")),
        (Outcome::Done(m), _) => assert!(m.contains("didn't keep the primary"), "{m}"),
        _ => panic!("{o:?}"),
    }
    let members: Vec<&str> = t.members.iter().map(|m| m.device.as_str()).collect();
    assert_eq!(members, [devs[0].as_str(), devs[1].as_str()]);
    assert!(t.members.iter().all(|m| m.by_uuid && m.port.is_some()));
    assert!(s.orphans.is_empty(), "{:?}", s.orphans);

    let mut lacp = Options::new(Mode::Lacp);
    lacp.lacp_rate = LacpRate::Fast;
    let manual = Ipv4::Manual {
        addresses: vec!["10.231.1.1/24".into(), "10.231.1.2/24".into()],
        gateway: Some("10.231.1.254".into()),
        dns: vec!["10.231.1.53".into()],
    };
    done(update(&uuid, &lacp, Some(&manual), None));
    let t = snapshot().unwrap().team(&uuid).cloned().unwrap();
    assert_eq!(t.options.mode, Mode::Lacp);
    assert_eq!(t.options.lacp_rate, LacpRate::Fast);
    assert_eq!(t.ipv4, manual);
    let mut edited = manual.clone();
    if let Ipv4::Manual { dns, .. } = &mut edited {
        dns.push("10.231.1.54".into());
    }
    let original = Some((&t.options, &t.ipv4));
    done(update(&uuid, &t.options, Some(&edited), original));
    let raw = nm(&["-g", "ipv4.addresses", "connection", "show", "uuid", &uuid]);
    assert!(
        raw.contains("10.231.1.1/24") && raw.contains("10.231.1.2/24"),
        "{raw}"
    );
    assert!(matches!(
        update(&uuid, &t.options, Some(&manual), original),
        Outcome::Failed(_)
    ));
    assert_eq!(snapshot().unwrap().team(&uuid).unwrap().ipv4, edited);
    let mac_port = parse_added(&nm(&[
        "connection",
        "add",
        "type",
        "ethernet",
        "con-name",
        "Waypoint MAC port",
        "ifname",
        "*",
        "master",
        &uuid,
        "slave-type",
        "bond",
        "connection.autoconnect",
        "no",
        "802-3-ethernet.mac-address",
        "02:00:00:00:00:49",
    ]))
    .unwrap();
    let s = snapshot().unwrap();
    assert!(!s.orphans.iter().any(|o| o.uuid == mac_port));
    delete(&mac_port).unwrap();
    let six = nm(&[
        "-t",
        "-e",
        "no",
        "-f",
        "ipv6.method",
        "connection",
        "show",
        "uuid",
        &uuid,
    ]);
    assert_eq!(six.trim(), "ipv6.method:disabled");

    done(remove_member(&uuid, &devs[1]));
    let t = snapshot().unwrap().team(&uuid).cloned().unwrap();
    assert_eq!(t.members.len(), 1);

    done(remove(&uuid));
    let s = snapshot().unwrap();
    assert!(s.team(&uuid).is_none());
    assert!(s.orphans.is_empty(), "{:?}", s.orphans);
    let left = nm(&["-t", "-f", "NAME", "connection", "show"]);
    assert!(!left.contains("Waypoint idle"), "{left}");
}

#[test]
#[ignore = "needs a disposable NetworkManager without kernel bonding"]
fn real_networkmanager_create_rolls_back() {
    let devs = team_devices();
    let o = create(&Spec {
        name: "Waypoint rollback".into(),
        interface: "wpbond2".into(),
        options: Options::new(Mode::Alb),
        ipv4: Ipv4::Disabled,
        members: devs[..2].to_vec(),
    });
    eprintln!("create: {o:?}");
    assert!(
        matches!(&o, Outcome::Failed(m) if m.contains("removed")),
        "{o:?}"
    );
    let s = snapshot().unwrap();
    assert!(s.team("wpbond2").is_none());
    assert!(s.orphans.is_empty(), "{:?}", s.orphans);
    for d in &devs {
        assert!(s.free().any(|a| &a.device == d), "{d}: {:#?}", s.adapters);
    }
    let left = nm(&["-t", "-f", "NAME", "connection", "show"]);
    assert!(!left.contains("Waypoint rollback"), "{left}");
}

#[test]
fn live_controller_with_unbound_port_is_not_orphaned() {
    let mut r = raw();
    let row = r.connections.iter_mut().find(|c| c.uuid == PORT1).unwrap();
    row.device = None;
    row.active = false;
    r.details.insert(
        PORT1.into(),
        fields(&[
            ("connection.master", BOND),
            ("connection.slave-type", "bond"),
            ("802-3-ethernet.mac-address", "52:54:00:00:00:03"),
        ]),
    );
    let s = assemble(&r);
    assert!(s.team(BOND).is_some());
    assert!(
        !s.orphans.iter().any(|p| p.uuid == PORT1),
        "present controller, orphans = {:?}",
        s.orphans
    );
}

#[test]
fn dns_only_edit_preserves_secondary_address() {
    let f = fields(&[
        ("ipv4.method", "manual"),
        ("ipv4.addresses", "192.0.2.5/24, 192.0.2.6/24"),
    ]);
    let before = Ipv4::from_fields(&f);
    let mut ip = before.clone();
    if let Ipv4::Manual { dns, .. } = &mut ip {
        dns.push("192.0.2.53".into())
    }
    assert_eq!(ip.changes_from(&before), ["ipv4.dns", "192.0.2.53"]);
    assert!(
        ip.args().join(" ").contains("192.0.2.6/24"),
        "emitted {:?}",
        ip.args()
    );
}

#[test]
fn mismatched_mac_is_not_restorable() {
    let mut s = assemble(&raw());
    s.standalone = vec![Standalone {
        uuid: WIRED.into(),
        interface: Some("eth3".into()),
        mac: Some("52:54:00:00:00:04".into()),
    }];
    assert!(!s.restorable("eth3"));
}

#[test]
fn gateway_excludes_network_and_broadcast() {
    for gateway in ["192.0.2.255", "192.0.2.0"] {
        let m = Ipv4::Manual {
            addresses: vec!["192.0.2.1/24".into()],
            gateway: Some(gateway.into()),
            dns: vec![],
        };
        assert!(m.validate().is_err(), "accepted {gateway}");
    }
}

#[test]
fn bond_requires_carrier_even_with_a_linked_lacp_member() {
    let mut r = raw();
    let k = r.kernel.get_mut("bond0").unwrap();
    k.up = Some(false);
    let t = assemble(&r).teams.remove(0);
    assert_eq!(t.health(), Health::Down);
    assert_eq!(t.capacity(), None);
    assert!(!t.members.iter().any(|m| t.carrying(m)));
}

#[test]
fn incomplete_kernel_data_is_not_reported_as_a_carrier_failure() {
    let mut r = raw();
    r.kernel.get_mut("bond0").unwrap().up = None;
    let t = assemble(&r).teams.remove(0);
    assert_eq!(t.health(), Health::Active);
    assert_eq!(t.capacity(), None);
}

#[test]
fn every_manual_address_is_validated_and_a_gateway_can_use_the_second_subnet() {
    let mut m = Ipv4::Manual {
        addresses: vec!["192.0.2.4/24".into(), "198.51.100.4/24".into()],
        gateway: Some("198.51.100.1".into()),
        dns: vec![],
    };
    assert_eq!(m.validate(), Ok(()));
    if let Ipv4::Manual { addresses, .. } = &mut m {
        addresses.push("10.0.0.256/24".into());
    }
    assert!(m.validate().is_err());
}

#[test]
#[ignore = "needs a disposable NetworkManager with virtual Ethernet pairs and no LACP partner"]
fn real_networkmanager_no_carrier() {
    let devs = team_devices();
    let options = Options::parse("mode=802.3ad,miimon=100,min_links=2,lacp_rate=fast");
    done(create(&Spec {
        name: "Waypoint minimum links".into(),
        interface: "wpbond6".into(),
        members: devs[..2].to_vec(),
        ipv4: Ipv4::Disabled,
        options,
    }));
    std::thread::sleep(std::time::Duration::from_secs(4));
    let t = snapshot().unwrap().team("wpbond6").unwrap().clone();
    let carrier = std::fs::read_to_string("/sys/class/net/wpbond6/carrier").unwrap();
    let threshold = std::fs::read_to_string("/sys/class/net/wpbond6/bonding/min_links").unwrap();
    done(remove(t.uuid.as_deref().unwrap()));
    assert_eq!(threshold.trim(), "2");
    assert_eq!(carrier.trim(), "0");
    assert_eq!(t.kernel.as_ref().unwrap().up, Some(false));
    assert_eq!(t.health(), Health::Down);
    assert!(t.capacity().is_none_or(|c| c == 0));
}

#[test]
fn missing_link_speed_or_active_port_cannot_use_a_standby_speed() {
    let mut t = assemble(&raw()).teams.remove(0);
    t.kernel = Some(parse_proc(AB_PROC));
    for member in &mut t.members {
        member.link = Some(true);
        member.current = member.device == "eth2";
        member.speed = (!member.current).then_some(10_000);
    }
    assert_eq!(t.capacity(), None);
    for member in &mut t.members {
        member.current = false;
        member.speed = Some(10_000);
    }
    assert_eq!(t.capacity(), None);
}

#[test]
fn a_partial_speed_sum_is_not_the_link_capacity() {
    let mut t = assemble(&raw()).teams.remove(0);
    t.members[1].aggregator = t.members[0].aggregator;
    t.members[1].speed = None;
    assert_eq!(t.health(), Health::Up);
    assert_eq!(t.capacity(), None);
}

#[test]
fn a_down_carrier_overrides_older_up_details() {
    let mut fixture = raw();
    fixture.sys.entry("bond0".into()).or_default().carrier = Some(false);
    let t = assemble(&fixture).teams.remove(0);
    assert_eq!(t.health(), Health::Down);
    assert_eq!(t.capacity(), None);
}

#[cfg(not(windows))]
#[test]
#[ignore = "requires the isolated veth pair and tagged peer in teaming-nm-check.sh"]
fn real_networkmanager_vlan_lifecycle() {
    use vlans::{Change, Spec};
    let devices = team_devices();
    assert_eq!(devices[2], "wpp3");
    assert_eq!(
        std::env::var("WAYPOINT_VLAN_PEER").as_deref(),
        Ok("wpq3.300")
    );
    let parent_id = parse_added(&nm(&[
        "connection",
        "add",
        "type",
        "ethernet",
        "ifname",
        "wpp3",
        "con-name",
        "Waypoint VLAN parent",
        "connection.autoconnect",
        "no",
        "ipv4.method",
        "disabled",
        "ipv6.method",
        "disabled",
    ]))
    .unwrap();
    up(&parent_id).unwrap();
    let initial = vlans::load().unwrap();
    let parent = initial
        .parents
        .iter()
        .find(|p| p.name == "wpp3")
        .unwrap()
        .clone();
    assert!(parent.active);
    let add = Spec {
        parent: parent.clone(),
        tag: 300,
        interface: "wpp3.300".into(),
        address: Ipv4::Manual {
            addresses: vec!["192.0.2.1/30".into()],
            gateway: None,
            dns: vec![],
        },
        activate: true,
    };
    done(Change::Add(add.clone()).apply());
    assert!(matches!(
        Change::Add(add.clone()).apply(),
        Outcome::Failed(_)
    ));
    let link = run("ip", &["-d", "link", "show", "wpp3.300"]).unwrap();
    assert!(link.contains("802.1Q id 300"), "{link}");
    check_vlan_datagram();
    done(
        Change::Add(Spec {
            tag: 31,
            interface: "wpp3.31".into(),
            address: Ipv4::Auto,
            activate: false,
            ..add
        })
        .apply(),
    );
    let state = vlans::load().unwrap();
    let saved = state.profiles.iter().find(|p| p.tag == 31).unwrap().clone();
    let active = state
        .profiles
        .iter()
        .find(|p| p.tag == 300)
        .unwrap()
        .clone();
    assert!(!saved.active && active.active && !active.route);
    assert_eq!(active.ipv4(), "192.0.2.1/30");
    assert_eq!(saved.ipv4(), "auto");
    let refused = create(&super::Spec {
        name: "Protected parent".into(),
        interface: "wpbusy".into(),
        options: Options::new(Mode::ActiveBackup),
        ipv4: Ipv4::Disabled,
        members: vec![parent.name.clone(), "wpp2".into()],
    });
    assert!(
        matches!(&refused, Outcome::Failed(e) if e.contains("VLAN")),
        "{refused:?}"
    );
    let uuid = active.uuid.clone();
    done(Change::Stop(active.clone()).apply());
    assert!(matches!(Change::Remove(active).apply(), Outcome::Failed(_)));
    let current = || {
        vlans::load()
            .unwrap()
            .profiles
            .into_iter()
            .find(|p| p.uuid == uuid)
            .unwrap()
    };
    assert!(!current().active);
    done(Change::Start(current()).apply());
    done(Change::Remove(current()).apply());
    nm(&[
        "connection",
        "modify",
        "uuid",
        &saved.uuid,
        "connection.id",
        "Waypoint renamed VLAN",
    ]);
    assert!(matches!(Change::Remove(saved).apply(), Outcome::Failed(_)));
    let renamed = vlans::load()
        .unwrap()
        .profiles
        .into_iter()
        .find(|p| p.tag == 31)
        .unwrap();
    done(Change::Remove(renamed).apply());
    assert_eq!(
        vlans::load()
            .unwrap()
            .parents
            .iter()
            .find(|p| p.name == "wpp3"),
        Some(&parent)
    );
    delete(&parent_id).unwrap();
}

#[cfg(not(windows))]
fn check_vlan_datagram() {
    let client = std::net::UdpSocket::bind("192.0.2.1:0").unwrap();
    client
        .set_read_timeout(Some(std::time::Duration::from_secs(4)))
        .unwrap();
    client
        .send_to(b"Waypoint VLAN 300", "192.0.2.2:34000")
        .unwrap();
    let mut buffer = [0; 40];
    let (len, peer) = client.recv_from(&mut buffer).unwrap();
    assert_eq!(&buffer[..len], b"Waypoint VLAN 300");
    assert_eq!(peer.to_string(), "192.0.2.2:34000");
    drop(client);
    eprintln!("VLAN 300 packet round trip verified");
}

#[cfg(not(windows))]
#[test]
#[ignore = "requires the isolated two-link LACP peer in teaming-nm-check.sh"]
fn real_networkmanager_lacp_vlan() {
    use std::os::unix::process::CommandExt;
    assert_eq!(
        std::env::var("WAYPOINT_VLAN_PEER").as_deref(),
        Ok("wplag.300")
    );
    assert_eq!(std::env::var("WAYPOINT_DISPOSABLE_VM").as_deref(), Ok("1"));
    let devs = team_devices();
    assert_eq!(devs[..2], ["wpp1", "wpp2"]);
    if std::env::var_os("WAYPOINT_READ_ONLY_LACP").is_some() {
        let data = snapshot().unwrap();
        let team = data.team("wpbond2").unwrap();
        assert!(
            team.capacity().is_some() && team.health() == Health::Up,
            "{team:#?}"
        );
        eprintln!("Non-admin read confirmed a negotiated two-port aggregate");
        return;
    }
    let mut options = Options::new(Mode::Lacp);
    options.lacp_rate = LacpRate::Fast;
    done(create(&Spec {
        name: "Waypoint two link check".into(),
        interface: "wpbond2".into(),
        options,
        ipv4: Ipv4::Disabled,
        members: devs[..2].to_vec(),
    }));
    let active = wait_until("two ports negotiating LACP", |s| {
        s.team("wpbond2").is_some_and(|t| {
            t.members.len() == 2 && t.health() == Health::Up && t.capacity().is_some()
        })
    });
    let t = active.team("wpbond2").unwrap();
    assert_eq!(
        t.kernel.as_ref().unwrap().partner_mac.as_deref(),
        Some("02:00:00:00:30:01")
    );
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "network::teaming::tests::real_networkmanager_lacp_vlan",
            "--nocapture",
        ])
        .uid(65534)
        .gid(65534)
        .env("WAYPOINT_READ_ONLY_LACP", "1")
        .status()
        .unwrap();
    assert!(status.success(), "unprivileged team read failed");
    let state = vlans::load().unwrap();
    assert!(!state.parents.iter().any(|n| devs[..2].contains(&n.name)));
    let parent = state
        .parents
        .into_iter()
        .find(|n| n.name == "wpbond2" && n.bond)
        .unwrap();
    done(
        vlans::Change::Add(vlans::Spec {
            parent,
            tag: 300,
            interface: "wpbond2.300".into(),
            address: Ipv4::Manual {
                addresses: vec!["192.0.2.1/30".into()],
                gateway: None,
                dns: vec![],
            },
            activate: true,
        })
        .apply(),
    );
    let blocked = remove(t.uuid.as_ref().unwrap());
    assert!(
        matches!(&blocked, Outcome::Failed(e) if e.contains("VLAN 300")),
        "{blocked:?}"
    );
    eprintln!("Refused to remove a team with a dependent VLAN");
    check_vlan_datagram();
    let row = vlans::load()
        .unwrap()
        .profiles
        .into_iter()
        .find(|p| p.interface == "wpbond2.300")
        .unwrap();
    done(vlans::Change::Remove(row).apply());
    done(remove(t.uuid.as_ref().unwrap()));
}
