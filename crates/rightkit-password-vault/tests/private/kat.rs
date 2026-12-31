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
