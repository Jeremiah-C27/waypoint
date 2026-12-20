//! Bounded walks on a single authenticated agent. Every join uses the index
//! from the returned OID, including on switches with sparse interface tables.
mod aggregation;
mod switching;
use super::{Error, Interfaces, Oid, Port, Problem, Profile, Session, Value, clean, error, status};
use crate::network::snmp::{Device, Power, TABLE_LIMIT};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const INDEX: &[u64] = &[1, 3, 6, 1, 2, 1, 2, 2, 1, 1];
const DESCR: &[u64] = &[1, 3, 6, 1, 2, 1, 2, 2, 1, 2];
const NAME: &[u64] = &[1, 3, 6, 1, 2, 1, 31, 1, 1, 1, 1];
const DUPLEX: &[u64] = &[1, 3, 6, 1, 2, 1, 10, 7, 2, 1, 19];
const BRIDGE_IF: &[u64] = &[1, 3, 6, 1, 2, 1, 17, 1, 4, 1, 2];
const PVID: &[u64] = &[1, 3, 6, 1, 2, 1, 17, 7, 1, 4, 5, 1, 1];
const POWER_BUDGET: &[u64] = &[1, 3, 6, 1, 2, 1, 105, 1, 3, 1, 1, 2];
const POWER_USED: &[u64] = &[1, 3, 6, 1, 2, 1, 105, 1, 3, 1, 1, 4];

#[derive(Debug)]
pub struct Poll {
    pub device: Device,
    pub ports: Vec<(u32, Result<Port, Problem>)>,
    pub capped: bool,
}

struct Window<'a> {
    start: Instant,
    current: &'a dyn Fn() -> bool,
}

impl<'a> Window<'a> {
    fn new(current: &'a dyn Fn() -> bool) -> Self {
        Self {
            start: Instant::now(),
            current,
        }
    }
    fn check(&self) -> Result<(), Problem> {
        if !(self.current)() {
            Err(Problem::Changed)
        } else if self.start.elapsed() >= Duration::from_secs(15) {
            Err(Problem::Timeout)
        } else {
            Ok(())
        }
    }
}

fn number(value: Value<'_>) -> Option<u32> {
    match value {
        Value::Integer(n) => u32::try_from(n).ok(),
        Value::Unsigned32(n) => Some(n),
        _ => None,
    }
}

fn name(value: Value<'_>) -> Option<String> {
    if let Value::OctetString(bytes) = value {
        Some(clean(bytes))
    } else {
        None
    }
}

// Missing or restricted optional MIBs must not hide the IF-MIB baseline.
fn optional<T: Default>(result: Result<T, Problem>) -> Result<T, Problem> {
    match result {
        Err(Problem::Denied | Problem::Missing | Problem::Format) => Ok(T::default()),
        other => other,
    }
}

fn bridge_vlans(
    ports: BTreeMap<u32, u32>,
    mut pvid: BTreeMap<u32, u32>,
) -> BTreeMap<u32, Option<u16>> {
    let mut vlans = BTreeMap::new();
    for (bridge, index) in ports {
        let id = pvid
            .remove(&bridge)
            .filter(|n| (1..=4094).contains(n))
            .map(|n| n as u16);
        // An ambiguous mapping is not a reliable source of VLAN membership.
        vlans.entry(index).and_modify(|v| *v = None).or_insert(id);
    }
    vlans
}

