use crate::widgets::Icon;

#[derive(Clone, Debug, PartialEq)]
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
    *selected = Some(items[index].cmd.clone());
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
    let mut boundary = true;
    let mut qi = 0;
    let mut score = 0;
    let mut last: Option<usize> = None;
    for (i, c) in text.chars().flat_map(char::to_lowercase).enumerate() {
        if qi < q.len() && c == q[qi] {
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
    (qi == q.len()).then_some(score)
}

pub fn rank(query: &str, items: Vec<Item>) -> Vec<Item> {
    if query.trim().is_empty() {
        return items;
    }
    let q = normalize(query);
    let mut scored: Vec<(i32, Item)> = items
        .into_iter()
        .filter_map(|it| {
            let s = score_chars(&q, &it.title)
                .or_else(|| score_chars(&q, &it.subtitle).map(|s| s / 2))?;
            Some((s, it))
        })
        .collect();
    scored.sort_by_key(|s| std::cmp::Reverse(s.0));
    scored.into_iter().map(|(_, i)| i).take(14).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
