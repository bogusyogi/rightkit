//! WebAuthn Level 3 client extensions this core implements: `credProps`, `prf` and `largeBlob`.
//!
//! Every input and output is typed. An extension this core does not implement has no field here, so it is
//! never read, never answered and never echoed back.
//!
//! Where the outputs go: WebAuthn returns `credProps`, `prf` and `largeBlob` results in the client's
//! extension results, beside the response. They do not enter `authenticatorData`, so this core writes no
//! authenticator extension map and never sets the `ED` flag (0x80). The values are computed here from the
//! credential, because this core holds the secrets a software authenticator keeps internally.

#![forbid(unsafe_code)]

use core::fmt;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::context::{sha256, UserProof};
use crate::credential::PasskeyCredential;
use crate::error::PasskeyError;

/// Starts every PRF salt: `salt = SHA-256("WebAuthn PRF" || 0x00 || input)`.
const PRF_LABEL: &[u8] = b"WebAuthn PRF";
/// Largest largeBlob a credential holds, in bytes. A longer write is refused.
pub const MAX_LARGE_BLOB_LEN: usize = 2048;

/// The two per-credential PRF secrets (WebAuthn `CredRandom`): one for user-verified assertions and one for
/// the rest, so a presence-only ceremony never yields the verified value. Never exposed or printed.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CredRandom {
    pub(crate) with_uv: Zeroizing<[u8; 32]>,
    pub(crate) without_uv: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for CredRandom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CredRandom(<redacted>)")
    }
}

impl CredRandom {
    /// Two fresh secrets from the system random source.
    pub(crate) fn generate() -> Result<Self, PasskeyError> {
        Ok(Self {
            with_uv: random_32()?,
            without_uv: random_32()?,
        })
    }

    fn for_proof(&self, proof: UserProof) -> &[u8] {
        if proof >= UserProof::Verification {
            self.with_uv.as_slice()
        } else {
            self.without_uv.as_slice()
        }
    }
}

fn random_32() -> Result<Zeroizing<[u8; 32]>, PasskeyError> {
    let mut out = Zeroizing::new([0u8; 32]);
    getrandom::fill(out.as_mut_slice()).map_err(|_| PasskeyError::Random)?;
    Ok(out)
}

/// `credProps` output: whether the credential is discoverable (`rk`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredProps {
    pub rk: bool,
}

/// `prf` evaluation inputs: the first salt and an optional second. Salts are public input, not secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrfEval {
    pub first: Vec<u8>,
    pub second: Option<Vec<u8>>,
}

/// `prf` at registration. The PRF is always enabled for the new credential; `eval` also asks for values
/// now, computed with the secret that matches the proof the registration made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CreationPrf {
    pub eval: Option<PrfEval>,
}

/// `prf` at assertion. An `eval_by_credential` entry for the credential that answers replaces `eval` for
/// that credential only (WebAuthn Level 3). Keys are raw credential ID bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrfRequest {
    pub eval: Option<PrfEval>,
    pub eval_by_credential: Vec<(Vec<u8>, PrfEval)>,
}

/// `largeBlob` at assertion: read the stored blob, or store a new one.
#[derive(Clone, PartialEq, Eq)]
pub enum LargeBlobRequest {
    /// Returns the stored blob, if the credential holds one.
    Read,
    /// Stores this blob, at most [`MAX_LARGE_BLOB_LEN`] bytes. Refused without user verification. A
    /// credential that does not support largeBlob reports `written: false` and stores nothing.
    Write(Zeroizing<Vec<u8>>),
}

impl fmt::Debug for LargeBlobRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LargeBlobRequest::Read => f.write_str("Read"),
            LargeBlobRequest::Write(blob) => f.debug_tuple("Write").field(&blob.len()).finish(),
        }
    }
}

