use super::*;
#[cfg(not(windows))]
use std::fs;
use std::net::Ipv4Addr;

pub(super) fn parse_route_get(text: &str) -> Option<Route> {
    parse_path(text).filter(|r| r.device != "lo")
}

pub(super) fn parse_path(text: &str) -> Option<Route> {
    let tokens: Vec<&str> = text.lines().next()?.split_whitespace().collect();
    if matches!(
        tokens.first(),
        Some(&("unreachable" | "prohibit" | "blackhole" | "throw"))
    ) {
        return None;
    }
    let value = |key: &str| {
        let at = tokens.iter().position(|t| *t == key)?;
        let next = *tokens.get(at + 1)?;
        if matches!(next, "inet" | "inet6") {
            tokens.get(at + 2).copied()
        } else {
            Some(next)
        }
    };
    let device = value("dev")?;
    if !valid_ifname(device) {
        return None;
    }
    Some(Route {
        device: device.to_owned(),
        gateway: value("via")
            .and_then(|v| v.parse::<IpAddr>().ok())
            .filter(|ip| !ip.is_unspecified()),
        src: value("src").and_then(|v| v.parse().ok()),
    })
}

pub(super) fn parse_proc_route(text: &str) -> Option<Route> {
    text.lines()
        .filter_map(|line| {
            let parts: Vec<_> = line.split_whitespace().collect();
            let flags = u32::from_str_radix(parts.get(3)?, 16).ok()?;
            if parts.get(1) != Some(&"00000000")
                || parts.get(7).is_some_and(|mask| *mask != "00000000")
                || flags & 0x1 == 0
                || flags & 0x200 != 0
                || parts[0] == "*"
                || !valid_ifname(parts[0])
            {
                return None;
            }
            let gateway =
                Ipv4Addr::from(u32::from_str_radix(parts.get(2)?, 16).ok()?.to_ne_bytes());
            let metric = parts.get(6)?.parse::<u32>().ok()?;
            Some((metric, parts[0], gateway))
        })
        .min_by_key(|r| r.0)
        .map(|(_, device, gateway)| Route {
            device: device.to_owned(),
            gateway: (!gateway.is_unspecified()).then_some(IpAddr::V4(gateway)),
            src: None,
        })
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Addr {
    cidr: String,
    ip: IpAddr,
    global: bool,
}

pub(super) fn parse_addrs(text: &str) -> Vec<Addr> {
    text.lines()
        .filter_map(|line| {
            let tokens: Vec<&str> = line.split_whitespace().collect();
            let at = tokens.iter().position(|t| matches!(*t, "inet" | "inet6"))?;
            let cidr = *tokens.get(at + 1)?;
            let ip = cidr.split('/').next()?.parse::<IpAddr>().ok()?;
            let scope = tokens
                .iter()
                .position(|t| *t == "scope")
                .and_then(|i| tokens.get(i + 1));
            Some(Addr {
                cidr: cidr.to_owned(),
                ip,
                global: scope == Some(&"global") && !tokens.contains(&"deprecated"),
            })
        })
        .collect()
}

pub(super) fn pick_addr(addrs: &[Addr], v6: bool, src: Option<IpAddr>) -> Option<String> {
    let family = || addrs.iter().filter(move |a| a.ip.is_ipv6() == v6);
    family()
        .find(|a| Some(a.ip) == src)
        .or_else(|| family().find(|a| a.global))
        .or_else(|| family().next().filter(|_| !v6))
        .map(|a| a.cidr.clone())
}

pub(super) fn proc_wireless(text: &str, device: &str) -> (bool, Option<i32>) {
    text.lines()
        .find_map(|line| {
            let (name, rest) = line.split_once(':')?;
            (name.trim() == device).then(|| {
                rest.split_whitespace()
                    .nth(2)
                    .and_then(|v| v.trim_end_matches('.').parse::<i32>().ok())
                    .filter(|level| (-120..0).contains(level))
            })
        })
        .map_or((false, None), |dbm| (true, dbm))
}

pub(super) fn link_kind(wireless: bool, arphrd: Option<u32>) -> LinkKind {
    if wireless {
        LinkKind::Wifi
    } else if arphrd == Some(1) {
        LinkKind::Ethernet
    } else {
        LinkKind::Other
    }
}

pub(super) fn band(freq: u32) -> Option<&'static str> {
    match freq {
        2400..=2500 => Some("2.4 GHz"),
        4900..=5924 => Some("5 GHz"),
        5925..=7125 => Some("6 GHz"),
        _ => None,
    }
}

