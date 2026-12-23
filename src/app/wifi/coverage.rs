use super::*;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Measurement {
    x: f32,
    y: f32,
    dbm: Option<i32>,
    quality: Option<u8>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Wall {
    a: [f32; 2],
    b: [f32; 2],
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Coverage {
    measurements: Vec<Measurement>,
    walls: Vec<Wall>,
    labels: Vec<(f32, f32, String)>,
    #[serde(skip)]
    drawing_wall: Option<[f32; 2]>,
    #[serde(skip)]
    adding_label: bool,
    #[serde(skip)]
    selected: Option<usize>,
    #[serde(skip)]
    label_text: String,
}

fn signal(m: &Measurement) -> String {
    m.dbm
        .map(|v| format!("{v} dBm"))
        .or_else(|| m.quality.map(|v| format!("{v}%")))
        .unwrap_or_else(|| "Unavailable".into())
}
impl Coverage {
    const MAX_WALLS: usize = 256;
    const MAX_LABELS: usize = 128;

    pub(super) fn pdf_page(&self) -> Vec<String> {
        if self.measurements.is_empty() && self.labels.is_empty() && self.walls.is_empty() {
            return vec![];
        }
        let mut out = vec![
            "BT /F2 16 Tf 48 726 Td (Floor plan) Tj ET".into(),
            "0.95 0.96 0.99 rg 48 315 516 360 re f 0.35 G 2 w".into(),
        ];
        let point = |x: f32, y: f32| (48. + 516. * x.clamp(0., 1.), 675. - 360. * y.clamp(0., 1.));
        for wall in &self.walls {
            let (x, y) = point(wall.a[0], wall.a[1]);
            let (u, v) = point(wall.b[0], wall.b[1]);
            out.push(format!("{x:.1} {y:.1} m {u:.1} {v:.1} l S"));
        }
        for (x, y, name) in &self.labels {
            let (x, y) = point(*x, *y);
            let name = pdf::escape(name);
            out.push(format!(
                "0.25 g BT /F2 10 Tf {:.1} {y:.1} Td ({name}) Tj ET",
                x.clamp(48., (564. - 6. * name.len() as f32).max(48.))
            ));
        }
        for m in &self.measurements {
            let (x, y) = point(m.x, m.y);
            let val = signal(m);
            let x = x.min(564. - (val.len() as f32 * 5.5));
            out.push(format!("0.22 0.23 0.63 rg {x:.1} {y:.1} 5 5 re f BT /F1 9 Tf {x:.1} {:.1} Td ({val}) Tj ET",(y-11.).clamp(315., 664.)));
        }
        out
    }
    pub(super) fn summary(&self) -> Vec<String> {
        let mut lines = vec![
            format!("{} measurements", self.measurements.len()),
            format!("{} walls", self.walls.len()),
        ];
        for (i, m) in self.measurements.iter().enumerate() {
            lines.push(format!(
                "Point {} - {} at {:.0}%, {:.0}%",
                i + 1,
                signal(m),
                m.x * 100.,
                m.y * 100.
            ));
        }
        lines
    }

    pub(super) fn show(&mut self, ui: &mut Ui, radio: Option<&Radio>) {
        ui.horizontal_wrapped(|ui| {
            label(ui, text("Indoor coverage", 15., Weight::Semibold, TEXT));
            if ui.button("Measure").clicked() {
                self.selected = None;
                self.drawing_wall = None;
                self.adding_label = false;
            }
            if ui.button("Draw wall").clicked() {
                self.adding_label = false;
                self.drawing_wall = Some([-1., -1.]);
            }
            if ui.button("Room label").clicked() {
                self.drawing_wall = None;
                self.adding_label = true;
            }
            if !self.walls.is_empty() && ui.button("Undo wall").clicked() {
                self.walls.pop();
            }
            if !self.labels.is_empty() && ui.button("Undo label").clicked() {
                self.labels.pop();
            }
        });
        let radio = radio.filter(|r| r.dbm.is_some() || r.quality.is_some());
        if radio.is_none() {
            description(ui, "Connect this PC to Wi-Fi for live measurements.");
        }
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(
                ui.available_width(),
                (ui.available_width() * 0.55).clamp(220., 520.),
            ),
            egui::Sense::click(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8., egui::Color32::from_rgb(24, 31, 40));
        let z = 1.;
        let cell = (rect.width().min(rect.height()) / 12. * z).max(12.);
        let mut x = rect.left();
        while x < rect.right() {
            painter.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                (1., egui::Color32::from_gray(48)),
            );
            x += cell;
        }
        let mut y = rect.top();
        while y < rect.bottom() {
            painter.line_segment(
                [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                (1., egui::Color32::from_gray(48)),
            );
            y += cell;
        }
        let point = |p: [f32; 2]| {
            egui::pos2(
                rect.left() + p[0] * rect.width(),
                rect.top() + p[1] * rect.height(),
            )
        };
        for w in &self.walls {
            painter.line_segment(
                [point(w.a), point(w.b)],
                (4., egui::Color32::from_gray(180)),
            );
        }
        for (x, y, s) in &self.labels {
            painter.text(
                point([*x, *y]),
                egui::Align2::CENTER_CENTER,
                s,
                egui::FontId::proportional(14.),
                egui::Color32::WHITE,
            );
        }
        for m in &self.measurements {
            let color = m.dbm.map_or(egui::Color32::GRAY, |v| {
                if v >= -60 {
                    egui::Color32::from_rgb(53, 190, 123)
                } else if v >= -75 {
                    egui::Color32::from_rgb(242, 179, 65)
                } else {
                    egui::Color32::from_rgb(231, 91, 91)
                }
            });
            painter.circle_filled(point([m.x, m.y]), 13., color);
            painter.text(
                point([m.x, m.y]),
                egui::Align2::CENTER_CENTER,
                m.dbm.map_or_else(|| signal(m), |v| format!("{v}")),
                egui::FontId::proportional(10.),
                egui::Color32::BLACK,
            );
        }
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let p = [
                ((pos.x - rect.left()) / rect.width()).clamp(0., 1.),
                ((pos.y - rect.top()) / rect.height()).clamp(0., 1.),
            ];
            if self.adding_label {
                if self.labels.len() < Self::MAX_LABELS {
                    self.labels.push((
                        p[0],
                        p[1],
                        if self.label_text.trim().is_empty() {
                            "Room".into()
                        } else {
                            self.label_text.trim().to_owned()
                        },
                    ));
                }
                self.adding_label = false;
            } else if let Some(a) = self.drawing_wall.take() {
                if a[0] < 0. {
                    self.drawing_wall = Some(p);
                } else {
                    if self.walls.len() < Self::MAX_WALLS {
                        self.walls.push(Wall { a, b: p });
                    }
                }
            } else if let Some(i) = self
                .measurements
                .iter()
                .position(|m| (point([m.x, m.y]) - pos).length() < 18.)
            {
                self.selected = Some(i);
            } else if let Some(r) = radio
                && self.measurements.len() < 256
            {
                let (dbm, quality) = (r.dbm, r.quality);
                self.measurements.push(Measurement {
                    x: p[0],
                    y: p[1],
                    dbm,
                    quality,
                });
                self.selected = Some(self.measurements.len() - 1);
            }
        }
        if self.adding_label {
            ui.horizontal(|ui| {
                ui.label("Room name");
                ui.add(crate::widgets::edit(
                    egui::TextEdit::singleline(&mut self.label_text)
                        .char_limit(28)
                        .desired_width(150.),
                ));
            });
        }
        if let Some(i) = self.selected.filter(|i| *i < self.measurements.len()) {
            ui.horizontal_wrapped(|ui| {
                let m = &mut self.measurements[i];
                ui.label(signal(m));
                if ui
                    .add_enabled(radio.is_some(), egui::Button::new("Update reading"))
                    .clicked()
                    && let Some(r) = radio
                {
                    m.dbm = r.dbm;
                    m.quality = r.quality;
                }
                if ui.button("Remove point").clicked() {
                    self.measurements.remove(i);
                    self.selected = None;
                }
            });
        }
        ui.label(if self.drawing_wall.is_some(){"Click two locations to draw a wall."}else{"Click the floor plan to measure the current associated link signal. Click a point to edit or remove it."});
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_coverage_is_empty_and_summarizes() {
        let coverage = Coverage::default();
        assert!(coverage.measurements.is_empty());
        assert!(coverage.walls.is_empty());
        assert_eq!(coverage.summary(), vec!["0 measurements", "0 walls"]);
    }

    #[test]
    fn serde_round_trip_keeps_user_annotations_and_points() {
        let mut coverage = Coverage::default();
        coverage.measurements.push(Measurement {
            x: 0.25,
            y: 0.75,
            dbm: Some(-67),
            quality: Some(72),
        });
        coverage.walls.push(Wall {
            a: [0.1, 0.2],
            b: [0.8, 0.2],
        });
        coverage.labels.push((0.5, 0.5, "Office".into()));
        let encoded = serde_json::to_string(&coverage).unwrap();
        let decoded: Coverage = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.measurements[0].dbm, Some(-67));
        assert_eq!(decoded.labels[0].2, "Office");
        assert_eq!(decoded.walls.len(), 1);
        assert!(decoded.pdf_page().join(" ").contains("-67 dBm"));
    }

    #[test]
    fn annotation_limits_are_fixed_and_pdf_text_stays_inside_map() {
        assert_eq!(Coverage::MAX_WALLS, 256);
        assert_eq!(Coverage::MAX_LABELS, 128);
        let mut coverage = Coverage::default();
        coverage
            .labels
            .push((1.0, 1.0, "A very long room label".into()));
        coverage.measurements.push(Measurement {
            x: 1.0,
            y: 1.0,
            dbm: Some(-50),
            quality: None,
        });
        let page = coverage.pdf_page().join(" ");
        assert!(page.contains("Floor plan"));
        assert!(page.contains("-50 dBm"));
        assert!(!page.contains("564.0 315.0 5 5 re"));
    }
}
