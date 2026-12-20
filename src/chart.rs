use crate::{
    network::{Sample, format_rate, nice_ceiling},
    theme::*,
};
use eframe::egui::{
    Align2, Color32, Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, epaint::Vertex, pos2,
    vec2,
};
use std::time::{Duration, Instant};

pub fn scale(samples: &[Sample]) -> f32 {
    let peak = samples
        .iter()
        .map(|s| s.down_mbps.max(s.up_mbps))
        .fold(0., f32::max);
    if peak > 0. && peak < 1. {
        nice_ceiling(peak * 1_000_000.) / 1_000_000.
    } else {
        nice_ceiling(peak)
    }
}

fn visible(samples: &[Sample], now: Instant, seconds: u64) -> &[Sample] {
    let window = Duration::from_secs(seconds);
    let first = samples.partition_point(|s| now.saturating_duration_since(s.at) > window);
    &samples[first..]
}

fn precise(mbps: f32) -> String {
    if mbps == 0. {
        return "0 bps".to_string();
    }
    if mbps < 0.001 {
        format!("{:.0} bps", mbps * 1_000_000.)
    } else if mbps < 1. {
        format!("{:.2} kbps", mbps * 1000.)
    } else if mbps < 1000. {
        format!("{mbps:.2} Mbps")
    } else {
        format!("{:.3} Gbps", mbps / 1000.)
    }
}

fn rate_label(mbps: f32) -> String {
    if mbps > 0. && mbps < 0.01 {
        precise(mbps)
    } else {
        format_rate(mbps)
    }
}

fn time_label(secs: f32) -> String {
    if secs == 0. {
        "now".into()
    } else if secs >= 60. {
        format!("{}m {:02}s", secs as u64 / 60, secs as u64 % 60)
    } else if secs.fract() > 0. {
        format!("{secs:.2}s")
    } else {
        format!("{secs:.0}s")
    }
}

// Reduce only the drawn line. Keep raw samples for scale, export and exact hover.
fn compact_line(points: &mut Vec<Pos2>, pixels_per_point: f32) {
    if points.len() < 4 {
        return;
    }
    let last = points.len() - 1;
    if (points[last].x - points[0].x) * pixels_per_point * 2. >= last as f32 {
        return;
    }
    let mut write = 1;
    let mut start = 1;
    while start < last {
        let column = (points[start].x * pixels_per_point).floor();
        let (mut low, mut high) = (start, start);
        let mut end = start + 1;
        while end < last && (points[end].x * pixels_per_point).floor() == column {
            if points[end].y < points[low].y {
                low = end;
            }
            if points[end].y > points[high].y {
                high = end;
            }
            end += 1;
        }
        points[write] = points[low.min(high)];
        write += 1;
        if low != high {
            points[write] = points[low.max(high)];
            write += 1;
        }
        start = end;
    }
    points[write] = points[last];
    points.truncate(write + 1);
}

