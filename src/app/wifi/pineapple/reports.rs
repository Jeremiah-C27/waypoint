use super::*;
use std::{fmt::Write as _, io::Write as _, path::PathBuf};

const CADENCE: Duration = Duration::from_secs(10);
const EVENTS: usize = 128;

#[derive(Default, Clone, Copy, PartialEq)]
enum Range {
    Quarter,
    #[default]
    Hour,
    Day,
}

impl Range {
    fn span(self) -> Duration {
        Duration::from_secs(match self {
            Self::Quarter => 900,
            Self::Hour => 3600,
            Self::Day => 86400,
        })
    }
}

// Only aggregate health measurements ever enter the export queue.
#[derive(Clone, Copy, serde::Serialize)]
struct Row {
    #[serde(skip)]
    at: Instant,
    unix_seconds: u64,
    uptime_seconds: u64,
    cpu_pct: Option<f32>,
    ram_pct: Option<u32>,
    temperature_c: Option<f32>,
    load: Option<f32>,
    active_links: usize,
}

#[derive(Clone, Copy, serde::Serialize)]
struct Event {
    #[serde(skip)]
    at: Instant,
    unix_seconds: u64,
    message: &'static str,
}

#[derive(Default, serde::Serialize)]
struct History {
    samples: VecDeque<Row>,
    events: VecDeque<Event>,
}

struct Window<'a> {
    samples: std::collections::vec_deque::Iter<'a, Row>,
    events: std::collections::vec_deque::Iter<'a, Event>,
}

impl Window<'_> {
    fn snapshot(&self) -> History {
        History {
            samples: self.samples.clone().copied().collect(),
            events: self.events.clone().copied().collect(),
        }
    }
}

#[derive(Default)]
pub(super) struct Reports {
    range: Range,
    history: History,
    cleared: Option<Instant>,
    available: bool,
    writing: Job<std::io::Result<PathBuf>>,
    saved: Option<std::io::Result<PathBuf>>,
}

#[derive(Clone, Copy)]
enum Format {
    Csv,
    Pdf,
    Support,
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Reports {
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.history.samples.len()
    }

    pub(super) fn disconnected(&mut self) {
        if self.available {
            self.event_at(Instant::now(), "Monitoring stopped");
        }
        self.available = false;
    }

    fn clear(&mut self, at: Instant) {
        self.cleared = Some(at);
        self.history = History::default();
        self.saved = None;
    }

    pub(super) fn reset_device(&mut self) {
        // A queued reading can be the first one with a new identity.
        *self = Self {
            cleared: self.cleared,
            ..Default::default()
        };
    }

    pub(super) fn prune(&mut self, now: Instant) {
        let span = Range::Day.span();
        while self
            .history
            .samples
            .front()
            .is_some_and(|s| now.saturating_duration_since(s.at) >= span)
        {
            self.history.samples.pop_front();
        }
        while self
            .history
            .events
            .front()
            .is_some_and(|s| now.saturating_duration_since(s.at) >= span)
        {
            self.history.events.pop_front();
        }
    }

    pub(super) fn record(&mut self, now: Instant, r: Option<&Reading>, cpu: Option<f32>) {
        if self.cleared.is_some_and(|cutoff| now <= cutoff) {
            return;
        }
        self.prune(now);
        let Some(r) = r else {
            if self.available {
                self.event_at(now, "Device report unavailable");
            }
            self.available = false;
            return;
        };
        if !self.available {
            self.event_at(now, "Health reporting started");
        }
        self.available = true;
        if self
            .history
            .samples
            .back()
            .is_some_and(|s| now.saturating_duration_since(s.at) < CADENCE)
        {
            return;
        }
        self.history.samples.push_back(Row {
            at: now,
            unix_seconds: timestamp().saturating_sub(now.elapsed().as_secs()),
            uptime_seconds: r.uptime,
            cpu_pct: cpu.filter(|v| (0.0..=100.).contains(v)),
            ram_pct: r.health.ram,
            temperature_c: r.health.temperature,
            load: r.health.load,
            active_links: r.links.len(),
        });
    }

