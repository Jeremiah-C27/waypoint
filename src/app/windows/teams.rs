mod editor;
mod setup;
use super::*;
use crate::network::windows_teaming::{
    self as team, Access, Action, Balance, Change, Inventory, Kind, Mode, Provider, Team,
};
use crate::teaming::speed;
use editor::Editor;

#[derive(Default)]
pub(in crate::app) struct Teams {
    seen: Option<Inventory>,
    checked: Option<Instant>,
    job: Job<Result<Inventory, String>>,
    writing: bool,
    fault: Option<String>,
    editor: Option<Editor>,
    setup: setup::Setup,
}

impl Teams {
    pub(in crate::app) fn summary(&self) -> Option<(String, Color32)> {
        let data = self.seen.as_ref()?;
        if data.teams.is_empty() || self.fault.is_some() {
            return None;
        }
        let color = if data.teams.iter().all(|t| t.status == "Up") {
            SUCCESS
        } else {
            TEXT_2
        };
        Some((data.teams.len().to_string(), color))
    }

    pub(in crate::app) fn refresh(&mut self) {
        if !self.setup.busy() {
            self.job.start(team::inventory);
        }
    }

    pub(in crate::app) fn refresh_button(&mut self, ui: &mut Ui) {
        if Button::new("Refresh")
            .size(Size::Small)
            .icon(Icon::Refresh)
            .busy(self.job.busy())
            .enabled(!self.setup.busy())
            .show(ui)
            .clicked()
        {
            self.refresh();
        }
    }

    pub(in crate::app) fn new_team(&mut self) {
        if !self.writing && !self.setup.busy() && self.editor.is_none() {
            self.editor = Some(Editor::new());
        }
    }

