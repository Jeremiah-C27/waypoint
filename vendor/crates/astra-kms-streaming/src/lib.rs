//! ASTSTR02 AEAD-header chunked streaming encryption and exact range translation.
//!
//! Encrypts arbitrarily large objects (Git packfiles, CAD/LFS blobs, artifacts) into
//! authenticated 64 KiB chunks with exact plaintext-to-ciphertext byte-range translation
//! and adaptive S3 multipart part sizing.

use core::fmt;

use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    digest::{SHA256, digest},
    hkdf::{HKDF_SHA256, KeyType, Salt},
    rand::{SecureRandom, SystemRandom},
};
use zeroize::Zeroizing;

/// Magic header for single-shot ASTENV02 envelopes.
pub const SINGLE_SHOT_MAGIC: [u8; 8] = *b"ASTENV02";
/// Magic header for streaming ASTSTR02 envelopes.
pub const STREAM_MAGIC: [u8; 8] = *b"ASTSTR02";
/// Cipher suite identifier for AES-256-GCM.
pub const CIPHER_SUITE_AES_256_GCM: u8 = 1;
/// Byte length of an AES-256 data encryption key.
pub const DEK_BYTES: usize = 32;
/// Byte length of an AES-GCM nonce.
pub const NONCE_BYTES: usize = 12;
/// Byte length of an AES-GCM authentication tag.
pub const TAG_BYTES: usize = 16;
/// Byte length of the per-stream HKDF salt.
pub const SALT_BYTES: usize = 32;
/// Byte length of the per-stream nonce prefix.
pub const NONCE_PREFIX_BYTES: usize = 7;
/// Minimum allowed streaming chunk size in bytes.
pub const MIN_CHUNK_BYTES: usize = 1;
/// Default streaming chunk size (64 KiB).
pub const DEFAULT_CHUNK_BYTES: usize = 65_536;
/// Maximum allowed streaming chunk size (16 MiB).
pub const MAX_CHUNK_BYTES: usize = 16 * 1024 * 1024;
/// Byte stride of one default encrypted chunk (chunk + tag).
pub const ENCRYPTED_CHUNK_STRIDE: usize = DEFAULT_CHUNK_BYTES + TAG_BYTES;
/// Byte length of the encrypted header plaintext (`u32 chunk_size || u64 plaintext_len`).
pub const STREAM_HEADER_PLAINTEXT_BYTES: usize = 12;
/// Total byte length of an ASTSTR02 stream header frame.
pub const STREAM_HEADER_FRAME_BYTES: usize =
    8 + 1 + SALT_BYTES + NONCE_BYTES + STREAM_HEADER_PLAINTEXT_BYTES + TAG_BYTES;
/// Maximum single-shot plaintext size (1 MiB).
pub const MAX_SINGLE_SHOT_PLAINTEXT_BYTES: usize = 1024 * 1024;
const MAX_ID_BYTES: usize = 256;
const MULTIPART_CHUNKS_PER_PART: usize = 81;

/// Canonical AAD identity binding an envelope to its domain and purpose.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnvelopeIdentity {
    /// Object or commitment identifier (1..=256 UTF-8 bytes, no NUL).
    pub object_id: String,
    /// Incarnation or key-version identifier (1..=256 UTF-8 bytes, no NUL).
    pub incarnation_id: String,
    /// Resource type label (1..=256 UTF-8 bytes, no NUL).
    pub resource_type: String,
    /// Cryptographic purpose label (1..=256 UTF-8 bytes, no NUL).
    pub purpose: String,
}

impl EnvelopeIdentity {
    /// Validates that all four identity fields are non-empty, bounded, and NUL-free.
    pub fn validate(&self) -> Result<(), StreamingError> {
        if !valid_field(&self.object_id)
            || !valid_field(&self.incarnation_id)
            || !valid_field(&self.resource_type)
            || !valid_field(&self.purpose)
        {
            return Err(StreamingError::InvalidIdentity);
        }
        Ok(())
    }

