//! Deterministic cross-target Known-Answer Test (KAT) vectors for sync wraps, enrollment bundles,
//! and recovery proofs.
//!
//! Pure Rust with zero OS, filesystem, clock, or entropy dependencies: runs identically on native
//! targets and `wasm32-unknown-unknown` via [`verify_all`].

use ed25519_dalek::{Signature, Verifier, VerifyingKey};

use crate::codec::{hex_decode, hex_encode, ZERO_HASH};
use crate::enroll::{open_bundle, EnrollTranscript};
use crate::error::{Error, Result};
use crate::identity::{DeviceId, DeviceKeys};
use crate::keydist::{key_id, CollectionMetaEnvelope, KeyWrap};
use crate::recovery::{canonicalize, RecoveryKeys};
use crate::roster::{Action, PairingProof, Roster, RosterEntry};

/// Explicit vector suite version (unfrozen until external cryptographic review).
pub const KAT_SUITE_VERSION: u32 = 2;

pub const ACCOUNT_ID: &str = "acct_00000000000000000000000000000001";
pub const COLLECTION_ID: &str = "col_00000000000000000000000000000001";
pub const COLLECTION_EPOCH: u64 = 1;
pub const COLLECTION_NAME: &str = "Personal";
pub const ROOT_KEY_HEX: &str = "303132333435363738393a3b3c3d3e3f404142434445464748494a4b4c4d4e4f";
pub const COLLECTION_KEY_HEX: &str =
    "505152535455565758595a5b5c5d5e5f606162636465666768696a6b6c6d6e6f";

// ---- Vector 1: Recovery Code & Ed25519 Proof -----------------------------------------------------

pub const RECOVERY_CODE: &str = "RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ";
pub const RECOVERY_CODE_CANONICAL: &str = "RPR10123456789ABCDEFGHJKMNPQRSTVWXYZ";
pub const RECOVERY_LOOKUP_HEX: &str =
    "abb5db7e0bf31e1ec2f82dcf2e0ce7978df4ac708985140d58ced928e7d911ab";
pub const RECOVERY_VERIFIER_HEX: &str =
    "6994ed71f9d8d3d1fa371a915693f6a0aebb33260067a9f19fe3afd521193bd0";
pub const RECOVERY_CHALLENGE: &str = "ward-kat-recovery-challenge-1";
pub const RECOVERY_PROOF_SIGNATURE_HEX: &str = "860efed17a1d5a71572e071ee1d0777bc7950d8645ab52f0bdbade89771c22c92d0b4f07efa0ea46eed6a638b5293f2941d92ce2090fdf0251f35262e9aa7c03";

// ---- Vector 2: Collection Key Wrap & Encrypted Collection Name -----------------------------------

pub const ISSUER_SIGN_SEED: [u8; 32] = [0x01; 32];
pub const ISSUER_ENC_SEED: [u8; 32] = [0x02; 32];
pub const RECIPIENT_SIGN_SEED: [u8; 32] = [0x03; 32];
pub const RECIPIENT_ENC_SEED: [u8; 32] = [0x04; 32];

pub const ISSUER_DEVICE_ID: &str = "5ca703f5ab019bcf0664402aeb774635";
pub const RECIPIENT_DEVICE_ID: &str = "d8999a19e29d6591b0dac81e14ba09fe";
pub const COLLECTION_KEY_ID: &str = "b882f1d8787a6b30";

