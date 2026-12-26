//! Coordinate Windows launches before loading profiles or starting any workers.
use crate::config;
use std::fs::File;
use winsafe::{self as w, co, prelude::*};

fn event(pid: u32, kind: &str) -> String {
    // Older copies do not support atomic withdrawal. Use manual quit for them.
    format!(r"Local\Astra.Waypoint.QuitV2.{pid}.{kind}")
}

fn notice(message: &str) {
    let _ = w::HWND::NULL.MessageBox(message, "Waypoint update", co::MB::ICONWARNING);
}

pub struct UpdateRequest {
    pending: w::guard::CloseHandleGuard<w::HEVENT>,
    permission: w::guard::CloseHandleGuard<w::HEVENT>,
}

impl UpdateRequest {
    pub fn new() -> Option<Self> {
        let create = |kind| {
            w::HEVENT::CreateEvent(None, false, false, Some(&event(std::process::id(), kind))).ok()
        };
        Some(Self {
            pending: create("pending")?,
            permission: create("permission")?,
        })
    }

    fn send(pid: u32) -> Option<Self> {
        let open = |kind| {
            w::HEVENT::NULL
                .OpenEvent(
                    co::EVENT_RIGHTS::MODIFY_STATE | co::EVENT_RIGHTS::SYNCHRONIZE,
                    false,
                    &event(pid, kind),
                )
                .ok()
        };
        let request = Self {
            pending: open("pending")?,
            permission: open("permission")?,
        };
        request.permission.SetEvent().ok()?;
        if request.pending.SetEvent().is_err() {
            request.withdraw();
            return None;
        }
        Some(request)
    }

    // The launch lock serializes senders. Only one side can consume this
    // auto-reset event, even if the timeout races the UI's decision.
    fn claim(&self) -> bool {
        self.permission.WaitForSingleObject(Some(0)) == Ok(co::WAIT::OBJECT_0)
    }

    // Called under the network change lock. A busy UI consumes only the
    // notification, so becoming ready later cannot trigger an unwanted quit.
    pub fn take(&self, ready: bool) -> bool {
        self.pending.WaitForSingleObject(Some(0)) == Ok(co::WAIT::OBJECT_0)
            && (!ready || self.claim())
    }

    fn withdraw(&self) -> bool {
        if !self.claim() {
            return false;
        }
        let _ = self.pending.WaitForSingleObject(Some(0));
        true
    }
}

#[test]
fn only_an_unclaimed_quit_can_be_withdrawn() {
    let request = UpdateRequest::new().unwrap();
    let send = || UpdateRequest::send(std::process::id()).unwrap();
    let sender = send();
    assert!(sender.withdraw());
    assert!(!request.take(true));

    let sender = send();
    assert!(request.take(false));
    assert!(!request.take(true));
    assert!(sender.withdraw());

    let sender = send();
    assert_eq!(
        request.pending.WaitForSingleObject(Some(0)),
        Ok(co::WAIT::OBJECT_0)
    );
    assert!(sender.withdraw());
    assert!(!request.claim());

    let sender = send();
    assert!(request.take(true));
    assert!(!sender.withdraw());
    assert!(!request.take(true));
}

struct Running {
    window: w::HWND,
    pid: u32,
    process: w::guard::CloseHandleGuard<w::HPROCESS>,
    can_wait: bool,
    path: String,
    version: [u16; 4],
}
impl Running {
    fn identify(window: w::HWND) -> Option<Self> {
        let pid = window.GetWindowThreadProcessId().1;
        if pid == std::process::id() || window.GetWindowText().ok()? != "Waypoint" {
            return None;
        }
        let (process, can_wait) = match w::HPROCESS::OpenProcess(
            co::PROCESS::QUERY_LIMITED_INFORMATION | co::PROCESS::SYNCHRONIZE,
            false,
            pid,
        ) {
            Ok(p) => (p, true),
            Err(_) => (
                w::HPROCESS::OpenProcess(co::PROCESS::QUERY_LIMITED_INFORMATION, false, pid)
                    .ok()?,
                false,
            ),
        };
        let path = process
            .QueryFullProcessImageName(co::PROCESS_NAME::WIN32)
            .ok()?;
        let info = w::HVERSIONINFO::GetFileVersionInfo(&path).ok()?;
        let lang = *info.langs_and_cps().ok()?.first()?;
        if info.str_val(lang, "ProductName").ok()? != "Waypoint"
            || info.str_val(lang, "FileDescription").ok()? != "Waypoint Desktop"
        {
            return None;
        }
        let version = info.version_info().ok()?.dwFileVersion();
        Some(Self {
            window,
            pid,
            process,
            can_wait,
            path,
            version,
        })
    }

    fn exited(&self, timeout_ms: u32) -> bool {
        if self.can_wait {
            return self.process.WaitForSingleObject(Some(timeout_ms)) == Ok(co::WAIT::OBJECT_0);
        }
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.into());
        loop {
            match self.process.GetExitCodeProcess() {
                Ok(code) if code != 259 => return true, // STILL_ACTIVE == 259
                Err(_) => return true,
                Ok(_) if std::time::Instant::now() >= deadline => return false,
                Ok(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
            }
        }
    }

