//! USB-only health and associated-link readings. Uses the operator's existing
//! OpenSSH host trust. Never changes device settings.
#[cfg(any(windows, test))]
pub mod session;
use super::{Route, destination, exec};
use std::net::{IpAddr, Ipv4Addr};

const HOST: Ipv4Addr = Ipv4Addr::new(172, 16, 42, 1);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issue {
    Usb,
    Client,
    Transport,
    UnknownHost,
    Confirm(Fingerprint),
    NoKey,
    UnlockKey,
    Rejected(Fingerprint),
    ChangedHost,
    Authentication,
    Statistics,
    #[cfg(any(windows, test))]
    SessionEnded,
    #[cfg(windows)]
    Store,
    #[cfg(windows)]
    NoSaved,
    #[cfg(windows)]
    Removed,
    #[cfg(windows)]
    Helper,
}

impl Issue {
    pub fn rejected(self) -> bool {
        matches!(self, Self::Authentication | Self::Rejected(_))
    }

    pub fn needs_action(self) -> bool {
        !matches!(self, Self::Usb | Self::Transport)
    }
}
// Reduce results on the device. No SSIDs, hardware addresses or packet contents leave it.
const STATUS: &str = include_str!("../../tools/waypoint-teleport/cmd/health/status.sh");

#[derive(Default, Debug, PartialEq)]
pub struct Health {
    pub cpu: Option<(u64, u64)>,
    pub firmware: Option<String>,
    pub storage: Vec<Storage>,
    pub usb: Vec<String>,
    pub addresses: Vec<(String, String)>,
    pub routes: Vec<String>,
    pub dns: Vec<String>,
    pub load: Option<f32>,
    pub ram: Option<u32>,
    pub temperature: Option<f32>,
    pub physical: std::collections::BTreeMap<String, u32>,
    pub radios: Vec<(String, String)>,
    pub interfaces: std::collections::BTreeMap<String, InterfaceHealth>,
    pub hardware: std::collections::BTreeMap<String, RadioHardware>,
}

#[derive(Debug, Default, PartialEq)]
pub struct RadioHardware {
    pub usb: Option<String>,
    pub driver: Option<String>,
    pub bands: Vec<String>,
    pub widths: Vec<u32>,
    pub current_width: Option<u32>,
    pub frequency_mhz: Option<u32>,
}

#[derive(Debug, PartialEq)]
pub struct Storage {
    pub mount: String,
    pub total_kib: u64,
    pub used_kib: u64,
}

#[derive(Debug, PartialEq)]
pub struct InterfaceHealth {
    pub bytes: Option<(u64, u64)>,
    pub packets: Option<(u64, u64)>,
    pub channel: Option<u32>,
    pub state: &'static str,
    pub totals: Option<(u64, u64)>,
}

#[derive(Debug, PartialEq)]
pub struct Reading {
    pub identity: Option<Fingerprint>,
    pub uptime: u64,
    pub health: Health,
    pub links: Vec<Link>,
}

#[derive(Debug, PartialEq)]
pub struct Link {
    pub adapter: String,
    pub mhz: u32,
    pub dbm: i32,
    pub tx: Option<f32>,
    pub rx: Option<f32>,
}

fn radio_name(name: &str) -> bool {
    name.len() <= 15
        && name.strip_prefix("wlan").is_some_and(|suffix| {
            suffix.starts_with(|c: char| c.is_ascii_digit())
                && suffix
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        })
}

fn parse_link(adapter: &str, mut fields: std::str::SplitAsciiWhitespace<'_>) -> Option<Link> {
    let mhz = fields.next()?.parse().ok()?;
    let dbm = fields.next()?.parse().ok()?;
    let tx: f32 = fields.next()?.parse().ok()?;
    let rx: f32 = fields.next()?.parse().ok()?;
    if !radio_name(adapter)
        || !matches!(mhz, 2400..=2500 | 4900..=5900 | 5955..=7115)
        || !(-127..0).contains(&dbm)
        || ![tx, rx].iter().all(|rate| (0.0..=10000.).contains(rate))
        || fields.next().is_some()
    {
        return None;
    }
    Some(Link {
        adapter: adapter.into(),
        mhz,
        dbm,
        tx: (tx > 0.).then_some(tx),
        rx: (rx > 0.).then_some(rx),
    })
}

const MAX_REPORT: usize = 8192;

