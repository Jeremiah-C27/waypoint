use super::*;

#[test]
fn maps_escaped_ids_and_keeps_multiple_neighbors_per_cable() {
    let data = r"eno1:00\:11\:22\:33\:44\:55:Gi1/0/4:Desk\: west:sw1
eno1:00\:11\:22\:33\:44\:55:Gi1/0/4:Desk\: west:sw1
eno1:other:Gi1/0/5::
eno2:box:Gi1/0/6::lab-switch";
    let neighbors = parse(data).unwrap();
    assert_eq!(neighbors.len(), 3);
    assert_eq!(neighbors[0].chassis, "00:11:22:33:44:55");
    assert_eq!(neighbors[0].description.as_deref(), Some("Desk: west"));
    assert_eq!(neighbors[0].label(), "sw1 · Gi1/0/4");
    assert_eq!(neighbors[1].label(), "other · Gi1/0/5");
    assert_eq!(neighbors[2].local, "eno2");
}

#[test]
fn no_neighbor_data_is_distinct_from_unsupported_or_malformed_output() {
    assert!(parse("\n").unwrap().is_empty());
    for data in [
        "DEVICE:eno1",
        "eth0:x:::sw",
        "eth0::Gi0/1::sw",
        "eth0:x:p:d:bad\u{1b}name",
    ] {
        assert!(parse(data).is_err(), "{data:?}");
    }
}

#[test]
fn ethernet_inventory_includes_unmapped_and_down_cables_only() {
    let devices = "enp1s0:ethernet:connected:office\nenp2s0:ethernet:disconnected:\nwifi0:wifi:connected:X\nbond0:bond:connected:office";
    let map = assemble(
        devices,
        parse("enp1s0:switch:Et5::Leaf\nwifi0:unknown:p4::unknown"),
        |_| SysInfo::default(),
    );
    assert_eq!(map.cables.len(), 2);
    assert_eq!(map.cables[0].neighbors.len(), 1);
    assert!(map.cables[1].neighbors.is_empty());
    assert!(map.warning.is_none());
    let broken = assemble(devices, Err("LLDP unavailable".into()), |_| {
        SysInfo::default()
    });
    assert_eq!(broken.cables.len(), 2);
    assert!(broken.warning.is_some());
}

#[test]
#[ignore = "requires an isolated virtual Ethernet pair and an LLDP sender on wpq1"]
fn real_networkmanager_cable() {
    assert_eq!(std::env::var("WAYPOINT_DISPOSABLE_VM").as_deref(), Ok("1"));
    let map = read().unwrap();
    assert_eq!(map.warning, None);
    let cable = map.cables.iter().find(|c| c.device == "wpp1").unwrap();
    assert_eq!(cable.info.carrier, Some(true));
    assert!(cable.neighbors.iter().any(
        |neighbor| neighbor.description.as_deref() == Some("wpq1") && !neighbor.port.is_empty()
    ));
}

#[test]
fn advertised_vlan_is_distinct_from_port_vlan_and_invalid_tags_are_unknown() {
    let sample = r"eth0:leaf:Et1::Lab:20:300:Guest\: wifi
eth1:leaf:Et2::Lab:4095:0:other";
    let neighbors = parse(sample).unwrap();
    assert_eq!(neighbors[0].pvid, Some(20));
    assert_eq!(
        neighbors[0].advertised,
        Some((300, Some("Guest: wifi".into())))
    );
    assert!(neighbors[0].label().contains("PVID 20"));
    assert_eq!(neighbors[1].pvid, None);
    assert_eq!(neighbors[1].advertised, None);
}
