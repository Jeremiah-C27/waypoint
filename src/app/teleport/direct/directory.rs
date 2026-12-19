use super::*;
use direct::LanStatus;

fn console_message(status: LanStatus) -> &'static str {
    match status {
        LanStatus::Devices => "Device lookup only. Network selection is unchanged.",
        LanStatus::Read => "The console returned private networks.",
        LanStatus::Empty => "The console returned no enabled private IPv4 LANs.",
        LanStatus::Denied => "UniFi denied the network read. Check Network access for this site.",
        LanStatus::Limited => "UniFi rate limited this request. Retry later.",
        LanStatus::Timeout => {
            "The console did not respond in 14 seconds. Check remote access and retry."
        }
        LanStatus::Unsupported => "This console does not support the remote network request.",
        LanStatus::Unmatched => {
            "No matching console was found in this account. Check the site link and resync."
        }
        LanStatus::Mismatch => "The reply referred to another Network site. Resync sites.",
        LanStatus::Format => "Waypoint could not read the console’s network response.",
        LanStatus::Unavailable => {
            "Could not reach the Network app through this account. Retry the console read."
        }
    }
}

use crate::network::teleport::direct::inventory::KeyKind;

fn confirm_removal(
    ui: &mut Ui,
    id: &str,
    address: (&str, &str, bool),
    saved: bool,
    allowed: bool,
    pending: &mut Option<String>,
) -> Option<Action> {
    if pending.as_deref() != Some(id) {
        return None;
    }
    let (host, reference, server) = address;
    let target = if reference.is_empty() {
        host.to_owned()
    } else {
        network_url(host, reference, server)
    };
    ui.add(
        egui::Label::new(mono_text(target, 11.5, TEXT_2))
            .wrap()
            .selectable(true),
    );
    description(
        ui,
        if saved {
            "Delete this site and its saved link from Waypoint? Resync can restore sites returned by UniFi. A manual link or custom label must be added again."
        } else {
            "Delete this site from Waypoint? UniFi stays unchanged. Resync restores sites returned by your account. Manual links must be added again."
        },
    );
    ui.horizontal_wrapped(|ui| {
        if Button::new("Confirm deletion")
            .enabled(allowed)
            .size(Size::Small)
            .show(ui)
            .clicked()
        {
            return Some(Action::DeleteSite);
        }
        if Button::ghost("Cancel").size(Size::Small).show(ui).clicked() {
            *pending = None;
        }
        None
    })
    .inner
}

pub(super) fn manual_lans(value: &str) -> Option<Vec<String>> {
    let networks: Vec<_> = value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if networks.is_empty() || networks.len() > 128 {
        return None;
    }
    let mut seen = Vec::new();
    for network in &networks {
        let (ip, end) = direct::route_range(network)?.into_inner();
        if seen.iter().any(|&(a, b)| ip <= b && a <= end) {
            return None;
        }
        seen.push((ip, end));
    }
    Some(networks)
}

fn identity(ui: &mut Ui, site: &Console) {
    let path = if site.reference.is_empty() {
        site.host.clone()
    } else {
        format!("{}  /  {}", site.host, site.reference)
    };
    ui.add(
        egui::Label::new(mono_text(path, 11.5, TEXT_2))
            .wrap()
            .selectable(true),
    );
}

fn quantity(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

// A sparse account record is never evidence of a route, a live VPN or a
// confirmed site. Only pass the proposal to the link importer on acceptance.
fn network_url(host: &str, reference: &str, network_server: bool) -> String {
    let segment = if network_server {
        "network-servers"
    } else {
        "consoles"
    };
    format!("https://unifi.ui.com/{segment}/{host}/network/{reference}")
}

fn path_selector(ui: &mut Ui, server: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        description(ui, "UniFi link type");
        widgets::segmented(ui, server, &[(false, "Console"), (true, "Network server")]);
    });
}

fn default_url(s: &Console) -> String {
    network_url(&s.host, "default", s.network_server)
}

fn site_title(s: &Console) -> String {
    if s.name == s.host && s.host.len() > 24 {
        format!("Console {}…{}", &s.host[..8], &s.host[s.host.len() - 8..])
    } else {
        s.name.clone()
    }
}

fn default_link(s: &Console, nickname: &str) -> Option<String> {
    if !(s.can_match && s.source == Source::Unresolved && s.reference.is_empty()) {
        return None;
    }
    let name = nickname.trim();
    if name.contains('|') || name.len() > 128 || name.chars().any(char::is_control) {
        return None;
    }
    let label =
        if name.is_empty() && s.name != s.host && s.name.len() <= 128 && !s.name.contains('|') {
            &s.name
        } else {
            name
        };
    let url = default_url(s);
    Some(if label.is_empty() {
        url
    } else {
        format!("{label} | {url}")
    })
}

fn named_link(s: &Console, nickname: &str) -> Option<String> {
    let name = nickname.trim();
    if s.reference.is_empty()
        || name.is_empty()
        || name.len() > 128
        || name.contains('|')
        || name.chars().any(char::is_control)
    {
        return None;
    }
    Some(format!(
        "{name} | {}",
        network_url(&s.host, &s.reference, s.network_server)
    ))
}

const API_KEYS: &str = "https://unifi.ui.com/settings/api-keys";
const FORGET_HINT: &str =
    "Remove this key and any saved copy from Waypoint. The key in UniFi stays active.";
const COPY_HINT: &str =
    "Copy counts and read status only. Excludes names, addresses, account IDs and credentials.";

impl Direct {
    fn connection_details(&self, site: &Console) -> String {
        let mut summary = format!(
            "Waypoint {} · Direct · {}\nSource {:?} · Online {} · LANs {} · Overlaps {} · Selected {} · Missing list {} · Network lookup {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            site.source,
            site.online,
            site.routes.len(),
            site.conflicts.len(),
            self.routes.len(),
            site.missing_networks,
            site.can_load_lans,
        );
        summary.push_str(&format!(" · Account LAN list {}", site.account_networks));
        if let Some(result) = &self.console_lans {
            if let Some(state) = &result.device_state {
                let devices = self
                    .inventory
                    .switches
                    .iter()
                    .filter(|d| d.site.as_ref() == Some(&site.id));
                let total = devices.clone().count();
                let ips = devices.filter(|d| d.address.is_some()).count();
                summary.push_str(&format!(
                    " · Device read {state} · Private IPs {ips}/{total}"
                ));
            }
            summary.push_str(&format!(
                " · Console LAN read {:?} · Private prefixes {}",
                result.status,
                result.subnets.len()
            ));
        }
        if let (Some((step, seconds)), Some(problem)) = (self.failed_step, self.problem) {
            summary.push_str(&format!("\nStopped after {seconds}s · {step}\n{problem}"));
            if let Some(handshake) = self.handshake {
                summary.push('\n');
                summary.push_str(&handshake.summary());
            }
        }
        summary
    }