fn interface_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 15
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

fn cidr(value: &str) -> bool {
    value.split_once('/').is_some_and(|(address, bits)| {
        address.parse::<Ipv4Addr>().is_ok() && bits.parse::<u8>().is_ok_and(|b| b <= 32)
    })
}

fn inventory(h: &mut Health, tag: &str, mut f: std::str::SplitAsciiWhitespace<'_>) -> Option<()> {
    match tag {
        "cpu" => {
            let mut times = [0u64; 8];
            for t in &mut times {
                *t = f.next()?.parse().ok()?;
            }
            let idle = times[3].checked_add(times[4])?;
            let total = times.into_iter().try_fold(0u64, u64::checked_add)?;
            h.cpu = Some((total, idle));
        }
        "firmware" => {
            let v = f.next()?;
            if v.len() <= 48
                && v.contains('.')
                && v.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
            {
                h.firmware = Some(v.into());
            }
        }
        "disk" if h.storage.len() < 6 => {
            let mount = f.next()?;
            let total_kib = f.next()?.parse::<u64>().ok()?;
            let used_kib = f.next()?.parse::<u64>().ok()?;
            if total_kib > 0
                && used_kib <= total_kib
                && mount.len() <= 48
                && mount.starts_with('/')
                && mount
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'-' | b'_' | b'.'))
            {
                h.storage.push(Storage {
                    mount: mount.into(),
                    total_kib,
                    used_kib,
                });
            }
        }
        "usb" if h.usb.len() < 8 => {
            let id = f.next()?;
            if id.len() == 9
                && id.as_bytes()[4] == b':'
                && id
                    .bytes()
                    .enumerate()
                    .all(|(i, c)| i == 4 || c.is_ascii_hexdigit())
            {
                h.usb.push(id.into());
            }
        }
        "addr" if h.addresses.len() < 16 => {
            let dev = f.next()?;
            let addr = f.next()?;
            if interface_name(dev) && cidr(addr) {
                h.addresses.push((dev.into(), addr.into()));
            }
        }
        "route" if h.routes.len() < 16 => {
            let dest = f.next()?;
            let gateway = f.next()?;
            let dev = f.next()?;
            if interface_name(dev)
                && (dest == "default" || cidr(dest) || dest.parse::<Ipv4Addr>().is_ok())
            {
                if gateway == "-" {
                    h.routes.push(format!("{dest} dev {dev}"));
                } else if let Ok(ip) = gateway.parse::<Ipv4Addr>() {
                    h.routes.push(format!("{dest} via {ip} dev {dev}"));
                }
            }
        }
        "dns" if h.dns.len() < 4 => {
            let ip = f.next()?.parse::<IpAddr>().ok()?.to_string();
            if !h.dns.contains(&ip) {
                h.dns.push(ip);
            }
        }
        "hardware" if h.hardware.len() < 8 => {
            let name = f.next()?.to_owned();
            if !radio_name(&name) {
                return None;
            }
            let entry = h.hardware.entry(name).or_default();
            while let Some(key) = f.next() {
                let value = f.next()?;
                match key {
                    "usb"
                        if value.len() == 9
                            && value.as_bytes()[4] == b':'
                            && value
                                .bytes()
                                .enumerate()
                                .all(|(i, c)| i == 4 || c.is_ascii_hexdigit()) =>
                    {
                        entry.usb = Some(value.into())
                    }
                    "driver"
                        if value.len() <= 32
                            && value
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)) =>
                    {
                        entry.driver = Some(value.into())
                    }
                    "bands" => {
                        for band in value.split(',').take(4) {
                            if matches!(band, "2.4GHz" | "5GHz" | "6GHz")
                                && !entry.bands.contains(&band.into())
                            {
                                entry.bands.push(band.into());
                            }
                        }
                    }
                    "widths" => {
                        for width in value.split(',').take(5) {
                            if let Ok(n) = width.parse::<u32>()
                                && matches!(n, 5 | 10 | 20 | 40 | 80 | 160 | 320)
                                && !entry.widths.contains(&n)
                            {
                                entry.widths.push(n);
                            }
                        }
                    }
                    "current" => {
                        if let Ok(n) = value.parse::<u32>()
                            && matches!(n, 5 | 10 | 20 | 40 | 80 | 160 | 320)
                        {
                            entry.current_width = Some(n);
                        }
                    }
                    "freq" => {
                        if let Ok(n) = value.parse::<u32>()
                            && matches!(n, 2300..=2500 | 4900..=5900 | 5925..=7125)
                        {
                            entry.frequency_mhz = Some(n);
                        }
                    }
                    _ => return None,
                }
            }
        }
        _ => return None,
    }
    Some(())
}

