//! The C ABI over `rightkit_vault_provider::phone` and `signals`: the vault a phone keeps and syncs, the one-time code
//! of a login and the passkey signals a website sends.

use std::ffi::c_char;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_vault_provider::{ops, phone, signals, Failure};
use rightkit_vault_sync::wire::base64_decode;
use rightkit_vault_sync::{DeviceId, HttpSyncServer, Live, LiveWait, SyncServer};
use serde::Deserialize;
use serde_json::json;
use zeroize::Zeroizing;

use crate::{
    bytes, clear, json_bytes, publish, run, session, text, HostLayout, RkvpBuffer, RkvpVault,
};

fn now() -> Result<std::time::Duration, Failure> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Failure::internal("the clock is before 1970"))
}

fn seed(b64: &str) -> Result<Zeroizing<[u8; 32]>, Failure> {
    let refused = || Failure::malformed("device seeds");
    let decoded = Zeroizing::new(base64_decode(b64).ok_or_else(refused)?);
    <[u8; 32]>::try_from(decoded.as_slice())
        .map(Zeroizing::new)
        .map_err(|_| refused())
}

/// This device's seeds, and whether the vault keeps the encryption seed (`phone::seeds_kept`).
pub(crate) fn seeds_with(
    vault_path: &str,
    root_key: &[u8],
    sign_b64: &str,
    enc_b64: Option<&str>,
) -> Result<(Zeroizing<[u8; 64]>, bool), Failure> {
    let given = enc_b64.map(seed).transpose()?;
    phone::seeds_kept(
        Path::new(vault_path),
        root_key,
        &*seed(sign_b64)?,
        given.as_deref(),
    )
}

