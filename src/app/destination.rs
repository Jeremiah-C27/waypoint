use super::*;

const TAILSCALE_DEVICE: &str = if cfg!(windows) {
    "Tailscale"
} else {
    "tailscale0"
};
use crate::network::{
    destination::{self, Issue, Report, Target},
    tailscale::Profile,
};

const FILE: &str = "destinations.json";
type ResultSet = Result<Report, Issue>;

struct Observation {
    target: Target,
    result: ResultSet,
    revision: u64,
    at: Instant,
}

impl Observation {
    fn success(&self) -> bool {
        self.result
            .as_ref()
            .is_ok_and(|r| r.paths.iter().any(|p| p.result.is_ok()))
    }

    fn issue(&self, issue: Issue) -> &'static str {
        if issue == Issue::Interface && self.target.port.is_none() {
            "This destination uses a different adapter from the one you selected."
        } else {
            issue.message()
        }
    }

    fn summary(&self) -> String {
        let mode = if self.target.port.is_some() {
            "TCP check"
        } else {
            "Route check"
        };
        let mut lines = vec![format!("Waypoint · {mode}")];
        match &self.result {
            Err(e) => lines.push(e.message().to_owned()),
            Ok(report) => {
                for p in &report.paths {
                    let family = if p.address.is_ipv4() { "IPv4" } else { "IPv6" };
                    let detail = match p.result {
                        Ok(Some(d)) => {
                            format!("TCP connected in {:.1} ms", d.as_secs_f32() * 1000.)
                        }
                        Ok(None) => "Route found".into(),
                        Err(issue) => self.issue(issue).to_owned(),
                    };
                    lines.push(format!("{family} · {detail}"));
                }
            }
        }
        lines.join("\n")
    }

    fn changes(&self, previous: &Self) -> String {
        let Ok(now) = &self.result else {
            return "The check stopped before a path could be confirmed.".into();
        };
        let Ok(then) = &previous.result else {
            return "The previous check could not confirm a path.".into();
        };
        let mut changes = Vec::new();
        if then.paths.len() != now.paths.len()
            || then
                .paths
                .iter()
                .any(|p| !now.paths.iter().any(|a| a.address == p.address))
        {
            changes.push("resolved addresses");
        }
        for p in &now.paths {
            if let Some(old) = then.paths.iter().find(|a| a.address == p.address) {
                if p.route != old.route {
                    changes.push("route");
                }
                if p.result.map(|_| ()) != old.result.map(|_| ()) {
                    changes.push("connection result");
                }
            }
        }
        changes.sort_unstable();
        changes.dedup();
        if changes.is_empty() {
            "Same addresses, routes and outcomes.".into()
        } else {
            format!("Changed {}.", changes.join(", "))
        }
    }
}

pub(super) struct DestinationPage {
    host: String,
    port: String,
    device: String,
    profile: Option<Profile>,
    pub(super) focus: bool,
    saved: Vec<Target>,
    load_error: Option<String>,
    problem: Option<String>,
    job: Job<Observation>,
    history: VecDeque<Observation>,
}

