use super::*;
use crate::config::{History, SampleRate};

fn waiting_message(v: &View) -> Option<&'static str> {
    if v.link.device.is_empty() {
        Some("Waiting for a network adapter.")
    } else if v.samples.is_empty() {
        Some("Waiting for the first traffic sample.")
    } else {
        None
    }
}

impl Desktop {
    pub(super) fn throughput(&mut self, ui: &mut Ui, v: &View, expanded: Option<f32>) {
        if let Some(message) = waiting_message(v) {
            ui.horizontal_wrapped(|ui| {
                description(ui, message);
                if Button::new("Refresh").size(Size::Small).show(ui).clicked() {
                    self.m.refresh();
                }
                if expanded.is_some() && Button::ghost("Close").size(Size::Small).show(ui).clicked()
                {
                    self.graph_expanded = false;
                }
            });
            return;
        }
        ui.horizontal_wrapped(|ui| {
            label(
                ui,
                text(
                    "Throughput",
                    if expanded.is_some() { 18. } else { 14. },
                    Weight::Semibold,
                    TEXT,
                ),
            );
            label(ui, mono_text(&v.link.device, 12., TEXT_2));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if Button::ghost(if expanded.is_some() {
                    "Close"
                } else {
                    "Expand"
                })
                .size(Size::Small)
                .icon(if expanded.is_some() {
                    Icon::Close
                } else {
                    Icon::External
                })
                .show(ui)
                .clicked()
                {
                    self.graph_expanded = expanded.is_none();
                }
            });
        });
        let (rate, history) = Self::graph_preferences(ui, v);
        if rate != v.settings.sample_rate || history != v.settings.graph_history {
            self.m.update_settings(|s| {
                s.sample_rate = rate;
                s.graph_history = history;
            });
        }
        ui.horizontal(|ui| {
            chart::legend(ui, v.latest.as_ref());
        });
        ui.add_space(3.);
        chart::plot_window(ui, expanded.unwrap_or(185.), &v.samples, history.seconds());
        if expanded.is_some() {
            description(
                ui,
                "Hover for precise readings. Gaps mark missing samples or sampling changes. Your sample rate stays active in other windows and in the tray.",
            );
        }
    }

    fn graph_preferences(ui: &mut Ui, v: &View) -> (SampleRate, History) {
        let mut rate = v.settings.sample_rate;
        let mut history = v.settings.graph_history;
        let intervals = |ui: &mut Ui| {
            label(ui, text("Sample", 12., Weight::Medium, TEXT_2));
            widgets::segmented(
                ui,
                &mut rate,
                &[
                    (SampleRate::Fast, "100 ms"),
                    (SampleRate::Quarter, "250 ms"),
                    (SampleRate::Half, "500 ms"),
                    (SampleRate::Second, "1 s"),
                ],
            );
        };
        let ranges = |ui: &mut Ui| {
            label(ui, text("Range", 12., Weight::Medium, TEXT_2));
            widgets::segmented(
                ui,
                &mut history,
                &[
                    (History::Short, "15 s"),
                    (History::Minute, "1 min"),
                    (History::Long, "5 min"),
                ],
            );
        };
        let readable = !matches!(v.settings_error, Some(SettingsError::Read(_)));
        ui.add_enabled_ui(readable, |ui| {
            if ui.available_width() < 615. {
                ui.horizontal(intervals);
                ui.horizontal(ranges);
            } else {
                ui.horizontal(|ui| {
                    ui.scope(intervals);
                    ui.add_space(8.);
                    ui.scope(ranges);
                });
            }
        });
        (rate, history)
    }

    pub(super) fn expanded_graph(&mut self, ctx: &Context, v: &View) {
        let screen = ctx.screen_rect();
        let response = egui::Modal::new(Id::new("throughput"))
            .backdrop_color(Color32::from_black_alpha(155))
            .frame(
                Frame::new()
                    .fill(RAISED)
                    .stroke(Stroke::new(1_f32, BORDER))
                    .corner_radius(R_XL)
                    .inner_margin(Margin::same(22))
                    .shadow(ctx.style().visuals.window_shadow),
            )
            .show(ctx, |ui| {
                ui.set_width((screen.width() - 110.).clamp(360., 1780.));
                ui.spacing_mut().item_spacing.y = 8.;
                self.throughput(ui, v, Some((screen.height() - 260.).clamp(170., 840.)));
            });
        if response.should_close() {
            self.graph_expanded = false;
        }
    }
}

#[test]
fn graph_options_only_ignore_clicks_when_settings_cannot_be_read() {
    let ctx = Context::default();
    install(&ctx);
    let monitor = Monitor::without_workers(ctx.clone());
    let mut v = View::snapshot(&monitor.lock(), &Page::Home);
    let original = (v.settings.sample_rate, v.settings.graph_history);
    for (error, editable) in [
        (Some(SettingsError::Read("read".into())), false),
        (Some(SettingsError::Write("write".into())), true),
        (None, true),
    ] {
        v.settings_error = error;
        let draw = |events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut values = original;
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    values = Desktop::graph_preferences(ui, &v);
                });
            });
            (values, output)
        };
        let (_, frame) = draw(vec![]);
        for (name, selected) in [
            ("100 ms", (SampleRate::Fast, original.1)),
            ("5 min", (original.0, History::Long)),
        ] {
            let pos = frame
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.text() == name => {
                        Some(t.pos + t.galley.size() / 2.)
                    }
                    _ => None,
                })
                .unwrap();
            for pressed in [true, false] {
                let (values, _) = draw(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ]);
                assert_eq!(
                    values,
                    if editable && !pressed {
                        selected
                    } else {
                        original
                    }
                );
            }
        }
    }
}

#[test]
fn chart_waits_for_an_adapter_and_the_first_counter_delta() {
    let monitor = Monitor::without_workers(Context::default());
    let mut v = View::snapshot(&monitor.lock(), &Page::Home);
    assert_eq!(waiting_message(&v), Some("Waiting for a network adapter."));
    v.link.device = "eth0".into();
    assert_eq!(
        waiting_message(&v),
        Some("Waiting for the first traffic sample.")
    );
    v.samples.push(Sample {
        at: Instant::now(),
        down_mbps: 0.,
        up_mbps: 0.,
        gap_before: false,
    });
    assert_eq!(waiting_message(&v), None);
}
