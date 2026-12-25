//! Private, bounded line protocol with the packaged Teleport helper.
//! A session is one interactive account login. Closing the pipe signs out.
pub mod background;
pub mod inventory;
pub mod page;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Site Manager health has no approved live caller")
)]
pub mod provider;
use inventory::Inventory;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    net::Ipv4Addr,
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MISSING: &str = "The matching Teleport helper is missing or changed. Extract the full Waypoint package and reopen it.";
const CLOSED: &str =
    "The Teleport session ended unexpectedly. Check the connection before signing in again.";
const BAD: &str = "Waypoint could not verify the Teleport reply. The session was closed.";
const LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Request<'a> {
    Pair {
        links: &'a str,
    },
    Resume {
        key: &'a str,
    },
    Login {
        user: &'a str,
        password: &'a str,
    },
    Verify {
        code: &'a str,
    },
    Push,
    Reload,
    Watch,
    RefreshInventory,
    ClearLinks,
    DeleteSite {
        id: &'a str,
    },
    Forget {
        slot: u8,
    },
    Import {
        slot: u8,
        links: &'a str,
        key: &'a str,
        remember: bool,
    },
    ConsoleDevices {
        id: &'a str,
    },
    ConsoleLans {
        id: &'a str,
    },
    Networks {
        id: &'a str,
    },
    SwitchGroups {
        address: Ipv4Addr,
        links: &'a str,
        key: &'a str,
    },
    Connect {
        id: &'a str,
        routes: &'a [String],
    },
    Status,
    Disconnect,
    Logout,
}

#[derive(Debug, Deserialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Cloud,
    Account,
    Link,
    Manager,
    Unresolved,
}

#[derive(Deserialize, Clone)]
pub struct Console {
    pub id: String,
    pub host: String,
    pub reference: String,
    #[serde(default)]
    pub source: Source,
    pub name: String,
    pub online: bool,
    #[serde(default)]
    pub missing_networks: bool,
    #[serde(default)]
    pub can_load_lans: bool,
    #[serde(default)]
    pub can_match: bool,
    #[serde(default)]
    pub network_server: bool,
    #[serde(default)]
    pub account_networks: bool,
    pub routes: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
}

impl Console {
    pub fn imported(&self) -> bool {
        matches!(
            self.source,
            Source::Manager | Source::Link | Source::Account
        )
    }
    pub fn reviewable(&self) -> bool {
        self.online || self.imported()
    }
    pub fn manual(&self) -> bool {
        self.imported() && self.routes.is_empty() && !self.account_networks
    }
    pub fn can_read_devices(&self) -> bool {
        !self.reference.is_empty()
            && (matches!(self.source, Source::Account | Source::Link)
                || (self.source == Source::Cloud && self.online))
    }
    pub fn needs_console_lans(&self) -> bool {
        self.routes.is_empty()
            && !self.account_networks
            && !self.can_load_lans
            && (matches!(self.source, Source::Account | Source::Link)
                || (self.source == Source::Cloud && self.online && self.missing_networks))
    }
}

#[derive(Deserialize, Debug, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum LanStatus {
    Devices,
    Read,
    Empty,
    Denied,
    Limited,
    Timeout,
    Unsupported,
    Unmatched,
    Mismatch,
    Format,
    Unavailable,
}
#[derive(Deserialize)]
pub struct ConsoleLans {
    #[serde(default)]
    pub devices: Vec<inventory::Switch>,
    pub device_state: Option<String>,
    pub subject: String,
    pub id: String,
    pub status: LanStatus,
    pub subnets: Vec<String>,
}
impl ConsoleLans {
    pub fn matches(&self, subject: &str, site: &Console) -> bool {
        self.subject == subject
            && !subject.is_empty()
            && self.id == site.id
            && if self.status == LanStatus::Devices {
                site.can_read_devices()
            } else {
                site.needs_console_lans()
            }
    }
    fn valid(&self) -> bool {
        self.devices.len() <= 4096
            && self.device_state.as_deref().is_none_or(|state| {
                matches!(
                    state,
                    "read" | "unavailable" | "denied" | "timeout" | "limited" | "unmatched"
                )
            })
            && (self.status != LanStatus::Devices || self.device_state.is_some())
            && (self.devices.is_empty()
                || (self.device_state.as_deref() == Some("read")
                    && matches!(
                        self.status,
                        LanStatus::Read | LanStatus::Empty | LanStatus::Devices
                    )))
            && identity(&self.id)
            && self.subject.len() == 64
            && self.subject.bytes().all(|b| b.is_ascii_hexdigit())
            && (self.status == LanStatus::Read) != self.subnets.is_empty()
            && self.subnets.len() <= 512
            && self
                .subnets
                .iter()
                .all(|s| valid_route(s) && !s.ends_with("/31") && !s.ends_with("/32"))
            && self.subnets.iter().collect::<HashSet<_>>().len() == self.subnets.len()
    }
}