    pub(super) fn event_at(&mut self, at: Instant, message: &'static str) {
        if self.cleared.is_some_and(|cutoff| at <= cutoff) {
            return;
        }
        let message = match message {
            "Monitoring stopped"
            | "Newer Mark VII firmware available"
            | "High CPU usage"
            | "High memory usage"
            | "High temperature"
            | "Device restarted"
            | "Device disconnected"
            | "Wireless interface down"
            | "Device report unavailable"
            | "Device identity changed"
            | "USB disconnected"
            | "Health reporting started" => message,
            _ => "Status changed",
        };
        self.prune(at);
        let events = &mut self.history.events;
        if events
            .back()
            .is_some_and(|e| e.message == message && at.saturating_duration_since(e.at) < CADENCE)
        {
            return;
        }
        if events.len() >= EVENTS {
            events.pop_front();
        }
        events.push_back(Event {
            at,
            unix_seconds: timestamp().saturating_sub(at.elapsed().as_secs()),
            message,
        });
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        if let Some(res) = self.writing.poll() {
            self.saved = Some(res);
        }
        let now = Instant::now();
        self.prune(now);
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                label(ui, text("Health history", 15., Weight::Semibold, TEXT));
                widgets::segmented(
                    ui,
                    &mut self.range,
                    &[
                        (Range::Quarter, "15 min"),
                        (Range::Hour, "1 h"),
                        (Range::Day, "24 h"),
                    ],
                );
            });
            let window = self.history.window(now, self.range);
            description(
                ui,
                &format!(
                    "{} samples · Every 10 s · Kept in memory for up to 24 h",
                    window.samples.len()
                ),
            );
            ui.add_space(6.);
            let busy = self.writing.busy();
            let mut clear = false;
            ui.horizontal_wrapped(|ui| {
                for (title, format) in [
                    ("CSV", Format::Csv),
                    ("PDF", Format::Pdf),
                    ("Support JSON", Format::Support),
                ] {
                    let enabled = !busy
                        && (window.samples.len() > 0
                            || (!matches!(format, Format::Csv) && window.events.len() > 0));
                    if Button::new(title)
                        .size(Size::Small)
                        .enabled(enabled)
                        .show(ui)
                        .on_hover_text("Save a redacted report for the selected range to Downloads")
                        .clicked()
                    {
                        let data = window.snapshot();
                        self.saved = None;
                        let ctx = ui.ctx().clone();
                        self.writing.start(move || {
                            let result = data.save(format);
                            ctx.request_repaint();
                            result
                        });
                    }
                }
                clear = Button::ghost("Clear all")
                    .size(Size::Small)
                    .enabled(
                        !busy
                            && (!self.history.samples.is_empty()
                                || !self.history.events.is_empty()),
                    )
                    .show(ui)
                    .on_hover_text("Remove samples and events from every time range")
                    .clicked();
            });
            if self.writing.busy() {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
                description(ui, "Saving…");
            } else if let Some(result) = &self.saved {
                match result {
                    Ok(path) => {
                        description(
                            ui,
                            &format!(
                                "Saved to Downloads · {}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            ),
                        );
                        if Button::ghost("Open Downloads")
                            .size(Size::Small)
                            .show(ui)
                            .clicked()
                            && !system::show_folder(path)
                        {
                            description(ui, "Couldn't open Downloads.");
                        }
                    }
                    Err(_) => description(
                        ui,
                        "Cannot save to Downloads. Check disk space and permissions.",
                    ),
                }
            }
            ui.add_space(6.);
            widgets::divider(ui);
            if window.events.len() == 0 {
                description(ui, "No events in this range");
            } else {
                ScrollArea::vertical()
                    .id_salt("health-events")
                    .max_height(165.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for event in window.events.rev() {
                            widgets::kv_row(
                                ui,
                                &format_ago(now.saturating_duration_since(event.at)),
                                event.message,
                                false,
                            );
                        }
                    });
            }
            if clear {
                self.clear(Instant::now());
                ui.ctx().request_repaint();
            }
        });
    }
}

fn decimal(value: Option<f32>) -> String {
    value.map(|n| format!("{n:.2}")).unwrap_or_default()
}

