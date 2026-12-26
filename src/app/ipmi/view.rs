use super::*;

impl Panel {
    pub(in crate::app) fn refresh_button(&mut self, ui: &mut Ui, m: &Arc<Monitor>) {
        if self.session.is_some()
            && Button::new("Refresh")
                .icon(Icon::Refresh)
                .size(Size::Small)
                .enabled(!self.job.busy() && !self.overlay())
                .show(ui)
                .clicked()
        {
            self.refresh(m)
        }
    }
    pub(in crate::app) fn show(
        &mut self,
        ui: &mut Ui,
        m: &Arc<Monitor>,
        allowed: bool,
        profiles_ready: bool,
    ) {
        if let Some(warning) = &self.uncertain {
            banner(ui, WARNING, warning);
            if Button::new("Acknowledge")
                .size(Size::Small)
                .show(ui)
                .clicked()
            {
                self.uncertain = None;
            }
        }
        if let Some(e) = &self.storage_error {
            banner(ui, WARNING, e)
        }
        if let Some((msg, color)) = &self.message {
            if *color == WARNING {
                banner(ui, *color, msg)
            } else {
                description(ui, msg)
            }
        }
        if self.session.is_none() {
            if self.job.busy() {
                self.progress(ui);
                return;
            }
            if self.form_view(ui, allowed, profiles_ready, ipmi::helper().is_some()) {
                self.connect(m);
            }
            return;
        }
        self.connected(ui, m, allowed)
    }