    fn scope_rows(&self, ui: &mut Ui, allowed: bool) -> Option<Action> {
        let mut action = None;
        for slot in 0..SLOTS {
            let saved = self.keys.slots.contains(&slot);
            let scope = self.inventory.scopes.iter().find(|s| s.slot == slot);
            if !saved && scope.is_none() {
                continue;
            }
            let kind = match scope.and_then(|s| s.kind) {
                Some(KeyKind::Personal) => "Personal key",
                Some(KeyKind::Organization) => "Organization key",
                None => "Key",
            };
            ui.push_id(("scope", slot), |ui| {
                ui.horizontal_wrapped(|ui| {
                    label(
                        ui,
                        text(format!("{kind} {}", slot + 1), 13., Weight::Medium, TEXT),
                    );
                    pill(
                        ui,
                        if saved { "Saved" } else { "This session" },
                        TEXT_2,
                        false,
                    );
                    if let Some(scope) = scope {
                        let sites = quantity(scope.sites, "site", "sites");
                        let consoles = quantity(scope.consoles, "console", "consoles");
                        let devices = quantity(scope.switches, "switch", "switches");
                        description(
                            ui,
                            &format!(
                                "{sites} on {consoles}  ·  {devices}  ·  {}",
                                scope.network_access()
                            ),
                        );
                        if let Some(issue) = scope.site_issue {
                            pill(ui, &format!("Sites {}", issue.label()), WARNING, false);
                        }
                        if let Some(issue) = scope.device_issue {
                            pill(
                                ui,
                                &format!("Device list {}", issue.label()),
                                WARNING,
                                false,
                            );
                        }
                        if scope.skipped > 0 {
                            pill(ui, &format!("{} skipped", scope.skipped), WARNING, false);
                        }
                        if scope.partial {
                            pill(ui, "Partial Network data", WARNING, false);
                        }
                    } else {
                        pill(ui, "Sync failed", WARNING, false);
                    }
                    if Button::ghost(if saved { "Forget" } else { "Remove" })
                        .size(Size::Small)
                        .enabled(allowed)
                        .tooltip(FORGET_HINT)
                        .show(ui)
                        .clicked()
                    {
                        action = Some(Action::Forget(slot));
                    }
                });
            });
        }
        action
    }