fn leading_number(value: &str) -> Option<u32> {
    value.split_whitespace().next()?.parse().ok()
}

pub(super) fn parse_wifi(text: &str) -> Option<Wifi> {
    text.lines().find_map(|line| {
        let fields = split_escaped(line);
        let [
            active,
            ssid,
            bssid,
            freq,
            channel,
            rate,
            signal,
            security,
            ..,
        ] = fields.as_slice()
        else {
            return None;
        };
        if active != "yes" {
            return None;
        }
        let freq_mhz = leading_number(freq);
        Some(Wifi {
            ssid: present(ssid).unwrap_or_default(),
            bssid: present(bssid).unwrap_or_default(),
            freq_mhz,
            channel: channel.trim().parse().ok(),
            band: freq_mhz.and_then(band),
            rate_mbps: leading_number(rate),
            signal_pct: signal.trim().parse().ok().filter(|s| *s <= 100),
            dbm: None,
            security: present(security).unwrap_or_default(),
        })
    })
}

#[cfg(not(windows))]
fn sys(device: &str, key: &str) -> Option<String> {
    fs::read_to_string(format!("/sys/class/net/{device}/{key}"))
        .ok()
        .map(|s| s.trim().to_owned())
}

#[cfg(not(windows))]
pub fn link() -> Link {
    let v4 = match run("ip", &["route", "get", "1.1.1.1"]) {
        Ok(text) => parse_route_get(&text),
        Err(RunError::Missing) => {
            parse_proc_route(&fs::read_to_string("/proc/net/route").unwrap_or_default())
        }
        Err(RunError::Failed(_)) => None,
    };
    let v6 = run("ip", &["-6", "route", "get", "2606:4700:4700::1111"])
        .ok()
        .and_then(|text| parse_route_get(&text));
    let Some(device) = v4.as_ref().or(v6.as_ref()).map(|r| r.device.clone()) else {
        return Link::default();
    };
    let addresses = |device: &str| {
        run("ip", &["-o", "addr", "show", "dev", device])
            .map(|text| parse_addrs(&text))
            .unwrap_or_default()
    };
    let addrs = addresses(&device);
    let address6 = match &v6 {
        Some(path) if path.device != device => pick_addr(&addresses(&path.device), true, path.src)
            .or_else(|| path.src.map(|ip| ip.to_string())),
        _ => pick_addr(&addrs, true, v6.as_ref().and_then(|r| r.src)),
    };
    let (listed, dbm) = proc_wireless(
        &fs::read_to_string("/proc/net/wireless").unwrap_or_default(),
        &device,
    );
    let wireless = listed || Path::new(&format!("/sys/class/net/{device}/wireless")).exists();
    let kind = link_kind(wireless, sys(&device, "type").and_then(|t| t.parse().ok()));
    let speed_mbps = if kind == LinkKind::Ethernet {
        sys(&device, "speed")
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|s| *s > 0)
            .and_then(|s| u32::try_from(s).ok())
    } else {
        None
    };
    let wifi = if kind == LinkKind::Wifi {
        let wifi = run(
            "nmcli",
            &[
                "-w",
                "5",
                "-t",
                "-e",
                "yes",
                "-f",
                "ACTIVE,SSID,BSSID,FREQ,CHAN,RATE,SIGNAL,SECURITY",
                "device",
                "wifi",
                "list",
                "ifname",
                &device,
                "--rescan",
                "no",
            ],
        )
        .ok()
        .and_then(|text| parse_wifi(&text))
        .or_else(|| dbm.map(|_| Wifi::default()));
        wifi.map(|w| Wifi { dbm, ..w })
    } else {
        None
    };
    Link {
        address4: pick_addr(&addrs, false, v4.as_ref().and_then(|r| r.src)),
        address6,
        gateway4: v4.as_ref().and_then(|r| r.gateway),
        has_ipv4: v4.is_some(),
        route6: v6,
        device,
        kind,
        speed_mbps,
        wifi,
    }
}
