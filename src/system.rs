use std::{
    path::PathBuf,
    process::{Command, Stdio},
};

pub fn launch(bin: &str, args: &[&str]) -> bool {
    match Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

pub fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(bin).is_file()))
}

fn application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(b) = directories::BaseDirs::new() {
        dirs.push(b.data_dir().join("applications"));
        dirs.push(b.data_dir().join("flatpak/exports/share/applications"));
    }
    let system =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(
        system
            .split(':')
            .filter(|s| !s.is_empty())
            .map(|s| PathBuf::from(s).join("applications")),
    );
    dirs.push("/var/lib/flatpak/exports/share/applications".into());
    dirs
}

pub fn wifiman_id() -> Option<String> {
    for dir in application_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.to_lowercase().contains("wifiman") && name.ends_with(".desktop") {
                return Some(name.trim_end_matches(".desktop").to_owned());
            }
        }
    }
    None
}

pub fn open_wifiman(id: &str) -> bool {
    launch("gtk-launch", &[id])
}

pub fn edit_connections(uuid: Option<&str>) -> bool {
    match uuid {
        Some(u) => launch("nm-connection-editor", &["--edit", u]),
        None => launch("nm-connection-editor", &[]),
    }
}

pub fn pick_file() -> Option<PathBuf> {
    let out = if on_path("zenity") {
        Command::new("zenity")
            .args([
                "--file-selection",
                "--title=Import WireGuard configuration",
                "--file-filter=WireGuard (*.conf) | *.conf",
            ])
            .stdin(Stdio::null())
            .output()
            .ok()?
    } else if on_path("kdialog") {
        Command::new("kdialog")
            .args(["--getopenfilename", ".", "*.conf"])
            .stdin(Stdio::null())
            .output()
            .ok()?
    } else {
        return None;
    };
    let path = String::from_utf8(out.stdout).ok()?;
    let path = path.trim();
    (out.status.success() && !path.is_empty()).then(|| PathBuf::from(path))
}

pub fn file_picker_available() -> bool {
    on_path("zenity") || on_path("kdialog")
}

pub fn copy_to_clipboard(ctx: &eframe::egui::Context, text: &str) {
    ctx.copy_text(text.to_owned());
}

pub fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}
