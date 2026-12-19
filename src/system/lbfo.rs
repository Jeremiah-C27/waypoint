//! The Windows package pins its own helper. Preparation and installation
//! are separate operations, with no automatic elevation or fallback.
mod diagnostic;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const MISSING: &str =
    "LBFO setup needs the matching waypoint-lbfo.exe. Extract the complete Windows package again.";
const UNKNOWN: &str =
    "Windows did not confirm setup. Refresh and check the driver and bindings before trying again.";
const UNREADABLE: &str = "Waypoint could not read the selected image or write the temporary files. Check permissions and free space.";
const TRUST: &str = "Windows could not verify both Microsoft catalogs and their files. Check Windows Update, the clock, certificate access and driver policy.";

pub struct Prepared(tempfile::TempDir);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Installed,
    Restart,
}

fn check_helper(path: &Path, hash: &str) -> Result<File, &'static str> {
    // Hold an open read-only handle denying writes and deletion during the
    // entire operation, including the subsequent runas launch.
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .map_err(|_| MISSING)?;
    let metadata = file.metadata().map_err(|_| MISSING)?;
    if hash.len() != 64 || !metadata.is_file() || metadata.len() > 32 * 1024 * 1024 {
        return Err(MISSING);
    }
    let mut digest = Sha256::new();
    io::copy(&mut file, &mut digest).map_err(|_| MISSING)?;
    if format!("{:x}", digest.finalize()) != hash {
        return Err(MISSING);
    }
    Ok(file)
}

fn outcome(code: i32) -> Result<Outcome, &'static str> {
    match code {
        0 => Ok(Outcome::Installed),
        10 => Ok(Outcome::Restart),
        12 => Err(
            "Windows rejected the network component. Waypoint rolled back its staged driver, service and catalogs. Check Windows driver policy and compatibility.",
        ),
        13 => Err(
            "Windows stopped setup and cleanup was incomplete. Check the LBFO service, driver and catalogs before making further changes.",
        ),
        14 => Err(
            "Setup found an existing component, a concurrent installation or an unreadable Windows configuration. Refresh to check the provider.",
        ),
        15 => Err(TRUST),
        16 => Err("Windows did not grant administrator access. Setup did not register the driver."),
        17 => Err(
            "The files do not match the verified English x64 Windows Server 2022 evaluation image. Get the files from Microsoft again.",
        ),
        18 => Err(
            "Microsoft did not return the requested image data. Check your connection or choose a matching local ISO or install.wim.",
        ),
        19 => Err(UNREADABLE),
        20 => Err("Use a local Windows temporary folder and a local drive for the Server image."),
        21 => Err(
            "Windows refused to stage the catalogs, driver or service. Waypoint removed its staged changes. Check permissions and system policy.",
        ),
        22 => Err("Administrator prompt canceled. No installation was started."),
        23 => Err("This driver requires native x64 Windows."),
        _ => Err(UNKNOWN),
    }
}

pub fn last_setup() -> String {
    diagnostic::last_setup()
}

fn run(folder: &Path, apply: bool, source: Option<&Path>) -> Result<Outcome, String> {
    let path = std::env::current_exe()
        .map_err(|_| MISSING)?
        .with_file_name("waypoint-lbfo.exe");
    let _held = check_helper(&path, option_env!("WAYPOINT_LBFO_SHA256").ok_or(MISSING)?)?;
    let mut command = Command::new(path);
    command
        .arg(if apply { "apply" } else { "prepare" })
        .arg(folder);
    if let Some(path) = source {
        command.arg(path);
    }
    let child = command
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| MISSING)?;
    let result = crate::network::windows::output(child, if apply { 450 } else { 240 });
    let code = result.ok().and_then(|o| o.status.code()).unwrap_or(-1);
    if !apply && !matches!(code, 0 | 15 | 17..=20 | 23) {
        return Err("LBFO file verification did not finish. Nothing was installed.".into());
    }
    if apply && let Some(message) = diagnostic::rejection(code) {
        return Err(message);
    }
    outcome(code).map_err(String::from)
}

pub fn prepare(source: Option<PathBuf>) -> Result<Prepared, String> {
    let dir = tempfile::Builder::new()
        .prefix("waypoint-lbfo-")
        .tempdir()
        .map_err(|_| UNREADABLE)?;
    run(dir.path(), false, source.as_deref())?;
    Ok(Prepared(dir))
}

impl Prepared {
    pub fn install(self) -> Result<Outcome, String> {
        run(self.0.path(), true, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn windows_must_confirm_registration() {
        assert_eq!(outcome(0), Ok(Outcome::Installed));
        assert_eq!(outcome(10), Ok(Outcome::Restart));
        for code in [1, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, -1] {
            assert!(outcome(code).is_err());
        }
        assert_ne!(outcome(13), outcome(12));
        assert_ne!(outcome(22), outcome(15));
    }

    #[test]
    fn helper_must_be_the_one_packaged_with_waypoint() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("waypoint-lbfo.exe");
        std::fs::write(&file, b"abc").unwrap();
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(check_helper(&file, "").is_err());
        let held = check_helper(&file, hash).unwrap();
        assert!(std::fs::remove_file(&file).is_err());
        assert!(std::fs::write(&file, b"xyz").is_err());
        drop(held);
        std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"!")
            .unwrap();
        assert!(check_helper(&file, hash).is_err());
    }
}
