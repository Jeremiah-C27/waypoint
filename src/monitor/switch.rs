pub mod credentials;

use super::Monitor;
use crate::network::{
    Sample,
    snmp::{Cable, Delta, Device, Login, Poll, Port, Problem, Profile, Session},
};
use std::{
    collections::{HashMap, VecDeque},
    net::SocketAddr,
    sync::{Arc, Mutex, Weak, mpsc},
    time::{Duration, Instant},
};

pub const INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct Reading {
    pub index: u32,
    pub last: Option<Port>,
    pub error: Option<Problem>,
    pub delta: Option<Delta>,
    pub samples: VecDeque<Sample>,
}

impl Reading {
    pub(crate) fn needs_attention(&self, all_ports: bool) -> bool {
        self.error.is_some()
            || self.delta.as_ref().is_some_and(Delta::has_loss)
            || !all_ports
                && self
                    .last
                    .as_ref()
                    .is_some_and(|p| p.admin != Some(2) && !p.is_up())
    }

    fn new(index: u32) -> Self {
        Self {
            index,
            last: None,
            error: None,
            delta: None,
            samples: VecDeque::new(),
        }
    }

    fn record(&mut self, result: Result<Port, Problem>) {
        match result {
            Err(e) => {
                self.error = Some(e);
                self.delta = None;
            }
            Ok(p) => {
                let previous = self.last.as_ref();
                let d = previous
                    .filter(|_| self.error.is_none())
                    .and_then(|old| p.delta(old));
                if previous
                    .is_some_and(|old| old.name != p.name || old.description != p.description)
                {
                    self.samples.clear();
                }
                if let Some([Some(rx), Some(tx)]) = d.as_ref().map(|d| d.mbps) {
                    let gap = self
                        .samples
                        .back()
                        .is_none_or(|last| previous.is_none_or(|old| last.at != old.at));
                    self.samples.push_back(Sample {
                        at: p.at,
                        down_mbps: rx,
                        up_mbps: tx,
                        gap_before: gap,
                    });
                }
                self.samples
                    .retain(|s| p.at.saturating_duration_since(s.at) <= Duration::from_secs(60));
                self.delta = d;
                self.last = Some(p);
                self.error = None;
            }
        }
    }
}

#[derive(Clone)]
pub struct Status {
    pub device: Device,
    pub problem: Option<Problem>,
    pub all: bool,
    pub capped: bool,
    pub ports: Vec<Reading>,
    pub last_poll: Option<Instant>,
    pub stopped: bool,
    pub keyring: Option<Result<(), &'static str>>,
    pub failures: u8,
}

impl Status {
    /// The same first sample as a live monitor, without scheduling another poll.
    pub fn snapshot(poll: Poll) -> Result<Self, Problem> {
        if poll.ports.is_empty() {
            return Err(Problem::NoInterfaces);
        }
        let mut state = Self::new(&[]);
        state.update(Ok(poll));
        match state.problem {
            Some(error) => Err(error),
            None => Ok(state),
        }
    }

    fn new(indices: &[u32]) -> Self {
        Self {
            device: Device::default(),
            problem: None,
            all: indices.is_empty(),
            capped: false,
            ports: indices.iter().map(|i| Reading::new(*i)).collect(),
            last_poll: None,
            stopped: false,
            keyring: None,
            failures: 0,
        }
    }

    pub fn needs_attention(&self) -> bool {
        self.problem.is_some()
            || self
                .ports
                .iter()
                .any(|reading| reading.needs_attention(self.all))
    }

    fn update(&mut self, poll: Result<Poll, Problem>) {
        match poll {
            Err(error) => {
                self.device = Device::default();
                self.apply(vec![Err(error); self.ports.len().max(1)]);
            }
            Ok(poll) => {
                self.device = poll.device;
                self.capped = poll.capped;
                // A fresh walk can add, remove or reorder rows on every poll.
                let mut prior: HashMap<_, _> = std::mem::take(&mut self.ports)
                    .into_iter()
                    .map(|reading| (reading.index, reading))
                    .collect();
                let (ports, values) = poll
                    .ports
                    .into_iter()
                    .map(|(index, value)| {
                        (
                            prior.remove(&index).unwrap_or_else(|| Reading::new(index)),
                            value,
                        )
                    })
                    .unzip();
                self.ports = ports;
                self.apply(values);
            }
        }
    }

    fn apply(&mut self, results: Vec<Result<Port, Problem>>) {
        let complete_failure = results.iter().all(Result::is_err);
        self.problem = if complete_failure {
            results.first().and_then(|r| r.as_ref().err().copied())
        } else {
            None
        };
        let permanent = results.iter().any(|r| {
            matches!(
                r,
                Err(Problem::Authentication
                    | Problem::Engine
                    | Problem::Denied
                    | Problem::Changed
                    | Problem::NoInterfaces)
            )
        });
        self.failures = if complete_failure {
            self.failures.saturating_add(1)
        } else {
            0
        };
        self.stopped = permanent
            || self.failures >= 3
            || (complete_failure && results.iter().all(|r| matches!(r, Err(Problem::Missing))));
        for (reading, result) in self.ports.iter_mut().zip(results) {
            reading.record(result);
        }
        self.last_poll = Some(Instant::now());
    }
}

pub struct Lookup {
    receiver: mpsc::Receiver<Result<Box<Port>, Problem>>,
    // Closing the lookup stops the worker before the next SNMP request.
    _alive: Arc<()>,
}

impl Lookup {
    pub fn poll(&self) -> Option<Result<Box<Port>, Problem>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(Problem::Changed)),
        }
    }
}

