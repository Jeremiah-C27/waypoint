use super::{Radio, rate};

#[cfg(windows)]
pub(super) fn read() -> Result<Radio, &'static str> {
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
        .and_then(|child| crate::network::windows::output(child, 3))
        .map_err(|_| "Windows wireless status is unavailable.")?;
    let text = String::from_utf8_lossy(&out.stdout);
    if text.contains("location permission") || text.contains("Access is denied") {
        return Err(
            "Windows denied wireless details. Check Privacy & security → Location in Windows Settings.",
        );
    }
    if !out.status.success() {
        return Err(
            "Windows could not read wireless status. Check WLAN AutoConfig and location access.",
        );
    }
    parse(&text).ok_or("No connected adapter could be read. Check Wi-Fi and location access. Localized netsh output may be unsupported.")
}

fn parse(text: &str) -> Option<Radio> {
    let mut r = Radio::default();
    let mut connected = false;
    for line in text.lines() {
        let Some((k, v)) = line.trim().split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "Name" => {
                if connected {
                    break;
                }
                r = Radio {
                    adapter: v.into(),
                    ..Radio::default()
                };
            }
            "State" => connected = v.eq_ignore_ascii_case("connected"),
            "SSID" => r.ssid = v.into(),
            "AP BSSID" | "BSSID" => r.bssid = v.into(),
            "Band" => r.band = v.into(),
            "Channel" => r.channel = v.parse().ok(),
            "Signal" => r.quality = v.trim_end_matches('%').parse().ok().filter(|n| *n <= 100),
            "Rssi" | "RSSI" => {
                r.dbm = v
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse().ok())
                    .filter(|d| (-127..0).contains(d))
            }
            "Authentication" => r.security = v.into(),
            "Radio type" => r.protocol = v.into(),
            "Receive rate (Mbps)" => r.rx = rate(v),
            "Transmit rate (Mbps)" => r.tx = rate(v),
            _ => {}
        }
    }
    (connected && (r.dbm.is_some() || r.quality.is_some())).then_some(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connected_adapter_only() {
        let sample = "Name : A\nState : disconnected\nName : B\nState : connected\nSSID : A:B\nAP BSSID : 01:02:03:04:05:06\nBand : 6 GHz\nChannel : 5\nSignal : 97%\nReceive rate (Mbps) : 866,7\nRssi : -53\nName : C\nState : disconnected";
        let r = parse(sample).unwrap();
        assert_eq!(r.adapter, "B");
        assert_eq!(r.ssid, "A:B");
        assert_eq!(r.band, "6 GHz");
        assert_eq!(r.dbm, Some(-53));
        assert_eq!(r.quality, Some(97));
        assert_eq!(r.rx, Some(866.7));
        assert!(parse("Name : Wi-Fi\nState : disconnected").is_none());
    }
}