pub const WRAP_ENCAPSULATED_HEX: &str = "115a240962cac7188ca75ade8b6d1fec1c800021c81c703ef376af479a602c9b24b2493ca23350c038a03d50426fd64021fe4f0acc014a531543679b12cbd82ec07c68f33d6b1f16bc6772772e5655b335ce9b47a93fd648c1b9d1c5e20f12f938f1addd62dd94f84210186107cf26c7d15614155543ac3e5b7c38428ecc026098df54704a6964935dafe6bb5a11ee1696468c17d2793f1f9256420bf5065f42aae539da08a8d52e9f0fec31a18045d94e931ca47a442f349cc3d3c6bcd6b1435aa4940f1601288010a98eb8258991b545462164e0940b4230941033becf444d2dad0a7de42a1f3a2156544936f4ad3ff2147cc5a49c25126b2115ce5a2ebb27ce546e30a8d6ca5a0144d038b43af5ae1bcde00da16f002aa77a17de8c5efa1ed19c7eeec52eafc7593da465f734c7f15349b9d0bfe455059ebb2d9e37053f3b02fb78cb82e8bd4280b51d2a1e06685e55703e728e1f2967435b4a7594c748ef0ce611e83a4bd779d123f58179c7261c9f189acb5d82954778fca25b1106520d6e13e94dc4f36394b4ff3b4cf684531acf77ace09e363a4ea112e801b96ecb2da493f268dad27498ab205345e04d4679f5eebd7260d41bd2cfa0555c91cfa468dd6500cca40f03f0bc6b8c0e9cd5db47f3a84c6abce940453f4dea53b03b661acfbe587ece4416e706ec048801c023d857738f9a7c9f4d1c02d4af8242510641bca507285722a3900cdc81e30fa052451296cb01da25e84d996f8b07adfe5da844257067b9fa2cab6d32262ed960afa96260333c81ed060c60fd2c30ac163ec2a10908f19da13801ba3b7acdcb1d70521c5398ed410a5b66633c4d5cdbe575fa2347566748a5eaaea3f4cbd61c762f51396c898bc2a0bf2b3b45727692024f48b7384cb1d81109df335c0f240f29e1e0dcb39198f14fbe2c0dbaa02145535650568b6459f5fa519923fbd0d049c49788f99e70a715f9a8a469823dd86cc26d585a51c891c5c2de14ed989081cedf52b7d358f963b485b726f96103ac819b4755a152ad6bd049eb62542594a49c946f95a38e3e8e3bded1e06b96fc43c0583109a54a5992302d7e8b06bc9c6d86407c873f9424062637529c300b27ee79ab180d18c7527bf70e349d8d0b0e3bf00f9d8a436936bd7c23bd050c0c0ca1b608ef25aeefb79de52f430c73663c2b2750a2a535662f740529a0b945de9e1bf92aebcaafbcdeff78c14f135021b0a78c680198a8f4852300f5863cae3d42e2ba48529c4c705ec3fe1f7caaf7d63f2a204d75f352ee1b2b9ded8c8a048287756416bc52683b1634973fdce5ce4bdce1a61783cf3d6ce3e1ff00d969742fa81fb04e5e2da4ef62a487a3649b17c05c7d1a842156c53a68399aec5277335ec674da3bb3ac52fe2d88c9d0ee58a3879dc3720a0ccb639fbc8f93110689f8e05f610594b1e84ea04f6d0aa145c9d00d29a074192007d814ae07f435f665f0da99b813b82546d76c186f787e43694b03a4e4bc6f2c5eba6eaba88aa190d38a21475b7cb95039309dd70850b3246174bddc287f54eb2f15f82e58443319563e0b1c2c84093075";
pub const WRAP_SEALED_HEX: &str = "cd5cc9ebfb16a371e296b743b298245a9d1f157235168f7e7567103951990977a45b852a1be0da64d90afd0a7beed866";
pub const META_NONCE_HEX: &str = "6541b073385446e82b895e34474106981b67ec578e03d0d3";
pub const META_SEALED_HEX: &str = "f7afafd1297c541f61a12fe2d058286fe396ef405c5e58ce";
pub const WRAP_SIGNATURE_HEX: &str = "1f7040fc7485171c6e0a88f763f10249ba5899571c931742a185fb4db27a6edcac37d1bf085a2e268146abbe7ab10f8b185f3c07329b373ad56549fd29aa5404";

// ---- Vector 3: Enrollment Transcript & Sealed Enrollment Bundle ----------------------------------

pub const ENROLL_SLOT: &str = "slot_kat_01";
pub const ENROLL_NONCE_NEW: [u8; 16] = [0xaa; 16];
pub const ENROLL_NONCE_APPROVER: [u8; 16] = [0xbb; 16];
pub const ENROLL_ROSTER_SEQ: u64 = 2;
pub const ENROLL_ROSTER_HEAD: [u8; 32] = [0xcc; 32];
pub const ENROLL_GENERATION: u64 = 3;
pub const ENROLL_HEADER_JSON: &str =
    r#"{"format":"rightkit-password-vault/3","account":"acct_00000000000000000000000000000001"}"#;
pub const ENROLL_TRANSCRIPT_HASH_HEX: &str =
    "41601781da6d0f594052fe66c62d9f1a1eeed426593c08b0d4873199ee42149d";