fn parse(raw: &str) -> Option<Reading> {
    if raw.len() > MAX_REPORT {
        return None;
    }
    let mut rows = raw.lines();
    let uptime = rows.find_map(|line| line.trim().strip_prefix("uptime ")?.parse::<u64>().ok())?;
    let mut links = Vec::<Link>::new();
    let mut health = Health::default();
    for line in rows {
        let mut fields = line.split_ascii_whitespace();
        let Some(adapter) = fields.next() else {
            continue;
        };
        match adapter {
            "load" => {
                health.load = fields
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|v: &f32| (0.0..=65536.).contains(v));
                continue;
            }
            "memory" => {
                let mut numbers = fields.map(|v| v.parse::<u64>().ok());
                if let (Some(Some(total)), Some(Some(available))) = (numbers.next(), numbers.next())
                    && total > 0
                    && available <= total
                {
                    health.ram =
                        Some(((total - available) as f64 * 100. / total as f64).round() as u32);
                }
                continue;
            }
            "temp" => {
                health.temperature = fields
                    .next()
                    .and_then(|v| v.parse::<f32>().ok())
                    .map(|n| n / 1000.)
                    .filter(|n| (-50.0..=160.).contains(n));
                continue;
            }
            "health" => {
                let Some(name) = fields.next().filter(|n| radio_name(n)) else {
                    continue;
                };
                if health.interfaces.len() >= 8 {
                    continue;
                }
                let state = match fields.next() {
                    Some("up") => "Up",
                    Some("down") => "Down",
                    Some("dormant") => "Dormant",
                    Some("lowerlayerdown") => "Link down",
                    _ => "State unknown",
                };
                let mut count = || fields.next()?.parse::<u64>().ok();
                let totals = (|| {
                    let errors = count()?.checked_add(count()?)?;
                    let drops = count()?.checked_add(count()?)?;
                    Some((errors, drops))
                })();
                health.interfaces.insert(
                    name.into(),
                    InterfaceHealth {
                        state,
                        totals,
                        bytes: None,
                        packets: None,
                        channel: None,
                    },
                );
                continue;
            }
            "identity" => {
                let Some(name) = fields.next() else { continue };
                let Some(info) = health.interfaces.get_mut(name) else {
                    continue;
                };
                if let Some(index) = fields.next().and_then(|s| s.parse::<u32>().ok()) {
                    health.physical.insert(name.into(), index);
                }
                if let Some(flags) = fields
                    .next()
                    .and_then(|s| s.strip_prefix("0x"))
                    .and_then(|s| u32::from_str_radix(s, 16).ok())
                    && flags & 1 == 0
                {
                    info.state = "Disabled";
                }
                continue;
            }
            "traffic" => {
                if let Some(info) = fields
                    .next()
                    .and_then(|name| health.interfaces.get_mut(name))
                {
                    let mut pair =
                        || Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?));
                    info.bytes = pair();
                    info.packets = pair();
                }
                continue;
            }
            "channel" => {
                if let Some(info) = fields
                    .next()
                    .and_then(|name| health.interfaces.get_mut(name))
                {
                    info.channel = fields
                        .next()
                        .and_then(|ch| ch.parse().ok())
                        .filter(|ch| (1..=233).contains(ch));
                }
                continue;
            }
            "radio" => {
                if let (
                    Some(name),
                    Some(
                        mode @ ("Disconnected" | "Unavailable" | "Associated" | "AP" | "Monitor"
                        | "Other"),
                    ),
                ) = (fields.next(), fields.next())
                    && radio_name(name)
                    && health.radios.len() < 8
                {
                    health.radios.push((name.into(), mode.into()));
                }
                continue;
            }
            _ => {}
        }
        if !adapter.starts_with("wlan") {
            inventory(&mut health, adapter, fields);
            continue;
        }
        if let Some(link) = parse_link(adapter, fields)
            && links.len() < 8
            && !links.iter().any(|l| l.adapter == adapter)
        {
            links.push(link);
        }
    }
    Some(Reading {
        identity: None,
        uptime,
        links,
        health,
    })
}

