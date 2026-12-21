//! Read-only radio telemetry for the associated access point. No scans or persisted history.
use super::*;

mod compliance;
mod coverage;
mod insights;
mod pdf;
mod quality;
mod reviews;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Overview,
    Interfaces,
    Quality,
    Diagnostics,
    Security,
    Reports,
}

#[cfg(any(not(windows), test))]
mod linux;
mod pineapple;
#[cfg(any(windows, test))]
mod windows;

#[derive(Default)]
struct Radio {
    adapter: String,
    ssid: String,
    bssid: String,
    band: String,
    channel: Option<u32>,
    mhz: Option<u32>,
    dbm: Option<i32>,
    quality: Option<u8>,
    rx: Option<f32>,
    tx: Option<f32>,
    protocol: String,
    security: String,
    noise: Option<i32>,
    // Cumulative active and busy milliseconds on the associated channel.
    survey: Option<(u64, u64)>,
}

fn rate(s: &str) -> Option<f32> {
    s.split_whitespace()
        .next()?
        .replace(',', ".")
        .parse::<f32>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.)
}

fn busy_fraction(old: &Radio, new: &Radio) -> Option<f32> {
    if old.bssid != new.bssid || old.mhz.is_none() || old.mhz != new.mhz {
        return None;
    }
    let (a, b) = old.survey?;
    let (x, y) = new.survey?;
    let active = x.checked_sub(a)?;
    let busy = y.checked_sub(b)?;
    (active > 0 && busy <= active).then(|| 100. * busy as f32 / active as f32)
}

struct Point {
    at: Instant,
    value: Option<i32>,
    changed_ap: bool,
    rx: Option<f32>,
    tx: Option<f32>,
    channel: Option<u32>,
    band: String,
}

#[derive(Default)]
pub(super) struct Panel {
    sensor: pineapple::Sensor,
    tab: Tab,
    reviews: reviews::Workspace,
    map: bool,
    diagnostics: bool,
    quality: quality::Quality,
    job: Job<Result<Radio, &'static str>>,
    next: Option<Instant>,
    paused: bool,
    latest: Option<Radio>,
    error: Option<&'static str>,
    points: VecDeque<Point>,
    busy: Option<f32>,
    long: bool,
    channels: bool,
    #[cfg(not(windows))]
    cache: linux::Cache,
}

impl Panel {
    pub(super) fn lock(&mut self) {
        self.reviews.clear_transient();
        #[cfg(windows)]
        self.sensor.stop_session();
    }

    pub(super) fn tick(&mut self, ctx: &Context, visible: bool) {
        self.sensor.tick(
            ctx,
            visible && matches!(self.tab, Tab::Overview | Tab::Interfaces),
        );
        if !visible || self.paused {
            self.job.poll();
            self.next = None;
            return;
        }
        let now = Instant::now();
        #[cfg(not(windows))]
        if self.channels
            && let Some(r) = &self.latest
            && self.error.is_none()
        {
            self.cache.tick(ctx, r, now);
        }
        if let Some(reading) = self.job.poll() {
            let interval = if reading.is_ok() { 2 } else { 10 };
            self.record(now, reading);
            self.next = Some(now + Duration::from_secs(interval));
        }
        if !self.job.busy() && self.next.is_none_or(|t| t <= now) {
            #[cfg(not(windows))]
            use linux::read;
            #[cfg(windows)]
            use windows::read;
            let repaint = ctx.clone();
            self.job.start(move || {
                let result = read();
                repaint.request_repaint();
                result
            });
        }
        let delay = if self.job.busy() {
            Duration::from_millis(250)
        } else {
            self.next.unwrap_or(now).saturating_duration_since(now)
        };
        ctx.request_repaint_after(delay);
    }

