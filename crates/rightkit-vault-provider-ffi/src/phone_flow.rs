//! The order of the steps a phone takes to get into an account, and the C ABI over it: sign-up, the master password,
//! the forgotten password, and pairing with another device. A host passes what the person typed, keeps the keys that
//! come back in its key store and draws the screen named. The files are written here.

use std::ffi::c_char;
use std::path::Path;

use rightkit_vault_provider::net::{Http, Https};
use rightkit_vault_provider::pairing::{JoinScreen, PhoneJoin};
use rightkit_vault_provider::{cloudflare, lock, phone, signin, Failure};
use rightkit_vault_sync::wire::base64_encode;
use serde::Deserialize;
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::{clear, json_bytes, publish, run, text, RkvpBuffer};

/// Who is signing in at level 1.
#[derive(Deserialize)]
struct Credentials {
    email: String,
    account_password: String,
    #[serde(default)]
    totp: Option<String>,
}

impl Credentials {
    fn log_in(&self, http: &dyn Http, master: Option<&str>) -> Result<signin::Account, Failure> {
        signin::log_in(
            http,
            &signin::Login {
                email: &self.email,
                account_password: &self.account_password,
                totp: self.totp.as_deref(),
            },
            master,
        )
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    SignUp {
        email: String,
        account_password: String,
    },
    SignIn {
        vault_path: String,
        state_path: String,
        #[serde(flatten)]
        login: Credentials,
        master_password: String,
    },
    /// Starts the Cloudflare sign-in (`rightkit_vault_provider::cloudflare`).
    CfBegin {
        client_id: String,
        redirect_uri: String,
    },
    /// The address the browser came back to, and the record [`Request::CfBegin`] answered.
    CfFinish {
        callback_url: String,
        pending: String,
    },
    /// A forgotten master password: the Cloudflare proof is enough (Contracts v1.4), no Ward login.
    Recover {
        vault_path: String,
        state_path: String,
        proof: String,
        recovery_code: String,
        new_password: String,
    },
    /// Replace a forgotten level-1 email/password login using the Cloudflare `recovery_session` (Contracts v1.4).
    RecoverBindEmail {
        proof: String,
        email: String,
        account_password: String,
        #[serde(default)]
        totp_seed: Option<String>,
    },
    /// Removes this device's vault files (sign-out).
    Wipe {
        vault_path: String,
        state_path: String,
    },
}

fn done(enrolled: &signin::Enrolled) -> Value {
    let (sign, enc) = enrolled.device_seeds.split_at(32);
    let mut reply = json!({
        "screen": "done",
        "account_id": enrolled.account_id,
        "worker_origin": enrolled.worker_origin,
        "root_key_b64": base64_encode(&enrolled.root_key),
        "sign_seed_b64": base64_encode(sign),
        "enc_seed_b64": base64_encode(enc),
    });
    if let (Some(code), Some(map)) = (&enrolled.new_recovery_code, reply.as_object_mut()) {
        map.insert("new_recovery_code".into(), json!(code.as_str()));
    }
    reply
}

fn answer(http: &dyn Http, request: Request) -> Result<Value, Failure> {
    match request {
        Request::SignUp {
            email,
            account_password,
        } => {
            let account_password = Zeroizing::new(account_password);
            let account_id = signin::sign_up(http, &email, &account_password)?;
            Ok(json!({ "screen": "signed_up", "account_id": account_id }))
        }
        Request::SignIn {
            vault_path,
            state_path,
            login,
            master_password,
        } => {
            let master = Zeroizing::new(master_password);
            let account = login.log_in(http, Some(&master))?;
            let files = signin::Files {
                vault: Path::new(&vault_path),
                state: Path::new(&state_path),
            };
            Ok(done(&signin::sign_in(http, &account, &master, &files)?))
        }
        Request::CfBegin {
            client_id,
            redirect_uri,
        } => {
            let begun = cloudflare::begin(&client_id, &redirect_uri)?;
            Ok(json!({ "screen": "cf_begun", "url": begun.url, "pending": begun.pending.as_str() }))
        }
        Request::CfFinish {
            callback_url,
            pending,
        } => {
            let proof = cloudflare::finish(&callback_url, &pending)?;
            Ok(json!({ "screen": "cf_proved", "proof": proof.as_str() }))
        }
        Request::Recover {
            vault_path,
            state_path,
            proof,
            recovery_code,
            new_password,
        } => {
            let new_password = Zeroizing::new(new_password);
            let code = Zeroizing::new(recovery_code);
            let proof = cloudflare::open_proof(&proof)?;
            let cf = signin::cloudflare_proof(
                http,
                &proof.oauth_code,
                &proof.code_verifier,
                &proof.redirect_uri,
            )?;
            let no_vault = || Failure::new("not_found", "this account has no vault yet");
            let ticket = cf.recovery_ticket.ok_or_else(no_vault)?;
            let account = signin::Account {
                account_id: cf.account_id,
                worker_origin: cf.worker_origin,
                ticket: cf.access_ticket.ok_or_else(no_vault)?,
            };
            let files = signin::Files {
                vault: Path::new(&vault_path),
                state: Path::new(&state_path),
            };
            Ok(done(&signin::recover(
                http,
                &account,
                &ticket,
                &code,
                &new_password,
                &files,
            )?))
        }
        Request::RecoverBindEmail {
            proof,
            email,
            account_password,
            totp_seed,
        } => {
            let account_password = Zeroizing::new(account_password);
            let proof = cloudflare::open_proof(&proof)?;
            let cf = signin::cloudflare_proof(
                http,
                &proof.oauth_code,
                &proof.code_verifier,
                &proof.redirect_uri,
            )?;
            let bound = signin::bind_email_with_recovery(
                http,
                &cf.recovery_session,
                &email,
                &account_password,
                totp_seed.as_deref(),
            )?;
            Ok(json!({
                "screen": "bound",
                "account_id": bound.account_id,
                "worker_origin": bound.worker_origin,
            }))
        }
        Request::Wipe {
            vault_path,
            state_path,
        } => {
            phone::wipe(Path::new(&vault_path), Path::new(&state_path))?;
            Ok(json!({ "screen": "wiped" }))
        }
    }
}

/// The reply a host reads: the screen, or the refusal's stable code and words.
fn reply(result: Result<Value, Failure>) -> Value {
    result.unwrap_or_else(
        |failure| json!({ "screen": "refused", "code": failure.code, "message": failure.detail }),
    )
}

/// One step of getting in (`op`: `sign_up`, `sign_in`, `cf_begin`, `cf_finish`, `recover`, `recover_bind_email`,
/// `wipe`). `out` is `{screen, ...}`; a refusal is the
/// screen `refused` with `code` and `message`. Blocks for the requests and the password derivation: never on the main
/// thread.
///
/// # Safety
///
/// `request_json` is a NUL-terminated UTF-8 string; `out` points to writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_phone_account(
    request_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let raw = unsafe { text(request_json) }?;
        let request: Request =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("account request"))?;
        let value = reply(answer(&Https, request));
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json_bytes(&value)?) }
    })
}

