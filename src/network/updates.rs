//! Verify the exact downloaded bytes against a build-time publisher fingerprint.
//! No user keyrings, automatic key lookups or executable URLs from the feed.
use std::{fs, path::Path};

fn valid_signature(status: &str, fingerprint: &str) -> bool {
    if fingerprint.len() != 40 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let mut verified = false;
    for line in status.lines().filter_map(|s| s.strip_prefix("[GNUPG:] ")) {
        let mut fields = line.split_ascii_whitespace();
        match fields.next() {
            Some("VALIDSIG") => {
                // The last field is the primary key, even when a signing subkey was used.
                let data: Vec<_> = fields.collect();
                if verified
                    || data.len() != 10
                    || !data[9].eq_ignore_ascii_case(fingerprint)
                    || !matches!(data[7], "8" | "9" | "10")
                    || data[8] != "00"
                {
                    return false;
                }
                verified = true;
            }
            Some(
                "BADSIG" | "ERRSIG" | "EXPSIG" | "EXPKEYSIG" | "REVKEYSIG" | "KEYEXPIRED"
                | "SIGEXPIRED" | "FAILURE",
            ) => return false,
            _ => {}
        }
    }
    verified
}

#[cfg(windows)]
fn gpg(args: &[&str]) -> Option<String> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    let exe = ["ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|root| Path::new(&root).join(r"GnuPG\bin\gpg.exe"))
        .find(|path| path.is_absolute() && path.is_file())?;
    let child = Command::new(exe)
        .creation_flags(0x08000000)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    super::finish("gpg", super::windows::output(child, 8))
        .ok()?
        .success("gpg")
        .ok()
}

#[cfg(not(windows))]
fn gpg(args: &[&str]) -> Option<String> {
    super::exec(8, "gpg", args).ok()?.success("gpg").ok()
}

fn verify(dir: &Path, fingerprint: &str) -> Option<String> {
    let home = dir.to_str()?;
    let ring = dir.join("release.gpg");
    let key = dir.join("waypoint.asc");
    let sig = dir.join("latest.json.asc");
    let feed = dir.join("latest.json");
    gpg(&[
        "--no-options",
        "--batch",
        "--homedir",
        home,
        "--dearmor",
        "--output",
        ring.to_str()?,
        key.to_str()?,
    ])?;
    let status = gpg(&[
        "--no-options",
        "--batch",
        "--homedir",
        home,
        "--no-default-keyring",
        "--keyring",
        ring.to_str()?,
        "--no-auto-key-retrieve",
        "--status-fd",
        "1",
        "--verify",
        sig.to_str()?,
        feed.to_str()?,
    ])?;
    if !valid_signature(&status, fingerprint) {
        return None;
    }
    fs::read_to_string(feed).ok()
}

pub fn release_feed(base: &str) -> Option<String> {
    let fingerprint = option_env!("WAYPOINT_RELEASE_FINGERPRINT")?;
    if !base.starts_with("https://") || fingerprint.is_empty() {
        return None;
    }
    let temp = tempfile::tempdir().ok()?;
    for name in ["latest.json", "latest.json.asc", "waypoint.asc"] {
        let path = temp.path().join(name);
        super::exec(
            12,
            "curl",
            &[
                "-q",
                "-fsS",
                "--proto",
                "=https",
                "--max-time",
                "10",
                "--max-filesize",
                "65536",
                "--output",
                path.to_str()?,
                "--url",
                &format!("{base}/{name}"),
            ],
        )
        .ok()?
        .success("curl")
        .ok()?;
        if !(1..=65536).contains(&fs::metadata(path).ok()?.len()) {
            return None;
        }
    }
    verify(temp.path(), fingerprint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_one_valid_binary_signature_from_pinned_primary() {
        let key = "A".repeat(40);
        let valid = format!(
            "[GNUPG:] VALIDSIG {} 2026-01-01 123 0 4 0 22 8 00 {key}\n",
            "B".repeat(40)
        );
        assert!(valid_signature(&valid, &key));
        assert!(!valid_signature(&valid, &"B".repeat(40)));
        assert!(!valid_signature(&valid.repeat(2), &key));
        assert!(!valid_signature(
            &format!("[GNUPG:] EXPKEYSIG x\n{valid}"),
            &key
        ));
        assert!(!valid_signature(&valid.replace("8 00", "8 01"), &key));
        assert!(!valid_signature("", &key));
    }
}
