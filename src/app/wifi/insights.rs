use super::*;

pub(super) type Counts = std::collections::BTreeMap<u32, usize>;

fn window(points: &VecDeque<Point>, span: f32) -> impl Iterator<Item = &Point> {
    let end = points.back().map(|p| p.at);
    points
        .iter()
        .filter(move |p| end.is_some_and(|t| t.duration_since(p.at).as_secs_f32() <= span))
}

pub(super) fn observed(points: &VecDeque<Point>, span: f32, band: &str) -> Counts {
    let mut counts = Counts::new();
    for p in window(points, span).filter(|p| p.band == band) {
        if let Some(ch) = p.channel {
            *counts.entry(ch).or_default() += 1;
        }
    }
    counts
}

pub(super) fn bars(ui: &mut Ui, r: &Radio, counts: &Counts, title: &str) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 180.), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.text(
        rect.left_top() + vec2(0., 6.),
        Align2::LEFT_TOP,
        format!("{} · {}", title, show_or_dash(&r.band)),
        font(12., Weight::Medium),
        TEXT_2,
    );
    let Some(max) = counts.values().max() else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "Channel unavailable",
            font(13., Weight::Regular),
            TEXT_3,
        );
        return;
    };
    let step = rect.width() / counts.len() as f32;
    let base = rect.bottom() - 24.;
    let width = (step * 0.68).clamp(1., 54.);
    let mut hover = None;
    let cursor = response.hover_pos();
    for (i, (&channel, &n)) in counts.iter().enumerate() {
        let x = rect.left() + step * (i as f32 + 0.5);
        let height = 100. * n as f32 / *max as f32;
        let selected = r.channel == Some(channel);
        let color = if selected { SERIES_UP } else { SERIES_DOWN };
        painter.rect_filled(
            Rect::from_min_size(pos2(x - width / 2., base - height), vec2(width, height)),
            2.,
            color,
        );
        if step >= 30. || selected {
            painter.text(
                pos2(x, base + 5.),
                Align2::CENTER_TOP,
                channel.to_string(),
                mono(11.),
                if selected { SERIES_UP } else { TEXT_2 },
            );
            painter.text(
                pos2(x, base - height - 4.),
                Align2::CENTER_BOTTOM,
                n.to_string(),
                mono(11.),
                TEXT,
            );
        }
        if cursor.is_some_and(|p| (p.x - x).abs() < step / 2.) {
            hover = Some(format!(
                "Channel {channel} · {n}{}",
                if selected { " · Current" } else { "" }
            ));
        }
    }
    if let Some(t) = hover {
        egui::show_tooltip_at_pointer(ui.ctx(), ui.layer_id(), response.id, |ui| ui.strong(t));
    }
}

fn latency(r: &Radio, link: &Link, checks: Option<&Checks>) -> Option<String> {
    let c = checks?;
    if r.adapter.is_empty()
        || link.kind != LinkKind::Wifi
        || r.adapter != link.device
        || link.wifi.as_ref().is_some_and(|wifi| {
            (!wifi.ssid.is_empty() && wifi.ssid != r.ssid)
                || (!wifi.bssid.is_empty()
                    && !r.bssid.is_empty()
                    && !wifi.bssid.eq_ignore_ascii_case(&r.bssid))
        })
        || c.at.elapsed() > Duration::from_secs(60)
    {
        return None;
    }
    let Probe::Ok(ping) = &c.gateway else {
        return None;
    };
    if ping.loss_pct >= 100. {
        return Some("100% loss".into());
    }
    Some(format!(
        "{:.1} ms · {:.0}% loss",
        ping.avg_ms, ping.loss_pct
    ))
}

pub(super) fn overview(
    ui: &mut Ui,
    points: &VecDeque<Point>,
    r: &Radio,
    span: f32,
    link: &Link,
    checks: Option<&Checks>,
    paused: bool,
) {
    let mut weakest = i32::MAX;
    let mut strongest = i32::MIN;
    let mut roams = 0;
    let mut last_change = None;
    let mut previous = None;
    for sample in window(points, span) {
        if let Some(v) = sample.value {
            weakest = weakest.min(v);
            strongest = strongest.max(v);
            if sample.changed_ap {
                roams += 1;
                last_change = previous.map(|before: i32| v - before);
            }
        }
        previous = sample.value;
    }
    let range = if strongest < weakest {
        "—".into()
    } else {
        format!(
            "{} … {} {}",
            weakest,
            strongest,
            if r.dbm.is_some() { "dBm" } else { "%" }
        )
    };
    let changes = if r.bssid.is_empty() {
        "—".into()
    } else if let Some(delta) = last_change {
        format!(
            "{roams} · {delta:+} {}",
            if r.dbm.is_some() { "dB" } else { "pt" }
        )
    } else {
        roams.to_string()
    };
    let gateway = if paused {
        None
    } else {
        latency(r, link, checks)
    };
    ui.columns(3, |cols| {
        widgets::stat(&mut cols[0], "Signal range", &range, false, TEXT);
        widgets::stat(&mut cols[1], "Roams · last Δ", &changes, false, TEXT);
        widgets::stat(
            &mut cols[2],
            "Gateway · loss",
            gateway.as_deref().unwrap_or("—"),
            false,
            TEXT,
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn window_excludes_other_bands_and_old_samples() {
        let mut p = Panel::default();
        let start = Instant::now();
        for (sec, band) in [(0, "6 GHz"), (70, "2.4 GHz"), (71, "6 GHz")] {
            p.record(
                start + Duration::from_secs(sec),
                Ok(Radio {
                    band: band.into(),
                    channel: Some(5),
                    quality: Some(90),
                    ..Radio::default()
                }),
            );
        }
        assert_eq!(observed(&p.points, 60., "6 GHz")[&5], 1);
        assert_eq!(observed(&p.points, 300., "6 GHz")[&5], 2);
    }
    #[test]
    fn gateway_requires_fresh_matching_adapter() {
        let r = Radio {
            adapter: "wifi".into(),
            ..Radio::default()
        };
        let mut link = Link {
            device: "vpn".into(),
            kind: LinkKind::Wifi,
            ..Link::default()
        };
        let mut c = Checks {
            gateway: Probe::Ok(crate::network::Ping {
                jitter_ms: None,
                avg_ms: 2.,
                loss_pct: 0.,
            }),
            dns_ms: Probe::Ok(1.),
            internet_ms: Probe::Ok(1.),
            internet_target: None,
            public_ip: None,
            at: Instant::now(),
        };
        assert!(latency(&r, &link, Some(&c)).is_none());
        link.device = "wifi".into();
        assert_eq!(
            latency(&r, &link, Some(&c)).as_deref(),
            Some("2.0 ms · 0% loss")
        );
        link.wifi = Some(crate::network::Wifi {
            ssid: "old".into(),
            ..Default::default()
        });
        assert!(latency(&r, &link, Some(&c)).is_none());
        link.wifi = None;
        c.at -= Duration::from_secs(61);
        assert!(latency(&r, &link, Some(&c)).is_none());
    }
}
