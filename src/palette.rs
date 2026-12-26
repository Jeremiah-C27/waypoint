use crate::network::teleport::direct::{Console, inventory::Switch};
use crate::{
    theme::*,
    widgets::{self, Icon},
};
use eframe::egui::{self, Id, Sense, Ui, accesskit, pos2, vec2};
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq, Hash)]
pub enum Cmd {
    Home,
    Vpns,
    Tailscale,
    SwitchAccount(crate::network::tailscale::Switch),
    Teaming,
    #[cfg(not(windows))]
    Vlans,
    SwitchVlans,
    #[cfg(windows)]
    Adapters,
    Switches,
    Snmp,
    UniFi,
    Ipmi,
    NewTeam,
    SiteResult(String, String),
    DeviceResult(String, Option<String>, String),
    ProfileResult(String),
    Wifi,
    History,
    Diagnostics,
    Destination,
    Settings,
    #[cfg(feature = "dev-vault")]
    Vault,
    OpenVpn(String),
    Connect(String),
    Disconnect(String),
    Switch(String),
    DisconnectAll,
    Undo,
    RunChecks,
    SpeedTest,
    Refresh,
    AddVpn,
    Import,
    CopyText(String, &'static str),
    Teleport,
    Shortcuts,
    HideToTray,
    Quit,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub icon: Icon,
    pub title: String,
    pub subtitle: String,
    pub group: &'static str,
    pub hint: Option<&'static str>,
    pub cmd: Cmd,
}

impl Item {
    fn label(&self) -> String {
        if self.subtitle.is_empty() {
            self.title.clone()
        } else {
            format!("{} · {}", self.title, self.subtitle)
        }
    }

    fn row(&self, ui: &mut Ui, id: Id, selected: bool) -> egui::Response {
        let width = ui.available_width();
        let hint = self.hint.filter(|_| width >= 280.).map(|hint| {
            ui.painter()
                .layout_no_wrap(hint.to_owned(), font(11., Weight::Medium), TEXT_2)
        });
        let right = hint.as_ref().map_or(10., |g| g.size().x + 30.);
        let title_font = font(13., Weight::Medium);
        let title = widgets::display_name(ui, &self.title, &title_font).into_owned();
        let mut job = egui::text::LayoutJob::single_section(
            title,
            egui::TextFormat::simple(title_font, TEXT),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((width - 36. - right).max(1.));
        if selected {
            // Expand the focused row within the viewport so long, similar names
            // can be distinguished without a pointer.
            job.wrap.break_anywhere = false;
            job.wrap.max_rows = ((ui.clip_rect().height() - 24.) / 17.).clamp(1., 6.) as usize;
        }
        if !self.subtitle.is_empty() {
            let subtitle_font = font(12., Weight::Regular);
            job.append(
                &widgets::display_name(ui, &self.subtitle, &subtitle_font),
                10.,
                egui::TextFormat::simple(subtitle_font, TEXT_3),
            );
        }
        let galley = ui.fonts(|fonts| fonts.layout_job(job));
        // The search field owns keyboard focus. Arrow keys move its active descendant.
        let (_, rect) = ui.allocate_space(vec2(width, (galley.size().y + 12.).max(36.)));
        let resp = ui.interact(rect, id, Sense::CLICK);
        resp.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                true,
                selected,
                self.label(),
            )
        });
        if ui.is_rect_visible(rect) {
            let painter = ui.painter_at(rect);
            if selected || resp.hovered() {
                painter.rect_filled(rect, R_MD, if selected { SELECTED } else { HOVER });
            }
            widgets::icon_at(
                ui,
                pos2(rect.left() + 18., rect.center().y),
                self.icon,
                14.,
                if selected { TEXT } else { TEXT_3 },
            );
            painter.galley(
                pos2(rect.left() + 36., rect.center().y - galley.size().y / 2.),
                galley,
                TEXT,
            );
            if let Some(hint) = hint {
                let pos = pos2(
                    rect.right() - 15. - hint.size().x,
                    rect.center().y - hint.size().y / 2.,
                );
                let key = egui::Rect::from_min_size(pos, hint.size()).expand2(vec2(5., 2.));
                painter.rect_filled(key, R_SM, white(8));
                painter.rect_stroke(
                    key,
                    R_SM,
                    egui::Stroke::new(1.0_f32, BORDER),
                    egui::StrokeKind::Inside,
                );
                painter.galley(pos, hint, TEXT_2);
            }
        }
        resp.on_hover_ui(|ui| {
            ui.label(self.label());
        })
    }
}

