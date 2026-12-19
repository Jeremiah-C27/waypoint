use super::*;
use crate::network::teleport::control::{self, Error, Operation, Snapshot, State};
use crate::system::WiFiman;

// Site identities stay in memory and are tied to the WiFiman process that
// returned them. Polling only reads an already-open window, never the picker.
#[derive(Default)]
pub(super) struct Sites {
    source: Option<WiFiman>,
    snapshot: Option<Snapshot>,
    filter: String,
    action: Option<Operation>,
    job: Job<Result<Snapshot, Error>>,
    error: Option<Error>,
    checked: Option<Instant>,
}

impl Sites {
    pub(super) fn pill(&self) -> Option<(&'static str, Color32)> {
        if self.error.is_some()
            || self
                .checked
                .is_none_or(|t| t.elapsed() > Duration::from_secs(12))
        {
            return None;
        }
        match self.action {
            Some(Operation::Connect(_) | Operation::Disconnect(_)) => Some(("…", TEXT_2)),
            _ => (self.snapshot.as_ref()?.state == State::Connected).then_some(("On", SUCCESS)),
        }
    }

    pub(super) fn poll(&mut self, ctx: &Context, m: &Monitor) {
        if let Some(result) = self.job.poll() {
            let action = self.action.take();
            self.checked = Some(Instant::now());
            match result {
                Ok(view) => {
                    self.snapshot = Some(view);
                    self.error = None;
                    match action {
                        Some(Operation::Connect(_)) => {
                            m.info("WiFiman confirmed the Teleport connection.", Tone::Success)
                        }
                        Some(Operation::Disconnect(_)) => {
                            m.info("WiFiman confirmed disconnection.", Tone::Success)
                        }
                        _ => {}
                    }
                }
                Err(e) => {
                    if action.is_some_and(|op| op.changes_route()) {
                        m.info(e.message(), Tone::Error);
                    }
                    self.error = Some(e);
                    self.snapshot = None;
                }
            }
        }
        if self.job.busy() {
            ctx.request_repaint_after(Duration::from_millis(160));
        }
    }

    pub(super) fn load(&mut self, m: &Arc<Monitor>, client: &WiFiman) {
        self.start(m, client, Operation::List);
    }

    fn start(&mut self, m: &Arc<Monitor>, client: &WiFiman, operation: Operation) {
        if self.job.busy() {
            return;
        }
        let change = if operation.changes_route() {
            let Some(guard) = m.begin_change(true) else {
                return;
            };
            Some(guard)
        } else {
            None
        };
        if operation == Operation::List {
            self.filter.clear();
        }
        if self.source.as_ref() != Some(client) {
            self.snapshot = None;
        }
        self.source = Some(client.clone());
        self.error = None;
        let old = self.snapshot.clone();
        let client = client.clone();
        self.action = Some(operation.clone());
        self.job.start(move || {
            let _guard = change;
            control::run(&client, &operation, old.as_ref())
        });
    }

