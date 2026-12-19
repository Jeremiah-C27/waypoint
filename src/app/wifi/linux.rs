use super::{Radio, rate};

#[cfg(not(windows))]
fn run(program: &str, args: &[&str]) -> Option<String> {
    let result = std::process::Command::new("/usr/bin/timeout")
        .args(["-k", "1", "2", program])
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).into_owned())
}

#[cfg(not(windows))]
pub(super) fn read() -> Result<Radio, &'static str> {
    let iw = ["/usr/sbin/iw", "/usr/bin/iw", "/sbin/iw"]
        .into_iter()
        .find(|p| std::path::Path::new(p).is_file());
    if let Some(iw) = iw
        && let Some(list) = run(iw, &["dev"])
    {
        for dev in list
            .lines()
            .filter_map(|s| s.trim().strip_prefix("Interface "))
            .take(4)
        {
            if let Some(link) = run(iw, &["dev", dev, "link"])
                && let Some(mut radio) = parse_link(dev, &link)
            {
                if let Some(survey) = run(iw, &["dev", dev, "survey", "dump"]) {
                    parse_survey(&mut radio, &survey);
                }
                return Ok(radio);
            }
        }
    }
    // NetworkManager's cached association only. Never trigger a scan.
    let args = [
        "-m",
        "multiline",
        "-t",
        "-e",
        "no",
        "-f",
        "ACTIVE,DEVICE,SSID,BSSID,FREQ,CHAN,SIGNAL,SECURITY",
        "device",
        "wifi",
        "list",
        "--rescan",
        "no",
    ];
    run("/usr/bin/nmcli", &args)
        .and_then(|s| parse_nm(&s))
        .ok_or("No wireless connection reported. Connect to Wi-Fi and check iw or NetworkManager.")
}

fn frequency(r: &mut Radio, mhz: u32) {
    r.mhz = Some(mhz);
    let (band, channel) = match mhz {
        2484 => ("2.4 GHz", 14),
        2412..=2472 => ("2.4 GHz", (mhz - 2407) / 5),
        5005..=5895 => ("5 GHz", (mhz - 5000) / 5),
        5935 => ("6 GHz", 2),
        5955..=7115 => ("6 GHz", (mhz - 5950) / 5),
        _ => return,
    };
    r.band = band.into();
    r.channel = Some(channel);
}

fn parse_nm(text: &str) -> Option<Radio> {
    let mut active = false;
    let mut r = Radio::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim_start();
        if k == "ACTIVE" {
            if active {
                break;
            }
            active = v == "yes";
        }
        if !active {
            continue;
        }
        match k {
            "DEVICE" => r.adapter = v.into(),
            "SSID" => r.ssid = v.into(),
            "BSSID" => r.bssid = v.into(),
            "FREQ" => {
                if let Some(freq) = number(v.split('.').next().unwrap_or_default()) {
                    frequency(&mut r, freq)
                }
            }
            "CHAN" => r.channel = v.parse().ok(),
            "SIGNAL" => r.quality = v.parse().ok().filter(|n| *n <= 100),
            "SECURITY" => r.security = v.into(),
            _ => {}
        }
    }
    r.quality.map(|_| r)
}

fn number<T: std::str::FromStr>(value: &str) -> Option<T> {
    value.split_whitespace().next()?.parse().ok()
}

fn parse_link(dev: &str, text: &str) -> Option<Radio> {
    let mut lines = text.lines();
    let bssid = lines
        .next()?
        .strip_prefix("Connected to ")?
        .split_whitespace()
        .next()?;
    let mut r = Radio {
        adapter: dev.into(),
        bssid: bssid.into(),
        ..Radio::default()
    };
    for line in lines {
        let Some((k, v)) = line.trim().split_once(':') else {
            continue;
        };
        match k {
            "SSID" => r.ssid = v.trim().into(),
            "freq" => {
                if let Some(freq) = number(v.split('.').next().unwrap_or_default()) {
                    frequency(&mut r, freq)
                }
            }
            "signal" => r.dbm = number(v).filter(|d| (-127..0).contains(d)),
            "rx bitrate" => r.rx = rate(v),
            "tx bitrate" => r.tx = rate(v),
            _ => {}
        }
    }
    r.dbm.map(|_| r)
}

fn parse_survey(r: &mut Radio, text: &str) {
    let mut active = None;
    let mut busy = None;
    let mut selected = false;
    for line in text.lines() {
        let Some((k, v)) = line.trim().split_once(':') else {
            continue;
        };
        if k == "frequency" {
            if selected {
                break;
            }
            selected = v.contains("[in use]") && r.mhz.is_some() && number(v) == r.mhz;
        }
        if selected {
            match k {
                "noise" => r.noise = number(v).filter(|d| (-127..0).contains(d)),
                "channel active time" => active = number(v),
                "channel busy time" => busy = number(v),
                _ => {}
            }
        }
    }
    r.survey = active.zip(busy);
}

