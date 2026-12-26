use super::*;
use std::cmp::Ordering;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Sort {
    #[default]
    Index,
    Jack,
    Label,
    State,
    Speed,
    Vlan,
    In,
    Out,
    Errors,
    Drops,
    Mode,
    Tagged,
    Lacp,
    Group,
}

use Sort::*;

fn alias(r: &Reading) -> &str {
    r.last.as_ref().map_or("", |p| {
        if p.alias.is_empty() {
            p.label()
        } else {
            &p.alias
        }
    })
}

fn jack(r: &Reading) -> Option<u32> {
    let p = r.last.as_ref().filter(|p| physical(p))?;
    identifier(p.label())
}

fn vlan(r: &Reading) -> Option<u16> {
    live(r)?.details.pvid
}

fn vlan_options(state: &Status) -> (std::collections::BTreeSet<u16>, Option<&'static str>) {
    let mut ids = std::collections::BTreeSet::from_iter(state.device.vlans.keys().copied());
    // A directory row establishes the VLAN ID even when the switch omitted
    // or truncated the bitmap needed to classify its ports.
    let mut membership = false;
    for port in state.ports.iter().filter_map(live) {
        let vlans = &port.details.vlans;
        ids.extend(port.details.pvid);
        membership |= vlans.complete || !vlans.tagged.is_empty() || !vlans.untagged.is_empty();
        if state.device.vlans.is_empty() {
            ids.extend(&vlans.tagged);
            ids.extend(&vlans.untagged);
        }
    }
    let hint = if membership {
        None
    } else if state.device.incomplete || !state.device.vlans.is_empty() {
        Some("VLAN membership is unavailable in this partial reading.")
    } else {
        Some(
            "The switch did not return VLAN membership. Check read access to Q-BRIDGE-MIB and BRIDGE-MIB.",
        )
    };
    (ids, hint)
}

#[derive(Default)]
struct VlanCounts {
    tagged: usize,
    untagged: usize,
    ingress: usize,
    partial: bool,
}

fn membership_count(count: usize, title: &str, partial: bool) -> String {
    match (partial, count) {
        (true, 0) => format!("— {title}"),
        (true, _) => format!("{count}+ {title}"),
        (false, _) => format!("{count} {title}"),
    }
}

impl VlanCounts {
    fn for_vlan(state: &Status, id: u16) -> Self {
        let mut counts = Self::default();
        let mut seen = false;
        for reading in &state.ports {
            let Some(port) = live(reading) else {
                counts.partial = true;
                continue;
            };
            if !physical(port) {
                continue;
            }
            seen = true;
            match mark(port, id) {
                Some(Mark::Tagged) => counts.tagged += 1,
                Some(Mark::Untagged) => counts.untagged += 1,
                other => {
                    counts.ingress += usize::from(other == Some(Mark::Ingress));
                    counts.partial |= !port.details.vlans.complete;
                }
            }
        }
        counts.partial |= !seen || state.capped;
        counts
    }

    fn caption(&self, mark: Mark) -> String {
        match mark {
            Mark::Tagged => membership_count(self.tagged, "tagged", self.partial),
            Mark::Untagged => membership_count(self.untagged, "untagged", self.partial),
            Mark::Ingress => format!("{} PVID only", self.ingress),
        }
    }
}

fn totals(r: &Reading, sort: Sort) -> Option<u64> {
    let p = live(r)?;
    let values = if sort == Errors { p.errors } else { p.discards };
    Some(u64::from(values[0]?) + u64::from(values[1]?))
}

