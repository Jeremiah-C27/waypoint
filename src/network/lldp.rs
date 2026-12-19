//! Read the LLDP cache that NetworkManager already maintains. Never enable LLDP.
use super::{
    exec, present, split_escaped,
    teaming::{self, SysInfo},
    valid_ifname,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Neighbor {
    local: String,
    pub chassis: String,
    pub port: String,
    pub description: Option<String>,
    pub system: Option<String>,
    pub pvid: Option<u16>,
    pub advertised: Option<(u16, Option<String>)>,
}

impl Neighbor {
    pub fn label(&self) -> String {
        let mut name = format!(
            "{} · {}",
            self.system.as_ref().unwrap_or(&self.chassis),
            self.port
        );
        if let Some(id) = self.pvid {
            name.push_str(&format!(" · PVID {id}"));
        }
        name
    }
}

pub struct Cable {
    pub device: String,
    pub state: String,
    pub info: SysInfo,
    pub neighbors: Vec<Neighbor>,
}

pub struct Map {
    pub cables: Vec<Cable>,
    pub warning: Option<String>,
}

fn parse(text: &str) -> Result<Vec<Neighbor>, String> {
    let invalid = "NetworkManager returned incomplete LLDP data. Refresh to check again.";
    let mut neighbors = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let fields = split_escaped(line);
        let [local, chassis, port, description, system, extra @ ..] = fields.as_slice() else {
            return Err(invalid.into());
        };
        let (pvid, advertised) = match extra {
            [] => (None, None),
            [ingress, id, name] => (
                super::vlan_id(ingress),
                super::vlan_id(id).map(|v| (v, present(name))),
            ),
            _ => return Err(invalid.into()),
        };
        if !valid_ifname(local)
            || fields
                .iter()
                .any(|s| s.len() > 1024 || s.chars().any(char::is_control))
        {
            return Err(invalid.into());
        }
        let entry = Neighbor {
            local: local.clone(),
            chassis: present(chassis).ok_or(invalid)?,
            port: present(port).ok_or(invalid)?,
            description: present(description),
            system: present(system),
            pvid,
            advertised,
        };
        if !neighbors.contains(&entry) {
            neighbors.push(entry);
        }
    }
    Ok(neighbors)
}

fn assemble(
    devices: &str,
    data: Result<Vec<Neighbor>, String>,
    sys: impl Fn(&str) -> SysInfo,
) -> Map {
    let (neighbors, warning) = match data {
        Ok(data) => (data, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let mut cables = teaming::parse_devices(devices)
        .into_iter()
        .filter(|d| teaming::is_ethernet_type(&d.kind))
        .map(|d| Cable {
            neighbors: neighbors
                .iter()
                .filter(|n| n.local == d.device)
                .cloned()
                .collect(),
            info: sys(&d.device),
            device: d.device,
            state: d.state,
        })
        .collect::<Vec<_>>();
    cables.sort_by(|a, b| a.device.cmp(&b.device));
    Map { cables, warning }
}

pub fn read() -> Result<Map, String> {
    let query = |args: &[&str]| {
        exec(5, "nmcli", args)
            .and_then(|out| out.success("nmcli"))
            .map_err(|e| e.text("nmcli"))
    };
    let devices = query(&[
        "-t",
        "-e",
        "yes",
        "-f",
        "DEVICE,TYPE,STATE,CONNECTION",
        "device",
        "status",
    ])?;
    let rows = |columns: &str| {
        query(&[
            "-m", "tabular", "-t", "-e", "yes", "-f", columns, "device", "lldp", "list",
        ])
    };
    let base = "DEVICE,CHASSIS-ID,PORT-ID,PORT-DESCRIPTION,SYSTEM-NAME";
    let neighbors = rows(&format!(
        "{base},IEEE-802-1-PVID,IEEE-802-1-VID,IEEE-802-1-VLAN-NAME"
    ))
    .or_else(|_| rows(base))
    .map_err(|_| {
        "LLDP data is unavailable. Check NetworkManager support and permissions.".to_owned()
    })
    .and_then(|text| parse(&text));
    Ok(assemble(&devices, neighbors, teaming::sys_info))
}

#[cfg(test)]
mod tests;
