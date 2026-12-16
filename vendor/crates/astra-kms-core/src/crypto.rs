//! AES-256-GCM operations with a single-use generated data-key result.

use alloc::{boxed::Box, vec::Vec};
use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use core::{future::Future, pin::Pin};
use zeroize::Zeroizing;

use crate::{
    CanonicalContext, Envelope, Error, GeneratedDataKey, ImmutableKeyId, KeyPolicy,
    MAX_PLAINTEXT_BYTES, ProviderBinding, SecretBytes, UnwrappedDataKey,
};

/// Boxed asynchronous result of one data-key generation and its provider evidence.
pub type GenerateFuture<'a, E> =
    Pin<Box<dyn Future<Output = Result<(GeneratedDataKey, E), Error>> + Send + 'a>>;

/// A generate-only capability. The implementation must return a fresh OS-generated 256-bit
/// plaintext key, its wrapped representation, and its actual immutable key identity.
///
/// This call may be externally side-effecting. Provider implementations must report ambiguous
/// outcomes honestly and must not silently retry generation or fall back to another key source.
pub trait GenerateDataKey: Send + Sync {
    /// Evidence returned by the provider with this generation, such as the native signed
    /// generation receipt. A restricted legacy adapter may use `()`; it cannot claim native
    /// witnessed admission on that basis.
    type Evidence: Send;

    /// Generates one data key under the exact requested immutable identity and context.
    /// A native implementation must be scoped to one authority-issued generation ticket and
    /// must bind its evidence to that ticket and the returned key. The core does not issue or
    /// validate the ticket.
    fn generate<'a>(
        &'a self,
        requested: &'a ImmutableKeyId,
        binding: &'a ProviderBinding,
    ) -> GenerateFuture<'a, Self::Evidence>;
}

/// One encrypted envelope and its undropped provider generation evidence.
///
/// The caller must validate and admit both through its authoritative workflow before persisting
/// or using the envelope. The core neither interprets the evidence nor marks a write admitted.
pub struct EncryptedValue<E> {
    envelope: Envelope,
    generation_evidence: E,
}

impl<E> EncryptedValue<E> {
    /// Consumes this result so the caller can submit the evidence and exact envelope together.
    #[must_use]
    pub fn into_parts(self) -> (Envelope, E) {
        (self.envelope, self.generation_evidence)
    }
}

/// A separately authorized, lower-level unwrap-only capability.
///
/// The complete canonical envelope is supplied so an adapter can recompute its digest instead
/// of trusting a caller-provided digest. A native runtime must independently verify its grant,
/// exact admitted envelope, current witness state, and audit receipt before calling its key
/// backend. This trait is not the grant-bound native service protocol, and implementing it does
/// not provide that policy or process isolation.
pub trait UnwrapDataKey: Send + Sync {
    /// Unwraps the data key for one complete envelope under the trusted provider binding.
    fn unwrap<'a>(
        &'a self,
        envelope: &'a Envelope,
        binding: &'a ProviderBinding,
    ) -> Pin<Box<dyn Future<Output = Result<UnwrappedDataKey, Error>> + Send + 'a>>;
}

trait Entropy {
    fn fill(&self, out: &mut [u8]) -> Result<(), Error>;
}

impl Entropy for SystemRandom {
    fn fill(&self, out: &mut [u8]) -> Result<(), Error> {
        SecureRandom::fill(self, out).map_err(|_| Error::EntropyUnavailable)
    }
}

/// Encrypts one bounded value using a fresh provider data key and an OS-generated nonce.
///
/// The returned envelope is not persistent until the caller obtains an independently witnessed
/// exact-version/digest admission and durably publishes its matching bytes. The caller must
/// perform provider I/O outside application database transactions and revalidate before commit.
pub async fn encrypt<W: GenerateDataKey>(
    writer: &W,
    expected_context: &CanonicalContext,
    policy: &KeyPolicy,
    plaintext: &SecretBytes,
) -> Result<EncryptedValue<W::Evidence>, Error> {
    encrypt_with_entropy(
        writer,
        &SystemRandom::new(),
        expected_context,
        policy,
        plaintext,
    )
    .await
}

