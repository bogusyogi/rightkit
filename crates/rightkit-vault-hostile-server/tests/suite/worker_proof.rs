//! Contracts C1 and C2: what a hostile server can do with the salt, the KDF settings and the challenge it hands a
//! client, and with the signature it gets back. The client half (`worker_auth`) does no I/O, so the hostile answers
//! are given to it as bytes. Made-up data only.

use argon2::{Algorithm, Argon2, Params, Version};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use rightkit_password_vault::{worker_auth_transcript, KdfParams, MasterKeys, Result, Vault};
use rightkit_vault_sync::worker_auth::{parse_session, Challenge, WorkerTarget};
use serde_json::{json, Value};
use sha2::Sha256;

const PASSWORD: &str = "made-up passphrase for tests 42";
const ACCOUNT: &str = "acct_made_up";
const ORIGIN: &str = "https://sync.example.test";
const SALT: [u8; 16] = [3; 16];
const NONCE: [u8; 16] = [9; 16];
const EXPIRES: u64 = 1_800_000_060;
const VECTORS: &str = include_str!("../../../rightkit-password-vault/tests/vectors/ward-v3.json");

fn transcript() -> Vec<u8> {
    worker_auth_transcript(ACCOUNT, ORIGIN, "prove", &NONCE, EXPIRES)
}

fn accepts(public: [u8; 32], message: &[u8], signature: [u8; 64]) -> bool {
    VerifyingKey::from_bytes(&public).is_ok_and(|key| {
        key.verify_strict(message, &Signature::from_bytes(&signature))
            .is_ok()
    })
}

/// `lp(x)` of the contract.
fn lp(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&u32::try_from(bytes.len()).unwrap_or(u32::MAX).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// The Worker proof key exactly as contract C1 words it, with no code of the vault crate.
fn proof_key_from_the_contract(
    password_nfc: &[u8],
    salt: &[u8],
    params: KdfParams,
    account: &str,
) -> Option<SigningKey> {
    let argon = Params::new(params.memory_kib, params.iterations, params.lanes, Some(32)).ok()?;
    let mut stretched = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, argon)
        .hash_password_into(password_nfc, salt, &mut stretched)
        .ok()?;
    let mut info = b"rightkit-password-vault/3 worker-auth-ed25519-seed\0".to_vec();
    lp(&mut info, account.as_bytes());
    let mut seed = [0u8; 32];
    Hkdf::<Sha256>::new(Some(salt), &stretched)
        .expand(&info, &mut seed)
        .ok()?;
    Some(SigningKey::from_bytes(&seed))
}

fn hex(value: &Value) -> Vec<u8> {
    let text = value.as_str().unwrap_or_default();
    (0..text.len() / 2)
        .filter_map(|i| u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok())
        .collect()
}

#[test]
fn the_published_vectors_are_what_the_contract_text_gives() {
    let file: Value = serde_json::from_str(VECTORS).unwrap_or(Value::Null);
    let cases = file["cases"].as_array().cloned().unwrap_or_default();
    assert!(!cases.is_empty(), "no vectors read");
    for case in cases {
        let params: Option<KdfParams> = serde_json::from_value(case["kdf"].clone()).ok();
        let key = params.and_then(|params| {
            proof_key_from_the_contract(
                &hex(&case["password_nfc_utf8_hex"]),
                &hex(&case["salt_hex"]),
                params,
                case["account"].as_str().unwrap_or_default(),
            )
        });
        assert!(key.is_some(), "{}", case["name"]);
        let Some(key) = key else { continue };
        let proof = &case["worker_auth"];
        let mut expected = Vec::new();
        lp(&mut expected, b"WARD-WORKER-AUTH-V1");
        for field in ["account_id", "worker_origin", "action"] {
            lp(
                &mut expected,
                proof[field].as_str().unwrap_or_default().as_bytes(),
            );
        }
        lp(&mut expected, &hex(&proof["nonce_hex"]));
        expected.extend_from_slice(&proof["expires_at"].as_u64().unwrap_or(0).to_be_bytes());
        assert_eq!(expected, hex(&proof["transcript_hex"]));
        assert_eq!(
            key.verifying_key().to_bytes().to_vec(),
            hex(&case["worker_auth_public_key_hex"])
        );
        assert_eq!(
            key.sign(&expected).to_bytes().to_vec(),
            hex(&proof["signature_hex"])
        );
    }
}

