use super::*;
use crate::network::snmp::Counter;

fn port(start: Instant, tick: u32) -> Port {
    Port {
        details: Default::default(),
        index: 1,
        name: "Gi0/1".into(),
        description: "Ethernet".into(),
        alias: String::new(),
        admin: Some(1),
        oper: Some(1),
        speed: Some(1_000_000_000),
        at: start + INTERVAL * tick,
        uptime: Some(30_000 + tick * 1_500),
        last_change: Some(5),
        discontinuity: Some(1),
        octets: [Some(Counter::High(u64::from(tick) * 3_000_000)); 2],
        errors: [Some(0); 2],
        discards: [Some(2); 2],
    }
}

#[test]
fn snapshot_keeps_the_full_switch_and_never_invents_a_rate_or_a_port() {
    let mut second = port(Instant::now(), 0);
    second.index = 42;
    second.name = "0/2".into();
    let mut first = second.clone();
    first.index = 23;
    first.name = "0/1".into();
    let poll = |ports| Poll {
        device: Device {
            name: "Switch".into(),
            ..Default::default()
        },
        ports,
        capped: true,
    };
    let state = Status::snapshot(poll(vec![(23, Ok(first)), (42, Ok(second))])).unwrap();
    assert!(state.all && state.capped && state.last_poll.is_some());
    assert_eq!(state.device.name, "Switch");
    assert_eq!(state.ports.len(), 2);
    assert_eq!(state.ports[1].index, 42);
    assert_eq!(state.ports[1].last.as_ref().unwrap().label(), "0/2");
    assert!(
        state
            .ports
            .iter()
            .all(|p| p.delta.is_none() && p.samples.is_empty())
    );
    assert!(matches!(
        Status::snapshot(poll(vec![])),
        Err(Problem::NoInterfaces)
    ));
    assert!(matches!(
        Status::snapshot(poll(vec![(7, Err(Problem::Missing))])),
        Err(Problem::Missing)
    ));
}

#[test]
fn missing_poll_requires_a_fresh_baseline_and_leaves_a_chart_gap() {
    let mut reading = Reading::new(1);
    let start = Instant::now();
    for tick in 0..=2 {
        reading.record(Ok(port(start, tick)));
    }
    assert_eq!(reading.samples.len(), 2);
    assert!(!reading.samples[1].gap_before);
    reading.record(Err(Problem::Timeout));
    assert!(reading.delta.is_none());
    assert_eq!(reading.error, Some(Problem::Timeout));
    reading.record(Ok(port(start, 4)));
    assert!(reading.delta.is_none());
    reading.record(Ok(port(start, 5)));
    assert_eq!(reading.delta.as_ref().unwrap().mbps, [Some(1.6); 2]);
    assert!(reading.samples.back().unwrap().gap_before);
    let mut replacement = port(start, 6);
    replacement.name = "Gi1/2".into();
    reading.record(Ok(replacement));
    assert!(reading.samples.is_empty());
    assert!(reading.delta.is_none());
}

#[test]
fn partial_read_survives_missing_ports_and_clears_consecutive_failures() {
    let mut state = Status::new(&[1, 2]);
    let timeout = || vec![Err(Problem::Timeout); 2];
    state.apply(timeout());
    state.apply(timeout());
    assert!(!state.stopped);
    state.apply(vec![Ok(port(Instant::now(), 1)), Err(Problem::Missing)]);
    assert!(!state.stopped && state.needs_attention());
    assert_eq!(state.failures, 0);
    assert!(state.ports[0].error.is_none());
    assert_eq!(state.ports[1].error, Some(Problem::Missing));
    state.apply(timeout());
    state.apply(timeout());
    assert!(!state.stopped);
    state.apply(timeout());
    assert!(state.stopped);
}

#[test]
fn permission_denial_or_no_valid_indices_ends_the_session() {
    for e in [
        Problem::Changed,
        Problem::Denied,
        Problem::Authentication,
        Problem::Engine,
        Problem::Missing,
    ] {
        let mut s = Status::new(&[1, 2]);
        s.apply(vec![Err(e); 2]);
        assert!(s.stopped);
    }
}

#[test]
fn status_reports_an_outage_and_new_errors_then_recovers() {
    let mut state = Status::new(&[1]);
    let start = Instant::now();
    state.apply(vec![Ok(port(start, 0))]);
    assert!(!state.needs_attention());
    let mut next = port(start, 1);
    next.errors[0] = Some(9);
    state.apply(vec![Ok(next)]);
    assert!(state.needs_attention());
    let mut down = port(start, 2);
    down.oper = Some(2);
    state.apply(vec![Ok(down)]);
    assert!(state.needs_attention());
    state.apply(vec![Ok(port(start, 3))]);
    assert!(!state.needs_attention());
}

