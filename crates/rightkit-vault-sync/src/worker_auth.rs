//! The client half of the Worker proof (contract C2). It does no I/O: it reads the Worker's answers and makes the
//! request bodies, so the browser and the desktop share it and each uses its own transport.
//!
//! This module is the reference for request and answer bodies (contracts 1.1): bytes are lower-case hex and the action
//! names are [`ACTION_PROVE`], [`ACTION_ROTATE`] and [`ACTION_RECOVER`]. A rotate signs more than a prove: its transcript is followed by
//! `lp(new_public_key32) || lp(new_salt16) || memory_kib_u32_be || iterations_u32_be || lanes_u32_be`.
//!
//! | Call | Request | Answer |
//! | --- | --- | --- |
//! | `POST /v2/auth/challenge` | (ticket or device session) | `{salt, kdf: {memory_kib, iterations, lanes}, nonce, expires_at}` |
//! | `POST /v2/auth/prove` | `{nonce, signature}` | `{session, expires_at}` |
//! | `POST /v2/auth/rotate` | `{nonce, signature, public_key, salt, kdf}`; in recovery also `recovery_ticket` | `2xx` |
//!
//! The recovery routes are in [`crate::account_device`].
//!
//! Everything the Worker sends is untrusted: a key derivation cost below the floor or above the bound is refused
//! before any work is done, so a hostile Worker cannot ask for a weak derivation or one that exhausts the device.

use rightkit_account_client::{AppProfile, WARD};
use rightkit_password_vault::{
    worker_auth_transcript_in, worker_rotate_transcript_in, KdfParams, MasterKeys, PendingPassword,
    Vault,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::codec::{hex_decode, hex_encode};
use crate::error::{Error, Result};
use crate::identity::DeviceKeys;

pub const ACTION_PROVE: &str = "prove";
pub const ACTION_ROTATE: &str = "rotate";
pub const ACTION_RECOVER: &str = "recover";

/// Which vault on which Worker is being proven to. Both are inside the signature.
#[derive(Debug, Clone, Copy)]
pub struct WorkerTarget<'a> {
    pub account_id: &'a str,
    /// `https://host` with no path.
    pub origin: &'a str,
}

/// A checked challenge. It lives 60 seconds and is used once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub salt: [u8; 16],
    pub kdf: KdfParams,
    pub nonce: [u8; 16],
    pub expires_at: u64,
    app: &'static AppProfile,
}

/// The short-lived session sealed data needs.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Session {
    pub session: String,
    pub expires_at: u64,
}

impl core::fmt::Debug for Session {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Session(expires {})", self.expires_at)
    }
}

fn bad(reason: &'static str) -> Error {
    Error::Invalid {
        what: "worker answer",
        reason,
    }
}

fn sixteen(value: &str) -> Result<[u8; 16]> {
    hex_decode(value)
        .and_then(|bytes| <[u8; 16]>::try_from(bytes).ok())
        .ok_or_else(|| bad("a salt or nonce is not 16 bytes of hex"))
}

impl Challenge {
    /// Sign as this app; Ward where not called.
    pub fn with_app(mut self, app: &'static AppProfile) -> Self {
        self.app = app;
        self
    }

    pub fn parse(body: &[u8]) -> Result<Challenge> {
        #[derive(Deserialize)]
        struct Wire {
            salt: String,
            kdf: KdfParams,
            nonce: String,
            expires_at: u64,
        }
        let wire: Wire = serde_json::from_slice(body).map_err(|_| bad("not a challenge"))?;
        wire.kdf
            .validate()
            .map_err(|_| bad("key derivation settings out of bounds"))?;
        Ok(Challenge {
            app: &WARD,
            salt: sixteen(&wire.salt)?,
            kdf: wire.kdf,
            nonce: sixteen(&wire.nonce)?,
            expires_at: wire.expires_at,
        })
    }

    /// The keys the password gives for this challenge. Takes a while and at least 64 MiB.
    pub fn derive_keys(&self, password: &str, account_id: &str) -> Result<MasterKeys> {
        MasterKeys::derive(password, &self.salt, self.kdf, account_id)
            .map_err(|_| bad("the key derivation failed"))
    }

    fn signature(&self, keys: &MasterKeys, target: WorkerTarget<'_>, action: &str) -> String {
        hex_encode(&keys.sign_proof(&worker_auth_transcript_in(
            self.app.proof_domain,
            target.account_id,
            target.origin,
            action,
            &self.nonce,
            self.expires_at,
        )))
    }

