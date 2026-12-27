//! WebAuthn assertion verification and credential registration validation matching
//! `packages/sync-worker/src/v2/webauthn.ts` and `recovery.ts` (`credentialsOf`).

use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::crypto::{Ed25519Verifier, WebAuthnAlg};
use crate::error::{Result, ServerError};

pub const RECOVERY_MAX_WEBAUTHN: usize = 8;

/// Stored WebAuthn credential registered by an authenticated device (`POST /v2/recovery/register`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCredential {
    pub id: String,
    /// SubjectPublicKeyInfo DER encoded as base64url (unpadded).
    #[serde(rename = "publicKey")]
    pub public_key: String,
    /// COSE algorithm id (`-7` ES256 or `-257` RS256).
    pub alg: i64,
    #[serde(rename = "rpId")]
    pub rp_id: String,
    pub origin: String,
    #[serde(rename = "signCount")]
    pub sign_count: u32,
}

/// WebAuthn assertion payload submitted to `POST /v2/recovery/webauthn/session`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebAuthnAssertion {
    pub id: String,
    pub client_data_json: String,
    pub authenticator_data: String,
    pub signature: String,
}

fn is_base64url_str(s: &str, max_len: usize) -> bool {
    !s.is_empty()
        && s.len() <= max_len
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_valid_rp_id(s: &str) -> bool {
    let bytes = s.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    let Some(&last) = bytes.last() else {
        return false;
    };
    if bytes.len() > 253 {
        return false;
    }
    let is_alnum_lower = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    if !is_alnum_lower(first) || !is_alnum_lower(last) {
        return false;
    }
    bytes
        .iter()
        .all(|&b| is_alnum_lower(b) || b == b'.' || b == b'-')
}

fn parse_https_origin_host(origin: &str) -> Option<&str> {
    let rest = origin.strip_prefix("https://")?;
    let (host, port_opt) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    if host.is_empty() || host.len() > 253 {
        return None;
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
    {
        return None;
    }
    if let Some(port) = port_opt {
        if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    Some(host)
}

fn ct_eq_32(a: &[u8], b: &[u8]) -> bool {
    if a.len() != 32 || b.len() != 32 {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Convert an ASN.1 DER ECDSA P-256 signature (`SEQUENCE { INTEGER r, INTEGER s }`) to the raw
/// 64-byte `r || s` representation verified by WebCrypto and `p256`. Returns `None` on any
/// malformed encoding.
pub fn der_to_raw_p256(der: &[u8]) -> Option<[u8; 64]> {
    let mut idx = 0usize;
    if *der.get(idx)? != 0x30 {
        return None;
    }
    idx = idx.checked_add(1)?;
    let mut len = usize::from(*der.get(idx)?);
    idx = idx.checked_add(1)?;
    if len == 0x81 {
        len = usize::from(*der.get(idx)?);
        // DER requires minimal length encoding: 0x81 is only valid for lengths >= 0x80.
        if len < 0x80 {
            return None;
        }
        idx = idx.checked_add(1)?;
    } else if len >= 0x80 {
        return None;
    }
    if idx.checked_add(len)? != der.len() {
        return None;
    }

    let read_int = |pos: &mut usize| -> Option<[u8; 32]> {
        if *der.get(*pos)? != 0x02 {
            return None;
        }
        *pos = pos.checked_add(1)?;
        let l = usize::from(*der.get(*pos)?);
        *pos = pos.checked_add(1)?;
        let end = pos.checked_add(l)?;
        if l == 0 || l >= 0x80 || end > der.len() {
            return None;
        }
        let slice = der.get(*pos..end)?;
        *pos = end;

        // ASN.1 DER INTEGER rules for non-negative P-256 coordinates:
        // 1. Refuse negative integers (high bit set on the leading byte).
        let first = *slice.first()?;
        if (first & 0x80) != 0 {
            return None;
        }
        // 2. Refuse non-minimal leading 0x00 padding: a leading 0x00 is only permitted
        //    for single-byte zero or when the immediately following byte has bit 0x80 set.
        let magnitude = if let Some((&0x00, rest)) = slice.split_first() {
            if rest.is_empty() {
                slice
            } else {
                let second = *rest.first()?;
                if (second & 0x80) == 0 {
                    return None;
                }
                rest
            }
        } else {
            slice
        };
        if magnitude.len() > 32 {
            return None;
        }
        let mut out = [0u8; 32];
        let offset = 32usize.checked_sub(magnitude.len())?;
        out.get_mut(offset..)?.copy_from_slice(magnitude);
        Some(out)
    };

    let r = read_int(&mut idx)?;
    let s = read_int(&mut idx)?;
    if idx != der.len() {
        return None;
    }
    let mut raw = [0u8; 64];
    let (left, right) = raw.split_at_mut(32);
    left.copy_from_slice(&r);
    right.copy_from_slice(&s);
    Some(raw)
}

/// Validate the `webauthn` credential list sent to `POST /v2/recovery/register`.
pub async fn validate_webauthn_credentials<V: Ed25519Verifier>(
    verifier: &V,
    raw: Option<&serde_json::Value>,
) -> Result<Vec<StoredCredential>> {
    let bad = |msg: &'static str| ServerError::refused(400, "bad_request", msg);
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let Some(list) = val.as_array() else {
        return Err(bad("webauthn entries must be objects"));
    };
    if list.len() > RECOVERY_MAX_WEBAUTHN {
        return Err(bad("too many webauthn authenticators"));
    }

    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let Some(obj) = item.as_object() else {
            return Err(bad("webauthn entries must be objects"));
        };
        let Some(id) = obj
            .get("id")
            .and_then(serde_json::Value::as_str)
            .filter(|s| is_base64url_str(s, 1024))
        else {
            return Err(bad("webauthn id and publicKey must be base64url"));
        };
        let Some(public_key) = obj
            .get("publicKey")
            .and_then(serde_json::Value::as_str)
            .filter(|s| is_base64url_str(s, 1024))
        else {
            return Err(bad("webauthn id and publicKey must be base64url"));
        };
        let Some(alg_num) = obj.get("alg").and_then(serde_json::Value::as_i64) else {
            return Err(bad("webauthn alg must be -7 (ES256) or -257 (RS256)"));
        };
        let Some(alg) = WebAuthnAlg::from_cose(alg_num) else {
            return Err(bad("webauthn alg must be -7 (ES256) or -257 (RS256)"));
        };
        let Some(rp_id) = obj
            .get("rpId")
            .and_then(serde_json::Value::as_str)
            .filter(|s| is_valid_rp_id(s))
        else {
            return Err(bad("webauthn rpId must be a host name"));
        };
        let Some(origin) = obj.get("origin").and_then(serde_json::Value::as_str) else {
            return Err(bad("webauthn origin must be an https origin"));
        };
        let Some(host) = parse_https_origin_host(origin) else {
            return Err(bad("webauthn origin must be an https origin"));
        };
        let suffix = format!(".{rp_id}");
        if host != rp_id && !host.ends_with(&suffix) {
            return Err(bad(
                "webauthn rpId must be the origin host or a parent domain of it",
            ));
        }
        let Ok(spki) = BASE64URL_NOPAD.decode(public_key.as_bytes()) else {
            return Err(bad("webauthn publicKey is not a usable key for alg"));
        };
        if !verifier.webauthn_spki_importable(alg, &spki).await? {
            return Err(bad("webauthn publicKey is not a usable key for alg"));
        }
        out.push(StoredCredential {
            id: id.to_owned(),
            public_key: public_key.to_owned(),
            alg: alg.as_cose(),
            rp_id: rp_id.to_owned(),
            origin: origin.to_owned(),
            sign_count: 0,
        });
    }
    Ok(out)
}

/// Parse and shape-check the `assertion` object in `POST /v2/recovery/webauthn/session`.
pub fn parse_assertion(raw: Option<&serde_json::Value>) -> Result<WebAuthnAssertion> {
    let Some(obj) = raw.and_then(serde_json::Value::as_object) else {
        return Err(ServerError::refused(
            400,
            "bad_request",
            "assertion.id is required",
        ));
    };
    let get_field = |key: &str, max: usize, msg: &'static str| -> Result<String> {
        let Some(s) = obj
            .get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|v| is_base64url_str(v, max))
        else {
            return Err(ServerError::refused(400, "bad_request", msg));
        };
        Ok(s.to_owned())
    };
    Ok(WebAuthnAssertion {
        id: get_field("id", 1024, "assertion.id is required")?,
        client_data_json: get_field(
            "clientDataJSON",
            8192,
            "assertion.clientDataJSON is required",
        )?,
        authenticator_data: get_field(
            "authenticatorData",
            4096,
            "assertion.authenticatorData is required",
        )?,
        signature: get_field("signature", 2048, "assertion.signature is required")?,
    })
}

/// Verify one WebAuthn assertion against a stored credential and issued hex challenge.
/// Returns `Ok(Some(new_sign_count))` on success, `Ok(None)` on any verification failure,
/// or `Err(...)` only on backend crypto unavailability (fail closed).
pub async fn verify_webauthn_assertion<V: Ed25519Verifier>(
    verifier: &V,
    cred: &StoredCredential,
    challenge_hex: &str,
    assertion: &WebAuthnAssertion,
) -> Result<Option<u32>> {
    if assertion.id != cred.id {
        return Ok(None);
    }
    let Some(alg) = WebAuthnAlg::from_cose(cred.alg) else {
        return Ok(None);
    };
    let Ok(client_bytes) = BASE64URL_NOPAD.decode(assertion.client_data_json.as_bytes()) else {
        return Ok(None);
    };
    let Ok(auth_data) = BASE64URL_NOPAD.decode(assertion.authenticator_data.as_bytes()) else {
        return Ok(None);
    };
    let Ok(signature) = BASE64URL_NOPAD.decode(assertion.signature.as_bytes()) else {
        return Ok(None);
    };
    let Ok(challenge_bytes) = HEXLOWER.decode(challenge_hex.as_bytes()) else {
        return Ok(None);
    };
    if challenge_bytes.len() != 32 {
        return Ok(None);
    }

    let Ok(client_text) = core::str::from_utf8(&client_bytes) else {
        return Ok(None);
    };
    let Ok(client_val) = serde_json::from_str::<serde_json::Value>(client_text) else {
        return Ok(None);
    };
    let Some(client_obj) = client_val.as_object() else {
        return Ok(None);
    };
    if client_obj.get("type").and_then(serde_json::Value::as_str) != Some("webauthn.get") {
        return Ok(None);
    }
    let expected_challenge = BASE64URL_NOPAD.encode(&challenge_bytes);
    if client_obj
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        != Some(expected_challenge.as_str())
    {
        return Ok(None);
    }
    if client_obj.get("origin").and_then(serde_json::Value::as_str) != Some(cred.origin.as_str()) {
        return Ok(None);
    }
    if client_obj
        .get("crossOrigin")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        return Ok(None);
    }

    if auth_data.len() < 37 {
        return Ok(None);
    }
    let Some(rp_hash_in) = auth_data.get(0..32) else {
        return Ok(None);
    };
    let expected_rp_hash = Sha256::digest(cred.rp_id.as_bytes());
    if !ct_eq_32(rp_hash_in, expected_rp_hash.as_slice()) {
        return Ok(None);
    }
    let Some(&flags) = auth_data.get(32) else {
        return Ok(None);
    };
    // Require both User Present (0x01) and User Verified (0x04).
    if (flags & 0x01) == 0 || (flags & 0x04) == 0 {
        return Ok(None);
    }
    let Some(counter_slice) = auth_data.get(33..37) else {
        return Ok(None);
    };
    let Ok(counter_bytes): core::result::Result<[u8; 4], _> = counter_slice.try_into() else {
        return Ok(None);
    };
    let counter = u32::from_be_bytes(counter_bytes);
    if (counter != 0 || cred.sign_count != 0) && counter <= cred.sign_count {
        return Ok(None);
    }

    let Ok(spki) = BASE64URL_NOPAD.decode(cred.public_key.as_bytes()) else {
        return Ok(None);
    };

    let client_hash = Sha256::digest(&client_bytes);
    let mut signed = Vec::with_capacity(auth_data.len().saturating_add(32));
    signed.extend_from_slice(&auth_data);
    signed.extend_from_slice(client_hash.as_slice());

    let ok = verifier
        .verify_webauthn_spki(alg, &spki, &signed, &signature)
        .await?;
    Ok(ok.then_some(counter))
}

#[cfg(test)]
pub(crate) fn encode_der_p256(raw: &[u8; 64]) -> Vec<u8> {
    let (r_in, s_in) = raw.split_at(32);
    let encode_int = |bytes: &[u8]| -> Vec<u8> {
        let mut trimmed = bytes;
        while trimmed.len() > 1 && trimmed.first() == Some(&0) {
            if let Some((_, rest)) = trimmed.split_first() {
                trimmed = rest;
            }
        }
        let needs_pad = trimmed.first().is_some_and(|&b| (b & 0x80) != 0);
        let mut out = Vec::with_capacity(2 + trimmed.len() + usize::from(needs_pad));
        out.push(0x02);
        out.push((trimmed.len() + usize::from(needs_pad)) as u8);
        if needs_pad {
            out.push(0x00);
        }
        out.extend_from_slice(trimmed);
        out
    };
    let r_enc = encode_int(r_in);
    let s_enc = encode_int(s_in);
    let mut out = Vec::with_capacity(2 + r_enc.len() + s_enc.len());
    out.push(0x30);
    out.push((r_enc.len() + s_enc.len()) as u8);
    out.extend_from_slice(&r_enc);
    out.extend_from_slice(&s_enc);
    out
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::crypto::DalekVerifier;
    use crate::service::block_on;
    use p256::ecdsa::signature::Signer as _;
    use p256::ecdsa::{Signature as P256Sig, SigningKey as P256SigningKey};
    use p256::pkcs8::EncodePublicKey as _;

    struct AssertionSpec<'a> {
        cred_id: &'a str,
        rp_id: &'a str,
        origin: &'a str,
        challenge_hex: &'a str,
        flags: u8,
        counter: u32,
        cross_origin: bool,
    }

    fn make_assertion(
        sk: &P256SigningKey,
        spec: AssertionSpec<'_>,
    ) -> core::result::Result<WebAuthnAssertion, Box<dyn std::error::Error>> {
        let ch_bytes = HEXLOWER.decode(spec.challenge_hex.as_bytes())?;
        let client_json = serde_json::to_vec(&serde_json::json!({
            "type": "webauthn.get",
            "challenge": BASE64URL_NOPAD.encode(&ch_bytes),
            "origin": spec.origin,
            "crossOrigin": spec.cross_origin,
        }))?;
        let mut auth_data = Vec::with_capacity(37);
        auth_data.extend_from_slice(Sha256::digest(spec.rp_id.as_bytes()).as_slice());
        auth_data.push(spec.flags);
        auth_data.extend_from_slice(&spec.counter.to_be_bytes());

        let mut signed = Vec::with_capacity(auth_data.len() + 32);
        signed.extend_from_slice(&auth_data);
        signed.extend_from_slice(Sha256::digest(&client_json).as_slice());

        let sig: P256Sig = sk.sign(&signed);
        let raw_bytes: [u8; 64] = sig
            .to_bytes()
            .as_slice()
            .try_into()
            .map_err(|_| "bad p256 sig len")?;
        let der = encode_der_p256(&raw_bytes);

        Ok(WebAuthnAssertion {
            id: spec.cred_id.to_owned(),
            client_data_json: BASE64URL_NOPAD.encode(&client_json),
            authenticator_data: BASE64URL_NOPAD.encode(&auth_data),
            signature: BASE64URL_NOPAD.encode(&der),
        })
    }

    #[test]
    fn webauthn_es256_happy_path_and_all_refusal_modes(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let sk = P256SigningKey::from_slice(&[0x42u8; 32])?;
        let spki = sk.verifying_key().to_public_key_der()?;
        let spki_b64 = BASE64URL_NOPAD.encode(spki.as_bytes());

        let cred = StoredCredential {
            id: "cred_es256_1".to_owned(),
            public_key: spki_b64,
            alg: -7,
            rp_id: "vault.example.com".to_owned(),
            origin: "https://vault.example.com".to_owned(),
            sign_count: 5,
        };
        let challenge_hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

        // 1. Happy path: UP|UV (0x05), counter 6 > 5 -> returns Some(6).
        let ok_a = make_assertion(
            &sk,
            AssertionSpec {
                cred_id: "cred_es256_1",
                rp_id: "vault.example.com",
                origin: "https://vault.example.com",
                challenge_hex,
                flags: 0x05,
                counter: 6,
                cross_origin: false,
            },
        )?;
        assert_eq!(
            block_on(verify_webauthn_assertion(
                &DalekVerifier,
                &cred,
                challenge_hex,
                &ok_a
            ))?,
            Some(6)
        );

        // 2. Bad signature (1 byte flipped) -> None.
        let mut bad_sig_bytes = BASE64URL_NOPAD.decode(ok_a.signature.as_bytes())?;
        if let Some(last) = bad_sig_bytes.last_mut() {
            *last ^= 0xff;
        }
        let mut bad_sig_a = ok_a.clone();
        bad_sig_a.signature = BASE64URL_NOPAD.encode(&bad_sig_bytes);
        assert_eq!(
            block_on(verify_webauthn_assertion(
                &DalekVerifier,
                &cred,
                challenge_hex,
                &bad_sig_a
            ))?,
            None
        );

        // 3. Wrong origin -> None.
        let wrong_orig = make_assertion(
            &sk,
            AssertionSpec {
                cred_id: "cred_es256_1",
                rp_id: "vault.example.com",
                origin: "https://evil.example.com",
                challenge_hex,
                flags: 0x05,
                counter: 6,
                cross_origin: false,
            },
        )?;
        assert_eq!(
            block_on(verify_webauthn_assertion(
                &DalekVerifier,
                &cred,
                challenge_hex,
                &wrong_orig
            ))?,
            None
        );

        // 4. Wrong RP ID -> None.
        let wrong_rp = make_assertion(
            &sk,
            AssertionSpec {
                cred_id: "cred_es256_1",
                rp_id: "other.example.com",
                origin: "https://vault.example.com",
                challenge_hex,
                flags: 0x05,
                counter: 6,
                cross_origin: false,
            },
        )?;
        assert_eq!(
            block_on(verify_webauthn_assertion(
                &DalekVerifier,
                &cred,
                challenge_hex,
                &wrong_rp
            ))?,
            None
        );

        // 5. Wrong challenge -> None.
        let other_ch = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
        assert_eq!(
            block_on(verify_webauthn_assertion(
                &DalekVerifier,
                &cred,
                other_ch,
                &ok_a
            ))?,
            None
        );

        // 6. Missing UV flag (0x01 only) or missing UP flag (0x04 only) -> None.
        for flags in [0x01u8, 0x04u8, 0x00u8] {
            let bad_flags = make_assertion(
                &sk,
                AssertionSpec {
                    cred_id: "cred_es256_1",
                    rp_id: "vault.example.com",
                    origin: "https://vault.example.com",
                    challenge_hex,
                    flags,
                    counter: 6,
                    cross_origin: false,
                },
            )?;
            assert_eq!(
                block_on(verify_webauthn_assertion(
                    &DalekVerifier,
                    &cred,
                    challenge_hex,
                    &bad_flags
                ))?,
                None
            );
        }

        // 7. crossOrigin = true -> None.
        let cross = make_assertion(
            &sk,
            AssertionSpec {
                cred_id: "cred_es256_1",
                rp_id: "vault.example.com",
                origin: "https://vault.example.com",
                challenge_hex,
                flags: 0x05,
                counter: 6,
                cross_origin: true,
            },
        )?;
        assert_eq!(
            block_on(verify_webauthn_assertion(
                &DalekVerifier,
                &cred,
                challenge_hex,
                &cross
            ))?,
            None
        );

        // 8. signCount regression (5 <= 5 and 4 <= 5) -> None.
        for cnt in [5u32, 4u32, 0u32] {
            let reg = make_assertion(
                &sk,
                AssertionSpec {
                    cred_id: "cred_es256_1",
                    rp_id: "vault.example.com",
                    origin: "https://vault.example.com",
                    challenge_hex,
                    flags: 0x05,
                    counter: cnt,
                    cross_origin: false,
                },
            )?;
            assert_eq!(
                block_on(verify_webauthn_assertion(
                    &DalekVerifier,
                    &cred,
                    challenge_hex,
                    &reg
                ))?,
                None
            );
        }

        // 9. Malformed DER signature -> None.
        assert_eq!(der_to_raw_p256(&[0x30, 0x00]), None);
        assert_eq!(der_to_raw_p256(&[0x31, 0x04, 0x02, 0x01, 0x01, 0x02]), None);
        let mut bad_der_a = ok_a;
        bad_der_a.signature = BASE64URL_NOPAD.encode(&[0x30, 0x02, 0x02, 0x00]);
        assert_eq!(
            block_on(verify_webauthn_assertion(
                &DalekVerifier,
                &cred,
                challenge_hex,
                &bad_der_a
            ))?,
            None
        );

        // 10. Malformed SPKI refused at registration.
        let bad_reg = serde_json::json!([{
            "id": "cred_bad",
            "publicKey": BASE64URL_NOPAD.encode(b"not-a-valid-spki"),
            "alg": -7,
            "rpId": "vault.example.com",
            "origin": "https://vault.example.com",
        }]);
        assert!(block_on(validate_webauthn_credentials(
            &DalekVerifier,
            Some(&bad_reg)
        ))
        .is_err());
        Ok(())
    }

    fn der_seq(
        r_body: &[u8],
        s_body: &[u8],
    ) -> core::result::Result<Vec<u8>, Box<dyn std::error::Error>> {
        let content_len = 2 + r_body.len() + 2 + s_body.len();
        let mut out = Vec::with_capacity(2 + content_len);
        out.push(0x30);
        out.push(u8::try_from(content_len)?);
        out.push(0x02);
        out.push(u8::try_from(r_body.len())?);
        out.extend_from_slice(r_body);
        out.push(0x02);
        out.push(u8::try_from(s_body.len())?);
        out.extend_from_slice(s_body);
        Ok(out)
    }

    #[test]
    fn der_to_raw_p256_enforces_strict_asn1_integer_and_length_rules(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        // Negative r (high bit set) -> None.
        assert_eq!(der_to_raw_p256(&der_seq(&[0x80, 0x01], &[0x01])?), None);
        // Negative s (high bit set) -> None.
        assert_eq!(der_to_raw_p256(&der_seq(&[0x01], &[0xff, 0x01])?), None);
        // Non-minimal leading zero before byte < 0x80 (00 7f...) -> None.
        assert_eq!(der_to_raw_p256(&der_seq(&[0x00, 0x7f], &[0x01])?), None);
        assert_eq!(der_to_raw_p256(&der_seq(&[0x01], &[0x00, 0x7f])?), None);
        // Double leading zero before >= 0x80 (00 00 80...) -> None.
        assert_eq!(
            der_to_raw_p256(&der_seq(&[0x00, 0x00, 0x80], &[0x01])?),
            None
        );
        // Non-minimal zero (00 00) -> None.
        assert_eq!(der_to_raw_p256(&der_seq(&[0x00, 0x00], &[0x01])?), None);
        // Non-minimal outer SEQUENCE length (0x81 followed by length < 0x80) -> None.
        let non_minimal_seq = [0x30, 0x81, 0x06, 0x02, 0x01, 0x01, 0x02, 0x01, 0x02];
        assert_eq!(der_to_raw_p256(&non_minimal_seq), None);

        // Valid 33-byte positive integer (0x00 followed by 0x80 + 31 bytes) decodes to 32 bytes.
        let mut r33 = vec![0x00u8, 0x80];
        r33.extend_from_slice(&[0x22u8; 31]);
        // Valid 31-byte positive integer (leading 0x00 byte in 32-byte raw output).
        let mut s31 = vec![0x7fu8];
        s31.extend_from_slice(&[0x33u8; 30]);
        let decoded = der_to_raw_p256(&der_seq(&r33, &s31)?);
        let mut expected = [0u8; 64];
        let (exp_r, exp_s) = expected.split_at_mut(32);
        if let Some(first) = exp_r.first_mut() {
            *first = 0x80;
        }
        if let Some(rest) = exp_r.get_mut(1..) {
            rest.fill(0x22);
        }
        if let Some(first) = exp_s.first_mut() {
            *first = 0x00;
        }
        if let Some(second) = exp_s.get_mut(1) {
            *second = 0x7f;
        }
        if let Some(rest) = exp_s.get_mut(2..) {
            rest.fill(0x33);
        }
        assert_eq!(decoded, Some(expected));
        Ok(())
    }
}
