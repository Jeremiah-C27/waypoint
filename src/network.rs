pub mod destination;
pub mod intersite;
pub mod ipmi;
pub mod lldp;
pub mod pineapple;
pub mod snmp;
pub mod tailscale;
pub mod teaming;
pub mod teleport;
pub mod vpn;
#[cfg(windows)]
pub mod windows;
#[cfg(any(windows, test))]
pub mod windows_teaming;
#[cfg(any(windows, test))]
pub(crate) mod windows_wifi;
#[cfg(windows)]
pub(crate) use windows::counters;
#[cfg(windows)]
pub use windows::link;
#[cfg(windows)]
use windows::{ping_gateway, resolver};

#[cfg(any(not(windows), test))]
mod linux;
#[cfg(not(windows))]
pub use linux::link;
#[cfg(any(not(windows), test))]
use linux::parse_path;
#[cfg(test)]
use linux::{
    band, link_kind, parse_addrs, parse_proc_route, parse_route_get, parse_wifi, pick_addr,
    proc_wireless,
};

#[cfg(test)]
mod tests;

use std::{
    collections::VecDeque,
    fmt,
    io::{self, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

pub fn vlan_id(input: &str) -> Option<u16> {
    let id = input.trim();
    if !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    id.parse().ok().filter(|n| (1..=4094).contains(n))
}

const COMMAND_SECS: u32 = 28;
const NULL_OUTPUT: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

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

#[cfg(not(windows))]
fn command(secs: u32, program: &str, args: &[&str]) -> Result<Command, RunError> {
    let mut cmd = Command::new("timeout");
    cmd.arg("--kill-after=2")
        .arg(secs.to_string())
        .arg(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    Ok(cmd)
}

#[cfg(windows)]
fn command(_: u32, program: &str, args: &[&str]) -> Result<Command, RunError> {
    use std::os::windows::process::CommandExt;
    let exe = crate::system::executable(program).ok_or(RunError::Missing)?;
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .creation_flags(0x08000000)
        .stdin(Stdio::null());
    Ok(cmd)
}

fn finish(program: &str, out: io::Result<std::process::Output>) -> Result<Output, RunError> {
    // Match the status that the Linux timeout wrapper returns. Clients need to
    // distinguish a deadline from a missing service or a rejected operation.
    if matches!(&out, Err(e) if e.kind() == io::ErrorKind::TimedOut) {
        return Ok(Output {
            code: Some(124),
            stdout: String::new(),
            stderr: String::new(),
        });
    }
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
    let mut cmd = command(secs, program, args)?;
    #[cfg(not(windows))]
    let output = cmd.output();
    #[cfg(windows)]
    let output = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|child| windows::output(child, secs));
    finish(program, output)
}

// Helpers receive a single data document on stdin. No target, adapter or
// site name is interpolated into executable code or the process command line.
#[cfg(windows)]
fn desktop_helper(
    script: &'static str,
    input: &impl serde::Serialize,
    secs: u32,
) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(input)?;
    #[cfg(windows)]
    let mut cmd = command(
        secs,
        "powershell",
        &[
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-OutputFormat",
            "Text",
            "-Command",
            script,
        ],
    );
    #[cfg(not(windows))]
    let mut cmd = command(secs, "/usr/bin/python3", &["-I", "-c", script]);
    let mut child = cmd
        .as_mut()
        .map_err(|_| io::Error::other("Desktop helper unavailable"))?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut writer = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("No input pipe"))?;
    let send = thread::spawn(move || writer.write_all(&bytes));
    #[cfg(windows)]
    let result = windows::output(child, secs);
    #[cfg(not(windows))]
    let result = child.wait_with_output();
    let _ = send.join();
    let output = result?;
    if !output.status.success() || output.stdout.len() > 2_000_000 {
        return Err(io::Error::other("No desktop helper response"));
    }
    Ok(output.stdout)
}

fn exec_with_zeros(
    secs: u32,
    program: &str,
    args: &[&str],
    len: usize,
) -> Result<Output, RunError> {
    let mut child = command(secs, program, args)?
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
    #[cfg(not(windows))]
    let out = child.wait_with_output();
    #[cfg(windows)]
    let out = windows::output(child, secs);
    let _ = writer.join();
    finish(program, out)
}

fn run(program: &str, args: &[&str]) -> Result<String, RunError> {
    exec(COMMAND_SECS, program, args)?.success(program)
}

mod updates;
pub use updates::release_feed;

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

fn unicast(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    !ip.is_unspecified() && !ip.is_multicast() && !matches!(ip, IpAddr::V4(v) if v.is_broadcast())
}