    pub(super) fn show(&mut self, ui: &mut Ui, m: &Arc<Monitor>, client: &WiFiman, allowed: bool) {
        if self.source.as_ref().is_some_and(|c| c != client) {
            if self.job.busy() {
                description(ui, "Waiting for the previous WiFiman request to finish…");
                return;
            }
            *self = Self::default();
        }
        let mut request = None;
        let busy = self.job.busy();
        let updating = self.action.as_ref().is_some_and(Operation::changes_route);
        let view = self.snapshot.as_ref();
        ui.horizontal_wrapped(|ui| {
            label(
                ui,
                text("Teleport connections", 15., Weight::Semibold, TEXT),
            );
            match self.action {
                Some(Operation::Connect(_)) => {
                    pill(ui, "Connecting…", ACCENT_TEXT, true);
                }
                Some(Operation::Disconnect(_)) => {
                    pill(ui, "Disconnecting…", WARNING, true);
                }
                _ => {
                    if let Some(view) = view {
                        let (caption, color) = match view.state {
                            State::Connected => ("Connected", SUCCESS),
                            State::Disconnected => ("Disconnected", TEXT_2),
                            State::Changing => ("Changing", WARNING),
                        };
                        pill(ui, caption, color, true);
                    }
                }
            }
            if Button::new(if view.is_some() {
                "Reload sites"
            } else {
                "Load sites"
            })
            .icon(Icon::Refresh)
            .size(Size::Small)
            .tooltip("Open WiFiman if needed and read its Teleport picker")
            .busy(matches!(self.action, Some(Operation::List)))
            .enabled(!busy)
            .show(ui)
            .clicked()
            {
                request = Some(Operation::List);
            }
            if let Some(count) = view.and_then(|v| v.sites.as_ref()).map(Vec::len) {
                description(
                    ui,
                    &format!("{count} {}", if count == 1 { "site" } else { "sites" }),
                );
            }
        });
        if let Some(e) = self.error {
            banner(ui, WARNING, e.message());
        } else if let Some(view) = view {
            ui.add_space(5.);
            if view.state == State::Connected {
                if let Some(name) = &view.selected {
                    ui.horizontal_wrapped(|ui| {
                        label(ui, text(name, 15., Weight::Medium, TEXT));
                        if Button::new("Disconnect")
                            .size(Size::Small)
                            .icon(Icon::Power)
                            .enabled(allowed && !busy && view.can_disconnect(name))
                            .show(ui)
                            .clicked()
                        {
                            request = Some(Operation::Disconnect(name.clone()));
                        }
                    });
                    description(
                        ui,
                        "Disconnect before changing sites. WiFiman may hide the other sites while connected.",
                    );
                } else {
                    description(
                        ui,
                        "WiFiman reports a connection but does not show the site name. Manage this connection in WiFiman.",
                    );
                }
            }
            let sites = view.sites.as_deref().unwrap_or_default();
            if sites.is_empty() && view.state == State::Disconnected {
                description(
                    ui,
                    "No sites listed. Sign in or add an invitation in WiFiman, then reload sites.",
                );
            }
            if sites.len() > 5 {
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter sites")
                        .desired_width(ui.available_width().min(340.)),
                );
                ui.add_space(4.);
            } else {
                self.filter.clear();
            }
            let filter = self.filter.trim().to_lowercase();
            let mut any = false;
            let mut counts = HashMap::new();
            for name in sites {
                *counts.entry(name).or_insert(0usize) += 1;
            }
            ScrollArea::vertical()
                .min_scrolled_height(236.)
                .max_height(236.)
                .id_salt("teleport-sites")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (i, name) in sites
                        .iter()
                        .enumerate()
                        .filter(|(_, name)| name.to_lowercase().contains(&filter))
                    {
                        any = true;
                        let selected = view.selected.as_ref() == Some(name);
                        ui.push_id((i, name), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                let unique = counts.get(name) == Some(&1);
                                if view.state == State::Disconnected && unique {
                                    if Button::new("Connect")
                                        .size(Size::Small)
                                        .icon(Icon::Power)
                                        .enabled(allowed && !busy)
                                        .show(ui)
                                        .on_hover_text(format!("Connect to {name}"))
                                        .clicked()
                                    {
                                        request = Some(Operation::Connect(name.clone()));
                                    }
                                } else if !unique {
                                    pill(ui, "Duplicate name", WARNING, false);
                                } else if selected && !updating && view.state == State::Connected {
                                    pill(ui, "Active", SUCCESS, true);
                                }
                                label(ui, text(name, 14., Weight::Medium, TEXT));
                                if selected && unique && view.state == State::Disconnected {
                                    pill(ui, "Selected", TEXT_2, false);
                                }
                            });
                        });
                        ui.add_space(3.);
                    }
                });
            if !any && !sites.is_empty() {
                description(ui, "No sites match this filter.");
            }
            if counts.len() != sites.len() {
                description(ui, Error::Ambiguous.message());
            }
        } else {
            description(
                ui,
                "Load the sites shown in WiFiman to connect here. Keep its Teleport window open while using these controls.",
            );
        }
        if let Some(op) = request {
            self.start(m, client, op);
        } else if self.snapshot.is_some()
            && !busy
            && !ui.input(|input| input.pointer.any_down())
            && self
                .checked
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(6))
        {
            // A scheduled refresh must not disable the button between press and release.
            self.start(m, client, Operation::Status);
        }
    }
}
