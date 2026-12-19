//! Observations, not switch configuration writes. IEEE 802.1Q membership is
//! independent of 802.1AX aggregation. A PVID by itself cannot tell the two
//! types of switch ports apart.
use super::Details;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Membership {
    pub tagged: Vec<u16>,
    pub untagged: Vec<u16>,
    pub reported: usize,
    pub complete: bool,
    pub configured: bool,
    pub via_group: Option<u32>,
}

impl Membership {
    pub fn all_reported(&self) -> bool {
        self.complete
            && !self.tagged.is_empty()
            && self.tagged.len() + self.untagged.len() == self.reported
    }
    pub fn contains(&self, id: u16) -> bool {
        self.tagged.contains(&id) || self.untagged.contains(&id)
    }
}

impl Details {
    pub fn mode(&self) -> Option<&'static str> {
        if !self.vlans.tagged.is_empty() {
            return Some("Trunk");
        }
        if let [native] = self.vlans.untagged.as_slice()
            && self.vlans.complete
            && self.pvid == Some(*native)
        {
            return Some("Access");
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Aggregation {
    pub group: Option<u32>,
    /// Includes confirmed siblings outside a selected-port poll.
    pub member_count: usize,
    pub source: Option<LagSource>,
    pub inactive: bool,
    pub notice: Option<LagNotice>,
    pub no_partner: bool,
    pub actor: Option<u8>,
    pub partner: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LagSource {
    Attached,
    MemberList,
    FastPath,
    FastPathIndex,
    Stack,
}

impl LagSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Attached => "IEEE attached aggregator",
            Self::MemberList => "IEEE member list",
            Self::FastPath => "FASTPATH port status",
            Self::FastPathIndex => "FASTPATH member index",
            Self::Stack => "IF-MIB interface stack",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LagNotice {
    Individual,
    SelectedOnly,
    SingleMember,
    InvalidParent,
    Conflict,
    PeerMismatch,
    KeyMismatch,
}

impl LagNotice {
    pub fn conflict(self) -> bool {
        matches!(
            self,
            Self::Conflict | Self::PeerMismatch | Self::KeyMismatch | Self::InvalidParent
        )
    }

    pub fn explanation(self) -> &'static str {
        match self {
            Self::Individual => {
                "The switch reports an individual link. This port is excluded from aggregation."
            }
            Self::SelectedOnly => {
                "The port selected an aggregator. SNMP did not confirm membership."
            }
            Self::SingleMember => {
                "SNMP identified only one physical member. A second distinct member is needed to confirm a group."
            }
            Self::InvalidParent => {
                "The reported group ID did not identify a logical aggregate interface."
            }
            Self::Conflict => {
                "SNMP reports conflicting interface assignments. Refresh to check membership again."
            }
            Self::PeerMismatch => {
                "The links report different LACP partner systems. Check the remote switches and port assignments."
            }
            Self::KeyMismatch => {
                "The links report different LACP keys on the same side. Check each switch’s port assignments."
            }
        }
    }
}

// FASTPATH can report ifType other(1), ifName 3/1 and ifDescr
// "Link Aggregate 1". An operator's ifAlias is never proof of a group.
pub(super) fn aggregate_label(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    [
        "link aggregate",
        "port-channel",
        "port channel",
        "portchannel",
        "lag",
        "po",
        "bond",
    ]
    .iter()
    .any(|prefix| {
        name.strip_prefix(prefix).is_some_and(|tail| {
            let suffix = tail.trim_start();
            !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
        })
    })
}

// IEEE8023-LAG-MIB LacpState is an SMI BITS value, MSB first. A static
// aggregation can have an attached aggregator and synchronized links too.
impl Aggregation {
    const ACTIVE: u8 = 0x80;
    const AGGREGATABLE: u8 = 0x20;
    const SYNCHRONIZED: u8 = 0x10;
    const COLLECT_DISTRIBUTE: u8 = 0x0c;
    const DEFAULTED_OR_EXPIRED: u8 = 0x03;

    pub fn lacp(self) -> bool {
        if self.group.is_none() || self.notice.is_some() {
            return false;
        }
        let Some(actor) = self.actor else {
            return false;
        };
        actor & Self::AGGREGATABLE != 0
            && (actor & Self::ACTIVE != 0
                || (actor & Self::DEFAULTED_OR_EXPIRED == 0
                    && self.partner.is_some_and(|peer| {
                        peer & Self::ACTIVE != 0
                            && peer & Self::AGGREGATABLE != 0
                            && peer & Self::DEFAULTED_OR_EXPIRED == 0
                    })))
    }

    pub(super) fn synchronized(self) -> bool {
        let needed = Self::AGGREGATABLE | Self::SYNCHRONIZED;
        !self.inactive
            && !self.no_partner
            && [self.actor, self.partner].into_iter().all(|flags| {
                flags.is_some_and(|state| state & (needed | Self::DEFAULTED_OR_EXPIRED) == needed)
            })
    }

    pub fn forwarding(self) -> bool {
        self.lacp()
            && self.synchronized()
            && self
                .actor
                .is_some_and(|state| state & Self::COLLECT_DISTRIBUTE == Self::COLLECT_DISTRIBUTE)
    }

    pub fn caption(self) -> Option<&'static str> {
        if let Some(notice) = self.notice {
            return match notice {
                LagNotice::PeerMismatch => Some("Check peers"),
                LagNotice::KeyMismatch => Some("Check keys"),
                LagNotice::Conflict | LagNotice::InvalidParent => Some("Check group"),
                _ => None,
            };
        }
        if self.forwarding() {
            Some("LACP")
        } else if self.lacp() {
            Some("LACP waiting")
        } else if self.inactive {
            Some("LAG inactive")
        } else if self.group.is_some() {
            Some("LAG")
        } else {
            None
        }
    }
}

fn slot_and_port(name: &str) -> bool {
    let Some((prefix, number)) = name.trim().rsplit_once('/') else {
        return false;
    };
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit());
    numeric(number)
        && number.parse::<u16>().is_ok_and(|n| n > 0)
        && prefix.split('/').count() <= 2
        && prefix.split('/').all(numeric)
}