    fn progress(&mut self, ui: &mut Ui) {
        let Some(task) = self.task else { return };
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            description(ui, task.label());
            if matches!(task, Task::Connect(_) | Task::Read)
                && Button::new("Cancel").size(Size::Small).show(ui).clicked()
            {
                self.cancelled.store(true, Ordering::Release);
                self.auto = false;
                self.note("Request cancelled.");
            }
        });
    }

    fn form_view(
        &mut self,
        ui: &mut Ui,
        allowed: bool,
        profiles_ready: bool,
        available: bool,
    ) -> bool {
        if !available {
            banner(ui, WARNING, Problem::Missing.message())
        }
        if !self.servers.is_empty() {
            let mut selected = None;
            egui::ComboBox::from_id_salt("ipmi-profiles")
                .icon(crate::widgets::dropdown_icon)
                .width(ui.available_width().min(640.))
                .selected_text(
                    self.saved()
                        .map(Profile::label)
                        .unwrap_or_else(|| "Choose a saved server…".to_owned()),
                )
                .show_ui(ui, |ui| {
                    for p in &self.servers {
                        if ui.selectable_label(false, p.label()).clicked() {
                            selected = Some(p.clone())
                        }
                    }
                });
            if let Some(p) = selected {
                self.select(&p)
            }
        }
        // Even a manually entered address may have a saved controller ID.
        let can_connect = allowed && available && (profiles_ready || self.form.shortcut.is_some());
        let mut submit = false;
        card(ui, |ui| {
            let f = &mut self.form;
            let full = ui.available_width();
            let half = ((full - 16.) / 2.).max(140.);
            let mut changed = false;
            if let Some(link) = &f.shortcut {
                ui.add(egui::Label::new(text(link.label(), 14., Weight::Semibold, TEXT)).wrap());
                description(ui, "Keep this temporary shortcut open during the session.");
            } else {
                ui.horizontal_wrapped(|ui| {
                    let host = widgets::field(
                        ui,
                        "Management address",
                        &mut f.host,
                        "BMC hostname or IP",
                        (full - 110.).max(150.),
                    );
                    if self.focus {
                        host.request_focus();
                        self.focus = false;
                    }
                    changed |= host.changed();
                    changed |= widgets::field(ui, "UDP port", &mut f.port, "623", 85.).changed();
                });
            }
            ui.horizontal_wrapped(|ui| {
                let user = widgets::field(ui, "Username", &mut f.user, "IPMI user", half);
                if self.focus {
                    user.request_focus();
                    self.focus = false;
                }
                changed |= user.changed();
                if changed && !f.password.is_empty() {
                    f.clear_secret();
                }
                if widgets::password(ui, "Password", &mut f.password, "IPMI password", half) {
                    f.loaded = false
                }
            });
            ui.add_space(3.);
            ui.horizontal_wrapped(|ui| {
                if f.shortcut.is_none() {
                    widgets::field(
                        ui,
                        "Server name (optional)",
                        &mut f.name,
                        "e.g. Storage 02",
                        half,
                    );
                }
                ui.vertical(|ui| {
                    label(ui, text("Encrypted IPMI 2.0", 12., Weight::Medium, TEXT_2));
                    changed |=
                        widgets::segmented(ui, &mut f.cipher, &[(17, "Suite 17"), (3, "Suite 3")]);
                });
            });
            if changed {
                if f.loaded {
                    f.clear_secret()
                }
                self.message = None;
            }
            if f.cipher == 3 {
                description(
                    ui,
                    "Compatibility mode uses SHA-1 and AES-128. Use suite 17 with SHA-256 when supported.",
                )
            }
            ui.add_space(5.);
            if profiles_ready && self.storage_error.is_none() && f.shortcut.is_none() {
                ui.horizontal_wrapped(|ui| {
                    widgets::toggle(ui, &mut f.save, "Save server");
                    label(ui, text("Save this server", 13., Weight::Medium, TEXT_2));
                    if f.save {
                        ui.add_space(9.);
                        widgets::toggle(ui, &mut f.remember, "Remember IPMI password");
                        label(
                            ui,
                            text(
                                "Store password in system keyring",
                                13.,
                                Weight::Medium,
                                TEXT_2,
                            ),
                        );
                    } else {
                        f.remember = false;
                    }
                });
            }
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                submit = Button::primary("Connect")
                    .shortcut("Ctrl ↵")
                    .enabled(can_connect)
                    .show(ui)
                    .clicked();
                if let Some(p) = self.saved().cloned() {
                    if Button::new("Load password").show(ui).clicked() {
                        self.start(Task::Load, {
                            let p = p.clone();
                            move || Update::Load(ipmi::load_password(&p))
                        });
                    }
                    if Button::ghost("Forget password").show(ui).clicked() {
                        self.dialog = Some(Dialog::Remove(p.clone(), false));
                    }
                    if Button::ghost("Remove server").show(ui).clicked() {
                        self.dialog = Some(Dialog::Remove(p, true));
                    }
                }
                if Button::ghost("Clear").show(ui).clicked() {
                    self.form = Form::default();
                    self.message = None;
                    self.focus = true;
                }
            });
        });
        description(
            ui,
            "Connect reads status. Power changes require operator access and confirmation. Server details save only after connection.",
        );
        can_connect
            && !self.overlay()
            && (submit || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)))
    }

    fn connected(&mut self, ui: &mut Ui, m: &Arc<Monitor>, allowed: bool) {
        let Some(s) = &self.session else { return };
        let busy = self.job.busy();
        let mut disconnect = false;
        ui.horizontal_wrapped(|ui| {
            let title = s
                .shortcut
                .as_ref()
                .map_or_else(|| s.target.name.clone(), Shortcut::label);
            ui.add(egui::Label::new(text(title, 20., Weight::Semibold, TEXT)).wrap());
            let (state, color) = if s.stale {
                ("Last known", WARNING)
            } else if s.summary.on {
                ("Power on", SUCCESS)
            } else {
                ("Power off", TEXT_2)
            };
            pill(ui, state, color, true);
            label(
                ui,
                text(
                    format!("Checked {}", format_ago(s.checked.elapsed())),
                    12.,
                    Weight::Regular,
                    TEXT_3,
                ),
            );
            disconnect = Button::new("Disconnect")
                .size(Size::Small)
                .enabled(!matches!(self.task, Some(Task::Control(_) | Task::Save)))
                .show(ui)
                .clicked();
        });
        let profile = &s.target;
        let resolved = if s.shortcut.is_some() || profile.host.parse::<IpAddr>().is_ok() {
            String::new()
        } else {
            format!(" · {}", s.address)
        };
        description(
            ui,
            &format!(
                "{}{resolved} · IPMI 2.0 · Suite {}",
                profile.endpoint(),
                profile.cipher
            ),
        );
        if disconnect {
            self.disconnect();
            return;
        }
        ui.add_space(6.);
        let mut tab = self.tab;
        ui.add_enabled_ui(!busy && allowed && !self.overlay(), |ui| {
            widgets::segmented(
                ui,
                &mut tab,
                &[
                    (Tab::Overview, "Overview"),
                    (Tab::Sensors, "Sensors"),
                    (Tab::Events, "Event log"),
                    (Tab::Inventory, "Inventory"),
                ],
            );
            if ui.input(|i| !i.modifiers.command) && ui.is_enabled() {
                for (key, t) in [
                    (Key::Num1, Tab::Overview),
                    (Key::Num2, Tab::Sensors),
                    (Key::Num3, Tab::Events),
                    (Key::Num4, Tab::Inventory),
                ] {
                    if ui.input_mut(|i| i.consume_key(Modifiers::ALT, key)) {
                        tab = t;
                    }
                }
            }
        });
        if tab != self.tab {
            self.tab = tab;
            self.detail = None;
            self.search.clear();
            self.refresh(m);
        }
        if self.job.busy() {
            self.progress(ui)
        }
        if matches!(self.tab, Tab::Overview | Tab::Sensors) {
            ui.horizontal_wrapped(|ui| {
                widgets::toggle(ui, &mut self.auto, "Refresh every 30 seconds");
                label(
                    ui,
                    text(
                        "Refresh every 30s while viewing",
                        12.,
                        Weight::Regular,
                        TEXT_2,
                    ),
                );
            });
        }
        if self.tab == Tab::Overview {
            self.overview(ui, allowed && !self.job.busy());
        } else if let Some((data, when)) = &self.detail {
            if data.partial {
                banner(
                    ui,
                    WARNING,
                    "The controller returned an incomplete list. Refresh to try again.",
                )
            }
            label(
                ui,
                text(
                    format!("Read {}", format_ago(when.elapsed())),
                    12.,
                    Weight::Regular,
                    TEXT_3,
                ),
            );
            match self.tab {
                Tab::Sensors => sensors(ui, data, &mut self.search, &mut self.attention_only),
                Tab::Events => events(ui, data, &mut self.search),
                Tab::Inventory => fields(ui, &data.inventory),
                Tab::Overview => {}
            }
        } else if !self.job.busy() {
            description(ui, "No current reading. Choose Refresh to try again.")
        }
    }

    fn overview(&mut self, ui: &mut Ui, allowed: bool) {
        let Some(s) = &self.session else { return };
        let controls_enabled = allowed && self.controls_enabled();
        let info = &s.summary;
        if s.stale {
            banner(
                ui,
                WARNING,
                "The last chassis reading is out of date. Refresh before using power controls.",
            )
        } else if info.faults.is_empty() {
            ui.horizontal_wrapped(|ui| {
                pill(ui, "No chassis faults reported", SUCCESS, true);
                description(ui, "Check Sensors for individual readings.");
            });
        } else {
            banner(
                ui,
                WARNING,
                &format!("Controller reports {}", info.faults.join(", ")),
            )
        }
        if s.partial {
            description(ui, "Some controller details were unavailable.")
        }
        card(ui, |ui| {
            label(ui, text("Chassis controls", 14., Weight::Semibold, TEXT));
            if info.id.is_empty() {
                description(
                    ui,
                    "The controller did not return a stable ID. Power and identify controls are unavailable.",
                );
                return;
            }
            ui.horizontal_wrapped(|ui| {
                for action in [
                    Action::Identify,
                    Action::On,
                    Action::Soft,
                    Action::Reset,
                    Action::Cycle,
                    Action::Off,
                ] {
                    if !action.allowed(info) {
                        continue;
                    }
                    let b = if action.disruptive() {
                        Button::danger(action.title())
                    } else {
                        Button::new(action.title())
                    };
                    if b.enabled(controls_enabled)
                        .tooltip(action.detail())
                        .show(ui)
                        .clicked()
                    {
                        self.dialog = Some(Dialog::Control(s.confirmation(action), String::new()));
                    }
                }
            });
        });
        card(ui, |ui| {
            label(
                ui,
                text("Management controller", 14., Weight::Semibold, TEXT),
            );
            for f in &info.fields {
                widgets::kv_row(ui, &f.name, &f.value, false);
            }
            if !info.id.is_empty() {
                label(ui, text("Controller ID", 12., Weight::Medium, TEXT_3));
                ui.add(egui::Label::new(mono_text(&info.id, 12., TEXT_2)).wrap());
            }
        });
        description(
            ui,
            "Alt+1–4 switches views. Ctrl+R refreshes. The session closes after 15 minutes of inactivity.",
        );
    }

    pub(in crate::app) fn modal(&mut self, ctx: &Context, m: &Arc<Monitor>, allowed: bool) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let modal = egui::Modal::new(Id::new("ipmi-confirm"))
            .backdrop_color(Color32::from_black_alpha(150))
            .frame(
                Frame::new()
                    .fill(ELEVATED)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(22.)
                    .corner_radius(R_XL),
            )
            .show(ctx, |ui| self.confirmation(ui, &mut dialog, allowed));
        let (cancel, confirm) = modal.inner;
        if cancel || modal.should_close() {
            return;
        }
        if !confirm {
            self.dialog = Some(dialog);
            return;
        }
        self.message = None;
        match dialog {
            Dialog::Control(c, _) => self.request(m, Operation::Control(c.action)),
            Dialog::Remove(p, all) => {
                self.start(Task::Remove, move || {
                    let result = ipmi::forget_password(&p);
                    Update::Remove(p, all, result)
                });
            }
        }
    }
    fn confirmation(&self, ui: &mut Ui, dialog: &mut Dialog, allowed: bool) -> (bool, bool) {
        ui.set_width(410.);
        let (title, target, body, danger) = match &*dialog {
            Dialog::Control(c, _) => {
                let Some(s) = &self.session else {
                    return (true, false);
                };
                (
                    c.action.title(),
                    s.label(),
                    c.action.detail(),
                    c.action.disruptive(),
                )
            }
            Dialog::Remove(p, true) => (
                "Remove server",
                p.label(),
                "Remove this server and its stored password from this computer.",
                true,
            ),
            Dialog::Remove(p, false) => (
                "Forget password",
                p.label(),
                "Delete the password in the system keyring. The saved server stays in Waypoint.",
                true,
            ),
        };
        label(ui, text(format!("{title}?"), 18., Weight::Semibold, TEXT));
        ui.add_space(6.);
        ui.add(egui::Label::new(text(target, 14., Weight::Medium, TEXT)).wrap());
        if matches!(dialog, Dialog::Control(..))
            && let Some(s) = &self.session
        {
            let power = if s.summary.on { "on" } else { "off" };
            let address = s
                .shortcut
                .as_ref()
                .map_or(s.address, |link| link.remote.ip());
            description(ui, &format!("{address} · Last power state {power}"));
        }
        ui.add_space(6.);
        description(ui, body);
        let mut enabled = !self.job.busy();
        if let Dialog::Control(c, typed) = dialog
            && let Some(s) = &self.session
        {
            if c.action.disruptive() {
                ui.add_space(9.);
                widgets::field(
                    ui,
                    if s.shortcut.is_some() {
                        "Type the remote IP address to confirm"
                    } else {
                        "Type the management address to confirm"
                    },
                    typed,
                    &s.target.host,
                    390.,
                );
            }
            if c.expired() {
                description(
                    ui,
                    "Confirmation expired. Cancel and review the server again.",
                )
            }
            enabled &=
                allowed && self.controls_enabled() && c.matches(&s.target, &s.summary, typed);
        }
        ui.add_space(14.);
        ui.horizontal(|ui| {
            let cancel = Button::new("Cancel").shortcut("Esc").show(ui).clicked();
            let button = if danger {
                Button::danger(title)
            } else {
                Button::primary(title)
            };
            let confirm = button.enabled(enabled).show(ui).clicked() && enabled;
            (cancel, confirm)
        })
        .inner
    }
}

