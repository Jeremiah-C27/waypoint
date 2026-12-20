use super::*;
use crate::network::tailscale::{Connection, Problem, Switch};

use crate::system::installer;

pub(super) struct InstallWatch {
    waiting_for: Problem,
    started: Instant,
    last_check: Instant,
    focused: bool,
}

impl InstallWatch {
    fn new(waiting_for: Problem) -> Self {
        let now = Instant::now();
        Self {
            waiting_for,
            started: now,
            last_check: now,
            focused: true,
        }
    }

    fn blocked_by(&self, problem: Problem) -> bool {
        problem != self.waiting_for && !matches!(problem, Problem::Timeout | Problem::Unavailable)
    }

    fn due(&mut self, now: Instant, focused: bool) -> bool {
        let returned = focused && !self.focused;
        self.focused = focused;
        let due = returned || now.duration_since(self.last_check) >= Duration::from_secs(3);
        if due {
            self.last_check = now;
        }
        due
    }
}

impl Desktop {
    pub(super) fn check_installation(&mut self, ctx: &Context, v: &View) {
        #[cfg(target_os = "linux")]
        if let Some(result) = self.operator_request.poll() {
            match result {
                Ok(()) => {
                    self.tailscale_install = Some(InstallWatch::new(Problem::Operator));
                    self.m.refresh_tailscale(true);
                }
                Err(message) => self.m.info(message, Tone::Info),
            }
        }
        let Some(watch) = &mut self.tailscale_install else {
            return;
        };
        let state = &v.tailscale;
        let fresh = state.checked.is_some_and(|at| at >= watch.started);
        if fresh
            && state
                .problem
                .is_some_and(|problem| watch.blocked_by(problem))
        {
            self.tailscale_install = None;
        } else if fresh && state.current().is_some() {
            self.tailscale_install = None;
            self.m.info("Tailscale is ready.", Tone::Success);
        } else if watch.started.elapsed() >= Duration::from_secs(180) {
            self.tailscale_install = None;
            self.m.info(
                "Choose Refresh to check Tailscale again when setup finishes.",
                Tone::Info,
            );
        } else if watch.due(Instant::now(), ctx.input(|i| i.focused)) {
            self.m.refresh_tailscale(true);
        }
    }

    fn install_controls(&mut self, ui: &mut Ui) {
        let external = if cfg!(windows) {
            "Download .exe"
        } else {
            "Linux setup guide"
        };
        if self.tailscale_install.is_some() {
            self.waiting_for_tailscale(ui);
        } else {
            description(
                ui,
                if cfg!(windows) {
                    "WinGet may request administrator approval."
                } else {
                    "The installer opens a terminal and may add the Tailscale repository with administrator approval."
                },
            );
            ui.add_space(6.);
        }
        ui.horizontal_wrapped(|ui| {
            if self.tailscale_install.is_none()
                && Button::primary("Install Tailscale")
                    .icon(Icon::External)
                    .show(ui)
                    .clicked()
            {
                if !installer::start() {
                    ui.ctx()
                        .open_url(egui::OpenUrl::new_tab(installer::DOWNLOAD));
                    self.m.info(if cfg!(windows) {
                        "WinGet is unavailable. Run the Tailscale installer from your downloads."
                    } else {
                        "Could not open setup in a terminal. Follow the official Linux setup guide."
                    }, Tone::Info);
                }
                self.tailscale_install = Some(InstallWatch::new(Problem::Missing));
            }
            if Button::ghost(external)
                .size(Size::Small)
                .icon(Icon::External)
                .show(ui)
                .clicked()
            {
                ui.ctx()
                    .open_url(egui::OpenUrl::new_tab(installer::DOWNLOAD));
                self.tailscale_install
                    .get_or_insert_with(|| InstallWatch::new(Problem::Missing));
            }
        });
    }

