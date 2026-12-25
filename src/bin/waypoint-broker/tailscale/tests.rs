use super::{
    observation::{
        AccountIdentity, AccountObservation, MAX_OBSERVATION_AGE_SECS, ObservationError,
        ParallelSnapshot, PeerObservation,
    },
    preview,
    provider::{
        ObservationSource, PreviewProbe, ProbeIsolation, ProbeOutcome, ProbeRequest, ProviderMode,
        ServiceKind, ServiceProbe, TailscaleProvider, preview_snapshot, site_binding,
    },
    routes::{Ipv4Prefix, RouteScope},
};
use crate::session::{Check, Health, Site};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr},
};

const NOW: u64 = 1_700_000_100;

struct FixedSource {
    result: Result<ParallelSnapshot, ObservationError>,
    calls: Cell<usize>,
}

impl FixedSource {
    fn ok(snapshot: ParallelSnapshot) -> Self {
        Self {
            result: Ok(snapshot),
            calls: Cell::new(0),
        }
    }

    fn err(error: ObservationError) -> Self {
        Self {
            result: Err(error),
            calls: Cell::new(0),
        }
    }
}

impl ObservationSource for FixedSource {
    fn snapshot(&self) -> Result<ParallelSnapshot, ObservationError> {
        self.calls.set(self.calls.get() + 1);
        self.result.clone()
    }
}

struct RefreshingSource {
    latest: RefCell<ParallelSnapshot>,
}

impl RefreshingSource {
    fn new(snapshot: ParallelSnapshot) -> Self {
        Self {
            latest: RefCell::new(snapshot),
        }
    }

    fn now(&self) -> Result<u64, ObservationError> {
        Ok(self.latest.borrow().captured_at)
    }
}

impl ObservationSource for RefreshingSource {
    fn snapshot(&self) -> Result<ParallelSnapshot, ObservationError> {
        let mut latest = self.latest.borrow_mut();
        latest.captured_at += 2;
        for account in &mut latest.accounts {
            account.observed_at += 2;
        }
        Ok(latest.clone())
    }
}

struct SequenceSource<'a> {
    clock: &'a Cell<u64>,
    snapshots: RefCell<VecDeque<ParallelSnapshot>>,
}

impl<'a> SequenceSource<'a> {
    fn new(clock: &'a Cell<u64>, snapshots: Vec<ParallelSnapshot>) -> Self {
        Self {
            clock,
            snapshots: RefCell::new(snapshots.into()),
        }
    }
}

impl ObservationSource for SequenceSource<'_> {
    fn snapshot(&self) -> Result<ParallelSnapshot, ObservationError> {
        let snapshot = self
            .snapshots
            .borrow_mut()
            .pop_front()
            .ok_or(ObservationError::Unavailable)?;
        self.clock.set(self.clock.get().max(snapshot.captured_at));
        Ok(snapshot)
    }
}

fn provider_at<S: ObservationSource, P: ServiceProbe>(
    now: u64,
    source: S,
    probe: P,
) -> TailscaleProvider<S, P, impl Fn() -> Result<u64, ObservationError>> {
    TailscaleProvider::new(ProviderMode::SyntheticPreview, source, probe)
        .with_clock(move || Ok(now))
}

struct RecordingProbe<F> {
    calls: Cell<usize>,
    last: RefCell<Option<ProbeRequest>>,
    handler: F,
}

impl<F: Fn(&ProbeRequest) -> ProbeOutcome> RecordingProbe<F> {
    fn new(handler: F) -> Self {
        Self {
            calls: Cell::new(0),
            last: RefCell::new(None),
            handler,
        }
    }
}

impl<F: Fn(&ProbeRequest) -> ProbeOutcome> ServiceProbe for RecordingProbe<F> {
    fn probe(&self, request: &ProbeRequest) -> ProbeOutcome {
        self.calls.set(self.calls.get() + 1);
        *self.last.borrow_mut() = Some(request.clone());
        (self.handler)(request)
    }
}