impl Session {
    fn walk<T>(
        &mut self,
        root: &[u64],
        window: &Window<'_>,
        parse: fn(Value<'_>) -> Option<T>,
    ) -> Result<(BTreeMap<u32, T>, bool), Problem> {
        let (rows, limit) = self.walk_keyed::<1, _>(root, window, parse, TABLE_LIMIT)?;
        Ok((rows.into_iter().map(|([i], v)| (i, v)).collect(), limit))
    }

    // ifStackStatus and FASTPATH LAG rows have two sub-identifiers.
    // Stack rows can also include a zero upper or lower boundary.
    fn walk_keyed<const N: usize, T>(
        &mut self,
        root: &[u64],
        window: &Window<'_>,
        parse: fn(Value<'_>) -> Option<T>,
        limit: usize,
    ) -> Result<(BTreeMap<[u32; N], T>, bool), Problem> {
        let mut rows = BTreeMap::new();
        let mut cursor = Oid::from(root).map_err(|_| Problem::Format)?;
        let mut last: Option<[u32; N]> = None;
        let mut repeats = if root == DESCR || root == NAME {
            12
        } else {
            24
        };
        let mut seen = 0;
        loop {
            window.check()?;
            let response = match self.client.getbulk(&[&cursor], 0, repeats) {
                Err(Error::AuthUpdated) => {
                    self.client.getbulk(&[&cursor], 0, repeats).map_err(error)?
                }
                other => other.map_err(error)?,
            };
            if response.error_status == 1 && repeats > 1 {
                repeats /= 2;
                continue;
            }
            status(&response)?;
            let before = last;
            for (oid, value) in response.varbinds {
                if matches!(
                    value,
                    Value::EndOfMibView | Value::NoSuchInstance | Value::NoSuchObject
                ) {
                    return Ok((rows, false));
                }
                let numbers = oid.iter().ok_or(Problem::Format)?.collect::<Vec<_>>();
                let Some(suffix) = numbers.strip_prefix(root) else {
                    return Ok((rows, false));
                };
                if suffix.len() != N || suffix.iter().any(|&n| n > i32::MAX as u64) {
                    return Err(Problem::Format);
                }
                let index = std::array::from_fn(|i| suffix[i] as u32);
                if last.is_some_and(|prev| index <= prev) {
                    return Err(Problem::Format);
                }
                if seen == limit {
                    return Ok((rows, true));
                }
                seen += 1;
                last = Some(index);
                cursor = Oid::from(&numbers).map_err(|_| Problem::Format)?;
                if let Some(v) = parse(value) {
                    rows.insert(index, v);
                }
            }
            if before == last {
                if repeats == 1 {
                    return Err(Problem::Format);
                }
                repeats /= 2;
            }
        }
    }

    fn names(&mut self, window: &Window<'_>) -> Result<Interfaces, Problem> {
        let (mut ports, mut capped) = optional(self.walk(DESCR, window, name))?;
        let (names, more) = optional(self.walk(NAME, window, name))?;
        capped |= more;
        for (index, n) in names {
            if !n.is_empty() || !ports.contains_key(&index) {
                ports.insert(index, n);
            }
        }
        capped |= ports.len() > TABLE_LIMIT;
        if ports.is_empty() {
            return Err(Problem::NoInterfaces);
        }
        Ok(Interfaces {
            learned: None,
            ports: ports.into_iter().take(TABLE_LIMIT).collect(),
            capped,
        })
    }

    pub fn interfaces(&mut self, current: impl Fn() -> bool) -> Result<Interfaces, Problem> {
        self.names(&Window::new(&current))
    }

    fn indices(&mut self, window: &Window<'_>) -> Result<(Vec<u32>, bool), Problem> {
        let (map, capped) = optional(self.walk(INDEX, window, number))?;
        if map.is_empty() {
            let list = self.names(window)?;
            return Ok((
                list.ports.into_iter().map(|(i, _)| i).collect(),
                list.capped,
            ));
        }
        if map.iter().any(|(i, value)| i != value) {
            return Err(Problem::Format);
        }
        Ok((map.into_keys().collect(), capped))
    }

    fn scalars(
        &mut self,
        oids: &[&[u64]],
        mut store: impl FnMut(usize, Value<'_>),
    ) -> Result<(), Problem> {
        let keys = oids
            .iter()
            .map(|o| Oid::from(o).map_err(|_| Problem::Format))
            .collect::<Result<Vec<_>, _>>()?;
        let refs = keys.iter().collect::<Vec<_>>();
        let response = match self.client.get_many(&refs) {
            Err(Error::AuthUpdated) => self.client.get_many(&refs).map_err(error)?,
            other => other.map_err(error)?,
        };
        status(&response)?;
        for (i, (oid, value)) in response.varbinds.enumerate() {
            if keys.get(i) != Some(&oid) {
                return Err(Problem::Format);
            }
            store(i, value);
        }
        Ok(())
    }

    fn device(&mut self, d: &mut Device, window: &Window<'_>) -> Result<(), Problem> {
        window.check()?;
        optional(self.scalars(
            &[
                &[1, 3, 6, 1, 2, 1, 1, 5, 0],
                &[1, 3, 6, 1, 2, 1, 1, 1, 0],
                &[1, 3, 6, 1, 2, 1, 1, 6, 0],
                &[1, 3, 6, 1, 2, 1, 1, 3, 0],
            ],
            |i, value| match i {
                0 => d.name = name(value).unwrap_or_default(),
                1 => d.description = name(value).unwrap_or_default(),
                2 => d.location = name(value).unwrap_or_default(),
                3 => {
                    if let Value::Timeticks(t) = value {
                        d.uptime = Some(t)
                    }
                }
                _ => {}
            },
        ))?;
        if self.profile == Profile::UniFi {
            // The published UI-MIB supplies these scalars on some APs.
            // A switch need not implement any Ubiquiti enterprise objects.
            window.check()?;
            optional(self.scalars(
                &[
                    &[1, 3, 6, 1, 4, 1, 41112, 1, 6, 3, 3, 0],
                    &[1, 3, 6, 1, 4, 1, 41112, 1, 6, 3, 6, 0],
                ],
                |i, value| {
                    if i == 0 {
                        d.model = name(value).unwrap_or_default()
                    } else {
                        d.firmware = name(value).unwrap_or_default()
                    }
                },
            ))?;
        }
        Ok(())
    }

    fn extra(&mut self, poll: &mut Poll, window: &Window<'_>) -> Result<(), Problem> {
        let (duplex, _) = optional(self.walk(DUPLEX, window, number))?;
        for (index, result) in &mut poll.ports {
            if let Ok(port) = result {
                port.details.duplex = match duplex.get(index) {
                    Some(2) => Some("Half"),
                    Some(3) => Some("Full"),
                    _ => None,
                };
            }
        }
        self.switching(poll, window)?;
        // POWER-ETHERNET-MIB uses power supply group IDs. Never assume an
        // individual PSE index corresponds to a particular interface.
        let (budget, _) = optional(self.walk(POWER_BUDGET, window, number))?;
        if !budget.is_empty() {
            let (used, _) = optional(self.walk(POWER_USED, window, number))?;
            poll.device.power = budget
                .into_iter()
                .map(|(group, budget)| Power {
                    group,
                    budget,
                    used: used.get(&group).copied(),
                })
                .collect();
        }
        Ok(())
    }

    pub fn poll(&mut self, selected: &[u32], current: impl Fn() -> bool) -> Result<Poll, Problem> {
        let window = Window::new(&current);
        let (indices, capped) = if selected.is_empty() {
            self.indices(&window)?
        } else {
            (selected.to_vec(), false)
        };
        let mut poll = Poll {
            device: Device::default(),
            ports: Vec::with_capacity(indices.len()),
            capped,
        };
        for index in indices {
            let result = self.read_sized(index, self.batch, || window.check());
            if let Err(e) = result
                && e != Problem::Missing
            {
                return Err(e);
            }
            poll.ports.push((index, result));
        }
        let metadata = self
            .device(&mut poll.device, &window)
            .and_then(|()| self.extra(&mut poll, &window));
        finish_poll(poll, metadata, current())
    }
}

// A device may silently ignore an optional MIB. Preserve completed IF-MIB
// rows without publishing stale or unauthenticated readings.
fn finish_poll(
    mut poll: Poll,
    metadata: Result<(), Problem>,
    current: bool,
) -> Result<Poll, Problem> {
    if !current {
        return Err(Problem::Changed);
    }
    match metadata {
        Err(Problem::Timeout) => poll.device.incomplete = true,
        other => other?,
    }
    Ok(poll)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_timeout_keeps_interfaces_but_never_bypasses_auth_or_network_change() {
        let poll = || Poll {
            device: Device::default(),
            ports: vec![(1, Ok(crate::network::snmp::tests::baseline()))],
            capped: false,
        };
        let partial = finish_poll(poll(), Err(Problem::Timeout), true).unwrap();
        assert!(partial.device.incomplete);
        assert_eq!(partial.ports.len(), 1);
        assert_eq!(
            finish_poll(poll(), Err(Problem::Timeout), false).unwrap_err(),
            Problem::Changed
        );
        assert_eq!(
            finish_poll(poll(), Err(Problem::Authentication), true).unwrap_err(),
            Problem::Authentication
        );
    }

    #[test]
    fn vlan_requires_unique_bridge_mapping_and_valid_id() {
        let bridge = BTreeMap::from([(1, 41), (2, 41), (3, 40), (8, 67), (9, 900)]);
        let pvid = BTreeMap::from([(1, 11), (2, 22), (3, 0), (8, 4094), (9, 4095)]);
        assert_eq!(
            bridge_vlans(bridge, pvid),
            BTreeMap::from([(41, None), (40, None), (67, Some(4094)), (900, None)])
        );
    }
}
