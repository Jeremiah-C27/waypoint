#![forbid(unsafe_code)]
#![cfg(feature = "dev-vault")]

use astra_kms_core::{SecretBytes, SecretKey};
use astra_kms_streaming::{EnvelopeIdentity, decrypt_single_shot, encrypt_single_shot};
use rusqlite::{Connection, TransactionBehavior, params};
use std::path::Path;
use zeroize::Zeroizing;

pub type Result<T> = std::result::Result<T, &'static str>;
const STORAGE: &str = "Cannot access the vault database.";
const INTEGRITY: &str = "Authentication failed. Check the vault and device key.";
const LOCKED: &str = "Unlock your OS credential store and try again.";
const CHECK: &[u8] = b"waypoint-v1";
const MAX: usize = 65536;

pub trait KeyStore {
    fn read(&self) -> Result<Option<SecretKey>>;
    fn create(&self, key: &SecretKey) -> Result<()>;
}

pub struct Device(keyring::Entry);

impl Device {
    pub fn new() -> Result<Self> {
        Self::named("waypoint.local.v1")
    }

    fn named(name: &str) -> Result<Self> {
        keyring::Entry::new(name, "desktop")
            .map(Self)
            .map_err(|_| LOCKED)
    }
}

impl KeyStore for Device {
    fn read(&self) -> Result<Option<SecretKey>> {
        match self.0.get_secret() {
            Ok(bytes) => {
                let bytes = Zeroizing::new(bytes);
                Ok(Some(SecretKey::new(
                    bytes.as_slice().try_into().map_err(|_| INTEGRITY)?,
                )))
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(LOCKED),
        }
    }
    fn create(&self, key: &SecretKey) -> Result<()> {
        self.0.set_secret(key.expose()).map_err(|_| LOCKED)
    }
}

fn random() -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| "System randomness unavailable.")?;
    Ok(bytes)
}

#[derive(Clone, Copy)]
pub enum Kind {
    Account,
    Session,
    Pairing,
    WireGuard,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Session => "session",
            Self::Pairing => "pairing",
            Self::WireGuard => "wireguard",
        }
    }
}

pub struct Profile {
    pub account: SecretBytes,
    pub session: SecretBytes,
    pub pairing: SecretBytes,
    pub wireguard: SecretKey,
}

impl Profile {
    pub fn sample(label: &str) -> Result<Self> {
        let secret = |value| SecretBytes::new(value).map_err(|_| "Value is too large.");
        Ok(Self {
            account: secret(label.as_bytes().to_vec())?,
            session: secret(random()?.to_vec())?,
            pairing: secret(random()?.to_vec())?,
            wireguard: SecretKey::new(random()?),
        })
    }
}

pub struct Vault {
    db: Connection,
    key: SecretKey,
}

fn identity(id: &str, purpose: &str) -> EnvelopeIdentity {
    EnvelopeIdentity {
        object_id: id.to_owned(),
        incarnation_id: "v1".into(),
        resource_type: "waypoint.local".into(),
        purpose: purpose.to_owned(),
    }
}

