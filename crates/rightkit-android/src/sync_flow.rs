//! Android account sign-in, Contracts 1.2 recovery, and sync (ISS-12, R2, R9, P4.5).
//!
//! Delegates 100% of protocol, cryptography, Contracts 1.2 recovery, R9 code rotation, and Mirror sync to
//! `rightkit_vault_provider::{signin, phone}` so iOS and Android share one verified Rust implementation.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rightkit_vault_provider::net::{Http, Https};
use rightkit_vault_provider::pairing::{JoinScreen, PhoneJoin, Reached};
use rightkit_vault_provider::{cloudflare, phone, signin, Failure};
use rightkit_vault_sync::wire::base64_encode;
use rightkit_vault_sync::SyncServer;
use serde::Deserialize;
use serde_json::{json, Value};
use zeroize::Zeroizing;

const MAX_JSON: usize = 8192;

/// Sync state file path stored beside the vault file.
pub fn state_path(vault_path: &Path) -> PathBuf {
    let mut name = vault_path.as_os_str().to_os_string();
    name.push(".sync");
    name.into()
}

#[derive(Deserialize)]
struct SignInRequest {
    email: String,
    #[serde(default)]
    totp: Option<String>,
}

/// The steps behind `nativeAccountRecover`.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum RecoveryRequest {
    /// Starts the Cloudflare sign-in: `{url, pending}`.
    CfBegin {
        client_id: String,
        redirect_uri: String,
    },
    /// The address the browser came back to, and `pending`: `{proof}`.
    CfFinish {
        callback_url: String,
        pending: String,
    },
    /// A forgotten master password: the proof and the recovery code, no Ward login (Contracts v1.4).
    Recover { proof: String },
    /// A forgotten Ward login: the proof and the new one. Its password is the `account_password` argument.
    RecoverBindEmail { proof: String, email: String },
}

#[derive(Deserialize)]
struct SyncRequest {
    account_id: String,
    worker_origin: String,
    #[serde(default)]
    manual: bool,
    now_ms: u64,
    #[serde(default)]
    recovery: Option<phone::Recovery>,
}

fn parsed<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Failure> {
    if text.len() > MAX_JSON {
        return Err(Failure::malformed("sync request"));
    }
    serde_json::from_str(text).map_err(|_| Failure::malformed("sync request"))
}

fn enrolled_json(enrolled: &signin::Enrolled) -> Value {
    let (sign, enc) = enrolled.device_seeds.split_at(32);
    let mut out = json!({
        "account_id": enrolled.account_id,
        "worker_origin": enrolled.worker_origin,
        "root_key_b64": base64_encode(&enrolled.root_key),
        "sign_seed_b64": base64_encode(sign),
        "enc_seed_b64": base64_encode(enc),
    });
    if let (Some(code), Some(map)) = (&enrolled.new_recovery_code, out.as_object_mut()) {
        map.insert("new_recovery_code".to_string(), json!(code.as_str()));
    }
    out
}

/// Pairing with another device's invitation, behind `nativeAccountSignIn` when the request names an `op`.
#[derive(Deserialize)]
#[serde(tag = "op")]
enum PairingRequest {
    /// Signs in at level 1 (the account password is the argument) and sends this device's request.
    #[serde(rename = "join_begin")]
    Begin {
        email: String,
        #[serde(default)]
        totp: Option<String>,
        invitation: String,
    },
    /// As far as the pairing goes now. `code` is what the person read off the other device.
    #[serde(rename = "join_step")]
    Step {
        #[serde(default)]
        code: Option<String>,
    },
    #[serde(rename = "join_close")]
    Close,
}

fn drawn(screen: JoinScreen) -> Value {
    match screen {
        JoinScreen::WaitingOffer => json!({ "screen": "waiting_offer" }),
        JoinScreen::ConfirmCode { code, approver } => {
            json!({ "screen": "confirm_code", "code": code, "approver": approver })
        }
        JoinScreen::WaitingBundle => json!({ "screen": "waiting_bundle" }),
        JoinScreen::Done(enrolled) => {
            let mut done = enrolled_json(&enrolled);
            if let Some(map) = done.as_object_mut() {
                map.insert("screen".to_string(), json!("done"));
            }
            done
        }
    }
}

/// The one pairing in progress. It lives as long as the process: a phone that loses it starts again.
struct Joining {
    /// Moves on every begin, close and wipe: a call that started under an older one keeps and installs nothing.
    generation: u64,
    join: Option<PhoneJoin>,
    /// While a step has the pairing out: the screen that stays drawn.
    stepping: Option<Value>,
}

