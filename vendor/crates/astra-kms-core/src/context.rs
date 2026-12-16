//! Canonical, non-secret placement context for new envelopes.

use alloc::{string::String, vec::Vec};
use aws_lc_rs::digest::{self, SHA256};
use core::fmt;

use crate::Error;

const MAGIC: &[u8; 4] = b"AKCX";
const VERSION: u8 = 1;
const DIGEST_DOMAIN: &[u8] = b"astra-kms/provider-context/v1\0";
const MAX_FIELD_BYTES: usize = 128;

/// Maximum encoded context size accepted before field parsing or allocation.
pub const MAX_CONTEXT_BYTES: usize = 1024;
/// The one explicit security-domain incarnation for genuinely non-tenant data.
///
/// Tenant-bearing data must use a fresh opaque incarnation that is never reassigned. The core
/// validates syntax; the caller and authority service enforce non-reuse and current admission.
pub const NON_TENANT_DOMAIN: &str = "global:v1";

/// Placement binding supplied from trusted application state, never accepted from ciphertext
/// as an authorization claim. The two incarnation IDs must be opaque and never reused.
///
/// All five identifiers are nonempty ASCII in `[A-Za-z0-9._:/-]`, at most 128 bytes each. This
/// explicitly rejects Unicode rather than normalizing two spellings into one security domain.
#[derive(Clone, Eq, PartialEq)]
pub struct CanonicalContext {
    application: String,
    environment: String,
    purpose: String,
    domain_incarnation: String,
    resource_incarnation: String,
    resource_version: u64,
}

impl fmt::Debug for CanonicalContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CanonicalContext([OPAQUE])")
    }
}

impl CanonicalContext {
    /// Constructs a new context with a positive resource version.
    pub fn new(
        application: &str,
        environment: &str,
        purpose: &str,
        domain_incarnation: &str,
        resource_incarnation: &str,
        resource_version: u64,
    ) -> Result<Self, Error> {
        for value in [
            application,
            environment,
            purpose,
            domain_incarnation,
            resource_incarnation,
        ] {
            validate_identifier(value)?;
        }
        if resource_version == 0 {
            return Err(Error::InvalidInput);
        }
        Ok(Self {
            application: String::from(application),
            environment: String::from(environment),
            purpose: String::from(purpose),
            domain_incarnation: String::from(domain_incarnation),
            resource_incarnation: String::from(resource_incarnation),
            resource_version,
        })
    }

    /// Returns the exact canonical v1 bytes: `AKCX`, version 1, five fixed-order u16-BE
    /// length-prefixed ASCII identifiers, and a positive u64-BE resource version.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(5 + 5 * (2 + MAX_FIELD_BYTES) + 8);
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        for value in [
            &self.application,
            &self.environment,
            &self.purpose,
            &self.domain_incarnation,
            &self.resource_incarnation,
        ] {
            out.extend_from_slice(&(value.len() as u16).to_be_bytes());
            out.extend_from_slice(value.as_bytes());
        }
        out.extend_from_slice(&self.resource_version.to_be_bytes());
        out
    }

    /// Parses only canonical v1 bytes. Unknown versions, non-ASCII fields, empty IDs,
    /// overlong fields, zero versions, and trailing data fail before provider access.
    pub fn decode(raw: &[u8]) -> Result<Self, Error> {
        if raw.len() > MAX_CONTEXT_BYTES || raw.len() < 5 + 5 * 3 + 8 {
            return Err(Error::UnsupportedFormat);
        }
        if &raw[..4] != MAGIC || raw[4] != VERSION {
            return Err(Error::UnsupportedFormat);
        }
        let mut cursor: usize = 5;
        let mut next = || -> Result<&str, Error> {
            let end = cursor.checked_add(2).ok_or(Error::UnsupportedFormat)?;
            let length_bytes: [u8; 2] = raw
                .get(cursor..end)
                .ok_or(Error::UnsupportedFormat)?
                .try_into()
                .map_err(|_| Error::UnsupportedFormat)?;
            cursor = end;
            let length = u16::from_be_bytes(length_bytes) as usize;
            if length == 0 || length > MAX_FIELD_BYTES {
                return Err(Error::UnsupportedFormat);
            }
            let end = cursor.checked_add(length).ok_or(Error::UnsupportedFormat)?;
            let field = raw.get(cursor..end).ok_or(Error::UnsupportedFormat)?;
            cursor = end;
            core::str::from_utf8(field).map_err(|_| Error::UnsupportedFormat)
        };
        let application = next()?;
        let environment = next()?;
        let purpose = next()?;
        let domain_incarnation = next()?;
        let resource_incarnation = next()?;
        let version_end = cursor.checked_add(8).ok_or(Error::UnsupportedFormat)?;
        let version_bytes: [u8; 8] = raw
            .get(cursor..version_end)
            .ok_or(Error::UnsupportedFormat)?
            .try_into()
            .map_err(|_| Error::UnsupportedFormat)?;
        if version_end != raw.len() {
            return Err(Error::UnsupportedFormat);
        }
        Self::new(
            application,
            environment,
            purpose,
            domain_incarnation,
            resource_incarnation,
            u64::from_be_bytes(version_bytes),
        )
        .map_err(|_| Error::UnsupportedFormat)
    }

    /// Returns the positive resource version used for authoritative comparison.
    #[must_use]
    pub const fn resource_version(&self) -> u64 {
        self.resource_version
    }

    /// Returns the opaque domain incarnation.
    #[must_use]
    pub fn domain_incarnation(&self) -> &str {
        &self.domain_incarnation
    }

    /// Returns the opaque resource incarnation.
    #[must_use]
    pub fn resource_incarnation(&self) -> &str {
        &self.resource_incarnation
    }
}