impl Vault {
    pub fn open(path: &Path, store: &impl KeyStore) -> Result<Self> {
        let mut db = Connection::open(path).map_err(|_| STORAGE)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| STORAGE)?;
        let fresh = !tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|_| STORAGE)?;
        let key = match store.read()? {
            Some(key) => key,
            None if fresh => {
                let key = SecretKey::new(random()?);
                store.create(&key)?;
                store.read()?.ok_or(LOCKED)?
            }
            None => return Err("Device key missing. Restore the original key to open this vault."),
        };
        let check = identity("vault", "check");
        if fresh {
            tx.execute_batch("CREATE TABLE manifest (id INTEGER PRIMARY KEY CHECK(id=1), proof BLOB NOT NULL);
            CREATE TABLE sites (id TEXT PRIMARY KEY NOT NULL, account BLOB NOT NULL, session BLOB NOT NULL, pairing BLOB NOT NULL, wireguard BLOB NOT NULL) STRICT;").map_err(|_|STORAGE)?;
            let proof = encrypt_single_shot(key.expose(), &check, CHECK).map_err(|_| INTEGRITY)?;
            tx.execute("INSERT INTO manifest VALUES (1, ?)", [proof])
                .map_err(|_| STORAGE)?;
        }
        let proof: Vec<u8> = tx
            .query_row(
                "SELECT proof FROM manifest WHERE id=1 AND length(proof)<256",
                [],
                |r| r.get(0),
            )
            .map_err(|_| INTEGRITY)?;
        if decrypt_single_shot(key.expose(), &check, &proof)
            .map_err(|_| INTEGRITY)?
            .as_slice()
            != CHECK
        {
            return Err(INTEGRITY);
        }
        tx.commit().map_err(|_| STORAGE)?;
        Ok(Self { db, key })
    }

    pub fn add(&self, profile: Profile) -> Result<String> {
        let id = u128::from_le_bytes(random()?[..16].try_into().unwrap());
        let id = format!("{id:032x}");
        self.write(&id, profile, false)?;
        Ok(id)
    }

    pub fn replace(&self, id: &str, profile: Profile) -> Result<()> {
        self.write(id, profile, true)
    }

    fn write(&self, id: &str, profile: Profile, replace: bool) -> Result<()> {
        let seal = |kind: Kind, value: &[u8]| {
            if value.is_empty() || value.len() > MAX {
                return Err("Invalid field length.");
            }
            encrypt_single_shot(self.key.expose(), &identity(id, kind.name()), value)
                .map_err(|_| INTEGRITY)
        };
        let sql = if replace {
            "UPDATE sites SET account=?2,session=?3,pairing=?4,wireguard=?5 WHERE id=?1"
        } else {
            "INSERT INTO sites VALUES (?1,?2,?3,?4,?5)"
        };
        let n = self
            .db
            .execute(
                sql,
                params![
                    id,
                    seal(Kind::Account, profile.account.expose())?,
                    seal(Kind::Session, profile.session.expose())?,
                    seal(Kind::Pairing, profile.pairing.expose())?,
                    seal(Kind::WireGuard, profile.wireguard.expose())?
                ],
            )
            .map_err(|_| STORAGE)?;
        if n != 1 {
            return Err("Profile no longer exists.");
        }
        Ok(())
    }

    pub fn ids(&self) -> Result<Vec<String>> {
        self.db
            .prepare("SELECT id FROM sites ORDER BY rowid")
            .map_err(|_| STORAGE)?
            .query_map([], |r| r.get(0))
            .map_err(|_| STORAGE)?
            .collect::<rusqlite::Result<_>>()
            .map_err(|_| STORAGE)
    }

    pub fn read(&self, id: &str, kind: Kind) -> Result<SecretBytes> {
        let column = kind.name();
        let sql = format!("SELECT {column} FROM sites WHERE id=? AND length({column})<=65600");
        let blob: Vec<u8> = self
            .db
            .query_row(&sql, [id], |r| r.get(0))
            .map_err(|_| STORAGE)?;
        let mut plain = decrypt_single_shot(self.key.expose(), &identity(id, column), &blob)
            .map_err(|_| INTEGRITY)?;
        SecretBytes::new(std::mem::take(&mut *plain)).map_err(|_| INTEGRITY)
    }

    pub fn verify(&self, id: &str) -> Result<()> {
        for k in [Kind::Account, Kind::Session, Kind::Pairing, Kind::WireGuard] {
            self.read(id, k)?;
        }
        Ok(())
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        if self
            .db
            .execute("DELETE FROM sites WHERE id=?", [id])
            .map_err(|_| STORAGE)?
            != 1
        {
            return Err("Profile no longer exists.");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
