//! Sign-in on any browser (P1.5), as far as the service contracts go. Level 1 is the account (contract C4). Level 2
//! proves the master password to the user's Worker (C2): the ticket fetches the salt and a challenge, the keys are
//! derived here, and the signature gets a short read-only session.
//!
//! With that session the browser reads the vault's header, opens it, and enrolls itself; sync then brings the items.
//!
//! The challenge and the proof are `rightkit_vault_sync::worker_auth`'s. That module reads the answer to `prove` as
//! `{session, expires_at}`.
#![deny(unsafe_code)]

use rightkit_password_vault::Vault;
use rightkit_vault_sync::header::Header;
use rightkit_vault_sync::worker_auth::{parse_session, Challenge, WorkerTarget};
use rightkit_vault_sync::{enroll_body, sign_in_browser, DeviceKeys, SignInState};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::account::{self, AccountRequest, SessionState, SignedIn};
use crate::app::app;
use crate::crypt::{hex_encode, seal_device_keys, seeds_of};
use crate::error::{from_vault, Code, CoreError, Result};
use crate::keys::Made;
use crate::origin::PinnedOrigin;
use crate::roster::PinWire;
use crate::session::Core;

/// One request to the user's Worker.
pub struct WorkerRequest {
    pub url: String,
    pub bearer: Option<Zeroizing<String>>,
    pub body: Zeroizing<String>,
}

impl core::fmt::Debug for WorkerRequest {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "WorkerRequest({})", self.url)
    }
}

/// What the page draws from, before it asks for a master password.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub state: SessionState,
    pub email: Option<String>,
    pub sync_address: Option<String>,
}

#[derive(Default)]
pub struct SignIn {
    signed_in: Option<SignedIn>,
    challenge: Option<Challenge>,
    proof: Option<Value>,
    proven: bool,
    /// The read-only session the proof earned.
    session: Option<Zeroizing<String>>,
    /// The vault opened from the server's header, kept until this browser is on the device list.
    joining: Option<Made>,
    enrolled: bool,
    /// Why the last step of the master password failed ([`SignIn::failure`]).
    failure: Option<&'static str>,
}

