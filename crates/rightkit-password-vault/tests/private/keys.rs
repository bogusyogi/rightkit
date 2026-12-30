//! Tests of `src/keys.rs`, which includes this file as its test module.
use super::*;

#[test]
fn kdf_parameters_are_bounded_both_ways() {
    let weak = KdfParams {
        memory_kib: 1024,
        iterations: 3,
        lanes: 1,
    };
    let below_floor = KdfParams {
        memory_kib: 64 * 1024 - 1,
        iterations: 3,
        lanes: 1,
    };
    assert!(below_floor.validate().is_err());
    let huge = KdfParams {
        memory_kib: u32::MAX,
        iterations: 3,
        lanes: 4,
    };
    assert!(weak.validate().is_err());
    assert!(huge.validate().is_err());
    assert!(KdfParams::recommended().validate().is_ok());
    assert!(KdfParams::minimum().validate().is_ok());
}

const VECTORS: &str = include_str!("../vectors/ward-v3.json");

/// `tests/vectors/ward-v3.json` is the file contract C1 names: the Worker and the web client test against it.
/// It is written from this test's own values: `WARD_WRITE_VECTORS=1 cargo test ward_v3_vectors`.
#[test]
fn ward_v3_vectors_match_the_derivation() -> Result<()> {
    let kdf = KdfParams::recommended();
    let cases = [
        (
            "ascii",
            "correct horse battery staple",
            "acct_00000000000000000000000000000001",
        ),
        // Typed decomposed; the key is derived from the NFC form.
        (
            "needs-nfc",
            "e\u{301}te\u{301} anchor pudding violet",
            "acct_00000000000000000000000000000002",
        ),
    ];
    let salt: [u8; SALT_LEN] = core::array::from_fn(|i| i as u8);
    let nonce: [u8; 16] = core::array::from_fn(|i| 0xa0 + i as u8);
    let mut out = Vec::new();
    for (name, password, account) in cases {
        let normal = crate::strength::normalize(password);
        let stretched = stretch(password, &salt, kdf)?;
        let (prk, _) = Hkdf::<Sha256>::extract(Some(&salt[..]), &stretched[..]);
        let keys = MasterKeys::derive(password, &salt, kdf, account)?;
        let (opening, seed) = keys.expose_for_vectors();
        let origin = "https://ward-sync.example.test";
        let expires = 1_800_000_060u64;
        let transcript = worker_auth_transcript(account, origin, "prove", &nonce, expires);
        let new_salt: [u8; SALT_LEN] = core::array::from_fn(|i| 0x10 + i as u8);
        let next = MasterKeys::derive("violet anchor pudding 41", &new_salt, kdf, account)?;
        let rotate = worker_rotate_transcript(
            account,
            origin,
            &nonce,
            expires,
            &next.proof_public_key(),
            &new_salt,
            kdf,
        );
        out.push(serde_json::json!({
            "worker_rotate": {
                "new_public_key_hex": hex_encode(&next.proof_public_key()),
                "new_salt_hex": hex_encode(&new_salt),
                "new_kdf": { "memory_kib": kdf.memory_kib, "iterations": kdf.iterations, "lanes": kdf.lanes },
                "transcript_hex": hex_encode(&rotate),
                "signature_hex": hex_encode(&keys.sign_proof(&rotate)),
            },
            "name": name,
            "password": password,
            "password_nfc_utf8_hex": hex_encode(normal.as_bytes()),
            "salt_hex": hex_encode(&salt),
            "kdf": { "memory_kib": kdf.memory_kib, "iterations": kdf.iterations, "lanes": kdf.lanes },
            "account": account,
            "argon2id_hex": hex_encode(&stretched[..]),
            "hkdf_prk_hex": hex_encode(&prk[..]),
            "vault_opening_key_hex": hex_encode(opening),
            "worker_auth_seed_hex": hex_encode(seed),
            "worker_auth_public_key_hex": hex_encode(&keys.proof_public_key()),
            "worker_auth": {
                "account_id": account,
                "worker_origin": origin,
                "action": "prove",
                "nonce_hex": hex_encode(&nonce),
                "expires_at": expires,
                "transcript_hex": hex_encode(&transcript),
                "signature_hex": hex_encode(&keys.sign_proof(&transcript)),
            },
        }));
    }
    let made = serde_json::json!({
        "about": "Ward format 3 key derivation and Worker proof (contracts C1, C2). Synthetic values only.",
        "suite": SUITE_V1,
        "cases": out,
    });
    if std::env::var_os("WARD_WRITE_VECTORS").is_some() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/ward-v3.json");
        let mut text = serde_json::to_string_pretty(&made).map_err(|_| Error::Format("vectors"))?;
        text.push('\n');
        std::fs::write(path, text).map_err(|e| Error::Io(e.to_string()))?;
        return Ok(());
    }
    let committed: serde_json::Value =
        serde_json::from_str(VECTORS).map_err(|_| Error::Format("vectors"))?;
    assert_eq!(made, committed);
    Ok(())
}