fn fill(points: &[Pos2], base: f32, color: Color32) -> Shape {
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(points.len() * 2);
    mesh.indices.reserve(points.len().saturating_sub(1) * 6);
    for p in points {
        let i = mesh.vertices.len() as u32;
        mesh.vertices.push(Vertex {
            pos: *p,
            uv: Default::default(),
            color,
        });
        mesh.vertices.push(Vertex {
            pos: pos2(p.x, base),
            uv: Default::default(),
            color: Color32::TRANSPARENT,
        });
        if i >= 2 {
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
    Shape::mesh(mesh)
}

pub fn plot(ui: &mut Ui, height: f32, samples: &[Sample]) {
    plot_window(ui, height, samples, 60);
}

pub fn plot_window(ui: &mut Ui, height: f32, samples: &[Sample], seconds: u64) {
    let now = Instant::now();
    let samples = visible(samples, now, seconds);
    let width = ui.available_width();
    let (outer, resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    if !ui.is_rect_visible(outer) {
        return;
    }
    let p = ui.painter_at(outer.expand(1.));
    let label_w = 82.;
    let r = Rect::from_min_max(
        pos2(outer.left() + label_w, outer.top() + 6.),
        pos2(outer.right(), outer.bottom() - 18.),
    );
    let peak = scale(samples);
    let steps = if height > 250. { 8 } else { 4 };
    for i in 0..=steps {
        let y = r.bottom() - r.height() * i as f32 / steps as f32;
        p.hline(
            r.x_range(),
            y,
            Stroke::new(1.0_f32, if i == 0 { BORDER } else { GRID }),
        );
        if i % 2 == 0 {
            p.text(
                pos2(r.left() - 10., y),
                Align2::RIGHT_CENTER,
                rate_label(peak * i as f32 / steps as f32),
                mono(10.5),
                TEXT_3,
            );
        }
    }
    p.text(
        pos2(r.left(), r.bottom() + 10.),
        Align2::LEFT_CENTER,
        format!("{} ago", time_label(seconds as f32)),
        font(11., Weight::Regular),
        TEXT_3,
    );
    p.text(
        pos2(r.right(), r.bottom() + 10.),
        Align2::RIGHT_CENTER,
        "now",
        font(11., Weight::Regular),
        TEXT_3,
    );
    let divisions = if r.width() > 480. { 4 } else { 2 };
    for i in 1..divisions {
        let fraction = i as f32 / divisions as f32;
        let x = r.right() - fraction * r.width();
        p.vline(x, r.y_range(), Stroke::new(1_f32, GRID));
        p.text(
            pos2(x, r.bottom() + 10.),
            Align2::CENTER_CENTER,
            time_label(seconds as f32 * fraction),
            font(11., Weight::Regular),
            TEXT_3,
        );
    }
    let x_of = |s: &Sample| {
        r.right() - now.saturating_duration_since(s.at).as_secs_f32() / seconds as f32 * r.width()
    };
    let y_of = |v: f32| r.bottom() - (v / peak).clamp(0., 1.) * r.height();
    if samples.is_empty() {
        p.text(
            r.center(),
            Align2::CENTER_CENTER,
            "Collecting samples…",
            font(12., Weight::Regular),
            TEXT_3,
        );
        return;
    }
    for (series, color, area) in [(0, SERIES_DOWN, true), (1, SERIES_UP, false)] {
        for segment in samples.chunk_by(|_, next| !next.gap_before) {
            let mut run: Vec<_> = segment
                .iter()
                .map(|s| {
                    pos2(
                        x_of(s),
                        y_of(if series == 0 { s.down_mbps } else { s.up_mbps }),
                    )
                })
                .collect();
            compact_line(&mut run, ui.pixels_per_point());
            if area && run.len() > 1 {
                p.add(fill(&run, r.bottom(), tint(color, 40)));
            }
            if run.len() > 1 {
                p.add(Shape::line(run, Stroke::new(1.5_f32, color)));
            } else if let Some(pt) = run.first() {
                p.circle_filled(*pt, 1.5, color);
            }
        }
    }
    if let Some(hover) = resp.hover_pos().filter(|h| r.contains(*h)) {
        let index = samples.partition_point(|s| x_of(s) < hover.x);
        let Some(s) = samples[index.saturating_sub(1)..(index + 1).min(samples.len())]
            .iter()
            .min_by(|a, b| {
                (x_of(a) - hover.x)
                    .abs()
                    .total_cmp(&(x_of(b) - hover.x).abs())
            })
        else {
            return;
        };
        let x = x_of(s);
        // A pointer in a blank interval must not report a distant sample.
        if (x - hover.x).abs() > 10.
            && (index == 0 || index == samples.len() || samples[index].gap_before)
        {
            return;
        }
        p.vline(x, r.y_range(), Stroke::new(1.0_f32, BORDER_STRONG));
        p.circle_filled(pos2(x, y_of(s.down_mbps)), 3.5, SERIES_DOWN);
        p.circle_filled(pos2(x, y_of(s.up_mbps)), 3.5, SERIES_UP);
        let ago = now.saturating_duration_since(s.at).as_secs_f32();
        let lines = [
            (format!("{ago:.2}s ago"), TEXT_3, None),
            (
                format!("Down  {}", precise(s.down_mbps)),
                TEXT,
                Some(SERIES_DOWN),
            ),
            (
                format!("Up    {}", precise(s.up_mbps)),
                TEXT,
                Some(SERIES_UP),
            ),
        ];
        let galleys: Vec<_> = lines
            .iter()
            .map(|(t, c, _)| ui.painter().layout_no_wrap(t.clone(), mono(11.5), *c))
            .collect();
        let w = galleys.iter().map(|g| g.size().x).fold(0., f32::max) + 34.;
        let h = 18. * 3. + 12.;
        let mut tip = Rect::from_min_size(pos2(x + 12., r.top() + 4.), vec2(w, h));
        if tip.right() > outer.right() {
            tip = tip.translate(vec2(-(w + 24.), 0.));
        }
        let fp = ui.painter_at(outer.expand(40.));
        fp.add(Shape::rect_filled(
            tip.translate(vec2(0., 3.)),
            R_MD,
            Color32::from_black_alpha(70),
        ));
        fp.rect_filled(tip, R_MD, ELEVATED);
        fp.rect_stroke(tip, R_MD, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
        for (i, (g, (_, _, dot))) in galleys.into_iter().zip(lines.iter()).enumerate() {
            let y = tip.top() + 6. + 18. * i as f32;
            if let Some(c) = dot {
                fp.circle_filled(pos2(tip.left() + 14., y + 9.), 3., *c);
            }
            fp.galley(pos2(tip.left() + 24., y + 9. - g.size().y / 2.), g, TEXT);
        }
    }
}

pub fn legend(ui: &mut Ui, latest: Option<&Sample>) {
    let items: Vec<_> = [
        ("Down", SERIES_DOWN, latest.map(|s| s.down_mbps)),
        ("Up", SERIES_UP, latest.map(|s| s.up_mbps)),
    ]
    .into_iter()
    .map(|(name, color, v)| {
        let n = ui
            .painter()
            .layout_no_wrap(name.into(), font(12., Weight::Regular), TEXT_3);
        let val =
            ui.painter()
                .layout_no_wrap(v.map_or_else(|| "—".into(), rate_label), mono(12.), TEXT);
        (color, n, val)
    })
    .collect();
    let width: f32 = items
        .iter()
        .map(|(_, n, v)| 14. + n.size().x + 6. + v.size().x + 16.)
        .sum::<f32>()
        - 16.;
    let (rect, _) = ui.allocate_exact_size(vec2(width, 18.), Sense::hover());
    let mut x = rect.left();
    let cy = rect.center().y;
    for (color, n, v) in items {
        ui.painter().circle_filled(pos2(x + 4., cy), 3.5, color);
        x += 14.;
        let nw = n.size().x;
        ui.painter()
            .galley(pos2(x, cy - n.size().y / 2.), n, TEXT_3);
        x += nw + 6.;
        let vw = v.size().x;
        ui.painter().galley(pos2(x, cy - v.size().y / 2.), v, TEXT);
        x += vw + 16.;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dense_lines_keep_extrema_in_time_order_and_both_endpoints() {
        let mut points: Vec<_> = (0..3000).map(|i| pos2(i as f32 / 10., 4.)).collect();
        points[32].y = 99.;
        points[36].y = 0.;
        let raw = points.clone();
        compact_line(&mut points, 1.);
        assert_eq!(points.first(), raw.first());
        assert_eq!(points.last(), raw.last());
        assert!(points.windows(2).all(|p| p[0].x < p[1].x));
        assert!(points.contains(&raw[32]) && points.contains(&raw[36]));
        assert!(points.len() <= 303);
        let mut retina = raw.clone();
        compact_line(&mut retina, 6.);
        assert_eq!(retina, raw);
    }

    #[test]
    fn zoom_excludes_old_peaks_and_preserves_quiet_traffic() {
        let start = Instant::now();
        let now = start + Duration::from_secs(60);
        let samples = [
            Sample {
                at: start,
                down_mbps: 212.,
                up_mbps: 100.,
                gap_before: false,
            },
            Sample {
                at: start + Duration::from_secs(45),
                down_mbps: 0.002,
                up_mbps: 0.00008,
                gap_before: false,
            },
        ];
        assert_eq!(visible(&samples, now, 15).len(), 1);
        assert!(scale(visible(&samples, now, 15)) < 0.01);
        assert!(scale(visible(&samples, now, 60)) >= 212.);
        assert_eq!(precise(0.00008), "80 bps");
        assert_eq!(precise(0.125), "125.00 kbps");
        assert_eq!(time_label(3.75), "3.75s");
        assert!(visible(&samples, now + Duration::from_millis(1), 15).is_empty());
    }
}
