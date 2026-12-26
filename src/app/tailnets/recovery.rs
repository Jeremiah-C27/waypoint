use super::*;
use std::net::IpAddr;

#[derive(PartialEq)]
struct Binding {
    peer: String,
    subnet: Option<String>,
}

impl Binding {
    fn resolve(status: &Status, target: IpAddr) -> Option<Self> {
        let ip = target.to_string();
        let mut direct = status
            .peers
            .iter()
            .filter(|p| p.ip == ip || p.addresses.contains(&target));
        if let Some(peer) = direct.next() {
            return (peer.online && !peer.router_id.is_empty() && direct.next().is_none()).then(
                || Self {
                    peer: peer.router_id.clone(),
                    subnet: None,
                },
            );
        }
        let IpAddr::V4(ip) = target else {
            return None;
        };
        let (subnet, peer) = hosts::binding(status, ip)?;
        Some(Self {
            peer: peer.router_id.clone(),
            subnet: Some(subnet.into()),
        })
    }
}

pub(super) struct Interrupted {
    link: Link,
    binding: Option<Binding>,
    pending: bool,
}

impl Node {
    pub(super) fn reset_reopens(&mut self) {
        for entry in &mut self.interrupted {
            entry.pending = false;
        }
    }

    pub(super) fn interrupt_links(&mut self) {
        self.reset_reopens();
        for link in self.links.drain(..) {
            self.interrupted.push(Interrupted {
                binding: Binding::resolve(&self.status, link.target),
                link,
                pending: false,
            });
        }
    }

    pub(super) fn link_opened(&mut self, link: Link) {
        // Local ports are assigned afresh. A single acknowledgement restores
        // at most one shortcut, even when several had the same destination.
        if let Some((index, _)) = self
            .interrupted
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                let old = &entry.link;
                old.target == link.target && old.service == link.service && old.port == link.port
            })
            .max_by_key(|(_, entry)| entry.pending)
        {
            self.interrupted.remove(index);
        }
        self.links.push(link);
    }

    pub(super) fn reopen(&mut self, index: usize) {
        let entry = &self.interrupted[index];
        if !self.running() || entry.pending {
            return;
        }
        let link = &entry.link;
        let Some(path) = Binding::resolve(&self.status, link.target)
            .filter(|path| Some(path) == entry.binding.as_ref())
        else {
            self.problem = "The original device or route is unavailable. Wait or review the target in Private routes.".into();
            return;
        };
        if link.service == "Windows" {
            let (IpAddr::V4(ip), Some(subnet)) = (link.target, path.subnet) else {
                return;
            };
            // Reuse the ordinary system-wide route confirmation and its
            // router/subnet checks. Reconnecting never grants approval.
            let edit = self.editor.get_or_insert_default();
            edit.book.dismiss();
            edit.book.filter.clone_from(&subnet);
            edit.target = ip.to_string();
            edit.route_confirm = Some((path.peer, ip, subnet));
            self.problem.clear();
        } else {
            let command = json!({
                "op":"open", "target":link.target, "service":link.service, "port":link.port,
                "subnet":path.subnet, "routerID":path.subnet.as_ref().map(|_| &path.peer),
            });
            if !self.send(command) {
                return;
            }
            self.interrupted[index].pending = true;
        }
        self.expanded = true;
        self.editor.get_or_insert_default().mode = ViewMode::Routes;
    }

    pub(super) fn recovery(&mut self, ui: &mut Ui) {
        if self.interrupted.is_empty() {
            return;
        }
        let running = self.running();
        let mut reopen = None;
        let mut dismiss = None;
        label(
            ui,
            text("Interrupted links", 13., Weight::Semibold, WARNING),
        );
        for (i, entry) in self.interrupted.iter().enumerate() {
            let link = &entry.link;
            let route = link.service == "Windows";
            let detail = if route {
                format!("Windows route  ·  {}/32", link.target)
            } else {
                format!(
                    "{}  ·  {}  ·  port {}",
                    link.service, link.target, link.port
                )
            };
            ui.push_id(("interrupted", i, link.target, link.local), |ui| {
                ui.horizontal_wrapped(|ui| {
                    label(ui, text(&detail, 13., Weight::Regular, TEXT)).on_hover_text(&detail);
                    let caption = if route {
                        "Review route"
                    } else {
                        "Reopen shortcut"
                    };
                    if Button::new(caption)
                        .size(Size::Small)
                        .enabled(running && (!route || cfg!(windows)))
                        .busy(entry.pending)
                        .tooltip(if route {
                            "Review this host route before adding it back to Windows."
                        } else {
                            "Create a new local endpoint for this shortcut."
                        })
                        .show(ui)
                        .clicked()
                    {
                        reopen = Some(i);
                    }
                    if Button::ghost("Dismiss")
                        .size(Size::Small)
                        .show(ui)
                        .clicked()
                    {
                        dismiss = Some(i);
                    }
                });
            });
        }
        if let Some(index) = reopen {
            self.reopen(index);
        } else if let Some(index) = dismiss {
            self.interrupted.remove(index);
        }
    }
}
