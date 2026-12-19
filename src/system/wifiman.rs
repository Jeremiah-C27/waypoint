pub mod download;

use super::launch;
#[cfg(not(windows))]
use super::{application_dirs, on_path};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WiFiman(PathBuf);

#[cfg(any(windows, test))]
const EXECUTABLES: &[&str] = &["wifiman-desktop.exe", "WiFiman Desktop.exe", "WiFiman.exe"];

#[cfg(any(windows, test))]
fn windows_app(path: PathBuf) -> Option<WiFiman> {
    if !path.is_absolute()
        || !path.file_name().is_some_and(|file| {
            EXECUTABLES
                .iter()
                .any(|name| file.eq_ignore_ascii_case(name))
        })
    {
        return None;
    }
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
    {
        return None;
    }
    path.is_file().then_some(WiFiman(path))
}

#[cfg(any(windows, test))]
fn windows_folder(dir: &Path) -> Option<WiFiman> {
    EXECUTABLES
        .iter()
        .find_map(|name| windows_app(dir.join(name)))
}

// DisplayIcon can include an icon index. Protocol handlers can also include
// arguments. Extract only a recognized local executable, never a command line.
#[cfg(any(windows, test))]
fn registered(value: &str) -> Option<WiFiman> {
    let value = value.trim();
    let path = if let Some(rest) = value.strip_prefix('"') {
        rest.split_once('"')?.0
    } else {
        value
            .rsplit_once(',')
            .filter(|(_, suffix)| suffix.trim().parse::<i32>().is_ok())
            .map_or(value, |(p, _)| p)
    };
    windows_app(PathBuf::from(path))
}

#[cfg(windows)]
const CHOICE: &str = "wifiman-app.json";

#[cfg(windows)]
impl WiFiman {
    pub fn find() -> Option<Self> {
        if let Ok(Some(path)) = crate::config::load_json::<Option<PathBuf>>(CHOICE)
            && let Some(client) = windows_app(path)
        {
            return Some(client);
        }
        Self::automatic()
    }

    fn automatic() -> Option<Self> {
        for hive in [
            windows_registry::LOCAL_MACHINE,
            windows_registry::CURRENT_USER,
        ] {
            for prefix in [r"SOFTWARE", r"SOFTWARE\WOW6432Node"] {
                let base = format!(r"{prefix}\Microsoft\Windows\CurrentVersion");
                for product in ["WiFiman Desktop", "wifiman-desktop", "WiFiman"] {
                    if let Ok(key) = hive.open(format!(r"{base}\Uninstall\{product}")) {
                        if let Ok(location) = key.get_string("InstallLocation")
                            && let Some(app) =
                                windows_folder(Path::new(location.trim().trim_matches('"')))
                        {
                            return Some(app);
                        }
                        if let Ok(icon) = key.get_string("DisplayIcon")
                            && let Some(app) = registered(&icon)
                        {
                            return Some(app);
                        }
                    }
                }
                for file in EXECUTABLES {
                    if let Ok(value) = hive
                        .open(format!(r"{base}\App Paths\{file}"))
                        .and_then(|k| k.get_string(""))
                        && let Some(app) = registered(&value)
                    {
                        return Some(app);
                    }
                }
            }
            if let Ok(value) = hive
                .open(r"Software\Classes\wifiman-desktop-dl\shell\open\command")
                .and_then(|k| k.get_string(""))
                && let Some(app) = registered(&value)
            {
                return Some(app);
            }
        }
        [
            "ProgramW6432",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "LOCALAPPDATA",
        ]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .flat_map(|root| {
            [
                "WiFiman Desktop",
                "wifiman-desktop",
                "WiFiman",
                r"Programs\WiFiman Desktop",
                r"Programs\wifiman-desktop",
                r"Ubiquiti\WiFiman Desktop",
            ]
            .map(|dir| root.join(dir))
        })
        .find_map(|dir| windows_folder(&dir))
    }

    pub fn choose() -> Result<Option<Self>, String> {
        let Some(path) = super::choose_file(
            "Locate WiFiman Desktop",
            "WiFiman Desktop",
            &EXECUTABLES.join(";"),
        )?
        else {
            return Ok(None);
        };
        let app = windows_app(path)
            .ok_or("Select the WiFiman Desktop application, not its installer or service.")?;
        crate::config::save_json(CHOICE, app.path())?;
        Ok(Some(app))
    }
}

impl WiFiman {
    #[cfg(not(windows))]
    pub fn find() -> Option<Self> {
        if on_path("gio") || on_path("gtk-launch") {
            for dir in application_dirs().into_iter().filter(|p| p.is_absolute()) {
                let Ok(entries) = std::fs::read_dir(dir) else {
                    continue;
                };
                for e in entries.flatten() {
                    let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                    if matches!(
                        name.as_str(),
                        "wi-fiman-desktop.desktop"
                            | "wifiman-desktop.desktop"
                            | "wifiman.desktop"
                            | "wifiman desktop.desktop"
                            | "com.ui.wifiman.desktop"
                            | "com.ubnt.wifiman-desktop.desktop"
                    ) && e.path().is_file()
                    {
                        return Some(Self(e.path()));
                    }
                }
            }
        }
        [
            "/opt/WiFiman Desktop/wifiman-desktop",
            "/opt/wifiman-desktop/wifiman-desktop",
            "/usr/bin/wifiman-desktop",
            "/usr/bin/wi-fiman-desktop",
            "/usr/local/bin/wifiman-desktop",
        ]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .map(Self)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn open(&self) -> bool {
        let Some(path) = self.0.to_str() else {
            return false;
        };
        #[cfg(not(windows))]
        if path.ends_with(".desktop") {
            return (on_path("gio") && launch("gio", &["launch", path]))
                || self
                    .0
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|id| launch("gtk-launch", &[id]));
        }
        launch(path, &[])
    }
}

#[cfg(test)]
mod wifiman_detection_tests {
    use super::*;
    #[test]
    fn desktop_133_app_is_detected_without_app_paths() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("WiFiman Desktop");
        std::fs::create_dir(&dir).unwrap();
        for name in [
            "wifiman-desktopd.exe",
            "uninstall.exe",
            "wifiman-desktop-1.3.3-amd64.exe",
        ] {
            std::fs::write(dir.join(name), []).unwrap();
        }
        assert!(windows_folder(&dir).is_none());
        let old = dir.join("WiFiman Desktop.exe");
        std::fs::write(&old, []).unwrap();
        assert_eq!(windows_folder(&dir).unwrap().path(), old);
        let executable = dir.join("wifiman-desktop.exe");
        std::fs::write(&executable, []).unwrap();
        assert_eq!(windows_folder(&dir).unwrap().path(), executable);
        for suffix in ["", ",0", ",-1", " \"%1\""] {
            let registration = format!("\"{}\"{suffix}", executable.display());
            assert_eq!(registered(&registration).unwrap().path(), executable);
        }
        assert!(registered("wifiman-desktop.exe").is_none());
        assert!(
            registered(&format!(
                "\"{}\",0",
                dir.join("wifiman-desktopd.exe").display()
            ))
            .is_none()
        );
    }
}