#[cfg(not(windows))]
fn usb(route: &Route) -> bool {
    let device = std::path::Path::new("/sys/class/net")
        .join(&route.device)
        .join("device/subsystem");
    std::fs::canonicalize(device).is_ok_and(|path| path == std::path::Path::new("/sys/bus/usb"))
}

#[cfg(windows)]
fn usb(route: &Route) -> bool {
    netdev::get_interfaces().iter().any(|a| {
        if a.friendly_name.as_deref().unwrap_or(&a.name) != route.device
            || !a.ipv4.iter().any(|ip| Some(IpAddr::V4(ip.addr())) == route.src) {
            return false;
        }
        let path = format!(r"SYSTEM\CurrentControlSet\Control\Network\{{4D36E972-E325-11CE-BFC1-08002BE10318}}\{}\Connection", a.name);
        windows_registry::LOCAL_MACHINE.open(&path)
            .and_then(|key| key.get_string("PnpInstanceID"))
            .is_ok_and(|id| id.to_ascii_uppercase().starts_with(r"USB\"))
    })
}

fn source(route: &Route, is_usb: bool) -> Option<Ipv4Addr> {
    let IpAddr::V4(ip) = route.src? else {
        return None;
    };
    (is_usb && route.gateway.is_none() && matches!(ip.octets(), [172, 16, 42, 2..=254]))
        .then_some(ip)
}

fn direct() -> Result<(Route, Ipv4Addr), Issue> {
    let route = destination::local_route(HOST.into(), 22).map_err(|_| Issue::Usb)?;
    let ip = source(&route, usb(&route)).ok_or(Issue::Usb)?;
    Ok((route, ip))
}

/// Local routing and USB metadata only. No SSH or device traffic.
pub fn local_adapter() -> Option<String> {
    direct()
        .ok()
        .map(|(route, address)| format!("{} · {address}", route.device))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fingerprint([u8; 43]);

impl Fingerprint {
    pub(crate) fn parse(token: &str) -> Option<Self> {
        let bytes = token.strip_prefix("SHA256:")?.as_bytes();
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
        {
            return None;
        }
        Some(Self(bytes.try_into().ok()?))
    }

    pub fn label(self) -> String {
        format!("SHA256:{}", String::from_utf8_lossy(&self.0))
    }
}

const APPROVED: &str = "WAYPOINT_MARK_VII_APPROVED_HOST";

// OpenSSH invokes a separate instance for its interactive trust prompt.
// Answer only the specific host and fingerprint the operator just reviewed.
fn confirms(prompt: &str, fingerprint: Fingerprint) -> bool {
    matches!(
        prompt.lines().next(),
        Some(
            "The authenticity of host '172.16.42.1 (172.16.42.1)' can't be established."
                | "The authenticity of host '172.16.42.1' can't be established."
        )
    ) && prompt.contains("Are you sure you want to continue connecting")
        && prompt.lines().any(|line| {
            line.trim() == format!("ED25519 key fingerprint is {}.", fingerprint.label())
        })
}

pub fn handle_confirmation() {
    let Ok(value) = std::env::var(APPROVED) else {
        return;
    };
    let Some(pin) = Fingerprint::parse(&value) else {
        std::process::exit(1)
    };
    if std::env::args()
        .nth(1)
        .is_some_and(|prompt| confirms(&prompt, pin))
    {
        println!("{}", pin.label());
        std::process::exit(0);
    }
    std::process::exit(1)
}

pub fn read(approved: Option<Fingerprint>, settings: bool) -> Result<Reading, Issue> {
    if let Some(pin) = approved {
        let before = direct()?;
        confirm_host(before.1, pin)?;
        if direct()? != before {
            return Err(Issue::Usb);
        }
    }
    poll(
        || {
            let (route, ip) = direct()?;
            if settings && destination::local_route(HOST.into(), 1471).ok().as_ref() != Some(&route)
            {
                return Err(Issue::Usb);
            }
            Ok((route, ip))
        },
        fetch,
    )
}

#[cfg(windows)]
const SSH: &str = "ssh";
#[cfg(not(windows))]
const SSH: &str = "/usr/bin/ssh";

fn confirm_host(source: Ipv4Addr, pin: Fingerprint) -> Result<(), Issue> {
    use std::process::Stdio;
    let mut cmd = super::command(
        6,
        SSH,
        &[
            "-F",
            "none",
            "-T",
            "-4",
            "-b",
            &source.to_string(),
            "-oHostKeyAlgorithms=ssh-ed25519",
            "-oStrictHostKeyChecking=ask",
            "-oUpdateHostKeys=no",
            "-oPreferredAuthentications=none",
            "-oForwardAgent=no",
            "-oClearAllForwardings=yes",
            "-oConnectTimeout=3",
            "root@172.16.42.1",
            "exit",
        ],
    )
    .map_err(|_| Issue::Client)?;
    cmd.env(
        "SSH_ASKPASS",
        std::env::current_exe().map_err(|_| Issue::Client)?,
    )
    .env("SSH_ASKPASS_REQUIRE", "force")
    .env(APPROVED, pin.label())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(windows)]
    let result = cmd
        .spawn()
        .and_then(|child| super::windows::output(child, 6));
    #[cfg(not(windows))]
    let result = cmd.output();
    // A no-auth connection normally exits with a denial. Only the following
    // fresh strict check may report success, never this process's exit status.
    result.map(|_| ()).map_err(|_| Issue::Client)
}

fn poll(
    route: impl Fn() -> Result<(Route, Ipv4Addr), Issue>,
    fetch: impl FnOnce(Ipv4Addr) -> Result<Reading, Issue>,
) -> Result<Reading, Issue> {
    let before = route()?;
    let result = fetch(before.1);
    if route()? != before {
        return Err(Issue::Usb);
    }
    result
}

fn fetch(source: Ipv4Addr) -> Result<Reading, Issue> {
    let result = exec(
        5,
        SSH,
        &[
            "-v",
            "-F",
            "none",
            "-T",
            "-4",
            "-b",
            &source.to_string(),
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            "-oPreferredAuthentications=publickey",
            "-oClearAllForwardings=yes",
            "-oForwardAgent=no",
            "-oConnectTimeout=3",
            "-oConnectionAttempts=1",
            "root@172.16.42.1",
            STATUS,
        ],
    )
    .map_err(|_| Issue::Client)?;
    interpret(result.code, &result.stdout, &result.stderr)
}

fn interpret(code: Option<i32>, stdout: &str, stderr: &str) -> Result<Reading, Issue> {
    let host_key = || {
        stderr.lines().find_map(|line| {
            line.strip_prefix("debug1: Server host key: ssh-ed25519 ")
                .and_then(|v| Fingerprint::parse(v.trim()))
        })
    };
    match code {
        Some(0) => {
            let mut reading = parse(stdout).ok_or(Issue::Statistics)?;
            reading.identity = host_key();
            Ok(reading)
        }
        Some(255) => {
            let error = stderr.to_ascii_lowercase();
            Err(
                if error.contains("identification has changed")
                    || error.contains("host key has changed")
                    || error.contains("revoked host key")
                    || error.contains("offending ")
                {
                    Issue::ChangedHost
                } else if error.contains("host key verification failed") {
                    host_key().map(Issue::Confirm).unwrap_or(Issue::UnknownHost)
                } else if error.contains("permission denied (")
                    || error.contains("too many authentication failures")
                    || error.contains("sign_and_send_pubkey: signing failed")
                {
                    let mut offered = stderr
                        .lines()
                        .filter(|l| l.starts_with("debug1: Offering public key:"));
                    let first = offered.next();
                    if stderr.lines().any(|line| {
                        line.starts_with("debug1: Server accepts key:")
                            || line.starts_with("sign_and_send_pubkey: signing failed")
                    }) {
                        Issue::UnlockKey
                    } else if first.is_none() && stderr.contains("debug1: Trying private key:") {
                        Issue::NoKey
                    } else if offered.next().is_none() {
                        first
                            .and_then(|l| l.split_whitespace().rev().find_map(Fingerprint::parse))
                            .map(Issue::Rejected)
                            .unwrap_or(Issue::Authentication)
                    } else {
                        Issue::Authentication
                    }
                } else {
                    Issue::Transport
                },
            )
        }
        Some(124) | None => Err(Issue::Transport),
        _ => Err(Issue::Statistics),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fingerprint_review_is_bound_to_the_device_and_exact_key() {
        let value = format!("SHA256:{}", "a".repeat(43));
        let pin = Fingerprint::parse(&value).unwrap();
        let prompt = format!(
            "The authenticity of host '172.16.42.1 (172.16.42.1)' can't be established.\nED25519 key fingerprint is {value}.\nAre you sure you want to continue connecting (yes/no/[fingerprint])?"
        );
        assert!(confirms(&prompt, pin));
        assert!(!confirms(
            &prompt.replace("172.16.42.1", "172.16.42.2"),
            pin
        ));
        assert!(!confirms(&prompt.replace(&value, "SHA256:other"), pin));
        assert!(!confirms("Enter passphrase", pin));
        assert!(Fingerprint::parse("SHA256:invalid").is_none());
        let log =
            format!("debug1: Server host key: ssh-ed25519 {value}\nHost key verification failed.");
        assert_eq!(interpret(Some(255), "", &log), Err(Issue::Confirm(pin)));
        assert_eq!(
            interpret(
                Some(0),
                "uptime 10",
                &format!("debug1: Server host key: ssh-ed25519 {value}")
            )
            .unwrap()
            .identity,
            Some(pin)
        );
        assert_eq!(parse("uptime 10").unwrap().identity, None);
        assert_eq!(
            interpret(
                Some(255),
                "",
                &format!("{log}\nREMOTE HOST IDENTIFICATION HAS CHANGED!")
            ),
            Err(Issue::ChangedHost)
        );
    }

    #[test]
    fn login_diagnostics_never_expose_key_paths() {
        let denial = |line: &str| {
            interpret(
                Some(255),
                "",
                &format!("{line}\nPermission denied (publickey)."),
            )
        };
        assert_eq!(
            denial("debug1: Trying private key: private"),
            Err(Issue::NoKey)
        );
        assert_eq!(
            denial("debug1: Server accepts key: private"),
            Err(Issue::UnlockKey)
        );
        let value = format!("SHA256:{}", "a".repeat(43));
        let line = format!("debug1: Offering public key: private ED25519 {value} agent");
        assert_eq!(
            denial(&line),
            Err(Issue::Rejected(Fingerprint::parse(&value).unwrap()))
        );
        assert_eq!(
            denial(&format!("{line}\n{line}")),
            Err(Issue::Authentication)
        );
    }

    #[test]
    fn ssh_failures_do_not_conflate_trust_and_login() {
        for (message, expected) in [
            ("Host key verification failed.", Issue::UnknownHost),
            (
                "REMOTE HOST IDENTIFICATION HAS CHANGED! Host key verification failed.",
                Issue::ChangedHost,
            ),
            ("WARNING: REVOKED HOST KEY DETECTED!", Issue::ChangedHost),
            (
                "root@172.16.42.1: Permission denied (publickey,password).",
                Issue::Authentication,
            ),
            ("connect to host: Permission denied", Issue::Transport),
            ("Connection refused", Issue::Transport),
        ] {
            assert_eq!(interpret(Some(255), "", message), Err(expected));
        }
        assert_eq!(interpret(Some(124), "", ""), Err(Issue::Transport));
        assert_eq!(interpret(Some(0), "bad", ""), Err(Issue::Statistics));
        assert!(interpret(Some(0), "uptime 12", "").is_ok());
    }

    #[test]
    fn health_metrics_are_optional_and_bounded() {
        let r =
            parse("uptime 123\nload 0.25\nmemory 1024 256\ntemp 48500\nradio wlan0 AP\n").unwrap();
        assert_eq!(
            (r.health.load, r.health.ram, r.health.temperature),
            (Some(0.25), Some(75), Some(48.5))
        );
        assert_eq!(
            parse("uptime 1\nload NaN\nmemory 0 2\ntemp 999999")
                .unwrap()
                .health,
            Health::default()
        );
        assert!(
            parse("uptime 1\nradio wlan2 unexpected")
                .unwrap()
                .health
                .radios
                .is_empty()
        );
    }

    fn usb_route() -> Route {
        Route {
            device: "usb0".into(),
            gateway: None,
            src: Some(Ipv4Addr::new(172, 16, 42, 42).into()),
        }
    }

    #[test]
    fn only_direct_usb_sources_are_accepted() {
        let mut route = usb_route();
        assert_eq!(source(&route, true), Some(Ipv4Addr::new(172, 16, 42, 42)));
        assert_eq!(source(&route, false), None);
        route.gateway = Some(Ipv4Addr::new(172, 16, 42, 5).into());
        assert_eq!(source(&route, true), None);
        route.gateway = None;
        for ip in ["172.16.42.1", "172.16.41.2", "172.16.42.255", "::1"] {
            route.src = Some(ip.parse().unwrap());
            assert_eq!(source(&route, true), None);
        }
    }

    #[test]
    fn unplug_or_route_change_drops_inflight_result() {
        assert_eq!(
            poll(|| Err(Issue::Usb), |_| panic!("no USB route")),
            Err(Issue::Usb)
        );
        let route = std::cell::RefCell::new(usb_route());
        let connected = || {
            let r = route.borrow().clone();
            let ip = source(&r, true).ok_or(Issue::Usb)?;
            Ok((r, ip))
        };
        let read = || parse("uptime 42\n").ok_or(Issue::Statistics);
        let changed = poll(connected, |_| {
            route.borrow_mut().device = "usb1".into();
            read()
        });
        assert_eq!(changed, Err(Issue::Usb));
        assert_eq!(poll(connected, |_| read()), read());
    }

    #[test]
    fn health_counters_and_inventory_are_bounded() {
        let r=parse("uptime 7\ncpu 1 2 3 4 5 6 7 8\nhealth wlan0 up 1 2 3 4\ntraffic wlan0 20 40 2 4\nchannel wlan0 36\nusb 1abc:22cc\nusb invalid\ndisk / 200 100\ndisk /foo 10 12\nfirmware 2.1.3\nroute default 10.0.0.1 wlan0\nroute default wrong wlan0\ndns 1.1.1.1\ndns 1.1.1.1\naddr wlan0 10.0.0.2/24\naddr wlan1 10.0.0.2/33\n").unwrap();
        let h = r.health;
        assert_eq!(h.cpu, Some((36, 9)));
        assert_eq!(h.interfaces["wlan0"].bytes, Some((20, 40)));
        assert_eq!(h.interfaces["wlan0"].packets, Some((2, 4)));
        assert_eq!(h.interfaces["wlan0"].channel, Some(36));
        assert_eq!(h.firmware.as_deref(), Some("2.1.3"));
        assert_eq!(h.usb, ["1abc:22cc"]);
        assert_eq!(h.storage.len(), 1);
        assert_eq!(h.routes, ["default via 10.0.0.1 dev wlan0"]);
        assert_eq!(h.dns, ["1.1.1.1"]);
        assert_eq!(h.addresses.len(), 1);
        let r = parse("uptime 7\ncpu 1 2 3 4 5 6 7 18446744073709551615\n").unwrap();
        assert_eq!(r.health.cpu, None);
    }

    #[test]
    fn interface_health_reports_totals_without_inventing_missing_values() {
        let r = parse("uptime 24\nhealth wlan0 up 1 2 3 4\nhealth wlan1mon unknown\nradio wlan1mon Monitor\nhealth wlan9 down 18446744073709551615 1 0 0\nhealth invalid up 0 0 0 0\n").unwrap();
        assert_eq!(r.health.interfaces.len(), 3);
        assert_eq!(r.health.interfaces["wlan0"].totals, Some((3, 7)));
        assert_eq!(r.health.interfaces["wlan1mon"].totals, None);
        assert_eq!(r.health.interfaces["wlan9"].totals, None);
        assert_eq!(r.health.radios[0].1, "Monitor");
    }

    #[test]
    fn optional_stats_cannot_discard_valid_links() {
        let r = parse("banner\r\nuptime 15\r\nradio wlan0-1 AP\nradio wlan1mon Other\nradio wlan! AP\nmemory - -\ntemp\n\nwlan2 2462 -23 72.2 72.2\nwlan2 2462 -22 0 0\n").unwrap();
        assert_eq!(r.health.radios.len(), 2);
        assert_eq!(r.links.len(), 1);
        assert_eq!(r.links[0].dbm, -23);
        assert!(parse("memory 45 30").is_none());
    }

    #[test]
    fn parse_both_bands_and_missing_link_rates() {
        let r = parse("uptime 54\nwlan2 2412 -47 72.2 0\nwlan3 5180 -62 0 866.7\n").unwrap();
        assert_eq!(r.uptime, 54);
        assert_eq!(r.links.len(), 2);
        assert_eq!(r.links[0].rx, None);
        assert_eq!(r.links[1].rx, Some(866.7));
        assert_eq!(r.links[1].dbm, -62);
        assert!(parse("uptime 55").unwrap().links.is_empty());
        for row in [
            "wlan2 5180 0 0 0",
            "wlan3 0 -34 0 0",
            "wlan 2412 -45 0 0",
            "wlan0 5180 -32 NaN 0",
        ] {
            assert!(
                parse(&format!("uptime 12\n{row}"))
                    .unwrap()
                    .links
                    .is_empty()
            );
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn device_script_only_returns_own_managed_link_metrics() {
        let temp = tempfile::tempdir().unwrap();
        for name in [
            "wlan0", "wlan1", "wlan1mon", "wlan2", "wlan3", "wlan4", "wlan5", "wlan6",
        ] {
            std::fs::create_dir(temp.path().join(name)).unwrap();
        }
        for name in ["wlan1", "wlan1mon"] {
            let dir = temp.path().join(name).join("phy80211");
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("index"), "7\n").unwrap();
        }
        std::fs::write(temp.path().join("wlan5/flags"), "0x1002\n").unwrap();
        let stats = temp.path().join("wlan0/statistics");
        std::fs::create_dir(&stats).unwrap();
        std::fs::write(temp.path().join("wlan0/operstate"), "up\n").unwrap();
        for metric in ["rx_errors", "tx_errors", "rx_dropped", "tx_dropped"] {
            std::fs::write(stats.join(metric), "2\n").unwrap();
        }
        for metric in ["rx_bytes", "tx_bytes", "rx_packets", "tx_packets"] {
            std::fs::write(stats.join(metric), "37\n").unwrap();
        }
        let fixture = r#"iw() {
            if [ "$1" = phy ]; then printf '* 2412 MHz\n* 5180 MHz\nHT20/HT40\nVHT Capabilities\n'; return; fi
            case "$2:$3" in
              wlan0:info) echo 'type AP'; echo 'channel 11 (2462 MHz)';;
              wlan1:info|wlan1mon:info) echo 'type monitor'; echo 'channel 11 (2462 MHz), width: 20 MHz';;
              wlan4:link) echo 'Connected to example';;
              wlan5:link) return 1;;
              wlan6:link) echo 'unexpected';;
              *:info) echo 'type managed';;
              wlan2:link) echo 'Not connected.';;
              *:link) printf 'SSID: local\nfreq: 5180\nsignal: -58 dBm\ntx bitrate: 433.3 MBit/s\n';;
              *) exit 1;;
            esac
        }"#;
        let script = format!("{fixture}\n{}", STATUS.replace("/sys/class/net/", "./"));
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", &script])
            .current_dir(temp.path())
            .output()
            .unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        let r = parse(&text).unwrap();
        assert_eq!(r.links.len(), 1);
        assert_eq!(
            r.health.radios,
            vec![
                ("wlan0".into(), "AP".into()),
                ("wlan1".into(), "Monitor".into()),
                ("wlan1mon".into(), "Monitor".into()),
                ("wlan2".into(), "Disconnected".into()),
                ("wlan4".into(), "Associated".into()),
                ("wlan5".into(), "Unavailable".into()),
                ("wlan6".into(), "Unavailable".into())
            ]
        );
        assert_eq!(r.health.physical["wlan1"], 7);
        assert_eq!(r.health.physical["wlan1mon"], 7);
        assert_eq!(r.health.physical.len(), 2);
        let hw = &r.health.hardware["wlan1"];
        assert_eq!(hw.frequency_mhz, Some(2462));
        assert_eq!(hw.current_width, Some(20));
        assert_eq!(hw.bands, ["2.4GHz", "5GHz"]);
        assert_eq!(hw.widths, [20, 40, 80]);
        assert_eq!(r.health.interfaces["wlan5"].state, "Disabled");
        assert_eq!(r.health.interfaces["wlan0"].totals, Some((4, 4)));
        assert_eq!(r.health.interfaces["wlan0"].state, "Up");
        assert_eq!(r.health.interfaces["wlan0"].channel, Some(11));
        assert_eq!(r.health.interfaces["wlan0"].bytes, Some((37, 37)));
        assert!(!text.contains("SSID"));
        assert_eq!(r.links[0].adapter, "wlan3");
        assert_eq!(r.links[0].tx, Some(433.3));
        assert_eq!(r.links[0].rx, None);
    }
}
