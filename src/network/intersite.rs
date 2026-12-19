//! Bounded measurements to one explicitly selected host. Never starts a listener.
use super::{
    Route,
    destination::{self, Issue, Target},
};
use std::{
    io::Read,
    net::IpAddr,
    process::Stdio,
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct Reading {
    pub result: Result<Duration, Issue>,
    pub route: Option<Route>,
    pub path: Option<&'static str>,
    pub at: std::time::SystemTime,
}

pub fn sample(addr: std::net::SocketAddr, current: impl Fn() -> bool + Sync) -> Reading {
    let t = Target {
        host: addr.ip().to_string(),
        port: Some(addr.port()),
        device: None,
        profile: None,
    };
    let at = std::time::SystemTime::now();
    let mut route = None;
    let result = destination::check(&t, &current).and_then(|r| {
        let p = r.paths.into_iter().next().ok_or(Issue::NoAddress)?;
        route = p.route;
        p.result?.ok_or(Issue::Connection)
    });
    let path = if current() {
        transport(addr.ip(), route.as_ref())
    } else {
        None
    };
    Reading {
        at,
        result,
        route,
        path,
    }
}

fn peer_path(status: &str, addr: IpAddr) -> Option<&'static str> {
    let row = status.lines().find(|l| {
        l.split_whitespace()
            .next()
            .and_then(|s| s.parse::<IpAddr>().ok())
            == Some(addr)
    })?;
    let mut parts = row.split(';');
    if parts.next()?.split_whitespace().last() != Some("active") {
        return None;
    }
    parts.find_map(|part| match part.split_whitespace().next()? {
        "direct" => Some("Direct"),
        "relay" => Some("DERP"),
        "peer-relay" => Some("Peer relay"),
        _ => None,
    })
}

fn transport(addr: IpAddr, route: Option<&Route>) -> Option<&'static str> {
    let device = route?.device.to_ascii_lowercase();
    if !device.starts_with("tailscale") {
        return None;
    }
    Some(
        super::exec(2, "tailscale", &["status"])
            .ok()
            .filter(|o| o.code == Some(0))
            .and_then(|o| peer_path(&o.stdout, addr))
            .unwrap_or("Tailscale path unknown"),
    )
}

#[derive(Clone, Debug)]
pub struct Rate {
    pub mbps: f64,
    pub retries: Option<u64>,
    pub path: Option<&'static str>,
}

fn parse_rate(data: &[u8]) -> Option<Rate> {
    let response: serde_json::Value = serde_json::from_slice(data).ok()?;
    if response.get("error").is_some() {
        return None;
    }
    let end = response.get("end")?;
    let received = &end["sum_received"];
    if received["seconds"].as_f64()? < 9.0 {
        return None;
    }
    let bps = received["bits_per_second"].as_f64()?;
    (bps.is_finite() && bps >= 0.).then(|| Rate {
        mbps: bps / 1_000_000.,
        retries: end["sum_sent"]["retransmits"].as_u64(),
        path: None,
    })
}

pub fn benchmark(
    addr: std::net::SocketAddr,
    reverse: bool,
    limit: u32,
    current: impl Fn() -> bool + Sync,
) -> Result<Rate, &'static str> {
    if !matches!(limit, 30 | 100 | 300 | 1000) || addr.port() == 0 || !super::unicast(addr.ip()) {
        return Err("Invalid test settings.");
    }
    let target = Target::new(&addr.ip().to_string(), "", "", None)?;
    let route = || {
        destination::check(&target, &current)
            .ok()?
            .paths
            .into_iter()
            .next()?
            .route
    };
    let start_route = route().ok_or("Could not confirm the route to the server.")?;
    let ip = addr.ip().to_string();
    let port = addr.port().to_string();
    let rate = format!("{limit}M");
    let mut args = vec!["-c", &ip, "-p", &port, "-J", "-t", "10", "-b", &rate];
    if reverse {
        args.push("-R")
    }
    const FAILED: &str = "No complete iPerf3 result. Check the receiver, port and test policy.";
    if !current() {
        return Err("Test cancelled.");
    }
    // Manage the single client directly so Stop also terminates it on Linux.
    #[cfg(windows)]
    let mut command = super::command(20, "iperf3", &args).map_err(|_| "Install iPerf3 first.")?;
    #[cfg(not(windows))]
    let mut command = {
        let mut c = std::process::Command::new("iperf3");
        c.args(args);
        c
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not start iPerf3. Check the installation.")?;
    let out = child.stdout.take().expect("piped output");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        out.take(512 * 1024).read_to_end(&mut buf).ok()?;
        parse_rate(&buf)
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(exit)) => break exit.success(),
            Ok(None) if current() && start.elapsed() < Duration::from_secs(20) => {
                std::thread::sleep(Duration::from_millis(100))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let measured = reader.join().ok().flatten();
    if !current() {
        return Err("Test stopped.");
    }
    if !status {
        return Err(FAILED);
    }
    let mut result = measured.ok_or(FAILED)?;
    if route().as_ref() != Some(&start_route) {
        return Err("The route changed. Repeat the test on a stable path.");
    }
    result.path = transport(addr.ip(), Some(&start_route));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peer_requires_exact_address_and_active_transport() {
        let ip = "100.74.1.1".parse().unwrap();
        let text = "100.74.1.10 host user linux active; direct endpoint\n100.74.1.1 host user linux active; offers exit node; relay \"sea\"";
        assert_eq!(peer_path(text, ip), Some("DERP"));
        assert_eq!(
            peer_path(&text.replace("relay", "peer-relay"), ip),
            Some("Peer relay")
        );
        assert_eq!(
            peer_path(&text.replace("relay", "direct"), ip),
            Some("Direct")
        );
        assert_eq!(peer_path(&text.replace("active", "idle"), ip), None);
    }
    #[test]
    fn requires_complete_receiver_result() {
        let valid = r#"{"end":{"sum_received":{"bits_per_second":30500000,"seconds":10},"sum_sent":{"retransmits":4}}}"#;
        let r = parse_rate(valid.as_bytes()).unwrap();
        assert_eq!((r.mbps, r.retries), (30.5, Some(4)));
        assert!(parse_rate(valid.replace(":10}", ":1}").as_bytes()).is_none());
        assert!(parse_rate(br#"{"error":"connection refused"}"#).is_none());
    }
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires a local iPerf3 receiver fixture"]
    fn loopback_both_directions() {
        for reverse in [false, true] {
            let addr = "127.0.0.1:45201".parse().unwrap();
            let r = benchmark(addr, reverse, 30, || true).unwrap();
            assert!(r.mbps > 1. && r.mbps < 36., "{r:?}");
            assert!(r.path.is_none());
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn local_service_outage_and_recovery() {
    use std::net::TcpListener;
    let bind = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = bind.local_addr().unwrap();
    assert!(sample(addr, || true).result.is_ok());
    drop(bind);
    assert_eq!(sample(addr, || true).result, Err(Issue::Refused));
    let _recovered = TcpListener::bind(addr).unwrap();
    assert!(sample(addr, || true).result.is_ok());
}
