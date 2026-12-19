pub mod installer;
#[cfg(windows)]
pub mod lbfo;
pub mod wifiman;
pub use wifiman::WiFiman;

use std::{
    path::PathBuf,
    process::{Command, Stdio},
};

#[cfg(windows)]
pub(crate) fn choose_file(
    title: &str,
    name: &str,
    pattern: &str,
) -> Result<Option<PathBuf>, String> {
    use winsafe::{self as w, co, prelude::*};
    let select = || -> w::HrResult<Option<PathBuf>> {
        let _com = w::CoInitializeEx(co::COINIT::APARTMENTTHREADED | co::COINIT::DISABLE_OLE1DDE)?;
        let dlg = w::CoCreateInstance::<w::IFileOpenDialog>(
            &co::CLSID::FileOpenDialog,
            None::<&w::IUnknown>,
            co::CLSCTX::INPROC_SERVER,
        )?;
        dlg.SetOptions(dlg.GetOptions()? | co::FOS::FORCEFILESYSTEM | co::FOS::FILEMUSTEXIST)?;
        dlg.SetTitle(title)?;
        dlg.SetFileTypes(&[(name, pattern)])?;
        if !dlg.Show(&w::HWND::NULL)? {
            return Ok(None);
        }
        Ok(Some(PathBuf::from(
            dlg.GetResult()?.GetDisplayName(co::SIGDN::FILESYSPATH)?,
        )))
    };
    select().map_err(|_| "Windows could not open the file picker.".to_owned())
}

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

#[cfg(windows)]
pub fn executable(bin: &str) -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("SystemRoot")?);
    let path = match bin {
        "iperf3" => {
            let installed =
                PathBuf::from(std::env::var_os("ProgramFiles")?).join(r"iperf3\iperf3.exe");
            if installed.is_file() {
                return Some(installed);
            }
            return std::env::split_paths(&std::env::var_os("PATH")?)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join("iperf3.exe"))
                .find(|path| path.is_file());
        }
        "tailscale" => {
            let installed =
                PathBuf::from(std::env::var_os("ProgramFiles")?).join(r"Tailscale\tailscale.exe");
            if installed.is_file() {
                return Some(installed);
            }
            return std::env::split_paths(&std::env::var_os("PATH")?)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join("tailscale.exe"))
                .find(|path| path.is_file());
        }
        "ssh" => root.join(r"System32\OpenSSH\ssh.exe"),
        "mstsc" => root.join(r"System32\mstsc.exe"),
        "explorer" => root.join("explorer.exe"),
        "powershell" => root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        "ping" | "curl" | "rasphone" | "control" => {
            root.join("System32").join(format!("{bin}.exe"))
        }
        _ => return None,
    };
    path.is_file().then_some(path)
}

#[cfg(windows)]
pub fn on_path(bin: &str) -> bool {
    executable(bin).is_some()
}

#[cfg(not(windows))]
pub fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(bin).is_file()))
}

#[cfg(not(windows))]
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

#[cfg(windows)]
fn open_windows(bin: &str, args: &[&str]) -> bool {
    executable(bin)
        .and_then(|path| path.to_str().map(|p| launch(p, args)))
        .unwrap_or(false)
}

#[cfg(windows)]
pub fn open_phonebook() -> bool {
    open_windows("rasphone", &[])
}

#[cfg(windows)]
pub fn open_adapters() -> bool {
    open_windows("control", &["ncpa.cpl"])
}

#[cfg(windows)]
pub fn edit_connections(_: Option<&str>) -> bool {
    open_windows("explorer", &["ms-settings:network-vpn"])
}

#[cfg(not(windows))]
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

#[cfg(windows)]
pub fn tailscale_terminal(action: &str) -> bool {
    let Some(exe) = executable("tailscale") else {
        return false;
    };
    if !matches!(action, "login" | "up") {
        return false;
    }
    console(&exe, &[action])
}

#[cfg(windows)]
fn console(exe: &std::path::Path, args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    match Command::new(exe)
        .args(args)
        .creation_flags(0x00000010)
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

#[cfg(not(windows))]
pub fn tailscale_terminal(action: &str) -> bool {
    matches!(action, "login" | "up") && terminal(&["tailscale", action])
}

#[cfg(not(windows))]
fn terminal(args: &[&str]) -> bool {
    [
        ("x-terminal-emulator", "-e"),
        ("gnome-terminal", "--"),
        ("konsole", "-e"),
        ("kgx", "--"),
        ("xfce4-terminal", "-x"),
        ("alacritty", "-e"),
        ("kitty", "--"),
        ("xterm", "-e"),
    ]
    .into_iter()
    .any(|(terminal, flag)| on_path(terminal) && launch(terminal, &[&[flag], args].concat()))
}

pub fn tailnet_client(service: &str, port: u16, alias: &str) -> bool {
    if service == "RDP" {
        let addr = format!("/v:127.0.0.1:{port}");
        #[cfg(windows)]
        return executable("mstsc")
            .and_then(|p| p.to_str().map(|s| launch(s, &[&addr])))
            .unwrap_or(false);
        #[cfg(not(windows))]
        return ["xfreerdp3", "xfreerdp"]
            .iter()
            .any(|s| on_path(s) && launch(s, &[&addr]));
    }
    if service != "SSH" {
        return false;
    }
    let bind = format!("HostKeyAlias={alias}");
    let port = port.to_string();
    let args = ["-o", &bind, "-p", &port, "127.0.0.1"];
    #[cfg(windows)]
    return executable("ssh").is_some_and(|p| console(&p, &args));
    #[cfg(not(windows))]
    return on_path("ssh") && terminal(&[&["ssh"][..], &args].concat());
}