async fn encrypt_with_entropy<W: GenerateDataKey, R: Entropy>(
    writer: &W,
    entropy: &R,
    expected_context: &CanonicalContext,
    policy: &KeyPolicy,
    plaintext: &SecretBytes,
) -> Result<EncryptedValue<W::Evidence>, Error> {
    if plaintext.len() > MAX_PLAINTEXT_BYTES {
        return Err(Error::InvalidInput);
    }
    let mut nonce = [0_u8; 12];
    entropy.fill(&mut nonce)?;
    let binding = ProviderBinding::from_context(expected_context);
    let (generated, generation_evidence) = writer.generate(policy.write_key(), &binding).await?;
    let (returned_id, wrapped_key, plaintext_key) = generated.into_parts();
    if &returned_id != policy.write_key() {
        return Err(Error::AuthenticationFailed);
    }
    let aad = Envelope::aad_bytes(
        expected_context,
        &returned_id,
        &wrapped_key,
        &nonce,
        plaintext.len(),
    );
    let unbound = UnboundKey::new(&AES_256_GCM, plaintext_key.expose())
        .map_err(|_| Error::AuthenticationFailed)?;
    let cipher = LessSafeKey::new(unbound);
    let mut ciphertext = Zeroizing::new(Vec::from(plaintext.expose()));
    let tag = cipher
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            ciphertext.as_mut_slice(),
        )
        .map_err(|_| Error::AuthenticationFailed)?;
    let mut tag_bytes = [0_u8; 16];
    tag_bytes.copy_from_slice(tag.as_ref());
    let envelope = Envelope::from_parts(
        expected_context.clone(),
        returned_id,
        wrapped_key,
        nonce,
        core::mem::take(&mut *ciphertext),
        tag_bytes,
    )?;
    Ok(EncryptedValue {
        envelope,
        generation_evidence,
    })
}

