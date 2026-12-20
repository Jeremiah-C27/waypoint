//! Windows adapter and route snapshots. No network settings are changed.
use super::{Link, LinkKind, Ping, Probe, Route, destination::Issue, exec, unicast};
use netdev::{Interface, interface::types::InterfaceType};
use std::{
    io::{self, Read},
    net::{IpAddr, SocketAddr, UdpSocket},
    process::{Child, Output},
    thread,
    time::{Duration, Instant},
};

pub(crate) fn output(mut child: Child, secs: u32) -> io::Result<Output> {
    // Windows timeout.exe is a delay utility. Drain both pipes while enforcing
    // our own deadline so large Tailscale responses can't deadlock the child.
    fn drain(pipe: Option<impl Read>) -> io::Result<Vec<u8>> {
        let mut data = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut data)?;
        }
        Ok(data)
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    thread::scope(|scope| {
        let out = scope.spawn(move || drain(stdout));
        let err = scope.spawn(move || drain(stderr));
        let deadline = Instant::now() + Duration::from_secs(secs.into());
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
                result => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(result
                        .err()
                        .unwrap_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "timed out")));
                }
            }
        };
        Ok(Output {
            status,
            stdout: out
                .join()
                .map_err(|_| io::Error::other("Output unavailable"))??,
            stderr: err
                .join()
                .map_err(|_| io::Error::other("Error output unavailable"))??,
        })
    })
}

fn alias(adapter: &Interface) -> &str {
    adapter
        .friendly_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&adapter.name)
}

fn owns(adapter: &Interface, ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => adapter.ipv4.iter().any(|x| x.addr() == ip),
        IpAddr::V6(ip) => adapter.ipv6.iter().any(|x| x.addr() == ip),
    }
}

fn selected(ip: IpAddr, port: Option<u16>, adapters: &[Interface]) -> Result<Route, Issue> {
    let map = |e: io::Error| match e.kind() {
        io::ErrorKind::NetworkUnreachable | io::ErrorKind::HostUnreachable => Issue::Unreachable,
        io::ErrorKind::PermissionDenied => Issue::Denied,
        _ if matches!(e.raw_os_error(), Some(1168 | 1231 | 1232)) => Issue::Unreachable,
        _ => Issue::RouteUnknown,
    };
    let route = route_manager::RouteManager::new()
        .and_then(|mut table| table.find_route(&ip))
        .map_err(map)?
        .ok_or(Issue::Unreachable)?;
    let index = route.if_index().ok_or(Issue::RouteUnknown)?;
    let adapter = adapters
        .iter()
        .find(|a| a.index == index)
        .ok_or(Issue::RouteUnknown)?;
    // A connected UDP socket selects a source address without sending data.
    // Never attribute it to a different adapter if routing changed mid-read.
    let socket = UdpSocket::bind(if ip.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).map_err(map)?;
    socket
        .connect(SocketAddr::new(ip, port.unwrap_or(443)))
        .map_err(map)?;
    let src = socket.local_addr().map_err(map)?.ip();
    if !owns(adapter, src) {
        return Err(Issue::RouteUnknown);
    }
    Ok(Route {
        device: alias(adapter).to_owned(),
        gateway: route.gateway().filter(|ip| unicast(*ip)),
        src: Some(src),
    })
}

pub(super) fn route(ip: IpAddr, port: Option<u16>) -> Result<Route, Issue> {
    selected(ip, port, &netdev::get_interfaces())
}

fn speed(adapter: &Interface) -> Option<u32> {
    adapter
        .transmit_speed
        .filter(|s| adapter.is_oper_up() && *s >= 1_000_000)
        .and_then(|s| u32::try_from(s / 1_000_000).ok())
}

pub struct Adapter {
    pub name: String,
    pub model: Option<String>,
    pub up: Option<bool>,
    pub speed: Option<u32>,
    pub addresses: Vec<String>,
    pub cable: Option<super::snmp::Cable>,
}