    /// Encodes canonical length-prefixed AAD bytes for the given magic and cipher suite.
    pub fn canonical_aad(
        &self,
        magic: &[u8; 8],
        cipher_suite: u8,
    ) -> Result<Vec<u8>, StreamingError> {
        self.validate()?;
        let mut out = Vec::with_capacity(
            8 + 1
                + 16
                + self.object_id.len()
                + self.incarnation_id.len()
                + self.resource_type.len()
                + self.purpose.len(),
        );
        out.extend_from_slice(magic);
        out.push(cipher_suite);
        push_lp(&mut out, self.object_id.as_bytes());
        push_lp(&mut out, self.incarnation_id.as_bytes());
        push_lp(&mut out, self.resource_type.as_bytes());
        push_lp(&mut out, self.purpose.as_bytes());
        Ok(out)
    }
}

/// Errors returned by streaming and single-shot envelope operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StreamingError {
    /// One or more identity fields failed validation.
    InvalidIdentity,
    /// Plaintext size exceeded limits.
    InvalidPlaintext,
    /// Envelope header, version, or framing is malformed.
    InvalidFormat,
    /// Requested plaintext byte range is invalid or out of bounds.
    InvalidRange,
    /// AEAD encryption failed.
    Encrypt,
    /// AEAD decryption or authentication failed.
    Decrypt,
    /// System CSPRNG entropy generation failed.
    Entropy,
}

impl fmt::Display for StreamingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidIdentity => f.write_str("envelope identity is invalid"),
            Self::InvalidPlaintext => f.write_str("plaintext size is invalid"),
            Self::InvalidFormat => f.write_str("envelope format is invalid or unsupported"),
            Self::InvalidRange => f.write_str("range bounds are invalid"),
            Self::Encrypt => f.write_str("encryption failed"),
            Self::Decrypt => f.write_str("decryption or authentication failed"),
            Self::Entropy => f.write_str("system entropy unavailable"),
        }
    }
}

impl std::error::Error for StreamingError {}

/// Authenticated metadata parsed from an ASTSTR02 stream header.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreamHeader {
    /// Cipher suite identifier.
    pub cipher_suite: u8,
    /// Random 32-byte per-stream HKDF salt.
    pub salt: [u8; SALT_BYTES],
    /// Random 12-byte header nonce.
    pub header_nonce: [u8; NONCE_BYTES],
    /// Plaintext bytes per chunk.
    pub chunk_size: u32,
    /// Total plaintext length in bytes.
    pub plaintext_len: u64,
    /// SHA-256 digest of the complete header frame.
    pub header_digest: [u8; 32],
}

/// Ciphertext byte range and chunk indices covering a requested plaintext slice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CiphertextRange {
    /// Inclusive first chunk index.
    pub first_chunk: u32,
    /// Inclusive last chunk index.
    pub last_chunk: u32,
    /// Inclusive start byte offset in the ciphertext stream.
    pub ciphertext_start: u64,
    /// Exclusive end byte offset in the ciphertext stream.
    pub ciphertext_end: u64,
    /// Byte offset inside the first decrypted chunk where the requested slice begins.
    pub leading_trim: usize,
    /// Number of plaintext bytes requested.
    pub requested_len: usize,
}

struct DerivedLen(usize);

impl KeyType for DerivedLen {
    fn len(&self) -> usize {
        self.0
    }
}

struct DerivedStreamKeys {
    header_key: Zeroizing<[u8; DEK_BYTES]>,
    chunk_key: Zeroizing<[u8; DEK_BYTES]>,
    nonce_prefix: Zeroizing<[u8; NONCE_PREFIX_BYTES]>,
}

fn valid_field(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_ID_BYTES && !value.as_bytes().contains(&0)
}