fn peer(router_id: &str, ip: &str, online: bool, routes: &[&str]) -> PeerObservation {
    PeerObservation {
        addresses: vec![ip.parse::<IpAddr>().unwrap()],
        router_id: router_id.into(),
        name: "edge.example.test".into(),
        ip: ip.into(),
        online,
        path: if online {
            "Direct".into()
        } else {
            String::new()
        },
        routes: routes.iter().map(|route| (*route).into()).collect(),
    }
}

#[test]
fn preview_preserves_overlapping_fixture_sites_and_rejects_unifi_checks() {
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
    for site in [Site::FixtureNorth, Site::FixtureSouth] {
        for check in [Check::SiteHealth, Check::GatewayHealth, Check::DeviceHealth] {
            assert_eq!(preview(site, check), Health::Unavailable);
        }
    }
}

#[test]
fn live_activation_stays_disabled_and_performs_no_reads_or_probes() {
    let disabled = ProviderMode::from_live_flag(true);
    assert_eq!(disabled, ProviderMode::LiveDisabled);
    assert!(!disabled.allows_read());
    let source = FixedSource::ok(preview_snapshot(NOW).unwrap());
    let probe = RecordingProbe::new(|_| ProbeOutcome::Reachable);
    let provider = TailscaleProvider::new(disabled, &source, &probe);
    let north = site_binding(Site::FixtureNorth);
    for check in [
        Check::ConnectionHealth,
        Check::RouteStatus,
        Check::ServiceHealth,
    ] {
        assert_eq!(
            provider.evaluate(&north, check, &|| false),
            Health::Unavailable
        );
    }
    assert_eq!(source.calls.get(), 0);
    assert_eq!(probe.calls.get(), 0);
}

#[test]
fn helper_json_ingest_parses_waypoint_tailnets_payloads_and_rejects_malformed_data() {
    let north = site_binding(Site::FixtureNorth);
    let payload = r#"{"State":"Running","Login":"https://login.example.test/ignored","Network":"north.example.test","IP":"100.64.0.10","User":"operator@example.test","Peers":[{"Addresses":["100.64.0.11"],"RouterID":"north","Name":"edge.example.test","IP":"100.64.0.11","Online":true,"Path":"Direct","Routes":["0.0.0.0/0","10.20.0.0/16"]}],"Rates":[1.5,2.5]}"#;
    let id = north.account.clone();
    let parsed = AccountObservation::from_helper_json(id, true, false, NOW - 1, payload);
    let parsed = parsed.unwrap();
    assert_eq!(parsed.status.state, "Running");
    assert_eq!(parsed.status.peers.len(), 1);
    let source = RefreshingSource::new(ParallelSnapshot {
        captured_at: NOW,
        accounts: vec![parsed],
    });
    let provider = TailscaleProvider::new(ProviderMode::SyntheticPreview, &source, PreviewProbe)
        .with_clock(|| source.now());
    assert_eq!(
        provider.evaluate(&north, Check::RouteStatus, &|| false),
        Health::Healthy
    );
    assert_eq!(
        provider.evaluate(&north, Check::ServiceHealth, &|| false),
        Health::Healthy
    );

    for bad in [
        "{",
        r#"{"State":"Running","Peers":null}"#,
        r#"{"Peers":[]}"#,
        r#"{"State":"Running","Peers":[{"RouterID":"north","IP":"100.64.0.11"}]}"#,
    ] {
        assert_eq!(
            AccountObservation::from_helper_json(north.account.clone(), true, false, NOW, bad),
            Err(ObservationError::Malformed)
        );
    }

    let oversized = " ".repeat(4 * 1024 * 1024 + 1);
    assert_eq!(
        AccountObservation::from_helper_json(north.account.clone(), true, false, NOW, &oversized),
        Err(ObservationError::Malformed)
    );

    for invalid_status in [
        r#"{"State":"Running","Network":"","IP":"100.64.0.10","Peers":[]}"#,
        r#"{"State":"Running","Network":"north.example.test","IP":"","Peers":[]}"#,
        r#"{"State":"Running","Network":"north\n.example.test","IP":"100.64.0.10","Peers":[]}"#,
        r#"{"State":"Running","Network":"north.example.test","IP":"127.0.0.1","Peers":[]}"#,
        r#"{"State":"Running","Network":"north.example.test","IP":"100.64.0.10","Peers":[{"Addresses":["100.64.0.99"],"RouterID":"north","Name":"edge","IP":"100.64.0.11","Online":true,"Routes":["10.20.0.0/16"]}]}"#,
        r#"{"State":"Running","Network":"north.example.test","IP":"100.64.0.10","Peers":[{"Addresses":["0.0.0.0"],"RouterID":"north","Name":"edge","IP":"0.0.0.0","Online":true,"Routes":["10.20.0.0/16"]}]}"#,
    ] {
        let obs = AccountObservation::from_helper_json(
            north.account.clone(),
            true,
            false,
            NOW,
            invalid_status,
        )
        .unwrap();
        let bad_source = FixedSource::ok(ParallelSnapshot {
            captured_at: NOW,
            accounts: vec![obs],
        });
        let provider = provider_at(NOW, &bad_source, PreviewProbe);
        assert_eq!(
            provider.evaluate(&north, Check::ConnectionHealth, &|| false),
            Health::Unavailable
        );
    }
}

