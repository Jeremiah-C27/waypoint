use std::{fs, path::PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Interval {
    Manual,
    Secs30,
    Min1,
    Min5,
}

impl Interval {
    pub fn secs(self) -> Option<u64> {
        match self {
            Self::Manual => None,
            Self::Secs30 => Some(30),
            Self::Min1 => Some(60),
            Self::Min5 => Some(300),
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Secs30 => "30",
            Self::Min1 => "60",
            Self::Min5 => "300",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        [Self::Manual, Self::Secs30, Self::Min1, Self::Min5]
            .into_iter()
            .find(|i| i.key() == s)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub close_to_tray: bool,
    pub notifications: bool,
    pub interval: Interval,
    pub public_ip: bool,
    pub onboarded: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            notifications: true,
            interval: Interval::Min1,
            public_ip: true,
            onboarded: false,
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("com", "Astra", "Waypoint").map(|d| d.config_dir().to_owned())
}

fn bool_of(v: &str) -> Option<bool> {
    match v {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

impl Settings {
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "close_to_tray" => s.close_to_tray = bool_of(v).unwrap_or(s.close_to_tray),
                "notifications" => s.notifications = bool_of(v).unwrap_or(s.notifications),
                "public_ip" => s.public_ip = bool_of(v).unwrap_or(s.public_ip),
                "onboarded" => s.onboarded = bool_of(v).unwrap_or(s.onboarded),
                "check_interval" => s.interval = Interval::parse(v).unwrap_or(s.interval),
                _ => {}
            }
        }
        s
    }

    pub fn render(&self) -> String {
        format!(
            "close_to_tray={}\nnotifications={}\npublic_ip={}\nonboarded={}\ncheck_interval={}\n",
            self.close_to_tray,
            self.notifications,
            self.public_ip,
            self.onboarded,
            self.interval.key()
        )
    }

    pub fn load() -> Self {
        config_dir()
            .and_then(|d| fs::read_to_string(d.join("settings.conf")).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = config_dir().ok_or("No configuration directory")?;
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let tmp = dir.join("settings.conf.tmp");
        fs::write(&tmp, self.render()).map_err(|e| e.to_string())?;
        fs::rename(tmp, dir.join("settings.conf")).map_err(|e| e.to_string())
    }
}

fn autostart_file() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.config_dir().join("autostart/waypoint.desktop"))
}

pub fn autostart_entry(exe: &str) -> String {
    let mut quoted = String::from("\"");
    for c in exe.chars() {
        match c {
            '"' | '`' | '$' => {
                quoted.push_str("\\\\");
                quoted.push(c);
            }
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    format!(
        "[Desktop Entry]\nType=Application\nName=Waypoint\nComment=Network monitor and VPN switcher\nExec={quoted} --hidden\nIcon=network-vpn\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

pub fn start_at_login() -> bool {
    autostart_file().is_some_and(|p| p.exists())
}

pub fn set_start_at_login(on: bool) -> Result<(), String> {
    let path = autostart_file().ok_or("No configuration directory")?;
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = exe.to_str().ok_or("Executable path is not valid UTF-8")?;
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        fs::write(&path, autostart_entry(exe)).map_err(|e| e.to_string())
    } else {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_ignore_unknown() {
        let s = Settings {
            close_to_tray: false,
            notifications: false,
            interval: Interval::Min5,
            public_ip: false,
            onboarded: true,
        };
        assert_eq!(Settings::parse(&s.render()), s);
        let p = Settings::parse("check_interval=bogus\nfuture=1\nnotifications=maybe\n");
        assert_eq!(p, Settings::default());
    }

    #[test]
    fn autostart_quotes_exec_path() {
        let e = autostart_entry("/opt/my apps/way\"point$1%u\\x");
        assert!(e.contains(r#"Exec="/opt/my apps/way\\"point\\$1%%u\\\\x" --hidden"#));
    }
}