/// Decrypts only after checking caller-trusted expected context and admitted key identity.
///
/// This local AEAD check detects metadata/ciphertext tampering. It does not determine whether an
/// otherwise authentic older envelope is the current admitted version; the application/runtime
/// must compare the complete digest and version against its independent authority before release.
pub async fn decrypt<R: UnwrapDataKey>(
    reader: &R,
    expected_context: &CanonicalContext,
    policy: &KeyPolicy,
    envelope: &Envelope,
) -> Result<SecretBytes, Error> {
    if envelope.context() != expected_context || !policy.admits_read(envelope.key_id()) {
        return Err(Error::Denied);
    }
    let binding = ProviderBinding::from_context(expected_context);
    let (returned_id, plaintext_key) = reader.unwrap(envelope, &binding).await?.into_parts();
    if &returned_id != envelope.key_id() {
        return Err(Error::AuthenticationFailed);
    }
    let unbound = UnboundKey::new(&AES_256_GCM, plaintext_key.expose())
        .map_err(|_| Error::AuthenticationFailed)?;
    let cipher = LessSafeKey::new(unbound);
    let mut body = Zeroizing::new(envelope.ciphertext_and_tag());
    let aad = envelope.aad();
    let length = cipher
        .open_in_place(
            Nonce::assume_unique_for_key(envelope.nonce()),
            Aad::from(aad),
            body.as_mut_slice(),
        )
        .map_err(|_| Error::AuthenticationFailed)?
        .len();
    body.truncate(length);
    SecretBytes::new(core::mem::take(&mut *body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SecretKey;
    use alloc::{string::String, vec};
    use core::sync::atomic::{AtomicUsize, Ordering};
    extern crate std;
    use std::sync::Mutex;
    use std::task::{Context, Poll, Waker};

    const KEY_ID: &str = "urn:astra:kms:key:v1:00112233445566778899aabbccddeeff";
    const OLD_KEY_ID: &str = "urn:astra:kms:key:v1:ffeeddccbbaa99887766554433221100";
    const DATA_KEY: [u8; 32] = [0x11; 32];

    struct FakeProvider {
        generate_calls: AtomicUsize,
        unwrap_calls: AtomicUsize,
        last_unwrap_envelope: Mutex<Option<Vec<u8>>>,
        returned_id: ImmutableKeyId,
    }

    impl FakeProvider {
        fn new(returned_id: &str) -> Self {
            Self {
                generate_calls: AtomicUsize::new(0),
                unwrap_calls: AtomicUsize::new(0),
                last_unwrap_envelope: Mutex::new(None),
                returned_id: ImmutableKeyId::new(returned_id).unwrap(),
            }
        }
    }

    impl GenerateDataKey for FakeProvider {
        type Evidence = u64;

        fn generate<'a>(
            &'a self,
            _requested: &'a ImmutableKeyId,
            _binding: &'a ProviderBinding,
        ) -> GenerateFuture<'a, Self::Evidence> {
            Box::pin(async move {
                self.generate_calls.fetch_add(1, Ordering::SeqCst);
                GeneratedDataKey::new(
                    self.returned_id.clone(),
                    vec![0x44; 48],
                    SecretKey::new(DATA_KEY),
                )
                .map(|generated| (generated, 42))
            })
        }
    }

    impl UnwrapDataKey for FakeProvider {
        fn unwrap<'a>(
            &'a self,
            envelope: &'a Envelope,
            _binding: &'a ProviderBinding,
        ) -> Pin<Box<dyn Future<Output = Result<UnwrappedDataKey, Error>> + Send + 'a>> {
            Box::pin(async move {
                self.unwrap_calls.fetch_add(1, Ordering::SeqCst);
                *self.last_unwrap_envelope.lock().unwrap() = Some(envelope.encode());
                Ok(UnwrappedDataKey::new(
                    self.returned_id.clone(),
                    SecretKey::new(DATA_KEY),
                ))
            })
        }
    }

    fn run<F: Future>(future: F) -> F::Output {
        let mut future = core::pin::pin!(future);
        let mut context = Context::from_waker(Waker::noop());
        loop {
            match future.as_mut().poll(&mut context) {
                Poll::Ready(value) => return value,
                Poll::Pending => std::thread::yield_now(),
            }
        }
    }

    struct FixedEntropy;
    impl Entropy for FixedEntropy {
        fn fill(&self, out: &mut [u8]) -> Result<(), Error> {
            out.copy_from_slice(&[0x22; 12]);
            Ok(())
        }
    }

    struct FailedEntropy;
    impl Entropy for FailedEntropy {
        fn fill(&self, _out: &mut [u8]) -> Result<(), Error> {
            Err(Error::EntropyUnavailable)
        }
    }

    fn context(version: u64) -> CanonicalContext {
        CanonicalContext::new(
            "infra.tools",
            "synthetic",
            "provider.credential",
            "tenant:01",
            "resource:01",
            version,
        )
        .unwrap()
    }

    fn policy() -> KeyPolicy {
        KeyPolicy::new(ImmutableKeyId::new(KEY_ID).unwrap(), vec![]).unwrap()
    }

    fn hex(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut result = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            result.push(HEX[(byte >> 4) as usize] as char);
            result.push(HEX[(byte & 0xf) as usize] as char);
        }
        result
    }

    #[test]
    fn roundtrip_and_authentication_of_every_metadata_class() {
        let writer = FakeProvider::new(KEY_ID);
        let plaintext = SecretBytes::new(b"synthetic-only-credential".to_vec()).unwrap();
        let (envelope, evidence) = run(encrypt_with_entropy(
            &writer,
            &FixedEntropy,
            &context(7),
            &policy(),
            &plaintext,
        ))
        .unwrap()
        .into_parts();
        assert_eq!(evidence, 42);
        assert_eq!(writer.generate_calls.load(Ordering::SeqCst), 1);
        let encoded = envelope.encode();
        assert_eq!(Envelope::parse(&encoded).unwrap().encode(), encoded);
        let reader = FakeProvider::new(KEY_ID);
        assert_eq!(
            run(decrypt(&reader, &context(7), &policy(), &envelope))
                .unwrap()
                .expose(),
            plaintext.expose()
        );
        assert_eq!(reader.unwrap_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            reader.last_unwrap_envelope.lock().unwrap().as_deref(),
            Some(encoded.as_slice())
        );

        // Context, key, wrapped key, nonce, ciphertext and tag cannot be substituted, even
        // when a deliberately permissive fake unwrap returns the same data key each time.
        for index in [
            28,
            28 + context(7).encode().len(),
            28 + context(7).encode().len() + KEY_ID.len(),
            16,
            encoded.len() - 17,
            encoded.len() - 1,
        ] {
            let mut changed = encoded.clone();
            changed[index] ^= 1;
            if let Ok(parsed) = Envelope::parse(&changed) {
                assert!(run(decrypt(&reader, &context(7), &policy(), &parsed)).is_err());
            }
        }
        assert_ne!(
            envelope.digest(),
            Envelope::parse(&{
                let mut changed = encoded.clone();
                changed[encoded.len() - 1] ^= 1;
                changed
            })
            .unwrap()
            .digest()
        );
    }

    #[test]
    fn wrong_context_and_unadmitted_key_deny_before_unwrap() {
        let writer = FakeProvider::new(KEY_ID);
        let envelope = run(encrypt_with_entropy(
            &writer,
            &FixedEntropy,
            &context(7),
            &policy(),
            &SecretBytes::new(vec![1]).unwrap(),
        ))
        .unwrap()
        .into_parts()
        .0;
        let reader = FakeProvider::new(KEY_ID);
        assert!(matches!(
            run(decrypt(&reader, &context(8), &policy(), &envelope)),
            Err(Error::Denied)
        ));
        let old_only = KeyPolicy::new(ImmutableKeyId::new(OLD_KEY_ID).unwrap(), vec![]).unwrap();
        assert!(matches!(
            run(decrypt(&reader, &context(7), &old_only, &envelope)),
            Err(Error::Denied)
        ));
        assert_eq!(reader.unwrap_calls.load(Ordering::SeqCst), 0);
        let with_old = KeyPolicy::new(
            ImmutableKeyId::new(OLD_KEY_ID).unwrap(),
            vec![ImmutableKeyId::new(KEY_ID).unwrap()],
        )
        .unwrap();
        assert!(run(decrypt(&reader, &context(7), &with_old, &envelope)).is_ok());
    }

    #[test]
    fn provider_identity_and_entropy_fail_closed() {
        let mismatch = FakeProvider::new(OLD_KEY_ID);
        let secret = SecretBytes::new(vec![9]).unwrap();
        assert!(matches!(
            run(encrypt_with_entropy(
                &mismatch,
                &FixedEntropy,
                &context(1),
                &policy(),
                &secret
            )),
            Err(Error::AuthenticationFailed)
        ));
        let provider = FakeProvider::new(KEY_ID);
        assert!(matches!(
            run(encrypt_with_entropy(
                &provider,
                &FailedEntropy,
                &context(1),
                &policy(),
                &secret
            )),
            Err(Error::EntropyUnavailable)
        ));
        assert_eq!(provider.generate_calls.load(Ordering::SeqCst), 0);
        let envelope = run(encrypt_with_entropy(
            &provider,
            &FixedEntropy,
            &context(1),
            &policy(),
            &secret,
        ))
        .unwrap()
        .into_parts()
        .0;
        let wrong_reader = FakeProvider::new(OLD_KEY_ID);
        assert!(matches!(
            run(decrypt(&wrong_reader, &context(1), &policy(), &envelope)),
            Err(Error::AuthenticationFailed)
        ));
    }

    #[test]
    fn boundaries_and_redacted_debug() {
        let provider = FakeProvider::new(KEY_ID);
        for length in [0, 1, MAX_PLAINTEXT_BYTES] {
            let secret = SecretBytes::new(vec![0xa5; length]).unwrap();
            let envelope = run(encrypt_with_entropy(
                &provider,
                &FixedEntropy,
                &context(1),
                &policy(),
                &secret,
            ))
            .unwrap()
            .into_parts()
            .0;
            assert_eq!(
                run(decrypt(&provider, &context(1), &policy(), &envelope))
                    .unwrap()
                    .len(),
                length
            );
        }
        assert!(SecretBytes::new(vec![0xa5; MAX_PLAINTEXT_BYTES + 1]).is_err());
        let secret = SecretBytes::new(b"secret-canary-713".to_vec()).unwrap();
        assert!(!alloc::format!("{secret:?}").contains("secret-canary-713"));
        assert!(!alloc::format!("{:?}", SecretKey::new(DATA_KEY)).contains("11"));
        let marked_context = CanonicalContext::new(
            "app",
            "test",
            "purpose",
            "tenant_canary_713",
            "resource_canary_713",
            1,
        )
        .unwrap();
        let marked_envelope = run(encrypt_with_entropy(
            &provider,
            &FixedEntropy,
            &marked_context,
            &policy(),
            &secret,
        ))
        .unwrap()
        .into_parts()
        .0;
        assert!(!alloc::format!("{marked_context:?}").contains("tenant_canary_713"));
        let debug = alloc::format!("{marked_envelope:?}");
        assert!(!debug.contains("tenant_canary_713"));
        assert!(!debug.contains("resource_canary_713"));
        assert!(!debug.contains("secret-canary-713"));
        assert!(!debug.contains(KEY_ID));
    }

    #[test]
    fn frozen_new_format_vector() {
        let provider = FakeProvider::new(KEY_ID);
        let envelope = run(encrypt_with_entropy(
            &provider,
            &FixedEntropy,
            &context(7),
            &policy(),
            &SecretBytes::new(b"synthetic-only-credential".to_vec()).unwrap(),
        ))
        .unwrap()
        .into_parts()
        .0;
        // Frozen independently with Node/OpenSSL AES-256-GCM and SHA-256, not this Rust API.
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../fixtures/generic-v1/known-answer.json"
        ))
        .unwrap();
        assert_eq!(
            hex(&context(7).encode()),
            fixture["context_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex(ProviderBinding::from_context(&context(7)).digest()),
            fixture["provider_context_sha256"].as_str().unwrap()
        );
        assert_eq!(
            hex(&envelope.digest()),
            fixture["envelope_sha256"].as_str().unwrap()
        );
        let encoded_hex = hex(&envelope.encode());
        let body_and_tag = alloc::format!(
            "{}{}",
            fixture["ciphertext_hex"].as_str().unwrap(),
            fixture["tag_hex"].as_str().unwrap()
        );
        assert!(encoded_hex.ends_with(&body_and_tag));
        assert_eq!(
            hex(&context(7).encode()),
            "414b435801000b696e6672612e746f6f6c73000973796e746865746963001370726f76696465722e63726564656e7469616c000974656e616e743a3031000b7265736f757263653a30310000000000000007"
        );
        assert_eq!(
            hex(ProviderBinding::from_context(&context(7)).digest()),
            "06b93b21b8f6f5db5cc9e44c1d24fe4410afddb49ca6de18d1961418ade05521"
        );
        assert_eq!(
            hex(&envelope.encode()),
            "414b454e010100520035003000000019222222222222222222222222414b435801000b696e6672612e746f6f6c73000973796e746865746963001370726f76696465722e63726564656e7469616c000974656e616e743a3031000b7265736f757263653a3031000000000000000775726e3a61737472613a6b6d733a6b65793a76313a3030313132323333343435353636373738383939616162626363646465656666444444444444444444444444444444444444444444444444444444444444444444444444444444444444444444444444648e693da8aaeb368612b15224dfc4b66df6a98704f5c52a3ea755d188730f64a97a5c12ee63790141"
        );
        assert_eq!(
            hex(&envelope.digest()),
            "92f1628ddc1d2dc6766d1942ce553dd4ff713796be41bd15ac8723735b159641"
        );
    }
}