    pub(super) fn observe(
        &mut self,
        link: &Link,
        checks: Option<&Checks>,
        monitor: &Monitor,
        notify: bool,
    ) {
        let matching = self
            .latest
            .as_ref()
            .zip(link.wifi.as_ref())
            .is_some_and(|(r, w)| {
                r.adapter == link.device
                    && r.ssid == w.ssid
                    && !r.bssid.is_empty()
                    && r.bssid.eq_ignore_ascii_case(&w.bssid)
            });
        let empty = VecDeque::new();
        self.quality.record(
            Instant::now(),
            link,
            checks,
            if matching { &self.points } else { &empty },
        );
        for msg in self.sensor.notifications.drain(..) {
            monitor.info(msg, Tone::Info);
            if notify {
                crate::monitor::notify("Waypoint · Mark VII", msg);
            }
        }
    }

    fn record(&mut self, at: Instant, reading: Result<Radio, &'static str>) {
        self.busy = None;
        let mut changed_ap = false;
        let mut value = None;
        self.error = reading.as_ref().err().copied();
        if let Ok(r) = reading {
            if let Some(old) = &self.latest {
                if old.ssid != r.ssid
                    || old.adapter != r.adapter
                    || old.dbm.is_some() != r.dbm.is_some()
                {
                    self.points.clear();
                } else if self.points.back().is_some_and(|p| {
                    p.value.is_some() && at.duration_since(p.at) <= Duration::from_secs(5)
                }) {
                    changed_ap =
                        !old.bssid.is_empty() && !r.bssid.is_empty() && old.bssid != r.bssid;
                    self.busy = busy_fraction(old, &r);
                }
            }
            value = r.dbm.or_else(|| r.quality.map(i32::from));
            self.latest = Some(r);
        }
        while self.points.len() >= 151
            || self
                .points
                .front()
                .is_some_and(|p| at.duration_since(p.at) > Duration::from_secs(300))
        {
            self.points.pop_front();
        }
        self.points.push_back(Point {
            at,
            value,
            changed_ap,
            rx: self.latest.as_ref().and_then(|r| r.rx),
            tx: self.latest.as_ref().and_then(|r| r.tx),
            channel: self
                .latest
                .as_ref()
                .and_then(|r| r.channel)
                .filter(|_| value.is_some()),
            band: self
                .latest
                .as_ref()
                .map(|r| r.band.clone())
                .unwrap_or_default(),
        });
    }

