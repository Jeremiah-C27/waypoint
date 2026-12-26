//! Passive Windows association status shared by the monitor and Wi-Fi page.
#[cfg(windows)]
pub(crate) fn interfaces() -> Result<String, &'static str> {
    use std::{
        os::windows::process::CommandExt,
        path::PathBuf,
        process::{Command, Stdio},
    };
    let path =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows system folder unavailable.")?)
            .join(r"System32\netsh.exe");
    let out = Command::new(path)
        .args(["wlan", "show", "interfaces"])
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .and_then(|child| super::windows::output(child, 3))
        .map_err(|_| "Windows wireless status is unavailable.")?;
    let text = String::from_utf8_lossy(&out.stdout);
    check_status(&text, out.status.success())?;
    Ok(text.into_owned())
}

fn check_status(text: &str, success: bool) -> Result<(), &'static str> {
    if text.contains("location permission") || text.contains("Access is denied") {
        return Err(
            "Windows denied wireless details. Check Privacy & security → Location in Windows Settings.",
        );
    }
    if !success {
        return Err(
            "Windows could not read wireless status. Check WLAN AutoConfig and location access.",
        );
    }
    Ok(())
}

pub(crate) fn connected<'a>(
    text: &'a str,
    adapter: Option<&str>,
) -> Option<Vec<(&'a str, &'a str)>> {
    let mut fields = Vec::new();
    let mut selected = false;
    let mut connected = false;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if key == "Name" {
            if connected {
                break;
            }
            fields.clear();
            selected = !value.is_empty() && adapter.is_none_or(|name| name == value);
        }
        if selected {
            if key == "State" {
                connected = value.eq_ignore_ascii_case("connected");
            }
            fields.push((key, value));
        }
    }
    connected.then_some(fields)
}

fn ssid<'a>(text: &'a str, adapter: &str) -> Option<&'a str> {
    connected(text, Some(adapter))?
        .into_iter()
        .find_map(|(key, value)| (key == "SSID" && !value.is_empty()).then_some(value))
}

#[cfg(windows)]
pub(crate) fn current_ssid(adapter: &str) -> Option<String> {
    ssid(&interfaces().ok()?, adapter).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_connected_route_adapter_supplies_the_ssid() {
        let text = "Name : USB Wi-Fi\nState : connected\nSSID : Other\n\
                    Name : Wi-Fi\nState : connected\nBSSID : 01:02:03:04:05:06\nSSID : A:B\n\
                    Name : Wi-Fi 2\nState : disconnected\nSSID : Old";
        assert_eq!(ssid(text, "Wi-Fi"), Some("A:B"));
        assert_eq!(ssid(text, "Wi-Fi 2"), None);
        assert_eq!(ssid(text, "Missing"), None);
        assert_eq!(ssid("Name : A\nState : connected\nSSID :  ", "A"), None);
        assert_eq!(
            ssid("Name : A\nState : connected\nBSSID : 01:02", "A"),
            None
        );
    }

    #[test]
    fn denied_and_failed_status_reads_are_unavailable() {
        for (text, success) in [("Access is denied", false), ("location permission", true)] {
            assert!(
                check_status(text, success)
                    .unwrap_err()
                    .contains("Location")
            );
        }
        assert!(check_status("Name : A\nState : connected\nSSID : Partial", false).is_err());
    }
}