#[cfg(not(windows))]
pub(super) use cache::Cache;

#[cfg(not(windows))]
mod cache {
    use super::super::{Context, Duration, Instant, Job, insights::Counts};
    use super::{Radio, occupancy, run};
    type Snapshot = (String, String, String, Counts);
    #[derive(Default)]
    pub(in crate::app::wifi) struct Cache {
        pending: Job<Snapshot>,
        snapshot: Option<Snapshot>,
        next: Option<Instant>,
    }
    impl Cache {
        fn matches(&self, r: &Radio) -> bool {
            self.snapshot.as_ref().is_some_and(|(dev, band, bssid, _)| {
                *dev == r.adapter && *band == r.band && *bssid == r.bssid
            })
        }
        pub(in crate::app::wifi) fn get(&self, r: &Radio) -> Option<&Counts> {
            if !self.matches(r) {
                return None;
            }
            self.snapshot
                .as_ref()
                .map(|s| &s.3)
                .filter(|c| !c.is_empty())
        }
        pub(in crate::app::wifi) fn tick(&mut self, ctx: &Context, r: &Radio, now: Instant) {
            if let Some(snapshot) = self.pending.poll() {
                self.snapshot = Some(snapshot);
                self.next = Some(now + Duration::from_secs(30));
            }
            if self.pending.busy() {
                ctx.request_repaint_after(Duration::from_millis(250));
                return;
            }
            if r.adapter.is_empty()
                || r.band.is_empty()
                || (self.matches(r) && self.next.is_some_and(|t| now < t))
            {
                return;
            }
            let dev = r.adapter.clone();
            let band = r.band.clone();
            let bssid = r.bssid.clone();
            self.pending.start(move || {
                // Ask for frequencies only. No neighboring names or hardware addresses.
                let args = [
                    "-t", "-f", "FREQ", "device", "wifi", "list", "ifname", &dev, "--rescan", "no",
                ];
                let counts = run("/usr/bin/nmcli", &args)
                    .map(|s| occupancy(&s, &band))
                    .unwrap_or_default();
                (dev, band, bssid, counts)
            });
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

fn occupancy(output: &str, band: &str) -> super::insights::Counts {
    let mut counts = super::insights::Counts::new();
    for freq in output.lines().filter_map(number) {
        let mut r = Radio::default();
        frequency(&mut r, freq);
        if r.band == band
            && let Some(ch) = r.channel
        {
            *counts.entry(ch).or_default() += 1;
        }
    }
    counts
}

#[test]
fn cached_channel_counts_separate_bands() {
    let c = occupancy("2412 MHz\n5955 MHz\n5180 MHz\n5180 MHz\nunknown\n", "5 GHz");
    assert_eq!(c.len(), 1);
    assert_eq!(c[&36], 2);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn associated_channel_and_rates_only() {
        let mut radio=parse_link("test","Connected to 01:02:03:04:05:06 (on test)\n SSID: test:1\n freq: 5180\n signal: -53 dBm\n tx bitrate: 866.7 MBit/s 80MHz").unwrap();
        parse_survey(
            &mut radio,
            "frequency: 2412 MHz\nnoise: -77 dBm\nfrequency: 5180 MHz [in use]\nnoise: -93 dBm\nchannel active time: 320 ms\nchannel busy time: 100 ms\nfrequency: 5200 MHz\nnoise: -10 dBm",
        );
        assert_eq!(radio.channel, Some(36));
        assert_eq!(radio.tx, Some(866.7));
        assert_eq!(radio.noise, Some(-93));
        assert_eq!(radio.survey, Some((320, 100)));
        assert!(parse_link("wlan0", "Not connected.").is_none());
    }
    #[test]
    fn nm_cached_connection_only() {
        let radio=parse_nm("ACTIVE:no\nSSID:skip\nACTIVE:yes\nSSID:home:lab\nBSSID:11:22:33:44:55:66\nFREQ:5955 MHz\nSIGNAL:84\nACTIVE:no\nSSID:skip").unwrap();
        assert_eq!(radio.ssid, "home:lab");
        assert_eq!(radio.bssid, "11:22:33:44:55:66");
        assert_eq!(radio.band, "6 GHz");
        assert_eq!(radio.channel, Some(1));
        assert_eq!(radio.quality, Some(84));
    }
}
