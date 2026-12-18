use std::{
    collections::VecDeque,
    fmt, fs,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

#[allow(dead_code, unused_imports)]
pub mod legacy;

const COMMAND_SECS: u32 = 28;

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

#[derive(Clone, Debug, PartialEq)]
enum RunError {
    Missing,
    Failed(String),
}

impl RunError {
    fn text(self, program: &str) -> String {
        match self {
            Self::Missing => format!("{program} not installed"),
            Self::Failed(s) => s,
        }
    }
}

impl Output {
    fn success(self, program: &str) -> Result<String, RunError> {
        match self.code {
            Some(0) => Ok(self.stdout),
            Some(124) => Err(RunError::Failed(format!("{program} timed out"))),
            code => Err(RunError::Failed(failure(program, code, &self.stderr))),
        }
    }
}

fn failure(program: &str, code: Option<i32>, stderr: &str) -> String {
    first_line(stderr).map_or_else(
        || match code {
            Some(c) => format!("{program} exited with status {c}"),
            None => format!("{program} was terminated"),
        },
        str::to_owned,
    )
}

fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|l| !l.is_empty())
}

fn command(secs: u32, program: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new("timeout");
    cmd.arg("--kill-after=2")
        .arg(secs.to_string())
        .arg(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    cmd
}

fn finish(program: &str, out: io::Result<std::process::Output>) -> Result<Output, RunError> {
    let out = out.map_err(|e| RunError::Failed(format!("Could not run {program}: {e}")))?;
    let code = out.status.code();
    if code == Some(127) {
        return Err(RunError::Missing);
    }
    Ok(Output {
        code,
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

fn exec(secs: u32, program: &str, args: &[&str]) -> Result<Output, RunError> {
    finish(program, command(secs, program, args).output())
}

fn exec_with_zeros(
    secs: u32,
    program: &str,
    args: &[&str],
    len: usize,
) -> Result<Output, RunError> {
    let mut child = command(secs, program, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| RunError::Failed(format!("Could not run {program}: {e}")))?;
    let stdin = child.stdin.take();
    let writer = thread::spawn(move || {
        let Some(mut stdin) = stdin else { return };
        let chunk = vec![0u8; 1 << 16];
        let mut left = len;
        while left > 0 {
            let n = left.min(chunk.len());
            if stdin.write_all(&chunk[..n]).is_err() {
                return;
            }
            left -= n;
        }
    });
    let out = child.wait_with_output();
    let _ = writer.join();
    finish(program, out)
}

fn run(program: &str, args: &[&str]) -> Result<String, RunError> {
    exec(COMMAND_SECS, program, args)?.success(program)
}

fn valid_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn valid_ifname(name: &str) -> bool {
    (1..16).contains(&name.len())
        && name != "."
        && name != ".."
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|c| c.is_ascii_graphic() && c != b'/' && c != b':')
}

fn split_escaped(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => field.push(chars.next().unwrap_or('\\')),
            ':' => fields.push(std::mem::take(&mut field)),
            c => field.push(c),
        }
    }
    fields.push(field);
    fields
}

fn present(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty() && value != "--").then(|| value.to_owned())
}

