mod teams;
use super::*;
use crate::network::windows::{self, Adapter};
pub(super) use teams::Teams;

enum AdapterAction {
    Check(String),
    Port(crate::network::snmp::Cable),
}

#[derive(Default)]
pub(super) struct Adapters {
    job: Job<Vec<Adapter>>,
    list: Vec<Adapter>,
    checked: Option<Instant>,
}

impl Adapters {
    pub(super) fn refresh(&mut self) {
        self.job.start(windows::adapters);
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        v: &View,
        m: &Monitor,
        can_check: bool,
        can_find: bool,
    ) -> Option<AdapterAction> {
        let mut check = None;
        if let Some(rows) = self.job.poll() {
            self.list = rows;
            self.checked = Some(Instant::now());
        }
        if self
            .checked
            .is_none_or(|t| t.elapsed() > Duration::from_secs(5))
        {
            self.refresh();
        }
        ui.ctx().request_repaint_after(if self.job.busy() {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(1)
        });
        ui.horizontal_wrapped(|ui| {
            label(ui, text("Network adapters", 20., Weight::Semibold, TEXT));
            if self.job.busy() {
                ui.spinner();
            }
            if Button::new("Network Connections")
                .icon(Icon::External)
                .size(Size::Small)
                .show(ui)
                .clicked()
                && !system::open_adapters()
            {
                m.info("Windows could not open Network Connections.", Tone::Error);
            }
        });
        description(
            ui,
            "Windows reports the link state, speed and addresses for each adapter. Open Network Connections to change adapter settings.",
        );
        ui.add_space(10.);
        if self.checked.is_some() && self.list.is_empty() {
            description(ui, "Windows reported no network adapters.");
        }
        for row in &self.list {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    label(ui, text(&row.name, 15., Weight::Semibold, TEXT));
                    let (name, color) = match row.up {
                        Some(true) => ("Up", SUCCESS),
                        Some(false) => ("Down", TEXT_2),
                        None => ("Unknown", WARNING),
                    };
                    pill(ui, name, color, true);
                    if row.name == v.link.device
                        || v.link.route6.as_ref().is_some_and(|r| r.device == row.name)
                    {
                        pill(ui, "Internet route", ACCENT_TEXT, true);
                    }
                    if let Some(rate) = row.speed {
                        label(
                            ui,
                            text(crate::teaming::speed(rate), 13., Weight::Medium, TEXT_2),
                        );
                    }
                });
                if let Some(model) = &row.model {
                    description(ui, model);
                }
                for ip in &row.addresses {
                    label(ui, mono_text(ip, 13., TEXT));
                }
                ui.horizontal_wrapped(|ui| {
                    if row.up == Some(true)
                        && !row.addresses.is_empty()
                        && Button::new("Check destination")
                            .size(Size::Small)
                            .enabled(can_check)
                            .show(ui)
                            .on_hover_text("Require this adapter for the TCP check")
                            .clicked()
                    {
                        check = Some(AdapterAction::Check(row.name.clone()));
                    }
                    if let Some(cable) = &row.cable
                        && Button::new("Find switch port")
                            .size(Size::Small)
                            .enabled(can_find)
                            .tooltip(if can_find {
                                "Look up this MAC on an SNMPv3 switch"
                            } else {
                                "Finish the current switch operation first"
                            })
                            .show(ui)
                            .clicked()
                    {
                        check = Some(AdapterAction::Port(cable.clone()));
                    }
                });
            });
            ui.add_space(8.);
        }
        check
    }
}

impl Desktop {
    pub(super) fn windows_adapters(&mut self, ui: &mut Ui, v: &View) {
        match self.adapters.show(
            ui,
            v,
            &self.m,
            !self.destination.busy(),
            self.switches.can_find(),
        ) {
            Some(AdapterAction::Check(name)) => {
                self.destination.for_device(name);
                self.go(Page::Destination);
            }
            Some(AdapterAction::Port(cable)) => {
                self.switches.find(cable);
                self.go(Page::Switches);
            }
            None => {}
        }
    }

