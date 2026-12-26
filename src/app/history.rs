//! Bounded summaries of existing measurements. Never retain identities, raw
//! probe errors, destinations or network configuration in the history file.
use super::*;
use config::privacy::{HistoryLoad, HistoryWriter};
use serde::{Deserialize, Serialize};

const DAY: u64 = 1440;
const MAX_EVENTS: usize = 256;

fn seconds(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Minute {
    at: u64,
    down: Option<f32>,
    up: Option<f32>,
    latency: Option<f32>,
    loss: Option<f32>,
    tcp: Option<f32>,
    checks: u32,
    offline: u32,
    #[serde(default)]
    degraded: u32,
    attempts: u32,
    failures: u32,
}

fn peak(slot: &mut Option<f32>, value: f32) {
    if value.is_finite() && value >= 0. {
        *slot = Some(slot.unwrap_or_default().max(value));
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Debug)]
enum Event {
    Online,
    Degraded,
    Offline,
    Recovery { checks: u32, elapsed: u64 },
    DnsIssue,
    GatewayLoss,
    GatewaySlow,
    NetworkChanged,
    SwitchIssue,
    SwitchLoss(usize),
    SwitchRecovered,
    InterSiteDown,
    InterSiteRecovered,
    Benchmark(f32),
    Relayed(usize),
    Accounts(usize),
    Slow,
    Normal,
}
impl Event {
    fn message(self) -> String {
        match self {
            Self::Online => "Internet online",
            Self::Degraded => "Internet degraded",
            Self::Offline => "Internet offline",
            Self::Recovery { checks, elapsed } => {
                return format!(
                    "Internet reachable · {checks} failed checks · {elapsed}s since first failure"
                );
            }
            Self::DnsIssue => "Internet degraded · DNS lookup failed",
            Self::GatewayLoss => "Internet degraded · gateway loss ≥ 20%",
            Self::GatewaySlow => "Internet degraded · gateway latency above 100 ms",
            Self::NetworkChanged => "Network changed",
            Self::SwitchIssue => "Switch monitor needs attention",
            Self::SwitchLoss(count) => {
                return format!("Switch errors or discards · {count} affected ports");
            }
            Self::SwitchRecovered => "Switch monitor recovered",
            Self::InterSiteDown => "Inter-site TCP check failed",
            Self::InterSiteRecovered => "Inter-site TCP check recovered",
            Self::Benchmark(rate) => {
                return format!("Inter-site throughput · {}", format_rate(rate));
            }
            Self::Relayed(count) => return format!("Relayed peers · {count}"),
            Self::Accounts(count) => return format!("Parallel accounts connected · {count}"),
            Self::Slow => "Internet latency ≥ 150 ms for two checks",
            Self::Normal => "Internet latency below 120 ms",
        }
        .into()
    }
    fn warning(self) -> bool {
        matches!(
            self,
            Self::Degraded
                | Self::DnsIssue
                | Self::GatewayLoss
                | Self::GatewaySlow
                | Self::Offline
                | Self::InterSiteDown
                | Self::SwitchIssue
                | Self::SwitchLoss(_)
                | Self::Slow
        )
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Log {
    #[serde(skip)]
    dirty: bool,
    keep: bool,
    minutes: VecDeque<Minute>,
    events: VecDeque<(u64, Event)>,
}
impl Log {
    fn minute(&mut self, at: u64) -> &mut Minute {
        self.dirty = true;
        let at = at / 60;
        if let Some(last) = self.minutes.back()
            && last.at == at
        {
            return self.minutes.back_mut().expect("last minute is present");
        }
        let index = self
            .minutes
            .binary_search_by_key(&at, |m| m.at)
            .unwrap_or_else(|i| {
                self.minutes.insert(
                    i,
                    Minute {
                        at,
                        ..Default::default()
                    },
                );
                i
            });
        &mut self.minutes[index]
    }
    fn trim(&mut self, now: u64) {
        let before = (self.minutes.len(), self.events.len());
        let end = now / 60;
        self.minutes.retain(|m| m.at <= end && end - m.at < DAY);
        self.minutes.truncate(DAY as usize);
        self.events
            .retain(|(at, _)| *at <= now && now - at < DAY * 60);
        self.events.truncate(MAX_EVENTS);
        self.dirty |= before != (self.minutes.len(), self.events.len());
    }
    fn push(&mut self, now: u64, event: Event) {
        self.dirty = true;
        // Background checks can complete out of order. Preserve newest-first
        // pagination and keep a delayed result from evicting a newer event.
        let index = self.events.partition_point(|(at, _)| *at > now);
        self.events.insert(index, (now, event));
        self.events.truncate(MAX_EVENTS);
    }
}

#[derive(Default)]
struct Latency {
    high: bool,
    alert: bool,
}
impl Latency {
    fn observe(&mut self, ms: f32) -> Option<Event> {
        let high = ms >= 150.;
        let previous = std::mem::replace(&mut self.high, high);
        if high && previous && !self.alert {
            self.alert = true;
            Some(Event::Slow)
        } else if ms < 120. && self.alert {
            self.alert = false;
            Some(Event::Normal)
        } else {
            None
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    log: Log,
    loading: Job<HistoryLoad<Log>>,
    retry_load: Option<Instant>,
    writer: Option<HistoryWriter>,
    saving: Option<std::thread::JoinHandle<(HistoryWriter, bool)>>,
    removal_pending: bool,
    last_trim: Option<u64>,
    outage: Option<(u64, u32)>,
    ready: bool,
    storage_error: bool,
    flush: bool,
    saved: Option<Instant>,
    checked: Option<Instant>,
    sampled: Option<Instant>,
    tick: Option<Instant>,
    revision: Option<u64>,
    verdict: Option<Event>,
    latency: Latency,
    switch: Option<switches::Health>,
    accounts: usize,
    relays: usize,
    range: u64,
    confirm: bool,
    more: usize,
    alerts: [Option<Event>; 3],
    cleared: Option<Instant>,
    last_inter_site: Option<bool>,
}

impl Desktop {
    pub(super) fn record_history(&mut self, ctx: &Context, v: &View) {
        let panel = &mut self.history;
        let now = seconds(SystemTime::now());
        let ready = self.inventory_startup.is_none() && panel.storage(ctx, now);
        self.intersite.tick(ctx, ready.then_some(panel));
        if !ready {
            return;
        }
        self.collect_history(ctx, v, now);
        for event in std::mem::take(&mut self.history.alerts)
            .into_iter()
            .flatten()
        {
            if v.settings.notifications {
                self.m.info(event.message(), Tone::Error);
            }
        }
    }

    fn collect_history(&mut self, ctx: &Context, v: &View, now: u64) {
        let panel = &mut self.history;
        let instant = Instant::now();
        let idle = v.link.device.is_empty()
            && self.page != Page::History
            && panel.accounts == 0
            && panel.switch.is_none();
        let interval = Duration::from_secs(if idle { 30 } else { 5 });
        if panel.revision == Some(v.revision)
            && !v.checks.as_ref().is_some_and(|c| panel.unseen(c.at))
            && let Some(last) = panel.tick
            && instant.duration_since(last) < interval
        {
            ctx.request_repaint_after(
                (interval - instant.duration_since(last)).max(Duration::from_millis(50)),
            );
            return;
        }
        ctx.request_repaint_after(interval);
        panel.tick = Some(instant);
        panel.capture(&self.m, instant, now);
        let accounts = self.tailnets.connected();
        if accounts != panel.accounts {
            panel.accounts = accounts;
            panel.log.push(now, Event::Accounts(accounts));
        }
        let relays = self.tailnets.relayed_peers();
        if relays != panel.relays {
            panel.relays = relays;
            panel.log.push(now, Event::Relayed(relays));
        }
        use switches::Health::{Attention, Healthy, Loss};
        let switch = self.switches.health();
        match (panel.switch, switch) {
            (None | Some(Healthy), Some(Attention)) => panel.event(now, Event::SwitchIssue),
            (None | Some(Healthy | Attention), Some(Loss(count))) => {
                panel.event(now, Event::SwitchLoss(count))
            }
            (Some(Attention | Loss(_)), Some(Healthy)) => panel.event(now, Event::SwitchRecovered),
            _ => {}
        }
        panel.switch = switch;
        if panel.last_trim != Some(now / 60) {
            panel.log.trim(now);
            panel.last_trim = Some(now / 60);
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let panel = &mut self.history;
        if !panel.ready {
            return;
        }
        panel.finish_write();
        if panel.log.keep {
            self.intersite.drain_history(Some(panel));
            let now = seconds(SystemTime::now());
            panel.capture(&self.m, Instant::now(), now);
            panel.log.trim(now);
        }
        if panel.persist_final().is_err() {
            eprintln!("Could not save the final Waypoint monitoring history change.");
        }
    }
}

fn availability(checks: u64, offline: u64) -> Option<f64> {
    (checks > 0).then(|| checks.saturating_sub(offline) as f64 * 100. / checks as f64)
}

impl Panel {
    fn unseen(&self, at: Instant) -> bool {
        self.checked.is_none_or(|last| at > last)
    }

    fn network(&mut self, revision: u64, at: u64) {
        if self
            .revision
            .replace(revision)
            .is_some_and(|old| old != revision)
        {
            self.log.push(at, Event::NetworkChanged);
            self.latency = Latency::default();
            self.verdict = None;
            self.outage = None;
            self.alerts[0] = None;
        }
    }

    fn capture(&mut self, monitor: &Monitor, instant: Instant, now: u64) {
        let state = monitor.lock();
        let samples = state.traffic.series();
        let start = samples.partition_point(|s| self.sampled.is_some_and(|at| s.at <= at));
        for s in samples.range(start..) {
            let m = self
                .log
                .minute(now.saturating_sub(instant.saturating_duration_since(s.at).as_secs()));
            peak(&mut m.down, s.down_mbps);
            peak(&mut m.up, s.up_mbps);
            self.sampled = Some(s.at);
        }
        let n = state.history.partition_point(|r| self.unseen(r.checks.at));
        for record in state.history.range(..n).rev() {
            self.check(record);
        }
        self.network(state.revision, now);
    }
    fn finish_write(&mut self) {
        if let Some(writer) = self.saving.take() {
            self.storage_error = match writer.join() {
                Ok((version, success)) => {
                    self.writer = Some(version);
                    !success
                }
                Err(_) => true,
            };
            if !self.storage_error {
                self.removal_pending = false;
            }
        }
    }
    fn persist_final(&mut self) -> Result<(), String> {
        if (self.log.keep || self.removal_pending || self.flush)
            && let Some(writer) = &mut self.writer
        {
            writer.persist(self.log.keep.then_some(&self.log))?;
        }
        Ok(())
    }
    fn clear(&mut self, instant: Instant) {
        self.sampled = Some(instant);
        self.checked = Some(instant);
        self.outage = None;
        self.verdict = None;
        self.latency = Latency::default();
        self.log.minutes.clear();
        self.log.events.clear();
        self.alerts = [None; 3];
        self.cleared = Some(instant);
        self.last_inter_site = None;
        self.more = 0;
        self.confirm = false;
        self.flush = true;
    }
    fn event(&mut self, at: u64, event: Event) {
        self.log.push(at, event);
        match event {
            Event::Slow => self.alerts[0] = Some(event),
            Event::Normal => self.alerts[0] = None,
            Event::InterSiteDown => self.alerts[1] = Some(event),
            Event::InterSiteRecovered => self.alerts[1] = None,
            Event::SwitchIssue | Event::SwitchLoss(_) => self.alerts[2] = Some(event),
            Event::SwitchRecovered => self.alerts[2] = None,
            _ => {}
        }
    }
    fn check(&mut self, record: &CheckRecord) {
        self.checked = Some(record.checks.at);
        let at = seconds(record.at);
        self.network(record.revision, at);
        let event = match record.verdict {
            Verdict::Online => Event::Online,
            Verdict::Offline(_) => Event::Offline,
            Verdict::Degraded(_) => match &record.checks.gateway {
                Probe::Ok(p) if p.significant_partial_loss() => Event::GatewayLoss,
                Probe::Ok(p) if p.avg_ms.is_some_and(|ms| ms > 100.) => Event::GatewaySlow,
                _ if matches!(record.checks.dns_ms, Probe::Failed(_)) => Event::DnsIssue,
                _ => Event::Degraded,
            },
        };
        let bucket = self.log.minute(at);
        bucket.checks = bucket.checks.saturating_add(1);
        if event == Event::Offline {
            bucket.offline = bucket.offline.saturating_add(1);
            let (_, count) = self.outage.get_or_insert((at, 0));
            *count = count.saturating_add(1);
        } else if event != Event::Online {
            bucket.degraded = bucket.degraded.saturating_add(1);
        }
        if let Probe::Ok(ping) = &record.checks.gateway {
            peak(&mut bucket.loss, ping.loss_pct);
        }
        if let Probe::Ok(ms) = record.checks.internet_ms {
            peak(&mut bucket.latency, ms);
            if let Some(event) = self.latency.observe(ms) {
                self.event(at, event);
            }
        } else {
            self.latency.high = false;
        }
        if event != Event::Offline
            && let Some((start, checks)) = self.outage.take()
            && let Some(elapsed) = at.checked_sub(start)
        {
            self.event(at, Event::Recovery { checks, elapsed });
            if event == Event::Online {
                self.verdict = Some(event);
            }
        }
        if self.verdict.replace(event) != Some(event) {
            self.event(at, event);
        }
    }
    pub(super) fn inter_site(
        &mut self,
        started: Instant,
        at: SystemTime,
        result: Option<Duration>,
        first: bool,
    ) {
        if self.cleared.is_some_and(|cutoff| started <= cutoff) {
            return;
        }
        if first {
            self.last_inter_site = None;
        }
        let previous = self.last_inter_site.replace(result.is_some());
        let at = seconds(at);
        let bucket = self.log.minute(at);
        bucket.attempts = bucket.attempts.saturating_add(1);
        if let Some(duration) = result {
            peak(&mut bucket.tcp, duration.as_secs_f32() * 1000.);
            if previous == Some(false) {
                self.event(at, Event::InterSiteRecovered);
            }
        } else {
            bucket.failures = bucket.failures.saturating_add(1);
            if previous != Some(false) {
                self.event(at, Event::InterSiteDown);
            }
        }
    }
    pub(super) fn benchmark(&mut self, at: SystemTime, rate: f32) {
        self.event(seconds(at), Event::Benchmark(rate));
    }
    fn storage(&mut self, ctx: &Context, now: u64) -> bool {
        if !self.ready {
            if let Some(result) = self.loading.poll() {
                match result {
                    Ok(None) => {
                        let delay = Duration::from_secs(1);
                        self.retry_load = Some(Instant::now() + delay);
                        ctx.request_repaint_after(delay);
                        return false;
                    }
                    Ok(Some((mut data, writer))) => {
                        self.ready = true;
                        self.writer = Some(writer);
                        if !data.keep {
                            return true;
                        }
                        // Older logs used insertion order for delayed measurements.
                        data.events
                            .make_contiguous()
                            .sort_by_key(|(at, _)| std::cmp::Reverse(*at));
                        data.trim(now);
                        let rows = data.minutes.make_contiguous();
                        rows.sort_unstable_by_key(|m| m.at);
                        data.minutes.shrink_to_fit();
                        data.events.shrink_to_fit();
                        self.log = data;
                        self.saved = Some(Instant::now());
                    }
                    Err(_) => {
                        self.ready = true;
                        self.storage_error = true;
                    }
                }
            } else {
                if let Some(retry) = self.retry_load
                    && let Some(delay) = retry.checked_duration_since(Instant::now())
                {
                    ctx.request_repaint_after(delay);
                    return false;
                }
                if !self.loading.busy() {
                    self.retry_load = None;
                    self.loading.start(HistoryWriter::open);
                }
                ctx.request_repaint_after(Duration::from_millis(100));
                return false;
            }
        }
        if self
            .saving
            .as_ref()
            .is_some_and(|writer| writer.is_finished())
        {
            self.finish_write();
        }
        let due = (self.log.keep && (self.log.dirty || self.storage_error) || self.removal_pending)
            && self
                .saved
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(60));
        if self.saving.is_none() && (self.flush || due) {
            self.flush = false;
            let Some(mut writer) = self.writer else {
                return true;
            };
            self.saved = Some(Instant::now());
            let data = self.log.keep.then(|| self.log.clone());
            self.removal_pending = data.is_none();
            match std::thread::Builder::new()
                .name("waypoint-history".into())
                .spawn(move || {
                    let success = writer.persist(data.as_ref()).is_ok();
                    (writer, success)
                }) {
                Ok(writer) => {
                    self.saving = Some(writer);
                    self.log.dirty = false;
                }
                Err(_) => self.storage_error = true,
            }
        }
        if self.saving.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        true
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        const AVAILABILITY_HINT: &str = "Share of completed internet checks with a response. Degraded checks count as reachable. Unmeasured periods are excluded.";
        if !self.ready {
            description(ui, "Loading history…");
            return;
        }
        if self.range == 0 {
            self.range = 60;
        }
        const STORAGE_HINT: &str = "Saves numeric measurements and events once a minute for up to 24 hours. Turning this off deletes the file.";
        ui.horizontal_wrapped(|ui| {
            if widgets::segmented(
                ui,
                &mut self.range,
                &[(60, "1 hour"), (360, "6 hours"), (DAY, "24 hours")],
            ) {
                self.more = 0;
            }
            ui.add_space(12.);
            ui.add_enabled_ui(self.saving.is_none() && self.writer.is_some(), |ui| {
                if widgets::toggle(ui, &mut self.log.keep, "Save history locally").changed() {
                    self.flush = true;
                    ui.ctx().request_repaint();
                }
                description(ui, "Save locally");
            })
            .response
            .on_hover_text(STORAGE_HINT);
            if self.confirm {
                if Button::danger("Clear history").show(ui).clicked() {
                    self.clear(Instant::now());
                    ui.ctx().request_repaint();
                }
                if Button::ghost("Cancel").show(ui).clicked() {
                    self.confirm = false;
                }
            } else if Button::ghost("Clear…").show(ui).clicked() {
                self.confirm = true;
            }
            if self.saving.is_some() || self.flush {
                description(ui, "Saving…");
            }
        });
        if self.storage_error {
            banner(
                ui,
                WARNING,
                "History storage failed or changed in another window. Previous data may remain on disk. Restart Waypoint to reload.",
            );
        }
        let now = seconds(SystemTime::now());
        let first = (now / 60 + 1).saturating_sub(self.range);
        let start = self.log.minutes.partition_point(|m| m.at < first);
        let rows = self
            .log
            .minutes
            .range(start..)
            .take_while(|m| m.at <= now / 60);
        let mut checks = 0u64;
        let mut offline = 0u64;
        let mut degraded = 0u64;
        let mut attempts = 0u64;
        let mut failed = 0u64;
        let mut loss: Option<f32> = None;
        let mut down = None;
        let mut up = None;
        let mut latency = None;
        let mut tcp = None;
        for m in rows {
            checks += u64::from(m.checks);
            offline += u64::from(m.offline);
            degraded += u64::from(m.degraded);
            attempts += u64::from(m.attempts);
            failed += u64::from(m.failures);
            for (value, slot) in [
                (m.loss, &mut loss),
                (m.down, &mut down),
                (m.up, &mut up),
                (m.latency, &mut latency),
                (m.tcp, &mut tcp),
            ] {
                if let Some(v) = value {
                    peak(slot, v);
                }
            }
        }
        ui.add_space(10.);
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                label(ui, text("Minute peaks", 15., Weight::Semibold, TEXT));
                if let Some(pct) = availability(checks, offline) {
                    label(
                        ui,
                        text(
                            format!("{pct:.2}% reachable"),
                            13.,
                            Weight::Medium,
                            if offline == 0 {
                                SUCCESS
                            } else if offline == checks {
                                DANGER
                            } else {
                                WARNING
                            },
                        ),
                    )
                    .on_hover_text(AVAILABILITY_HINT);
                    description(
                        ui,
                        &format!(
                            "{checks} {} · {offline} offline · {degraded} degraded",
                            if checks == 1 { "check" } else { "checks" }
                        ),
                    );
                } else {
                    description(ui, "No internet checks in this period");
                }
                if let Some(loss) = loss {
                    description(ui, &format!("Gateway loss up to {loss:.0}%"));
                }
                if attempts > 0 {
                    description(
                        ui,
                        &format!("{failed} failed / {attempts} inter-site checks"),
                    );
                }
            });
            if down.is_some() || up.is_some() {
                self.chart(
                    ui,
                    first,
                    "Download",
                    down,
                    SERIES_DOWN,
                    |m| m.down,
                    format_rate,
                );
                self.chart(ui, first, "Upload", up, SERIES_UP, |m| m.up, format_rate);
            }
            let ms = |v: f32| format!("{v:.1} ms");
            if latency.is_some() {
                self.chart(ui, first, "Internet", latency, SUCCESS, |m| m.latency, ms);
            }
            if tcp.is_some() {
                self.chart(ui, first, "Inter-site TCP", tcp, WARNING, |m| m.tcp, ms);
            }
            if down.is_none() && up.is_none() && latency.is_none() && tcp.is_none() {
                description(ui, "Waiting for traffic or latency samples.");
            } else {
                time_axis(ui, first, self.range);
                description(ui, "Gaps indicate missing samples. Hover for values.");
            }
        });
        ui.add_space(12.);
        label(ui, text("Events", 15., Weight::Semibold, TEXT));
        let mut rendered = 0;
        for &(at, event) in &self.log.events {
            if at > now || at / 60 < first {
                continue;
            }
            if rendered == 25 + self.more {
                if Button::ghost("Show more events").show(ui).clicked() {
                    self.more += 25;
                }
                break;
            }
            rendered += 1;
            ui.horizontal_wrapped(|ui| {
                label(ui, mono_text(clock(at, "%H:%M:%S"), 12., TEXT_3));
                label(
                    ui,
                    text(
                        event.message(),
                        13.,
                        Weight::Medium,
                        if event == Event::Offline {
                            DANGER
                        } else if event.warning() {
                            WARNING
                        } else {
                            TEXT
                        },
                    ),
                );
                description(ui, &format_ago(Duration::from_secs(now.saturating_sub(at))));
            });
        }
        if rendered == 0 {
            description(ui, "No events in this period.");
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn chart(
        &self,
        ui: &mut Ui,
        first: u64,
        name: &str,
        max: Option<f32>,
        color: Color32,
        get: fn(&Minute) -> Option<f32>,
        format: fn(f32) -> String,
    ) {
        let Some(max) = max else {
            return;
        };
        label(ui, text(name, 13., Weight::Medium, color));
        let (full, response) =
            ui.allocate_exact_size(vec2(ui.available_width().max(1.), 46.), Sense::hover());
        if !ui.is_rect_visible(full) {
            return;
        }
        let rect = Rect::from_min_max(pos2(full.left() + AXIS_W, full.top()), full.max);
        for (y, anchor, value) in [
            (rect.top(), Align2::RIGHT_TOP, format(max)),
            (rect.bottom(), Align2::RIGHT_BOTTOM, "0".into()),
        ] {
            ui.painter()
                .text(pos2(rect.left() - 8., y), anchor, value, mono(11.), TEXT_3);
        }
        let paint = ui.painter_at(rect);
        paint.rect_filled(rect, 4., INPUT);
        let width = rect.width() / self.range as f32;
        let mut bars = egui::Mesh::default();
        for m in self.log.minutes.iter().rev().take_while(|m| m.at >= first) {
            if m.at - first >= self.range {
                continue;
            }
            if let Some(v) = get(m) {
                let x = rect.left() + width * (m.at - first) as f32;
                let h = (v / max.max(f32::EPSILON) * 42.).max(2.);
                bars.add_colored_rect(
                    Rect::from_min_size(
                        pos2(x, rect.bottom() - h),
                        vec2((width - 1.).max(1.).min(width), h),
                    ),
                    color,
                );
            }
        }
        paint.add(bars);
        if let Some(p) = response.hover_pos()
            && p.x >= rect.left()
        {
            let at = first + (((p.x - rect.left()) / width) as u64).min(self.range - 1);
            let value = self
                .log
                .minutes
                .binary_search_by_key(&at, |m| m.at)
                .ok()
                .and_then(|i| get(&self.log.minutes[i]))
                .map(format)
                .unwrap_or_else(|| "No sample".into());
            response.on_hover_text(format!("{} · {value}", clock(at * 60, "%H:%M")));
        }
    }
}

/// Room for the value labels beside each chart.
const AXIS_W: f32 = 76.;

/// Start, middle and end of the charted period, in local time.
fn time_axis(ui: &mut Ui, first: u64, range: u64) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().max(1.), 14.), Sense::hover());
    // A day starts and ends at the same clock time, so name the day too.
    let pattern = if range >= DAY { "%a %H:%M" } else { "%H:%M" };
    let left = rect.left() + AXIS_W;
    for (x, anchor, minute) in [
        (left, Align2::LEFT_CENTER, first),
        (
            (left + rect.right()) / 2.,
            Align2::CENTER_CENTER,
            first + range / 2,
        ),
        (rect.right(), Align2::RIGHT_CENTER, first + range),
    ] {
        ui.painter().text(
            pos2(x, rect.center().y),
            anchor,
            clock(minute * 60, pattern),
            mono(11.),
            TEXT_3,
        );
    }
}