pub struct Results {
    pub selection_visible: bool,
    pub pick: Option<(usize, bool)>,
}

pub fn results(
    ui: &mut Ui,
    input: Id,
    items: &[Item],
    selected: Option<usize>,
    show_groups: bool,
    reveal: bool,
) -> Results {
    let ctx = ui.ctx().clone();
    let list = input.with("results");
    ctx.accesskit_node_builder(list, |node| {
        node.set_role(accesskit::Role::ListBox);
        node.set_label("Commands");
    });
    let mut active = None;
    let mut selection_visible = false;
    let mut pick = None;
    ctx.with_accessibility_parent(list, || {
        if items.is_empty() {
            widgets::align_center(ui, |ui| {
                ui.add_space(16.);
                ui.label("No results");
                ui.add_space(16.);
            });
        }
        let mut group = "";
        for (i, item) in items.iter().enumerate() {
            if show_groups && group != item.group {
                group = item.group;
                ui.add_space(if i == 0 { 2. } else { 8. });
                ui.add(
                    egui::Label::new(widgets::text(group, 11., Weight::Medium, TEXT_3))
                        .selectable(false),
                );
                ui.add_space(4.);
            }
            let sel = selected == Some(i);
            // A queued click belongs to the original command, even if refresh
            // replaces a Connect row with Disconnect at the same position.
            let resp = item.row(ui, list.with(&item.cmd), sel);
            ctx.accesskit_node_builder(resp.id, |node| {
                node.set_role(accesskit::Role::ListBoxOption);
                node.clear_toggled();
                node.set_selected(sel);
                node.set_size_of_set(items.len());
                node.set_position_in_set(i + 1);
            });
            if sel {
                active = Some(resp.id);
                selection_visible = ui.clip_rect().contains(resp.rect.center());
                if reveal {
                    resp.scroll_to_me(None);
                }
            }
            if resp.clicked()
                || (pick.is_none()
                    && resp.hovered()
                    && ui.input(|i| i.pointer.delta().length() > 0.))
            {
                pick = Some((i, resp.clicked()));
            }
        }
    });
    ctx.accesskit_node_builder(input, |node| {
        node.set_role(accesskit::Role::EditableComboBox);
        node.set_label("Search commands, sites and VPNs");
        node.set_expanded(true);
        node.push_controlled(list.value().into());
        if let Some(id) = active {
            node.set_active_descendant(id.value().into());
        }
    });
    ctx.accesskit_node_builder(input.with("status"), |node| {
        node.set_role(accesskit::Role::Status);
        node.set_live(accesskit::Live::Polite);
        node.set_label(match selected {
            Some(i) => format!("{}, {} of {}", items[i].label(), i + 1, items.len()),
            None if items.is_empty() => "No results".into(),
            None => "That action changed. Select a command to continue.".into(),
        });
    });
    Results {
        selection_visible,
        pick,
    }
}

// Pin the action (including its UUID and direction) while results refresh.
// If it disappears, Enter must do nothing until the user chooses again.
pub fn selection(items: &[Item], selected: &mut Option<Cmd>, movement: i32) -> Option<usize> {
    let n = items.len();
    if n == 0 {
        return None;
    }
    let index = match selected.as_ref() {
        None => Some(0),
        Some(cmd) => items.iter().position(|it| &it.cmd == cmd),
    };
    let index = match movement.cmp(&0) {
        std::cmp::Ordering::Equal => index?,
        std::cmp::Ordering::Less => index.map_or(n - 1, |i| (i + n - 1) % n),
        std::cmp::Ordering::Greater => index.map_or(0, |i| (i + 1) % n),
    };
    if selected.as_ref() != Some(&items[index].cmd) {
        *selected = Some(items[index].cmd.clone());
    }
    Some(index)
}

pub fn score(query: &str, text: &str) -> Option<i32> {
    score_chars(&normalize(query), text)
}

fn normalize(query: &str) -> Vec<char> {
    query
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn score_chars(q: &[char], text: &str) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    if text.is_ascii() {
        if text.len() < q.len() {
            return None;
        }
        return score_lowercase(q, text.bytes().map(|b| char::from(b.to_ascii_lowercase())));
    }
    score_lowercase(q, text.chars().flat_map(char::to_lowercase))
}

