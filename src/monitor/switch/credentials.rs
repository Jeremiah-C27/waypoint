//! The desktop keyring is the only backend. Manual logins are never
//! used as a fallback for a switch picked from UniFi inventory.
use super::{Login, Profile};
use keyring::Entry;
use std::net::Ipv4Addr;
use zeroize::Zeroizing;

const UNAVAILABLE: &str = "Unlock the system keyring and try again.";
const INVALID: &str =
    "The saved switch login is invalid. Forget it and enter the credentials again.";

pub const MISSING: &str = "No login saved for this switch and profile.";

pub struct Save {
    pub slot: Slot,
    pub cable: bool,
}

impl Save {
    pub fn run(self, login: &mut Login) -> Result<(), &'static str> {
        self.save_with(login, Slot::save)
    }

    pub(crate) fn save_with(
        self,
        login: &mut Login,
        save: impl FnOnce(&Slot, &Login) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        // Cable matches expire. Keep the live selection and never persist it
        // as an explicit choice, even when saving before monitoring starts.
        if !self.cable {
            return save(&self.slot, login);
        }
        let indices = std::mem::take(&mut login.indices);
        let result = save(&self.slot, login);
        login.indices = indices;
        result
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Slot {
    Manual,
    Site {
        key: String,
        ip: Ipv4Addr,
        device_key: String,
    },
    Managed {
        key: String,
        ip: Ipv4Addr,
        profile: Profile,
    },
}
impl Slot {
    fn entry(&self) -> Result<Entry, &'static str> {
        match self {
            Self::Site { key, .. } => Entry::new("com.astra.waypoint.snmp.site.v3", key),
            Self::Manual => Entry::new("com.astra.waypoint.snmp.v1", "managed-switch"),
            Self::Managed { key, .. } => Entry::new("com.astra.waypoint.snmp.v2", key),
        }
        .map_err(|_| UNAVAILABLE)
    }
    fn check(&self, login: &Login) -> Result<(), &'static str> {
        let endpoint = login.endpoint().map_err(|_| INVALID)?;
        login.selection().map_err(|_| INVALID)?;
        if let Self::Site { ip, .. } = self
            && (endpoint.ip() != *ip || login.profile != Profile::UniFi)
        {
            return Err("The address or profile changed. Select the UniFi device again.");
        }
        if let Self::Managed { ip, profile, .. } = self
            && (endpoint.ip() != *ip || login.profile != *profile)
        {
            return Err("The saved address or profile does not match this switch.");
        }
        Ok(())
    }
    fn save(&self, login: &Login) -> Result<(), &'static str> {
        self.check(login)?;
        let entry = self.entry()?;
        if matches!(self, Self::Site { .. }) {
            // Only share authentication settings. Never copy an IP or port selection between devices.
            let mut shared = Login::default();
            shared.profile = Profile::UniFi;
            shared.username.clone_from(&login.username);
            shared.auth.clone_from(&login.auth);
            shared.port.clone_from(&login.port);
            store(&entry, &shared)?;
            let restored = decode(&entry)?;
            if restored.username != shared.username
                || restored.auth != shared.auth
                || restored.port != shared.port
                || !restored.address.is_empty()
                || !restored.indices.is_empty()
                || restored.profile != shared.profile
            {
                return Err("Could not verify the saved site login. Check the system keyring.");
            }
            return Ok(());
        }
        store(&entry, login)?;
        let restored = read(&entry)?;
        if login.address != restored.address
            || login.port != restored.port
            || login.profile != restored.profile
            || login.username != restored.username
            || login.auth != restored.auth
            || login.privacy != restored.privacy
            || login.indices != restored.indices
        {
            return Err("Could not verify the saved login. Check the system keyring.");
        }
        Ok(())
    }
    pub fn load(&self) -> Result<Login, &'static str> {
        let login = if let Self::Site { ip, device_key, .. } = self {
            match decode(&self.entry()?) {
                Ok(mut row) => {
                    if !row.address.is_empty()
                        || !row.indices.is_empty()
                        || row.profile != Profile::UniFi
                    {
                        return Err(INVALID);
                    }
                    row.address = ip.to_string();
                    row
                }
                Err(MISSING) => {
                    return Self::Managed {
                        key: device_key.clone(),
                        ip: *ip,
                        profile: Profile::UniFi,
                    }
                    .load();
                }
                Err(e) => return Err(e),
            }
        } else {
            read(&self.entry()?)?
        };
        self.check(&login)?;
        Ok(login)
    }
    pub fn forget(&self) -> Result<(), &'static str> {
        if let Self::Site { device_key, ip, .. } = self {
            Self::Managed {
                key: device_key.clone(),
                ip: *ip,
                profile: Profile::UniFi,
            }
            .forget()?;
        }
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            _ => Err(UNAVAILABLE),
        }
    }
}

