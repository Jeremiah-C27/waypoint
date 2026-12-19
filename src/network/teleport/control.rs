//! Operate WiFiman's accessible Teleport controls. UI Account sign-in, keys
//! and configuration stay in the vendor app. A name is never a shell argument.
use crate::{network::desktop_helper, system::WiFiman};
use serde::{Deserialize, Serialize};
use std::{path::Path, thread, time::Duration};

#[cfg(windows)]
const SCRIPT: &str = include_str!("wifiman.ps1");
#[cfg(not(windows))]
const SCRIPT: &str = include_str!("wifiman.py");

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Connected,
    Disconnected,
    Changing,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    instance: String,
    pub state: State,
    pub selected: Option<String>,
    pub sites: Option<Vec<String>>,
}

impl Snapshot {
    pub fn merge(mut self, old: Option<&Self>) -> Self {
        if self.sites.is_none()
            && let Some(old) = old.filter(|old| old.instance == self.instance)
            && let Some(list) = &old.sites
            && self
                .selected
                .as_ref()
                .map_or(self.state == State::Changing, |name| list.contains(name))
        {
            self.sites = Some(list.clone());
        }
        self
    }

    pub fn unique(&self, name: &str) -> bool {
        self.sites
            .as_ref()
            .is_some_and(|sites| sites.iter().filter(|s| *s == name).count() == 1)
    }

    pub fn can_connect(&self, name: &str) -> bool {
        self.state == State::Disconnected && self.unique(name)
    }

    pub fn can_disconnect(&self, name: &str) -> bool {
        self.state == State::Connected
            && self.selected.as_deref() == Some(name)
            && (self.sites.is_none() || self.unique(name))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    List,
    Status,
    Connect(String),
    Disconnect(String),
}

impl Operation {
    pub fn changes_route(&self) -> bool {
        matches!(self, Self::Connect(_) | Self::Disconnect(_))
    }

    pub fn confirmed(&self, snapshot: &Snapshot) -> bool {
        match self {
            Self::Connect(site) => {
                snapshot.state == State::Connected && snapshot.selected.as_ref() == Some(site)
            }
            Self::Disconnect(_) => snapshot.state == State::Disconnected,
            Self::Status | Self::List => true,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Error {
    Closed,
    Setup,
    Unavailable,
    Changed,
    Selection,
    Ambiguous,
    Unconfirmed,
    Busy,
    Accessibility,
    Document,
    Picker,
    Rows,
    #[serde(other)]
    Controls,
}

impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Self::Closed => {
                "Open WiFiman Desktop, leave its Teleport window visible and load the sites again."
            }
            Self::Setup => {
                "Complete setup in WiFiman. Sign in or add a Teleport invitation, then load your sites."
            }
            Self::Changed => {
                "WiFiman’s selection or site list changed. Reload sites before choosing a connection."
            }
            Self::Selection => {
                "WiFiman didn’t confirm the selected site. Waypoint did not press Connect. Choose the site in WiFiman, then reload sites here."
            }
            Self::Ambiguous => {
                "More than one site has this name. Select the correct one in WiFiman."
            }
            Self::Unconfirmed => {
                "WiFiman has not confirmed the change. Check Teleport there before trying again."
            }
            Self::Busy => {
                "WiFiman is busy or its picker is already open. Finish there, then reload sites."
            }
            Self::Document => {
                "Waypoint found WiFiman but could not read its Teleport tab. Show one WiFiman window and reload sites, or use Direct."
            }
            Self::Picker => {
                "Waypoint could not identify the site picker. Close dialogs in WiFiman and reload sites, or use Direct."
            }
            Self::Rows => {
                "The WiFiman site list opened, but a site could not be identified. Use Direct or choose the site in WiFiman."
            }
            Self::Accessibility => {
                "Site controls need Python 3, python3-gi and gir1.2-atspi-2.0 on this desktop. You can still connect in WiFiman."
            }
            Self::Unavailable if cfg!(windows) => {
                "Windows PowerShell or UI Automation is unavailable. Open WiFiman to manage Teleport."
            }
            Self::Unavailable => {
                "Could not reach the desktop accessibility service. Keep WiFiman open and try again."
            }
            Self::Controls => {
                "Could not identify WiFiman’s Teleport controls. Open Teleport in WiFiman, close any dialogs and reload sites."
            }
        }
    }
}

#[derive(Serialize)]
struct Request<'a> {
    path: &'a Path,
    action: &'static str,
    target: Option<&'a str>,
    previous: Option<&'a Snapshot>,
}

