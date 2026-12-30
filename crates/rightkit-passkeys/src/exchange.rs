#![forbid(unsafe_code)]
//! A passkey as another manager hands it over and takes it: the members of a FIDO Credential Exchange Format 1.0
//! `passkey` credential. The private key crosses as PKCS#8 DER, the PRF secrets as `hmacCredentials` and the largeBlob
//! raw-DEFLATE compressed. This module converts values; reading and writing the document is `rightkit-vault-import`.

use core::fmt;

use base64ct::{Base64UrlUnpadded, Encoding};
use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey, PrivateKeyInfoRef};
use p256::SecretKey;
use serde_json::Map;
use zeroize::{Zeroize, Zeroizing};

use crate::credential::{CounterPolicy, PasskeyCredential};
use crate::error::PasskeyError;
use crate::extensions::{CredRandom, MAX_LARGE_BLOB_LEN};

const DEFLATE_LEVEL: u8 = 6;

/// The `largeBlob` member: `data` is base64url of the raw-DEFLATE compressed blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExchangedLargeBlob {
    pub uncompressed_size: u64,
    pub data: String,
}

/// The `hmacCredentials` member: the two PRF secrets, base64url of 32 bytes each.
#[derive(Clone, PartialEq, Eq)]
pub struct ExchangedHmac {
    pub with_uv: Zeroizing<String>,
    pub without_uv: Zeroizing<String>,
}

/// One passkey in exchange form. Binary members are base64url without padding.
#[derive(Clone, PartialEq, Eq)]
pub struct ExchangedPasskey {
    pub credential_id: String,
    pub rp_id: String,
    pub user_handle: String,
    pub user_name: String,
    pub user_display_name: String,
    /// The private key, PKCS#8 DER.
    pub key: Zeroizing<String>,
    pub hmac: Option<ExchangedHmac>,
    pub large_blob: Option<ExchangedLargeBlob>,
}

