//! Optional one-time view of configured groups. It is kept separate from
//! SNMP's live protocol state and cannot supply a VLAN or forwarding claim.
use super::*;
use crate::network::teleport::direct::{self, Event, Request, Session as Reader, SwitchSnapshot};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use zeroize::{Zeroize, Zeroizing};

#[derive(Default)]
pub(super) struct Lookup {
    address: Option<Ipv4Addr>,
    open: bool,
    link: Zeroizing<String>,
    key: Zeroizing<String>,
    reader: Option<(Reader, Instant)>,
    snapshot: Option<(SwitchSnapshot, Instant)>,
    error: Option<&'static str>,
    pub(super) highlight: Vec<u32>,
}

fn mapped(ports: &[Reading], numbers: &[u16]) -> Option<Vec<u32>> {
    if numbers.len() < 2 || numbers.iter().all(|n| *n == numbers[0]) {
        return None;
    }
    numbers
        .iter()
        .map(|&jack| {
            // A stale row with the same jack still makes that number ambiguous.
            let mut matches = ports.iter().filter(|row| {
                row.last
                    .as_ref()
                    .is_some_and(|p| physical(p) && identifier(p.label()) == Some(u32::from(jack)))
            });
            let one = live(matches.next()?)?;
            matches.next().is_none().then_some(one.index)
        })
        .collect()
}

impl Lookup {
    fn clear(&mut self) {
        *self = Self {
            address: self.address,
            ..Default::default()
        };
    }

    fn start(&mut self, address: Ipv4Addr) {
        let session = Reader::open();
        let result = session.send(Request::SwitchGroups {
            address,
            links: self.link.trim(),
            key: self.key.trim(),
        });
        self.key.zeroize();
        self.error = result.err();
        if result.is_ok() {
            self.reader = Some((session, Instant::now()));
        }
    }

    fn poll(&mut self, ui: &Ui, address: Ipv4Addr) {
        let Some((reader, start)) = &self.reader else {
            return;
        };
        let outcome = if start.elapsed() > Duration::from_secs(60) {
            Err("UniFi Network timed out. Check this site's connectivity.")
        } else if let Some(result) = reader.poll() {
            result
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
            return;
        };
        self.reader = None;
        match outcome {
            Ok(Event::Groups {
                switch: Some(data),
                error: None,
            }) if data.address == address => {
                self.snapshot = Some((data, Instant::now()));
                self.link.zeroize();
                self.open = false;
            }
            Ok(Event::Groups {
                error: Some(code), ..
            }) => {
                self.error = Some(match code.as_str() {
                    "not_found" => {
                        "UniFi Network could not find the requested site, device or integration API."
                    }
                    "site_link" => {
                        "Paste the Network address from the site that manages this switch."
                    }
                    _ => direct::message(&code),
                })
            }
            Err(e) => self.error = Some(e),
            _ => self.error = Some("Waypoint could not match this result to the selected switch."),
        }
    }
}

impl View {
    pub(in crate::app::switches::snmp) fn unifi_address(
        &mut self,
        profile: Profile,
        endpoint: Option<SocketAddr>,
    ) {
        let current = match (profile, endpoint.map(|e| e.ip())) {
            (Profile::UniFi, Some(IpAddr::V4(ip))) if ip.is_private() => Some(ip),
            _ => None,
        };
        if self.unifi.address != current {
            self.unifi = Lookup {
                address: current,
                ..Default::default()
            };
        }
    }

