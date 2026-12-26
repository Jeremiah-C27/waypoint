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
    pending: Option<u64>,
}

impl Interrupted {
    fn new(status: &Status, link: Link) -> Self {
        Self {
            binding: Binding::resolve(status, link.target),
            link,
            pending: None,
        }
    }
}

impl Node {
    pub(super) fn reset_reopens(&mut self) {
        for entry in &mut self.interrupted {
            entry.pending = None;
        }
    }

    pub(super) fn reopen_failed(&mut self, request_id: u64) {
        if let Some(entry) = self
            .interrupted
            .iter_mut()
            .find(|e| e.pending == Some(request_id))
        {
            entry.pending = None;
        }
    }

    pub(super) fn link_closed(&mut self, local: u16, interrupted: bool) {
        if let Some(index) = self.links.iter().position(|link| link.local == local) {
            let link = self.links.remove(index);
            if interrupted {
                self.interrupted.push(Interrupted::new(&self.status, link));
            }
        }
    }

    pub(super) fn interrupt_links(&mut self) {
        for link in self.links.drain(..) {
            self.interrupted.push(Interrupted::new(&self.status, link));
        }
    }

    pub(super) fn link_opened(&mut self, link: Link) {
        // Local ports are assigned afresh. A single acknowledgement restores
        // at most one shortcut, even when several had the same destination.
        if let Some(index) = self.interrupted.iter().position(|entry| {
            let old = &entry.link;
            entry.pending == link.request_id
                && old.target == link.target
                && old.service == link.service
                && old.port == link.port
        }) {
            self.interrupted.remove(index);
        }
        self.links.push(link);
    }

    pub(super) fn reopen(&mut self, index: usize) {
        let entry = &self.interrupted[index];
        if !self.running() || entry.pending.is_some() {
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
            edit.route_confirm = Some(RouteReview {
                router: path.peer,
                ip,
                subnet,
                recovered: true,
            });
            self.problem.clear();
        } else {
            let request_id = self.reopen_id.wrapping_add(1).max(1);
            let command = json!({
                "op":"open", "target":link.target, "service":link.service, "port":link.port,
                "RequestID":request_id,
                "subnet":path.subnet, "routerID":path.subnet.as_ref().map(|_| &path.peer),
            });
            if !self.send(command) {
                return;
            }
            self.reopen_id = request_id;
            self.interrupted[index].pending = Some(request_id);
        }
        self.expanded = true;
        self.editor.get_or_insert_default().mode = ViewMode::Routes;
    }

    pub(super) fn confirm_route(
        &mut self,
        ui: &mut Ui,
        account: &str,
        review: &RouteReview,
    ) -> bool {
        let RouteReview {
            router, ip, subnet, ..
        } = review;
        if !self.running()
            || hosts::binding(&self.status, *ip)
                .is_none_or(|(route, peer)| route != subnet || &peer.router_id != router)
        {
            return true;
        }
        let warning = format!(
            "Route {ip}/32 through {account} ({subnet}) for all programs on this PC? Requires administrator access. TCP and ping only. Other protocols to this IP will be unavailable until you remove the route."
        );
        banner(ui, WARNING, &warning);
        ui.horizontal(|ui| {
            if Button::primary("Add host route").show(ui).clicked() {
                self.send(json!({"op":"open","service":"Windows","target":ip,"subnet":subnet,"routerID":router}));
                return true;
            }
            Button::ghost("Cancel").show(ui).clicked()
        }).inner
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
                        .busy(entry.pending.is_some())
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
                        .enabled(entry.pending.is_none())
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
            let entry = self.interrupted.remove(index);
            if entry.link.service == "Windows"
                && let Some(edit) = &mut self.editor
                && edit.route_confirm.as_ref().is_some_and(|review| {
                    review.recovered && IpAddr::V4(review.ip) == entry.link.target
                })
            {
                edit.route_confirm = None;
            }
        }
    }
}