impl DestinationPage {
    pub(super) fn new(m: &Monitor) -> Self {
        let loaded = config::load_json::<Vec<Target>>(FILE).and_then(|targets| {
            if targets.len() > 32 || targets.iter().any(|t| t.validate().is_err()) {
                return Err(format!(
                    "Check the saved targets in {FILE} before making changes."
                ));
            }
            Ok(targets)
        });
        let (saved, load_error) = match loaded {
            Ok(items) => (items, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        m.set_destinations(saved.clone());
        Self {
            host: String::new(),
            port: "443".into(),
            device: String::new(),
            profile: None,
            focus: false,
            saved,
            load_error,
            problem: None,
            job: Job::default(),
            history: VecDeque::new(),
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.job.busy()
    }

    pub(super) fn for_tunnel(&mut self, name: String) {
        self.for_device(name);
        self.host.clear();
        self.port.clear();
    }

    pub(super) fn for_device(&mut self, name: String) {
        self.device = name;
        self.profile = None;
        self.focus = true;
        self.problem = None;
    }

    pub(super) fn for_profile(&mut self, profile: Profile) {
        self.profile = Some(profile);
        self.device = TAILSCALE_DEVICE.into();
        self.host.clear();
        self.port = "443".into();
        self.focus = true;
        self.problem = None;
    }

    fn select(&mut self, t: Target) {
        self.host = t.host;
        self.port = t.port.map(|p| p.to_string()).unwrap_or_default();
        self.device = t.device.unwrap_or_default();
        self.profile = t.profile;
        self.problem = None;
    }

    fn target(&self) -> Result<Target, &'static str> {
        Target::new(&self.host, &self.port, &self.device, self.profile.clone())
    }

    fn toggle_saved(&mut self, m: &Monitor) -> Result<(), String> {
        let target = self.target()?;
        let mut saved = self.saved.clone();
        if saved.contains(&target) {
            saved.retain(|t| t != &target);
        } else if saved.len() >= 32 {
            return Err("Remove a saved destination to make room for another.".into());
        } else {
            saved.push(target);
        }
        config::save_json(FILE, &saved)?;
        self.saved = saved;
        m.set_destinations(self.saved.clone());
        Ok(())
    }

    pub(super) fn run(&mut self, m: &Arc<Monitor>) {
        self.problem = None;
        let target = match self.target() {
            Ok(t) => t,
            Err(e) => {
                self.problem = Some(e.into());
                return;
            }
        };
        let revision = {
            let s = m.lock();
            if s.changing {
                self.problem = Some("Wait for the current network change to finish.".into());
                return;
            }
            s.revision
        };
        let monitor = m.clone();
        if !self.job.start(move || {
            let result = destination::check(&target, || monitor.current_network(revision));
            Observation {
                target,
                result,
                revision,
                at: Instant::now(),
            }
        }) {
            self.problem = Some("Another destination check is still running.".into());
        }
    }

    fn saved_picker(&mut self, ui: &mut Ui) {
        if self.saved.is_empty() {
            return;
        }
        let mut selection = None;
        egui::ComboBox::from_id_salt("saved-target")
            .width(ui.available_width())
            .selected_text("Load a saved destination…")
            .show_ui(ui, |ui| {
                for target in &self.saved {
                    if ui.selectable_label(false, target.label()).clicked() {
                        selection = Some(target.clone());
                    }
                }
            });
        if let Some(target) = selection {
            self.select(target);
        }
        ui.add_space(5.);
    }

    fn account_picker(&mut self, ui: &mut Ui, v: &View, width: f32) {
        label(
            ui,
            text("Required Tailscale account", 12., Weight::Medium, TEXT_2),
        );
        let old = self.profile.clone();
        let selected = old.as_ref().map_or_else(
            || "Any network".into(),
            |p| format!("{} · {} · {}", p.account, p.tailnet, p.id),
        );
        egui::ComboBox::from_id_salt("required-tailnet")
            .width(width)
            .truncate()
            .selected_text(selected)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.profile, None, "Any network");
                if let Some(t) = v.tailscale.current() {
                    for account in &t.accounts {
                        ui.selectable_value(
                            &mut self.profile,
                            Some(account.profile.clone()),
                            account.label(),
                        );
                    }
                }
            });
        if self.profile != old {
            if self.profile.is_some() && self.device.is_empty() {
                self.device = TAILSCALE_DEVICE.into();
            } else if self.profile.is_none() && self.device == TAILSCALE_DEVICE {
                self.device.clear();
            }
        }
    }

    fn fields(&mut self, ui: &mut Ui, v: &View) -> bool {
        self.saved_picker(ui);
        let mut enter = false;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 110.).max(120.);
            let host = widgets::field(
                ui,
                "Hostname or IP address",
                &mut self.host,
                "server.example.com",
                width,
            );
            if self.focus {
                host.request_focus();
                self.focus = false;
            }
            let port = widgets::field(ui, "TCP port", &mut self.port, "Optional", 96.);
            enter = host.lost_focus() || port.lost_focus();
        });
        ui.horizontal_wrapped(|ui| {
            let width = (ui.available_width() - 185.).clamp(178., 420.);
            ui.vertical(|ui| self.account_picker(ui, v, width));
            enter |= widgets::field(ui, "Required interface", &mut self.device, "Optional", 168.)
                .lost_focus();
        });
        if self.profile.is_some() {
            description(
                ui,
                "Waypoint checks the account before using the system resolver. The interface requirement applies to TCP.",
            );
        }
        enter && ui.input(|i| i.key_pressed(Key::Enter))
    }

    fn save_button(&mut self, ui: &mut Ui, m: &Monitor) {
        if self.load_error.is_some() || self.job.busy() {
            return;
        }
        let saved = self.target().is_ok_and(|t| self.saved.contains(&t));
        let caption = if saved {
            "Remove saved"
        } else {
            "Save destination"
        };
        if Button::new(caption).shortcut("Ctrl S").show(ui).clicked()
            || (ui.is_enabled() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)))
        {
            self.problem = self.toggle_saved(m).err();
        }
    }

    fn tick(&mut self, ctx: &Context, revision: u64) {
        if let Some(mut item) = self.job.poll() {
            if item.revision != revision {
                item.result = Err(Issue::Changed);
            }
            self.history.push_front(item);
            self.history.truncate(20);
        }
        if self.job.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

impl Desktop {
    pub(super) fn tick_destination(&mut self, ctx: &Context, v: &View) {
        let requested = self.m.lock().requested_destination.take();
        let d = &mut self.destination;
        d.tick(ctx, v.revision);
        if let Some(t) = requested
            && d.saved.contains(&t)
        {
            if d.job.busy() {
                self.m
                    .info("Another destination check is running.", Tone::Info);
                return;
            }
            d.select(t);
            d.run(&self.m);
            self.go(Page::Destination);
        }
    }

    pub(super) fn diagnostics_tabs(&mut self, ui: &mut Ui) {
        let mut tab = match self.page {
            Page::Destination => 1,
            Page::InterSite => 2,
            _ => 0,
        };
        if widgets::segmented(
            ui,
            &mut tab,
            &[(0, "Connection"), (1, "Destination"), (2, "Inter-site")],
        ) {
            self.go(match tab {
                1 => Page::Destination,
                2 => Page::InterSite,
                _ => Page::Diagnostics,
            });
        }
        ui.add_space(10.);
    }

    pub(super) fn destination(&mut self, ui: &mut Ui, v: &View) {
        let overlay = self.overlay_open(v);
        let d = &mut self.destination;
        label(ui, text("Check a destination", 20., Weight::Semibold, TEXT));
        description(
            ui,
            "See which route your computer would use. Enter a TCP port to test the service, or clear it to check the route alone.",
        );
        ui.add_space(8.);
        if let Some(e) = &d.load_error {
            banner(ui, WARNING, e);
        }
        let busy = d.job.busy();
        let mut submit = false;
        card(ui, |ui| {
            ui.add_enabled_ui(!busy && !overlay, |ui| {
                submit = d.fields(ui, v);
                ui.add_space(6.);
                ui.horizontal_wrapped(|ui| {
                    submit |= Button::primary("Check destination")
                        .icon(Icon::Pulse)
                        .busy(busy)
                        .enabled(!v.changing)
                        .show(ui)
                        .clicked();
                    d.save_button(ui, &self.m);
                });
                description(
                    ui,
                    "Saved destinations appear in the tray. Results stay in memory for this session.",
                );
            });
        });
        if submit && !busy && !overlay {
            d.run(&self.m);
        }
        if let Some(e) = &d.problem {
            banner(ui, WARNING, e);
        }
        if d.job.busy() {
            description(ui, "Checking the destination…");
            return;
        }
        let Ok(target) = d.target() else { return };
        let mut previous = d.history.iter().filter(|item| item.target == target);
        if let Some(observation) = previous.next() {
            render(ui, observation, previous.find(|p| p.success()), v.revision);
            if observation.revision == v.revision
                && let Ok(report) = &observation.result
            {
                for path in &report.paths {
                    Self::route_context(ui, path.address, &self.tailnets, &self.teleport);
                }
            }
        }
        if !d.history.is_empty()
            && Button::ghost("Clear destination history")
                .size(Size::Small)
                .show(ui)
                .clicked()
        {
            d.history.clear();
        }
    }
}

fn render(ui: &mut Ui, item: &Observation, previous: Option<&Observation>, revision: u64) {
    ui.add_space(10.);
    let stale = item.revision != revision;
    ui.horizontal_wrapped(|ui| {
        label(
            ui,
            text(
                if stale {
                    "Earlier result"
                } else {
                    "Last check"
                },
                14.,
                Weight::Semibold,
                TEXT,
            ),
        );
        label(
            ui,
            text(format_ago(item.at.elapsed()), 12., Weight::Regular, TEXT_3),
        );
    });
    if stale {
        banner(
            ui,
            WARNING,
            "Your connection changed. Check again for a current result.",
        );
    }
    match &item.result {
        Err(e) => banner(ui, WARNING, e.message()),
        Ok(r) => {
            let dns = if item.target.host.parse::<std::net::IpAddr>().is_ok() {
                "IP address supplied. DNS skipped.".into()
            } else {
                format!(
                    "System resolver returned {}{} address{}.",
                    r.paths.len(),
                    if r.capped { "+" } else { "" },
                    if r.paths.len() == 1 { "" } else { "es" }
                )
            };
            description(ui, &dns);
            if r.capped {
                description(ui, "Showing the first six distinct addresses.");
            }
            for path in &r.paths {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        label(ui, mono_text(path.address.to_string(), 14., TEXT));
                        let (status, color) = match path.result {
                            Ok(None) if item.target.device.is_some() => {
                                ("Route matches".into(), SUCCESS)
                            }
                            Ok(None) => ("Route found".into(), ACCENT),
                            Ok(Some(elapsed)) => (
                                format!("TCP connected · {:.1} ms", elapsed.as_secs_f32() * 1000.),
                                SUCCESS,
                            ),
                            Err(Issue::Interface) => ("Different interface".into(), WARNING),
                            Err(Issue::Refused) => ("Refused".into(), WARNING),
                            Err(Issue::TimedOut) => ("Timed out".into(), WARNING),
                            Err(_) => ("Check failed".into(), WARNING),
                        };
                        pill(ui, &status, if stale { TEXT_3 } else { color }, true);
                    });
                    if let Some(route) = &path.route {
                        let hop = route
                            .gateway
                            .map_or_else(|| "Direct".to_owned(), |a| format!("via {a}"));
                        let src = route
                            .src
                            .map_or_else(String::new, |a| format!(" · source {a}"));
                        description(ui, &format!("{} · {hop}{src}", route.device));
                    }
                    if let Err(issue) = path.result {
                        description(ui, item.issue(issue));
                    }
                });
            }
            if item.target.port.is_some() && item.success() {
                description(
                    ui,
                    "TCP connected. The check stops before authentication or application traffic.",
                );
            }
        }
    }
    if let Some(old) = previous {
        ui.collapsing("What changed?", |ui| {
            description(
                ui,
                &format!(
                    "Compared with the last success ({}). {}",
                    format_ago(old.at.elapsed()),
                    item.changes(old)
                ),
            );
            if let Ok(report) = &old.result {
                for p in &report.paths {
                    if let Some(r) = &p.route {
                        description(
                            ui,
                            &format!(
                                "Earlier path to {} · {} · {}",
                                p.address,
                                r.device,
                                r.gateway
                                    .map_or_else(|| "direct".to_owned(), |g| format!("via {g}"))
                            ),
                        );
                    }
                }
            }
        });
    }
    ui.collapsing("Preview summary without identifying details", |ui| {
        let summary = item.summary();
        description(ui, &summary);
        if Button::new("Copy summary")
            .size(Size::Small)
            .icon(Icon::Copy)
            .show(ui)
            .clicked()
        {
            ui.ctx().copy_text(summary);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{Route, destination::Path};
    #[test]
    fn copied_summary_has_no_host_port_ip_or_interface() {
        let mut item = Observation {
            target: Target::new("private.example.org", "443", "eth2", None).unwrap(),
            result: Ok(Report {
                paths: vec![Path {
                    address: "192.0.2.30".parse().unwrap(),
                    route: Some(Route {
                        device: "eth2".into(),
                        gateway: None,
                        src: None,
                    }),
                    result: Ok(Some(Duration::from_millis(10))),
                }],
                capped: false,
            }),
            revision: 1,
            at: Instant::now(),
        };
        let summary = item.summary();
        for identifier in ["private", "443", "eth2", "192.0.2"] {
            assert!(!summary.contains(identifier));
        }
        assert!(summary.contains("10.0 ms"));
        let previous = Observation {
            result: item.result.clone(),
            target: item.target.clone(),
            revision: item.revision,
            at: item.at,
        };
        item.result.as_mut().unwrap().paths[0].result = Err(Issue::Refused);
        assert!(item.changes(&previous).contains("connection result"));
        item.target.port = None;
        item.result.as_mut().unwrap().paths[0].result = Err(Issue::Interface);
        assert!(item.summary().contains("different adapter"));
        assert!(!item.summary().contains("TCP"));
    }
}
