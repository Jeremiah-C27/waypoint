use super::MAX_VERIFY;
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn run(command: &mut Command) -> Option<i32> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    while start.elapsed() < MAX_VERIFY {
        match child.try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[cfg(windows)]
pub(super) fn request() -> Result<(), &'static str> {
    use std::os::windows::process::CommandExt;
    let exe =
        crate::system::executable("powershell").ok_or("Windows PowerShell is unavailable.")?;
    let script =
        include_str!("hello.ps1").replace("WAYPOINT_PROCESS_ID", &std::process::id().to_string());
    // 42 is returned only by the explicit Verified branch. A shell that
    // succeeds without running the script must never unlock the UI.
    match run(Command::new(exe).creation_flags(0x08000000).args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-MTA",
        "-Command",
        &script,
    ])) {
        Some(42) => Ok(()),
        Some(43) => Err("Windows Hello did not verify your identity. Try again."),
        _ => Err(
            "Could not complete Windows Hello verification. Check Windows sign-in options and try again.",
        ),
    }
}

#[cfg(not(windows))]
pub(super) fn request() -> Result<(), &'static str> {
    use std::{fs, os::unix::fs::MetadataExt};
    const POLICY: &str = "/usr/share/polkit-1/actions/com.astra.waypoint.unlock.policy";
    const MISSING: &str = "Install the Waypoint polkit policy and a desktop authentication agent.";
    let meta = fs::symlink_metadata(POLICY).map_err(|_| MISSING)?;
    let policy = include_bytes!("com.astra.waypoint.unlock.policy");
    if !meta.is_file()
        || meta.uid() != 0
        || meta.mode() & 0o022 != 0
        || meta.len() != policy.len() as u64
        || fs::read(POLICY).map_err(|_| MISSING)? != policy.as_slice()
    {
        return Err(MISSING);
    }
    let uid = fs::metadata("/proc/self").map_err(|_| MISSING)?.uid();
    let stat = fs::read_to_string("/proc/self/stat").map_err(|_| MISSING)?;
    // The executable name in parentheses may contain whitespace and ')'.
    let start = stat
        .rsplit_once(") ")
        .and_then(|(_, fields)| fields.split_whitespace().nth(19))
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or(MISSING)?;
    let subject = format!("{},{start},{uid}", std::process::id());
    let mut command = Command::new("/usr/bin/pkcheck");
    command.args([
        "--process",
        &subject,
        "--action-id",
        "com.astra.waypoint.unlock",
    ]);
    // 2 means authentication is required. Reject cached or blanket grants.
    if run(&mut command) != Some(2) {
        return Err("The desktop policy must require authentication for each unlock.");
    }
    match run(command.arg("--allow-user-interaction")) {
        Some(0) => Ok(()),
        Some(2) => Err(MISSING),
        _ => Err("Desktop verification was cancelled or failed. Try again."),
    }
}
