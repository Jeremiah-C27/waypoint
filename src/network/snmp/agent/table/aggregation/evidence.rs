//! Validate memberships across the whole switch before exposing them to
//! the map, cable finder, or VLAN decoder. A one-port poll still has to
//! account for the other members of the requested port's group.
use super::*;

#[derive(Default)]
pub(super) struct Evidence {
    physical: BTreeSet<u32>,
    up: BTreeSet<u32>,
    individual_ports: BTreeSet<u32>,
    individual_groups: BTreeSet<u32>,
    systems: BTreeMap<u32, [u8; 6]>,
    local_keys: BTreeMap<u32, u32>,
    remote_keys: BTreeMap<u32, u32>,
}

fn partner_id(value: Value<'_>) -> Option<[u8; 6]> {
    if let Value::OctetString(bytes) = value {
        bytes.try_into().ok()
    } else {
        None
    }
}

fn disagree<T: Ord>(values: &BTreeMap<u32, T>, ports: &[u32]) -> bool {
    let mut seen = ports.iter().filter_map(|index| values.get(index));
    seen.next()
        .is_some_and(|first| seen.any(|other| other != first))
}

impl Groups {
    pub(super) fn classify(&mut self, port: &Port) {
        if port.is_aggregate() {
            self.aggregates.insert(port.index);
        } else if port.is_physical() {
            self.evidence.physical.insert(port.index);
            if port.is_up() {
                self.evidence.up.insert(port.index);
            }
        }
    }

    fn check_members(&self, members: &[u32]) -> Option<LagNotice> {
        if members.len() < 2 {
            return Some(LagNotice::SingleMember);
        }
        // Defaulted or down links may still advertise cached or configured
        // partner values. Compare only current, synchronized links. A stack
        // or multi-chassis peer can legitimately share one System ID.
        let active = members
            .iter()
            .copied()
            .filter(|p| self.evidence.up.contains(p) && self.ports[p].synchronized())
            .collect::<Vec<_>>();
        if disagree(&self.evidence.systems, &active) {
            return Some(LagNotice::PeerMismatch);
        }
        // Each key is local to its own system. Never compare local to remote.
        if disagree(&self.evidence.local_keys, &active)
            || disagree(&self.evidence.remote_keys, &active)
        {
            return Some(LagNotice::KeyMismatch);
        }
        None
    }

    pub(super) fn publish(mut self, poll: &mut Poll) {
        let mut members = BTreeMap::<u32, Vec<u32>>::new();
        let mut rejected = BTreeMap::new();
        for (&port, lag) in &mut self.ports {
            let Some(group) = lag.group else { continue };
            if !self.evidence.physical.contains(&port) {
                continue;
            }
            if self.evidence.individual_groups.contains(&group) {
                if self.aggregates.contains(&group) {
                    rejected.insert(group, LagNotice::Individual);
                }
                rejected.insert(port, LagNotice::Individual);
            } else if self.evidence.individual_ports.contains(&port) {
                rejected.insert(port, LagNotice::Individual);
            } else if !self.aggregates.contains(&group) {
                rejected.insert(port, LagNotice::InvalidParent);
            } else {
                lag.no_partner = self.evidence.systems.get(&port) == Some(&[0; 6]);
                members.entry(group).or_default().push(port);
            }
        }
        members.retain(|group, indices| {
            if let Some(reason) = self.check_members(indices) {
                rejected.insert(*group, reason);
                for port in indices {
                    rejected.insert(*port, reason);
                }
                false
            } else {
                for port in indices.iter() {
                    if let Some(lag) = self.ports.get_mut(port) {
                        lag.member_count = indices.len();
                    }
                }
                true
            }
        });

        for (index, entry) in &mut poll.ports {
            let Ok(port) = entry else { continue };
            let mut lag = self.ports.remove(index).unwrap_or_default();
            if let Some(reason) = rejected.remove(index) {
                lag = Aggregation {
                    notice: Some(reason),
                    ..Default::default()
                };
            } else if self.evidence.physical.contains(index) {
                if lag.group.is_none() && lag.notice.is_none() {
                    if self.evidence.individual_ports.contains(index) {
                        lag.notice = Some(LagNotice::Individual);
                    } else if self
                        .selected
                        .get(index)
                        .is_some_and(|id| *id != 0 && id != index)
                    {
                        lag.notice = Some(LagNotice::SelectedOnly);
                    }
                }
            } else {
                lag = Aggregation::default();
            }
            port.details.lag = lag;
            port.details.lag_members = members.remove(index).unwrap_or_default();
        }
    }
}

