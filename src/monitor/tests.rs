use super::*;
use crate::config::Interval;
use std::{fs, path::Path, thread};
const A: &str = "00000000-0000-0000-0000-000000000001";
const B: &str = "00000000-0000-0000-0000-000000000002";
const C: &str = "00000000-0000-0000-0000-000000000003";
fn wait(label: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed().as_secs() < 20,
            "timed out waiting for {label}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}
fn mark(name: &str) {
    assert_eq!(
        std::env::var("WAYPOINT_MOCK_COMMANDS").as_deref(),
        Ok("isolated")
    );
    fs::write(name, b"").unwrap();
}
fn exists(name: &str) -> bool {
    Path::new(name).exists()
}
fn start(active: &[&str]) -> Arc<Monitor> {
    assert_eq!(
        std::env::var("WAYPOINT_MOCK_COMMANDS").as_deref(),
        Ok("isolated")
    );
    assert!(exists("../mock/nmcli"));
    for name in active {
        mark(name)
    }
    let m = Monitor::spawn(
        Context::default(),
        Settings {
            notifications: false,
            public_ip: false,
            interval: Interval::Manual,
            ..Default::default()
        },
    );
    wait("inventory", || m.lock().inventory == Inventory::Ready);
    m
}
fn settle(m: &Monitor) {
    wait("operation", || m.lock().busy.is_empty());
    drop(m.refreshing.lock().unwrap());
}

#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn failed_switch_restores_previous_connections() {
    let m = start(&[A, B]);
    mark("fail-down-b");
    assert!(m.op(Op::Switch(C.into())));
    settle(&m);
    let s = m.lock();
    eprintln!(
        "active={:?}, result={:?}",
        s.active().map(|x| x.name.clone()).collect::<Vec<_>>(),
        s.toasts
    );
    assert!(
        exists(A) && exists(B) && !exists(C),
        "failed disconnect should restore the initial VPN set"
    );
}
#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn switch_and_connect_do_not_overlap() {
    let m = start(&[A]);
    mark("hold-down-a");
    assert!(m.op(Op::Switch(C.into())));
    wait("A down barrier", || exists("at-down-a"));
    let accepted = m.op(Op::Connect(B.into()));
    if accepted {
        wait("B active", || exists(B));
    }
    mark("release-down-a");
    settle(&m);
    let s = m.lock();
    eprintln!(
        "active={:?}, result={:?}",
        s.active().map(|x| x.name.clone()).collect::<Vec<_>>(),
        s.toasts
    );
    assert!(
        !accepted && !exists(B) && exists(C),
        "switch and independent connect ran together"
    );
}
#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn no_op_connect_has_no_inverse() {
    let m = start(&[]);
    mark(A); // A connected outside the app after its last snapshot
    let (msg, _, undo) = m.execute(Op::Connect(A.into()));
    eprintln!("{msg}, undo={undo:?}");
    assert!(
        undo.is_none(),
        "undo could disconnect an externally started VPN"
    );
}
#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn switch_undo_uses_actual_previous_set() {
    let m = start(&[A]);
    mark(B); // another app activated B since the last refresh
    let (msg, _, undo) = m.execute(Op::Switch(C.into()));
    eprintln!("{msg}, undo={undo:?}");
    assert!(!exists(A) && !exists(B) && exists(C));
    m.execute(Op::Undo(undo.unwrap()));
    assert!(exists(A) && exists(B) && !exists(C), "B lost on restore");
}
#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn unexpected_drop_during_preference_change() {
    let m = start(&[A]);
    let revision = m.lock().revision;
    mark("hold-auto");
    assert!(m.op(Op::Autoconnect(A.into(), false)));
    wait("preference barrier", || exists("at-auto"));
    fs::remove_file(A).unwrap();
    m.refresh_profiles();
    mark("release-auto");
    settle(&m);
    let s = m.lock();
    assert_ne!(
        s.revision, revision,
        "an external VPN drop must invalidate previous checks"
    );
    eprintln!("toasts={:?}", s.toasts);
    assert!(
        s.toasts
            .iter()
            .any(|t| t.text.contains("disconnected unexpectedly"))
    );
}
#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn stale_checks_do_not_publish() {
    mark("hold-dns");
    let m = start(&[]);
    wait("DNS barrier", || exists("at-dns"));
    assert_eq!(m.lock().link.device, "old0");
    mark("use-new-route");
    m.refresh();
    wait("route update", || m.lock().link.device == "new0");
    mark("release-dns");
    wait("replacement checks", || !m.lock().history.is_empty());
    let s = m.lock();
    eprintln!(
        "current={}, result={:?}, history={:?}",
        s.link.device, s.verdict, s.history
    );
    assert!(
        !format!("{:?}", s.history).contains("old0") && format!("{:?}", s.verdict).contains("new0"),
        "stale result published"
    );
}
#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn http_error_is_not_speed() {
    assert_eq!(
        std::env::var("WAYPOINT_MOCK_COMMANDS").as_deref(),
        Ok("isolated")
    );
    let r = network::speed_test(|_| Ok(()));
    eprintln!("speed with HTTP 503 on all requests = {r:?}");
    assert!(r.is_err());
}
#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn failed_cleanup_does_not_claim_removed() {
    use crate::network::teaming::{Ipv4, Mode, Options, Spec, create};
    assert_eq!(
        std::env::var("WAYPOINT_MOCK_COMMANDS").as_deref(),
        Ok("isolated")
    );
    mark("fail-cleanup");
    let o = create(&Spec {
        name: "Test".into(),
        interface: "bond9".into(),
        options: Options::new(Mode::ActiveBackup),
        ipv4: Ipv4::Disabled,
        members: vec!["eth1".into(), "eth2".into()],
    });
    eprintln!(
        "result={o:?}, state={}",
        fs::read_to_string("teams.json").unwrap()
    );
    assert!(
        o.message().contains("Cleanup incomplete")
            && !o.message().contains("was removed")
            && fs::read_to_string("teams.json").unwrap() != "[]"
    );
}