#[test]
fn overlapping_parallel_accounts_never_fall_back_across_accounts() {
    let north = site_binding(Site::FixtureNorth);
    let south = site_binding(Site::FixtureSouth);
    assert_eq!(north.route.subnet, south.route.subnet);
    assert_eq!(north.route.target, south.route.target);

    let mut snapshot = preview_snapshot(NOW).unwrap();
    snapshot.accounts[1].status.peers[0].routes.clear();
    let source = RefreshingSource::new(snapshot);
    let probe = RecordingProbe::new(|req| {
        if req.account_id == north.account.account_id {
            ProbeOutcome::Reachable
        } else {
            ProbeOutcome::Unavailable
        }
    });
    let provider = TailscaleProvider::new(ProviderMode::SyntheticPreview, &source, &probe)
        .with_clock(|| source.now());

    assert_eq!(
        provider.evaluate(&south, Check::ConnectionHealth, &|| false),
        Health::Healthy
    );
    assert_eq!(
        provider.evaluate(&south, Check::RouteStatus, &|| false),
        Health::Unavailable
    );
    assert_eq!(
        provider.evaluate(&south, Check::ServiceHealth, &|| false),
        Health::Unavailable
    );
    assert_eq!(probe.calls.get(), 0);

    assert_eq!(
        provider.evaluate(&north, Check::RouteStatus, &|| false),
        Health::Healthy
    );
    assert_eq!(
        provider.evaluate(&north, Check::ServiceHealth, &|| false),
        Health::Healthy
    );
    assert_eq!(probe.calls.get(), 1);
    let last = probe.last.borrow().clone().unwrap();
    assert_eq!(last.account_id, north.account.account_id);
    assert_eq!(last.router_id, "north");
    assert_eq!(last.isolation, ProbeIsolation::AccountNetstackOnly);

    let mut disconnected_north = preview_snapshot(NOW).unwrap();
    disconnected_north.accounts[0].status.state = "Stopped".into();
    let source = FixedSource::ok(disconnected_north);
    let provider = provider_at(NOW, &source, PreviewProbe);
    assert_eq!(
        provider.evaluate(&north, Check::ConnectionHealth, &|| false),
        Health::Offline
    );
    assert_eq!(
        provider.evaluate(&north, Check::RouteStatus, &|| false),
        Health::Offline
    );
    assert_eq!(
        provider.evaluate(&south, Check::ConnectionHealth, &|| false),
        Health::Healthy
    );
    assert_eq!(
        provider.evaluate(&south, Check::RouteStatus, &|| false),
        Health::Healthy
    );
}