pub const ENROLL_BUNDLE_HEX: &str = "0002a0797434d679a946f6f5510b61e6860ad9ec43ca04cc7569609acba514d08512f8ad3b47690aa00fcab65947b194237b64434cbe77f4c4a0411bcb2c01168cb510eed3cdc8621bdda372481bbaad155af42702fdbdaa426988e357100b613aac29ca4873e4885ba6a0ac8d9a236abce2abc9c8d5298550d3051bb80acbe0f6e9e6e5e6b4a6da99680b52959753d5a639e7e934f4a5fa7e245b5e995777eb8c83630c698ab043fa18d0c78dcf6b2cfe93ca26deffb8114d59d4b12bf507168cf8cb6f299fe40e89514357e73ee6f43e59538933f541e4076ead41d1841530dde911a5b2a88e8be5685fd5e4b431649388b110978a7c9a6b95556c0dcf3c13c54466871e6038d980a1a059804565fe412d3cb2eaf9b44362a0b31d49641029659a815a9b82a48eaa6cded4bc7d924790f4facf0841bdf3a2830330a8fa579f97549f92a57fe6961568a9c4b59baf93ae7bd5820c5ca3ebcc5b3acf30bc6a014faae8a247bc6b38ad340a2d1b380efe7463fe00ae188c02e076b7fc9107542a800412f1f3995630651d6fb82ea6ccd4133ae3dab1d8ed0dfe13c9588d7f2aa6ca2da15eddd599edb62f8a1a49313a6f071cae46c30b88cf2628c100376d59a7ce6f394c13df4f4150404f3df3c968016a04e5da0d154455492ecc94a4ed648d1e9d9f8bc0dfa514273d466af052ac96ce98114e428b5f663ea968e8c8551c713b303e072309ce330d81ef51af245e752e2dbbeef5a8c415a74dfbd3e57a48ab8e4f321d672ecce6327830d041e0b76eae4ab3d9ebd11b1ce41aa4d32a710287806168fadab5c28a1bbd2550c7fbc51108ba3d39e343ef52cac27623dae266b4e6ebb69c591d7a74ffef4d91ddb21dc51661e81c79e9cbe9964830ce8fcfaebe6203180afd9635d850667c6200b949f21f0b1e17e47f0ee874b201082f4414df53e9b6835446559edfa7ca2e6081c944b942a6fb3c4f7a98c9e9c210f1ac4fd7c039b20d29d5f0407eb9e08518fca1486863ed676683b053404d6c0b378ff462ab28c71453a0c72b2c38ae2c9547e0307224e58a9f6ee471336c62daa3033e17f3c6a7da81d08b427ef16179eda0a77a510ccf418ca9923493b74ce00c220aeab55c6aacb1ee2d09d75402206a91b86198d4d817116d0ea150da6d5ce68329622881abaee56c13f9d70c6b6cdd818c679a5f40347f07ec6149c98f965deeca5b382fe268ea14469a9b135ac277ad3b432a25536089abd6f386730fb319e53d5c8776fca10b2244ee874d693844674244d37e3772634371dc8dad0795e1bdb5a8c508e2f524dcdc906ad1ab4d4ffc8f9ee131db0397868beb9fb3839cb6d317408a883c4588029f9b74458cae828b818f52e2802e0448c8c6cf0db839ace61dda50dbd83efd2fac77af64789c20d4b866cc24f489aa457e9764a11e1e6138e8fe9a5f092912b697860e576e82a22003431f917079d5f0710cf15c91152c140505a5011cb95e38b23b105e37e32bf8be7b38b60d0b81c3539172c490dff37c963bd1ffaf4d568d80ebda4d104dfeda7b679aea0107d2cbb4d78d7785b382d397144c0d0f350e09ecf7243be601a2fe98c41dc67ef3775e5dd0e7c8830d031bb6bb59e729b1a928edaa1269db5a87a12c2b9a07ad06e65d134240eadef949b0ff958edd8fdfd26f996436ff59a25152fb824c1eae471ee422f73f6e4f0e78c36a41e95a2c7e030435c7fd2fc466725b54d6e270649d19584a7085ccbfb7f24860c7d27344891fe71836416be60917c41b72e6b0";

fn fail(reason: &'static str) -> Error {
    Error::Invalid {
        what: "kat",
        reason,
    }
}

