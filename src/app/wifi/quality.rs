// Host checks only. Keep per-route measurements in memory and never initiate a probe.
use super::*;

const WINDOW: Duration = Duration::from_secs(3600);
const MAX_CHECKS: usize = 128;
const MAX_GAP: Duration = Duration::from_secs(330);

#[derive(Default)]
pub(super) struct Quality {
    link: Option<Link>,
    samples: VecDeque<Check>,
    last_seen: Option<Instant>,
    comparisons: VecDeque<(LinkKind, Option<f32>, Instant)>,
}

struct Check {
    at: Instant,
    gateway: Option<f32>,
    jitter: Option<f32>,
    loss: Option<f32>,
    internet: Option<f32>,
    tcp_failed: bool,
    dns: Option<f32>,
    signal: Option<i32>,
}

fn latency(probe: &Probe<f32>) -> Option<f32> {
    match probe {
        Probe::Ok(v) if v.is_finite() && *v >= 0. => Some(*v),
        _ => None,
    }
}

fn ms(value: Option<f32>) -> String {
    value.map_or_else(|| "—".into(), |v| format!("{v:.1} ms"))
}

impl Check {
    fn signal_text(&self) -> String {
        match self.signal {
            Some(v) if v < 0 => format!("{v} dBm"),
            Some(v) => format!("{v}%"),
            None => "—".into(),
        }
    }
}

impl Quality {
    pub(super) fn record(
        &mut self,
        now: Instant,
        link: &Link,
        checks: Option<&Checks>,
        points: &VecDeque<Point>,
    ) {
        // Signal and link rates can change at every refresh on the same route.
        if self.link.as_ref().is_none_or(|old| {
            #[cfg(windows)]
            if old.interface_index != link.interface_index {
                return true;
            }
            old.has_ipv4 != link.has_ipv4
                || old.device != link.device
                || old.kind != link.kind
                || old.address4 != link.address4
                || old.address6 != link.address6
                || old.gateway4 != link.gateway4
                || old.route6 != link.route6
                || old.wifi.as_ref().map(|w| &w.ssid) != link.wifi.as_ref().map(|w| &w.ssid)
        }) {
            self.samples.clear();
            self.link = Some(link.clone());
        }
        while self
            .samples
            .front()
            .is_some_and(|s| now.saturating_duration_since(s.at) > WINDOW)
        {
            self.samples.pop_front();
        }
        self.comparisons
            .retain(|v| now.saturating_duration_since(v.2) <= WINDOW);
        let Some(c) = checks else {
            // The monitor invalidated its result. Preserve the timestamp watermark
            // so a repeated snapshot cannot revive the previous route's readings.
            self.samples.clear();
            return;
        };
        if self.last_seen.is_some_and(|at| at >= c.at) || c.at > now {
            return;
        }
        self.last_seen = Some(c.at);
        if now.duration_since(c.at) > WINDOW {
            return;
        }
        let (gateway, loss) = match c.gateway {
            Probe::Ok(p) if (0.0..=100.).contains(&p.loss_pct) => (
                p.avg_ms
                    .filter(|ms| p.loss_pct < 100. && ms.is_finite() && *ms >= 0.),
                Some(p.loss_pct),
            ),
            _ => (None, None),
        };
        let signal = if link.kind == LinkKind::Wifi {
            let previous = points.iter().rev().find(|p| p.at <= c.at);
            previous
                .filter(|p| c.at.duration_since(p.at) <= Duration::from_secs(4))
                .and_then(|p| p.value)
                .or_else(|| {
                    let w = link.wifi.as_ref()?;
                    (now.duration_since(c.at) <= Duration::from_secs(4))
                        .then(|| w.dbm.or_else(|| w.signal_pct.map(i32::from)))
                        .flatten()
                })
        } else {
            None
        };
        if self.samples.len() >= MAX_CHECKS {
            self.samples.pop_front();
        }
        self.samples.push_back(Check {
            at: c.at,
            gateway,
            jitter: match c.gateway { Probe::Ok(p) if gateway.is_some() => p.jitter_ms.filter(|v| v.is_finite() && *v >= 0.), _ => None },
            loss,
            internet: latency(&c.internet_ms),
            // internet_target is only set on success, even for attempted checks.
            tcp_failed: (link.has_ipv4 || link.route6.is_some())
                && matches!(&c.internet_ms, Probe::Failed(error) if error != "Check stopped unexpectedly"),
            dns: latency(&c.dns_ms),
            signal,
        });
        if link.kind == LinkKind::Wifi || link.kind == LinkKind::Ethernet {
            self.comparisons.push_back((link.kind, gateway, c.at));
            while self.comparisons.len() > MAX_CHECKS {
                self.comparisons.pop_front();
            }
        }
    }