/// Unix seconds as this computer's wall-clock time.
fn clock(seconds: u64, pattern: &str) -> String {
    chrono::DateTime::from_timestamp(seconds as i64, 0).map_or_else(
        || "—".into(),
        |t| t.with_timezone(&chrono::Local).format(pattern).to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_gateway_loss_is_a_peak_even_with_working_internet() {
        use crate::network::Ping;
        let mut panel = Panel::default();
        let mut record = CheckRecord {
            revision: 0,
            at: SystemTime::UNIX_EPOCH,
            verdict: Verdict::Online,
            checks: Checks {
                gateway: Probe::Ok(Ping {
                    avg_ms: Some(1.),
                    jitter_ms: None,
                    loss_pct: 0.,
                }),
                dns_ms: Probe::Ok(1.),
                internet_ms: Probe::Ok(10.),
                internet_target: None,
                public_ip: None,
                at: Instant::now(),
            },
        };
        panel.check(&record);
        record.checks.gateway = Probe::Ok(Ping::NO_REPLIES);
        assert_eq!(ping_text(&record.checks.gateway), "100% loss");
        panel.check(&record);
        assert_eq!(panel.log.minutes[0].loss, Some(100.));
        assert_eq!(panel.log.minutes[0].offline, 0);
        record.checks.dns_ms = Probe::Failed("No answer".into());
        record.verdict = Verdict::Degraded("DNS".into());
        panel.check(&record);
        assert_eq!(panel.log.events[0].1, Event::DnsIssue);
    }

    #[test]
    fn check_errors_and_targets_do_not_enter_the_saved_log() {
        let mut panel = Panel::default();
        let err = "private-site.invalid";
        let record = CheckRecord {
            revision: 0,
            at: SystemTime::now(),
            verdict: Verdict::Offline(err.into()),
            checks: Checks {
                gateway: Probe::Failed(err.into()),
                dns_ms: Probe::Failed(err.into()),
                internet_ms: Probe::Failed(err.into()),
                internet_target: Some("192.0.2.10:443".parse().unwrap()),
                public_ip: Some(Probe::Ok("192.0.2.11".into())),
                at: Instant::now(),
            },
        };
        panel.check(&record);
        let saved = serde_json::to_string(&panel.log).unwrap();
        assert!(!saved.contains(err) && !saved.contains("192.0.2."));
        assert_eq!(panel.log.minutes[0].offline, 1);
        let now = Instant::now();
        panel.clear(now);
        assert!(panel.log.minutes.is_empty() && panel.log.events.is_empty());
        assert!(panel.checked.unwrap() >= record.checks.at);
        assert_eq!(panel.sampled, Some(now));
        assert!(panel.flush);
        assert!(panel.outage.is_none());
    }
    #[test]
    fn queued_checks_cannot_recover_another_network_or_combine_slow_samples() {
        let mut panel = Panel::default();
        let mut record = CheckRecord {
            revision: 1,
            at: SystemTime::UNIX_EPOCH,
            verdict: Verdict::Offline(String::new()),
            checks: Checks {
                gateway: Probe::Failed(String::new()),
                dns_ms: Probe::Failed(String::new()),
                internet_ms: Probe::Failed(String::new()),
                internet_target: None,
                public_ip: None,
                at: Instant::now(),
            },
        };
        panel.check(&record);
        record.verdict = Verdict::Online;
        record.checks.internet_ms = Probe::Ok(170.);
        for revision in [2, 3] {
            record.revision = revision;
            record.at += Duration::from_secs(10);
            record.checks.at += Duration::from_secs(10);
            panel.check(&record);
        }
        assert_eq!(panel.log.minutes[0].checks, 3);
        assert_eq!(panel.log.minutes[0].offline, 1);
        assert_eq!(
            panel
                .log
                .events
                .iter()
                .filter(|(_, e)| *e == Event::NetworkChanged)
                .count(),
            2
        );
        assert!(
            !panel
                .log
                .events
                .iter()
                .any(|(_, e)| matches!(e, Event::Recovery { .. } | Event::Slow))
        );
        panel.check(&record);
        assert!(panel.alerts.contains(&Some(Event::Slow)));
        panel.network(4, 30);
        assert!(!panel.alerts.contains(&Some(Event::Slow)));
    }

    #[test]
    fn clear_rejects_inflight_samples_and_resets_transitions() {
        let mut panel = Panel::default();
        let cutoff = Instant::now();
        let at = SystemTime::UNIX_EPOCH;
        panel.inter_site(cutoff, at, None, true);
        panel.clear(cutoff);
        assert!(!panel.unseen(cutoff - Duration::from_millis(1)));
        assert!(!panel.unseen(cutoff));
        assert!(panel.unseen(cutoff + Duration::from_millis(1)));
        panel.inter_site(cutoff, at, None, false);
        assert!(panel.log.minutes.is_empty() && panel.log.events.is_empty());
        panel.inter_site(
            cutoff + Duration::from_secs(1),
            at,
            Some(Duration::from_millis(10)),
            false,
        );
        assert_eq!(panel.log.minutes[0].attempts, 1);
        assert!(panel.log.events.is_empty());
    }

    #[test]
    fn queued_recovery_cancels_only_the_matching_warning() {
        let mut panel = Panel::default();
        panel.event(1, Event::Slow);
        panel.event(2, Event::SwitchLoss(3));
        panel.event(3, Event::InterSiteDown);
        panel.event(4, Event::Normal);
        panel.event(5, Event::InterSiteRecovered);
        assert_eq!(
            panel.alerts.into_iter().flatten().collect::<Vec<_>>(),
            [Event::SwitchLoss(3)]
        );
        panel.event(6, Event::SwitchRecovered);
        assert!(panel.alerts.into_iter().flatten().next().is_none());
        assert_eq!(panel.log.events.len(), 6);
    }

    #[test]
    fn failed_checks_are_grouped_until_a_response() {
        let mut panel = Panel::default();
        let mut record = CheckRecord {
            revision: 0,
            at: SystemTime::UNIX_EPOCH,
            verdict: Verdict::Offline(String::new()),
            checks: Checks {
                gateway: Probe::Failed(String::new()),
                dns_ms: Probe::Failed(String::new()),
                internet_ms: Probe::Failed(String::new()),
                internet_target: None,
                public_ip: None,
                at: Instant::now(),
            },
        };
        panel.check(&record);
        record.at += Duration::from_secs(30);
        panel.check(&record);
        record.at += Duration::from_secs(30);
        record.verdict = Verdict::Degraded(String::new());
        record.checks.internet_ms = Probe::Ok(5.);
        panel.check(&record);
        assert_eq!(panel.log.events.len(), 3);
        assert_eq!(panel.log.events[0].1, Event::DnsIssue);
        assert_eq!(
            panel.log.events[1].1,
            Event::Recovery {
                checks: 2,
                elapsed: 60
            }
        );
        assert_eq!(panel.log.events[2].1, Event::Offline);
        assert_eq!(panel.log.minutes[1].degraded, 1);
        assert_eq!(availability(0, 0), None);
        assert_eq!(availability(4, 1), Some(75.));
    }

    #[test]
    fn shutdown_waits_for_earlier_writes_and_retries_failed_removal() {
        let mut panel = Panel {
            removal_pending: true,
            saving: Some(std::thread::spawn(|| (HistoryWriter::default(), false))),
            ..Default::default()
        };
        panel.finish_write();
        assert!(panel.storage_error && panel.removal_pending);
        assert!(panel.saving.is_none());
        panel.saving = Some(std::thread::spawn(|| (HistoryWriter::default(), true)));
        panel.finish_write();
        assert!(!panel.storage_error && !panel.removal_pending);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn history_load_retries_a_busy_inventory_and_restores_saved_events() {
        let Some(dir) = config::privacy::history_test_dir() else {
            return;
        };
        let (_, mut writer) = HistoryWriter::open::<Log>().unwrap().unwrap();
        let mut log = Log {
            keep: true,
            ..Default::default()
        };
        log.push(100, Event::Online);
        writer.persist(Some(&log)).unwrap();
        let guard = std::fs::File::open(dir.join(".inventory.lock")).unwrap();
        guard.try_lock().unwrap();
        let result = HistoryWriter::open::<Log>();
        assert!(matches!(result, Ok(None)));
        drop(guard);

        let ctx = Context::default();
        let mut panel = Panel::default();
        panel.loading.start(move || result);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !panel.storage(&ctx, 110) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(panel.log.keep && !panel.storage_error);
        assert_eq!(panel.log.events[0], (100, Event::Online));
        panel.log.keep = false;
        panel.flush = true;
        panel.persist_final().unwrap();
        assert!(!dir.join("history-v1.json").exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn deletion_invalidates_other_windows_and_survives_restart() {
        let Some(dir) = config::privacy::history_test_dir() else {
            return;
        };
        let path = dir.join("history-v1.json");
        let open = || {
            let (log, writer) = HistoryWriter::open().unwrap().unwrap();
            Panel {
                log,
                writer: Some(writer),
                ready: true,
                ..Default::default()
            }
        };
        let ctx = Context::default();
        let flush = |panel: &mut Panel| {
            panel.flush = true;
            assert!(panel.storage(&ctx, 100));
            panel.finish_write();
        };
        for deleting_exits_first in [true, false] {
            let mut initially_empty = open();
            assert!(!initially_empty.log.keep);
            let mut a = open();
            a.log.keep = true;
            a.log.push(100, Event::Online);
            flush(&mut a);
            assert!(!a.storage_error && path.is_file());
            let mut b = open();
            assert!(b.log.keep);
            a.log.push(110, Event::Offline);
            flush(&mut a);
            assert!(!a.storage_error);
            assert!(b.persist_final().is_err());
            assert_eq!(open().log.events.len(), 2);
            b.log.keep = false;
            flush(&mut b);
            assert!(!b.storage_error && !path.exists());
            if deleting_exits_first {
                b.persist_final().unwrap();
            }
            flush(&mut a);
            assert!(a.storage_error && !path.exists());
            assert!(a.persist_final().is_err());
            if !deleting_exits_first {
                b.persist_final().unwrap();
            }
            initially_empty.log.keep = true;
            assert!(initially_empty.persist_final().is_err());
            assert!(!path.exists() && !open().log.keep);

            // Even recreating identical bytes must not revive an old writer.
            b.log = a.log.clone();
            flush(&mut b);
            assert!(!b.storage_error && path.is_file());
            assert!(a.persist_final().is_err());
            a.log.keep = false;
            a.flush = true;
            assert!(a.persist_final().is_err() && path.is_file());
            b.log.keep = false;
            flush(&mut b);
            assert!(!b.storage_error && !path.exists());
        }
    }
    #[test]
    fn unchanged_log_does_not_request_another_write() {
        let mut log = Log::default();
        log.push(100, Event::Online);
        assert!(log.dirty);
        let mut restored: Log = serde_json::from_slice(&serde_json::to_vec(&log).unwrap()).unwrap();
        restored.trim(101);
        assert!(!restored.dirty);
        restored.trim(100 + DAY * 60);
        assert!(restored.dirty);
    }
    #[test]
    fn retains_only_bounded_recent_measurements() {
        let mut log = Log::default();
        for i in 0..3000 {
            log.minute(i * 60);
            log.push(i * 60, Event::Online);
        }
        log.trim(2999 * 60);
        assert_eq!(log.minutes.len(), 1440);
        assert_eq!(log.events.len(), MAX_EVENTS);
        log.trim(310);
        assert!(log.minutes.is_empty() && log.events.is_empty());
    }
    #[test]
    fn late_events_keep_the_newest_page_in_timestamp_order() {
        let mut log = Log::default();
        for i in 1..=MAX_EVENTS as u64 {
            log.push(i * 2, Event::Online);
        }
        log.push(1, Event::Offline);
        assert_eq!(log.events.back(), Some(&(2, Event::Online)));
        log.push(301, Event::SwitchIssue);
        log.push(301, Event::SwitchRecovered);
        let index = log.events.iter().position(|e| e.0 == 301).unwrap();
        assert_eq!(log.events[index - 1].0, 302);
        assert_eq!(log.events[index].1, Event::SwitchRecovered);
        assert_eq!(log.events[index + 1].1, Event::SwitchIssue);
        assert_eq!(log.events[index + 2].0, 300);
        assert_eq!(log.events.len(), MAX_EVENTS);
    }

    #[test]
    fn late_measurements_preserve_peaks_and_gaps() {
        let mut log = Log::default();
        peak(&mut log.minute(180).down, 23.);
        peak(&mut log.minute(64).down, 5.);
        peak(&mut log.minute(70).down, 2.);
        assert_eq!(log.minutes.len(), 2);
        assert_eq!(log.minutes[0].down, Some(5.));
        assert_eq!(log.minutes[0].up, None);
        assert_eq!(log.minutes[1].down, Some(23.));
    }
    #[test]
    fn two_checks_and_hysteresis_prevent_flapping() {
        let mut latency = Latency::default();
        assert_eq!(latency.observe(181.), None);
        assert_eq!(latency.observe(154.), Some(Event::Slow));
        assert_eq!(latency.observe(130.), None);
        assert_eq!(latency.observe(170.), None);
        assert_eq!(latency.observe(111.), Some(Event::Normal));
    }
    #[test]
    fn intersite_counts_all_attempts_but_only_records_transitions() {
        let mut panel = Panel::default();
        let at = SystemTime::UNIX_EPOCH;
        panel.inter_site(Instant::now(), at, None, true);
        panel.inter_site(Instant::now(), at, None, false);
        panel.inter_site(Instant::now(), at, Some(Duration::from_millis(20)), false);
        let log: Log = serde_json::from_slice(&serde_json::to_vec(&panel.log).unwrap()).unwrap();
        let bucket = &log.minutes[0];
        assert_eq!(
            (bucket.attempts, bucket.failures, bucket.tcp),
            (3, 2, Some(20.))
        );
        assert_eq!(log.events.len(), 2);
        assert_eq!(log.events[0].1, Event::InterSiteRecovered);
    }
}