#[derive(Deserialize)]
pub struct LinkInfo {
    pub adapter: String,
    pub client: Ipv4Addr,
    pub handshake: u64,
    pub sent: u64,
    pub received: u64,
}

#[derive(Deserialize)]
pub struct SwitchSnapshot {
    pub address: Ipv4Addr,
    pub name: String,
    pub model: String,
    pub groups: Vec<Vec<u16>>,
}

impl SwitchSnapshot {
    fn valid(&self) -> bool {
        let mut members = HashSet::new();
        self.address.is_private()
            && [&self.name, &self.model]
                .into_iter()
                .all(|s| s.len() <= 256 && !s.chars().any(char::is_control))
            && self.groups.len() <= 512
            && self.groups.iter().all(|ports| {
                !ports.is_empty()
                    && ports.len() <= 512
                    && ports.iter().all(|&port| port != 0 && members.insert(port))
            })
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandshakeReport {
    sent: u32,
    replies: u32,
    other_port: u32,
    checks: u32,
    read_errors: u32,
    write_errors: u32,
}

impl HandshakeReport {
    pub fn summary(self) -> String {
        format!(
            "WireGuard · Initiations sent {} · Response packets {} · From another port {} · Repeat checks {} · UDP read errors {} · Write errors {}",
            self.sent,
            self.replies,
            self.other_port,
            self.checks,
            self.read_errors,
            self.write_errors
        )
    }

    pub fn outcome(self) -> &'static str {
        if self.sent == 0 {
            "No WireGuard initiation was sent."
        } else if self.replies == 0 {
            "Waypoint sent the handshake but saw no WireGuard response from the gateway IP."
        } else {
            "Waypoint received a possible response, but WireGuard could not confirm the connection."
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Event {
    Paired {
        pairing: Option<String>,
        error: Option<String>,
        wireguard: Option<HandshakeReport>,
    },
    ConsoleLans {
        console: ConsoleLans,
    },
    InventoryRefreshing,
    InventoryUpdate {
        snapshot: Option<Box<background::Snapshot>>,
        error: Option<String>,
    },
    Groups {
        switch: Option<SwitchSnapshot>,
        error: Option<String>,
    },
    Progress {
        stage: String,
    },
    Mfa {
        error: Option<String>,
    },
    SignedOut {
        error: Option<String>,
    },
    Sites {
        #[serde(default)]
        inventory: Box<Inventory>,
        #[serde(default)]
        sites: Vec<Console>,
        wireguard: Option<HandshakeReport>,
        error: Option<String>,
    },
    Connected {
        id: String,
        link: LinkInfo,
    },
}

pub fn valid_route(s: &str) -> bool {
    route_range(s).is_some()
}

pub fn route_range(s: &str) -> Option<std::ops::RangeInclusive<u32>> {
    let (addr, bits) = s.split_once('/')?;
    let ip = addr.parse::<Ipv4Addr>().ok()?;
    let bits = bits.parse::<u32>().ok()?;
    let minimum = match ip.octets() {
        [10, ..] => 8,
        [172, 16..=31, ..] => 12,
        [192, 168, ..] => 16,
        _ => return None,
    };
    let start = u32::from(ip);
    if !(minimum..=32).contains(&bits)
        || start.trailing_zeros() < 32 - bits
        || s != format!("{ip}/{bits}")
    {
        return None;
    }
    let mask = u32::MAX << (32 - bits);
    Some(start..=(start | !mask))
}

fn identity(s: &str) -> bool {
    !s.is_empty()
        && !matches!(s, "." | "..")
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":-._".contains(&b))
}

fn parse(data: &[u8]) -> Result<Event, &'static str> {
    let event: Event = serde_json::from_slice(data).map_err(|_| BAD)?;
    match &event {
        Event::ConsoleLans { console } if !console.valid() => return Err(BAD),
        Event::Groups { switch, error }
            if switch.is_some() == error.is_some()
                || switch.as_ref().is_some_and(|s| !s.valid()) =>
        {
            return Err(BAD);
        }
        Event::Sites {
            sites,
            inventory,
            error,
            wireguard,
        } => {
            if let Some(report) = wireguard
                && (report.other_port > report.replies
                    || !matches!(
                        error.as_deref(),
                        Some("handshake" | "handshake_reply_only" | "handshake_changed_endpoint")
                    ))
            {
                return Err(BAD);
            }
            let mut seen = HashSet::new();
            if sites.len() > 4096
                || !inventory.valid(sites)
                || sites.iter().any(|s| {
                    !identity(&s.id)
                        || !identity(&s.host)
                        || s.reference.len() > 64
                        || !s
                            .reference
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                        || s.reference.is_empty() != (s.source == Source::Unresolved)
                        || (s.can_match && s.source != Source::Unresolved)
                        || (s.account_networks
                            && s.source != Source::Account
                            && !(s.source == Source::Cloud
                                && s.online
                                && s.missing_networks
                                && !s.can_load_lans
                                && !s.routes.is_empty()))
                        || (s.source != Source::Cloud && s.online)
                        || (s.missing_networks
                            && !matches!(s.source, Source::Cloud | Source::Unresolved))
                        || (s.can_load_lans
                            && !(s.source == Source::Manager
                                || (s.source == Source::Cloud && s.online && s.missing_networks)))
                        || (s.missing_networks
                            && !s.can_load_lans
                            && !s.account_networks
                            && !s.routes.is_empty())
                        || !seen.insert(&s.id)
                        || s.name.trim().is_empty()
                        || s.name.len() > 512
                        || s.name.chars().any(char::is_control)
                        || s.routes.len() > 512
                        || s.routes.iter().any(|r| !valid_route(r))
                        || s.conflicts.len() > s.routes.len()
                        || s.conflicts.iter().any(|r| !s.routes.contains(r))
                })
            {
                return Err(BAD);
            }
        }
        Event::Connected { id, link }
            if !identity(id)
                || link.handshake == 0
                || !link.client.is_private()
                || !link.adapter.strip_prefix("wp-tp-").is_some_and(|name| {
                    name.len() == 8 && name.bytes().all(|b| b.is_ascii_hexdigit())
                }) =>
        {
            return Err(BAD);
        }
        _ => {}
    }
    Ok(event)
}

pub fn message(code: &str) -> &'static str {
    match code {
        "invite" => {
            "Use the original https://teleport.ui.link/ invitation or check the saved pairing."
        }
        "invite_rejected" => {
            "The gateway rejected the invitation or pairing. Check whether it expired, was used or was revoked."
        }
        "login" => "UI Account sign-in failed. Check your email and password.",
        "code" => "The authenticator code was not accepted. Check the time and sign in again.",
        "push" => "Approval was declined or expired. Sign in again to start a new request.",
        "limited" => "Ubiquiti has limited requests. Wait before trying again.",
        "expired" => "The UI session expired. Sign in again.",
        "service" => "Could not reach the UniFi service. Check your internet connection and clock.",
        "directory" => {
            "The cloud directory did not return a complete list. Choose Resync sites to retry."
        }
        "link_changed" => {
            "Your saved Network links changed. Sign out and back in before removing a link."
        }
        "bookmarks" => {
            "Couldn’t update saved Network links. Check the Waypoint settings folder and the 128-link limit."
        }
        "blocked_link" => {
            "UniFi reports a blocked console in these links. Remove it and try again."
        }
        "site_link" => {
            "Paste one unifi.ui.com Network link per line, using /consoles/ or /network-servers/ followed by the ID and /network/site. Use Invitation on the sign-in screen for Teleport links."
        }
        "manager_key" => {
            "UniFi denied the read request. Check the key’s scope and site access in Site Manager."
        }
        "switch_match" => {
            "UniFi did not identify a single matching switch. Check the site and the switch’s private IPv4 address."
        }
        "membership" => {
            "UniFi Network did not provide a complete, consistent LAG member list. Check this switch in Port Manager."
        }
        "manager" => {
            "Site Manager could not complete the read. Check the connection and try again."
        }
        "duplicate_key" => {
            "That Site Manager key is already connected. Add a different key to include more sites."
        }
        "no_sites" => {
            "Site Manager returned no sites for this key. Choose a key with access to the intended sites."
        }
        "not_found" => {
            "UniFi Network could not find this site or its integration API. Enter the known LAN manually."
        }
        "no_lans" => {
            "UniFi Network did not return a usable set of gateway LANs. Enter the private LAN manually."
        }
        "offline" => "This console is offline. Refresh your sites when it is online.",
        "changed" => {
            "The selected console or its networks changed. Review the updated list before connecting."
        }
        "overlap" => {
            "A selected network overlaps a local route. Leave out that network or choose another site."
        }
        "routes" => {
            "Waypoint could not verify the selected private networks or add their routes. Check your route table."
        }
        "approval" if cfg!(windows) => {
            "Windows did not approve the adapter helper. Connect again to review the administrator prompt."
        }
        "approval" => {
            "The adapter needs approval through polkit. Check that pkexec and a desktop authentication agent are available."
        }
        "driver" => {
            "The signed Wintun library is missing or changed. Extract the complete Windows package."
        }
        "adapter" if cfg!(windows) => {
            "Could not create the Windows tunnel adapter. Check Wintun and your device policy."
        }
        "adapter" => {
            "Could not create the tunnel. Check /dev/net/tun, iproute2 and adapter permissions."
        }
        "access" => {
            "The gateway did not grant Teleport access. Check that Teleport is enabled and this account has access."
        }
        "signaling" => {
            "Could not complete the UniFi connection request. Check that the gateway is online and reachable."
        }
        "nat" => {
            "The gateway did not confirm a direct network path. This client requires a working IPv4 UDP path."
        }
        "handshake" => {
            "The gateway confirmed both directions on the same UDP endpoint, but the WireGuard handshake timed out. No LAN routes were added."
        }
        "handshake_changed_endpoint" => {
            "The gateway used a different UDP endpoint for its return check. The WireGuard handshake timed out there. No LAN routes were added."
        }
        "handshake_reply_only" => {
            "The gateway answered Waypoint’s check but sent no return check before the WireGuard handshake started. The handshake timed out. No LAN routes were added."
        }
        "dropped" => "The tunnel stopped responding. Waypoint closed the session.",
        "cleanup" => {
            "Could not confirm adapter removal. Check your system’s network adapters before reconnecting."
        }
        "busy" => "A Teleport operation is already in progress.",
        _ => "Unexpected Teleport response. Try again.",
    }
}

pub fn progress(stage: &str) -> &'static str {
    match stage {
        "directory" => "Loading your UniFi sites…",
        "inventory" => "Syncing UniFi sites and switches…",
        "networks" => "Reading this site’s private LANs…",
        "checking" => "Checking the site and selected routes…",
        "approval" => "Waiting for administrator approval…",
        "gateway" => "Requesting Teleport access from the gateway…",
        "negotiating" => "Establishing the network path…",
        "handshake" => "Verifying the WireGuard connection…",
        _ => "Waiting for UniFi…",
    }
}

