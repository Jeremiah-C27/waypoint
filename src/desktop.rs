use super::*;
use network::{Job, Link, Report, Site, Traffic};
use std::process::{Command, Stdio};

const CYAN: Color32 = rgb(91, 204, 212);
const PANEL: Color32 = rgb(25, 26, 31);
const SIDEBAR: f32 = 223.;

#[derive(Default)]
pub struct Desktop {
    lab: Option<App>,
    link: Link,
    traffic: Traffic,
    monitor: Job<Link>,
    inventory: Job<Option<Vec<Site>>>,
    operation: Job<&'static str>,
    probe: Job<Report>,
    report: Option<(Report, Instant)>,
    sites: Option<Vec<Site>>,
    selected: Option<String>,
    pending: Option<Site>,
    last: Option<Instant>,
    status: &'static str,
    filter: String,
    active_only: bool,
}

fn fit(ui: &Ui, rect: Rect, text: &str, size: f32, color: Color32) {
    let galley = ui.painter().layout(
        text.to_owned(),
        FontId::proportional(size),
        color,
        f32::INFINITY,
    );
    ui.painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .galley(
            pos2(rect.left(), rect.center().y - galley.size().y / 2.),
            galley,
            color,
        );
}
fn tag(ui: &Ui, r: Rect, s: &str, c: Color32) {
    ui.painter().rect_filled(r, 5, c.gamma_multiply(0.13));
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        s,
        FontId::proportional(12.),
        c,
    );
}
fn panel(ui: &Ui, r: Rect) {
    ui.painter().rect_filled(r, 9, PANEL);
    ui.painter()
        .rect_stroke(r, 9, Stroke::new(1_f32, LINE), StrokeKind::Inside);
}
fn launch(bin: &str, args: &[&str]) -> bool {
    if let Ok(mut cmd) = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        std::thread::spawn(move || {
            let _ = cmd.wait();
        });
        return true;
    }
    false
}
fn wifiman() -> &'static str {
    for id in ["wifiman-desktop", "wifiman", "WiFiman"] {
        if Command::new("gtk-launch")
            .arg(id)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return "Opened WiFiman. Choose Teleport there.";
        }
    }
    "WiFiman launcher unavailable. Open WiFiman Desktop for Teleport."
}

fn speed(rate: f32) -> String {
    if rate < 1. {
        format!("{:.1} Kbps", rate * 1000.)
    } else {
        format!("{rate:.1} Mbps")
    }
}

fn plot(ui: &Ui, r: Rect, traffic: &Traffic) {
    let p = ui.painter();
    let now = Instant::now();
    let peak = traffic
        .samples
        .iter()
        .flat_map(|(_, values)| values)
        .copied()
        .fold(0.001_f32, f32::max);
    for i in 0..=3 {
        let y = r.top() + r.height() * i as f32 / 3.;
        line(ui, r.left(), y, r.right());
    }
    for (index, color) in [LILAC, CYAN].into_iter().enumerate() {
        let pts: Vec<_> = traffic
            .samples
            .iter()
            .rev()
            .map(|(t, s)| {
                pos2(
                    r.right() - now.duration_since(*t).as_secs_f32().min(60.) * r.width() / 60.,
                    r.bottom() - s[index] * r.height() / peak,
                )
            })
            .collect();
        for pair in pts.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            p.add(Shape::convex_polygon(
                vec![a, b, pos2(b.x, r.bottom()), pos2(a.x, r.bottom())],
                color.gamma_multiply(0.08),
                Stroke::NONE,
            ));
        }
        if let Some(last) = pts.first() {
            p.circle_filled(*last, 3., color);
        }
        p.add(Shape::line(pts, Stroke::new(1.8_f32, color)));
    }
    if let Some(pos) = ui.ctx().pointer_hover_pos().filter(|pt| r.contains(*pt)) {
        let age = 60. * (r.right() - pos.x) / r.width();
        if let Some((_, v)) = traffic
            .samples
            .iter()
            .find(|(at, _)| (now.duration_since(*at).as_secs_f32() - age).abs() < 0.75)
        {
            p.vline(pos.x, r.y_range(), Stroke::new(1_f32, DIM));
            let x = (pos.x + 10.).min(r.right() - 252.);
            p.rect_filled(area(x, r.top() + 4., 252., 26.), 5, HOVER);
            label(
                ui,
                x + 9.,
                r.top() + 17.,
                &format!("Down {}   /   Up {}", speed(v[0]), speed(v[1])),
                13.,
                WHITE,
            );
        }
    }
    label(ui, r.left(), r.bottom() + 17., "60s ago", 11., DIM);
    label(ui, r.center().x - 12., r.bottom() + 17., "30s", 11., DIM);
    label(ui, r.right() - 25., r.bottom() + 17., "Now", 11., DIM);
}

