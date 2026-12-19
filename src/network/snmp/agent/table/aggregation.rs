//! Correlate independently indexed, optional link aggregation tables. A
//! selected aggregator is not necessarily the one forwarding traffic.
mod evidence;
use super::*;
use crate::network::snmp::{Aggregation, LagNotice, LagSource};
use std::collections::BTreeSet;

const IF_STACK: &[u64] = &[1, 3, 6, 1, 2, 1, 31, 1, 2, 1, 3];
// EdgeSwitch-SWITCHING-MIB::agentLagDetailedPortStatus.{lagIfIndex}.{portIfIndex}
const FASTPATH: &[u64] = &[1, 3, 6, 1, 4, 1, 4413, 1, 1, 1, 2, 2, 3, 1, 4];
const FASTPATH_IFINDEX: &[u64] = &[1, 3, 6, 1, 4, 1, 4413, 1, 1, 1, 2, 2, 3, 1, 2];
const MEMBERS: &[u64] = &[1, 2, 840, 10006, 300, 43, 1, 1, 2, 1, 1];
const SELECTED: &[u64] = &[1, 2, 840, 10006, 300, 43, 1, 2, 1, 1, 12];
const ATTACHED: &[u64] = &[1, 2, 840, 10006, 300, 43, 1, 2, 1, 1, 13];
const ACTOR_PORT: &[u64] = &[1, 2, 840, 10006, 300, 43, 1, 2, 1, 1, 14];
const ACTOR: &[u64] = &[1, 2, 840, 10006, 300, 43, 1, 2, 1, 1, 21];
const PARTNER: &[u64] = &[1, 2, 840, 10006, 300, 43, 1, 2, 1, 1, 23];

fn state(v: Value<'_>) -> Option<u8> {
    if let Value::OctetString([byte]) = v {
        Some(*byte)
    } else {
        None
    }
}

#[derive(Default)]
struct Groups {
    evidence: evidence::Evidence,
    ports: BTreeMap<u32, Aggregation>,
    aggregates: BTreeSet<u32>,
    detached: BTreeSet<u32>,
    selected: BTreeMap<u32, u32>,
}

impl Groups {
    fn record(&mut self, port: u32, group: u32, source: LagSource, inactive: bool) {
        if port == 0 || group == 0 || port == group || group > i32::MAX as u32 {
            return;
        }
        let lag = self.ports.entry(port).or_default();
        if lag.notice.is_some() {
            return;
        }
        if lag.group.is_some_and(|current| current != group) {
            // A reconfiguration during the walk must not join two groups.
            *lag = Aggregation {
                notice: Some(LagNotice::Conflict),
                ..Default::default()
            };
            return;
        }
        lag.group = Some(group);
        lag.source.get_or_insert(source);
        lag.inactive |= inactive || self.detached.contains(&port);
    }

    fn stack(&mut self, rows: BTreeMap<[u32; 2], u32>) {
        for ([parent, child], status) in rows {
            if status == 1 && self.aggregates.contains(&parent) && !self.aggregates.contains(&child)
            {
                self.record(child, parent, LagSource::Stack, false);
            }
        }
    }

    fn lists(&mut self, lists: BTreeMap<u32, Vec<u8>>, actors: BTreeMap<u32, u32>) {
        // dot3adAggPortListPorts is indexed by actor port number, not
        // ifIndex, front-panel label, or the Q-BRIDGE-MIB bridge port.
        let mut unique = BTreeMap::new();
        for (index, actor) in actors {
            if (1..=65535).contains(&actor) {
                unique
                    .entry(actor)
                    .and_modify(|v| *v = None)
                    .or_insert(Some(index));
            }
        }
        for (group, bits) in lists {
            for (&actor, &index) in &unique {
                if let Some(index) = index
                    && switching::member(&bits, actor) == Some(true)
                {
                    self.record(index, group, LagSource::MemberList, false);
                }
            }
        }
    }
}

impl Session {
    pub(super) fn aggregation(
        &mut self,
        poll: &mut Poll,
        window: &Window<'_>,
    ) -> Result<(), Problem> {
        let mut groups = Groups::default();
        let mut known = BTreeSet::new();
        for (index, entry) in &poll.ports {
            if let Ok(port) = entry {
                known.insert(*index);
                groups.classify(port);
            }
        }

        // Keep completed tables on a timeout from an unrelated optional
        // branch. Identity, authentication and network changes remain fatal.
        let mut read = |result: Result<(), Problem>| match result {
            Err(Problem::Timeout) => {
                poll.device.incomplete = true;
                Ok(())
            }
            other => other,
        };
        read(self.ieee_lags(&mut groups, window))?;
        if self.profile == Profile::UniFi {
            read(self.fastpath_lags(&mut groups, window))?;
        }
        read(self.stack_lags(&mut groups, &known, window))?;
        match self.validate_lags(&mut groups, &known, window) {
            Ok(()) => groups.publish(poll),
            Err(Problem::Timeout) => poll.device.incomplete = true,
            Err(problem) => return Err(problem),
        }
        Ok(())
    }

