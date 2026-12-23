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

impl HostBook {
    pub(super) fn dismiss(&mut self) {
        if self.open || self.save.is_some() || !self.paste.is_empty() || !self.chosen.is_empty() {
            let filter = std::mem::take(&mut self.filter);
            *self = Self {
                filter,
                ..Default::default()
            };
        }
    }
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
// None marks a contested prefix. Do not fall back to a broader route.
type PrefixTable = HashMap<u32, Option<(usize, usize)>>;
pub(super) struct RouteIndex {
    by_mask: Vec<(u8, PrefixTable)>,
    networks: BTreeMap<String, String>,
}
impl RouteIndex {
    fn build(status: &Status) -> Self {
        let mut masks = BTreeMap::<u8, PrefixTable>::new();
        let mut networks = BTreeMap::new();
        for (peer, p) in status.peers.iter().enumerate() {
            for (idx, net) in p.routes.iter().enumerate() {
                if let Some((base, bits)) = prefix(net) {
                    let entry = masks
                        .entry(bits)
                        .or_default()
                        .entry(u32::from(base) & (u32::MAX << (32 - bits)))
                        .or_insert(Some((peer, idx)));
                    if entry.is_none_or(|(owner, _)| owner != peer)
                        || p.router_id.is_empty()
                        || !p.online
                    {
                        *entry = None;
                        networks.insert(net.clone(), "Route unavailable".into());
                    } else {
                        networks.insert(net.clone(), p.name.clone());
                    }
                }
            }
        }
        Self {
            networks,
            by_mask: masks.into_iter().rev().collect(),
        }
    }
}
type RouteMatch = (u8, Option<(usize, usize)>);
fn longest_match(routes: &RouteIndex, ip: Ipv4Addr) -> Option<RouteMatch> {
    routes.by_mask.iter().find_map(|(bits, table)| {
        let key = u32::from(ip) & (u32::MAX << (32 - bits));
        table.get(&key).map(|&owner| (*bits, owner))
    })
}

fn in_filter(status: &Status, ip: Ipv4Addr, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    let Some((base, bits)) = prefix(filter) else {
        return false;
    };
    let mask = u32::MAX << (32 - bits);
    let routes = status.routes.get_or_init(|| RouteIndex::build(status));
    (u32::from(ip) & mask) == (u32::from(base) & mask)
        && longest_match(routes, ip).is_some_and(|(length, _)| length == bits)
}
pub(super) fn route(status: &Status, ip: Ipv4Addr) -> Option<(&str, &str)> {
    binding(status, ip).map(|(net, p)| (net, p.name.as_str()))
}
pub(super) fn binding(status: &Status, ip: Ipv4Addr) -> Option<(&str, &session::Peer)> {
    if !ip.is_private() {
        return None;
    }
    let routes = status.routes.get_or_init(|| RouteIndex::build(status));
    let (bits, owner) = longest_match(routes, ip)?;
    let (peer, idx) = owner?;
    let router = &status.peers[peer];
    let network = &router.routes[idx];
    if bits < 31 {
        let mask = u32::MAX >> bits;
        let offset = u32::from(ip) & mask;
        if offset == 0 || offset == mask {
            return None;
        }
    }
    Some((network, router))
}

pub(super) fn can_open(status: &Status, value: &str, filter: &str) -> bool {
    let value = value.strip_suffix('.').unwrap_or(value);
    if value.is_empty() {
        return false;
    }
    let addr = value.parse::<std::net::IpAddr>().ok();
    let mut matches = status.peers.iter().filter(|p| {
        if let Some(ip) = addr {
            return p.ip == value || p.addresses.contains(&ip);
        }
        p.name.eq_ignore_ascii_case(value)
            || p.name
                .split_once('.')
                .is_some_and(|(short, _)| short.eq_ignore_ascii_case(value))
    });
    if let Some(peer) = matches.next() {
        return peer.online && !peer.router_id.is_empty() && matches.next().is_none();
    }
    if let Some(std::net::IpAddr::V4(ip)) = addr
        && ip.is_private()
    {
        return route(status, ip).is_some_and(|(net, _)| filter.is_empty() || filter == net);
    }
    false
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
    pub router_id: String,
    pub rows: Vec<Ipv4Addr>,
    pub problem: String,
    pub loading: bool,
}

impl Snapshot {
    pub(super) fn current(&self, status: &Status) -> bool {
        let mut owners = status
            .peers
            .iter()
            .filter(|p| p.routes.contains(&self.network));
        owners
            .next()
            .is_some_and(|p| p.online && p.router_id == self.router_id && p.ip == self.router)
            && owners.next().is_none()
    }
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
    pub(super) fn save_hosts(
        &mut self,
        id: &str,
        edit: &mut Editor,
        ips: impl IntoIterator<Item = Ipv4Addr>,
    ) {
        let mut rows = self.profiles.clone();
        let Some(row) = rows.iter_mut().find(|p| p.id == id) else {
            return;
        };
        let status = &self.nodes[id].status;
        let mut hosts: BTreeSet<_> = row.hosts.iter().copied().collect();
        hosts.extend(ips.into_iter().filter(|ip| route(status, *ip).is_some()));
        if hosts.len() > 256 {
            self.error = "Save up to 256 hosts per account.".into();
            return;
        }
        row.hosts = hosts.into_iter().collect();
        if self.save(rows) {
            edit.book.dismiss();
        }
    }

