use super::*;
use std::net::IpAddr;

fn covers(cidr: &str, ip: IpAddr) -> bool {
    let Some((base, prefix)) = cidr.split_once('/') else {
        return cidr.parse::<IpAddr>() == Ok(ip);
    };
    match (base.parse::<IpAddr>(), ip, prefix.parse::<u32>()) {
        (Ok(IpAddr::V4(net)), IpAddr::V4(host), Ok(bits)) if bits <= 32 => {
            (u32::from(net) ^ u32::from(host)).leading_zeros() >= bits
        }
        (Ok(IpAddr::V6(net)), IpAddr::V6(host), Ok(bits)) if bits <= 128 => {
            (u128::from(net) ^ u128::from(host)).leading_zeros() >= bits
        }
        _ => false,
    }
}

impl Desktop {
    pub(super) fn route_context(
        ui: &mut Ui,
        ip: IpAddr,
        tailnets: &tailnets::Panel,
        teleport: &teleport::Panel,
    ) {
        let mut owners = HashSet::new();
        let mut lines = Vec::new();
        for (profile, router, range, online) in tailnets.route_views() {
            if covers(&range, ip) {
                let status = if online {
                    "advertised"
                } else {
                    "router offline"
                };
                lines.push(format!("{profile}  ·  {router}  ·  {range}  ·  {status}"));
                owners.insert(format!("profile/{profile}"));
            }
        }
        for (name, host) in tailnets.windows_routes() {
            if ip == host {
                lines.push(format!("{name}  ·  Windows host route requested"));
                owners.insert(format!("profile/{name}"));
            }
        }
        if let Some(dir) = teleport.directory()
            && let Some(active) = dir.active
        {
            for range in dir.routes.iter().filter(|s| covers(s, ip)) {
                let name = dir
                    .sites
                    .iter()
                    .find(|s| s.id == active)
                    .map_or("Teleport", |s| s.name.as_str());
                lines.push(format!("{name}  ·  Teleport  ·  {range}"));
                owners.insert("teleport".into());
            }
        }
        if !lines.is_empty() {
            card(ui, |ui| {
                ui.strong(format!("VPN matches for {ip}"));
                if owners.len() > 1 {
                    ui.colored_label(
                        WARNING,
                        "Multiple accounts cover this address. Verify the system interface above.",
                    );
                }
                for line in lines {
                    ui.label(line);
                }
                ui.weak("An advertised subnet alone does not route desktop traffic.");
            });
        }
    }

    pub(super) fn repair_settings(&mut self, ui: &mut Ui, v: &View) {
        card(ui, |ui| {
            ui.strong("Networking recovery");
            ui.label("Stop temporary Waypoint port forwards and Windows host routes. Account sessions and other VPNs stay connected.");
            ui.add_enabled_ui(!v.changing, |ui| {
                if self.repair_pending {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Stop temporary links").clicked() {
                            self.tailnets.stop_links();
                            self.repair_pending = false;
                        }
                        if ui.button("Cancel").clicked() {
                            self.repair_pending = false;
                        }
                    });
                } else if ui.button("Repair Waypoint networking…").clicked() {
                    self.repair_pending = true;
                }
            });
            if ui.button("Copy diagnostic summary").clicked() {
                ui.ctx().copy_text(format!("{} · {}\nRevision {} · changing {} · active VPNs {} · parallel accounts {} · temporary Windows routes {} · relay peers {} · checks {}",crate::DISPLAY_NAME,std::env::consts::OS,v.revision,v.changing,v.active().count(),self.tailnets.connected(),self.tailnets.windows_routes().count(),self.tailnets.relayed_peers(),v.history.len()));
            }
        });
    }
}

#[test]
fn route_prefix_boundaries() {
    for (range, addr, expected) in [
        ("172.16.0.0/12", "172.31.255.255", true),
        ("172.16.0.0/12", "172.32.0.0", false),
        ("fd00::/8", "fd02::1", true),
        ("::/0", "10.0.0.1", false),
        ("::/129", "::", false),
        ("10.0.0.1/32", "10.0.0.2", false),
    ] {
        assert_eq!(covers(range, addr.parse().unwrap()), expected);
    }
}