// Run the OS resolver off the calling worker and cap how long a foreground
// action waits for the system DNS service.
fn lookup(host: &str) -> Result<Vec<IpAddr>, destination::Issue> {
    use destination::Issue;
    use std::net::ToSocketAddrs;
    let (tx, rx) = mpsc::channel();
    let name = host.to_owned();
    thread::spawn(move || {
        let result = (name.as_str(), 0).to_socket_addrs().map(|addrs| {
            addrs
                .map(|a| a.ip().to_canonical())
                .filter(|ip| unicast(*ip))
                .collect()
        });
        let _ = tx.send(result);
    });
    rx.recv_timeout(Duration::from_secs(6))
        .map_err(|_| Issue::DnsTimeout)?
        .map_err(|_| Issue::Dns)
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

#[cfg(not(windows))]
fn read_counter(device: &str, key: &str) -> Option<u64> {
    std::fs::read_to_string(format!("/sys/class/net/{device}/statistics/{key}_bytes"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[cfg(not(windows))]
pub(crate) fn counters(device: &str) -> Option<[u64; 2]> {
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
    if cfg!(windows) {
        return Ok(Vec::new());
    }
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Routes {
    #[default]
    Unknown,
    Specific,
    Default,
    BothHalves,
}

impl Routes {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Specific => "Specific routes",
            Self::Default => "Default route present",
            Self::BothHalves => "Two complementary /1 routes",
        }
    }
}

#[derive(Default)]
struct RouteEvidence {
    default: bool,
    lower: bool,
    upper: bool,
    specific: bool,
}

impl RouteEvidence {
    fn record(&mut self, route: &str, v6: bool) {
        let Some((dst, prefix)) = route_dst(route).and_then(|dst| dst.split_once('/')) else {
            return;
        };
        let (Ok(ip), Ok(bits)) = (dst.parse::<IpAddr>(), prefix.parse::<u8>()) else {
            return;
        };
        if v6 != ip.is_ipv6() || bits > if v6 { 128 } else { 32 } {
            return;
        }
        if bits == 0 && ip.is_unspecified() {
            self.default = true;
        } else if bits == 1 && ip.is_unspecified() {
            self.lower = true;
        } else if bits == 1
            && match ip {
                IpAddr::V4(v) => u32::from(v) == 1 << 31,
                IpAddr::V6(v) => u128::from(v) == 1 << 127,
            }
        {
            self.upper = true;
        } else {
            self.specific = true;
        }
    }

    fn routes(self) -> Routes {
        if self.default {
            Routes::Default
        } else if self.lower && self.upper {
            Routes::BothHalves
        } else if self.lower || self.upper || self.specific {
            Routes::Specific
        } else {
            Routes::Unknown
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tunnel {
    pub device: Option<String>,
    pub address4: Option<String>,
    pub address6: Option<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
    pub endpoint: Option<String>,
    pub routes4: Routes,
    pub routes6: Routes,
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
    let mut v4 = RouteEvidence::default();
    let mut v6 = RouteEvidence::default();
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
            "GENERAL.DEFAULT" => v4.default |= value == "yes",
            "GENERAL.DEFAULT6" => v6.default |= value == "yes",
            "IP4.ADDRESS" if t.address4.is_none() => t.address4 = present(value),
            "IP6.ADDRESS" if t.address6.is_none() => t.address6 = present(value),
            "IP4.GATEWAY" => t.gateway = present(value).or(t.gateway.take()),
            "IP6.GATEWAY" if t.gateway.is_none() => t.gateway = present(value),
            "IP4.DNS" | "IP6.DNS" => t.dns.extend(present(value)),
            "IP4.ROUTE" => v4.record(value, false),
            "IP6.ROUTE" => v6.record(value, true),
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
    t.routes4 = v4.routes();
    t.routes6 = v6.routes();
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

fn find_site(uuid: &str) -> Result<Site, Outcome> {
    if !valid_uuid(uuid) {
        return Err(Outcome::Failed("Invalid profile id".into()));
    }
    profiles()
        .map_err(|e| Outcome::Failed(e.message()))?
        .into_iter()
        .find(|s| s.uuid == uuid)
        .ok_or_else(|| Outcome::Failed("Profile not found. Refresh and try again.".into()))
}

fn change(site: &Site, up: bool) -> Result<(), String> {
    let op = if up { "up" } else { "down" };
    nmcli(&["-w", "23", "connection", op, "uuid", &site.uuid])
        .map(drop)
        .map_err(|e| e.message())
}

pub fn set_autoconnect(uuid: &str, on: bool) -> Outcome {
    let site = match find_site(uuid) {
        Ok(found) => found,
        Err(o) => return o,
    };
    if site.kind == VpnKind::Vpn {
        return Outcome::Failed(
            "Configure VPN activation on the base connection in NetworkManager.".into(),
        );
    }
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
        self.start_with_wake(f, || {})
    }

    pub fn start_with_wake(
        &mut self,
        f: impl FnOnce() -> T + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
    ) -> bool {
        if self.busy() {
            return false;
        }
        let (tx, rx) = mpsc::channel();
        self.0 = Some(rx);
        thread::spawn(move || {
            if tx.send(f()).is_ok() {
                wake();
            }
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
    #[cfg(windows)]
    pub interface_index: u32,
    pub kind: LinkKind,
    pub address4: Option<String>,
    pub address6: Option<String>,
    pub gateway4: Option<IpAddr>,
    pub has_ipv4: bool,
    pub route6: Option<Route>,
    pub speed_mbps: Option<u32>,
    pub wifi: Option<Wifi>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub device: String,
    pub gateway: Option<IpAddr>,
    pub src: Option<IpAddr>,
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
    rate: crate::config::SampleRate,
    retention: crate::config::History,
    device: String,
    prev: Option<(Instant, [u64; 2])>,
    series: VecDeque<Sample>,
    gap: bool,
}

impl Traffic {
    pub fn dashboard() -> Self {
        Self {
            retention: crate::config::History::Long,
            ..Self::default()
        }
    }

    pub fn window(&self, now: Instant, range: crate::config::History) -> Vec<Sample> {
        let span = Duration::from_secs(range.seconds());
        let start = self
            .series
            .partition_point(|s| now.saturating_duration_since(s.at) > span);
        self.series.range(start..).copied().collect()
    }

    pub fn set_rate(&mut self, rate: crate::config::SampleRate) {
        if self.rate != rate {
            self.prev = None;
            self.gap = !self.series.is_empty();
            self.rate = rate;
        }
    }

    pub fn push(&mut self, now: Instant, device: &str, counters: Option<[u64; 2]>) {
        if device != self.device {
            *self = Self {
                rate: self.rate,
                retention: self.retention,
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
        let step = self.rate.interval();
        if elapsed < step {
            return;
        }
        self.prev = Some((now, current));
        if current[0] < prior[0] || current[1] < prior[1] || elapsed > step * 3 {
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
        while self.series.front().is_some_and(|s| {
            now.saturating_duration_since(s.at) > Duration::from_secs(self.retention.seconds())
        }) {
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
        self.series.back().filter(|_| !self.gap)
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
    pub jitter_ms: Option<f32>,
    pub avg_ms: Option<f32>,
    pub loss_pct: f32,
}

impl Ping {
    pub const NO_REPLIES: Self = Self {
        avg_ms: None,
        jitter_ms: None,
        loss_pct: 100.,
    };

    // Many routers ignore ICMP entirely, even on healthy connections.
    pub fn significant_partial_loss(&self) -> bool {
        (20.0..100.).contains(&self.loss_pct)
    }
}

#[derive(Clone, Debug)]
pub struct Checks {
    pub gateway: Probe<Ping>,
    pub dns_ms: Probe<f32>,
    pub internet_ms: Probe<f32>,
    pub internet_target: Option<SocketAddr>,
    pub public_ip: Option<Probe<String>>,
    pub at: Instant,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Online,
    Degraded(String),
    Offline(String),
}

// Mean absolute difference between successive reply times within one check.
fn reply_jitter(replies: &[f32]) -> Option<f32> {
    if replies.len() < 2 || replies.iter().any(|ms| !ms.is_finite() || *ms < 0.) {
        return None;
    }
    Some(replies.windows(2).map(|p| (p[1] - p[0]).abs()).sum::<f32>() / (replies.len() - 1) as f32)
}

#[cfg(any(test, not(windows)))]
fn parse_ping(stdout: &str, stderr: &str) -> Probe<Ping> {
    // Some ping implementations count attempts the kernel rejected as sent.
    // A summary's "+N errors" alone can also mean an ICMP unreachable reply.
    for line in stderr.lines().chain(stdout.lines()).map(str::trim) {
        let detail = line
            .strip_prefix("ping:")
            .or_else(|| line.strip_prefix("ping6:"))
            .unwrap_or(line)
            .trim_start();
        if ["sendmsg", "sendto", "socket:", "connect:", "local error:"]
            .into_iter()
            .any(|prefix| detail.starts_with(prefix))
        {
            return Probe::Failed(line.to_owned());
        }
    }
    let Some(summary) = stdout.lines().find(|l| l.contains("transmitted")) else {
        return Probe::Failed(first_line(stderr).unwrap_or("Ping unavailable").to_owned());
    };
    let mut sent = None;
    let mut received = None;
    for part in summary.split(',').map(str::trim) {
        let number = part.split_whitespace().next();
        if part.ends_with("transmitted") {
            sent = number.and_then(|n| n.parse::<u32>().ok());
        } else if part.contains("received") {
            received = number.and_then(|n| n.parse::<u32>().ok());
        }
    }
    let Some((sent, received)) = sent.zip(received).filter(|&(s, r)| s > 0 && r <= s) else {
        return Probe::Failed(
            first_line(stderr)
                .unwrap_or("Unrecognised ping output")
                .to_owned(),
        );
    };
    if received == 0 {
        return Probe::Ok(Ping::NO_REPLIES);
    }
    let avg_ms = stdout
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
                .filter(|ms| ms.is_finite() && *ms >= 0.)
        });
    let replies = stdout
        .lines()
        .filter_map(|line| {
            let token = line
                .split_ascii_whitespace()
                .find_map(|part| part.strip_prefix("time="))?;
            token.parse::<f32>().ok()
        })
        .take(4)
        .collect::<Vec<_>>();
    Probe::Ok(Ping {
        jitter_ms: reply_jitter(&replies),
        avg_ms,
        loss_pct: ((sent - received) as f32 * 1000. / sent as f32).round() / 10.,
    })
}

#[cfg(any(test, windows))]
fn parse_windows_ping(stdout: &str) -> Probe<Ping> {
    // Extract individual times instead of the localized summary. A reply
    // carries one duration. The min/avg/max summary carries three.
    let mut replies = Vec::new();
    for line in stdout.lines().map(str::trim) {
        // ping.exe prints a packet summary even when transmission failed.
        // The diagnostic following the PING prefix can be localized.
        if line
            .split_once(':')
            .is_some_and(|(prefix, _)| prefix.trim().eq_ignore_ascii_case("PING"))
            || line.eq_ignore_ascii_case("General failure.")
        {
            return Probe::Failed(line.to_owned());
        }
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
        // Only a completed summary reporting four sent, zero received and
        // four lost confirms total loss after excluding local failures.
        let lost_all = stdout.lines().any(|line| {
            line.split('=')
                .skip(1)
                .map(|field| {
                    field
                        .trim_start()
                        .split(|c: char| !c.is_ascii_digit())
                        .next()
                })
                .eq([Some("4"), Some("0"), Some("4")])
        });
        return if lost_all {
            Probe::Ok(Ping::NO_REPLIES)
        } else {
            Probe::Failed("Ping unavailable".into())
        };
    }
    if replies.len() > 4 {
        return Probe::Failed("Unrecognized ping result".into());
    }
    Probe::Ok(Ping {
        jitter_ms: reply_jitter(&replies),
        avg_ms: Some(replies.iter().sum::<f32>() / replies.len() as f32),
        loss_pct: (4 - replies.len()) as f32 * 25.,
    })
}

impl Link {
    pub fn gateway_target(&self) -> Option<String> {
        if let Some(gw) = self.gateway4 {
            return Some(gw.to_string());
        }
        let route = self.route6.as_ref()?;
        match route.gateway? {
            IpAddr::V6(gw) if gw.is_unicast_link_local() => {
                valid_ifname(&route.device).then(|| format!("{gw}%{}", route.device))
            }
            gw => Some(gw.to_string()),
        }
    }
}

#[cfg(not(windows))]
fn ping_gateway(link: &Link) -> Probe<Ping> {
    let Some(target) = link.gateway_target() else {
        return Probe::Failed("No gateway".into());
    };
    match exec(10, "ping", &["-n", "-c", "4", "-w", "6", &target]) {
        Ok(out) => parse_ping(&out.stdout, &out.stderr),
        Err(e) => Probe::Failed(e.text("ping")),
    }
}

#[cfg(not(windows))]
fn resolver() -> Probe<f32> {
    let start = Instant::now();
    match exec(10, "getent", &["ahosts", "example.com"]) {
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

fn internet_with(
    link: &Link,
    mut connect: impl FnMut(SocketAddr) -> Result<f32, String>,
) -> (Probe<f32>, Option<SocketAddr>) {
    let mut last = String::from("No network route");
    let v6 = std::net::Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111);
    for target in [
        link.has_ipv4
            .then_some(SocketAddr::from(([1, 1, 1, 1], 443))),
        link.route6.as_ref().map(|_| SocketAddr::from((v6, 443))),
        link.has_ipv4
            .then_some(SocketAddr::from(([8, 8, 8, 8], 443))),
    ]
    .into_iter()
    .flatten()
    {
        match connect(target) {
            Ok(ms) => return (Probe::Ok(ms), Some(target)),
            Err(e) => last = e,
        }
    }
    (Probe::Failed(last), None)
}

fn internet(link: &Link) -> (Probe<f32>, Option<SocketAddr>) {
    internet_with(link, |target| {
        let start = Instant::now();
        TcpStream::connect_timeout(&target, Duration::from_secs(3))
            .map(|_| start.elapsed().as_secs_f32() * 1000.)
            .map_err(|e| io_message(&e))
    })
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
        &["-q", "-fsS", "--max-time", "5", "https://api.ipify.org"],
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
        let net = s.spawn(|| internet(link));
        let ip = public_ip.then(|| s.spawn(self::public_ip));
        let (internet_ms, internet_target) = net
            .join()
            .unwrap_or_else(|_| (Probe::Failed("Check stopped unexpectedly".into()), None));
        Checks {
            gateway: joined(gateway),
            dns_ms: joined(dns),
            internet_ms,
            internet_target,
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
        if p.significant_partial_loss() {
            return Verdict::Degraded(format!(
                "{} packet loss to the router",
                format_pct(p.loss_pct)
            ));
        }
        if let Some(ms) = p.avg_ms.filter(|&ms| ms > 100.) {
            return Verdict::Degraded(format!("Slow router response ({ms:.0} ms)"));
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
        let (status, measurement) = out
            .stdout
            .trim()
            .split_once(' ')
            .ok_or("Speed test returned no HTTP status")?;
        if !status.parse::<u16>().is_ok_and(|n| (200..300).contains(&n)) {
            return Err(format!(
                "Speed test did not get a successful HTTP response ({status})"
            ));
        }
        Ok(measurement.to_owned())
    } else if out.code == Some(124) {
        Err("Speed test timed out".into())
    } else {
        Err(failure("curl", out.code, &out.stderr))
    }
}

fn measurement_pair(text: &str) -> Option<(f64, f64)> {
    let mut fields = text.split_whitespace();
    let x = fields.next()?.parse::<f64>().ok()?;
    let y = fields.next()?.parse::<f64>().ok()?;
    (fields.next().is_none() && x.is_finite() && y.is_finite() && x >= 0. && y >= 0.)
        .then_some((x, y))
}

fn latency_sample(text: &str) -> Option<f64> {
    let (start, pre) = measurement_pair(text)?;
    (start >= pre).then_some((start - pre) * 1000.)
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
    measurement_pair(text)
        .filter(|(rate, bytes)| *rate > 0. && *bytes > 0.)
        .map(|(rate, _)| (rate * 8. / 1e6) as f32)
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("{what} test received no data"))
}

pub fn speed_test(progress: impl Fn(SpeedPhase) -> Result<(), String>) -> Result<Speed, String> {
    let ping_url = format!("{SPEED_HOST}/__down?bytes=0");
    let mut rtts = Vec::new();
    for _ in 0..5 {
        progress(SpeedPhase::Latency)?;
        let text = curl_output(
            exec(
                15,
                "curl",
                &[
                    "-q",
                    "--fail",
                    "-o",
                    NULL_OUTPUT,
                    "-sS",
                    "--max-time",
                    "10",
                    "-w",
                    "%{http_code} %{time_starttransfer} %{time_pretransfer}",
                    &ping_url,
                ],
            ),
            false,
        )?;
        rtts.extend(latency_sample(&text));
    }
    let latency_ms = median(rtts).ok_or("Latency test returned no timings")? as f32;
    progress(SpeedPhase::Download)?;
    let text = curl_output(
        exec(
            20,
            "curl",
            &[
                "-q",
                "--fail",
                "-o",
                NULL_OUTPUT,
                "-sS",
                "--max-time",
                "15",
                "-w",
                "%{http_code} %{speed_download} %{size_download}",
                &format!("{SPEED_HOST}/__down?bytes=50000000"),
            ],
        ),
        true,
    )?;
    let down_mbps = throughput(&text, "Download")?;
    progress(SpeedPhase::Upload)?;
    let text = curl_output(
        exec_with_zeros(
            20,
            "curl",
            &[
                "-q",
                "--fail",
                "-o",
                NULL_OUTPUT,
                "-sS",
                "--max-time",
                "15",
                "-w",
                "%{http_code} %{speed_upload} %{size_upload}",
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