fn push_lp(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

fn aes_gcm_seal(
    key: &[u8; DEK_BYTES],
    nonce: &[u8; NONCE_BYTES],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, StreamingError> {
    let unbound = UnboundKey::new(&AES_256_GCM, key).map_err(|_| StreamingError::Encrypt)?;
    let less_safe = LessSafeKey::new(unbound);
    let mut in_out = Zeroizing::new(plaintext.to_vec());
    less_safe
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(*nonce),
            Aad::from(aad),
            &mut *in_out,
        )
        .map_err(|_| StreamingError::Encrypt)?;
    Ok(in_out.to_vec())
}

fn aes_gcm_open(
    key: &[u8; DEK_BYTES],
    nonce: &[u8; NONCE_BYTES],
    aad: &[u8],
    ciphertext_and_tag: &[u8],
) -> Result<Zeroizing<Vec<u8>>, StreamingError> {
    let unbound = UnboundKey::new(&AES_256_GCM, key).map_err(|_| StreamingError::Decrypt)?;
    let less_safe = LessSafeKey::new(unbound);
    let mut in_out = Zeroizing::new(ciphertext_and_tag.to_vec());
    let plain_len = less_safe
        .open_in_place(
            Nonce::assume_unique_for_key(*nonce),
            Aad::from(aad),
            &mut in_out,
        )
        .map_err(|_| StreamingError::Decrypt)?
        .len();
    in_out.truncate(plain_len);
    Ok(in_out)
}

/// Encrypts a single-shot ASTENV02 envelope using OS entropy for the nonce.
pub fn encrypt_single_shot(
    dek: &[u8; DEK_BYTES],
    identity: &EnvelopeIdentity,
    plaintext: &[u8],
) -> Result<Vec<u8>, StreamingError> {
    let mut nonce = [0_u8; NONCE_BYTES];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| StreamingError::Entropy)?;
    encrypt_single_shot_with_nonce(dek, identity, plaintext, &nonce)
}

