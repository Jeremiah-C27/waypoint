//! The map and table share a stable ifIndex selection. A displayed jack
//! number is just a label derived from the agent's name, never an SNMP key.
mod faceplate;
mod groups;
mod table;
mod unifi;

use super::*;
use crate::network::snmp::{Counter, Delta, LagNotice, Port};

#[derive(Default)]
pub(super) struct View {
    unifi: unifi::Lookup,
    selected: Option<u32>,
    search: String,
    filter: Filter,
    switching: bool,
    watching_subset: bool,
    vlan_choice: Option<u16>,
    sort: table::Sort,
    reverse: bool,
    scroll_to_details: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Up,
    Down,
    Disabled,
    Issues,
    Access,
    AllVlans,
    Trunk,
    Lag,
    Lacp,
    Slots,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinkState {
    Up,
    Down,
    Disabled,
    Unknown,
    Missing,
}

impl LinkState {
    fn from(r: &Reading) -> Self {
        if r.error.is_some() {
            return Self::Missing;
        }
        match &r.last {
            Some(p) if p.admin == Some(2) => Self::Disabled,
            Some(p) if p.is_up() => Self::Up,
            Some(p) if matches!(p.oper, Some(2 | 6 | 7)) => Self::Down,
            _ => Self::Unknown,
        }
    }
    fn color(self) -> Color32 {
        match self {
            Self::Up => SUCCESS,
            Self::Down => TEXT_2,
            Self::Disabled => rgb(149, 145, 171),
            Self::Unknown => WARNING,
            Self::Missing => DANGER,
        }
    }
}

fn loss(r: &Reading) -> bool {
    r.delta.as_ref().is_some_and(Delta::has_loss)
}

fn live(r: &Reading) -> Option<&Port> {
    r.last.as_ref().filter(|_| r.error.is_none())
}

fn state_text(r: &Reading) -> &'static str {
    live(r).map_or("Unavailable", Port::status)
}

fn rate(r: &Reading, direction: usize) -> Option<f32> {
    live(r).filter(|p| p.is_up())?;
    r.delta.as_ref()?.mbps[direction]
}

fn link_speed(r: &Reading) -> Option<u64> {
    live(r).filter(|p| p.is_up())?.speed
}

fn speed_text(bps: u64) -> String {
    if bps < 1_000_000 {
        format_rate(bps as f32 / 1e6)
    } else {
        speed((bps / 1_000_000) as u32)
    }
}

fn group(kind: Option<u32>) -> &'static str {
    match kind {
        Some(6 | 62 | 69 | 117) => "Ethernet",
        Some(24) => "Loopback",
        Some(53) => "Virtual",
        Some(71) => "Wi-Fi",
        Some(131) => "Tunnel",
        Some(135 | 136) => "VLAN",
        Some(161) => "LAG",
        Some(209) => "Bridge",
        _ => "Interface",
    }
}

fn physical(port: &Port) -> bool {
    port.is_physical()
}

fn identifier(name: &str) -> Option<u32> {
    let name = name.trim();
    let start = name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    name[start..].parse().ok()
}

fn vlan_list(ids: &[u16]) -> String {
    let mut ranges = Vec::new();
    let mut remaining = ids;
    while let Some((&first, rest)) = remaining.split_first() {
        let mut last = first;
        remaining = rest;
        while let Some((&next, others)) = remaining.split_first() {
            if last.checked_add(1) != Some(next) {
                break;
            }
            last = next;
            remaining = others;
        }
        ranges.push(if last == first {
            first.to_string()
        } else {
            format!("{first}–{last}")
        });
    }
    ranges.join(", ")
}

