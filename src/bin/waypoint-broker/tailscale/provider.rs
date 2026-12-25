use super::{
    observation::{
        AccountIdentity, AccountObservation, BackendState, MAX_OBSERVATION_AGE_SECS,
        ObservationError, ParallelSnapshot, select_account,
    },
    routes::{AttributedRoute, Ipv4Prefix, RouteError, RouteScope, attribute_route},
};
use crate::session::{Check, Health, Site};
use std::{
    cell::Cell,
    net::Ipv4Addr,
    time::{SystemTime, UNIX_EPOCH},
};

const NORTH_ACCOUNT_ID: &str = "11111111111111111111111111111111";
const SOUTH_ACCOUNT_ID: &str = "22222222222222222222222222222222";
const SHARED_SUBNET: &str = "10.20.0.0/16";
const SHARED_TARGET: Ipv4Addr = Ipv4Addr::new(10, 20, 0, 8);
const PREVIEW_STEP_SECS: u64 = 2;

const NORTH_STATUS_JSON: &str = r#"{"State":"Running","Login":"","Network":"north.example.test","IP":"100.64.0.10","User":"fixture-north@example.test","Peers":[{"Addresses":["100.64.0.11","fd7a:115c:a1e0::11"],"RouterID":"north","Name":"edge.example.test","IP":"100.64.0.11","Online":true,"Path":"Direct","Routes":["10.20.0.0/16"]}],"Rates":[12.5,8.0]}"#;
const SOUTH_STATUS_JSON: &str = r#"{"State":"Running","Login":"","Network":"south.example.test","IP":"100.64.0.20","User":"fixture-south@example.test","Peers":[{"Addresses":["100.64.0.21","fd7a:115c:a1e0::21"],"RouterID":"south","Name":"edge.example.test","IP":"100.64.0.21","Online":true,"Path":"DERP · nyc","Routes":["10.20.0.0/16"]}],"Rates":[4.0,3.5]}"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProviderMode {
    SyntheticPreview,
    LiveDisabled,
}

impl ProviderMode {
    pub(super) fn from_live_flag(live_requested: bool) -> Self {
        if live_requested {
            Self::LiveDisabled
        } else {
            Self::SyntheticPreview
        }
    }

