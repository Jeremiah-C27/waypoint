#[cfg(not(windows))]
use crate::monitor::Op;
use crate::{
    app::lock::ui_locked,
    monitor::{Inventory, Monitor, State},
    network::{Verdict, tailscale},
    theme,
};
use eframe::egui::{Color32, Context, ViewportCommand};
#[cfg(not(windows))]
use ksni::blocking::TrayMethods;
#[cfg(windows)]
mod windows;
use std::sync::Arc;
#[cfg(not(windows))]
use std::sync::Weak;
#[cfg(windows)]
pub use windows::NativeTray;

pub fn app_icon(size: u32, status: Option<Color32>) -> Vec<u8> {
    crate::icon::pixels(size, status.map(|s| [s.r(), s.g(), s.b()]))
}

pub fn verdict_color(v: Option<&Verdict>) -> Color32 {
    match v {
        Some(Verdict::Online) => theme::SUCCESS,
        Some(Verdict::Degraded(_)) => theme::WARNING,
        Some(Verdict::Offline(_)) => theme::DANGER,
        None => theme::TEXT_3,
    }
}

pub fn verdict_text(v: Option<&Verdict>) -> &'static str {
    match v {
        Some(Verdict::Online) => "Online",
        Some(Verdict::Degraded(_)) => "Degraded",
        Some(Verdict::Offline(_)) => "Offline",
        None => "Checking",
    }
}

#[derive(Clone, Default, PartialEq)]
struct Snapshot {
    restricted: bool,
    status: String,
    color: [u8; 3],
    sites: Vec<(String, String, bool, bool)>,
    parallel: Vec<(String, String, bool)>,
    accounts: Option<tailscale::Snapshot>,
    destinations: Vec<crate::network::destination::Target>,
    changing: bool,
}

impl Snapshot {
    fn of(s: &State) -> Self {
        if ui_locked() {
            return Self {
                restricted: true,
                status: "App lock enabled".into(),
                color: crate::icon::CHECKING,
                ..Default::default()
            };
        }
        let mut status = verdict_text(s.verdict.as_ref()).to_owned();
        if let Some(Verdict::Degraded(why) | Verdict::Offline(why)) = &s.verdict {
            status = format!("{status} · {why}");
        }
        let active: Vec<_> = s.active().map(|a| a.name.clone()).collect();
        if !active.is_empty() {
            let kind = if matches!(s.inventory, Inventory::Ready) {
                "VPN".to_owned()
            } else if let Some(at) = s.inventory_checked {
                format!(
                    "VPN (last known · {})",
                    crate::network::format_ago(at.elapsed())
                )
            } else {
                "VPN (last known)".to_owned()
            };
            status = format!("{status} · {kind} {}", active.join(", "));
        }
        let accounts = s.tailscale.current().cloned();
        if let Some(t) = &accounts
            && let Some(account) = t.selected()
        {
            status = format!(
                "{status} · Tailscale {} ({})",
                account.name(),
                t.connection.label()
            );
        }
        let c = verdict_color(s.verdict.as_ref());
        Self {
            restricted: false,
            status,
            parallel: s.tailnet_menu.clone(),
            accounts,
            destinations: s.destinations.clone(),
            changing: s.changing,
            color: [c.r(), c.g(), c.b()],
            sites: s
                .sites
                .iter()
                .map(|x| {
                    (
                        x.uuid.clone(),
                        x.name.clone(),
                        x.active,
                        s.changing || !matches!(s.inventory, Inventory::Ready),
                    )
                })
                .collect(),
        }
    }
}

#[cfg(not(windows))]
struct Tray {
    ctx: Context,
    monitor: Weak<Monitor>,
    snap: Snapshot,
}

pub fn show_window(ctx: &Context) {
    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
    ctx.request_repaint();
}

pub fn quit(ctx: &Context, monitor: &Monitor) {
    monitor.lock().request_quit();
    show_window(ctx);
}

