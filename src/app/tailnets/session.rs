use serde::Deserialize;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Peer {
    #[serde(default)]
    pub addresses: Vec<std::net::IpAddr>,
    #[serde(default, rename = "RouterID")]
    pub router_id: String,
    pub name: String,
    #[serde(rename = "IP")]
    pub ip: String,
    pub online: bool,
    pub path: String,
    pub routes: Vec<String>,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Status {
    pub state: String,
    pub user: String,
    pub network: String,
    pub login: String,
    #[serde(rename = "IP")]
    pub ip: String,
    pub peers: Vec<Peer>,
    #[serde(skip)]
    pub routes: std::sync::OnceLock<super::hosts::RouteIndex>,
    #[serde(skip)]
    pub devices: Option<Box<super::devices::DeviceIndex>>,
    pub rates: Option<[f32; 2]>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Link {
    #[serde(rename = "RequestID")]
    pub request_id: Option<u64>,
    pub service: String,
    pub local: u16,
    pub target: std::net::IpAddr,
    pub port: u16,
}
#[derive(Deserialize)]
#[serde(untagged, rename_all_fields = "PascalCase")]
pub enum Event {
    #[serde(skip)]
    Crashed,
    Inventory {
        #[serde(rename = "RequestID")]
        request_id: u64,
        #[serde(rename = "RouterID")]
        router_id: String,
        inventory: String,
        router: String,
        hosts: Option<Vec<std::net::Ipv4Addr>>,
        problem: String,
    },
    Status(Status),
    Link(Link),
    Closed {
        closed: u16,
        #[serde(default)]
        interrupted: bool,
    },
    Stopped {
        watch_stopped: bool,
        #[serde(rename = "WatchID")]
        watch_id: u64,
    },
    Ping {
        ping: String,
        #[serde(rename = "WatchID")]
        watch_id: u64,
        path: String,
        ms: f64,
    },
    Error {
        #[serde(rename = "RequestID")]
        request_id: Option<u64>,
        error: String,
    },
}

pub struct Session {
    stopped: Arc<AtomicBool>,
    pub events: Receiver<Event>,
    pub writer: Option<SyncSender<Vec<u8>>>,
}
const MISSING: &str =
    "The Tailscale helper is missing or has changed. Extract the complete Waypoint package.";
const STORAGE: &str = "Could not open this account’s local state.";
fn directory(id: &str) -> Result<PathBuf, &'static str> {
    if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(STORAGE);
    }
    let root = directories::ProjectDirs::from("com", "Astra", "Waypoint")
        .ok_or(STORAGE)?
        .data_local_dir()
        .join("tailnets");
    Ok(root.join(id))
}
fn lock(id: &str) -> Result<(PathBuf, File), &'static str> {
    let dir = directory(id)?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&dir).map_err(|_| STORAGE)?;
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(STORAGE);
    }
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.with_extension("lock"))
        .map_err(|_| STORAGE)?;
    file.try_lock().map_err(
        |_| "This account is still in use. Close other copies of Waypoint or wait a moment.",
    )?;
    Ok((dir, file))
}
const KEY_ERROR: &str = "Unlock the system keyring or Windows Credential Manager to protect this Tailscale account. No new sign-in state was saved.";
const LOST: &str = "This account’s encryption key is unavailable. Unlock the original keyring or remove this local account and sign in again.";
fn credential(id: &str) -> Result<keyring::Entry, &'static str> {
    keyring::Entry::new("com.astra.waypoint.tailnet.v1", id).map_err(|_| KEY_ERROR)
}

fn state_key(id: &str, dir: &std::path::Path) -> Result<zeroize::Zeroizing<Vec<u8>>, &'static str> {
    use zeroize::Zeroizing;
    let entry = credential(id)?;
    match entry.get_secret() {
        Ok(bytes) => {
            let k = Zeroizing::new(bytes);
            if k.len() != 32 {
                return Err(LOST);
            }
            Ok(k)
        }
        Err(keyring::Error::NoEntry) => {
            let path = dir.join("tailscaled.state");
            if path.try_exists().map_err(|_| STORAGE)? {
                if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                    return Err(STORAGE);
                }
                let mut first = [0u8; 1];
                File::open(path)
                    .and_then(|mut f| f.read_exact(&mut first))
                    .map_err(|_| STORAGE)?;
                if first[0] != b'{' {
                    return Err(LOST);
                }
            }
            let mut k = Zeroizing::new(vec![0u8; 32]);
            getrandom::fill(&mut k).map_err(|_| KEY_ERROR)?;
            entry.set_secret(&k).map_err(|_| KEY_ERROR)?;
            if Zeroizing::new(entry.get_secret().map_err(|_| KEY_ERROR)?) != k {
                return Err(KEY_ERROR);
            }
            Ok(k)
        }
        Err(_) => Err(KEY_ERROR),
    }
}

pub fn migrate(id: &str) -> Result<(), &'static str> {
    let path = directory(id)?.join("tailscaled.state");
    if !path.try_exists().map_err(|_| STORAGE)? {
        return Ok(());
    }
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(STORAGE);
    }
    let mut first = [0u8; 1];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut first))
        .map_err(|_| STORAGE)?;
    if first[0] == b'W' {
        return Ok(());
    }
    let (dir, _lock) = lock(id)?;
    let (_held, mut cmd) = helper()?;
    let key = state_key(id, &dir)?;
    let mut child = cmd.arg(dir).arg("--migrate").spawn().map_err(|_| MISSING)?;
    let sent = child.stdin.take().unwrap().write_all(&key);
    drop(key);
    let output = child.wait_with_output().map_err(|_| STORAGE)?;
    if sent.is_err() || !output.status.success() || output.stdout != b"true\n" {
        return Err(
            "Could not encrypt an older Tailscale account. Check local storage and reconnect that account.",
        );
    }
    Ok(())
}