#[test]
fn a_challenge_with_kdf_settings_below_the_floor_is_not_answered() {
    for memory_kib in [8, 19 * 1024, 64 * 1024 - 1] {
        let params = KdfParams {
            memory_kib,
            iterations: 3,
            lanes: 1,
        };
        assert!(MasterKeys::derive(PASSWORD, &SALT, params, ACCOUNT).is_err());
    }
    let one_pass = KdfParams {
        memory_kib: 64 * 1024,
        iterations: 1,
        lanes: 1,
    };
    assert!(MasterKeys::derive(PASSWORD, &SALT, one_pass, ACCOUNT).is_err());
}

#[test]
fn a_wrong_password_account_or_salt_gives_a_proof_the_worker_refuses() -> Result<()> {
    let params = KdfParams::minimum();
    let registered = MasterKeys::derive(PASSWORD, &SALT, params, ACCOUNT)?.proof_public_key();
    let message = transcript();
    for (password, salt, account) in [
        ("made-up passphrase for tests 43", SALT, ACCOUNT),
        (PASSWORD, [4; 16], ACCOUNT),
        (PASSWORD, SALT, "acct_somebody_else"),
    ] {
        let other = MasterKeys::derive(password, &salt, params, account)?;
        assert!(!accepts(registered, &message, other.sign_proof(&message)));
    }
    Ok(())
}

#[test]
fn a_proof_is_good_for_its_own_challenge_only() -> Result<()> {
    let keys = MasterKeys::derive(PASSWORD, &SALT, KdfParams::minimum(), ACCOUNT)?;
    let public = keys.proof_public_key();
    let message = transcript();
    let proof = keys.sign_proof(&message);
    assert!(accepts(public, &message, proof));
    for replayed_as in [
        worker_auth_transcript("acct_other", ORIGIN, "prove", &NONCE, EXPIRES),
        worker_auth_transcript(
            ACCOUNT,
            "https://evil.example.test",
            "prove",
            &NONCE,
            EXPIRES,
        ),
        worker_auth_transcript(ACCOUNT, ORIGIN, "rotate", &NONCE, EXPIRES),
        worker_auth_transcript(ACCOUNT, ORIGIN, "prove", &[8; 16], EXPIRES),
        worker_auth_transcript(ACCOUNT, ORIGIN, "prove", &NONCE, EXPIRES + 1),
        // The same characters split differently between two fields.
        worker_auth_transcript("acct_made_uph", &ORIGIN[1..], "prove", &NONCE, EXPIRES),
    ] {
        assert!(!accepts(public, &replayed_as, proof));
    }
    Ok(())
}

/// What the hostile Worker sends for `POST /v2/auth/challenge`.
fn answer(memory_kib: u32, iterations: u32, salt: &str) -> Vec<u8> {
    json!({
        "salt": salt,
        "kdf": { "memory_kib": memory_kib, "iterations": iterations, "lanes": 4 },
        "nonce": "09".repeat(16),
        "expires_at": EXPIRES,
        // Fields the contract does not give a challenge: the client must take nothing from them.
        "worker_origin": "https://evil.example.test",
        "account_id": "acct_somebody_else",
    })
    .to_string()
    .into_bytes()
}

#[test]
fn a_hostile_challenge_is_refused_before_the_password_is_used() {
    let salt = "03".repeat(16);
    for (memory, iterations, salt) in [
        (19 * 1024, 3, salt.as_str()),
        (64 * 1024, 1, salt.as_str()),
        (u32::MAX, 3, salt.as_str()),
        (64 * 1024, u32::MAX, salt.as_str()),
        (64 * 1024, 3, "03"),
        (64 * 1024, 3, ""),
    ] {
        assert!(
            Challenge::parse(&answer(memory, iterations, salt)).is_err(),
            "{memory} {iterations} {salt}"
        );
    }
    assert!(Challenge::parse(b"<html>").is_err());
}

/// The account and origin inside the signature are the client's own, whatever the answer says.
#[test]
fn the_proof_names_the_clients_own_account_and_origin() -> rightkit_vault_sync::Result<()> {
    let challenge = Challenge::parse(&answer(64 * 1024, 2, &"03".repeat(16)))?;
    let keys = challenge.derive_keys(PASSWORD, ACCOUNT)?;
    let target = WorkerTarget {
        account_id: ACCOUNT,
        origin: ORIGIN,
    };
    let body = challenge.prove_body(&keys, target);
    let signature: Option<[u8; 64]> = hex(&body["signature"]).try_into().ok();
    assert!(signature.is_some_and(|signature| accepts(
        keys.proof_public_key(),
        &transcript(),
        signature
    )));
    // Nothing else is sent: not the key, not the password.
    let sent: Vec<&String> = body
        .as_object()
        .map(|map| map.keys().collect())
        .unwrap_or_default();
    assert_eq!(sent, ["nonce", "signature"]);
    Ok(())
}