impl Desktop {
    fn update_jobs(&mut self) {
        if let Some(next) = self.monitor.poll() {
            if self.link.device != next.device || self.link.gateway != next.gateway {
                self.report = None;
                self.traffic = Traffic::default();
                self.probe = Job::default();
            }
            self.link = next;
        }
        if let Some(sites) = self.inventory.poll() {
            if let Some(expected) = self.pending.as_ref()
                && !sites.as_ref().is_some_and(|rows| rows.contains(expected))
            {
                self.pending = None;
                self.status = "Profile changed. Review the current state.";
            }
            self.sites = sites;
        }
        if let Some(result) = self.operation.poll() {
            self.status = result;
            self.last = None;
            self.inventory = Job::default();
        }
        if let Some(report) = self.probe.poll() {
            self.report = Some((report, Instant::now()));
        }
        if self
            .last
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            self.last = Some(Instant::now());
            self.monitor.start(network::link);
            self.inventory.start(network::profiles);
        }
        self.traffic.sample(&self.link.device);
    }
    fn select(&mut self, id: Option<String>) {
        self.selected = id;
        self.pending = None;
        self.status = "";
    }
    fn sidebar(&mut self, ui: &mut Ui, h: f32) {
        let p = ui.painter().clone();
        p.rect_filled(area(0., 0., SIDEBAR, h), 0, SIDE);
        p.vline(SIDEBAR, 0. ..=h, Stroke::new(1_f32, LINE));
        logo(ui, 16., 14.);
        label(ui, 53., 27., "Waypoint", 17., WHITE);
        let search = area(12., 63., 199., 30.);
        p.rect_filled(search, 6, BG);
        icon(ui, 22., 70., "search", DIM);
        let field = ui.put(
            area(43., 67., 125., 22.),
            TextEdit::singleline(&mut self.filter)
                .hint_text("Find a site")
                .frame(false)
                .text_color(WHITE),
        );
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
            self.active_only = false;
            field.request_focus();
        }
        if self.filter.is_empty() {
            label(ui, 172., 78., "Ctrl K", 11., DIM);
        } else if action(ui, area(184., 66., 23., 24.), "×", false) {
            self.filter.clear();
        }
        let rows = self.sites.as_deref().unwrap_or_default();
        let count = rows.iter().filter(|s| s.active).count();
        let mut change = None;
        for (i, title) in ["Overview", "Active VPNs"].iter().enumerate() {
            let r = area(12., 110. + i as f32 * 36., 199., 32.);
            let resp = ui
                .interact(r, ui.id().with(title), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let chosen = self.selected.is_none() && self.active_only == (i == 1);
            if chosen || resp.hovered() {
                p.rect_filled(r, 6, if chosen { rgb(50, 48, 68) } else { HOVER });
            }
            icon(
                ui,
                23.,
                r.top() + 8.,
                if i == 0 { "session" } else { "pair" },
                if chosen { LILAC } else { DIM },
            );
            label(
                ui,
                51.,
                r.center().y,
                title,
                14.,
                if chosen { WHITE } else { DIM },
            );
            if i == 1 {
                label(ui, 187., r.center().y, &count.to_string(), 12., DIM);
            }
            if resp.clicked() {
                self.active_only = i == 1;
                self.filter.clear();
                change = Some(None);
            }
        }
        line(ui, 15., 193., 208.);
        label(
            ui,
            21.,
            215.,
            if self.active_only {
                "ACTIVE"
            } else {
                "VPN SITES"
            },
            11.,
            DIM,
        );
        if action(ui, area(178., 202., 30., 25.), "+", false) {
            self.status = if launch("nm-connection-editor", &[]) {
                "Manage profiles in NetworkManager"
            } else {
                "Open your system VPN settings to add a profile"
            };
        }
        let query = self.filter.to_lowercase();
        let visible: Vec<_> = rows
            .iter()
            .filter(|s| (!self.active_only || s.active) && s.name.to_lowercase().contains(&query))
            .collect();
        let navigation = ui.input(|i| {
            if i.key_pressed(Key::ArrowDown) {
                1
            } else if i.key_pressed(Key::ArrowUp) {
                -1
            } else {
                0
            }
        });
        if !visible.is_empty()
            && (navigation != 0 || (field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))))
        {
            let idx = visible
                .iter()
                .position(|s| Some(&s.uuid) == self.selected.as_ref())
                .map_or(0, |n| {
                    (n as i32 + navigation).rem_euclid(visible.len() as i32) as usize
                });
            change = Some(Some(visible[idx].uuid.clone()));
        }
        ui.scope_builder(
            UiBuilder::new().max_rect(area(12., 238., 199., h - 380.)),
            |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.;
                    if visible.is_empty() {
                        ui.label(if !query.is_empty() {
                            "No matching profiles"
                        } else if self.active_only {
                            "No active VPNs"
                        } else {
                            "No saved VPNs"
                        });
                    }
                    for site in visible {
                        let (r, response) = ui.allocate_exact_size(vec2(195., 34.), Sense::click());
                        let selected = self.selected.as_ref() == Some(&site.uuid);
                        if selected || response.hovered() {
                            ui.painter().rect_filled(
                                r,
                                6,
                                if selected { rgb(50, 48, 68) } else { HOVER },
                            );
                        }
                        ui.painter().circle_filled(
                            r.left_center() + vec2(17., 0.),
                            4.,
                            if site.active {
                                GREEN
                            } else {
                                rgb(100, 103, 114)
                            },
                        );
                        fit(ui, r.shrink2(vec2(32., 0.)), &site.name, 14., WHITE);
                        if response.clicked() {
                            change = Some(Some(site.uuid.clone()));
                        }
                        if navigation != 0 && selected {
                            response.scroll_to_me(None);
                        }
                        response
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(format!(
                                "{} · {} · {}",
                                site.name, site.kind, site.uuid
                            ));
                    }
                });
            },
        );
        if let Some(id) = change {
            self.select(id);
        }
        line(ui, 15., h - 132., 208.);
        label(ui, 20., h - 110., "TOOLS", 11., DIM);
        if action(
            ui,
            area(14., h - 92., 194., 32.),
            "Teleport in WiFiman  ↗",
            false,
        ) {
            self.operation.start(wifiman);
        }
        if action(ui, area(14., h - 51., 194., 32.), "Vault sandbox", false) {
            self.lab = Some(App::default());
        }
    }
    fn content(&mut self, ui: &mut Ui, w: f32, h: f32) {
        let left = SIDEBAR + ((w - SIDEBAR - 956.) / 2.).max(30.);
        let right = w - (left - SIDEBAR);
        let width = right - left;
        let rows = self.sites.as_deref().unwrap_or_default();
        let active = rows.iter().filter(|s| s.active).count();
        let mut selected = rows
            .iter()
            .find(|s| Some(&s.uuid) == self.selected.as_ref())
            .cloned();
        label(ui, SIDEBAR + 24., 26., "Network", 14., DIM);
        label(ui, SIDEBAR + 95., 26., "/", 14., DIM);
        label(
            ui,
            SIDEBAR + 116.,
            26.,
            if self.selected.is_some() {
                "VPN site"
            } else if self.active_only {
                "Active VPNs"
            } else {
                "Overview"
            },
            14.,
            WHITE,
        );
        if action(ui, area(w - 99., 12., 78., 28.), "Refresh", false) {
            self.last = None;
        }
        line(ui, SIDEBAR, 52., w);
        if self.selected.is_some() && selected.is_none() {
            label(ui, left, 100., "Site unavailable", 24., WHITE);
            label(
                ui,
                left,
                144.,
                "Refresh the profile list or return to Overview.",
                14.,
                DIM,
            );
            return;
        }
        if let Some(site) = selected.take() {
            fit(
                ui,
                area(left, 73., width - 166., 42.),
                &site.name,
                25.,
                WHITE,
            );
            label(
                ui,
                left,
                132.,
                &format!("{}    /    NetworkManager", site.kind),
                14.,
                DIM,
            );
            let title = if site.active { "Disconnect" } else { "Connect" };
            if self.operation.busy() {
                label(ui, right - 112., 96., "Working…", 14., LILAC);
            } else if self.pending.as_ref() != Some(&site)
                && action(ui, area(right - 115., 79., 115., 33.), title, true)
            {
                self.pending = Some(site.clone());
                return;
            }
            if self.pending.as_ref() == Some(&site) {
                panel(ui, area(left, 156., width, 82.));
                label(
                    ui,
                    left + 16.,
                    177.,
                    if site.active {
                        "Disconnect this VPN? Existing sessions may close."
                    } else {
                        "Activate this profile? Your routes and DNS may change."
                    },
                    14.,
                    WHITE,
                );
                if action(ui, area(right - 220., 196., 84., 30.), "Cancel", false) {
                    self.pending = None;
                    return;
                }
                if action(ui, area(right - 126., 196., 110., 30.), "Confirm", true) {
                    self.pending = None;
                    self.status = "Requesting NetworkManager change…";
                    self.operation.start(move || network::toggle(site));
                }
                return;
            }
            panel(ui, area(left, 158., width, 94.));
            label(ui, left + 18., 182., "VPN status", 13., DIM);
            tag(
                ui,
                area(left + 14., 203., 109., 25.),
                if site.active { "Active" } else { "Inactive" },
                if site.active { GREEN } else { DIM },
            );
            label(ui, left + 161., 182., "Profile ID", 13., DIM);
            label(ui, left + 161., 215., &site.uuid, 14., WHITE);
        } else if self.active_only {
            label(ui, left, 97., "Active VPNs", 26., WHITE);
            label(
                ui,
                left,
                136.,
                &format!("{active} active   /   {} saved", rows.len()),
                14.,
                DIM,
            );
            if active == 0 {
                label(
                    ui,
                    left,
                    192.,
                    "Select Overview to see all saved profiles.",
                    15.,
                    DIM,
                );
            }
            let mut next = None;
            ui.scope_builder(
                UiBuilder::new().max_rect(area(left, 166., width, h - 235.)),
                |ui| {
                    ScrollArea::vertical().show(ui, |ui| {
                        for s in rows.iter().filter(|s| s.active) {
                            let (r, response) =
                                ui.allocate_exact_size(vec2(width - 12., 48.), Sense::click());
                            ui.painter().rect_filled(
                                r,
                                6,
                                if response.hovered() { HOVER } else { PANEL },
                            );
                            fit(ui, r.shrink2(vec2(16., 0.)), &s.name, 15., WHITE);
                            if response.clicked() {
                                next = Some(s.uuid.clone());
                            }
                        }
                    });
                },
            );
            if let Some(id) = next {
                self.select(Some(id));
            }
            return;
        } else {
            let connected = !self.link.device.is_empty();
            label(ui, left, 94., "Network overview", 26., WHITE);
            tag(
                ui,
                area(right - 126., 81., 126., 26.),
                if connected {
                    "Route available"
                } else {
                    "No IPv4 route"
                },
                if connected { GREEN } else { DIM },
            );
            let brief = if self.sites.is_some() {
                format!("{active} active VPNs    /    {} saved sites", rows.len())
            } else {
                "VPN profiles unavailable   /   Check NetworkManager".to_owned()
            };
            label(ui, left, 130., &brief, 14., DIM);
            let gw = self.link.gateway.map(|x| x.to_string()).unwrap_or_default();
            let signal = self.link.wifi.as_deref().unwrap_or("—");
            panel(ui, area(left, 156., width, 91.));
            for (i, (name, value)) in [
                ("Interface", self.link.device.as_str()),
                ("Local IPv4", &self.link.address),
                ("Gateway", &gw),
                ("Signal", signal),
            ]
            .iter()
            .enumerate()
            {
                let x = left + width * i as f32 / 4.;
                if i > 0 {
                    ui.painter()
                        .vline(x, 176. ..=227., Stroke::new(1_f32, LINE));
                }
                label(ui, x + 16., 182., name, 13., DIM);
                fit(
                    ui,
                    area(x + 16., 200., width / 4. - 20., 31.),
                    if value.is_empty() { "—" } else { value },
                    15.,
                    WHITE,
                );
            }
        }
        let y = 270.;
        let height = (h - 482.).clamp(133., 315.);
        panel(ui, area(left, y, width, height));
        fit(
            ui,
            area(left + 18., y + 7., width - 335., 36.),
            &format!(
                "Default interface  ·  {}",
                if self.link.device.is_empty() {
                    "Unavailable"
                } else {
                    &self.link.device
                }
            ),
            15.,
            WHITE,
        );
        let rates = self.traffic.samples.back().map(|(_, rates)| rates);
        for (i, (key, color)) in [("Down", LILAC), ("Up", CYAN)].into_iter().enumerate() {
            let x = right - 310. + i as f32 * 154.;
            ui.painter().circle_filled(pos2(x, y + 25.), 4., color);
            label(
                ui,
                x + 11.,
                y + 25.,
                &format!(
                    "{}  {}",
                    key,
                    rates.map_or_else(|| "—".into(), |rate| speed(rate[i]))
                ),
                13.,
                WHITE,
            );
        }
        plot(
            ui,
            area(left + 20., y + 52., width - 40., height - 87.),
            &self.traffic,
        );
        let y = y + height + 17.;
        label(ui, left, y + 16., "Connection checks", 16., WHITE);
        if self.probe.busy() {
            label(ui, right - 96., y + 16., "Testing…", 14., LILAC);
        } else if action(ui, area(right - 114., y, 114., 32.), "Run checks", true) {
            let gateway = self.link.gateway;
            self.probe.start(move || network::diagnose(gateway));
        }
        label(
            ui,
            left,
            y + 49.,
            "Four gateway pings and a DNS lookup for example.com",
            13.,
            DIM,
        );
        let data = self
            .report
            .as_ref()
            .map(|(r, _)| [r.latency.as_str(), r.loss.as_str(), r.dns.as_str()])
            .unwrap_or(["—"; 3]);
        for (i, title) in ["Gateway latency", "Packet loss", "DNS lookup"]
            .into_iter()
            .enumerate()
        {
            let x = left + i as f32 * width / 3.;
            label(ui, x, y + 81., title, 13., DIM);
            label(ui, x, y + 108., data[i], 18., WHITE);
        }
    }
}