enum Request {
    Refresh,
    Locate {
        cable: Cable,
        vlan: Option<u16>,
        still_connected: fn(&Cable) -> bool,
        alive: Weak<()>,
        result: mpsc::Sender<Result<Box<Port>, Problem>>,
    },
}

pub struct Watch {
    pub profile: Profile,
    pub address: SocketAddr,
    pub revision: u64,
    status: Arc<Mutex<Arc<Status>>>,
    // One pending request at most. Only the worker owns the login and socket.
    requests: mpsc::SyncSender<Request>,
}

impl Watch {
    #[cfg(test)]
    pub(crate) fn without_worker(address: SocketAddr, revision: u64) -> Self {
        Self {
            profile: Profile::UniFi,
            address,
            revision,
            status: Arc::new(Mutex::new(Arc::new(Status::new(&[])))),
            requests: mpsc::sync_channel(1).0,
        }
    }

    pub fn can_refresh(&self) -> bool {
        let s = self.status.lock().unwrap_or_else(|e| e.into_inner());
        !s.stopped
            && s.last_poll
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(1))
    }

    pub fn refresh(&self) {
        if self.can_refresh() {
            let _ = self.requests.try_send(Request::Refresh);
        }
    }

    pub fn can_locate(&self) -> bool {
        let s = self.status();
        !s.stopped && s.last_poll.is_some() && s.failures == 0
    }

    pub fn locate(&self, cable: Cable, vlan: Option<u16>) -> Result<Lookup, &'static str> {
        self.locate_checked(cable, vlan, Cable::current)
    }

    fn locate_checked(
        &self,
        cable: Cable,
        vlan: Option<u16>,
        still_connected: fn(&Cable) -> bool,
    ) -> Result<Lookup, &'static str> {
        if !self.can_locate() {
            return Err("Wait for a successful switch reading before looking up a cable.");
        }
        let (result, receiver) = mpsc::channel();
        let alive = Arc::new(());
        self.requests
            .try_send(Request::Locate {
                cable,
                vlan,
                still_connected,
                alive: Arc::downgrade(&alive),
                result,
            })
            .map_err(|_| "The switch is busy. Try again after the next reading.")?;
        Ok(Lookup {
            receiver,
            _alive: alive,
        })
    }

    pub fn status(&self) -> Arc<Status> {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Monitor {
    pub fn watch_switch(
        self: &Arc<Self>,
        mut form: Login,
        remember: Option<credentials::Save>,
    ) -> Result<Watch, Problem> {
        let address = form.endpoint()?;
        let indices = form.selection()?;
        let revision = self.lock().revision;
        if !self.current_network(revision) {
            return Err(Problem::Changed);
        }
        let status = Arc::new(Mutex::new(Arc::new(Status::new(&indices))));
        let (tx, rx) = mpsc::sync_channel(1);
        let watch = Watch {
            profile: form.profile,
            address,
            revision,
            status,
            requests: tx,
        };
        let status = Arc::downgrade(&watch.status);
        let m = self.clone();
        std::thread::spawn(move || {
            let current = || status.strong_count() > 0 && m.current_network(revision);
            let mut session = None;
            let mut save = remember;
            loop {
                let result = (|| {
                    if !current() {
                        return Err(Problem::Changed);
                    }
                    if session.is_none() {
                        session = Some(Session::open(&form)?);
                    }
                    session
                        .as_mut()
                        .ok_or(Problem::Transport)?
                        .poll(&indices, current)
                })();
                let result = if current() {
                    result
                } else {
                    Err(Problem::Changed)
                };
                if result.is_err() {
                    session = None;
                }
                let verified = result
                    .as_ref()
                    .is_ok_and(|p| p.ports.iter().any(|(_, v)| v.is_ok()));
                let start = Instant::now();
                let stopped = {
                    let Some(shared) = status.upgrade() else {
                        return;
                    };
                    let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
                    Arc::make_mut(&mut s).update(result);
                    s.stopped
                };
                m.changed();
                if stopped {
                    break;
                }
                if verified
                    && current()
                    && let Some(request) = save.take()
                {
                    let saved = request.run(&mut form);
                    let Some(shared) = status.upgrade() else {
                        return;
                    };
                    Arc::make_mut(&mut shared.lock().unwrap_or_else(|e| e.into_inner())).keyring =
                        Some(saved);

                    m.changed();
                }
                // A lookup is an independent, one-shot read. It neither
                // advances the charts nor resets the regular polling timer.
                while start.elapsed() < INTERVAL {
                    let wait = INTERVAL.saturating_sub(start.elapsed());
                    match rx.recv_timeout(wait) {
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Ok(Request::Refresh) => {
                            if !current() || start.elapsed() >= Duration::from_secs(1) {
                                break;
                            }
                        }
                        Ok(Request::Locate {
                            cable,
                            vlan,
                            still_connected,
                            alive,
                            result,
                        }) => {
                            let valid =
                                || alive.strong_count() > 0 && current() && still_connected(&cable);
                            let found = session
                                .as_mut()
                                .ok_or(Problem::Transport)
                                .and_then(|agent| agent.learned_port(cable.mac, vlan, valid))
                                .and_then(|list| list.learned.ok_or(Problem::NotLearned));
                            let _ = result.send(if current() {
                                found
                            } else {
                                Err(Problem::Changed)
                            });
                            m.changed();
                            if !current() {
                                break;
                            }
                        }
                    }
                }
            }
        });
        Ok(watch)
    }
}

#[cfg(test)]
mod tests;