fn parse(bytes: &[u8]) -> Result<Snapshot, Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Response {
        Failed { error: Error },
        Ready(Snapshot),
    }
    if bytes.len() > 1_000_000 {
        return Err(Error::Controls);
    }
    let response = serde_json::from_slice::<Response>(bytes).map_err(|_| Error::Controls)?;
    let snapshot = match response {
        Response::Ready(s) => s,
        Response::Failed { error } => return Err(error),
    };
    let valid =
        |s: &str| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control);
    if !valid(&snapshot.instance)
        || snapshot.selected.as_deref().is_some_and(|s| !valid(s))
        || snapshot
            .sites
            .as_ref()
            .is_some_and(|sites| sites.len() > 4096 || sites.iter().any(|s| !valid(s)))
    {
        return Err(Error::Controls);
    }
    Ok(snapshot)
}

pub fn run(
    client: &WiFiman,
    op: &Operation,
    previous: Option<&Snapshot>,
) -> Result<Snapshot, Error> {
    let (action, target) = match op {
        Operation::List => ("list", None),
        Operation::Status => ("status", None),
        Operation::Connect(name) if previous.is_some_and(|p| p.can_connect(name)) => {
            ("connect", Some(name.as_str()))
        }
        Operation::Disconnect(name) if previous.is_some_and(|p| p.can_disconnect(name)) => {
            ("disconnect", Some(name.as_str()))
        }
        _ => return Err(Error::Changed),
    };
    let request = Request {
        path: client.path(),
        action,
        target,
        previous,
    };
    let read = |input: &Request<'_>| {
        desktop_helper(SCRIPT, input, if input.target.is_some() { 32 } else { 15 })
            .map_err(|_| {
                if input.target.is_some() {
                    Error::Unconfirmed
                } else {
                    Error::Unavailable
                }
            })
            .and_then(|bytes| parse(&bytes))
    };
    let mut result = read(&request);
    if *op == Operation::List
        && (matches!(
            result,
            Err(Error::Document | Error::Controls | Error::Setup)
        ) || (result == Err(Error::Closed) && client.open()))
    {
        for _ in 0..4 {
            thread::sleep(Duration::from_millis(850));
            result = read(&request);
            if !matches!(
                result,
                Err(Error::Closed | Error::Controls | Error::Document | Error::Setup)
            ) {
                break;
            }
        }
    }
    confirm(op, previous, result, || {
        read(&Request {
            action: "status",
            target: None,
            ..request
        })
    })
}