    pub(super) fn windows_vpns(&mut self, ui: &mut Ui, v: &View) {
        card(ui, |ui| {
            label(ui, text("Windows VPN", 15., Weight::Semibold, TEXT));
            description(
                ui,
                "Connect to a saved VPN, disconnect or edit a profile in Windows Settings.",
            );
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                if Button::primary("Open VPN settings")
                    .icon(Icon::External)
                    .show(ui)
                    .clicked()
                {
                    self.exec(ui.ctx(), v, Cmd::AddVpn);
                }
                if Button::new("Saved connections")
                    .icon(Icon::External)
                    .show(ui)
                    .clicked()
                    && !system::open_phonebook()
                {
                    self.m
                        .info("Windows could not open the connection list.", Tone::Error);
                }
            });
        });
        ui.add_space(12.);
        card(ui, |ui| {
            label(ui, text("Tailscale", 15., Weight::Semibold, TEXT));
            if let Some(client) = v.tailscale.current()
                && let Some(a) = client.selected()
            {
                description(
                    ui,
                    &format!("{} · {}", a.label(), client.connection.label()),
                );
            } else {
                description(
                    ui,
                    "Manage the accounts saved by the Tailscale client on this PC.",
                );
            }
            ui.add_space(6.);
            if Button::new("Tailscale accounts")
                .icon(Icon::Account)
                .show(ui)
                .clicked()
            {
                self.go(Page::Tailscale);
            }
        });
        ui.add_space(12.);
        card(ui, |ui| {
            label(ui, text("UniFi Teleport", 15., Weight::Semibold, TEXT));
            description(
                ui,
                "View WiFiman sites, connect to a gateway and check the tunnel.",
            );
            if Button::new("Teleport connections")
                .icon(Icon::Globe)
                .show(ui)
                .clicked()
            {
                self.go(Page::Teleport);
            }
        });
        ui.add_space(12.);
        card(ui, |ui| {
            label(ui, text("Check a connection", 15., Weight::Semibold, TEXT));
            description(
                ui,
                "See which adapter and gateway Windows chooses for a particular server.",
            );
            ui.add_space(6.);
            if Button::new("Check destination")
                .icon(Icon::Pulse)
                .show(ui)
                .clicked()
            {
                self.go(Page::Destination);
            }
        });
    }

    pub(super) fn windows_shortcuts(&mut self, ui: &mut Ui, v: &View) {
        widgets::sidebar_heading(ui, "Quick access", None);
        if nav_row(
            ui,
            Some(Icon::Globe),
            "Check destination",
            false,
            None,
            None,
        )
        .response
        .clicked()
        {
            self.go(Page::Destination);
        }
        if nav_row(ui, Some(Icon::External), "VPN settings", false, None, None)
            .response
            .clicked()
        {
            self.exec(ui.ctx(), v, Cmd::AddVpn);
        }
        if let Some(client) = v.tailscale.current()
            && !client.accounts.is_empty()
            && ui.available_height() > 120.
        {
            widgets::sidebar_heading(ui, "Tailscale accounts", None);
            ScrollArea::vertical()
                .id_salt("quick-accounts")
                .max_height((ui.available_height() - 70.).max(32.))
                .show(ui, |ui| {
                    for a in &client.accounts {
                        let clicked = nav_row(
                            ui,
                            None,
                            a.name(),
                            false,
                            None,
                            a.selected.then_some(if v.tailscale.connected() {
                                SUCCESS
                            } else {
                                WARNING
                            }),
                        )
                        .response
                        .on_hover_text(a.label())
                        .clicked();
                        if clicked {
                            if a.selected {
                                self.go(Page::Tailscale);
                            } else {
                                self.m.request_switch(client.switch_to(a));
                            }
                        }
                    }
                });
        }
    }
}