pub(crate) fn seeds(sign_b64: &str, enc_b64: &str) -> Result<Zeroizing<[u8; 64]>, Failure> {
    let refused = || Failure::malformed("device seeds");
    let mut both = Zeroizing::new([0u8; 64]);
    let (sign, enc) = both.split_at_mut(32);
    for (into, from) in [(sign, sign_b64), (enc, enc_b64)] {
        let decoded = Zeroizing::new(base64_decode(from).ok_or_else(refused)?);
        if decoded.len() != into.len() {
            return Err(refused());
        }
        into.copy_from_slice(&decoded);
    }
    Ok(both)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnlockHeader {
    account: String,
    header_json: String,
    password: String,
}

/// The Account Root Key the master password opens in a bundle's public header, written to `out_root_key`. For a device
/// recovering access. The caller zeroes its copy of the request and frees the key with `rkvp_buffer_free`.
///
/// # Safety
///
/// `request_json` is a NUL-terminated UTF-8 string; `out_root_key` points to writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_unlock_header(
    request_json: *const c_char,
    out_root_key: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out_root_key` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out_root_key) };
    run(|| {
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let raw = unsafe { text(request_json) }?;
        let input: UnlockHeader =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("unlock request"))?;
        let password = Zeroizing::new(input.password);
        let root = phone::unlock_header(&input.header_json, &input.account, &password)?;
        // SAFETY: `out_root_key` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out_root_key, root) }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Install {
    vault_path: String,
    state_path: String,
    account: String,
    header_json: String,
    snapshot_json: String,
    sign_seed_b64: String,
    enc_seed_b64: String,
}

/// Writes the vault file and sync state of a device that has just paired or recovered.
///
/// # Safety
///
/// `request_json` is a NUL-terminated UTF-8 string; `root_key` points to `root_key_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rkvp_phone_install(
    request_json: *const c_char,
    root_key: *const u8,
    root_key_len: usize,
) -> i32 {
    run(|| {
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let raw = unsafe { text(request_json) }?;
        // SAFETY: the caller promises `root_key_len` readable bytes valid for the call.
        let key = unsafe { bytes(root_key, root_key_len) }?;
        let input: Install =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("install request"))?;
        let device_seeds = seeds(&input.sign_seed_b64, &input.enc_seed_b64)?;
        phone::install(
            Path::new(&input.vault_path),
            Path::new(&input.state_path),
            &phone::Enrolment {
                account: &input.account,
                header_json: &input.header_json,
                device_seeds: &device_seeds,
                snapshot_json: &input.snapshot_json,
            },
            key,
        )
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sync {
    vault_path: String,
    state_path: String,
    account: String,
    origin: String,
    #[serde(default)]
    manual: bool,
    sign_seed_b64: String,
    /// Absent once the vault keeps it: an answer with `enc_seed_kept` says so.
    #[serde(default)]
    enc_seed_b64: Option<String>,
    #[serde(default)]
    recovery: Option<phone::Recovery>,
    /// The AutoFill extension runs this pass, not the app.
    #[serde(default)]
    autofill: bool,
}

/// What signs in before the person is verified: the seed that opens things is refused here, not ignored.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Early {
    state_path: String,
    account: String,
    origin: String,
    sign_seed_b64: String,
}

impl Early {
    fn read(raw: &str) -> Result<(phone::Early, HttpSyncServer, Early, DeviceId), Failure> {
        let input: Early =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("early request"))?;
        let refused = || Failure::malformed("signing seed");
        let decoded = Zeroizing::new(base64_decode(&input.sign_seed_b64).ok_or_else(refused)?);
        let seed = Zeroizing::new(<[u8; 32]>::try_from(decoded.as_slice()).map_err(|_| refused())?);
        let (early, signer) =
            phone::Early::of(Path::new(&input.state_path), &input.account, &seed)?;
        let device = signer.id().clone();
        let server = phone::server_as(&input.origin, &input.account, signer)?;
        Ok((early, server, input, device))
    }
}

/// A server that has signed in and holds the answers of `rkvp_phone_prepare`, which are sealed to a key that is not here.
/// It lives only until the pass it was made for, or this long.
struct Prepared {
    origin: String,
    account: String,
    device: DeviceId,
    server: HttpSyncServer,
    mark: phone::StateMark,
    until: Instant,
}

const PREPARED_FOR: Duration = Duration::from_secs(30);
static PREPARED: Mutex<Option<Prepared>> = Mutex::new(None);
/// Moves at every drop: a download under way then keeps nothing.
static DROPS: AtomicU64 = AtomicU64::new(0);
/// Ends the waits of `rkvp_phone_live_wait` that began since the last drop.
static WAITS: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

fn waits() -> std::sync::MutexGuard<'static, Option<Arc<AtomicBool>>> {
    WAITS.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Waiting {
    wait: LiveWait,
    stop: Arc<AtomicBool>,
}

fn prepared() -> std::sync::MutexGuard<'static, Option<Prepared>> {
    PREPARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Signs in at the sync server and downloads what is new, while the person is still being verified. Needs no root key and
/// changes nothing on the device: the next `rkvp_phone_sync` of the same account uses it. Blocks like that call. A
/// failure costs nothing but the time it would have saved. It keeps the answers and the signing key for the pass that
/// follows, for half a minute at most; NULL drops them now, as at a lock or when the person turns away, and ends the waits for changes.
///
/// # Safety
///
/// `request_json` is NULL or a NUL-terminated UTF-8 string: `{state_path, account, origin, sign_seed_b64}`. A request with
/// the device's other seed is refused.
#[no_mangle]
pub unsafe extern "C" fn rkvp_phone_prepare(request_json: *const c_char) -> i32 {
    run(|| {
        if request_json.is_null() {
            let mut prepared = self::prepared();
            DROPS.fetch_add(1, Ordering::SeqCst);
            *prepared = None;
            if let Some(stop) = waits().take() {
                stop.store(true, Ordering::SeqCst);
            }
            return Ok(());
        }
        let drops = DROPS.load(Ordering::SeqCst);
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let raw = unsafe { text(request_json) }?;
        let (early, server, input, device) = Early::read(raw)?;
        let mark = early.read_ahead(&server)?;
        let mut prepared = self::prepared();
        if DROPS.load(Ordering::SeqCst) != drops {
            return Ok(());
        }
        *prepared = Some(Prepared {
            origin: input.origin,
            account: input.account,
            device,
            server,
            mark,
            until: Instant::now() + PREPARED_FOR,
        });
        drop(prepared);
        // Nobody may come for it.
        std::thread::spawn(|| {
            std::thread::sleep(PREPARED_FOR);
            let mut prepared = self::prepared();
            if prepared.as_ref().is_some_and(|p| Instant::now() >= p.until) {
                *prepared = None;
            }
        });
        Ok(())
    })
}

/// A wait for another device's change. It holds the session token and no key of the device.
#[repr(C)]
pub struct RkvpLive {
    _private: [u8; 0],
}

/// Signs in for one wait. `out_live` goes to `rkvp_phone_live_wait`, once. The caller zeroes its copy of the request before
/// it waits.
///
/// # Safety
///
/// `request_json` is a NUL-terminated UTF-8 string, the request of `rkvp_phone_prepare`; `mark` is NULL or one too;
/// `out_live` points to writable memory for one pointer.
#[no_mangle]
pub unsafe extern "C" fn rkvp_phone_live_begin(
    request_json: *const c_char,
    mark: *const c_char,
    out_live: *mut *mut RkvpLive,
) -> i32 {
    if !out_live.is_null() {
        // SAFETY: not null; writable for one pointer by the caller's promise.
        unsafe { out_live.write(std::ptr::null_mut()) };
    }
    run(|| {
        if out_live.is_null() {
            return Err(Failure::malformed("argument"));
        }
        // Before the sign-in, so that a drop meanwhile ends this wait too.
        let stop = Arc::clone(waits().get_or_insert_with(Arc::default));
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let raw = unsafe { text(request_json) }?;
        let mark = if mark.is_null() {
            None
        } else {
            // SAFETY: as above.
            Some(unsafe { text(mark) }?)
        };
        let (_, server, ..) = Early::read(raw)?;
        let wait: LiveWait = server
            .live_wait(mark)
            .ok_or_else(|| Failure::new("offline", "the server did not answer"))?;
        let handle = Box::into_raw(Box::new(Waiting { wait, stop })).cast::<RkvpLive>();
        // SAFETY: not null (checked above) and writable by the caller's promise.
        unsafe { out_live.write(handle) };
        Ok(())
    })
}

/// Waits until another device changes something, for up to half a minute, and frees `live`. Answers `{"mark"}` to ask with
/// next: one that is not the last `mark` means that something changed. `{"unserved": true}`: this server cannot tell.
/// Call it off the main thread.
///
/// # Safety
///
/// `live` is a handle of `rkvp_phone_live_begin` that was not waited on yet; `out` points to writable memory for one
/// `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_phone_live_wait(live: *mut RkvpLive, out: *mut RkvpBuffer) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        if live.is_null() {
            return Err(Failure::malformed("argument"));
        }
        // SAFETY: made by `Box::into_raw` in `rkvp_phone_live_begin` and given up by the caller.
        let Waiting { wait, stop } = *unsafe { Box::from_raw(live.cast::<Waiting>()) };
        let answer = match wait(stop) {
            Live::Mark(mark) => json!({ "mark": mark }),
            Live::Unserved => json!({ "unserved": true }),
            Live::Failed => return Err(Failure::new("offline", "the server did not answer")),
        };
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json_bytes(&answer)?) }
    })
}

