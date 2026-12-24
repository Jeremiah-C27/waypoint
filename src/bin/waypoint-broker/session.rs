use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(900);
const PAIRING: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Site {
    FixtureNorth,
    FixtureSouth,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    SiteHealth,
    GatewayHealth,
    DeviceHealth,
    ServiceHealth,
    ConnectionHealth,
    RouteStatus,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub site: Site,
    pub check: Check,
    pub conversation: u64,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Pair { version: u16, scope: Scope },
    Status {},
    Read { scope: Scope },
    Release {},
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    New,
    Pending,
    Active,
    Denied,
    Revoked,
    Expired,
    Released,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    Healthy,
    Unavailable,
    Offline,
    Stale,
    RateLimited,
    Unauthorized,
}

#[derive(Debug, Serialize)]
pub struct Reply {
    pub version: u16,
    pub synthetic: bool,
    pub state: State,
    pub seconds_left: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health: Option<Health>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Requested,
    Allowed,
    Denied,
    Read,
    Rejected,
    Expired,
    Revoked,
    Released,
}

pub struct Session {
    pub scope: Option<Scope>,
    pub state: State,
    deadline: Instant,
    pub reads: u32,
    pub rejected: u32,
    pub events: VecDeque<(Instant, Event)>,
}

impl Session {
    pub fn new(now: Instant) -> Self {
        Self {
            scope: None,
            state: State::New,
            deadline: now + PAIRING,
            reads: 0,
            rejected: 0,
            events: VecDeque::new(),
        }
    }

    fn record(&mut self, now: Instant, event: Event) {
        if self.events.len() == 64 {
            self.events.pop_front();
        }
        self.events.push_back((now, event));
    }

    pub fn tick(&mut self, now: Instant) {
        if matches!(self.state, State::New | State::Pending | State::Active) && now >= self.deadline
        {
            self.state = State::Expired;
            self.record(now, Event::Expired);
        }
    }

    pub fn decide(&mut self, allow: bool, now: Instant) {
        self.tick(now);
        if self.state == State::Pending {
            if allow {
                self.state = State::Active;
                self.record(now, Event::Allowed);
                self.deadline = now + TTL;
            } else {
                self.state = State::Denied;
                self.record(now, Event::Denied);
            }
        }
    }

    pub fn revoke(&mut self) {
        if matches!(self.state, State::Active | State::Pending | State::New) {
            self.state = State::Revoked;
            self.record(Instant::now(), Event::Revoked);
        }
    }

    pub fn remaining(&self, now: Instant) -> u64 {
        if matches!(self.state, State::Active | State::Pending | State::New) {
            self.deadline.saturating_duration_since(now).as_secs()
        } else {
            0
        }
    }

    pub fn handle(&mut self, request: Request, now: Instant) -> Reply {
        self.tick(now);
        let mut health = None;
        let mut observed_at = None;
        let mut state = self.state;
        match request {
            Request::Pair { version: 1, scope }
                if self.state == State::New && scope.conversation != 0 =>
            {
                self.scope = Some(scope);
                self.state = State::Pending;
                self.record(now, Event::Requested);
                state = self.state;
            }
            Request::Release {} => {
                if self.state != State::Released {
                    self.record(now, Event::Released);
                }
                self.state = State::Released;
                state = self.state;
            }
            Request::Status {} => {}
            Request::Read { scope } if self.state == State::Active && Some(scope) == self.scope => {
                health = Some(match scope.check {
                    check @ (Check::SiteHealth | Check::GatewayHealth | Check::DeviceHealth) => {
                        observed_at = super::unifi::observation_time(scope.site);
                        super::unifi::preview(scope.site, check)
                    }
                    check => super::tailscale::preview(scope.site, check),
                });
                self.reads = self.reads.saturating_add(1);
                self.record(now, Event::Read);
            }
            _ => {
                self.rejected = self.rejected.saturating_add(1);
                self.record(now, Event::Rejected);
                state = State::Denied;
            }
        }
        Reply {
            version: 1,
            synthetic: true,
            state,
            seconds_left: self.remaining(now),
            health,
            observed_at,
        }
    }
}