impl Session {
    pub(super) fn validate_lags(
        &mut self,
        groups: &mut Groups,
        known: &BTreeSet<u32>,
        window: &Window<'_>,
    ) -> Result<(), Problem> {
        // Global tables may point at a physical interface, an unrelated VLAN
        // or an absent interface. Check the parent and siblings even when
        // only one member is being watched. Bound all extra reads.
        let relevant = groups
            .ports
            .iter()
            .filter_map(|(port, lag)| {
                lag.group
                    .filter(|group| known.contains(port) || known.contains(group))
            })
            .collect::<BTreeSet<_>>();
        if relevant.is_empty() {
            return Ok(());
        }
        let siblings = groups.ports.iter().filter_map(|(index, lag)| {
            lag.group
                .filter(|group| relevant.contains(group))
                .map(|_| index)
        });
        let missing = relevant
            .iter()
            .chain(siblings)
            .filter(|index| !known.contains(index) && !groups.aggregates.contains(index))
            .take(32)
            .copied()
            .collect::<Vec<_>>();
        for index in missing {
            match self.read_sized(index, self.batch, || window.check()) {
                Ok(port) => groups.classify(&port),
                Err(Problem::Missing | Problem::Denied | Problem::Format) => {}
                Err(problem) => return Err(problem),
            }
        }
        // An aggregator can represent an individual link. A positive
        // capability flag by itself never establishes membership.
        const GROUP_MODE: &[u64] = &[1, 2, 840, 10006, 300, 43, 1, 1, 1, 1, 5];
        const PORT_MODE: &[u64] = &[1, 2, 840, 10006, 300, 43, 1, 2, 1, 1, 24];
        const LOCAL_KEY: &[u64] = &[1, 2, 840, 10006, 300, 43, 1, 2, 1, 1, 5];
        const REMOTE_SYSTEM: &[u64] = &[1, 2, 840, 10006, 300, 43, 1, 2, 1, 1, 9];
        const REMOTE_KEY: &[u64] = &[1, 2, 840, 10006, 300, 43, 1, 2, 1, 1, 11];
        let e = &mut groups.evidence;
        for (column, individual) in [
            (GROUP_MODE, &mut e.individual_groups),
            (PORT_MODE, &mut e.individual_ports),
        ] {
            let (flags, _) = optional(self.walk(column, window, number))?;
            individual.extend(
                flags
                    .into_iter()
                    .filter_map(|(index, flag)| (flag == 2).then_some(index)),
            );
        }
        if groups
            .ports
            .values()
            .any(|lag| lag.group.is_some() && lag.synchronized())
        {
            e.systems = optional(self.walk(REMOTE_SYSTEM, window, partner_id))?.0;
            e.local_keys = optional(self.walk(LOCAL_KEY, window, number))?.0;
            e.remote_keys = optional(self.walk(REMOTE_KEY, window, number))?.0;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Groups, Poll) {
        // The parent can precede both members in ifIndex order.
        let mut groups = Groups::default();
        let mut poll = Poll {
            device: Device::default(),
            ports: Vec::new(),
            capped: false,
        };
        for index in [10, 19, 20] {
            let mut p = crate::network::snmp::tests::baseline();
            p.index = index;
            p.name = format!("0/{index}");
            p.details.kind = Some(if index == 10 { 161 } else { 6 });
            groups.classify(&p);
            poll.ports.push((index, Ok(p)));
        }
        for jack in [19, 20] {
            groups.record(jack, 10, LagSource::Attached, false);
            let lag = groups.ports.get_mut(&jack).unwrap();
            lag.actor = Some(0xbc);
            lag.partner = Some(0x3c);
            groups.evidence.systems.insert(jack, [2, 1, 2, 3, 4, 5]);
            groups.evidence.local_keys.insert(jack, 8);
            groups.evidence.remote_keys.insert(jack, 39);
        }
        (groups, poll)
    }

    #[test]
    fn a_second_report_of_the_same_jack_or_a_vlan_is_not_a_second_member() {
        let (mut groups, mut poll) = pair();
        groups.record(19, 10, LagSource::FastPath, false);
        groups.evidence.physical.remove(&20);
        poll.ports[2].1.as_mut().unwrap().details.kind = Some(135);
        groups.publish(&mut poll);
        for (_, entry) in poll.ports {
            let port = entry.unwrap();
            assert_eq!(port.lag_index(), None);
            assert!(!port.lacp_forwarding());
            assert_eq!(port.details.lag.member_count, 0);
        }
    }

    #[test]
    fn keys_must_agree_within_each_system_and_can_differ_across_systems() {
        for mismatch in [false, true] {
            let (mut groups, mut poll) = pair();
            if mismatch {
                groups.evidence.local_keys.insert(20, 9);
            }
            groups.publish(&mut poll);
            let parent = poll.ports[0].1.as_ref().unwrap();
            assert_eq!(parent.lag_index(), (!mismatch).then_some(10));
            for (_, entry) in &poll.ports[1..] {
                let port = entry.as_ref().unwrap();
                assert_eq!(port.lacp_forwarding(), !mismatch);
                assert_eq!(port.details.lag.member_count, if mismatch { 0 } else { 2 });
                assert_eq!(
                    port.details.lag.notice,
                    mismatch.then_some(LagNotice::KeyMismatch)
                );
            }
        }
    }

    #[test]
    fn absent_or_stale_partner_preserves_the_pair_but_cannot_confirm_forwarding() {
        for scenario in ["unknown", "down", "expired", "detached"] {
            let (mut groups, mut poll) = pair();
            groups.evidence.systems.insert(20, [2, 5, 4, 3, 2, 1]);
            groups.evidence.remote_keys.insert(20, 41);
            match scenario {
                "unknown" => {
                    groups.evidence.systems.insert(20, [0; 6]);
                }
                "down" => {
                    groups.evidence.up.remove(&20);
                    poll.ports[2].1.as_mut().unwrap().oper = Some(2);
                }
                "expired" => groups.ports.get_mut(&20).unwrap().partner = Some(0x3d),
                "detached" => groups.ports.get_mut(&20).unwrap().inactive = true,
                _ => unreachable!(),
            }
            groups.publish(&mut poll);
            assert_eq!(
                poll.ports[0].1.as_ref().unwrap().details.lag_members,
                [19, 20],
                "{scenario}"
            );
            assert!(
                poll.ports[1].1.as_ref().unwrap().lacp_forwarding(),
                "{scenario}"
            );
            let other = poll.ports[2].1.as_ref().unwrap();
            assert_eq!(other.lag_index(), Some(10));
            assert!(!other.lacp_forwarding(), "{scenario}");
        }
    }
}
