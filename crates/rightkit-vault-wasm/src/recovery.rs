//! End-to-end R9 recovery state machine for the web vault (Contracts 1.2, 1.3, 1.4, P1.10).
//!
//! Supports both R9 recovery paths with zero I/O:
//! 1. **Forgotten level-1 login or lost authenticator:** same-tab Cloudflare OAuth PKCE (`cf_consent` ->
//!    `cf_returned` -> `cf_answer`) yields `recovery_session` (bound to `https://ward.orthiclabs.com`),
//!    then `bind_email_request` (`POST /login/bind`) rebinds the login and returns a fresh `SignedIn`.
//! 2. **Forgotten master password (Contracts 1.2 + 1.4):** `cf_answer` also carries `account_id`,
//!    `sync_worker_url`, Worker-bound `recovery_ticket`, and `access_ticket`, so recovery runs directly
//!    without requiring a level-1 rebind first. `begin_open` + `step_open` drives every Worker HTTP step
//!    from Rust (`GET /v2/auth/header` -> `POST /v2/auth/recover` -> `POST /v2/auth/rotate` ->
//!    `POST /v2/auth/challenge` -> `POST /v2/auth/prove` -> `POST /v2/auth/enroll`).
#![deny(unsafe_code)]

use data_encoding::BASE64URL_NOPAD;
use rightkit_cloudflare_setup::ConsentRequest;
use rightkit_password_vault::{PendingPassword, RecoveryMethod, RecoveryWrap, RootKey, Vault};
use rightkit_vault_sync::header::Header;
use rightkit_vault_sync::header_sync::{published, SignedHeader};
use rightkit_vault_sync::recovery::{canonicalize, generate_code};
use rightkit_vault_sync::worker_auth::{parse_session, Challenge, RecoveryChallenge, WorkerTarget};
use rightkit_vault_sync::{
    enroll_body, sign_in_browser, sign_in_device_keys, DeviceKeys, SignInState,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::account::{self, AccountRequest, SignedIn};
use crate::app::app;
use crate::crypt::{
    aead_open, aead_seal, hex_decode, hex_encode, random_array, seal_device_keys, seeds_of,
    NONCE_LEN,
};
use crate::error::{from_vault, pasted_code, Code, CoreError, Result};
use crate::keys::Made;
use crate::origin::PinnedOrigin;
use crate::roster::PinWire;
use crate::session::Core;
use crate::signin::WorkerRequest;

/// How the user proves possession of a held recovery secret (R9).
pub enum RecoveryUnlock {
    /// Printed `RPR1-` recovery code.
    Code(Zeroizing<String>),
    /// 32-byte WebAuthn PRF output (hex-encoded or raw bytes).
    PasskeyPrf(Zeroizing<Vec<u8>>),
}

impl RecoveryUnlock {
    /// The recovery passkey's PRF output as the browser gave it.
    pub fn passkey(output: Vec<u8>) -> Result<RecoveryUnlock> {
        let output = Zeroizing::new(output);
        if output.len() != 32 {
            return Err(CoreError::invalid("The passkey output is not 32 bytes."));
        }
        Ok(RecoveryUnlock::PasskeyPrf(output))
    }
}

#[derive(Serialize, Deserialize)]
struct CfRedirectRecord {
    state: String,
    code_verifier: String,
}

/// Sealed same-tab Cloudflare consent for `/recover/cf-prove`.
pub struct CfRedirect {
    pub url: String,
    pub tab_key: Zeroizing<String>,
    pub sealed: String,
}

/// Prepared password change awaiting `POST /v2/auth/rotate` acceptance (C2).
pub struct PendingPasswordRotate {
    pending: PendingPassword,
}

impl PendingPasswordRotate {
    /// Prepare a password change on an open `Core` and produce the signed `POST /v2/auth/rotate` request.
    pub fn prepare(
        core: &mut Core,
        current_password: &str,
        new_password: &str,
        origin: &PinnedOrigin,
        challenge_status: u16,
        challenge_body: &str,
        now: u64,
    ) -> Result<(Self, WorkerRequest)> {
        if challenge_status != 200 {
            return Err(worker_refusal(challenge_status));
        }
        let challenge = Challenge::parse(challenge_body.as_bytes())
            .map_err(|_| no_answer())?
            .with_app(app());
        let pending = core.prepare_password_change_inner(current_password, new_password)?;
        let target = WorkerTarget {
            account_id: core.account(),
            origin: origin.as_str(),
        };
        let body = challenge
            .rotate_body(&pending, target)
            .map_err(|_| CoreError::internal())?;
        // In the vault before the Worker is told, so a lost answer leaves a change that can still be finished.
        core.vault_mut()
            .record_password_change(&pending, now)
            .map_err(from_vault)?;
        Ok((
            PendingPasswordRotate { pending },
            WorkerRequest {
                url: format!("{}/v2/auth/rotate", origin.as_str()),
                bearer: None,
                body: Zeroizing::new(body.to_string()),
            },
        ))
    }

    /// Commit the prepared password change locally after `POST /v2/auth/rotate` succeeded.
    pub fn commit(self, core: &mut Core, rotate_status: u16) -> Result<()> {
        // Another answer ends nothing by itself: the pending change is settled by the salt the Worker names.
        if !(200..300).contains(&rotate_status) {
            return Err(worker_refusal(rotate_status));
        }
        core.commit_password_inner(self.pending)
    }
}

fn refused() -> CoreError {
    CoreError::new(Code::SignIn, "Recovery was not accepted.")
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

/// Next step produced by [`Recovery::begin_open`] / [`Recovery::step_open`].
pub enum RecoveryStep {
    Request(WorkerRequest),
    Done,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum OpenStage {
    #[default]
    Idle,
    HeaderChallenge,
    Recover,
    Rotate,
    EnrollChallenge,
    EnrollProve,
    Enroll,
    Done,
}

#[derive(Default)]
pub struct Recovery {
    signed_in: Option<SignedIn>,
    /// Contracts v1.4: account-service-only session token for `/login/bind`, never sent to a Worker.
    recovery_session: Option<Zeroizing<String>>,
    /// Contracts v1.4: Worker-scoped recovery ticket for `/v2/auth/{header,recover,rotate}`, never sent to `/login/bind`.
    recovery_ticket: Option<Zeroizing<String>>,
    open_stage: OpenStage,
    pending_unlock: Option<RecoveryUnlock>,
    pending_new_password: Option<Zeroizing<String>>,
    root_key: Option<RootKey>,
    state: Option<SignInState>,
    vault: Option<Vault>,
    pending: Option<PendingPassword>,
    new_password: Option<Zeroizing<String>>,
    new_recovery_code: Option<Zeroizing<String>>,
    proof_session: Option<Zeroizing<String>>,
    joining: Option<Made>,
    enrolled: bool,
}

impl Recovery {
    /// Start same-tab Cloudflare OAuth PKCE for `/recover/cf-prove`.
    pub fn cf_consent(cloudflare_client_id: &str, redirect_uri: &str) -> Result<CfRedirect> {
        let consent = ConsentRequest::new().map_err(|_| CoreError::internal())?;
        // Recovery only reads: it never asks for the set-up's write scopes.
        let url = consent
            .recovery_url(cloudflare_client_id, redirect_uri)
            .map_err(|_| CoreError::invalid("This build cannot connect to Cloudflare."))?;
        let record = CfRedirectRecord {
            state: consent.state,
            code_verifier: consent.code_verifier,
        };
        let plain = Zeroizing::new(serde_json::to_vec(&record).map_err(|_| CoreError::internal())?);
        let key = Zeroizing::new(random_array::<32>()?);
        let (nonce, body) = aead_seal(&key, app().cloudflare_recovery_aad.as_bytes(), &plain)?;
        let mut sealed = nonce.to_vec();
        sealed.extend_from_slice(&body);
        Ok(CfRedirect {
            url,
            tab_key: Zeroizing::new(BASE64URL_NOPAD.encode(key.as_slice())),
            sealed: BASE64URL_NOPAD.encode(&sealed),
        })
    }

    /// Consume the Cloudflare OAuth callback and build `POST /recover/cf-prove`.
    pub fn cf_returned(
        query: &str,
        tab_key: &str,
        sealed: &str,
        redirect_uri: &str,
    ) -> Result<AccountRequest> {
        let record = open_cf_redirect(tab_key, sealed).ok_or_else(|| {
            CoreError::invalid("This tab lost its place. Connect Cloudflare again.")
        })?;
        let consent = ConsentRequest {
            state: record.state,
            code_verifier: record.code_verifier,
        };
        let code = consent.code_from_return(query).map_err(|_| {
            CoreError::invalid("Cloudflare did not grant access. Connect again to retry.")
        })?;
        account::cf_prove(&code, &consent.code_verifier, redirect_uri)
    }

    /// Store the Contracts v1.4 answer from `POST /recover/cf-prove`: `recovery_session` for `/login/bind`,
    /// plus `account_id`, `sync_worker`, `recovery_ticket`, and `access_ticket` when a Worker is provisioned
    /// so password recovery runs directly without requiring a level-1 rebind first.
    pub fn cf_answer(&mut self, status: u16, body: &str) -> Result<()> {
        let proved = account::read_cf_prove(status, body)?;
        self.recovery_session = Some(proved.recovery_session);
        self.recovery_ticket = proved.recovery_ticket;
        if let Some(worker) = proved.sync_worker {
            let ticket = proved
                .access_ticket
                .unwrap_or_else(|| Zeroizing::new(String::new()));
            let existing_session = self
                .signed_in
                .as_ref()
                .filter(|s| s.account_id == proved.account_id)
                .map(|s| (s.level1_session.clone(), s.session_expires_at))
                .unwrap_or_else(|| (Zeroizing::new(String::new()), 0));
            self.signed_in = Some(SignedIn {
                account_id: proved.account_id,
                sync_worker: Some(worker),
                ticket,
                ticket_expires_at: proved.ticket_expires_at,
                level1_session: existing_session.0,
                session_expires_at: existing_session.1,
                email: None,
            });
        } else if self.signed_in.is_none() {
            self.signed_in = Some(SignedIn {
                account_id: proved.account_id,
                sync_worker: None,
                ticket: Zeroizing::new(String::new()),
                ticket_expires_at: 0,
                level1_session: Zeroizing::new(String::new()),
                session_expires_at: 0,
                email: None,
            });
        }
        Ok(())
    }

    /// Does the vault's server list a recovery passkey? Reads the answer to `header_challenge_request`, which can then
    /// be given to `header_challenge_answer` as usual. A hint for the screen: only opening the vault proves the wrap.
    pub fn passkey_listed(status: u16, body: &str) -> Result<bool> {
        if status != 200 {
            return Err(worker_refusal(status));
        }
        let challenge = RecoveryChallenge::parse(body.as_bytes()).map_err(|_| no_answer())?;
        Ok(challenge.recovery_wraps.iter().any(|raw| {
            serde_json::from_value::<RecoveryWrap>(raw.clone())
                .is_ok_and(|wrap| wrap.method() == RecoveryMethod::PasskeyPrf)
        }))
    }

    /// Record an existing level-1 sign-in answer (when the person already signed in before recovery).
    pub fn account_answer(&mut self, status: u16, body: &str) -> Result<Option<String>> {
        let signed = account::read_login(status, body)?;
        let addr = signed.sync_worker.as_ref().map(|o| o.as_str().to_string());
        self.signed_in = Some(signed);
        Ok(addr)
    }

    /// R9 path 1: replace a forgotten level-1 login or lost authenticator using `recovery_session`
    /// (Contracts v1.4; never sends `recovery_ticket` to `/login/bind`).
    pub fn bind_email_request(
        &self,
        email: &str,
        account_password: &str,
        totp_seed: Option<&str>,
    ) -> Result<AccountRequest> {
        let session = self
            .recovery_session
            .as_deref()
            .ok_or_else(|| CoreError::invalid("Prove your Cloudflare account first."))?;
        account::bind_email_with_recovery(session, email, account_password, totp_seed)
    }

    /// Give the vault to the person signed in at the account site, by the Cloudflare proof. Answered to
    /// `bind_session_answer`.
    pub fn bind_session_request(&self) -> Result<AccountRequest> {
        let session = self
            .recovery_session
            .as_deref()
            .ok_or_else(|| CoreError::invalid("Prove your Cloudflare account first."))?;
        account::bind_session_with_recovery(session)
    }

    pub fn bind_session_answer(&mut self, status: u16, body: &str) -> Result<Option<String>> {
        let signed = account::read_session_bind(status, body)?;
        let address = signed.sync_worker.as_ref().map(|o| o.as_str().to_string());
        self.signed_in = Some(signed);
        Ok(address)
    }

    /// Consume the answer to `POST /login/bind`.
    pub fn bind_answer(&mut self, status: u16, body: &str) -> Result<Option<String>> {
        self.account_answer(status, body)
    }

    /// The account the Cloudflare proof named.
    pub fn account_id(&self) -> Result<&str> {
        self.signed_in
            .as_ref()
            .map(|signed| signed.account_id.as_str())
            .ok_or_else(|| CoreError::invalid("Prove your Cloudflare account first."))
    }

    /// Deterministic 32-byte WebAuthn PRF evaluation salt (hex) for this proven account's recovery passkey.
    pub fn prf_salt_hex(&self) -> Result<String> {
        let signed = self
            .signed_in
            .as_ref()
            .ok_or_else(|| CoreError::invalid("Prove your Cloudflare account first."))?;
        Ok(recovery_prf_salt_hex(&signed.account_id))
    }

    /// Begin the Contracts 1.2 + 1.4 recovery open sequence driven entirely by Rust.
    /// The caller sends each returned [`WorkerRequest`] and hands `(status, body)` back to [`Self::step_open`]
    /// until [`RecoveryStep::Done`].
    pub fn begin_open(
        &mut self,
        unlock: RecoveryUnlock,
        new_password: Zeroizing<String>,
    ) -> Result<RecoveryStep> {
        let req = self.header_challenge_request()?;
        self.pending_unlock = Some(unlock);
        self.pending_new_password = Some(new_password);
        self.open_stage = OpenStage::HeaderChallenge;
        Ok(RecoveryStep::Request(req))
    }

    /// Advance the recovery open sequence by one HTTP answer.
    pub fn step_open(&mut self, status: u16, body: &str) -> Result<RecoveryStep> {
        match self.open_stage {
            OpenStage::HeaderChallenge => {
                let unlock = self
                    .pending_unlock
                    .take()
                    .ok_or_else(|| CoreError::invalid("Recovery has not been started."))?;
                let req = self.header_challenge_answer(status, body, unlock)?;
                self.open_stage = OpenStage::Recover;
                Ok(RecoveryStep::Request(req))
            }
            OpenStage::Recover => {
                let new_password = self
                    .pending_new_password
                    .take()
                    .ok_or_else(|| CoreError::invalid("Recovery has not been started."))?;
                let req = self.recover_answer(status, body, new_password)?;
                self.open_stage = OpenStage::Rotate;
                Ok(RecoveryStep::Request(req))
            }
            OpenStage::Rotate => {
                let req = self.rotate_answer(status)?;
                self.open_stage = OpenStage::EnrollChallenge;
                Ok(RecoveryStep::Request(req))
            }
            OpenStage::EnrollChallenge => {
                let req = self.enroll_challenge_answer(status, body)?;
                self.open_stage = OpenStage::EnrollProve;
                Ok(RecoveryStep::Request(req))
            }
            OpenStage::EnrollProve => {
                let req = self.enroll_prove_answer(status, body)?;
                self.open_stage = OpenStage::Enroll;
                Ok(RecoveryStep::Request(req))
            }
            OpenStage::Enroll => {
                self.enroll_answer(status)?;
                self.open_stage = OpenStage::Done;
                Ok(RecoveryStep::Done)
            }
            OpenStage::Idle | OpenStage::Done => {
                Err(CoreError::invalid("There is no recovery step in flight."))
            }
        }
    }

    fn account_and_origin(&self) -> Result<(&SignedIn, &str)> {
        let signed = self
            .signed_in
            .as_ref()
            .ok_or_else(|| CoreError::invalid("Sign in to your account first."))?;
        let origin = signed
            .sync_worker
            .as_ref()
            .ok_or_else(|| CoreError::invalid("This account has no vault set up yet."))?;
        Ok((signed, origin.as_str()))
    }

    /// Step 1 of Contracts 1.2 password recovery: `GET /v2/auth/header` behind `recovery_ticket`.
    pub fn header_challenge_request(&self) -> Result<WorkerRequest> {
        let (_, origin) = self.account_and_origin()?;
        let ticket = self
            .recovery_ticket
            .clone()
            .ok_or_else(|| CoreError::invalid("Prove your Cloudflare account first."))?;
        Ok(WorkerRequest {
            url: format!("{origin}/v2/auth/header"),
            bearer: Some(ticket),
            body: Zeroizing::new(String::new()),
        })
    }

    /// Step 2 of Contracts 1.2: open the recovery wrap with the code or PRF output, derive `sign_in_device_keys`,
    /// and produce `POST /v2/auth/recover`.
    pub fn header_challenge_answer(
        &mut self,
        status: u16,
        body: &str,
        unlock: RecoveryUnlock,
    ) -> Result<WorkerRequest> {
        if status != 200 {
            return Err(worker_refusal(status));
        }
        let ticket = self
            .recovery_ticket
            .clone()
            .ok_or_else(|| CoreError::invalid("Prove your Cloudflare account first."))?;
        let (signed, origin) = self.account_and_origin()?;
        let origin = origin.to_string();
        let account_id = signed.account_id.clone();

        let challenge = RecoveryChallenge::parse(body.as_bytes())
            .map_err(|_| no_answer())?
            .with_app(app());
        let (wanted_method, secret_bytes): (RecoveryMethod, Zeroizing<Vec<u8>>) = match unlock {
            RecoveryUnlock::Code(code) => {
                let canon = pasted_code(&code)?;
                (
                    RecoveryMethod::Code,
                    Zeroizing::new(canon.as_bytes().to_vec()),
                )
            }
            RecoveryUnlock::PasskeyPrf(bytes) => (RecoveryMethod::PasskeyPrf, bytes),
        };
        let mut saw_method = false;
        let mut opened = None;
        for raw in &challenge.recovery_wraps {
            let Ok(wrap) = serde_json::from_value::<RecoveryWrap>(raw.clone()) else {
                continue;
            };
            if wrap.method() != wanted_method {
                continue;
            }
            saw_method = true;
            if let Ok(root) = wrap.open(&account_id, &secret_bytes) {
                opened = Some(root);
                break;
            }
        }
        let root_key = match opened {
            Some(root) => root,
            None if saw_method => {
                return Err(CoreError::new(
                    Code::RecoveryInvalid,
                    "That recovery secret does not open this vault.",
                ))
            }
            None => {
                return Err(CoreError::new(
                    Code::RecoveryInvalid,
                    "No recovery wrap of that kind is set up on this vault.",
                ))
            }
        };
        let signer = sign_in_device_keys(root_key.expose(), &account_id)
            .map_err(|_| CoreError::internal())?;
        let target = WorkerTarget {
            account_id: &account_id,
            origin: &origin,
        };
        let recover_body = challenge.recover_body(&signer, target);
        self.root_key = Some(root_key);
        Ok(WorkerRequest {
            url: format!("{origin}/v2/auth/recover"),
            bearer: Some(ticket),
            body: Zeroizing::new(recover_body.to_string()),
        })
    }

    /// Step 3 of Contracts 1.2: parse the recovered `SignInState` and second nonce, prepare the password reset,
    /// and produce the signed `POST /v2/auth/rotate` request.
    pub fn recover_answer(
        &mut self,
        status: u16,
        body: &str,
        new_password: Zeroizing<String>,
    ) -> Result<WorkerRequest> {
        if status != 200 {
            return Err(worker_refusal(status));
        }
        let ticket = self
            .recovery_ticket
            .as_deref()
            .ok_or_else(|| CoreError::invalid("Prove your Cloudflare account first."))?
            .to_string();
        let root_key = self
            .root_key
            .as_ref()
            .ok_or_else(|| CoreError::invalid("Open the recovery wrap first."))?;
        let (signed, origin) = self.account_and_origin()?;
        let origin = origin.to_string();
        let account_id = signed.account_id.clone();

        let rotate_challenge = RecoveryChallenge::parse(body.as_bytes())
            .map_err(|_| no_answer())?
            .with_app(app());
        let state: SignInState = serde_json::from_str(body).map_err(|_| no_answer())?;
        let header = Header::from_value(&state.header)
            .filter(|h| h.check(&account_id))
            .ok_or_else(|| CoreError::format("The vault header is not this account's."))?;
        let kdf = serde_json::from_value(header.kdf_value())
            .map_err(|_| CoreError::format("The vault header is not readable."))?;
        crate::session::check_capacity(&kdf, 0)?;

        let mut vault = Vault::open_from_bytes(&header.to_file()).map_err(from_vault)?;
        vault
            .unlock_with_root_key(RootKey::from_bytes(root_key.expose()))
            .map_err(from_vault)?;
        // The record the server holds counts as seen, so the reset header is published over it: a browser that never
        // saw one would otherwise take it for an older header of its own and leave the old password wrap served.
        if let Ok(record) = serde_json::from_value::<SignedHeader>(state.record.clone()) {
            published(&mut vault, &record).map_err(|_| CoreError::internal())?;
        }
        let pending = vault
            .prepare_password_reset(&new_password)
            .map_err(from_vault)?;
        let signer = sign_in_device_keys(root_key.expose(), &account_id)
            .map_err(|_| CoreError::internal())?;
        let target = WorkerTarget {
            account_id: &account_id,
            origin: &origin,
        };
        let rotate_body = rotate_challenge
            .rotate_body(&ticket, &signer, &pending, target)
            .map_err(|_| CoreError::internal())?;

        self.state = Some(state);
        self.vault = Some(vault);
        self.pending = Some(pending);
        self.new_password = Some(new_password);
        Ok(WorkerRequest {
            url: format!("{origin}/v2/auth/rotate"),
            bearer: None,
            body: Zeroizing::new(rotate_body.to_string()),
        })
    }

    /// Step 4: after `POST /v2/auth/rotate` succeeds, commit the new password locally, rotate the recovery code
    /// (R9), and request a challenge (`POST /v2/auth/challenge`) using the account's `access_ticket` so this browser
    /// can prove the new password and enrol itself.
    pub fn rotate_answer(&mut self, status: u16) -> Result<WorkerRequest> {
        if !(200..300).contains(&status) {
            return Err(worker_refusal(status));
        }
        let pending = self
            .pending
            .take()
            .ok_or_else(|| CoreError::invalid("There is no password reset under way."))?;
        let vault = self
            .vault
            .as_mut()
            .ok_or_else(|| CoreError::invalid("There is no vault under way."))?;
        vault.commit_password(pending).map_err(from_vault)?;
        let fresh_code = generate_code().map_err(|_| CoreError::internal())?;
        self.new_recovery_code = Some(fresh_code);
        let (signed, origin) = self.account_and_origin()?;
        Ok(WorkerRequest {
            url: format!("{origin}/v2/auth/challenge"),
            bearer: Some(signed.ticket.clone()),
            body: Zeroizing::new("{}".to_string()),
        })
    }

    /// Step 5: answer `POST /v2/auth/challenge` with the newly committed password -> `POST /v2/auth/prove`.
    pub fn enroll_challenge_answer(&mut self, status: u16, body: &str) -> Result<WorkerRequest> {
        if status != 200 {
            return Err(worker_refusal(status));
        }
        let new_password = self
            .new_password
            .as_deref()
            .ok_or_else(|| CoreError::invalid("There is no password reset under way."))?;
        let challenge = Challenge::parse(body.as_bytes())
            .map_err(|_| no_answer())?
            .with_app(app());
        crate::session::check_capacity(&challenge.kdf, 0)?;
        let (signed, origin) = self.account_and_origin()?;
        let keys = challenge
            .derive_keys(new_password, &signed.account_id)
            .map_err(|_| no_answer())?;
        let target = WorkerTarget {
            account_id: &signed.account_id,
            origin,
        };
        let proof = challenge.prove_body(&keys, target);
        Ok(WorkerRequest {
            url: format!("{origin}/v2/auth/prove"),
            bearer: None,
            body: Zeroizing::new(proof.to_string()),
        })
    }

    /// Step 6: consume `POST /v2/auth/prove` session, enrol this browser via `sign_in_browser`, and build
    /// `POST /v2/auth/enroll`.
    pub fn enroll_prove_answer(&mut self, status: u16, body: &str) -> Result<WorkerRequest> {
        if status != 200 {
            return Err(worker_refusal(status));
        }
        let session = parse_session(body.as_bytes()).map_err(|_| no_answer())?;
        let proof_session = Zeroizing::new(session.session);
        let (signed, origin) = self.account_and_origin()?;
        let origin = origin.to_string();
        let account = signed.account_id.clone();
        let state = self
            .state
            .as_ref()
            .ok_or_else(|| CoreError::invalid("There is no recovered vault state."))?;
        let mut vault = self
            .vault
            .take()
            .ok_or_else(|| CoreError::invalid("There is no recovered vault."))?;
        let fresh_code = self
            .new_recovery_code
            .as_deref()
            .ok_or_else(CoreError::internal)?;
        let fresh_canon = canonicalize(fresh_code).map_err(|_| CoreError::internal())?;
        let fresh_wrap = vault
            .recovery_wrap(RecoveryMethod::Code, fresh_canon.as_bytes())
            .map_err(from_vault)?;
        let wrap_json = serde_json::to_string(&fresh_wrap).map_err(|_| CoreError::internal())?;

        let mut seeds = Zeroizing::new([0u8; 64]);
        getrandom::fill(seeds.as_mut_slice()).map_err(|_| CoreError::internal())?;
        let (sign_seed, enc_seed) = seeds_of(&seeds)?;
        let keys =
            DeviceKeys::from_seeds(sign_seed, enc_seed).map_err(|_| CoreError::internal())?;
        let device_id = keys.id().as_str().to_string();
        let entry = sign_in_browser(state, &mut vault, &keys)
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
        let mut core = Core::over(vault, device_id, Some(wrap_json), 0);
        core.supersede_served_codes(&state.recovery_wraps);
        core.adopt_served_wraps(&state.recovery_wraps);
        // Stored with the vault, before any pass publishes its wrap over the old code's.
        core.keep_unshown_recovery_code(fresh_code)?;
        let text = |v: serde_json::Result<String>| v.map_err(|_| CoreError::internal());
        self.joining = Some(Made {
            persisted: core.persisted_json()?,
            device_keys: text(serde_json::to_string(&device_keys))?,
            pin: text(serde_json::to_string(&pin))?,
            core,
        });
        self.proof_session = Some(proof_session.clone());
        Ok(WorkerRequest {
            url: format!("{origin}/v2/auth/enroll"),
            bearer: Some(proof_session),
            body: Zeroizing::new(enroll_body(&entry).to_string()),
        })
    }

    /// Step 7: consume `POST /v2/auth/enroll`.
    pub fn enroll_answer(&mut self, status: u16) -> Result<()> {
        if self.joining.is_none() || !(200..300).contains(&status) {
            self.joining = None;
            return Err(worker_refusal(status));
        }
        self.enrolled = true;
        Ok(())
    }

    /// Take the recovered vault, its sealed sync address, and the freshly rotated `RPR1-` recovery code (once).
    pub fn take_vault(&mut self) -> Result<Option<(Made, String, Zeroizing<String>)>> {
        if !self.enrolled {
            return Ok(None);
        }
        let (_, origin) = self.account_and_origin()?;
        let origin = PinnedOrigin::parse(origin)?;
        let Some(made) = self.joining.take() else {
            return Ok(None);
        };
        let code = self
            .new_recovery_code
            .take()
            .ok_or_else(CoreError::internal)?;
        let address = made.core.seal_sync_address(&origin)?;
        Ok(Some((made, address, code)))
    }
}

/// Deterministic 32-byte WebAuthn PRF evaluation salt for an account's recovery passkey (hex).
pub fn recovery_prf_salt_hex(account_id: &str) -> String {
    let mut h = Sha256::new();
    h.update(app().passkey_prf_salt_domain.as_bytes());
    let len = u32::try_from(account_id.len()).unwrap_or(u32::MAX);
    h.update(len.to_be_bytes());
    h.update(account_id.as_bytes());
    let digest: [u8; 32] = h.finalize().into();
    hex_encode(&digest)
}
/// Parse hex-encoded WebAuthn PRF output into [`RecoveryUnlock::PasskeyPrf`].
pub fn prf_unlock_from_hex(hex_text: &str) -> Result<RecoveryUnlock> {
    let bytes = hex_decode(hex_text.trim())
        .filter(|b| b.len() >= 16)
        .ok_or_else(|| CoreError::invalid("The passkey output is not valid hex."))?;
    Ok(RecoveryUnlock::PasskeyPrf(Zeroizing::new(bytes)))
}

fn open_cf_redirect(tab_key: &str, sealed: &str) -> Option<CfRedirectRecord> {
    let key = Zeroizing::new(BASE64URL_NOPAD.decode(tab_key.as_bytes()).ok()?);
    let key: &[u8; 32] = key.as_slice().try_into().ok()?;
    let sealed = BASE64URL_NOPAD.decode(sealed.as_bytes()).ok()?;
    if sealed.len() <= NONCE_LEN {
        return None;
    }
    let (nonce, body) = sealed.split_at(NONCE_LEN);
    let nonce: &[u8; NONCE_LEN] = nonce.try_into().ok()?;
    let plain = aead_open(key, app().cloudflare_recovery_aad.as_bytes(), nonce, body)?;
    serde_json::from_slice(&plain).ok()
}

#[cfg(test)]
mod passkey_listed_tests {
    use super::*;

    #[test]
    fn an_answer_that_is_not_one_is_refused() {
        assert_eq!(
            Recovery::passkey_listed(401, "").map_err(|e| e.code()),
            Err(Code::SignIn)
        );
        assert_eq!(
            Recovery::passkey_listed(200, "{}").map_err(|e| e.code()),
            Err(Code::Sync)
        );
    }
}
