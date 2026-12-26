use super::*;
use crate::network::{
    destination::Target,
    intersite::{self, Reading},
};
use std::{net::SocketAddr, sync::mpsc};

#[derive(Default)]
pub(super) struct Panel {
    host: String,
    service: String,
    port: String,
    minutes: u32,
    limit: u32,
    reverse: bool,
    running: Option<Run>,
    target: Option<SocketAddr>,
    samples: Vec<Reading>,
    summary: String,
    iperf_available: Option<(Instant, bool)>,
    results: VecDeque<String>,
    notice: Option<String>,
    deferred: VecDeque<Measurement>,
}

enum Measurement {
    Sample(Instant, SystemTime, Option<Duration>, bool),
    Benchmark(SystemTime, f32),
}

struct Run {
    stop: mpsc::Sender<()>,
    watching: bool,
    updates: mpsc::Receiver<Event>,
    caption: String,
}
enum Event {
    Sample(Instant, Reading),
    Test(String, Option<f32>),
    Done(&'static str),
}

fn address(host: &str, port: &str) -> Result<SocketAddr, &'static str> {
    let target = Target::new(host, port, "", None)?;
    Ok(SocketAddr::new(
        target
            .host
            .parse::<std::net::IpAddr>()
            .map_err(|_| "Use a single IP so the test stays on one endpoint.")?
            .to_canonical(),
        target.port.ok_or("Enter the TCP port.")?,
    ))
}

fn stamp(at: SystemTime) -> String {
    let secs = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        % 86400;
    format!(
        "{:02}:{:02}:{:02} UTC",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}
fn stats(rows: &[Reading]) -> String {
    let mut ms: Vec<_> = rows.iter().filter_map(|r| r.result.ok()).collect();
    ms.sort_unstable();
    let unit = if rows.len() == 1 { "check" } else { "checks" };
    let mut line = format!("{} {unit} · {} failed", rows.len(), rows.len() - ms.len());
    if !ms.is_empty() {
        let mid = ms.len() / 2;
        let median_ms = (ms[(ms.len() - 1) / 2].as_secs_f64() + ms[mid].as_secs_f64()) * 500.;
        let quantile = |p: usize| ms[(ms.len() * p).div_ceil(100) - 1].as_secs_f64() * 1000.;
        line += &format!(
            " · median {:.1} ms · p95 {:.1} ms · peak {:.1} ms",
            median_ms,
            quantile(95),
            quantile(100)
        );
    }
    line
}

fn describe(r: &Reading) -> String {
    let status = match r.result {
        Ok(d) => format!("TCP {:.1} ms", d.as_secs_f64() * 1000.),
        Err(e) => e.message().to_owned(),
    };
    let iface = r.route.as_ref().map_or("", |r| r.device.as_str());
    let src = r
        .route
        .as_ref()
        .and_then(|r| r.src)
        .map(|a| format!(" from {a}"))
        .unwrap_or_default();
    let peer = r.path.map(|p| format!(" · {p}")).unwrap_or_default();
    format!("{} · {status}  {iface}{src}{peer}", stamp(r.at))
}

fn plot(ui: &mut Ui, rows: &[Reading]) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 68.), Sense::hover());
    let paint = ui.painter();
    paint.rect_filled(rect, 4., INPUT);
    let ceiling = rows
        .iter()
        .filter_map(|r| r.result.ok())
        .max()
        .unwrap_or_default()
        .as_secs_f32()
        .max(0.001);
    let dx = rect.width() / rows.len().max(30) as f32;
    for (i, r) in rows.iter().enumerate() {
        let (h, color) = match r.result {
            Ok(d) => ((d.as_secs_f32() / ceiling * 60.).max(3.), SUCCESS),
            Err(_) => (64., WARNING),
        };
        let x = rect.left() + dx * i as f32;
        paint.rect_filled(
            Rect::from_min_size(
                pos2(x, rect.bottom() - 2. - h),
                vec2((dx * 0.83).max(1.).min(dx), h),
            ),
            0.,
            color,
        );
    }
    if let Some(p) = response.hover_pos()
        && let Some(row) = rows.get(((p.x - rect.left()) / dx) as usize)
    {
        response.on_hover_text(describe(row));
    }
}

impl Panel {
    fn failure_end(&self, i: usize) -> String {
        self.samples.get(i + 1).map_or_else(
            || {
                if self.running.as_ref().is_some_and(|r| r.watching) {
                    "recovery pending".into()
                } else {
                    "no recovery observed".into()
                }
            },
            |r| format!("next success {}", stamp(r.at)),
        )
    }