    fn ieee_lags(&mut self, groups: &mut Groups, window: &Window<'_>) -> Result<(), Problem> {
        let (attached, _) = optional(self.walk(ATTACHED, window, number))?;
        for (port, group) in attached {
            if group == 0 {
                groups.detached.insert(port);
            } else {
                groups.record(port, group, LagSource::Attached, false);
            }
        }
        let (actors, _) = optional(self.walk(ACTOR, window, state))?;
        if !actors.is_empty() {
            for (port, actor) in actors {
                groups.ports.entry(port).or_default().actor = Some(actor);
            }
            let (partners, _) = optional(self.walk(PARTNER, window, state))?;
            for (port, partner) in partners {
                groups.ports.entry(port).or_default().partner = Some(partner);
            }
        }
        if let (lists, false) = optional(self.walk(MEMBERS, window, switching::bitmap))?
            && !lists.is_empty()
            && let (actors, false) = optional(self.walk(ACTOR_PORT, window, number))?
        {
            groups.lists(lists, actors);
        }
        groups.selected = optional(self.walk(SELECTED, window, number))?.0;
        Ok(())
    }

    fn fastpath_lags(&mut self, groups: &mut Groups, window: &Window<'_>) -> Result<(), Problem> {
        let (rows, capped) =
            optional(self.walk_keyed::<2, _>(FASTPATH, window, number, TABLE_LIMIT))?;
        if capped {
            return Ok(());
        }
        for (&[group, port], &status) in &rows {
            if matches!(status, 1 | 2) {
                groups.record(port, group, LagSource::FastPath, status == 2);
            }
        }
        // Some views expose the member index but omit its operational status.
        // Confirm the column value before accepting the two OID indices.
        let (indices, capped) =
            optional(self.walk_keyed::<2, _>(FASTPATH_IFINDEX, window, number, TABLE_LIMIT))?;
        if !capped {
            for ([group, port], index) in indices {
                if index == port && !rows.contains_key(&[group, port]) {
                    groups.record(port, group, LagSource::FastPathIndex, false);
                }
            }
        }
        Ok(())
    }

    fn stack_lags(
        &mut self,
        groups: &mut Groups,
        known: &BTreeSet<u32>,
        window: &Window<'_>,
    ) -> Result<(), Problem> {
        let (mut rows, capped) =
            optional(self.walk_keyed::<2, _>(IF_STACK, window, number, TABLE_LIMIT * 8))?;
        if capped {
            return Ok(());
        }
        rows.retain(|[upper, lower], status| *status == 1 && *upper != 0 && *lower != 0);
        // Selected-port polls and cable lookups may omit the parent.
        let missing = rows
            .keys()
            .filter_map(|[upper, lower]| {
                (known.contains(lower)
                    && !known.contains(upper)
                    && !groups.aggregates.contains(upper))
                .then_some(*upper)
            })
            .collect::<BTreeSet<_>>();
        // Use exactly the same type, name, description and connector test
        // as the full map. Do not walk every interface for one cable.
        for index in missing.into_iter().take(32) {
            match self.read_sized(index, self.batch, || window.check()) {
                Ok(parent) => groups.classify(&parent),
                Err(Problem::Missing | Problem::Denied | Problem::Format) => {}
                Err(problem) => return Err(problem),
            }
        }
        groups.stack(rows);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_active_stacks_under_an_aggregate_can_identify_members() {
        let mut groups = Groups::default();
        groups.aggregates.insert(65);
        groups.stack(BTreeMap::from([
            ([0, 65], 1),
            ([65, 0], 1),
            ([65, 1], 1),
            ([65, 2], 2),
            ([70, 3], 1),
        ]));
        assert_eq!(groups.ports.keys().copied().collect::<Vec<_>>(), [1]);
        assert_eq!(groups.ports[&1].group, Some(65));
        groups.record(1, 98, LagSource::Attached, false);
        assert_eq!(groups.ports[&1].notice, Some(LagNotice::Conflict));
        assert_eq!(groups.ports[&1].group, None);
        groups.record(1, 65, LagSource::FastPath, false);
        assert!(!groups.ports[&1].forwarding());
        assert_eq!(groups.ports[&1].notice, Some(LagNotice::Conflict));
    }

    #[test]
    fn actor_numbers_must_be_unique_and_mapped_before_decoding() {
        let mut groups = Groups::default();
        groups.lists(
            BTreeMap::from([(66, vec![0x88, 0x40])]),
            BTreeMap::from([(50, 1), (2, 4), (3, 4), (51, 10), (52, 0)]),
        );
        assert_eq!(groups.ports.keys().copied().collect::<Vec<_>>(), [50, 51]);
        assert_eq!(groups.ports[&50].source, Some(LagSource::MemberList));
        assert!(!groups.ports[&51].lacp());
    }

    #[test]
    fn an_explicit_detach_overrides_activity_and_selection_cannot_override_the_stack() {
        let mut groups = Groups::default();
        groups.aggregates.insert(66);
        groups.detached.insert(19);
        groups.selected.insert(19, 67);
        groups.ports.entry(19).or_default().actor = Some(0xbc);
        groups.stack(BTreeMap::from([([66, 19], 1), ([66, 20], 1)]));
        let mut member = crate::network::snmp::tests::baseline();
        member.details.kind = Some(6);
        groups.classify(&member);
        let mut sibling = member.clone();
        sibling.index = 20;
        groups.classify(&sibling);
        let mut poll = Poll {
            device: Device::default(),
            ports: vec![(19, Ok(member))],
            capped: false,
        };
        groups.publish(&mut poll);
        let lag = poll.ports[0].1.as_ref().unwrap().details.lag;
        assert_eq!(lag.group, Some(66));
        assert!(lag.inactive);
        assert!(!lag.forwarding());
    }
}
