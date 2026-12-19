//! Always launch interactive setup as the current user. The OS and the
//! vendor installer own elevation and any account sign-in.
#[cfg(windows)]
pub const DOWNLOAD: &str = "https://pkgs.tailscale.com/stable/tailscale-setup-latest.exe";
#[cfg(not(windows))]
pub const DOWNLOAD: &str = "https://tailscale.com/docs/install/linux";

#[cfg(windows)]
pub fn start() -> bool {
    use std::path::PathBuf;
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return false;
    };
    let app = local.join(r"Microsoft\WindowsApps\winget.exe");
    app.is_absolute()
        && super::console(
            &app,
            &[
                "install",
                "--id",
                "Tailscale.Tailscale",
                "--exact",
                "--source",
                "winget",
                "--interactive",
                "--architecture",
                "x64",
            ],
        )
}

// Do not send partial downloads to a shell. No settings, URLs, profile names
// or user input are interpolated into the command.
#[cfg(not(windows))]
const LINUX_SETUP: &str = r#"
cd / || exit 1
PATH=/usr/sbin:/usr/bin:/sbin:/bin
export PATH
unset TAILSCALE_VERSION
printf '%s\n' 'Downloading the stable installer from https://tailscale.com/install.sh'
if setup=$(curl -q --proto '=https' --proto-redir '=https' --max-time 60 --max-filesize 1048576 -fsSL https://tailscale.com/install.sh) &&
    [ "${setup%%'
'*}" = '#!/bin/sh' ] &&
    printf '%s\n' "$setup" | TRACK=stable /bin/sh
then
    exit 0
fi
printf '%s\n' 'Setup did not finish. See https://tailscale.com/docs/install/linux' 'Press Enter to close.'
read -r _ || :
exit 1
"#;

#[cfg(not(windows))]
pub fn start() -> bool {
    std::path::Path::new("/usr/bin/curl").is_file()
        && super::terminal(&["/bin/sh", "-c", LINUX_SETUP])
}

#[cfg(target_os = "linux")]
pub const OPERATOR_GUIDE: &str =
    "https://tailscale.com/docs/reference/troubleshooting/linux/linux-operator-permission";

#[cfg(target_os = "linux")]
fn operator_arg(id: &[u8]) -> Result<String, &'static str> {
    std::str::from_utf8(id)
        .ok()
        .map(|s| s.strip_suffix('\n').unwrap_or(s))
        .filter(|s| !s.trim().is_empty() && !s.contains(char::is_control))
        .map(|s| format!("--operator={s}"))
        .ok_or("Could not identify the current Linux user.")
}

// Only called after an explicit click, independently of installation. Use
// system binaries, and leave authentication entirely to the OS.
#[cfg(target_os = "linux")]
pub fn request_operator() -> Result<(), &'static str> {
    use std::{
        path::Path,
        process::{Command, Stdio},
    };
    let client = ["/usr/bin/tailscale", "/usr/sbin/tailscale"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .ok_or("No system Tailscale installation found. See About operator access.")?;
    let id = Command::new("/usr/bin/id")
        .arg("-un")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .ok_or("Could not identify the current Linux user.")?;
    let operator = operator_arg(&id.stdout)?;
    let args = [client, "set", &operator];
    if Path::new("/usr/bin/pkexec").is_file() {
        let status = Command::new("/usr/bin/pkexec")
            .arg("--disable-internal-agent")
            .args(args)
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| "Could not open the administrator prompt.")?;
        return match status.code() {
            Some(0) => Ok(()),
            Some(126) => Err("Operator approval was canceled."),
            _ => Err("Operator access was not granted. See About operator access."),
        };
    }
    if Path::new("/usr/bin/sudo").is_file()
        && super::terminal(&[&["/usr/bin/sudo", "--"], args.as_slice()].concat())
    {
        return Ok(());
    }
    Err("Could not open the administrator prompt. See About operator access.")
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;
    use std::process::Command;

    #[cfg(target_os = "linux")]
    #[test]
    fn operator_uses_the_local_identity_as_one_argument() {
        assert_eq!(
            operator_arg(b"network-admin\n").unwrap(),
            "--operator=network-admin"
        );
        assert_eq!(
            operator_arg(b"Domain\\Jane Doe\n").unwrap(),
            "--operator=Domain\\Jane Doe"
        );
        for bad in [b"\n".as_slice(), b"one\ntwo\n", b"bad\0name", b"\xff"] {
            assert!(operator_arg(bad).is_err());
        }
    }

    #[test]
    fn failed_or_partial_download_is_never_run() {
        for (code, expected) in [(1, false), (0, true)] {
            let temp = tempfile::tempdir().unwrap();
            let marker = temp.path().join("started");
            let harness = format!(
                r#"
curl() {{
    printf '%s\n' '#!/bin/sh' 'test "$TRACK" = stable && touch "$RESULT"'
    return {code}
}}
{LINUX_SETUP}"#
            );
            let output = Command::new("/bin/sh")
                .args(["-c", &harness])
                .env("RESULT", &marker)
                .env("TRACK", "unstable")
                .output()
                .unwrap();
            assert_eq!(marker.is_file(), expected);
            assert_eq!(output.status.success(), expected);
        }
    }
}
