//! A single adapter lookup inside the current read-only switch session.
use super::*;
use crate::{monitor::switch::Lookup, network::snmp::Port};

pub(super) const EXPIRED: &str =
    "The last match has expired. Look up the cable again to confirm its current port.";

pub(super) fn remaining(port: &Port, now: Instant) -> Duration {
    (INTERVAL * 2).saturating_sub(now.saturating_duration_since(port.at))
}

#[derive(Default)]
pub(super) struct Finder {
    loading: Job<Result<Vec<Cable>, String>>,
    adapters: Vec<Cable>,
    selected: Option<Cable>,
    vlan: String,
    pending: Option<Lookup>,
    result: Option<Result<Box<Port>, Problem>>,
    error: Option<String>,
}

impl Finder {
    pub(super) fn for_adapter(cable: Cable) -> Self {
        Self {
            selected: Some(cable),
            ..Self::default()
        }
    }

    pub(super) fn choose() -> Self {
        let mut view = Self::default();
        view.loading.start(Cable::local);
        view
    }

    fn read(&mut self, ui: &Ui) {
        if let Some(result) = self.loading.poll() {
            match result {
                Ok(rows) if rows.is_empty() => {
                    self.error =
                        Some("No connected Ethernet adapter with a usable MAC address.".into());
                }
                Ok(rows) => {
                    if rows.len() == 1 {
                        self.selected = rows.first().cloned();
                    }
                    self.adapters = rows;
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(reply) = self.pending.as_ref().and_then(Lookup::poll) {
            self.pending = None;
            self.result = Some(reply);
        }
        if self.loading.busy() || self.pending.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
    }

    fn find(&mut self, watch: &Watch) {
        let Some(cable) = self.selected.clone() else {
            return;
        };
        self.result = None;
        self.error = None;
        let vlan = if self.vlan.trim().is_empty() {
            None
        } else if let Some(id) = crate::network::vlan_id(&self.vlan) {
            Some(id)
        } else {
            self.result = Some(Err(Problem::Vlan));
            return;
        };
        match watch.locate(cable, vlan) {
            Ok(query) => self.pending = Some(query),
            Err(e) => self.error = Some(e.into()),
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        watch: &Watch,
        state: &Status,
        ports: &mut ports::View,
        allowed: bool,
    ) -> bool {
        self.read(ui);
        let mut close = false;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                label(
                    ui,
                    text("Find a cable on this switch", 15., Weight::Semibold, TEXT),
                );
                if self.loading.busy() || self.pending.is_some() {
                    ui.spinner();
                }
                close = Button::ghost("Close")
                    .size(Size::Small)
                    .icon(Icon::Close)
                    .show(ui)
                    .clicked();
            });
            if !self.adapters.is_empty() || self.selected.is_some() {
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(self.pending.is_none(), |ui| {
                        if self.adapters.len() > 1 {
                            let title = self
                                .selected
                                .as_ref()
                                .map_or_else(|| "Choose Ethernet adapter".into(), Cable::label);
                            egui::ComboBox::from_id_salt("switch-cable")
                                .icon(crate::widgets::dropdown_icon)
                                .width(260_f32.min(ui.available_width()))
                                .selected_text(title)
                                .show_ui(ui, |ui| {
                                    for cable in &self.adapters {
                                        if ui
                                            .selectable_value(
                                                &mut self.selected,
                                                Some(cable.clone()),
                                                cable.label(),
                                            )
                                            .changed()
                                        {
                                            self.result = None;
                                            self.error = None;
                                        }
                                    }
                                });
                        } else if let Some(cable) = &self.selected {
                            label(ui, mono_text(cable.label(), 12., TEXT_2));
                        }
                    });
                    if ui
                        .add_enabled(
                            self.pending.is_none(),
                            crate::widgets::edit(
                                egui::TextEdit::singleline(&mut self.vlan)
                                    .hint_text("VLAN (optional)")
                                    .char_limit(5)
                                    .desired_width(134.),
                            ),
                        )
                        .changed()
                    {
                        self.result = None;
                        self.error = None;
                    }
                    if Button::new("Find switch port")
                        .enabled(
                            allowed
                                && self.selected.is_some()
                                && self.pending.is_none()
                                && watch.can_locate(),
                        )
                        .show(ui)
                        .clicked()
                    {
                        self.find(watch);
                    }
                });
            }
            if let Some(error) = &self.error {
                banner(ui, WARNING, error);
            } else if let Some(found) = &self.result {
                match found {
                    Err(Problem::Changed) => banner(
                        ui,
                        WARNING,
                        "The adapter, network or switch entry changed. Check the cable and try again.",
                    ),
                    Err(problem) => banner(ui, WARNING, problem.message_for(watch.profile)),
                    Ok(port) if remaining(port, Instant::now()).is_zero() || state.failures > 0 => {
                        description(ui, EXPIRED)
                    }
                    Ok(port) => {
                        learned(ui, port);
                        description(
                            ui,
                            "This is a one-time match. An uplink or team may carry the same address.",
                        );
                        if (state.all || state.ports.len() > 1)
                            && let Some(target) = ports::View::matching_port(&state.ports, port)
                            && Button::new("Show on map")
                                .size(Size::Small)
                                .show(ui)
                                .clicked()
                        {
                            ports.reveal(target, crate::network::vlan_id(&self.vlan));
                            close = true;
                        }
                    }
                }
            } else if self.pending.is_some() {
                description(ui, "Checking the selected address and VLAN membership…");
            } else if !self.loading.busy() {
                description(
                    ui,
                    "Only the selected MAC goes to this switch. Leave VLAN blank for the bridge table.",
                );
            }
        });
        close
    }
}

pub(super) fn learned(ui: &mut Ui, port: &Port) {
    ui.horizontal_wrapped(|ui| {
        label(ui, text(port.label(), 15., Weight::Semibold, TEXT));
        if !port.alias.is_empty() {
            description(ui, &port.alias);
        }
        description(
            ui,
            &format!(
                "ifIndex {}  ·  {}",
                port.index,
                crate::network::format_ago(port.at.elapsed())
            ),
        );
    });
    ports::details(ui, port);
}