    pub(super) fn hosts(&mut self, ui: &mut Ui, id: &str, edit: &mut Editor) {
        let status = &self.nodes[id].status;
        let saved = &self.profiles.iter().find(|p| p.id == id).unwrap().hosts;
        let networks = &status
            .routes
            .get_or_init(|| RouteIndex::build(status))
            .networks;
        let book = &mut edit.book;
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
                    .icon(crate::widgets::dropdown_icon)
                    .width(250.)
                    .truncate()
                    .selected_text(if book.filter.is_empty() {
                        format!("All subnets ({})", networks.len())
                    } else {
                        book.filter.clone()
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut book.filter, String::new(), "All subnets");
                        for (cidr, router) in networks {
                            ui.selectable_value(
                                &mut book.filter,
                                cidr.clone(),
                                format!("{cidr}   ·   {router}"),
                            );
                        }
                    });
                if let Some(router) = networks.get(book.filter.as_str()) {
                    label(ui, text(router.as_str(), 13., Weight::Medium, TEXT_2));
                }
            });
        }

        if previous != book.filter {
            edit.target.clear();
            edit.route_confirm = None;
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
                    && peer.online
                    && !peer.router_id.is_empty()
                    && let Ok(client) = status.ip.parse::<Ipv4Addr>()
                    && prefix(&book.filter).is_some()
                {
                    let snapshot = self.nodes[id]
                        .inventory
                        .as_ref()
                        .filter(|s| s.network == book.filter && s.router == peer.ip);
                    ui.horizontal_wrapped(|ui|{
 if Button::new("Read router").busy(snapshot.is_some_and(|v|v.loading)).show(ui).clicked(){request=Some((peer.ip.clone(),peer.router_id.clone(),book.filter.clone()));}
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
                ui.add(crate::widgets::edit(
                    egui::TextEdit::multiline(&mut book.paste)
                        .desired_width(f32::INFINITY)
                        .desired_rows(2)
                        .char_limit(32768)
                        .hint_text("10.20.0.11, 10.20.0.12"),
                ));
                for (cidr, router) in networks {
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
                                        if crate::widgets::checkbox(
                                            ui,
                                            &mut selected,
                                            &ip.to_string(),
                                        )
                                        .changed()
                                        {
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
        if let Some((router, router_id, network)) = request {
            let n = self.nodes.get_mut(id).unwrap();
            let next = n.inventory_id.wrapping_add(1);
            if n.send(json!({"op":"inventory","target":router,"subnet":network,"RouterID":router_id,"RequestID":next})) {
                n.inventory_id=next;
                n.inventory = Some(Snapshot {
                    router_id,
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
                edit.target = ips.first().unwrap().to_string();
                edit.route_confirm = None;
            }
            self.save_hosts(id, edit, ips);
        }
    }
    pub(super) fn saved_list(
        &mut self,
        ui: &mut Ui,
        id: &str,
        edit: &mut Editor,
        entry: egui::Pos2,
    ) {
        let mut forget = None;
        let status = &self.nodes[id].status;
        let saved = &self.profiles.iter().find(|p| p.id == id).unwrap().hosts;
        if saved.is_empty() {
            return;
        }
        let visible: Vec<_> = saved
            .iter()
            .copied()
            .filter(|ip| in_filter(status, *ip, &edit.book.filter))
            .collect();
        if visible.is_empty() {
            return;
        }
        ui.add_space(12.);
        label(
            ui,
            text(
                format!("Saved hosts ({})", visible.len()),
                12.,
                Weight::Semibold,
                TEXT_2,
            ),
        );
        ui.add_space(4.);
        for (idx, ip) in visible.into_iter().enumerate() {
            let matched = route(status, ip);
            if idx > 0 {
                widgets::divider(ui);
            }
            ui.push_id(ip, |ui| {
                let row_rect =
                    Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 32.));
                if ui.rect_contains_pointer(row_rect) {
                    ui.painter()
                        .rect_filled(row_rect.expand2(vec2(4., 0.)), R_SM, HOVER);
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(32.);
                    ui.allocate_ui_with_layout(
                        vec2(138., 28.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            label(ui, mono_text(ip.to_string(), 12.5, TEXT));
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
                            label(ui, text(&detail, 12.5, Weight::Regular, TEXT_2))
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
                            edit.target = ip.to_string();
                            edit.route_confirm = None;
                            ui.scroll_to_rect(
                                Rect::from_min_size(entry, vec2(1., 1.)),
                                Some(Align::Min),
                            );
                        }
                    });
                });
            });
        }
        if let Some(ip) = forget {
            let mut rows = self.profiles.clone();
            if let Some(row) = rows.iter_mut().find(|p| p.id == id) {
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
            addresses: vec![],
            router_id: "test-peer".into(),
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
                    addresses: vec![],
                    router_id: "test-peer".into(),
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
    fn contested_subnet_blocks_fallback_and_recovers_on_next_snapshot() {
        let mut status = Status::default();
        for (id, net) in [
            ("parent", "10.0.0.0/8"),
            ("a", "10.7.0.0/16"),
            ("b", "10.7.0.0/16"),
        ] {
            status.peers.push(session::Peer {
                addresses: vec![],
                router_id: id.into(),
                name: "same".into(),
                ip: String::new(),
                online: true,
                path: String::new(),
                routes: vec![net.into()],
            });
        }
        let ip = "10.7.0.4".parse().unwrap();
        assert!(binding(&status, ip).is_none());
        assert!(!can_open(&status, "10.7.0.4", ""));
        assert_eq!(
            binding(&status, "10.8.0.4".parse().unwrap())
                .unwrap()
                .1
                .router_id,
            "parent"
        );
        let mut peers = status.peers;
        peers.pop();
        let next = Status {
            peers,
            ..Default::default()
        };
        assert_eq!(binding(&next, ip).unwrap().1.router_id, "a");
    }

    #[test]
    fn secondary_ipv6_and_inventory_follow_router_identity() {
        let mut status = Status::default();
        let snapshot = Snapshot {
            network: "10.7.0.0/16".into(),
            router: "100.64.0.2".into(),
            router_id: "r".into(),
            ..Default::default()
        };
        let peer = || session::Peer {
            router_id: "r".into(),
            ip: "100.64.0.2".into(),
            addresses: vec!["fd00::2".parse().unwrap()],
            name: "edge".into(),
            routes: vec![snapshot.network.clone()],
            path: String::new(),
            online: true,
        };
        status.peers.push(peer());
        assert!(snapshot.current(&status));
        assert!(can_open(&status, "fd00:0::2", ""));
        assert!(!can_open(&status, "fd00::3", ""));
        status.peers[0].online = false;
        assert!(!can_open(&status, "fd00::2", ""));
        assert!(!snapshot.current(&status));
        status.peers[0].online = true;
        status.peers[0].router_id = "replacement".into();
        assert!(!snapshot.current(&status));
        status.peers.push(peer());
        assert!(!snapshot.current(&status));
        assert!(!can_open(&status, "fd00::2", ""));
    }
    #[test]
    fn offline_router_blocks_only_its_prefix_until_recovery() {
        let mut status = Status::default();
        for (ip, net, online) in [
            ("100.64.0.1", "10.0.0.0/8", true),
            ("100.64.0.2", "10.7.0.0/16", false),
        ] {
            status.peers.push(session::Peer {
                addresses: vec![],
                router_id: ip.into(),
                name: if online { "edge.one" } else { "edge.two" }.into(),
                ip: ip.into(),
                online,
                path: String::new(),
                routes: vec![net.into()],
            });
        }
        let saved = "10.7.0.4".parse().unwrap();
        assert!(in_filter(&status, saved, "10.7.0.0/16"));
        assert!(!in_filter(&status, saved, "10.0.0.0/8"));
        assert!(!in_filter(&status, saved, "10.8.0.0/16"));
        assert!(route(&status, saved).is_none());
        assert!(can_open(&status, "10.8.0.4", ""));
        assert!(can_open(&status, "EDGE.ONE.", ""));
        for target in ["10.7.0.4", "100.64.0.2", "edge.two", "edge", "unknown"] {
            assert!(!can_open(&status, target, ""), "{target}");
        }
        let mut peers = status.peers;
        peers[1].online = true;
        let next = Status {
            peers,
            ..Default::default()
        };
        assert!(can_open(&next, "10.7.0.4", "10.7.0.0/16"));
        assert!(can_open(&next, "100.64.0.2", ""));
        assert!(!can_open(&next, "edge", ""));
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
        let mut panel = Panel::default();
        panel.nodes.insert(profile.id.clone(), Node::default());
        panel.nodes.insert("another".into(), Node::default());
        panel.select(&profile.id);
        let edit = panel
            .nodes
            .get_mut(&profile.id)
            .unwrap()
            .editor
            .as_mut()
            .unwrap();
        edit.target = "10.1.2.3".into();
        edit.book.chosen.insert("10.1.2.3".parse().unwrap());
        edit.book.open = true;
        panel.select("another");
        let other = panel.nodes["another"].editor.as_ref().unwrap();
        assert!(other.target.is_empty() && other.book.chosen.is_empty() && !other.book.open);
        assert_eq!(
            panel.nodes[&profile.id].editor.as_ref().unwrap().target,
            "10.1.2.3"
        );
    }
}
