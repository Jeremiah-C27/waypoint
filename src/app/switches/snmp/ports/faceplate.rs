use super::*;

fn fiber(p: &Port) -> bool {
    let text = format!("{} {}", p.name, p.description).to_ascii_lowercase();
    text.contains("sfp") || text.contains("fiber") || text.contains("fibre")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Band {
    Fast,
    Gigabit,
    Multi,
    Ten,
    Unknown,
}

impl Band {
    fn of(r: &Reading) -> Option<Self> {
        if LinkState::from(r) != LinkState::Up {
            return None;
        }
        Some(match link_speed(r) {
            Some(..1_000_000_000) => Self::Fast,
            Some(1_000_000_000) => Self::Gigabit,
            Some(1_000_000_001..10_000_000_000) => Self::Multi,
            Some(_) => Self::Ten,
            None => Self::Unknown,
        })
    }
    fn color(self) -> Color32 {
        match self {
            Self::Fast => rgb(208, 210, 93),
            Self::Gigabit => rgb(63, 191, 135),
            Self::Multi => rgb(102, 191, 245),
            Self::Ten => rgb(156, 143, 251),
            Self::Unknown => rgb(121, 185, 184),
        }
    }
}

// An optical block has a visible gap before its first pair. Measure the
// smallest tile once, so the last row and the uplinks stay square as well.
struct Layout {
    rows: usize,
    cols: usize,
    size: f32,
    optical: usize,
    height: f32,
}

impl Layout {
    fn new(width: f32, count: usize, digits: usize, optical: usize) -> Self {
        let rows = if count > 12 { 2 } else { 1 };
        let min = (digits as f32 * 6.5 + 8.).max(26.);
        let columns = count.div_ceil(rows);
        let gap = if optical < count && optical != 0 && optical.is_multiple_of(rows) {
            12.
        } else {
            0.
        };
        let fit = (((width - gap + 4.) / (min + 4.)).floor() as usize).max(1);
        let banks = columns.div_ceil(fit);
        let cols = columns.div_ceil(banks);
        let size = (((width - gap + 4.) / cols as f32).floor() - 4.).clamp(20., 52.);
        let height = banks as f32 * (rows as f32 * (size + 4.) + 6.) - 10.;
        Self {
            rows,
            cols,
            size,
            optical: if gap > 0. { optical } else { count },
            height,
        }
    }
    fn tile(&self, slot: usize, origin: egui::Pos2) -> Rect {
        let bank = slot / (self.cols * self.rows);
        let col = (slot / self.rows) % self.cols;
        let row = slot % self.rows;
        let gap = if slot >= self.optical && bank * self.cols * self.rows < self.optical {
            12.
        } else {
            0.
        };
        let offset = vec2(
            col as f32 * (self.size + 4.) + gap,
            (bank * self.rows + row) as f32 * (self.size + 4.) + bank as f32 * 6.,
        );
        Rect::from_min_size(origin + offset, egui::Vec2::splat(self.size))
    }
}

fn indicator(
    ui: &Ui,
    r: &Reading,
    rect: Rect,
    is_fiber: bool,
    number: u32,
    selected: bool,
    hover: bool,
) {
    let painter = ui.painter();
    let state = LinkState::from(r);
    let band = Band::of(r);
    let bg = match state {
        LinkState::Up => band.unwrap_or(Band::Unknown).color(),
        LinkState::Down => rgb(55, 58, 65),
        LinkState::Disabled => rgb(36, 37, 43),
        LinkState::Unknown => tint(WARNING, 55),
        LinkState::Missing => tint(DANGER, 60),
    };
    let fg = if band.is_some() {
        rgb(7, 25, 28)
    } else if state == LinkState::Disabled {
        TEXT_2
    } else {
        TEXT
    };
    painter.rect_filled(rect, R_SM, bg);
    if selected || hover {
        painter.rect_stroke(
            rect.expand(1.),
            R_SM + 1,
            Stroke::new(2_f32, if selected { TEXT } else { ACCENT_TEXT }),
            StrokeKind::Outside,
        );
    }
    let mid = rect.center();
    let caption = number.to_string();
    let max_font = (rect.width() * 0.45).clamp(9., 16.);
    let size = ((rect.width() - 6.) / (caption.len() as f32 * 0.64)).clamp(9., max_font);
    painter.text(
        mid,
        Align2::CENTER_CENTER,
        caption,
        font(size, Weight::Semibold),
        fg,
    );
    if is_fiber {
        let y = rect.bottom() - 4.;
        for dx in [-3.5, 3.5] {
            painter.rect_filled(
                Rect::from_center_size(pos2(mid.x + dx, y), vec2(5., 2.)),
                1,
                fg,
            );
        }
    }
    if state == LinkState::Disabled {
        painter.line_segment(
            [
                rect.left_top() + vec2(2., 8.),
                rect.left_top() + vec2(8., 2.),
            ],
            Stroke::new(1.5_f32, TEXT_2),
        );
    }
    if matches!(state, LinkState::Unknown | LinkState::Missing) {
        painter.text(
            rect.left_top() + vec2(5., 5.),
            Align2::CENTER_CENTER,
            "?",
            mono(9.),
            state.color(),
        );
    }
    if loss(r) {
        painter.circle_filled(rect.right_top() + vec2(-3., 3.), 4.5, RAISED);
        painter.circle_filled(rect.right_top() + vec2(-3., 3.), 3.2, WARNING);
    }
}

fn stripe(ui: &Ui, mark: Mark, start: f32, end: f32, y: f32) {
    let mid = (start + end) / 2.;
    let line = |a, b| {
        let edge = [pos2(a, y), pos2(b, y)];
        ui.painter().line_segment(edge, Stroke::new(4_f32, RAISED));
        ui.painter()
            .line_segment(edge, Stroke::new(2_f32, mark.color()));
    };
    match mark {
        Mark::Tagged => line(start, end),
        Mark::Untagged => {
            line(start, mid - 2.);
            line(mid + 2., end);
        }
        Mark::Ingress => line(mid - 2., mid + 2.),
    }
}

pub(super) fn legend(ui: &mut Ui, mark: Mark) {
    let (rect, _) = ui.allocate_exact_size(vec2(16., 13.), Sense::hover());
    stripe(ui, mark, rect.left(), rect.right(), rect.center().y);
}

impl View {
    pub(super) fn faceplate(&mut self, ui: &mut Ui, state: &Status) {
        let mut ports: Vec<_> = state
            .ports
            .iter()
            .filter(|r| r.last.as_ref().is_some_and(physical))
            .collect();
        let by_index = ports.is_empty();
        if by_index {
            ports.extend(state.ports.iter().filter(|r| r.last.is_some()));
        }
        if ports.is_empty() {
            return;
        }
        let mut numbers = HashSet::new();
        let unique = !by_index
            && ports.iter().all(|r| {
                r.last
                    .as_ref()
                    .and_then(|p| identifier(p.label()))
                    .is_some_and(|id| numbers.insert(id))
            });
        if unique {
            ports.sort_by_key(|r| r.last.as_ref().and_then(|p| identifier(p.label())));
        }
        let sum = |state| ports.iter().filter(|r| LinkState::from(r) == state).count();
        let up = sum(LinkState::Up);
        let disabled = sum(LinkState::Disabled);
        let down = sum(LinkState::Down);
        let unknown = ports.len() - up - down - disabled;
        let optical = ports.len()
            - ports
                .iter()
                .rev()
                .take_while(|r| r.last.as_ref().is_some_and(fiber))
                .count();
        let warn = ports.iter().filter(|r| loss(r)).count();
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                label(
                    ui,
                    text(
                        if by_index {
                            format!("{} reported interfaces", ports.len())
                        } else {
                            format!("{} ports", ports.len())
                        },
                        15.,
                        Weight::Semibold,
                        TEXT,
                    ),
                );
                let details = [
                    (up, "up", SUCCESS),
                    (down, "down", TEXT_2),
                    (disabled, "disabled", TEXT_2),
                    (unknown, "unknown", WARNING),
                ];
                for (n, title, col) in details {
                    if n > 0 {
                        label(ui, text(format!(" {n} {title}"), 12., Weight::Medium, col));
                    }
                }
                let mut switching = self.switching;
                if widgets::segmented(
                    ui,
                    &mut switching,
                    &[(false, "Traffic"), (true, "VLANs & LACP")],
                ) {
                    self.switch_view(switching);
                }
                for power in state.device.power.iter().take(4) {
                    let name = if state.device.power.len() > 1 {
                        format!("PoE {}", power.group)
                    } else {
                        "PoE".to_string()
                    };
                    let used = power
                        .used
                        .map_or_else(|| "—".to_string(), |n| n.to_string());
                    pill(
                        ui,
                        &format!("{name}  {used} / {} W", power.budget),
                        ACCENT_TEXT,
                        false,
                    );
                }
            });
            let width = ui.available_width();

            let max_digits = if unique {
                numbers.iter().max().map_or(1, |n| n.to_string().len())
            } else {
                ports
                    .iter()
                    .map(|r| r.index.to_string().len())
                    .max()
                    .unwrap_or(1)
            };
            let layout = Layout::new(width, ports.len(), max_digits, optical);
            let query = self.search.trim().to_lowercase();
            ui.add_space(4.);
            let (area, _) = ui.allocate_exact_size(vec2(width, layout.height), Sense::hover());
            for (slot, r) in ports.iter().enumerate() {
                let rect = layout.tile(slot, area.min);
                let response = ui.interact(rect, ui.id().with(("jack", r.index)), Sense::click());
                let selected = Some(r.index) == self.selected;
                let hover = response.hovered() || response.has_focus();
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, tooltip(r))
                });
                if response.clicked() {
                    self.select(r.index, false);
                }
                let p = r.last.as_ref().unwrap();
                let number = if unique {
                    identifier(p.label()).unwrap_or(r.index)
                } else {
                    r.index
                };
                indicator(ui, r, rect, fiber(p), number, selected, hover);
                if self.switching
                    && let Some(port) = live(r)
                {
                    let d = &port.details;
                    let stripe_type = match self.vlan_choice {
                        Some(id) => mark(port, id),
                        None => (d.mode() == Some("Trunk")).then_some(Mark::Tagged),
                    };
                    if let Some(marker) = stripe_type {
                        stripe(
                            ui,
                            marker,
                            rect.left() + 4.,
                            rect.right() - 4.,
                            rect.bottom() - 2.,
                        );
                    }
                    if d.lag.group.is_some() {
                        ui.painter()
                            .circle_filled(rect.left_top() + vec2(4., 4.), 4.4, RAISED);
                        ui.painter().circle_filled(
                            rect.left_top() + vec2(4., 4.),
                            2.7,
                            if port.lacp_forwarding() {
                                SERIES_DOWN
                            } else if d.lag.lacp() || d.lag.inactive {
                                WARNING
                            } else {
                                ACCENT_TEXT
                            },
                        );
                    }
                }
                if !self.matches(r, &query) && !hover {
                    ui.painter().rect_filled(rect, R_SM, tint(RAISED, 186));
                }
                if response.has_focus() {
                    widgets::focus_ring(ui, rect, R_SM);
                }
                response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_ui(|ui| {
                        ui.label(tooltip(r));
                    });
            }
            ui.horizontal_wrapped(|ui| {
                for (color, txt, visible) in [
                    (
                        Band::Fast.color(),
                        "<1 Gb/s",
                        ports.iter().any(|p| Band::of(p) == Some(Band::Fast)),
                    ),
                    (
                        Band::Gigabit.color(),
                        "1 Gb/s",
                        ports.iter().any(|p| Band::of(p) == Some(Band::Gigabit)),
                    ),
                    (
                        Band::Multi.color(),
                        "Multi-gig",
                        ports.iter().any(|p| Band::of(p) == Some(Band::Multi)),
                    ),
                    (
                        Band::Ten.color(),
                        "10+ Gb/s",
                        ports.iter().any(|p| Band::of(p) == Some(Band::Ten)),
                    ),
                    (
                        Band::Unknown.color(),
                        "Speed unknown",
                        ports.iter().any(|p| Band::of(p) == Some(Band::Unknown)),
                    ),
                    (TEXT_2, "Down", down > 0),
                    (TEXT_3, "Disabled", disabled > 0),
                    (WARNING, "New errors or drops", warn > 0),
                    (
                        DANGER,
                        "Unavailable",
                        ports.iter().any(|r| r.error.is_some()),
                    ),
                ] {
                    if visible {
                        let galley = ui.painter().layout_no_wrap(
                            txt.to_owned(),
                            font(11.5, Weight::Medium),
                            TEXT_2,
                        );
                        let (r, _) = ui
                            .allocate_exact_size(vec2(14. + galley.size().x, 16.), Sense::hover());
                        ui.painter()
                            .circle_filled(r.left_center() + vec2(4., 0.), 3., color);
                        let origin = r.left_center() + vec2(13., -galley.size().y * 0.5);
                        ui.painter().galley(origin, galley, TEXT_2);
                    }
                }
                let tip = if by_index {
                    "Physical ports unknown · Showing interfaces by ifIndex"
                } else if unique {
                    "Select for details"
                } else {
                    "Labels use ifIndex · Select for details"
                };
                label(ui, text(tip, 11.5, Weight::Regular, TEXT_2));
            });
            self.groups(ui, state);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn squares_fit_across_switch_sizes_and_window_widths() {
        for width in [395., 411., 671., 832., 1120.] {
            for count in [1, 8, 12, 16, 24, 28, 48, 52, 54, 100, 512] {
                for digits in [2, 7, 10] {
                    let layout = Layout::new(width, count, digits, count.saturating_sub(4));
                    let origin = pos2(0., 0.);
                    let tiles = (0..count)
                        .map(|n| layout.tile(n, origin))
                        .collect::<Vec<_>>();
                    for (i, tile) in tiles.iter().enumerate() {
                        assert_eq!(tile.width(), tile.height());
                        assert!(
                            tile.width() >= 26.
                                && tile.right() <= width
                                && tile.bottom() <= layout.height
                        );
                        assert!(tiles[..i].iter().all(|other| !other.intersects(*tile)));
                    }
                }
            }
        }
    }
}
