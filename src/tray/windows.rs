use super::*;
use crate::{icon, network::destination::Target};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use trayicon::{Icon, MenuBuilder, MenuItem, TrayIcon, TrayIconBuilder};
use winsafe as win;

#[derive(Clone, PartialEq, Eq)]
enum Command {
    Show,
    Quit,
    Check,
    Switch(tailscale::Switch),
    Parallel(String, bool),
    Destination(Target),
}

pub struct NativeTray {
    icon: TrayIcon<Command>,
    snap: Snapshot,
    window: win::HWND,
}

fn status_icon(color: [u8; 3]) -> Option<Icon> {
    let bytes: &[u8] = match color {
        icon::ONLINE => include_bytes!(concat!(env!("OUT_DIR"), "/online.ico")),
        icon::DEGRADED => include_bytes!(concat!(env!("OUT_DIR"), "/degraded.ico")),
        icon::OFFLINE => include_bytes!(concat!(env!("OUT_DIR"), "/offline.ico")),
        _ => include_bytes!(concat!(env!("OUT_DIR"), "/checking.ico")),
    };
    Icon::from_buffer(bytes, Some(32), Some(32)).ok()
}

fn tooltip(s: &Snapshot) -> String {
    format!(
        "{} · {}",
        crate::DISPLAY_NAME,
        s.status.chars().take(96).collect::<String>()
    )
}

fn menu(s: &Snapshot) -> MenuBuilder<Command> {
    let item = |name: &str, disabled: bool, id| MenuItem::Item {
        id,
        name: name.replace('&', "&&"),
        disabled,
        icon: None,
    };
    let mut menu = MenuBuilder::new()
        .with(item(&s.status, true, Command::Show))
        .item("Open Waypoint", Command::Show);
    if s.restricted {
        return menu.item("Quit Waypoint", Command::Quit);
    }
    if let Some(ts) = &s.accounts
        && !ts.accounts.is_empty()
    {
        let mut sub = MenuBuilder::new();
        for account in &ts.accounts {
            sub = sub.with(MenuItem::Checkable {
                id: Command::Switch(ts.switch_to(account)),
                name: account.label().replace('&', "&&"),
                is_checked: account.selected,
                disabled: account.selected || s.changing,
                icon: None,
            });
        }
        menu = menu.submenu("Tailscale", sub);
    }
    if !s.parallel.is_empty() {
        let mut sub = MenuBuilder::new();
        for (id, name, active) in &s.parallel {
            sub = sub.with(item(
                &format!("{} {name}", if *active { "Disconnect" } else { "Connect" }),
                false,
                Command::Parallel(id.clone(), !*active),
            ));
        }
        menu = menu.submenu("Waypoint tailnets", sub);
    }
    if !s.destinations.is_empty() {
        let mut sub = MenuBuilder::new();
        for target in &s.destinations {
            sub = sub.with(item(
                &target.label(),
                s.changing,
                Command::Destination(target.clone()),
            ));
        }
        menu = menu.submenu("Check destination", sub);
    }
    menu.item("Run checks", Command::Check)
        .separator()
        .item("Quit Waypoint", Command::Quit)
}

fn app_window(id: isize) -> Option<win::HWND> {
    let mut found = None;
    let _ = win::EnumThreadWindows(win::GetCurrentThreadId(), |window| {
        if window.ptr() as isize == id {
            found = Some(window);
            return false;
        }
        true
    });
    found
}

// A hidden Win32 window may receive no paint messages. Wake the exact
// eframe window on its owning thread before scheduling an egui frame.
fn wake_window(id: isize) {
    if let Some(window) = app_window(id) {
        if window.IsIconic() {
            window.ShowWindow(win::co::SW::RESTORE);
        } else if !window.IsWindowVisible() {
            window.ShowWindow(win::co::SW::SHOW);
        }
        window.SetForegroundWindow();
    }
}

impl NativeTray {
    pub fn start(cc: &eframe::CreationContext<'_>, m: &Arc<Monitor>) -> Option<Self> {
        let RawWindowHandle::Win32(handle) = cc.window_handle().ok()?.as_raw() else {
            return None;
        };
        let id = handle.hwnd.get();
        let window = app_window(id)?;
        let ctx = cc.egui_ctx.clone();
        let snap = Snapshot::of(&m.lock());
        let weak = Arc::downgrade(m);
        // Each menu action carries the original account or target. Revalidate
        // it against the live list if the network changed with the menu open.
        let mut icon = TrayIconBuilder::new()
            .icon(status_icon(snap.color)?)
            .menu(menu(&snap))
            .on_click(Command::Show)
            .sender(move |command| {
                let Some(m) = weak.upgrade() else { return };
                if ui_locked() && !matches!(command, Command::Show | Command::Quit) {
                    return;
                }
                if !matches!(command, Command::Check) {
                    wake_window(id);
                }
                match command {
                    Command::Show => show_window(&ctx),
                    Command::Quit => quit(&ctx, &m),
                    Command::Check => m.run_checks(),
                    Command::Parallel(id, on) => {
                        m.lock().tailnet_request = Some((id.clone(), *on));
                        show_window(&ctx);
                    }
                    Command::Switch(request) => {
                        m.request_switch(request.clone());
                        show_window(&ctx);
                    }
                    Command::Destination(target) => {
                        let mut s = m.lock();
                        if s.changing || !s.destinations.contains(target) {
                            return;
                        }
                        s.requested_destination = Some(target.clone());
                        drop(s);
                        show_window(&ctx);
                    }
                }
            })
            .build()
            .ok()?;
        // Require a successful shell update before allowing close-to-tray.
        icon.set_tooltip(&tooltip(&snap)).ok()?;
        m.set_tray(true);
        Some(Self { icon, snap, window })
    }

    pub fn window_visible(&self) -> bool {
        self.window.IsWindowVisible()
    }

    pub fn update(&mut self, m: &Monitor) {
        let next = Snapshot::of(&m.lock());
        if self.snap == next {
            return;
        }
        if self.snap.color != next.color
            && let Some(icon) = status_icon(next.color)
        {
            let _ = self.icon.set_icon(&icon);
        }
        let _ = self.icon.set_tooltip(&tooltip(&next));
        let _ = self.icon.set_menu(&menu(&next));
        self.snap = next;
    }
}