    // Variation of consecutive gateway check means, not per-packet jitter.
    fn variation(&self) -> Option<f32> {
        let mut sum = 0.;
        let mut n = 0;
        for (a, b) in self.samples.iter().zip(self.samples.iter().skip(1)) {
            if b.at.duration_since(a.at) <= MAX_GAP
                && let (Some(x), Some(y)) = (a.gateway, b.gateway)
            {
                sum += (y - x).abs();
                n += 1;
            }
        }
        (n > 0).then(|| sum / n as f32)
    }

    pub(super) fn summary(&self) -> Vec<String> {
        if self.samples.is_empty() {
            return vec!["No host measurements recorded.".into()];
        }
        let mut rows = vec![format!(
            "{} checks on the current route in the last hour",
            self.samples.len()
        )];
        for (label, unit, pick) in [
            (
                "Gateway latency",
                "ms",
                (|c: &Check| c.gateway) as fn(&Check) -> Option<f32>,
            ),
            ("Gateway loss", "%", |c| c.loss),
            ("Gateway jitter", "ms", |c| c.jitter),
            ("DNS lookup", "ms", |c| c.dns),
            ("Internet TCP", "ms", |c| c.internet),
        ] {
            let (sum, n) = self
                .samples
                .iter()
                .filter_map(pick)
                .filter(|v| v.is_finite() && *v >= 0.)
                .fold((0f64, 0usize), |(sum, n), v| (sum + v as f64, n + 1));
            if n > 0 {
                rows.push(format!(
                    "{label} mean {:.1} {unit} ({n} {})",
                    sum / n as f64,
                    if n == 1 { "reading" } else { "readings" }
                ));
            }
        }
        if rows.len() == 1 {
            rows.push("No timing or loss measurements available".into());
        }
        rows
    }

