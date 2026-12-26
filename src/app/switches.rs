mod inventory;
mod page;
mod snmp;
use super::*;
use crate::{
    network::lldp::{self, Map},
    teaming::speed,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Health {
    Healthy,
    Attention,
    Loss(usize),
}

#[derive(Default)]
pub(super) struct Switches {
    last: Option<Instant>,
    port_tab: bool,
    panel: snmp::Panel,
    picker: inventory::Picker,
    account_present: bool,
    cables: Option<Map>,
    error: Option<String>,
    loading: Job<Result<Map, String>>,
    revision: Option<u64>,
    loading_revision: Option<u64>,
}

impl Switches {
    pub(super) fn lock_inputs(&mut self) {
        self.panel.lock_inputs();
    }

    pub(super) fn shortcut(&mut self, port: u16) -> bool {
        if !self.panel.can_prepare() {
            return false;
        }
        self.panel.shortcut(port);
        self.open(true);
        true
    }
    pub(super) fn signed_in(&mut self, dir: Option<teleport::Directory<'_>>) {
        self.picker
            .account(dir.as_ref().map(|d| d.data.subject.as_str()));
        if let Some(d) = dir.as_ref() {
            self.picker.imported.reconcile(d);
        } else {
            self.picker.imported = Default::default();
        }
        self.panel
            .check_target(dir.as_ref(), self.picker.imported.rows());
        if !self.account_present && dir.is_some() && self.panel.empty() {
            self.picker.select(None);
        }
        self.account_present = dir.is_some();
    }

    pub(super) fn search_inventory(&mut self, site: Option<String>, name: String) {
        self.picker.select(site);
        self.picker.search = name;
    }
    pub(super) fn open_inventory(&mut self, site: Option<String>) {
        self.picker.select(site);
    }

    pub(super) fn health(&self) -> Option<Health> {
        self.panel.health()
    }

    pub(super) fn summary(&self) -> Option<(&'static str, Color32)> {
        self.panel
            .summary()
            .or_else(|| self.panel.paused().map(|_| ("Paused", WARNING)))
    }

    pub(super) fn cables(&self) -> Option<&Map> {
        self.last
            .filter(|t| t.elapsed() < Duration::from_secs(35))
            .and(self.cables.as_ref())
    }

    pub(super) fn can_find(&self) -> bool {
        self.panel.can_find()
    }

    pub(super) fn find(&mut self, cable: crate::network::snmp::Cable) {
        self.panel.find(cable);
        self.open(true);
    }

    pub(super) fn open_policy(&mut self) {
        self.open(true);
        self.panel.open_policy();
    }

    pub(super) fn open_unifi(&mut self) {
        self.open(true);
        self.panel.select_unifi();
    }

    pub(super) fn open(&mut self, port_tab: bool) {
        self.picker.open = false;
        self.port_tab = port_tab || cfg!(windows);
        self.panel.focus = self.port_tab;
    }

    pub(super) fn tick(&mut self, ctx: &Context, m: &Arc<Monitor>, visible: bool) {
        self.panel.tick(ctx, m);
        if cfg!(windows) {
            self.port_tab = true;
            return;
        }
        let revision = m.lock().revision;
        if self.revision != Some(revision) {
            self.revision = Some(revision);
            self.cables = None;
            self.last = None;
        }
        if let Some(result) = self.loading.poll() {
            let matches = self.loading_revision.take() == Some(revision);
            if matches {
                self.last = Some(Instant::now());
                match result {
                    Ok(map) => {
                        self.cables = Some(map);
                        self.error = None;
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.cables = None;
                    }
                }
            }
        }
        if visible
            && self
                .last
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(15))
        {
            self.loading_revision = Some(revision);
            self.loading.start(lldp::read);
        }
        if self.loading.busy() {
            ctx.request_repaint_after(Duration::from_millis(300));
        }
    }

    pub(super) fn refresh(&mut self, teleport: &mut teleport::Panel) {
        if self.picker.open {
            teleport.sync_directory();
        } else if self.port_tab {
            self.panel.refresh();
        } else {
            self.loading.start(lldp::read);
        }
    }

    pub(super) fn refresh_button(&mut self, ui: &mut Ui, teleport: &mut teleport::Panel) {
        if self.picker.open {
            if let Some(data) = teleport.directory()
                && Button::new("Refresh")
                    .icon(Icon::Refresh)
                    .size(Size::Small)
                    .busy(data.busy || data.data.cache.refreshing)
                    .show(ui)
                    .clicked()
            {
                self.refresh(teleport);
            }
            return;
        }
        if self.port_tab && self.panel.summary().is_none() {
            return;
        }
        if Button::new("Refresh")
            .icon(Icon::Refresh)
            .size(Size::Small)
            .enabled(!self.port_tab || self.panel.can_refresh())
            .busy(!self.port_tab && self.loading.busy())
            .show(ui)
            .clicked()
        {
            self.refresh(teleport);
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        m: &Arc<Monitor>,
        allowed: bool,
        dir: Option<teleport::Directory<'_>>,
    ) -> bool {
        if let Some(dir) = dir {
            let mut tab = if self.picker.open {
                2
            } else if self.port_tab {
                1
            } else {
                0
            };
            let items = [
                (0, "Cable map"),
                (1, "SNMPv3 monitor"),
                (2, "UniFi devices"),
            ];
            if widgets::segmented(ui, &mut tab, &items[usize::from(cfg!(windows))..]) {
                if tab == 2 {
                    self.open_inventory(None)
                } else {
                    self.open(tab == 1)
                }
            }
            ui.add_space(10.);
            if self.picker.open {
                if let Some(reason) = self.panel.paused() {
                    banner(ui, WARNING, reason);
                }
                match self.picker.show(ui, dir, allowed, self.panel.can_prepare()) {
                    Some(inventory::Action::Prepare(target))
                        if self.panel.prepare(target.ip, target.shared) =>
                    {
                        self.panel.set_target(target, m);
                        self.picker.open = false;
                        self.port_tab = true;
                    }
                    Some(inventory::Action::Sync) => return true,
                    _ => {}
                }
                return false;
            }
        } else if !cfg!(windows) {
            widgets::segmented(
                ui,
                &mut self.port_tab,
                &[(false, "Cable map"), (true, "SNMPv3 monitor")],
            );
            ui.add_space(10.);
        }
        self.monitor(ui, m, allowed);
        false
    }

    fn monitor(&mut self, ui: &mut Ui, m: &Arc<Monitor>, allowed: bool) {
        if self.port_tab {
            self.panel.show(ui, m, allowed);
            return;
        }
        label(ui, text("Cable map", 20., Weight::Semibold, TEXT));
        description(
            ui,
            "See which switch and port each Ethernet adapter reports through LLDP. Waypoint reads NetworkManager’s cache and leaves discovery settings alone.",
        );
        ui.add_space(8.);
        if let Some(e) = &self.error {
            banner(ui, WARNING, e);
            return;
        }
        let Some(map) = self.cables() else {
            description(ui, "Reading Ethernet adapters…");
            return;
        };
        if let Some(e) = &map.warning {
            banner(ui, WARNING, e);
        }
        let count = map
            .cables
            .iter()
            .filter(|c| !c.neighbors.is_empty())
            .count();
        let when = self
            .last
            .map_or_else(String::new, |t| format_ago(t.elapsed()));
        label(
            ui,
            text(
                format!(
                    "{} of {} adapters with LLDP data  ·  Read {when}",
                    count,
                    map.cables.len()
                ),
                13.,
                Weight::Medium,
                TEXT_2,
            ),
        );
        if map.cables.is_empty() {
            description(ui, "NetworkManager has no Ethernet adapters to show.");
        }
        #[cfg(not(windows))]
        let mut lookup = None;
        for cable in &map.cables {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(16., 20.), Sense::hover());
                    widgets::icon_at(ui, rect.center(), Icon::Ethernet, 16., TEXT_2);
                    label(ui, mono_text(&cable.device, 15., TEXT));
                    match cable.info.carrier {
                        Some(true) => pill(ui, "Link up", SUCCESS, true),
                        Some(false) => pill(ui, "No link", WARNING, true),
                        None => pill(ui, &cable.state, TEXT_2, false),
                    };
                    if let Some(s) = cable.info.speed
                        && cable.info.carrier != Some(false)
                    {
                        label(ui, text(speed(s), 12., Weight::Medium, TEXT_2));
                    }
                    #[cfg(not(windows))]
                    if let Some(entry) =
                        crate::network::snmp::Cable::from_info(&cable.device, &cable.info)
                        && Button::new("Find with SNMPv3")
                            .size(Size::Small)
                            .enabled(self.can_find())
                            .show(ui)
                            .clicked()
                    {
                        lookup = Some(entry);
                    }
                    if let Some(controller) = &cable.info.master {
                        pill(ui, &format!("In {controller}"), ACCENT_TEXT, false);
                    }
                });
                if cable.neighbors.is_empty() {
                    description(
                        ui,
                        if map.warning.is_some() {
                            "Neighbor data unavailable."
                        } else {
                            "No LLDP neighbor reported."
                        },
                    );
                }
                for neighbor in &cable.neighbors {
                    widgets::divider(ui);
                    ui.horizontal_wrapped(|ui| {
                        label(
                            ui,
                            text(
                                neighbor.system.as_ref().unwrap_or(&neighbor.chassis),
                                15.,
                                Weight::Semibold,
                                TEXT,
                            ),
                        );
                        pill(ui, &format!("Port {}", neighbor.port), ACCENT_TEXT, false);
                    });
                    if let Some(id) = neighbor.pvid {
                        widgets::kv_row(ui, "LLDP PVID", &id.to_string(), true);
                    }
                    if let Some((id, name)) = &neighbor.advertised {
                        let vlan = name
                            .as_ref()
                            .map_or_else(|| id.to_string(), |s| format!("{id}  ·  {s}"));
                        widgets::kv_row(ui, "Advertised VLAN", &vlan, false);
                    }
                    if neighbor.pvid.is_some() || neighbor.advertised.is_some() {
                        description(
                            ui,
                            "LLDP may advertise only one VLAN. Use the SNMPv3 monitor to check tagged membership and LACP.",
                        );
                    }
                    if neighbor.system.is_some() {
                        widgets::kv_row(ui, "Chassis", &neighbor.chassis, true);
                    }
                    if let Some(d) = &neighbor.description {
                        widgets::kv_row(ui, "Description", d, false);
                    }
                    if cable.info.carrier == Some(false) {
                        description(
                            ui,
                            "The link is down. This entry can remain until the LLDP cache expires.",
                        );
                    }
                }
            });
        }
        if map.warning.is_none() && count < map.cables.len() {
            description(
                ui,
                "A blank port can mean LLDP is disabled on the connection, the switch is silent, or its last advertisement expired.",
            );
        }
        #[cfg(not(windows))]
        if let Some(cable) = lookup {
            self.find(cable)
        }
    }
}