fn tagged(p: &Port) -> String {
    if !p.details.vlans.tagged.is_empty() {
        vlan_list(&p.details.vlans.tagged)
    } else if p.details.vlans.complete {
        "None".into()
    } else {
        "—".into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Tagged,
    Untagged,
    Ingress,
}

impl Mark {
    fn color(self) -> Color32 {
        match self {
            Self::Tagged => ACCENT_TEXT,
            Self::Untagged => SUCCESS,
            Self::Ingress => WARNING,
        }
    }
}

// PVID classifies ingress. It does not prove how the port transmits a VLAN.
fn mark(p: &Port, id: u16) -> Option<Mark> {
    let d = &p.details;
    if d.vlans.tagged.contains(&id) {
        Some(Mark::Tagged)
    } else if d.vlans.untagged.contains(&id) {
        Some(Mark::Untagged)
    } else {
        (d.pvid == Some(id)).then_some(Mark::Ingress)
    }
}

fn observations(p: &Port) -> Vec<String> {
    let d = &p.details;
    let mut facts = Vec::new();
    if let Some(mode) = d.mode() {
        facts.push(mode.into());
    }
    if let Some(vlan) = d.pvid {
        facts.push(format!("PVID {vlan}"));
    }
    if !d.vlans.untagged.is_empty() {
        facts.push(format!("Untagged {}", vlan_list(&d.vlans.untagged)));
    }
    if !d.vlans.tagged.is_empty() {
        facts.push(format!("Tagged {}", tagged(p)));
    }
    if d.vlans.all_reported() {
        facts.push(format!("All {} reported VLANs", d.vlans.reported));
    }
    if let Some(lag) = p.aggregation() {
        facts.push(lag.into());
    }
    if let Some(group) = d.lag.group {
        facts.push(format!("Group ifIndex {group}"));
    }
    if let Some(reason) = d.lag.notice {
        facts.push(reason.explanation().to_owned());
    }
    if let Some(source) = d.lag.source {
        facts.push(source.label().into());
    }
    facts
}

fn tooltip(r: &Reading) -> String {
    let mut text = format!("ifIndex {}  ·  {}", r.index, state_text(r));
    if let Some(p) = &r.last {
        text = format!("{}\n{text}", p.label());
        if !p.alias.is_empty() {
            text.push_str(&format!("\n{}", p.alias));
        }
    }
    if let Some(problem) = r.error {
        text.push_str(&format!("\n{}", problem.message()));
        return text;
    }
    if let Some(speed) = link_speed(r) {
        text.push_str(&format!("\n{}", speed_text(speed)));
    }
    if let Some(p) = live(r) {
        for fact in observations(p) {
            text.push('\n');
            text.extend(fact.chars().take(180));
        }
    }
    if let [Some(rx), Some(tx)] = [rate(r, 0), rate(r, 1)] {
        text.push_str(&format!(
            "\nIn {}  ·  Out {}",
            format_rate(rx),
            format_rate(tx)
        ));
    }
    if loss(r) {
        text.push_str("\nNew errors or discards");
    }
    text
}

impl View {
    pub(super) fn lock_inputs(&mut self) {
        self.unifi = Default::default();
    }

    pub(super) fn new_session(&mut self) {
        *self = Self {
            switching: self.switching,
            ..Self::default()
        };
    }

    pub(super) fn switch_view(&mut self, switching: bool) {
        if switching != self.switching {
            self.unifi.highlight.clear();
            self.switching = switching;
            self.filter = Filter::All;
            self.sort = table::Sort::Jack;
            self.reverse = false;
            self.vlan_choice = None;
        }
    }

    pub(super) fn matching_port<'a>(list: &'a [Reading], port: &Port) -> Option<&'a Port> {
        list.iter().filter_map(live).find(|row| {
            row.index == port.index
                && row.name == port.name
                && row.description == port.description
                && row.details.mac == port.details.mac
        })
    }

    pub(super) fn reveal(&mut self, port: &Port, vlan: Option<u16>) {
        self.switch_view(true);
        self.unifi.highlight.clear();
        self.filter = Filter::All;
        self.search.clear();
        self.vlan_choice = vlan.filter(|&id| mark(port, id).is_some());
        self.selected = Some(port.index);
        // The lookup card disappears next frame. Its old height would put
        // the selected jack above the viewport if we scrolled to the details.
        self.scroll_to_details = false;
    }

    fn select(&mut self, index: u32, from_list: bool) {
        self.selected = (self.selected != Some(index)).then_some(index);
        self.scroll_to_details = from_list && self.selected.is_some();
    }

    fn matches(&self, r: &Reading, query: &str) -> bool {
        let state = LinkState::from(r);
        if !self.unifi.highlight.is_empty() && !self.unifi.highlight.contains(&r.index) {
            return false;
        }
        let details = live(r).map(|p| &p.details);
        if let Some(id) = self.vlan_choice
            && !details.is_some_and(|d| d.pvid == Some(id) || d.vlans.contains(id))
        {
            return false;
        }
        let include = match self.filter {
            Filter::AllVlans => details.is_some_and(|d| d.vlans.all_reported()),
            Filter::Trunk => details.is_some_and(|d| d.mode() == Some("Trunk")),
            Filter::Access => details.is_some_and(|d| d.mode() == Some("Access")),
            Filter::Lag => live(r).is_some_and(|p| p.lag_index().is_some()),
            Filter::Lacp => details.is_some_and(|d| d.lag.lacp()),
            Filter::Slots => live(r).is_some_and(Port::unconfirmed_slot),
            Filter::All => true,
            Filter::Up => state == LinkState::Up,
            Filter::Down => state == LinkState::Down,
            Filter::Disabled => state == LinkState::Disabled,
            Filter::Issues => {
                r.needs_attention(!self.watching_subset)
                    || matches!(state, LinkState::Unknown | LinkState::Missing)
                    || (self.switching
                        && live(r).is_some_and(|p| {
                            let lag = p.details.lag;
                            lag.notice.is_some_and(LagNotice::conflict)
                                || lag.inactive
                                || (lag.lacp() && !p.lacp_forwarding())
                        }))
            }
        };
        if !include || query.is_empty() {
            return include;
        }
        if let Ok(n) = query.parse::<u32>() {
            return n == r.index || r.last.as_ref().and_then(|p| identifier(p.label())) == Some(n);
        }
        if let Some(n) = query
            .strip_prefix("vlan")
            .and_then(|q| q.trim().parse::<u16>().ok())
        {
            return live(r).is_some_and(|p| {
                p.details.pvid == Some(n)
                    || p.details.vlans.contains(n)
                    || (p.details.kind == Some(135) && identifier(p.label()) == Some(n.into()))
            });
        }
        match query {
            "trunk" | "access" => {
                return details
                    .and_then(|d| d.mode())
                    .is_some_and(|m| m.eq_ignore_ascii_case(query));
            }
            "lacp" => return details.is_some_and(|d| d.lag.lacp()),
            "lag" => return live(r).is_some_and(|p| p.lag_index().is_some()),
            "slots" => return live(r).is_some_and(Port::unconfirmed_slot),
            "tagged" => return details.is_some_and(|d| !d.vlans.tagged.is_empty()),
            _ => {}
        }
        if let Some(group) = query
            .strip_prefix("lag ")
            .and_then(|s| s.trim().parse().ok())
        {
            return live(r).and_then(Port::lag_index) == Some(group);
        }
        if let Some(index) = query.strip_prefix("ifindex") {
            return index.trim().parse::<u32>().ok() == Some(r.index);
        }
        r.last.as_ref().is_some_and(|p| {
            [&p.name, &p.description, &p.alias]
                .iter()
                .any(|s| s.to_lowercase().contains(query))
                || group(p.details.kind).to_lowercase().contains(query)
                || p.details
                    .pvid
                    .is_some_and(|id| format!("vlan {id}").contains(query))
        })
    }

    pub(super) fn show(&mut self, ui: &mut Ui, state: &Status) {
        self.watching_subset = !state.all;
        if self
            .selected
            .is_some_and(|i| !state.ports.iter().any(|p| p.index == i))
        {
            self.selected = None;
        }
        if state.ports.len() == 1 && !state.all {
            card(ui, |ui| port_card(ui, &state.ports[0]));
            return;
        }
        self.faceplate(ui, state);
        self.unifi_lookup(ui, state);
        if let Some(r) = state.ports.iter().find(|r| Some(r.index) == self.selected) {
            let rect = ui
                .push_id(("details", r.index), |ui| {
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            label(ui, text("Port details", 12., Weight::Semibold, ACCENT_TEXT));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if Button::ghost("Close")
                                    .icon(Icon::Close)
                                    .size(Size::Small)
                                    .show(ui)
                                    .clicked()
                                {
                                    self.selected = None;
                                }
                            });
                        });
                        port_card(ui, r);
                    });
                })
                .response
                .rect;
            if std::mem::take(&mut self.scroll_to_details) {
                ui.scroll_to_rect(rect, Some(Align::Min));
            }
        }
        self.table(ui, state);
    }
}

