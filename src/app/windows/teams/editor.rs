use super::*;

pub(super) enum Result {
    Stay,
    Cancel,
    Apply,
}

pub(super) struct Editor {
    pub(super) change: Change,
    review: bool,
    acknowledged: bool,
    tag: String,
}

const MODES: &[(Mode, &str)] = &[
    (Mode::Independent, "Switch independent"),
    (Mode::Lacp, "LACP"),
    (Mode::Static, "Static"),
];
const ALGORITHMS: &[(Balance, &str)] = &[
    (Balance::Dynamic, "Dynamic"),
    (Balance::TransportPorts, "Transport ports"),
    (Balance::IPAddresses, "IP addresses"),
    (Balance::MacAddresses, "MAC addresses"),
    (Balance::HyperVPort, "Hyper-V port"),
];

fn selected<T: Copy + Eq>(value: T, choices: &[(T, &'static str)]) -> &'static str {
    choices
        .iter()
        .find(|choice| choice.0 == value)
        .map_or("Unknown", |c| c.1)
}

impl Editor {
    pub(super) fn new() -> Self {
        Self {
            change: Change::new("Team 1", Mode::Independent, Balance::Dynamic, Vec::new()),
            review: false,
            acknowledged: false,
            tag: String::new(),
        }
    }

    pub(super) fn edit(team: &Team) -> Option<Self> {
        let mode = match team.mode.to_ascii_lowercase().as_str() {
            "switchindependent" => Mode::Independent,
            "lacp" => Mode::Lacp,
            "static" => Mode::Static,
            _ => return None,
        };
        let balance = match team.balance.to_ascii_lowercase().as_str() {
            "dynamic" => Balance::Dynamic,
            "transportports" => Balance::TransportPorts,
            "ipaddresses" => Balance::IPAddresses,
            "macaddresses" => Balance::MacAddresses,
            "hypervport" => Balance::HyperVPort,
            _ => return None,
        };
        Some(Self {
            change: Change::edit(team, mode, balance),
            review: false,
            acknowledged: false,
            tag: String::new(),
        })
    }

    pub(super) fn vlan(team: &Team) -> Self {
        Self {
            review: false,
            ..Self::review(Change::on(team, Action::AddVlan { vlan: 0 }))
        }
    }

    pub(super) fn adapter(nic: &team::Ethernet) -> Self {
        Self {
            review: false,
            ..Self::review(Change::adapter(nic, Action::Tag { vlan: 0 }))
        }
    }

    pub(super) fn review(change: Change) -> Self {
        Self {
            change,
            review: true,
            acknowledged: false,
            tag: String::new(),
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, inv: &Inventory, allowed: bool) -> Result {
        let ch = &mut self.change;
        let mut result = Result::Stay;
        let editable = matches!(
            ch.action,
            Action::Create | Action::Edit | Action::AddVlan { .. } | Action::Tag { .. }
        );
        card(ui, |ui| {
            let heading = match ch.action {
                Action::Create => "New LBFO team",
                Action::Edit => "Edit LBFO team",
                Action::Remove => "Remove LBFO team",
                Action::Add => "Add an active adapter",
                Action::Activate { .. } => "Make adapter active",
                Action::Standby { .. } => "Make adapter standby",
                Action::Detach { .. } => "Detach adapter",
                Action::AddVlan { .. } => "Add tagged VLAN",
                Action::DetachVlan { .. } => "Remove tagged VLAN",
                Action::Tag { .. } => "Set adapter VLAN",
                Action::Untag => "Clear adapter VLAN",
            };
            ui.horizontal_wrapped(|ui| {
                label(ui, text(heading, 16., Weight::Semibold, TEXT));
                if self.review {
                    pill(ui, "Review", WARNING, false);
                }
            });
            ui.add_space(6.);
            if ch.action == Action::Create && !self.review {
                widgets::field(
                    ui,
                    "Team name",
                    &mut ch.name,
                    "Team 1",
                    ui.available_width().min(355.),
                );
                ui.add_space(8.);
                label(ui, text("Ethernet adapters", 13., Weight::Semibold, TEXT));
                let nics = inv.ethernet.as_deref().unwrap_or_default();
                if nics.is_empty() {
                    description(ui, "Attach physical Ethernet adapters, then click Refresh.");
                }
                for nic in nics {
                    ui.push_id(&nic.id, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let mut checked = ch.members.iter().any(|m| m.id == nic.id);
                            if ui
                                .add_enabled(
                                    !nic.claimed && !nic.id.is_empty(),
                                    crate::widgets::check(&mut checked, &nic.name),
                                )
                                .changed()
                            {
                                ch.members.retain(|m| m.id != nic.id);
                                if checked {
                                    ch.members.push(nic.clone());
                                }
                            }
                            link(ui, nic.up, nic.speed);
                            if nic.claimed {
                                pill(ui, "In use", TEXT_2, false);
                            }
                            if nic.primary {
                                pill(ui, "Internet route", WARNING, false);
                            }
                            description(ui, &nic.model);
                        });
                    });
                }
                if ch.members.len() == 1 {
                    description(ui, "A one-adapter team has no failover.");
                }
                if ch.members.iter().any(|m| m.up != Some(true)) {
                    description(
                        ui,
                        "Check link speeds before proceeding. A disconnected adapter cannot carry traffic.",
                    );
                }
            } else {
                label(ui, text(&ch.name, 15., Weight::Semibold, TEXT));
                let names = if matches!(ch.action, Action::Tag { .. } | Action::Untag) {
                    ch.members
                        .iter()
                        .map(|m| m.model.as_str())
                        .collect::<Vec<_>>()
                } else if let Some(old) = &ch.previous {
                    old.members
                        .iter()
                        .map(|m| m.name.as_str())
                        .collect::<Vec<_>>()
                } else {
                    ch.members.iter().map(|m| m.name.as_str()).collect()
                };
                description(ui, &names.join("  ·  "));
            }
            ui.add_space(8.);
            if self.review {
                review_operation(ui, ch);
                if ch.affects_route() || !inv.route_known {
                    description(
                        ui,
                        "This may interrupt the Internet route or an active remote session. Make the change from a local console.",
                    );
                }
                crate::widgets::checkbox(
                    ui,
                    &mut self.acknowledged,
                    "I have reviewed the affected adapters and can recover locally.",
                );
            } else if let Action::Tag { vlan } = &mut ch.action {
                let before = adapter_vlan(ch.members.first().and_then(|n| n.vlan));
                description(ui, &format!("Current setting  ·  {before}"));
                widgets::field(ui, "New VLAN ID", &mut self.tag, "1–4094", 138.);
                *vlan = crate::network::vlan_id(&self.tag).unwrap_or(0);
                description(
                    ui,
                    "This replaces the single VLAN setting on this Ethernet adapter. For multiple tagged interfaces, use Add VLAN on an LBFO team.",
                );
            } else if let Action::AddVlan { vlan } = &mut ch.action {
                widgets::field(ui, "VLAN ID", &mut self.tag, "1–4094", 130.);
                *vlan = crate::network::vlan_id(&self.tag).unwrap_or(0);
                description(
                    ui,
                    "Windows will create a separate interface on this team. The primary interface keeps its current configuration.",
                );
                if let Some(rows) = ch
                    .previous
                    .as_ref()
                    .and_then(|team| team.interfaces.as_ref())
                {
                    let mut tags = rows
                        .iter()
                        .filter_map(|n| (n.vlan > 0).then_some(n.vlan))
                        .collect::<Vec<_>>();
                    tags.sort_unstable();
                    if !tags.is_empty() {
                        let tags = tags
                            .iter()
                            .map(u16::to_string)
                            .collect::<Vec<_>>()
                            .join(", ");
                        description(ui, &format!("Already on this team  ·  {tags}"));
                    }
                }
            } else {
                label(ui, text("Teaming mode", 12., Weight::Medium, TEXT_2));
                widgets::segmented(ui, &mut ch.mode, MODES);
                description(
                    ui,
                    match ch.mode {
                        Mode::Independent => {
                            "No switch configuration required. Members may use different switches."
                        }
                        Mode::Lacp => {
                            "Use matching link speeds and configure an LACP group on the switch."
                        }
                        Mode::Static => {
                            "Configure a static link aggregation group on the switch first."
                        }
                    },
                );
                ui.add_space(6.);
                label(ui, text("Load balancing", 12., Weight::Medium, TEXT_2));
                egui::ComboBox::from_id_salt("lbfo-algorithm")
                    .icon(crate::widgets::dropdown_icon)
                    .width(205.)
                    .selected_text(selected(ch.balance, ALGORITHMS))
                    .show_ui(ui, |ui| {
                        for &(item, name) in ALGORITHMS {
                            ui.selectable_value(&mut ch.balance, item, name);
                        }
                    });
            }
            let validation = inv.validate(ch);
            ui.add_space(6.);
            if let Err(e) = validation {
                description(ui, e);
            }
            ui.horizontal_wrapped(|ui| {
                let ok = allowed && validation.is_ok();
                if self.review {
                    let submit = match ch.action {
                        Action::Remove => Button::danger("Remove team"),
                        Action::Detach { .. } => Button::danger("Detach adapter"),
                        Action::DetachVlan { .. } => Button::danger("Remove VLAN"),
                        Action::AddVlan { .. } => Button::primary("Add VLAN"),
                        Action::Tag { .. } => Button::primary("Set VLAN"),
                        Action::Untag => Button::danger("Clear VLAN"),
                        _ => Button::primary("Apply changes"),
                    };
                    if submit.enabled(ok && self.acknowledged).show(ui).clicked() {
                        self.acknowledged = false;
                        result = Result::Apply;
                    }
                    if editable && Button::new("Back").show(ui).clicked() {
                        self.review = false;
                        self.acknowledged = false;
                    }
                } else if Button::primary("Review changes")
                    .enabled(ok)
                    .show(ui)
                    .clicked()
                {
                    self.review = true;
                }
                if Button::ghost("Cancel").show(ui).clicked() {
                    result = Result::Cancel;
                }
            });
        });
        result
    }
}

pub(super) fn adapter_vlan(tag: Option<u16>) -> String {
    match tag {
        Some(0) => "No VLAN tag".into(),
        Some(id @ 1..=4094) => format!("VLAN {id}"),
        _ => "VLAN unavailable".into(),
    }
}

fn review_operation(ui: &mut Ui, change: &Change) {
    if matches!(change.action, Action::Create | Action::Add) {
        for nic in &change.members {
            if let Some(tag @ 1..=4094) = nic.vlan {
                banner(
                    ui,
                    WARNING,
                    &format!(
                        "{} already has VLAN {tag} set on its driver. This can filter team traffic. Check the adapter tag before joining the team.",
                        nic.name
                    ),
                );
            }
        }
    }
    let warning = match &change.action {
        Action::Remove => {
            if let Some(rows) = change
                .previous
                .as_ref()
                .and_then(|team| team.interfaces.as_deref())
            {
                for nic in rows {
                    let tag = if nic.vlan == 0 {
                        "Untagged".into()
                    } else {
                        format!("VLAN {}", nic.vlan)
                    };
                    description(ui, &format!("{}  ·  {tag}", nic.name));
                }
            }
            "Removing the team detaches all members and removes its interfaces, including tagged VLANs. You may lose IP addresses and routes."
        }
        Action::Create | Action::Edit => {
            description(
                ui,
                &format!(
                    "{}  ·  {}",
                    selected(change.mode, MODES),
                    selected(change.balance, ALGORITHMS)
                ),
            );
            "The selected adapters may lose connectivity while Windows applies this configuration. Existing addresses and routes may change."
        }
        Action::Tag { .. } | Action::Untag => {
            let old = adapter_vlan(change.members.first().and_then(|n| n.vlan));
            let next = if let Action::Tag { vlan } = change.action {
                adapter_vlan(Some(vlan))
            } else {
                adapter_vlan(Some(0))
            };
            label(
                ui,
                text(format!("{old}  →  {next}"), 15., Weight::Semibold, TEXT),
            );
            "Windows may restart this adapter. Confirm the switch port accepts the new setting. Driver support varies and a mismatch can disconnect this PC."
        }
        Action::Add => {
            if let Some(nic) = change.members.first() {
                ui.horizontal_wrapped(|ui| {
                    label(ui, text(&nic.name, 15., Weight::Semibold, TEXT));
                    link(ui, nic.up, nic.speed);
                    description(ui, &nic.model);
                });
            }
            "The adapter will join this team and may lose its current IP configuration. Check that the switch port matches the team's aggregation mode and VLANs."
        }
        Action::Activate { id } | Action::Standby { id } | Action::Detach { id } => {
            if let Some(m) = change
                .previous
                .iter()
                .flat_map(|team| &team.members)
                .find(|m| &m.id == id)
            {
                let next = match change.action {
                    Action::Activate { .. } => "Active",
                    Action::Standby { .. } => "Standby",
                    _ => "Detached",
                };
                label(
                    ui,
                    text(
                        format!("{}  ·  {} → {next}", m.name, m.role),
                        15.,
                        Weight::Semibold,
                        TEXT,
                    ),
                );
            }
            if matches!(change.action, Action::Activate { .. }) {
                "Traffic may move to this adapter. Check the switch port and VLANs before activating it."
            } else if let Some(team) = &change.previous {
                let remaining = team
                    .active_members()
                    .filter(|m| !m.id.eq_ignore_ascii_case(id))
                    .map(|m| m.name.as_str())
                    .collect::<Vec<_>>();
                let vlans = match team.interfaces.as_deref() {
                    None | Some([]) => "unknown".into(),
                    Some(rows) => {
                        let tags = rows
                            .iter()
                            .filter(|nic| nic.vlan > 0)
                            .map(|nic| format!("{} ({})", nic.vlan, nic.name))
                            .collect::<Vec<_>>();
                        if tags.is_empty() {
                            "none".into()
                        } else {
                            tags.join(", ")
                        }
                    }
                };
                description(ui, &format!("Dependent VLANs  ·  {vlans}"));
                if remaining.is_empty() {
                    "No other active link is confirmed. You could lose remote access."
                } else {
                    description(
                        ui,
                        &format!("Remaining active links  ·  {}", remaining.join(", ")),
                    );
                    "Traffic may be interrupted. Verify that the remaining switch ports carry the required VLANs."
                }
            } else {
                "Refresh to check the remaining links and VLANs."
            }
        }
        Action::AddVlan { vlan } => {
            label(
                ui,
                text(
                    format!("VLAN {vlan}  ·  Tagged"),
                    15.,
                    Weight::Semibold,
                    TEXT,
                ),
            );
            "Check that the switch carries this tag on the team's trunk ports. Waypoint only changes the local computer."
        }
        Action::DetachVlan { vlan } => {
            if let Some(n) = change
                .previous
                .iter()
                .flat_map(|t| t.interfaces.iter().flatten())
                .find(|n| n.vlan == *vlan)
            {
                label(
                    ui,
                    text(
                        format!("{}  ·  VLAN {vlan}", n.name),
                        15.,
                        Weight::Semibold,
                        TEXT,
                    ),
                );
            }
            "This removes the selected Windows interface and may discard its IP settings and routes. The switch configuration is unchanged."
        }
    };
    ui.add_space(6.);
    banner(ui, WARNING, warning);
}
