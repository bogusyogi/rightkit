//! Deterministic cross-target Known-Answer Test (KAT) vectors for the vault cryptographic suite.
//!
//! Every vector is purely synthetic and uses zero filesystem, clock, or OS entropy dependencies so
//! both native Rust targets and `wasm32-unknown-unknown` execute the exact same verification suite
//! via [`verify_all`].
//!
//! Coverage:
//! 1. Argon2id (v0x13) + HKDF-SHA256 master password keys (contract C1).
//! 2. XChaCha20-Poly1305 envelopes and format-3 [`Aad`] key wraps (root key, collection key, collection name).
//! 3. [`RevAad`] revision binding, item-key wrap, padded item-body seal, `RevisionEnvelope`, and full
//!    end-to-end `Vault::open_from_bytes` unlock/reveal plus tamper refusal.
//! 4. Attachment STREAM BE32 AAD, chunk nonce construction, ciphertext, and `sealed_sha256`.
//! 5. Recovery code HKDF-SHA256 lookup id and Ed25519 signing seed derivation (cross-checked against
//!    `rightkit-vault-sync::kat` for full Ed25519 proof signature verification).

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use serde_json::json;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::attachment::Attachment;
use crate::error::{Error, Result};
use crate::keys::{
    open, salt_bytes, stretch, unwrap_key, Aad, AadEncode, Envelope, KdfParams, MasterKeys, RevAad,
    RootAad,
};
use crate::secret::{hex_decode, hex_encode, Key, SecretString};
use crate::vault::{ItemKind, RevisionEnvelope, Vault};

/// Explicit vector suite version (unfrozen until external cryptographic review).
pub const KAT_SUITE_VERSION: u32 = 3;

// ---- Shared synthetic identifiers ----------------------------------------------------------------

pub const ACCOUNT_ID: &str = "acct_00000000000000000000000000000001";
pub const COLLECTION_ID: &str = "col_00000000000000000000000000000001";
pub const ITEM_ID: &str = "item_00000000000000000000000000000001";
pub const REVISION_ID: &str = "rev_00000000000000000000000000000001";
pub const COLLECTION_EPOCH: u64 = 1;
pub const COLLECTION_NAME: &str = "Personal";

// ---- Vector 1: Argon2id + HKDF-SHA256 Account Unlock Key -----------------------------------------

pub const PASSWORD: &str = "correct horse battery staple";
pub const KDF_PARAMS: KdfParams = KdfParams::minimum(); // memory_kib=65536, iterations=2, lanes=1
pub const SALT_HEX: &str = "000102030405060708090a0b0c0d0e0f";
pub const ARGON2ID_STRETCHED_HEX: &str =
    "c05ce4c4dd7e0e45ee6011cc59d068ade47df1b01fc0cf9cd4678bdf68a5b7b0";
pub const OPENING_KEY_HEX: &str =
    "e76cf59ad6f0b39820104bf71a3f2173839567de2b04f0b607ce05e72b17b40b";
pub const PROOF_PUBLIC_KEY_HEX: &str =
    "e7baf8da3288c0d5eca6303ed5290012672521e73afd1974a7bc201b8c774f4f";

// ---- Vector 2: Format-3 Aad wraps & envelopes ----------------------------------------------------

pub const ROOT_KEY_HEX: &str = "303132333435363738393a3b3c3d3e3f404142434445464748494a4b4c4d4e4f";
pub const COLLECTION_KEY_HEX: &str =
    "505152535455565758595a5b5c5d5e5f606162636465666768696a6b6c6d6e6f";
pub const ITEM_KEY_HEX: &str = "707172737475767778797a7b7c7d7e7f808182838485868788898a8b8c8d8e8f";