/// Whether an unlocked app must lock now (`rightkit_vault_provider::lock`). Seconds on one clock;
/// `backgrounded_at` is negative when the app was not away. Answers 1 to lock.
#[no_mangle]
pub extern "C" fn rkvp_must_lock(now: u64, last_activity: u64, backgrounded_at: i64) -> u8 {
    u8::from(lock::must_lock(
        now,
        last_activity,
        u64::try_from(backgrounded_at).ok(),
    ))
}

// ---- pairing ------------------------------------------------------------------------------------------------------

/// Opaque handle of a pairing in progress.
#[repr(C)]
pub struct RkvpJoin {
    _opaque: [u8; 0],
}

/// A pairing in progress: `rightkit_vault_provider::pairing::PhoneJoin`, drawn as screens.
struct Join(PhoneJoin);

#[derive(Deserialize)]
struct JoinRequest {
    vault_path: String,
    state_path: String,
    #[serde(flatten)]
    login: Credentials,
    invitation: String,
}

impl Join {
    fn begin(http: &dyn Http, request: JoinRequest) -> Result<Join, Failure> {
        let login = signin::Login {
            email: &request.login.email,
            account_password: &request.login.account_password,
            totp: request.login.totp.as_deref(),
        };
        PhoneJoin::begin(
            http,
            &login,
            &request.invitation,
            Path::new(&request.vault_path),
            Path::new(&request.state_path),
        )
        .map(Join)
    }

    /// Goes as far as it can. `typed` is the code the person read off the other device.
    fn step(&mut self, http: &dyn Http, typed: Option<&str>) -> Result<Value, Failure> {
        Ok(drawn(self.0.step(http, typed)?))
    }