    pub(super) fn show(&mut self, ui: &mut Ui, link: &Link, checks: Option<&Checks>) {
        let compact = ui.available_width() < 450.;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = if compact { 10. } else { 22. };
            for (tab, title) in [
                (Tab::Overview, "Overview"),
                (Tab::Interfaces, "Radios"),
                (Tab::Quality, "Performance"),
                (Tab::Security, "Security"),
                (Tab::Reports, "Reports"),
            ] {
                let selected = self.tab == tab;
                let color = if selected { TEXT } else { TEXT_2 };
                let response = ui.add(
                    egui::Button::new(text(
                        title,
                        if compact { 12. } else { 13. },
                        Weight::Medium,
                        color,
                    ))
                    .frame(false)
                    .min_size(vec2(0., 30.)),
                );
                if response.clicked() {
                    self.tab = tab;
                }
                if selected || response.hovered() {
                    ui.painter().hline(
                        response.rect.x_range(),
                        response.rect.bottom(),
                        Stroke::new(2_f32, if selected { ACCENT_TEXT } else { BORDER }),
                    );
                }
            }
        });
        ui.add_space(6.);
        let fresh = self.error.is_none()
            && !self.paused
            && self
                .points
                .back()
                .is_some_and(|p| p.value.is_some() && p.at.elapsed() < Duration::from_secs(6));
        match self.tab {
            Tab::Security | Tab::Reports => {
                self.reviews.show(ui, self.tab, &self.quality, None);
                if self.tab == Tab::Reports {
                    ui.add_space(10.);
                    self.sensor.health_reports(ui);
                }
                return;
            }
            Tab::Quality => {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut self.map, false, "Connection");
                    ui.selectable_value(&mut self.map, true, "Floor plan");
                });
                ui.add_space(8.);
                if self.map {
                    self.reviews.show(
                        ui,
                        self.tab,
                        &self.quality,
                        self.latest.as_ref().filter(|_| fresh),
                    );
                } else {
                    self.quality.performance(ui, &self.points);
                    ui.add_space(10.);
                    self.quality.show(ui);
                }
                return;
            }
            Tab::Interfaces => {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut self.diagnostics, false, "Interfaces");
                    ui.selectable_value(&mut self.diagnostics, true, "Diagnostics & alerts");
                });
                ui.add_space(8.);
                self.sensor.show(
                    ui,
                    if self.diagnostics {
                        Tab::Diagnostics
                    } else {
                        Tab::Interfaces
                    },
                );
                return;
            }
            _ => self.sensor.show(ui, self.tab),
        }
        if let Some(msg) = self.error {
            banner(ui, WARNING, msg);
            if Button::new("Retry").size(Size::Small).show(ui).clicked() {
                self.next = None;
                self.paused = false;
                ui.ctx().request_repaint();
            }
            return;
        }
        let Some(r) = &self.latest else {
            ui.horizontal(|ui| {
                ui.spinner();
                description(ui, "Reading wireless adapter…");
            });
            return;
        };
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if Button::ghost(if self.paused { "Resume" } else { "Pause" })
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                    {
                        self.paused = !self.paused;
                        self.next = None;
                        ui.ctx().request_repaint();
                    }
                    if self.paused {
                        pill(ui, "Paused", WARNING, false);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let name = if r.ssid.is_empty() {
                            "Hidden SSID"
                        } else {
                            &r.ssid
                        };
                        label(ui, text(name, 16., Weight::Semibold, TEXT)).on_hover_text(name);
                    });
                });
            });
            ui.add_space(8.);
            let signal = r
                .dbm
                .map(|v| format!("{v} dBm"))
                .or_else(|| r.quality.map(|v| format!("{v}%")))
                .unwrap_or_default();
            let channel = match r.channel {
                Some(v) => format!("{} · {v}", show_or_dash(&r.band)),
                None => show_or_dash(&r.band).to_owned(),
            };
            let metrics = [
                ("Signal", signal, ACCENT_TEXT),
                ("Band · channel", channel, TEXT),
                ("Receive link", speed(r.rx), SERIES_DOWN),
                ("Transmit link", speed(r.tx), SERIES_UP),
            ];
            let width = if ui.available_width() < 510. { 2 } else { 4 };
            for row in metrics.chunks(width) {
                ui.columns(width, |cols| {
                    for (col, (key, v, color)) in cols.iter_mut().zip(row) {
                        widgets::stat(col, key, v, false, *color);
                    }
                });
            }
            ui.add_space(10.);
            widgets::divider(ui);
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(14., 6.);
                widgets::segmented(
                    ui,
                    &mut self.channels,
                    &[(false, "Signal"), (true, "Channels")],
                );
                widgets::segmented(ui, &mut self.long, &[(false, "1 min"), (true, "5 min")]);
            });
            ui.add_space(6.);
            let span = if self.long { 300. } else { 60. };
            if self.channels {
                #[cfg(not(windows))]
                let cache = self.cache.get(r);
                #[cfg(windows)]
                let cache: Option<&insights::Counts> = None;
                if let Some(cached) = cache {
                    insights::bars(ui, r, cached, "Cached access points by primary channel");
                } else {
                    let counts = insights::observed(&self.points, span, &r.band);
                    insights::bars(ui, r, &counts, "Connected samples by channel");
                }
            } else {
                history(ui, &self.points, r.dbm.is_some(), span);
            }
            insights::overview(ui, &self.points, r, span, link, checks, self.paused);
        });
        ui.add_space(10.);
        crate::widgets::collapsing(ui, "Adapter details", |ui| {
            widgets::kv_row(ui, "Adapter", show_or_dash(&r.adapter), false);
            widgets::kv_row(ui, "Access point", show_or_dash(&r.bssid), true);
            if let Some(freq) = r.mhz {
                widgets::kv_row(ui, "Frequency", &format!("{freq} MHz"), true);
            }
            if !r.protocol.is_empty() {
                widgets::kv_row(ui, "Radio", &r.protocol, false);
            }
            if !r.security.is_empty() {
                widgets::kv_row(ui, "Security", &r.security, false);
            }
            if let Some(noise) = r.noise {
                widgets::kv_row(ui, "Noise floor", &format!("{noise} dBm"), true);
                if let Some(dbm) = r.dbm {
                    widgets::kv_row(ui, "Signal / noise", &format!("{} dB", dbm - noise), true);
                }
            }
            if r.survey.is_some() {
                let value = self
                    .busy
                    .map(|v| format!("{v:.1}%"))
                    .unwrap_or_else(|| "—".into());
                widgets::kv_row(ui, "Channel busy", &value, true);
            }
            let note = if self.channels {
                "Teal marks the current channel."
            } else {
                "Gold marks a change of access point."
            };
            description(ui, note);
        });
    }
}