fn score_lowercase(q: &[char], chars: impl Iterator<Item = char>) -> Option<i32> {
    let mut boundary = true;
    let mut qi = 0;
    let mut score = 0;
    let mut last: Option<usize> = None;
    for (i, c) in chars.enumerate() {
        if c == q[qi] {
            score += 10;
            if last.is_some_and(|l| l + 1 == i) {
                score += 15;
            }
            if boundary {
                score += 20;
            }
            last = Some(i);
            qi += 1;
            if qi == q.len() {
                return Some(score);
            }
        }
        boundary = !c.is_alphanumeric();
    }
    None
}

const RESULT_LIMIT: usize = 14;

#[derive(Clone, Copy)]
enum Candidate<'a> {
    Command(&'a Item),
    Site(&'a Console),
    Device(&'a Switch),
}

impl<'a> Candidate<'a> {
    fn title(self) -> &'a str {
        match self {
            Self::Command(item) => &item.title,
            Self::Site(site) => &site.name,
            Self::Device(device) if device.name.is_empty() => &device.model,
            Self::Device(device) => &device.name,
        }
    }

    fn subtitle<'s>(self, scratch: &'s mut String) -> &'s str
    where
        'a: 's,
    {
        scratch.clear();
        match self {
            Self::Command(item) => return &item.subtitle,
            Self::Site(site) => {
                scratch.push_str(&site.host);
                if !site.reference.is_empty() {
                    let _ = write!(scratch, "/{}", site.reference);
                }
                for route in &site.routes {
                    scratch.push_str(" · ");
                    scratch.push_str(route);
                }
            }
            Self::Device(device) => {
                scratch.push_str(&device.console);
                scratch.push_str(" · ");
                scratch.push_str(&device.model);
                if let Some(ip) = device.address {
                    let _ = write!(scratch, " · {ip}");
                }
            }
        }
        scratch
    }

    fn materialize(self) -> Item {
        let (group, icon, cmd) = match self {
            Self::Command(item) => return item.clone(),
            Self::Site(site) => (
                "UniFi sites",
                Icon::Globe,
                Cmd::SiteResult(site.id.clone(), site.name.clone()),
            ),
            Self::Device(device) => (
                "UniFi devices",
                Icon::Ethernet,
                Cmd::DeviceResult(
                    device.id.clone(),
                    device.site.clone(),
                    device
                        .address
                        .map_or_else(|| self.title().to_owned(), |ip| ip.to_string()),
                ),
            ),
        };
        let mut subtitle = String::new();
        self.subtitle(&mut subtitle);
        Item {
            title: self.title().to_owned(),
            subtitle,
            group,
            hint: None,
            icon,
            cmd,
        }
    }
}

pub fn rank(query: &str, items: Vec<Item>) -> Vec<Item> {
    rank_with_inventory(query, items, &[], &[])
}