    pub(in crate::app) fn tick(&mut self, ctx: &Context, m: &Monitor, visible: bool) {
        if self.setup.poll(ctx, m) {
            self.refresh();
        }
        if let Some(update) = self.job.poll() {
            self.checked = Some(Instant::now());
            match update {
                Ok(data) => {
                    self.seen = Some(data);
                    self.fault = None;
                    if self.writing {
                        m.info("Windows confirmed the network change.", Tone::Success);
                        self.editor = None;
                    }
                }
                Err(message) => {
                    if self.writing {
                        m.info(
                            "Windows did not confirm the change. Refresh to check the current state.",
                            Tone::Error,
                        );
                    }
                    self.fault = Some(message);
                    self.seen = None;
                }
            }
            self.writing = false;
        }
        if visible
            && (self.editor.is_none() || self.seen.is_none())
            && self
                .checked
                .is_none_or(|t| t.elapsed() > Duration::from_secs(12))
        {
            self.refresh();
        }
        if self.job.busy() {
            ctx.request_repaint_after(Duration::from_millis(180));
        } else if visible {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    pub(in crate::app) fn show(&mut self, ui: &mut Ui, m: &Arc<Monitor>, allowed: bool) {
        let mut new_team = false;
        ui.horizontal_wrapped(|ui| {
            if self.editor.is_none() {
                new_team = Button::primary("New team")
                    .icon(Icon::Plus)
                    .enabled(self.seen.is_some() && !self.setup.busy() && !self.writing)
                    .show(ui)
                    .clicked();
            }
            if Button::new("Network Connections")
                .size(Size::Small)
                .icon(Icon::External)
                .show(ui)
                .clicked()
                && !system::open_adapters()
            {
                m.info("Could not open Network Connections.", Tone::Error);
            }
        });
        if new_team {
            self.new_team();
        }
        if let Some(message) = &self.fault {
            ui.add_space(8.);
            banner(ui, WARNING, message);
        }
        let Some(inv) = &self.seen else {
            if self.job.busy() {
                description(
                    ui,
                    "Reading LBFO, virtual switch teams and physical Ethernet adapters…",
                );
            }
            return;
        };
        ui.horizontal_wrapped(|ui| {
            description(ui, &inv.os);
            if inv.admin {
                pill(ui, "Administrator", ACCENT_TEXT, false);
            } else {
                pill(ui, "Read only", TEXT_2, false);
            }
            if let Some(t) = self.checked {
                description(
                    ui,
                    &format!("Updated {}", crate::network::format_ago(t.elapsed())),
                );
            }
        });
        ui.add_space(10.);
        let editable = allowed && !self.writing && !self.job.busy() && !self.setup.busy();
        if let Some(editor) = &mut self.editor {
            if self.writing {
                description(ui, "Waiting for Windows to confirm the change…");
                return;
            }
            match editor.show(ui, inv, editable) {
                editor::Result::Cancel => self.editor = None,
                editor::Result::Apply if editable => {
                    if let Err(e) = inv.validate(&editor.change) {
                        m.info(e, Tone::Error);
                        return;
                    }
                    let Some(change) = m.begin_change(true) else {
                        return;
                    };
                    let request = editor.change.clone();
                    self.writing = self.job.start(move || {
                        let _permit = change;
                        team::execute(Some(&request))
                    });
                }
                _ => {}
            }
            return;
        }

        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                label(ui, text("Windows LBFO", 15., Weight::Semibold, TEXT));
                let (caption, color) = match inv.provider {
                    Provider::Registered => ("Provider detected", SUCCESS),
                    Provider::Missing => ("Driver missing", WARNING),
                    Provider::Partial => ("Check installation", WARNING),
                    Provider::Unknown => ("Provider unknown", TEXT_2),
                };
                pill(ui, caption, color, true);
                if !inv.service.is_empty() {
                    description(ui, &inv.service);
                }
            });
            ui.add_space(4.);
            ui.horizontal_wrapped(|ui| {
                if !inv.driver.is_empty() {
                    label(ui, mono_text(&inv.driver, 12., TEXT_2));
                }
                if let Some(n) = inv.bindings {
                    description(ui, &format!("{n} adapter bindings"));
                }
                if inv.create {
                    description(ui, "Creation command present");
                }
            });
            if !inv.admin {
                description(
                    ui,
                    "Run Waypoint as administrator to apply team changes. Driver setup prompts separately.",
                );
            }
            self.setup.show(ui, m, inv, editable);
            ui.add_space(6.);
            widgets::divider(ui);
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                for (title, kind, access) in [
                    ("LBFO", Kind::Lbfo, inv.lbfo),
                    ("Hyper-V SET", Kind::Set, inv.hyperv),
                    ("Switch teams", Kind::Switch, inv.switch),
                ] {
                    let (caption, color) = match access {
                        Access::Ready => (
                            inv.teams
                                .iter()
                                .filter(|t| t.kind == kind)
                                .count()
                                .to_string(),
                            TEXT,
                        ),
                        Access::Denied => ("Access denied".to_owned(), WARNING),
                        Access::Missing => ("Unavailable".to_owned(), TEXT_2),
                        Access::Error => ("Read failed".to_owned(), WARNING),
                    };
                    label(ui, text(title, 12., Weight::Medium, TEXT_2));
                    pill(ui, &caption, color, false);
                    ui.add_space(6.);
                }
            });
        });
        ui.add_space(10.);
        for team in &inv.teams {
            ui.push_id((team.name.as_str(), team.kind as u8), |ui| {
                card(ui, |ui| {
                    if let Some(edit) = team_card(ui, team, inv, editable) {
                        self.editor = Some(edit);
                    }
                });
            });
            ui.add_space(10.);
        }
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                label(ui, text("Physical Ethernet", 15., Weight::Semibold, TEXT));
                if let Some(items) = &inv.ethernet {
                    pill(ui, &items.len().to_string(), TEXT_2, false);
                }
            });
            ui.add_space(5.);
            match inv.ethernet.as_deref() {
                None => description(
                    ui,
                    "Windows could not read physical adapters. Check NetAdapter permissions.",
                ),
                Some([]) => description(
                    ui,
                    "No physical Ethernet adapters are present. Attach Ethernet adapters and refresh. Wi-Fi and virtual adapters are excluded.",
                ),
                Some(items) => {
                    for nic in items {
                        ui.horizontal_wrapped(|ui| {
                            label(ui, text(&nic.name, 14., Weight::Medium, TEXT));
                            link(ui, nic.up, nic.speed);
                            if nic.primary {
                                pill(ui, "Internet route", ACCENT_TEXT, false);
                            }
                            if nic.claimed {
                                pill(ui, "In use", TEXT_2, false);
                            } else {
                                description(ui, &editor::adapter_vlan(nic.vlan));
                                if inv.set_vlan && nic.vlan.is_some() && !nic.id.is_empty() {
                                    if Button::new("Set VLAN")
                                        .size(Size::Small)
                                        .enabled(editable)
                                        .show(ui)
                                        .clicked()
                                    {
                                        self.editor = Some(Editor::adapter(nic));
                                    }
                                    if nic.vlan.is_some_and(|id| id > 0)
                                        && Button::ghost("Clear VLAN")
                                            .size(Size::Small)
                                            .enabled(editable)
                                            .show(ui)
                                            .clicked()
                                    {
                                        self.editor = Some(Editor::review(Change::adapter(
                                            nic,
                                            Action::Untag,
                                        )));
                                    }
                                }
                            }
                            description(ui, &nic.model);
                        });
                    }
                }
            }
        });
    }
}

