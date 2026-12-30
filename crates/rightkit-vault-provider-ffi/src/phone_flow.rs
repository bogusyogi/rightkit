//! The order of the steps a phone takes to get into an account, and the C ABI over it: sign-up, the master password,
//! the forgotten password, and pairing with another device. A host passes what the person typed, keeps the keys that
//! come back in its key store and draws the screen named. The files are written here.

use std::ffi::c_char;
use std::path::Path;

use rightkit_vault_provider::net::{host_of, Http, Https};
use rightkit_vault_provider::{cloudflare, lock, phone, signin, Failure, Status};
use rightkit_vault_sync::wire::{base64_decode, base64_encode};
use serde::Deserialize;
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::sync_ffi::{
    rkvp_pair_join_begin, rkvp_pair_join_close, rkvp_pair_join_confirm_code,
    rkvp_pair_join_countersign, rkvp_pair_join_finish, rkvp_pair_join_receive_offer,
    RkvpPairingSession,
};
use crate::{clear, json_bytes, publish, rkvp_buffer_free, run, text, RkvpBuffer};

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

struct Join {
    session: *mut RkvpPairingSession,
    origin: String,
    account: String,
    slot: String,
    secret: Zeroizing<String>,
    seen: u64,
    vault_path: String,
    state_path: String,
    confirmed: bool,
    countersigned: bool,
}

impl Drop for Join {
    fn drop(&mut self) {
        // SAFETY: the session came from `rkvp_pair_join_begin` and is closed only here.
        unsafe { rkvp_pair_join_close(self.session) };
    }
}

#[derive(Deserialize)]
struct JoinRequest {
    vault_path: String,
    state_path: String,
    #[serde(flatten)]
    login: Credentials,
    invitation: String,
}

/// Runs one pairing call that answers JSON.
fn inner(call: impl FnOnce(*mut RkvpBuffer) -> i32) -> Result<Value, Failure> {
    let mut out = RkvpBuffer {
        data: std::ptr::null_mut(),
        len: 0,
    };
    let status = call(&mut out);
    if status != Status::Ok.code() {
        let code = if status == Status::NotVerified.code() {
            "verification_required"
        } else {
            "caller_refused"
        };
        return Err(Failure::new(code, "pairing was refused"));
    }
    if out.data.is_null() {
        return Err(Failure::internal("empty pairing reply"));
    }
    // SAFETY: the call above filled the buffer with `len` bytes.
    let parsed = serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) });
    // SAFETY: filled once, freed once.
    unsafe { rkvp_buffer_free(&mut out) };
    parsed.map_err(|_| Failure::internal("pairing reply"))
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str, Failure> {
    value.get(name).and_then(Value::as_str).ok_or(Failure::new(
        "vault_format",
        "the pairing answer is not understood",
    ))
}

fn c_text(value: &str) -> Result<std::ffi::CString, Failure> {
    std::ffi::CString::new(value).map_err(|_| Failure::malformed("text holds a NUL byte"))
}

impl Join {
    fn begin(http: &dyn Http, request: JoinRequest) -> Result<Join, Failure> {
        phone_has_no_vault(&request.vault_path)?;
        let account = request.login.log_in(http, None)?;
        let origin = account
            .worker_origin
            .ok_or(Failure::new("not_found", "this account has no vault yet"))?;
        let origin = origin.trim_end_matches('/').to_string();
        host_of(&origin)?;
        let asked = c_text(&json!({ "invitation": request.invitation }).to_string())?;
        let mut session = std::ptr::null_mut();
        // SAFETY: a NUL-terminated string, a writable session slot and a writable buffer.
        let begun =
            inner(|out| unsafe { rkvp_pair_join_begin(asked.as_ptr(), &mut session, out) })?;
        let join = Join {
            session,
            origin,
            account: account.account_id,
            slot: field(&begun, "slot")?.to_string(),
            secret: Zeroizing::new(field(&begun, "invitation_secret")?.to_string()),
            seen: 0,
            vault_path: request.vault_path,
            state_path: request.state_path,
            confirmed: false,
            countersigned: false,
        };
        if field(&begun, "account")? != join.account {
            return Err(Failure::new(
                "caller_refused",
                "that invitation is for another account",
            ));
        }
        join.post(http, begun.get("relay_message"))?;
        Ok(join)
    }

    fn relay(&self) -> String {
        format!("{}/v2/pair/{}/messages", self.origin, self.slot)
    }

