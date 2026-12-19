//! Numeric Windows diagnostics only. Never display or persist raw SetupAPI
//! entries, which may contain local paths and unrelated device details.
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub(super) fn rejection(code: i32) -> Option<String> {
    // Decodes the confirmed-rollback result from waypoint-lbfo/setup.go.
    let tag = code as u32;
    let raw = match tag >> 16 {
        0x5a00 if tag as u16 != 0 => tag & 0xffff,
        0x5a04 | 0x5a07 | 0x5a09 | 0x5a0b | 0x5a0f => 0x80000000 | (tag & 0xffffff),
        0x5ae0 => 0xe0000000 | (tag & 0xffff),
        0x5aff if tag == 0x5affffff => 0xffffffff,
        _ => return None,
    };
    Some(format!(
        "Windows rejected LBFO (netcfg 0x{raw:08X}). Waypoint rolled back the staged changes. {}",
        advice(raw)
    ))
}

fn advice(code: u32) -> &'static str {
    let normalized = match code >> 16 {
        0xe000 => 0x800f0000 | (code & 0xffff),
        0x8007 => code & 0xffff,
        _ => code,
    };
    match normalized {
        2 | 3 | 0x800f020a => "Windows could not locate a required file or driver definition.",
        5 => "Windows denied access. Review the installation policy with your administrator.",
        0x8004a022 | 0x8004a024 => {
            "Windows network configuration is in use. Finish any other network setup first."
        }
        0x8004a025 | 0x8004a028 | 3010 => "Windows requires a restart before more network changes.",
        0x8004a026 => "An active remote access connection is blocking network changes.",
        0x8004a029 => {
            "Windows reached its network filter limit. Review existing network software with your administrator."
        }
        0x8004a02a => "A Hyper-V virtual switch is using this adapter.",
        0x8004a02b => "This network component already has an instance. Refresh the LBFO status.",
        0x800f022f => {
            "Windows could not find a signed catalog for this INF. Use a supported driver package."
        }
        0x800f0247 => {
            "Windows could not add this package to the driver store. Check the earlier SetupAPI error."
        }
        0x800f0248 | 0x800f0249 | 1260 => {
            "Installation is blocked by Windows policy. Ask your administrator to review the policy."
        }
        0x800f0234 | 0x800f024a | 0x800f0100 => {
            "This driver package is incompatible with the current system."
        }
        0x800f0240 | 0x800f0242 | 0x800f0243 | 0x800b0100 | 0x800b0109 | 0x80096010 | 577 => {
            "Windows did not accept the driver signature or trust chain. Use a supported signed package."
        }
        _ => "Check the LBFO entry in the Windows SetupAPI logs for more detail.",
    }
}

#[derive(Default)]
struct Entry {
    time: String,
    exit: Option<u32>,
    detail: Option<u32>,
}

fn hex_code(line: &str) -> Option<u32> {
    line.split("0x").skip(1).find_map(|s| {
        let end = s.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(s.len());
        if !(1..=8).contains(&end) {
            return None;
        }
        u32::from_str_radix(&s[..end], 16).ok()
    })
}

fn timestamp(line: &str) -> Option<String> {
    let s = line
        .split_ascii_whitespace()
        .find(|s| s.len() == 10 && s.as_bytes()[4] == b'/')?;
    let time = line.split_once(s)?.1.trim_start().get(..8)?;
    let value = format!("{s} {time}");
    value
        .bytes()
        .zip(b"0000/00/00 00:00:00")
        .all(|(a, b)| {
            if *b == b'0' {
                a.is_ascii_digit()
            } else {
                a == *b
            }
        })
        .then_some(value)
}

// Only completed sections naming the LBFO provider can supersede each
// other. A later successful section clears a previous failure.
fn latest(text: &str) -> Option<Entry> {
    let mut entry = None;
    let mut last = None;
    let mut matches = false;
    for raw in text.lines() {
        let line = raw.trim().to_ascii_lowercase();
        if line.starts_with(">>>") && line[3..].trim_start().starts_with('[') {
            entry = Some(Entry::default());
            matches = false;
        }
        let Some(section) = entry.as_mut() else {
            continue;
        };
        if line.starts_with(">>>") && line.contains("section start") {
            section.time = timestamp(&line).unwrap_or_default();
        }
        if line
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|word| matches!(word, "mslbfoprovider" | "ms_lbfo"))
        {
            matches = true;
        }
        if line.starts_with("!!!") && section.detail.is_none() {
            section.detail = hex_code(&line).filter(|n| *n != 0);
        }
        if line.starts_with("<<<") && line.contains("[exit status") {
            section.exit = if line.contains("success") {
                Some(0)
            } else {
                hex_code(&line)
            };
            let result = entry.take();
            if matches {
                last = result;
            }
        }
    }
    last
}