pub fn adapters() -> Vec<Adapter> {
    use netdev::interface::state::OperState;
    let mut rows = netdev::get_interfaces()
        .into_iter()
        .filter(|a| !a.is_loopback())
        .map(|a| Adapter {
            name: alias(&a).to_owned(),
            model: a.description.clone(),
            up: match a.oper_state {
                OperState::Up => Some(true),
                OperState::Down | OperState::NotPresent | OperState::LowerLayerDown => Some(false),
                _ => None,
            },
            speed: speed(&a),
            cable: if a.is_oper_up()
                && matches!(
                    a.if_type,
                    InterfaceType::Ethernet
                        | InterfaceType::GigabitEthernet
                        | InterfaceType::FastEthernetT
                        | InterfaceType::FastEthernetFx
                ) {
                a.mac_addr
                    .and_then(|addr| super::snmp::Cable::new(alias(&a), addr.octets()))
            } else {
                None
            },
            addresses: a
                .ip_addrs_with_prefix()
                .iter()
                .map(|network| network.to_string())
                .collect(),
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|a| (a.up != Some(true), a.name.to_lowercase()));
    rows
}

pub fn link() -> Link {
    let adapters = netdev::get_interfaces();
    let v4 = selected(IpAddr::from([1, 1, 1, 1]), None, &adapters).ok();
    let v6 = selected(
        IpAddr::from([0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111]),
        None,
        &adapters,
    )
    .ok();
    let Some(primary) = v4.as_ref().or(v6.as_ref()) else {
        return Link::default();
    };
    let Some(adapter) = adapters.iter().find(|a| alias(a) == primary.device) else {
        return Link::default();
    };
    let kind = match adapter.if_type {
        InterfaceType::Wireless80211 => LinkKind::Wifi,
        InterfaceType::Ethernet
        | InterfaceType::GigabitEthernet
        | InterfaceType::FastEthernetT
        | InterfaceType::FastEthernetFx => LinkKind::Ethernet,
        _ => LinkKind::Other,
    };
    Link {
        device: primary.device.clone(),
        interface_index: adapter.index,
        kind,
        address4: v4.as_ref().and_then(|r| r.src).map(|ip| ip.to_string()),
        address6: v6.as_ref().and_then(|r| r.src).map(|ip| ip.to_string()),
        gateway4: v4.as_ref().and_then(|r| r.gateway),
        has_ipv4: v4.is_some(),
        route6: v6,
        speed_mbps: speed(adapter),
        wifi: None,
    }
}

pub(crate) fn counters(device: &str) -> Option<[u64; 2]> {
    let index = netdev::get_interfaces()
        .iter()
        .find(|a| alias(a) == device)?
        .index;
    counters_by_index(index)
}

pub(crate) fn counters_by_index(index: u32) -> Option<[u64; 2]> {
    if index == 0 {
        return None;
    }
    // Refresh only the chosen interface's counters. Enumerating DNS, IP and
    // adapter metadata on each 100 ms sample would be unnecessarily expensive.
    let mut adapter = Interface::dummy();
    adapter.index = index;
    adapter.update_stats().ok()?;
    let stats = adapter.stats?;
    Some([stats.rx_bytes, stats.tx_bytes])
}

pub(super) fn resolver() -> Probe<f32> {
    let start = Instant::now();
    match super::lookup("example.com") {
        Ok(ips) if !ips.is_empty() => Probe::Ok(start.elapsed().as_secs_f32() * 1000.),
        Err(Issue::DnsTimeout) => Probe::Failed("Lookup timed out".into()),
        _ => Probe::Failed("No answer for example.com".into()),
    }
}

fn ping_result(stdout: &str) -> Probe<Ping> {
    // Extract individual times instead of the localized summary. A reply
    // carries one duration. The min/avg/max summary carries three.
    let mut replies = Vec::new();
    for line in stdout.lines() {
        if line.matches("ms").count() != 1 {
            continue;
        }
        let Some((left, _)) = line.split_once("ms") else {
            continue;
        };
        let Some((_, n)) = left.rsplit_once(['<', '=']) else {
            continue;
        };
        if let Ok(ms) = n.trim().parse::<u32>() {
            replies.push(if left.ends_with("<1") || left.ends_with("<1 ") {
                0.5
            } else {
                ms as f32
            });
        }
    }
    if replies.is_empty() {
        return Probe::Failed("No reply".into());
    }
    if replies.len() > 4 {
        return Probe::Failed("Unrecognized ping result".into());
    }
    Probe::Ok(Ping {
        jitter_ms: super::reply_jitter(&replies),
        avg_ms: replies.iter().sum::<f32>() / replies.len() as f32,
        loss_pct: (4 - replies.len()) as f32 * 25.,
    })
}

pub(super) fn ping_gateway(link: &Link) -> Probe<Ping> {
    let target = match (link.gateway4, link.route6.as_ref()) {
        (Some(gateway), _) => gateway.to_string(),
        (
            None,
            Some(Route {
                gateway: Some(IpAddr::V6(ip)),
                device,
                ..
            }),
        ) if ip.is_unicast_link_local() => {
            let Some(interface) = netdev::get_interfaces()
                .into_iter()
                .find(|a| alias(a) == device)
            else {
                return Probe::Failed("Gateway interface unavailable".into());
            };
            format!("{ip}%{}", interface.index)
        }
        _ => match link.gateway_target() {
            Some(target) => target,
            None => return Probe::Failed("No gateway".into()),
        },
    };
    match exec(9, "ping", &["-n", "4", "-w", "1000", &target]) {
        Ok(out) => ping_result(&out.stdout),
        Err(e) => Probe::Failed(e.text("ping")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated Windows network fixture and test user"]
    fn windows_adapter_and_route() {
        assert_eq!(
            std::env::var("WAYPOINT_WINDOWS_TEST").as_deref(),
            Ok("isolated")
        );
        let rows = adapters();
        let row = rows
            .iter()
            .find(|r| r.addresses.iter().any(|a| a.starts_with("192.0.2.20/")))
            .expect("fixture adapter");
        let dest = IpAddr::from([198, 51, 100, 31]);
        let route = route(dest, Some(443)).expect("fixture route");
        assert_eq!(route.device, row.name);
        assert_eq!(route.src, Some(IpAddr::from([192, 0, 2, 20])));
        assert_eq!(route.gateway, Some(IpAddr::from([192, 0, 2, 1])));
        let path = link();
        assert_eq!(path.device, row.name);
        assert_eq!(path.address4.as_deref(), Some("192.0.2.20"));
        assert!(counters_by_index(path.interface_index).is_some());
        assert!(counters(&row.name).is_some());
        assert_eq!(
            row.cable.as_ref().expect("fixture MAC").mac,
            [2, 0, 0, 0, 0, 1]
        );
    }

    #[test]
    #[ignore = "requires a disposable Windows user with an empty Waypoint Run value"]
    fn windows_start_at_sign_in() {
        assert_eq!(
            std::env::var("WAYPOINT_WINDOWS_TEST").as_deref(),
            Ok("isolated")
        );
        use crate::config::{Login, set_start_at_login, start_at_login};
        assert_eq!(start_at_login(), Login::Off);
        set_start_at_login(true).unwrap();
        assert_eq!(start_at_login(), Login::Current);
        windows_registry::CURRENT_USER
            .create(r"Software\Microsoft\Windows\CurrentVersion\Run")
            .unwrap()
            .set_string("Waypoint", r#""C:\Old folder\waypoint.exe" --hidden"#)
            .unwrap();
        assert_eq!(start_at_login(), Login::Different);
        set_start_at_login(true).unwrap();
        assert_eq!(start_at_login(), Login::Current);
        set_start_at_login(false).unwrap();
        assert_eq!(start_at_login(), Login::Off);
    }

    #[test]
    fn does_not_count_unreachable_or_summary_as_echo_replies() {
        let Probe::Ok(p) = ping_result(
            "Reply from 192.0.2.1: bytes=32 time<1ms TTL=128\r\nAntwort von 192.0.2.1: Bytes=32 Zeit=3ms TTL=128\r\nRequest timed out.\r\nReply from 192.0.2.2: Destination host unreachable.\r\nMinimum = 0ms, Maximum = 3ms, Average = 1ms",
        ) else {
            panic!()
        };
        assert_eq!(p.loss_pct, 50.);
        assert_eq!(p.avg_ms, 1.75);
        assert!(matches!(ping_result("No answer."), Probe::Failed(_)));
    }
}
