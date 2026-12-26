//! Local, session-scoped suggestions. A table import never contacts devices.
use super::*;
use crate::network::teleport::direct::{
    Console,
    inventory::{DeviceKind, Status, Switch},
};
use std::{
    collections::{HashMap, HashSet},
    net::Ipv4Addr,
};

#[derive(Default)]
pub(super) struct Devices {
    selected: Option<String>,
    active: Option<String>,
    loaded: Option<Instant>,
    rows: Vec<Switch>,
    pub(super) refreshed: bool,
    paste: Option<zeroize::Zeroizing<String>>,
    message: Option<&'static str>,
    #[cfg(windows)]
    pending: Option<std::sync::mpsc::Receiver<Result<Vec<String>, &'static str>>>,
}

fn switch_row(line: &str) -> Option<(String, Ipv4Addr)> {
    if line.len() > 4096 {
        return None;
    }
    let line = line.replace(['‐', '‑', '–'], "-");
    let fields: Vec<_> = line
        .split(|c: char| c.is_whitespace() || ",;|()[]\"".contains(c))
        .filter(|s| !s.is_empty())
        .collect();
    let model = fields.iter().enumerate().find_map(|(i, s)| {
        let name = s.to_ascii_uppercase();
        let following = fields
            .get(i + 1)
            .map(|v| v.to_ascii_uppercase())
            .unwrap_or_default();
        if name == "DREAM" && matches!(following.as_str(), "MACHINE" | "ROUTER") {
            return Some(format!("Dream {}", fields[i + 1]));
        }
        if [
            "UDM", "UDR", "UCG", "USG", "UXG", "EFG", "UDW", "UAP", "U6", "U7", "E7", "ECS", "UX7",
        ]
        .iter()
        .any(|p| name == *p || name.starts_with(&format!("{p}-")))
            || matches!(
                name.as_str(),
                "UDMSE"
                    | "UDMPRO"
                    | "UDMPROMAX"
                    | "UCGMAX"
                    | "UCGULTRA"
                    | "U6PRO"
                    | "U7PRO"
                    | "U7NHD"
                    | "U6LITE"
                    | "U6LR"
                    | "U6IW"
            )
        {
            let mut model = (*s).to_owned();
            for extra in fields.iter().skip(i + 1).take(4) {
                if !matches!(
                    extra.to_ascii_uppercase().as_str(),
                    "PRO"
                        | "MAX"
                        | "SE"
                        | "LITE"
                        | "HD"
                        | "ULTRA"
                        | "LR"
                        | "IN-WALL"
                        | "PLUS"
                        | "POE"
                        | "ENTERPRISE"
                        | "WALL"
                        | "OUTDOOR"
                        | "MESH"
                        | "48"
                        | "24"
                        | "XG"
                        | "FIBER"
                ) {
                    break;
                }
                model.push(' ');
                model.push_str(extra);
            }
            return Some(model);
        }
        if name == "UNIFI"
            && fields
                .get(i + 1)
                .is_some_and(|f| f.eq_ignore_ascii_case("switch"))
        {
            Some("UniFi Switch".to_owned())
        } else if ["US8", "US16", "US24", "US48"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
            && name.len() <= 16
            && name.bytes().all(|c| c.is_ascii_alphanumeric())
        {
            Some(name)
        } else if name == "USW"
            || (name.len() <= 56
                && (name.starts_with("USW-") || name.starts_with("US-"))
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && (name.starts_with("USW-") || name.bytes().any(|b| b.is_ascii_digit())))
        {
            let mut model = (*s).to_string();
            if name == "USW" {
                for part in fields.iter().skip(i + 1).take(5) {
                    if !matches!(
                        part.to_ascii_lowercase().as_str(),
                        "pro"
                            | "max"
                            | "poe"
                            | "enterprise"
                            | "lite"
                            | "ultra"
                            | "flex"
                            | "aggregation"
                            | "mini"
                            | "8"
                            | "16"
                            | "24"
                            | "48"
                            | "hd"
                            | "xg"
                            | "24p"
                            | "48p"
                            | "2.5g"
                            | "10g"
                    ) {
                        break;
                    }
                    model.push(' ');
                    model.push_str(part);
                }
            }
            Some(model)
        } else {
            None
        }
    })?;
    let mut ips = fields.iter().filter_map(|s| s.parse::<Ipv4Addr>().ok());
    let ip = ips.next()?;
    (ip.is_private() && ips.all(|other| other == ip)).then_some((model, ip))
}

fn row_mac(token: &str) -> Option<String> {
    let valid = token.len() == 12
        || [(':', 2), ('-', 2), ('.', 4)].iter().any(|&(sep, len)| {
            token.split(sep).count() == 12 / len && token.split(sep).all(|part| part.len() == len)
        });
    if !valid {
        return None;
    }
    let mac = token.replace([':', '-', '.'], "").to_ascii_uppercase();
    (mac.len() == 12
        && mac.bytes().all(|b| b.is_ascii_hexdigit())
        && mac != "000000000000"
        && mac != "FFFFFFFFFFFF")
        .then_some(mac)
}

fn device_kind(model: &str) -> DeviceKind {
    let sku = model.to_ascii_uppercase();
    if ["UAP", "U6", "U7", "E7"].iter().any(|s| sku.starts_with(s)) {
        DeviceKind::Ap
    } else if sku.starts_with("USW")
        || sku.starts_with("US-")
        || sku
            .strip_prefix("US")
            .is_some_and(|p| p.starts_with(|c: char| c.is_ascii_digit()))
        || sku.starts_with("ECS")
        || sku == "UNIFI SWITCH"
    {
        DeviceKind::Switch
    } else {
        DeviceKind::Gateway
    }
}

fn same_site(a: &Switch, b: &Switch) -> bool {
    a.site.is_some() && a.host == b.host && a.site == b.site && a.kind == b.kind
}

fn assign(row: &mut Switch, device: &Switch) {
    // Keep only the imported address. Host, site and device kind already
    // match. Reuse the row's strings during per-frame reconciliation.
    row.id.clone_from(&device.id);
    row.name.clone_from(&device.name);
    row.model.clone_from(&device.model);
    row.console.clone_from(&device.console);
    row.console_read = device.console_read;
    row.mac.clone_from(&device.mac);
    row.version.clone_from(&device.version);
    row.status = device.status;
}

impl Devices {
    pub(super) fn visible<'a>(&'a self, data: &'a [Switch]) -> Vec<&'a Switch> {
        if self.rows.is_empty() {
            return data.iter().collect();
        }
        let replaced: HashSet<_> = self
            .rows
            .iter()
            .map(|r| (&r.host, &r.site, &r.id))
            .collect();
        data.iter()
            .filter(|d| !replaced.contains(&(&d.host, &d.site, &d.id)))
            .chain(&self.rows)
            .collect()
    }

    pub(super) fn link(&mut self, device: &Switch, ip: Ipv4Addr) {
        // Different consoles can use identical management subnets and device IDs.
        if device.address.is_none()
            && let Some(row) = self.rows.iter_mut().find(|r| {
                same_site(device, r)
                    && r.address == Some(ip)
                    && r.id.starts_with("table-")
                    && r.mac.is_none()
            })
        {
            assign(row, device);
        }
    }

    pub(super) fn rows(&self) -> &[Switch] {
        &self.rows
    }

    pub(super) fn reconcile(&mut self, dir: &teleport::Directory<'_>) {
        // A background read may replace a manually imported address.
        // Keep unrelated imports until the user reloads the directory.
        if let Some(first) = self.rows.first() {
            // An import normally covers one site. Avoid indexing the full account
            // on every frame when only that site's addresses can replace rows.
            let single_site = self
                .rows
                .iter()
                .all(|r| r.host == first.host && r.site == first.site);
            let mut live = HashSet::new();
            let mut records = HashMap::new();
            for d in &dir.data.switches {
                if single_site && (d.host != first.host || d.site != first.site) {
                    continue;
                }
                live.insert((&d.host, &d.site, d.address));
                records.insert((&d.host, &d.site, &d.id), d);
            }
            self.rows.retain_mut(|r| {
                if live.contains(&(&r.host, &r.site, r.address)) {
                    return false;
                }
                if r.id.starts_with("table-") {
                    return true;
                }
                let Some(d) = records.get(&(&r.host, &r.site, &r.id)) else {
                    return false;
                };
                if d.address.is_some() || d.kind != r.kind || d.mac != r.mac {
                    return false;
                }
                assign(r, d);
                true
            });
        }
        if self.active.as_deref() != dir.active
            || self.loaded != dir.loaded
            || self.selected.as_deref().is_some_and(|id| {
                !dir.sites
                    .iter()
                    .any(|s| s.id == id && !s.reference.is_empty())
            })
        {
            *self = Self {
                active: dir.active.map(str::to_owned),
                selected: dir.active.map(str::to_owned),
                loaded: dir.loaded,
                ..Default::default()
            };
        }
    }

    fn import(&mut self, site: &Console, data: &[Switch], text: &str) {
        let local: Vec<_> = data
            .iter()
            .filter(|d| d.host == site.host && d.site.as_deref() == Some(&site.id))
            .collect();
        let live: HashSet<_> = local.iter().filter_map(|d| d.address).collect();
        let mut rows: Vec<Switch> = Vec::new();
        let mut ips = HashMap::new();
        let mut identities = HashMap::new();
        let mut conflicts = HashSet::new();
        for line in text.lines() {
            let Some((model, ip)) = switch_row(line) else {
                continue;
            };
            if live.contains(&ip) {
                continue;
            }
            let kind = device_kind(&model);
            let mut macs = line
                .split(|c: char| c.is_whitespace() || ",;|()[]\"".contains(c))
                .filter_map(row_mac);
            let mac = macs.next();
            if macs.any(|m| Some(&m) != mac.as_ref()) {
                conflicts.insert(ip);
                continue;
            }
            // Only exact, distinct columns can identify a device by name.
            // Never infer the device from the model or its position in the list.
            let names = line
                .split(['\t', '|', ','])
                .map(|s| s.trim().trim_matches('"'))
                .filter(|s| {
                    !s.is_empty()
                        && !s.eq_ignore_ascii_case(&model)
                        && s.parse::<Ipv4Addr>().is_err()
                });
            let mut candidates = local.iter().copied().filter(|d| {
                if let Some(m) = &mac {
                    return d.mac.as_ref() == Some(m);
                }
                d.name != d.model && names.clone().any(|n| d.name.eq_ignore_ascii_case(n))
            });
            let matched = candidates.next().filter(|_| candidates.next().is_none());
            let mut row = Switch {
                kind,
                console_read: None,
                host: site.host.clone(),
                console: site.name.clone(),
                site: Some(site.id.clone()),
                id: format!("table-{ip}"),
                mac,
                name: model.clone(),
                model,
                address: Some(ip),
                status: Status::Unknown,
                version: None,
            };
            if let Some(d) = matched {
                if d.kind != kind || d.address.is_some() {
                    conflicts.insert(ip);
                    continue;
                }
                assign(&mut row, d);
            }
            if let Some(key) = row
                .mac
                .clone()
                .or_else(|| (!row.id.starts_with("table-")).then(|| row.id.clone()))
                && let Some(other) = identities.insert(key, ip)
                && other != ip
            {
                conflicts.extend([other, ip]);
            }
            if let Some(&index) = ips.get(&ip) {
                let previous: &Switch = &rows[index];
                if previous.kind != kind || previous.id != row.id || previous.mac != row.mac {
                    conflicts.insert(ip);
                }
                continue;
            }
            if rows.len() >= 512 {
                self.message = Some("Select up to 512 devices at a time.");
                return;
            }
            ips.insert(ip, rows.len());
            rows.push(row);
        }
        rows.retain(|r| r.address.is_some_and(|ip| !conflicts.contains(&ip)));
        if !conflicts.is_empty() {
            self.rows = rows;
            self.refreshed = true;
            self.message = Some(
                "Skipped conflicting device addresses. Check the MAC and IP columns in UniFi.",
            );
            return;
        }
        if rows.is_empty() {
            self.message = Some(
                "No new device rows found. Show Model and IP Address, then paste one row per device.",
            );
            return;
        }
        self.rows = rows;
        self.refreshed = true;
        self.message = None;
    }

    pub(super) fn show(&mut self, ui: &mut Ui, dir: &teleport::Directory<'_>) {
        // Switches::signed_in reconciles imports before rendering, including
        // when the device picker is closed.
        if dir.active.is_none() {
            let mut next = self.selected.clone();
            egui::ComboBox::from_id_salt("device-import-site")
                .icon(crate::widgets::dropdown_icon)
                .width(260.)
                .truncate()
                .selected_text(
                    dir.sites
                        .iter()
                        .find(|s| Some(&s.id) == self.selected.as_ref())
                        .map_or("Choose a site to import devices", |s| s.name.as_str()),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut next, None, "Choose a site to import devices");
                    for site in dir.sites.iter().filter(|s| !s.reference.is_empty()) {
                        ui.selectable_value(&mut next, Some(site.id.clone()), &site.name)
                            .on_hover_text(format!("{} / {}", site.host, site.reference));
                    }
                });
            if next != self.selected {
                *self = Self {
                    selected: next,
                    loaded: dir.loaded,
                    ..Default::default()
                };
            }
        }
        let Some(site) = dir
            .sites
            .iter()
            .find(|s| Some(&s.id) == self.selected.as_ref() && !s.reference.is_empty())
        else {
            return;
        };
        let segment = if site.network_server {
            "network-servers"
        } else {
            "consoles"
        };
        let url = format!(
            "https://unifi.ui.com/{segment}/{}/network/{}/devices",
            site.host, site.reference
        );
        #[cfg(not(windows))]
        let waiting = false;
        #[cfg(windows)]
        let mut waiting = false;
        #[cfg(windows)]
        if let Some(rx) = &self.pending {
            use std::sync::mpsc::TryRecvError;
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    waiting = true;
                    ui.ctx().request_repaint_after(Duration::from_millis(180));
                }
                result => {
                    self.pending = None;
                    match result {
                        Ok(Ok(rows)) => self.import(site, &dir.data.switches, &rows.join("\n")),
                        Ok(Err(e)) => self.message = Some(e),
                        Err(_) => self.message = Some("Page reader closed. Try pasting rows."),
                    }
                }
            }
        }
        let mut focus = false;
        ui.horizontal_wrapped(|ui|{
            if Button::new("Open Devices").size(Size::Small).icon(Icon::External).show(ui).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(&url));
            }
            #[cfg(windows)]
            if self.paste.is_none() && Button::new(if waiting { "Reading Devices…" } else { "Read open page" }).size(Size::Small).busy(waiting)
                .tooltip("Read visible device names, MACs, models and IP addresses from this site's UniFi Devices tab in Chrome, Edge or Brave.")
                .show(ui).clicked() && !waiting {
                let (tx,rx)=std::sync::mpsc::channel();
                self.pending=Some(rx);
                waiting=true;
                self.message=None;
                let context=ui.ctx().clone();
                let names:Vec<_>=dir.data.switches.iter().filter(|d|d.site.as_ref()==Some(&site.id) && d.host==site.host && d.name!=d.model).map(|d|d.name.clone()).collect();
                std::thread::spawn(move||{
                    let result=crate::network::teleport::direct::page::read_device_cells(&url,&names);
                    let _=tx.send(result);
                    context.request_repaint();
                });
                ui.ctx().request_repaint();
            }
            if !waiting && Button::new(if self.paste.is_some() {"Cancel paste"}else{"Paste device rows"}).size(Size::Small).show(ui).clicked(){
                focus=self.paste.is_none();
                self.paste=focus.then(Default::default);
                self.message=None;
            }
            if !waiting && !self.rows.is_empty() && Button::ghost("Clear imported").size(Size::Small).show(ui).clicked() {
                self.rows.clear();
                self.message=None;
            }
        });
        if waiting {
            description(
                ui,
                "Reading visible device rows from the selected UniFi Devices page. This can take up to 20 seconds.",
            );
        }
        if let Some(input) = &mut self.paste {
            description(
                ui,
                "Include Model and IP Address. Add MAC Address or a unique device name in its own column to match inventory.",
            );
            let response = ui.add(crate::widgets::edit(
                egui::TextEdit::multiline(&mut **input)
                    .desired_rows(3)
                    .desired_width(510.)
                    .char_limit(262145)
                    .hint_text("USW Pro 48 PoE    02:00:00:00:00:01    192.168.1.20"),
            ));
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id) {
                state.clear_undoer();
                state.store(ui.ctx(), response.id);
            }
            if focus {
                response.request_focus();
            }
            if Button::new("Import devices")
                .size(Size::Small)
                .enabled(!input.is_empty())
                .show(ui)
                .clicked()
            {
                let table = self.paste.take().unwrap_or_default();
                if table.len() > 262144 {
                    self.message = Some("Select fewer rows and try again.");
                } else {
                    self.import(site, &dir.data.switches, &table);
                }
            }
        }
        if let Some(message) = self.message {
            banner(ui, WARNING, message);
        }
        if !self.rows.is_empty() {
            let count = self.rows.len();
            let matched = self
                .rows
                .iter()
                .filter(|r| !r.id.starts_with("table-"))
                .count();
            description(
                ui,
                &format!(
                    "{matched} of {count} imports matched. Use Match IP for unnamed rows. Verify addresses before SNMP. Changing sites or disconnecting clears imports."
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_only_unique_private_switch_addresses_in_the_selected_site() {
        let data = crate::network::teleport::direct::inventory::Inventory::default();
        let sites:Vec<Console>=serde_json::from_str(r#"[{"id":"a","host":"a","reference":"default","source":"account","name":"Store","online":false,"routes":[]}]"#).unwrap();
        let mut dir = teleport::Directory {
            data: &data,
            sites: &sites,
            active: Some("a"),
            routes: &["10.22.7.0/24".into()],
            loaded: Some(Instant::now()),
            busy: false,
            problem: None,
        };
        let mut panel = Devices::default();
        panel.reconcile(&dir);
        assert_eq!(panel.selected.as_deref(), Some("a"));
        panel.import(&sites[0], &[], "Office\tUSW Pro 48 PoE\t10.22.7.8\nUSW Pro 48 PoE 10.22.7.8\nAP U7-Pro 10.22.7.7\nUCG 10.22.7.6\nUSW 192.0.2.1\nUSW 10.22.7.1 10.22.7.2\nUSW-24\n10.22.7.4\nUS-8-60W 192.168.2.4");
        assert_eq!(panel.rows.len(), 4);
        assert_eq!(panel.rows[0].site.as_deref(), Some("a"));
        assert_eq!(panel.rows[0].address, Some(Ipv4Addr::new(10, 22, 7, 8)));
        assert!(super::super::inventory::can_target(
            dir.active,
            dir.routes,
            &panel.rows[0]
        ));
        assert_eq!(panel.rows[1].kind, DeviceKind::Ap);
        assert_eq!(panel.rows[2].kind, DeviceKind::Gateway);
        assert_eq!(panel.rows[3].kind, DeviceKind::Switch);
        assert!(!super::super::inventory::can_target(
            dir.active,
            dir.routes,
            &panel.rows[3]
        ));
        panel.reconcile(&dir);
        assert_eq!(panel.rows.len(), 4);
        dir.active = None;
        panel.reconcile(&dir);
        assert_eq!(
            switch_row("USW‑Pro‑48‑PoE 10.0.2.8").unwrap().0,
            "USW-Pro-48-PoE"
        );
        assert!(panel.rows.is_empty() && panel.selected.is_none());
    }

    fn site() -> Console {
        serde_json::from_str(r#"{"id":"a","host":"a","reference":"default","source":"account","name":"Branch","online":false,"routes":[]}"#).unwrap()
    }

    fn device(mac: &str, name: &str) -> Switch {
        serde_json::from_value(serde_json::json!({"id":mac,"mac":mac,"site":"a","host":"a","name":name,"model":"US48P500","console":"Branch","status":"online"})).unwrap()
    }

    #[test]
    fn matched_ip_tracks_inventory_changes_until_unifi_supplies_an_address() {
        use crate::network::teleport::direct::inventory::Inventory;
        let mut data = Inventory::default();
        let sites = [site()];
        let mut panel = Devices::default();
        let mut switch = device("001122334401", "North");
        panel.import(&sites[0], &[], "USW Pro 48 PoE 10.1.1.7");
        panel.link(&switch, Ipv4Addr::new(10, 1, 1, 7));
        assert!(panel.rows[0].status == Status::Online);

        switch.status = Status::Offline;
        switch.name = "South".into();
        switch.model = "USW-48".into();
        switch.version = Some("7.0".into());
        data.switches.push(switch);
        let refresh = |panel: &mut Devices, data: &Inventory| {
            panel.reconcile(&teleport::Directory {
                data,
                sites: &sites,
                active: None,
                routes: &[],
                loaded: None,
                busy: false,
                problem: None,
            });
        };
        refresh(&mut panel, &data);
        let visible = panel.visible(&data.switches);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].address, Some(Ipv4Addr::new(10, 1, 1, 7)));
        assert_eq!(visible[0].name, "South");
        assert_eq!(visible[0].model, "USW-48");
        assert_eq!(visible[0].version.as_deref(), Some("7.0"));
        assert!(visible[0].status == Status::Offline);
        assert!(!visible.iter().any(|d| d.status == Status::Online));
        assert!(data.switches[0].address.is_none());

        data.switches[0].address = Some(Ipv4Addr::new(10, 1, 1, 8));
        refresh(&mut panel, &data);
        assert!(panel.rows.is_empty());
    }

    #[test]
    fn match_ip_uses_the_requested_site_even_when_addresses_repeat() {
        let mut panel = Devices::default();
        panel.import(&site(), &[], "USW Pro 48 PoE 10.1.1.7");
        let mut first = panel.rows[0].clone();
        first.host = "other".into();
        first.site = Some("other".into());
        panel.rows.insert(0, first);
        let selected = device("001122334401", "North");
        panel.link(&selected, Ipv4Addr::new(10, 1, 1, 7));
        assert!(panel.rows[0].id.starts_with("table-"));
        assert_eq!(panel.rows[1].id, selected.id);
    }

    #[test]
    fn identical_models_join_only_by_identity_and_keep_the_snmp_destination() {
        let mut panel = Devices::default();
        let data = [
            device("001122334401", "Switch top"),
            device("001122334402", "Switch bottom"),
        ];
        panel.import(
            &site(),
            &data,
            "USW Pro 48 PoE 10.1.1.7 00:11:22:33:44:02\nSwitch top\tUSW Pro 48 PoE\t10.1.1.3",
        );
        let visible = panel.visible(&data);
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[0].name, "Switch bottom");
        assert_eq!(visible[0].address, Some(Ipv4Addr::new(10, 1, 1, 7)));
        assert_eq!(visible[1].name, "Switch top");
        assert_eq!(visible[1].id, data[0].id);
        assert_eq!(visible[1].address, Some(Ipv4Addr::new(10, 1, 1, 3)));
        assert!(visible.iter().all(|r| r.status == Status::Online));
        panel.import(
            &site(),
            &data,
            "USW Pro 48 PoE 10.1.1.3\nUSW Pro 48 PoE 10.1.1.7",
        );
        assert_eq!(panel.visible(&data).len(), 4);
        panel.link(&data[0], Ipv4Addr::new(10, 1, 1, 7));
        assert_eq!(panel.visible(&data).len(), 3);
        assert_eq!(panel.rows[1].id, data[0].id);
        panel.rows.clear();
        assert!(panel.visible(&data).iter().all(|d| d.address.is_none()));
    }

    #[test]
    fn conflicting_names_sites_or_addresses_cannot_overwrite_live_rows() {
        let mut panel = Devices::default();
        let mut data = [
            device("001122334401", "Switch"),
            device("001122334402", "Switch"),
        ];
        panel.import(&site(), &data, "Switch\tUSW Pro 48 PoE\t10.1.1.7");
        assert_eq!(panel.visible(&data).len(), 3);
        data[1].site = Some("other".into());
        panel.import(&site(), &data, "USW Pro 48 PoE 10.1.1.7 00-11-22-33-44-02");
        assert_eq!(panel.visible(&data).len(), 3);
        assert!(panel.rows[0].id.starts_with("table-"));
        panel.import(
            &site(),
            &data,
            "USW Pro 48 PoE 10.1.1.7 00-11-22-33-44-01\nUSW Pro 48 PoE 10.1.1.8 0011.2233.4401",
        );
        assert!(panel.rows.is_empty());
        panel.import(
            &site(),
            &data,
            "US48P500 10.1.1.7 00-11-22-33-44-01\nUS48P500 10.1.1.7 0011.2233.4402",
        );
        assert!(panel.rows.is_empty());
        data[0].address = Some(Ipv4Addr::new(10, 1, 1, 2));
        panel.import(&site(), &data, "USW Pro 48 PoE 10.1.1.7 001122334401");
        assert!(panel.rows.is_empty());
        assert_eq!(panel.visible(&data)[0].address, data[0].address);
    }
}
