//! Exact immutable key references and separate provider results.

use alloc::{string::String, vec::Vec};
use core::fmt;

use crate::{Error, MAX_WRAPPED_KEY_BYTES, SecretKey};

const NATIVE_PREFIX: &str = "urn:astra:kms:key:v1:";
const MAX_KEY_ID_BYTES: usize = 256;
const MAX_OLD_READ_KEYS: usize = 32;

/// An exact native key identity with a fixed 128-bit opaque identifier, never an alias.
///
/// The first generic format admits the native key namespace only. Optional external provider
/// adapters must define and review their own immutable identity grammar before claiming support.
/// The native backend is responsible for issuing globally unique non-reused IDs and for
/// checking their key epoch, domain and policy; syntax alone does not prove immutability.
#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct ImmutableKeyId(String);

impl ImmutableKeyId {
    /// Validates `urn:astra:kms:key:v1:<32-lowercase-hex-digits>`.
    pub fn new(value: &str) -> Result<Self, Error> {
        let suffix = value
            .strip_prefix(NATIVE_PREFIX)
            .ok_or(Error::InvalidInput)?;
        if value.len() > MAX_KEY_ID_BYTES
            || suffix.len() != 32
            || !suffix
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(Error::InvalidInput);
        }
        Ok(Self(String::from(value)))
    }

    /// Returns the exact non-secret key identity bytes for an explicit comparison or encoding.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ImmutableKeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ImmutableKeyId([OPAQUE])")
    }
}

/// Trusted key policy: one exact write key and at most 32 distinct old read keys.
///
/// The current write key is also readable. Old read keys cannot be chosen from envelope data.
#[derive(Clone, Debug)]
pub struct KeyPolicy {
    write_key: ImmutableKeyId,
    old_read_keys: Vec<ImmutableKeyId>,
}

impl KeyPolicy {
    /// Constructs a policy, rejecting duplicate or current-key entries in `old_read_keys`.
    pub fn new(
        write_key: ImmutableKeyId,
        old_read_keys: Vec<ImmutableKeyId>,
    ) -> Result<Self, Error> {
        if old_read_keys.len() > MAX_OLD_READ_KEYS {
            return Err(Error::InvalidInput);
        }
        for (index, key) in old_read_keys.iter().enumerate() {
            if key == &write_key || old_read_keys[..index].contains(key) {
                return Err(Error::InvalidInput);
            }
        }
        Ok(Self {
            write_key,
            old_read_keys,
        })
    }

    /// Returns the exact current write identity.
    #[must_use]
    pub const fn write_key(&self) -> &ImmutableKeyId {
        &self.write_key
    }

    /// Tests whether this trusted policy admits the exact current or old read identity.
    #[must_use]
    pub fn admits_read(&self, key: &ImmutableKeyId) -> bool {
        key == &self.write_key || self.old_read_keys.contains(key)
    }
}

/// One provider-generated plaintext key and wrapped representation.
///
/// This value is deliberately non-`Clone`: a successful writer consumes it to encrypt at most
/// one payload. The native provider must generate a fresh OS-random 32-byte key for each call.
pub struct GeneratedDataKey {
    key_id: ImmutableKeyId,
    wrapped: Vec<u8>,
    plaintext_key: SecretKey,
}

impl GeneratedDataKey {
    /// Takes ownership of one generated key result. Invalid wrapped-key size is denied.
    pub fn new(
        key_id: ImmutableKeyId,
        wrapped: Vec<u8>,
        plaintext_key: SecretKey,
    ) -> Result<Self, Error> {
        if wrapped.is_empty() || wrapped.len() > MAX_WRAPPED_KEY_BYTES {
            return Err(Error::InvalidInput);
        }
        Ok(Self {
            key_id,
            wrapped,
            plaintext_key,
        })
    }

    pub(crate) fn into_parts(self) -> (ImmutableKeyId, Vec<u8>, SecretKey) {
        (self.key_id, self.wrapped, self.plaintext_key)
    }
}

impl fmt::Debug for GeneratedDataKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GeneratedDataKey([REDACTED])")
    }
}

/// One unwrapped plaintext key returned by a separately authorized read capability.
pub struct UnwrappedDataKey {
    key_id: ImmutableKeyId,
    plaintext_key: SecretKey,
}

impl UnwrappedDataKey {
    /// Takes ownership of an unwrap result for an exact immutable identity.
    #[must_use]
    pub fn new(key_id: ImmutableKeyId, plaintext_key: SecretKey) -> Self {
        Self {
            key_id,
            plaintext_key,
        }
    }

    pub(crate) fn into_parts(self) -> (ImmutableKeyId, SecretKey) {
        (self.key_id, self.plaintext_key)
    }
}

impl fmt::Debug for UnwrappedDataKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnwrappedDataKey([REDACTED])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{format, vec};

    const CURRENT: &str = "urn:astra:kms:key:v1:00112233445566778899aabbccddeeff";

    #[test]
    fn immutable_ids_and_read_policy_reject_aliases_duplicates_and_excess() {
        for invalid in [
            "alias/current",
            "urn:astra:kms:key:v1:00112233445566778899AABBCCDDEEFF",
            "urn:astra:kms:key:v1:00112233445566778899aabbccddee",
            "urn:astra:kms:key:v2:00112233445566778899aabbccddeeff",
        ] {
            assert!(ImmutableKeyId::new(invalid).is_err());
        }
        let current = ImmutableKeyId::new(CURRENT).unwrap();
        assert!(KeyPolicy::new(current.clone(), vec![current.clone()]).is_err());
        let old =
            ImmutableKeyId::new("urn:astra:kms:key:v1:ffeeddccbbaa99887766554433221100").unwrap();
        assert!(KeyPolicy::new(current.clone(), vec![old.clone(), old.clone()]).is_err());
        let olds = (0..=MAX_OLD_READ_KEYS)
            .map(|index| {
                ImmutableKeyId::new(&format!("urn:astra:kms:key:v1:{index:032x}")).unwrap()
            })
            .collect();
        assert!(KeyPolicy::new(current, olds).is_err());
    }

    #[test]
    fn generated_key_requires_bounded_nonempty_wrapping() {
        let id = ImmutableKeyId::new(CURRENT).unwrap();
        assert!(GeneratedDataKey::new(id.clone(), vec![], SecretKey::new([1; 32])).is_err());
        assert!(
            GeneratedDataKey::new(
                id.clone(),
                vec![2; MAX_WRAPPED_KEY_BYTES + 1],
                SecretKey::new([1; 32])
            )
            .is_err()
        );
        assert!(
            GeneratedDataKey::new(id, vec![2; MAX_WRAPPED_KEY_BYTES], SecretKey::new([1; 32]))
                .is_ok()
        );
    }
}