#[cfg(not(windows))]
impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "waypoint".into()
    }
    fn title(&self) -> String {
        "Waypoint".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let c = Color32::from_rgb(self.snap.color[0], self.snap.color[1], self.snap.color[2]);
        [22u32, 32, 48]
            .into_iter()
            .map(|size| {
                let rgba = app_icon(size, Some(c));
                let mut argb = Vec::with_capacity(rgba.len());
                for px in rgba.as_chunks::<4>().0 {
                    argb.extend_from_slice(&[px[3], px[0], px[1], px[2]]);
                }
                ksni::Icon {
                    width: size as i32,
                    height: size as i32,
                    data: argb,
                }
            })
            .collect()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: crate::DISPLAY_NAME.into(),
            description: self.snap.status.clone(),
            ..Default::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        show_window(&self.ctx);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let mut items: Vec<ksni::MenuItem<Self>> = vec![
            StandardItem {
                label: self.snap.status.clone(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
        ];
        if !self.snap.restricted && self.snap.sites.is_empty() {
            items.push(
                StandardItem {
                    label: "No saved VPNs".into(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        }
        for (uuid, name, active, busy) in self.snap.sites.iter().cloned() {
            items.push(
                CheckmarkItem {
                    label: name.replace('_', "__"),
                    checked: active,
                    enabled: !busy,
                    activate: Box::new(move |t: &mut Self| {
                        let op = if active {
                            Op::Disconnect(uuid.clone())
                        } else {
                            Op::Connect(uuid.clone())
                        };
                        detach(&t.monitor, move |m| {
                            m.op(op);
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        if let Some(accounts) = &self.snap.accounts {
            let mut children: Vec<MenuItem<Self>> = vec![
                StandardItem {
                    label: accounts.connection.label().into(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            ];
            for account in &accounts.accounts {
                let switch = accounts.switch_to(account);
                children.push(
                    CheckmarkItem {
                        label: account.label().replace('_', "__"),
                        checked: account.selected,
                        enabled: !account.selected && !self.snap.changing,
                        activate: Box::new(move |t: &mut Self| {
                            let request = switch.clone();
                            let ctx = t.ctx.clone();
                            detach(&t.monitor, move |m| {
                                m.request_switch(request);
                                show_window(&ctx);
                            });
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            items.push(MenuItem::Separator);
            items.push(
                SubMenu {
                    label: accounts.selected().map_or_else(
                        || "Tailscale".into(),
                        |a| format!("Tailscale · {}", a.name().replace('_', "__")),
                    ),
                    submenu: children,
                    ..Default::default()
                }
                .into(),
            );
        }
        if !self.snap.parallel.is_empty() {
            let submenu = self
                .snap
                .parallel
                .iter()
                .map(|(id, name, started)| {
                    let request = (id.clone(), !*started);
                    StandardItem {
                        label: format!(
                            "{} {}",
                            if *started { "Disconnect" } else { "Connect" },
                            name.replace('_', "__")
                        ),
                        activate: Box::new(move |t: &mut Self| {
                            if !ui_locked()
                                && let Some(m) = t.monitor.upgrade()
                            {
                                m.lock().tailnet_request = Some(request.clone());
                                show_window(&t.ctx);
                            }
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect();
            items.push(
                SubMenu {
                    label: "Waypoint tailnets".into(),
                    submenu,
                    ..Default::default()
                }
                .into(),
            );
        }
        if !self.snap.destinations.is_empty() {
            let mut submenu = Vec::new();
            for target in &self.snap.destinations {
                let target = target.clone();
                submenu.push(
                    StandardItem {
                        label: target.label().replace('_', "__"),
                        enabled: !self.snap.changing,
                        activate: Box::new(move |t: &mut Self| {
                            let target = target.clone();
                            let ctx = t.ctx.clone();
                            detach(&t.monitor, move |m| {
                                let mut state = m.lock();
                                if state.changing || !state.destinations.contains(&target) {
                                    return;
                                }
                                state.requested_destination = Some(target);
                                drop(state);
                                show_window(&ctx);
                            });
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            items.push(
                SubMenu {
                    label: "Check destination".into(),
                    submenu,
                    ..Default::default()
                }
                .into(),
            );
        }
        if !self.snap.restricted {
            items.push(
                StandardItem {
                    label: "Run checks".into(),
                    activate: Box::new(|t: &mut Self| detach(&t.monitor, |m| m.run_checks())),
                    ..Default::default()
                }
                .into(),
            );
        }
        items.extend([
            MenuItem::Separator,
            StandardItem {
                label: "Open Waypoint".into(),
                activate: Box::new(|t: &mut Self| show_window(&t.ctx)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Quit Waypoint".into(),
                activate: Box::new(|t: &mut Self| {
                    let ctx = t.ctx.clone();
                    if let Some(m) = t.monitor.upgrade() {
                        std::thread::spawn(move || quit(&ctx, &m));
                    }
                }),
                ..Default::default()
            }
            .into(),
        ]);
        items
    }
}

#[cfg(not(windows))]
fn detach(monitor: &Weak<Monitor>, f: impl FnOnce(&Arc<Monitor>) + Send + 'static) {
    if let Some(m) = monitor.upgrade() {
        std::thread::spawn(move || {
            if !ui_locked() {
                f(&m);
            }
        });
    }
}

#[cfg(not(windows))]
pub fn start(ctx: Context, monitor: &Arc<Monitor>) -> bool {
    let tray = Tray {
        ctx,
        monitor: Arc::downgrade(monitor),
        snap: Snapshot::of(&monitor.lock()),
    };
    let initial = tray.snap.clone();
    let Ok(handle) = tray.spawn() else {
        return false;
    };
    monitor.set_tray(true);
    let last = std::sync::Mutex::new(initial);
    *monitor.on_change.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Box::new(move |m: &Monitor| {
            let snap = Snapshot::of(&m.lock());
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if *last != snap {
                *last = snap.clone();
                handle.update(|t: &mut Tray| t.snap = snap);
            }
        }));
    // Initial checks can finish while the tray registers with D-Bus.
    monitor.publish();
    true
}

#[test]
fn route_changes_publish_disabled_vpn_actions_and_clear_the_old_verdict_immediately() {
    let monitor = Monitor::without_workers(Context::default());
    {
        let mut s = monitor.lock();
        s.inventory = Inventory::Ready;
        s.verdict = Some(Verdict::Online);
        s.sites.push(crate::network::Site {
            uuid: "a".into(),
            name: "Office".into(),
            kind: crate::network::VpnKind::Vpn,
            active: true,
            autoconnect: false,
            device: None,
        });
    }
    let (tx, rx) = std::sync::mpsc::channel();
    *monitor.on_change.lock().unwrap() = Some(Box::new(move |m| {
        tx.send(Snapshot::of(&m.lock())).unwrap();
    }));
    let change = monitor.begin_change(true).unwrap();
    let busy = rx.try_recv().unwrap();
    assert!(busy.changing && busy.sites[0].3);
    assert!(busy.status.starts_with("Checking"));
    drop(change);
    let ready = rx.try_recv().unwrap();
    assert!(!ready.changing && !ready.sites[0].3);
}