fn fields(ui: &mut Ui, rows: &[ipmi::Field]) {
    card(ui, |ui| {
        label(
            ui,
            text("Built-in hardware inventory", 14., Weight::Semibold, TEXT),
        );
        for f in rows {
            ui.add(egui::Label::new(text(&f.name, 12., Weight::Medium, TEXT_3)).wrap());
            ui.add(egui::Label::new(text(&f.value, 14., Weight::Medium, TEXT)).wrap());
        }
    });
}

fn sensors(ui: &mut Ui, data: &Reply, search: &mut String, attention: &mut bool) {
    let n = data.sensors.iter().filter(|s| s.attention()).count();
    if data.sensors.is_empty() {
        description(ui, "No sensors were returned by the controller.");
        return;
    }
    ui.horizontal_wrapped(|ui| {
        widgets::field(ui, "Filter sensors", search, "Name or type", 205.);
        widgets::toggle(ui, attention, "Only alerts");
        label(
            ui,
            text(format!("Only alerts ({n})"), 12., Weight::Medium, TEXT_2),
        );
    });
    let q = search.trim().to_lowercase();
    let mut count = 0;
    card(ui, |ui| {
        for s in &data.sensors {
            if (*attention && !s.attention())
                || !format!("{} {}", s.name, s.kind).to_lowercase().contains(&q)
            {
                continue;
            }
            if count > 0 {
                ui.separator();
            }
            count += 1;
            ui.horizontal_wrapped(|ui| {
                let (status, color) = match s.status.as_str() {
                    "lnc" => ("Low", WARNING),
                    "unc" => ("High", WARNING),
                    "lcr" => ("Critical low", DANGER),
                    "ucr" => ("Critical high", DANGER),
                    "lnr" => ("Below range", DANGER),
                    "unr" => ("Above range", DANGER),
                    "ok" => ("Normal", SUCCESS),
                    "state" => ("State", TEXT_2),
                    _ => ("Unavailable", TEXT_3),
                };
                pill(ui, status, color, true);
                ui.add(egui::Label::new(text(&s.name, 14., Weight::Medium, TEXT)).wrap());
                label(ui, text(&s.kind, 12., Weight::Regular, TEXT_3));
                ui.add(
                    egui::Label::new(mono_text(s.value.replace("degrees C", "°C"), 13., TEXT))
                        .wrap(),
                );
            });
        }
        if count == 0 {
            description(ui, "No sensors match these filters.")
        }
    });
}

