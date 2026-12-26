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

    fn summary(&self, revision: u64) -> String {
        let mode = if self.target.port.is_some() {
            "TCP check"
        } else {
            "Route check"
        };
        let mut lines = vec![format!("Waypoint · {mode}")];
        if self.revision != revision {
            lines.push("Earlier result · Connection changed since this check.".into());
        }
        match &self.result {
            Err(e) => lines.push(e.message().to_owned()),
            Ok(report) => {
                if report.capped {
                    lines.push("Partial result · First six distinct addresses only.".into());
                }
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
        if then.capped != now.capped
            || then.paths.len() != now.paths.len()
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
        if changes.is_empty() && now.capped {
            "Same routes and outcomes for the first six distinct addresses.".into()
        } else if changes.is_empty() {
            "Same addresses, routes and outcomes.".into()
        } else {
            format!("Changed {}.", changes.join(", "))
        }
    }
}

fn same_target(a: &Target, b: &Target) -> bool {
    let same_host = a.host.eq_ignore_ascii_case(&b.host)
        || matches!((a.host.parse::<std::net::IpAddr>(),b.host.parse::<std::net::IpAddr>()),(Ok(x),Ok(y)) if x==y);
    same_host && a.port == b.port && a.profile == b.profile && a.device == b.device
}

fn update_saved(rows: &mut Vec<Target>, target: Target, remove: bool) -> Result<(), String> {
    if rows.len() > 32 || rows.iter().any(|t| t.validate().is_err()) {
        return Err(format!(
            "Check the saved targets in {FILE} before making changes."
        ));
    }
    if remove {
        rows.retain(|row| !same_target(row, &target));
    } else if !rows.iter().any(|row| same_target(row, &target)) {
        if rows.len() >= 32 {
            return Err("Remove a saved destination to make room for another.".into());
        }
        rows.push(target);
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct DestinationPage {
    host: String,
    port: String,
    device: String,
    auto_device: bool,
    profile: Option<Profile>,
    pub(super) focus: bool,
    saved: Vec<Target>,
    load_error: Option<String>,
    problem: Option<String>,
    job: Job<Observation>,
    history: VecDeque<Observation>,
}

impl DestinationPage {
    pub(super) fn load() -> Result<Vec<Target>, String> {
        config::load_json::<Vec<Target>>(FILE).and_then(|targets| {
            if targets.len() > 32 || targets.iter().any(|t| t.validate().is_err()) {
                return Err(format!(
                    "Check the saved targets in {FILE} before making changes."
                ));
            }
            Ok(targets)
        })
    }

    pub(super) fn set_saved(&mut self, m: &Monitor, targets: Result<Vec<Target>, String>) {
        match targets {
            Ok(saved) => {
                self.load_error = None;
                m.set_destinations(saved.clone());
                self.saved = saved;
            }
            Err(e) => self.load_error = Some(e),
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
        self.auto_device = false;
        self.profile = None;
        self.focus = true;
        self.problem = None;
    }

    pub(super) fn for_profile(&mut self, profile: Profile) {
        self.profile = Some(profile);
        self.device = TAILSCALE_DEVICE.into();
        self.auto_device = true;
        self.host.clear();
        self.port.clear();
        self.focus = true;
        self.problem = None;
    }

    fn select(&mut self, t: Target) {
        self.host = t.host;
        self.port = t.port.map(|p| p.to_string()).unwrap_or_default();
        self.device = t.device.unwrap_or_default();
        self.auto_device = false;
        self.profile = t.profile;
        self.problem = None;
    }

    fn target(&self) -> Result<Target, &'static str> {
        Target::new(&self.host, &self.port, &self.device, self.profile.clone())
    }

    fn save_destination(&mut self, m: &Monitor, remove: bool) -> Result<(), String> {
        let target = self.target()?;
        let (mut rows, rev) = config::privacy::load_versioned::<Vec<Target>>(FILE)?;
        update_saved(&mut rows, target, remove)?;
        config::privacy::save_versioned(FILE, &rows, rev)?;
        self.saved = rows;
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
            .icon(crate::widgets::dropdown_icon)
            .width(ui.available_width())
            .truncate()
            .selected_text("Load a saved destination…")
            .show_ui(ui, |ui| {
                for target in &self.saved {
                    if ui
                        .add(egui::Button::new(target.label()).frame(false).truncate())
                        .on_hover_text(target.label())
                        .clicked()
                    {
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
            .icon(crate::widgets::dropdown_icon)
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
            self.apply_account_default();
        }
    }

    fn apply_account_default(&mut self) {
        if self.profile.is_some() && self.device.is_empty() {
            self.device = TAILSCALE_DEVICE.into();
            self.auto_device = true;
        } else if self.profile.is_none() && self.auto_device {
            self.auto_device = false;
            self.device.clear();
        }
    }

    fn fields(&mut self, ui: &mut Ui, v: &View) -> bool {
        self.saved_picker(ui);
        let mut enter = false;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 110.).max(120.);
            let host = widgets::field_with_id(
                ui,
                Id::new("destination-host"),
                "Hostname or IP address",
                &mut self.host,
                "server.example.com",
                width,
            );
            if self.focus {
                host.request_focus();
                self.focus = false;
            }
            let port = widgets::field_with_id(
                ui,
                Id::new("destination-port"),
                "TCP port",
                &mut self.port,
                "Optional",
                96.,
            );
            enter = host.lost_focus() || port.lost_focus();
        });
        ui.horizontal_wrapped(|ui| {
            let width = (ui.available_width() - 185.).clamp(178., 420.);
            ui.vertical(|ui| self.account_picker(ui, v, width));
            let device = widgets::field_with_id(
                ui,
                Id::new("destination-device"),
                "Required interface",
                &mut self.device,
                "Optional",
                168.,
            );
            if device.changed() {
                self.auto_device = false;
            }
            enter |= device.lost_focus();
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
        let saved = self
            .target()
            .is_ok_and(|t| self.saved.iter().any(|row| same_target(row, &t)));
        let caption = if saved {
            "Remove saved"
        } else {
            "Save destination"
        };
        let mut button = Button::new(caption);
        if !saved {
            button = button.shortcut("Ctrl S");
        }
        let clicked = button.show(ui).clicked();
        let shortcut =
            ui.is_enabled() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S));
        if clicked || (shortcut && !saved) {
            self.problem = self.save_destination(m, clicked && saved).err();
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
        description(
            ui,
            "Leave the port blank to check routing only. Add a TCP port to test the service.",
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
                    if self.inventory_startup.is_none() {
                        d.save_button(ui, &self.m);
                    }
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
        let target = d.target().ok();
        let mut previous = d.history.iter().filter(|item| {
            target
                .as_ref()
                .is_some_and(|t| same_target(&item.target, t))
        });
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
        crate::widgets::collapsing(ui, "What changed?", |ui| {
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
    crate::widgets::collapsing(ui, "Preview summary without identifying details", |ui| {
        let summary = item.summary(revision);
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
    fn editing_survives_startup_completion_and_saved_picker_changes() {
        use egui::{
            Event,
            accesskit::{Action, ActionRequest, Role},
        };

        let ctx = Context::default();
        crate::theme::install(&ctx);
        ctx.enable_accesskit();
        let monitor = Monitor::without_workers(ctx.clone());
        let view = View::snapshot(&monitor.lock(), &Page::Destination);
        let mut page = DestinationPage::default();
        let draw = |page: &mut DestinationPage, loading: bool, events| {
            let raw = egui::RawInput {
                events,
                ..Default::default()
            };
            ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if loading {
                        inventory::Startup::default().show(ui);
                    }
                    card(ui, |ui| page.fields(ui, &view));
                });
            })
            .platform_output
            .accesskit_update
            .unwrap()
        };
        for (caption, parts) in [
            ("Hostname or IP address", ["app", ".", "exam", "ple"]),
            ("TCP port", ["8", "4", "4", "3"]),
            ("Required interface", ["e", "t", "h", "0"]),
        ] {
            let tree = draw(&mut page, true, vec![]);
            let label = tree
                .nodes
                .iter()
                .find(|(_, n)| n.role() == Role::Label && n.value() == Some(caption))
                .unwrap()
                .0;
            let target = tree
                .nodes
                .iter()
                .find(|(_, n)| n.role() == Role::TextInput && n.labelled_by().contains(&label))
                .unwrap()
                .0;
            let focus = Event::AccessKitActionRequest(ActionRequest {
                action: Action::Focus,
                target,
                data: None,
            });
            assert_eq!(draw(&mut page, true, vec![focus]).focus, target);
            for (i, part) in parts.into_iter().enumerate() {
                if i == 2 {
                    let saved = Target::new("saved.example", "", "", None).unwrap();
                    page.set_saved(&monitor, Ok(vec![saved]));
                } else if i == 3 {
                    page.set_saved(&monitor, Ok(vec![]));
                }
                let tree = draw(&mut page, i == 0, vec![Event::Text(part.into())]);
                assert_eq!(tree.focus, target, "{caption}, edit {i}");
            }
        }
        assert_eq!(page.host, "app.example");
        assert_eq!(page.port, "8443");
        assert_eq!(page.device, "eth0");
    }

    #[test]
    fn copied_interface_address_runs_a_route_check_unless_a_port_is_selected() {
        let mut page = DestinationPage {
            host: local_ip("192.0.2.50/24").unwrap().into(),
            ..Default::default()
        };
        let target = page.target().unwrap();
        assert_eq!(target.host, "192.0.2.50");
        assert_eq!(target.port, None);
        assert_eq!(local_ip("192.0.2.50"), Some("192.0.2.50"));
        assert_eq!(local_ip("unavailable"), None);
        page.port = "443".into();
        assert_eq!(page.target().unwrap().port, Some(443));
        page.for_profile(Profile {
            id: "test".into(),
            account: "office".into(),
            tailnet: "example".into(),
        });
        assert!(page.port.is_empty());
    }

    #[test]
    fn saves_preserve_unrelated_entries_and_respect_scope() {
        let target = |name: &str, port: &str| Target::new(name, port, "", None).unwrap();
        let mut rows = vec![target("other.example", "80")];
        for name in ["host.example", "HOST.EXAMPLE", "host.example"] {
            update_saved(&mut rows, target(name, "443"), false).unwrap();
        }
        assert_eq!(rows.len(), 2);
        for name in ["2001:db8::1", "2001:0db8:0:0::1"] {
            update_saved(&mut rows, target(name, "443"), false).unwrap();
        }
        assert_eq!(rows.len(), 3);
        update_saved(&mut rows, target("host.example", "80"), false).unwrap();
        update_saved(&mut rows, target("Host.Example", "443"), true).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].host, "other.example");
        assert_eq!(rows[2].port, Some(80));
        assert!(!same_target(
            &target("host.example.", "443"),
            &target("host.example", "443")
        ));
    }

    #[test]
    fn clearing_account_preserves_manually_required_adapter() {
        let profile = Profile {
            id: "one".into(),
            account: "test".into(),
            tailnet: "office".into(),
        };
        for explicit in [true, false] {
            let mut d = DestinationPage::default();
            if explicit {
                d.for_device(TAILSCALE_DEVICE.to_owned());
            }
            d.profile = Some(profile.clone());
            d.apply_account_default();
            assert_eq!(d.device, TAILSCALE_DEVICE);
            d.profile = None;
            d.apply_account_default();
            assert_eq!(d.device, if explicit { TAILSCALE_DEVICE } else { "" });
        }
    }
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
        let summary = item.summary(1);
        for identifier in ["private", "443", "eth2", "192.0.2"] {
            assert!(!summary.contains(identifier));
        }
        assert!(summary.contains("10.0 ms"));
        assert!(!summary.contains("Earlier result"));
        assert!(item.summary(2).contains("Earlier result"));
        let previous = Observation {
            result: item.result.clone(),
            target: item.target.clone(),
            revision: item.revision,
            at: item.at,
        };
        item.result.as_mut().unwrap().capped = true;
        assert!(item.summary(1).contains("Partial result"));
        assert!(item.changes(&previous).contains("resolved addresses"));
        assert!(item.changes(&item).contains("first six"));
        item.result.as_mut().unwrap().capped = false;
        item.result.as_mut().unwrap().paths[0].result = Err(Issue::Refused);
        assert!(item.changes(&previous).contains("connection result"));
        item.target.port = None;
        item.result.as_mut().unwrap().paths[0].result = Err(Issue::Interface);
        assert!(item.summary(1).contains("different adapter"));
        assert!(!item.summary(1).contains("TCP"));
    }
}
