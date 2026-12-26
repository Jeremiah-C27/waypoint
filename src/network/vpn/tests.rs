use super::*;
use crate::network::VpnKind;
use std::collections::VecDeque;

const A: &str = "00000000-0000-0000-0000-000000000001";
const B: &str = "00000000-0000-0000-0000-000000000002";
const C: &str = "00000000-0000-0000-0000-000000000003";

#[derive(Default)]
struct Fake {
    active: Active,
    fail: VecDeque<(String, bool)>,
    change_on_error: bool,
    other_change: bool,
    actions: Vec<(String, bool)>,
    missing_after_change: Option<&'static str>,
    read_failures: usize,
}

impl Fake {
    fn with(ids: &[&str]) -> Self {
        Self {
            active: ids.iter().map(|id| id.to_string()).collect(),
            ..Self::default()
        }
    }
    fn fail(&mut self, id: &str, up: bool) {
        self.fail.push_back((id.into(), up));
    }
}

impl Backend for Fake {
    fn inventory(&mut self) -> Result<Vec<Site>, String> {
        if !self.actions.is_empty() && self.read_failures > 0 {
            self.read_failures -= 1;
            return Err("Busy".into());
        }
        Ok([A, B, C]
            .into_iter()
            .filter(|id| self.actions.is_empty() || self.missing_after_change != Some(*id))
            .map(|id| Site {
                uuid: id.into(),
                kind: VpnKind::WireGuard,
                name: id.into(),
                active: self.active.contains(id),
                autoconnect: false,
                device: None,
            })
            .collect())
    }
    fn set(&mut self, site: &Site, up: bool) -> Result<(), String> {
        let action = (site.uuid.clone(), up);
        let fail = self.fail.front() == Some(&action);
        self.actions.push(action);
        if !fail || self.change_on_error {
            if up {
                self.active.insert(site.uuid.clone());
            } else {
                self.active.remove(&site.uuid);
            }
        }
        if self.other_change {
            self.active.insert(B.into());
        }
        if fail {
            self.fail.pop_front();
            Err("Request failed".into())
        } else {
            Ok(())
        }
    }
}

#[test]
fn failed_disconnect_and_failed_activation_restore_only_previous_connections() {
    for (id, up) in [(B, false), (C, true)] {
        for applied in [false, true] {
            let mut nm = Fake::with(&[A, B]);
            nm.fail(id, up);
            nm.change_on_error = applied;
            let (result, undo) = run(&mut nm, Op::Switch(C.into()));
            assert!(matches!(result, Outcome::Failed(_)));
            assert_eq!(nm.active, Fake::with(&[A, B]).active);
            assert!(undo.is_none());
        }
    }
}

#[test]
fn failed_recovery_can_be_retried_without_replaying_a_completed_step() {
    let mut nm = Fake::with(&[A, B]);
    nm.fail(C, true);
    nm.fail(B, true);
    let (result, undo) = run(&mut nm, Op::Switch(C.into()));
    assert!(result.message().contains("Recovery failed"));
    let undo = undo.unwrap();
    assert!(undo.recovery);
    assert!(!undo.expects_inactive(A));
    assert!(undo.expects_inactive(B));
    assert_eq!(nm.active, Fake::with(&[A]).active);
    nm.actions.clear();
    let (result, again) = run(&mut nm, Op::Undo(undo));
    assert!(matches!(result, Outcome::Done(_)));
    assert!(again.is_none());
    assert_eq!(nm.actions, [(B.into(), true)]);
}

#[test]
fn partial_undo_warns_and_retries_only_the_missing_vpn() {
    let mut nm = Fake::with(&[A, B]);
    let (_, undo) = run(&mut nm, Op::Switch(C.into()));
    nm.fail(B, true);
    let (result, retry) = run(&mut nm, Op::Undo(undo.unwrap()));
    assert!(matches!(result, Outcome::Failed(_)));
    assert!(result.message().contains("Some changes remain"));
    let retry = retry.unwrap();
    assert!(retry.recovery);
    assert_eq!(nm.active, Fake::with(&[A]).active);
    nm.actions.clear();
    let (result, again) = run(&mut nm, Op::Undo(retry));
    assert!(matches!(result, Outcome::Done(_)));
    assert!(again.is_none());
    assert_eq!(nm.actions, [(B.into(), true)]);
    assert_eq!(nm.active, Fake::with(&[A, B]).active);
}

