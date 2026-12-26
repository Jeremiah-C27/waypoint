use super::*;

type Secret = Zeroizing<String>;
const LOCKED: &str = "Unlock the system keyring and try again.";
const MISSING: &str = "No saved pairing with this name.";
#[derive(Default)]
pub(super) struct Invite {
    pub(super) open: bool,
    pub(super) link: Secret,
    pub(super) credential: Secret,
    pub(super) store: Job<Result<Option<Secret>, &'static str>>,
    pub(super) saved: bool,
    pub(super) save_error: Option<&'static str>,
    name: String,
    forget: bool,
    confirm_close: bool,
    reveal_save: bool,
}
fn entry(name: &str) -> Result<keyring::Entry, &'static str> {
    if name.is_empty() || name.len() > 80 || name.chars().any(char::is_control) {
        return Err("Use a short name for this pairing.");
    }
    keyring::Entry::new("com.astra.waypoint.teleport.v1", name).map_err(|_| LOCKED)
}
fn read(name: &str) -> Result<Option<Secret>, &'static str> {
    let value = entry(name)?.get_password().map_err(|e| {
        if matches!(e, keyring::Error::NoEntry) {
            MISSING
        } else {
            LOCKED
        }
    })?;
    Ok(Some(Zeroizing::new(value)))
}
impl Invite {
    pub(super) fn clear_inputs(&mut self) {
        self.link.zeroize();
        self.forget = false;
        self.confirm_close = false;
    }
    pub(super) fn show_pairing(&mut self) {
        self.confirm_close = false;
        self.reveal_save = true;
    }
    pub(super) fn title(&self) -> &str {
        if self.saved && !self.name.trim().is_empty() {
            self.name.trim()
        } else {
            "Invited gateway"
        }
    }
    fn name(&mut self, ui: &mut Ui) {
        let w = ui.available_width().min(360.);
        let field = widgets::field_with_id(
            ui,
            egui::Id::new("teleport-pairing-name"),
            "Pairing name",
            &mut self.name,
            "Office",
            w,
        );
        if field.enabled() && self.reveal_save && !self.credential.is_empty() {
            field.request_focus();
            field.scroll_to_me(Some(Align::Center));
            self.reveal_save = false;
        }
        if field.changed() {
            self.forget = false;
            self.saved = false;
            self.save_error = None;
        }
    }
    pub(super) fn login(&mut self, ui: &mut Ui, allowed: bool) -> Option<Action> {
        let mut action = None;
        ui.add_enabled_ui(allowed && !self.store.busy(), |ui| {
            card(ui, |ui| {
                let w = ui.available_width().min(470.);
                widgets::password(
                    ui,
                    "Teleport invitation",
                    &mut self.link,
                    "https://teleport.ui.link/…",
                    w,
                );
                ui.add_space(6.);
                ui.horizontal_wrapped(|ui| {
                    if Button::primary("Pair gateway")
                        .enabled(!self.link.trim().is_empty())
                        .show(ui)
                        .clicked()
                    {
                        action = Some(Action::Pair);
                    }
                    description(ui, "Uses this one-time link. No routes are added yet.");
                });
            });
            ui.add_space(10.);
            card(ui, |ui| {
                self.name(ui);
                ui.add_space(6.);
                let name = self.name.trim().to_owned();
                ui.horizontal_wrapped(|ui| {
                    if Button::new("Use saved pairing")
                        .enabled(!name.is_empty())
                        .show(ui)
                        .clicked()
                    {
                        let key = name.clone();
                        self.store.start(move || read(&key));
                        self.saved = false;
                    }
                    if Button::ghost("Forget")
                        .enabled(!name.is_empty())
                        .show(ui)
                        .clicked()
                    {
                        self.forget = true;
                    }
                });
                if self.forget {
                    ui.horizontal_wrapped(|ui| {
                        if Button::danger("Delete from keyring").show(ui).clicked() {
                            self.store.start(move || {
                                entry(&name)?.delete_credential().map_err(|e| {
                                    if matches!(e, keyring::Error::NoEntry) {
                                        MISSING
                                    } else {
                                        LOCKED
                                    }
                                })?;
                                Ok(None)
                            });
                            self.forget = false;
                        }
                        if Button::ghost("Cancel").show(ui).clicked() {
                            self.forget = false;
                        }
                    });
                }
                if self.saved {
                    description(ui, "Saved pairing removed from this computer.");
                }
            });
        });
        if self.store.busy() {
            ui.spinner();
        }
        description(ui, "Experimental · No UI Account or WiFiman required.");
        action
    }
    pub(super) fn review(
        &mut self,
        ui: &mut Ui,
        allowed: bool,
        attached: bool,
        networks: &mut String,
        routes: &mut Vec<String>,
    ) -> Option<Action> {
        let mut action = None;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                pill(ui, "Paired", SUCCESS, true);
                description(ui, self.title());
            });
            ui.add_space(8.);
            let w = ui.available_width().min(470.);
            widgets::field(
                ui,
                "Private IPv4 networks",
                networks,
                "10.20.0.0/24, 192.168.4.0/24",
                w,
            );
            *routes = directory::manual_lans(networks).unwrap_or_default();
            if !networks.trim().is_empty() && routes.is_empty() {
                banner(
                    ui,
                    WARNING,
                    "Enter non-overlapping private IPv4 networks in CIDR format.",
                );
            } else {
                description(
                    ui,
                    "Enter only networks behind this gateway. Internet and DNS stay unchanged.",
                );
            }
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                if !attached {
                    if Button::primary("Restore pairing")
                        .enabled(allowed && !self.store.busy())
                        .show(ui)
                        .clicked()
                    {
                        action = Some(Action::Resume);
                    }
                } else if Button::primary("Connect")
                    .icon(Icon::Power)
                    .enabled(allowed && directory::valid_lans(routes) && !self.store.busy())
                    .show(ui)
                    .clicked()
                {
                    action = Some(Action::Connect);
                }
                if Button::ghost("Close pairing")
                    .enabled(!self.store.busy())
                    .show(ui)
                    .clicked()
                {
                    if self.saved {
                        action = Some(Action::Logout);
                    } else {
                        self.confirm_close = true;
                    }
                }
            });
            if self.confirm_close && !self.saved {
                banner(
                    ui,
                    WARNING,
                    "Closing without saving will lose this pairing. A new invitation may be required.",
                );
                ui.horizontal_wrapped(|ui| {
                    if Button::danger("Discard pairing")
                        .enabled(!self.store.busy())
                        .show(ui)
                        .clicked()
                    {
                        action = Some(Action::Logout);
                    }
                    if Button::ghost("Keep pairing").show(ui).clicked() {
                        self.confirm_close = false;
                    }
                });
            }
        });
        self.save_form(ui);
        action
    }

    pub(super) fn save_form(&mut self, ui: &mut Ui) {
        ui.add_space(10.);
        card(ui, |ui| {
            if self.saved {
                description(ui, "Saved in the system keyring.");
                self.reveal_save = false;
                return;
            }
            description(ui, "Save before closing to reconnect without a new invite.");
            if let Some(problem) = self.save_error {
                banner(ui, WARNING, problem);
            }
            ui.add_enabled_ui(!self.store.busy(), |ui| {
                self.name(ui);
                ui.add_space(6.);
                let name = self.name.trim().to_owned();
                if Button::new("Save pairing")
                    .enabled(!name.is_empty())
                    .show(ui)
                    .clicked()
                {
                    self.save_error = None;
                    let secret = self.credential.clone();
                    self.store.start(move || {
                        let slot = entry(&name)?;
                        match slot.get_password() {
                            Ok(existing) => {
                                let existing = Zeroizing::new(existing);
                                if *existing != *secret {
                                    return Err("That pairing name is taken. Choose another name.");
                                }
                            }
                            Err(keyring::Error::NoEntry) => {
                                slot.set_password(&secret).map_err(|_| LOCKED)?
                            }
                            Err(_) => return Err(LOCKED),
                        }
                        Ok(None)
                    });
                }
            });
            if self.store.busy() {
                ui.spinner();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editing_a_rejected_pairing_name_keeps_focus_after_the_warning_disappears() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut invite = Invite {
            credential: Zeroizing::new("fixture".into()),
            save_error: Some("That name is taken."),
            reveal_save: true,
            ..Default::default()
        };
        for input in ["", "O", "ffice"] {
            let _ = ctx.run(
                egui::RawInput {
                    events: if input.is_empty() {
                        vec![]
                    } else {
                        vec![egui::Event::Text(input.into())]
                    },
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| invite.save_form(ui));
                },
            );
        }
        assert_eq!(invite.name, "Office");
        assert!(invite.save_error.is_none());
    }

    #[test]
    fn interrupted_connection_keeps_unsaved_pairing_until_explicit_close() {
        let mut client = Direct {
            screen: Screen::Paired,
            private_lans: "10.7.0.0/16".into(),
            ..Default::default()
        };
        client.invite.open = true;
        client.invite.credential = Zeroizing::new("fixture".into());
        client.invite.link.push_str("one-use");
        client.invite.confirm_close = true;
        client.pending = Some(Pending {
            action: Action::Connect,
            since: Instant::now(),
            caption: "Connecting",
            _change: None,
            save: None,
        });
        client.interrupted(None);
        assert!(matches!(client.screen, Screen::Paired));
        assert!(!client.busy() && !client.connected() && !client.invite.saved);
        assert_eq!(client.private_lans, "10.7.0.0/16");
        assert!(client.invite.link.is_empty() && !client.invite.confirm_close);
        assert!(!client.invite.credential.is_empty());
        client.start(Action::Logout, None);
        assert!(client.invite.credential.is_empty() && client.private_lans.is_empty());
        assert!(matches!(client.screen, Screen::Login));
    }
    #[test]
    fn interrupted_pairing_before_grant_does_not_offer_recovery() {
        let mut client = Direct::default();
        client.invite.open = true;
        client.invite.link.push_str("fixture");
        client.interrupted(Some("timeout"));
        assert!(client.invite.open && client.invite.link.is_empty());
        assert!(matches!(client.screen, Screen::Login));
        assert_eq!(client.problem, Some("timeout"));
    }
}