fn link(ui: &mut Ui, up: Option<bool>, rate: Option<u32>) {
    let (name, color) = match up {
        Some(true) => ("Up", SUCCESS),
        Some(false) => ("Down", TEXT_2),
        None => ("Unknown", WARNING),
    };
    pill(ui, name, color, true);
    if up == Some(true)
        && let Some(mbps) = rate
    {
        description(ui, &speed(mbps));
    }
}

fn team_card(ui: &mut Ui, t: &Team, inv: &Inventory, allowed: bool) -> Option<Editor> {
    let mut edit = None;
    ui.horizontal_wrapped(|ui| {
        label(ui, text(&t.name, 16., Weight::Semibold, TEXT));
        pill(
            ui,
            match t.kind {
                Kind::Lbfo => "LBFO",
                Kind::Set => "Hyper-V SET",
                Kind::Switch => "Switch team",
            },
            ACCENT_TEXT,
            false,
        );
        if !t.status.is_empty() {
            pill(
                ui,
                &t.status,
                if t.status == "Up" { SUCCESS } else { WARNING },
                true,
            );
        }
        if let Some(rate) = t.active_speed() {
            description(ui, &format!("{} across active links", speed(rate)));
        }
        if t.primary {
            pill(ui, "Internet route", ACCENT_TEXT, true);
        }
    });
    ui.horizontal_wrapped(|ui| {
        for value in [&t.mode, &t.balance] {
            if !value.is_empty() {
                description(ui, value);
            }
        }
        if t.kind == Kind::Lbfo {
            let candidate = Editor::edit(t);
            let response = Button::new("Edit")
                .size(Size::Small)
                .enabled(allowed && inv.edit && candidate.is_some())
                .show(ui);
            if candidate.is_none() {
                response.on_hover_text(
                    "Windows returned an unrecognized teaming mode or balancing algorithm.",
                );
            } else if response.clicked() {
                edit = candidate;
            }
            if Button::ghost("Remove team")
                .size(Size::Small)
                .enabled(allowed && inv.remove)
                .show(ui)
                .clicked()
            {
                edit = Some(Editor::review(Change::remove(t)));
            }
        }
    });
    ui.add_space(4.);
    for member in &t.members {
        ui.horizontal_wrapped(|ui| {
            label(ui, text(&member.name, 13., Weight::Medium, TEXT));
            link(ui, member.up, member.speed);
            if !member.role.is_empty() && member.role != member.status {
                description(ui, &member.role);
            }
            if !member.status.is_empty() {
                description(ui, &member.status);
            }
            if t.kind == Kind::Lbfo && !member.id.is_empty() {
                let id = member.id.clone();
                if inv.set_role && matches!(member.role.as_str(), "Active" | "Standby") {
                    let (label, action) = if member.role == "Standby" {
                        ("Make active", Action::Activate { id: id.clone() })
                    } else {
                        ("Make standby", Action::Standby { id: id.clone() })
                    };
                    if let Some(next) = review_button(ui, inv, allowed, t, label, action) {
                        edit = Some(next);
                    }
                }
                if inv.detach_member
                    && let Some(next) =
                        review_button(ui, inv, allowed, t, "Detach", Action::Detach { id })
                {
                    edit = Some(next);
                }
            }
        });
    }
    if t.members.is_empty() {
        description(ui, "The provider did not return a member list.");
    }
    if t.kind == Kind::Lbfo {
        if t.members.len() > 1 {
            let mut live = t.active_members();
            match (live.next(), live.next()) {
                (None, _) => banner(
                    ui,
                    WARNING,
                    "No active link is confirmed. Restore a link before detaching an adapter or moving one to standby.",
                ),
                (Some(only), None) => banner(
                    ui,
                    WARNING,
                    &format!(
                        "{} is the only confirmed active link. Detaching it or moving it to standby could disconnect this team and its VLANs.",
                        only.name
                    ),
                ),
                _ => {}
            }
        }
        if inv.add_member {
            ui.add_space(4.);
            let available = inv
                .ethernet
                .iter()
                .flatten()
                .filter(|n| !n.claimed && !n.id.is_empty());
            ui.add_enabled_ui(allowed && available.clone().next().is_some(), |ui| {
                egui::ComboBox::from_id_salt("add-member")
                    .icon(crate::widgets::dropdown_icon)
                    .selected_text("Add adapter…")
                    .width(180.)
                    .show_ui(ui, |ui| {
                        for nic in available {
                            let link = match (nic.up, nic.speed) {
                                (Some(true), Some(mbps)) => speed(mbps),
                                (Some(true), None) => "Up".to_owned(),
                                (Some(false), _) => "Down".to_owned(),
                                _ => "Unknown".to_owned(),
                            };
                            let route = if nic.primary {
                                "  ·  Internet route"
                            } else {
                                ""
                            };
                            if ui
                                .selectable_label(false, format!("{}  ·  {link}{route}", nic.name))
                                .clicked()
                            {
                                edit = Some(Editor::review(Change::add(t, nic)));
                            }
                        }
                    });
            });
        }
        ui.add_space(8.);
        widgets::divider(ui);
        ui.add_space(6.);
        let rows = t.interfaces.as_deref().unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            label(ui, text("Team interfaces", 14., Weight::Semibold, TEXT));
            if inv.add_vlan
                && Button::new("Add VLAN")
                    .icon(Icon::Plus)
                    .size(Size::Small)
                    .enabled(allowed && !rows.is_empty())
                    .show(ui)
                    .clicked()
            {
                edit = Some(Editor::vlan(t));
            }
        });
        if rows.is_empty() {
            description(
                ui,
                "Windows did not return team interfaces. Refresh to check VLANs.",
            );
        }
        for nic in rows {
            ui.horizontal_wrapped(|ui| {
                if nic.vlan == 0 {
                    pill(ui, "Untagged", TEXT_2, false);
                } else {
                    pill(ui, &format!("VLAN {}", nic.vlan), ACCENT_TEXT, false);
                }
                label(ui, text(&nic.name, 13., Weight::Medium, TEXT));
                if nic.route {
                    pill(ui, "Internet route", WARNING, false);
                }
                if nic.protected {
                    description(ui, "Protected");
                } else if inv.detach_vlan
                    && let Some(next) = review_button(
                        ui,
                        inv,
                        allowed,
                        t,
                        "Remove VLAN",
                        Action::DetachVlan { vlan: nic.vlan },
                    )
                {
                    edit = Some(next);
                }
            });
        }
    }
    edit
}

fn review_button(
    ui: &mut Ui,
    inv: &Inventory,
    allowed: bool,
    team: &Team,
    title: &str,
    action: Action,
) -> Option<Editor> {
    let change = Change::on(team, action);
    let valid = inv.validate(&change);
    let response = Button::ghost(title)
        .size(Size::Small)
        .enabled(allowed && valid.is_ok())
        .show(ui);
    if let Err(reason) = valid {
        response.on_disabled_hover_text(reason);
        None
    } else {
        response.clicked().then(|| Editor::review(change))
    }
}