#[test]
fn verified_undo_succeeds_despite_a_late_command_error() {
    for reconnect in [false, true] {
        let mut nm = Fake::default();
        let change = if reconnect {
            nm.active.insert(A.into());
            Op::Disconnect(A.into())
        } else {
            Op::Connect(A.into())
        };
        let before = nm.active.clone();
        let (_, undo) = run(&mut nm, change);
        nm.fail(A, reconnect);
        nm.change_on_error = true;
        let (result, retry) = run(&mut nm, Op::Undo(undo.unwrap()));
        assert_eq!(nm.active, before);
        assert_eq!(result, Outcome::Done("Restored previous VPNs".into()));
        assert!(retry.is_none());
    }
}

#[test]
fn failed_switch_reports_verified_recovery_after_a_late_reconnect_error() {
    let mut nm = Fake::with(&[A]);
    nm.fail(C, true);
    nm.fail(A, true);
    nm.change_on_error = true;
    let (result, retry) = run(&mut nm, Op::Switch(C.into()));
    assert!(matches!(result, Outcome::Failed(_)));
    assert!(result.message().contains("Previous VPNs restored"));
    assert_eq!(nm.active, Fake::with(&[A]).active);
    assert!(retry.is_none());
}

#[test]
fn temporary_unavailability_preserves_undo_until_the_next_validated_read() {
    let mut nm = Fake::with(&[A]);
    let (_, undo) = run(&mut nm, Op::Switch(C.into()));
    let undo = undo.unwrap();
    assert!(!undo.recovery);
    assert_eq!(
        undo.summary(&nm.inventory().unwrap()),
        format!("Restore only {A}")
    );
    nm.read_failures = 1;
    let (result, retry) = run(&mut nm, Op::Undo(undo.clone()));
    assert!(matches!(result, Outcome::Failed(_)));
    assert_eq!(retry.as_ref(), Some(&undo));
    nm.active.insert(B.into());
    nm.actions.clear();
    let (result, retry) = run(&mut nm, Op::Undo(retry.unwrap()));
    assert!(matches!(result, Outcome::Failed(_)));
    assert!(retry.is_none());
    assert!(nm.actions.is_empty());
}

#[test]
fn undo_uses_fresh_set_and_rejects_intervening_changes() {
    let mut nm = Fake::with(&[A, B]);
    let (_, undo) = run(&mut nm, Op::Switch(C.into()));
    let undo = undo.unwrap();
    assert_eq!(nm.active, Fake::with(&[C]).active);
    nm.active.insert(A.into());
    nm.actions.clear();
    assert!(matches!(
        run(&mut nm, Op::Undo(undo.clone())).0,
        Outcome::Failed(_)
    ));
    assert!(nm.actions.is_empty());
    nm.active.remove(A);
    assert!(matches!(run(&mut nm, Op::Undo(undo)).0, Outcome::Done(_)));
    assert_eq!(nm.active, Fake::with(&[A, B]).active);
}

#[test]
fn no_op_changes_never_create_an_inverse() {
    let mut nm = Fake::with(&[A]);
    for op in [
        Op::Connect(A.into()),
        Op::Disconnect(B.into()),
        Op::Switch(A.into()),
    ] {
        assert!(run(&mut nm, op).1.is_none());
    }
    assert!(nm.actions.is_empty());
}

#[test]
fn unexpected_changes_stop_the_operation_before_touching_another_profile() {
    let mut nm = Fake::with(&[A]);
    nm.other_change = true;
    let (result, undo) = run(&mut nm, Op::Switch(C.into()));
    assert!(matches!(result, Outcome::Failed(_)));
    assert_eq!(nm.actions, [(A.into(), false)]);
    assert!(undo.is_none());
}