    fn authorization(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("Pair {}", self.secret.as_str()))
    }

    fn post(&self, http: &dyn Http, message: Option<&Value>) -> Result<(), Failure> {
        let message = message.ok_or(Failure::internal("no message to send"))?;
        let (status, _) = http.send(
            "POST",
            &self.relay(),
            Some(&self.authorization()),
            Some(message),
        )?;
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(Failure::new(
                "unreachable",
                "the pairing message was not taken",
            ))
        }
    }

    /// The body of the approver's next message of `kind`, if it has arrived.
    fn next(&mut self, http: &dyn Http, kind: &str) -> Result<Option<String>, Failure> {
        let url = format!("{}?after={}", self.relay(), self.seen);
        let (status, value) = http.send("GET", &url, Some(&self.authorization()), None)?;
        if !(200..300).contains(&status) {
            return Err(Failure::new(
                "unreachable",
                "the server could not be reached",
            ));
        }
        let found = value
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|m| {
                m.get("from").and_then(Value::as_str) == Some("approver")
                    && m.get("kind").and_then(Value::as_str) == Some(kind)
            });
        let Some(message) = found else {
            return Ok(None);
        };
        self.seen = self
            .seen
            .max(message.get("n").and_then(Value::as_u64).unwrap_or(0));
        Ok(Some(field(message, "body")?.to_string()))
    }

    /// Goes as far as it can. `typed` is the code the person read off the other device.
    fn step(&mut self, http: &dyn Http, typed: Option<&str>) -> Result<Value, Failure> {
        let waiting = |screen: &str| Ok(json!({ "screen": screen }));
        if !self.confirmed {
            if let Some(code) = typed {
                let code = c_text(code)?;
                let session = self.session;
                // SAFETY: a live session, a NUL-terminated string and a writable buffer.
                inner(|out| unsafe { rkvp_pair_join_confirm_code(session, code.as_ptr(), out) })?;
                self.confirmed = true;
            } else {
                let Some(offer) = self.next(http, "offer")? else {
                    return waiting("waiting_offer");
                };
                let offer = c_text(&offer)?;
                let session = self.session;
                // SAFETY: as above.
                let answered = inner(|out| unsafe {
                    rkvp_pair_join_receive_offer(session, offer.as_ptr(), out)
                })?;
                self.post(http, answered.get("relay_message"))?;
                return Ok(json!({
                    "screen": "confirm_code",
                    "code": answered.get("pairing_code"),
                    "approver": answered.get("approver"),
                }));
            }
        }
        if !self.countersigned {
            let Some(draft) = self.next(http, "draft")? else {
                return waiting("waiting_bundle");
            };
            let draft = c_text(&draft)?;
            let session = self.session;
            // SAFETY: as above.
            let signed =
                inner(|out| unsafe { rkvp_pair_join_countersign(session, draft.as_ptr(), out) })?;
            self.post(http, signed.get("relay_message"))?;
            self.countersigned = true;
        }
        let Some(bundle) = self.next(http, "bundle")? else {
            return waiting("waiting_bundle");
        };
        self.finish(&bundle)
    }

    fn finish(&mut self, bundle: &str) -> Result<Value, Failure> {
        let bundle = c_text(bundle)?;
        let session = self.session;
        // SAFETY: a live session, a NUL-terminated string and a writable buffer.
        let finished =
            inner(|out| unsafe { rkvp_pair_join_finish(session, bundle.as_ptr(), out) })?;
        let seed = |name: &str| -> Result<Zeroizing<Vec<u8>>, Failure> {
            base64_decode(field(&finished, name)?)
                .map(Zeroizing::new)
                .ok_or(Failure::internal("pairing keys"))
        };
        let (sign, enc, root) = (
            seed("device_sign_seed_b64")?,
            seed("device_enc_seed_b64")?,
            seed("root_key_b64")?,
        );
        let mut seeds = Zeroizing::new([0u8; 64]);
        if sign.len() != 32 || enc.len() != 32 {
            return Err(Failure::internal("pairing keys"));
        }
        let (first, second) = seeds.split_at_mut(32);
        first.copy_from_slice(&sign);
        second.copy_from_slice(&enc);
        let header = finished
            .get("header_json")
            .ok_or(Failure::internal("no vault header"))?
            .to_string();
        phone::install(
            Path::new(&self.vault_path),
            Path::new(&self.state_path),
            &phone::Enrolment {
                account: &self.account,
                header_json: &header,
                device_seeds: &seeds,
                snapshot_json: field(&finished, "sync_snapshot_json")?,
            },
            &root,
        )?;
        Ok(done(&signin::Enrolled {
            account_id: self.account.clone(),
            worker_origin: self.origin.clone(),
            root_key: root,
            device_seeds: seeds,
            new_recovery_code: None,
        }))
    }
}

fn phone_has_no_vault(path: &str) -> Result<(), Failure> {
    if Path::new(path).exists() {
        return Err(Failure::new(
            "vault_exists",
            "this device already holds a vault",
        ));
    }
    Ok(())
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
/// `out` is the screen: `waiting_offer`, `confirm_code`, `waiting_bundle`, `done` or `refused`.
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
        let value = reply(join.step(&Https, typed));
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
