use crate::widgets::Icon;

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Home,
    Vpns,
    Teaming,
    NewTeam,
    Diagnostics,
    Settings,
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
    Wifiman,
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

pub fn score(query: &str, text: &str) -> Option<i32> {
    let q: Vec<char> = query
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if q.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let mut qi = 0;
    let mut score = 0;
    let mut last: Option<usize> = None;
    for (i, c) in t.iter().enumerate() {
        if qi < q.len() && *c == q[qi] {
            score += 10;
            if last.is_some_and(|l| l + 1 == i) {
                score += 15;
            }
            if i == 0 || !t[i - 1].is_alphanumeric() {
                score += 20;
            }
            last = Some(i);
            qi += 1;
        }
    }
    (qi == q.len()).then_some(score)
}

pub fn rank(query: &str, items: Vec<Item>) -> Vec<Item> {
    if query.trim().is_empty() {
        return items;
    }
    let mut scored: Vec<(i32, Item)> = items
        .into_iter()
        .filter_map(|it| {
            let s =
                score(query, &it.title).or_else(|| score(query, &it.subtitle).map(|s| s / 2))?;
            Some((s, it))
        })
        .collect();
    scored.sort_by_key(|s| std::cmp::Reverse(s.0));
    scored.into_iter().map(|(_, i)| i).take(14).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