fn compare(a: &Reading, b: &Reading, sort: Sort, reverse: bool) -> Ordering {
    // Missing measurements sort last in either direction.
    fn measured<T: PartialOrd>(a: Option<T>, b: Option<T>, reverse: bool) -> Ordering {
        match (a, b) {
            (None, None) => Ordering::Equal,
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
            (Some(a), Some(b)) => {
                let order = a.partial_cmp(&b).unwrap_or(Ordering::Equal);
                if reverse { order.reverse() } else { order }
            }
        }
    }
    let order = match sort {
        Index => measured(Some(a.index), Some(b.index), reverse),
        Jack => measured(jack(a), jack(b), reverse),
        Label => measured(
            Some(alias(a).to_lowercase()),
            Some(alias(b).to_lowercase()),
            reverse,
        ),
        State => measured(Some(state_text(a)), Some(state_text(b)), reverse),
        Speed => measured(link_speed(a), link_speed(b), reverse),
        Vlan => measured(vlan(a), vlan(b), reverse),
        Mode => measured(
            live(a).and_then(|p| p.details.mode()),
            live(b).and_then(|p| p.details.mode()),
            reverse,
        ),
        Tagged => measured(
            live(a).map(|p| &p.details.vlans.tagged),
            live(b).map(|p| &p.details.vlans.tagged),
            reverse,
        ),
        Lacp => measured(
            live(a).and_then(Port::aggregation),
            live(b).and_then(Port::aggregation),
            reverse,
        ),
        Group => measured(
            live(a).and_then(Port::lag_index),
            live(b).and_then(Port::lag_index),
            reverse,
        ),
        In => measured(rate(a, 0), rate(b, 0), reverse),
        Out => measured(rate(a, 1), rate(b, 1), reverse),
        Errors | Drops => measured(totals(a, sort), totals(b, sort), reverse),
    };
    order.then_with(|| a.index.cmp(&b.index))
}

fn cell(ui: &Ui, r: Rect, value: &str, col: Color32, numeric: bool, header: bool) {
    let f = if header {
        font(11.5, Weight::Medium)
    } else if numeric {
        mono(11.5)
    } else {
        font(12.5, Weight::Medium)
    };
    let galley = ui.fonts(|fonts| {
        let mut job = egui::text::LayoutJob::simple_singleline(value.to_owned(), f, col);
        job.wrap.max_width = (r.width() - 9.).max(1.);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        fonts.layout_job(job)
    });
    let x = if numeric {
        r.right() - 5. - galley.size().x
    } else {
        r.left() + 4.
    };
    ui.painter_at(r)
        .galley(pos2(x, r.center().y - galley.size().y * 0.5), galley, col);
}

fn counter(r: &Reading, key: Sort) -> String {
    totals(r, key).map_or_else(
        || "—".into(),
        |total| match total {
            1_000_000_000.. => format!("{:.1}G", total as f64 / 1e9),
            1_000_000.. => format!("{:.1}M", total as f64 / 1e6),
            100_000.. => format!("{:.0}k", total as f64 / 1e3),
            _ => total.to_string(),
        },
    )
}

const COLUMNS: [(Sort, &str, f32); 10] = [
    (Jack, "Port", 51.),
    (Index, "ifIndex", 83.),
    (Label, "Name", 99.),
    (State, "State", 85.),
    (Speed, "Link", 82.),
    (Vlan, "PVID", 60.),
    (In, "In", 96.),
    (Out, "Out", 96.),
    (Errors, "Errors", 65.),
    (Drops, "Drops", 60.),
];

const SWITCHING: [(Sort, &str, f32); 10] = [
    COLUMNS[0],
    COLUMNS[1],
    COLUMNS[2],
    COLUMNS[3],
    COLUMNS[4],
    (Vlan, "PVID", 56.),
    (Mode, "Mode", 68.),
    (Tagged, "Tagged", 94.),
    (Lacp, "LACP / LAG", 105.),
    (Group, "Group", 77.),
];
const BREAK: usize = 5;

fn width_of(cols: &[(Sort, &str, f32)]) -> f32 {
    cols.iter().map(|c| c.2).sum()
}

fn compact(width: f32) -> bool {
    width < width_of(&COLUMNS).max(width_of(&SWITCHING)) + 30.
}

