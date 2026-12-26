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

#[derive(Default, Clone, Copy)]
enum Tool {
    #[default]
    Measure,
    Wall(Option<[f32; 2]>),
    Label,
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Coverage {
    measurements: Vec<Measurement>,
    walls: Vec<Wall>,
    labels: Vec<(f32, f32, String)>,
    #[serde(skip)]
    tool: Tool,
    #[serde(skip)]
    cursor: Option<[f32; 2]>,
    #[serde(skip)]
    page: usize,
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

fn pdf_caption(x: f32, y: f32, width: f32, occupied: &mut Vec<Rect>) -> Option<(f32, f32)> {
    let map = Rect::from_min_max(pos2(48., 315.), pos2(564., 675.));
    let right = x.min(map.right() - width);
    let left = x - width;
    // Keep the reading adjacent to its marker. Allow room for the 9 pt
    // Helvetica text on both sides of its baseline.
    for (start, baseline) in [
        (right, y - 11.),
        (right, y + 6.),
        (x + 5., y - 5.),
        (left - 5., y - 5.),
        (left, y - 11.),
        (left, y + 6.),
    ] {
        let bounds = Rect::from_min_size(pos2(start, baseline - 2.), vec2(width, 10.));
        if map.contains_rect(bounds) && !occupied.iter().any(|r| r.intersects(bounds)) {
            occupied.push(bounds);
            return Some((start, baseline));
        }
    }
    None
}

impl Coverage {
    const MAX_WALLS: usize = 256;
    const MAX_LABELS: usize = 128;
    const PAGE_SIZE: usize = 8;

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
        let mut occupied: Vec<_> = self
            .measurements
            .iter()
            .map(|m| {
                let (x, y) = point(m.x, m.y);
                Rect::from_center_size(pos2(x, y), vec2(5., 5.))
            })
            .collect();
        let mut crowded = false;
        for m in &self.measurements {
            let (x, y) = point(m.x, m.y);
            let val = signal(m);
            out.push(format!(
                "0.22 0.23 0.63 rg q 48 315 516 360 re W n 1 0 0 1 {x:.1} {y:.1} cm -2.5 -2.5 5 5 re f Q"
            ));
            if let Some((cx, cy)) = pdf_caption(x, y, val.len() as f32 * 5.5, &mut occupied) {
                out.push(format!("BT /F1 9 Tf {cx:.1} {cy:.1} Td ({val}) Tj ET"));
            } else {
                crowded = true;
            }
        }
        if crowded {
            out.push("0.25 g BT /F1 10 Tf 48 294 Td (Some points are too close to label. See Coverage for all readings.) Tj ET".into());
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
                self.tool = Tool::Measure;
            }
            if ui.button("Draw wall").clicked() {
                self.tool = Tool::Wall(None);
            }
            if ui.button("Room label").clicked() {
                self.tool = Tool::Label;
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
        if matches!(self.tool, Tool::Label) {
            ui.horizontal(|ui| {
                let caption = ui.label("Room name");
                ui.add(crate::widgets::edit(
                    egui::TextEdit::singleline(&mut self.label_text)
                        .char_limit(28)
                        .desired_width(150.),
                ))
                .labelled_by(caption.id);
            });
        }
        self.floor_plan(ui, radio);
        self.measurement_list(ui, radio);
    }

    fn activate(&mut self, position: Option<egui::Pos2>, rect: Rect, radio: Option<&Radio>) {
        let p = position.map_or(self.cursor.unwrap_or([0.5, 0.5]), |pos| {
            [
                ((pos.x - rect.left()) / rect.width()).clamp(0., 1.),
                ((pos.y - rect.top()) / rect.height()).clamp(0., 1.),
            ]
        });
        self.cursor = Some(p);
        match self.tool {
            Tool::Label => {
                if self.labels.len() < Self::MAX_LABELS {
                    let name = self.label_text.trim();
                    self.labels.push((
                        p[0],
                        p[1],
                        if name.is_empty() { "Room" } else { name }.to_owned(),
                    ));
                }
                self.tool = Tool::Measure;
            }
            Tool::Wall(None) => self.tool = Tool::Wall(Some(p)),
            Tool::Wall(Some(a)) => {
                if self.walls.len() < Self::MAX_WALLS {
                    self.walls.push(Wall { a, b: p });
                }
                self.tool = Tool::Measure;
            }
            Tool::Measure => {
                // Reverse paint order breaks distance ties in favor of the visible point.
                if let Some((i, _)) = self
                    .measurements
                    .iter()
                    .enumerate()
                    .rev()
                    .map(|(i, m)| (i, (vec2(m.x - p[0], m.y - p[1]) * rect.size()).length_sq()))
                    .filter(|(_, distance)| *distance < 18. * 18.)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                {
                    self.selected = Some(i);
                } else if let Some(r) = radio
                    && self.measurements.len() < 256
                {
                    self.measurements.push(Measurement {
                        x: p[0],
                        y: p[1],
                        dbm: r.dbm,
                        quality: r.quality,
                    });
                    self.selected = Some(self.measurements.len() - 1);
                }
                if let Some(i) = self.selected {
                    self.page = i / Self::PAGE_SIZE;
                }
            }
        }
    }

    fn floor_plan(&mut self, ui: &mut Ui, radio: Option<&Radio>) {
        let (_, rect) = ui.allocate_space(vec2(
            ui.available_width(),
            (ui.available_width() * 0.55).clamp(220., 520.),
        ));
        let response = ui.interact(rect, ui.make_persistent_id("floor-plan"), Sense::click());
        if response.gained_focus() {
            response.scroll_to_me(None);
            ui.ctx().request_repaint();
        }
        if response.has_focus() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        ..Default::default()
                    },
                );
            });
            let cursor = self.cursor.get_or_insert([0.5, 0.5]);
            ui.input(|input| {
                let step = if input.modifiers.shift { 0.01 } else { 0.05 };
                let delta = |inc, dec| {
                    step * (input.num_presses(inc) as f32 - input.num_presses(dec) as f32)
                };
                cursor[0] = (cursor[0] + delta(Key::ArrowRight, Key::ArrowLeft)).clamp(0., 1.);
                cursor[1] = (cursor[1] + delta(Key::ArrowDown, Key::ArrowUp)).clamp(0., 1.);
            });
        }
        if response.clicked() {
            self.activate(response.interact_pointer_pos(), rect, radio);
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8., egui::Color32::from_rgb(24, 31, 40));
        let cell = (rect.width().min(rect.height()) / 12.).max(12.);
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
        for (i, m) in self.measurements.iter().enumerate() {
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
            if self.selected == Some(i) {
                painter.circle_stroke(point([m.x, m.y]), 15., (1.5, TEXT));
            }
            painter.text(
                point([m.x, m.y]),
                egui::Align2::CENTER_CENTER,
                m.dbm.map_or_else(|| signal(m), |v| format!("{v}")),
                egui::FontId::proportional(10.),
                egui::Color32::BLACK,
            );
        }
        let [x, y] = self.cursor.unwrap_or([0.5, 0.5]);
        let mode = match self.tool {
            Tool::Measure => "Measure or select a point",
            Tool::Label => "Place room label",
            Tool::Wall(None) => "Start wall",
            Tool::Wall(Some(start)) => {
                painter.circle_filled(point(start), 4., TEXT);
                "End wall"
            }
        };
        let location = format!("X {:.0}%, Y {:.0}%", x * 100., y * 100.);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("Floor plan, {mode}, {location}. Move with arrow keys and press Enter."),
            )
        });
        if response.has_focus() {
            widgets::focus_ring(ui, rect, 8);
            let center = point([x, y]);
            for axis in [vec2(20., 0.), vec2(0., 20.)] {
                painter.line_segment([center - axis, center + axis], (4., Color32::BLACK));
                painter.line_segment([center - axis, center + axis], (2., Color32::WHITE));
            }
            description(
                ui,
                &format!("{mode} · {location} · Arrows move, Shift for 1%, Enter to place"),
            );
        } else {
            description(
                ui,
                &format!("{mode} · Click the plan or use arrow keys and Enter"),
            );
        }
    }

    fn measurement_list(&mut self, ui: &mut Ui, radio: Option<&Radio>) {
        let mut remove = None;
        let range =
            widgets::pagination(ui, &mut self.page, self.measurements.len(), Self::PAGE_SIZE);
        for i in range {
            ui.push_id(("measurement", i), |ui| {
                let m = &mut self.measurements[i];
                let title = format!(
                    "Point {} · {} · X {:.1}%, Y {:.1}%",
                    i + 1,
                    signal(m),
                    m.x * 100.,
                    m.y * 100.
                );
                let row = ui.selectable_label(self.selected == Some(i), title);
                if row.clicked() {
                    self.selected = Some(i);
                    self.cursor = Some([m.x, m.y]);
                    self.tool = Tool::Measure;
                }
                if self.selected != Some(i) {
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    let mut moved = false;
                    for (axis, value) in [("X", &mut m.x), ("Y", &mut m.y)] {
                        let mut percent = *value * 100.;
                        let caption = ui.label(axis);
                        if ui
                            .add(
                                egui::DragValue::new(&mut percent)
                                    .range(0.0..=100.0)
                                    .fixed_decimals(1)
                                    .suffix("%"),
                            )
                            .labelled_by(caption.id)
                            .changed()
                        {
                            *value = percent / 100.;
                            moved = true;
                        }
                    }
                    if moved {
                        self.cursor = Some([m.x, m.y]);
                    }
                    if ui
                        .add_enabled(radio.is_some(), egui::Button::new("Update reading"))
                        .clicked()
                        && let Some(r) = radio
                    {
                        m.dbm = r.dbm;
                        m.quality = r.quality;
                    }
                    if ui.button("Remove point").clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            self.measurements.remove(i);
            self.selected = None;
        }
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
        assert!(page.contains("564.0 315.0 cm -2.5 -2.5 5 5 re f"));
        assert!(page.contains("525.5 321.0 Td (-50 dBm)"));
    }

    #[test]
    fn pdf_keeps_marker_right_of_wall_when_caption_moves_left() {
        let mut coverage = Coverage::default();
        coverage.walls.push(Wall {
            a: [0.95, 0.],
            b: [0.95, 1.],
        });
        coverage.measurements.push(Measurement {
            x: 0.98,
            y: 0.5,
            dbm: Some(-67),
            quality: None,
        });
        let page = coverage.pdf_page().join(" ");
        assert!(page.contains("538.2 675.0 m 538.2 315.0 l S"));
        assert!(page.contains("553.7 495.0 cm -2.5 -2.5 5 5 re f"));
        assert!(page.contains("525.5 484.0 Td (-67 dBm)"));
    }

    #[test]
    fn selecting_overlapping_measurements_prefers_distance_then_paint_order() {
        let mut map = Coverage::default();
        let rect = Rect::from_min_size(pos2(10., 20.), vec2(400., 200.));
        let radio = Radio {
            dbm: Some(-67),
            ..Default::default()
        };
        map.activate(Some(rect.center()), rect, Some(&radio));
        map.activate(Some(rect.center() + vec2(40., 0.)), rect, Some(&radio));
        map.measurements[1].x = 0.53;
        map.activate(Some(rect.center()), rect, None);
        assert_eq!(map.selected, Some(0));
        map.activate(Some(rect.center() + vec2(10., 0.)), rect, None);
        assert_eq!(map.selected, Some(1));
        map.measurements[1].x = 0.5;
        map.selected = None;
        map.activate(Some(rect.center()), rect, Some(&radio));
        assert_eq!(map.selected, Some(1));
        assert_eq!(map.measurements.len(), 2);
    }

    #[test]
    fn pdf_separates_captions_near_the_lower_edge_without_moving_points() {
        for x in [0., 0.5, 1.] {
            let mut coverage = Coverage::default();
            for (y, dbm) in [(0.918, -67), (0.965, -52)] {
                coverage.measurements.push(Measurement {
                    x,
                    y,
                    dbm: Some(dbm),
                    quality: None,
                });
            }
            for _ in 0..2 {
                let page = coverage.pdf_page();
                let px = 48. + x * 516.;
                for y in [344.5, 327.6] {
                    assert!(
                        page.iter()
                            .any(|s| s.contains(&format!("{px:.1} {y:.1} cm")))
                    );
                }
                let captions: Vec<_> = page
                    .iter()
                    .filter_map(|s| s.strip_prefix("BT /F1 9 Tf "))
                    .map(|s| {
                        let mut values = s.split_whitespace();
                        let x = values.next().unwrap().parse::<f32>().unwrap();
                        let y = values.next().unwrap().parse::<f32>().unwrap();
                        Rect::from_min_size(pos2(x, y - 2.), vec2(38.5, 10.))
                    })
                    .collect();
                assert_eq!(captions.len(), 2);
                assert!(!captions[0].intersects(captions[1]));
                coverage.measurements.reverse();
            }
        }
    }

    #[test]
    fn crowded_pdf_keeps_every_marker_and_refers_to_the_full_readings() {
        let mut coverage = Coverage::default();
        for dbm in -68..=-60 {
            coverage.measurements.push(Measurement {
                x: 0.5,
                y: 0.5,
                dbm: Some(dbm),
                quality: None,
            });
        }
        let page = coverage.pdf_page().join(" ");
        assert_eq!(page.matches("306.0 495.0 cm").count(), 9);
        assert!(page.contains("See Coverage for all readings"));
        assert_eq!(
            coverage
                .summary()
                .iter()
                .filter(|s| s.contains("dBm"))
                .count(),
            9
        );
    }

    #[test]
    fn keyboard_edits_measurements_and_places_annotations() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.enable_accesskit();
        let radio = Radio {
            dbm: Some(-67),
            ..Default::default()
        };
        let mut map = Coverage::default();
        let draw = |map: &mut Coverage, key: Option<Key>| {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Default::default(), vec2(700., 850.))),
                ..Default::default()
            };
            if let Some(key) = key {
                input.events.push(egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Default::default(),
                });
            }
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    map.show(ui, Some(&radio));
                });
            });
            let tree = out.platform_output.accesskit_update.unwrap();
            tree.nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .and_then(|(_, node)| node.label())
                .unwrap_or_default()
                .to_owned()
        };
        let tab_to = |map: &mut Coverage, name: &str| {
            for _ in 0..16 {
                if draw(map, Some(Key::Tab)).starts_with(name) {
                    draw(map, None);
                    return;
                }
            }
            panic!("No keyboard focus on {name}");
        };
        draw(&mut map, None);
        tab_to(&mut map, "Floor plan");
        draw(&mut map, Some(Key::ArrowRight));
        draw(&mut map, Some(Key::ArrowUp));
        draw(&mut map, Some(Key::Enter));
        assert_eq!(map.measurements.len(), 1);
        assert_eq!(map.measurements[0].x, 0.55);
        assert_eq!(map.measurements[0].y, 0.45);
        tab_to(&mut map, "Point 1 · -67 dBm");
        draw(&mut map, Some(Key::Enter));
        draw(&mut map, Some(Key::Tab));
        draw(&mut map, Some(Key::ArrowUp));
        assert!(map.measurements[0].x > 0.55);
        tab_to(&mut map, "Remove point");
        draw(&mut map, Some(Key::Enter));
        assert!(map.measurements.is_empty());
        assert!(map.selected.is_none());
        tab_to(&mut map, "Draw wall");
        draw(&mut map, Some(Key::Enter));
        tab_to(&mut map, "Floor plan");
        draw(&mut map, Some(Key::Enter));
        draw(&mut map, Some(Key::ArrowLeft));
        draw(&mut map, Some(Key::Enter));
        assert_eq!(map.walls.len(), 1);
        assert!(map.walls[0].a[0] > map.walls[0].b[0]);
        tab_to(&mut map, "Room label");
        draw(&mut map, Some(Key::Enter));
        tab_to(&mut map, "Floor plan");
        draw(&mut map, Some(Key::Enter));
        assert_eq!(map.labels.len(), 1);
        assert_eq!(map.labels[0].2, "Room");
    }
}
