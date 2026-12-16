use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct Memory(RefCell<Option<[u8; 32]>>);
impl KeyStore for Memory {
    fn read(&self) -> Result<Option<SecretKey>> {
        Ok(self.0.borrow().map(SecretKey::new))
    }
    fn create(&self, key: &SecretKey) -> Result<()> {
        self.0.replace(Some(*key.expose()));
        Ok(())
    }
}

#[test]
fn lifecycle() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.db");
    let store = Memory::default();
    let v = Vault::open(&db, &store)?;
    let label = "synthetic canary private name";
    let profile = Profile::sample(label)?;
    let session = profile.session.expose().to_vec();
    let id = v.add(profile)?;
    drop(v);
    let disk = std::fs::read(&db).unwrap();
    for needle in [label.as_bytes(), session.as_slice()] {
        assert!(!disk.windows(needle.len()).any(|w| w == needle));
    }
    let v = Vault::open(&db, &store)?;
    assert_eq!(v.ids()?.as_slice(), std::slice::from_ref(&id));
    v.verify(&id)?;
    assert_eq!(v.read(&id, Kind::Session)?.expose(), session);
    v.replace(&id, Profile::sample("updated")?)?;
    assert_ne!(v.read(&id, Kind::Session)?.expose(), session);
    v.remove(&id)?;
    assert!(v.ids()?.is_empty());
    assert!(v.read(&id, Kind::Account).is_err());
    assert!(v.replace(&id, Profile::sample("absent")?).is_err());
    Ok(())
}

#[test]
fn missing_or_wrong_key_never_replaces_existing_vault() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.db");
    let store = Memory::default();
    let id = Vault::open(&db, &store)?.add(Profile::sample("first")?)?;
    let absent = Memory::default();
    assert!(Vault::open(&db, &absent).is_err());
    assert!(absent.0.borrow().is_none());
    absent.0.replace(Some(random()?));
    assert!(Vault::open(&db, &absent).is_err());
    Vault::open(&db, &store)?.verify(&id)
}

#[test]
fn rejects_swaps_tamper_and_partial_replacement() -> Result<()> {
    let v = Vault::open(Path::new(":memory:"), &Memory::default())?;
    let a = v.add(Profile::sample("alpha")?)?;
    let b = v.add(Profile::sample("beta")?)?;
    let mut bad = Profile::sample("invalid")?;
    bad.pairing = SecretBytes::new(Vec::new()).unwrap();
    assert!(v.replace(&a, bad).is_err());
    assert_eq!(v.read(&a, Kind::Account)?.expose(), b"alpha");
    for sql in [
        "UPDATE sites SET session=pairing WHERE id=?",
        "UPDATE sites SET session=(SELECT session FROM sites ORDER BY rowid DESC LIMIT 1) WHERE id=?",
        "UPDATE sites SET session=zeroblob(length(session)) WHERE id=?",
    ] {
        v.db.execute(sql, [&a]).unwrap();
        assert_eq!(v.verify(&a), Err(INTEGRITY));
        v.verify(&b)?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires a disposable, unlocked Secret Service session"]
fn native_roundtrip() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("native.db");
    let device = Device::named(&format!("waypoint.test.{}", std::process::id()))?;
    assert!(device.read()?.is_none());
    let id = Vault::open(&db, &device)?.add(Profile::sample("Synthetic")?)?;
    Vault::open(&db, &device)?.verify(&id)?;
    device.0.delete_credential().map_err(|_| LOCKED)?;
    assert!(Vault::open(&db, &device).is_err());
    Ok(())
}