// Share column positions between the header, click targets and all data rows.
// In compact mode the second line carries the VLAN and traffic measurements.
fn columns(rect: Rect, switching: bool) -> impl Iterator<Item = (Sort, &'static str, Rect)> {
    let cols = if switching { SWITCHING } else { COLUMNS };
    let narrow = compact(rect.width());
    let first = if narrow { &cols[..BREAK] } else { &cols[..] };
    let label_extra = rect.width() - width_of(first);
    let rate_extra = (rect.width() - width_of(&cols[BREAK..])) / 2.;
    let height = if narrow {
        rect.height() / 2.
    } else {
        rect.height()
    };
    let mut corner = rect.min;
    cols.into_iter()
        .enumerate()
        .map(move |(i, (key, title, mut width))| {
            if narrow && i == BREAK {
                corner = rect.left_center();
            }
            match key {
                Label => width += label_extra,
                In | Out if narrow => width += rate_extra,
                Tagged if narrow => width += rate_extra * 2.,
                _ => {}
            }
            let cell = Rect::from_min_size(corner, vec2(width, height));
            corner.x += width;
            (key, title, cell)
        })
}

fn row(ui: &Ui, rect: Rect, r: &Reading, switching: bool) {
    let state = LinkState::from(r);
    for (key, _, bounds) in columns(rect, switching) {
        let mut col = TEXT_2;
        let text = match key {
            Index => r.index.to_string(),
            Jack => {
                col = TEXT;
                jack(r).map_or_else(|| "—".into(), |number| number.to_string())
            }
            Label => {
                col = TEXT;
                let label = alias(r);
                if label.is_empty() {
                    "—".into()
                } else {
                    label.into()
                }
            }
            State => {
                col = state.color();
                state_text(r).into()
            }
            Speed => link_speed(r).map_or_else(|| "—".into(), speed_text),
            Vlan => vlan(r).map_or_else(|| "—".into(), |v| v.to_string()),
            Mode => live(r).and_then(|p| p.details.mode()).unwrap_or("—").into(),
            Tagged => live(r).map_or_else(
                || "—".into(),
                |p| {
                    if p.details.vlans.all_reported() {
                        col = ACCENT_TEXT;
                    }
                    tagged(p)
                },
            ),
            Group => live(r)
                .and_then(Port::lag_index)
                .map_or_else(|| "—".into(), |g| g.to_string()),
            Lacp => live(r)
                .and_then(|p| {
                    let lag = p.details.lag;
                    if p.lacp_forwarding() {
                        col = SUCCESS;
                    } else if lag.lacp()
                        || lag.notice.is_some_and(LagNotice::conflict)
                        || lag.inactive
                    {
                        col = WARNING;
                    }
                    p.aggregation()
                })
                .unwrap_or("—")
                .into(),
            In | Out => {
                let i = usize::from(key == Out);
                rate(r, i).map_or_else(
                    || "—".into(),
                    |value| {
                        if value > 0. {
                            col = [SERIES_DOWN, SERIES_UP][i];
                        }
                        format_rate(value)
                    },
                )
            }
            Errors | Drops => {
                if let Some(d) = &r.delta {
                    let values = if key == Errors { d.errors } else { d.discards };
                    if values.iter().flatten().any(|v| *v > 0) {
                        col = WARNING;
                    }
                }
                counter(r, key)
            }
        };
        cell(
            ui,
            bounds,
            &text,
            col,
            !matches!(key, Label | State | Mode | Tagged | Lacp),
            false,
        );
    }
}

