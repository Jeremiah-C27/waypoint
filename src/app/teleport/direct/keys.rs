//! Only account-specific slot numbers go in settings. Windows Credential
//! Manager or Secret Service holds each opted-in API key independently.
use super::{Job, Zeroizing};
use crate::{config, network::teleport::direct::inventory::SLOTS};
use keyring::Entry;
use std::collections::VecDeque;

const LOCKED: &str = "Unlock the system keyring to use saved Site Manager keys.";
const INDEX: &str = "Waypoint couldn’t read or update the saved Site Manager key list.";
const MISSING: &str = "A saved Site Manager key is unavailable. Unlock the keyring or forget that key and add it again.";
const INVALID: &str =
    "This key cannot be saved in the system keyring. It is available for this session.";

pub(super) type Secret = (u8, Zeroizing<String>);

#[derive(Default)]
struct Loaded {
    slots: Vec<u8>,
    queue: VecDeque<Secret>,
    problem: Option<&'static str>,
}

enum ResultKind {
    Loaded(Loaded),
    Saved(u8),
    Removed(u8),
}

#[derive(Default)]
pub(super) struct Keys {
    pub(super) slots: Vec<u8>,
    pub(super) problem: Option<&'static str>,
    pub(super) remember: bool,
    queue: VecDeque<Secret>,
    task: Job<Result<ResultKind, &'static str>>,
}

fn index(subject: &str) -> Result<String, &'static str> {
    if subject.len() != 64 || !subject.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(INDEX);
    }
    Ok(format!("unifi-{subject}.json"))
}

fn entry(subject: &str, slot: u8) -> Result<Entry, &'static str> {
    index(subject)?;
    if slot >= SLOTS {
        return Err(INDEX);
    }
    Entry::new("com.astra.waypoint.unifi.v1", &format!("{subject}-{slot}")).map_err(|_| LOCKED)
}

fn slots(subject: &str) -> Result<Vec<u8>, &'static str> {
    let mut list: Vec<u8> = config::load_json(&index(subject)?).map_err(|_| INDEX)?;
    if list.len() > usize::from(SLOTS) || list.iter().any(|&slot| slot >= SLOTS) {
        return Err(INDEX);
    }
    list.sort_unstable();
    list.dedup();
    Ok(list)
}

fn valid(key: &str) -> bool {
    !key.is_empty() && key.len() <= 4096 && key.bytes().all(|b| b.is_ascii_graphic())
}

fn read(entry: &Entry) -> Result<Zeroizing<String>, &'static str> {
    let key = Zeroizing::new(entry.get_secret().map_err(|_| MISSING)?);
    let value = std::str::from_utf8(&key).map_err(|_| MISSING)?;
    if !valid(value) {
        return Err(MISSING);
    }
    Ok(Zeroizing::new(value.to_owned()))
}

fn save(subject: &str, slot: u8, key: &str) -> Result<ResultKind, &'static str> {
    let file = index(subject)?;
    let mut list = slots(subject)?;
    if list.contains(&slot) {
        return Err("That key slot is already saved. Reopen Direct to sync your keys.");
    }
    if !valid(key) {
        return Err(INVALID);
    }
    let store = entry(subject, slot)?;
    store.set_secret(key.as_bytes()).map_err(|_| INVALID)?;
    if !read(&store).is_ok_and(|stored| stored.as_str() == key) {
        let _ = store.delete_credential();
        return Err(INVALID);
    }
    list.push(slot);
    if config::save_json(&file, &list).is_err() {
        let _ = store.delete_credential();
        return Err(INDEX);
    }
    Ok(ResultKind::Saved(slot))
}

fn forget(subject: &str, slot: u8) -> Result<ResultKind, &'static str> {
    let file = index(subject)?;
    let mut list = slots(subject)?;
    match entry(subject, slot)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {}
        Err(_) => {
            return Err(
                "The saved key could not be removed. Unlock your keyring and choose Forget again.",
            );
        }
    }
    list.retain(|&s| s != slot);
    config::save_json(&file, &list).map_err(|_| INDEX)?;
    Ok(ResultKind::Removed(slot))
}

impl Keys {
    pub(super) fn load(&mut self, subject: String) {
        if subject.is_empty() {
            return;
        }
        self.task.start(move || {
            let mut loaded = Loaded {
                slots: slots(&subject)?,
                ..Loaded::default()
            };
            for &slot in &loaded.slots {
                match entry(&subject, slot).and_then(|e| read(&e)) {
                    Ok(key) => loaded.queue.push_back((slot, key)),
                    Err(e) => loaded.problem = Some(e),
                }
            }
            Ok(ResultKind::Loaded(loaded))
        });
    }

    pub(super) fn save(&mut self, subject: String, (slot, key): Secret) {
        self.task.start(move || save(&subject, slot, &key));
    }

    pub(super) fn forget(&mut self, subject: String, slot: u8) {
        if self.slots.contains(&slot) {
            self.task.start(move || forget(&subject, slot));
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.task.busy() || !self.queue.is_empty()
    }

    pub(super) fn poll(&mut self) -> Option<Secret> {
        if let Some(result) = self.task.poll() {
            match result {
                Ok(ResultKind::Loaded(loaded)) => {
                    self.slots = loaded.slots;
                    self.queue = loaded.queue;
                    self.problem = loaded.problem;
                }
                Ok(ResultKind::Saved(slot)) => {
                    self.slots.push(slot);
                    self.problem = None;
                }
                Ok(ResultKind::Removed(slot)) => {
                    self.slots.retain(|&s| s != slot);
                    self.problem = None;
                }
                Err(e) => self.problem = Some(e),
            }
        }
        self.queue.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyring_is_scoped_by_authenticated_subject_and_slot() {
        assert!(index("").is_err());
        assert!(index(&".".repeat(64)).is_err());
        assert_ne!(
            index(&"a".repeat(64)).unwrap(),
            index(&"b".repeat(64)).unwrap()
        );
        assert!(entry(&"a".repeat(64), SLOTS).is_err());
        assert!(valid("fixture-only"));
        assert!(!valid("invalid\nkey"));
        assert!(!valid(&"x".repeat(4097)));
    }

    #[test]
    #[ignore = "requires a disposable configuration directory and unlocked system keyring"]
    fn unifi_inventory_keyring_roundtrip() {
        let subject = "a".repeat(64);
        let other = "b".repeat(64);
        assert!(save(&subject, 0, "test-first").is_ok());
        assert!(save(&subject, 5, "test-other").is_ok());
        assert!(save(&subject, 5, "test-replacement").is_err());
        assert!(save(&other, 0, "test-another-account").is_ok());
        assert_eq!(slots(&subject).unwrap(), vec![0, 5]);
        assert_eq!(slots(&other).unwrap(), vec![0]);
        let mut keys = Keys::default();
        keys.load(subject.clone());
        let mut seen = vec![];
        for _ in 0..200 {
            if let Some((slot, key)) = keys.poll() {
                assert_eq!(
                    key.as_str(),
                    if slot == 0 {
                        "test-first"
                    } else {
                        "test-other"
                    }
                );
                seen.push(slot)
            }
            if !keys.busy() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(seen, vec![0, 5]);
        assert!(forget(&subject, 0).is_ok());
        assert!(read(&entry(&subject, 0).unwrap()).is_err());
        assert_eq!(
            read(&entry(&other, 0).unwrap()).unwrap().as_str(),
            "test-another-account"
        );
        assert_eq!(slots(&subject).unwrap(), vec![5]);
        assert!(forget(&subject, 5).is_ok());
        assert!(forget(&other, 0).is_ok());
    }
}