/// Keep only the best borrowed rows. A tie always goes to the earlier row,
/// including when a directory refresh adds more matches than the palette shows.
pub fn rank_with_inventory(
    query: &str,
    items: Vec<Item>,
    sites: &[Console],
    devices: &[Switch],
) -> Vec<Item> {
    if query.trim().is_empty() {
        return items;
    }
    let q = normalize(query);
    let mut best: Vec<(i32, Candidate<'_>)> = Vec::with_capacity(RESULT_LIMIT);
    let mut scratch = String::new();
    let candidates = items
        .iter()
        .map(Candidate::Command)
        .chain(sites.iter().map(Candidate::Site))
        .chain(devices.iter().map(Candidate::Device));
    // At most 30 points on the first character, then 45 per character
    // (base, consecutive and word boundary). Subtitles receive half credit.
    let ceiling = 30usize.saturating_add(q.len().saturating_sub(1).saturating_mul(45));
    for row in candidates {
        let floor = (best.len() == RESULT_LIMIT).then(|| best[RESULT_LIMIT - 1].0 as usize);
        if floor.is_some_and(|score| score >= ceiling) {
            break;
        }
        let score = score_chars(&q, row.title()).or_else(|| {
            if floor.is_some_and(|score| score >= ceiling / 2) {
                return None;
            }
            score_chars(&q, row.subtitle(&mut scratch)).map(|s| s / 2)
        });
        let Some(score) = score else { continue };
        if best.len() == RESULT_LIMIT {
            if score <= best[RESULT_LIMIT - 1].0 {
                continue;
            }
            best.pop();
        }
        let at = best.partition_point(|(value, _)| *value >= score);
        best.insert(at, (score, row));
    }
    best.into_iter().map(|(_, row)| row.materialize()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_ranking_matches_stable_sort_even_at_cutoff() {
        let mut rows: Vec<_> = (0..10_000).map(|i| item(&format!("Subnet {i}"))).collect();
        rows.push(item("SN"));
        let mut expected = rows
            .iter()
            .filter_map(|r| score("sn", &r.title).map(|s| (s, r.title.clone())))
            .collect::<Vec<_>>();
        expected.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
        let actual = rank("sn", rows);
        assert_eq!(actual.len(), RESULT_LIMIT);
        assert_eq!(
            actual.iter().map(|r| &r.title).collect::<Vec<_>>(),
            expected
                .iter()
                .take(RESULT_LIMIT)
                .map(|r| &r.1)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn same_name_and_network_sites_show_the_console_and_reference() {
        let sites: Vec<Console> = serde_json::from_str(r#"[
            {"id":"one","host":"gateway","reference":"north","name":"Office","online":true,"routes":["10.0.0.0/24"]},
            {"id":"two","host":"gateway","reference":"south","name":"Office","online":true,"routes":["10.0.0.0/24"]}
        ]"#).unwrap();
        let hits = rank_with_inventory("office", vec![], &sites, &[]);
        assert!(hits[0].label().contains("gateway/north"));
        assert!(hits[1].label().contains("gateway/south"));
    }

    #[test]
    fn directory_search_finds_routes_and_device_ips_without_changing_the_default_menu() {
        let sites: Vec<Console> = serde_json::from_str(r#"[{"id":"west","host":"h","reference":"default","name":"West","online":true,"routes":["10.0.0.0/24","10.11.0.0/16"]}]"#).unwrap();
        let devices: Vec<Switch> = serde_json::from_str(r#"[{"id":"sw","host":"h","site":"west","console":"West","name":"","model":"USW","address":"10.11.0.2","status":"online"}]"#).unwrap();
        let search = |q| rank_with_inventory(q, vec![item("Home")], &sites, &devices);
        assert_eq!(search(" ").len(), 1);
        assert_eq!(
            search("10.11.0.0/16")[0].cmd,
            Cmd::SiteResult("west".into(), "West".into())
        );
        let hits = search("10.11.0.2");
        assert_eq!(hits[0].title, "USW");
        assert_eq!(
            hits[0].cmd,
            Cmd::DeviceResult("sw".into(), Some("west".into()), "10.11.0.2".into())
        );
    }

    #[test]
    fn large_directory_search() {
        let rows: Vec<_> = (0..10_000).map(|i| item(&format!("Site {i:05}"))).collect();
        let start = std::time::Instant::now();
        let results = rank("site09999", rows);
        eprintln!("Rank 10k {:?}", start.elapsed());
        assert_eq!(results[0].title, "Site 09999");
    }

    fn item(title: &str) -> Item {
        Item {
            icon: Icon::Dot,
            title: title.into(),
            subtitle: String::new(),
            group: "",
            hint: None,
            cmd: Cmd::Home,
        }
    }

    #[test]
    fn refresh_keeps_the_action_and_never_substitutes_its_inverse() {
        let mut items = [item("Connect Lab"), item("Connect Lab")];
        items[0].cmd = Cmd::Connect("a".into());
        items[1].cmd = Cmd::Connect("b".into());
        let mut selected = None;
        assert_eq!(selection(&items, &mut selected, 1), Some(1));
        items.reverse();
        assert_eq!(selection(&items, &mut selected, 0), Some(0));
        items[0].cmd = Cmd::Disconnect("b".into());
        assert_eq!(selection(&items, &mut selected, 0), None);
        assert_eq!(selection(&items, &mut selected, -1), Some(1));
        assert_eq!(selected, Some(Cmd::Connect("a".into())));
        assert_eq!(selection(&[], &mut selected, 0), None);
    }

    #[test]
    fn fuzzy_prefers_word_starts_and_runs() {
        assert!(score("cnl", "Connect Lab").is_some());
        assert!(score("xyz", "Connect Lab").is_none());
        let ranked = rank(
            "lab",
            vec![
                item("Disconnect all"),
                item("Connect Lab"),
                item("Global settings"),
            ],
        );
        assert_eq!(ranked[0].title, "Connect Lab");
        assert!(!ranked.iter().any(|i| i.title == "Disconnect all"));
    }

    #[test]
    fn empty_query_keeps_order() {
        let ranked = rank(" ", vec![item("b"), item("a")]);
        assert_eq!(ranked[0].title, "b");
    }
}