fn events(ui: &mut Ui, data: &Reply, search: &mut String) {
    if data.events.is_empty() {
        description(ui, "The controller event log is empty.");
        return;
    }
    widgets::field(
        ui,
        "Filter up to 64 recent records",
        search,
        "Sensor, event or severity",
        280.,
    );
    let q = search.trim().to_lowercase();
    let mut count = 0;
    for e in &data.events {
        if !format!("{} {} {}", e.source, e.detail, e.severity)
            .to_lowercase()
            .contains(&q)
        {
            continue;
        }
        count += 1;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let color = match e.severity.as_str() {
                    "Critical" => DANGER,
                    "Warning" | "Degraded" | "Non-fatal" => WARNING,
                    "Cleared" | "OK" => SUCCESS,
                    _ => TEXT_2,
                };
                pill(ui, &e.severity, color, true);
                label(ui, text(&e.source, 14., Weight::Medium, TEXT));
                label(
                    ui,
                    text(format!("Record {}", e.id), 12., Weight::Regular, TEXT_3),
                );
            });
            ui.add(egui::Label::new(text(&e.detail, 14., Weight::Medium, TEXT)).wrap());
            description(
                ui,
                if e.time.is_empty() {
                    "Controller time unavailable"
                } else {
                    &e.time
                },
            );
        });
    }
    if count == 0 {
        description(ui, "No event records match this filter.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_connect_waits_for_saved_identity_by_button_and_keyboard() {
        let mut panel = Panel::default();
        panel.form.host = "192.0.2.10".into();
        panel.form.user = "tech".into();
        let mut saved = panel.form.profile().unwrap();
        saved.id = "00112233445566778899aabbccddeeff".into();
        for ready in [false, true] {
            let ctx = Context::default();
            crate::theme::install(&ctx);
            if ready {
                panel.set_saved(Ok(vec![saved.clone()]));
                assert_eq!(panel.connection_profile().unwrap().id, saved.id);
            }
            let mut render = |events| {
                let input = egui::RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Default::default(), vec2(800., 720.))),
                    ..Default::default()
                };
                let mut submit = false;
                let frame = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        submit |= panel.form_view(ui, true, ready, true);
                    });
                });
                (submit, frame)
            };
            let (_, frame) = render(vec![]);
            let pos = frame
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.text() == "Connect" => {
                        Some(t.pos + t.galley.size() / 2.)
                    }
                    _ => None,
                })
                .unwrap();
            for pressed in [true, false] {
                let (submit, _) = render(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ]);
                assert_eq!(submit, ready && !pressed);
            }
            let (submit, _) = render(vec![egui::Event::Key {
                key: Key::Enter,
                physical_key: Some(Key::Enter),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }]);
            assert_eq!(submit, ready);
        }
    }
}