/// Encrypts a single-shot ASTENV02 envelope with a caller-supplied nonce (for KATs only).
#[doc(hidden)]
pub fn encrypt_single_shot_with_nonce(
    dek: &[u8; DEK_BYTES],
    identity: &EnvelopeIdentity,
    plaintext: &[u8],
    nonce: &[u8; NONCE_BYTES],
) -> Result<Vec<u8>, StreamingError> {
    if plaintext.len() > MAX_SINGLE_SHOT_PLAINTEXT_BYTES {
        return Err(StreamingError::InvalidPlaintext);
    }
    let aad = identity.canonical_aad(&SINGLE_SHOT_MAGIC, CIPHER_SUITE_AES_256_GCM)?;
    let ct = aes_gcm_seal(dek, nonce, &aad, plaintext)?;
    let mut out = Vec::with_capacity(8 + 1 + NONCE_BYTES + ct.len());
    out.extend_from_slice(&SINGLE_SHOT_MAGIC);
    out.push(CIPHER_SUITE_AES_256_GCM);
    out.extend_from_slice(nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Decrypts and authenticates a single-shot ASTENV02 envelope.
pub fn decrypt_single_shot(
    dek: &[u8; DEK_BYTES],
    identity: &EnvelopeIdentity,
    envelope: &[u8],
) -> Result<Zeroizing<Vec<u8>>, StreamingError> {
    let min_len = 8 + 1 + NONCE_BYTES + TAG_BYTES;
    let max_len = min_len + MAX_SINGLE_SHOT_PLAINTEXT_BYTES;
    if envelope.len() < min_len || envelope.len() > max_len {
        return Err(StreamingError::InvalidFormat);
    }
    if envelope[..8] != SINGLE_SHOT_MAGIC || envelope[8] != CIPHER_SUITE_AES_256_GCM {
        return Err(StreamingError::InvalidFormat);
    }
    let aad = identity.canonical_aad(&SINGLE_SHOT_MAGIC, CIPHER_SUITE_AES_256_GCM)?;
    let mut nonce = [0_u8; NONCE_BYTES];
    nonce.copy_from_slice(&envelope[9..9 + NONCE_BYTES]);
    aes_gcm_open(dek, &nonce, &aad, &envelope[9 + NONCE_BYTES..])
}

fn derive_stream_keys(
    dek: &[u8; DEK_BYTES],
    salt: &[u8; SALT_BYTES],
    identity_aad: &[u8],
) -> Result<DerivedStreamKeys, StreamingError> {
    let prk = Salt::new(HKDF_SHA256, salt).extract(dek);

    let mut header_key = Zeroizing::new([0_u8; DEK_BYTES]);
    let mut chunk_key = Zeroizing::new([0_u8; DEK_BYTES]);
    let mut nonce_prefix = Zeroizing::new([0_u8; NONCE_PREFIX_BYTES]);

    let mut info = Vec::with_capacity(40 + identity_aad.len());
    info.extend_from_slice(b"astra-stream-v2:header-key\0");
    info.extend_from_slice(identity_aad);
    prk.expand(&[info.as_slice()], DerivedLen(DEK_BYTES))
        .map_err(|_| StreamingError::Encrypt)?
        .fill(header_key.as_mut_slice())
        .map_err(|_| StreamingError::Encrypt)?;

    info.clear();
    info.extend_from_slice(b"astra-stream-v2:chunk-key\0");
    info.extend_from_slice(identity_aad);
    prk.expand(&[info.as_slice()], DerivedLen(DEK_BYTES))
        .map_err(|_| StreamingError::Encrypt)?
        .fill(chunk_key.as_mut_slice())
        .map_err(|_| StreamingError::Encrypt)?;

    info.clear();
    info.extend_from_slice(b"astra-stream-v2:nonce-prefix\0");
    info.extend_from_slice(identity_aad);
    prk.expand(&[info.as_slice()], DerivedLen(NONCE_PREFIX_BYTES))
        .map_err(|_| StreamingError::Encrypt)?
        .fill(nonce_prefix.as_mut_slice())
        .map_err(|_| StreamingError::Encrypt)?;

    Ok(DerivedStreamKeys {
        header_key,
        chunk_key,
        nonce_prefix,
    })
}

fn chunk_nonce(prefix: &[u8; NONCE_PREFIX_BYTES], chunk_index: u32, is_final: bool) -> [u8; 12] {
    let mut nonce = [0_u8; 12];
    nonce[..NONCE_PREFIX_BYTES].copy_from_slice(prefix);
    nonce[NONCE_PREFIX_BYTES..NONCE_PREFIX_BYTES + 4].copy_from_slice(&chunk_index.to_be_bytes());
    nonce[11] = u8::from(is_final);
    nonce
}

fn chunk_aad(header_digest: &[u8; 32], chunk_index: u32, is_final: bool) -> [u8; 37] {
    let mut aad = [0_u8; 37];
    aad[0..32].copy_from_slice(header_digest);
    aad[32..36].copy_from_slice(&chunk_index.to_be_bytes());
    aad[36] = u8::from(is_final);
    aad
}

fn header_outer_aad(outer: &[u8], identity_aad: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(outer.len() + identity_aad.len());
    out.extend_from_slice(outer);
    out.extend_from_slice(identity_aad);
    out
}

/// Computes the aligned S3 multipart part size in bytes for the given chunk size.
#[must_use]
pub fn multipart_part_bytes(chunk_size: usize) -> Option<usize> {
    if !(MIN_CHUNK_BYTES..=MAX_CHUNK_BYTES).contains(&chunk_size) {
        return None;
    }
    let stride = chunk_size.checked_add(TAG_BYTES)?;
    stride.checked_mul(MULTIPART_CHUNKS_PER_PART)
}

/// Encrypts a full payload into an ASTSTR02 streaming envelope using OS entropy.
pub fn encrypt_stream_full(
    dek: &[u8; DEK_BYTES],
    identity: &EnvelopeIdentity,
    plaintext: &[u8],
    chunk_size: usize,
) -> Result<Vec<u8>, StreamingError> {
    let rng = SystemRandom::new();
    let mut salt = [0_u8; SALT_BYTES];
    let mut header_nonce = [0_u8; NONCE_BYTES];
    rng.fill(&mut salt).map_err(|_| StreamingError::Entropy)?;
    rng.fill(&mut header_nonce)
        .map_err(|_| StreamingError::Entropy)?;
    encrypt_stream_full_deterministic(dek, identity, plaintext, chunk_size, &salt, &header_nonce)
}

/// Encrypts a full payload into an ASTSTR02 envelope with caller-supplied salt and nonce (KATs only).
#[doc(hidden)]
pub fn encrypt_stream_full_deterministic(
    dek: &[u8; DEK_BYTES],
    identity: &EnvelopeIdentity,
    plaintext: &[u8],
    chunk_size: usize,
    salt: &[u8; SALT_BYTES],
    header_nonce: &[u8; NONCE_BYTES],
) -> Result<Vec<u8>, StreamingError> {
    if !(MIN_CHUNK_BYTES..=MAX_CHUNK_BYTES).contains(&chunk_size) {
        return Err(StreamingError::InvalidFormat);
    }
    let identity_aad = identity.canonical_aad(&STREAM_MAGIC, CIPHER_SUITE_AES_256_GCM)?;
    let keys = derive_stream_keys(dek, salt, &identity_aad)?;

    let mut outer = Vec::with_capacity(8 + 1 + SALT_BYTES + NONCE_BYTES);
    outer.extend_from_slice(&STREAM_MAGIC);
    outer.push(CIPHER_SUITE_AES_256_GCM);
    outer.extend_from_slice(salt);
    outer.extend_from_slice(header_nonce);

    let chunk_size_u32 = u32::try_from(chunk_size).map_err(|_| StreamingError::InvalidFormat)?;
    let plaintext_len_u64 =
        u64::try_from(plaintext.len()).map_err(|_| StreamingError::InvalidPlaintext)?;
    let mut header_pt = [0_u8; STREAM_HEADER_PLAINTEXT_BYTES];
    header_pt[..4].copy_from_slice(&chunk_size_u32.to_be_bytes());
    header_pt[4..12].copy_from_slice(&plaintext_len_u64.to_be_bytes());

    let h_aad = header_outer_aad(&outer, &identity_aad);
    let header_ct = aes_gcm_seal(&keys.header_key, header_nonce, &h_aad, &header_pt)?;

    let mut header_frame = Vec::with_capacity(STREAM_HEADER_FRAME_BYTES);
    header_frame.extend_from_slice(&outer);
    header_frame.extend_from_slice(&header_ct);

    let digest_val = digest(&SHA256, &header_frame);
    let mut header_digest = [0_u8; 32];
    header_digest.copy_from_slice(digest_val.as_ref());

    let total_chunks = if plaintext.is_empty() {
        1
    } else {
        plaintext.len().div_ceil(chunk_size)
    };
    let mut out =
        Vec::with_capacity(STREAM_HEADER_FRAME_BYTES + plaintext.len() + total_chunks * TAG_BYTES);
    out.extend_from_slice(&header_frame);

    for idx in 0..total_chunks {
        let start = idx * chunk_size;
        let end = (start + chunk_size).min(plaintext.len());
        let slice = if plaintext.is_empty() {
            &[][..]
        } else {
            &plaintext[start..end]
        };
        let is_final = idx + 1 == total_chunks;
        let idx_u32 = u32::try_from(idx).map_err(|_| StreamingError::InvalidPlaintext)?;
        let nonce = chunk_nonce(&keys.nonce_prefix, idx_u32, is_final);
        let c_aad = chunk_aad(&header_digest, idx_u32, is_final);
        let ct = aes_gcm_seal(&keys.chunk_key, &nonce, &c_aad, slice)?;
        out.extend_from_slice(&ct);
    }
    Ok(out)
}

/// Parses and authenticates an ASTSTR02 stream header frame.
pub fn parse_stream_header(
    dek: &[u8; DEK_BYTES],
    identity: &EnvelopeIdentity,
    header_bytes: &[u8],
) -> Result<StreamHeader, StreamingError> {
    if header_bytes.len() < STREAM_HEADER_FRAME_BYTES {
        return Err(StreamingError::InvalidFormat);
    }
    let frame = &header_bytes[..STREAM_HEADER_FRAME_BYTES];
    if frame[..8] != STREAM_MAGIC || frame[8] != CIPHER_SUITE_AES_256_GCM {
        return Err(StreamingError::InvalidFormat);
    }
    let identity_aad = identity.canonical_aad(&STREAM_MAGIC, CIPHER_SUITE_AES_256_GCM)?;
    let outer = &frame[..8 + 1 + SALT_BYTES + NONCE_BYTES];
    let mut salt = [0_u8; SALT_BYTES];
    salt.copy_from_slice(&frame[9..9 + SALT_BYTES]);
    let mut header_nonce = [0_u8; NONCE_BYTES];
    header_nonce.copy_from_slice(&frame[9 + SALT_BYTES..9 + SALT_BYTES + NONCE_BYTES]);
    let keys = derive_stream_keys(dek, &salt, &identity_aad)?;
    let h_aad = header_outer_aad(outer, &identity_aad);
    let header_ct = &frame[9 + SALT_BYTES + NONCE_BYTES..];
    let pt = aes_gcm_open(&keys.header_key, &header_nonce, &h_aad, header_ct)?;
    if pt.len() != STREAM_HEADER_PLAINTEXT_BYTES {
        return Err(StreamingError::InvalidFormat);
    }
    let chunk_size = u32::from_be_bytes([pt[0], pt[1], pt[2], pt[3]]);
    let plaintext_len =
        u64::from_be_bytes([pt[4], pt[5], pt[6], pt[7], pt[8], pt[9], pt[10], pt[11]]);
    let chunk_size_usize =
        usize::try_from(chunk_size).map_err(|_| StreamingError::InvalidFormat)?;
    if !(MIN_CHUNK_BYTES..=MAX_CHUNK_BYTES).contains(&chunk_size_usize) {
        return Err(StreamingError::InvalidFormat);
    }
    let digest_val = digest(&SHA256, frame);
    let mut header_digest = [0_u8; 32];
    header_digest.copy_from_slice(digest_val.as_ref());
    Ok(StreamHeader {
        cipher_suite: CIPHER_SUITE_AES_256_GCM,
        salt,
        header_nonce,
        chunk_size,
        plaintext_len,
        header_digest,
    })
}

/// Translates a plaintext byte range `[start, end)` into exact ciphertext bounds.
pub fn range_to_ciphertext_bounds(
    header: &StreamHeader,
    start: u64,
    end: u64,
) -> Result<CiphertextRange, StreamingError> {
    let chunk_size_usize =
        usize::try_from(header.chunk_size).map_err(|_| StreamingError::InvalidFormat)?;
    if !(MIN_CHUNK_BYTES..=MAX_CHUNK_BYTES).contains(&chunk_size_usize) {
        return Err(StreamingError::InvalidFormat);
    }
    if start >= end || end > header.plaintext_len {
        return Err(StreamingError::InvalidRange);
    }
    let chunk_size = u64::from(header.chunk_size);
    let stride = chunk_size
        .checked_add(TAG_BYTES as u64)
        .ok_or(StreamingError::InvalidRange)?;
    let first_chunk_u64 = start / chunk_size;
    let last_chunk_u64 = (end - 1) / chunk_size;
    let first_chunk = u32::try_from(first_chunk_u64).map_err(|_| StreamingError::InvalidRange)?;
    let last_chunk = u32::try_from(last_chunk_u64).map_err(|_| StreamingError::InvalidRange)?;

    let total_chunks = header.plaintext_len.div_ceil(chunk_size);
    let last_chunk_plain_len = if last_chunk_u64 + 1 == total_chunks {
        let rem = header.plaintext_len % chunk_size;
        if rem == 0 { chunk_size } else { rem }
    } else {
        chunk_size
    };

    let header_len = STREAM_HEADER_FRAME_BYTES as u64;
    let ct_start = first_chunk_u64
        .checked_mul(stride)
        .and_then(|v| v.checked_add(header_len))
        .ok_or(StreamingError::InvalidRange)?;
    let ct_end = last_chunk_u64
        .checked_mul(stride)
        .and_then(|v| v.checked_add(header_len))
        .and_then(|v| v.checked_add(last_chunk_plain_len))
        .and_then(|v| v.checked_add(TAG_BYTES as u64))
        .ok_or(StreamingError::InvalidRange)?;

    let leading_trim =
        usize::try_from(start % chunk_size).map_err(|_| StreamingError::InvalidRange)?;
    let requested_len = usize::try_from(end - start).map_err(|_| StreamingError::InvalidRange)?;

    Ok(CiphertextRange {
        first_chunk,
        last_chunk,
        ciphertext_start: ct_start,
        ciphertext_end: ct_end,
        leading_trim,
        requested_len,
    })
}

/// Decrypts an entire ASTSTR02 streaming envelope.
pub fn decrypt_stream_full(
    dek: &[u8; DEK_BYTES],
    identity: &EnvelopeIdentity,
    envelope: &[u8],
) -> Result<Zeroizing<Vec<u8>>, StreamingError> {
    let header = parse_stream_header(dek, identity, envelope)?;
    let identity_aad = identity.canonical_aad(&STREAM_MAGIC, CIPHER_SUITE_AES_256_GCM)?;
    let keys = derive_stream_keys(dek, &header.salt, &identity_aad)?;
    let chunk_size =
        usize::try_from(header.chunk_size).map_err(|_| StreamingError::InvalidFormat)?;
    let total_plain =
        usize::try_from(header.plaintext_len).map_err(|_| StreamingError::InvalidFormat)?;
    let total_chunks = if total_plain == 0 {
        1
    } else {
        total_plain.div_ceil(chunk_size)
    };
    let expected_len = STREAM_HEADER_FRAME_BYTES
        .checked_add(total_plain)
        .and_then(|v| v.checked_add(total_chunks.checked_mul(TAG_BYTES)?))
        .ok_or(StreamingError::InvalidFormat)?;
    if envelope.len() != expected_len {
        return Err(StreamingError::InvalidFormat);
    }

    let mut out = Zeroizing::new(Vec::with_capacity(total_plain));
    let mut cursor = STREAM_HEADER_FRAME_BYTES;
    for idx in 0..total_chunks {
        let is_final = idx + 1 == total_chunks;
        let plain_len = if total_plain == 0 {
            0
        } else if is_final {
            let rem = total_plain % chunk_size;
            if rem == 0 { chunk_size } else { rem }
        } else {
            chunk_size
        };
        let ct_len = plain_len + TAG_BYTES;
        let idx_u32 = u32::try_from(idx).map_err(|_| StreamingError::InvalidFormat)?;
        let nonce = chunk_nonce(&keys.nonce_prefix, idx_u32, is_final);
        let c_aad = chunk_aad(&header.header_digest, idx_u32, is_final);
        let pt = aes_gcm_open(
            &keys.chunk_key,
            &nonce,
            &c_aad,
            &envelope[cursor..cursor + ct_len],
        )?;
        out.extend_from_slice(&pt);
        cursor += ct_len;
    }
    Ok(out)
}

/// Decrypts a previously fetched ciphertext slice corresponding to `range`.
pub fn decrypt_stream_range(
    dek: &[u8; DEK_BYTES],
    identity: &EnvelopeIdentity,
    header: &StreamHeader,
    range: &CiphertextRange,
    ciphertext_slice: &[u8],
) -> Result<Zeroizing<Vec<u8>>, StreamingError> {
    let chunk_size = u64::from(header.chunk_size);
    let plain_start = u64::from(range.first_chunk)
        .checked_mul(chunk_size)
        .and_then(|v| v.checked_add(range.leading_trim as u64))
        .ok_or(StreamingError::InvalidRange)?;
    let plain_end = plain_start
        .checked_add(range.requested_len as u64)
        .ok_or(StreamingError::InvalidRange)?;
    let recomputed = range_to_ciphertext_bounds(header, plain_start, plain_end)?;
    if recomputed != *range {
        return Err(StreamingError::InvalidRange);
    }

    let expected_ct_len = usize::try_from(
        range
            .ciphertext_end
            .checked_sub(range.ciphertext_start)
            .ok_or(StreamingError::InvalidRange)?,
    )
    .map_err(|_| StreamingError::InvalidRange)?;
    if ciphertext_slice.len() != expected_ct_len {
        return Err(StreamingError::InvalidFormat);
    }

    let identity_aad = identity.canonical_aad(&STREAM_MAGIC, CIPHER_SUITE_AES_256_GCM)?;
    let keys = derive_stream_keys(dek, &header.salt, &identity_aad)?;
    let total_chunks = header.plaintext_len.div_ceil(chunk_size);

    let chunk_count = usize::try_from(u64::from(range.last_chunk - range.first_chunk) + 1)
        .map_err(|_| StreamingError::InvalidRange)?;
    let max_plain_cap = chunk_count
        .checked_mul(usize::try_from(header.chunk_size).map_err(|_| StreamingError::InvalidRange)?)
        .ok_or(StreamingError::InvalidRange)?;
    let mut combined = Zeroizing::new(Vec::with_capacity(max_plain_cap));
    let mut cursor = 0_usize;
    for idx in range.first_chunk..=range.last_chunk {
        let idx_u64 = u64::from(idx);
        let is_final = idx_u64 + 1 == total_chunks;
        let plain_len = if is_final {
            let rem = header.plaintext_len % chunk_size;
            if rem == 0 { chunk_size } else { rem }
        } else {
            chunk_size
        };
        let ct_len = usize::try_from(plain_len + TAG_BYTES as u64)
            .map_err(|_| StreamingError::InvalidRange)?;
        let end_cursor = cursor
            .checked_add(ct_len)
            .ok_or(StreamingError::InvalidFormat)?;
        if end_cursor > ciphertext_slice.len() {
            return Err(StreamingError::InvalidFormat);
        }
        let nonce = chunk_nonce(&keys.nonce_prefix, idx, is_final);
        let c_aad = chunk_aad(&header.header_digest, idx, is_final);
        let pt = aes_gcm_open(
            &keys.chunk_key,
            &nonce,
            &c_aad,
            &ciphertext_slice[cursor..end_cursor],
        )?;
        combined.extend_from_slice(&pt);
        cursor = end_cursor;
    }
    let end = range
        .leading_trim
        .checked_add(range.requested_len)
        .ok_or(StreamingError::InvalidRange)?;
    if end > combined.len() {
        return Err(StreamingError::InvalidRange);
    }
    Ok(Zeroizing::new(combined[range.leading_trim..end].to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_single_shot_streaming_and_range_reads() {
        let dek = [0x42_u8; DEK_BYTES];
        let id = EnvelopeIdentity {
            object_id: "repo/pack-01".to_string(),
            incarnation_id: "v1".to_string(),
            resource_type: "git_pack".to_string(),
            purpose: "pack_object".to_string(),
        };

        let ss = encrypt_single_shot(&dek, &id, b"hello-astenv02").expect("seal");
        assert_eq!(
            decrypt_single_shot(&dek, &id, &ss)
                .expect("open")
                .as_slice(),
            b"hello-astenv02"
        );

        let payload: Vec<u8> = (0..1000).map(|i| (i % 251) as u8).collect();
        let env = encrypt_stream_full(&dek, &id, &payload, 128).expect("stream seal");
        let full = decrypt_stream_full(&dek, &id, &env).expect("stream open");
        assert_eq!(full.as_slice(), payload.as_slice());

        let header = parse_stream_header(&dek, &id, &env).expect("header");
        let range = range_to_ciphertext_bounds(&header, 100, 420).expect("bounds");
        let ct_slice = &env[range.ciphertext_start as usize..range.ciphertext_end as usize];
        let partial = decrypt_stream_range(&dek, &id, &header, &range, ct_slice).expect("range");
        assert_eq!(partial.as_slice(), &payload[100..420]);
        assert_eq!(multipart_part_bytes(DEFAULT_CHUNK_BYTES), Some(5_309_712));
    }
}