    fn start(&mut self, m: &Arc<Monitor>, test: bool) -> Result<(), &'static str> {
        let addr = address(&self.host, if test { &self.port } else { &self.service })?;
        let revision = m.lock().revision;
        if !m.current_network(revision) {
            return Err("Wait for the network change to finish.");
        }
        let (send, updates) = mpsc::channel();
        let (stop, rx) = mpsc::channel();
        let monitor = m.clone();
        let (limit, reverse, minutes) = (self.limit, self.reverse, self.minutes);
        let direction = if reverse { "Download" } else { "Upload" };
        let caption = if test {
            format!("{direction} · {addr} · {limit} Mb/s target")
        } else {
            format!("Watching {addr} for {minutes} min")
        };
        std::thread::Builder::new()
            .name("waypoint-inter-site".into())
            .spawn(move || {
                let cancel = std::sync::Mutex::new(rx);
                let stopped = std::sync::atomic::AtomicBool::new(false);
                let current = || {
                    use std::sync::atomic::Ordering;
                    if !matches!(
                        cancel.lock().unwrap().try_recv(),
                        Err(mpsc::TryRecvError::Empty)
                    ) {
                        stopped.store(true, Ordering::Relaxed);
                    }
                    !stopped.load(Ordering::Relaxed) && monitor.current_network(revision)
                };
                if test {
                    let measured = intersite::benchmark(addr, reverse, limit, current);
                    let mut mbps = None;
                    let msg = match measured {
                        Ok(rate) if current() => {
                            mbps = Some(rate.mbps as f32);
                            let retries = rate
                                .retries
                                .map(|n| format!(" · {n} retransmits"))
                                .unwrap_or_default();
                            let via = rate.path.map(|p| format!(" · {p}")).unwrap_or_default();
                            format!("{:.1} Mb/s received{retries}{via}", rate.mbps)
                        }
                        Err(problem) if current() => problem.to_owned(),
                        _ => "Stopped or network changed.".into(),
                    };
                    let _ = send.send(Event::Test(
                        format!(
                            "{} · {addr} · {direction} · {limit} Mb/s target · {msg}",
                            stamp(SystemTime::now())
                        ),
                        mbps,
                    ));
                    return;
                }
                let until = Instant::now() + Duration::from_secs(u64::from(minutes) * 60);
                let reason = loop {
                    if !current() {
                        break "Stopped or network changed.";
                    }
                    let start = Instant::now();
                    if start >= until {
                        break "Monitoring complete.";
                    }
                    let r = intersite::sample(addr, current);
                    if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                        break "Monitoring stopped.";
                    }
                    if !monitor.current_network(revision) {
                        break "Network changed. Start a new measurement.";
                    }
                    if send.send(Event::Sample(start, r)).is_err() {
                        return;
                    }
                    let next = (start + Duration::from_secs(5)).min(until);
                    if !matches!(
                        cancel
                            .lock()
                            .unwrap()
                            .recv_timeout(next.saturating_duration_since(Instant::now())),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break "Monitoring stopped.";
                    }
                };
                let _ = send.send(Event::Done(reason));
            })
            .map_err(|_| "Could not start a measurement.")?;
        if !test {
            self.samples.clear();
            self.summary.clear();
            self.target = Some(addr);
        }
        self.running = Some(Run {
            watching: !test,
            stop,
            updates,
            caption,
        });
        Ok(())
    }

    pub(super) fn tick(&mut self, ctx: &Context, history: Option<&mut history::Panel>) {
        if self.running.is_some() {
            ctx.request_repaint_after(Duration::from_millis(350));
        }
        self.drain_history(history);
    }

    pub(super) fn drain_history(&mut self, history: Option<&mut history::Panel>) {
        let previous_count = self.samples.len();
        if let Some(run) = &self.running {
            loop {
                match run.updates.try_recv() {
                    Ok(Event::Sample(start, r)) => {
                        self.deferred.push_back(Measurement::Sample(
                            start,
                            r.at,
                            r.result.ok(),
                            self.samples.is_empty(),
                        ));
                        self.samples.push(r);
                    }
                    Ok(Event::Test(msg, rate)) => {
                        if let Some(rate) = rate {
                            self.deferred
                                .push_back(Measurement::Benchmark(SystemTime::now(), rate));
                        }
                        self.results.push_front(msg);
                        self.results.truncate(10);
                        self.running = None;
                        break;
                    }
                    Ok(Event::Done(reason)) => {
                        self.notice = Some(reason.into());
                        self.running = None;
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.notice = Some("Test worker stopped.".into());
                        self.running = None;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        if self.samples.len() != previous_count {
            self.summary = stats(&self.samples);
        }
        if let Some(history) = history {
            for measurement in self.deferred.drain(..) {
                match measurement {
                    Measurement::Sample(start, at, result, first) => {
                        history.inter_site(start, at, result, first)
                    }
                    Measurement::Benchmark(at, rate) => history.benchmark(at, rate),
                }
            }
        } else {
            // Keep at most one full hour of five-second readings during a keyring prompt.
            let discard = self.deferred.len().saturating_sub(3600 / 5);
            self.deferred.drain(..discard);
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, m: &Arc<Monitor>, enabled: bool) {
        if self.minutes == 0 {
            self.minutes = 15;
            self.service = "443".into();
            self.port = "5201".into();
            self.limit = 100;
        }
        description(
            ui,
            "Use a direct or Tailscale IP. Only test servers you manage.",
        );
        let mut start = None;
        ui.add_enabled_ui(enabled && self.running.is_none(),|ui|{
            widgets::field(ui,"Remote IP",&mut self.host,"IPv4 or IPv6",ui.available_width().min(390.));
            card(ui,|ui|{
                label(ui,text("TCP availability",15.,Weight::Semibold,TEXT));
                description(ui,"Checks every 5 seconds in the background. Starting a watch replaces the previous timeline.");
                ui.horizontal_wrapped(|ui|{
                    widgets::field(ui,"Service port",&mut self.service,"443",96.);
                    widgets::segmented(ui,&mut self.minutes,&[(5,"5 min"),(15,"15 min"),(60,"1 h")]);
                    if Button::primary("Start watch").show(ui).clicked(){start=Some(false)}
                });
            });
            card(ui,|ui|{
                label(ui,text("iPerf3 throughput",15.,Weight::Semibold,TEXT));
                description(ui,"Runs one 10-second TCP transfer with a remote iPerf3 server.");
                let narrow = ui.available_width() < 600.;
                let mut rate = |ui: &mut Ui| {
                    widgets::segmented(ui, &mut self.limit, &[(30, "30"), (100, "100"), (300, "300"), (1000, "1000")]);
                    label(ui, text("Mb/s", 12., Weight::Medium, TEXT_2));
                };
                ui.horizontal(|ui| {
                    widgets::field(ui, "iPerf3 port", &mut self.port, "5201", 96.);
                    widgets::segmented(ui, &mut self.reverse, &[(false, "Upload"), (true, "Download")]);
                    if !narrow {
                        rate(ui);
                    }
                });
                if narrow {
                    ui.horizontal(rate);
                }
                ui.horizontal_wrapped(|ui|{
                    let installed = match self.iperf_available {
                        Some((at, available)) if at.elapsed() < Duration::from_secs(10) => available,
                        _ => {
                            let available = system::on_path("iperf3");
                            self.iperf_available = Some((Instant::now(), available));
                            available
                        }
                    };
                    if Button::new("Run iPerf3").enabled(installed).show(ui).clicked(){start=Some(true)}
                    if installed {description(ui,&format!("About {:.1} MB at the target rate. Can affect live traffic.",self.limit as f64*1.25))}
                    else{description(ui,"Install iPerf3 and add it to PATH.")}
                });
            });
        });
        if let Some(test) = start {
            self.notice = self.start(m, test).err().map(String::from);
        }
        if let Some(run) = &self.running {
            ui.horizontal_wrapped(|ui| {
                pill(ui, &run.caption, ACCENT_TEXT, true);
                if Button::new("Stop").show(ui).clicked() {
                    let _ = run.stop.send(());
                }
            });
        }
        if let Some(msg) = &self.notice {
            description(ui, msg)
        }
        if let Some(addr) = self.target
            && let Some(last) = self.samples.last()
        {
            ui.add(
                egui::Label::new(text(
                    format!("{addr} · {}", self.summary),
                    14.,
                    Weight::Semibold,
                    TEXT,
                ))
                .wrap(),
            );
            plot(ui, &self.samples);
            description(
                ui,
                "Green shows TCP connection time. Amber marks failed checks. Hover for details.",
            );
            description(ui, &describe(last));
            if let Some(i) = self.samples.iter().rposition(|r| r.result.is_err()) {
                let start = self.samples[..i]
                    .iter()
                    .rposition(|r| r.result.is_ok())
                    .map_or(0, |i| i + 1);
                let end = self.failure_end(i);
                description(
                    ui,
                    &format!(
                        "Last failure started {} · {} failed checks · {end}",
                        stamp(self.samples[start].at),
                        i - start + 1
                    ),
                );
            }
        }
        for result in &self.results {
            description(ui, result)
        }
        if !self.results.is_empty() || !self.samples.is_empty() {
            ui.horizontal_wrapped(|ui| {
                if Button::new("Copy report with IPs")
                    .size(Size::Small)
                    .show(ui)
                    .clicked()
                {
                    let mut lines = vec!["Waypoint inter-site results".to_owned()];
                    if let Some(addr) = self.target {
                        lines.push(format!("{addr} · {}", stats(&self.samples)));
                        lines.extend(self.samples.iter().map(describe));
                    }
                    lines.extend(self.results.iter().cloned());
                    ui.ctx().copy_text(lines.join("\n"));
                }
                if Button::ghost("Clear results")
                    .enabled(self.running.is_none())
                    .show(ui)
                    .clicked()
                {
                    self.samples.clear();
                    self.summary.clear();
                    self.results.clear();
                    self.target = None;
                    self.notice = None;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watches_and_benchmarks_finish_before_history_unlocks() {
        let mut panel = Panel::default();
        let ctx = Context::default();
        for watching in [true, false] {
            let (tx, updates) = mpsc::channel();
            panel.running = Some(Run {
                stop: mpsc::channel().0,
                watching,
                updates,
                caption: String::new(),
            });
            if watching {
                tx.send(Event::Sample(
                    Instant::now(),
                    Reading {
                        at: SystemTime::now(),
                        result: Ok(Duration::from_millis(12)),
                        route: None,
                        path: None,
                    },
                ))
                .unwrap();
                tx.send(Event::Done("Finished")).unwrap();
            } else {
                tx.send(Event::Test("20 Mb/s".into(), Some(20.))).unwrap();
            }
            panel.tick(&ctx, None);
            assert!(panel.running.is_none());
        }
        assert_eq!(panel.notice.as_deref(), Some("Finished"));
        assert!(panel.summary.contains("12.0 ms"));
        assert_eq!(panel.results[0], "20 Mb/s");
        assert_eq!(panel.deferred.len(), 2);
        panel.tick(&ctx, Some(&mut history::Panel::default()));
        assert!(panel.deferred.is_empty());
    }

    #[test]
    fn stopped_watch_does_not_promise_more_checks() {
        let mut panel = Panel::default();
        assert_eq!(panel.failure_end(0), "no recovery observed");
        panel.running = Some(Run {
            stop: mpsc::channel().0,
            updates: mpsc::channel().1,
            caption: String::new(),
            watching: true,
        });
        assert_eq!(panel.failure_end(0), "recovery pending");
        panel.running.as_mut().unwrap().watching = false;
        assert_eq!(panel.failure_end(0), "no recovery observed");
    }
    #[test]
    fn throughput_controls_fit_across_the_rate_row_breakpoint() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let monitor = Monitor::without_workers(ctx.clone());
        for installed in [true, false] {
            let mut panel = Panel {
                iperf_available: Some((Instant::now(), installed)),
                ..Default::default()
            };
            for width in [450., 482., 580., 632., 633., 634., 635., 640., 1100.] {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Default::default(), vec2(width, 1000.))),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            panel.show(ui, &monitor, true);
                            assert!(
                                ui.min_rect().width() <= width + 1.,
                                "width {width}, used {:?}",
                                ui.min_rect()
                            );
                        });
                });
            }
        }
    }

    #[test]
    fn one_address_and_one_port_only() {
        for (a, p) in [
            ("example.org", "80"),
            ("0.0.0.0", "5201"),
            ("10.0.0.1/24", "22"),
            ("10.0.0.1", ""),
            ("10.0.0.1", "80-90"),
        ] {
            assert!(address(a, p).is_err())
        }
        assert_eq!(address("::1", "22").unwrap().port(), 22);
    }
    #[test]
    fn failed_checks_are_excluded_from_latency() {
        let rows = [
            Ok(Duration::from_millis(11)),
            Err(crate::network::destination::Issue::Refused),
            Ok(Duration::from_millis(35)),
        ]
        .map(|result| Reading {
            result,
            route: None,
            path: None,
            at: SystemTime::now(),
        });
        assert_eq!(stats(&rows[1..2]), "1 check · 1 failed");
        assert!(stats(&rows[..1]).contains("median 11.0 ms"));
        let mut odd = [35, 11, 16].map(|ms| Reading {
            result: Ok(Duration::from_millis(ms)),
            route: None,
            path: None,
            at: SystemTime::now(),
        });
        assert!(stats(&odd).contains("median 16.0 ms"));
        odd.reverse();
        assert!(stats(&odd).contains("median 16.0 ms"));
        assert_eq!(
            stats(&rows),
            "3 checks · 1 failed · median 23.0 ms · p95 35.0 ms · peak 35.0 ms"
        );
    }
}