    fn more_sites(&mut self, ui: &mut Ui, allowed: bool) -> Option<Action> {
        let mut action = None;
        ui.add_space(7.);
        ui.horizontal_wrapped(|ui| {
            let mut key = self.use_key;
            if widgets::segmented(
                ui,
                &mut key,
                &[(true, "Site Manager key"), (false, "Network links")],
            ) {
                self.clear_inputs();
                self.use_key = key;
            }
            let (caption, url) = if self.use_key {
                ("Open API Keys", API_KEYS)
            } else {
                ("Open Site Manager", SITE_MANAGER)
            };
            if Button::new(caption)
                .size(Size::Small)
                .icon(Icon::External)
                .show(ui)
                .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        });
        ui.add_space(4.);
        let ready = if self.use_key {
            action = self.scope_rows(ui, allowed);
            description(
                ui,
                if self.inventory.scopes.is_empty() {
                    "Create a read-only Site Manager key covering your sites and devices.\nFor a Fabric, check which consoles your organization grants access to."
                } else {
                    "Add a read-only key for any missing sites or another organization. Waypoint combines matching sites and switches."
                },
            );
            let width = ui.available_width().min(440.);
            widgets::password(
                ui,
                "Site Manager API key",
                &mut self.manager_key,
                "Read-only key",
                width,
            );
            if !self.inventory.subject.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    widgets::toggle(ui, &mut self.keys.remember, "Sync after sign-in");
                    description(
                        ui,
                        "Sync after sign-in · save this key in the system keyring",
                    );
                });
            }
            description(
                ui,
                if self.free_slot().is_none() {
                    "Eight keys are active. Remove one to add another."
                } else if self.keys.remember {
                    "Waypoint will sync automatically when you sign in to this UI Account. Choose Forget to remove this key."
                } else {
                    "New keys stay in memory until sign-out. Waypoint uses them only for reads at api.ui.com."
                },
            );
            self.free_slot().is_some()
                && !self.manager_key.trim().is_empty()
                && self.manager_key.len() <= 4096
        } else {
            description(
                ui,
                "Paste one UniFi Network link per line. Both /consoles/ and /network-servers/ work, including dashboard links. Add a name before | to label a site.",
            );
            if self.sites.iter().any(|s| s.can_match) {
                description(
                    ui,
                    "For standalone gateways, check that each link matches the console and ends in /network/default. Remove any you don’t recognize. For shared servers, paste the exact site link.",
                );
            }
            ui.add(
                egui::TextEdit::multiline(&mut *self.links)
                    .hint_text("Office | https://unifi.ui.com/consoles/…/network/default")
                    .desired_width(ui.available_width())
                    .desired_rows(2)
                    .char_limit(49152),
            );
            if !self.inventory.subject.is_empty() && !self.inventory.link_issue {
                ui.horizontal_wrapped(|ui| {
                    widgets::toggle(ui, &mut self.remember_links, "Remember links");
                    description(ui, "Remember links for this account · save console IDs, site references and labels locally");
                });
            }
            if !self.inventory.links.is_empty() || self.inventory.link_issue {
                ui.horizontal_wrapped(|ui| {
                    description(
                        ui,
                        &format!(
                            "{} saved · Links add targets only. Resync sites to refresh available switches.",
                            self.inventory.saved_links
                        ),
                    );
                    if self.confirm_clear_links {
                        if Button::new("Confirm removal of all links")
                            .enabled(allowed)
                            .size(Size::Small)
                            .show(ui)
                            .clicked()
                        {
                            action = Some(Action::ClearLinks);
                        }
                        if Button::ghost("Keep links")
                            .size(Size::Small)
                            .show(ui)
                            .clicked()
                        {
                            self.confirm_clear_links = false;
                        }
                    } else if Button::ghost("Clear saved and session links")
                        .enabled(allowed)
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                    {
                        self.confirm_clear_links = true;
                        self.delete_site = None;
                    }
                });
            }
            !self.links.trim().is_empty()
        };
        ui.horizontal_wrapped(|ui| {
            if Button::primary(if self.use_key {
                "Sync sites and switches"
            } else {
                "Add sites"
            })
            .enabled(allowed && ready)
            .show(ui)
            .clicked()
            {
                action = Some(Action::Import)
            }
            if Button::ghost("Cancel").show(ui).clicked() {
                self.clear_inputs();
                self.more = false;
            }
        });
        action
    }

    fn remember_defaults(&mut self, ui: &mut Ui) {
        if !self.inventory.subject.is_empty() && !self.inventory.link_issue {
            ui.horizontal_wrapped(|ui| {
                widgets::toggle(ui, &mut self.remember_links, "Remember links");
                description(ui, "Remember links for this account on this computer");
            });
        }
    }

    fn review_default(&mut self, ui: &mut Ui, site: &Console, allowed: bool) -> Option<Action> {
        let mut action = None;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if Button::ghost("All sites")
                    .icon(Icon::Undo)
                    .size(Size::Small)
                    .enabled(allowed)
                    .show(ui)
                    .clicked()
                {
                    self.selected = None;
                    self.clear_inputs();
                }
                label(ui, text(site_title(site), 16., Weight::Semibold, TEXT));
                pill(ui, "Suggested default", ACCENT_TEXT, false);
            });
            description(
                ui,
                "Match the path in Site Manager. Choose Network server for /network-servers/ or Console for /consoles/. For a site other than default, use Add Network links.",
            );
            path_selector(ui, &mut self.network_server);
            let mut proposed = site.clone();
            proposed.network_server = self.network_server;
            let url = default_url(&proposed);
            ui.add(
                egui::Label::new(mono_text(&url, 12., TEXT_2))
                    .wrap()
                    .selectable(true),
            );
            if Button::new("Open in UniFi")
                .size(Size::Small)
                .icon(Icon::External)
                .show(ui)
                .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            widgets::field(
                ui,
                "Site name (optional)",
                &mut self.nickname,
                "Office",
                ui.available_width().min(380.),
            );
            let link = default_link(&proposed, &self.nickname);
            if link.is_none() {
                description(
                    ui,
                    "Use up to 128 bytes for the name and leave out the | character.",
                );
            }
            self.remember_defaults(ui);
            if Button::primary("Use this site")
                .enabled(allowed && link.is_some())
                .show(ui)
                .clicked()
                && let Some(link) = link
            {
                *self.links = link;
                self.use_key = false;
                action = Some(Action::Import);
            }
            description(
                ui,
                "Next, review private networks. This step won’t connect the VPN.",
            );
        });
        action
    }

    pub(super) fn directory(&mut self, ui: &mut Ui, allowed: bool) -> Option<Action> {
        if let Some(site) = self.selected_site().cloned() {
            if site.can_match {
                return self.review_default(ui, &site, allowed);
            }
            return self.review(ui, &site, allowed);
        }
        let mut action = None;
        let mut clicked = None;
        let mut show_sync_options = false;
        let shown = &self.sites;
        let unresolved = shown
            .iter()
            .filter(|s| s.reference.is_empty() && !s.can_match)
            .count();
        let candidates = shown.iter().filter(|s| s.can_match).count();
        let online = shown.iter().filter(|s| s.online).count();
        let mut summary = format!(
            "{} · {online} online",
            quantity(shown.len() - unresolved - candidates, "site", "sites")
        );
        if candidates > 0 {
            summary.push_str(&format!(" · {candidates} suggested"));
        }
        if unresolved > 0 {
            summary.push_str(&format!(" · {unresolved} unresolved"));
        }
        let top = egui::Rect::from_min_size(ui.next_widget_position(), egui::Vec2::ZERO);
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                label(ui, text("Your sites", 16., Weight::Semibold, TEXT));
                pill(ui, &summary, TEXT_2, false);
                if Button::primary("Resync sites")
                    .icon(Icon::Refresh)
                    .size(Size::Small)
                    .enabled(allowed)
                    .tooltip(
                        "Reload your UI Account and restore deleted sites still listed by UniFi.",
                    )
                    .show(ui)
                    .clicked()
                {
                    action = Some(Action::Reload);
                }
                if Button::new(&format!("Devices ({})", self.inventory.switches.len()))
                    .size(Size::Small)
                    .show(ui)
                    .clicked()
                {
                    self.open_switches = Some(None)
                }
                if !self.more
                    && Button::new("Optional API sync")
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                {
                    self.clear_inputs();
                    self.more = true;
                    self.use_key = true;
                    self.problem = None;
                }
                if !self.more
                    && Button::new("Add Network links")
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                {
                    self.clear_inputs();
                    self.more = true;
                    self.use_key = false;
                    self.problem = None;
                }
                if Button::ghost("Sign out")
                    .size(Size::Small)
                    .show(ui)
                    .clicked()
                {
                    action = Some(Action::Logout)
                }
            });
            ui.horizontal_wrapped(|ui| {
                label(ui, text(&self.email, 13., Weight::Regular, TEXT_2));
                let cache = &self.inventory.cache;
                if cache.refreshing {
                    description(ui, "Refreshing inventory…");
                } else if let Some(at) = cache.checked {
                    description(
                        ui,
                        &format!("Checked {}", format_ago(direct::background::Cache::age(at))),
                    );
                }
            });
            egui::CollapsingHeader::new("Sync details and preferences").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    description(ui, &self.inventory.summary());
                    let copied = self.copied_at.is_some_and(|t| t.elapsed().as_secs() < 2);
                    if Button::ghost(if copied {
                        "Counts copied"
                    } else {
                        "Copy counts"
                    })
                    .icon(Icon::Copy)
                    .size(Size::Small)
                    .tooltip(COPY_HINT)
                    .show(ui)
                    .clicked()
                    {
                        ui.ctx().copy_text(self.inventory.diagnostics(&self.sites));
                        self.copied_at = Some(Instant::now());
                        ui.ctx().request_repaint_after(Duration::from_secs(2));
                    }
                });
                description(ui, &self.inventory.directory_status());
                let cache = &mut self.inventory.cache;
                let mut disk = cache.enabled();
                if ui.checkbox(&mut disk, "Keep inventory on this PC")
                    .on_hover_text("Refresh every 5 minutes. Reuse saved inventory for up to 24 hours after sign-in. Turning this off removes the local file for this account.")
                    .changed()
                {
                    cache.persist(disk);
                }
                #[cfg(windows)]
                ui.checkbox(&mut self.auto_network_page, "Open and read Networks on Review when subnets are missing")
                    .on_hover_text("For this sign-in, open the selected site’s Networks tab and read visible private subnets in Chrome, Edge or Brave. You still choose the routes.");
                if let Some(detail) = self.inventory.account_detail() {
                    description(ui, &detail);
                }
            });
            let cache = &self.inventory.cache;
            if cache.storage_error {
                description(
                    ui,
                    "Could not read, update or remove the inventory file. Check local file permissions.",
                );
            }
            if let Some(error) = cache.problem {
                description(ui, error);
            }

            if let Some(message) = self.inventory.notice() {
                description(ui, message);
            }
            if self.inventory.link_issue {
                banner(
                    ui,
                    WARNING,
                    "Saved Network links could not be read. Use Add Network links to clear them or check the Waypoint settings folder.",
                );
            }
            if !self.more && candidates > 0 {
                description(
                    ui,
                    "UniFi listed consoles without site paths. For separate gateways that each use /network/default, you can add them together.",
                );
                if candidates >= 2 && self.filter.is_empty() {
                    let batch = candidates.min(128);
                    if self.confirm_defaults {
                        description(
                            ui,
                            "Use this only if all suggestions use /consoles/ and /network/default. Review Network servers individually first. Adding links won’t start a VPN or change UniFi.",
                        );
                        self.remember_defaults(ui);
                        ui.horizontal_wrapped(|ui| {
                            if Button::primary(&format!("Add {batch} sites"))
                                .size(Size::Small)
                                .enabled(allowed)
                                .show(ui)
                                .clicked()
                            {
                                *self.links = self
                                    .sites
                                    .iter()
                                    .filter_map(|s| default_link(s, ""))
                                    .take(batch)
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                self.use_key = false;
                                action = Some(Action::Import);
                            }
                            if Button::ghost("Cancel").size(Size::Small).show(ui).clicked() {
                                self.clear_inputs();
                            }
                        });
                    } else if Button::primary(&format!("Set up {batch} standalone gateways"))
                        .enabled(allowed)
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                    {
                        self.clear_inputs();
                        self.confirm_defaults = true;
                    }
                }
            }
            if self.more {
                action = action.or_else(|| self.more_sites(ui, allowed));
                widgets::divider(ui);
            } else if self.inventory.offer_sync(&self.sites)
                && self.inventory.remote_issue.is_some()
            {
                description(
                    ui,
                    "UniFi didn’t return the remote console list. Resync sites retries with this login. Copy counts includes the read status.",
                );
            }
            let visible: std::collections::HashSet<_> = if self.inventory.links.is_empty() {
                Default::default()
            } else {
                self.sites.iter().map(|s| s.id.as_str()).collect()
            };
            // A blocked console can still have a local bookmark to remove.
            for link in self
                .inventory
                .links
                .iter()
                .filter(|l| !visible.contains(l.id.as_str()))
            {
                ui.push_id(("hidden-link", &link.id), |ui| {
                    widgets::divider(ui);
                    description(ui, "Network link unavailable in this directory");
                    ui.horizontal_wrapped(|ui| {
                        if Button::ghost("Delete")
                            .size(Size::Small)
                            .enabled(allowed)
                            .show(ui)
                            .clicked()
                        {
                            self.delete_site = Some(link.id.clone());
                            self.confirm_clear_links = false;
                        }
                        description(ui, &format!("{} / {}", link.host, link.reference));
                    });
                    action = action.or_else(|| {
                        confirm_removal(
                            ui,
                            &link.id,
                            (&link.host, &link.reference, link.network_server),
                            link.saved,
                            allowed,
                            &mut self.delete_site,
                        )
                    });
                });
            }
            if self.sites.is_empty() {
                description(
                    ui,
                    "No sites in Waypoint. Resync sites will reload your UniFi account.",
                );
                return;
            }
            ui.add_space(5.);
            if (self.sites.len() > 4 || !self.filter.is_empty())
                && ui
                    .add(
                        egui::TextEdit::singleline(&mut self.filter)
                            .hint_text("Filter by site or network")
                            .desired_width(ui.available_width().min(340.)),
                    )
                    .changed()
            {
                self.site_page = 0;
            }
            let query = self.filter.trim().to_lowercase();
            let sites: Vec<_> = if query.is_empty() {
                let page = widgets::pagination(ui, &mut self.site_page, self.sites.len(), 25);
                self.sites[page].iter().collect()
            } else {
                let matches: Vec<_> = self
                    .sites
                    .iter()
                    .filter(|s| {
                        s.name.to_lowercase().contains(&query)
                            || s.reference.to_lowercase().contains(&query)
                            || s.host.to_lowercase().contains(&query)
                            || s.routes.iter().any(|cidr| cidr.contains(&query))
                    })
                    .collect();
                let page = widgets::pagination(ui, &mut self.site_page, matches.len(), 25);
                matches
                    .into_iter()
                    .skip(page.start)
                    .take(page.len())
                    .collect()
            };
            if sites.is_empty() {
                description(ui, "No sites match this filter.");
                return;
            }
            let mut switch_counts = HashMap::new();
            for device in &self.inventory.switches {
                if let Some(id) = &device.site {
                    *switch_counts.entry(id.as_str()).or_insert(0usize) += 1;
                }
            }
            let links: HashMap<_, _> = self
                .inventory
                .links
                .iter()
                .map(|l| (l.id.as_str(), l))
                .collect();
            let mut names = HashMap::new();
            for s in &self.sites {
                *names.entry(&s.name).or_insert(0usize) += 1;
            }
            let name_width = (ui.available_width() * 0.28).clamp(130., 310.);
            for s in sites {
                widgets::divider(ui);
                ui.push_id(&s.id, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        widgets::name_cell(ui, &site_title(s), name_width);
                        if s.source == Source::Unresolved && !s.can_match {
                            if Button::new("Add site link")
                                .size(Size::Small)
                                .tooltip(
                                    "Add the exact Network link for this site.",
                                )
                                .enabled(allowed)
                                .show(ui)
                                .clicked()
                            {
                                show_sync_options = true;
                            }
                        } else if Button::new("Review")
                            .size(Size::Small)
                            .enabled((s.reviewable() || s.can_match) && allowed)
                            .show(ui)
                            .clicked()
                        {
                            clicked = Some(s.id.clone())
                        }
                        if s.can_match {
                            pill(ui, "Suggested default", ACCENT_TEXT, false);
                            if Button::ghost("Open in UniFi").size(Size::Small).show(ui).clicked() {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(default_url(s)));
                            }
                        } else if s.source == Source::Unresolved {
                            pill(ui, "Missing site reference", WARNING, false);
                        } else if s.imported() {
                            pill(
                                ui,
                                if s.source == Source::Manager {
                                    "Site Manager"
                                } else if s.source == Source::Account {
                                    "Account console"
                                } else {
                                    "Network link"
                                },
                                ACCENT_TEXT,
                                false,
                            );
                        } else if s.online {
                            pill(ui, "Online", SUCCESS, true);
                        } else {
                            pill(ui, "Offline", TEXT_3, false);
                        }
                        let available = s.routes.len().saturating_sub(s.conflicts.len());
                        if s.online && s.routes.is_empty() {
                            if s.can_load_lans {
                                if Button::new("Load LANs")
                                    .size(Size::Small)
                                    .enabled(allowed)
                                    .show(ui)
                                    .clicked()
                                {
                                    clicked = Some(s.id.clone());
                                    action = Some(Action::Networks);
                                }
                            } else if s.missing_networks {
                                description(ui, "No LANs reported");
                            } else {
                                description(ui, "No eligible LANs");
                            }
                        } else if s.account_networks && s.routes.is_empty() {
                            description(ui, "No eligible LANs");
                        } else if s.online || (s.imported() && !s.routes.is_empty()) {
                            description(
                                ui,
                                &format!(
                                    "{available} {}",
                                    if available == 1 {
                                        "network"
                                    } else {
                                        "networks"
                                    }
                                ),
                            );
                        }
                        if let Some(n) = switch_counts.get(s.id.as_str())
                            && Button::ghost(&format!(
                                "{n} {}",
                                if *n == 1 { "device" } else { "devices" }
                            ))
                            .size(Size::Small)
                            .show(ui)
                            .clicked()
                        {
                            self.open_switches = Some(Some(s.id.clone()));
                        }
                        if !s.conflicts.is_empty() {
                            pill(ui, "Overlap", WARNING, false);
                        }
                        if !s.reference.is_empty() && !self.more && !self.confirm_defaults {
                            if (s.imported() || links.contains_key(s.id.as_str())) && Button::ghost("Open in UniFi").size(Size::Small).show(ui).clicked() {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(network_url(&s.host,&s.reference,s.network_server)));
                            }
                            if Button::ghost("Edit site").size(Size::Small).enabled(allowed).show(ui).clicked() {
                                self.rename_site = Some(s.id.clone());
                                self.network_server = s.network_server;
                                self.delete_site = None;
                                self.nickname = if s.name == s.host {String::new()} else {s.name.clone()};
                                self.remember_links = links.get(s.id.as_str()).is_some_and(|l| l.saved);
                            }
                        }
                        if Button::ghost("Delete").size(Size::Small)
                            .enabled(allowed)
                            .tooltip("Delete from Waypoint only. Resync restores sites returned by your account.")
                            .show(ui).clicked()
                        {
                            self.delete_site = Some(s.id.clone());
                            self.rename_site = None;
                            self.confirm_clear_links = false;
                        }
                    });
                    site_inventory(ui,&self.inventory.cache,&s.id,false);
                    if names[&s.name] > 1 || (s.source == Source::Unresolved && s.name != s.host) {
                        identity(ui, s);
                    }
                    if self.rename_site.as_deref() == Some(&s.id) {
                        widgets::field(ui, "Name in Waypoint", &mut self.nickname, "Office", ui.available_width().min(380.));
                        path_selector(ui,&mut self.network_server);
                        let mut edited=s.clone();
                        edited.network_server=self.network_server;
                        let url=network_url(&s.host,&s.reference,self.network_server);
                        ui.add(egui::Label::new(mono_text(&url, 11.5, TEXT_2)).wrap().selectable(true));
                        let link = if self.nickname.trim().is_empty() && s.name == s.host {
                            Some(url.clone())
                        } else {
                            named_link(&edited, &self.nickname)
                        };
                        if link.is_none() {
                            description(ui, "Enter a name up to 128 bytes without the | character.");
                        }
                        if !self.inventory.subject.is_empty() && !self.inventory.link_issue {
                            ui.horizontal_wrapped(|ui| {
                                widgets::toggle(ui, &mut self.remember_links, "Save name and link");
                                description(ui, "Save this name and link for this account on this computer");
                            });
                        }
                        ui.horizontal_wrapped(|ui| {
                            if Button::primary("Apply changes")
                                .size(Size::Small)
                                .enabled(allowed && link.is_some())
                                .show(ui).clicked()
                                && let Some(link) = link
                            {
                                *self.links = link;
                                self.use_key = false;
                                action = Some(Action::Import);
                            }
                            if Button::new("Open in UniFi").size(Size::Small).show(ui).clicked() {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                            }
                            if Button::ghost("Cancel").size(Size::Small).show(ui).clicked() {
                                self.rename_site = None;
                                self.nickname.clear();
                                self.remember_links = false;
                            }
                        });
                    }
                    action=action.or_else(||confirm_removal(ui,&s.id,(&s.host,&s.reference,s.network_server),links.get(s.id.as_str()).is_some_and(|l|l.saved),allowed,&mut self.delete_site));
                });
            }
        });
        if show_sync_options {
            if !self.more {
                self.clear_inputs();
                self.use_key = false;
                self.more = true;
            }
            ui.scroll_to_rect(top, Some(egui::Align::Min));
        } else if let Some(id) = clicked {
            self.select(&id);
            if self
                .selected_site()
                .is_some_and(|s| s.can_load_lans && s.routes.is_empty() && s.reviewable())
            {
                action = Some(Action::Networks);
            }
        }
        description(
            ui,
            "Online reflects VPN directory status. Each gateway approves its own connection.",
        );
        action
    }

    fn review(&mut self, ui: &mut Ui, site: &Console, allowed: bool) -> Option<Action> {
        let mut action = None;
        let mut back = false;
        let (mut choices, mut remembered) = self.inventory.cache.suggestions(site);
        let report = self
            .console_lans
            .as_ref()
            .filter(|r| r.matches(&self.inventory.subject, site));
        if allowed
            && site.needs_console_lans()
            && report.is_none()
            && (choices.is_empty() || remembered)
            && self.private_lans.is_empty()
            && !self.lan_import.open()
            && self.problem.is_none()
        {
            return Some(Action::ConsoleLans);
        }
        if allowed
            && report.is_none()
            && site.can_read_devices()
            && self.problem.is_none()
            && !self.lan_import.open()
            && self.private_lans.is_empty()
        {
            let mut devices = self
                .inventory
                .switches
                .iter()
                .filter(|d| d.site.as_ref() == Some(&site.id))
                .peekable();
            if devices.peek().is_none() || devices.any(|d| d.address.is_none()) {
                return Some(Action::ConsoleDevices);
            }
        }
        let live = report.is_some_and(|r| r.status == LanStatus::Read);
        if let Some(result) = report
            && matches!(
                result.status,
                LanStatus::Read
                    | LanStatus::Denied
                    | LanStatus::Mismatch
                    | LanStatus::Empty
                    | LanStatus::Unmatched
            )
        {
            choices = result.subnets.clone();
            remembered = false;
        }
        let device_status = report
            .and_then(|r| r.device_state.as_deref())
            .map(|s| match s {
                "read" => "Device inventory checked",
                "denied" => "UniFi denied device access",
                "limited" => "UniFi rate limited the device read",
                "timeout" => "Device read timed out",
                "unmatched" => "No matching console for this site",
                _ => "Device inventory unavailable",
            });
        let report = report.map(|r| r.status);
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                back = Button::ghost("All sites")
                    .icon(Icon::Undo)
                    .size(Size::Small)
                    .show(ui)
                    .clicked();
                label(ui, text(site_title(site), 16., Weight::Semibold, TEXT));
                pill(ui, "Split tunnel", ACCENT_TEXT, false);
            });
            if site.imported()
                || site.can_load_lans
                || self.sites.iter().filter(|s| s.name == site.name).count() > 1
            {
                identity(ui, site);
            }
            if !live {
                site_inventory(ui, &self.inventory.cache, &site.id, true);
            }
            if let Some(result) = report {
                ui.horizontal_wrapped(|ui| {
                    if live {
                        pill(
                            ui,
                            &format!("Private networks from console · {}", choices.len()),
                            SUCCESS,
                            false,
                        );
                    } else {
                        description(ui, console_message(result));
                    }
                    if !self.lan_import.open()
                        && Button::new("Refresh from console")
                            .size(Size::Small)
                            .enabled(allowed && self.private_lans.trim().is_empty())
                            .tooltip("Clear your current selection before refreshing networks.")
                            .show(ui)
                            .clicked()
                    {
                        action = Some(if result == LanStatus::Devices {
                            Action::ConsoleDevices
                        } else {
                            Action::ConsoleLans
                        });
                    }
                });
                if let Some(status) = device_status {
                    let devices = self
                        .inventory
                        .switches
                        .iter()
                        .filter(|d| d.site.as_ref() == Some(&site.id));
                    let count = devices.clone().count();
                    let addressed = devices.filter(|d| d.address.is_some()).count();
                    ui.horizontal_wrapped(|ui| {
                        description(ui, status);
                        if count > 0
                            && Button::new(&format!("View devices ({count})"))
                                .size(Size::Small)
                                .show(ui)
                                .clicked()
                        {
                            self.open_switches = Some(Some(site.id.clone()));
                        }
                        if count > 0 {
                            description(ui, &format!("{addressed} of {count} with private IPs"));
                        }
                    });
                }
                if live && !site.manual() {
                    description(
                        ui,
                        "For reference only. This gateway has not advertised Teleport routes.",
                    );
                    for subnet in &choices {
                        description(ui, subnet);
                    }
                }
            }
            description(
                ui,
                "Choose the private IPv4 networks to reach through this gateway. Waypoint leaves your internet route and DNS unchanged.",
            );
            if site.can_load_lans
                && Button::new(if site.routes.is_empty() {
                    "Load LANs"
                } else {
                    "Refresh LANs"
                })
                .size(Size::Small)
                .icon(Icon::Refresh)
                .enabled(allowed)
                .show(ui)
                .clicked()
            {
                action = Some(Action::Networks)
            }
            if site.manual() {
                let has_choices = !choices.is_empty();
                if has_choices && !self.lan_import.open() {
                    description(
                        ui,
                        if live {
                            "Select private LANs to request through Teleport."
                        } else if remembered {
                            "Previously confirmed on this site. Check the subnets you want to use."
                        } else {
                            "Private subnets from this site's inventory. Select only networks you recognize."
                        },
                    );
                    let mut current = manual_lans(&self.private_lans).unwrap_or_default();
                    let editable = self.private_lans.trim().is_empty() || !current.is_empty();
                    egui::ScrollArea::vertical()
                        .id_salt(("lan choices", &site.id))
                        .max_height(176.)
                        .show(ui, |ui| {
                            for route in choices {
                                let mut checked = current.contains(&route);
                                let overlaps = !checked
                                    && current
                                        .iter()
                                        .any(|r| manual_lans(&format!("{r},{route}")).is_none());
                                if ui
                                    .add_enabled(
                                        allowed
                                            && editable
                                            && !overlaps
                                            && (checked || current.len() < 128),
                                        egui::Checkbox::new(&mut checked, &route),
                                    )
                                    .changed()
                                {
                                    if checked {
                                        current.push(route);
                                    } else {
                                        current.retain(|r| r != &route);
                                    }
                                    self.private_lans = current.join(", ");
                                }
                            }
                        });
                    if remembered
                        && Button::ghost("Forget imported networks")
                            .size(Size::Small)
                            .show(ui)
                            .clicked()
                    {
                        self.inventory.cache.remember_import(site, vec![]);
                        self.private_lans.clear();
                        self.routes.clear();
                        #[cfg(windows)]
                        {
                            self.page_attempted = true;
                        }
                    }
                }
                if site.can_load_lans && !has_choices {
                    description(
                        ui,
                        "Use Load LANs to read this gateway’s networks or enter them yourself.",
                    );
                } else if !has_choices && report.is_none() {
                    description(
                        ui,
                        if cfg!(windows) {
                            "No LANs were supplied for this site. Open and read Networks checks the visible Chrome, Edge or Brave tab for this site. You can also paste rows or enter networks below."
                        } else {
                            "No LANs were supplied for this site. Open Networks, copy the rows you need and choose Paste rows, or enter networks below."
                        },
                    );
                }
                let target = format!(
                    "{}/settings/networks",
                    network_url(&site.host, &site.reference, site.network_server)
                );
                #[cfg(windows)]
                if allowed
                    && self.auto_network_page
                    && report.is_none_or(|r| {
                        matches!(
                            r,
                            LanStatus::Unavailable
                                | LanStatus::Unsupported
                                | LanStatus::Format
                                | LanStatus::Timeout
                        )
                    })
                    && !self.page_attempted
                    && !self.inventory.cache.refreshing
                    && !self.lan_import.open()
                    && self.private_lans.is_empty()
                    && !has_choices
                    && !site.can_load_lans
                    && self.problem.is_none()
                    && self.inventory.cache.get(&site.id).is_some_and(|row| {
                        matches!(
                            row.state,
                            Some((
                                direct::background::Read::Absent
                                    | direct::background::Read::NoGrant,
                                _
                            ))
                        )
                    })
                {
                    self.page_attempted = true;
                    self.lan_import.launch(ui, target.clone());
                }
                let applied = !live
                    && ui
                        .add_enabled_ui(allowed, |ui| {
                            self.lan_import.show(ui, target, &mut self.private_lans)
                        })
                        .inner;
                #[cfg(windows)]
                if self.lan_import.open() {
                    self.page_attempted = true;
                }
                if applied && let Some(rows) = manual_lans(&self.private_lans) {
                    self.inventory.cache.remember_import(site, rows);
                }
                if applied || remembered || self.lan_import.open() {
                    let mut disk = self.inventory.cache.enabled();
                    if ui
                        .checkbox(&mut disk, "Keep inventory on this PC")
                        .changed()
                    {
                        self.inventory.cache.persist(disk);
                    }
                    description(
                        ui,
                        "Selected imports stay available for this sign-in. Enable local storage to reuse them for up to 24 hours.",
                    );
                    if self.inventory.cache.storage_error {
                        banner(ui, WARNING, "Could not update the local inventory file.");
                    }
                }
                if self.lan_import.open() {
                    self.routes.clear();
                    return;
                }
                let width = ui.available_width().min(500.);
                widgets::field(
                    ui,
                    "Private IPv4 networks",
                    &mut self.private_lans,
                    "Example: 10.20.0.0/24",
                    width,
                );
                self.routes = manual_lans(&self.private_lans).unwrap_or_default();
                if !self.private_lans.trim().is_empty() && self.routes.is_empty() {
                    description(
                        ui,
                        "Enter separate, non-overlapping private networks with their prefix lengths.",
                    );
                } else {
                    description(
                        ui,
                        "Only enter networks you know belong to this site. Waypoint checks for overlaps with this PC before connecting.",
                    );
                }
            } else if site.account_networks && !site.routes.is_empty() {
                description(
                    ui,
                    "These networks came from your UI Account. The gateway still needs to approve Teleport.",
                );
            } else if site.routes.is_empty() && site.missing_networks {
                if site.can_load_lans {
                    description(
                        ui,
                        "The VPN directory listed no LANs. Load LANs reads this gateway’s networks from UniFi Network.",
                    );
                } else {
                    description(
                        ui,
                        "The VPN directory supplied no Teleport routes. Check Teleport access in UniFi and resync sites.",
                    );
                    if Button::new("Resync sites")
                        .size(Size::Small)
                        .enabled(allowed)
                        .show(ui)
                        .clicked()
                    {
                        action = Some(Action::Reload);
                    }
                }
            } else if site.routes.is_empty() {
                banner(
                    ui,
                    WARNING,
                    "None of the networks reported by this gateway are eligible private IPv4 LANs. Check routing permissions in UniFi Network.",
                );
            }
            ui.add_space(6.);
            for route in &site.routes {
                let mut checked = self.routes.contains(route);
                let conflict = site.conflicts.contains(route);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !conflict && (checked || self.routes.len() < 128),
                            egui::Checkbox::new(&mut checked, route),
                        )
                        .changed()
                    {
                        if checked {
                            self.routes.push(route.clone())
                        } else {
                            self.routes.retain(|r| r != route)
                        }
                    }
                    if conflict {
                        pill(ui, "Overlaps this PC", WARNING, false);
                    }
                });
            }
            ui.add_space(6.);
            if self.routes.is_empty() && !site.routes.is_empty() {
                description(
                    ui,
                    if site.conflicts.len() == site.routes.len() {
                        "Every LAN overlaps a route on this PC. Direct cannot add these routes."
                    } else {
                        "Select at least one available LAN to connect."
                    },
                );
            } else if !self.routes.is_empty() && cfg!(windows) {
                description(
                    ui,
                    "Windows will ask for administrator approval to create a temporary Wintun adapter and add the selected routes.",
                );
            } else if !self.routes.is_empty() {
                description(
                    ui,
                    "Linux may ask for administrator approval to create a temporary TUN adapter and add the selected routes.",
                );
            }
            ui.add_space(5.);
            ui.horizontal_wrapped(|ui| {
                if (site.manual() || !site.routes.is_empty())
                    && Button::primary("Connect")
                        .icon(Icon::Power)
                        .enabled(allowed && !self.routes.is_empty() && site.reviewable())
                        .show(ui)
                        .clicked()
                {
                    action = Some(Action::Connect)
                }
                if (self.routes.is_empty() || self.problem.is_some())
                    && Button::new("Load WiFiman sites")
                        .enabled(allowed)
                        .tooltip("Open WiFiman’s site list and choose the site there. No connection starts automatically.")
                        .show(ui)
                        .clicked()
                {
                    self.open_wifiman = true;
                }
                if self.routes.is_empty() || self.problem.is_some() {
                    let copied = self.details_copied.is_some_and(|at| at.elapsed().as_secs()<2);
                    if Button::ghost(if copied { "Details copied" } else { "Copy connection details" })
                        .icon(Icon::Copy)
                        .tooltip("Copy the connection step, error and route counts without names, addresses or credentials.")
                        .show(ui)
                        .clicked()
                    {
                        ui.ctx().copy_text(self.connection_details(site));
                        self.details_copied=Some(Instant::now());
                        ui.ctx().request_repaint_after(Duration::from_secs(2));
                    }
                }
            });
        });
        if back {
            self.console_lans = None;
            self.selected = None;
            self.routes.clear();
            self.private_lans.clear();
            self.lan_import = Default::default();
            self.problem = None;
        }
        action
    }
}