fn read_tail(path: &Path) -> io::Result<Option<Entry>> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    let mut file = File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(LIMIT) & !1;
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.take(LIMIT + 2).read_to_end(&mut buf)?;
    let is_wide =
        buf.starts_with(&[0xff, 0xfe]) || buf.windows(4).take(1024).any(|s| s == b"\r\0\n\0");
    if is_wide {
        let words = buf
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>();
        Ok(latest(
            String::from_utf16_lossy(&words).trim_start_matches('\u{feff}'),
        ))
    } else {
        Ok(latest(
            String::from_utf8_lossy(&buf).trim_start_matches('\u{feff}'),
        ))
    }
}

pub(super) fn last_setup() -> String {
    let Some(root) = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.to_string_lossy().as_bytes().get(1) == Some(&b':'))
    else {
        return "Could not locate the Windows setup logs.".into();
    };
    report(&root.join("INF"))
}

fn report(dir: &Path) -> String {
    let mut readable = false;
    let last = ["setupapi.dev.log", "setupapi.app.log"]
        .into_iter()
        .filter_map(|name| {
            let section = read_tail(&dir.join(name)).ok()?;
            readable = true;
            section
        })
        .max_by(|a, b| a.time.cmp(&b.time));
    let Some(entry) = last else {
        return if readable {
            "No completed LBFO entry was found in the recent SetupAPI logs. No settings were changed."
        } else {
            "Windows setup logs were unavailable. Check read permissions for the Windows INF folder."
        }.into();
    };
    let title = if entry.time.is_empty() {
        "Latest LBFO setup entry".to_owned()
    } else {
        format!("LBFO setup on {}", entry.time)
    };
    match (entry.exit, entry.detail) {
        (Some(0), _) => {
            format!("{title} recorded success. Refresh to check the current provider status.")
        }
        (Some(exit), Some(detail)) if exit != detail => format!(
            "{title} failed with 0x{exit:08X}. Earlier error 0x{detail:08X}. {}",
            advice(detail)
        ),
        (Some(code), _) | (_, Some(code)) => {
            format!("{title} reported 0x{code:08X}. {}", advice(code))
        }
        _ => format!(
            "{title} contained no numeric error. Refresh to check the current provider status."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_status_is_accepted_only_after_confirmed_rollback() {
        for (tag, code) in [
            (0x5a000005, "00000005"),
            (0x5a0f022f, "800F022F"),
            (0x5ae00247, "E0000247"),
            (0x5a04a024, "8004A024"),
            (0x5affffff, "FFFFFFFF"),
        ] {
            let message = rejection(tag).unwrap();
            assert!(message.contains(code) && message.contains("rolled back"));
        }
        for raw in [0, 12, 13, -1, 0x5a000000, 0x5a123456, 0xc0000005_u32 as i32] {
            assert!(rejection(raw).is_none());
        }
    }

    #[test]
    fn log_only_reports_completed_lbfo_sections_and_hides_paths() {
        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path().join("setupapi.dev.log");
        let bad = ">>>  [Driver package - C:\\Users\\private\\mslbfoprovider.inf]\r\n>>>  Section start 2026/12/18 01:00:01.900\r\n!!! sig: Error 0xe000022f\r\n<<<  Section end 2026/12/18 01:00:02\r\n<<<  [Exit status: FAILURE(0xe0000247)]\r\n";
        let unrelated = ">>> [network - other_ms_lbfo]\r\n>>> Section start 2026/12/18 01:00:03\r\n<<< [Exit status: FAILURE(0x80070005)]\r\n";
        let partial = ">>> [Install ms_lbfo]\r\n!!! Error 0x80070123\r\n";
        std::fs::write(
            &dev,
            format!("{}\n{bad}{unrelated}{partial}", "x".repeat(2 * 1024 * 1024)),
        )
        .unwrap();
        let text = report(dir.path());
        assert!(
            text.contains("2026/12/18 01:00:01")
                && text.contains("E0000247")
                && text.contains("E000022F")
                && text.contains("signed catalog"),
            "{text}"
        );
        assert!(!text.contains("private") && !text.contains("8007"));
        let success = "\u{feff}>>> [Device Install - MS_LBFO]\r\n>>> 2026/12/18 01:02:09.111: Section start\r\n!!! sig: first attempt 0x80070005\r\n<<< [Exit Status(0x00000000)]\r\n";
        let wide = success
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        std::fs::write(dir.path().join("setupapi.app.log"), wide).unwrap();
        let text = report(dir.path());
        assert!(text.contains("success") && !text.contains("0x"), "{text}");
        assert!(latest(unrelated).is_none() && latest(partial).is_none());
    }
}
