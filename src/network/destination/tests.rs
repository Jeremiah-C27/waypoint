use super::*;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

fn service() -> Target {
    Target {
        host: "router.office.test".into(),
        port: Some(443),
        device: Some("tailscale0".into()),
        profile: Some(Profile {
            id: "1122".into(),
            account: "alex@office.test".into(),
            tailnet: "office".into(),
        }),
    }
}

#[test]
fn accepts_a_single_host_and_optional_service_only() {
    for host in [
        "127.0.0.1",
        "::1",
        "db-1",
        "files.local.",
        "xn--exmple-cua.test",
    ] {
        assert!(Target::new(host, "", "", None).is_ok(), "{host}");
    }
    for host in [
        "-a",
        ".",
        "server..test",
        "10.0.0.0/8",
        "http://example.org",
        "one two",
        "255.255.255.255",
        "::ffff:255.255.255.255",
        "::ffff:224.0.0.1",
        "::ffff:0.0.0.0",
        "::",
        "ff02::1",
        "1.2.3.4:53",
        "127.1",
        "",
    ] {
        assert!(Target::new(host, "443", "", None).is_err(), "{host}");
    }
    for port in ["0", "-1", "22,80", "65536", "80-90"] {
        assert!(Target::new("server", port, "", None).is_err());
    }
    assert!(Target::new("server", "443", "bad/if", None).is_err());
}

#[test]
fn resolution_deduplicates_socket_types_and_reports_truncation() {
    let (ips, capped) = answers("192.0.2.8 STREAM x\n192.0.2.8 DGRAM\n::1 STREAM\nbad\n").unwrap();
    assert_eq!(ips.len(), 2);
    assert!(!capped);
    let many = (1..20)
        .map(|i| format!("192.0.2.{i} STREAM\n"))
        .collect::<String>();
    let (ips, capped) = answers(&many).unwrap();
    assert!(capped);
    assert_eq!(ips.len(), LIMIT);
    assert_eq!(answers("0.0.0.0  STREAM"), Err(Issue::NoAddress));
}

#[derive(Default)]
struct Fake {
    wrong: bool,
    changed: bool,
    fail: Option<Issue>,
    lookups: AtomicU32,
    attempts: AtomicU32,
}

impl Network for Fake {
    fn account(&self, _: &Profile) -> Result<(), Issue> {
        if self.wrong {
            Err(Issue::Account)
        } else {
            Ok(())
        }
    }
    fn lookup(&self, _: &str) -> Result<(Vec<IpAddr>, bool), Issue> {
        self.lookups.fetch_add(1, Relaxed);
        answers("192.0.2.1 STREAM")
    }
    fn route(&self, _: IpAddr, _: Option<u16>) -> Result<Route, Issue> {
        if let Some(e) = self.fail {
            return Err(e);
        }
        let device = if self.changed && self.attempts.load(Relaxed) > 0 {
            "eth0"
        } else {
            "tailscale0"
        };
        Ok(Route {
            device: device.into(),
            gateway: None,
            src: None,
        })
    }
    fn connect(&self, _: SocketAddr, _: Option<&str>) -> Result<Duration, Issue> {
        self.attempts.fetch_add(1, Relaxed);
        Ok(Duration::from_millis(12))
    }
}

#[test]
fn wrong_account_stops_before_name_resolution() {
    let f = Fake {
        wrong: true,
        ..Fake::default()
    };
    assert_eq!(
        check_with(&service(), &f, || true).unwrap_err(),
        Issue::Account
    );
    assert_eq!(f.lookups.load(Relaxed), 0);
    assert_eq!(f.attempts.load(Relaxed), 0);
}

#[test]
fn wrong_or_missing_route_and_route_only_mode_never_open_a_socket() {
    let mut t = service();
    let f = Fake::default();
    t.device = Some("eth1".into());
    let r = check_with(&t, &f, || true).unwrap();
    assert_eq!(r.paths[0].result, Err(Issue::Interface));
    assert_eq!(r.paths[0].route.as_ref().unwrap().device, "tailscale0");
    t.device = None;
    t.port = None;
    let r = check_with(&t, &f, || true).unwrap();
    assert_eq!(r.paths[0].result, Ok(None));
    assert_eq!(f.attempts.load(Relaxed), 0);
    let f = Fake {
        fail: Some(Issue::Unreachable),
        ..Fake::default()
    };
    let r = check_with(&service(), &f, || true).unwrap();
    assert_eq!(r.paths[0].result, Err(Issue::Unreachable));
    assert_eq!(f.attempts.load(Relaxed), 0);
}

#[test]
fn changes_during_a_check_cannot_produce_a_current_success() {
    let f = Fake {
        changed: true,
        ..Fake::default()
    };
    assert_eq!(
        check_with(&service(), &f, || true).unwrap_err(),
        Issue::Changed
    );
    let f = Fake::default();
    assert_eq!(
        check_with(&service(), &f, || f.lookups.load(Relaxed) == 0).unwrap_err(),
        Issue::Changed
    );
    assert_eq!(f.attempts.load(Relaxed), 0);
    let r = check_with(&service(), &f, || true).unwrap();
    assert_eq!(r.paths[0].result, Ok(Some(Duration::from_millis(12))));
}

#[test]
fn local_route_is_valid_for_a_service_but_never_a_default_uplink() {
    let response = "local 127.0.0.1 dev lo src 127.0.0.1 uid 1000";
    assert_eq!(super::super::parse_route_get(response), None);
    assert_eq!(parse_path(response).unwrap().device, "lo");
    assert!(parse_path("unreachable 203.0.113.2 dev eth0").is_none());
}