/// The code of a Worker's answer that stopped a step of the master password; `on_401` is what `401` means there.
fn failure_of(status: u16, on_401: &'static str) -> &'static str {
    match status {
        401 => on_401,
        429 => "too_many_attempts",
        0 | 500..=599 => "server_unreachable",
        _ => "server_refused",
    }
}

fn not_proven() -> CoreError {
    CoreError::invalid("Prove your master password first.")
}

fn refused() -> CoreError {
    CoreError::new(Code::SignIn, "That master password was not accepted.")
}

fn no_answer() -> CoreError {
    CoreError::new(Code::Sync, "Your vault's server did not answer. Try again.")
}

fn worker_refusal(status: u16) -> CoreError {
    match status {
        401 | 403 => refused(),
        429 => CoreError::new(
            Code::Throttled,
            "Too many attempts. Wait a minute and try again.",
        ),
        _ => no_answer(),
    }
}

impl SignIn {
    pub fn account_request(email: &str, password: &str, totp: &str) -> Result<AccountRequest> {
        account::login_email(email, password, Some(totp))
    }

    /// Level-1 OAuth sign-in (`POST /login/oauth`, R1/C4).
    pub fn oauth_request(
        provider: &str,
        id_token: &str,
        nonce: Option<&str>,
    ) -> Result<AccountRequest> {
        account::login_oauth(provider, id_token, nonce)
    }

    /// Replace the signed-in account's email login or TOTP seed using its `level1_session` (Contracts v1.3).
    pub fn bind_email_request(
        &self,
        email: &str,
        account_password: &str,
        totp_seed: Option<&str>,
    ) -> Result<AccountRequest> {
        let signed_in = self
            .signed_in
            .as_ref()
            .ok_or_else(|| CoreError::invalid("Sign in to your account first."))?;
        if signed_in.level1_session.is_empty() {
            return Err(CoreError::invalid("Sign in to your account again."));
        }
        account::bind_email_with_session(
            &signed_in.level1_session,
            email,
            account_password,
            totp_seed,
        )
    }

    /// The service's answer to level 1. Returns the vault's address, if setup was finished.
    pub fn account_answer(&mut self, status: u16, body: &str) -> Result<Option<String>> {
        *self = SignIn::default();
        let signed_in = account::read_login(status, body)?;
        let address = signed_in
            .sync_worker
            .as_ref()
            .map(|o| o.as_str().to_string());
        self.signed_in = Some(signed_in);
        Ok(address)
    }

    /// Ask the account site who is signed in here (`POST /session`).
    pub fn session_request() -> Result<AccountRequest> {
        account::session()
    }

    /// Where this browser stands, the address signed in, and the vault's address. With a vault, sign-in goes on with
    /// `challenge_request`; without one, sign-up does.
    pub fn session_answer(&mut self, status: u16, body: &str) -> Session {
        *self = SignIn::default();
        let (state, signed_in) = account::read_session(status, body);
        let answer = Session {
            state,
            email: signed_in.as_ref().and_then(|s| s.email.clone()),
            sync_address: signed_in
                .as_ref()
                .and_then(|s| s.sync_worker.as_ref())
                .map(|o| o.as_str().to_string()),
        };
        self.signed_in = signed_in;
        answer
    }

    fn account(&self) -> Result<(&SignedIn, &str)> {
        let signed_in = self
            .signed_in
            .as_ref()
            .ok_or_else(|| CoreError::invalid("Sign in to your account first."))?;
        let origin = signed_in
            .sync_worker
            .as_ref()
            .ok_or_else(|| CoreError::invalid("This account has no vault set up yet."))?;
        Ok((signed_in, origin.as_str()))
    }

    /// `POST /v2/auth/challenge` with the ticket, which is spent by it (C3).
    pub fn challenge_request(&self) -> Result<WorkerRequest> {
        let (signed_in, origin) = self.account()?;
        Ok(WorkerRequest {
            url: format!("{origin}/v2/auth/challenge"),
            bearer: Some(signed_in.ticket.clone()),
            body: Zeroizing::new("{}".to_string()),
        })
    }

    /// Derive the keys from the master password for this challenge and sign it. Slow: the Argon2id derivation.
    pub fn challenge_answer(
        &mut self,
        status: u16,
        body: &str,
        master: &str,
    ) -> Result<WorkerRequest> {
        self.failure = None;
        if status != 200 {
            // The ticket is what was refused: nothing made from the password has been sent yet.
            self.failure = Some(failure_of(status, "sign_in_ended"));
            return Err(worker_refusal(status));
        }
        let challenge = Challenge::parse(body.as_bytes())
            .map_err(|_| {
                self.failure = Some("server_refused");
                no_answer()
            })?
            .with_app(app());
        crate::session::check_capacity(&challenge.kdf, 0)?;
        let (signed_in, origin) = self.account()?;
        let keys = challenge
            .derive_keys(master, &signed_in.account_id)
            .map_err(|_| no_answer())?;
        let target = WorkerTarget {
            account_id: &signed_in.account_id,
            origin,
        };
        let proof = challenge.prove_body(&keys, target);
        let request = WorkerRequest {
            url: format!("{origin}/v2/auth/prove"),
            bearer: None,
            body: Zeroizing::new(proof.to_string()),
        };
        self.challenge = Some(challenge);
        self.proof = Some(proof);
        Ok(request)
    }

    /// The Worker took the proof: it returned a read-only session.
    pub fn prove_answer(&mut self, status: u16, body: &str) -> Result<()> {
        self.failure = None;
        if self.proof.take().is_none() {
            return Err(CoreError::invalid("There is no proof under way."));
        }
        if status != 200 {
            self.failure = Some(failure_of(status, "wrong_master_password"));
            return Err(worker_refusal(status));
        }
        let session = parse_session(body.as_bytes()).map_err(|_| {
            self.failure = Some("server_refused");
            no_answer()
        })?;
        self.session = Some(Zeroizing::new(session.session));
        self.proven = true;
        Ok(())
    }

    /// Asks for the vault's header and device list. An empty body means `GET`.
    pub fn header_request(&self) -> Result<WorkerRequest> {
        let (_, origin) = self.account()?;
        let session = self.session.clone().ok_or_else(not_proven)?;
        Ok(WorkerRequest {
            url: format!("{origin}/v2/auth/header"),
            bearer: Some(session),
            body: Zeroizing::new(String::new()),
        })
    }

    /// Open the vault the header describes with the master password, take the collection keys wrapped to the sign-in
    /// device, and ask the Worker to add this browser to the device list. Slow: the Argon2id derivation.
    pub fn header_answer(
        &mut self,
        status: u16,
        body: &str,
        master: &str,
    ) -> Result<WorkerRequest> {
        self.failure = None;
        if status != 200 {
            self.failure = Some(failure_of(status, "sign_in_ended"));
            return Err(worker_refusal(status));
        }
        let session = self.session.clone().ok_or_else(not_proven)?;
        let (signed_in, origin) = self.account()?;
        let origin = origin.to_string();
        let account = signed_in.account_id.clone();
        let state: SignInState = serde_json::from_str(body).map_err(|_| no_answer())?;
        if state.header.is_null() {
            return Err(CoreError::new(
                Code::Sync,
                "Your vault has not been stored for sign-in yet. Open it on a device that has it, and let it sync.",
            ));
        }
        let header = Header::from_value(&state.header)
            .filter(|h| h.check(&account))
            .ok_or_else(|| CoreError::format("The vault header is not this account's."))?;
        let kdf = serde_json::from_value(header.kdf_value())
            .map_err(|_| CoreError::format("The vault header is not readable."))?;
        crate::session::check_capacity(&kdf, 0)?;
        let mut vault = Vault::open_from_bytes(&header.to_file()).map_err(from_vault)?;
        if let Err(error) = vault.unlock(master).map_err(from_vault) {
            if error.code() == Code::UnlockFailed {
                self.failure = Some("wrong_master_password");
            }
            return Err(error);
        }

        let mut seeds = Zeroizing::new([0u8; 64]);
        getrandom::fill(seeds.as_mut_slice()).map_err(|_| CoreError::internal())?;
        let (sign_seed, enc_seed) = seeds_of(&seeds)?;
        let keys =
            DeviceKeys::from_seeds(sign_seed, enc_seed).map_err(|_| CoreError::internal())?;
        let device_id = keys.id().as_str().to_string();
        let entry = sign_in_browser(&state, &mut vault, &keys)
            .map_err(|_| CoreError::format("The device list does not accept this sign-in."))?;
        let root = vault.export_root_key().map_err(from_vault)?;
        let device_keys = seal_device_keys(root.expose(), &account, &device_id, &seeds)?;
        let pin = PinWire {
            root_device: state
                .roster
                .first()
                .map(|e| e.device.as_str().to_string())
                .ok_or_else(no_answer)?,
            roster_seq: entry.seq,
            roster_hash: hex_encode(&entry.hash()),
            generation: 0,
        };
        // Wraps come from the server only when their MAC holds (`recovery_wraps`).
        let mut core = Core::over(vault, device_id, None, 0);
        core.adopt_served_wraps(&state.recovery_wraps);
        let text = |v: serde_json::Result<String>| v.map_err(|_| CoreError::internal());
        self.joining = Some(Made {
            persisted: core.persisted_json()?,
            device_keys: text(serde_json::to_string(&device_keys))?,
            pin: text(serde_json::to_string(&pin))?,
            core,
        });
        Ok(WorkerRequest {
            url: format!("{origin}/v2/auth/enroll"),
            bearer: Some(session),
            body: Zeroizing::new(enroll_body(&entry).to_string()),
        })
    }

    pub fn enroll_answer(&mut self, status: u16) -> Result<()> {
        self.failure = None;
        if !(200..300).contains(&status) {
            self.failure = Some(failure_of(status, "sign_in_ended"));
        }
        if self.joining.is_none() || !(200..300).contains(&status) {
            self.joining = None;
            return Err(worker_refusal(status));
        }
        self.enrolled = true;
        Ok(())
    }

    /// The vault this browser joined, once, with the sealed address it syncs to.
    pub fn take_vault(&mut self) -> Result<Option<(Made, String)>> {
        if !self.enrolled {
            return Ok(None);
        }
        let (_, origin) = self.account()?;
        let origin = PinnedOrigin::parse(origin)?;
        let Some(made) = self.joining.take() else {
            return Ok(None);
        };
        let address = made.core.seal_sync_address(&origin)?;
        Ok(Some((made, address)))
    }

    pub fn proven(&self) -> bool {
        self.proven
    }

    /// After a step of the master password failed: `wrong_master_password`, `sign_in_ended`, `server_refused`,
    /// `server_unreachable` or `too_many_attempts`. Pass status 0 to the step when the request got no answer.
    pub fn failure(&self) -> Option<&'static str> {
        self.failure
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, VerifyingKey};
    use rightkit_password_vault::{worker_auth_transcript, KdfParams, Vault};
    use rightkit_vault_sync::worker_auth::{registration, ACTION_PROVE};
    use serde_json::json;

    const ACCOUNT: &str = "acct_1";
    const MASTER: &str = "correct horse battery staple";
    const ORIGIN: &str = "https://w.example.workers.dev";

    fn hex(text: &Value) -> Vec<u8> {
        text.as_str()
            .and_then(crate::crypt::hex_decode)
            .unwrap_or_default()
    }

    /// What the Worker does with what sign-up registered.
    fn accepts(registered: &Value, proof: &str, nonce: [u8; 16], expires_at: u64) -> bool {
        let proof: Value = serde_json::from_str(proof).unwrap_or_default();
        let key = registered.get("public_key").map(hex).unwrap_or_default();
        let signature = proof.get("signature").map(hex).unwrap_or_default();
        let (Ok(key), Ok(signature)) =
            (<[u8; 32]>::try_from(key), Signature::from_slice(&signature))
        else {
            return false;
        };
        let transcript = worker_auth_transcript(ACCOUNT, ORIGIN, ACTION_PROVE, &nonce, expires_at);
        VerifyingKey::from_bytes(&key)
            .is_ok_and(|k| k.verify_strict(&transcript, &signature).is_ok())
    }

    #[test]
    fn a_new_browser_proves_the_master_password_with_the_ticket_it_was_given() -> Result<()> {
        let vault =
            Vault::create_in_memory_for_account(ACCOUNT, MASTER, "Personal", KdfParams::minimum())
                .map_err(crate::error::from_vault)?;
        let registered = registration(&vault).map_err(|_| no_answer())?;
        let login = json!({"account_id": ACCOUNT, "sync_worker_url": ORIGIN,
            "access_ticket": "ticket-made-up", "ticket_expires_at": 9});
        let challenge = json!({"salt": registered.get("salt"), "kdf": registered.get("kdf"),
            "nonce": "a0".repeat(16), "expires_at": 1_800_000_060u64});

        for (password, expected) in [(MASTER, true), ("another password entirely", false)] {
            let mut s = SignIn::default();
            assert!(s.challenge_request().is_err(), "not before level 1");
            assert_eq!(
                s.account_answer(200, &login.to_string())?.as_deref(),
                Some(ORIGIN)
            );
            let first = s.challenge_request()?;
            assert_eq!(first.url, format!("{ORIGIN}/v2/auth/challenge"));
            assert_eq!(
                first.bearer.as_deref().map(String::as_str),
                Some("ticket-made-up")
            );
            let prove = s.challenge_answer(200, &challenge.to_string(), password)?;
            assert!(prove.bearer.is_none());
            assert!(!prove.body.contains(password));
            assert_eq!(
                accepts(&registered, &prove.body, [0xa0; 16], 1_800_000_060),
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn the_account_sites_session_leads_to_the_vaults_challenge() -> Result<()> {
        let mut s = SignIn::default();
        let out = s.session_answer(401, r#"{"error":{"code":"signed_out"}}"#);
        assert_eq!((out.state, out.email), (SessionState::SignedOut, None));
        assert!(s.challenge_request().is_err());
        let login = json!({"account_id": ACCOUNT, "sync_worker_url": ORIGIN, "email": "a@example.com",
            "access_ticket": "ticket-made-up", "ticket_expires_at": 9});
        let out = s.session_answer(200, &login.to_string());
        assert_eq!(out.state, SessionState::WithVault);
        assert_eq!(out.email.as_deref(), Some("a@example.com"));
        assert_eq!(out.sync_address.as_deref(), Some(ORIGIN));
        let first = s.challenge_request()?;
        assert_eq!(first.url, format!("{ORIGIN}/v2/auth/challenge"));
        Ok(())
    }

    #[test]
    fn each_way_the_master_password_step_fails_has_its_own_code() -> Result<()> {
        let vault =
            Vault::create_in_memory_for_account(ACCOUNT, MASTER, "Personal", KdfParams::minimum())
                .map_err(crate::error::from_vault)?;
        let registered = registration(&vault).map_err(|_| no_answer())?;
        let login = json!({"account_id": ACCOUNT, "sync_worker_url": ORIGIN,
            "access_ticket": "ticket-made-up", "ticket_expires_at": 9});
        let challenge = json!({"salt": registered.get("salt"), "kdf": registered.get("kdf"),
            "nonce": "a0".repeat(16), "expires_at": 1_800_000_060u64});
        let mut s = SignIn::default();
        s.account_answer(200, &login.to_string())?;
        for (status, code) in [
            (0, "server_unreachable"),
            (503, "server_unreachable"),
            (401, "sign_in_ended"),
            (403, "server_refused"),
            (429, "too_many_attempts"),
        ] {
            assert!(s.challenge_answer(status, "", MASTER).is_err());
            assert_eq!(s.failure(), Some(code), "{status}");
        }
        s.challenge_answer(200, &challenge.to_string(), "another password entirely")?;
        assert_eq!(s.failure(), None);
        assert!(s.prove_answer(401, "").is_err());
        assert_eq!(s.failure(), Some("wrong_master_password"));
        s.challenge_answer(200, &challenge.to_string(), MASTER)?;
        s.prove_answer(200, r#"{"session":"s","expires_at":9}"#)?;
        assert!(s.header_answer(401, "", MASTER).is_err());
        assert_eq!(s.failure(), Some("sign_in_ended"));
        Ok(())
    }

    #[test]
    fn either_session_answer_is_read_and_a_refusal_is_not() -> Result<()> {
        for (status, body, taken) in [
            (200, r#"{"session":"s","expires_at":9}"#, true),
            (200, r#"{"token":"t","expires_in":900}"#, false),
            (200, "{}", false),
            (401, "", false),
        ] {
            let mut s = SignIn {
                proof: Some(Value::Null),
                ..SignIn::default()
            };
            assert_eq!(s.prove_answer(status, body).is_ok(), taken, "{body}");
            assert_eq!(s.proven(), taken);
        }
        Ok(())
    }

    /// The contract's published vectors (`ward-v3.json`), through this browser's sign-in: same password, salt, cost,
    /// account and challenge give the signature lane L2 published.
    #[test]
    fn the_published_vectors_sign_the_same_through_sign_in() -> Result<()> {
        let vectors: Value = serde_json::from_str(include_str!(
            "../../rightkit-password-vault/tests/vectors/ward-v3.json"
        ))
        .map_err(|_| no_answer())?;
        let cases = vectors.get("cases").and_then(Value::as_array);
        let cases = cases.filter(|c| !c.is_empty()).ok_or_else(no_answer)?;
        for case in cases {
            let text = |pointer: &str| {
                case.pointer(pointer)
                    .and_then(Value::as_str)
                    .ok_or_else(no_answer)
            };
            let login = json!({"account_id": text("/account")?,
                "sync_worker_url": text("/worker_auth/worker_origin")?,
                "access_ticket": "t", "ticket_expires_at": 9});
            let challenge = json!({"salt": text("/salt_hex")?, "kdf": case.get("kdf"),
                "nonce": text("/worker_auth/nonce_hex")?,
                "expires_at": case.pointer("/worker_auth/expires_at")});
            let mut s = SignIn::default();
            s.account_answer(200, &login.to_string())?;
            let prove = s.challenge_answer(200, &challenge.to_string(), text("/password")?)?;
            let body: Value = serde_json::from_str(&prove.body).map_err(|_| no_answer())?;
            assert_eq!(
                body.get("signature").and_then(Value::as_str),
                Some(text("/worker_auth/signature_hex")?),
                "{}",
                text("/name")?
            );
        }
        Ok(())
    }
}
