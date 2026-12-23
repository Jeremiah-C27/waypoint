use super::*;
use std::collections::BTreeMap;

const WINDOW: Duration = Duration::from_secs(300);
const GAP: Duration = Duration::from_secs(8);
type Pair = (u64, u64);
type Values = [Option<f32>; 4];

#[derive(Default)]
struct Series(VecDeque<(Instant, Values)>);

impl Series {
    fn push(&mut self, now: Instant, values: Values) {
        while self.0.len() >= 301
            || self
                .0
                .front()
                .is_some_and(|(at, _)| now.saturating_duration_since(*at) > WINDOW)
        {
            self.0.pop_front();
        }
        self.0.push_back((now, values));
    }
    fn last(&self, i: usize) -> Option<f32> {
        self.0.back()?.1[i]
    }
}

#[derive(Default)]
struct Interface {
    bytes: Option<Pair>,
    totals: Option<Pair>,
    up_since: Option<Instant>,
    chart: Series,
}

#[derive(Default)]
pub(super) struct Analytics {
    last: Option<(Instant, u64)>,
    ticks: Option<Pair>,
    system: Series,
    devices: BTreeMap<String, Interface>,
}

fn cpu_delta(old: Pair, new: Pair) -> Option<f32> {
    let elapsed = new.0.checked_sub(old.0)?;
    let active = elapsed.checked_sub(new.1.checked_sub(old.1)?)?;
    (elapsed != 0).then(|| 100. * active as f32 / elapsed as f32)
}

fn rates(
    previous: Option<Pair>,
    current: Option<Pair>,
    dt: Option<Duration>,
    scale: f32,
) -> [Option<f32>; 2] {
    let (Some((a, b)), Some((x, y)), Some(dt)) = (previous, current, dt) else {
        return [None; 2];
    };
    if dt < Duration::from_millis(250) || dt > GAP || x < a || y < b {
        return [None; 2];
    }
    let factor = scale / dt.as_secs_f32();
    [Some((x - a) as f32 * factor), Some((y - b) as f32 * factor)]
}

impl Analytics {
    pub(super) fn cpu(&self) -> Option<f32> {
        self.system.last(0)
    }

    pub(super) fn record(&mut self, now: Instant, r: Option<&Reading>) {
        let Some(r) = r else {
            self.last = None;
            self.ticks = None;
            self.system.push(now, [None; 4]);
            for device in self.devices.values_mut() {
                device.bytes = None;
                device.totals = None;
                device.up_since = None;
                device.chart.push(now, [None; 4]);
            }
            return;
        };
        if self.last.is_some_and(|(at, up)| r.uptime < up || now <= at) {
            *self = Self::default();
        }
        let dt = self
            .last
            .replace((now, r.uptime))
            .map(|(at, _)| now.duration_since(at))
            .filter(|dt| *dt <= GAP);
        let h = &r.health;
        let cpu = self
            .ticks
            .zip(h.cpu)
            .filter(|_| dt.is_some())
            .and_then(|(a, b)| cpu_delta(a, b));
        self.ticks = h.cpu;
        self.system
            .push(now, [cpu, h.ram.map(|x| x as f32), h.load, h.temperature]);
        self.devices
            .retain(|name, _| h.interfaces.contains_key(name));
        for (name, info) in h.interfaces.iter().take(8) {
            let d = self.devices.entry(name.clone()).or_default();
            if dt.is_none() || info.state != "Up" {
                d.up_since = None;
            }
            if info.state == "Up" {
                d.up_since.get_or_insert(now);
            }
            let [rx, tx] = rates(d.bytes, info.bytes, dt, 8e-6);
            let [errors, drops] = rates(d.totals, info.totals, dt, 1.);
            d.chart.push(now, [rx, tx, errors, drops]);
            d.bytes = info.bytes;
            d.totals = info.totals;
        }
    }

    pub(super) fn overview(&self, ui: &mut Ui) {
        metrics(
            ui,
            &self.system,
            ["CPU", "Memory", "Load · 1 min", "Temperature"],
            true,
        );
    }