pub(crate) fn hold_helper(path: &Path, hash: &str) -> Result<File, &'static str> {
    if hash.len() != 64 || !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(MISSING);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    let mut file = options.open(path).map_err(|_| MISSING)?;
    if file.metadata().map_err(|_| MISSING)?.len() > 32 * 1024 * 1024 {
        return Err(MISSING);
    }
    let mut digest = Sha256::new();
    io::copy(&mut file, &mut digest).map_err(|_| MISSING)?;
    if format!("{:x}", digest.finalize()) != hash {
        return Err(MISSING);
    }
    Ok(file)
}

type Message = Zeroizing<Vec<u8>>;
type Answer = Result<Event, &'static str>;
pub struct Session {
    queue: SyncSender<Message>,
    events: Receiver<Answer>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Session {
    pub fn open() -> Self {
        let (queue, requests) = mpsc::sync_channel(4);
        let (events, answers) = mpsc::sync_channel(12);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        thread::spawn(move || {
            if let Err(e) = run(requests, events.clone(), stop) {
                let _ = events.send(Err(e));
            }
        });
        Self {
            queue,
            events: answers,
            cancelled,
        }
    }
    pub fn send(&self, op: Request<'_>) -> Result<(), &'static str> {
        let mut data = Zeroizing::new(serde_json::to_vec(&op).map_err(|_| BAD)?);
        if data.len() >= 65535 {
            return Err("The request is too long. Shorten the input or select fewer networks.");
        }
        data.push(b'\n');
        self.queue.try_send(data).map_err(|_| CLOSED)
    }
    pub fn poll(&self) -> Option<Answer> {
        match self.events.try_recv() {
            Ok(answer) => Some(answer),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(CLOSED)),
        }
    }
}

fn run(
    requests: Receiver<Message>,
    events: SyncSender<Answer>,
    cancelled: Arc<AtomicBool>,
) -> Result<(), &'static str> {
    let path = std::env::current_exe()
        .map_err(|_| MISSING)?
        .with_file_name(if cfg!(windows) {
            "waypoint-teleport.exe"
        } else {
            "waypoint-teleport"
        });
    let _held = hold_helper(
        &path,
        option_env!("WAYPOINT_TELEPORT_SHA256").ok_or(MISSING)?,
    )?;
    if cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut cmd = Command::new(&path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .arg("session")
        .env_remove("GODEBUG")
        .env("GOTRACEBACK", "none")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| MISSING)?;
    let input = Arc::new(std::sync::Mutex::new(child.stdin.take().ok_or(CLOSED)?));
    let store_input = Arc::downgrade(&input);
    let output = child.stdout.take().ok_or(CLOSED)?;
    let stop = cancelled.clone();
    thread::spawn(move || {
        for buf in requests {
            if stop.load(Ordering::Acquire) || input.lock().unwrap().write_all(&buf).is_err() {
                break;
            }
        }
    });
    let reader = thread::spawn(move || {
        let mut reader = BufReader::new(output);
        loop {
            let mut line = Zeroizing::new(Vec::new());
            if reader
                .by_ref()
                .take(LIMIT)
                .read_until(b'\n', &mut line)
                .is_err()
                || line.last() != Some(&b'\n')
            {
                break;
            }
            if line.starts_with(br#"{"bookmark_op":"#) {
                let reply = crate::config::privacy::bookmark_reply(&line);
                let Some(pipe) = store_input.upgrade() else {
                    break;
                };
                if pipe.lock().unwrap().write_all(&reply).is_err() {
                    break;
                }
                continue;
            }
            let result = parse(&line);
            let bad = result.is_err();
            if events.send(result).is_err() || bad {
                break;
            }
        }
    });
    let mut shutdown = None;
    loop {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        if cancelled.load(Ordering::Acquire) || reader.is_finished() {
            let since = shutdown.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_secs(10) {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
        thread::sleep(Duration::from_millis(160));
    }
    let _ = reader.join();
    Err(CLOSED)
}

#[cfg(test)]
mod tests;