pub const ROOT_WRAP_NONCE_HEX: &str = "0102030405060708090a0b0c0d0e0f101112131415161718";
pub const ROOT_WRAP_AAD_HEX: &str = "0000001972696768746b69742d70617373776f72642d7661756c742f33000100000025616363745f303030303030303030303030303030303030303030303030303030303030303100000008726f6f742d6b657900000000000000000000000000000000000100000000000200000001000000203030303130323033303430353036303730383039306130623063306430653066";
pub const ROOT_WRAP_CIPHERTEXT_HEX: &str = "f5a6cd187b5889dd0f8d65c19c42fdf734e48768b22b7225a4ef311dba1541469aa4e98e951a95f9db5726fcbc37a7df";

pub const COLLECTION_WRAP_NONCE_HEX: &str = "1112131415161718191a1b1c1d1e1f202122232425262728";
pub const COLLECTION_WRAP_AAD_HEX: &str = "0000001972696768746b69742d70617373776f72642d7661756c742f33000100000025616363745f30303030303030303030303030303030303030303030303030303030303030310000000e636f6c6c656374696f6e2d6b657900000024636f6c5f3030303030303030303030303030303030303030303030303030303030303031000000000000000000000001";
pub const COLLECTION_WRAP_CIPHERTEXT_HEX: &str = "b81949236fc44cc90d8bff6fdb5d15e2f9e02fcc334d04b20110e5059cbe91c41fb590f62b182b3d1ddc335847980f41";

pub const COLLECTION_NAME_NONCE_HEX: &str = "2122232425262728292a2b2c2d2e2f303132333435363738";
pub const COLLECTION_NAME_AAD_HEX: &str = "0000001972696768746b69742d70617373776f72642d7661756c742f33000100000025616363745f30303030303030303030303030303030303030303030303030303030303030310000000f636f6c6c656374696f6e2d6e616d6500000024636f6c5f3030303030303030303030303030303030303030303030303030303030303031000000000000000000000001";
pub const COLLECTION_NAME_CIPHERTEXT_HEX: &str = "3231963d5fd7c58139c523da762e861ec879fee9f321018e";

// ---- Vector 3: RevAad item-key wrap & item-body seal ------------------------------------

pub const ITEM_KEY_NONCE_HEX: &str = "3132333435363738393a3b3c3d3e3f404142434445464748";
pub const ITEM_KEY_REV_AAD_HEX: &str = "0000002272696768746b69742d70617373776f72642d7661756c742f33207265766973696f6e000100000025616363745f3030303030303030303030303030303030303030303030303030303030303031000000086974656d2d6b657900000024636f6c5f3030303030303030303030303030303030303030303030303030303030303031000000256974656d5f3030303030303030303030303030303030303030303030303030303030303031000000247265765f3030303030303030303030303030303030303030303030303030303030303031000000000000000100000000000000006553f10000000000000000000000";
pub const ITEM_KEY_CIPHERTEXT_HEX: &str = "8203b025af031a31c11fe15e5ff5685b969ee237b7a89cf7ecf75c102abf16b74bf8cbc0da64a5440e6446afcba5a974";

pub const ITEM_BODY_NONCE_HEX: &str = "4142434445464748494a4b4c4d4e4f505152535455565758";
pub const ITEM_BODY_REV_AAD_HEX: &str = "0000002272696768746b69742d70617373776f72642d7661756c742f33207265766973696f6e000100000025616363745f3030303030303030303030303030303030303030303030303030303030303031000000096974656d2d626f647900000024636f6c5f3030303030303030303030303030303030303030303030303030303030303031000000256974656d5f3030303030303030303030303030303030303030303030303030303030303031000000247265765f3030303030303030303030303030303030303030303030303030303030303031000000000000000100000000000000006553f10000000000000000000000";
pub const ITEM_BODY_PLAINTEXT: &str = r#"{"kind":"login","title":"KAT Login","username":"ada@example.test","origins":["https://kat.example.test"],"secrets":{"password":"kat-synthetic-password"}}"#;
pub const ITEM_BODY_CIPHERTEXT_HEX: &str = "3e1e50428d3c18d629b96e8fffd080e60065f1ddfe06f24374394fd20d7bc37d6771dac9193651dfe2f0a09f1aad39cd287d4121080cf1c8d59790290cc17610f1bd5081c7d39907b9c64a636650d6f0a8776f6324e0cb5c1d0ca350ceb04a99320a3c84c438129795d45359fd2f05eebcf6286c63605798282284d2f6f78b22e8e4ee0e878b03b00c184d05c7acd5c853aa0486611b267c5507f82bac195840f6ef8d6da0d1e7ba527c09a2a9d2ceab10d1fde1e5c035e00620cdb6252feedff89c4bfd75f15b19ea1df4f1eaac2684a07574e54434b5612afb6c089e0ed2d4aa5c058986d7b00ce4de2a6914901ab8434c9c0ebc0928fadf694e8e91bb49e44ae4364959733f00813d55bdd16c18df";