    /// The body of `POST /v2/auth/prove`.
    pub fn prove_body(&self, keys: &MasterKeys, target: WorkerTarget<'_>) -> Value {
        json!({
            "nonce": hex_encode(&self.nonce),
            "signature": self.signature(keys, target, ACTION_PROVE),
        })
    }

    /// The body of `POST /v2/auth/rotate` for a password change that is prepared and not yet written. It is signed with
    /// the old key over the new key, salt and cost (contract 1.1), so the Worker stores only what was signed.
    pub fn rotate_body(
        &self,
        pending: &PendingPassword,
        target: WorkerTarget<'_>,
    ) -> Result<Value> {
        let previous = pending.previous().ok_or(Error::Invalid {
            what: "rotate",
            reason: "a reset is proven with a recovery ticket",
        })?;
        let (kdf, salt) = pending.kdf();
        let public_key = pending.public_key();
        let signature = previous.sign_proof(&worker_rotate_transcript_in(
            self.app.proof_domain,
            [target.account_id, target.origin],
            &self.nonce,
            self.expires_at,
            &public_key,
            &sixteen(salt)?,
            kdf,
        ));
        Ok(json!({
            "nonce": hex_encode(&self.nonce),
            "signature": hex_encode(&signature),
            "public_key": hex_encode(&public_key),
            "salt": salt,
            "kdf": kdf,
        }))
    }
}

/// What the Worker registers for a vault (`/cf/provision`): the proof public key and the derivation that gives its
/// private half. The vault must have been opened with the password.
pub fn registration(vault: &Vault) -> Result<Value> {
    let keys = vault.master_keys().ok_or(Error::Invalid {
        what: "vault",
        reason: "open it with the password first",
    })?;
    let (kdf, salt) = vault.kdf();
    Ok(json!({
        "public_key": hex_encode(&keys.proof_public_key()),
        "salt": salt,
        "kdf": kdf,
    }))
}

/// The one rule for a rotate whose pending change is still in `vault`: the salt a fresh challenge names decides, never
/// a refusal by itself, which can be the answer to a repeat of a request that was applied. `challenge` is `None` when
/// the Worker did not answer. `refused`: the request was answered with a refusal, so it cannot arrive later. `now` is
/// this device's clock in seconds. The answer is [`Vault::settle_password_change`]'s.
pub fn settle_rotate(
    vault: &mut Vault,
    challenge: Option<&[u8]>,
    refused: bool,
    now: u64,
) -> Result<Option<bool>> {
    let Some(challenge) = challenge.and_then(|body| Challenge::parse(body).ok()) else {
        return Ok(None);
    };
    let now = if refused { u64::MAX } else { now };
    vault
        .settle_password_change(&hex_encode(&challenge.salt), now)
        .map_err(|_| Error::Invalid {
            what: "password change",
            reason: "could not be written",
        })
}

/// The answer to a recovery ticket alone: the wraps and a nonce, and nothing of the vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryChallenge {
    pub recovery_wraps: Vec<Value>,
    pub nonce: [u8; 16],
    pub expires_at: u64,
    app: &'static AppProfile,
}

impl RecoveryChallenge {
    /// Sign as this app; Ward where not called.
    pub fn with_app(mut self, app: &'static AppProfile) -> Self {
        self.app = app;
        self
    }

    pub fn parse(body: &[u8]) -> Result<RecoveryChallenge> {
        #[derive(Deserialize)]
        struct Wire {
            #[serde(default)]
            recovery_wraps: Vec<Value>,
            nonce: String,
            expires_at: u64,
        }
        let wire: Wire =
            serde_json::from_slice(body).map_err(|_| bad("not a recovery challenge"))?;
        Ok(RecoveryChallenge {
            app: &WARD,
            recovery_wraps: wire.recovery_wraps,
            nonce: sixteen(&wire.nonce)?,
            expires_at: wire.expires_at,
        })
    }

    /// The body of `POST /v2/auth/recover`, sent behind the recovery ticket and answered with the full
    /// [`crate::SignInState`] and a second `{nonce, expires_at}` for the rotate. No device id is sent: the server tries
    /// each active roster key except recovery devices. The signature is in the body, never in a URL.
    pub fn recover_body(&self, signer: &DeviceKeys, target: WorkerTarget<'_>) -> Value {
        let transcript = worker_auth_transcript_in(
            self.app.proof_domain,
            target.account_id,
            target.origin,
            ACTION_RECOVER,
            &self.nonce,
            self.expires_at,
        );
        json!({
            "nonce": hex_encode(&self.nonce),
            "signature": hex_encode(&signer.sign(&transcript)),
        })
    }