fn ready_accounts(m: &Monitor) -> network::tailscale::Snapshot {
    wait("Tailscale snapshot", || {
        m.lock().tailscale.current().is_some()
    });
    m.lock().tailscale.current().cloned().unwrap()
}

#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn switching_tailnets_preserves_vpns_and_locks_other_writers() {
    let m = start(&[A]);
    let tail = ready_accounts(&m);
    let request = tail.switch_to(&tail.accounts[1]);
    let revision = m.lock().revision;
    m.request_switch(request.clone());
    m.finish_switch(false);
    assert_eq!(m.lock().revision, revision);
    assert!(!exists("../tail-account"));
    mark("hold-tail");
    m.request_switch(request.clone());
    m.finish_switch(true);
    wait("confirmed Tailscale switch", || exists("at-tail"));
    assert!(!m.op(Op::Disconnect(A.into())));
    assert!(m.begin_change(true).is_none());
    mark("release-tail");
    wait("network change", || !m.lock().changing);
    assert!(m.lock().revision > revision);
    assert_eq!(ready_accounts(&m).selected().unwrap().profile, request.to);
    assert!(exists(A) && !exists(B) && !exists(C));
}

#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn saved_destination_on_another_tailnet_skips_private_dns() {
    use network::destination::{self, Issue, Target};
    let m = start(&[]);
    let accounts = ready_accounts(&m);
    let t = Target::new(
        "router.office.test",
        "443",
        "tailscale0",
        Some(accounts.accounts[1].profile.clone()),
    )
    .unwrap();
    assert_eq!(destination::check(&t, || true), Err(Issue::Account));
    assert!(!exists("private-query"));
}

#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn tcp_check_follows_an_expected_interface_and_stops_before_application_data() {
    use network::destination::{self, Issue, Target};
    use std::io::Read;
    use std::net::TcpListener;
    assert_eq!(
        std::env::var("WAYPOINT_MOCK_COMMANDS").as_deref(),
        Ok("isolated")
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let mut target = Target::new("localhost", &port, "wan0", None).unwrap();
    let report = destination::check(&target, || true).unwrap();
    assert_eq!(report.paths[0].result, Err(Issue::Interface));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    target.device = Some("lo".into());
    let report = destination::check(&target, || true).unwrap();
    assert!(matches!(report.paths[0].result, Ok(Some(_))), "{report:?}");
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    assert_eq!(stream.read(&mut [0; 16]).unwrap(), 0);
    drop(listener);
    let report = destination::check(&target, || true).unwrap();
    assert_eq!(report.paths[0].result, Err(Issue::Refused));
}

