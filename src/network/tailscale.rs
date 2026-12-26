//! Only the installed Tailscale client owns account state and sign-in.
use super::{RunError, exec};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, net::IpAddr};

#[derive(Clone, Debug, Eq, PartialEq, Hash, Deserialize, Serialize)]
pub struct Profile {
    pub id: String,
    pub account: String,
    pub tailnet: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct Account {
    #[serde(flatten)]
    pub profile: Profile,
    #[serde(default)]
    pub nickname: String,
    pub selected: bool,
}

impl Account {
    pub fn name(&self) -> &str {
        if self.nickname.is_empty() {
            &self.profile.account
        } else {
            &self.nickname
        }
    }

    pub fn label(&self) -> String {
        format!(
            "{} · {} · {}",
            self.name(),
            self.profile.tailnet,
            self.profile.id
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
pub enum Connection {
    Running,
    Stopped,
    NeedsLogin,
    NeedsMachineAuth,
    Starting,
    NoState,
    InUseOtherUser,
    #[serde(other)]
    Unknown,
}

impl Connection {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Connected",
            Self::Stopped => "Disconnected",
            Self::NeedsLogin => "Sign-in required",
            Self::NeedsMachineAuth => "Device approval required",
            Self::Starting | Self::NoState => "Starting",
            Self::InUseOtherUser => "In use by another user",
            Self::Unknown => "Unknown state",
        }
    }
}

#[derive(Deserialize)]
struct Status {
    #[serde(rename = "BackendState")]
    state: Connection,
    #[serde(rename = "TailscaleIPs")]
    ips: Option<Vec<IpAddr>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub accounts: Vec<Account>,
    pub connection: Connection,
    pub ips: Vec<IpAddr>,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct Switch {
    pub from: Option<Profile>,
    pub to: Profile,
}

impl Snapshot {
    pub fn selected(&self) -> Option<&Account> {
        self.accounts.iter().find(|a| a.selected)
    }

    pub fn switch_to(&self, account: &Account) -> Switch {
        Switch {
            from: self.selected().map(|a| a.profile.clone()),
            to: account.profile.clone(),
        }
    }