fn confirm(
    op: &Operation,
    previous: Option<&Snapshot>,
    result: Result<Snapshot, Error>,
    status: impl FnOnce() -> Result<Snapshot, Error>,
) -> Result<Snapshot, Error> {
    // A WebView rebuild can invalidate the button after it was invoked.
    // A fresh read may confirm completion. Never resend the route change.
    let snapshot = match result {
        Err(Error::Unconfirmed) if op.changes_route() => {
            status().map_err(|_| Error::Unconfirmed)?
        }
        other => other?,
    };
    if op.changes_route()
        && (!op.confirmed(&snapshot) || previous.is_none_or(|p| p.instance != snapshot.instance))
    {
        return Err(Error::Unconfirmed);
    }
    Ok(snapshot.merge(previous))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> Snapshot {
        Snapshot {
            instance: "43-2".into(),
            state: State::Disconnected,
            selected: Some("Lobby".into()),
            sites: Some(vec![
                "Lobby".into(),
                "HQ 🏢".into(),
                "Lab".into(),
                "Lab".into(),
            ]),
        }
    }

    #[test]
    fn connects_only_to_a_unique_exact_site_while_disconnected() {
        let mut v = view();
        assert!(v.can_connect("HQ 🏢"));
        assert!(!v.can_connect("hq 🏢"));
        assert!(!v.can_connect("Lab"));
        assert!(!v.can_connect("Not listed"));
        assert!(!v.can_disconnect("Lobby"));
        v.state = State::Connected;
        assert!(!v.can_connect("HQ 🏢"));
        assert!(!v.can_disconnect("HQ 🏢"));
        assert!(v.can_disconnect("Lobby"));
        v.selected = Some("Lab".into());
        assert!(!v.can_disconnect("Lab"));
        v.state = State::Changing;
        assert!(!v.can_connect("HQ 🏢"));
        assert!(!v.can_disconnect("Lobby"));
    }

    #[test]
    fn status_keeps_sites_only_for_the_same_client_and_a_known_selection() {
        let old = view();
        let update = |instance: &str, selected: &str| Snapshot {
            instance: instance.into(),
            state: State::Connected,
            selected: Some(selected.into()),
            sites: None,
        };
        let same = update("43-2", "HQ 🏢").merge(Some(&old));
        assert_eq!(same.sites, old.sites);
        assert!(same.can_disconnect("HQ 🏢"));
        assert!(update("44-2", "HQ 🏢").merge(Some(&old)).sites.is_none());
        assert!(update("43-2", "Other").merge(Some(&old)).sites.is_none());
        let mut empty = update("43-2", "HQ 🏢");
        empty.sites = Some(Vec::new());
        assert_eq!(empty.merge(Some(&old)).sites, Some(Vec::new()));
    }

    #[test]
    fn recovery_accepts_only_the_requested_site_in_the_original_process() {
        let old = view();
        let op = Operation::Connect("HQ 🏢".into());
        let recover = |name: &str, instance: &str| {
            confirm(&op, Some(&old), Err(Error::Unconfirmed), || {
                Ok(Snapshot {
                    instance: instance.into(),
                    state: State::Connected,
                    selected: Some(name.into()),
                    sites: None,
                })
            })
        };
        assert_eq!(recover("HQ 🏢", "43-2").unwrap().sites, old.sites);
        assert_eq!(recover("Lobby", "43-2"), Err(Error::Unconfirmed));
        assert_eq!(recover("HQ 🏢", "44-3"), Err(Error::Unconfirmed));
        assert_eq!(
            confirm(&op, Some(&old), Err(Error::Selection), || unreachable!()),
            Err(Error::Selection)
        );
    }

    #[test]
    fn temporary_loss_of_the_picker_keeps_names_but_never_claims_a_selection() {
        let old = view();
        let waiting = Snapshot {
            instance: old.instance.clone(),
            selected: None,
            state: State::Changing,
            sites: None,
        }
        .merge(Some(&old));
        assert_eq!(waiting.sites, old.sites);
        assert!(waiting.selected.is_none());
        assert!(!waiting.can_connect("Lobby"));
        assert!(!waiting.can_disconnect("Lobby"));
        let done = Snapshot {
            instance: old.instance.clone(),
            selected: Some("HQ 🏢".into()),
            state: State::Connected,
            sites: None,
        }
        .merge(Some(&waiting));
        assert_eq!(done.sites, old.sites);
        assert!(done.can_disconnect("HQ 🏢"));
    }

    #[test]
    fn unverified_wrong_site_and_in_progress_results_never_mean_success() {
        let mut state = view();
        let op = Operation::Connect("HQ 🏢".into());
        assert!(!op.confirmed(&state));
        state.state = State::Connected;
        assert!(!op.confirmed(&state));
        state.selected = None;
        assert!(!op.confirmed(&state));
        state.selected = Some("HQ 🏢".into());
        assert!(op.confirmed(&state));
        state.state = State::Changing;
        assert!(!op.confirmed(&state));
        assert!(!Operation::Disconnect("HQ 🏢".into()).confirmed(&state));
    }

    #[test]
    fn helper_json_is_typed_bounded_and_site_names_stay_data() {
        let mut snap = view();
        let name = r#"Lab "R&D" • $a * [1] \ #"#;
        snap.sites = Some(vec![name.into()]);
        snap.selected = Some(name.into());
        let raw = serde_json::to_vec(&snap).unwrap();
        assert_eq!(parse(&raw).unwrap(), snap);
        assert!(parse(b"{}").is_err());
        assert!(parse(br#"{"instance":"1","state":"disconnected","sites":["\n"]}"#).is_err());
        assert!(parse(br#"{"instance":"1","state":"disconnected","sites":[""]}"#).is_err());
        assert!(parse(br#"{"instance":"","state":"connected","sites":["A"]}"#).is_err());
        assert!(parse(&vec![b' '; 2_000_000]).is_err());
        assert_eq!(parse(br#"{"error":"changed"}"#), Err(Error::Changed));
        assert_eq!(parse(br#"{"error":"selection"}"#), Err(Error::Selection));
        assert_eq!(parse(br#"{"error":"document"}"#), Err(Error::Document));
        assert_eq!(parse(br#"{"error":"picker"}"#), Err(Error::Picker));
        assert_eq!(parse(br#"{"error":"rows"}"#), Err(Error::Rows));
    }
}