/// One sync pass of the phone's vault over HTTPS. Blocks for the length of the requests: call it off the main thread,
/// and never while this thread holds an open vault handle. `out` is the status JSON of `phone::sync`.
///
/// # Safety
///
/// `request_json` is a NUL-terminated UTF-8 string; `root_key` points to `root_key_len` readable bytes; `out` points to
/// writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_phone_sync(
    request_json: *const c_char,
    root_key: *const u8,
    root_key_len: usize,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let raw = unsafe { text(request_json) }?;
        // SAFETY: the caller promises `root_key_len` readable bytes valid for the call.
        let key = unsafe { bytes(root_key, root_key_len) }?;
        let input: Sync =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("sync request"))?;
        let given = input.enc_seed_b64.map(Zeroizing::new);
        let (device_seeds, kept) = match &given {
            // Only the app gives the vault a seed: its sign-out waits for its own pass and not for this one, which may
            // hold the seed of a vault that has been replaced since.
            Some(given) if input.autofill => (seeds(&input.sign_seed_b64, given)?, false),
            given => seeds_with(
                &input.vault_path,
                key,
                &input.sign_seed_b64,
                given.as_ref().map(|seed| seed.as_str()),
            )?,
        };
        let keys = phone::device_keys(&device_seeds)?;
        let ready = prepared().take().filter(|p| {
            Instant::now() < p.until
                && p.origin == input.origin
                && p.account == input.account
                && p.device == *keys.id()
        });
        let (server, ahead) = match ready {
            Some(ready) => (ready.server, Some(ready.mark)),
            None => (phone::server_as(&input.origin, &input.account, keys)?, None),
        };
        let now_ms = u64::try_from(now()?.as_millis())
            .map_err(|_| Failure::internal("the clock is out of range"))?;
        let runner = if input.autofill {
            phone::Runner::AutoFill
        } else {
            phone::Runner::App
        };
        let mut status = phone::sync_by(
            phone::By { runner, ahead },
            Path::new(&input.vault_path),
            Path::new(&input.state_path),
            &phone::Pass {
                account: &input.account,
                manual: input.manual,
                now_ms,
                recovery: input.recovery,
            },
            key,
            &device_seeds,
            &server,
        )?;
        if let Some(map) = status.as_object_mut() {
            map.insert("enc_seed_kept".to_string(), kept.into());
        }
        let code = status.get("code").and_then(serde_json::Value::as_str);
        if let Some(why) = code.and_then(|code| phone::blocked_by(code, server.trouble())) {
            if let Some(map) = status.as_object_mut() {
                map.insert("blocked_by".to_string(), why.into());
            }
        }
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json_bytes(&status)?) }
    })
}