impl eframe::App for Desktop {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if let Some(lab) = self.lab.as_mut() {
            lab.update(ctx, frame);
            let back = Area::new(Id::new("return"))
                .fixed_pos(pos2(10., ctx.screen_rect().height() - 91.))
                .order(Order::Foreground)
                .show(ctx, |ui| ui.button("‹   Back to network").clicked())
                .inner;
            if back {
                self.lab = None;
                self.last = None;
            }
            return;
        }
        self.update_jobs();
        ctx.request_repaint_after(Duration::from_millis(
            if self.probe.busy() || self.operation.busy() {
                200
            } else {
                500
            },
        ));
        CentralPanel::default()
            .frame(Frame::new().fill(BG))
            .show(ctx, |ui| {
                let w = ui.available_width();
                let h = ui.available_height();
                self.sidebar(ui, h);
                self.content(ui, w, h);
                line(ui, SIDEBAR, h - 35., w);
                let check = self
                    .report
                    .as_ref()
                    .map(|(_, at)| format!("Checked {}s ago", at.elapsed().as_secs()))
                    .unwrap_or_else(|| "Checks on demand".into());
                fit(
                    ui,
                    area(SIDEBAR + 20., h - 33., w - SIDEBAR - 171., 30.),
                    if self.status.is_empty() {
                        "Local network    /    Updates every 5 seconds"
                    } else {
                        self.status
                    },
                    12.,
                    DIM,
                );
                label(ui, w - 135., h - 18., &check, 12., DIM);
            });
    }
}
