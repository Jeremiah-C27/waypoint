use super::*;
use std::{fmt::Write as _, io::Write as _, path::PathBuf};

const CADENCE: Duration = Duration::from_secs(10);
const EVENTS: usize = 128;

#[derive(Default, Clone, Copy, PartialEq)]
enum Keep {
    Quarter,
    #[default]
    Hour,
    Day,
}

impl Keep {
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

#[derive(Default, Clone, serde::Serialize)]
struct History {
    samples: VecDeque<Row>,
    events: VecDeque<Event>,
}

#[derive(Default)]
pub(super) struct Reports {
    keep: Keep,
    history: History,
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

    fn prune(&mut self, now: Instant) {
        let span = self.keep.span();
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
                if widgets::segmented(
                    ui,
                    &mut self.keep,
                    &[
                        (Keep::Quarter, "15 min"),
                        (Keep::Hour, "1 h"),
                        (Keep::Day, "24 h"),
                    ],
                ) {
                    self.prune(now);
                }
            });
            description(
                ui,
                &format!(
                    "{} samples · Every 10 s · In memory",
                    self.history.samples.len()
                ),
            );
            ui.add_space(6.);
            let busy = self.writing.busy();
            ui.horizontal_wrapped(|ui| {
                for (title, format) in [
                    ("CSV", Format::Csv),
                    ("PDF", Format::Pdf),
                    ("Support JSON", Format::Support),
                ] {
                    let enabled = !busy
                        && (!self.history.samples.is_empty()
                            || (!matches!(format, Format::Csv) && !self.history.events.is_empty()));
                    if Button::new(title)
                        .size(Size::Small)
                        .enabled(enabled)
                        .show(ui)
                        .on_hover_text("Save a redacted report to Downloads")
                        .clicked()
                    {
                        let data = self.history.clone();
                        self.saved = None;
                        let ctx = ui.ctx().clone();
                        self.writing.start(move || {
                            let result = data.save(format);
                            ctx.request_repaint();
                            result
                        });
                    }
                }
                if Button::ghost("Clear")
                    .size(Size::Small)
                    .enabled(!busy)
                    .show(ui)
                    .clicked()
                {
                    self.history = History::default();
                    self.saved = None;
                }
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
            if self.history.events.is_empty() {
                description(ui, "No recent events");
            } else {
                ScrollArea::vertical()
                    .id_salt("health-events")
                    .max_height(165.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for event in self.history.events.iter().rev() {
                            widgets::kv_row(
                                ui,
                                &format_ago(now.saturating_duration_since(event.at)),
                                event.message,
                                false,
                            );
                        }
                    });
            }
        });
    }
}

fn decimal(value: Option<f32>) -> String {
    value.map(|n| format!("{n:.2}")).unwrap_or_default()
}

impl History {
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

    #[test]
    fn retention_and_event_capacity_are_bounded() {
        let mut reports = Reports {
            keep: Keep::Quarter,
            ..Default::default()
        };
        let at = Instant::now();
        let r = Reading {
            identity: None,
            uptime: 10,
            health: Default::default(),
            links: vec![],
        };
        for seconds in 0..1801 {
            reports.record(at + Duration::from_secs(seconds), Some(&r), Some(5.));
        }
        assert_eq!(reports.history.samples.len(), 90);
        for _ in 0..200 {
            reports.event_at(Instant::now(), "High temperature");
            reports.event_at(Instant::now(), "High CPU usage");
        }
        assert_eq!(reports.history.events.len(), EVENTS);
        reports.prune(at + Duration::from_secs(3000));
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