fn helper() -> Result<(File, Command), &'static str> {
    let path = std::env::current_exe()
        .map_err(|_| MISSING)?
        .with_file_name(if cfg!(windows) {
            "waypoint-tailnets.exe"
        } else {
            "waypoint-tailnets"
        });
    let _held = crate::network::teleport::direct::hold_helper(
        &path,
        option_env!("WAYPOINT_TAILNETS_SHA256").ok_or(MISSING)?,
    )
    .map_err(|_| MISSING)?;
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok((_held, cmd))
}
pub fn forget(id: &str) -> Result<(), &'static str> {
    let (dir, _lock) = lock(id)?;
    fs::remove_dir_all(dir).map_err(|_| STORAGE)?;
    match credential(id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(
            "Local state removed. Unlock the system keyring and retry Remove to delete its encryption key.",
        ),
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}
impl Session {
    pub fn stop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        self.writer = None;
    }

    pub fn start(id: String, ctx: eframe::egui::Context) -> Self {
        let (tx, events) = mpsc::sync_channel(16);
        let (writer, rx) = mpsc::sync_channel(16);
        let stopped = Arc::new(AtomicBool::new(false));
        let signal = stopped.clone();
        thread::spawn(move || {
            if let Err(error) = run(&id, rx, &tx, &ctx, &signal) {
                let _ = tx.send(Event::Error {
                    request_id: None,
                    error: error.into(),
                });
            }
            drop(tx);
            ctx.request_repaint();
        });
        Self {
            events,
            writer: Some(writer),
            stopped,
        }
    }
}
fn run(
    id: &str,
    rx: Receiver<Vec<u8>>,
    tx: &SyncSender<Event>,
    ctx: &eframe::egui::Context,
    stopped: &AtomicBool,
) -> Result<(), &'static str> {
    if stopped.load(Ordering::Acquire) {
        return Ok(());
    }
    let (dir, _lock) = lock(id)?;
    let (_held, mut cmd) = helper()?;
    let key = state_key(id, &dir)?;
    if stopped.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut child = cmd.arg(dir).spawn().map_err(|_| MISSING)?;
    let mut input = child.stdin.take().unwrap();
    if input.write_all(&key).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(STORAGE);
    }
    drop(key);
    let output = child.stdout.take().unwrap();
    let sender = tx.clone();
    let wake = ctx.clone();
    let reader = thread::spawn(move || {
        let mut lines = BufReader::new(output);
        loop {
            let mut buf = Vec::new();
            if lines
                .by_ref()
                .take(4 * 1024 * 1024)
                .read_until(b'\n', &mut buf)
                .is_err()
                || buf.last() != Some(&b'\n')
            {
                break;
            }
            let Ok(ev) = serde_json::from_slice(&buf) else {
                break;
            };
            if sender.send(ev).is_err() {
                break;
            }
            wake.request_repaint();
        }
    });
    let requested = loop {
        if reader.is_finished() || !matches!(child.try_wait(), Ok(None)) {
            break false;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(data) => {
                if stopped.load(Ordering::Acquire) {
                    break true;
                }
                if input.write_all(&data).is_err() {
                    break false;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break true,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    };
    drop(input);
    let start = Instant::now();
    while matches!(child.try_wait(), Ok(None)) && start.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(50))
    }
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
    }
    let exited_badly = child.wait().is_ok_and(|status| !status.success());
    let _ = reader.join();
    if requested {
        Ok(())
    } else if exited_badly {
        let _ = tx.send(Event::Crashed);
        Ok(())
    } else {
        Err("The Tailscale helper stopped. Reconnect this account.")
    }
}

#[cfg(test)]
impl Session {
    pub(super) fn fixture() -> Self {
        Self {
            events: mpsc::sync_channel(1).1,
            writer: Some(mpsc::sync_channel(1).0),
            stopped: Arc::new(AtomicBool::new(false)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires disposable system keyring"]
    fn tailnet_keyring_roundtrip() {
        let id = "c".repeat(32);
        let (dir, lock) = lock(&id).unwrap();
        let first = state_key(&id, &dir).unwrap();
        assert_eq!(first.len(), 32);
        assert!(first == state_key(&id, &dir).unwrap());
        let other = "d".repeat(32);
        let (other_dir, other_lock) = super::lock(&other).unwrap();
        assert!(first != state_key(&other, &other_dir).unwrap());
        fs::write(dir.join("tailscaled.state"), b"Waypoint-state-v1\0fixture").unwrap();
        credential(&id).unwrap().delete_credential().unwrap();
        assert!(matches!(state_key(&id, &dir), Err(LOST)));
        drop(lock);
        drop(other_lock);
        forget(&id).unwrap();
        forget(&other).unwrap();
        assert!(matches!(
            credential(&other).unwrap().get_secret(),
            Err(keyring::Error::NoEntry)
        ));
    }
}