#[test]
fn scoped_route_attribution_blocks_contested_broader_narrower_and_failover_routes() {
    let north = site_binding(Site::FixtureNorth);

    let check_peers = |peers: Vec<PeerObservation>, expected_route: Health| {
        let mut snapshot = preview_snapshot(NOW).unwrap();
        snapshot.accounts[0].status.peers = peers;
        let source = RefreshingSource::new(snapshot);
        let probe = RecordingProbe::new(|_| ProbeOutcome::Reachable);
        let provider = TailscaleProvider::new(ProviderMode::SyntheticPreview, &source, &probe)
            .with_clock(|| source.now());
        assert_eq!(
            provider.evaluate(&north, Check::ConnectionHealth, &|| false),
            Health::Healthy
        );
        assert_eq!(
            provider.evaluate(&north, Check::RouteStatus, &|| false),
            expected_route
        );
        assert_eq!(
            provider.evaluate(&north, Check::ServiceHealth, &|| false),
            expected_route
        );
        assert_eq!(
            probe.calls.get(),
            usize::from(expected_route == Health::Healthy)
        );
    };

    check_peers(
        vec![
            peer(
                "north",
                "100.64.0.11",
                true,
                &["10.0.0.0/8", "10.20.0.0/16"],
            ),
            peer("rival", "100.64.0.12", true, &["10.20.0.0/16"]),
        ],
        Health::Unavailable,
    );
    check_peers(
        vec![
            peer(
                "north",
                "100.64.0.11",
                true,
                &["10.0.0.0/8", "10.20.0.0/16"],
            ),
            peer("rival", "100.64.0.12", false, &["10.20.0.0/16"]),
        ],
        Health::Unavailable,
    );
    check_peers(
        vec![peer("north", "100.64.0.11", true, &["10.0.0.0/8"])],
        Health::Unavailable,
    );
    check_peers(
        vec![peer(
            "north",
            "100.64.0.11",
            true,
            &["10.20.0.0/16", "10.20.0.0/24"],
        )],
        Health::Unavailable,
    );
    check_peers(
        vec![
            peer("north", "100.64.0.11", true, &["10.20.0.0/16"]),
            peer("narrow", "100.64.0.12", false, &["10.20.0.8/32"]),
        ],
        Health::Unavailable,
    );
    check_peers(
        vec![peer("north-backup", "100.64.0.12", true, &["10.20.0.0/16"])],
        Health::Unavailable,
    );
    check_peers(
        vec![peer("north", "100.64.0.11", false, &["10.20.0.0/16"])],
        Health::Offline,
    );
    check_peers(
        vec![
            peer("north", "100.64.0.11", true, &["10.0.0.0/8"]),
            peer("", "100.64.0.12", true, &["10.20.0.0/16"]),
        ],
        Health::Unavailable,
    );
    check_peers(
        vec![
            peer("north", "100.64.0.11", true, &["10.20.0.0/16"]),
            peer("north", "100.64.0.12", true, &[]),
        ],
        Health::Unavailable,
    );
    check_peers(
        vec![
            peer("north", "100.64.0.11", true, &["10.20.0.0/16"]),
            peer("other", "100.64.0.11", true, &[]),
        ],
        Health::Unavailable,
    );
    check_peers(
        vec![peer("north", "100.64.0.10", true, &["10.20.0.0/16"])],
        Health::Unavailable,
    );
    check_peers(
        vec![
            peer("north", "100.64.0.11", true, &["10.20.0.0/16"]),
            peer("conflict", "10.20.0.8", true, &[]),
        ],
        Health::Unavailable,
    );
    check_peers(
        vec![PeerObservation {
            addresses: vec![],
            router_id: "north".into(),
            name: "edge.example.test".into(),
            ip: String::new(),
            online: true,
            path: "Direct".into(),
            routes: vec!["10.20.0.0/16".into()],
        }],
        Health::Unavailable,
    );
    check_peers(
        vec![
            peer("north", "100.64.0.11", true, &["10.20.0.0/16"]),
            peer("other", "100.64.0.12", true, &["10.20.99.0/24"]),
        ],
        Health::Healthy,
    );
    check_peers(
        vec![peer(
            "north",
            "100.64.0.11",
            true,
            &["10.20.0.0/16", "10.20.0.0/16"],
        )],
        Health::Healthy,
    );
}