fn store(entry: &Entry, login: &Login) -> Result<(), &'static str> {
    let encoded = Zeroizing::new(serde_json::to_vec(login).map_err(|_| INVALID)?);
    entry
        .set_secret(&encoded)
        .map_err(|_| "The switch login could not be saved. Unlock the system keyring and retry.")
}

fn decode(entry: &Entry) -> Result<Login, &'static str> {
    let data = Zeroizing::new(entry.get_secret().map_err(|e| match e {
        keyring::Error::NoEntry => MISSING,
        _ => UNAVAILABLE,
    })?);
    serde_json::from_slice(&data).map_err(|_| INVALID)
}
fn read(entry: &Entry) -> Result<Login, &'static str> {
    let login = decode(entry)?;
    login
        .endpoint()
        .and_then(|_| login.selection())
        .map_err(|_| INVALID)?;
    Ok(login)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires an unlocked disposable Secret Service"]
    fn switch_keyring_roundtrip() {
        let entry = Entry::new(
            "com.astra.waypoint.test.snmp",
            &format!("test-{}", std::process::id()),
        )
        .unwrap();
        let mut form = Login::default();
        form.address = "192.0.2.1".into();
        form.username = "example".into();
        form.indices = "2,3".into();
        form.auth = "authentication fixture".into();
        form.privacy = "privacy fixture".into();
        store(&entry, &form).unwrap();
        let restored = read(&entry).unwrap();
        entry.delete_credential().unwrap();
        assert!(form.auth == restored.auth && form.privacy == restored.privacy);
        assert_eq!(restored.indices().unwrap(), vec![2, 3]);
        assert!(read(&entry).is_err());
        form.indices.clear();
        form.privacy.clear();
        form.profile = crate::network::snmp::Profile::UniFi;
        store(&entry, &form).unwrap();
        let restored = read(&entry).unwrap();
        entry.delete_credential().unwrap();
        assert_eq!(form.profile, restored.profile);
        assert!(restored.auth == form.auth && restored.privacy.is_empty());
        assert!(restored.selection().unwrap().is_empty());
    }

    #[test]
    #[ignore = "requires a disposable system keyring"]
    fn scoped_switch_keyring_roundtrip() {
        let slot = |name: &str| Slot::Managed {
            key: format!("test-{}-{name}", std::process::id()),
            ip: "10.44.0.1".parse().unwrap(),
            profile: Profile::UniFi,
        };
        let (a, b) = (slot("east"), slot("west"));
        let mut login = Login::default();
        login.profile = Profile::UniFi;
        login.address = "10.44.0.1".into();
        login.username = "example".into();
        login.auth = "east fixture".into();
        a.save(&login).unwrap();
        login.auth = "west fixture".into();
        b.save(&login).unwrap();
        login.address = "10.44.0.2".into();
        assert!(a.save(&login).is_err());
        assert!(a.load().unwrap().auth == "east fixture");
        a.forget().unwrap();
        assert!(matches!(a.load(), Err(MISSING)));
        assert!(b.load().unwrap().auth == "west fixture");
        b.forget().unwrap();
    }

    #[test]
    #[ignore = "requires a disposable system keyring"]
    fn site_switch_keyring_roundtrip() {
        let site = |name: &str, last: u8| Slot::Site {
            key: format!("test-{}-{name}", std::process::id()),
            ip: Ipv4Addr::new(10, 0, 0, last),
            device_key: format!("test-{}-{name}-{last}", std::process::id()),
        };
        let (first, second, other) = (site("lab", 1), site("lab", 2), site("separate", 1));
        let mut form = Login::default();
        form.profile = Profile::UniFi;
        form.address = "10.0.0.1".into();
        form.indices = "42".into();
        form.auth = "test-fixture".into();
        form.username = "test-reader".into();
        first.save(&form).unwrap();
        let restored = second.load().unwrap();
        assert_eq!(restored.address, "10.0.0.2");
        assert!(
            restored.auth == form.auth
                && restored.username == form.username
                && restored.indices.is_empty()
        );
        assert!(second.save(&form).is_err());
        assert!(matches!(other.load(), Err(MISSING)));
        second.forget().unwrap();
        assert!(matches!(first.load(), Err(MISSING)));
    }
}
