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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SampleRate {
    Fast,
    Quarter,
    Half,
    #[default]
    Second,
}

impl SampleRate {
    pub fn interval(self) -> std::time::Duration {
        std::time::Duration::from_millis(match self {
            Self::Fast => 100,
            Self::Quarter => 250,
            Self::Half => 500,
            Self::Second => 1000,
        })
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "100" => Some(Self::Fast),
            "250" => Some(Self::Quarter),
            "500" => Some(Self::Half),
            "1000" => Some(Self::Second),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum History {
    Short,
    #[default]
    Minute,
    Long,
}

impl History {
    pub fn seconds(self) -> u64 {
        match self {
            Self::Short => 15,
            Self::Minute => 60,
            Self::Long => 300,
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "15" => Some(Self::Short),
            "60" => Some(Self::Minute),
            "300" => Some(Self::Long),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub sample_rate: SampleRate,
    pub graph_history: History,
    pub close_to_tray: bool,
    pub notifications: bool,
    pub interval: Interval,
    pub public_ip: bool,
    pub onboarded: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sample_rate: SampleRate::Quarter,
            graph_history: History::default(),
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

pub fn load_inventory<T: serde::de::DeserializeOwned + Default>(file: &str) -> Result<T, String> {
    let path = config_dir().ok_or("No configuration directory")?.join(file);
    match fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() || m.len() > 24 * 1024 * 1024 => {
            return Err("Invalid inventory cache".into());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(e.to_string()),
        _ => {}
    }
    load_json(file)
}
pub fn remove_inventory(file: &str) -> Result<(), String> {
    match fs::remove_file(config_dir().ok_or("No configuration directory")?.join(file)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

pub fn load_json<T: serde::de::DeserializeOwned + Default>(file: &str) -> Result<T, String> {
    let dir = config_dir().ok_or("No configuration directory")?;
    let bytes = match fs::read(dir.join(file)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(format!("Cannot read {file}. {e}")),
    };
    serde_json::from_slice(&bytes)
        .map_err(|_| format!("Cannot read {file}. Check its format before saving changes."))
}

pub fn save_json<T: serde::Serialize + ?Sized>(file: &str, data: &T) -> Result<(), String> {
    let dir = config_dir().ok_or("No configuration directory")?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut tmp, data).map_err(|e| e.to_string())?;
    tmp.as_file().sync_all().map_err(|e| e.to_string())?;
    tmp.persist(dir.join(file)).map_err(|e| e.to_string())?;
    Ok(())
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
                "sample_ms" => s.sample_rate = SampleRate::parse(v).unwrap_or(s.sample_rate),
                "graph_seconds" => s.graph_history = History::parse(v).unwrap_or(s.graph_history),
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
            "close_to_tray={}\nnotifications={}\npublic_ip={}\nonboarded={}\ncheck_interval={}\nsample_ms={}\ngraph_seconds={}\n",
            self.close_to_tray,
            self.notifications,
            self.public_ip,
            self.onboarded,
            self.interval.key(),
            self.sample_rate.interval().as_millis(),
            self.graph_history.seconds()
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

#[cfg(not(windows))]
fn autostart_file() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.config_dir().join("autostart/waypoint.desktop"))
}

#[cfg(any(not(windows), test))]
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Login {
    Off,
    Current,
    Different,
    Unreadable,
}

#[cfg(any(not(windows), test))]
fn desktop_login(entry: &str, exe: &str) -> Login {
    let mut lines = entry
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.starts_with('['));
    if lines
        .clone()
        .any(|line| matches!(line, "Hidden=true" | "X-GNOME-Autostart-enabled=false"))
    {
        return Login::Off;
    }
    let expected = autostart_entry(exe);
    let command = |line: &&str| line.starts_with("Exec=");
    if lines.find(command) == expected.lines().find(command) {
        Login::Current
    } else {
        Login::Different
    }
}

#[cfg(not(windows))]
pub fn start_at_login() -> Login {
    let Some(path) = autostart_file() else {
        return Login::Unreadable;
    };
    match fs::read_to_string(path) {
        Ok(entry) => std::env::current_exe()
            .ok()
            .as_deref()
            .and_then(|path| path.to_str())
            .map_or(Login::Unreadable, |exe| desktop_login(&entry, exe)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Login::Off,
        Err(_) => Login::Unreadable,
    }
}

#[cfg(not(windows))]
pub fn set_start_at_login(on: bool) -> Result<(), String> {
    let path = autostart_file().ok_or("No configuration directory")?;
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = exe.to_str().ok_or("Executable path is not valid UTF-8")?;
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        let mut tmp =
            tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut tmp, autostart_entry(exe).as_bytes())
            .map_err(|e| e.to_string())?;
        tmp.persist(path).map(|_| ()).map_err(|e| e.to_string())
    } else {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

#[cfg(windows)]
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(any(windows, test))]
fn windows_command(exe: &str) -> String {
    format!(r#""{exe}" --hidden"#)
}

#[cfg(any(windows, test))]
fn windows_login(value: &str, exe: &str) -> Login {
    if value.trim().is_empty() {
        Login::Off
    } else if value.trim().eq_ignore_ascii_case(&windows_command(exe)) {
        Login::Current
    } else {
        Login::Different
    }
}

#[cfg(windows)]
pub fn start_at_login() -> Login {
    match windows_registry::CURRENT_USER
        .open(RUN)
        .and_then(|key| key.get_string("Waypoint"))
    {
        Ok(value) => std::env::current_exe()
            .ok()
            .as_deref()
            .and_then(|path| path.to_str())
            .map_or(Login::Unreadable, |exe| windows_login(&value, exe)),
        // HRESULT_FROM_WIN32 for a missing value or key.
        Err(e) if matches!(e.code().0 as u32, 0x80070002 | 0x80070003) => Login::Off,
        Err(_) => Login::Unreadable,
    }
}

#[cfg(windows)]
pub fn set_start_at_login(on: bool) -> Result<(), String> {
    let key = windows_registry::CURRENT_USER
        .create(RUN)
        .map_err(|e| e.to_string())?;
    if on {
        let path = std::env::current_exe().map_err(|e| e.to_string())?;
        let path = path
            .to_str()
            .ok_or("The app path cannot be represented as text.")?;
        key.set_string("Waypoint", windows_command(path))
            .map_err(|e| e.to_string())
    } else if start_at_login() != Login::Off {
        key.remove_value("Waypoint").map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_ignore_unknown() {
        let s = Settings {
            sample_rate: SampleRate::Fast,
            graph_history: History::Long,
            close_to_tray: false,
            notifications: false,
            interval: Interval::Min5,
            public_ip: false,
            onboarded: true,
        };
        assert_eq!(Settings::parse(&s.render()), s);
        let p = Settings::parse(
            "sample_ms=0\ngraph_seconds=100000\ncheck_interval=bogus\nfuture=1\nnotifications=maybe\n",
        );
        assert_eq!(p, Settings::default());
    }

    #[test]
    fn autostart_quotes_exec_path() {
        let e = autostart_entry("/opt/my apps/way\"point$1%u\\x");
        assert!(e.contains(r#"Exec="/opt/my apps/way\\"point\\$1%%u\\\\x" --hidden"#));
    }

    #[test]
    fn login_distinguishes_two_extracted_windows_copies() {
        let current = r"C:\Apps\Waypoint-0.2.0\waypoint.exe";
        assert_eq!(windows_login("", current), Login::Off);
        assert_eq!(
            windows_login(&windows_command(current), current),
            Login::Current
        );
        assert_eq!(
            windows_login(r#""c:\apps\waypoint-0.2.0\WAYPOINT.EXE" --hidden"#, current),
            Login::Current
        );
        for different in [
            r#""C:\Apps\Waypoint\waypoint.exe" --hidden"#,
            r#""C:\Apps\Waypoint-0.2.0\waypoint.exe" --other"#,
        ] {
            assert_eq!(windows_login(different, current), Login::Different);
        }
    }

    #[test]
    fn login_checks_the_linux_exec_line_and_disabled_entries() {
        let current = "/home/user/VPN% tools/Waypoint-0.2.0/waypoint";
        let entry = autostart_entry(current);
        assert_eq!(desktop_login(&entry, current), Login::Current);
        assert_eq!(desktop_login(&entry, "/opt/waypoint"), Login::Different);
        assert_eq!(
            desktop_login(&(entry.clone() + "Hidden=true\n"), current),
            Login::Off
        );
        assert_eq!(
            desktop_login(&entry.replace("enabled=true", "enabled=false"), current),
            Login::Off
        );
        assert_eq!(desktop_login("Name=Waypoint\n", current), Login::Different);
    }
}