    /// The body of `POST /v2/auth/rotate` during recovery: the ticket and, over the rotate transcript with a second
    /// fresh nonce, the same kind of signature. A ticket alone rotates nothing.
    pub fn rotate_body(
        &self,
        recovery_ticket: &str,
        signer: &DeviceKeys,
        pending: &PendingPassword,
        target: WorkerTarget<'_>,
    ) -> Result<Value> {
        let (kdf, salt) = pending.kdf();
        let public_key = pending.public_key();
        let transcript = worker_rotate_transcript_in(
            self.app.proof_domain,
            [target.account_id, target.origin],
            &self.nonce,
            self.expires_at,
            &public_key,
            &sixteen(salt)?,
            kdf,
        );
        Ok(json!({
            "recovery_ticket": recovery_ticket,
            "nonce": hex_encode(&self.nonce),
            "signature": hex_encode(&signer.sign(&transcript)),
            "public_key": hex_encode(&public_key),
            "salt": salt,
            "kdf": kdf,
        }))
    }
}

/// The answer to `POST /v2/auth/prove`.
pub fn parse_session(body: &[u8]) -> Result<Session> {
    serde_json::from_slice::<Session>(body)
        .ok()
        .filter(|s| !s.session.is_empty() && s.session.len() <= 4096)
        .ok_or_else(|| bad("not a session"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, VerifyingKey};
    use rightkit_password_vault::{worker_auth_transcript, worker_rotate_transcript};

    const PASSWORD: &str = "correct horse battery staple";
    const TARGET: WorkerTarget<'static> = WorkerTarget {
        account_id: "acct_00000000000000000000000000000001",
        origin: "https://ward-sync.example.test",
    };

    fn challenge_for(vault: &Vault) -> Result<Challenge> {
        let (kdf, salt) = vault.kdf();
        let body = json!({ "salt": salt, "kdf": kdf, "nonce": "a0".repeat(16), "expires_at": 1_800_000_060u64 });
        Challenge::parse(body.to_string().as_bytes())
    }

    /// What the Worker does with a registered key and a proof.
    fn accepts(registered: &Value, proof: &Value, challenge: &Challenge, action: &str) -> bool {
        let field =
            |v: &Value, name: &str| v[name].as_str().and_then(hex_decode).unwrap_or_default();
        let Ok(key) = <[u8; 32]>::try_from(field(registered, "public_key")) else {
            return false;
        };
        let Ok(signature) = Signature::from_slice(&field(proof, "signature")) else {
            return false;
        };
        let transcript = worker_auth_transcript(
            TARGET.account_id,
            TARGET.origin,
            action,
            &challenge.nonce,
            challenge.expires_at,
        );
        VerifyingKey::from_bytes(&key)
            .is_ok_and(|key| key.verify_strict(&transcript, &signature).is_ok())
    }

    #[test]
    fn the_password_alone_proves_to_the_worker_and_a_wrong_one_does_not() -> Result<()> {
        let vault = Vault::create_in_memory_for_account(
            TARGET.account_id,
            PASSWORD,
            "Personal",
            KdfParams::minimum(),
        )
        .map_err(|_| bad("vault"))?;
        let registered = registration(&vault)?;
        let challenge = challenge_for(&vault)?;
        // A new device has only the password and the challenge.
        let keys = challenge.derive_keys(PASSWORD, TARGET.account_id)?;
        let proof = challenge.prove_body(&keys, TARGET);
        assert!(accepts(&registered, &proof, &challenge, ACTION_PROVE));
        assert!(!accepts(&registered, &proof, &challenge, ACTION_ROTATE));
        let wrong = challenge.derive_keys("some other password entirely", TARGET.account_id)?;
        let refused = challenge.prove_body(&wrong, TARGET);
        assert!(!accepts(&registered, &refused, &challenge, ACTION_PROVE));
        let elsewhere = WorkerTarget {
            origin: "https://other.example.test",
            ..TARGET
        };
        let replayed = challenge.prove_body(&keys, elsewhere);
        assert!(!accepts(&registered, &replayed, &challenge, ACTION_PROVE));
        Ok(())
    }

    #[test]
    fn a_password_change_rotates_with_the_old_key_over_the_new_one() -> Result<()> {
        let mut vault = Vault::create_in_memory_for_account(
            TARGET.account_id,
            PASSWORD,
            "Personal",
            KdfParams::minimum(),
        )
        .map_err(|_| bad("vault"))?;
        let old = registration(&vault)?;
        let challenge = challenge_for(&vault)?;
        let pending = vault
            .prepare_password_change(PASSWORD, "violet anchor pudding 41")
            .map_err(|_| bad("change"))?;
        let body = challenge.rotate_body(&pending, TARGET)?;
        let transcript = |public_key: &[u8; 32]| {
            let (kdf, salt) = pending.kdf();
            worker_rotate_transcript(
                TARGET.account_id,
                TARGET.origin,
                &challenge.nonce,
                challenge.expires_at,
                public_key,
                &sixteen(salt).unwrap_or_default(),
                kdf,
            )
        };
        let field =
            |v: &Value, name: &str| v[name].as_str().and_then(hex_decode).unwrap_or_default();
        let key = <[u8; 32]>::try_from(field(&old, "public_key")).map_err(|_| bad("key"))?;
        let key = VerifyingKey::from_bytes(&key).map_err(|_| bad("key"))?;
        let signature =
            Signature::from_slice(&field(&body, "signature")).map_err(|_| bad("signature"))?;
        assert!(key
            .verify_strict(&transcript(&pending.public_key()), &signature)
            .is_ok());
        // Another key put in its place does not verify.
        assert!(key
            .verify_strict(&transcript(&[1; 32]), &signature)
            .is_err());
        assert!(!accepts(&old, &body, &challenge, ACTION_ROTATE));
        let public_key = body["public_key"].clone();
        vault.commit_password(pending).map_err(|_| bad("commit"))?;
        assert_eq!(registration(&vault)?["public_key"], public_key);
        Ok(())
    }

    /// `recovery_proof_vectors.json` is what the Worker tests against (contracts 1.2). Written from these values:
    /// `WARD_WRITE_VECTORS=1 cargo test recovery_proof_vectors`.
    #[test]
    fn recovery_proof_vectors_match() -> Result<()> {
        let root = [9u8; 32];
        let signer = crate::sign_in_device_keys(&root, TARGET.account_id)?;
        let nonce = [0xa0u8; 16];
        let expires_at = 1_800_000_060u64;
        let challenge = RecoveryChallenge {
            app: &WARD,
            recovery_wraps: Vec::new(),
            nonce,
            expires_at,
        };
        let recover = worker_auth_transcript(
            TARGET.account_id,
            TARGET.origin,
            ACTION_RECOVER,
            &nonce,
            expires_at,
        );
        let kdf = KdfParams::recommended();
        let (new_key, new_salt) = ([0x11u8; 32], [0x22u8; 16]);
        let rotate = worker_rotate_transcript(
            TARGET.account_id,
            TARGET.origin,
            &nonce,
            expires_at,
            &new_key,
            &new_salt,
            kdf,
        );
        let made = json!({
            "about": "Ward recovery proofs (contracts 1.2). Synthetic values only.",
            "root_key_hex": hex_encode(&root),
            "account_id": TARGET.account_id,
            "worker_origin": TARGET.origin,
            "device": signer.id().as_str(),
            "device_sign_public_key_hex": hex_encode(&signer.sign_public()),
            "nonce_hex": hex_encode(&nonce),
            "expires_at": expires_at,
            "recover_transcript_hex": hex_encode(&recover),
            "recover_body": challenge.recover_body(&signer, TARGET),
            "new_public_key_hex": hex_encode(&new_key),
            "new_salt_hex": hex_encode(&new_salt),
            "new_kdf": kdf,
            "rotate_transcript_hex": hex_encode(&rotate),
            "rotate_signature_hex": hex_encode(&signer.sign(&rotate)),
        });
        if std::env::var_os("WARD_WRITE_VECTORS").is_some() {
            let path = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/recovery_proof_vectors.json"
            );
            let text = serde_json::to_string_pretty(&made).map_err(|_| bad("vectors"))?;
            std::fs::write(path, text + "\n").map_err(|_| bad("vectors"))?;
            return Ok(());
        }
        let committed: Value = serde_json::from_str(include_str!("recovery_proof_vectors.json"))
            .map_err(|_| bad("vectors"))?;
        assert_eq!(made, committed);
        Ok(())
    }

    #[test]
    fn a_hostile_challenge_is_refused_before_any_derivation() {
        let challenge = |memory: u32, salt: &str| {
            let body = json!({
                "salt": salt, "nonce": "00".repeat(16), "expires_at": 1,
                "kdf": { "memory_kib": memory, "iterations": 3, "lanes": 4 },
            });
            Challenge::parse(body.to_string().as_bytes())
        };
        assert!(challenge(19 * 1024, &"00".repeat(16)).is_err());
        assert!(challenge(u32::MAX, &"00".repeat(16)).is_err());
        assert!(challenge(64 * 1024, "00").is_err());
        assert!(challenge(64 * 1024, &"00".repeat(16)).is_ok());
    }
}
