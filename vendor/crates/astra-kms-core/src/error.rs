//! Stable, non-secret failure categories.

use core::fmt;

/// A failure category without provider bodies, secret values, or untrusted identifiers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// An invalid size, identity, or argument.
    InvalidInput,
    /// A malformed or unsupported persisted encoding, suite, or contract version.
    UnsupportedFormat,
    /// Trusted policy or an exact context/key comparison denied the operation.
    Denied,
    /// A required provider or authority is unavailable.
    Unavailable,
    /// A bounded operation exceeded its deadline.
    DeadlineExceeded,
    /// A side effect may have occurred; the caller must reconcile before retrying.
    AmbiguousOperation,
    /// Authentication of a ciphertext, wrapped key, or provider result failed.
    AuthenticationFailed,
    /// Cryptographic entropy could not be obtained.
    EntropyUnavailable,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidInput => "invalid input",
            Self::UnsupportedFormat => "unsupported or malformed format",
            Self::Denied => "operation denied",
            Self::Unavailable => "required provider unavailable",
            Self::DeadlineExceeded => "operation deadline exceeded",
            Self::AmbiguousOperation => "operation outcome ambiguous",
            Self::AuthenticationFailed => "authentication failed",
            Self::EntropyUnavailable => "cryptographic entropy unavailable",
        })
    }
}

#[cfg(feature = "std")]
impl std::error::Error for Error {}