/// The integrity value of the vector vault (its manifest and header sealed under the root key).
pub const MANIFEST_DIGEST_HEX: &str =
    "d295ff35ce2a5112e19e9bcf76dada5f0414259929fe48c392c29cf69ddcb8cb";
pub const INTEGRITY_NONCE_HEX: &str = "614c7ff43456c2c9d4c0329583b2b6c14614257b8d67245f";
pub const INTEGRITY_CIPHERTEXT_HEX: &str = "d76404a3585b28f730f9ceb05bcbb5768b737936451d284723e153d9e48c4c736e823b31766f882db2767690ec648c75";

// ---- Vector 4: Attachment STREAM BE32 AAD & single-chunk sealed payload --------------------------

pub const ATTACHMENT_ID: &str = "00112233445566778899aabbccddeeff";
pub const ATTACHMENT_NAME: &str = "kat-fixture.bin";
pub const ATTACHMENT_KEY_HEX: &str =
    "909192939495969798999a9b9c9d9e9fa0a1a2a3a4a5a6a7a8a9aaabacadaeaf";
pub const ATTACHMENT_PREFIX_HEX: &str = "b0b1b2b3b4b5b6b7b8b9babbbcbdbebfc0c1c2";
pub const ATTACHMENT_AAD_HEX: &str =
    "72696768746b69742d70617373776f72642d7661756c742f6174746163686d656e742f31003030313132323333343435353636373738383939616162626363646465656666";
pub const ATTACHMENT_PLAINTEXT: &[u8] = b"ward-kat-attachment-payload";
pub const ATTACHMENT_SEALED_HEX: &str =
    "9fd9b067a497d4da575b91fc1d52efd127ae8b6ebd02955fe0b8dce0102786dae96c521ca389e778301cd8";
pub const ATTACHMENT_SEALED_SHA256_HEX: &str =
    "99754d792b29c048ec3045d73e9c47444ddacbea66056476e336a3ebd19050a8";

// ---- Vector 5: Recovery Code HKDF-SHA256 lookup id & signing seed --------------------------------

pub const RECOVERY_CODE_CANONICAL: &str = "RPR10123456789ABCDEFGHJKMNPQRSTVWXYZ";
pub const RECOVERY_LOOKUP_INFO_PREFIX: &[u8] = b"rightpass-recovery/1 lookup\0";
pub const RECOVERY_KEY_INFO_PREFIX: &[u8] = b"rightpass-recovery/1 key\0";
pub const RECOVERY_LOOKUP_HEX: &str =
    "abb5db7e0bf31e1ec2f82dcf2e0ce7978df4ac708985140d58ced928e7d911ab";
pub const RECOVERY_SEED_HEX: &str =
    "ee350d97ef7b2458be9e3dd4adb3eec9877f52331051f46e5591ae5572bc6a1d";

fn fail(reason: &'static str) -> Error {
    Error::Format(reason)
}

fn decode_hex(hex: &str, reason: &'static str) -> Result<Vec<u8>> {
    hex_decode(hex).ok_or_else(|| fail(reason))
}

fn decode_key(hex: &str, reason: &'static str) -> Result<Key> {
    let bytes = decode_hex(hex, reason)?;
    Key::from_slice(&bytes)
}

