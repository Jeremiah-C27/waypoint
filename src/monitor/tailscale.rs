use super::{Monitor, State, Tone};
use crate::network::tailscale::{self, Connection, Problem, Snapshot, Switch};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default, Clone)]
pub struct TailscaleState {
    pub snapshot: Option<Snapshot>,
    pub problem: Option<Problem>,
    pub checked: Option<Instant>,
    pub refreshing: bool,
    pub switching: bool,
    pub pending: Option<Switch>,
    generation: u64,
}

impl TailscaleState {
    pub fn current(&self) -> Option<&Snapshot> {
        if self.problem.is_some() || self.switching {
            None
        } else {
            self.snapshot.as_ref()
        }
    }

    pub fn connected(&self) -> bool {
        self.current()
            .is_some_and(|s| s.connection == Connection::Running)
    }
}

impl State {
    fn record_tailscale(&mut self, result: Result<Snapshot, Problem>) -> bool {
        let tail = &mut self.tailscale;
        tail.refreshing = false;
        tail.checked = Some(Instant::now());
        let changed = match result {
            Ok(snapshot) => {
                let changed = tail.problem.is_some()
                    || tail.snapshot.as_ref().is_some_and(|prev| {
                        prev.selected() != snapshot.selected()
                            || prev.connection != snapshot.connection
                            || prev.ips != snapshot.ips
                    });
                tail.problem = None;
                tail.snapshot = Some(snapshot);
                changed
            }
            Err(problem) => {
                let changed = tail.current().is_some();
                tail.problem = Some(problem);
                changed
            }
        };
        if changed {
            self.invalidate_checks();
        }
        changed
    }
}

impl Monitor {
    pub fn refresh_tailscale(self: &Arc<Self>, force: bool) {
        let generation = {
            let mut s = self.lock();
            let tail = &mut s.tailscale;
            let interval = if tail.problem == Some(Problem::Missing) {
                60
            } else {
                15
            };
            if tail.refreshing
                || tail.switching
                || (!force
                    && tail
                        .checked
                        .is_some_and(|at| at.elapsed() < Duration::from_secs(interval)))
            {
                return;
            }
            tail.refreshing = true;
            tail.generation
        };
        self.changed();
        let m = self.clone();
        std::thread::spawn(move || {
            let result = tailscale::read();
            let mut s = m.lock();
            if s.tailscale.generation != generation {
                return;
            }
            let changed = s.record_tailscale(result);
            drop(s);
            if changed {
                m.run_checks();
            }
            m.changed();
            m.publish();
        });
    }

    pub fn request_switch(&self, request: Switch) {
        let mut s = self.lock();
        if s.changing || s.tailscale.pending.is_some() {
            s.toast("Finish the current network change first.", Tone::Info, None);
        } else if s
            .tailscale
            .current()
            .is_some_and(|t| t.contains_switch(&request))
        {
            s.tailscale.pending = Some(request);
        } else {
            s.toast(Problem::Changed.message(), Tone::Error, None);
        }
        drop(s);
        self.changed();
    }

    pub fn finish_switch(self: &Arc<Self>, confirm: bool) {
        let Some(request) = self.lock().tailscale.pending.take() else {
            return;
        };
        self.changed();
        if !confirm {
            return;
        }
        let Some(permit) = self.begin_change(true) else {
            return;
        };
        {
            let mut s = self.lock();
            s.tailscale.generation = s.tailscale.generation.wrapping_add(1);
            s.tailscale.refreshing = false;
            s.tailscale.switching = true;
        }
        let m = self.clone();
        std::thread::spawn(move || {
            let (after, verified) = tailscale::switch(&request);
            let mut s = m.lock();
            s.tailscale.switching = false;
            s.record_tailscale(after);
            let (message, tone) = match (verified, s.tailscale.current()) {
                (Ok(()), Some(t)) => (
                    format!("Selected {} · {}", request.to.account, t.connection.label()),
                    if t.connection == Connection::Running {
                        Tone::Success
                    } else {
                        Tone::Info
                    },
                ),
                (Err(problem), _) => (problem.message().to_owned(), Tone::Error),
                _ => (Problem::Unconfirmed.message().to_owned(), Tone::Error),
            };
            s.toast(message, tone, None);
            drop(s);
            drop(permit);
            m.publish();
        });
    }
}
