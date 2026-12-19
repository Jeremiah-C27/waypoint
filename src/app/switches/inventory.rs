use super::*;
use crate::network::teleport::direct::{
    Console,
    inventory::{DeviceKind, Status as DeviceStatus, Switch},
    route_range,
};
use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;

#[derive(Default)]
pub(super) struct Picker {
    pub open: bool,
    pub(super) imported: page::Devices,
    pub site: Option<String>,
    subject: String,
    search: String,
    online: bool,
    kind: Option<DeviceKind>,
    page: usize,
}

const PAGE_SIZE: usize = 50;

fn location<'a>(device: &'a Switch, sites: &HashMap<&str, &'a Console>) -> &'a str {
    device
        .site
        .as_deref()
        .and_then(|id| sites.get(id))
        .map_or(device.console.as_str(), |site| site.name.as_str())
}

fn formatted_mac(device: &Switch) -> String {
    if device.id == "console-gateway" {
        return "Console".into();
    }
    if device.id.starts_with("table-") && device.mac.is_none() {
        return "Imported row".into();
    }
    device.mac.as_deref().map_or_else(
        || device.id.clone(),
        |mac| {
            mac.as_bytes()
                .chunks(2)
                .filter_map(|part| std::str::from_utf8(part).ok())
                .collect::<Vec<_>>()
                .join(":")
        },
    )
}

fn matches(device: &Switch, site: &str, search: &str) -> bool {
    search.is_empty()
        || [
            site,
            device.kind.label(),
            &device.console,
            &device.name,
            &device.model,
            &device.host,
            &device.id,
            device.version.as_deref().unwrap_or_default(),
        ]
        .iter()
        .any(|value| value.to_lowercase().contains(search))
        || device
            .address
            .is_some_and(|ip| ip.to_string().contains(search))
        || formatted_mac(device).to_lowercase().contains(search)
}

pub(super) fn can_target(active: Option<&str>, routes: &[String], device: &Switch) -> bool {
    let Some(ip) = device.address else {
        return false;
    };
    active.is_none()
        || (active == device.site.as_deref()
            && routes
                .iter()
                .filter_map(|r| route_range(r))
                .any(|net| net.contains(&u32::from(ip))))
}

#[derive(Clone)]
pub(super) struct Target {
    pub label: String,
    pub ip: Ipv4Addr,
    pub shared: bool,
    subject: String,
    host: String,
    device: String,
    site: Option<String>,
    via_tunnel: bool,
}

impl Target {
    pub(super) fn login_slot(
        &self,
        profile: crate::network::snmp::Profile,
    ) -> crate::monitor::switch::credentials::Slot {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        for part in [
            &self.subject,
            &self.host,
            self.site.as_deref().unwrap_or_default(),
            &self.device,
            profile.label(),
        ] {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part.as_bytes());
        }
        digest.update(self.ip.octets());
        if profile == crate::network::snmp::Profile::UniFi
            && !self.subject.is_empty()
            && let Some(site) = self.site.as_deref().filter(|id| !id.is_empty())
        {
            let mut scope = Sha256::new();
            for part in [self.subject.as_str(), self.host.as_str(), site] {
                scope.update((part.len() as u64).to_be_bytes());
                scope.update(part.as_bytes());
            }
            return crate::monitor::switch::credentials::Slot::Site {
                key: format!("{:x}", scope.finalize()),
                ip: self.ip,
                device_key: format!("{:x}", digest.finalize()),
            };
        }
        crate::monitor::switch::credentials::Slot::Managed {
            key: format!("{:x}", digest.finalize()),
            ip: self.ip,
            profile,
        }
    }

    pub(super) fn has_site(&self) -> bool {
        !self.subject.is_empty() && self.site.is_some()
    }
    pub(super) fn can_restore(&self) -> bool {
        self.has_site() && (!self.shared || self.via_tunnel)
    }

    pub fn current(&self, dir: &teleport::Directory<'_>, extra: &[Switch]) -> bool {
        self.subject == dir.data.subject
            && self.via_tunnel == dir.active.is_some()
            && dir.data.switches.iter().chain(extra).any(|d| {
                self.device == d.id
                    && self.host == d.host
                    && self.site == d.site
                    && Some(self.ip) == d.address
                    && can_target(dir.active, dir.routes, d)
            })
    }
}

