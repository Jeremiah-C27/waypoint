use super::*;
use crate::network::snmp::Membership;

// Q-BRIDGE-MIB. A zero TimeFilter asks for the entire current VLAN table.
// Static rows have a single VLAN index and are used only as a matched pair.
const EGRESS: &[u64] = &[1, 3, 6, 1, 2, 1, 17, 7, 1, 4, 2, 1, 4, 0];
const UNTAGGED: &[u64] = &[1, 3, 6, 1, 2, 1, 17, 7, 1, 4, 2, 1, 5, 0];
const VLAN_NAME: &[u64] = &[1, 3, 6, 1, 2, 1, 17, 7, 1, 4, 3, 1, 1];
const STATIC_EGRESS: &[u64] = &[1, 3, 6, 1, 2, 1, 17, 7, 1, 4, 3, 1, 2];
const STATIC_UNTAGGED: &[u64] = &[1, 3, 6, 1, 2, 1, 17, 7, 1, 4, 3, 1, 4];

pub(super) fn bitmap(v: Value<'_>) -> Option<Vec<u8>> {
    // Retain malformed rows as unknown so they cannot produce an "all"
    // or "access" claim on a port that is missing part of the table.
    Some(match v {
        Value::OctetString(bytes) if bytes.len() <= 8192 => bytes.to_vec(),
        _ => Vec::new(),
    })
}

pub(super) fn member(bits: &[u8], bridge: u32) -> Option<bool> {
    let bit = bridge.checked_sub(1)? as usize;
    Some(bits.get(bit / 8)? & (0x80 >> (bit % 8)) != 0)
}

#[derive(Default)]
struct Rows {
    egress: BTreeMap<u32, Vec<u8>>,
    untagged: BTreeMap<u32, Vec<u8>>,
    complete: bool,
    configured: bool,
}

impl Rows {
    fn directory(
        &self,
        device: &mut Device,
        names: impl FnOnce() -> Result<BTreeMap<u32, String>, Problem>,
    ) -> Result<(), Problem> {
        // A timeout on the optional name walk still publishes this poll.
        for (&id, _) in self.egress.range(1..=4094) {
            device.vlans.insert(id as u16, String::new());
        }
        if !device.vlans.is_empty() {
            let mut names = names()?;
            for (&id, label) in &mut device.vlans {
                if let Some(name) = names.remove(&u32::from(id)) {
                    *label = name;
                }
            }
        }
        Ok(())
    }

    fn decode(&self, bridge: u32) -> Membership {
        let mut vlans = Membership {
            reported: self.egress.len(),
            complete: self.complete
                && !self.egress.is_empty()
                && self.egress.keys().eq(self.untagged.keys()),
            configured: self.configured,
            ..Default::default()
        };
        for (&id, bits) in &self.egress {
            if !(1..=4094).contains(&id) {
                vlans.complete = false;
                continue;
            }
            match (
                member(bits, bridge),
                self.untagged.get(&id).and_then(|row| member(row, bridge)),
            ) {
                (Some(true), Some(true)) => vlans.untagged.push(id as u16),
                (Some(true), Some(false)) => vlans.tagged.push(id as u16),
                (Some(false), Some(false)) => {}
                _ => vlans.complete = false,
            }
        }
        vlans
    }
}

impl Session {
    fn vlan_rows(&mut self, window: &Window<'_>) -> Result<Rows, Problem> {
        for (out, native, configured) in [
            (EGRESS, UNTAGGED, false),
            (STATIC_EGRESS, STATIC_UNTAGGED, true),
        ] {
            let (egress, limit) = optional(self.walk(out, window, bitmap))?;
            if egress.is_empty() {
                continue;
            }
            let (untagged, more) = optional(self.walk(native, window, bitmap))?;
            if untagged.is_empty() {
                continue;
            }
            return Ok(Rows {
                egress,
                untagged,
                complete: !limit && !more,
                configured,
            });
        }
        Ok(Rows::default())
    }