/// The current one-time code of a login as JSON `{code, valid_for_seconds}`, only for a site the login is saved for.
/// The caller must have verified the person; `rkvp_buffer_free` zeroes the code.
///
/// # Safety
///
/// `vault` is a live handle; `record_id` and `service_url` are NUL-terminated UTF-8 strings; `out` points to writable
/// memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_one_time_code(
    vault: *const RkvpVault,
    record_id: *const c_char,
    service_url: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises a live handle.
        let session = unsafe { session(vault) }?;
        // SAFETY: the caller promises NUL-terminated strings valid for the call.
        let record = unsafe { text(record_id) }?;
        // SAFETY: as above.
        let service = unsafe { text(service_url) }?;
        let json = session.one_time_code_json(record, service, now()?.as_secs())?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json) }
    })
}

/// The logins a person may pick a value from (see `Session::login_entries_json`). Names only.
///
/// # Safety
///
/// `vault` is a live handle; `request_json` is a NUL-terminated UTF-8 string; `out` points to writable memory for one
/// `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_login_entries(
    vault: *const RkvpVault,
    request_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises a live handle.
        let session = unsafe { session(vault) }?;
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let request = unsafe { text(request_json) }?;
        let json = Zeroizing::new(session.login_entries_json(request)?);
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json) }
    })
}

/// Writes down a passkey signal (see `rightkit_vault_provider::signals`). Needs no key: the app applies it later.
///
/// # Safety
///
/// `vault_path` and `signal_json` are NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn rkvp_signal_queue(
    vault_path: *const c_char,
    signal_json: *const c_char,
) -> i32 {
    run(|| {
        // SAFETY: the caller promises NUL-terminated strings valid for the call.
        let path = unsafe { text(vault_path) }?;
        // SAFETY: as above.
        let signal = unsafe { text(signal_json) }?;
        signals::queue(Path::new(path), signal)
    })
}

/// The body of `rkvp_signals_apply`, with the host's layout. Applies the queued signals and writes `{"trashed": n}`.
///
/// # Safety
///
/// `vault_path` is a NUL-terminated UTF-8 string; `root_key` points to `root_key_len` readable bytes; `out` points to
/// writable memory for one `RkvpBuffer`.
pub unsafe extern "C" fn signals_apply<L: HostLayout>(
    vault_path: *const c_char,
    root_key: *const u8,
    root_key_len: usize,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let path = unsafe { text(vault_path) }?;
        // SAFETY: the caller promises `root_key_len` readable bytes valid for the call.
        let key = unsafe { bytes(root_key, root_key_len) }?;
        let trashed = signals::apply(Path::new(path), &L::layout(), key, now()?.as_secs())?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json_bytes(&json!({ "trashed": trashed }))?) }
    })
}

/// The body of `rkvp_passkey_register`, with the host's layout: a passkey for the system's own registration request
/// (see `ops::register_passkey`). `user_verified` must be 1.
///
/// # Safety
///
/// `vault_path` and `request_json` are NUL-terminated UTF-8 strings; `root_key` points to `root_key_len` readable
/// bytes; `out` points to writable memory for one `RkvpBuffer`.
pub unsafe extern "C" fn passkey_register<L: HostLayout>(
    vault_path: *const c_char,
    root_key: *const u8,
    root_key_len: usize,
    request_json: *const c_char,
    user_verified: u8,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises NUL-terminated strings valid for the call.
        let path = unsafe { text(vault_path) }?;
        // SAFETY: the caller promises `root_key_len` readable bytes valid for the call.
        let key = unsafe { bytes(root_key, root_key_len) }?;
        // SAFETY: as above, for the strings.
        let request = unsafe { text(request_json) }?;
        let value = ops::register_passkey(
            Path::new(path),
            &L::layout(),
            key,
            request,
            user_verified == 1,
        )?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json_bytes(&value)?) }
    })
}
