//! UniFi Teleport with a direct account session or optional WiFiman Desktop.
pub mod control;
pub mod direct;

#[derive(Debug, PartialEq, Eq)]
pub struct Adapter {
    pub name: String,
    pub model: Option<String>,
    pub up: Option<bool>,
    pub addresses: Vec<String>,
}

impl Adapter {
    fn hint(&self) -> bool {
        [&self.name[..], self.model.as_deref().unwrap_or_default()]
            .into_iter()
            .any(|name| {
                let name = name.to_ascii_lowercase();
                name.contains("wifiman") || name.contains("teleport")
            })
    }
}

// A name is only a hint. Never infer a login or a particular route from it.
pub fn select<'a>(rows: &'a [Adapter], pinned: Option<&str>) -> Option<&'a Adapter> {
    if let Some(name) = pinned {
        return rows.iter().find(|a| a.name == name);
    }
    let candidates = rows.iter().filter(|a| a.hint());
    let mut active = candidates.clone().filter(|a| a.up == Some(true));
    if let Some(first) = active.next() {
        return active.next().is_none().then_some(first);
    }
    let mut candidates = candidates;
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

#[cfg(any(not(windows), test))]
fn parse_linux(json: &str) -> Option<Vec<Adapter>> {
    #[derive(serde::Deserialize)]
    struct Address {
        local: std::net::IpAddr,
        prefixlen: u8,
        scope: String,
        #[serde(default)]
        tentative: bool,
    }
    #[derive(serde::Deserialize)]
    struct Link {
        ifname: String,
        flags: Vec<String>,
        operstate: Option<String>,
        #[serde(default)]
        addr_info: Vec<Address>,
    }
    let links: Vec<Link> = serde_json::from_str(json).ok()?;
    Some(
        links
            .into_iter()
            .filter_map(|link| {
                let flag = |key| link.flags.iter().any(|f| f == key);
                if flag("LOOPBACK") || !super::valid_ifname(&link.ifname) {
                    return None;
                }
                let up = if !flag("UP") || link.operstate.as_deref() == Some("DOWN") {
                    Some(false)
                } else if flag("LOWER_UP") || link.operstate.as_deref() == Some("UP") {
                    Some(true)
                } else {
                    None
                };
                let addresses = link
                    .addr_info
                    .into_iter()
                    .filter(|a| a.scope == "global" && !a.tentative && super::unicast(a.local))
                    .map(|a| format!("{}/{}", a.local, a.prefixlen))
                    .collect();
                Some(Adapter {
                    name: link.ifname,
                    model: None,
                    up,
                    addresses,
                })
            })
            .collect(),
    )
}

#[cfg(not(windows))]
pub fn adapters() -> Option<Vec<Adapter>> {
    parse_linux(&super::run("ip", &["-j", "address", "show"]).ok()?)
}

#[cfg(windows)]
pub fn adapters() -> Option<Vec<Adapter>> {
    let rows = super::windows::adapters()
        .into_iter()
        .map(|a| Adapter {
            name: a.name,
            model: a.model,
            up: a.up,
            addresses: a.addresses,
        })
        .collect::<Vec<_>>();
    (!rows.is_empty()).then_some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(name: &str, up: bool) -> Adapter {
        Adapter {
            name: name.into(),
            model: None,
            up: Some(up),
            addresses: vec!["192.0.2.5/24".into()],
        }
    }

    #[test]
    fn an_ordinary_wireguard_adapter_is_not_evidence_of_teleport() {
        let rows = vec![
            adapter("wg0", true),
            adapter("tailscale0", true),
            adapter("Office WireGuard", true),
            adapter("eth0", true),
        ];
        assert!(select(&rows, None).is_none());
        assert_eq!(select(&rows, Some("wg0")), Some(&rows[0]));
    }

    #[test]
    fn do_not_switch_between_tunnels_or_replace_a_missing_pin() {
        let mut rows = vec![adapter("Teleport0", true), adapter("office", false)];
        rows[1].model = Some("WiFiman Desktop Tunnel".into());
        assert_eq!(select(&rows, None), Some(&rows[0]));
        rows[1].up = Some(true);
        assert!(select(&rows, None).is_none());
        assert_eq!(select(&rows, Some("office")), Some(&rows[1]));
        rows.pop();
        assert!(select(&rows, Some("office")).is_none());
        rows[0].up = Some(false);
        assert_eq!(select(&rows, None), Some(&rows[0]));
    }

    #[test]
    fn linux_tun_with_unknown_operstate_and_an_address_is_visible() {
        let json = r#"[
            {"ifname":"lo","flags":["LOOPBACK","UP"],"addr_info":[]},
            {"ifname":"../etc","flags":["UP"],"addr_info":[]},
            {"ifname":"teleport0","flags":["POINTOPOINT","UP","LOWER_UP"],
             "operstate":"UNKNOWN","addr_info":[
             {"local":"192.0.2.8","prefixlen":32,"scope":"global"},
             {"local":"fe80::1","prefixlen":64,"scope":"link"},
             {"local":"2001:db8::1","prefixlen":64,"scope":"global"}]},
            {"ifname":"wg0","flags":[],"operstate":"DOWN","addr_info":[]}
        ]"#;
        let rows = parse_linux(json).unwrap();
        assert_eq!(rows.len(), 2);
        let chosen = select(&rows, None).unwrap();
        assert_eq!(chosen.addresses, ["192.0.2.8/32", "2001:db8::1/64"]);
        assert_eq!(chosen.up, Some(true));
        assert_eq!(select(&rows, Some("wg0")).unwrap().up, Some(false));
        assert!(parse_linux("broken").is_none());
    }
}