/// Client extension inputs for a creation. Extensions not listed here are ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CreationExtensions {
    /// `credProps`: report `rk`.
    pub cred_props: bool,
    /// `prf`: enable the PRF for the new credential, with optional evaluation now.
    pub prf: Option<CreationPrf>,
    /// `largeBlob`: report support and give the credential an empty blob slot.
    pub large_blob: bool,
}

/// Client extension inputs for an assertion. Extensions not listed here are ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestExtensions {
    pub prf: Option<PrfRequest>,
    pub large_blob: Option<LargeBlobRequest>,
}

/// The PRF value for the first salt and, when given, the second. Secret: Debug never prints it.
#[derive(Clone, PartialEq, Eq)]
pub struct PrfOutput {
    pub first: Zeroizing<[u8; 32]>,
    pub second: Option<Zeroizing<[u8; 32]>>,
}

impl fmt::Debug for PrfOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrfOutput(<redacted>)")
    }
}

/// `prf` client output. `enabled` is set at registration; `results` only when the inputs asked for values.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrfResults {
    pub enabled: Option<bool>,
    pub results: Option<PrfOutput>,
}

/// `largeBlob` client output: `supported` at registration, `blob` on a read, `written` on a write.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct LargeBlobResult {
    pub supported: Option<bool>,
    /// The stored blob. Debug prints its length only.
    pub blob: Option<Zeroizing<Vec<u8>>>,
    pub written: Option<bool>,
}

impl fmt::Debug for LargeBlobResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LargeBlobResult")
            .field("supported", &self.supported)
            .field("blob_len", &self.blob.as_ref().map(|blob| blob.len()))
            .field("written", &self.written)
            .finish()
    }
}

/// Client extension outputs for one ceremony. A field is set only when its input was given and the
/// credential answers it. None of these values is in `authenticatorData`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClientExtensionResults {
    pub cred_props: Option<CredProps>,
    pub prf: Option<PrfResults>,
    pub large_blob: Option<LargeBlobResult>,
}

/// HMAC-SHA-256 into a zeroizing buffer. The key length is any length the HMAC accepts.
fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<Zeroizing<[u8; 32]>, PasskeyError> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| PasskeyError::Crypto)?;
    mac.update(data);
    let mut tag = mac.finalize().into_bytes();
    let mut out = Zeroizing::new([0u8; 32]);
    for (slot, byte) in out.iter_mut().zip(tag.iter()) {
        *slot = *byte;
    }
    zeroize::Zeroize::zeroize(&mut *tag);
    Ok(out)
}

/// `HMAC-SHA-256(key, SHA-256("WebAuthn PRF" || 0x00 || input))`.
fn prf_value(key: &[u8], input: &[u8]) -> Result<Zeroizing<[u8; 32]>, PasskeyError> {
    let mut labelled = Vec::with_capacity(PRF_LABEL.len() + 1 + input.len());
    labelled.extend_from_slice(PRF_LABEL);
    labelled.push(0x00);
    labelled.extend_from_slice(input);
    let salt = sha256(&labelled);
    hmac_sha256(key, &salt)
}

fn prf_output(key: &[u8], eval: &PrfEval) -> Result<PrfOutput, PasskeyError> {
    Ok(PrfOutput {
        first: prf_value(key, &eval.first)?,
        second: eval
            .second
            .as_deref()
            .map(|second| prf_value(key, second))
            .transpose()?,
    })
}

/// Client outputs for a creation, computed from the new credential.
pub(crate) fn creation_outputs(
    extensions: &CreationExtensions,
    credential: &PasskeyCredential,
    proof: UserProof,
) -> Result<ClientExtensionResults, PasskeyError> {
    let mut out = ClientExtensionResults::default();
    if extensions.cred_props {
        out.cred_props = Some(CredProps {
            rk: credential.discoverable(),
        });
    }
    if let Some(prf) = &extensions.prf {
        let results = match (&prf.eval, credential.cred_random.as_ref()) {
            (Some(eval), Some(secrets)) => Some(prf_output(secrets.for_proof(proof), eval)?),
            _ => None,
        };
        out.prf = Some(PrfResults {
            enabled: Some(credential.prf_enabled()),
            results,
        });
    }
    if extensions.large_blob {
        out.large_blob = Some(LargeBlobResult {
            supported: Some(credential.large_blob_supported()),
            ..Default::default()
        });
    }
    Ok(out)
}