#[test]
fn cidr_and_host_validation_enforce_private_rfc1918_boundaries() {
    for valid in [
        "10.0.0.0/8",
        "10.20.0.0/16",
        "172.16.0.0/12",
        "172.31.255.0/24",
        "192.168.1.0/24",
        "10.20.0.8/31",
        "10.20.0.8/32",
    ] {
        assert!(Ipv4Prefix::parse(valid).is_some(), "{valid}");
    }
    for invalid in [
        "0.0.0.0/0",
        "10.0.0.0/7",
        "172.16.0.0/11",
        "172.32.0.0/16",
        "192.168.0.0/15",
        "100.64.0.0/10",
        "127.0.0.0/8",
        "169.254.0.0/16",
        "8.8.8.8/32",
        "10.20.0.1/16",
        "10.20.0.0/33",
        "10.20.0.0/0",
    ] {
        assert!(Ipv4Prefix::parse(invalid).is_none(), "{invalid}");
    }
    let slash16 = Ipv4Prefix::parse("10.20.0.0/16").unwrap();
    assert!(!slash16.contains_host(Ipv4Addr::new(10, 20, 0, 0)));
    assert!(!slash16.contains_host(Ipv4Addr::new(10, 20, 255, 255)));
    assert!(slash16.contains_host(Ipv4Addr::new(10, 20, 0, 8)));

    let slash31 = Ipv4Prefix::parse("10.20.0.8/31").unwrap();
    assert!(slash31.contains_host(Ipv4Addr::new(10, 20, 0, 8)));
    assert!(slash31.contains_host(Ipv4Addr::new(10, 20, 0, 9)));

    let slash32 = Ipv4Prefix::parse("10.20.0.8/32").unwrap();
    assert!(slash32.contains_host(Ipv4Addr::new(10, 20, 0, 8)));
    assert!(!slash32.contains_host(Ipv4Addr::new(10, 20, 0, 9)));
}