pub(super) enum Action {
    Sync,
    Prepare(Target),
}

impl Picker {
    pub fn account(&mut self, subject: Option<&str>) {
        if subject.unwrap_or_default() != self.subject || (subject.is_none() && self.open) {
            *self = Self {
                subject: subject.unwrap_or_default().to_owned(),
                ..Self::default()
            };
        }
    }

    pub fn select(&mut self, site: Option<String>) {
        self.open = true;
        self.search.clear();
        self.online = false;
        self.page = 0;
        self.site = site;
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        dir: teleport::Directory<'_>,
        allowed: bool,
        ready: bool,
    ) -> Option<Action> {
        let total = if self.imported.rows().is_empty() {
            dir.data.switches.len()
        } else {
            self.imported.visible(&dir.data.switches).len()
        };
        let sites: HashMap<_, _> = dir.sites.iter().map(|s| (s.id.as_str(), s)).collect();
        let mut names = HashMap::new();
        for site in dir.sites {
            *names.entry(site.name.as_str()).or_insert(0usize) += 1;
        }
        let mut action = None;
        let online = dir
            .data
            .switches
            .iter()
            .filter(|d| d.status == DeviceStatus::Online)
            .count();
        ui.horizontal_wrapped(|ui| {
            label(ui, text("UniFi devices", 20., Weight::Semibold, TEXT));
            pill(ui, &format!("{total} total"), TEXT_2, false);
            if online != 0 {
                pill(ui, &format!("{online} online"), SUCCESS, true);
            }
            if let Some(at) = dir.data.cache.checked {
                description(
                    ui,
                    &format!(
                        "Checked {}",
                        format_ago(crate::network::teleport::direct::background::Cache::age(at))
                    ),
                );
            } else if let Some(t) = dir.loaded {
                description(ui, &format!("Checked {}", format_ago(t.elapsed())));
            }
            if dir.active.is_none()
                && Button::new("Sync Site Manager")
                    .size(Size::Small)
                    .enabled(allowed && !dir.busy)
                    .show(ui)
                    .clicked()
            {
                action = Some(Action::Sync);
            }
        });
        description(ui, &dir.data.summary());
        if let Some(detail) = dir.data.account_detail() {
            description(ui, &detail);
        }
        if let Some(problem) = dir.problem {
            banner(ui, WARNING, problem)
        }
        if let Some(msg) = dir.data.notice() {
            description(ui, msg)
        }
        if let Some(active) = dir.active.and_then(|id| sites.get(id)) {
            description(
                ui,
                &format!(
                    "Connected to {}. Inventory continues to refresh. Only devices on the selected routes can be used with SNMP.",
                    active.name
                ),
            );
        }
        if let Some(msg) = dir.data.cache.problem {
            banner(ui, WARNING, msg);
        }
        if dir.busy || dir.data.cache.refreshing {
            description(ui, "Refreshing UniFi inventory…");
        }
        if dir.data.cache.checked.is_some() {
            egui::CollapsingHeader::new("Networks, VLANs and sync status by site").show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("inventory details")
                    .max_height(290.)
                    .show(ui, |ui| {
                        for s in dir.sites {
                            ui.push_id(&s.id, |ui| {
                                label(ui, text(&s.name, 14., Weight::Medium, TEXT));
                                if names[&s.name.as_str()] > 1 {
                                    description(ui, &format!("{} / {}", s.host, s.reference));
                                }
                                teleport::site_inventory(ui, &dir.data.cache, &s.id, false);
                                ui.separator();
                            });
                        }
                    });
            });
        }
        if !ready {
            description(
                ui,
                "Finish the current SNMP operation or stop monitoring to select another device.",
            );
        }
        let before = self.imported.rows().len();
        ui.add_enabled_ui(allowed && !dir.busy, |ui| self.imported.show(ui, &dir));
        let refreshed = std::mem::take(&mut self.imported.refreshed);
        if refreshed || before != self.imported.rows().len() {
            self.select(None);
            ui.ctx().request_repaint();
            return action;
        }
        if total == 0 {
            if dir.data.scopes.is_empty() {
                description(
                    ui,
                    "No devices in the account inventory. Show Model and IP Address in UniFi Devices, then import the visible rows.",
                );
            }
            return action;
        }
        let devices = self.imported.visible(&dir.data.switches);
        let mut counts = HashMap::new();
        let mut assigned = HashSet::new();
        for d in &devices {
            if let Some(ip) = d.address {
                *counts.entry(ip).or_insert(0usize) += 1;
            }
            if let Some(id) = &d.site {
                assigned.insert(id);
            }
        }
        ui.add_space(8.);
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Site, device, model, IP or MAC")
                        .desired_width(ui.available_width().min(268.)),
                )
                .changed();
            let selected = self.site.as_deref().map_or("All sites", |id| {
                sites.get(id).map_or("Site unavailable", |s| &s.name)
            });
            egui::ComboBox::from_id_salt("unifi-inventory-site")
                .width(186.)
                .truncate()
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(&mut self.site, None, "All sites")
                        .changed();
                    for site in dir.sites.iter().filter(|s| assigned.contains(&s.id)) {
                        let name = if names[site.name.as_str()] > 1 {
                            format!("{} · {} / {}", site.name, site.host, site.reference)
                        } else {
                            site.name.clone()
                        };
                        changed |= ui
                            .selectable_value(&mut self.site, Some(site.id.clone()), name)
                            .changed();
                    }
                });
            egui::ComboBox::from_id_salt("device-kind")
                .selected_text(self.kind.map_or("All devices", DeviceKind::label))
                .show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(&mut self.kind, None, "All devices")
                        .changed();
                    for kind in [DeviceKind::Switch, DeviceKind::Ap, DeviceKind::Gateway] {
                        changed |= ui
                            .selectable_value(&mut self.kind, Some(kind), kind.label())
                            .changed();
                    }
                });
            changed |= widgets::toggle(ui, &mut self.online, "Online only").changed();
            description(ui, "Online only");
        });
        let search = self.search.trim().to_lowercase();
        let mut shown: Vec<_> = devices
            .into_iter()
            .filter(|d| {
                self.kind.is_none_or(|k| k == d.kind)
                    && (!self.online || d.status == DeviceStatus::Online)
                    && (self.site.is_none() || self.site == d.site)
                    && matches(d, location(d, &sites), &search)
            })
            .collect();
        if changed {
            self.page = 0
        }
        self.page = self.page.min(shown.len().saturating_sub(1) / PAGE_SIZE);
        if shown.is_empty() {
            ui.horizontal_wrapped(|ui| {
                description(ui, "No devices match this view.");
                if Button::ghost("Clear filters").show(ui).clicked() {
                    self.select(None)
                }
            });
            return action;
        }
        let from = self.page * PAGE_SIZE;
        let to = shown.len().min(from + PAGE_SIZE);
        // Partition to the requested page before sorting, even on the final page.
        let compare = |a: &&Switch, b: &&Switch| {
            location(a, &sites)
                .cmp(location(b, &sites))
                .then_with(|| a.host.cmp(&b.host))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.cmp(&b.id))
                .then_with(|| a.site.cmp(&b.site))
                .then_with(|| a.address.cmp(&b.address))
        };
        if from > 0 {
            shown.select_nth_unstable_by(from, compare);
        }
        if to < shown.len() {
            shown[from..].select_nth_unstable_by(to - from, compare);
        }
        shown[from..to].sort_unstable_by(compare);
        if shown.len() > PAGE_SIZE {
            ui.horizontal_wrapped(|ui| {
                description(ui, &format!("{}–{to} of {}", from + 1, shown.len()));
                if Button::new("Previous")
                    .size(Size::Small)
                    .enabled(from > 0)
                    .show(ui)
                    .clicked()
                {
                    self.page -= 1;
                }
                if Button::new("Next")
                    .size(Size::Small)
                    .enabled(to < shown.len())
                    .show(ui)
                    .clicked()
                {
                    self.page += 1;
                }
            });
        }
        description(
            ui,
            "Use in SNMP restores a saved login for the matching UniFi site. Review the address before starting a read.",
        );
        ui.add_space(6.);
        let mut link = None;
        card(ui, |ui| {
            for (i, d) in shown[from..to].iter().enumerate() {
                if i > 0 {
                    widgets::divider(ui);
                }
                ui.push_id((&d.host, &d.id), |ui| {
                    let shared = d.address.is_some_and(|ip| counts[&ip] > 1);
                    ui.horizontal_wrapped(|ui| {
                        let available = can_target(dir.active, dir.routes, d);
                        let tip = if d.address.is_none() {
                            "UniFi didn’t supply a unique private IPv4 address."
                        } else if dir.active.is_some() && dir.active != d.site.as_deref() {
                            "The device does not match the active Teleport site."
                        } else if !available {
                            "The device IP is outside the networks selected for this Teleport connection."
                        } else {
                            "Prepare this device and check for its saved login."
                        };
                        if Button::new("Use in SNMP")
                            .size(Size::Small)
                            .enabled(allowed && ready && !dir.busy && available)
                            .tooltip(tip)
                            .show(ui)
                            .clicked()
                            && let Some(ip) = d.address
                        {
                            action = Some(Action::Prepare(Target {
                                label: format!("{} · {} · {}", location(d, &sites), d.name, formatted_mac(d)),
                                ip, shared, subject: dir.data.subject.clone(),
                                host: d.host.clone(), device: d.id.clone(), site: d.site.clone(),
                                via_tunnel: dir.active.is_some(),
                            }));
                        }
                        label(ui, text(&d.name, 14., Weight::Semibold, TEXT));
                        pill(ui,d.kind.label(),ACCENT_TEXT,false);
                        match d.status {
                            DeviceStatus::Online => pill(ui, "Online", SUCCESS, true),
                            DeviceStatus::Offline => pill(ui, "Offline", TEXT_3, false),
                            DeviceStatus::Unknown => pill(ui, "Unknown", TEXT_2, false),
                        };
                        if let Some(ip) = d.address {
                            label(ui, mono_text(ip.to_string(), 13., TEXT));
                        } else {
                            description(ui, "No private IP");
                            let options=|| self.imported.rows().iter().filter(|r|r.site==d.site && r.host==d.host && r.kind==d.kind && r.mac.is_none() && r.id.starts_with("table-"));
                            if allowed && ready && !dir.busy && options().next().is_some() {
                                egui::ComboBox::from_id_salt("match-ip").selected_text("Match IP").show_ui(ui, |ui|{
                                    for r in options() {
                                        if let Some(ip)=r.address && ui.selectable_label(false,format!("{ip} · {}",r.model)).clicked(){
                                            link=Some((d.id.clone(),ip));
                                        }
                                    }
                                });
                            }
                        }
                        if self.imported.rows().iter().any(|r|std::ptr::eq(*d,r)) && !d.id.starts_with("table-") {
                            pill(ui,"Imported IP",WARNING,false);
                        }
                        if shared {
                            pill(ui, "Shared IP", WARNING, false);
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        let label_name = location(d, &sites);
                        label(ui, text(label_name, 13., Weight::Medium, ACCENT_TEXT));
                        if d.site.is_none() {
                            pill(ui, "Site unconfirmed", TEXT_2, false);
                        }
                        if names.get(label_name).copied().unwrap_or(0) > 1 || d.site.is_none() {
                            description(ui, &d.host);
                            if let Some(s) = d.site.as_deref().and_then(|id| sites.get(id)) {
                                description(ui, &s.reference);
                            }
                        }
                        if d.name != d.model {
                            description(ui, &d.model);
                        }
                        label(ui, mono_text(formatted_mac(d), 12., TEXT_2));
                        if let Some(firmware) = &d.version {
                            description(ui, &format!("Firmware {firmware}"));
                        }
                    });
                });
            }
        });
        if let Some((id, ip)) = link {
            self.imported.link(&dir.data.switches, &id, ip);
            ui.ctx().request_repaint();
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_filter_and_tunnel_binding_use_the_selected_site() {
        let mut d:Switch = serde_json::from_str(r#"{"host":"cloud-a","site":"east","id":"001122AABBCC","mac":"001122AABBCC","console":"Console","name":"Core","model":"USW Pro 48 PoE","status":"online","address":"10.0.1.5","version":"7.2.41"}"#).unwrap();
        for query in [
            "",
            "warehouse",
            "core",
            "pro 48",
            "10.0.1",
            "00:11:22:aa",
            "aabbcc",
            "7.2",
            "cloud-a",
        ] {
            assert!(matches(&d, "Warehouse", query), "{query}");
        }
        assert!(!matches(&d, "Warehouse", "another site"));
        let lan = ["10.0.2.0/24".to_owned(), "10.0.1.0/24".to_owned()];
        assert!(can_target(None, &[], &d) && can_target(Some("east"), &lan, &d));
        assert!(!can_target(Some("east"), &lan[..1], &d));
        assert!(!can_target(Some("east"), &[], &d));
        assert!(can_target(Some("east"), &["10.0.1.5/32".into()], &d));
        assert!(!can_target(
            Some("east"),
            &["10.0.1.4/32".into(), "0.0.0.0/0".into(), "bogus".into()],
            &d
        ));
        assert!(!can_target(Some("west"), &lan, &d));
        d.site = None;
        assert!(!can_target(Some("east"), &lan, &d));
        d.address = None;
        assert!(!can_target(None, &[], &d));
    }

    #[test]
    fn prepared_address_is_bound_to_account_location_and_tunnel() {
        let mut data = crate::network::teleport::direct::inventory::Inventory::default();
        data.switches.push(serde_json::from_str(r#"{"host":"h","site":"west","id":"core","console":"Main","name":"Core","model":"USW","status":"online","address":"10.8.1.2"}"#).unwrap());
        let mut target = Target {
            label: "Core".into(),
            ip: "10.8.1.2".parse().unwrap(),
            shared: true,
            subject: String::new(),
            host: "h".into(),
            device: "core".into(),
            site: Some("west".into()),
            via_tunnel: false,
        };
        let mut dir = teleport::Directory {
            data: &data,
            sites: &[],
            active: None,
            routes: &["10.8.1.0/24".to_owned()],
            loaded: None,
            busy: false,
            problem: None,
        };
        assert!(target.current(&dir, &[]));
        dir.active = Some("west");
        assert!(!target.current(&dir, &[]));
        target.via_tunnel = true;
        assert!(target.current(&dir, &[]));
        use crate::network::snmp::Profile;
        let mut shared = target.clone();
        assert!(!shared.can_restore());
        shared.subject = "alice".into();
        assert!(shared.can_restore());
        shared.via_tunnel = false;
        assert!(!shared.can_restore());
        shared.shared = false;
        assert!(shared.can_restore());
        let scope = |t: &Target| match t.login_slot(Profile::UniFi) {
            crate::monitor::switch::credentials::Slot::Site { key, .. } => key,
            _ => panic!(),
        };
        let key = scope(&shared);
        let mut imported = shared.clone();
        imported.device = "table-1".into();
        assert!(imported.can_restore());
        assert_eq!(scope(&imported), key);
        shared.device = "closet".into();
        shared.ip = "10.8.1.3".parse().unwrap();
        assert_eq!(scope(&shared), key);
        shared.site = Some("east".into());
        assert_ne!(scope(&shared), key);
        let slot = target.login_slot(Profile::UniFi);
        assert!(slot != target.login_slot(Profile::Standard));
        for change in ["account", "site", "device", "ip", "host"] {
            let mut other = target.clone();
            match change {
                "account" => other.subject = "other".into(),
                "site" => other.site = Some("east".into()),
                "device" => other.device = "closet".into(),
                "ip" => other.ip = "10.8.1.3".parse().unwrap(),
                _ => other.host = "another".into(),
            }
            assert!(slot != other.login_slot(Profile::UniFi), "{change}");
            assert!(!other.current(&dir, &[]), "{change}");
        }
    }

    #[test]
    fn switching_accounts_clears_location_and_search() {
        let mut view = Picker::default();
        view.account(Some("one"));
        view.select(Some("office".to_string()));
        view.search = "Private label".into();
        view.page = 2;
        view.account(Some("one"));
        assert_eq!(view.page, 2);
        view.account(Some("two"));
        assert!(view.site.is_none() && !view.open && view.search.is_empty() && view.page == 0);
        view.select(Some("branch".into()));
        view.account(None);
        assert!(view.site.is_none() && !view.open && view.subject.is_empty());
    }
}
