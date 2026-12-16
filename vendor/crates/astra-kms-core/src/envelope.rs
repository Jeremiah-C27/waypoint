//! Binary v1 envelope with one canonical representation.

use alloc::vec::Vec;
use aws_lc_rs::digest::{self, SHA256};
use core::fmt;

use crate::{CanonicalContext, Error, ImmutableKeyId, MAX_CONTEXT_BYTES};

const MAGIC: &[u8; 4] = b"AKEN";
const VERSION: u8 = 1;
const SUITE_AES_256_GCM: u8 = 1;
const FIXED_HEADER_BYTES: usize = 4 + 1 + 1 + 2 + 2 + 2 + 4 + 12;
const TAG_BYTES: usize = 16;
const DIGEST_DOMAIN: &[u8] = b"astra-kms/complete-envelope/v1\0";

/// Maximum plaintext/ciphertext body size: 64 KiB, including zero-length values.
pub const MAX_PLAINTEXT_BYTES: usize = 65_536;
/// Maximum wrapped key bytes allowed by the new generic v1 format.
pub const MAX_WRAPPED_KEY_BYTES: usize = 8_192;
const MAX_KEY_ID_BYTES: usize = 256;
/// Maximum raw envelope size, checked before parsing or allocation.
pub const MAX_ENVELOPE_BYTES: usize = FIXED_HEADER_BYTES
    + MAX_CONTEXT_BYTES
    + MAX_KEY_ID_BYTES
    + MAX_WRAPPED_KEY_BYTES
    + MAX_PLAINTEXT_BYTES
    + TAG_BYTES;

/// A parsed, canonical, bounded `astra-kms-envelope/v1` value.
///
/// The context and key ID inside this object remain untrusted until compared against an
/// independently supplied [`CanonicalContext`] and [`crate::KeyPolicy`].
#[derive(Clone, Eq, PartialEq)]
pub struct Envelope {
    context: CanonicalContext,
    key_id: ImmutableKeyId,
    wrapped_key: Vec<u8>,
    nonce: [u8; 12],
    ciphertext: Vec<u8>,
    tag: [u8; TAG_BYTES],
}

impl fmt::Debug for Envelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Envelope([REDACTED])")
    }
}

impl Envelope {
    pub(crate) fn from_parts(
        context: CanonicalContext,
        key_id: ImmutableKeyId,
        wrapped_key: Vec<u8>,
        nonce: [u8; 12],
        ciphertext: Vec<u8>,
        tag: [u8; TAG_BYTES],
    ) -> Result<Self, Error> {
        if wrapped_key.is_empty()
            || wrapped_key.len() > MAX_WRAPPED_KEY_BYTES
            || ciphertext.len() > MAX_PLAINTEXT_BYTES
        {
            return Err(Error::InvalidInput);
        }
        Ok(Self {
            context,
            key_id,
            wrapped_key,
            nonce,
            ciphertext,
            tag,
        })
    }

    /// Parses only the fixed v1 suite and exact-length canonical representation. Unknown or
    /// duplicate fields are impossible in this fixed binary schema; trailing bytes are denied.
    pub fn parse(raw: &[u8]) -> Result<Self, Error> {
        if raw.len() < FIXED_HEADER_BYTES + TAG_BYTES || raw.len() > MAX_ENVELOPE_BYTES {
            return Err(Error::UnsupportedFormat);
        }
        if &raw[..4] != MAGIC || raw[4] != VERSION || raw[5] != SUITE_AES_256_GCM {
            return Err(Error::UnsupportedFormat);
        }
        let context_len = u16::from_be_bytes([raw[6], raw[7]]) as usize;
        let key_len = u16::from_be_bytes([raw[8], raw[9]]) as usize;
        let wrapped_len = u16::from_be_bytes([raw[10], raw[11]]) as usize;
        let ciphertext_len = u32::from_be_bytes([raw[12], raw[13], raw[14], raw[15]]) as usize;
        if context_len == 0
            || context_len > MAX_CONTEXT_BYTES
            || key_len == 0
            || key_len > MAX_KEY_ID_BYTES
            || wrapped_len == 0
            || wrapped_len > MAX_WRAPPED_KEY_BYTES
            || ciphertext_len > MAX_PLAINTEXT_BYTES
        {
            return Err(Error::UnsupportedFormat);
        }
        let total = FIXED_HEADER_BYTES
            .checked_add(context_len)
            .and_then(|n| n.checked_add(key_len))
            .and_then(|n| n.checked_add(wrapped_len))
            .and_then(|n| n.checked_add(ciphertext_len))
            .and_then(|n| n.checked_add(TAG_BYTES))
            .ok_or(Error::UnsupportedFormat)?;
        if total != raw.len() {
            return Err(Error::UnsupportedFormat);
        }
        let nonce: [u8; 12] = raw[16..FIXED_HEADER_BYTES]
            .try_into()
            .map_err(|_| Error::UnsupportedFormat)?;
        let mut cursor = FIXED_HEADER_BYTES;
        let context = CanonicalContext::decode(&raw[cursor..cursor + context_len])?;
        cursor += context_len;
        let key_string = core::str::from_utf8(&raw[cursor..cursor + key_len])
            .map_err(|_| Error::UnsupportedFormat)?;
        let key_id = ImmutableKeyId::new(key_string).map_err(|_| Error::UnsupportedFormat)?;
        cursor += key_len;
        let wrapped_key = raw[cursor..cursor + wrapped_len].to_vec();
        cursor += wrapped_len;
        let ciphertext = raw[cursor..cursor + ciphertext_len].to_vec();
        cursor += ciphertext_len;
        let tag: [u8; TAG_BYTES] = raw[cursor..cursor + TAG_BYTES]
            .try_into()
            .map_err(|_| Error::UnsupportedFormat)?;
        Ok(Self {
            context,
            key_id,
            wrapped_key,
            nonce,
            ciphertext,
            tag,
        })
    }