    pub(super) fn unifi_lookup(&mut self, ui: &mut Ui, state: &Status) {
        let Some(address) = self.unifi.address else {
            return;
        };
        if !self.switching || state.stopped {
            self.unifi.clear();
            return;
        }
        self.unifi.poll(ui, address);
        if self
            .unifi
            .snapshot
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed().as_secs() >= 300)
        {
            self.unifi.clear()
        }
        if !self.unifi.open && self.unifi.snapshot.is_none() {
            if Button::ghost("Read LAGs from UniFi")
                .size(Size::Small)
                .tooltip("Optionally compare SNMP with the switch’s configured port groups")
                .show(ui)
                .clicked()
            {
                self.unifi.open = true
            }
            return;
        }
        card(ui, |ui| {
            let mut dismiss = false;
            let lookup = &mut self.unifi;
            ui.horizontal_wrapped(|ui| {
                label(ui, text("UniFi Network", 14., Weight::Semibold, TEXT));
                description(ui, &address.to_string());
                if let Some((_, at)) = &lookup.snapshot {
                    pill(
                        ui,
                        &format!("Snapshot · {}s ago", at.elapsed().as_secs()),
                        ACCENT_TEXT,
                        false,
                    );
                }
                dismiss = Button::ghost(if lookup.open {
                    "Cancel"
                } else {
                    "Clear snapshot"
                })
                .size(Size::Small)
                .show(ui)
                .clicked();
            });
            if dismiss {
                lookup.clear();
                return;
            }
            if let Some((data, _)) = &lookup.snapshot {
                description(
                    ui,
                    &format!(
                        "{} · {} · Configured groups only. SNMP shows live LACP state.",
                        data.name, data.model
                    ),
                );
                if data.groups.is_empty() {
                    description(
                        ui,
                        "UniFi Network returned an empty member list for this switch.",
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    for members in &data.groups {
                        let label = members
                            .iter()
                            .map(u16::to_string)
                            .collect::<Vec<_>>()
                            .join(" + ");
                        if members.len() < 2 {
                            description(ui, &format!("Port {label} · no second member configured"));
                        } else if let Some(indices) = mapped(&state.ports, members) {
                            let active = lookup.highlight == indices;
                            if ui
                                .selectable_label(active, format!("Ports {label}"))
                                .on_hover_text("Highlight these jacks on the map")
                                .clicked()
                            {
                                lookup.highlight = if active { Vec::new() } else { indices };
                                self.filter = Filter::All;
                                self.vlan_choice = None;
                                self.search.clear();
                                self.selected = None;
                            }
                        } else {
                            description(
                                ui,
                                &format!("Ports {label} · no unique match on this map"),
                            );
                        }
                    }
                });
                if !lookup.highlight.is_empty()
                    && !data
                        .groups
                        .iter()
                        .any(|g| mapped(&state.ports, g).as_ref() == Some(&lookup.highlight))
                {
                    lookup.highlight.clear()
                }
            } else if lookup.reader.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    description(ui, "Reading the selected switch’s configured groups…");
                });
            } else {
                description(
                    ui,
                    "For switches with limited SNMP data, read configured LAGs once from api.ui.com. Use this switch’s site link and a key with Network read access. Waypoint does not save the key.",
                );
                let width = ui.available_width().min(550.);
                widgets::field(
                    ui,
                    "UniFi Network link",
                    &mut lookup.link,
                    "https://unifi.ui.com/consoles/…/network/default",
                    width,
                );
                widgets::password(
                    ui,
                    "Site Manager API key",
                    &mut lookup.key,
                    "Read-only key",
                    width,
                );
                if let Some(error) = lookup.error {
                    banner(ui, WARNING, error);
                }
                if Button::new("Read groups")
                    .enabled(!lookup.link.trim().is_empty() && !lookup.key.trim().is_empty())
                    .show(ui)
                    .clicked()
                {
                    lookup.start(address);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::*;
    #[test]
    fn configuration_uses_unique_live_jacks_and_never_guesses_ifindex() {
        let mut rows = vec![sample(5001, "0/49"), sample(49, "0/50")];
        assert_eq!(mapped(&rows, &[49, 50]).unwrap(), [5001, 49]);
        assert!(mapped(&rows, &[49]).is_none());
        assert!(mapped(&rows, &[49, 49]).is_none());
        rows.push(sample(56, "1/50"));
        assert!(mapped(&rows, &[49, 50]).is_none());
        rows[1].error = Some(Problem::Timeout);
        assert!(mapped(&rows, &[49, 50]).is_none());
        rows.pop();
        assert!(mapped(&rows, &[49, 50]).is_none());
        assert!(mapped(&rows, &[123]).is_none());
    }
}