fn read_counter(device: &str, key: &str) -> Option<u64> {
    fs::read_to_string(format!("/sys/class/net/{device}/statistics/{key}_bytes"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn counters(device: &str) -> Option<[u64; 2]> {
    if !valid_ifname(device) {
        return None;
    }
    Some([read_counter(device, "rx")?, read_counter(device, "tx")?])
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VpnKind {
    WireGuard,
    Vpn,
}

impl fmt::Display for VpnKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::WireGuard => "WireGuard",
            Self::Vpn => "VPN",
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub uuid: String,
    pub name: String,
    pub kind: VpnKind,
    pub active: bool,
    pub autoconnect: bool,
    pub device: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NmError {
    NotInstalled,
    Unavailable(String),
}

impl NmError {
    pub fn message(&self) -> String {
        match self {
            Self::NotInstalled => "NetworkManager (nmcli) is not installed".into(),
            Self::Unavailable(s) if s.is_empty() => "NetworkManager is unavailable".into(),
            Self::Unavailable(s) => s.clone(),
        }
    }
}

impl From<RunError> for NmError {
    fn from(e: RunError) -> Self {
        match e {
            RunError::Missing => Self::NotInstalled,
            RunError::Failed(s) => Self::Unavailable(s),
        }
    }
}

fn nmcli(args: &[&str]) -> Result<String, NmError> {
    run("nmcli", args).map_err(NmError::from)
}

fn parse_sites(text: &str) -> Vec<Site> {
    let mut sites: Vec<_> = text
        .lines()
        .filter_map(|line| {
            let fields = split_escaped(line);
            let [uuid, kind, autoconnect, active, device, name @ ..] = fields.as_slice() else {
                return None;
            };
            let kind = match kind.as_str() {
                "wireguard" => VpnKind::WireGuard,
                "vpn" => VpnKind::Vpn,
                _ => return None,
            };
            if !valid_uuid(uuid) || name.is_empty() {
                return None;
            }
            Some(Site {
                uuid: uuid.clone(),
                name: name.join(":"),
                kind,
                active: active == "yes",
                autoconnect: autoconnect == "yes",
                device: present(device),
            })
        })
        .collect();
    sites.sort_by_cached_key(|s| s.name.to_lowercase());
    sites
}

pub fn profiles() -> Result<Vec<Site>, NmError> {
    let list = nmcli(&[
        "-w",
        "5",
        "-t",
        "-e",
        "yes",
        "-f",
        "UUID,TYPE,AUTOCONNECT,ACTIVE,DEVICE,NAME",
        "connection",
        "show",
    ])?;
    Ok(parse_sites(&list))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tunnel {
    pub device: Option<String>,
    pub address4: Option<String>,
    pub address6: Option<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
    pub endpoint: Option<String>,
    pub full_tunnel: Option<bool>,
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
}

fn vpn_remote(data: &str) -> Option<String> {
    data.split(", ").find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        if !matches!(key.trim(), "remote" | "gateway" | "IPSec gateway") {
            return None;
        }
        present(value.split(',').next().unwrap_or_default())
    })
}

fn route_dst(route: &str) -> Option<&str> {
    route.split(',').find_map(|part| {
        let (key, value) = part.split_once('=')?;
        (key.trim() == "dst").then(|| value.trim())
    })
}

fn parse_tunnel(text: &str) -> Tunnel {
    let mut t = Tunnel::default();
    let mut ip_iface = None;
    let mut never_default = None;
    let mut holds_default = false;
    let mut routes = Vec::new();
    let mut plugin = false;
    for line in text.lines() {
        let mut fields = split_escaped(line);
        if fields.len() < 2 {
            continue;
        }
        let key = fields.remove(0);
        let value = fields.join(":");
        let value = value.trim();
        match key.split('[').next().unwrap_or_default() {
            "GENERAL.DEVICES" if t.device.is_none() => {
                t.device = value
                    .split(',')
                    .map(str::trim)
                    .find(|d| valid_ifname(d))
                    .map(String::from);
            }
            "GENERAL.IP-IFACE" => ip_iface = present(value).filter(|d| valid_ifname(d)),
            "GENERAL.DEFAULT" | "GENERAL.DEFAULT6" => holds_default |= value == "yes",
            "IP4.ADDRESS" if t.address4.is_none() => t.address4 = present(value),
            "IP6.ADDRESS" if t.address6.is_none() => t.address6 = present(value),
            "IP4.GATEWAY" => t.gateway = present(value).or(t.gateway.take()),
            "IP6.GATEWAY" if t.gateway.is_none() => t.gateway = present(value),
            "IP4.DNS" | "IP6.DNS" => t.dns.extend(present(value)),
            "IP4.ROUTE" | "IP6.ROUTE" => routes.push(value.to_owned()),
            "ipv4.never-default" => never_default = Some(value == "yes"),
            "connection.type" => plugin = value == "vpn",
            "vpn.data" if t.endpoint.is_none() => t.endpoint = vpn_remote(value),
            k if k.starts_with("wireguard") && k.ends_with("endpoint") && t.endpoint.is_none() => {
                t.endpoint = present(value);
            }
            _ => {}
        }
    }
    if ip_iface.is_some() {
        t.device = ip_iface;
    }
    let default_route = routes.iter().filter_map(|r| route_dst(r)).any(|dst| {
        matches!(
            dst,
            "0.0.0.0/0" | "::/0" | "0.0.0.0/1" | "128.0.0.0/1" | "::/1" | "8000::/1"
        )
    });
    t.full_tunnel = if default_route || holds_default {
        Some(true)
    } else if never_default == Some(true) || !routes.is_empty() {
        Some(false)
    } else if plugin {
        never_default.map(|n| !n)
    } else {
        None
    };
    t
}

pub fn tunnel(uuid: &str) -> Option<Tunnel> {
    if !valid_uuid(uuid) {
        return None;
    }
    let text = nmcli(&[
        "-w",
        "5",
        "-t",
        "-e",
        "yes",
        "connection",
        "show",
        "uuid",
        uuid,
    ])
    .ok()?;
    let mut t = parse_tunnel(&text);
    if let Some([rx, tx]) = t.device.as_deref().and_then(counters) {
        t.rx_bytes = Some(rx);
        t.tx_bytes = Some(tx);
    }
    Some(t)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done(String),
    Failed(String),
}

impl Outcome {
    pub fn message(&self) -> &str {
        match self {
            Self::Done(s) | Self::Failed(s) => s,
        }
    }
}

fn find_site(uuid: &str) -> Result<(Site, Vec<Site>), Outcome> {
    if !valid_uuid(uuid) {
        return Err(Outcome::Failed("Invalid profile id".into()));
    }
    let sites = profiles().map_err(|e| Outcome::Failed(e.message()))?;
    let site = sites
        .iter()
        .find(|s| s.uuid == uuid)
        .cloned()
        .ok_or_else(|| Outcome::Failed("Profile not found. Refresh and try again.".into()))?;
    Ok((site, sites))
}

fn is_active(uuid: &str) -> Option<bool> {
    profiles()
        .ok()?
        .iter()
        .find(|s| s.uuid == uuid)
        .map(|s| s.active)
}

fn change(site: &Site, up: bool) -> Result<(), String> {
    let op = if up { "up" } else { "down" };
    nmcli(&["-w", "23", "connection", op, "uuid", &site.uuid])
        .map(drop)
        .map_err(|e| e.message())
}

pub fn connect(uuid: &str) -> Outcome {
    let (site, _) = match find_site(uuid) {
        Ok(found) => found,
        Err(o) => return o,
    };
    if site.active {
        return Outcome::Done(format!("{} is already connected", site.name));
    }
    if let Err(e) = change(&site, true) {
        return Outcome::Failed(e);
    }
    match is_active(uuid) {
        Some(true) => Outcome::Done(format!("Connected to {}", site.name)),
        _ => Outcome::Failed(format!("Could not confirm that {} connected", site.name)),
    }
}

pub fn disconnect(uuid: &str) -> Outcome {
    let (site, _) = match find_site(uuid) {
        Ok(found) => found,
        Err(o) => return o,
    };
    if !site.active {
        return Outcome::Done(format!("{} is already disconnected", site.name));
    }
    if let Err(e) = change(&site, false) {
        return Outcome::Failed(e);
    }
    match is_active(uuid) {
        Some(false) => Outcome::Done(format!("Disconnected {}", site.name)),
        _ => Outcome::Failed(format!("Could not confirm that {} disconnected", site.name)),
    }
}

pub fn switch_to(uuid: &str) -> Outcome {
    let (site, sites) = match find_site(uuid) {
        Ok(found) => found,
        Err(o) => return o,
    };
    let mut down = Vec::new();
    for other in sites.iter().filter(|s| s.active && s.uuid != site.uuid) {
        if let Err(e) = change(other, false) {
            let prefix = if down.is_empty() {
                String::new()
            } else {
                format!("Disconnected {}, but ", down.join(", "))
            };
            return Outcome::Failed(format!("{prefix}could not disconnect {}: {e}", other.name));
        }
        down.push(other.name.as_str());
    }
    if !site.active {
        if let Err(e) = change(&site, true) {
            return Outcome::Failed(if down.is_empty() {
                e
            } else {
                format!(
                    "Disconnected {}, but {} failed: {e}",
                    down.join(", "),
                    site.name
                )
            });
        }
        if is_active(uuid) != Some(true) {
            return Outcome::Failed(format!("Could not confirm that {} connected", site.name));
        }
    }
    Outcome::Done(if down.is_empty() {
        format!("Connected to {}", site.name)
    } else {
        format!(
            "Switched to {} (disconnected {})",
            site.name,
            down.join(", ")
        )
    })
}

pub fn set_autoconnect(uuid: &str, on: bool) -> Outcome {
    let (site, _) = match find_site(uuid) {
        Ok(found) => found,
        Err(o) => return o,
    };
    let value = if on { "yes" } else { "no" };
    match nmcli(&[
        "-w",
        "10",
        "connection",
        "modify",
        "uuid",
        &site.uuid,
        "connection.autoconnect",
        value,
    ]) {
        Ok(_) => Outcome::Done(format!(
            "Autoconnect {} for {}",
            if on { "on" } else { "off" },
            site.name
        )),
        Err(e) => Outcome::Failed(e.message()),
    }
}

pub fn import_wireguard(path: &Path) -> Outcome {
    let Ok(path) = path.canonicalize() else {
        return Outcome::Failed("File not found".into());
    };
    if !path.is_file() {
        return Outcome::Failed("Choose a WireGuard .conf file".into());
    }
    let Some(file) = path.to_str() else {
        return Outcome::Failed("File path is not valid UTF-8".into());
    };
    match nmcli(&[
        "-w",
        "10",
        "connection",
        "import",
        "type",
        "wireguard",
        "file",
        file,
    ]) {
        Ok(out) => Outcome::Done(
            first_line(&out)
                .unwrap_or("WireGuard profile imported")
                .to_owned(),
        ),
        Err(e) => Outcome::Failed(e.message()),
    }
}

pub struct Job<T>(Option<Receiver<T>>);

impl<T> Default for Job<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Send + 'static> Job<T> {
    pub fn busy(&self) -> bool {
        self.0.is_some()
    }

    pub fn start(&mut self, f: impl FnOnce() -> T + Send + 'static) -> bool {
        if self.busy() {
            return false;
        }
        let (tx, rx) = mpsc::channel();
        self.0 = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(f());
        });
        true
    }

    pub fn poll(&mut self) -> Option<T> {
        let value = self.0.as_ref()?.try_recv();
        if matches!(value, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        self.0 = None;
        value.ok()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum LinkKind {
    Wifi,
    Ethernet,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wifi {
    pub ssid: String,
    pub bssid: String,
    pub freq_mhz: Option<u32>,
    pub channel: Option<u32>,
    pub band: Option<&'static str>,
    pub rate_mbps: Option<u32>,
    pub signal_pct: Option<u8>,
    pub dbm: Option<i32>,
    pub security: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub device: String,
    pub kind: LinkKind,
    pub address4: Option<String>,
    pub address6: Option<String>,
    pub gateway4: Option<IpAddr>,
    pub gateway6: Option<IpAddr>,
    pub speed_mbps: Option<u32>,
    pub wifi: Option<Wifi>,
}

#[derive(Clone, Debug, PartialEq)]
struct Route {
    device: String,
    gateway: Option<IpAddr>,
    src: Option<IpAddr>,
}

fn parse_route_get(text: &str) -> Option<Route> {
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
    if !valid_ifname(device) || device == "lo" {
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

fn parse_proc_route(text: &str) -> Option<Route> {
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
struct Addr {
    cidr: String,
    ip: IpAddr,
    global: bool,
}

fn parse_addrs(text: &str) -> Vec<Addr> {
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

fn pick_addr(addrs: &[Addr], v6: bool, src: Option<IpAddr>) -> Option<String> {
    let family = || addrs.iter().filter(move |a| a.ip.is_ipv6() == v6);
    family()
        .find(|a| Some(a.ip) == src)
        .or_else(|| family().find(|a| a.global))
        .or_else(|| family().next().filter(|_| !v6))
        .map(|a| a.cidr.clone())
}

fn proc_wireless(text: &str, device: &str) -> (bool, Option<i32>) {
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

fn link_kind(wireless: bool, arphrd: Option<u32>) -> LinkKind {
    if wireless {
        LinkKind::Wifi
    } else if arphrd == Some(1) {
        LinkKind::Ethernet
    } else {
        LinkKind::Other
    }
}

fn band(freq: u32) -> Option<&'static str> {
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

fn parse_wifi(text: &str) -> Option<Wifi> {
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

fn sys(device: &str, key: &str) -> Option<String> {
    fs::read_to_string(format!("/sys/class/net/{device}/{key}"))
        .ok()
        .map(|s| s.trim().to_owned())
}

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
    let v6 = v6.filter(|r| r.device == device);
    let addrs = run("ip", &["-o", "addr", "show", "dev", &device])
        .map(|text| parse_addrs(&text))
        .unwrap_or_default();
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
        address6: pick_addr(&addrs, true, v6.as_ref().and_then(|r| r.src)),
        gateway4: v4.as_ref().and_then(|r| r.gateway),
        gateway6: v6.and_then(|r| r.gateway),
        device,
        kind,
        speed_mbps,
        wifi,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub at: Instant,
    pub down_mbps: f32,
    pub up_mbps: f32,
    pub gap_before: bool,
}

#[derive(Default)]
pub struct Traffic {
    device: String,
    prev: Option<(Instant, [u64; 2])>,
    series: VecDeque<Sample>,
    gap: bool,
}

const WINDOW: Duration = Duration::from_secs(60);
const MIN_SPACING: Duration = Duration::from_secs(1);
const MAX_SPACING: Duration = Duration::from_secs(3);

impl Traffic {
    pub fn sample(&mut self, device: &str) {
        self.push(Instant::now(), device, counters(device));
    }

    pub fn push(&mut self, now: Instant, device: &str, counters: Option<[u64; 2]>) {
        if device != self.device {
            *self = Self {
                device: device.to_owned(),
                ..Self::default()
            };
        }
        self.prune(now);
        let Some(current) = counters.filter(|_| !device.is_empty()) else {
            self.prev = None;
            self.gap = !self.series.is_empty();
            return;
        };
        let Some((then, prior)) = self.prev else {
            self.prev = Some((now, current));
            return;
        };
        let elapsed = now.saturating_duration_since(then);
        if elapsed < MIN_SPACING {
            return;
        }
        self.prev = Some((now, current));
        if current[0] < prior[0] || current[1] < prior[1] || elapsed > MAX_SPACING {
            self.gap = !self.series.is_empty();
            return;
        }
        let secs = elapsed.as_secs_f64();
        let rate = |i: usize| ((current[i] - prior[i]) as f64 * 8. / secs / 1e6) as f32;
        self.series.push_back(Sample {
            at: now,
            down_mbps: rate(0),
            up_mbps: rate(1),
            gap_before: std::mem::take(&mut self.gap),
        });
    }

    fn prune(&mut self, now: Instant) {
        while self
            .series
            .front()
            .is_some_and(|s| now.saturating_duration_since(s.at) > WINDOW)
        {
            self.series.pop_front();
        }
        if let Some(first) = self.series.front_mut() {
            first.gap_before = false;
        }
    }

    pub fn series(&self) -> &VecDeque<Sample> {
        &self.series
    }

    pub fn latest(&self) -> Option<&Sample> {
        self.series.back()
    }
}

pub fn nice_ceiling(v: f32) -> f32 {
    if v.is_nan() || v <= 1.0 {
        return 1.0;
    }
    let v = f64::from(v);
    let scale = 10f64.powi(v.log10().floor() as i32);
    let m = v / scale;
    let step = [1., 2., 5.]
        .into_iter()
        .find(|s| m <= s * (1. + 1e-6))
        .unwrap_or(10.);
    (step * scale) as f32
}

pub fn format_rate(mbps: f32) -> String {
    let mbps = if mbps.is_finite() { mbps.max(0.) } else { 0. };
    let kbps = (mbps * 1000.).round();
    if kbps < 1000. {
        format!("{kbps:.0} kbps")
    } else if (mbps * 10.).round() < 10_000. {
        format!("{mbps:.1} Mbps")
    } else {
        format!("{:.2} Gbps", mbps / 1000.)
    }
}

pub fn format_ago(d: Duration) -> String {
    let s = d.as_secs();
    if s < 5 {
        "just now".into()
    } else if s < 60 {
        format!("{s}s ago")
    } else if s < 3600 {
        format!("{}m ago", s / 60)
    } else {
        format!("{}h ago", s / 3600)
    }
}

pub fn format_pct(v: f32) -> String {
    let tenths = (v.max(0.) * 10.).round() as u64;
    if tenths.is_multiple_of(10) {
        format!("{}%", tenths / 10)
    } else {
        format!("{}.{}%", tenths / 10, tenths % 10)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Probe<T> {
    Ok(T),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ping {
    pub avg_ms: f32,
    pub loss_pct: f32,
}

#[derive(Clone, Debug)]
pub struct Checks {
    pub gateway: Probe<Ping>,
    pub dns_ms: Probe<f32>,
    pub internet_ms: Probe<f32>,
    pub public_ip: Option<Probe<String>>,
    pub at: Instant,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Online,
    Degraded(String),
    Offline(String),
}

fn parse_ping(stdout: &str, stderr: &str) -> Probe<Ping> {
    let Some(summary) = stdout.lines().find(|l| l.contains("transmitted")) else {
        return Probe::Failed(first_line(stderr).unwrap_or("Ping unavailable").to_owned());
    };
    let mut sent = None;
    let mut received = None;
    let mut loss = None;
    for part in summary.split(',').map(str::trim) {
        let number = part.split_whitespace().next();
        if part.ends_with("transmitted") {
            sent = number.and_then(|n| n.parse::<u32>().ok());
        } else if part.contains("received") {
            received = number.and_then(|n| n.parse::<u32>().ok());
        } else if part.contains("packet loss") {
            loss = number.and_then(|n| n.trim_end_matches('%').parse::<f32>().ok());
        }
    }
    let loss = loss.or_else(|| {
        let (sent, received) = (sent?, received?);
        (sent > 0).then(|| (sent - received.min(sent)) as f32 * 100. / sent as f32)
    });
    let Some(loss) = loss.map(|l| (l * 10.).round() / 10.) else {
        return Probe::Failed(
            first_line(stderr)
                .unwrap_or("Unrecognised ping output")
                .to_owned(),
        );
    };
    if received == Some(0) || loss >= 100. {
        return Probe::Failed("No reply".into());
    }
    let avg = stdout
        .lines()
        .find(|l| l.contains("min/avg/max"))
        .and_then(|l| {
            l.split_once('=')?
                .1
                .trim()
                .split('/')
                .nth(1)?
                .parse::<f32>()
                .ok()
        });
    match avg {
        Some(avg_ms) => Probe::Ok(Ping {
            avg_ms,
            loss_pct: loss,
        }),
        None => Probe::Failed("No round-trip time reported".into()),
    }
}

fn ping_gateway(link: &Link) -> Probe<Ping> {
    let target = match (link.gateway4, link.gateway6) {
        (Some(gw), _) => gw.to_string(),
        (None, Some(IpAddr::V6(gw))) if gw.is_unicast_link_local() => {
            if !valid_ifname(&link.device) {
                return Probe::Failed("No gateway".into());
            }
            format!("{gw}%{}", link.device)
        }
        (None, Some(gw)) => gw.to_string(),
        (None, None) => return Probe::Failed("No gateway".into()),
    };
    match exec(10, "ping", &["-n", "-c", "4", "-w", "6", &target]) {
        Ok(out) => parse_ping(&out.stdout, &out.stderr),
        Err(e) => Probe::Failed(e.text("ping")),
    }
}

fn resolver() -> Probe<f32> {
    let start = Instant::now();
    match exec(10, "getent", &["ahostsv4", "example.com"]) {
        Ok(out) if out.code == Some(0) && !out.stdout.trim().is_empty() => {
            Probe::Ok(start.elapsed().as_secs_f32() * 1000.)
        }
        Ok(out) => Probe::Failed(
            first_line(&out.stderr)
                .unwrap_or(match out.code {
                    Some(2) => "No answer for example.com",
                    Some(124) => "Lookup timed out",
                    _ => "Lookup failed",
                })
                .to_owned(),
        ),
        Err(e) => Probe::Failed(e.text("getent")),
    }
}

fn io_message(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::TimedOut => "Connection timed out".into(),
        io::ErrorKind::ConnectionRefused => "Connection refused".into(),
        io::ErrorKind::NetworkUnreachable => "Network unreachable".into(),
        io::ErrorKind::HostUnreachable => "Host unreachable".into(),
        _ => {
            let text = e.to_string();
            text.split(" (os error")
                .next()
                .unwrap_or_default()
                .to_owned()
        }
    }
}

fn internet() -> Probe<f32> {
    let mut last = String::from("No connection");
    for ip in [[1, 1, 1, 1], [8, 8, 8, 8]] {
        let start = Instant::now();
        match TcpStream::connect_timeout(&SocketAddr::from((ip, 443)), Duration::from_secs(3)) {
            Ok(_) => return Probe::Ok(start.elapsed().as_secs_f32() * 1000.),
            Err(e) => last = io_message(&e),
        }
    }
    Probe::Failed(last)
}

fn parse_public_ip(text: &str) -> Probe<String> {
    text.trim().parse::<IpAddr>().map_or_else(
        |_| Probe::Failed("Unexpected response from api.ipify.org".into()),
        |ip| Probe::Ok(ip.to_string()),
    )
}

fn public_ip() -> Probe<String> {
    match exec(
        10,
        "curl",
        &["-fsS", "--max-time", "5", "https://api.ipify.org"],
    )
    .and_then(|out| out.success("curl"))
    {
        Ok(text) => parse_public_ip(&text),
        Err(e) => Probe::Failed(e.text("curl")),
    }
}

fn joined<T>(handle: thread::ScopedJoinHandle<'_, Probe<T>>) -> Probe<T> {
    handle
        .join()
        .unwrap_or_else(|_| Probe::Failed("Check stopped unexpectedly".into()))
}

pub fn checks(link: &Link, public_ip: bool) -> Checks {
    thread::scope(|s| {
        let gateway = s.spawn(|| ping_gateway(link));
        let dns = s.spawn(resolver);
        let net = s.spawn(internet);
        let ip = public_ip.then(|| s.spawn(self::public_ip));
        Checks {
            gateway: joined(gateway),
            dns_ms: joined(dns),
            internet_ms: joined(net),
            public_ip: ip.map(joined),
            at: Instant::now(),
        }
    })
}

pub fn verdict(link: &Link, c: &Checks) -> Verdict {
    if link.device.is_empty() {
        return Verdict::Offline("No network connection".into());
    }
    let name = link
        .wifi
        .as_ref()
        .map(|w| w.ssid.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&link.device);
    let internet_ms = match c.internet_ms {
        Probe::Ok(ms) => ms,
        Probe::Failed(_) => {
            return Verdict::Offline(format!("Connected to {name} but no internet"));
        }
    };
    if let Probe::Ok(p) = c.gateway {
        if p.loss_pct >= 20. {
            return Verdict::Degraded(format!(
                "{} packet loss to the router",
                format_pct(p.loss_pct)
            ));
        }
        if p.avg_ms > 100. {
            return Verdict::Degraded(format!("Slow router response ({:.0} ms)", p.avg_ms));
        }
    }
    if let Probe::Failed(e) = &c.dns_ms {
        return Verdict::Degraded(format!("Name lookups failing: {e}"));
    }
    if internet_ms > 300. {
        return Verdict::Degraded(format!("Slow internet response ({internet_ms:.0} ms)"));
    }
    Verdict::Online
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speed {
    pub down_mbps: f32,
    pub up_mbps: f32,
    pub latency_ms: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpeedPhase {
    Latency,
    Download,
    Upload,
}

const SPEED_HOST: &str = "https://speed.cloudflare.com";

fn curl_output(out: Result<Output, RunError>, allow_timeout: bool) -> Result<String, String> {
    let out = out.map_err(|e| e.text("curl"))?;
    let partial = allow_timeout && out.code == Some(28) && !out.stdout.trim().is_empty();
    if out.code == Some(0) || partial {
        Ok(out.stdout)
    } else if out.code == Some(124) {
        Err("Speed test timed out".into())
    } else {
        Err(failure("curl", out.code, &out.stderr))
    }
}

fn parse_floats(text: &str) -> Vec<f64> {
    text.split_whitespace()
        .filter_map(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .collect()
}

fn latency_sample(text: &str) -> Option<f64> {
    match parse_floats(text).as_slice() {
        [start, pre] if start >= pre => Some((start - pre) * 1000.),
        _ => None,
    }
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(values[n / 2]),
        _ => Some((values[n / 2 - 1] + values[n / 2]) / 2.),
    }
}

fn throughput(text: &str, what: &str) -> Result<f32, String> {
    parse_floats(text)
        .first()
        .filter(|v| **v > 0.)
        .map(|v| (v * 8. / 1e6) as f32)
        .ok_or_else(|| format!("{what} test received no data"))
}

pub fn speed_test(progress: impl Fn(SpeedPhase) + Send) -> Result<Speed, String> {
    progress(SpeedPhase::Latency);
    let ping_url = format!("{SPEED_HOST}/__down?bytes=0");
    let mut rtts = Vec::new();
    for _ in 0..5 {
        let text = curl_output(
            exec(
                15,
                "curl",
                &[
                    "-o",
                    "/dev/null",
                    "-sS",
                    "--max-time",
                    "10",
                    "-w",
                    "%{time_starttransfer} %{time_pretransfer}",
                    &ping_url,
                ],
            ),
            false,
        )?;
        rtts.extend(latency_sample(&text));
    }
    let latency_ms = median(rtts).ok_or("Latency test returned no timings")? as f32;
    progress(SpeedPhase::Download);
    let text = curl_output(
        exec(
            20,
            "curl",
            &[
                "-o",
                "/dev/null",
                "-sS",
                "--max-time",
                "15",
                "-w",
                "%{speed_download}",
                &format!("{SPEED_HOST}/__down?bytes=50000000"),
            ],
        ),
        true,
    )?;
    let down_mbps = throughput(&text, "Download")?;
    progress(SpeedPhase::Upload);
    let text = curl_output(
        exec_with_zeros(
            20,
            "curl",
            &[
                "-o",
                "/dev/null",
                "-sS",
                "--max-time",
                "15",
                "-w",
                "%{speed_upload}",
                "--data-binary",
                "@-",
                &format!("{SPEED_HOST}/__up"),
            ],
            20_000_000,
        ),
        true,
    )?;
    let up_mbps = throughput(&text, "Upload")?;
    Ok(Speed {
        down_mbps,
        up_mbps,
        latency_ms,
    })
}

#[cfg(test)]
mod tests;