    pub(super) fn switching(
        &mut self,
        poll: &mut Poll,
        window: &Window<'_>,
    ) -> Result<(), Problem> {
        self.aggregation(poll, window)?;
        let (bridge, capped) = optional(self.walk(BRIDGE_IF, window, number))?;
        let mut links = BTreeMap::<u32, Option<u32>>::new();
        if !capped {
            for (port, index) in &bridge {
                if *index == 0 {
                    continue;
                }
                links
                    .entry(*index)
                    .and_modify(|id| *id = None)
                    .or_insert(Some(*port));
            }
        }
        let pvid = if links.is_empty() {
            BTreeMap::new()
        } else {
            let (pvid, _) = optional(self.walk(PVID, window, number))?;
            bridge_vlans(bridge, pvid)
        };
        for (index, entry) in &mut poll.ports {
            if let Ok(port) = entry {
                port.details.pvid = pvid.get(index).copied().flatten();
            }
        }
        if links.is_empty() {
            return Ok(());
        }
        let rows = self.vlan_rows(window)?;
        for (index, entry) in &mut poll.ports {
            let Ok(port) = entry else { continue };
            let id = if links.contains_key(index) {
                *index
            } else if let Some(group) = port.details.lag.group
                && !port.details.lag.inactive
            {
                group
            } else {
                continue;
            };
            let Some(Some(bridge)) = links.get(&id) else {
                continue;
            };
            let mut membership = rows.decode(*bridge);
            if id != *index {
                membership.via_group = Some(id);
                port.details.pvid = pvid.get(&id).copied().flatten();
            }
            if port
                .details
                .pvid
                .is_some_and(|vid| !membership.contains(vid))
            {
                membership.complete = false;
            }
            port.details.vlans = membership;
        }
        rows.directory(&mut poll.device, || {
            optional(self.walk(VLAN_NAME, window, name)).map(|(names, _)| names)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_list_uses_most_significant_bit_and_one_based_bridge_id() {
        let bits = [0x81, 0x80];
        for (id, expected) in [
            (0, None),
            (1, Some(true)),
            (2, Some(false)),
            (8, Some(true)),
            (9, Some(true)),
            (16, Some(false)),
            (17, None),
        ] {
            assert_eq!(member(&bits, id), expected);
        }
    }

    #[test]
    fn missing_untagged_column_never_invents_a_trunk_or_access_policy() {
        let mut rows = Rows {
            egress: BTreeMap::from([(10, vec![0x80]), (20, vec![0x80])]),
            untagged: BTreeMap::from([(10, vec![0x80])]),
            complete: true,
            configured: true,
        };
        let incomplete = rows.decode(1);
        assert!(!incomplete.complete && incomplete.tagged.is_empty());
        rows.untagged.insert(20, vec![0]);
        let observed = rows.decode(1);
        assert_eq!(observed.tagged, [20]);
        assert_eq!(observed.untagged, [10]);
        assert!(observed.all_reported() && observed.configured);
        assert!(!rows.decode(9).complete);
        rows.egress.insert(4095, vec![0x80]);
        assert!(!rows.decode(1).all_reported());
    }

    #[test]
    fn name_timeout_preserves_tagged_only_membership_and_numeric_directory() {
        let rows = Rows {
            egress: BTreeMap::from([(42, vec![0x80])]),
            untagged: BTreeMap::from([(42, vec![0])]),
            complete: true,
            configured: false,
        };
        let mut port = crate::network::snmp::tests::baseline();
        port.details.vlans = rows.decode(1);
        let mut poll = Poll {
            device: Device::default(),
            ports: vec![(port.index, Ok(port))],
            capped: false,
        };
        let metadata = rows.directory(&mut poll.device, || Err(Problem::Timeout));
        let partial = finish_poll(poll, metadata, true).unwrap();
        assert!(partial.device.incomplete);
        assert_eq!(partial.device.vlans, BTreeMap::from([(42, String::new())]));
        let details = &partial.ports[0].1.as_ref().unwrap().details;
        assert_eq!(details.vlans.tagged, [42]);
        assert!(details.pvid.is_none() && details.vlans.untagged.is_empty());
    }
}