    /// The reply of one step. A refusal of a pairing that is still open names what to go on drawing: `open_screen`,
    /// with `pairing_code` on `confirm_code`. Without `open_screen` the pairing is over.
    fn answer(&mut self, http: &dyn Http, typed: Option<&str>) -> Value {
        let stepped = self.step(http, typed);
        let refused = stepped.is_err();
        let mut value = reply(stepped);
        let open = if refused { self.0.still_open() } else { None };
        if let (Some(open), Some(map)) = (open, value.as_object_mut()) {
            let open = drawn(open);
            for (from, to) in [("screen", "open_screen"), ("code", "pairing_code")] {
                if let Some(field) = open.get(from) {
                    map.insert(to.into(), field.clone());
                }
            }
        }
        value
    }
}

fn drawn(screen: JoinScreen) -> Value {
    match screen {
        JoinScreen::WaitingOffer => json!({ "screen": "waiting_offer" }),
        JoinScreen::ConfirmCode { code, approver } => {
            json!({ "screen": "confirm_code", "code": code, "approver": approver })
        }
        JoinScreen::WaitingBundle => json!({ "screen": "waiting_bundle" }),
        JoinScreen::Done(enrolled) => done(&enrolled),
    }
}

/// Starts a pairing: signs in at level 1, reads the invitation and sends this device's request. `out_join` is the
/// handle for `rkvp_join_step`, NULL when `out` is the screen `refused`.
///
/// # Safety
///
/// `request_json` is a NUL-terminated UTF-8 string; `out_join` points to writable memory for one pointer and `out` for
/// one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_join_begin(
    request_json: *const c_char,
    out_join: *mut *mut RkvpJoin,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    if !out_join.is_null() {
        // SAFETY: not null; writable for one pointer by the caller's promise.
        unsafe { out_join.write(std::ptr::null_mut()) };
    }
    run(|| {
        if out_join.is_null() || out.is_null() {
            return Err(Failure::malformed("argument"));
        }
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let raw = unsafe { text(request_json) }?;
        let request: JoinRequest =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("pairing request"))?;
        let value = match Join::begin(&Https, request) {
            Ok(join) => {
                let handle = Box::into_raw(Box::new(join)).cast::<RkvpJoin>();
                // SAFETY: not null (checked above) and writable by the caller's promise.
                unsafe { out_join.write(handle) };
                json!({ "screen": "waiting_offer" })
            }
            Err(failure) => reply(Err(failure)),
        };
        // SAFETY: not null (checked above) and writable by the caller's promise.
        unsafe { publish(out, json_bytes(&value)?) }
    })
}

/// Takes a pairing as far as it can go now. `typed_code` is NULL, or the code the person read off the other device.
/// `out` is the screen: `waiting_offer`, `confirm_code`, `waiting_bundle`, `done` or `refused`. A `refused` that carries
/// `open_screen` (and `pairing_code`) leaves the pairing open; without it the pairing is over.
///
/// # Safety
///
/// `join` is a live handle of `rkvp_join_begin`, used by one thread at a time; `typed_code` is NULL or a
/// NUL-terminated UTF-8 string; `out` points to writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_join_step(
    join: *mut RkvpJoin,
    typed_code: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        if join.is_null() {
            return Err(Failure::malformed("argument"));
        }
        let typed = if typed_code.is_null() {
            None
        } else {
            // SAFETY: not null; the caller promises a NUL-terminated string valid for the call.
            Some(unsafe { text(typed_code) }?)
        };
        // SAFETY: not null; from `rkvp_join_begin`, not closed, and used by this thread only.
        let join = unsafe { &mut *join.cast::<Join>() };
        let value = join.answer(&Https, typed);
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json_bytes(&value)?) }
    })
}

/// Ends a pairing. NULL is ignored.
///
/// # Safety
///
/// `join` is NULL or a live handle of `rkvp_join_begin` that no other call is using.
#[no_mangle]
pub unsafe extern "C" fn rkvp_join_close(join: *mut RkvpJoin) {
    if join.is_null() {
        return;
    }
    // SAFETY: not null; from `rkvp_join_begin` and closed once.
    drop(unsafe { Box::from_raw(join.cast::<Join>()) });
}

#[cfg(test)]
#[path = "phone_flow_tests.rs"]
mod tests;