#[test]
fn connection_states_identity_pinning_and_freshness_fail_closed() {
    let north = site_binding(Site::FixtureNorth);

    for (state, expected) in [
        ("Stopped", Health::Offline),
        ("NeedsLogin", Health::Unauthorized),
        ("NeedsMachineAuth", Health::Unauthorized),
        ("InUseOtherUser", Health::Unauthorized),
        ("Starting", Health::Unavailable),
        ("NoState", Health::Unavailable),
        ("Unavailable", Health::Unavailable),
        ("UnknownBackendState", Health::Unavailable),
    ] {
        let mut snapshot = preview_snapshot(NOW).unwrap();
        snapshot.accounts[0].status.state = state.into();
        let source = FixedSource::ok(snapshot);
        let probe = RecordingProbe::new(|_| ProbeOutcome::Reachable);
        let provider = provider_at(NOW, &source, &probe);
        for check in [
            Check::ConnectionHealth,
            Check::RouteStatus,
            Check::ServiceHealth,
        ] {
            assert_eq!(
                provider.evaluate(&north, check, &|| false),
                expected,
                "{state}"
            );
        }
        assert_eq!(probe.calls.get(), 0);
    }

    let mut inactive = preview_snapshot(NOW).unwrap();
    inactive.accounts[0].session_active = false;
    let source = FixedSource::ok(inactive);
    let provider = provider_at(NOW, &source, PreviewProbe);
    assert_eq!(
        provider.evaluate(&north, Check::ConnectionHealth, &|| false),
        Health::Offline
    );

    let mut crashed = preview_snapshot(NOW).unwrap();
    crashed.accounts[0].crashed = true;
    let source = FixedSource::ok(crashed);
    let provider = provider_at(NOW, &source, PreviewProbe);
    assert_eq!(
        provider.evaluate(&north, Check::ConnectionHealth, &|| false),
        Health::Unavailable
    );

    let mut boundary_fresh = preview_snapshot(NOW).unwrap();
    boundary_fresh.accounts[0].observed_at = NOW - MAX_OBSERVATION_AGE_SECS;
    let source = FixedSource::ok(boundary_fresh);
    let provider = provider_at(NOW, &source, PreviewProbe);
    assert_eq!(
        provider.evaluate(&north, Check::ConnectionHealth, &|| false),
        Health::Healthy
    );

    let mut stale = preview_snapshot(NOW).unwrap();
    stale.accounts[0].observed_at = NOW - MAX_OBSERVATION_AGE_SECS - 1;
    let source = FixedSource::ok(stale);
    let probe = RecordingProbe::new(|_| ProbeOutcome::Reachable);
    let provider = provider_at(NOW, &source, &probe);
    for check in [
        Check::ConnectionHealth,
        Check::RouteStatus,
        Check::ServiceHealth,
    ] {
        assert_eq!(provider.evaluate(&north, check, &|| false), Health::Stale);
    }
    assert_eq!(probe.calls.get(), 0);

    let mut future = preview_snapshot(NOW).unwrap();
    future.accounts[0].observed_at = NOW + 1;
    let source = FixedSource::ok(future);
    let provider = provider_at(NOW, &source, PreviewProbe);
    assert_eq!(
        provider.evaluate(&north, Check::ConnectionHealth, &|| false),
        Health::Unavailable
    );

    for drifted in [
        AccountIdentity {
            account_id: "33333333333333333333333333333333".into(),
            ..north.account.clone()
        },
        AccountIdentity {
            node_id: "n-node-2".into(),
            ..north.account.clone()
        },
        AccountIdentity {
            tailnet_id: "other-net".into(),
            ..north.account.clone()
        },
        AccountIdentity {
            user_id: 99,
            ..north.account.clone()
        },
    ] {
        let mut snapshot = preview_snapshot(NOW).unwrap();
        snapshot.accounts[0].identity = drifted;
        let source = FixedSource::ok(snapshot);
        let provider = provider_at(NOW, &source, PreviewProbe);
        assert_eq!(
            provider.evaluate(&north, Check::ConnectionHealth, &|| false),
            Health::Unavailable
        );
    }

    let mut duplicate = preview_snapshot(NOW).unwrap();
    let cloned = duplicate.accounts[0].clone();
    duplicate.accounts.push(cloned);
    let source = FixedSource::ok(duplicate);
    let provider = provider_at(NOW, &source, PreviewProbe);
    assert_eq!(
        provider.evaluate(&north, Check::ConnectionHealth, &|| false),
        Health::Unavailable
    );

    for error in [ObservationError::Unavailable, ObservationError::Malformed] {
        let source = FixedSource::err(error);
        let provider = provider_at(NOW, &source, PreviewProbe);
        assert_eq!(
            provider.evaluate(&north, Check::ConnectionHealth, &|| false),
            Health::Unavailable
        );
    }
}