    pub fn contains_switch(&self, request: &Switch) -> bool {
        self.selected().map(|a| &a.profile) == request.from.as_ref()
            && self
                .accounts
                .iter()
                .any(|a| !a.selected && a.profile == request.to)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Problem {
    Missing,
    Unsupported,
    Permission,
    Operator,
    Timeout,
    Unavailable,
    Changed,
    Unconfirmed,
}

impl Problem {
    pub fn message(self) -> &'static str {
        match self {
            Self::Missing => "Install Tailscale on this computer to manage saved accounts.",
            Self::Unsupported => {
                "This Tailscale client cannot list accounts in the expected format. Update the client."
            }
            Self::Permission => {
                "Tailscale denied access. Check local permissions with your administrator."
            }
            Self::Operator => "Tailscale needs operator access to list saved accounts.",
            Self::Timeout => {
                "Tailscale did not answer in time. Refresh to check the active account."
            }
            Self::Unavailable => "Cannot reach Tailscale. Make sure tailscaled is running.",
            Self::Changed => "The saved accounts changed. Review them and choose again.",
            Self::Unconfirmed => {
                "Could not confirm the new account. Check Tailscale before continuing."
            }
        }
    }
}

fn client(seconds: u32, args: &[&str]) -> Result<String, Problem> {
    let out = exec(seconds, "tailscale", args).map_err(|e| {
        if e == RunError::Missing {
            Problem::Missing
        } else {
            Problem::Unavailable
        }
    })?;
    if out.code == Some(0) {
        return Ok(out.stdout);
    }
    // The client may print a sign-in URL. Do not copy its output into the UI or logs.
    Err(client_problem(out.code, &out.stderr))
}

fn client_problem(code: Option<i32>, stderr: &str) -> Problem {
    let message = stderr.to_ascii_lowercase();
    if code == Some(124) {
        Problem::Timeout
    } else if cfg!(target_os = "linux")
        && message.contains("profiles access denied")
        && message.contains("tailscale set --operator=")
    {
        Problem::Operator
    } else if ["denied", "permission", "operator", "not allowed"]
        .iter()
        .any(|s| message.contains(s))
    {
        Problem::Permission
    } else if message.contains("flag") || message.contains("unknown subcommand") {
        Problem::Unsupported
    } else {
        Problem::Unavailable
    }
}

fn parse(list: &str, status: &str) -> Result<Snapshot, Problem> {
    let accounts: Vec<Account> = serde_json::from_str(list).map_err(|_| Problem::Unsupported)?;
    let status: Status = serde_json::from_str(status).map_err(|_| Problem::Unsupported)?;
    let mut ids = HashSet::new();
    let mut selected = 0;
    for a in &accounts {
        let p = &a.profile;
        if p.id.is_empty()
            || p.id.len() > 128
            || p.id.starts_with('-')
            || matches!(p.id.as_str(), "remove" | "help")
            || !p
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || !ids.insert(&p.id)
            || [&p.account, &p.tailnet, &a.nickname]
                .iter()
                .any(|s| s.len() > 512 || s.chars().any(char::is_control))
        {
            return Err(Problem::Unsupported);
        }
        selected += usize::from(a.selected);
    }
    if selected > 1 || (status.state == Connection::Running && selected != 1) {
        return Err(Problem::Unconfirmed);
    }
    Ok(Snapshot {
        accounts,
        connection: status.state,
        ips: status.ips.unwrap_or_default(),
    })
}

pub fn read() -> Result<Snapshot, Problem> {
    read_with(&mut client)
}

fn read_with(
    run: &mut impl FnMut(u32, &[&str]) -> Result<String, Problem>,
) -> Result<Snapshot, Problem> {
    const LIST: &[&str] = &["switch", "--list", "--json"];
    let list = run(6, LIST)?;
    let status = run(6, &["status", "--json", "--peers=false"])?;
    let observed = parse(&list, &status)?;
    // The two CLI calls are not atomic. Don't attach a new account's
    // connection state or addresses to a previously selected account.
    let confirmed = parse(&run(6, LIST)?, &status)?;
    if observed.selected().map(|a| &a.profile) != confirmed.selected().map(|a| &a.profile) {
        return Err(Problem::Changed);
    }
    Ok(confirmed)
}

pub fn switch(request: &Switch) -> (Result<Snapshot, Problem>, Result<(), Problem>) {
    switch_with(request, client)
}

fn switch_with(
    request: &Switch,
    mut run: impl FnMut(u32, &[&str]) -> Result<String, Problem>,
) -> (Result<Snapshot, Problem>, Result<(), Problem>) {
    let before = read_with(&mut run);
    match &before {
        Err(e) => return (Err(*e), Err(*e)),
        Ok(s) if !s.contains_switch(request) => return (before, Err(Problem::Changed)),
        Ok(_) => {}
    }
    let result = run(25, &["switch", &request.to.id]);
    let after = read_with(&mut run);
    let verified = match &after {
        Ok(s) if s.selected().is_some_and(|a| a.profile == request.to) => Ok(()),
        _ => Err(result.err().unwrap_or(Problem::Unconfirmed)),
    };
    (after, verified)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"[{"id":"ada1","account":"a@example.test","tailnet":"Site","nickname":"Work","selected":true},{"id":"112b","account":"a@example.test","nickname":"Work","tailnet":"Other","selected":false}]"#;
    const RUNNING: &str = r#"{"BackendState":"Running","TailscaleIPs":["100.64.0.1","fd00::1"]}"#;

    #[test]
    fn offer_operator_setup_only_when_the_client_requests_it() {
        for message in [
            "Access denied",
            "permission denied",
            "not allowed by policy",
            "profiles access denied",
        ] {
            assert_eq!(client_problem(Some(1), message), Problem::Permission);
        }
        let denied = "Access denied: profiles access denied\nTo not require root, use 'sudo tailscale set --operator=$USER' once.";
        assert_eq!(
            client_problem(Some(1), denied),
            if cfg!(target_os = "linux") {
                Problem::Operator
            } else {
                Problem::Permission
            }
        );
        assert_eq!(client_problem(Some(124), denied), Problem::Timeout);
    }

    #[test]
    fn duplicate_nicknames_use_profile_id_and_confirmed_source() {
        let s = parse(LIST, RUNNING).unwrap();
        let request = s.switch_to(&s.accounts[1]);
        assert_eq!(request.to.id, "112b");
        assert_eq!(s.ips.len(), 2);
        assert!(s.contains_switch(&request));
        let changed = parse(&LIST.replace("Other", "Different"), RUNNING).unwrap();
        assert!(!changed.contains_switch(&request));
        assert!(!s.contains_switch(&s.switch_to(&s.accounts[0])));
    }

    #[test]
    fn malformed_or_ambiguous_accounts_cannot_be_switched() {
        for bad in ["--help", "remove", "ada1", "a b", ""] {
            assert!(parse(&LIST.replace("112b", bad), RUNNING).is_err());
        }
        assert!(parse(&LIST.replace("false", "true"), RUNNING).is_err());
        assert!(parse("[]", RUNNING).is_err());
        assert!(parse("[{}]", RUNNING).is_err());
        assert!(parse(LIST, "{}").is_err());
    }

    #[test]
    fn selected_is_distinct_from_connected() {
        let s = parse(LIST, r#"{"BackendState":"NeedsLogin","TailscaleIPs":null}"#).unwrap();
        assert_eq!(s.connection, Connection::NeedsLogin);
        assert!(s.selected().is_some());
        assert!(s.ips.is_empty());
    }

    fn switched() -> String {
        LIST.replace("true", "pending")
            .replace("false", "true")
            .replace("pending", "false")
    }

    #[test]
    fn refuses_to_mix_status_with_a_different_selected_account() {
        let mut replies = vec![switched(), RUNNING.into(), LIST.into()];
        assert_eq!(
            read_with(&mut |_, _| Ok(replies.pop().unwrap())),
            Err(Problem::Changed)
        );
    }

    #[test]
    fn failure_and_noop_are_verified_by_the_final_profile() {
        let s = parse(LIST, RUNNING).unwrap();
        let request = s.switch_to(&s.accounts[1]);
        for (result, after, expected) in [
            (
                Err(Problem::Permission),
                LIST.to_owned(),
                Err(Problem::Permission),
            ),
            (
                Ok(String::new()),
                LIST.to_owned(),
                Err(Problem::Unconfirmed),
            ),
            (Err(Problem::Timeout), switched(), Ok(())),
        ] {
            let mut called = false;
            let (state, verified) = switch_with(&request, |_, args| match args {
                ["switch", "--list", "--json"] => {
                    Ok(if called { after.clone() } else { LIST.into() })
                }
                ["status", "--json", "--peers=false"] => Ok(RUNNING.into()),
                ["switch", "112b"] => {
                    assert!(!called);
                    called = true;
                    result.clone()
                }
                _ => panic!("unexpected command"),
            });
            assert!(called && state.is_ok());
            assert_eq!(verified, expected);
        }
    }

    #[test]
    fn stale_confirmation_rechecks_identity_before_invoking_switch() {
        let s = parse(LIST, RUNNING).unwrap();
        let request = s.switch_to(&s.accounts[1]);
        let (_, verified) = switch_with(&request, |_, args| match args {
            ["switch", "--list", "--json"] => Ok(LIST.replace("112b", "ab11")),
            ["status", "--json", "--peers=false"] => Ok(RUNNING.into()),
            _ => panic!("switch must be skipped"),
        });
        assert_eq!(verified, Err(Problem::Changed));
    }
}