fn decode_nonce(hex: &str, reason: &'static str) -> Result<[u8; 24]> {
    decode_hex(hex, reason)?
        .try_into()
        .map_err(|_| fail(reason))
}

fn seal_fixed(key: &Key, nonce_hex: &str, aad: &[u8], plaintext: &[u8]) -> Result<String> {
    let nonce = decode_nonce(nonce_hex, "kat nonce")?;
    let cipher =
        XChaCha20Poly1305::new_from_slice(key.expose()).map_err(|_| Error::Authentication)?;
    let sealed = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| Error::Authentication)?;
    Ok(hex_encode(&sealed))
}

/// Verify Argon2id v0x13 stretching and the two keys HKDF-SHA256 splits it into.
pub fn verify_kdf_and_master_keys() -> Result<()> {
    let salt = salt_bytes(SALT_HEX)?;
    let stretched = stretch(PASSWORD, &salt, KDF_PARAMS)?;
    if hex_encode(stretched.as_slice()) != ARGON2ID_STRETCHED_HEX {
        return Err(fail("kat argon2id stretched mismatch"));
    }
    let master = MasterKeys::derive(PASSWORD, &salt, KDF_PARAMS, ACCOUNT_ID)?;
    if hex_encode(master.opening().expose()) != OPENING_KEY_HEX {
        return Err(fail("kat vault opening key mismatch"));
    }
    if hex_encode(&master.proof_public_key()) != PROOF_PUBLIC_KEY_HEX {
        return Err(fail("kat worker proof key mismatch"));
    }
    Ok(())
}

fn root_aad(account: &str) -> RootAad<'_> {
    RootAad {
        account,
        kdf: KDF_PARAMS,
        salt: SALT_HEX,
    }
}

/// Verify `Aad` encodings, XChaCha20-Poly1305 wraps/envelopes, and tamper refusal.
pub fn verify_envelopes_and_wraps() -> Result<()> {
    let auk = decode_key(OPENING_KEY_HEX, "kat opening key")?;
    let root = decode_key(ROOT_KEY_HEX, "kat root")?;
    let col_key = decode_key(COLLECTION_KEY_HEX, "kat col key")?;

    let root_aad_bytes = root_aad(ACCOUNT_ID).encode_aad();
    if hex_encode(&root_aad_bytes) != ROOT_WRAP_AAD_HEX {
        return Err(fail("kat root aad mismatch"));
    }
    if seal_fixed(&auk, ROOT_WRAP_NONCE_HEX, &root_aad_bytes, root.expose())?
        != ROOT_WRAP_CIPHERTEXT_HEX
    {
        return Err(fail("kat root wrap seal mismatch"));
    }
    let root_env = Envelope {
        n: ROOT_WRAP_NONCE_HEX.to_string(),
        c: ROOT_WRAP_CIPHERTEXT_HEX.to_string(),
    };
    let unwrapped_root = unwrap_key(&auk, &root_aad(ACCOUNT_ID), &root_env)?;
    if unwrapped_root.expose() != root.expose() {
        return Err(fail("kat root unwrap mismatch"));
    }
    let wrong_root_aad = root_aad("acct_00000000000000000000000000000002");
    if unwrap_key(&auk, &wrong_root_aad, &root_env).is_ok() {
        return Err(fail("kat root wrong aad accepted"));
    }

    let col_aad = Aad {
        account: ACCOUNT_ID,
        purpose: "collection-key",
        collection: COLLECTION_ID,
        item: "",
        revision: COLLECTION_EPOCH,
    };
    let col_aad_bytes = col_aad.encode();
    if hex_encode(&col_aad_bytes) != COLLECTION_WRAP_AAD_HEX {
        return Err(fail("kat collection key aad mismatch"));
    }
    if seal_fixed(
        &root,
        COLLECTION_WRAP_NONCE_HEX,
        &col_aad_bytes,
        col_key.expose(),
    )? != COLLECTION_WRAP_CIPHERTEXT_HEX
    {
        return Err(fail("kat collection key wrap mismatch"));
    }
    let col_env = Envelope {
        n: COLLECTION_WRAP_NONCE_HEX.to_string(),
        c: COLLECTION_WRAP_CIPHERTEXT_HEX.to_string(),
    };
    let unwrapped_col = unwrap_key(&root, &col_aad, &col_env)?;
    if unwrapped_col.expose() != col_key.expose() {
        return Err(fail("kat collection key unwrap mismatch"));
    }

    let name_aad = Aad {
        account: ACCOUNT_ID,
        purpose: "collection-name",
        collection: COLLECTION_ID,
        item: "",
        revision: COLLECTION_EPOCH,
    };
    let name_aad_bytes = name_aad.encode();
    if hex_encode(&name_aad_bytes) != COLLECTION_NAME_AAD_HEX {
        return Err(fail("kat collection name aad mismatch"));
    }
    if seal_fixed(
        &col_key,
        COLLECTION_NAME_NONCE_HEX,
        &name_aad_bytes,
        COLLECTION_NAME.as_bytes(),
    )? != COLLECTION_NAME_CIPHERTEXT_HEX
    {
        return Err(fail("kat collection name seal mismatch"));
    }
    let name_env = Envelope {
        n: COLLECTION_NAME_NONCE_HEX.to_string(),
        c: COLLECTION_NAME_CIPHERTEXT_HEX.to_string(),
    };
    let opened_name = open(&col_key, &name_aad, &name_env)?;
    if opened_name.as_slice() != COLLECTION_NAME.as_bytes() {
        return Err(fail("kat collection name open mismatch"));
    }
    Ok(())
}

