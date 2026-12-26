//! NetworkManager is the authority for both the starting and finishing set.
//! Each step changes one UUID. Never derive recovery from a UI snapshot.
use super::{Outcome, Site, change, profiles, valid_uuid};
use std::{collections::BTreeSet, path::PathBuf};

type Active = BTreeSet<String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Undo {
    expected: Active,
    restore: Active,
    pub recovery: bool,
}

#[derive(Clone, Debug)]
pub enum Op {
    Connect(String),
    Disconnect(String),
    Switch(String),
    DisconnectAll,
    Autoconnect(String, bool),
    Import(PathBuf),
    Undo(Undo),
}

impl Op {
    pub fn changes_connections(&self) -> bool {
        !matches!(self, Self::Autoconnect(..) | Self::Import(_))
    }
}

pub fn active(sites: &[Site]) -> Active {
    sites
        .iter()
        .filter(|s| s.active)
        .map(|s| s.uuid.clone())
        .collect()
}

impl Undo {
    #[cfg(test)]
    pub(crate) fn restore_profile(id: &str) -> Self {
        Self {
            expected: Active::new(),
            restore: Active::from([id.into()]),
            recovery: true,
        }
    }

    pub fn summary(&self, sites: &[Site]) -> String {
        let names: Vec<_> = sites
            .iter()
            .filter(|site| self.restore.contains(&site.uuid))
            .map(|site| site.name.as_str())
            .collect();
        if self.restore.is_empty() {
            "Disconnect all NetworkManager VPNs".into()
        } else if names.len() < self.restore.len() {
            "Restore previous NetworkManager VPNs".into()
        } else {
            format!("Restore only {}", names.join(", "))
        }
    }

    pub fn still_applies(&self, sites: &[Site]) -> bool {
        active(sites) == self.expected
            && self
                .restore
                .iter()
                .all(|id| sites.iter().any(|row| &row.uuid == id))
    }

    pub(crate) fn expects_inactive(&self, uuid: &str) -> bool {
        !self.expected.contains(uuid)
    }
}

trait Backend {
    fn inventory(&mut self) -> Result<Vec<Site>, String>;
    fn set(&mut self, site: &Site, up: bool) -> Result<(), String>;
}

struct NetworkManager<F>(F);

impl<F: FnMut(&str)> Backend for NetworkManager<F> {
    fn inventory(&mut self) -> Result<Vec<Site>, String> {
        profiles().map_err(|e| e.message())
    }

    fn set(&mut self, site: &Site, up: bool) -> Result<(), String> {
        if !up {
            (self.0)(&site.uuid);
        }
        change(site, up)
    }
}

pub fn execute(op: Op, expect_down: impl FnMut(&str)) -> (Outcome, Option<Undo>) {
    match op {
        Op::Autoconnect(id, on) => (super::set_autoconnect(&id, on), None),
        Op::Import(path) => (super::import_wireguard(&path), None),
        _ => run(&mut NetworkManager(expect_down), op),
    }
}