fn decode_hex(hex: &str, reason: &'static str) -> Result<Vec<u8>> {
    hex_decode(hex).ok_or_else(|| fail(reason))
}

fn decode_32(hex: &str, reason: &'static str) -> Result<[u8; 32]> {
    decode_hex(hex, reason)?
        .try_into()
        .map_err(|_| fail(reason))
}

/// Verify recovery code canonicalization, lookup id, Ed25519 verifier, and deterministic proof signature.
pub fn verify_recovery_proof() -> Result<()> {
    let canonical = canonicalize(RECOVERY_CODE)?;
    if canonical.as_str() != RECOVERY_CODE_CANONICAL {
        return Err(fail("recovery canonicalization mismatch"));
    }
    let keys = RecoveryKeys::derive(RECOVERY_CODE, ACCOUNT_ID)?;
    if keys.lookup_id() != RECOVERY_LOOKUP_HEX {
        return Err(fail("recovery lookup mismatch"));
    }
    if keys.verifier_hex() != RECOVERY_VERIFIER_HEX {
        return Err(fail("recovery verifier mismatch"));
    }
    let sig_bytes = keys.sign_proof(RECOVERY_CHALLENGE)?;
    if hex_encode(&sig_bytes) != RECOVERY_PROOF_SIGNATURE_HEX {
        return Err(fail("recovery proof signature mismatch"));
    }
    let vk = VerifyingKey::from_bytes(&keys.verifier_bytes()).map_err(|_| Error::BadKey)?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| Error::BadSignature)?;
    let signed = crate::recovery::recovery_proof_bytes(RECOVERY_CHALLENGE);
    vk.verify(&signed, &sig).map_err(|_| Error::BadSignature)?;
    let forged = crate::recovery::recovery_proof_bytes("ward-kat-recovery-challenge-2");
    if vk.verify(&forged, &sig).is_ok() {
        return Err(fail("forged recovery proof accepted"));
    }
    Ok(())
}