    #[cfg(target_os = "linux")]
    fn operator_controls(&mut self, ui: &mut Ui) {
        description(
            ui,
            "Making this Linux user the operator replaces any existing operator. It grants control of Tailscale, including Serve and Funnel port targets. Administrator approval is required.",
        );
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            if self.operator_request.busy() {
                ui.spinner();
                description(ui, "Waiting for administrator approval…");
            } else if Button::primary("Set this user as operator")
                .icon(Icon::External)
                .show(ui)
                .clicked()
            {
                self.operator_request.start(installer::request_operator);
            }
            if Button::ghost("About operator access")
                .icon(Icon::External)
                .show(ui)
                .clicked()
            {
                ui.ctx()
                    .open_url(egui::OpenUrl::new_tab(installer::OPERATOR_GUIDE));
            }
        });
    }

    fn waiting_for_tailscale(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            description(ui, "Checking for Tailscale while you finish setup…");
            if Button::new("Stop checking")
                .size(Size::Small)
                .show(ui)
                .clicked()
            {
                self.tailscale_install = None;
            }
        });
    }

    pub(super) fn accounts(&mut self, ui: &mut Ui, v: &View) {
        let state = &v.tailscale;
        let snapshot = state.snapshot.as_ref();
        let selected = snapshot.and_then(|s| s.selected());
        if self.tailnets.parallel {
            return self.parallel_accounts(ui);
        }
        if let Some(problem) = state.problem
            && problem != Problem::Missing
        {
            banner(ui, WARNING, problem.message());
            ui.add_space(6.);
        }
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let (status, color) = if state.switching {
                    ("Switching…", ACCENT)
                } else if self.tailscale_install.is_some() {
                    ("Setup", ACCENT)
                } else if state.problem == Some(Problem::Missing) && snapshot.is_none() {
                    ("Not installed", TEXT_2)
                } else if state.problem.is_some() {
                    (
                        if snapshot.is_some() {
                            "Last known"
                        } else {
                            "Unavailable"
                        },
                        WARNING,
                    )
                } else if let Some(s) = snapshot {
                    (
                        s.connection.label(),
                        if state.connected() { SUCCESS } else { WARNING },
                    )
                } else {
                    ("Checking…", TEXT_2)
                };
                pill(ui, status, color, true);
                if let Some(t) = state.checked {
                    label(
                        ui,
                        text(
                            format!("Checked {}", format_ago(t.elapsed())),
                            12.,
                            Weight::Regular,
                            TEXT_3,
                        ),
                    );
                }
            });
            ui.add_space(4.);
            if let Some(a) = selected {
                label(ui, text(a.name(), 17., Weight::Semibold, TEXT));
                let addresses = || snapshot.into_iter().flat_map(|s| s.ips.iter());
                if ui.available_width() >= 700. {
                    ui.columns(2, |cols| {
                        widgets::kv_row(&mut cols[0], "Account", &a.profile.account, false);
                        widgets::kv_row(&mut cols[0], "Tailnet", &a.profile.tailnet, false);
                        for ip in addresses() {
                            widgets::kv_row(
                                &mut cols[1],
                                if ip.is_ipv4() { "IPv4" } else { "IPv6" },
                                &ip.to_string(),
                                true,
                            );
                        }
                    });
                } else {
                    widgets::kv_row(ui, "Account", &a.profile.account, false);
                    widgets::kv_row(ui, "Tailnet", &a.profile.tailnet, false);
                    for ip in addresses() {
                        widgets::kv_row(
                            ui,
                            if ip.is_ipv4() { "IPv4" } else { "IPv6" },
                            &ip.to_string(),
                            true,
                        );
                    }
                }
            } else if state.current().is_some() {
                description(
                    ui,
                    "No account selected. Sign in to Tailscale to get started.",
                );
            }
            if state.problem == Some(Problem::Missing) {
                self.install_controls(ui);
            } else if self.tailscale_install.is_some() && state.problem.is_some() {
                self.waiting_for_tailscale(ui);
            } else if state.problem == Some(Problem::Operator) {
                #[cfg(target_os = "linux")]
                self.operator_controls(ui);
            } else if state.current().is_some() {
                ui.add_space(6.);
                ui.horizontal_wrapped(|ui| {
                    if let Some(a) = selected
                        && state.connected()
                        && Button::new("Check destination")
                            .icon(Icon::Pulse)
                            .enabled(!self.destination.busy())
                            .show(ui)
                            .clicked()
                    {
                        self.destination.for_profile(a.profile.clone());
                        self.go(Page::Destination);
                    }
                    let resume = snapshot.is_some_and(|s| {
                        matches!(s.connection, Connection::NeedsLogin | Connection::Stopped)
                    });
                    if resume
                        && Button::primary(if selected.is_some() {
                            "Reconnect"
                        } else {
                            "Sign in"
                        })
                        .icon(Icon::External)
                        .enabled(!v.changing)
                        .show(ui)
                        .clicked()
                    {
                        self.open_sign_in(false);
                    }
                    if (!resume || selected.is_some())
                        && Button::new("Add account")
                            .icon(Icon::Plus)
                            .enabled(!v.changing)
                            .show(ui)
                            .clicked()
                    {
                        self.open_sign_in(true);
                    }
                });
            }
        });
        let Some(s) = state.current() else { return };
        if s.accounts.is_empty() {
            return;
        }
        ui.add_space(14.);
        label(ui, text("Saved accounts", 14., Weight::Semibold, TEXT));
        card(ui, |ui| {
            for (i, a) in s.accounts.iter().enumerate() {
                if i > 0 {
                    ui.add_space(6.);
                    widgets::divider(ui);
                    ui.add_space(6.);
                }
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2((ui.available_width() - 110.).max(100.), 42.),
                        Layout::top_down(Align::Min),
                        |ui| {
                            label(ui, text(a.name(), 13., Weight::Semibold, TEXT))
                                .on_hover_text(a.name());
                            let detail = format!("{}  ·  {}", a.profile.account, a.profile.tailnet);
                            label(ui, text(&detail, 12., Weight::Regular, TEXT_2))
                                .on_hover_text(detail);
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if a.selected {
                            pill(
                                ui,
                                if state.problem.is_some() {
                                    "Last used"
                                } else {
                                    "Selected"
                                },
                                TEXT_2,
                                false,
                            );
                        } else if Button::new("Switch")
                            .enabled(!v.changing && state.current().is_some())
                            .show(ui)
                            .clicked()
                        {
                            self.m.request_switch(s.switch_to(a));
                        }
                    });
                });
            }
        });
    }

    fn open_sign_in(&self, add: bool) {
        let action = if add { "login" } else { "up" };
        if !system::tailscale_terminal(action) {
            self.m.info(
                format!("Open a terminal and run tailscale {action} to continue."),
                Tone::Info,
            );
        }
    }

    pub(super) fn confirm_account(&self, ctx: &Context, switch: &Switch) {
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(Id::new("switch-account"))
            .backdrop_color(Color32::from_black_alpha(128))
            .frame(
                Frame::new()
                    .fill(ELEVATED)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(R_XL)
                    .inner_margin(22.),
            )
            .show(ctx, |ui| {
                ui.set_width(415.);
                label(
                    ui,
                    text("Switch Tailscale account?", 17., Weight::Semibold, TEXT),
                );
                ui.add_space(10.);
                for (caption, account) in [
                    ("Leave", switch.from.as_ref()),
                    ("Select", Some(&switch.to)),
                ] {
                    if let Some(account) = account {
                        label(ui, text(caption, 12., Weight::Medium, TEXT_3));
                        ui.add(
                            egui::Label::new(text(
                                format!(
                                    "{} · {} · {}",
                                    account.account, account.tailnet, account.id
                                ),
                                13.,
                                Weight::Medium,
                                TEXT,
                            ))
                            .wrap(),
                        );
                        ui.add_space(6.);
                    }
                }
                description(
                    ui,
                    "Routes and DNS can change. Waypoint will leave your other VPNs connected.",
                );
                ui.add_space(14.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    confirm = Button::primary("Switch account")
                        .shortcut("↵")
                        .show(ui)
                        .clicked()
                        || (ui.memory(|m| m.focused().is_none())
                            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)));
                    cancel = Button::new("Cancel").show(ui).clicked();
                });
            });
        if confirm || cancel || modal.should_close() {
            self.m.finish_switch(confirm && !cancel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installation_stops_when_account_access_needs_a_separate_decision() {
        let install = InstallWatch::new(Problem::Missing);
        assert!(!install.blocked_by(Problem::Missing));
        assert!(!install.blocked_by(Problem::Unavailable));
        assert!(install.blocked_by(Problem::Permission));
        assert!(install.blocked_by(Problem::Unsupported));
        assert!(install.blocked_by(Problem::Operator));
        let approval = InstallWatch::new(Problem::Operator);
        assert!(!approval.blocked_by(Problem::Operator));
        assert!(approval.blocked_by(Problem::Permission));
        assert!(approval.blocked_by(Problem::Missing));
    }

    #[test]
    fn installation_rechecks_on_return_without_polling_every_frame() {
        let mut watch = InstallWatch::new(Problem::Missing);
        let now = watch.started;
        assert!(!watch.due(now, true));
        assert!(!watch.due(now, false));
        assert!(watch.due(now + Duration::from_millis(450), true));
        assert!(!watch.due(now + Duration::from_millis(500), true));
        assert!(!watch.due(now + Duration::from_secs(3), true));
        assert!(watch.due(now + Duration::from_secs(4), true));
    }
}
