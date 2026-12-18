use crate::{
    network::{Sample, format_rate, nice_ceiling},
    theme::*,
};
use eframe::egui::{
    Align2, Color32, Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, epaint::Vertex, pos2,
    vec2,
};
use std::time::Instant;

pub fn scale(samples: &[Sample]) -> f32 {
    nice_ceiling(
        samples
            .iter()
            .map(|s| s.down_mbps.max(s.up_mbps))
            .fold(0., f32::max),
    )
}

fn runs(points: &[(Pos2, bool)]) -> Vec<Vec<Pos2>> {
    let mut out: Vec<Vec<Pos2>> = Vec::new();
    for &(p, gap) in points {
        if gap || out.is_empty() {
            out.push(Vec::new());
        }
        out.last_mut().unwrap().push(p);
    }
    out
}

fn fill(points: &[Pos2], base: f32, color: Color32) -> Shape {
    let mut mesh = Mesh::default();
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
    let width = ui.available_width();
    let (outer, resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let p = ui.painter_at(outer.expand(1.));
    let label_w = 64.;
    let r = Rect::from_min_max(
        pos2(outer.left() + label_w, outer.top() + 6.),
        pos2(outer.right(), outer.bottom() - 18.),
    );
    let peak = scale(samples);
    for i in 0..=4 {
        let y = r.bottom() - r.height() * i as f32 / 4.;
        p.hline(
            r.x_range(),
            y,
            Stroke::new(1.0_f32, if i == 0 { BORDER } else { GRID }),
        );
        if i % 2 == 0 {
            p.text(
                pos2(r.left() - 10., y),
                Align2::RIGHT_CENTER,
                format_rate(peak * i as f32 / 4.),
                mono(10.5),
                TEXT_3,
            );
        }
    }
    p.text(
        pos2(r.left(), r.bottom() + 10.),
        Align2::LEFT_CENTER,
        "60s ago",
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
    let now = Instant::now();
    let x_of =
        |s: &Sample| r.right() - (now.duration_since(s.at).as_secs_f32() / 60.).min(1.) * r.width();
    let y_of = |v: f32| r.bottom() - (v / peak).clamp(0., 1.) * r.height();
    if samples.len() < 2 {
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
        let pts: Vec<(Pos2, bool)> = samples
            .iter()
            .map(|s| {
                let v = if series == 0 { s.down_mbps } else { s.up_mbps };
                (pos2(x_of(s), y_of(v)), s.gap_before)
            })
            .collect();
        for run in runs(&pts) {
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
        let Some(s) = samples.iter().min_by(|a, b| {
            (x_of(a) - hover.x)
                .abs()
                .total_cmp(&(x_of(b) - hover.x).abs())
        }) else {
            return;
        };
        let x = x_of(s);
        p.vline(x, r.y_range(), Stroke::new(1.0_f32, BORDER_STRONG));
        p.circle_filled(pos2(x, y_of(s.down_mbps)), 3.5, SERIES_DOWN);
        p.circle_filled(pos2(x, y_of(s.up_mbps)), 3.5, SERIES_UP);
        let ago = now.duration_since(s.at).as_secs();
        let lines = [
            (format!("{ago}s ago"), TEXT_3, None),
            (
                format!("Down  {}", format_rate(s.down_mbps)),
                TEXT,
                Some(SERIES_DOWN),
            ),
            (
                format!("Up    {}", format_rate(s.up_mbps)),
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
                .layout_no_wrap(v.map_or_else(|| "—".into(), format_rate), mono(12.), TEXT);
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