#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn disabling_public_ip_removes_history_and_drops_in_flight_replies() {
    let m = start(&[]);
    wait("first checks", || m.lock().checks.is_some());
    m.update_settings(|s| s.public_ip = true);
    wait("public IP", || {
        m.lock()
            .checks
            .as_ref()
            .is_some_and(|c| c.public_ip.is_some())
    });
    mark("hold-public");
    m.run_checks();
    wait("in-flight public IP", || exists("at-public"));
    m.update_settings(|s| s.public_ip = false);
    assert!(m.lock().checks.as_ref().unwrap().public_ip.is_none());
    mark("release-public");
    wait("public IP reply", || !m.lock().checking);
    let state = m.lock();
    assert!(state.checks.as_ref().unwrap().public_ip.is_none());
    assert!(state.history.iter().all(|r| r.checks.public_ip.is_none()));
}

#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn slow_profile_reads_do_not_block_link_changes() {
    let m = start(&[]);
    mark("hold-profiles");
    m.refresh();
    wait("delayed inventory", || exists("at-profiles"));
    mark("use-new-route");
    m.run_checks();
    let at = Instant::now();
    while m.lock().link.device != "new0" && at.elapsed() < Duration::from_secs(6) {
        thread::sleep(Duration::from_millis(15));
    }
    let device = m.lock().link.device.clone();
    mark("release-profiles");
    assert_eq!(
        device, "new0",
        "link refresh waited for inactive profile metadata"
    );
}

#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn speed_test_aborts_when_the_route_changes_between_phases() {
    let m = start(&[]);
    mark("hold-download");
    m.speed_test();
    wait("download", || exists("at-download"));
    mark("use-new-route");
    m.run_checks();
    wait("route update", || m.lock().link.device == "new0");
    mark("release-download");
    wait("speed test", || {
        !matches!(m.lock().speed, SpeedState::Running(_))
    });
    let s = m.lock();
    assert!(
        !exists("at-upload"),
        "upload started on a different network"
    );
    assert!(s.speeds.is_empty());
    assert!(matches!(&s.speed, SpeedState::Failed(msg) if msg.contains("network changed")));
}

#[test]
#[ignore = "requires the isolated monitor-check.sh environment"]
fn a_link_change_keeps_the_last_completed_verdict_for_notifications_only() {
    let m = start(&[]);
    wait("first result", || !m.lock().history.is_empty());
    let mut s = m.lock();
    s.settings.notifications = true;
    let offline = Verdict::Offline("Cable disconnected".into());
    s.history[0].verdict = Verdict::Online;
    s.invalidate_checks();
    assert!(s.verdict.is_none() && s.checks.is_none());
    assert_eq!(
        s.connection_notice(&offline).unwrap().0,
        "Internet connection lost"
    );
    s.history[0].verdict = offline.clone();
    assert_eq!(
        s.connection_notice(&Verdict::Online).unwrap().0,
        "Back online"
    );
    assert!(s.connection_notice(&offline).is_none());
    s.settings.notifications = false;
    assert!(s.connection_notice(&Verdict::Online).is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn background_sampler_keeps_high_resolution_on_loopback() {
    let m = Monitor::new(
        Default::default(),
        Settings {
            sample_rate: crate::config::SampleRate::Fast,
            ..Default::default()
        },
    );
    {
        let mut state = m.lock();
        state.dashboard_visible = false;
        state.link.device = "lo".into();
    }
    let bg = m.clone();
    let handle = std::thread::spawn(move || bg.sample_traffic());
    let deadline = Instant::now() + Duration::from_millis(1600);
    while Instant::now() < deadline && m.lock().traffic.series().len() < 5 {
        std::thread::sleep(Duration::from_millis(25));
    }
    m.lock().quitting = true;
    handle.join().unwrap();
    assert!(m.lock().traffic.series().len() >= 5);
}

#[test]
fn removed_profiles_clear_timers_and_only_notify_unexpected_losses() {
    let monitor = Monitor::new(Context::default(), Settings::default());
    let mut s = monitor.lock();
    let site = |uuid: &str| Site {
        uuid: uuid.into(),
        name: uuid.into(),
        kind: network::VpnKind::Vpn,
        active: true,
        autoconnect: false,
        device: None,
    };
    s.sites = vec![site(A), site(B)];
    s.expected.insert(B.into());
    s.since.insert(A.into(), Instant::now());
    s.since.insert(B.into(), Instant::now());
    let mut dropped = Vec::new();
    assert!(s.reconcile_active(&[site(C)], &mut dropped));
    assert_eq!(dropped, [A]);
    assert!(s.expected.is_empty());
    assert_eq!(s.since.len(), 1);
    assert!(s.since.contains_key(C));
}
