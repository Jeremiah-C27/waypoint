#![forbid(unsafe_code)]
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
mod app;
mod chart;
mod config;
#[cfg(windows)]
mod handoff;
mod icon;
mod monitor;
mod network;
mod palette;
mod system;
mod teaming;
mod theme;
mod tray;
#[cfg(feature = "dev-vault")]
mod vault;
mod widgets;

use eframe::egui::{IconData, ViewportBuilder};

const DISPLAY_NAME: &str = concat!("Waypoint ", env!("CARGO_PKG_VERSION"));

fn main() -> eframe::Result<()> {
    network::pineapple::handle_confirmation();
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let dev_vault = flag("--dev-vault") || std::env::var_os("WAYPOINT_DEV_VAULT").is_some();
    let hidden = flag("--hidden");
    #[cfg(windows)]
    let Some(launch) = handoff::begin(hidden, flag("--prepare-update")) else {
        return Ok(());
    };
    #[cfg(windows)]
    let events = app::NativeEvents::default();
    eframe::run_native(
        "Waypoint",
        eframe::NativeOptions {
            #[cfg(windows)]
            event_loop_builder: Some(events.clone().hook()),
            viewport: ViewportBuilder::default()
                .with_title("Waypoint")
                .with_app_id("waypoint")
                .with_decorations(!cfg!(windows))
                .with_icon(IconData {
                    rgba: tray::app_icon(64, None),
                    width: 64,
                    height: 64,
                })
                .with_inner_size([1180., 780.])
                .with_min_inner_size([760., 540.]),
            ..Default::default()
        },
        Box::new(move |cc| {
            let app = app::Desktop::new(cc, dev_vault, hidden);
            #[cfg(windows)]
            drop(launch);
            #[cfg(windows)]
            let app = events.attach(app, cc.egui_ctx.clone());
            Ok(Box::new(app))
        }),
    )
}