pub(super) fn duration(ticks: u32) -> String {
    let minutes = ticks / 6000;
    if minutes >= 1440 {
        format!("{}d {}h", minutes / 1440, (minutes % 1440) / 60)
    } else if minutes >= 60 {
        format!("{}h {}m", minutes / 60, minutes % 60)
    } else if minutes > 0 {
        format!("{minutes}m {}s", (ticks / 100) % 60)
    } else {
        format!("{}s", ticks / 100)
    }
}

pub(super) fn details(ui: &mut Ui, p: &Port) {
    let mut entries = Vec::new();
    if p.is_aggregate() {
        entries.push("Aggregate interface".into());
    } else if let Some(kind) = p.details.kind {
        entries.push(format!("{} ({kind})", group(Some(kind))));
    }
    let info = &p.details;
    ui.horizontal_wrapped(|ui| {
        if let Some(mode) = info.mode() {
            pill(ui, mode, ACCENT_TEXT, false);
        }
        if let Some(lag) = p.aggregation() {
            pill(
                ui,
                lag,
                if p.lacp_forwarding() {
                    SUCCESS
                } else if info.lag.lacp()
                    || info.lag.notice.is_some_and(LagNotice::conflict)
                    || info.lag.inactive
                {
                    WARNING
                } else {
                    TEXT_2
                },
                true,
            );
        }
        if let Some(group) = info.lag.group {
            description(
                ui,
                &format!("Group ifIndex {group} · {} members", info.lag.member_count),
            );
        }
        if let Some(source) = info.lag.source {
            description(ui, source.label());
        }
        if let Some(pvid) = info.pvid {
            let caption = if info.vlans.untagged.contains(&pvid) {
                "Native / PVID"
            } else {
                "Ingress PVID"
            };
            description(ui, &format!("{caption} {pvid}"));
        }
    });
    let vlans = &info.vlans;
    if !vlans.untagged.is_empty() {
        description(
            ui,
            &format!("Untagged VLANs  {}", vlan_list(&vlans.untagged)),
        );
    }
    if vlans.complete || !vlans.tagged.is_empty() {
        description(ui, &format!("Tagged VLANs  {}", tagged(p)));
    }
    if vlans.all_reported() {
        description(
            ui,
            "This port carries every reported VLAN. Confirm Allow All in the controller before adding a new VLAN.",
        );
    }
    if vlans.configured {
        description(
            ui,
            "The switch supplied configured VLAN membership. Current forwarding membership is unavailable.",
        );
    }
    if let Some(id) = vlans.via_group {
        description(
            ui,
            &format!("VLAN membership comes from the aggregate interface (ifIndex {id})."),
        );
    }
    if vlans.reported > 0 && !vlans.complete {
        description(
            ui,
            "The VLAN table is incomplete. Some tags may be missing.",
        );
    }
    if info.mode().is_none() && info.pvid.is_some() {
        description(
            ui,
            "PVID identifies incoming untagged traffic. It cannot establish trunk or access mode alone.",
        );
    }
    if let Some(reason) = info.lag.notice {
        description(ui, reason.explanation());
    } else if p.is_aggregate() {
        if info.lag_members.is_empty() {
            description(
                ui,
                "SNMP reported this aggregate interface without a member list. It may be an unused slot.",
            );
        } else {
            description(
                ui,
                &format!(
                    "Member ifIndexes  {}",
                    info.lag_members
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        }
    } else if info.lag.inactive {
        description(
            ui,
            "This port is assigned to the group. Active participation is unconfirmed.",
        );
    } else if info.lag.group.is_some() && !info.lag.lacp() {
        description(
            ui,
            "The port belongs to an aggregate. The switch did not confirm LACP.",
        );
    }
    if info.lag.lacp() && !p.lacp_forwarding() {
        description(
            ui,
            "LACP is visible, but the switch has not confirmed a synchronized forwarding link.",
        );
    }

    if let Some(mtu) = p.details.mtu {
        entries.push(format!("MTU {mtu}"));
    }
    if let Some(duplex) = p.details.duplex
        && p.is_up()
    {
        entries.push(format!("{duplex} duplex"));
    }
    if let Some(mac) = p.details.mac {
        entries.push(mac.map(|b| format!("{b:02X}")).join(":"));
    }
    if let (Some(t), Some(last)) = (p.uptime, p.last_change)
        && last > 0
        && last <= t
    {
        entries.push(format!("Link state changed {} ago", duration(t - last)));
    }
    if !entries.is_empty() {
        description(ui, &entries.join("  ·  "));
    }
}

pub(super) fn counter_details(ui: &mut Ui, p: &Port, i: usize, delta: Option<&Delta>) {
    let mut parts = Vec::new();
    if p.is_up()
        && let (Some(rate), Some(speed)) = (delta.and_then(|d| d.mbps[i]), p.speed)
    {
        parts.push(format!("{} utilization", utilization(rate, speed)));
    }
    if let Some(n) = p.octets[i] {
        let n = match n {
            Counter::High(total) => format!("{total} B"),
            Counter::Low(total) => format!("{total} B (32-bit)"),
        };
        parts.push(n);
    }
    if !parts.is_empty() {
        description(ui, &parts.join("  ·  "));
    }
}

fn utilization(mbps: f32, bits_per_sec: u64) -> String {
    format_pct(mbps * 1e6 * 100. / bits_per_sec as f32)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn graph_utilization_uses_percent_not_fraction() {
        assert_eq!(utilization(250., 1_000_000_000), "25%");
        assert_eq!(utilization(10.8, 1_000_000_000), "1.1%");
    }

    pub(super) fn sample(index: u32, name: &str) -> Reading {
        let mut port = crate::network::snmp::tests::baseline();
        port.index = index;
        port.name = name.into();
        port.details.kind = Some(6);
        port.details.pvid = Some(100);
        port.alias = "Entrance".into();
        Reading {
            index,
            last: Some(port),
            error: None,
            delta: None,
            samples: Default::default(),
        }
    }

    #[test]
    fn a_cable_lookup_reveals_only_the_live_interface_and_resets_filters() {
        let mut view = View {
            switching: true,
            selected: Some(101),
            search: "printer".into(),
            filter: Filter::Access,
            vlan_choice: Some(10),
            ..View::default()
        };
        let mut list = [sample(101, "Gi0/1"), sample(102, "Gi0/2")];
        let port = list[0].last.clone().unwrap();
        let target = View::matching_port(&list, &port).unwrap();
        view.reveal(target, Some(100));
        assert_eq!(view.vlan_choice, Some(100));
        assert!(view.selected == Some(101) && !view.scroll_to_details && view.switching);
        view.reveal(target, Some(31));
        assert!(view.filter == Filter::All && view.vlan_choice.is_none() && view.search.is_empty());
        list[0].error = Some(Problem::Timeout);
        assert!(View::matching_port(&list, &port).is_none());
        list[0].error = None;
        list[0].last.as_mut().unwrap().name = "Gi0/99".to_owned();
        assert!(View::matching_port(&list, &port).is_none());
        view.new_session();
        assert!(view.switching && view.selected.is_none() && !view.scroll_to_details);
    }

    #[test]
    fn numeric_queries_match_the_port_or_exact_index_without_incidental_digits() {
        let view = View::default();
        let r = sample(1_000_011, "GigabitEthernet 1/11");
        assert!(!view.matches(&r, "1"));
        assert!(view.matches(&r, "11"));
        assert!(view.matches(&r, "1000011"));
        assert!(view.matches(&r, "vlan 100"));
        assert!(!view.matches(&r, "vlan 10"));
        assert!(view.matches(&r, "entr"));
        assert!(view.matches(&r, "ethernet"));
        assert!(!view.matches(&r, "vlan 11"));
    }

    #[test]
    fn lag_search_finds_the_parent_and_members_without_counting_spare_interfaces_as_jacks() {
        let view = View {
            filter: Filter::Lag,
            ..Default::default()
        };
        let mut parent = sample(66, "3/1");
        let p = parent.last.as_mut().unwrap();
        p.description = "Link Aggregate 1".into();
        p.details.kind = Some(1);
        p.details.lag_members = vec![49, 51];
        assert!(!physical(p));
        let mut member = sample(49, "0/49");
        member.last.as_mut().unwrap().details.lag.group = Some(66);
        let mut other = sample(50, "0/50");
        other.last.as_mut().unwrap().alias = "Link Aggregate 1".into();
        for query in ["", "lag", "lag 66"] {
            assert!(view.matches(&parent, query));
            assert!(view.matches(&member, query));
            assert!(!view.matches(&other, query));
        }
        assert!(!view.matches(&member, "lacp"));
        parent.error = Some(Problem::Timeout);
        assert!(!view.matches(&parent, "lag 66"));
    }

    #[test]
    fn standalone_switch_uplink_keeps_its_trunk_without_a_lag_badge() {
        let mut row = sample(1, "0/1");
        let p = row.last.as_mut().unwrap();
        p.alias = "Switch LAG 1".into();
        p.details.lag.actor = Some(0xbc);
        p.details.lag.partner = Some(0x3c);
        p.details.lag.notice = Some(LagNotice::SingleMember);
        p.details.vlans.tagged = vec![10, 20];
        assert_eq!(p.aggregation(), None);
        let mut view = View {
            switching: true,
            ..Default::default()
        };
        assert!(view.matches(&row, "trunk"));
        for query in ["lag", "lag 1", "lacp", "slots"] {
            assert!(!view.matches(&row, query));
        }
        for filter in [Filter::Lag, Filter::Lacp, Filter::Slots, Filter::Issues] {
            view.filter = filter;
            assert!(!view.matches(&row, ""));
        }
        row.last.as_mut().unwrap().details.lag.notice = Some(LagNotice::PeerMismatch);
        assert!(view.matches(&row, ""));
        assert!(!view.matches(&row, "lag"));
    }

    #[test]
    fn vlan_and_lacp_filters_match_only_live_evidence() {
        let mut view = View::default();
        let mut r = sample(121, "GE 1/21");
        let details = &mut r.last.as_mut().unwrap().details;
        details.vlans.tagged = vec![5, 6, 7, 30, 32];
        details.lag.actor = Some(0xbc);
        details.lag.group = Some(70);
        assert_eq!(vlan_list(&details.vlans.tagged), "5–7, 30, 32");
        for query in ["trunk", "lacp", "vlan 5", "vlan 30", "lag 70"] {
            assert!(view.matches(&r, query), "{query}");
        }
        assert!(!view.matches(&r, "access"));
        assert!(!view.matches(&r, "vlan 3"));
        view.filter = Filter::AllVlans;
        assert!(!view.matches(&r, ""));
        view.filter = Filter::Trunk;
        view.vlan_choice = Some(7);
        assert!(view.matches(&r, ""));
        r.error = Some(Problem::Timeout);
        assert!(!view.matches(&r, ""));
        assert!(!tooltip(&r).contains("Trunk"));
    }

    #[test]
    fn unifi_slot_names_identify_copper_ports_without_connector_metadata() {
        for name in ["0/1", "0/2", "1/0/48"] {
            let mut r = sample(7, name);
            let port = r.last.as_mut().unwrap();
            port.details.connector = Some(false);
            port.details.kind = Some(6);
            assert!(physical(port));
            port.details.kind = None;
            assert!(physical(port));
            port.details.kind = Some(135);
            assert!(!physical(port));
        }
        for name in ["VLAN 10", "0/1.20", "1/2/3/4", "1//2", "0/0", "Port 8"] {
            let mut r = sample(7, name);
            let port = r.last.as_mut().unwrap();
            port.details.connector = Some(false);
            port.details.kind = None;
            assert!(!physical(port), "{name}");
        }
    }

    #[test]
    fn issues_includes_watched_down_ports_but_ignores_unused_jacks() {
        let mut r = sample(2, "Gi0/2");
        r.last.as_mut().unwrap().oper = Some(2);
        let mut view = View {
            filter: Filter::Issues,
            ..Default::default()
        };
        assert!(!view.matches(&r, ""));
        view.watching_subset = true;
        assert!(view.matches(&r, ""));
        r.last.as_mut().unwrap().admin = Some(2);
        assert!(!view.matches(&r, ""));
    }

    #[test]
    fn a_missing_port_stays_in_place_without_a_stale_rate_or_speed() {
        let mut r = sample(10, "Gi0/10");
        assert!(physical(r.last.as_ref().unwrap()));
        r.error = Some(Problem::Timeout);
        assert_eq!(LinkState::from(&r), LinkState::Missing);
        assert_eq!(link_speed(&r), None);
        assert_eq!(rate(&r, 0), None);
        let view = View {
            filter: Filter::Issues,
            ..Default::default()
        };
        assert!(view.matches(&r, ""));
        let port = r.last.as_mut().unwrap();
        for kind in [24, 53, 71, 131, 135, 136, 161, 209] {
            port.details.connector = Some(true);
            port.details.kind = Some(kind);
            assert!(!physical(port));
        }
    }

    #[test]
    fn map_separates_tagging_from_ingress_and_rejects_stale_lacp() {
        let mut r = sample(2, "Port 2");
        let p = r.last.as_mut().unwrap();
        p.details.vlans.tagged = vec![30];
        p.details.vlans.untagged = vec![10];
        assert_eq!(mark(p, 10), Some(Mark::Untagged));
        assert_eq!(mark(p, 30), Some(Mark::Tagged));
        assert_eq!(mark(p, 100), Some(Mark::Ingress));
        assert!(mark(p, 400).is_none());
        p.details.lag.actor = Some(0xbc);
        p.details.lag.group = Some(12);
        p.details.lag.partner = Some(0x3c);
        assert_eq!(p.aggregation(), Some("LACP"));
        p.oper = Some(2);
        assert_eq!(p.aggregation(), Some("LACP down"));
        let view = View {
            filter: Filter::Issues,
            switching: true,
            ..Default::default()
        };
        assert!(view.matches(&r, ""));
    }

    #[test]
    fn number_follows_the_interface_label_not_the_index() {
        for (name, want) in [
            ("GigabitEthernet 1/1", Some(1)),
            ("Gi1/0/12", Some(12)),
            ("SFP+ 1/49", Some(49)),
            ("uplink", None),
            ("eth0", Some(0)),
        ] {
            assert_eq!(identifier(name), want);
        }
    }
}