    pub(super) fn interfaces(
        &self,
        ui: &mut Ui,
        r: &Reading,
        traces: &BTreeMap<String, VecDeque<Point>>,
    ) {
        let h = &r.health;
        let names = h
            .interfaces
            .keys()
            .chain(h.radios.iter().map(|(n, _)| n))
            .chain(r.links.iter().map(|l| &l.adapter))
            .collect::<std::collections::BTreeSet<_>>();
        if names.is_empty() {
            description(ui, "No interface readings.");
        }
        let five = band_status(r);
        ui.horizontal_wrapped(|ui| {
            label(ui, text("5 GHz", 13., Weight::Semibold, TEXT));
            description(ui, &five);
        });
        ui.add_space(6.);
        let mut groups = BTreeMap::new();
        for name in names {
            let phy = h.physical.get(name).copied();
            let key = (phy, phy.is_none().then_some(name));
            groups.entry(key).or_insert_with(Vec::new).push(name);
        }
        for ((phy, _), members) in groups {
            if let Some(index) = phy {
                let title = format!(
                    "Radio {index}   ·   {}",
                    members
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join("  /  ")
                );
                crate::widgets::collapsing_with(
                    ui,
                    ("physical-radio", index),
                    &title,
                    true,
                    |ui| {
                        for name in members {
                            self.interface(ui, r, traces, name);
                        }
                    },
                );
            } else {
                for name in members {
                    self.interface(ui, r, traces, name);
                }
            }
        }
    }

    fn interface(
        &self,
        ui: &mut Ui,
        r: &Reading,
        traces: &BTreeMap<String, VecDeque<Point>>,
        name: &str,
    ) {
        let h = &r.health;
        let info = h.interfaces.get(name);
        let link = r.links.iter().find(|l| l.adapter == name);
        let role = h
            .radios
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, role)| role.as_str())
            .unwrap_or(if link.is_some() {
                "Client"
            } else {
                "Interface"
            });
        let d = self.devices.get(name);
        let hardware = h.hardware.get(name);
        let state = info.map(|i| i.state);
        let channel = info
            .and_then(|i| i.channel)
            .or_else(|| link.and_then(|l| frequency(l.mhz).1));
        ui.push_id(name, |ui| {
            widgets::divider(ui);
            ui.add_space(3.);
            ui.horizontal_wrapped(|ui| {
                label(ui, mono_text(name, 13., TEXT));
                let label_role = match role {
                    "Disconnected" | "Associated" | "Unavailable" => "Client",
                    _ => role,
                };
                label(ui, text(label_role, 12., Weight::Regular, TEXT_2));
                if let Some(state) = state {
                    pill(
                        ui,
                        state,
                        match state {
                            "Up" => SUCCESS,
                            "Disabled" | "Down" | "Link down" => WARNING,
                            _ => TEXT_2,
                        },
                        true,
                    );
                }
                if let Some(ch) = channel {
                    description(ui, &format!("Ch {ch}"));
                }
                if let Some(link) = link {
                    description(ui, &format!("{} dBm", link.dbm));
                }
                if let Some(hw) = hardware {
                    if let Some(driver) = hw.driver.as_deref() {
                        description(ui, &format!("Driver {driver}"));
                    }
                    if let Some(usb) = hw.usb.as_deref() {
                        description(ui, &format!("USB {usb}"));
                    }
                    if !hw.bands.is_empty() {
                        description(ui, &format!("Supported {}", hw.bands.join(" · ")));
                    }
                    if !hw.widths.is_empty() {
                        let widths = hw
                            .widths
                            .iter()
                            .map(|w| format!("{w} MHz"))
                            .collect::<Vec<_>>()
                            .join(" · ");
                        description(ui, &format!("Radio widths {widths}"));
                    }
                    if let Some(width) = hw.current_width {
                        description(ui, &format!("Current width {width} MHz"));
                    }
                    if let Some(freq) = hw.frequency_mhz {
                        description(ui, &format!("Tuned {freq} MHz"));
                    }
                }
                if let Some((start, end)) = d.and_then(|d| d.up_since).zip(self.last.map(|v| v.0)) {
                    let secs = end.saturating_duration_since(start).as_secs();
                    description(ui, &format!("Observed up {}m {:02}s", secs / 60, secs % 60));
                }
            });
            let reason = match (state, role) {
                (Some("Disabled"), _) => None,
                (_, "Disconnected") => Some("Disconnected · No Wi-Fi link"),
                (_, "Associated") => Some("Connected · Signal or frequency unavailable"),
                (_, "Unavailable") => Some("Link status unavailable"),
                (_, "Monitor" | "AP") => Some("No client signal in this mode"),
                _ => None,
            };
            if let Some(reason) = reason {
                description(ui, reason);
            }
            if let Some(d) = d {
                let title = format!(
                    "RX {}    TX {}",
                    display(d.chart.last(0), 0, false),
                    display(d.chart.last(1), 1, false)
                );
                crate::widgets::collapsing_with(ui, "history", &title, false, |ui| {
                    metrics(
                        ui,
                        &d.chart,
                        ["Receive", "Transmit", "Errors", "Drops"],
                        false,
                    );
                    if let Some(link) = link {
                        description(
                            ui,
                            &format!(
                                "Link speed   RX {}    TX {}",
                                speed(link.rx),
                                speed(link.tx)
                            ),
                        );
                    }
                    if let Some((rx, tx)) = info.and_then(|i| i.packets) {
                        description(ui, &format!("Packets   RX {rx}    TX {tx}"));
                    }
                    if let Some((errors, drops)) = d.totals {
                        description(ui, &format!("Totals   {errors} errors    {drops} drops"));
                    }
                });
            }
            if let Some(trace) = traces.get(name) {
                crate::widgets::collapsing(ui, "Signal history", |ui| {
                    history(ui, trace, true, 300.)
                });
            }
            ui.add_space(3.);
        });
    }
}

