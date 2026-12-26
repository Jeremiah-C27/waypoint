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

fn route_matches<'a>(
    ip: IpAddr,
    advertised: impl IntoIterator<Item = (String, String, String, bool)>,
    requested: impl IntoIterator<Item = (&'a str, IpAddr)>,
    teleport: Option<(&str, &[String])>,
) -> (Vec<String>, bool) {
    let mut owners = HashSet::new();
    let mut lines = Vec::new();
    for (profile, router, range, online) in advertised {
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
    for (name, host) in requested {
        if ip == host {
            lines.push(format!("{name}  ·  Windows host route requested"));
            owners.insert(format!("profile/{name}"));
        }
    }
    if let Some((name, routes)) = teleport {
        for range in routes.iter().filter(|s| covers(s, ip)) {
            lines.push(format!("{name}  ·  Teleport  ·  {range}"));
            owners.insert("teleport".into());
        }
    }
    (lines, owners.len() > 1)
}

impl Desktop {
    pub(super) fn route_context(
        ui: &mut Ui,
        ip: IpAddr,
        tailnets: &tailnets::Panel,
        teleport: &teleport::Panel,
    ) {
        let (lines, overlap) = route_matches(
            ip,
            tailnets.route_views(),
            tailnets.windows_routes(),
            teleport.active_routes(),
        );
        if !lines.is_empty() {
            card(ui, |ui| {
                ui.strong(format!("VPN matches for {ip}"));
                if overlap {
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
                ui.ctx().copy_text(format!("{} · {}\nRevision {} · changing {} · active VPNs {} · parallel accounts {} · temporary Windows routes {} · relay peers {} · checks {}",crate::DISPLAY_NAME,std::env::consts::OS,v.revision,v.changing,v.active().count(),self.tailnets.connected(),self.tailnets.windows_routes().count(),self.tailnets.relayed_peers(),v.check_count));
            }
        });
    }
}

#[test]
fn invited_routes_and_advertised_routes_can_cover_the_same_service() {
    let routes = ["10.2.0.0/16".to_owned()];
    let matches = |ip: &str| {
        route_matches(
            ip.parse().unwrap(),
            [("Office".into(), "Router".into(), "10.0.0.0/8".into(), true)],
            [],
            Some(("Invited gateway", &routes)),
        )
    };
    let (lines, overlap) = matches("10.2.3.4");
    assert!(overlap && lines.len() == 2);
    assert!(
        lines
            .iter()
            .any(|s| s.contains("Invited gateway") && s.contains("10.2.0.0/16"))
    );
    let (lines, overlap) = matches("10.3.3.4");
    assert!(!overlap && lines.len() == 1);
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
