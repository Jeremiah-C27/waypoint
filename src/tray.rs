use crate::{
    monitor::{Monitor, Op, State},
    network::Verdict,
    theme,
};
use eframe::egui::{Color32, Context, ViewportCommand};
use ksni::blocking::TrayMethods;
use std::sync::{Arc, Weak};

pub fn app_icon(size: u32, status: Option<Color32>) -> Vec<u8> {
    let n = size as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let radius = n * 0.24;
    let seg = |px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32| {
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
    };
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let qx = (px - n / 2.).abs() - (n / 2. - radius);
            let qy = (py - n / 2.).abs() - (n / 2. - radius);
            let outside =
                (qx.max(0.).powi(2) + qy.max(0.).powi(2)).sqrt() + qx.max(qy).min(0.) - radius;
            let cover = (0.5 - outside).clamp(0., 1.);
            let mut c = [
                theme::ACCENT.r() as f32,
                theme::ACCENT.g() as f32,
                theme::ACCENT.b() as f32,
            ];
            let w = n * 0.085;
            let pts = [
                (0.24, 0.34),
                (0.37, 0.70),
                (0.5, 0.42),
                (0.63, 0.70),
                (0.76, 0.34),
            ];
            let d = pts
                .windows(2)
                .map(|p| seg(px, py, p[0].0 * n, p[0].1 * n, p[1].0 * n, p[1].1 * n))
                .fold(f32::MAX, f32::min);
            let ink = (w / 2. + 0.5 - d).clamp(0., 1.);
            for ch in &mut c {
                *ch = *ch * (1. - ink) + 255. * ink;
            }
            let mut alpha = cover;
            if let Some(s) = status {
                let (cx, cy, r) = (n * 0.8, n * 0.8, n * 0.2);
                let dd = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                let ring = (r + n * 0.06 + 0.5 - dd).clamp(0., 1.);
                let dot = (r + 0.5 - dd).clamp(0., 1.);
                for ch in &mut c {
                    *ch *= 1. - ring;
                }
                alpha = alpha.max(ring);
                let sc = [s.r() as f32, s.g() as f32, s.b() as f32];
                for (ch, v) in c.iter_mut().zip(sc) {
                    *ch = *ch * (1. - dot) + v * dot;
                }
            }
            out.extend_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8, (alpha * 255.) as u8]);
        }
    }
    out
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
    status: String,
    color: [u8; 3],
    sites: Vec<(String, String, bool, bool)>,
}

impl Snapshot {
    fn of(s: &State) -> Self {
        let mut status = verdict_text(s.verdict.as_ref()).to_owned();
        if let Some(Verdict::Degraded(why) | Verdict::Offline(why)) = &s.verdict {
            status = format!("{status} · {why}");
        }
        let active: Vec<_> = s.active().map(|a| a.name.clone()).collect();
        if !active.is_empty() {
            status = format!("{status} · VPN {}", active.join(", "));
        }
        let c = verdict_color(s.verdict.as_ref());
        Self {
            status,
            color: [c.r(), c.g(), c.b()],
            sites: s
                .sites
                .iter()
                .map(|x| {
                    (
                        x.uuid.clone(),
                        x.name.clone(),
                        x.active,
                        s.busy.contains(&x.uuid),
                    )
                })
                .collect(),
        }
    }
}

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
    monitor.lock().quitting = true;
    monitor.refresh();
    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(ViewportCommand::Close);
    ctx.request_repaint();
}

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
            title: "Waypoint".into(),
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
        if self.snap.sites.is_empty() {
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
        items.extend([
            MenuItem::Separator,
            StandardItem {
                label: "Run checks".into(),
                activate: Box::new(|t: &mut Self| detach(&t.monitor, |m| m.run_checks())),
                ..Default::default()
            }
            .into(),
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
                    detach(&t.monitor, move |m| quit(&ctx, m));
                }),
                ..Default::default()
            }
            .into(),
        ]);
        items
    }
}

fn detach(monitor: &Weak<Monitor>, f: impl FnOnce(&Arc<Monitor>) + Send + 'static) {
    if let Some(m) = monitor.upgrade() {
        std::thread::spawn(move || f(&m));
    }
}

pub fn start(ctx: Context, monitor: &Arc<Monitor>) -> bool {
    let tray = Tray {
        ctx,
        monitor: Arc::downgrade(monitor),
        snap: Snapshot::of(&monitor.lock()),
    };
    let Ok(handle) = tray.spawn() else {
        return false;
    };
    monitor.set_tray(true);
    let last = std::sync::Mutex::new(Snapshot::default());
    *monitor.on_change.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Box::new(move |m: &Monitor| {
            let snap = Snapshot::of(&m.lock());
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if *last != snap {
                *last = snap.clone();
                handle.update(|t: &mut Tray| t.snap = snap);
            }
        }));
    true
}