pub(in crate::app) fn site_inventory(
    ui: &mut Ui,
    cache: &direct::background::Cache,
    id: &str,
    expanded: bool,
) {
    use direct::background::{Cache, Read};
    let Some(row) = cache.get(id) else { return };
    let age = |timestamp| format_ago(Cache::age(timestamp));
    let detail = |state: Option<Read>, count: usize, at: u64| {
        let mut info = match state {
            Some(Read::Complete) => count.to_string(),
            Some(s) if count > 0 => format!("{count} · {}", s.label()),
            Some(s) => s.label().to_owned(),
            None => count.to_string(),
        };
        if count > 0 && (state.is_none_or(Read::transient) || Some(at) != cache.checked) {
            info.push_str(&format!(" · cached {}", age(at)));
        }
        info
    };
    let title = if let Some((n, d)) = row.state
        && n == d
        && n != Read::Complete
        && row.networks.is_empty()
        && row.devices.is_empty()
    {
        format!("Networks and devices {}", n.label())
    } else {
        format!(
            "Networks {}   ·   Devices {}",
            detail(row.state.map(|s| s.0), row.networks.len(), row.networks_at),
            detail(row.state.map(|s| s.1), row.devices.len(), row.devices_at)
        )
    };
    let show = |ui: &mut Ui| {
        if let Some(at) = cache.checked {
            description(ui, &format!("Last inventory check {}", age(at)));
        }
        for net in &row.networks {
            ui.horizontal_wrapped(|ui| {
                if !net.name.is_empty() {
                    label(ui, text(&net.name, 13., Weight::Medium, TEXT));
                }
                if let Some(vlan) = net.vlan {
                    pill(ui, &format!("VLAN {vlan}"), ACCENT_TEXT, false);
                }
                if let Some(cidr) = &net.subnet {
                    ui.add(egui::Label::new(mono_text(cidr, 12., TEXT_2)).selectable(true));
                }
            });
        }
        for device in &row.devices {
            description(ui, device);
        }
        if !row.networks.is_empty() {
            description(
                ui,
                "Inventory only. Teleport routes require a separate review.",
            );
        }
    };
    if row.devices.is_empty() && row.networks.is_empty() {
        description(ui, &title);
    } else {
        egui::CollapsingHeader::new(title)
            .id_salt(("inventory", id, expanded))
            .default_open(expanded)
            .show(ui, show);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_bounds_layout_work_and_searches_beyond_the_current_page() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut form = Direct::default();
        let mut site: Console = serde_json::from_str(r#"{"id":"a","host":"a","reference":"default","source":"account","name":"Branch","online":false,"routes":[]}"#).unwrap();
        for i in 0..1000 {
            site.id = format!("console-{i}");
            site.name = format!("Branch {i} {}", "long name ".repeat(12));
            form.sites.push(site.clone());
        }
        for (filter, expected_page) in [("", 39), ("branch 999", 0)] {
            form.site_page = usize::MAX;
            form.filter = filter.into();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(680., 900.),
                )),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let width = ui.available_width();
                    assert!(form.directory(ui, true).is_none());
                    assert_eq!(form.site_page, expected_page);
                    assert!(ui.min_rect().width() <= width + 1.);
                    assert!(ui.min_rect().height() < 5000.);
                });
            });
        }
    }

    #[test]
    fn default_proposals_require_account_eligibility_and_exact_host() {
        let mut s: Console = serde_json::from_str(r#"{"id":"hashed-id","host":"console:77","reference":"","source":"unresolved","name":"console:77","online":false,"can_match":true,"routes":[]}"#).unwrap();
        assert_eq!(
            default_link(&s, "").unwrap(),
            "https://unifi.ui.com/consoles/console:77/network/default"
        );
        assert_eq!(
            default_link(&s, " Office ").unwrap(),
            "Office | https://unifi.ui.com/consoles/console:77/network/default"
        );
        assert!(default_link(&s, "Bad | Office").is_none());
        s.network_server = true;
        assert_eq!(
            default_link(&s, "").unwrap(),
            "https://unifi.ui.com/network-servers/console:77/network/default"
        );
        s.network_server = false;
        assert!(named_link(&s, "Office").is_none());
        assert!(default_link(&s, "Bad\nOffice").is_none());
        assert!(default_link(&s, &"a".repeat(129)).is_none());
        assert!(!s.reviewable() && s.routes.is_empty());
        s.can_match = false;
        assert!(default_link(&s, "").is_none());
        s.can_match = true;
        s.reference = "branch".into();
        assert!(default_link(&s, "").is_none());
        assert_eq!(
            named_link(&s, " Office ").unwrap(),
            "Office | https://unifi.ui.com/consoles/console:77/network/branch"
        );
        assert!(named_link(&s, "Wrong | name").is_none());
        s.network_server = true;
        assert_eq!(
            named_link(&s, "Office").unwrap(),
            "Office | https://unifi.ui.com/network-servers/console:77/network/branch"
        );
        assert!(named_link(&s, " ").is_none());
    }
    #[test]
    fn site_review_resets_url_type_and_respects_network_exclusions() {
        let mut s: Console = serde_json::from_str(r#"{"id":"a","host":"a","reference":"default","source":"account","name":"A","network_server":true,"online":false,"account_networks":true,"routes":[]}"#).unwrap();
        assert!(!s.manual());
        let mut form = Direct::default();
        form.sites.push(s.clone());
        s.id = "b".into();
        s.host = "b".into();
        s.network_server = false;
        s.account_networks = false;
        assert!(s.manual());
        form.sites.push(s);
        form.select("a");
        assert!(form.network_server);
        form.select("b");
        assert!(!form.network_server);
        form.lan_import = lan_import::Import::Review(vec![("10.5.0.0/24".into(), true)]);
        form.private_lans = "10.5.0.0/24".into();
        form.select("a");
        assert!(!form.lan_import.open() && form.private_lans.is_empty() && form.routes.is_empty());
    }
    #[test]
    fn editable_routes_accept_only_separate_private_networks() {
        for bad in [
            "",
            "0.0.0.0/0",
            "10.0.0.1/24",
            "10.0.0.0/16,10.0.1.0/24",
            "10.0.0.0/8 10.0.0.0/8",
            "10.0.0.0/08",
            "192.168.0.0/15",
            "127.0.0.1/32",
        ] {
            assert!(manual_lans(bad).is_none(), "{bad}");
        }
        assert_eq!(
            manual_lans("10.30.0.0/24, 192.168.13.1/32").unwrap(),
            ["10.30.0.0/24", "192.168.13.1/32"]
        );
    }

    #[test]
    fn same_name_consoles_keep_separate_ids_and_home_networks_stay_unchecked() {
        let sample = |id: &str, r: &str| Console {
            id: id.into(),
            host: id.into(),
            reference: "default".into(),
            source: Source::Cloud,
            name: "Office".into(),
            online: true,
            missing_networks: false,
            can_load_lans: false,
            can_match: false,
            network_server: false,
            account_networks: false,
            routes: vec![r.into(), "192.168.1.0/24".into()],
            conflicts: vec!["192.168.1.0/24".into()],
        };
        let mut form = Direct {
            screen: Screen::Sites,
            more: true,
            sites: vec![
                sample("one", "10.1.0.0/16"),
                sample("fixture-id-two", "10.2.0.0/16"),
            ],
            ..Default::default()
        };
        form.manager_key.push_str("fixture");
        form.select("fixture-id-two");
        form.failed_step = Some((direct::progress("handshake"), 21));
        form.problem = Some(direct::message("handshake"));
        form.handshake = Some(serde_json::from_str(r#"{"sent":3,"replies":1,"other_port":1,"checks":2,"read_errors":0,"write_errors":0}"#).unwrap());
        let details = form.connection_details(form.selected_site().unwrap());
        assert!(
            details.contains("Initiations sent 3")
                && details.contains("From another port 1")
                && details.contains("21s")
                && details.contains("WireGuard")
                && details.contains("Overlaps 1")
        );
        for private in ["Office", "fixture-id-two", "10.2.", "192.168.", "fixture"] {
            assert!(!details.contains(private));
        }
        assert!(!form.more && form.manager_key.is_empty());
        assert_eq!(form.routes, ["10.2.0.0/16"]);
        form.sites.reverse();
        assert_eq!(form.selected_site().unwrap().id, "fixture-id-two");
        form.select("one");
        assert!(form.failed_step.is_none() && form.problem.is_none() && form.handshake.is_none());
        assert_eq!(form.routes, ["10.1.0.0/16"]);
        form.reset(None);
        assert!(form.selected.is_none() && form.sites.is_empty() && form.routes.is_empty());
    }
}
