//! Save a specific upstream WiFiman Desktop package. No installer is launched.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::NamedTempFile;

struct Package {
    name: &'static str,
    bytes: u64,
    hash: &'static str,
}

#[cfg(windows)]
const PACKAGE: Package = Package {
    name: "wifiman-desktop-1.3.3-amd64.exe",
    bytes: 18_109_912,
    hash: "9436ff398c08f165c49eeed0c8b9a92c5be59dacaa2fab20f08523fc76f15dac",
};
#[cfg(not(windows))]
const PACKAGE: Package = Package {
    name: "wifiman-desktop-1.3.3-amd64.deb",
    bytes: 27_320_682,
    hash: "a17ee010d18b59979ebb61c05a67e07581fba905e1a35046e6c2bfc616695b88",
};

const SAVE_ERROR: &str = "Cannot save WiFiman. Check the space and permissions in Downloads.";
const FETCH_ERROR: &str = "Could not download WiFiman from Ubiquiti. Check your connection or use the official downloads page.";

pub fn download() -> Result<PathBuf, &'static str> {
    if !cfg!(all(
        target_arch = "x86_64",
        any(windows, target_os = "linux")
    )) {
        return Err("Choose the right installer for this computer on the official downloads page.");
    }
    let user = directories::UserDirs::new().ok_or(SAVE_ERROR)?;
    let dir = user
        .download_dir()
        .filter(|dir| dir.is_absolute() && *dir != user.home_dir())
        .map_or_else(|| user.home_dir().join("Downloads"), Path::to_owned);
    fs::create_dir_all(&dir).map_err(|_| SAVE_ERROR)?;
    fetch(&dir)
}

pub fn show_folder(path: &Path) -> bool {
    let Some(folder) = path.parent().and_then(Path::to_str) else {
        return false;
    };
    #[cfg(windows)]
    return crate::system::open_windows("explorer", &[folder]);
    #[cfg(not(windows))]
    super::launch("xdg-open", &[folder])
}

fn fetch(root: &Path) -> Result<PathBuf, &'static str> {
    let output = NamedTempFile::new_in(root).map_err(|_| SAVE_ERROR)?;
    #[cfg(windows)]
    let mut cmd = Command::new(crate::system::executable("curl").ok_or(FETCH_ERROR)?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    #[cfg(not(windows))]
    let mut cmd = Command::new("curl");
    let status = cmd
        .args([
            "-q",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--fail",
            "--silent",
            "--location",
            "--max-redirs",
            "3",
            "--max-filesize",
            &PACKAGE.bytes.to_string(),
            "--max-time",
            "180",
            "--connect-timeout",
            "12",
            "--",
            &format!("https://desktop.wifiman.com/{}", PACKAGE.name),
        ])
        .stdin(Stdio::null())
        .stdout(output.reopen().map_err(|_| SAVE_ERROR)?)
        .stderr(Stdio::null())
        .status()
        .map_err(|_| FETCH_ERROR)?;
    if !status.success() {
        return Err(FETCH_ERROR);
    }
    finish(output, root, PACKAGE.name, PACKAGE.bytes, PACKAGE.hash)
}

fn verified(path: &Path, bytes: u64, expected: &str) -> bool {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == bytes) {
        return false;
    }
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut digest = Sha256::new();
    io::copy(&mut file.take(bytes + 1), &mut digest).is_ok_and(|n| n == bytes)
        && format!("{:x}", digest.finalize()) == expected
}

fn finish(
    mut file: NamedTempFile,
    root: &Path,
    name: &str,
    bytes: u64,
    hash: &str,
) -> Result<PathBuf, &'static str> {
    if !verified(file.path(), bytes, hash) {
        return Err(
            "WiFiman failed the size or SHA-256 check. The download was discarded. Check Ubiquiti’s downloads page.",
        );
    }
    #[cfg(windows)]
    {
        // Retain the Windows Internet zone on filesystems with alternate streams.
        use winsafe::{self as w, co};
        let mut flags = co::FILE_VOL::default();
        if let Some(path) = file.path().to_str()
            && let Ok(root) = w::GetVolumePathName(path)
            && w::GetVolumeInformation(Some(&root), None, None, None, Some(&mut flags), None)
                .is_ok()
            && flags.has(co::FILE_VOL::NAMED_STREAMS)
        {
            let mut zone = file.path().as_os_str().to_os_string();
            zone.push(":Zone.Identifier");
            fs::write(zone, "[ZoneTransfer]\r\nZoneId=3\r\n").map_err(|_| SAVE_ERROR)?;
        }
    }
    let (stem, extension) = name.rsplit_once('.').ok_or(SAVE_ERROR)?;
    for i in 0..1000 {
        let path = if i == 0 {
            root.join(name)
        } else {
            root.join(format!("{stem} ({i}).{extension}"))
        };
        match file.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                if verified(&path, bytes, hash) {
                    return Ok(path);
                }
                file = e.file;
            }
            Err(_) => return Err(SAVE_ERROR),
        }
    }
    Err(SAVE_ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn save(root: &Path, bytes: &[u8]) -> Result<PathBuf, &'static str> {
        let mut f = tempfile::NamedTempFile::new_in(root).unwrap();
        f.write_all(bytes).unwrap();
        finish(
            f,
            root,
            "wifiman.exe",
            3,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        )
    }

    #[test]
    fn incomplete_or_changed_package_never_appears_in_downloads() {
        let directory = tempfile::tempdir().unwrap();
        for input in [b"ab".as_slice(), b"bad", b"abcdef"] {
            assert!(save(directory.path(), input).is_err());
            assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn save_preserves_unrelated_files_and_reuses_identical_installer() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let previous = root.join("wifiman.exe");
        std::fs::write(&previous, b"old").unwrap();
        let path = save(root, b"abc").unwrap();
        assert_eq!(path, root.join("wifiman (1).exe"));
        assert_eq!(std::fs::read(&previous).unwrap(), b"old");
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        assert_eq!(save(root, b"abc").unwrap(), path);
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 2);
    }

    #[test]
    #[ignore = "downloads the official package into a temporary directory"]
    fn real_wifiman_desktop_package() {
        let directory = tempfile::tempdir().unwrap();
        let path = fetch(directory.path()).unwrap();
        assert!(path.is_file());
        assert!(verified(&path, PACKAGE.bytes, PACKAGE.hash));
        assert_eq!(path.file_name().unwrap(), PACKAGE.name);
    }
}