    pub(super) fn performance(&self, ui: &mut Ui, points: &VecDeque<Point>) {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                label(ui, text("Gateway averages", 15., Weight::Semibold, TEXT));
                description(ui, "This PC · Last hour");
            });
            for (kind, name) in [(LinkKind::Wifi, "Wi-Fi"), (LinkKind::Ethernet, "Ethernet")] {
                let (sum, n) = self
                    .comparisons
                    .iter()
                    .filter(|v| v.0 == kind)
                    .filter_map(|v| v.1)
                    .fold((0., 0usize), |(sum, n), v| (sum + v, n + 1));
                ui.horizontal_wrapped(|ui| {
                    ui.add_sized([80., 18.], egui::Label::new(name));
                    ui.strong(ms((n > 0).then(|| sum / n as f32)));
                    description(
                        ui,
                        &format!("{n} {}", if n == 1 { "reading" } else { "readings" }),
                    );
                });
            }
            widgets::divider(ui);
            let changes = points.iter().filter(|p| p.changed_ap).count();
            let signals: Vec<f32> = points
                .iter()
                .filter_map(|p| p.value.map(|x| x as f32))
                .collect();
            let mean = signals.iter().sum::<f32>() / signals.len().max(1) as f32;
            let sd = (signals.iter().map(|x| (x - mean).powi(2)).sum::<f32>()
                / signals.len().max(1) as f32)
                .sqrt();
            let unit = if mean < 0. { "dB" } else { "percentage points" };
            if signals.len() > 1 {
                description(
                    ui,
                    &format!("Signal deviation {sd:.1} {unit} · {changes} roams · Last 5 min"),
                );
            } else {
                description(ui, "Waiting for signal history");
            }
            if changes > 0 {
                widgets::collapsing(ui, "Roaming history", |ui| {
                    for p in points.iter().rev().filter(|p| p.changed_ap) {
                        description(
                            ui,
                            &format!(
                                "{} · {} · Channel {}",
                                format_ago(p.at.elapsed()),
                                p.band,
                                p.channel
                                    .map(|v| v.to_string())
                                    .unwrap_or_else(|| "—".into())
                            ),
                        );
                    }
                });
            }
        });
    }

    pub(super) fn show(&self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                label(ui, text("Host connection", 15., Weight::Semibold, TEXT));
                if let Some(link) = &self.link
                    && !link.device.is_empty()
                {
                    description(ui, &link.device);
                }
                if let Some(last) = self.samples.back() {
                    description(ui, &format!("Checked {}", format_ago(last.at.elapsed())));
                }
            });
            let Some(last) = self.samples.back() else {
                description(
                    ui,
                    "Waiting for a host check. Run checks from Home or enable periodic checks in Settings.",
                );
                return;
            };
            ui.add_space(6.);
            let n = self.samples.len();
            let good = self.samples.iter().filter(|s| s.internet.is_some()).count();
            let attempted = good + self.samples.iter().filter(|s| s.tcp_failed).count();
            let stats = [
                ("Gateway", ms(last.gateway), SERIES_UP),
                ("Internet TCP", ms(last.internet), SERIES_DOWN),
                ("DNS lookup", ms(last.dns), TEXT),
                (
                    "Gateway loss",
                    last.loss.map(format_pct).unwrap_or_else(|| "—".into()),
                    TEXT,
                ),
                ("Gateway jitter", ms(last.jitter), TEXT),
                (
                    "TCP success",
                    if attempted == 0 {
                        "—".into()
                    } else {
                        format_pct(100. * good as f32 / attempted as f32)
                    },
                    if attempted == 0 {
                        TEXT_2
                    } else if good == attempted {
                        SUCCESS
                    } else if good == 0 {
                        DANGER
                    } else {
                        WARNING
                    },
                ),
            ];
            let cols = if ui.available_width() >= 800. {
                6
            } else if ui.available_width() >= 390. {
                3
            } else {
                2
            };
            for row in stats.chunks(cols) {
                ui.columns(cols, |columns| {
                    for (col, (key, v, color)) in columns.iter_mut().zip(row) {
                        widgets::stat(col, key, v, false, *color);
                    }
                });
            }
            if !self
                .samples
                .iter()
                .any(|s| s.gateway.is_some() || s.internet.is_some())
            {
                ui.add_space(6.);
                description(ui, "No latency readings yet.");
                return;
            }
            ui.add_space(8.);
            widgets::divider(ui);
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                label(ui, text("Latency", 13., Weight::Semibold, TEXT));
                label(ui, text("Gateway", 12., Weight::Medium, SERIES_UP));
                label(ui, text("Internet", 12., Weight::Medium, SERIES_DOWN));
                description(
                    ui,
                    &format!(
                        "{n} {} · Last hour",
                        if n == 1 { "check" } else { "checks" }
                    ),
                );
            });
            self.chart(ui);
            if let Some(delta) = self.variation() {
                description(
                    ui,
                    &format!("Average gateway change between checks   {delta:.1} ms"),
                );
            }
        });
        if self.samples.is_empty() {
            return;
        }
        ui.add_space(10.);
        card(ui, |ui| {
            label(
                ui,
                text("Internet check history", 14., Weight::Semibold, TEXT),
            );
            let mut count = 0;
            for (i, s) in self.samples.iter().enumerate().rev() {
                let previous = i.checked_sub(1).map(|j| &self.samples[j]);
                let prior_failed = previous
                    .is_some_and(|old| old.tcp_failed && s.at.duration_since(old.at) <= MAX_GAP);
                let failed = s.tcp_failed;
                if failed == prior_failed || (!failed && s.internet.is_none()) {
                    continue;
                }
                ui.horizontal_wrapped(|ui| {
                    label(
                        ui,
                        text(
                            if failed {
                                "TCP check failed"
                            } else {
                                "TCP recovered"
                            },
                            13.,
                            Weight::Medium,
                            if failed { DANGER } else { SUCCESS },
                        ),
                    );
                    description(ui, &format_ago(s.at.elapsed()));
                    if s.signal.is_some() {
                        description(ui, &format!("Wi-Fi {}", s.signal_text()));
                    }
                    if s.dns.is_none() {
                        description(ui, "DNS failed");
                    }
                });
                count += 1;
                if count >= 8 {
                    break;
                }
            }
            if count == 0 {
                description(
                    ui,
                    if self.samples.iter().any(|s| s.internet.is_some()) {
                        "No failed TCP checks in this window."
                    } else {
                        "No TCP checks available."
                    },
                );
            }
        });
    }

    fn x(&self, plot: Rect, at: Instant) -> f32 {
        let end = self.samples.back().unwrap().at;
        let span = end.duration_since(self.samples[0].at).as_secs_f64().max(1.);
        plot.right() - plot.width() * (end.duration_since(at).as_secs_f64() / span) as f32
    }

    fn nearest(&self, plot: Rect, x: f32) -> Option<usize> {
        self.samples
            .iter()
            .enumerate()
            .rev()
            .map(|(i, s)| (i, (self.x(plot, s.at) - x).abs()))
            .filter(|(_, d)| *d <= 14.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    fn chart(&self, ui: &mut Ui) {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 148.), Sense::hover());
        if rect.width() < 80. || self.samples.is_empty() {
            return;
        }
        let plot = Rect::from_min_max(rect.min + vec2(52., 12.), rect.max - vec2(6., 23.));
        let painter = ui.painter_at(rect);
        let peak = self
            .samples
            .iter()
            .flat_map(|s| [s.gateway, s.internet])
            .flatten()
            .fold(2_f32, f32::max)
            .ceil();
        for i in 0..=2 {
            let t = i as f32 / 2.;
            let y = plot.bottom() - plot.height() * t;
            painter.hline(plot.x_range(), y, Stroke::new(1_f32, GRID));
            painter.text(
                pos2(plot.left() - 6., y),
                Align2::RIGHT_CENTER,
                format!("{:.0} ms", peak * t),
                mono(10.),
                TEXT_3,
            );
        }
        let nearest = response.hover_pos().and_then(|p| self.nearest(plot, p.x));
        let elapsed = self
            .samples
            .back()
            .unwrap()
            .at
            .duration_since(self.samples[0].at)
            .as_secs();
        if elapsed > 0 {
            let label = if elapsed >= 60 {
                format!("−{}m {:02}s", elapsed / 60, elapsed % 60)
            } else {
                format!("−{elapsed}s")
            };
            painter.text(
                plot.left_bottom() + vec2(0., 10.),
                Align2::LEFT_TOP,
                label,
                mono(10.),
                TEXT_3,
            );
            painter.text(
                plot.right_bottom() + vec2(0., 10.),
                Align2::RIGHT_TOP,
                "Latest",
                mono(10.),
                TEXT_3,
            );
        }
        let mut prev: [Option<egui::Pos2>; 2] = [None, None];
        for (i, s) in self.samples.iter().enumerate() {
            let x = self.x(plot, s.at);
            if i > 0 && s.at.duration_since(self.samples[i - 1].at) > MAX_GAP {
                prev = [None, None];
            }
            for (j, (v, color)) in [(s.gateway, SERIES_UP), (s.internet, SERIES_DOWN)]
                .into_iter()
                .enumerate()
            {
                if let Some(value) = v {
                    let pos = pos2(x, plot.bottom() - value / peak * plot.height());
                    if let Some(q) = prev[j] {
                        painter.line_segment([q, pos], Stroke::new(1.5_f32, color));
                    }
                    painter.circle_filled(pos, 2.5, color);
                    prev[j] = Some(pos);
                } else {
                    prev[j] = None;
                }
            }
            if s.tcp_failed {
                painter.circle_filled(pos2(x, plot.bottom() + 5.), 3., DANGER);
            }
            if nearest == Some(i) {
                painter.vline(x, plot.y_range(), Stroke::new(1_f32, TEXT_3));
                egui::show_tooltip_at_pointer(ui.ctx(), ui.layer_id(), response.id, |ui| {
                    ui.strong(format_ago(s.at.elapsed()));
                    ui.label(format!(
                        "Gateway {}   TCP {}",
                        ms(s.gateway),
                        ms(s.internet)
                    ));
                    ui.label(format!("DNS {}", ms(s.dns)));
                    if s.signal.is_some() {
                        ui.label(format!("Wi-Fi {}", s.signal_text()));
                    }
                    if s.tcp_failed {
                        ui.colored_label(DANGER, "TCP check failed");
                    } else if s.internet.is_none() {
                        ui.label("TCP unavailable");
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn check(at: Instant, avg_ms: f32) -> Checks {
        Checks {
            gateway: Probe::Ok(crate::network::Ping {
                jitter_ms: None,
                avg_ms: Some(avg_ms),
                loss_pct: 0.,
            }),
            dns_ms: Probe::Ok(10.),
            internet_ms: Probe::Ok(20.),
            internet_target: None,
            public_ip: None,
            at,
        }
    }
    #[test]
    fn host_quality_is_route_scoped_and_expires() {
        let mut q = Quality::default();
        let mut link = Link {
            device: "wired".into(),
            kind: LinkKind::Ethernet,
            ..Default::default()
        };
        let now = Instant::now();
        let points = VecDeque::new();
        for (i, v) in [10., 18., 14.].into_iter().enumerate() {
            let t = now + Duration::from_secs(i as u64);
            for _ in 0..2 {
                q.record(t, &link, Some(&check(t, v)), &points);
            }
        }
        assert_eq!(q.samples.len(), 3);
        assert_eq!(q.variation(), Some(6.));
        link.device = "new".into();
        link.kind = LinkKind::Wifi;
        let t = now + Duration::from_secs(2);
        q.record(t, &link, Some(&check(t, 14.)), &points);
        assert!(q.samples.is_empty());
        q.record(
            t + Duration::from_secs(1),
            &link,
            Some(&check(t + Duration::from_secs(1), 2.)),
            &points,
        );
        assert_eq!(q.comparisons.len(), 4);
        assert!(
            q.summary()
                .iter()
                .any(|r| r.contains("mean 2.0 ms (1 reading)"))
        );
        assert!(!q.summary().join(" ").contains("Ethernet"));
        q.record(t + WINDOW + Duration::from_secs(2), &link, None, &points);
        assert!(q.comparisons.is_empty());
        assert!(q.samples.is_empty());
    }
    #[test]
    fn invalidated_snapshot_clears_current_route_without_reviving_old_checks() {
        let mut q = Quality::default();
        let mut link = Link {
            kind: LinkKind::Ethernet,
            ..Default::default()
        };
        let points = VecDeque::new();
        let t = Instant::now();
        let first = check(t, 10.);
        q.record(t, &link, Some(&first), &points);
        q.record(t, &link, None, &points);
        assert!(q.samples.is_empty());
        assert_eq!(q.comparisons.len(), 1);
        assert_eq!(q.summary(), ["No host measurements recorded."]);
        q.record(t, &link, Some(&first), &points);
        assert!(q.samples.is_empty());

        let t = t + Duration::from_secs(1);
        let next = check(t, 7.);
        q.record(t, &link, Some(&next), &points);
        assert_eq!(q.samples.len(), 1);
        link.has_ipv4 = true;
        q.record(t, &link, Some(&next), &points);
        assert!(q.samples.is_empty());
        assert_eq!(q.comparisons.len(), 2);
    }

    #[test]
    fn invalid_jitter_is_never_displayed() {
        for value in [f32::NAN, f32::INFINITY, -1.] {
            let mut q = Quality::default();
            let now = Instant::now();
            let mut c = check(now, 12.);
            if let Probe::Ok(ref mut p) = c.gateway {
                p.jitter_ms = Some(value);
            }
            q.record(now, &Link::default(), Some(&c), &VecDeque::new());
            assert_eq!(q.samples[0].jitter, None);
            assert_eq!(q.samples[0].gateway, Some(12.));
        }
    }

    #[test]
    fn time_axis_handles_irregular_checks_and_hover_gaps() {
        let mut q = Quality::default();
        let start = Instant::now();
        let plot = Rect::from_min_size(pos2(10., 0.), vec2(300., 100.));
        for secs in [0, 10, 300] {
            let at = start + Duration::from_secs(secs);
            q.record(
                at,
                &Link::default(),
                Some(&check(at, 12.)),
                &VecDeque::new(),
            );
            if secs == 0 {
                assert_eq!(q.nearest(plot, 310.), Some(0));
            }
        }
        assert_eq!(q.x(plot, q.samples[1].at), 20.);
        assert_eq!(q.nearest(plot, 14.), Some(0));
        assert_eq!(q.nearest(plot, 19.), Some(1));
        assert_eq!(q.nearest(plot, 160.), None);
        assert_eq!(q.nearest(plot, 310.), Some(2));
    }

    #[test]
    fn gateway_loss_includes_silence_without_inventing_latency() {
        let mut q = Quality::default();
        let mut c = check(Instant::now(), 12.);
        let link = Link::default();
        let points = VecDeque::new();
        q.record(c.at, &link, Some(&c), &points);
        c.at += Duration::from_secs(1);
        c.gateway = Probe::Ok(crate::network::Ping::NO_REPLIES);
        q.record(c.at, &link, Some(&c), &points);
        assert_eq!(q.samples[1].gateway, None);
        assert_eq!(q.samples[1].jitter, None);
        assert_eq!(q.variation(), None);
        let summary = q.summary();
        assert!(summary.contains(&"Gateway loss mean 50.0 % (2 readings)".into()));
        assert!(summary.contains(&"Gateway latency mean 12.0 ms (1 reading)".into()));
    }

    #[test]
    fn failed_gateway_does_not_invent_loss() {
        let mut q = Quality::default();
        let now = Instant::now();
        let mut c = check(now, 0.);
        c.gateway = Probe::Failed("unavailable".into());
        c.internet_ms = Probe::Failed("timeout".into());
        q.record(now, &Link::default(), Some(&c), &VecDeque::new());
        assert_eq!(q.samples[0].loss, None);
        assert_eq!(q.variation(), None);
        assert_eq!(q.samples[0].internet, None);
        assert!(!q.samples[0].tcp_failed);
        c.at += Duration::from_secs(1);
        q.record(
            c.at,
            &Link {
                has_ipv4: true,
                ..Default::default()
            },
            Some(&c),
            &VecDeque::new(),
        );
        assert!(q.samples.back().unwrap().tcp_failed);
    }

    #[test]
    fn stale_radio_values_never_follow_new_checks() {
        let mut q = Quality::default();
        let now = Instant::now();
        let link = Link {
            kind: LinkKind::Wifi,
            device: "Wi-Fi".into(),
            ..Default::default()
        };
        let points = VecDeque::from([Point {
            at: now,
            value: Some(-56),
            changed_ap: false,
            rx: None,
            tx: None,
            channel: Some(36),
            band: String::new(),
        }]);
        for secs in [1, 10] {
            let at = now + Duration::from_secs(secs);
            q.record(at, &link, Some(&check(at, 10.)), &points);
        }
        assert_eq!(q.samples[0].signal_text(), "-56 dBm");
        assert_eq!(q.samples[1].signal, None);
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        for width in [360., 500., 1024.] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Default::default(), vec2(width, 900.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        q.show(ui);
                        assert!(ui.min_rect().width() <= width + 1.);
                    });
            });
        }
    }
}