/// A validated largeBlob write, stored only after the signature succeeds.
pub(crate) type PendingBlob = Option<Zeroizing<Vec<u8>>>;

/// Client outputs for an assertion, and the largeBlob write to record once the signature is made. A write
/// is validated here, before any signing, and stored only by the caller after the signature succeeds.
pub(crate) fn assertion_outputs(
    request: &RequestExtensions,
    credential: &PasskeyCredential,
    proof: UserProof,
) -> Result<(ClientExtensionResults, PendingBlob), PasskeyError> {
    let mut out = ClientExtensionResults::default();
    if let Some(prf) = &request.prf {
        // An evalByCredential entry for the answering credential replaces eval, for that credential only.
        let eval = prf
            .eval_by_credential
            .iter()
            .find(|(id, _)| id.as_slice() == credential.credential_id())
            .map(|(_, eval)| eval)
            .or(prf.eval.as_ref());
        if let (Some(eval), Some(secrets)) = (eval, credential.cred_random.as_ref()) {
            out.prf = Some(PrfResults {
                enabled: None,
                results: Some(prf_output(secrets.for_proof(proof), eval)?),
            });
        }
    }
    let mut pending = None;
    if let Some(blob_request) = &request.large_blob {
        match blob_request {
            LargeBlobRequest::Read => {
                out.large_blob = Some(LargeBlobResult {
                    blob: credential.large_blob.clone(),
                    ..Default::default()
                });
            }
            LargeBlobRequest::Write(blob) => {
                if credential.large_blob_supported() {
                    if blob.len() > MAX_LARGE_BLOB_LEN {
                        return Err(PasskeyError::InvalidRecord("large_blob"));
                    }
                    if proof < UserProof::Verification {
                        return Err(PasskeyError::UserVerificationRequired);
                    }
                    pending = Some(blob.clone());
                    out.large_blob = Some(LargeBlobResult {
                        written: Some(true),
                        ..Default::default()
                    });
                } else {
                    out.large_blob = Some(LargeBlobResult {
                        written: Some(false),
                        ..Default::default()
                    });
                }
            }
        }
    }
    Ok((out, pending))
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::ceremony::tests::{client, creation, request, NoSuffixes, NOW};
    use crate::ceremony::{create, get};

    fn hex(text: &str) -> Vec<u8> {
        text.as_bytes()
            .chunks(2)
            .filter_map(|pair| {
                std::str::from_utf8(pair)
                    .ok()
                    .and_then(|digits| u8::from_str_radix(digits, 16).ok())
            })
            .collect()
    }

    fn hex_of(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn eval(input: &str) -> PrfEval {
        PrfEval {
            first: input.as_bytes().to_vec(),
            second: None,
        }
    }

    /// HMAC-SHA-256 written out from the definition (pads, inner and outer hash), not via the hmac crate.
    /// The key must be at most 64 bytes, which every test key is.
    fn independent_hmac(key: &[u8], message: &[u8]) -> [u8; 32] {
        let mut inner = vec![0x36u8; 64];
        let mut outer = vec![0x5cu8; 64];
        for (pad, byte) in inner.iter_mut().zip(key.iter()) {
            *pad ^= byte;
        }
        for (pad, byte) in outer.iter_mut().zip(key.iter()) {
            *pad ^= byte;
        }
        inner.extend_from_slice(message);
        let inner_digest = Sha256::digest(&inner);
        outer.extend_from_slice(&inner_digest);
        let tag = Sha256::digest(&outer);
        let mut out = [0u8; 32];
        out.copy_from_slice(&tag);
        out
    }

    fn independent_prf(key: &[u8], input: &[u8]) -> [u8; 32] {
        let mut labelled = b"WebAuthn PRF".to_vec();
        labelled.push(0x00);
        labelled.extend_from_slice(input);
        let salt = Sha256::digest(&labelled);
        independent_hmac(key, &salt)
    }

    #[test]
    fn hmac_matches_rfc_4231_vectors() -> Result<(), PasskeyError> {
        let cases: [(Vec<u8>, Vec<u8>, &str); 5] = [
            (
                vec![0x0b; 20],
                b"Hi There".to_vec(),
                "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
            ),
            (
                b"Jefe".to_vec(),
                b"what do ya want for nothing?".to_vec(),
                "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            ),
            (
                vec![0xaa; 20],
                vec![0xdd; 50],
                "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
            ),
            (
                (1u8..=25).collect(),
                vec![0xcd; 50],
                "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b",
            ),
            (
                vec![0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First".to_vec(),
                "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
            ),
        ];
        for (key, data, expected) in cases {
            let tag = hmac_sha256(&key, &data)?;
            assert!(tag.as_slice() == hex(expected).as_slice());
        }
        Ok(())
    }

    #[test]
    fn creation_prf_eval_matches_independent_computation() -> Result<(), Box<dyn std::error::Error>>
    {
        let psl = NoSuffixes;
        let presence = client(&psl, UserProof::Presence, NOW);
        let ext = CreationExtensions {
            prf: Some(CreationPrf {
                eval: Some(eval("registration")),
            }),
            ..Default::default()
        };
        let created = create(&creation(ext), &presence, &[])?;
        let secrets = created
            .credential
            .cred_random
            .clone()
            .ok_or("no prf secrets")?;
        let prf = created
            .attestation
            .client_extension_results
            .prf
            .ok_or("no prf output")?;
        assert!(prf.enabled == Some(true));
        let results = prf.results.ok_or("no prf results")?;
        // A presence registration uses the without-UV secret.
        let expected = independent_prf(secrets.without_uv.as_slice(), b"registration");
        assert!(results.first.as_slice() == expected.as_slice());
        assert!(results.second.is_none());
        Ok(())
    }

    #[test]
    fn prf_outputs_match_an_independent_computation() -> Result<(), Box<dyn std::error::Error>> {
        let psl = NoSuffixes;
        let presence = client(&psl, UserProof::Presence, NOW);
        let verified = client(&psl, UserProof::Verification, NOW);
        let ext = CreationExtensions {
            prf: Some(CreationPrf::default()),
            ..Default::default()
        };
        let mut cred = create(&creation(ext), &presence, &[])?.credential;
        let secrets = cred.cred_random.clone().ok_or("no prf secrets")?;
        let asked = request(RequestExtensions {
            prf: Some(PrfRequest {
                eval: Some(PrfEval {
                    first: b"first".to_vec(),
                    second: Some(b"second".to_vec()),
                }),
                eval_by_credential: Vec::new(),
            }),
            ..Default::default()
        });
        let out = get(&asked, &verified, &mut cred)?;
        let results = out
            .client_extension_results
            .prf
            .and_then(|prf| prf.results)
            .ok_or("no prf results")?;
        let first = independent_prf(secrets.with_uv.as_slice(), b"first");
        let second = independent_prf(secrets.with_uv.as_slice(), b"second");
        assert!(results.first.as_slice() == first.as_slice());
        let second_out = results.second.as_ref().ok_or("no second value")?;
        assert!(second_out.as_slice() == second.as_slice());
        // Debug prints a fixed redacted marker, so no byte of either value can appear in it.
        assert!(format!("{results:?}") == "PrfOutput(<redacted>)");
        assert!(!format!("{results:?}").contains(&hex_of(results.first.as_slice())));
        assert!(!format!("{results:?}").contains(&hex_of(second_out.as_slice()).to_uppercase()));
        Ok(())
    }

    #[test]
    fn user_verified_and_presence_outputs_differ() -> Result<(), Box<dyn std::error::Error>> {
        let psl = NoSuffixes;
        let presence = client(&psl, UserProof::Presence, NOW);
        let verified = client(&psl, UserProof::Verification, NOW);
        let ext = CreationExtensions {
            prf: Some(CreationPrf::default()),
            ..Default::default()
        };
        let mut cred = create(&creation(ext), &presence, &[])?.credential;
        let secrets = cred.cred_random.clone().ok_or("no prf secrets")?;
        let asked = request(RequestExtensions {
            prf: Some(PrfRequest {
                eval: Some(eval("same input")),
                eval_by_credential: Vec::new(),
            }),
            ..Default::default()
        });
        let uv = get(&asked, &verified, &mut cred)?
            .client_extension_results
            .prf
            .and_then(|prf| prf.results)
            .ok_or("no uv results")?;
        let no_uv = get(&asked, &presence, &mut cred)?
            .client_extension_results
            .prf
            .and_then(|prf| prf.results)
            .ok_or("no presence results")?;
        assert!(uv.first.as_slice() != no_uv.first.as_slice());
        let expected_uv = independent_prf(secrets.with_uv.as_slice(), b"same input");
        let expected_no_uv = independent_prf(secrets.without_uv.as_slice(), b"same input");
        assert!(uv.first.as_slice() == expected_uv.as_slice());
        assert!(no_uv.first.as_slice() == expected_no_uv.as_slice());
        Ok(())
    }

    #[test]
    fn eval_by_credential_replaces_eval_for_its_credential_only(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let psl = NoSuffixes;
        let verified = client(&psl, UserProof::Verification, NOW);
        let presence = client(&psl, UserProof::Presence, NOW);
        let ext = CreationExtensions {
            prf: Some(CreationPrf::default()),
            ..Default::default()
        };
        let mut cred = create(&creation(ext), &presence, &[])?.credential;
        let secrets = cred.cred_random.clone().ok_or("no prf secrets")?;
        let own_id = cred.credential_id().to_vec();

        let for_own = request(RequestExtensions {
            prf: Some(PrfRequest {
                eval: Some(eval("general")),
                eval_by_credential: vec![(own_id, eval("specific"))],
            }),
            ..Default::default()
        });
        let specific = get(&for_own, &verified, &mut cred)?
            .client_extension_results
            .prf
            .and_then(|prf| prf.results)
            .ok_or("no results for own credential")?;
        let expected_specific = independent_prf(secrets.with_uv.as_slice(), b"specific");
        assert!(specific.first.as_slice() == expected_specific.as_slice());

        let for_other = request(RequestExtensions {
            prf: Some(PrfRequest {
                eval: Some(eval("general")),
                eval_by_credential: vec![(vec![0u8; 16], eval("specific"))],
            }),
            ..Default::default()
        });
        let general = get(&for_other, &verified, &mut cred)?
            .client_extension_results
            .prf
            .and_then(|prf| prf.results)
            .ok_or("no results for other credential")?;
        let expected_general = independent_prf(secrets.with_uv.as_slice(), b"general");
        assert!(general.first.as_slice() == expected_general.as_slice());
        Ok(())
    }

    #[test]
    fn prf_gives_no_output_without_secrets() -> Result<(), Box<dyn std::error::Error>> {
        let psl = NoSuffixes;
        let presence = client(&psl, UserProof::Presence, NOW);
        let mut cred = create(&creation(CreationExtensions::default()), &presence, &[])?.credential;
        let asked = request(RequestExtensions {
            prf: Some(PrfRequest {
                eval: Some(eval("anything")),
                eval_by_credential: Vec::new(),
            }),
            ..Default::default()
        });
        let out = get(&asked, &presence, &mut cred)?;
        assert!(out.client_extension_results.prf.is_none());
        Ok(())
    }

    #[test]
    fn cred_props_and_large_blob_support_reported_at_creation(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let psl = NoSuffixes;
        let presence = client(&psl, UserProof::Presence, NOW);
        let ext = CreationExtensions {
            cred_props: true,
            large_blob: true,
            ..Default::default()
        };
        let results = create(&creation(ext), &presence, &[])?
            .attestation
            .client_extension_results;
        assert!(results.cred_props == Some(CredProps { rk: true }));
        let blob = results.large_blob.ok_or("no largeBlob output")?;
        assert!(blob.supported == Some(true));

        let plain = create(&creation(CreationExtensions::default()), &presence, &[])?
            .attestation
            .client_extension_results;
        assert!(plain.cred_props.is_none());
        assert!(plain.large_blob.is_none());
        assert!(plain.prf.is_none());
        Ok(())
    }

    #[test]
    fn large_blob_is_bounded_and_needs_verification_to_write(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let psl = NoSuffixes;
        let presence = client(&psl, UserProof::Presence, NOW);
        let verified = client(&psl, UserProof::Verification, NOW);
        let ext = CreationExtensions {
            large_blob: true,
            ..Default::default()
        };
        let mut cred = create(&creation(ext), &presence, &[])?.credential;
        let write = |blob: Vec<u8>| {
            request(RequestExtensions {
                large_blob: Some(LargeBlobRequest::Write(Zeroizing::new(blob))),
                ..Default::default()
            })
        };

        // A full-size blob is stored and reads back intact.
        let full = vec![0x5au8; MAX_LARGE_BLOB_LEN];
        let stored = get(&write(full.clone()), &verified, &mut cred)?;
        assert!(
            stored
                .client_extension_results
                .large_blob
                .and_then(|b| b.written)
                == Some(true)
        );
        let read = request(RequestExtensions {
            large_blob: Some(LargeBlobRequest::Read),
            ..Default::default()
        });
        let blob = get(&read, &presence, &mut cred)?
            .client_extension_results
            .large_blob
            .and_then(|b| b.blob)
            .ok_or("no blob")?;
        assert!(blob.as_slice() == full.as_slice());

        // One byte more is refused and the stored blob is unchanged.
        let too_big = vec![0x11u8; MAX_LARGE_BLOB_LEN + 1];
        let refused = get(&write(too_big), &verified, &mut cred);
        assert!(matches!(
            refused,
            Err(PasskeyError::InvalidRecord("large_blob"))
        ));
        let still = get(&read, &presence, &mut cred)?
            .client_extension_results
            .large_blob
            .and_then(|b| b.blob)
            .ok_or("no blob after refusal")?;
        assert!(still.as_slice() == full.as_slice());

        // A write without user verification is refused.
        let unverified = get(&write(vec![1, 2, 3]), &presence, &mut cred);
        assert!(matches!(
            unverified,
            Err(PasskeyError::UserVerificationRequired)
        ));
        Ok(())
    }

    #[test]
    fn large_blob_write_reports_false_when_unsupported() -> Result<(), Box<dyn std::error::Error>> {
        let psl = NoSuffixes;
        let presence = client(&psl, UserProof::Presence, NOW);
        let verified = client(&psl, UserProof::Verification, NOW);
        let mut cred = create(&creation(CreationExtensions::default()), &presence, &[])?.credential;
        let asked = request(RequestExtensions {
            large_blob: Some(LargeBlobRequest::Write(Zeroizing::new(vec![1, 2, 3]))),
            ..Default::default()
        });
        let blob = get(&asked, &verified, &mut cred)?
            .client_extension_results
            .large_blob
            .ok_or("no largeBlob output")?;
        assert!(blob.written == Some(false));
        assert!(blob.blob.is_none());
        Ok(())
    }
}