/// Verify format-2 `RevAad` revision binding, `RevisionEnvelope`, and end-to-end `Vault::open_from_bytes`.
pub fn verify_revision_aad_and_vault_open() -> Result<()> {
    let col_key = decode_key(COLLECTION_KEY_HEX, "kat col key")?;
    let item_key = decode_key(ITEM_KEY_HEX, "kat item key")?;

    let key_aad = RevAad {
        vault: ACCOUNT_ID,
        purpose: "item-key",
        collection: COLLECTION_ID,
        item: ITEM_ID,
        revision: REVISION_ID,
        epoch: COLLECTION_EPOCH,
        parents: &[],
        updated_at: 1_700_000_000,
        tombstone: false,
        purge_after: None,
    };
    let key_aad_bytes = key_aad.encode();
    if hex_encode(&key_aad_bytes) != ITEM_KEY_REV_AAD_HEX {
        return Err(fail("kat item key rev aad mismatch"));
    }
    if seal_fixed(
        &col_key,
        ITEM_KEY_NONCE_HEX,
        &key_aad_bytes,
        item_key.expose(),
    )? != ITEM_KEY_CIPHERTEXT_HEX
    {
        return Err(fail("kat item key wrap mismatch"));
    }

    let body_aad = RevAad {
        purpose: "item-body",
        ..key_aad
    };
    let body_aad_bytes = body_aad.encode();
    if hex_encode(&body_aad_bytes) != ITEM_BODY_REV_AAD_HEX {
        return Err(fail("kat item body rev aad mismatch"));
    }
    if seal_fixed(
        &item_key,
        ITEM_BODY_NONCE_HEX,
        &body_aad_bytes,
        &crate::vault::pad(ITEM_BODY_PLAINTEXT.as_bytes()),
    )? != ITEM_BODY_CIPHERTEXT_HEX
    {
        return Err(fail("kat item body seal mismatch"));
    }

    // Wrong epoch or revision id must refuse authentication.
    let wrong_epoch = RevAad {
        epoch: COLLECTION_EPOCH + 1,
        ..body_aad
    };
    let body_env = Envelope {
        n: ITEM_BODY_NONCE_HEX.to_string(),
        c: ITEM_BODY_CIPHERTEXT_HEX.to_string(),
    };
    if open(&item_key, &wrong_epoch, &body_env).is_ok() {
        return Err(fail("kat rev aad wrong epoch accepted"));
    }

    // Parse as RevisionEnvelope.
    let rev_env_json = json!({
        "format": "rightkit-password-vault/revision/2",
        "suite": 1,
        "vault": ACCOUNT_ID,
        "collection": COLLECTION_ID,
        "item": ITEM_ID,
        "revision": REVISION_ID,
        "parents": [],
        "epoch": COLLECTION_EPOCH,
        "tombstone": false,
        "updated_at": 1_700_000_000u64,
        "key": { "n": ITEM_KEY_NONCE_HEX, "c": ITEM_KEY_CIPHERTEXT_HEX },
        "body": { "n": ITEM_BODY_NONCE_HEX, "c": ITEM_BODY_CIPHERTEXT_HEX },
    });
    let rev_env_bytes = serde_json::to_vec(&rev_env_json).map_err(|_| fail("kat rev json"))?;
    let parsed_rev = RevisionEnvelope::from_bytes(&rev_env_bytes)?;
    if parsed_rev.item() != ITEM_ID || parsed_rev.revision() != REVISION_ID {
        return Err(fail("kat rev envelope fields mismatch"));
    }

    // End-to-end vault open + unlock + list + reveal purely from KAT vectors.
    let mut vault_json = vector_vault();
    vault_json["manifest"] = json!({ ITEM_ID: MANIFEST_DIGEST_HEX });
    vault_json["integrity"] = json!({ "n": INTEGRITY_NONCE_HEX, "c": INTEGRITY_CIPHERTEXT_HEX });
    let vault_bytes = serde_json::to_vec(&vault_json).map_err(|_| fail("kat vault json"))?;
    let mut vault = Vault::open_from_bytes(&vault_bytes)?;
    vault.unlock(PASSWORD)?;
    let summary = vault.get(ITEM_ID)?;
    if summary.kind != ItemKind::Login
        || summary.title != "KAT Login"
        || summary.username.as_deref() != Some("ada@example.test")
    {
        return Err(fail("kat vault summary mismatch"));
    }
    let revealed = vault.reveal(ITEM_ID, "password")?;
    if revealed.expose() != "kat-synthetic-password" {
        return Err(fail("kat vault reveal mismatch"));
    }
    Ok(())
}