#[test]
fn predefined_services_forbid_route_changes_credentials_and_arbitrary_targets() {
    for (name, expected_kind, expected_port) in [
        ("Proxmox", ServiceKind::Proxmox, 8006),
        ("HTTPS", ServiceKind::Https, 443),
        ("HTTP", ServiceKind::Http, 80),
        ("SSH", ServiceKind::Ssh, 22),
        ("RDP", ServiceKind::Rdp, 3389),
    ] {
        let kind = ServiceKind::parse(name).unwrap();
        assert_eq!(kind, expected_kind);
        assert_eq!(kind.port(), expected_port);
    }

    for rejected in [
        "Windows",
        "SNMP",
        "IPMI",
        "",
        "https",
        "HTTPS:8443",
        "custom",
    ] {
        assert!(ServiceKind::parse(rejected).is_none(), "{rejected}");
    }

    let source = FixedSource::ok(preview_snapshot(NOW).unwrap());
    let probe = RecordingProbe::new(|_| ProbeOutcome::Reachable);
    let provider = provider_at(NOW, &source, &probe);

    let mut windows_route = site_binding(Site::FixtureNorth);
    windows_route.service_name = "Windows";
    assert_eq!(
        provider.evaluate(&windows_route, Check::ServiceHealth, &|| false),
        Health::Unavailable
    );

    let mut arbitrary_target = site_binding(Site::FixtureNorth);
    arbitrary_target.route = RouteScope {
        subnet: Ipv4Prefix::parse("10.20.0.0/16").unwrap(),
        router_id: "north".into(),
        target: Ipv4Addr::new(10, 21, 0, 8),
    };
    assert_eq!(
        provider.evaluate(&arbitrary_target, Check::ServiceHealth, &|| false),
        Health::Unavailable
    );

    let mut invalid_account = site_binding(Site::FixtureNorth);
    invalid_account.account.account_id = "UPPERCASE00000000000000000000000".into();
    assert_eq!(
        provider.evaluate(&invalid_account, Check::ConnectionHealth, &|| false),
        Health::Unavailable
    );

    assert_eq!(source.calls.get(), 0);
    assert_eq!(probe.calls.get(), 0);
}

#[test]
fn mid_probe_cancellation_or_route_drift_discards_probe_result() {
    let north = site_binding(Site::FixtureNorth);

    let source = FixedSource::ok(preview_snapshot(NOW).unwrap());
    let probe = RecordingProbe::new(|_| ProbeOutcome::Reachable);
    let provider = provider_at(NOW, &source, &probe);
    assert_eq!(
        provider.evaluate(&north, Check::ServiceHealth, &|| true),
        Health::Unavailable
    );
    assert_eq!(source.calls.get(), 0);
    assert_eq!(probe.calls.get(), 0);

    assert_eq!(
        provider.evaluate(&north, Check::ServiceHealth, &|| source.calls.get() > 0),
        Health::Unavailable
    );
    assert_eq!(probe.calls.get(), 0);

    let cancelled = Cell::new(false);
    let source = FixedSource::ok(preview_snapshot(NOW).unwrap());
    let probe = RecordingProbe::new(|_| {
        cancelled.set(true);
        ProbeOutcome::Reachable
    });
    let provider = provider_at(NOW, &source, &probe);
    assert_eq!(
        provider.evaluate(&north, Check::ServiceHealth, &|| cancelled.get()),
        Health::Unavailable
    );
    assert_eq!(probe.calls.get(), 1);

    let pre = preview_snapshot(NOW).unwrap();
    let unchanged = preview_snapshot(NOW + 2).unwrap();
    let mut withdrawn = unchanged.clone();
    withdrawn.accounts[0].status.peers[0].routes.clear();
    let mut router_failover = unchanged.clone();
    router_failover.accounts[0].status.peers[0].router_id = "north-backup".into();
    let mut router_ip_changed = unchanged.clone();
    router_ip_changed.accounts[0].status.peers[0].ip = "100.64.0.99".into();
    router_ip_changed.accounts[0].status.peers[0].addresses =
        vec!["100.64.0.99".parse::<IpAddr>().unwrap()];
    let mut account_ip_changed = unchanged.clone();
    account_ip_changed.accounts[0].status.ip = "100.64.0.19".into();
    let mut stale_post = unchanged.clone();
    stale_post.accounts[0].observed_at = stale_post.captured_at - MAX_OBSERVATION_AGE_SECS - 1;

    for (post, expected) in [
        (unchanged, Health::Healthy),
        (withdrawn, Health::Unavailable),
        (router_failover, Health::Unavailable),
        (router_ip_changed, Health::Unavailable),
        (account_ip_changed, Health::Unavailable),
        (stale_post, Health::Stale),
    ] {
        let clock = Cell::new(NOW);
        let source = SequenceSource::new(&clock, vec![pre.clone(), post]);
        let probe = RecordingProbe::new(|_| ProbeOutcome::Reachable);
        let provider = TailscaleProvider::new(ProviderMode::SyntheticPreview, &source, &probe)
            .with_clock(|| Ok(clock.get()));
        assert_eq!(
            provider.evaluate(&north, Check::ServiceHealth, &|| false),
            expected
        );
        assert_eq!(probe.calls.get(), 1);
    }
}

