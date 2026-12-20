//! A single user-requested destination, resolved once. No application data is sent.
#[cfg(any(not(windows), test))]
use super::parse_path;
use super::{
    Route,
    tailscale::{self, Profile},
    unicast,
};
#[cfg(not(windows))]
use super::{RunError, exec, valid_ifname};

#[cfg(windows)]
fn valid_ifname(s: &str) -> bool {
    !s.is_empty()
        && s.trim() == s
        && s.encode_utf16().count() <= 256
        && !s.contains(['/', '\\', ':'])
        && !s.chars().any(char::is_control)
}

fn same_interface(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}
use serde::{Deserialize, Serialize};
use socket2::{Domain, Socket, Type};
use std::{
    io::ErrorKind,
    net::{IpAddr, SocketAddr},
    time::Duration,
};

const LIMIT: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub host: String,
    pub port: Option<u16>,
    pub device: Option<String>,
    pub profile: Option<Profile>,
}

pub(super) fn valid_host(host: &str) -> bool {
    if let Ok(ip) = host.parse() {
        return unicast(ip);
    }
    let bare = host.strip_suffix('.').unwrap_or(host);
    bare.len() <= 253
        && bare.bytes().any(|b| b.is_ascii_alphabetic())
        && bare.split('.').all(|l| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

impl Target {
    pub fn new(
        host: &str,
        port: &str,
        device: &str,
        profile: Option<Profile>,
    ) -> Result<Self, &'static str> {
        let port = port.trim();
        let device = device.trim();
        let result =
            Self {
                host: host.trim().to_owned(),
                port: if port.is_empty() {
                    None
                } else {
                    Some(port.parse().map_err(
                        |_| "Enter one TCP port between 1 and 65535, or leave it blank.",
                    )?)
                },
                device: (!device.is_empty()).then(|| device.to_owned()),
                profile,
            };
        result.validate()?;
        Ok(result)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_host(&self.host) {
            return Err(
                "Enter a single hostname or unicast IP address without a URL, port or subnet.",
            );
        }
        if self.port == Some(0) {
            return Err("Enter a TCP port between 1 and 65535.");
        }
        if self.device.as_ref().is_some_and(|d| !valid_ifname(d)) {
            return Err(if cfg!(windows) {
                "Enter the adapter name shown in Windows, such as Ethernet 2 or Tailscale."
            } else {
                "Enter a valid interface such as eth0 or tailscale0."
            });
        }
        if let Some(p) = &self.profile
            && (p.id.is_empty()
                || [&p.id, &p.account, &p.tailnet]
                    .iter()
                    .any(|s| s.len() > 512 || s.chars().any(char::is_control)))
        {
            return Err("Choose an available Tailscale account.");
        }
        Ok(())
    }

    pub fn label(&self) -> String {
        let mut parts = vec![self.host.clone()];
        if let Some(port) = self.port {
            parts.push(format!("TCP {port}"));
        }
        if let Some(d) = &self.device {
            parts.push(d.clone());
        }
        if let Some(p) = &self.profile {
            parts.push(format!("{} ({})", p.tailnet, p.id));
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Issue {
    Account,
    NotConnected,
    Unverified,
    Dns,
    NoAddress,
    DnsTimeout,
    #[cfg(not(windows))]
    ResolverMissing,
    RouteUnknown,
    Unreachable,
    Interface,
    Bind,
    Changed,
    Refused,
    TimedOut,
    Denied,
    Connection,
}

impl Issue {
    pub fn message(self) -> &'static str {
        match self {
            Self::Account => {
                "Another Tailscale account is selected. Switch to the saved account and retry."
            }
            Self::NotConnected => {
                "The selected Tailscale account is offline. Connect or sign in and retry."
            }
            Self::Unverified => {
                "Unable to confirm the saved account with Tailscale. Check the local client."
            }
            Self::Dns => {
                "The system resolver could not find this hostname. Check the spelling, VPN and DNS settings."
            }
            Self::NoAddress => "The resolver returned no usable unicast addresses.",
            Self::DnsTimeout => "Name resolution timed out. Check your DNS server and VPN.",
            #[cfg(not(windows))]
            Self::ResolverMissing => "Install getent to check hostnames, or use an IP address.",
            Self::RouteUnknown => {
                "Could not verify a route with the operating system. No connection was attempted."
            }
            Self::Unreachable => {
                "The network or host is unreachable. Check the local link, VPN and route."
            }
            Self::Interface => "The route uses a different interface. The TCP check was skipped.",
            Self::Bind => "Cannot bind to the expected interface. The TCP check was skipped.",
            Self::Changed => {
                "The network changed during this check. Run it again on the new connection."
            }
            Self::Refused => {
                "TCP was refused. Check the service, port and any firewall rejection rules."
            }
            Self::TimedOut => {
                "No TCP response in 3 seconds. The host, path or firewall may be dropping traffic."
            }
            Self::Denied => {
                "Local policy denied this operation. Check the allowed network and interface."
            }
            Self::Connection => "TCP could not connect. Verify the host, service and network path.",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    pub address: IpAddr,
    pub route: Option<Route>,
    pub result: Result<Option<Duration>, Issue>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub paths: Vec<Path>,
    pub capped: bool,
}

#[cfg(any(not(windows), test))]
fn answers(text: &str) -> Result<(Vec<IpAddr>, bool), Issue> {
    collect_answers(
        text.lines()
            .filter_map(|l| l.split_whitespace().next()?.parse().ok())
            .map(|ip: IpAddr| ip.to_canonical())
            .filter(|ip| unicast(*ip)),
    )
}

fn collect_answers(
    addresses: impl IntoIterator<Item = IpAddr>,
) -> Result<(Vec<IpAddr>, bool), Issue> {
    let mut ips = Vec::new();
    for ip in addresses {
        if ips.contains(&ip) {
            continue;
        }
        if ips.len() == LIMIT {
            return Ok((ips, true));
        }
        ips.push(ip);
    }
    if ips.is_empty() {
        Err(Issue::NoAddress)
    } else {
        Ok((ips, false))
    }
}

trait Network: Sync {
    fn account(&self, profile: &Profile) -> Result<(), Issue>;
    fn lookup(&self, host: &str) -> Result<(Vec<IpAddr>, bool), Issue>;
    fn route(&self, ip: IpAddr, port: Option<u16>) -> Result<Route, Issue>;
    fn connect(&self, addr: SocketAddr, device: Option<&str>) -> Result<Duration, Issue>;
}

pub(super) fn local_route(ip: IpAddr, port: u16) -> Result<Route, Issue> {
    Local.route(ip, Some(port))
}

struct Local;
impl Network for Local {
    fn account(&self, profile: &Profile) -> Result<(), Issue> {
        let s = tailscale::read().map_err(|_| Issue::Unverified)?;
        if s.selected().map(|a| &a.profile) != Some(profile) {
            return Err(Issue::Account);
        }
        if s.connection != tailscale::Connection::Running {
            return Err(Issue::NotConnected);
        }
        Ok(())
    }
    #[cfg(windows)]
    fn lookup(&self, host: &str) -> Result<(Vec<IpAddr>, bool), Issue> {
        collect_answers(super::lookup(host)?)
    }
    #[cfg(not(windows))]
    fn lookup(&self, host: &str) -> Result<(Vec<IpAddr>, bool), Issue> {
        let out = exec(5, "getent", &["ahosts", host]).map_err(|e| match e {
            RunError::Missing => Issue::ResolverMissing,
            _ => Issue::Dns,
        })?;
        match out.code {
            Some(0) => answers(&out.stdout),
            Some(124) => Err(Issue::DnsTimeout),
            _ => Err(Issue::Dns),
        }
    }
    #[cfg(windows)]
    fn route(&self, ip: IpAddr, port: Option<u16>) -> Result<Route, Issue> {
        super::windows::route(ip, port)
    }
    #[cfg(not(windows))]
    fn route(&self, ip: IpAddr, port: Option<u16>) -> Result<Route, Issue> {
        let host = ip.to_string();
        let mut args = vec![
            if ip.is_ipv4() { "-4" } else { "-6" },
            "route",
            "get",
            &host,
        ];
        let number;
        if let Some(port) = port {
            number = port.to_string();
            args.extend(["ipproto", "tcp", "dport", &number]);
        }
        let out = exec(2, "ip", &args).map_err(|_| Issue::RouteUnknown)?;
        if out.code == Some(0) {
            return parse_path(&out.stdout).ok_or(Issue::RouteUnknown);
        }
        let message = out.stderr.to_ascii_lowercase();
        if message.contains("unreachable") || message.contains("no route") {
            Err(Issue::Unreachable)
        } else if message.contains("denied") || message.contains("not permitted") {
            Err(Issue::Denied)
        } else {
            Err(Issue::RouteUnknown)
        }
    }
    fn connect(&self, addr: SocketAddr, device: Option<&str>) -> Result<Duration, Issue> {
        let socket = Socket::new(Domain::for_address(addr), Type::STREAM, None)
            .map_err(|_| Issue::Connection)?;
        if let Some(device) = device {
            #[cfg(target_os = "linux")]
            socket
                .bind_device(Some(device.as_bytes()))
                .map_err(|_| Issue::Bind)?;
            #[cfg(windows)]
            {
                let route = self.route(addr.ip(), Some(addr.port()))?;
                if !same_interface(&route.device, device) {
                    return Err(Issue::Changed);
                }
                let src = route.src.ok_or(Issue::Bind)?;
                socket
                    .bind(&SocketAddr::new(src, 0).into())
                    .map_err(|_| Issue::Bind)?;
            }
            #[cfg(not(any(target_os = "linux", windows)))]
            {
                let _ = device;
                return Err(Issue::Bind);
            }
        }
        let at = std::time::Instant::now();
        socket
            .connect_timeout(&addr.into(), Duration::from_secs(3))
            .map_err(|e| match e.kind() {
                ErrorKind::ConnectionRefused => Issue::Refused,
                ErrorKind::TimedOut => Issue::TimedOut,
                ErrorKind::PermissionDenied => Issue::Denied,
                ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable => Issue::Unreachable,
                _ => Issue::Connection,
            })?;
        Ok(at.elapsed())
    }
}

pub fn check(t: &Target, current: impl Fn() -> bool + Sync) -> Result<Report, Issue> {
    check_with(t, &Local, current)
}

fn check_with(
    t: &Target,
    network: &impl Network,
    current: impl Fn() -> bool + Sync,
) -> Result<Report, Issue> {
    let verify = || {
        if !current() {
            return Err(Issue::Changed);
        }
        if let Some(p) = &t.profile {
            network.account(p)?;
        }
        if current() {
            Ok(())
        } else {
            Err(Issue::Changed)
        }
    };
    verify()?;
    let (addresses, capped) = match t.host.parse::<IpAddr>() {
        Ok(ip) => (vec![ip.to_canonical()], false),
        Err(_) => {
            let result = network.lookup(&t.host);
            verify().map_err(|_| Issue::Changed)?;
            result?
        }
    };
    let visit = |address| {
        let route = network.route(address, t.port);
        let result = match &route {
            Err(issue) => Err(*issue),
            Ok(r)
                if t.device
                    .as_ref()
                    .is_some_and(|d| !same_interface(d, &r.device)) =>
            {
                Err(Issue::Interface)
            }
            Ok(_) if !current() => return Err(Issue::Changed),
            Ok(_) => t
                .port
                .map(|port| network.connect(SocketAddr::new(address, port), t.device.as_deref()))
                .transpose(),
        };
        if route.is_ok() && network.route(address, t.port) != route {
            return Err(Issue::Changed);
        }
        Ok(Path {
            address,
            route: route.ok(),
            result,
        })
    };
    let paths = std::thread::scope(|scope| {
        let jobs = addresses
            .into_iter()
            .map(|ip| scope.spawn(move || visit(ip)))
            .collect::<Vec<_>>();
        jobs.into_iter()
            .map(|j| j.join().map_err(|_| Issue::Connection)?)
            .collect::<Result<Vec<_>, Issue>>()
    })?;
    verify().map_err(|_| Issue::Changed)?;
    Ok(Report { paths, capped })
}

#[cfg(test)]
mod tests;