impl fmt::Debug for ExchangedPasskey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExchangedPasskey")
            .field("rp_id", &self.rp_id)
            .field("key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

fn decode(text: &str, field: &'static str) -> Result<Vec<u8>, PasskeyError> {
    // Some exporters pad; the values are the same.
    Base64UrlUnpadded::decode_vec(text.trim_end_matches('='))
        .map_err(|_| PasskeyError::InvalidRecord(field))
}

fn secret32(text: &str) -> Result<Zeroizing<[u8; 32]>, PasskeyError> {
    let bytes = Zeroizing::new(decode(text, "cred_random")?);
    <[u8; 32]>::try_from(bytes.as_slice())
        .map(Zeroizing::new)
        .map_err(|_| PasskeyError::InvalidRecord("cred_random"))
}

fn private_scalar(key: &str) -> Result<Zeroizing<[u8; 32]>, PasskeyError> {
    let der = Zeroizing::new(decode(key, "private_key")?);
    let Ok(secret) = SecretKey::from_pkcs8_der(&der) else {
        // A well-formed key of another algorithm (ML-DSA, RSA, Ed25519) is told apart from a damaged one.
        return Err(match PrivateKeyInfoRef::try_from(der.as_slice()) {
            Ok(_) => PasskeyError::UnsupportedAlgorithm,
            Err(_) => PasskeyError::InvalidRecord("private_key"),
        });
    };
    let mut bytes = secret.to_bytes();
    let mut scalar = Zeroizing::new([0u8; 32]);
    for (slot, byte) in scalar.iter_mut().zip(bytes.iter()) {
        *slot = *byte;
    }
    bytes.zeroize();
    Ok(scalar)
}

impl PasskeyCredential {
    /// A credential taken over from another manager. It is a synced credential: backup eligible, counter 0, and BS
    /// off until the caller has it backed up ([`PasskeyCredential::set_backup_state`]). `created_at` is Unix seconds.
    /// Every invariant of a stored record is checked; an algorithm other than ES256 is `UnsupportedAlgorithm`.
    pub fn from_exchange(source: &ExchangedPasskey, created_at: u64) -> Result<Self, PasskeyError> {
        let cred_random = source
            .hmac
            .as_ref()
            .map(|h| {
                Ok::<_, PasskeyError>(CredRandom {
                    with_uv: secret32(&h.with_uv)?,
                    without_uv: secret32(&h.without_uv)?,
                })
            })
            .transpose()?;
        let large_blob = source
            .large_blob
            .as_ref()
            .map(|blob| {
                let packed = decode(&blob.data, "large_blob")?;
                let plain = decompress_to_vec_with_limit(&packed, MAX_LARGE_BLOB_LEN)
                    .map(Zeroizing::new)
                    .map_err(|_| PasskeyError::InvalidRecord("large_blob"))?;
                if plain.len() as u64 != blob.uncompressed_size {
                    return Err(PasskeyError::InvalidRecord("large_blob"));
                }
                Ok(plain)
            })
            .transpose()?;
        let credential = PasskeyCredential {
            credential_id: decode(&source.credential_id, "credential_id")?,
            rp_id: source.rp_id.to_ascii_lowercase(),
            user_handle: decode(&source.user_handle, "user_handle")?,
            user_name: source.user_name.clone(),
            user_display_name: source.user_display_name.clone(),
            private_key: private_scalar(&source.key)?,
            sign_count: 0,
            counter_policy: CounterPolicy::Zero,
            created_at,
            discoverable: true,
            backup_eligible: true,
            backup_state: false,
            last_used_at: None,
            cred_random,
            large_blob,
            extra: Map::new(),
        };
        credential.validate()?;
        Ok(credential)
    }

    /// The credential in exchange form, private key and PRF secrets included. A device-bound credential is refused:
    /// it was promised to the relying party never to leave this device.
    pub fn to_exchange(&self) -> Result<ExchangedPasskey, PasskeyError> {
        if !self.backup_eligible {
            return Err(PasskeyError::InvalidRecord("backup_eligible"));
        }
        let secret =
            SecretKey::from_slice(self.private_key.as_slice()).map_err(|_| PasskeyError::Crypto)?;
        let der = secret.to_pkcs8_der().map_err(|_| PasskeyError::Crypto)?;
        Ok(ExchangedPasskey {
            credential_id: Base64UrlUnpadded::encode_string(&self.credential_id),
            rp_id: self.rp_id.clone(),
            user_handle: Base64UrlUnpadded::encode_string(&self.user_handle),
            user_name: self.user_name.clone(),
            user_display_name: self.user_display_name.clone(),
            key: Zeroizing::new(Base64UrlUnpadded::encode_string(der.as_bytes())),
            hmac: self.cred_random.as_ref().map(|s| ExchangedHmac {
                with_uv: Zeroizing::new(Base64UrlUnpadded::encode_string(s.with_uv.as_slice())),
                without_uv: Zeroizing::new(Base64UrlUnpadded::encode_string(
                    s.without_uv.as_slice(),
                )),
            }),
            // An empty slot holds nothing to move; the format has no "supported but empty".
            large_blob: self
                .large_blob
                .as_ref()
                .filter(|blob| !blob.is_empty())
                .map(|blob| ExchangedLargeBlob {
                    uncompressed_size: blob.len() as u64,
                    data: Base64UrlUnpadded::encode_string(&compress_to_vec(blob, DEFLATE_LEVEL)),
                }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ceremony::tests::{client, creation, request, NoSuffixes, NOW};
    use crate::ceremony::{create, get, Backup};
    use crate::context::UserProof;
    use crate::extensions::{
        CreationExtensions, CreationPrf, LargeBlobRequest, PrfEval, PrfRequest, RequestExtensions,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn synced(extensions: CreationExtensions) -> Result<PasskeyCredential, PasskeyError> {
        let psl = NoSuffixes;
        let mut options = creation(extensions);
        options.backup = Backup::Synced { backed_up: true };
        Ok(create(&options, &client(&psl, UserProof::Verification, NOW), &[])?.credential)
    }

    #[test]
    fn a_passkey_moved_out_and_back_signs_and_derives_as_before() -> TestResult {
        let psl = NoSuffixes;
        let verified = client(&psl, UserProof::Verification, NOW);
        let mut original = synced(CreationExtensions {
            prf: Some(CreationPrf::default()),
            large_blob: true,
            ..Default::default()
        })?;
        let ask = |blob| {
            request(RequestExtensions {
                prf: Some(PrfRequest {
                    eval: Some(PrfEval {
                        first: b"salt".to_vec(),
                        second: None,
                    }),
                    eval_by_credential: Vec::new(),
                }),
                large_blob: Some(blob),
            })
        };
        let write = LargeBlobRequest::Write(Zeroizing::new(b"made-up blob".to_vec()));
        get(&ask(write), &verified, &mut original)?;

        let moved = original.to_exchange()?;
        let mut arrived = PasskeyCredential::from_exchange(&moved, NOW)?;
        assert_eq!(arrived.public_key_cose()?, original.public_key_cose()?);
        assert_eq!(arrived.credential_id(), original.credential_id());
        assert!(arrived.backup_eligible() && !arrived.backup_state());

        let before = get(&ask(LargeBlobRequest::Read), &verified, &mut original)?;
        let after = get(&ask(LargeBlobRequest::Read), &verified, &mut arrived)?;
        assert_eq!(
            after.client_extension_results,
            before.client_extension_results
        );
        Ok(())
    }

    #[test]
    fn a_device_bound_passkey_is_not_exported() -> TestResult {
        let psl = NoSuffixes;
        let bound = create(
            &creation(CreationExtensions::default()),
            &client(&psl, UserProof::Presence, NOW),
            &[],
        )?
        .credential;
        assert!(bound.to_exchange().is_err());
        Ok(())
    }

    #[test]
    fn another_algorithm_is_told_apart_from_a_damaged_key() -> TestResult {
        let good = synced(CreationExtensions::default())?.to_exchange()?;
        // PKCS#8 with the Ed25519 OID (1.3.101.112) and a made-up 32-byte key.
        let mut ed25519 = vec![
            0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22,
            0x04, 0x20,
        ];
        ed25519.extend_from_slice(&[9u8; 32]);
        let mut other = good.clone();
        other.key = Zeroizing::new(Base64UrlUnpadded::encode_string(&ed25519));
        assert_eq!(
            PasskeyCredential::from_exchange(&other, NOW).err(),
            Some(PasskeyError::UnsupportedAlgorithm)
        );
        let mut broken = good;
        broken.key = Zeroizing::new("AAAA".to_string());
        assert_eq!(
            PasskeyCredential::from_exchange(&broken, NOW).err(),
            Some(PasskeyError::InvalidRecord("private_key"))
        );
        Ok(())
    }

    #[test]
    fn a_large_blob_that_inflates_past_the_limit_is_refused() -> TestResult {
        let mut moved = synced(CreationExtensions::default())?.to_exchange()?;
        let bomb = compress_to_vec(&vec![0u8; MAX_LARGE_BLOB_LEN + 1], DEFLATE_LEVEL);
        moved.large_blob = Some(ExchangedLargeBlob {
            uncompressed_size: 1,
            data: Base64UrlUnpadded::encode_string(&bomb),
        });
        assert_eq!(
            PasskeyCredential::from_exchange(&moved, NOW).err(),
            Some(PasskeyError::InvalidRecord("large_blob"))
        );
        Ok(())
    }
}