#[test]
#[ignore = "requires the isolated Net-SNMP loopback fixture"]
fn real_snmpv3_refresh_and_network_change() {
    assert_eq!(
        std::env::var("WAYPOINT_SNMP_TEST").as_deref(),
        Ok("loopback")
    );
    let m = Monitor::new(Default::default(), Default::default());
    let login = Login {
        profile: Default::default(),
        address: "127.0.0.1".into(),
        port: "1161".into(),
        username: "waypoint".into(),
        auth: "test-only-auth-18".into(),
        privacy: "test-only-priv-29".into(),
        indices: "1, 2147483647".into(),
    };
    let watch = m.watch_switch(login, None).unwrap();
    let wait = |done: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(9);
        while !done() {
            assert!(Instant::now() < until, "switch polling timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait(&|| watch.can_refresh());
    let first = watch.status();
    assert_eq!(first.ports[0].last.as_ref().unwrap().name, "lo");
    assert_eq!(first.ports[1].error, Some(Problem::Missing));
    assert!(first.keyring.is_none());
    assert!(!first.stopped);
    watch.refresh();
    wait(&|| watch.status().last_poll != first.last_poll);
    assert!(watch.status().ports[0].delta.is_some());
    wait(&|| watch.can_refresh());
    let _change = m.begin_change(true).unwrap();
    watch.refresh();
    wait(&|| watch.status().stopped);
    let stopped = watch.status();
    assert!(
        stopped
            .ports
            .iter()
            .all(|r| r.error == Some(Problem::Changed))
    );
    assert!(!watch.can_refresh());
    let adapter = Cable::new("test", [2, 0, 0, 0, 0, 1]).unwrap();
    assert!(watch.locate(adapter, None).is_err());
}

#[test]
fn all_interfaces_follow_ifindex_across_table_changes_and_failed_reads() {
    let mut s = Status::new(&[]);
    s.update(Err(Problem::Timeout));
    assert!(!s.stopped && s.needs_attention());
    assert_eq!(s.problem, Some(Problem::Timeout));
    let start = Instant::now();
    let sample = |indices: &[u32], tick| {
        Ok(Poll {
            device: Device::default(),
            capped: false,
            ports: indices
                .iter()
                .map(|&i| {
                    let mut p = port(start, tick);
                    p.index = i;
                    if i == 7 {
                        p.oper = Some(2);
                    }
                    (i, Ok(p))
                })
                .collect(),
        })
    };
    s.update(sample(&[1, 7, 8], 0));
    assert!(
        !s.needs_attention(),
        "unused connectors are expected in the full view"
    );
    s.update(sample(&[8, 1, 9], 1));
    assert_eq!(
        s.ports.iter().map(|r| r.index).collect::<Vec<_>>(),
        [8, 1, 9]
    );
    assert!(s.ports[0].delta.is_some() && s.ports[1].delta.is_some());
    assert!(s.ports[2].delta.is_none());
    s.update(Err(Problem::Timeout));
    assert!(
        s.ports
            .iter()
            .all(|p| p.error.is_some() && p.delta.is_none())
    );
    s.update(sample(&[9], 3));
    assert!(s.ports[0].delta.is_none());
    s.update(Err(Problem::Changed));
    assert!(s.stopped);
}

#[test]
#[ignore = "requires the isolated 54-interface SNMPv3 agent"]
fn real_snmpv3_watch_all_unifi_ports_and_link_events() {
    assert_eq!(
        std::env::var("WAYPOINT_SNMP_TEST").as_deref(),
        Ok("loopback")
    );
    let m = Monitor::new(Default::default(), Default::default());
    let mut form = Login::default();
    form.profile = Profile::UniFi;
    form.address = "127.0.0.1".into();
    form.port = "2161".into();
    form.username = "unifi".into();
    form.auth = "unifi-fixture-92".into();
    let watch = m.watch_switch(form, None).unwrap();
    let wait = |ready: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(Instant::now() < deadline, "full switch poll timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait(&|| watch.can_refresh());
    let first = watch.status();
    assert_eq!(first.ports.len(), 54);
    assert!(first.all && !first.stopped && !first.needs_attention());
    watch.refresh();
    wait(&|| watch.status().last_poll != first.last_poll);
    let next = watch.status();
    assert!(next.needs_attention());
    assert!(next.ports[6].delta.as_ref().unwrap().has_loss());
    assert!(next.ports[0].delta.as_ref().unwrap().mbps[0].unwrap() > 0.);
    assert!(first.ports[6].delta.is_none(), "previous snapshot changed");

    // The isolated agent knows the fixture MAC. Keep the actual adapter
    // check for the disappeared-device case, then simulate the attached NIC.
    let nic = Cable::new("wp-test-missing", [2, 0, 0, 0, 0, 49]).unwrap();
    let reply = watch.locate(nic.clone(), None).unwrap();
    assert!(matches!(
        reply.receiver.recv_timeout(Duration::from_secs(5)),
        Ok(Err(Problem::Changed))
    ));
    let reply = watch
        .locate_checked(nic.clone(), Some(300), |_| true)
        .unwrap();
    let found = reply
        .receiver
        .recv_timeout(Duration::from_secs(8))
        .unwrap()
        .unwrap();
    assert_eq!(found.index, 1_000_049);
    assert!(found.lacp_forwarding());
    assert_eq!(found.details.vlans.tagged, [10, 300]);
    let wrong = Cable::new("wp-test", [2, 0, 0, 0, 0, 2]).unwrap();
    let reply = watch.locate_checked(wrong, Some(300), |_| true).unwrap();
    assert!(matches!(
        reply.receiver.recv_timeout(Duration::from_secs(8)),
        Ok(Err(Problem::NotLearned))
    ));
    let after = watch.status();
    assert!(!after.stopped && after.ports.len() == 54 && after.all);
    assert_eq!(after.failures, 0);
    assert_eq!(
        after.last_poll, next.last_poll,
        "a lookup must not advance the chart"
    );
    wait(&|| watch.can_refresh());
    watch.refresh();
    wait(&|| watch.status().last_poll != next.last_poll);
    assert_eq!(watch.status().ports.len(), 54);
    let _changing = m.begin_change(true).unwrap();
    let reply = watch.locate_checked(nic, None, |_| true).unwrap();
    assert!(matches!(
        reply.receiver.recv_timeout(Duration::from_secs(4)),
        Ok(Err(Problem::Changed))
    ));
}