    pub(super) fn allows_read(self) -> bool {
        matches!(self, Self::SyntheticPreview)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ServiceKind {
    Proxmox,
    Https,
    Http,
    Ssh,
    Rdp,
}

impl ServiceKind {
    pub(super) fn parse(name: &str) -> Option<Self> {
        match name {
            "Proxmox" => Some(Self::Proxmox),
            "HTTPS" => Some(Self::Https),
            "HTTP" => Some(Self::Http),
            "SSH" => Some(Self::Ssh),
            "RDP" => Some(Self::Rdp),
            _ => None,
        }
    }

    pub(super) fn port(self) -> u16 {
        match self {
            Self::Proxmox => 8006,
            Self::Https => 443,
            Self::Http => 80,
            Self::Ssh => 22,
            Self::Rdp => 3389,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProbeIsolation {
    AccountNetstackOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ProbeRequest {
    pub(super) account_id: String,
    pub(super) tailnet_id: String,
    pub(super) router_id: String,
    pub(super) subnet: Ipv4Prefix,
    pub(super) target: Ipv4Addr,
    pub(super) service: ServiceKind,
    pub(super) port: u16,
    pub(super) isolation: ProbeIsolation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProbeOutcome {
    Reachable,
    Unavailable,
}

pub(super) trait ObservationSource {
    fn snapshot(&self) -> Result<ParallelSnapshot, ObservationError>;
}

impl<T: ObservationSource + ?Sized> ObservationSource for &T {
    fn snapshot(&self) -> Result<ParallelSnapshot, ObservationError> {
        (**self).snapshot()
    }
}

pub(super) trait ServiceProbe {
    fn probe(&self, request: &ProbeRequest) -> ProbeOutcome;
}

impl<T: ServiceProbe + ?Sized> ServiceProbe for &T {
    fn probe(&self, request: &ProbeRequest) -> ProbeOutcome {
        (**self).probe(request)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SiteBinding {
    pub(super) account: AccountIdentity,
    pub(super) route: RouteScope,
    pub(super) service_name: &'static str,
}

impl SiteBinding {
    fn predefined_service(&self) -> Option<ServiceKind> {
        ServiceKind::parse(self.service_name)
    }

    fn is_valid(&self) -> bool {
        self.account.is_valid() && self.route.is_valid() && self.predefined_service().is_some()
    }
}

pub(super) fn site_binding(site: Site) -> SiteBinding {
    let subnet = Ipv4Prefix::parse(SHARED_SUBNET).expect("valid fixture subnet");
    match site {
        Site::FixtureNorth => SiteBinding {
            account: AccountIdentity {
                account_id: NORTH_ACCOUNT_ID.into(),
                node_id: "n-node".into(),
                tailnet_id: "n-net".into(),
                user_id: 1,
            },
            route: RouteScope {
                subnet,
                router_id: "north".into(),
                target: SHARED_TARGET,
            },
            service_name: "HTTPS",
        },
        Site::FixtureSouth => SiteBinding {
            account: AccountIdentity {
                account_id: SOUTH_ACCOUNT_ID.into(),
                node_id: "s-node".into(),
                tailnet_id: "s-net".into(),
                user_id: 2,
            },
            route: RouteScope {
                subnet,
                router_id: "south".into(),
                target: SHARED_TARGET,
            },
            service_name: "HTTPS",
        },
    }
}

struct ObservedRoute {
    observed_at: u64,
    route: AttributedRoute,
}

type WallClock = fn() -> Result<u64, ObservationError>;

pub(super) struct TailscaleProvider<S, P, C = WallClock> {
    mode: ProviderMode,
    source: S,
    probe: P,
    clock: C,
}

impl<S: ObservationSource, P: ServiceProbe> TailscaleProvider<S, P> {
    pub(super) fn new(mode: ProviderMode, source: S, probe: P) -> Self {
        Self {
            mode,
            source,
            probe,
            clock: current_epoch_secs,
        }
    }

    pub(super) fn with_clock<C: Fn() -> Result<u64, ObservationError>>(
        self,
        clock: C,
    ) -> TailscaleProvider<S, P, C> {
        TailscaleProvider {
            mode: self.mode,
            source: self.source,
            probe: self.probe,
            clock,
        }
    }
}

impl<S, P, C> TailscaleProvider<S, P, C>
where
    S: ObservationSource,
    P: ServiceProbe,
    C: Fn() -> Result<u64, ObservationError>,
{
    pub(super) fn evaluate(
        &self,
        binding: &SiteBinding,
        check: Check,
        cancelled: &impl Fn() -> bool,
    ) -> Health {
        if !self.mode.allows_read() || cancelled() || !binding.is_valid() {
            return Health::Unavailable;
        }
        let result = match check {
            Check::ConnectionHealth => match self.connection_observation(binding) {
                Ok(_) => Health::Healthy,
                Err(health) => health,
            },
            Check::RouteStatus => match self.attributed_route(binding) {
                Ok(_) => Health::Healthy,
                Err(health) => health,
            },
            Check::ServiceHealth => self.service_health(binding, cancelled),
            Check::SiteHealth | Check::GatewayHealth | Check::DeviceHealth => Health::Unavailable,
        };
        if cancelled() {
            Health::Unavailable
        } else {
            result
        }
    }

    fn connection_observation(&self, binding: &SiteBinding) -> Result<AccountObservation, Health> {
        let snapshot = match self.source.snapshot() {
            Ok(snapshot) => snapshot,
            Err(ObservationError::Unavailable | ObservationError::Malformed) => {
                return Err(Health::Unavailable);
            }
        };
        let Ok(now) = (self.clock)() else {
            return Err(Health::Unavailable);
        };
        let Some(observation) = select_account(&snapshot.accounts, &binding.account) else {
            return Err(Health::Unavailable);
        };
        if !observation.status.is_valid() {
            return Err(Health::Unavailable);
        }
        if observation.observed_at > snapshot.captured_at || snapshot.captured_at > now {
            return Err(Health::Unavailable);
        }
        if now - observation.observed_at > MAX_OBSERVATION_AGE_SECS {
            return Err(Health::Stale);
        }
        if observation.crashed {
            return Err(Health::Unavailable);
        }
        if !observation.session_active {
            return Err(Health::Offline);
        }
        match BackendState::parse(&observation.status.state) {
            BackendState::Running => {
                if observation.status.has_running_endpoints() {
                    Ok(observation.clone())
                } else {
                    Err(Health::Unavailable)
                }
            }
            BackendState::Stopped => Err(Health::Offline),
            BackendState::NeedsLogin
            | BackendState::NeedsMachineAuth
            | BackendState::InUseOtherUser => Err(Health::Unauthorized),
            BackendState::Starting | BackendState::Unavailable => Err(Health::Unavailable),
        }
    }

    fn attributed_route(&self, binding: &SiteBinding) -> Result<ObservedRoute, Health> {
        let observation = self.connection_observation(binding)?;
        let route = attribute_route(&observation.status, &binding.route)
            .map_err(RouteError::into_health)?;
        Ok(ObservedRoute {
            observed_at: observation.observed_at,
            route,
        })
    }

    fn service_health(&self, binding: &SiteBinding, cancelled: &impl Fn() -> bool) -> Health {
        let Some(service) = binding.predefined_service() else {
            return Health::Unavailable;
        };
        let pre = match self.attributed_route(binding) {
            Ok(route) => route,
            Err(health) => return health,
        };
        let request = ProbeRequest {
            account_id: binding.account.account_id.clone(),
            tailnet_id: binding.account.tailnet_id.clone(),
            router_id: pre.route.router_id.clone(),
            subnet: pre.route.subnet,
            target: pre.route.target,
            service,
            port: service.port(),
            isolation: ProbeIsolation::AccountNetstackOnly,
        };
        if cancelled() {
            return Health::Unavailable;
        }
        let outcome = self.probe.probe(&request);
        let Ok(probe_completed_at) = (self.clock)() else {
            return Health::Unavailable;
        };
        if cancelled() {
            return Health::Unavailable;
        }
        let post = match self.attributed_route(binding) {
            Ok(route) => route,
            Err(health) => return health,
        };
        // Whole-second timestamps cannot order events within a second, so a tie is not proof.
        if post.observed_at <= probe_completed_at.max(pre.observed_at) || pre.route != post.route {
            return Health::Unavailable;
        }
        match outcome {
            ProbeOutcome::Reachable => Health::Healthy,
            ProbeOutcome::Unavailable => Health::Unavailable,
        }
    }
}

fn current_epoch_secs() -> Result<u64, ObservationError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|_| ObservationError::Unavailable)
}

pub(super) fn preview_snapshot(captured_at: u64) -> Result<ParallelSnapshot, ObservationError> {
    let observed_at = captured_at.saturating_sub(1);
    let north = AccountObservation::from_helper_json(
        site_binding(Site::FixtureNorth).account,
        true,
        false,
        observed_at,
        NORTH_STATUS_JSON,
    )?;
    let south = AccountObservation::from_helper_json(
        site_binding(Site::FixtureSouth).account,
        true,
        false,
        observed_at,
        SOUTH_STATUS_JSON,
    )?;
    Ok(ParallelSnapshot {
        captured_at,
        accounts: vec![north, south],
    })
}

struct PreviewSource<'a> {
    clock: &'a Cell<u64>,
}

impl ObservationSource for PreviewSource<'_> {
    fn snapshot(&self) -> Result<ParallelSnapshot, ObservationError> {
        let captured_at = self.clock.get() + PREVIEW_STEP_SECS;
        self.clock.set(captured_at);
        preview_snapshot(captured_at)
    }
}

pub(super) struct PreviewProbe;

impl ServiceProbe for PreviewProbe {
    fn probe(&self, request: &ProbeRequest) -> ProbeOutcome {
        let north = site_binding(Site::FixtureNorth);
        let expected_service = north.predefined_service();
        if request.isolation == ProbeIsolation::AccountNetstackOnly
            && request.account_id == north.account.account_id
            && request.tailnet_id == north.account.tailnet_id
            && request.router_id == north.route.router_id
            && request.subnet == north.route.subnet
            && request.target == north.route.target
            && expected_service == Some(request.service)
            && request.port == request.service.port()
        {
            ProbeOutcome::Reachable
        } else {
            ProbeOutcome::Unavailable
        }
    }
}

pub(super) fn preview(site: Site, check: Check) -> Health {
    let Ok(started_at) = current_epoch_secs() else {
        return Health::Unavailable;
    };
    let clock = Cell::new(started_at);
    let provider = TailscaleProvider::new(
        ProviderMode::from_live_flag(false),
        PreviewSource { clock: &clock },
        PreviewProbe,
    )
    .with_clock(|| Ok(clock.get()));
    let binding = site_binding(site);
    provider.evaluate(&binding, check, &|| false)
}