impl super::Port {
    pub fn is_physical(&self) -> bool {
        if self.is_aggregate() {
            return false;
        }
        match self.details.kind {
            Some(24 | 53 | 71 | 131 | 135 | 136 | 161 | 209) => false,
            // Some switches omit ifConnectorPresent even on numbered front ports.
            None | Some(6 | 62 | 69 | 117) if slot_and_port(self.label()) => true,
            kind => self
                .details
                .connector
                .unwrap_or(matches!(kind, Some(6 | 62 | 69 | 117))),
        }
    }

    pub fn is_aggregate(&self) -> bool {
        self.details.kind == Some(161)
            || !self.details.lag_members.is_empty()
            || (matches!(self.details.kind, None | Some(1 | 6 | 53))
                && self.details.connector != Some(true)
                && (aggregate_label(&self.description) || aggregate_label(&self.name)))
    }

    pub fn lag_index(&self) -> Option<u32> {
        if self.is_aggregate() {
            (self.details.lag_members.len() >= 2).then_some(self.index)
        } else {
            self.details.lag.group
        }
    }

    pub fn unconfirmed_slot(&self) -> bool {
        self.is_aggregate() && self.details.lag_members.len() < 2
    }

    pub fn lacp_forwarding(&self) -> bool {
        self.is_up() && self.details.lag.forwarding()
    }

    pub fn aggregation(&self) -> Option<&'static str> {
        if self.details.lag.notice.is_some() {
            return self.details.lag.caption();
        }
        if self.is_aggregate() {
            return self.lag_index().map(|_| "LAG");
        }
        if self.details.lag.lacp() && !self.is_up() {
            if self.admin == Some(2) || matches!(self.oper, Some(2 | 6 | 7)) {
                return Some("LACP down");
            }
            return Some("LACP waiting");
        }
        self.details.lag.caption()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguish_trunk_from_pvid_and_partial_data() {
        let mut d = Details {
            pvid: Some(10),
            ..Default::default()
        };
        assert_eq!(d.mode(), None);
        d.vlans.untagged.push(10);
        assert_eq!(d.mode(), None);
        d.vlans.complete = true;
        d.vlans.reported = 3;
        assert_eq!(d.mode(), Some("Access"));
        d.vlans.tagged = vec![20, 30];
        assert_eq!(d.mode(), Some("Trunk"));
        assert!(d.vlans.all_reported());
        d.vlans.complete = false;
        assert!(!d.vlans.all_reported());
        assert_eq!(d.mode(), Some("Trunk"));
    }
    #[test]
    fn group_id_alone_is_not_lacp_and_expired_links_are_not_forwarding() {
        let mut l = Aggregation {
            group: Some(20),
            ..Default::default()
        };
        assert_eq!(l.caption(), Some("LAG"));
        l.actor = Some(0x3c);
        l.partner = Some(0xbc);
        assert!(l.forwarding()); // passive side of an active exchange
        l.actor = Some(0xbd);
        assert!(l.lacp());
        assert!(!l.forwarding());
        l.actor = Some(0xbc);
        l.partner = Some(0x02);
        assert!(!l.forwarding());
        l.partner = None;
        assert!(!l.forwarding());
        l.partner = Some(0x3c);
        l.no_partner = true;
        assert!(!l.forwarding());
        l.no_partner = false;
        assert!(l.forwarding());
        l.group = None;
        assert!(!l.forwarding());
        assert!(!l.lacp());
        assert_eq!(l.caption(), None);
    }
}