fn display(v: Option<f32>, i: usize, system: bool) -> String {
    let Some(v) = v else { return "—".into() };
    match (system, i) {
        (true, 0 | 1) => format!("{v:.0}%"),
        (true, 2) => format!("{v:.2}"),
        (true, _) => format!("{v:.1} °C"),
        (false, 0 | 1) if v > 0. && v < 0.001 => "<1 kbps".into(),
        (false, 0 | 1) => format_rate(v),
        (false, _) => format!("{v:.2}/s"),
    }
}

fn metrics(ui: &mut Ui, series: &Series, names: [&str; 4], system: bool) {
    let n = if ui.available_width() < 535. { 2 } else { 4 };
    for start in (0..4).step_by(n) {
        ui.columns(n, |cols| {
            for (col, ui) in cols.iter_mut().enumerate() {
                let i = start + col;
                let color = [SERIES_DOWN, SERIES_UP, ACCENT_TEXT, WARNING][i];
                widgets::stat(
                    ui,
                    names[i],
                    &display(series.last(i), i, system),
                    true,
                    color,
                );
                spark(ui, series, i, system, names[i], color);
            }
        });
    }
}

fn spark(ui: &mut Ui, series: &Series, i: usize, system: bool, title: &str, color: Color32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
    if !ui.is_rect_visible(rect) || rect.width() < 8. {
        return;
    }
    let p = ui.painter_at(rect);
    let plot = rect.shrink(3.);
    p.hline(plot.x_range(), plot.bottom(), Stroke::new(1_f32, BORDER));
    let Some(&(end, _)) = series.0.back() else {
        return;
    };
    let (mut low, mut high) = if system && i < 2 {
        (0f32, 100f32)
    } else {
        (0., 0.01)
    };
    for v in series.0.iter().filter_map(|(_, row)| row[i]) {
        low = low.min(v);
        high = high.max(v);
    }
    let cursor = response.hover_pos();
    let mut nearest = 9.;
    let mut hover = None;
    let mut prev = None;
    for (at, row) in &series.0 {
        let Some(v) = row[i] else {
            prev = None;
            continue;
        };
        let age = end.saturating_duration_since(*at);
        let q = pos2(
            plot.right() - plot.width() * age.as_secs_f32() / WINDOW.as_secs_f32(),
            plot.bottom() - plot.height() * (v - low) / (high - low),
        );
        if let Some((last, time)) = prev
            && at.saturating_duration_since(time) <= GAP
        {
            p.line_segment([last, q], Stroke::new(1.5_f32, color));
        } else {
            p.circle_filled(q, 1.6, color);
        }
        if age.is_zero() {
            p.circle_filled(q, 2.4, color);
        }
        if let Some(c) = cursor {
            let dx = (q.x - c.x).abs();
            if dx <= nearest {
                nearest = dx;
                hover = Some((q, v, age));
            }
        }
        prev = Some((q, *at));
    }
    if let Some((q, v, age)) = hover {
        p.vline(q.x, plot.y_range(), Stroke::new(1_f32, TEXT_3));
        p.circle_filled(q, 3., TEXT);
        egui::show_tooltip_at_pointer(ui.ctx(), ui.layer_id(), response.id, |ui| {
            ui.strong(format!("{title}   {}", display(Some(v), i, system)));
            ui.label(if age.is_zero() {
                "Latest sample".to_owned()
            } else {
                format!("{}s before latest", age.as_secs())
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_use_interval_and_discard_stale_or_reset_counters() {
        let a = Some((50, 20));
        let b = Some((250050, 500020));
        let dt = Some(Duration::from_secs(2));
        assert_eq!(rates(a, b, dt, 8e-6), [Some(1.), Some(2.)]);
        assert_eq!(rates(a, Some((51, 22)), dt, 1.), [Some(0.5), Some(1.)]);
        assert_eq!(rates(b, a, dt, 8e-6), [None; 2]);
        assert_eq!(rates(a, b, None, 1.), [None; 2]);
        assert_eq!(rates(a, b, Some(Duration::ZERO), 1.), [None; 2]);
        assert_eq!(rates(a, b, Some(Duration::from_secs(15)), 1.), [None; 2]);
    }

    #[test]
    fn cpu_ticks_ignore_impossible_samples() {
        assert_eq!(cpu_delta((100, 10), (200, 85)), Some(25.));
        assert_eq!(cpu_delta((100, 10), (100, 10)), None);
        assert_eq!(cpu_delta((100, 10), (110, 50)), None);
        assert_eq!(cpu_delta((100, 10), (50, 0)), None);
    }

    #[test]
    fn history_bounds_burst_size_and_age() {
        let now = Instant::now();
        let mut series = Series::default();
        for ms in 0..500 {
            series.push(now + Duration::from_millis(ms), [Some(4.); 4]);
        }
        assert_eq!(series.0.len(), 301);
        series.push(now + Duration::from_secs(301), [None; 4]);
        assert_eq!(series.0.len(), 1);
        assert_eq!(series.last(0), None);
    }
}

#[test]
fn traffic_distinguishes_missing_idle_and_low_rates() {
    assert_eq!(display(None, 0, false), "—");
    assert_eq!(display(Some(0.), 0, false), "0 kbps");
    assert_eq!(display(Some(0.000008), 1, false), "<1 kbps");
}

fn band_status(r: &Reading) -> String {
    let mut active = Vec::new();
    let mut available = Vec::new();
    for (name, hw) in &r.health.hardware {
        let on_five = hw.frequency_mhz.is_some_and(|v| (4900..=5900).contains(&v))
            && r.health
                .interfaces
                .get(name)
                .is_some_and(|v| v.state == "Up");
        if on_five {
            active.push(name.as_str());
        } else if hw.bands.iter().any(|v| v == "5GHz") {
            available.push(name.as_str());
        }
    }
    for link in &r.links {
        if (4900..=5900).contains(&link.mhz) && !active.contains(&link.adapter.as_str()) {
            active.push(&link.adapter);
        }
    }
    if !active.is_empty() {
        format!("Active on {}", active.join(", "))
    } else if !available.is_empty() {
        format!(
            "Supported on {} · No active 5 GHz link reported",
            available.join(", ")
        )
    } else {
        "Capability unconfirmed · Check USB devices in Overview".into()
    }
}
#[test]
fn capability_is_distinct_from_current_link() {
    let mut r = Reading {
        identity: None,
        uptime: 0,
        health: Default::default(),
        links: vec![],
    };
    assert!(band_status(&r).contains("unconfirmed"));
    r.health
        .hardware
        .entry("wlan3".into())
        .or_default()
        .bands
        .push("5GHz".into());
    assert!(band_status(&r).starts_with("Supported"));
    r.links.push(pineapple::Link {
        adapter: "wlan3".into(),
        mhz: 5180,
        dbm: -56,
        tx: None,
        rx: None,
    });
    assert_eq!(band_status(&r), "Active on wlan3");
}