#[test]
fn cached_snapshot_ages_out_against_the_provider_clock() {
    let north = site_binding(Site::FixtureNorth);
    let cached = preview_snapshot(NOW).unwrap();
    let observed_at = cached.accounts[0].observed_at;
    assert!(cached.captured_at - observed_at <= MAX_OBSERVATION_AGE_SECS);
    let source = FixedSource::ok(cached);

    for (now, expected) in [
        (observed_at - 1, Health::Unavailable),
        (NOW - 1, Health::Unavailable),
        (NOW, Health::Healthy),
        (observed_at + MAX_OBSERVATION_AGE_SECS, Health::Healthy),
        (observed_at + MAX_OBSERVATION_AGE_SECS + 1, Health::Stale),
        (NOW + 86_400, Health::Stale),
    ] {
        let provider = provider_at(now, &source, PreviewProbe);
        for check in [Check::ConnectionHealth, Check::RouteStatus] {
            assert_eq!(
                provider.evaluate(&north, check, &|| false),
                expected,
                "{now}"
            );
        }
    }

    let wall_clock = TailscaleProvider::new(ProviderMode::SyntheticPreview, &source, PreviewProbe);
    assert_eq!(
        wall_clock.evaluate(&north, Check::ConnectionHealth, &|| false),
        Health::Stale
    );

    let provider = TailscaleProvider::new(ProviderMode::SyntheticPreview, &source, PreviewProbe)
        .with_clock(|| Err(ObservationError::Unavailable));
    assert_eq!(
        provider.evaluate(&north, Check::ConnectionHealth, &|| false),
        Health::Unavailable
    );
}

#[test]
fn service_health_requires_an_observation_taken_after_the_probe() {
    let north = site_binding(Site::FixtureNorth);
    let pre = preview_snapshot(NOW).unwrap();
    let completed_at = NOW + 3;
    let snapshot_observed_at = |observed_at: u64| {
        let snapshot = preview_snapshot(observed_at + 1).unwrap();
        assert_eq!(snapshot.accounts[0].observed_at, observed_at);
        snapshot
    };
    let mut recaptured = pre.clone();
    recaptured.captured_at = completed_at + 1;

    for (case, completed_at, post, expected) in [
        ("replayed", completed_at, pre.clone(), Health::Unavailable),
        ("recaptured", completed_at, recaptured, Health::Unavailable),
        (
            "mid-probe",
            completed_at,
            snapshot_observed_at(completed_at - 1),
            Health::Unavailable,
        ),
        (
            "same second",
            completed_at,
            snapshot_observed_at(completed_at),
            Health::Unavailable,
        ),
        (
            "replayed across a clock step back",
            NOW - 5,
            pre.clone(),
            Health::Unavailable,
        ),
        (
            "fresh",
            completed_at,
            snapshot_observed_at(completed_at + 1),
            Health::Healthy,
        ),
    ] {
        let clock = Cell::new(NOW);
        let source = SequenceSource::new(&clock, vec![pre.clone(), post]);
        let probe = RecordingProbe::new(|_| {
            clock.set(completed_at);
            ProbeOutcome::Reachable
        });
        let provider = TailscaleProvider::new(ProviderMode::SyntheticPreview, &source, &probe)
            .with_clock(|| Ok(clock.get()));
        assert_eq!(
            provider.evaluate(&north, Check::ServiceHealth, &|| false),
            expected,
            "{case}"
        );
        assert_eq!(probe.calls.get(), 1, "{case}");
    }
}