impl View {
    fn headers(&mut self, ui: &mut Ui, width: f32) {
        let height = if compact(width) { 52. } else { 28. };
        let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        for (key, caption, rect) in columns(area, self.switching) {
            let resp = ui.interact(rect, ui.id().with(("sort", key)), Sense::click());
            let heading = if self.sort == key {
                format!("{caption} {}", if self.reverse { "↓" } else { "↑" })
            } else {
                caption.to_owned()
            };
            if resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(rect, 3, HOVER);
            }
            cell(
                ui,
                rect,
                &heading,
                if self.sort == key {
                    ACCENT_TEXT
                } else {
                    TEXT_2
                },
                !matches!(key, Label | State | Mode | Tagged | Lacp),
                true,
            );
            if resp.clicked() {
                self.reverse = if self.sort == key {
                    !self.reverse
                } else {
                    matches!(key, In | Out | Errors | Drops | Speed)
                };
                self.sort = key;
            }
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    format!("Sort by {heading}"),
                )
            });
            resp.on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(match key {
                    Mode => "Observed VLAN membership. A PVID alone is inconclusive.",
                    Tagged => "Highlighted trunks carry all reported VLANs, including native.",
                    Lacp => "LAG requires at least two physical members. LACP also requires protocol activity.",
                    Group => "The aggregate interface index, shared by the group and its members",
                    Vlan => "Port VLAN ID, when mapped by the bridge",
                    Errors => "Total inbound and outbound errors",
                    Drops => "Total inbound and outbound discards",
                    Label => "Interface alias or name",
                    Jack => "Number at the end of the physical interface name",
                    Index => "SNMP interface index",
                    _ => caption,
                });
        }
    }

    fn vlan_picker(&mut self, ui: &mut Ui, state: &Status) {
        let (vlans, mut hint) = vlan_options(state);
        let caption = |id: u16| {
            let name = state.device.vlans.get(&id).filter(|s| !s.is_empty());
            name.map_or_else(
                || format!("VLAN {id}"),
                |s| format!("{id} · {}", s.chars().take(36).collect::<String>()),
            )
        };
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("vlan-filter")
                .icon(crate::widgets::dropdown_icon)
                .width(180.)
                .selected_text(self.vlan_choice.map_or_else(|| "All VLANs".into(), caption))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.vlan_choice, None, "All VLANs");
                    for id in &vlans {
                        ui.selectable_value(&mut self.vlan_choice, Some(*id), caption(*id));
                    }
                });
            if let Some(id) = self.vlan_choice {
                let counts = VlanCounts::for_vlan(state, id);
                if counts.partial {
                    hint.get_or_insert("VLAN membership is incomplete. A dash means unknown, and + marks a minimum count.");
                }
                for marker in [Mark::Tagged, Mark::Untagged, Mark::Ingress] {
                    if marker == Mark::Ingress && counts.ingress == 0 {
                        continue;
                    }
                    faceplate::legend(ui, marker);
                    label(
                        ui,
                        text(counts.caption(marker), 12., Weight::Medium, marker.color()),
                    );
                }
            } else {
                let mut trunks = 0;
                let mut partial = state.capped || hint.is_some();
                let mut forwarding = 0;
                let mut waiting = 0;
                for p in state.ports.iter().filter_map(live).filter(|p| physical(p)) {
                    if p.details.mode() == Some("Trunk") {
                        trunks += 1;
                    } else if !p.details.vlans.complete {
                        partial = true;
                    }
                    if p.lacp_forwarding() {
                        forwarding += 1;
                    } else if p.details.lag.lacp() {
                        waiting += 1;
                    }
                }
                let (mark, _) = ui.allocate_exact_size(vec2(13., 13.), Sense::hover());
                ui.painter().hline(
                    mark.x_range(),
                    mark.center().y,
                    Stroke::new(2_f32, ACCENT_TEXT),
                );
                label(
                    ui,
                    text(
                        membership_count(trunks, "trunks", partial),
                        12.,
                        Weight::Medium,
                        ACCENT_TEXT,
                    ),
                );
                if forwarding > 0 {
                    pill(ui, &format!("{forwarding} LACP forwarding"), SUCCESS, true);
                }
                if waiting > 0 {
                    pill(
                        ui,
                        &format!("{waiting} LACP waiting or down"),
                        WARNING,
                        true,
                    );
                }
                description(ui, &format!("{} VLANs reported", vlans.len()));
            }
        });
        if let Some(hint) = hint {
            description(ui, hint);
        }
    }

    pub(super) fn table(&mut self, ui: &mut Ui, state: &Status) {
        ui.add_space(6.);
        let search = |ui: &mut Ui, field: &mut String| {
            label(ui, text("Interfaces", 15., Weight::Semibold, TEXT));
            ui.add_sized(
                vec2(207., 28.),
                crate::widgets::edit(
                    egui::TextEdit::singleline(field)
                        .hint_text("Name, VLAN, LAG or LACP")
                        .margin(Margin::symmetric(8, 5))
                        .font(font(12.5, Weight::Regular)),
                ),
            );
        };
        if self.switching {
            self.vlan_picker(ui, state);
        }
        let separate = ui.available_width() < if self.switching { 875. } else { 680. };
        if separate {
            ui.horizontal(|ui| search(ui, &mut self.search));
        }
        ui.horizontal_wrapped(|ui| {
            if !separate {
                search(ui, &mut self.search);
            }
            widgets::segmented(
                ui,
                &mut self.filter,
                if self.switching {
                    &[
                        (Filter::All, "All"),
                        (Filter::Trunk, "Trunks"),
                        (Filter::AllVlans, "All reported"),
                        (Filter::Access, "Access"),
                        (Filter::Lag, "LAG"),
                        (Filter::Lacp, "LACP"),
                        (Filter::Slots, "Slots"),
                        (Filter::Issues, "Issues"),
                    ]
                } else {
                    &[
                        (Filter::All, "All"),
                        (Filter::Up, "Up"),
                        (Filter::Down, "Down"),
                        (Filter::Disabled, "Disabled"),
                        (Filter::Issues, "Issues"),
                    ]
                },
            );
            if (!self.search.is_empty()
                || self.filter != Filter::All
                || self.vlan_choice.is_some()
                || !self.unifi.highlight.is_empty())
                && Button::ghost("Clear").size(Size::Small).show(ui).clicked()
            {
                self.search.clear();
                self.unifi.highlight.clear();
                self.vlan_choice = None;
                self.filter = Filter::All;
            }
        });
        let query = self.search.trim().to_lowercase();
        let mut rows: Vec<_> = state
            .ports
            .iter()
            .filter(|p| self.matches(p, &query))
            .collect();
        ui.horizontal_wrapped(|ui| {
            label(
                ui,
                text(
                    format!("{} of {} interfaces", rows.len(), state.ports.len()),
                    12.,
                    Weight::Medium,
                    TEXT_2,
                ),
            );
            let note = if self.filter == Filter::AllVlans {
                "All reported VLANs are present. Check Allow All in the controller."
            } else if self.switching {
                "Group shows the aggregate ifIndex. A dash means unknown."
            } else {
                "In / Out are switch rates. Errors and drops are totals."
            };
            ui.add(egui::Label::new(text(note, 12., Weight::Regular, TEXT_2)).wrap());
        });
        if rows.is_empty() {
            description(
                ui,
                "No matching interfaces. Clear the search or choose All.",
            );
            return;
        }
        let table_width = ui.available_width();
        Frame::new()
            .fill(RAISED)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(R_LG)
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                let visible = (table_width - 18.).max(1.);
                ui.set_width(visible);
                let width = visible
                    .max(width_of(&COLUMNS[..BREAK]))
                    .max(width_of(&COLUMNS[BREAK..]));
                let row_height = if compact(width) { 52. } else { 32. };
                ScrollArea::horizontal()
                    .id_salt("switch-rows")
                    .max_width(visible)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 0.;
                        self.headers(ui, width);
                        rows.sort_by(|a, b| compare(a, b, self.sort, self.reverse));
                        for r in rows {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(width, row_height), Sense::hover());
                            let resp =
                                ui.interact(rect, ui.id().with(("if", r.index)), Sense::click());
                            let selected = self.selected == Some(r.index);
                            if resp.clicked() {
                                self.select(r.index, true);
                            }
                            resp.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Button,
                                    true,
                                    selected,
                                    tooltip(r),
                                )
                            });
                            if ui.is_rect_visible(rect) {
                                if selected || resp.hovered() || resp.has_focus() {
                                    ui.painter().rect_filled(
                                        rect,
                                        3,
                                        if selected { tint(ACCENT, 39) } else { HOVER },
                                    );
                                }
                                ui.painter().hline(
                                    rect.x_range(),
                                    rect.top(),
                                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                                );
                                if loss(r) {
                                    ui.painter().vline(
                                        rect.left(),
                                        rect.shrink(6.).y_range(),
                                        Stroke::new(2.0_f32, WARNING),
                                    );
                                }
                                row(ui, rect, r, self.switching);
                                resp.on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_ui(|ui| {
                                        ui.label(tooltip(r));
                                    });
                            }
                        }
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_numeric_vlan_with_missing_port_bits_is_unknown_until_confirmed() {
        let mut port = crate::network::snmp::tests::baseline();
        port.details.kind = Some(6);
        port.details.vlans.reported = 1;
        let mut state = Status::snapshot(crate::network::snmp::Poll {
            device: crate::network::snmp::Device {
                incomplete: true,
                vlans: [(42, String::new())].into(),
                ..Default::default()
            },
            ports: vec![(port.index, Ok(port))],
            capped: false,
        })
        .unwrap();
        let (ids, hint) = vlan_options(&state);
        assert!(ids.contains(&42) && hint.is_some());
        let counts = VlanCounts::for_vlan(&state, 42);
        assert_eq!(counts.caption(Mark::Tagged), "— tagged");
        assert_eq!(counts.caption(Mark::Untagged), "— untagged");

        // A name timeout alone does not invalidate a complete port bitmap.
        state.ports[0].last.as_mut().unwrap().details.vlans.complete = true;
        assert!(vlan_options(&state).1.is_none());
        let counts = VlanCounts::for_vlan(&state, 42);
        assert_eq!(counts.caption(Mark::Tagged), "0 tagged");
        assert_eq!(counts.caption(Mark::Untagged), "0 untagged");
    }

    #[test]
    fn partial_picker_includes_tagged_only_ids_without_a_missing_membership_warning() {
        let mut port = crate::network::snmp::tests::baseline();
        port.details.kind = Some(6);
        port.details.vlans.tagged.push(42);
        let mut state = Status::snapshot(crate::network::snmp::Poll {
            device: crate::network::snmp::Device {
                incomplete: true,
                ..Default::default()
            },
            ports: vec![(port.index, Ok(port))],
            capped: false,
        })
        .unwrap();
        for directory in [None, Some((42, String::new()))] {
            state.device.vlans.extend(directory);
            let (ids, hint) = vlan_options(&state);
            assert_eq!(ids.into_iter().collect::<Vec<_>>(), [42]);
            assert!(hint.is_none());
            let counts = VlanCounts::for_vlan(&state, 42);
            assert_eq!(counts.caption(Mark::Tagged), "1 tagged");
            assert_eq!(counts.caption(Mark::Untagged), "0 untagged");
        }
        let mut other = state.ports[0].clone();
        other.index += 1;
        let port = other.last.as_mut().unwrap();
        port.index = other.index;
        port.details.vlans.tagged.clear();
        port.details.pvid = Some(42);
        state.ports.push(other);
        let counts = VlanCounts::for_vlan(&state, 42);
        assert_eq!(counts.caption(Mark::Tagged), "1+ tagged");
        assert_eq!(counts.caption(Mark::Untagged), "— untagged");
        assert_eq!(counts.caption(Mark::Ingress), "1 PVID only");
    }

    #[test]
    fn every_measurement_fits_in_the_header_and_all_compact_rows() {
        for (w, switching) in (400..=1550).flat_map(|w| [(w, false), (w, true)]) {
            let width = w as f32;
            let rect = Rect::from_min_size(pos2(270., 300.), vec2(width, 56.));
            let cells = columns(rect, switching).collect::<Vec<_>>();
            assert_eq!(cells.len(), 10);
            for (i, (_, _, current)) in cells.iter().enumerate() {
                assert!(rect.expand(0.01).contains_rect(*current), "{w} {current:?}");
                assert!(current.width() >= 47.);
                assert!(current.height() >= 26.);
                for (_, _, earlier) in &cells[..i] {
                    assert!(!current.shrink(0.1).intersects(*earlier));
                }
            }
        }
    }
}