/// Verify `KeyWrap` (HPKE with X-Wing), Ed25519 signature and collection name AAD.
pub fn verify_key_wrap() -> Result<()> {
    let issuer = DeviceKeys::from_seeds(&ISSUER_SIGN_SEED, &ISSUER_ENC_SEED)?;
    let recipient = DeviceKeys::from_seeds(&RECIPIENT_SIGN_SEED, &RECIPIENT_ENC_SEED)?;
    if issuer.id().as_str() != ISSUER_DEVICE_ID || recipient.id().as_str() != RECIPIENT_DEVICE_ID {
        return Err(fail("device id derivation mismatch"));
    }
    let col_key = decode_32(COLLECTION_KEY_HEX, "collection key hex")?;
    if key_id(&col_key) != COLLECTION_KEY_ID {
        return Err(fail("collection key_id mismatch"));
    }

    let e1 = RosterEntry::bootstrap(ACCOUNT_ID, &issuer);
    let mut roster = Roster::new(ACCOUNT_ID, issuer.id().clone());
    roster.apply(&e1)?;
    let mut e2 = RosterEntry {
        suite: crate::hybrid::SUITE_HYBRID,
        account: ACCOUNT_ID.to_string(),
        seq: 2,
        prev_hash: roster.head_hash(),
        action: Action::Enroll,
        device: recipient.id().clone(),
        sign_key: recipient.sign_public(),
        enc_key: recipient.enc_public(),
        signer: issuer.id().clone(),
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: Some(PairingProof {
            nonce_new: ENROLL_NONCE_NEW,
            nonce_approver: ENROLL_NONCE_APPROVER,
        }),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    e2.sign(&issuer);
    e2.countersign(&recipient);
    roster.apply(&e2)?;

    let wrap = KeyWrap {
        account: ACCOUNT_ID.to_string(),
        collection: COLLECTION_ID.to_string(),
        epoch: COLLECTION_EPOCH,
        key_id: COLLECTION_KEY_ID.to_string(),
        recipient: DeviceId::parse(RECIPIENT_DEVICE_ID)?,
        issuer: DeviceId::parse(ISSUER_DEVICE_ID)?,
        roster_seq: 2,
        suite: crate::hybrid::SUITE_HYBRID,
        encapsulated: decode_hex(WRAP_ENCAPSULATED_HEX, "wrap encapsulated key")?,
        sealed: decode_hex(WRAP_SEALED_HEX, "wrap sealed")?,
        meta: Some(CollectionMetaEnvelope {
            nonce: decode_hex(META_NONCE_HEX, "meta nonce")?,
            sealed: decode_hex(META_SEALED_HEX, "meta sealed")?,
        }),
        signature: decode_hex(WRAP_SIGNATURE_HEX, "wrap signature")?,
    };
    let (opened_key, opened_name) = wrap.open_with_name(&recipient, &roster)?;
    if *opened_key != col_key || opened_name.as_deref() != Some(COLLECTION_NAME) {
        return Err(fail("key wrap open mismatch"));
    }

    // Tampered wrap must fail verification.
    let mut tampered = wrap;
    if let Some(first) = tampered.sealed.first_mut() {
        *first ^= 0x01;
    }
    if tampered.open_with_name(&recipient, &roster).is_ok() {
        return Err(fail("tampered key wrap accepted"));
    }
    Ok(())
}

/// Verify `EnrollTranscript::hash` and sealed enrollment bundle opening via `open_bundle`.
pub fn verify_enroll_bundle() -> Result<()> {
    let recipient = DeviceKeys::from_seeds(&RECIPIENT_SIGN_SEED, &RECIPIENT_ENC_SEED)?;
    let root_key = decode_32(ROOT_KEY_HEX, "root key hex")?;
    let transcript = EnrollTranscript {
        slot: ENROLL_SLOT,
        account: ACCOUNT_ID,
        approver: ISSUER_DEVICE_ID,
        new_device: RECIPIENT_DEVICE_ID,
        root_device: ISSUER_DEVICE_ID,
        nonce_new: ENROLL_NONCE_NEW,
        nonce_approver: ENROLL_NONCE_APPROVER,
        roster_seq: ENROLL_ROSTER_SEQ,
        roster_head: ENROLL_ROSTER_HEAD,
    };
    if hex_encode(&transcript.hash()) != ENROLL_TRANSCRIPT_HASH_HEX {
        return Err(fail("enroll transcript hash mismatch"));
    }
    let sealed = decode_hex(ENROLL_BUNDLE_HEX, "enroll bundle hex")?;
    let opened = open_bundle(&recipient, &transcript, &sealed)?;
    if *opened.root != root_key
        || opened.generation != ENROLL_GENERATION
        || opened.header_json.as_slice() != ENROLL_HEADER_JSON.as_bytes()
    {
        return Err(fail("enroll bundle contents mismatch"));
    }
    let wrong_transcript = EnrollTranscript {
        roster_seq: ENROLL_ROSTER_SEQ + 1,
        ..transcript
    };
    if open_bundle(&recipient, &wrong_transcript, &sealed).is_ok() {
        return Err(fail("wrong enroll transcript accepted"));
    }
    Ok(())
}

/// Execute every deterministic KAT vector in this crate. Safe on both native targets and `wasm32`.
/// The published X-Wing vectors (draft-connolly-cfrg-xwing-kem), against the pinned crates: the public key `hpke`
/// derives from each secret, and the shared secret each ciphertext decapsulates to.
pub fn verify_xwing() -> Result<()> {
    use x_wing::{Decapsulate, KeyInit};

    let vectors: Vec<std::collections::BTreeMap<String, String>> =
        serde_json::from_str(include_str!("xwing_vectors.json"))
            .map_err(|_| fail("x-wing vector file"))?;
    if vectors.is_empty() {
        return Err(fail("x-wing vector file"));
    }
    for vector in vectors {
        let field = |name: &str| {
            vector
                .get(name)
                .and_then(|hex| hex_decode(hex))
                .ok_or_else(|| fail("x-wing vector field"))
        };
        let seed = decode_32(
            vector.get("sk").map_or("", String::as_str),
            "x-wing secret key",
        )?;
        if crate::hybrid::public_of(&seed)?.as_bytes() != field("pk")?.as_slice() {
            return Err(fail("x-wing public key mismatch"));
        }
        let secret = x_wing::DecapsulationKey::new_from_slice(&seed)
            .map_err(|_| fail("x-wing secret key"))?;
        let ciphertext = x_wing::Ciphertext::try_from(field("ct")?.as_slice())
            .map_err(|_| fail("x-wing ciphertext"))?;
        if secret.decapsulate(&ciphertext).as_slice() != field("ss")?.as_slice() {
            return Err(fail("x-wing shared secret mismatch"));
        }
    }
    Ok(())
}

/// Execute every deterministic KAT vector in this crate. Safe on both native targets and `wasm32`.
pub fn verify_all() -> Result<()> {
    verify_xwing()?;
    verify_recovery_proof()?;
    verify_key_wrap()?;
    verify_enroll_bundle()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keydist::seal_collection_name;

    /// Prints the wrap and bundle constants above. The encapsulation is random, so run it only after a deliberate
    /// format change: `cargo test print_sync_vectors -- --ignored --nocapture`.
    #[test]
    #[ignore = "prints vectors; checks nothing"]
    fn print_sync_vectors() -> Result<()> {
        let issuer = DeviceKeys::from_seeds(&ISSUER_SIGN_SEED, &ISSUER_ENC_SEED)?;
        let recipient = DeviceKeys::from_seeds(&RECIPIENT_SIGN_SEED, &RECIPIENT_ENC_SEED)?;
        println!("KAT ISSUER_DEVICE_ID {}", issuer.id().as_str());
        println!("KAT RECIPIENT_DEVICE_ID {}", recipient.id().as_str());
        let e1 = RosterEntry::bootstrap(ACCOUNT_ID, &issuer);
        let mut roster = Roster::new(ACCOUNT_ID, issuer.id().clone());
        roster.apply(&e1)?;
        let mut e2 = e1.clone();
        e2.seq = 2;
        e2.prev_hash = roster.head_hash();
        e2.device = recipient.id().clone();
        e2.sign_key = recipient.sign_public();
        e2.enc_key = recipient.enc_public();
        e2.pairing = Some(PairingProof {
            nonce_new: ENROLL_NONCE_NEW,
            nonce_approver: ENROLL_NONCE_APPROVER,
        });
        e2.sign(&issuer);
        e2.countersign(&recipient);
        roster.apply(&e2)?;
        let col_key = decode_32(COLLECTION_KEY_HEX, "collection key hex")?;
        let meta = seal_collection_name(ACCOUNT_ID, COLLECTION_ID, 1, &col_key, COLLECTION_NAME)?;
        let wrap = KeyWrap::issue_with_name(
            &issuer,
            &roster,
            COLLECTION_ID,
            COLLECTION_EPOCH,
            &col_key,
            recipient.id(),
            COLLECTION_NAME,
        )?;
        let meta = wrap.meta.clone().unwrap_or(meta);
        println!(
            "KAT WRAP_ENCAPSULATED_HEX {}",
            hex_encode(&wrap.encapsulated)
        );
        println!("KAT WRAP_SEALED_HEX {}", hex_encode(&wrap.sealed));
        println!("KAT META_NONCE_HEX {}", hex_encode(&meta.nonce));
        println!("KAT META_SEALED_HEX {}", hex_encode(&meta.sealed));
        println!("KAT WRAP_SIGNATURE_HEX {}", hex_encode(&wrap.signature));
        let transcript = EnrollTranscript {
            slot: ENROLL_SLOT,
            account: ACCOUNT_ID,
            approver: issuer.id().as_str(),
            new_device: recipient.id().as_str(),
            root_device: issuer.id().as_str(),
            nonce_new: ENROLL_NONCE_NEW,
            nonce_approver: ENROLL_NONCE_APPROVER,
            roster_seq: ENROLL_ROSTER_SEQ,
            roster_head: ENROLL_ROSTER_HEAD,
        };
        println!(
            "KAT ENROLL_TRANSCRIPT_HASH_HEX {}",
            hex_encode(&transcript.hash())
        );
        let sealed = crate::enroll::seal_bundle(
            &recipient.enc_public(),
            &transcript,
            &crate::enroll::BundleContents {
                root: zeroize::Zeroizing::new(decode_32(ROOT_KEY_HEX, "root")?),
                generation: ENROLL_GENERATION,
                header_json: ENROLL_HEADER_JSON.as_bytes().to_vec(),
            },
        )?;
        println!("KAT ENROLL_BUNDLE_HEX {}", hex_encode(&sealed));
        Ok(())
    }

    // rk-test: contract
    #[test]
    fn all_sync_kat_vectors_verify_deterministically() -> Result<()> {
        verify_all()
    }
}