impl Joining {
    fn end(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.join = None;
        self.stepping = None;
        self.generation
    }
}

/// Never held over a request.
static JOINING: Mutex<Joining> = Mutex::new(Joining {
    generation: 0,
    join: None,
    stepping: None,
});

fn joining() -> MutexGuard<'static, Joining> {
    JOINING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn closed() -> Value {
    json!({ "screen": "closed" })
}

/// The same reply as the C path: `open_screen` says the pairing goes on.
fn refusal(failure: &Failure, open: Option<&Value>) -> Value {
    let mut refused = json!({
        "screen": "refused", "code": failure.code, "message": failure.detail,
    });
    if let (Some(open), Some(map)) = (open, refused.as_object_mut()) {
        for (from, to) in [("screen", "open_screen"), ("code", "pairing_code")] {
            if let Some(field) = open.get(from) {
                map.insert(to.to_string(), field.clone());
            }
        }
    }
    refused
}

/// Clears the mark of a running step that never came back, so that the next one is not refused for ever.
struct SteppingOut(Option<u64>);

impl Drop for SteppingOut {
    fn drop(&mut self) {
        if let Some(generation) = self.0 {
            let mut state = joining();
            if state.generation == generation {
                state.stepping = None;
            }
        }
    }
}

/// One step at a time; a second one is refused as `busy` while the pairing stays open.
fn step_pairing(http: &dyn Http, code: Option<&str>) -> Result<Value, Failure> {
    let (generation, mut join) = {
        let mut state = joining();
        if let Some(open) = &state.stepping {
            let busy = Failure::new("busy", "a pairing step is already running");
            return Ok(refusal(&busy, Some(open)));
        }
        let join = state
            .join
            .take()
            .ok_or_else(|| Failure::new("not_found", "no pairing is open"))?;
        state.stepping = Some(join.still_open().map_or(Value::Null, drawn));
        (state.generation, join)
    };
    let mut out = SteppingOut(Some(generation));
    let reached = join.reach(http, code);
    out.0 = None;
    // Held from the check through the install, so that a close or wipe is wholly before or after it.
    let mut state = joining();
    if state.generation != generation {
        return Ok(closed());
    }
    state.stepping = None;
    let stepped = reached.and_then(|reached| match reached {
        Reached::Screen(screen) => Ok(screen),
        Reached::Bundle(bundle) => join.complete(&bundle),
    });
    Ok(match stepped {
        Ok(screen) => {
            if !matches!(screen, JoinScreen::Done(_)) {
                state.join = Some(join);
            }
            drawn(screen)
        }
        Err(failure) => {
            let open = join.still_open().map(drawn);
            if open.is_some() {
                state.join = Some(join);
            }
            refusal(&failure, open.as_ref())
        }
    })
}

/// Answers `{screen}`: `waiting_offer`, `confirm_code` (with `code` and `approver`), `waiting_bundle`, `closed`, or
/// `done` with what [`sign_in`] answers. A refused step is `refused` with `code`, and, while the pairing is still
/// open, `open_screen` (with `pairing_code` on `confirm_code`). A call the pairing was ended under answers `closed`.
fn pair(
    http: &dyn Http,
    vault_path: &Path,
    request: PairingRequest,
    account_password: &str,
) -> Result<Value, Failure> {
    match request {
        PairingRequest::Begin {
            email,
            totp,
            invitation,
        } => {
            let generation = joining().end();
            let login = signin::Login {
                email: &email,
                account_password,
                totp: totp.as_deref().filter(|s| !s.is_empty()),
            };
            let state = state_path(vault_path);
            let begun = PhoneJoin::begin(http, &login, &invitation, vault_path, &state);
            let mut current = joining();
            if current.generation != generation {
                return Ok(closed());
            }
            current.join = Some(begun?);
            Ok(json!({ "screen": "waiting_offer" }))
        }
        PairingRequest::Step { code } => step_pairing(http, code.as_deref()),
        PairingRequest::Close => {
            joining().end();
            Ok(closed())
        }
    }
}

/// Level 1 + Level 2 sign-in to an existing synced account on Android (R2, P4.5), or one step of a pairing
/// ([`PairingRequest`]), which reads no master password.
pub fn sign_in(
    vault_path: &Path,
    request_json: &str,
    account_password: &str,
    master_password: &str,
) -> Result<Value, Failure> {
    sign_in_with(
        &Https,
        vault_path,
        request_json,
        account_password,
        master_password,
    )
}