/// The vector vault without its manifest and integrity value.
fn vector_vault() -> serde_json::Value {
    json!({
        "format": "rightkit-password-vault/3",
        "suite": 1,
        "account": ACCOUNT_ID,
        "kdf": {
            "memory_kib": KDF_PARAMS.memory_kib,
            "iterations": KDF_PARAMS.iterations,
            "lanes": KDF_PARAMS.lanes,
        },
        "salt": SALT_HEX,
        "root_key": { "n": ROOT_WRAP_NONCE_HEX, "c": ROOT_WRAP_CIPHERTEXT_HEX },
        "collections": [{
            "id": COLLECTION_ID,
            "epoch": COLLECTION_EPOCH,
            "key": { "n": COLLECTION_WRAP_NONCE_HEX, "c": COLLECTION_WRAP_CIPHERTEXT_HEX },
            "name": { "n": COLLECTION_NAME_NONCE_HEX, "c": COLLECTION_NAME_CIPHERTEXT_HEX },
        }],
        "items": [{
            "id": ITEM_ID,
            "collection": COLLECTION_ID,
            "revisions": [{
                "id": REVISION_ID,
                "collection": COLLECTION_ID,
                "parents": [],
                "epoch": COLLECTION_EPOCH,
                "n": 1u64,
                "updated_at": 1_700_000_000u64,
                "key": { "n": ITEM_KEY_NONCE_HEX, "c": ITEM_KEY_CIPHERTEXT_HEX },
                "body": { "n": ITEM_BODY_NONCE_HEX, "c": ITEM_BODY_CIPHERTEXT_HEX },
            }]
        }]
    })
}

