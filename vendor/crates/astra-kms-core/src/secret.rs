//! Owned, redacted, best-effort zeroized secret buffers.

use alloc::vec::Vec;
use core::fmt;
use zeroize::Zeroizing;

use crate::{Error, MAX_PLAINTEXT_BYTES};

/// A bounded secret value. There is no implicit serialization or plaintext `Debug` output.
///
/// Dropping this value wipes the owned allocation, including its current spare capacity. It
/// cannot wipe earlier reallocations, provider/transport copies, registers, crash dumps, or
/// copies intentionally made through [`Self::expose`].
pub struct SecretBytes(Zeroizing<Vec<u8>>);

impl SecretBytes {
    /// Takes ownership of a value no larger than 64 KiB. On a length error the input is wiped.
    pub fn new(value: Vec<u8>) -> Result<Self, Error> {
        let value = Zeroizing::new(value);
        if value.len() > MAX_PLAINTEXT_BYTES {
            return Err(Error::InvalidInput);
        }
        Ok(Self(value))
    }

    /// Deliberately exposes the plaintext bytes to a scoped caller.
    #[must_use]
    pub fn expose(&self) -> &[u8] {
        self.0.as_slice()
    }

    /// Returns the plaintext length without exposing bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns true for a zero-length plaintext.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretBytes([REDACTED])")
    }
}

/// A 256-bit data key that is wiped when dropped and cannot be cloned.
pub struct SecretKey(Zeroizing<[u8; 32]>);

impl SecretKey {
    /// Takes ownership of exactly one 256-bit data key.
    #[must_use]
    pub fn new(key: [u8; 32]) -> Self {
        Self(Zeroizing::new(key))
    }

    /// Deliberately exposes key bytes to a scoped cryptographic operation.
    #[must_use]
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey([REDACTED])")
    }
}