#[test]
fn one_failed_reconnect_does_not_abandon_other_previous_vpns() {
    let mut nm = Fake::with(&[A, B]);
    nm.fail(C, true);
    nm.fail(A, true);
    let (result, undo) = run(&mut nm, Op::Switch(C.into()));
    assert!(matches!(result, Outcome::Failed(_)));
    assert_eq!(nm.active, Fake::with(&[B]).active);
    nm.actions.clear();
    let (result, _) = run(&mut nm, Op::Undo(undo.unwrap()));
    assert!(matches!(result, Outcome::Done(_)));
    assert_eq!(nm.actions, [(A.into(), true)]);
    assert_eq!(nm.active, Fake::with(&[A, B]).active);
}

#[test]
#[ignore = "requires the three isolated WireGuard profiles in teaming-nm-check.sh"]
fn real_networkmanager_switch_and_recovery() {
    assert_eq!(std::env::var("WAYPOINT_DISPOSABLE_VM").as_deref(), Ok("1"));
    let rows = profiles().unwrap();
    assert_eq!(rows.len(), 3, "the fixture must own every VPN");
    let [first, second, blocked] = [0, 1, 2].map(|n| {
        rows.iter()
            .find(|s| s.kind == VpnKind::WireGuard && s.name == format!("Waypoint lab {n}"))
            .expect("isolated VPN fixture is missing")
            .uuid
            .clone()
    });
    let before = Active::from([first.clone(), second.clone()]);
    assert_eq!(active(&rows), before);
    let current = || active(&profiles().unwrap());
    let mut downs = Vec::new();
    let (result, undo) = execute(Op::Switch(blocked), |id| downs.push(id.to_owned()));
    assert!(matches!(result, Outcome::Failed(_)), "{result:?}");
    assert_eq!(downs.into_iter().collect::<Active>(), before);
    assert!(undo.is_none());
    assert_eq!(current(), before, "recovery result {result:?}");
    let tunnel = crate::network::tunnel(&first).unwrap();
    assert_eq!(tunnel.device.as_deref(), Some("wpwg0"));
    assert_eq!(tunnel.address4.as_deref(), Some("192.0.2.1/32"));
    let (result, undo) = execute(Op::Switch(first.clone()), |_| {});
    assert!(matches!(result, Outcome::Done(_)), "{result:?}");
    assert_eq!(current(), Active::from([first]));
    let (result, _) = execute(Op::Undo(undo.unwrap()), |_| {});
    assert!(matches!(result, Outcome::Done(_)), "{result:?}");
    assert_eq!(current(), before);
}

#[test]
fn missing_switch_target_stops_early_and_restores_previous() {
    let mut nm = Fake::with(&[A, B]);
    nm.missing_after_change = Some(C);
    let (result, undo) = run(&mut nm, Op::Switch(C.into()));
    assert!(matches!(result, Outcome::Failed(_)));
    assert!(undo.is_none());
    assert_eq!(nm.actions, [(A.into(), false), (A.into(), true)]);
    assert_eq!(nm.active, Fake::with(&[A, B]).active);
}
#[test]
fn disconnect_all_retries_readback_and_undo_requires_restore_targets() {
    let mut nm = Fake::with(&[A, B]);
    nm.read_failures = 1;
    let (result, undo) = run(&mut nm, Op::DisconnectAll);
    assert!(matches!(result, Outcome::Done(_)));
    assert!(nm.active.is_empty());
    nm.missing_after_change = Some(A);
    let undo = undo.unwrap();
    assert!(!undo.still_applies(&nm.inventory().unwrap()));
    assert!(matches!(run(&mut nm, Op::Undo(undo)).0, Outcome::Failed(_)));
    assert_eq!(nm.actions.len(), 2);
}
#[test]
fn unreadable_readback_stops_changes_without_guessing() {
    let mut nm = Fake::with(&[A, B]);
    nm.read_failures = 2;
    let (result, undo) = run(&mut nm, Op::Switch(C.into()));
    assert!(matches!(result, Outcome::Failed(_)));
    assert!(undo.is_none());
    assert_eq!(nm.actions, [(A.into(), false)]);
}