fn speed(n: Option<f32>) -> String {
    n.map(|n| format!("{n:.1} Mbps"))
        .unwrap_or_else(|| "—".into())
}
fn show_or_dash(s: &str) -> &str {
    if s.is_empty() { "—" } else { s }
}

fn history(ui: &mut Ui, points: &VecDeque<Point>, dbm: bool, span: f32) {
    let Some(last) = points.back() else { return };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 180.), Sense::hover());
    let painter = ui.painter_at(rect);
    let plot = Rect::from_min_max(rect.min + vec2(38., 14.), rect.max - vec2(5., 25.));
    let (lo, hi, unit) = if dbm {
        (-100., -20., "dBm")
    } else {
        (0., 100., "%")
    };
    for i in 0..=4 {
        let t = i as f32 / 4.;
        let y = plot.bottom() - t * plot.height();
        painter.hline(plot.x_range(), y, Stroke::new(1_f32, GRID));
        painter.text(
            pos2(plot.left() - 8., y),
            Align2::RIGHT_CENTER,
            format!("{:.0}", lo + t * (hi - lo)),
            mono(11.),
            TEXT_3,
        );
    }
    painter.text(
        plot.left_bottom() + vec2(0., 8.),
        Align2::LEFT_TOP,
        format!("{} min ago", span as u32 / 60),
        font(11., Weight::Regular),
        TEXT_3,
    );
    painter.text(
        plot.right_bottom() + vec2(0., 8.),
        Align2::RIGHT_TOP,
        "Latest",
        font(11., Weight::Regular),
        TEXT_3,
    );
    let mut prev = None;
    let mut hover = None;
    let mut nearest = 12.;
    let cursor = response
        .hover_pos()
        .filter(|pos| plot.expand(5.).contains(*pos));
    for sample in points {
        let age = last.at.duration_since(sample.at).as_secs_f32();
        if age > span {
            continue;
        }
        let Some(v) = sample.value else {
            prev = None;
            continue;
        };
        let p = pos2(
            plot.right() - age / span * plot.width(),
            plot.bottom() - ((v as f32 - lo) / (hi - lo)).clamp(0., 1.) * plot.height(),
        );
        if let Some((q, earlier)) = prev
            && earlier - age <= 5.
        {
            painter.line_segment([q, p], Stroke::new(2_f32, SERIES_DOWN));
        }
        if sample.changed_ap {
            painter.vline(p.x, plot.y_range(), Stroke::new(1_f32, WARNING));
        }
        painter.circle_filled(
            p,
            if sample.changed_ap || age == 0. {
                3.
            } else {
                1.2
            },
            if sample.changed_ap {
                WARNING
            } else {
                SERIES_DOWN
            },
        );
        if let Some(cursor) = cursor {
            let dx = (cursor.x - p.x).abs();
            if dx <= nearest {
                nearest = dx;
                hover = Some((p, age, v, sample));
            }
        }
        prev = Some((p, age));
    }
    if let Some((p, age, v, sample)) = hover {
        painter.vline(p.x, plot.y_range(), Stroke::new(1_f32, TEXT_3));
        painter.circle_filled(p, 4., SERIES_DOWN);
        painter.circle_stroke(p, 5., Stroke::new(1_f32, TEXT));
        egui::show_tooltip_at_pointer(ui.ctx(), ui.layer_id(), response.id, |ui| {
            ui.strong(format!("{v} {unit}"));
            ui.label(if age < 0.5 {
                "Latest sample".into()
            } else {
                format!("{age:.0}s before latest")
            });
            if let Some(channel) = sample.channel {
                ui.label(format!("Channel {channel}  {}", sample.band));
            } else if !sample.band.is_empty() {
                ui.label(&sample.band);
            }
            if sample.rx.is_some() || sample.tx.is_some() {
                ui.label(format!("RX {}   TX {}", speed(sample.rx), speed(sample.tx)));
            }
            if sample.changed_ap {
                ui.label("Access point changed");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn radio(name: &str, ap: &str) -> Radio {
        Radio {
            ssid: name.into(),
            bssid: ap.into(),
            mhz: Some(5180),
            dbm: Some(-50),
            ..Radio::default()
        }
    }
    #[test]
    fn hover_uses_the_historical_sample_and_clears_in_gaps() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut panel = Panel::default();
        let start = Instant::now();
        let mut first = radio("test", "old");
        first.channel = Some(36);
        first.rx = Some(72.2);
        first.band = "5 GHz".into();
        panel.record(start, Ok(first));
        panel.record(start + Duration::from_secs(30), Ok(radio("test", "new")));
        let render = |x| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Default::default(), vec2(600., 400.))),
                    events: vec![egui::Event::PointerMoved(pos2(x, 66.))],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(Frame::NONE)
                        .show(ctx, |ui| history(ui, &panel.points, true, 60.));
                },
            )
        };
        render(317.);
        render(317.);
        let labels = |x| {
            render(x)
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let old = labels(317.);
        assert!(
            old.contains("Channel 36")
                && old.contains("72.2 Mbps")
                && old.contains("30s before latest"),
            "{old}"
        );
        assert!(!labels(430.).contains("72.2 Mbps"));
    }

    #[test]
    fn gap_roam_and_network_change() {
        let mut panel = Panel::default();
        let start = Instant::now();
        for (i, ap) in ["a", "b", "b"].iter().enumerate() {
            panel.record(
                start + Duration::from_secs(i as u64 * 2),
                Ok(radio("test", ap)),
            );
        }
        assert!(panel.points[1].changed_ap);
        assert!(!panel.points[2].changed_ap);
        panel.record(start + Duration::from_secs(6), Err("lost"));
        panel.record(start + Duration::from_secs(8), Ok(radio("test", "a")));
        assert!(!panel.points[4].changed_ap);
        panel.record(start + Duration::from_secs(10), Ok(radio("new", "b")));
        assert_eq!(panel.points.len(), 1);
    }
    #[test]
    fn radio_page_fits_and_keeps_height_when_counters_arrive() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for width in [440., 600., 900., 1440.] {
            let mut panel = Panel::default();
            let mut heights = vec![];
            let start = Instant::now();
            for i in 0..2 {
                let mut r = radio(&"A".repeat(32), "01:02:03:04:05:06");
                r.survey = Some((i * 100, i * 20));
                r.rx = Some(12345.6);
                r.channel = Some(36);
                panel.channels = i == 1;
                panel.record(start + Duration::from_secs(2 * i), Ok(r));
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Default::default(), vec2(width, 1100.))),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(Frame::NONE)
                        .show(ctx, |ui| {
                            panel.show(ui, &Link::default(), None);
                            assert!(ui.min_rect().width() <= width + 1.);
                            heights.push(ui.min_rect().height());
                        });
                });
            }
            assert!((heights.last().unwrap() - heights[0]).abs() < 1.);
        }
    }

    #[test]
    fn hidden_or_paused_does_not_launch_a_reader() {
        let mut panel = Panel::default();
        let ctx = egui::Context::default();
        panel.tick(&ctx, false);
        assert!(!panel.job.busy());
        panel.paused = true;
        panel.tick(&ctx, true);
        assert!(!panel.job.busy());
    }

    #[test]
    fn utilization_uses_deltas_and_rejects_resets() {
        let mut base = radio("test", "a");
        base.survey = Some((100, 80));
        let mut next = radio("test", "a");
        next.survey = Some((120, 85));
        assert_eq!(busy_fraction(&base, &next), Some(25.));
        assert_eq!(busy_fraction(&next, &base), None);
        next.mhz = Some(2437);
        assert_eq!(busy_fraction(&base, &next), None);
    }
}
