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
    pub review_day: u64,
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
            review_day: 0,
            interval: Interval::Min1,
            public_ip: false,
            onboarded: false,
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("com", "Astra", "Waypoint").map(|d| d.config_dir().to_owned())
}

pub(crate) fn create_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub mod privacy;
pub use privacy::{load_json, load_json as load_inventory, remove_inventory, save_json};

fn bool_of(v: &str) -> Option<bool> {
    match v {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

impl Settings {
    fn parse(text: &str) -> Option<Self> {
        let mut s = Self::default();
        let mut found = false;
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (k, v) = line.split_once('=')?;
            let (k, v) = (k.trim(), v.trim());
            match k {
                "review_day" => s.review_day = v.parse().ok()?,
                "sample_ms" => s.sample_rate = SampleRate::parse(v)?,
                "graph_seconds" => s.graph_history = History::parse(v)?,
                "close_to_tray" => s.close_to_tray = bool_of(v)?,
                "notifications" => s.notifications = bool_of(v)?,
                "public_ip" => s.public_ip = bool_of(v)?,
                "onboarded" => s.onboarded = bool_of(v)?,
                "check_interval" => s.interval = Interval::parse(v)?,
                _ => continue,
            }
            found = true;
        }
        found.then_some(s)
    }

    pub fn render(&self) -> String {
        format!(
            "close_to_tray={}\nnotifications={}\npublic_ip={}\nonboarded={}\ncheck_interval={}\nsample_ms={}\ngraph_seconds={}\nreview_day={}\n",
            self.close_to_tray,
            self.notifications,
            self.public_ip,
            self.onboarded,
            self.interval.key(),
            self.sample_rate.interval().as_millis(),
            self.graph_history.seconds(),
            self.review_day
        )
    }

    pub fn load() -> Result<Self, String> {
        Self::load_in(&config_dir().ok_or("No configuration directory")?)
    }

    pub(crate) fn load_in(dir: &std::path::Path) -> Result<Self, String> {
        let path = dir.join("settings.conf");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.to_string()),
            Ok(meta) if !meta.is_file() => return Err("Expected a settings.conf file.".into()),
            Ok(_) => {}
        }
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        Self::parse(&text).ok_or_else(|| "Check the format of settings.conf.".into())
    }

    pub fn save(&self, baseline: &Self) -> Result<Self, String> {
        let dir = config_dir().ok_or("No configuration directory")?;
        self.save_in(&dir, baseline)
    }

    pub(crate) fn save_in(&self, dir: &std::path::Path, baseline: &Self) -> Result<Self, String> {
        // A retry can come long after another window changed its preferences.
        // Carry forward only this window's edits since the last successful save.
        let _guard = privacy::lock(dir, ".settings.lock")?;
        let mut current = Self::load_in(dir)?;
        if self.sample_rate != baseline.sample_rate {
            current.sample_rate = self.sample_rate;
        }
        if self.graph_history != baseline.graph_history {
            current.graph_history = self.graph_history;
        }
        if self.close_to_tray != baseline.close_to_tray {
            current.close_to_tray = self.close_to_tray;
        }
        if self.notifications != baseline.notifications {
            current.notifications = self.notifications;
        }
        if self.review_day != baseline.review_day {
            current.review_day = self.review_day;
        }
        if self.interval != baseline.interval {
            current.interval = self.interval;
        }
        if self.public_ip != baseline.public_ip || self.onboarded != baseline.onboarded {
            current.public_ip = self.public_ip;
        } else if self.onboarded && !current.onboarded {
            // A reset or replacement file has no confirmed public IP choice.
            current.public_ip = false;
        }
        current.onboarded |= self.onboarded;
        privacy::write(dir, "settings.conf", current.render().as_bytes())?;
        Ok(current)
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

#[cfg(windows)]
pub fn follows_login(path: &str) -> bool {
    windows_registry::CURRENT_USER
        .open(RUN)
        .and_then(|k| k.get_string("Waypoint"))
        .is_ok_and(|value| windows_login(&value, path) == Login::Current)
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
            review_day: 20400,
            interval: Interval::Min5,
            public_ip: true,
            onboarded: true,
        };
        assert_eq!(
            Settings::parse(&format!("future=1\n{}", s.render())),
            Some(s)
        );
    }

    #[test]
    fn only_a_missing_settings_file_starts_fresh() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.conf");
        let first = Settings::load_in(root.path()).unwrap();
        assert!(!first.public_ip && !first.onboarded);
        for invalid in [
            b"public_ip=false\ncheck_interval=manual\n\xff".as_slice(),
            b"public_ip=true\ncheck_interval=bogus\n",
            b"onboarded",
            b"",
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(Settings::load_in(root.path()).is_err());
            assert_eq!(fs::read(&path).unwrap(), invalid);
        }
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(Settings::load_in(root.path()).is_err());
        fs::remove_dir(&path).unwrap();
        fs::write(&path, "public_ip=false\ncheck_interval=manual\n").unwrap();
        assert_eq!(
            Settings::load_in(root.path()).unwrap().interval,
            Interval::Manual
        );
    }

    #[test]
    fn saving_a_graph_edit_rechecks_a_replaced_settings_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.conf");
        let baseline = Settings {
            onboarded: true,
            public_ip: true,
            ..Settings::default()
        };
        let edited = Settings {
            graph_history: History::Long,
            ..baseline.clone()
        };
        fs::write(&path, "public_ip=invalid").unwrap();
        assert!(edited.save_in(dir.path(), &baseline).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "public_ip=invalid");
        fs::write(&path, "onboarded=false\npublic_ip=true").unwrap();
        let actual = edited.save_in(dir.path(), &baseline).unwrap();
        assert!(actual.onboarded && !actual.public_ip);
        assert_eq!(actual.graph_history, History::Long);
        assert_eq!(Settings::load_in(dir.path()).unwrap(), actual);
    }

    #[test]
    fn settings_replace_privately_without_reusing_another_writers_temp_file() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Waypoint");
        let mut settings = Settings::default();
        let saved = settings.save_in(&dir, &settings).unwrap();
        let path = dir.join("settings.conf");
        let other = dir.join("settings.conf.tmp");
        fs::write(&other, b"in progress").unwrap();
        settings.public_ip = true;
        settings.save_in(&dir, &saved).unwrap();
        assert_eq!(fs::read(other).unwrap(), b"in progress");
        assert_eq!(
            Settings::parse(&fs::read_to_string(&path).unwrap()),
            Some(settings)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for entry in [dir, path] {
                assert_eq!(fs::metadata(entry).unwrap().permissions().mode() & 0o077, 0);
            }
        }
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