fn run(backend: &mut impl Backend, op: Op) -> (Outcome, Option<Undo>) {
    let fail = |reason| (Outcome::Failed(reason), None);
    if let Op::Connect(id) | Op::Disconnect(id) | Op::Switch(id) = &op
        && !valid_uuid(id)
    {
        return fail("Invalid profile id".into());
    }
    let sites = match backend.inventory() {
        Ok(sites) => sites,
        Err(e) => {
            if let Op::Undo(undo) = op {
                // No connection was touched. A later retry still rechecks the active set.
                return (Outcome::Failed(e), Some(undo));
            }
            return fail(e);
        }
    };
    let before = active(&sites);
    let mut desired = before.clone();
    let message = match &op {
        Op::Connect(id) | Op::Disconnect(id) | Op::Switch(id) => {
            let Some(site) = sites.iter().find(|s| &s.uuid == id) else {
                return fail("Profile not found. Refresh and try again.".into());
            };
            let name = &site.name;
            match op {
                Op::Switch(_) => {
                    desired = Active::from([id.clone()]);
                    format!("Switched to {name}")
                }
                Op::Connect(_) => {
                    desired.insert(id.clone());
                    format!("Connected to {name}")
                }
                _ => {
                    desired.remove(id);
                    format!("Disconnected from {name}")
                }
            }
        }
        Op::DisconnectAll => {
            desired.clear();
            "Disconnected all VPNs".into()
        }
        Op::Undo(u) => {
            if !u.still_applies(&sites) {
                return fail(
                    "VPNs have changed since that action. Review the active connections.".into(),
                );
            }
            desired = u.restore.clone();
            "Restored previous VPNs".into()
        }
        _ => unreachable!("only VPN connection changes are planned"),
    };
    if desired == before {
        return (
            Outcome::Done("VPNs already match the requested state".into()),
            None,
        );
    }
    let mut current = before.clone();
    match apply(backend, &sites, &mut current, &desired) {
        Ok(()) => {
            let undo = (!matches!(op, Op::Undo(_))).then_some(Undo {
                expected: current,
                restore: before,
                recovery: false,
            });
            (Outcome::Done(message), undo)
        }
        Err(Failure::Unknown(e)) => fail(e),
        Err(Failure::Confirmed(mut e)) => {
            let restore = if matches!(op, Op::Undo(_)) {
                // A late command error can follow a verified restoration.
                if current == desired {
                    return (Outcome::Done(message), None);
                }
                desired
            } else {
                if current == before {
                    return fail(e);
                }
                before
            };
            if matches!(op, Op::Switch(_)) {
                match apply(backend, &sites, &mut current, &restore) {
                    Err(Failure::Unknown(why)) => {
                        return fail(format!("{e} Recovery stopped. {why}"));
                    }
                    Err(Failure::Confirmed(why)) if current != restore => {
                        e = format!("{e} Recovery failed. {why}");
                    }
                    _ => return fail(format!("{e} Previous VPNs restored.")),
                }
            }
            e.push_str(" Some changes remain.");
            let undo = Undo {
                expected: current,
                restore,
                recovery: true,
            };
            (Outcome::Failed(e), Some(undo))
        }
    }
}

enum Failure {
    Confirmed(String),
    Unknown(String),
}

fn apply(
    backend: &mut impl Backend,
    sites: &[Site],
    current: &mut Active,
    desired: &Active,
) -> Result<(), Failure> {
    // Check every referenced profile before taking the first connection down.
    if desired
        .iter()
        .any(|id| !sites.iter().any(|s| &s.uuid == id))
    {
        return Err(Failure::Confirmed(
            "A previous VPN profile no longer exists.".into(),
        ));
    }
    let mut reconnect_errors = Vec::new();
    for up in [false, true] {
        for site in sites {
            let id = &site.uuid;
            if current.contains(id) == up || desired.contains(id) != up {
                continue;
            }
            let mut expected = current.clone();
            if up {
                expected.insert(id.clone());
            } else {
                expected.remove(id);
            }
            let result = backend.set(site, up);
            // An error may arrive after NetworkManager has applied a command.
            // Read back even on failure. Stop if a different actor changed the set.
            let rows = backend
                .inventory()
                .or_else(|_| backend.inventory())
                .map_err(|e| {
                    Failure::Unknown(format!(
                        "Could not verify changes to {}. Check active VPNs. {e}",
                        site.name
                    ))
                })?;
            let observed = active(&rows);
            if observed != expected && observed != *current {
                return Err(Failure::Unknown(
                    "VPNs changed outside Waypoint. Check active VPNs before continuing.".into(),
                ));
            }
            *current = observed;
            // A removed target cannot be activated. Stop before taking more VPNs down.
            if !up && desired.iter().any(|id| !rows.iter().any(|s| &s.uuid == id)) {
                return Err(Failure::Confirmed(
                    "VPN target disappeared during the change.".into(),
                ));
            }
            let reason = match result {
                Err(e) => {
                    let action = if up { "connect" } else { "disconnect" };
                    let mut message = format!("Could not {action} {}. {}", site.name, e.trim());
                    if !message.ends_with(['.', '!', '?']) {
                        message.push('.');
                    }
                    message
                }
                Ok(()) if *current != expected => {
                    format!("NetworkManager did not apply the change to {}.", site.name)
                }
                Ok(()) => continue,
            };
            if !up {
                return Err(Failure::Confirmed(reason));
            }
            // A previous set can contain several independent connections.
            // Keep trying the others after a verified failure, but stop above
            // if inventory becomes unavailable or someone else changes it.
            reconnect_errors.push(reason);
        }
    }
    if reconnect_errors.is_empty() {
        Ok(())
    } else {
        Err(Failure::Confirmed(reconnect_errors.join(" ")))
    }
}

#[cfg(test)]
mod tests;
