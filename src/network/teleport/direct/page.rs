//! Explicit page imports. No registration, SNMP polling or VPN action.
use super::valid_route;
use std::net::Ipv4Addr;

pub const NO_ROWS: &str = "No private IPv4 subnets found. Show the Subnet column in Networks, or paste rows that include a prefix such as /24.";

pub fn candidates(table: &str) -> Result<Vec<String>, &'static str> {
    if table.len() > 256 * 1024 {
        return Err("Select fewer rows and try again.");
    }
    let mut rows = Vec::new();
    for token in table.split(|c: char| c.is_whitespace() || ",;|()[]\"".contains(c)) {
        let Some((host, prefix)) = token.split_once('/') else {
            continue;
        };
        let (Ok(ip), Ok(bits)) = (host.parse::<Ipv4Addr>(), prefix.parse::<u32>()) else {
            continue;
        };
        if !(8..=30).contains(&bits) || prefix != bits.to_string() {
            continue;
        }
        let network = Ipv4Addr::from(u32::from(ip) & (u32::MAX << (32 - bits)));
        let route = format!("{network}/{bits}");
        if valid_route(&route) && !rows.contains(&route) {
            if rows.len() >= 128 {
                return Err("Select up to 128 private networks at a time.");
            }
            rows.push(route);
        }
    }
    if rows.is_empty() {
        return Err(NO_ROWS);
    }
    Ok(rows)
}

#[cfg(windows)]
pub fn read_cells(target: &str) -> Result<Vec<String>, &'static str> {
    read_device_cells(target, &[])
}

#[cfg(windows)]
pub fn read_device_cells(target: &str, names: &[String]) -> Result<Vec<String>, &'static str> {
    const UNAVAILABLE: &str = "Windows couldn't read the browser. Run both apps as the same user or paste the visible rows.";
    #[derive(serde::Deserialize)]
    struct Reply {
        status: String,
        #[serde(default)]
        cells: Vec<String>,
    }
    let bytes = crate::network::desktop_helper(
        include_str!("networks.ps1"),
        &serde_json::json!({"target":target,"names":names}),
        20,
    )
    .map_err(|_| "The page reader failed to start or timed out. Keep one browser window open or paste the rows.")?;
    let reply: Reply = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
    match reply.status.as_str() {
        "ok" => Ok(reply.cells),
        "missing" => Err(
            "No matching UniFi tab found. Leave it visible in Chrome, Edge or Brave, or paste the rows below.",
        ),
        "multiple" => {
            Err("More than one window shows this page. Leave one matching window visible.")
        }
        "limit" => Err("The table is too large. Filter it or paste a smaller selection."),
        "url" => Err(
            "The browser did not expose a complete HTTPS address. Paste rows after checking the site.",
        ),
        "wrong_page" => Err(
            "The visible UniFi page does not match this site and view. Use Open Devices or Open Networks here, then leave that tab selected.",
        ),
        "empty" if target.ends_with("/devices") => Err(
            "Page matched. Show Model and IP Address together in list view, or paste device rows.",
        ),
        "empty" => Err("Page matched. Show the Subnet column in Networks or paste the rows."),
        "changed" => Err("The page changed during the read. Open this site's page again."),
        _ => Err(UNAVAILABLE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_import_normalizes_only_private_networks() {
        let table = "Name\tVLAN\tSubnet\nDefault\t1\t10.219.15.1/24\nGuest 192.168.51.0/24\n10.219.15.0/24 | 172.20.19.1/21";
        assert_eq!(
            candidates(table).unwrap(),
            ["10.219.15.0/24", "192.168.51.0/24", "172.20.16.0/21"]
        );
        for bad in [
            "",
            "0.0.0.0/0 192.168.0.0/15 172.16.0.0/11 10.0.0.0/7",
            "10.0.0.1/32 10.0.0.1/08",
            "WAN 203.0.113.1/24 ::ffff:10.0.0.1/24",
            "https://some.example/10.0.0.1/24",
            "bad10.2.3.4/24 10.0.0.0/24blah",
        ] {
            assert_eq!(candidates(bad), Err(NO_ROWS), "{bad}");
        }
        let big = (0..129)
            .map(|i| format!("10.22.{i}.0/24\n"))
            .collect::<String>();
        assert!(candidates(&big).is_err());
        assert!(candidates(&"x".repeat(262145)).is_err());
    }
}
