use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    net::Ipv4Addr,
};

#[derive(Default, PartialEq, Clone, Copy)]
pub(super) enum ViewMode {
    #[default]
    Routes,
    Peers,
    Traffic,
}

#[derive(Default)]
pub(super) struct HostBook {
    pub open: bool,
    pub save: Option<Ipv4Addr>,
    pub(super) paste: String,
    chosen: BTreeSet<Ipv4Addr>,
    pub(super) filter: String,
}

fn prefix(value: &str) -> Option<(Ipv4Addr, u8)> {
    let (ip, bits) = value.split_once('/')?;
    let ip = ip.parse::<Ipv4Addr>().ok()?;
    let bits = bits.parse::<u8>().ok()?;
    let minimum = match ip.octets() {
        [10, ..] => 8,
        [172, 16..=31, ..] => 12,
        [192, 168, ..] => 16,
        _ => return None,
    };
    (minimum..=32).contains(&bits).then_some((ip, bits))
}
// A Status is replaced wholesale for every helper update. Keep references
// as offsets into that one snapshot so no index can survive a route change.
type PrefixTable = HashMap<u32, (usize, usize)>;
pub(super) struct RouteIndex {
    by_mask: Vec<(u8, PrefixTable)>,
}
impl RouteIndex {
    fn build(status: &Status) -> Self {
        let mut masks = BTreeMap::new();
        for (peer, p) in status.peers.iter().enumerate() {
            for (idx, net) in p.routes.iter().enumerate() {
                if let Some((base, bits)) = prefix(net) {
                    masks
                        .entry(bits)
                        .or_insert_with(HashMap::new)
                        .insert(u32::from(base) & (u32::MAX << (32 - bits)), (peer, idx));
                }
            }
        }
        Self {
            by_mask: masks.into_iter().rev().collect(),
        }
    }
}
pub(super) fn route(status: &Status, ip: Ipv4Addr) -> Option<(&str, &str)> {
    if !ip.is_private() {
        return None;
    }
    let routes = status.routes.get_or_init(|| RouteIndex::build(status));
    let (bits, peer, idx) = routes.by_mask.iter().find_map(|(bits, table)| {
        let key = u32::from(ip) & (u32::MAX << (32 - bits));
        table.get(&key).map(|&(peer, idx)| (*bits, peer, idx))
    })?;
    let router = &status.peers[peer];
    let network = &router.routes[idx];
    if bits < 31 {
        let mask = u32::MAX >> bits;
        let offset = u32::from(ip) & mask;
        if offset == 0 || offset == mask {
            return None;
        }
    }
    Some((network, &router.name))
}

pub(super) fn can_open(status: &Status, value: &str, filter: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    if let Ok(ip) = value.parse::<Ipv4Addr>() {
        return route(status, ip).is_some_and(|(net, _)| filter.is_empty() || filter == net)
            || status.peers.iter().any(|p| p.ip == value);
    }
    true
}

fn pasted(s: &str) -> impl Iterator<Item = Ipv4Addr> + '_ {
    s.lines()
        .filter(|line| {
            !line.to_ascii_lowercase().contains("incomplete")
                && !line.trim_start().starts_with("Interface:")
        })
        .flat_map(|line| line.split(|c: char| c.is_whitespace() || ",;()[]\"".contains(c)))
        .filter_map(|v| v.parse().ok())
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub network: String,
    pub router: String,
    pub rows: Vec<Ipv4Addr>,
    pub problem: String,
    pub loading: bool,
}

fn cluster_rows(input: &str) -> Option<BTreeMap<Ipv4Addr, String>> {
    let json: serde_json::Value = serde_json::from_str(input).ok()?;
    let nodes = json.get("data").unwrap_or(&json).as_array()?;
    Some(
        nodes
            .iter()
            .filter_map(|row| {
                if row.get("type")?.as_str()? != "node" {
                    return None;
                }
                let ip = row.get("ip")?.as_str()?.parse().ok()?;
                let name: String = row
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Node")
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(80)
                    .collect();
                Some((ip, format!("Proxmox · {name}")))
            })
            .collect(),
    )
}

