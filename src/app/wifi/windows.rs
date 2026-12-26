use super::{Radio, rate};
use crate::network::windows_wifi;

#[cfg(windows)]
pub(super) fn read() -> Result<Radio, &'static str> {
    let text = windows_wifi::interfaces()?;
    parse(&text).ok_or("No connected adapter could be read. Check Wi-Fi and location access. Localized netsh output may be unsupported.")
}

fn parse(text: &str) -> Option<Radio> {
    let mut r = Radio::default();
    for (k, v) in windows_wifi::connected(text, None)? {
        match k {
            "Name" => r.adapter = v.into(),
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
    (r.dbm.is_some() || r.quality.is_some()).then_some(r)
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