#[test]
fn an_answer_that_is_no_session_is_refused() {
    for body in [
        &b"{}"[..],
        br#"{"session":"","expires_at":1}"#,
        br#"{"expires_at":1}"#,
        b"not json",
    ] {
        assert!(parse_session(body).is_err());
    }
    let huge = json!({ "session": "a".repeat(5000), "expires_at": 1 }).to_string();
    assert!(parse_session(huge.as_bytes()).is_err());
}

/// Contracts 1.1: the answer to `prove` is `{session, expires_at}`, and bytes go as lower-case hex.
#[test]
fn the_wire_shapes_are_those_of_contracts_1_1() -> rightkit_vault_sync::Result<()> {
    let session = parse_session(br#"{"session":"made-up-session","expires_at":1800000060}"#)?;
    assert_eq!(session.expires_at, 1_800_000_060);
    assert!(parse_session(br#"{"token":"made-up-session","expires_in":900}"#).is_err());

    let challenge = Challenge::parse(&answer(64 * 1024, 2, &"03".repeat(16)))?;
    let keys = challenge.derive_keys(PASSWORD, ACCOUNT)?;
    let body = challenge.prove_body(
        &keys,
        WorkerTarget {
            account_id: ACCOUNT,
            origin: ORIGIN,
        },
    );
    for field in ["nonce", "signature"] {
        let text = body[field].as_str().unwrap_or_default();
        assert!(!text.is_empty(), "{field}");
        assert!(
            text.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')),
            "{field}"
        );
    }
    Ok(())
}

/// The `rotate` transcript of contracts 1.1, from its text: the C2 transcript with action `rotate`, then the new key,
/// salt and costs.
fn rotate_transcript(nonce: &[u8; 16], key: &[u8], salt: &[u8], kdf: KdfParams) -> Vec<u8> {
    let mut out = worker_auth_transcript(ACCOUNT, ORIGIN, "rotate", nonce, EXPIRES);
    lp(&mut out, key);
    lp(&mut out, salt);
    for cost in [kdf.memory_kib, kdf.iterations, kdf.lanes] {
        out.extend_from_slice(&cost.to_be_bytes());
    }
    out
}

/// Whoever carries a rotate request must not be able to have its own key registered in place of the new one.
#[test]
fn a_rotate_signs_the_key_and_settings_it_registers() -> rightkit_vault_sync::Result<()> {
    let made = |_| rightkit_vault_sync::Error::BadKey;
    let mut vault =
        Vault::create_in_memory_for_account(ACCOUNT, PASSWORD, "Personal", KdfParams::minimum())
            .map_err(made)?;
    let pending = vault
        .prepare_password_change(PASSWORD, "another made-up passphrase 77")
        .map_err(made)?;
    let challenge = Challenge::parse(&answer(64 * 1024, 2, &"03".repeat(16)))?;
    let body = challenge.rotate_body(
        &pending,
        WorkerTarget {
            account_id: ACCOUNT,
            origin: ORIGIN,
        },
    )?;
    let kdf: Option<KdfParams> = serde_json::from_value(body["kdf"].clone()).ok();
    let signature: Option<[u8; 64]> = hex(&body["signature"]).try_into().ok();
    assert!(
        kdf.is_some() && signature.is_some(),
        "the body's shape changed"
    );
    let (Some(kdf), Some(signature)) = (kdf, signature) else {
        return Ok(());
    };
    // The Worker still holds the key of the current password.
    let old = vault
        .master_keys()
        .map(MasterKeys::proof_public_key)
        .unwrap_or_default();
    let signed = |key: &[u8]| rotate_transcript(&challenge.nonce, key, &hex(&body["salt"]), kdf);
    assert!(accepts(old, &signed(&hex(&body["public_key"])), signature));
    let attackers = SigningKey::from_bytes(&[66; 32]).verifying_key().to_bytes();
    assert!(!accepts(old, &signed(&attackers), signature));
    let mut salt = hex(&body["salt"]);
    let weaker = KdfParams {
        iterations: kdf.iterations - 1,
        ..kdf
    };
    let key = hex(&body["public_key"]);
    let other_costs = rotate_transcript(&challenge.nonce, &key, &salt, weaker);
    assert!(!accepts(old, &other_costs, signature));
    if let Some(byte) = salt.first_mut() {
        *byte ^= 1;
    }
    let other_salt = rotate_transcript(&challenge.nonce, &key, &salt, kdf);
    assert!(!accepts(old, &other_salt, signature));
    Ok(())
}