impl Panel {
    pub(super) fn save_hosts(&mut self, ips: impl IntoIterator<Item = Ipv4Addr>) {
        let mut rows = self.profiles.clone();
        let Some(row) = rows.iter_mut().find(|p| p.id == self.selected) else {
            return;
        };
        let status = &self.nodes[&self.selected].status;
        let mut hosts: BTreeSet<_> = row.hosts.iter().copied().collect();
        hosts.extend(ips.into_iter().filter(|ip| route(status, *ip).is_some()));
        if hosts.len() > 256 {
            self.error = "Save up to 256 hosts per account.".into();
            return;
        }
        row.hosts = hosts.into_iter().collect();
        if self.save(rows) {
            self.book = HostBook::default();
        }
    }

    pub(super) fn hosts(&mut self, ui: &mut Ui) {
        let status = &self.nodes[&self.selected].status;
        let saved = &self
            .profiles
            .iter()
            .find(|p| p.id == self.selected)
            .unwrap()
            .hosts;
        let networks: BTreeMap<_, _> = status
            .peers
            .iter()
            .flat_map(|p| {
                p.routes
                    .iter()
                    .filter(|s| prefix(s).is_some())
                    .map(move |s| (s.as_str(), p.name.as_str()))
            })
            .collect();
        let book = &mut self.book;
        let previous = book.filter.clone();
        if !networks.contains_key(book.filter.as_str()) {
            book.filter.clear();
        }
        if networks.is_empty() {
            description(
                ui,
                "No private IPv4 subnets advertised. Peer shortcuts are still available.",
            );
        } else {
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("private-subnet")
                    .width(250.)
                    .truncate()
                    .selected_text(if book.filter.is_empty() {
                        format!("All subnets ({})", networks.len())
                    } else {
                        book.filter.clone()
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut book.filter, String::new(), "All subnets");
                        for (cidr, router) in &networks {
                            ui.selectable_value(
                                &mut book.filter,
                                (*cidr).to_string(),
                                format!("{cidr}   ·   {router}"),
                            );
                        }
                    });
                if let Some(router) = networks.get(book.filter.as_str()) {
                    label(ui, text(*router, 13., Weight::Medium, TEXT_2));
                }
            });
        }

        if previous != book.filter {
            self.target.clear();
            self.route_confirm = None;
            book.chosen.clear();
        }
        let mut import = None;
        let mut request = None;
        if book.open {
            card(ui, |ui| {
                let mut candidates = BTreeMap::new();
                let matches: Vec<_> = status
                    .peers
                    .iter()
                    .filter(|p| p.routes.iter().any(|net| net == &book.filter))
                    .collect();
                if let [peer] = matches.as_slice()
                    && let Ok(client) = status.ip.parse::<Ipv4Addr>()
                    && prefix(&book.filter).is_some()
                {
                    let snapshot = self.nodes[&self.selected]
                        .inventory
                        .as_ref()
                        .filter(|s| s.network == book.filter && s.router == peer.ip);
                    ui.horizontal_wrapped(|ui|{
 if Button::new("Read router").busy(snapshot.is_some_and(|v|v.loading)).show(ui).clicked(){request=Some((peer.ip.clone(),book.filter.clone()));}
 if Button::ghost("Copy Linux command").tooltip("Run beside waypoint-tailnets on the selected subnet router. Shares its neighbor cache with this device for ten minutes.").show(ui).clicked(){
 ui.ctx().copy_text(format!("./waypoint-tailnets --share-neighbors {client} {}",book.filter));
 }
 });
                    if let Some(s) = snapshot {
                        if !s.problem.is_empty() {
                            description(ui, &s.problem);
                        } else if !s.loading {
                            description(
                                ui,
                                &format!(
                                    "{} cached addresses. Entries can be stale.",
                                    s.rows.len()
                                ),
                            );
                            for &ip in &s.rows {
                                candidates.insert(ip, format!("Cached · {}", peer.name));
                            }
                        }
                    } else {
                        description(
                            ui,
                            "Run the helper on the Linux subnet router, then choose Read router.",
                        );
                    }
                } else {
                    description(
                        ui,
                        "Choose one subnet above to read its Linux router’s neighbor cache.",
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    label(
                        ui,
                        text(
                            "Or paste IPs, leases, ARP or Proxmox JSON",
                            12.,
                            Weight::Medium,
                            TEXT_2,
                        ),
                    );
                    if Button::ghost("Copy Proxmox command")
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                    {
                        ui.ctx()
                            .copy_text("pvesh get /cluster/status --output-format json".into());
                    }
                });
                ui.add(
                    egui::TextEdit::multiline(&mut book.paste)
                        .desired_width(f32::INFINITY)
                        .desired_rows(2)
                        .char_limit(32768)
                        .hint_text("10.20.0.11, 10.20.0.12"),
                );
                for (&cidr, router) in &networks {
                    if let Some((ip, 32)) = prefix(cidr) {
                        candidates
                            .entry(ip)
                            .or_insert_with(|| format!("Host route · {router}"));
                    }
                }
                if book.paste.trim_start().starts_with(['[', '{']) {
                    if let Some(rows) = cluster_rows(&book.paste) {
                        if rows.is_empty() {
                            description(ui, "This export contains no node IPs.");
                        }
                        candidates.extend(rows);
                    } else {
                        description(ui, "Paste complete cluster status JSON.");
                    }
                } else {
                    for ip in pasted(&book.paste) {
                        candidates.entry(ip).or_insert_with(|| "Pasted".into());
                    }
                }
                candidates.retain(|ip, _| {
                    !saved.contains(ip)
                        && route(status, *ip)
                            .is_some_and(|(cidr, _)| book.filter.is_empty() || cidr == book.filter)
                });
                book.chosen.retain(|ip| candidates.contains_key(ip));
                if candidates.is_empty() {
                    description(ui, "No new IPs match the selected routes.");
                } else {
                    let items: Vec<_> = candidates.iter().collect();
                    ScrollArea::vertical()
                        .id_salt("import-hosts")
                        .max_height(170.)
                        .show_rows(ui, 25., items.len(), |ui, range| {
                            for i in range {
                                let (&ip, source) = items[i];
                                ui.push_id(ip, |ui| {
                                    ui.horizontal(|ui| {
                                        let mut selected = book.chosen.contains(&ip);
                                        if ui.checkbox(&mut selected, ip.to_string()).changed() {
                                            if selected {
                                                book.chosen.insert(ip);
                                            } else {
                                                book.chosen.remove(&ip);
                                            }
                                        }
                                        label(ui, text(source, 12., Weight::Regular, TEXT_2))
                                            .on_hover_text(source);
                                    })
                                });
                            }
                        });
                    ui.horizontal_wrapped(|ui| {
                        if Button::primary(&format!("Save selected ({})", book.chosen.len()))
                            .enabled(!book.chosen.is_empty())
                            .show(ui)
                            .clicked()
                        {
                            import = Some(book.chosen.clone());
                        }
                        if Button::ghost("Select all").show(ui).clicked() {
                            book.chosen = candidates.keys().copied().collect();
                        }
                        if Button::ghost("Clear").show(ui).clicked() {
                            book.chosen.clear();
                        }
                    });
                }
            });
        }
        if let Some((router, network)) = request {
            let n = self.nodes.get_mut(&self.selected).unwrap();
            if n.send(json!({"op":"inventory","target":router,"subnet":network})) {
                n.inventory = Some(Snapshot {
                    router,
                    network,
                    loading: true,
                    ..Default::default()
                });
                book.chosen.clear();
            }
        }
        if let Some(ips) = import {
            if ips.len() == 1 {
                self.target = ips.first().unwrap().to_string();
                self.route_confirm = None;
            }
            self.save_hosts(ips);
        }
    }
    pub(super) fn saved_list(&mut self, ui: &mut Ui, entry: egui::Pos2) {
        let mut forget = None;
        let status = &self.nodes[&self.selected].status;
        let saved = &self
            .profiles
            .iter()
            .find(|p| p.id == self.selected)
            .unwrap()
            .hosts;
        if saved.is_empty() {
            return;
        }
        ui.add_space(10.);
        label(ui, text("Saved hosts", 14., Weight::Semibold, TEXT));
        for &ip in saved {
            let matched = route(status, ip);
            if !self.book.filter.is_empty()
                && matched.is_none_or(|(net, _)| net != self.book.filter)
            {
                continue;
            }
            widgets::divider(ui);
            ui.push_id(ip, |ui| {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(126., 28.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            label(ui, mono_text(ip.to_string(), 13., TEXT));
                        },
                    );
                    let detail = matched.map_or_else(
                        || "No route".to_owned(),
                        |(net, router)| format!("{net}  ·  {router}"),
                    );
                    ui.allocate_ui_with_layout(
                        vec2((ui.available_width() - 150.).max(80.), 28.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            label(ui, text(&detail, 12., Weight::Regular, TEXT_2))
                                .on_hover_text(detail);
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Button::ghost("Forget")
                            .size(Size::Small)
                            .tooltip("Remove from this account’s saved list only")
                            .show(ui)
                            .clicked()
                        {
                            forget = Some(ip);
                        }
                        if Button::new("Use")
                            .enabled(matched.is_some())
                            .size(Size::Small)
                            .show(ui)
                            .clicked()
                        {
                            self.target = ip.to_string();
                            self.route_confirm = None;
                            ui.scroll_to_rect(
                                Rect::from_min_size(entry, vec2(1., 1.)),
                                Some(Align::Min),
                            );
                        }
                    });
                })
            });
        }
        if let Some(ip) = forget {
            let mut rows = self.profiles.clone();
            if let Some(row) = rows.iter_mut().find(|p| p.id == self.selected) {
                row.hosts.retain(|v| *v != ip);
                self.save(rows);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_matches_only_routed_unicast_hosts() {
        let mut status = Status::default();
        status.peers.push(session::Peer {
            name: "router".into(),
            ip: "100.64.0.1".into(),
            online: true,
            path: String::new(),
            routes: vec![
                "0.0.0.0/0".into(),
                "10.0.0.0/8".into(),
                "10.42.1.0/24".into(),
                "192.168.1.44/32".into(),
            ],
        });
        let ips=pasted("Interface: 10.42.1.1\n10.42.1.23  aa-bb-cc-dd-ee-ff dynamic\n(10.42.1.24) incomplete\n10.42.1.0,10.42.1.255,192.168.1.44,8.8.8.8,172.16.2.5").filter(|ip|route(&status,*ip).is_some()).map(|v|v.to_string()).collect::<Vec<_>>();
        assert_eq!(ips, ["10.42.1.23", "192.168.1.44"]);
        assert!(!can_open(&status, "10.42.1.23", "10.0.0.0/8"));
        assert!(can_open(&status, "10.42.1.23", "10.42.1.0/24"));
        let status = Status::default();
        assert!(!can_open(&status, "10.42.1.23", ""));
    }
    #[test]
    fn route_index_follows_each_status_snapshot() {
        let ip = "10.2.3.4".parse().unwrap();
        for (base, name) in [("10.2.3.0/24", "east"), ("10.2.0.0/16", "west")] {
            let mut status = Status::default();
            for (route, router) in [(base, name), ("10.0.0.0/8", "other")] {
                status.peers.push(session::Peer {
                    name: router.into(),
                    ip: String::new(),
                    online: true,
                    path: String::new(),
                    routes: vec![route.into()],
                });
            }
            assert_eq!(route(&status, ip), Some((base, name)));
            assert_eq!(
                route(&status, "10.9.8.7".parse().unwrap()),
                Some(("10.0.0.0/8", "other"))
            );
        }
    }

    #[test]
    fn cluster_import_uses_only_reported_nodes() {
        let input = r#"{"data":[{"type":"cluster","name":"prod"},{"type":"node","name":"pve1","ip":"10.20.1.8"},{"type":"node","name":"pve2"},{"type":"vm","ip":"10.20.1.9"}]}"#;
        let rows = cluster_rows(input).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows.values().next().unwrap(), "Proxmox · pve1");
    }
    #[test]
    fn old_accounts_and_selection_changes() {
        let profile: Profile = serde_json::from_str(
            r#"{"id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","auto":true,"name":"Office"}"#,
        )
        .unwrap();
        assert!(profile.hosts.is_empty());
        let mut panel = Panel {
            target: "10.1.2.3".into(),
            ..Default::default()
        };
        panel.book.chosen.insert("10.1.2.3".parse().unwrap());
        panel.book.open = true;
        panel.select("another");
        assert!(panel.target.is_empty() && panel.book.chosen.is_empty() && !panel.book.open);
    }
}