    /// Encodes the single canonical v1 representation. The 16-byte tag is stored separately
    /// after the ciphertext; the fixed header records only the ciphertext length.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Self::aad_bytes(
            &self.context,
            &self.key_id,
            &self.wrapped_key,
            &self.nonce,
            self.ciphertext.len(),
        );
        out.extend_from_slice(&self.ciphertext);
        out.extend_from_slice(&self.tag);
        out
    }

    /// Returns a domain-separated SHA-256 digest of the complete canonical envelope,
    /// including suite, context, exact key ID, wrapped key, nonce, ciphertext, and tag.
    ///
    /// A future witness must independently admit this digest for one authoritative resource
    /// version. A digest computed only from attacker-supplied ciphertext is not authorization.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        let mut hasher = digest::Context::new(&SHA256);
        hasher.update(DIGEST_DOMAIN);
        hasher.update(&self.encode());
        let mut out = [0_u8; 32];
        out.copy_from_slice(hasher.finish().as_ref());
        out
    }

    /// Returns the untrusted embedded placement context.
    #[must_use]
    pub const fn context(&self) -> &CanonicalContext {
        &self.context
    }

    /// Returns the untrusted embedded immutable key ID.
    #[must_use]
    pub const fn key_id(&self) -> &ImmutableKeyId {
        &self.key_id
    }

    /// Returns the untrusted wrapped data-key bytes.
    #[must_use]
    pub fn wrapped_key(&self) -> &[u8] {
        &self.wrapped_key
    }

    pub(crate) fn aad(&self) -> Vec<u8> {
        Self::aad_bytes(
            &self.context,
            &self.key_id,
            &self.wrapped_key,
            &self.nonce,
            self.ciphertext.len(),
        )
    }

    pub(crate) fn nonce(&self) -> [u8; 12] {
        self.nonce
    }

    pub(crate) fn ciphertext_and_tag(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.ciphertext.len() + TAG_BYTES);
        out.extend_from_slice(&self.ciphertext);
        out.extend_from_slice(&self.tag);
        out
    }

    pub(crate) fn aad_bytes(
        context: &CanonicalContext,
        key_id: &ImmutableKeyId,
        wrapped_key: &[u8],
        nonce: &[u8; 12],
        ciphertext_len: usize,
    ) -> Vec<u8> {
        let context = context.encode();
        let mut out = Vec::with_capacity(
            FIXED_HEADER_BYTES + context.len() + key_id.as_str().len() + wrapped_key.len(),
        );
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        out.push(SUITE_AES_256_GCM);
        out.extend_from_slice(&(context.len() as u16).to_be_bytes());
        out.extend_from_slice(&(key_id.as_str().len() as u16).to_be_bytes());
        out.extend_from_slice(&(wrapped_key.len() as u16).to_be_bytes());
        out.extend_from_slice(&(ciphertext_len as u32).to_be_bytes());
        out.extend_from_slice(nonce);
        out.extend_from_slice(&context);
        out.extend_from_slice(key_id.as_str().as_bytes());
        out.extend_from_slice(wrapped_key);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn sample() -> Envelope {
        Envelope::from_parts(
            CanonicalContext::new("app", "synthetic", "test", "tenant:1", "resource:1", 1).unwrap(),
            ImmutableKeyId::new("urn:astra:kms:key:v1:00112233445566778899aabbccddeeff").unwrap(),
            vec![0x44; 48],
            [0x22; 12],
            vec![0x33; 32],
            [0x55; 16],
        )
        .unwrap()
    }

    #[test]
    fn parser_rejects_noncanonical_lengths_versions_and_trailing_data() {
        let encoded = sample().encode();
        assert_eq!(Envelope::parse(&encoded).unwrap().encode(), encoded);
        for index in [0, 4, 5] {
            let mut changed = encoded.clone();
            changed[index] ^= 1;
            assert!(Envelope::parse(&changed).is_err());
        }
        for index in [6, 8, 10, 12] {
            let mut changed = encoded.clone();
            changed[index] = 0xff;
            assert!(Envelope::parse(&changed).is_err());
        }
        let mut trailing = encoded.clone();
        trailing.push(0);
        assert!(Envelope::parse(&trailing).is_err());
        assert!(Envelope::parse(&encoded[..encoded.len() - 1]).is_err());
        assert!(Envelope::parse(&vec![0; MAX_ENVELOPE_BYTES + 1]).is_err());
    }

    #[test]
    fn arbitrary_input_property_never_accepts_alternate_encoding() {
        let mut state = 0x17a1_4d29_8417_ef63_u64;
        for length in 0..2048_usize {
            let mut bytes = vec![0_u8; length];
            for byte in &mut bytes {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                *byte = state as u8;
            }
            if let Ok(envelope) = Envelope::parse(&bytes) {
                assert_eq!(envelope.encode(), bytes);
            }
        }
        // Exercise valid mutations too: every successfully parsed value has exactly one byte
        // serialization, even when arbitrary ciphertext and tag bytes have not authenticated.
        let mut base = sample().encode();
        for index in 0..base.len() {
            base[index] ^= 1;
            if let Ok(envelope) = Envelope::parse(&base) {
                assert_eq!(envelope.encode(), base);
            }
            base[index] ^= 1;
        }
    }
}