impl History {
    fn window(&self, now: Instant, range: Range) -> Window<'_> {
        let span = range.span();
        let older = |at| now.saturating_duration_since(at) >= span;
        let samples = self.samples.partition_point(|row| older(row.at));
        let events = self.events.partition_point(|event| older(event.at));
        Window {
            samples: self.samples.range(samples..),
            events: self.events.range(events..),
        }
    }

    fn save(&self, format: Format) -> std::io::Result<PathBuf> {
        let user =
            directories::UserDirs::new().ok_or_else(|| std::io::Error::other("No user folder"))?;
        let dir = user
            .download_dir()
            .filter(|p| p.is_absolute() && *p != user.home_dir())
            .map_or_else(|| user.home_dir().join("Downloads"), PathBuf::from);
        std::fs::create_dir_all(&dir)?;
        let (ext, data) = match format {
            Format::Csv => ("csv", self.csv().into_bytes()),
            Format::Pdf => ("pdf", self.pdf()),
            Format::Support => ("json", serde_json::to_vec_pretty(self)?),
        };
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        file.write_all(&data)?;
        file.as_file().sync_all()?;
        let base = format!("Waypoint-health-{}", timestamp());
        for n in 0..100 {
            let path = dir.join(if n == 0 {
                format!("{base}.{ext}")
            } else {
                format!("{base}-{n}.{ext}")
            });
            match file.persist_noclobber(&path) {
                Ok(_) => return Ok(path),
                Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    file = err.file
                }
                Err(err) => return Err(err.error),
            }
        }
        Err(std::io::ErrorKind::AlreadyExists.into())
    }

    fn csv(&self) -> String {
        let mut data =
            "unix_seconds,uptime_seconds,cpu_pct,ram_pct,temperature_c,load,active_links\r\n"
                .to_owned();
        for r in &self.samples {
            write!(
                data,
                "{},{},{},{},{},{},{}\r\n",
                r.unix_seconds,
                r.uptime_seconds,
                decimal(r.cpu_pct),
                r.ram_pct.map(|n| n.to_string()).unwrap_or_default(),
                decimal(r.temperature_c),
                decimal(r.load),
                r.active_links
            )
            .unwrap();
        }
        data
    }

    // One fixed, ASCII-only page. Its text comes solely from numeric fields and allowlisted events.
    fn pdf(&self) -> Vec<u8> {
        let mut stream = String::from(
            "BT /F 20 Tf 48 738 Td (Waypoint   /   Device health) Tj /F 11 Tf 18 TL T* T*\n",
        );
        writeln!(
            stream,
            "({} samples    {} events    Times in Unix seconds) Tj T*",
            self.samples.len(),
            self.events.len()
        )
        .unwrap();
        if let Some(last) = self.samples.back() {
            writeln!(
                stream,
                "(Latest {}    Uptime {} s    Active links {}) Tj T*",
                last.unix_seconds, last.uptime_seconds, last.active_links
            )
            .unwrap();
            stream.push_str("T* (Metric                             Latest         Mean           Peak) Tj T*\n");
            type Metric = fn(&Row) -> Option<f32>;
            let fields: [(&str, Metric); 4] = [
                ("CPU %", |r| r.cpu_pct),
                ("RAM %", |r| r.ram_pct.map(|n| n as f32)),
                ("Temperature C", |r| r.temperature_c),
                ("Load", |r| r.load),
            ];
            for (name, get) in fields {
                let mut values = self.samples.iter().filter_map(get);
                let Some(first) = values.next() else { continue };
                let (sum, peak, n) = values.fold((first, first, 1usize), |(sum, peak, n), v| {
                    (sum + v, peak.max(v), n + 1)
                });
                writeln!(
                    stream,
                    "({name:<30}{:>11}{:>13.2}{peak:>15.2}) Tj T*",
                    decimal(get(last)),
                    sum / n as f32
                )
                .unwrap();
            }
        }
        stream.push_str("T* (Most recent events) Tj T*\n");
        for e in self.events.iter().rev().take(24) {
            writeln!(stream, "({}    {}) Tj T*", e.unix_seconds, e.message).unwrap();
        }
        stream.push_str("ET\n");
        let mut doc = "%PDF-1.4\n".to_owned();
        let mut index = String::from("xref\n0 6\n0000000000 65535 f \n");
        for (n,object) in [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F 4 0 R >> >> /Contents 5 0 R >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>",
            &format!("<< /Length {} >>\nstream\n{stream}endstream",stream.len())
        ].iter().enumerate() {
            writeln!(index,"{:010} 00000 n ",doc.len()).unwrap();
            writeln!(doc,"{} 0 obj\n{object}\nendobj",n+1).unwrap();
        }
        let start = doc.len();
        writeln!(
            doc,
            "{index}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
        )
        .unwrap();
        doc.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading() -> Reading {
        Reading {
            identity: None,
            uptime: 10,
            health: Default::default(),
            links: vec![],
        }
    }

    #[test]
    fn clear_rejects_delayed_readings_and_events_including_a_device_change() {
        let mut reports = Reports::default();
        let at = Instant::now();
        let cutoff = at + CADENCE;
        reports.record(at, Some(&reading()), None);
        reports.clear(cutoff);
        reports.record(at, None, None);
        assert!(reports.available);
        reports.event_at(at, "USB disconnected");
        reports.record(cutoff, Some(&reading()), None);
        assert!(reports.history.samples.is_empty());
        assert!(reports.history.events.is_empty());

        reports.reset_device();
        reports.record(at, Some(&reading()), None);
        reports.event_at(cutoff, "High temperature");
        let fresh = cutoff + Duration::from_millis(1);
        reports.record(fresh, Some(&reading()), None);
        reports.event_at(fresh, "High temperature");
        let data = reports.history.window(fresh, Range::Day).snapshot();
        assert_eq!(data.samples.len(), 1);
        assert_eq!(data.samples[0].at, fresh);
        assert_eq!(data.events.len(), 2);
        assert!(data.events.iter().all(|event| event.at == fresh));
    }

    #[test]
    fn disconnected_hidden_tick_expires_reports_without_opening_the_tab() {
        let mut sensor = Sensor::default();
        sensor.record(Instant::now(), Ok(reading()));
        sensor.reset_connection(false);
        assert_eq!(sensor.reports.history.samples.len(), 1);
        let stopped = sensor.reports.history.events.back().unwrap();
        assert_eq!(stopped.message, "Monitoring stopped");
        let deadline = stopped.at + Range::Day.span();
        sensor.tick_at(&Context::default(), false, deadline);
        assert!(sensor.reports.history.samples.is_empty());
        assert!(sensor.reports.history.events.is_empty());
    }

    #[test]
    fn narrowing_report_range_preserves_older_samples_and_events() {
        let mut reports = Reports::default();
        let at = Instant::now();
        let r = reading();
        for seconds in 0..1801 {
            reports.record(at + Duration::from_secs(seconds), Some(&r), Some(5.));
        }
        let now = at + Duration::from_secs(1800);
        reports.event_at(now, "High temperature");
        let full = reports.history.window(now, Range::Day).snapshot();
        assert_eq!(full.samples.len(), 181);
        assert_eq!(full.events.len(), 2);
        reports.range = Range::Quarter;
        reports.prune(now);
        let recent = reports.history.window(now, reports.range).snapshot();
        assert_eq!(recent.csv().lines().count(), 91);
        assert_eq!(recent.events.len(), 1);
        assert_eq!(recent.events[0].message, "High temperature");
        reports.range = Range::Day;
        let restored = reports.history.window(now, reports.range).snapshot();
        assert_eq!(
            serde_json::to_vec(&full).unwrap(),
            serde_json::to_vec(&restored).unwrap()
        );
    }

    #[test]
    fn retention_and_event_capacity_are_bounded() {
        let mut reports = Reports::default();
        let at = Instant::now();
        let r = reading();
        for i in 0..=8640 {
            reports.record(at + CADENCE * i, Some(&r), None);
        }
        assert_eq!(reports.history.samples.len(), 8640);
        let end = at + Duration::from_secs(86400);
        for _ in 0..200 {
            reports.event_at(end, "High temperature");
            reports.event_at(end, "High CPU usage");
        }
        assert_eq!(reports.history.events.len(), EVENTS);
        reports.prune(end + Duration::from_secs(86400));
        assert!(reports.history.samples.is_empty());
        assert!(reports.history.events.is_empty());
    }

    #[test]
    fn exports_omit_untrusted_text_and_pdf_offsets_resolve() {
        let mut reports = Reports::default();
        let r = Reading {
            identity: None,
            uptime: 12,
            health: Default::default(),
            links: vec![pineapple::Link {
                adapter: "private_name".into(),
                mhz: 2412,
                dbm: -45,
                rx: None,
                tx: None,
            }],
        };
        reports.record(Instant::now(), Some(&r), Some(52.));
        reports.event_at(Instant::now(), "private_name");
        let h = reports.history;
        let pdf = String::from_utf8(h.pdf()).unwrap();
        for output in [h.csv(), pdf.clone(), serde_json::to_string(&h).unwrap()] {
            assert!(!output.contains("private_name"));
            assert!(output.contains("52."));
        }
        let index = pdf
            .split("startxref\n")
            .nth(1)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .parse::<usize>()
            .unwrap();
        assert!(pdf[index..].starts_with("xref\n"));
        for (i, line) in pdf[index..].lines().skip(3).take(5).enumerate() {
            let offset = line[..10].parse::<usize>().unwrap();
            assert!(pdf[offset..].starts_with(&format!("{} 0 obj", i + 1)));
        }
    }
}
