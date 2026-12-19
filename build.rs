#![forbid(unsafe_code)]

#[path = "src/icon.rs"]
mod icon;

use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return Ok(());
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let path = out.join("waypoint.ico");
    for (name, color) in [
        ("online", icon::ONLINE),
        ("offline", icon::OFFLINE),
        ("degraded", icon::DEGRADED),
        ("checking", icon::CHECKING),
    ] {
        let mut tray = ico::IconDir::new(ico::ResourceType::Icon);
        let image = ico::IconImage::from_rgba_data(32, 32, icon::pixels(32, Some(color)));
        tray.add_entry(ico::IconDirEntry::encode(&image)?);
        tray.write(fs::File::create(out.join(format!("{name}.ico")))?)?;
    }
    let mut icons = ico::IconDir::new(ico::ResourceType::Icon);
    for n in [16, 24, 32, 48, 64, 128, 256] {
        let image = ico::IconImage::from_rgba_data(n, n, icon::pixels(n, None));
        icons.add_entry(ico::IconDirEntry::encode(&image)?);
    }
    icons.write(fs::File::create(&path)?)?;
    winresource::WindowsResource::new()
        .set_icon(&path.to_string_lossy())
        .set("FileDescription", "Waypoint Desktop")
        .set("ProductName", "Waypoint")
        .set("OriginalFilename", "waypoint.exe")
        .compile()
}