/// Verify attachment STREAM BE32 AAD, single-chunk ciphertext, digest, and `Attachment::open`.
pub fn verify_attachment_stream() -> Result<()> {
    let aad = format!("rightkit-password-vault/attachment/1\0{ATTACHMENT_ID}");
    if hex_encode(aad.as_bytes()) != ATTACHMENT_AAD_HEX {
        return Err(fail("kat attachment aad mismatch"));
    }
    let key_bytes = decode_hex(ATTACHMENT_KEY_HEX, "kat attachment key")?;
    let prefix_bytes = decode_hex(ATTACHMENT_PREFIX_HEX, "kat attachment prefix")?;
    let sealed_bytes = decode_hex(ATTACHMENT_SEALED_HEX, "kat attachment sealed")?;
    let digest = Sha256::digest(&sealed_bytes);
    if hex_encode(digest.as_ref()) != ATTACHMENT_SEALED_SHA256_HEX {
        return Err(fail("kat attachment sha256 mismatch"));
    }

    let secret_json = json!({
        "format": "rightkit-password-vault/attachment/1",
        "id": ATTACHMENT_ID,
        "name": ATTACHMENT_NAME,
        "size": ATTACHMENT_PLAINTEXT.len() as u64,
        "sealed_size": sealed_bytes.len() as u64,
        "sealed_sha256": ATTACHMENT_SEALED_SHA256_HEX,
        "key": key_bytes,
        "prefix": prefix_bytes,
    });
    let secret = SecretString::new(secret_json.to_string());
    let attachment = Attachment::from_secret(&secret)?;
    let mut plain = Vec::new();
    attachment.open(sealed_bytes.as_slice(), &mut plain)?;
    if plain.as_slice() != ATTACHMENT_PLAINTEXT {
        return Err(fail("kat attachment plaintext mismatch"));
    }
    attachment.verify(sealed_bytes.as_slice())?;
    Ok(())
}

/// Verify recovery code HKDF-SHA256 lookup id and signing seed derivation.
pub fn verify_recovery_kdf() -> Result<()> {
    let derive = |prefix: &[u8]| -> Result<String> {
        let mut info = Vec::with_capacity(prefix.len() + ACCOUNT_ID.len());
        info.extend_from_slice(prefix);
        info.extend_from_slice(ACCOUNT_ID.as_bytes());
        let mut out = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(None, RECOVERY_CODE_CANONICAL.as_bytes())
            .expand(&info, &mut out[..])
            .map_err(|_| fail("kat recovery hkdf"))?;
        Ok(hex_encode(out.as_slice()))
    };
    if derive(RECOVERY_LOOKUP_INFO_PREFIX)? != RECOVERY_LOOKUP_HEX {
        return Err(fail("kat recovery lookup mismatch"));
    }
    if derive(RECOVERY_KEY_INFO_PREFIX)? != RECOVERY_SEED_HEX {
        return Err(fail("kat recovery seed mismatch"));
    }
    Ok(())
}

