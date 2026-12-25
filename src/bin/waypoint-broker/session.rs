use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(900);
const PAIRING: Duration = Duration::from_secs(60);
const AUDIT_LIMIT: usize = 64;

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
pub enum Refusal {
    Caller,
    Tenant,
    Check,
    Inactive,
    Pairing,
    Malformed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Requested,
    Allowed,
    Denied,
    Read,
    Undelivered,
    Refused(Refusal),
    Expired,
    Revoked,
    Disconnected,
    Released,
}

impl Event {
    fn is_traffic(self) -> bool {
        matches!(self, Self::Read | Self::Undelivered | Self::Refused(_))
    }
}

pub struct Session {
    pub scope: Option<Scope>,
    pub state: State,
    deadline: Instant,
    pub reads: u32,
    pub rejected: u32,
    pub events: VecDeque<(Instant, Event)>,
    pub dropped: u32,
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
            dropped: 0,
        }
    }

    fn record(&mut self, now: Instant, event: Event) {
        if self.events.len() >= AUDIT_LIMIT
            && let Some(oldest) = self.events.iter().position(|(_, event)| event.is_traffic())
        {
            self.events.remove(oldest);
            self.dropped = self.dropped.saturating_add(1);
        }
        self.events.push_back((now, event));
    }

    pub fn refuse(&mut self, now: Instant, reason: Refusal) {
        self.rejected = self.rejected.saturating_add(1);
        self.record(now, Event::Refused(reason));
    }

    pub fn undelivered(&mut self, now: Instant) {
        self.record(now, Event::Undelivered);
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
        self.end(Event::Revoked, Instant::now());
    }

    pub fn disconnect(&mut self, now: Instant) {
        self.end(Event::Disconnected, now);
    }

    fn end(&mut self, event: Event, now: Instant) {
        self.tick(now);
        if matches!(self.state, State::Active | State::Pending | State::New) {
            self.state = State::Revoked;
            self.record(now, event);
        }
    }

    pub fn remaining(&self, now: Instant) -> u64 {
        if matches!(self.state, State::Active | State::Pending | State::New) {
            self.deadline.saturating_duration_since(now).as_secs()
        } else {
            0
        }
    }

    fn authorize(&self, requested: Scope) -> Result<Scope, Refusal> {
        let granted = self
            .scope
            .filter(|_| self.state == State::Active)
            .ok_or(Refusal::Inactive)?;
        let Scope {
            site,
            check,
            conversation,
        } = requested;
        if conversation != granted.conversation {
            Err(Refusal::Caller)
        } else if site != granted.site {
            Err(Refusal::Tenant)
        } else if check != granted.check {
            Err(Refusal::Check)
        } else {
            Ok(granted)
        }
    }

    pub fn handle(&mut self, request: Request, now: Instant) -> Reply {
        self.tick(now);
        let mut health = None;
        let mut observed_at = None;
        let mut refusal = None;
        match request {
            Request::Pair { version: 1, scope }
                if self.state == State::New && scope.conversation != 0 =>
            {
                self.scope = Some(scope);
                self.state = State::Pending;
                self.record(now, Event::Requested);
            }
            Request::Pair { .. } => refusal = Some(Refusal::Pairing),
            Request::Release {} => {
                if matches!(self.state, State::New | State::Pending | State::Active) {
                    self.record(now, Event::Released);
                    self.state = State::Released;
                }
            }
            Request::Status {} => {}
            Request::Read { scope } => match self.authorize(scope) {
                Ok(granted) => {
                    health = Some(match granted.check {
                        check
                        @ (Check::SiteHealth | Check::GatewayHealth | Check::DeviceHealth) => {
                            observed_at = super::unifi::observation_time(granted.site);
                            super::unifi::preview(granted.site, check)
                        }
                        check => super::tailscale::preview(granted.site, check),
                    });
                    self.reads = self.reads.saturating_add(1);
                    self.record(now, Event::Read);
                }
                Err(reason) => refusal = Some(reason),
            },
        }
        let state = if let Some(reason) = refusal {
            self.refuse(now, reason);
            State::Denied
        } else {
            self.state
        };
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