fn validate_identifier(value: &str) -> Result<(), Error> {
    if value.is_empty()
        || value.len() > MAX_FIELD_BYTES
        || !value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'/' | b'-')
        })
    {
        return Err(Error::InvalidInput);
    }
    Ok(())
}

/// Provider-visible binding for key generation and unwrap.
///
/// `application`, `environment`, and `purpose` are explicit policy selectors and therefore
/// visible to provider logs. Callers must choose non-secret opaque values. Domain and resource
/// incarnations are represented only in a domain-separated SHA-256 digest, which is not a
/// confidentiality guarantee against guessing. The full canonical context remains local AEAD
/// associated data and must be checked from trusted state by the caller.
#[derive(Clone, Eq, PartialEq)]
pub struct ProviderBinding {
    application: String,
    environment: String,
    purpose: String,
    context_digest: [u8; 32],
}

impl fmt::Debug for ProviderBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProviderBinding([OPAQUE])")
    }
}

impl ProviderBinding {
    /// Derives the exact provider binding from trusted canonical context.
    #[must_use]
    pub fn from_context(context: &CanonicalContext) -> Self {
        let mut hasher = digest::Context::new(&SHA256);
        hasher.update(DIGEST_DOMAIN);
        hasher.update(&context.encode());
        let mut context_digest = [0_u8; 32];
        context_digest.copy_from_slice(hasher.finish().as_ref());
        Self {
            application: context.application.clone(),
            environment: context.environment.clone(),
            purpose: context.purpose.clone(),
            context_digest,
        }
    }

    /// Returns the ordered provider key/value context. It contains no raw tenant or resource ID.
    /// The digest is lowercase ASCII hex with exactly 64 characters.
    #[must_use]
    pub fn key_value_pairs(&self) -> [(&'static str, String); 5] {
        let mut digest_hex = String::with_capacity(64);
        for byte in self.context_digest {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            digest_hex.push(HEX[(byte >> 4) as usize] as char);
            digest_hex.push(HEX[(byte & 0xf) as usize] as char);
        }
        [
            ("contract", String::from("astra-kms-context/v1")),
            ("application", self.application.clone()),
            ("environment", self.environment.clone()),
            ("purpose", self.purpose.clone()),
            ("context_sha256", digest_hex),
        ]
    }

    /// Returns the domain-separated SHA-256 digest of the canonical context bytes.
    #[must_use]
    pub const fn digest(&self) -> &[u8; 32] {
        &self.context_digest
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{format, string::ToString, vec};

    #[test]
    fn canonical_context_properties_and_exact_boundaries() {
        for version in [1, 2, 7, u64::MAX] {
            for length in [1, 2, 64, MAX_FIELD_BYTES] {
                let opaque = "a".repeat(length);
                let context =
                    CanonicalContext::new("app", "env", "purpose", &opaque, "resource:1", version)
                        .unwrap();
                let bytes = context.encode();
                assert!(bytes.len() <= MAX_CONTEXT_BYTES);
                assert_eq!(CanonicalContext::decode(&bytes).unwrap(), context);
                assert_eq!(CanonicalContext::decode(&bytes).unwrap().encode(), bytes);
            }
        }
        for bad in [
            "",
            "hello world",
            "a..\\b",
            "ténañt",
            "x\n",
            "x%00",
            "a".repeat(MAX_FIELD_BYTES + 1).as_str(),
        ] {
            assert!(CanonicalContext::new("app", "env", "purpose", bad, "resource", 1).is_err());
        }
        assert!(CanonicalContext::new("app", "env", "purpose", "tenant", "resource", 0).is_err());

        let encoded = CanonicalContext::new("app", "env", "purpose", "tenant", "resource", 1)
            .unwrap()
            .encode();
        let mut trailing = encoded.clone();
        trailing.push(0);
        assert!(CanonicalContext::decode(&trailing).is_err());
        let mut wrong_version = encoded.clone();
        wrong_version[4] = 2;
        assert!(CanonicalContext::decode(&wrong_version).is_err());
        let mut bad_len = encoded.clone();
        bad_len[5..7].copy_from_slice(&129_u16.to_be_bytes());
        assert!(CanonicalContext::decode(&bad_len).is_err());
        let mut zero_version = encoded.clone();
        zero_version[encoded.len() - 8..].copy_from_slice(&[0; 8]);
        assert!(CanonicalContext::decode(&zero_version).is_err());
        assert!(CanonicalContext::decode(&vec![0; MAX_CONTEXT_BYTES + 1]).is_err());
        assert!(
            !format!(
                "{:?}",
                CanonicalContext::new("app", "env", "purpose", "secret_canary", "resource", 1)
                    .unwrap()
            )
            .contains("secret_canary")
        );
        assert_eq!(NON_TENANT_DOMAIN.to_string(), "global:v1");
    }
}