/// Execute every deterministic KAT vector in this crate. Safe on both native targets and `wasm32`.
pub fn verify_all() -> Result<()> {
    verify_kdf_and_master_keys()?;
    verify_envelopes_and_wraps()?;
    verify_revision_aad_and_vault_open()?;
    verify_attachment_stream()?;
    verify_recovery_kdf()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prints the constants above. Run after a deliberate format change:
    /// `cargo test print_kat_vectors -- --ignored --nocapture`.
    #[test]
    #[ignore = "prints vectors; checks nothing"]
    fn print_kat_vectors() -> Result<()> {
        let salt = salt_bytes(SALT_HEX)?;
        let master = MasterKeys::derive(PASSWORD, &salt, KDF_PARAMS, ACCOUNT_ID)?;
        let out = |name: &str, value: String| println!("KAT {name} {value}");
        out(
            "ARGON2ID_STRETCHED_HEX",
            hex_encode(&stretch(PASSWORD, &salt, KDF_PARAMS)?[..]),
        );
        out("OPENING_KEY_HEX", hex_encode(master.opening().expose()));
        out(
            "PROOF_PUBLIC_KEY_HEX",
            hex_encode(&master.proof_public_key()),
        );
        let root = decode_key(ROOT_KEY_HEX, "root")?;
        let col_key = decode_key(COLLECTION_KEY_HEX, "col")?;
        let item_key = decode_key(ITEM_KEY_HEX, "item")?;
        let root_bytes = root_aad(ACCOUNT_ID).encode_aad();
        out("ROOT_WRAP_AAD_HEX", hex_encode(&root_bytes));
        out(
            "ROOT_WRAP_CIPHERTEXT_HEX",
            seal_fixed(
                master.opening(),
                ROOT_WRAP_NONCE_HEX,
                &root_bytes,
                root.expose(),
            )?,
        );
        for (purpose, aad_name, sealed_name, key, nonce, plain) in [
            (
                "collection-key",
                "COLLECTION_WRAP_AAD_HEX",
                "COLLECTION_WRAP_CIPHERTEXT_HEX",
                &root,
                COLLECTION_WRAP_NONCE_HEX,
                col_key.expose().to_vec(),
            ),
            (
                "collection-name",
                "COLLECTION_NAME_AAD_HEX",
                "COLLECTION_NAME_CIPHERTEXT_HEX",
                &col_key,
                COLLECTION_NAME_NONCE_HEX,
                COLLECTION_NAME.as_bytes().to_vec(),
            ),
        ] {
            let aad = Aad {
                account: ACCOUNT_ID,
                purpose,
                collection: COLLECTION_ID,
                item: "",
                revision: COLLECTION_EPOCH,
            }
            .encode();
            out(aad_name, hex_encode(&aad));
            out(sealed_name, seal_fixed(key, nonce, &aad, &plain)?);
        }
        for (purpose, aad_name, sealed_name, key, nonce, plain) in [
            (
                "item-key",
                "ITEM_KEY_REV_AAD_HEX",
                "ITEM_KEY_CIPHERTEXT_HEX",
                &col_key,
                ITEM_KEY_NONCE_HEX,
                item_key.expose().to_vec(),
            ),
            (
                "item-body",
                "ITEM_BODY_REV_AAD_HEX",
                "ITEM_BODY_CIPHERTEXT_HEX",
                &item_key,
                ITEM_BODY_NONCE_HEX,
                crate::vault::pad(ITEM_BODY_PLAINTEXT.as_bytes()).to_vec(),
            ),
        ] {
            let aad = RevAad {
                vault: ACCOUNT_ID,
                purpose,
                collection: COLLECTION_ID,
                item: ITEM_ID,
                revision: REVISION_ID,
                epoch: COLLECTION_EPOCH,
                parents: &[],
                updated_at: 1_700_000_000,
                tombstone: false,
                purge_after: None,
            }
            .encode();
            out(aad_name, hex_encode(&aad));
            out(sealed_name, seal_fixed(key, nonce, &aad, &plain)?);
        }
        Ok(())
    }

    /// Prints the integrity constants, once the constants above are in place.
    #[test]
    #[ignore = "prints vectors; checks nothing"]
    fn print_kat_integrity() -> Result<()> {
        let bytes = serde_json::to_vec(&vector_vault()).map_err(|_| fail("kat vault json"))?;
        let (digest, nonce, sealed) =
            crate::vault::kat_integrity(&bytes, &decode_key(ROOT_KEY_HEX, "root")?)?;
        println!("KAT MANIFEST_DIGEST_HEX {digest}");
        println!("KAT INTEGRITY_NONCE_HEX {nonce}");
        println!("KAT INTEGRITY_CIPHERTEXT_HEX {sealed}");
        Ok(())
    }

    // rk-test: contract
    #[test]
    fn all_vault_kat_vectors_verify_deterministically() -> Result<()> {
        verify_all()
    }
}
