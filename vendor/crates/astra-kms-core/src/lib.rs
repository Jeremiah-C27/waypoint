//! Bounded, versioned envelope encryption for the private Astra KMS workspace.
//!
//! The caller supplies trusted expected context and an exact key policy. Parsing an envelope
//! never authorizes its contents. The service and consumer must separately enforce policy,
//! witnessed version/digest admission, and grant-bound release before exposing plaintext.

#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

mod context;
mod crypto;
mod envelope;
mod error;
mod key;
mod secret;

pub use context::{CanonicalContext, MAX_CONTEXT_BYTES, NON_TENANT_DOMAIN, ProviderBinding};
pub use crypto::{
    EncryptedValue, GenerateDataKey, GenerateFuture, UnwrapDataKey, decrypt, encrypt,
};
pub use envelope::{Envelope, MAX_ENVELOPE_BYTES, MAX_PLAINTEXT_BYTES, MAX_WRAPPED_KEY_BYTES};
pub use error::Error;
pub use key::{GeneratedDataKey, ImmutableKeyId, KeyPolicy, UnwrappedDataKey};
pub use secret::{SecretBytes, SecretKey};

/// Returns the version of this crate compiled into a consumer.
///
/// This is not a ciphertext or context format version.
///
/// ```
/// assert_eq!(astra_kms_core::crate_version(), env!("CARGO_PKG_VERSION"));
/// ```
#[must_use]
pub const fn crate_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