pub fn sign_in_with(
    http: &dyn Http,
    vault_path: &Path,
    request_json: &str,
    account_password: &str,
    master_password: &str,
) -> Result<Value, Failure> {
    let request: Value = parsed(request_json)?;
    if request.get("op").is_some() {
        let request =
            serde_json::from_value(request).map_err(|_| Failure::malformed("pairing request"))?;
        return pair(http, vault_path, request, account_password);
    }
    let req: SignInRequest =
        serde_json::from_value(request).map_err(|_| Failure::malformed("sync request"))?;
    let account = signin::log_in(
        http,
        &signin::Login {
            email: &req.email,
            account_password,
            totp: req.totp.as_deref().filter(|s| !s.is_empty()),
        },
        Some(master_password),
    )?;
    let state = state_path(vault_path);
    let files = signin::Files {
        vault: vault_path,
        state: &state,
    };
    let enrolled = signin::sign_in(http, &account, master_password, &files)?;
    Ok(enrolled_json(&enrolled))
}

/// Recovery on Android (Contracts 1.2 + R9): one step of [`RecoveryRequest`]. `account_password` is read by
/// `recover_bind_email` only, `recovery_code` and `new_password` by `recover` only.
pub fn recover(
    vault_path: &Path,
    request_json: &str,
    account_password: &str,
    recovery_code: &str,
    new_password: &str,
) -> Result<Value, Failure> {
    recover_with(
        &Https,
        vault_path,
        request_json,
        account_password,
        recovery_code,
        new_password,
    )
}

fn proved(http: &dyn Http, proof: &str) -> Result<signin::CloudflareProof, Failure> {
    let proof = cloudflare::open_proof(proof)?;
    signin::cloudflare_proof(
        http,
        &proof.oauth_code,
        &proof.code_verifier,
        &proof.redirect_uri,
    )
}

pub fn recover_with(
    http: &dyn Http,
    vault_path: &Path,
    request_json: &str,
    account_password: &str,
    recovery_code: &str,
    new_password: &str,
) -> Result<Value, Failure> {
    match parsed(request_json)? {
        RecoveryRequest::CfBegin {
            client_id,
            redirect_uri,
        } => {
            let begun = cloudflare::begin(&client_id, &redirect_uri)?;
            Ok(json!({ "url": begun.url, "pending": begun.pending.as_str() }))
        }
        RecoveryRequest::CfFinish {
            callback_url,
            pending,
        } => {
            let proof = cloudflare::finish(&callback_url, &pending)?;
            Ok(json!({ "proof": proof.as_str() }))
        }
        RecoveryRequest::RecoverBindEmail { proof, email } => {
            let cf = proved(http, &proof)?;
            let bound = signin::bind_email_with_recovery(
                http,
                &cf.recovery_session,
                &email,
                account_password,
                None,
            )?;
            Ok(json!({ "account_id": bound.account_id }))
        }
        RecoveryRequest::Recover { proof } => {
            let cf = proved(http, &proof)?;
            let no_vault = || Failure::new("not_found", "this account has no vault yet");
            let ticket = cf.recovery_ticket.ok_or_else(no_vault)?;
            let account = signin::Account {
                account_id: cf.account_id,
                worker_origin: cf.worker_origin,
                ticket: cf.access_ticket.ok_or_else(no_vault)?,
            };
            let state = state_path(vault_path);
            let files = signin::Files {
                vault: vault_path,
                state: &state,
            };
            let enrolled =
                signin::recover(http, &account, &ticket, recovery_code, new_password, &files)?;
            Ok(enrolled_json(&enrolled))
        }
    }
}

/// Run one Mirror sync pass on Android against the user's sync Worker.
pub fn sync_pass(
    vault_path: &Path,
    root_key: &[u8],
    device_seeds: &[u8],
    request_json: &str,
) -> Result<Value, Failure> {
    let req: SyncRequest = parsed(request_json)?;
    let seeds = Zeroizing::new(
        <[u8; 64]>::try_from(device_seeds).map_err(|_| Failure::malformed("device seeds"))?,
    );
    let server = phone::server_for(&req.worker_origin, &req.account_id, &seeds)?;
    sync_pass_with(&server, vault_path, root_key, &seeds, &req)
}

