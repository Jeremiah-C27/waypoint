use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Removal {
    pub team: Team,
    pub device: String,
    pub port: String,
    pub port_active: bool,
    pub default_route: bool,
    #[cfg(not(windows))]
    pub vlans: Vec<vlans::Profile>,
}

impl Removal {
    pub fn review(uuid: &str, device: &str, port: &str) -> Result<Self, String> {
        Self::load(uuid, device, port).map(|(review, _)| review)
    }

    fn load(uuid: &str, device: &str, port: &str) -> Result<(Self, Snapshot), String> {
        let raw = raw_snapshot().map_err(|e| e.message())?;
        let snap = assemble(&raw);
        let review = Self::from_snapshot(
            &snap,
            uuid,
            device,
            port,
            #[cfg(not(windows))]
            &vlans::from_raw(&raw, &snap)?,
        )?;
        Ok((review, snap))
    }

    pub(super) fn from_snapshot(
        snap: &Snapshot,
        uuid: &str,
        device: &str,
        port: &str,
        #[cfg(not(windows))] inventory: &vlans::Inventory,
    ) -> Result<Self, String> {
        let stale = "The team or port profile changed. Refresh and review the adapter again.";
        let team = snap
            .teams
            .iter()
            .find(|t| t.uuid.as_deref() == Some(uuid))
            .ok_or(stale)?;
        let mut ports = team
            .members
            .iter()
            .filter(|m| m.port.as_deref() == Some(port));
        let selected = ports.next().filter(|m| m.device == device).ok_or(stale)?;
        if ports.next().is_some() {
            return Err(stale.into());
        }
        if team.device_conflict
            || team
                .members
                .iter()
                .any(|m| m.port_active && team.master_mismatch(m))
        {
            return Err("The saved team and current adapter assignments disagree. Refresh and review the team before removing a port.".into());
        }
        Ok(Self {
            team: team.clone(),
            device: device.into(),
            port: port.into(),
            port_active: selected.port_active,
            default_route: snap.carries_internet(team),
            #[cfg(not(windows))]
            vlans: inventory.dependents(team),
        })
    }

    pub fn minimum(&self) -> usize {
        if self.team.mode() != Mode::Lacp {
            return 1;
        }
        self.team
            .kernel
            .as_ref()
            .and_then(|k| k.min_links)
            .or_else(|| {
                self.team
                    .options
                    .extra
                    .iter()
                    .find(|(key, _)| key == "min_links")
                    .and_then(|(_, value)| value.parse().ok())
            })
            .unwrap_or(1)
            .max(1)
    }

    // A linked active-backup standby is a candidate for failover, not a confirmed path.
    pub fn remaining(&self) -> (Vec<&str>, Vec<&str>) {
        let mut live = Vec::new();
        let mut standby = Vec::new();
        if self.team.active
            && self
                .team
                .kernel
                .as_ref()
                .is_some_and(|k| k.up == Some(true) && k.mode.is_some())
        {
            for m in self.team.carrying_members() {
                if self.port_active && m.device == self.device {
                    continue;
                }
                if self.team.mode() == Mode::ActiveBackup && !m.current {
                    standby.push(m.device.as_str());
                } else {
                    live.push(m.device.as_str());
                }
            }
        }
        (live, standby)
    }

    pub fn needs_acknowledgment(&self) -> bool {
        self.remaining().0.len() < self.minimum()
    }

    pub(super) fn preflight(&self, fresh: &Self, acknowledged: bool) -> Result<(), String> {
        if self != fresh {
            return Err(
                "The team, links, route or VLANs changed. Review the removal again.".into(),
            );
        }
        if fresh.needs_acknowledgment() && !acknowledged {
            return Err("The team may lose connectivity. Confirm local access before removing this adapter.".into());
        }
        Ok(())
    }

    pub fn apply(&self, acknowledged: bool) -> Outcome {
        let device = &self.device;
        let (fresh, snap) = match Self::load(self.team.key(), device, &self.port) {
            Ok(state) => state,
            Err(e) => return Outcome::Failed(e),
        };
        if let Err(e) = self.preflight(&fresh, acknowledged) {
            return Outcome::Failed(e);
        }
        if let Err(e) = delete(&self.port) {
            return Outcome::Failed(format!("Could not remove {device}: {e}"));
        }
        if !self.port_active {
            return Outcome::Done(format!(
                "Removed the saved port for {device} from {}",
                self.team.name
            ));
        }
        let removed = format!("Removed {device} from {}", self.team.name);
        match restore(&snap, device, None) {
            Ok(()) => Outcome::Done(removed),
            Err(e) => Outcome::Failed(format!("{removed}. {e}")),
        }
    }
}