    fn reveal(&self) {
        if !self.exited(0) {
            let _ = self.window.ShowWindowAsync(co::SW::RESTORE);
            self.window.SetForegroundWindow();
        }
    }

    fn close(&self) -> bool {
        loop {
            if self.exited(0) {
                return true;
            }
            let request = UpdateRequest::send(self.pid);
            self.reveal();
            if let Some(request) = request {
                if self.exited(15000) {
                    return true;
                }
                if !request.withdraw() {
                    if self.exited(15000) {
                        return true;
                    }
                    notice(
                        "Waypoint is still closing. Wait for it to finish, then run the update again.",
                    );
                    return false;
                }
            }
            if w::HWND::NULL.MessageBox(
                "Waypoint is still open. Finish network changes and save any Teleport pairing. Quit the running copy with Ctrl+Q or the tray, then click Retry.",
                "Waypoint update",
                co::MB::RETRYCANCEL | co::MB::ICONINFORMATION,
            ) != Ok(co::DLGID::RETRY)
            {
                return false;
            }
        }
    }
}

fn gate() -> Option<File> {
    let dir = directories::ProjectDirs::from("com", "Astra", "Waypoint")?;
    std::fs::create_dir_all(dir.data_local_dir()).ok()?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.data_local_dir().join("launch.lock"))
        .ok()?;
    lock.try_lock().ok()?;
    Some(lock)
}

pub fn begin(hidden: bool, setup: bool) -> Option<File> {
    let launch = coordinate(hidden, setup);
    if setup {
        std::process::exit(if launch.is_some() { 0 } else { 1 });
    }
    launch
}

fn coordinate(hidden: bool, setup: bool) -> Option<File> {
    let Some(guard) = gate() else {
        if !hidden {
            notice(
                "Waypoint is already starting or its launch lock is unavailable. Try again shortly.",
            );
        }
        return None;
    };
    let mut copies = Vec::new();
    if w::EnumWindows(|window| {
        if let Some(copy) = Running::identify(window) {
            copies.push(copy);
        }
        true
    })
    .is_err()
    {
        if !hidden {
            notice("Windows could not check for running copies of Waypoint.");
        }
        return None;
    }
    copies.sort_by_key(|copy| copy.version);
    let Some(current) = copies.last() else {
        return Some(guard);
    };
    if hidden {
        return None;
    }
    let incoming = [
        env!("CARGO_PKG_VERSION_MAJOR").parse().ok()?,
        env!("CARGO_PKG_VERSION_MINOR").parse().ok()?,
        env!("CARGO_PKG_VERSION_PATCH").parse().ok()?,
        0,
    ];
    if current.version > incoming || (!setup && current.version == incoming) {
        current.reveal();
        if current.version > incoming {
            notice("A newer Waypoint is already running. This older copy will stay closed.");
        }
        return None;
    }
    if !setup && !complete_package() {
        notice(
            "Extract the complete Waypoint ZIP first. A helper is missing or does not match this build. The running copy was left open.",
        );
        return None;
    }
    let [major, minor, patch, _] = current.version;
    let prompt = format!(
        "Close running Waypoint and switch from {major}.{minor}.{patch} to {}?\n\nWaypoint-managed tunnels, private routes and monitoring may stop. Save unfinished work first.",
        env!("CARGO_PKG_VERSION")
    );
    if w::HWND::NULL.MessageBox(
        &prompt,
        "Waypoint update",
        co::MB::YESNO | co::MB::ICONINFORMATION | co::MB::DEFBUTTON2,
    ) != Ok(co::DLGID::YES)
    {
        return None;
    }
    if !copies.iter().all(Running::close) {
        return None;
    }
    let migrate = copies.iter().any(|copy| config::follows_login(&copy.path));
    if setup && migrate {
        // Tell Setup to migrate the existing login entry only after files are installed.
        std::process::exit(2);
    }
    if migrate && config::set_start_at_login(true).is_err() {
        notice("Start at login still points to the old copy. Choose Use this copy in Settings.");
    }
    Some(guard)
}

fn complete_package() -> bool {
    use sha2::{Digest, Sha256};
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    [
        ("waypoint-health.exe", option_env!("WAYPOINT_HEALTH_SHA256")),
        ("waypoint-ipmi.exe", option_env!("WAYPOINT_IPMI_SHA256")),
        ("waypoint-lbfo.exe", option_env!("WAYPOINT_LBFO_SHA256")),
        (
            "waypoint-teleport.exe",
            option_env!("WAYPOINT_TELEPORT_SHA256"),
        ),
        (
            "waypoint-tailnets.exe",
            option_env!("WAYPOINT_TAILNETS_SHA256"),
        ),
        (
            "wintun.dll",
            Some("e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce"),
        ),
    ]
    .into_iter()
    .all(|(name, hash)| {
        let Ok(mut file) = File::open(exe.with_file_name(name)) else {
            return false;
        };
        let mut digest = Sha256::new();
        file.metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024 * 1024)
            && std::io::copy(&mut file, &mut digest).is_ok()
            && hash.is_some_and(|h| h == format!("{:x}", digest.finalize()))
    })
}