fn sync_pass_with(
    server: &dyn SyncServer,
    vault_path: &Path,
    root_key: &[u8],
    seeds: &[u8; 64],
    req: &SyncRequest,
) -> Result<Value, Failure> {
    let state = state_path(vault_path);
    phone::sync(
        vault_path,
        &state,
        &phone::Pass {
            account: &req.account_id,
            manual: req.manual,
            now_ms: req.now_ms,
            recovery: req.recovery.as_ref().map(|r| phone::Recovery {
                old_code: r.old_code.clone(),
                new_code: r.new_code.clone(),
            }),
        },
        root_key,
        seeds,
        server,
    )
}

/// Remove the vault and sync state files on sign-out, and end an open pairing with its secrets. A step still out
/// drops them when it returns.
pub fn wipe(vault_path: &Path) -> Result<Value, Failure> {
    let mut pairing = joining();
    pairing.end();
    phone::wipe(vault_path, &state_path(vault_path))?;
    Ok(json!({ "wiped": true }))
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, PoisonError};

    use super::*;

    /// The account service, recording what reached it.
    #[derive(Default)]
    struct Service(Mutex<Vec<(String, String)>>);

    impl Http for Service {
        fn send(
            &self,
            _: &str,
            url: &str,
            _: Option<&str>,
            body: Option<&Value>,
        ) -> Result<(u16, Value), Failure> {
            let body = body.map(Value::to_string).unwrap_or_default();
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((url.to_string(), body));
            Ok((
                200,
                if url.ends_with("/recover/cf-prove") {
                    json!({
                        "account_id": "acct_made_up",
                        "recovery_session": "made-up-recovery-session",
                        "session_expires_at": 1,
                    })
                } else {
                    json!({
                        "account_id": "acct_made_up",
                        "access_ticket": "made-up-ticket",
                        "ticket_expires_at": 1,
                        "level1_session": "made-up-session",
                        "session_expires_at": 1,
                    })
                },
            ))
        }
    }

    fn step(service: &Service, request: Value, password: &str) -> Result<Value, &'static str> {
        let vault = std::env::temp_dir().join("rk-android-recovery-unused.rkpv");
        recover_with(service, &vault, &request.to_string(), password, "", "").map_err(|f| f.code)
    }

    #[test]
    fn a_forgotten_ward_login_is_replaced_with_the_proof_alone(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let service = Service::default();
        let begun = step(
            &service,
            json!({"op": "cf_begin", "client_id": "made-up-client", "redirect_uri": "ward://cloudflare"}),
            "",
        )?;
        let state = begun["url"]
            .as_str()
            .and_then(|url| url.split('&').find_map(|p| p.strip_prefix("state=")))
            .ok_or("state")?;
        let proved = step(
            &service,
            json!({
                "op": "cf_finish",
                "pending": begun["pending"],
                "callback_url": format!("ward://cloudflare?code=made-up-code&state={state}"),
            }),
            "",
        )?;
        let password = ["a", "made", "up", "account", "password"].join(" ");
        let bound = step(
            &service,
            json!({"op": "recover_bind_email", "proof": proved["proof"], "email": "pat@example.com"}),
            &password,
        )?;
        assert_eq!(bound["account_id"], "acct_made_up");
        let sent = service.0.lock().unwrap_or_else(PoisonError::into_inner);
        let urls: Vec<&str> = sent.iter().map(|(url, _)| url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://ward.orthiclabs.com/api/account/v1/recover/cf-prove",
                "https://ward.orthiclabs.com/api/account/v1/login/bind",
            ]
        );
        let (_, bind) = sent.last().ok_or("no bind")?;
        assert!(bind.contains("made-up-recovery-session") && !bind.contains(&password));
        Ok(())
    }

    #[test]
    fn state_path_sits_beside_vault_and_wipe_is_idempotent(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("rk-android-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let vault = dir.join("vault.rkpv");
        let state = state_path(&vault);
        assert_eq!(state, dir.join("vault.rkpv.sync"));
        std::fs::write(&vault, b"x")?;
        std::fs::write(&state, b"y")?;
        let out = wipe(&vault).map_err(|f| f.code)?;
        assert_eq!(out.get("wiped"), Some(&json!(true)));
        assert!(!vault.exists() && !state.exists());
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn sync_pass_rejects_short_device_seeds() {
        let dir = std::env::temp_dir().join("rk-android-bad-seeds.rkpv");
        let err = sync_pass(
            &dir,
            &[1u8; 32],
            &[2u8; 16],
            r#"{"account_id":"a","worker_origin":"https://w.example.test","now_ms":1}"#,
        );
        assert_eq!(err.err().map(|f| f.code), Some("malformed"));
    }
}
