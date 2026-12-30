//! The C ABI over `rightkit_vault_provider` for a native host. The header is `include/rightkit_vault_provider_ffi.h` and is
//! written by hand: a change here is a change there, and [`ABI_VERSION`] moves when either does.
//!
//! The decisions are in `rightkit_vault_provider`; this crate is a pointer-and-buffer layer over it. The names a host gives
//! its vault file and fields are its own: its static library passes them with [`export_layout_abi!`], which defines the
//! calls that need them.
//!
//! ## Rules of the boundary
//!
//! * Every function returns a status code as `i32` (`0` is success). On any non-zero code the output is empty:
//!   `RkvpBuffer { data: NULL, len: 0 }` and `*out_vault == NULL`.
//! * Rust allocates every output buffer and the caller returns it with `rkvp_buffer_free`, which zeroes it first. A
//!   buffer is never freed by the caller's allocator.
//! * Text is NUL-terminated UTF-8. Byte inputs are a pointer and a length. Nothing the caller passes is kept after the
//!   call returns, except that the vault handle keeps what it read from the file.
//! * A panic is caught at the boundary and answers `Status::Internal`; it never unwinds into the caller.
//! * A vault handle is used by one thread at a time; the caller serialises. The handle never writes the vault file. A
//!   handle holds this process's claim on the vault from `rkvp_vault_open` until `rkvp_vault_close`. A call on another
//!   thread that opens the file by path (`rkvp_vault_open`, `rkvp_save_login`, `rkvp_passkey_create`) waits for that
//!   close. The same thread answers `Status::Locked` at once: close the handle first.
//! * The root key is copied inside each call and zeroed there. The caller zeroes its own copy.
//! * Every length is bounded (1 MiB, and `items::MAX_REQUEST_BYTES` for the request of `rkvp_vault_items`) before a slice
//!   is made from it.

use std::ffi::{c_char, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

/// The type `export_layout_abi!`'s layout function returns.
pub use rightkit_vault_provider::Layout;
use rightkit_vault_provider::{caller, items, ops, password_fill_at, Failure, Session, Status};
use serde_json::Value;
use zeroize::{Zeroize, Zeroizing};

mod phone_ffi;
mod phone_flow;
pub use phone_ffi::*;
pub use phone_flow::*;
mod sync_ffi;
pub use sync_ffi::*;

/// The ABI version. `rkvp_abi_version` returns it, and the host side refuses to run against another value.
pub const ABI_VERSION: i32 = 10;
/// Largest byte input or text accepted: a vault path, an id, a URL or a client data hash is far below this.
const MAX_INPUT_BYTES: usize = 1 << 20;

/// The host's names for its vault, as a type so that the boundary functions take only C values.
/// [`export_layout_abi!`] implements it.
pub trait HostLayout {
    fn layout() -> Layout;
}

/// An opaque vault handle: a [`Session`] behind a pointer. C sees only the name.
#[repr(C)]
pub struct RkvpVault {
    _opaque: [u8; 0],
}

/// A buffer Rust allocated. Return it with `rkvp_buffer_free`.
#[repr(C)]
pub struct RkvpBuffer {
    pub data: *mut u8,
    pub len: usize,
}

impl RkvpBuffer {
    const EMPTY: RkvpBuffer = RkvpBuffer {
        data: std::ptr::null_mut(),
        len: 0,
    };
}

/// What the host asks a passkey assertion for. A struct, so the call stays short and a field is never swapped
/// for another of the same type.
#[repr(C)]
pub struct RkvpAssertRequest {
    /// The relying party ID, NUL-terminated UTF-8.
    pub rp_id: *const c_char,
    /// The 32-byte client data hash the system gave the host.
    pub client_data_hash: *const u8,
    pub client_data_hash_len: usize,
    /// The credential id of the passkey the system chose.
    pub credential_id: *const u8,
    pub credential_id_len: usize,
    /// Must be 1: the caller's word that the person was verified for this very request (the biometric read of the root
    /// key). Any other value signs nothing.
    pub user_verified: u8,
}

/// Runs `body`, turning a panic into `Status::Internal`, and returns the code.
pub(crate) fn run<F: FnOnce() -> Result<(), Failure>>(body: F) -> i32 {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(())) => Status::Ok.code(),
        Ok(Err(failure)) => failure.status.code(),
        Err(_) => Status::Internal.code(),
    }
}

/// A NUL-terminated UTF-8 string from the caller.
///
/// # Safety
///
/// `pointer` is null or points to a NUL-terminated string that stays valid and unchanged for `'a`.
unsafe fn text<'a>(pointer: *const c_char) -> Result<&'a str, Failure> {
    // SAFETY: this function's contract is `text_up_to`'s, passed through unchanged.
    unsafe { text_up_to(pointer, MAX_INPUT_BYTES) }
}

/// [`text`] with its own length limit.
///
/// # Safety
///
/// As for [`text`].
unsafe fn text_up_to<'a>(pointer: *const c_char, max: usize) -> Result<&'a str, Failure> {
    if pointer.is_null() {
        return Err(Failure::malformed("argument"));
    }
    // SAFETY: not null (checked above); the caller promises a NUL-terminated string valid for `'a`.
    let c_text = unsafe { CStr::from_ptr(pointer) };
    let text = c_text
        .to_str()
        .map_err(|_| Failure::malformed("text is not UTF-8"))?;
    if text.len() > max {
        return Err(Failure::malformed("text is too long"));
    }
    Ok(text)
}

/// Bytes from the caller. A zero length is the empty slice, whatever the pointer is.
///
/// # Safety
///
/// When `len` is not zero, `pointer` points to `len` readable bytes that stay valid and unchanged for `'a`.
pub(crate) unsafe fn bytes<'a>(pointer: *const u8, len: usize) -> Result<&'a [u8], Failure> {
    if len == 0 {
        return Ok(&[]);
    }
    if pointer.is_null() || len > MAX_INPUT_BYTES {
        return Err(Failure::malformed("argument"));
    }
    // SAFETY: not null and `len` is at most 1 MiB, far below `isize::MAX`; the caller promises `len` readable bytes
    // valid for `'a`.
    Ok(unsafe { std::slice::from_raw_parts(pointer, len) })
}

/// The session behind a handle.
///
/// # Safety
///
/// `vault` is null or a handle `rkvp_vault_open` returned and `rkvp_vault_close` has not yet been called on, and no
/// other thread is closing it during the call.
unsafe fn session<'a>(vault: *const RkvpVault) -> Result<&'a Session, Failure> {
    if vault.is_null() {
        return Err(Failure::malformed("argument"));
    }
    // SAFETY: not null; by the caller's promise it came from `Box::into_raw(Box<Session>)` in `rkvp_vault_open` and is
    // still alive, so the cast pointer is aligned and points to a live `Session`. Only shared access is made.
    Ok(unsafe { &*vault.cast::<Session>() })
}

/// Hands `data` to the caller in a buffer of exactly its length (so no spare capacity holds a stale copy), then zeroes
/// the original.
///
/// # Safety
///
/// `out` is null or points to writable memory for one `RkvpBuffer`.
pub(crate) unsafe fn publish(
    out: *mut RkvpBuffer,
    data: Zeroizing<Vec<u8>>,
) -> Result<(), Failure> {
    if out.is_null() {
        return Err(Failure::malformed("argument"));
    }
    let boxed: Box<[u8]> = Box::from(data.as_slice());
    let len = boxed.len();
    let data = Box::into_raw(boxed).cast::<u8>();
    // SAFETY: `out` is not null and, by the caller's promise, writable for one `RkvpBuffer`.
    unsafe { out.write(RkvpBuffer { data, len }) };
    Ok(())
}

/// Clears an output slot before any work, so a failure leaves a defined empty value.
///
/// # Safety
///
/// `out` is null or points to writable memory for one `RkvpBuffer`.
pub(crate) unsafe fn clear(out: *mut RkvpBuffer) {
    if !out.is_null() {
        // SAFETY: not null; writable for one `RkvpBuffer` by the caller's promise.
        unsafe { out.write(RkvpBuffer::EMPTY) };
    }
}

/// A reply as JSON bytes, in a buffer that zeroes itself on free.
pub(crate) fn json_bytes(value: &Value) -> Result<Zeroizing<Vec<u8>>, Failure> {
    serde_json::to_vec(value)
        .map(Zeroizing::new)
        .map_err(|_| Failure::internal("reply json"))
}

/// The ABI version of this library.
#[no_mangle]
pub extern "C" fn rkvp_abi_version() -> i32 {
    ABI_VERSION
}

/// The body of `rkvp_vault_open`, with the host's layout. Opens the sealed vault file at `path` and unlocks it with the 32-byte Account Root Key the host unwrapped. On
/// success `*out_vault` is a handle for the other calls; on failure it is NULL. The root key is copied and zeroed
/// inside; the caller zeroes its own copy. Answers `Status::Locked` when this thread already holds an open handle.
///
/// # Safety
///
/// `path` is a NUL-terminated UTF-8 string; `root_key` points to `root_key_len` readable bytes; `out_vault` points to
/// writable memory for one pointer. All stay valid for the call.
pub unsafe extern "C" fn vault_open<L: HostLayout>(
    path: *const c_char,
    root_key: *const u8,
    root_key_len: usize,
    out_vault: *mut *mut RkvpVault,
) -> i32 {
    if !out_vault.is_null() {
        // SAFETY: not null; writable for one pointer by the caller's promise.
        unsafe { out_vault.write(std::ptr::null_mut()) };
    }
    run(|| {
        if out_vault.is_null() {
            return Err(Failure::malformed("argument"));
        }
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let path = unsafe { text(path) }?;
        // SAFETY: the caller promises `root_key_len` readable bytes at `root_key` valid for the call.
        let key = unsafe { bytes(root_key, root_key_len) }?;
        let opened = Session::open(Path::new(path), &L::layout(), key)?;
        let handle = Box::into_raw(Box::new(opened)).cast::<RkvpVault>();
        // SAFETY: `out_vault` is not null (checked above) and writable by the caller's promise.
        unsafe { out_vault.write(handle) };
        Ok(())
    })
}

/// Closes a handle and drops the keys it holds. NULL is ignored. The handle must not be used again.
///
/// # Safety
///
/// `vault` is NULL or a handle `rkvp_vault_open` returned that has not been closed, and no other call uses it at the
/// same time.
#[no_mangle]
pub unsafe extern "C" fn rkvp_vault_close(vault: *mut RkvpVault) {
    if vault.is_null() {
        return;
    }
    // A panic while dropping must not unwind into the caller.
    let _dropped = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: not null; by the caller's promise it came from `Box::into_raw(Box<Session>)` in `rkvp_vault_open`,
        // has not been closed and is not in use, so this is the one owner reclaiming the box.
        drop(unsafe { Box::from_raw(vault.cast::<Session>()) });
    }));
}

/// The AutoFill identities as JSON (see `Session::identities_json`): record ids, user names, origins, relying party,
/// credential ids and user handles; never a password or a private key.
///
/// # Safety
///
/// `vault` is a live handle (see `rkvp_vault_close`); `out` points to writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_vault_identities(
    vault: *const RkvpVault,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises a live handle.
        let session = unsafe { session(vault) }?;
        let json = Zeroizing::new(session.identities_json()?);
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json) }
    })
}

/// One password as JSON `{"user", "password"}`, only when the item is a login saved for exactly `service_url` and, if
/// `expected_user` is not NULL, for that user. The buffer holds the password; `rkvp_buffer_free` zeroes it.
///
/// # Safety
///
/// `vault` is a live handle; `record_id` and `service_url` are NUL-terminated UTF-8 strings; `expected_user` is NULL
/// or such a string; `out` points to writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_password_fill(
    vault: *const RkvpVault,
    record_id: *const c_char,
    service_url: *const c_char,
    expected_user: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises a live handle.
        let session = unsafe { session(vault) }?;
        // SAFETY: the caller promises NUL-terminated strings valid for the call.
        let record_id = unsafe { text(record_id) }?;
        // SAFETY: as above.
        let service_url = unsafe { text(service_url) }?;
        let expected = if expected_user.is_null() {
            None
        } else {
            // SAFETY: not null; the caller promises a NUL-terminated string valid for the call.
            Some(unsafe { text(expected_user) }?)
        };
        let json = session.password_fill_json(record_id, service_url, expected)?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json) }
    })
}

/// The body of the host's one-shot selected password fill. It opens no full vault handle.
///
/// # Safety
/// `path`, `record_id`, and `service_url` are NUL-terminated UTF-8.
/// `expected_user` is NULL or also NUL-terminated UTF-8. `root_key` points to
/// `root_key_len` readable bytes. `out` is NULL or writable for one buffer.
/// All non-null input and output regions meet those contracts for the full call.
pub unsafe extern "C" fn selected_password_fill<L: HostLayout>(
    path: *const c_char,
    root_key: *const u8,
    root_key_len: usize,
    record_id: *const c_char,
    service_url: *const c_char,
    expected_user: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: the documented output points to writable space or is NULL.
    unsafe { clear(out) };
    run(|| {
        if out.is_null() {
            return Err(Failure::malformed("argument"));
        }
        // SAFETY: pointer validation contract is established by the caller.
        let path = unsafe { text(path) }?;
        // SAFETY: the caller provided the readable bytes and their length.
        let root_key = unsafe { bytes(root_key, root_key_len) }?;
        // SAFETY: the caller provided a NUL-terminated UTF-8 string.
        let record_id = unsafe { text(record_id) }?;
        // SAFETY: the caller provided a NUL-terminated UTF-8 string.
        let service_url = unsafe { text(service_url) }?;
        let expected_user = if expected_user.is_null() {
            None
        } else {
            // SAFETY: this non-null input is a NUL-terminated UTF-8 string.
            Some(unsafe { text(expected_user) }?)
        };
        let json = password_fill_at(
            Path::new(path),
            &L::layout(),
            root_key,
            record_id,
            service_url,
            expected_user,
        )?;
        // SAFETY: out is non-null and the caller provided writable space.
        unsafe { publish(out, json) }
    })
}

/// Borrowed, request-scoped native chooser inputs; both keys are exactly 32 bytes.
#[repr(C)]
pub struct RkvpChooserRequest {
    pub vault_path: *const c_char,
    pub index_path: *const c_char,
    pub root_key: *const u8,
    pub root_key_len: usize,
    pub index_key: *const u8,
    pub index_key_len: usize,
    pub service_url: *const c_char,
}

/// Read already-verified Apple credential identities from the paired SQLCipher index.
/// Without the record-store feature this always returns an unsupported status.
///
/// # Safety
/// `request` points at a readable request for this call. String pointers are readable UTF-8
/// C strings, byte buffers contain their stated number of readable bytes, and `out` is
/// null or points at a separate writable buffer slot.
pub unsafe extern "C" fn indexed_password_candidates<L: HostLayout>(
    request: *const RkvpChooserRequest,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: the output is null or valid writable memory.
    unsafe { clear(out) };
    run(|| {
        if out.is_null() || request.is_null() {
            return Err(Failure::malformed("argument"));
        }
        // SAFETY: caller promises a readable request through the duration of this call.
        let request = unsafe { &*request };
        if request.root_key_len != 32 || request.index_key_len != 32 {
            return Err(Failure::malformed("vault keys must be 32 bytes"));
        }
        let layout = L::layout();
        // SAFETY: caller promises readable strings and buffers.
        let (vault, index, service, root, key) = unsafe {
            (
                text(request.vault_path)?,
                text(request.index_path)?,
                text(request.service_url)?,
                bytes(request.root_key, request.root_key_len)?,
                bytes(request.index_key, request.index_key_len)?,
            )
        };
        #[cfg(feature = "record-store")]
        {
            let index_key = Zeroizing::new(
                <[u8; 32]>::try_from(key).map_err(|_| Failure::malformed("index key"))?,
            );
            let json = rightkit_vault_provider::password_candidates_at(
                Path::new(vault),
                Path::new(index),
                &index_key,
                &layout,
                root,
                service,
            )?;
            // SAFETY: out is writable and non-null.
            unsafe { publish(out, Zeroizing::new(json)) }
        }
        #[cfg(not(feature = "record-store"))]
        {
            let _ = (vault, index, service, root, key, layout);
            Err(Failure::unsupported("record-store chooser"))
        }
    })
}

/// One passkey assertion as JSON `{"credential_id", "authenticator_data", "signature", "user_handle"}` (base64url, no
/// padding), signed by `rightkit-passkeys`.
///
/// # Safety
///
/// `vault` is a live handle; `request` points to a readable `RkvpAssertRequest` whose `rp_id` is a NUL-terminated UTF-8
/// string and whose byte pointers point to their stated number of readable bytes; `out` points to writable memory for
/// one `RkvpBuffer`. All stay valid for the call.
#[no_mangle]
pub unsafe extern "C" fn rkvp_passkey_assert(
    vault: *const RkvpVault,
    request: *const RkvpAssertRequest,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises a live handle.
        let session = unsafe { session(vault) }?;
        if request.is_null() {
            return Err(Failure::malformed("argument"));
        }
        // SAFETY: not null (checked above); the caller promises a readable `RkvpAssertRequest` valid for the call.
        let request = unsafe { &*request };
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let rp_id = unsafe { text(request.rp_id) }?;
        // SAFETY: the caller promises the stated number of readable bytes, valid for the call.
        let hash = unsafe { bytes(request.client_data_hash, request.client_data_hash_len) }?;
        // SAFETY: as above.
        let credential = unsafe { bytes(request.credential_id, request.credential_id_len) }?;
        let json = Zeroizing::new(session.passkey_assert_json(
            rp_id,
            hash,
            credential,
            request.user_verified == 1,
        )?);
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json) }
    })
}

/// Enrols this device: opens the vault file at `path` with the master password and writes the 32-byte Account
/// Root Key to `out_root_key`, once. The caller seals those bytes under its platform key, then zeroes them with
/// `rkvp_buffer_free` and zeroes its own copy of the password. Nothing is written to the vault.
///
/// # Safety
///
/// `path` and `password` are NUL-terminated UTF-8 strings valid for the call; `out_root_key` points to
/// writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_vault_enrol(
    path: *const c_char,
    password: *const c_char,
    out_root_key: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out_root_key` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out_root_key) };
    run(|| {
        // SAFETY: the caller promises NUL-terminated strings valid for the call.
        let path = unsafe { text(path) }?;
        // SAFETY: as above.
        let password = unsafe { text(password) }?;
        let root = ops::enrol(Path::new(path), password)?;
        // SAFETY: `out_root_key` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out_root_key, root) }
    })
}

/// The cards and addresses a chooser may offer, as JSON (see `Session::fill_items`). No card number and no security code.
///
/// # Safety
///
/// `vault` is a live handle (see `rkvp_vault_close`); `out` points to writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_vault_fill_items(
    vault: *const RkvpVault,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises a live handle.
        let session = unsafe { session(vault) }?;
        let json = json_bytes(&session.fill_items()?)?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json) }
    })
}

/// One card's fill values as JSON `{cardholder, number, expiry, cvc}` (see `Session::card_fill`). The buffer holds the
/// card number; `rkvp_buffer_free` zeroes it. The caller must have verified the person.
///
/// # Safety
///
/// `vault` is a live handle; `record_id` is a NUL-terminated UTF-8 string valid for the call; `out` points to writable
/// memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_card_fill(
    vault: *const RkvpVault,
    record_id: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises a live handle.
        let session = unsafe { session(vault) }?;
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let record = unsafe { text(record_id) }?;
        let json = session.card_fill(record)?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json) }
    })
}

/// One address of an item as JSON `{lines, line1, line2, city, region, postal_code, country}` (see
/// `Session::address_fill`).
///
/// # Safety
///
/// `vault` is a live handle; `record_id` and `address_id` are NUL-terminated UTF-8 strings valid for the call; `out`
/// points to writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_address_fill(
    vault: *const RkvpVault,
    record_id: *const c_char,
    address_id: *const c_char,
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
        let address = unsafe { text(address_id) }?;
        let json = json_bytes(&session.address_fill(record, address)?)?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json) }
    })
}

/// The body of `rkvp_save_login`, with the host's layout. Saves a new login for the target at `path` (never an overwrite) and writes `{"id"}` to `out`. `target_json` holds the
/// platform's facts about the caller (see `rightkit_vault_provider::logins::Target`). The caller must have shown the
/// person what is saved and verified them, and the root key must have been released after that verification.
///
/// # Safety
///
/// `path`, `target_json`, `title`, `username` and `password` are NUL-terminated UTF-8 strings valid for the call;
/// `root_key` points to `root_key_len` readable bytes valid for the call; `out` points to writable memory for one
/// `RkvpBuffer`.
pub unsafe extern "C" fn save_login<L: HostLayout>(
    path: *const c_char,
    root_key: *const u8,
    root_key_len: usize,
    target_json: *const c_char,
    title: *const c_char,
    username: *const c_char,
    password: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises NUL-terminated strings valid for the call.
        let path = unsafe { text(path) }?;
        // SAFETY: the caller promises `root_key_len` readable bytes at `root_key` valid for the call.
        let key = unsafe { bytes(root_key, root_key_len) }?;
        // SAFETY: as above, for the strings.
        let target = unsafe { text(target_json) }?;
        // SAFETY: as above.
        let title = unsafe { text(title) }?;
        // SAFETY: as above.
        let username = unsafe { text(username) }?;
        // SAFETY: as above.
        let password = unsafe { text(password) }?;
        let value = ops::save_login(
            Path::new(path),
            &L::layout(),
            key,
            target,
            title,
            username,
            password,
        )?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json_bytes(&value)?) }
    })
}

/// The body of `rkvp_login_update_candidate`, with the host's layout. Writes `{"match": {id, title, revision} | null}`
/// to `out`: the one login a save for `username` at the target may replace (see
/// `rightkit_vault_provider::ops::login_update_candidate`). Writes nothing to the vault.
///
/// # Safety
///
/// `path`, `target_json` and `username` are NUL-terminated UTF-8 strings valid for the call; `root_key` points to
/// `root_key_len` readable bytes valid for the call; `out` points to writable memory for one `RkvpBuffer`.
pub unsafe extern "C" fn login_update_candidate<L: HostLayout>(
    path: *const c_char,
    root_key: *const u8,
    root_key_len: usize,
    target_json: *const c_char,
    username: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises NUL-terminated strings valid for the call.
        let path = unsafe { text(path) }?;
        // SAFETY: the caller promises `root_key_len` readable bytes at `root_key` valid for the call.
        let key = unsafe { bytes(root_key, root_key_len) }?;
        // SAFETY: as above, for the strings.
        let target = unsafe { text(target_json) }?;
        // SAFETY: as above.
        let username = unsafe { text(username) }?;
        let value =
            ops::login_update_candidate(Path::new(path), &L::layout(), key, target, username)?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json_bytes(&value)?) }
    })
}

/// The body of `rkvp_update_login`, with the host's layout. Replaces the password of the login `record_id` at
/// `revision`, keeping the old one in the item's history, and writes `{"id"}` to `out`. `Status::ItemChanged`, with
/// nothing written, when the item is no longer what was offered. The caller must have shown the person what is replaced
/// and verified them.
///
/// # Safety
///
/// `path`, `target_json`, `record_id`, `username` and `password` are NUL-terminated UTF-8 strings valid for the call;
/// `root_key` points to `root_key_len` readable bytes valid for the call; `out` points to writable memory for one
/// `RkvpBuffer`.
pub unsafe extern "C" fn update_login<L: HostLayout>(
    path: *const c_char,
    root_key: *const u8,
    root_key_len: usize,
    target_json: *const c_char,
    record_id: *const c_char,
    revision: u64,
    username: *const c_char,
    password: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises NUL-terminated strings valid for the call.
        let path = unsafe { text(path) }?;
        // SAFETY: the caller promises `root_key_len` readable bytes at `root_key` valid for the call.
        let key = unsafe { bytes(root_key, root_key_len) }?;
        // SAFETY: as above, for the strings.
        let target = unsafe { text(target_json) }?;
        // SAFETY: as above.
        let record = unsafe { text(record_id) }?;
        // SAFETY: as above.
        let username = unsafe { text(username) }?;
        // SAFETY: as above.
        let password = unsafe { text(password) }?;
        let value = ops::update_login(
            Path::new(path),
            &L::layout(),
            key,
            target,
            (record, revision),
            username,
            password,
        )?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json_bytes(&value)?) }
    })
}

/// The body of `rkvp_vault_items`, with the host's layout. Runs one request of `rightkit_vault_provider::items` on the
/// vault at `path` and writes its JSON answer to `out`. The answer of `reveal` holds a secret; `rkvp_buffer_free` zeroes
/// it. A request that writes holds the write lock. Answers `Status::Locked` when this thread holds an open handle.
///
/// # Safety
///
/// `path` and `request_json` are NUL-terminated UTF-8 strings valid for the call; `root_key` points to `root_key_len`
/// readable bytes valid for the call; `out` points to writable memory for one `RkvpBuffer`.
pub unsafe extern "C" fn vault_items<L: HostLayout>(
    path: *const c_char,
    root_key: *const u8,
    root_key_len: usize,
    request_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises NUL-terminated strings valid for the call.
        let path = unsafe { text(path) }?;
        // SAFETY: the caller promises `root_key_len` readable bytes at `root_key` valid for the call.
        let key = unsafe { bytes(root_key, root_key_len) }?;
        // SAFETY: as above, for the strings. An import's request is longer than other text.
        let request = unsafe { text_up_to(request_json, items::MAX_REQUEST_BYTES) }?;
        let json = items::call(
            Path::new(path),
            &L::layout(),
            key,
            request,
            caller::now_unix(),
        )?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json) }
    })
}

/// The body of `rkvp_passkey_create`, with the host's layout. Creates and stores a passkey in the vault at `path` and writes `{"response_json"}` to `out`: the registration response
/// for the system. `user_verified` must be 1: the caller's word that the person was verified for this very request.
/// Any other value creates nothing. Answers `Status::Locked` when this thread holds an open handle on the vault.
///
/// # Safety
///
/// `path`, `caller_json` and `request_json` are NUL-terminated UTF-8 strings valid for the call; `root_key` points to
/// `root_key_len` readable bytes valid for the call; `out` points to writable memory for one `RkvpBuffer`.
pub unsafe extern "C" fn passkey_create<L: HostLayout>(
    path: *const c_char,
    root_key: *const u8,
    root_key_len: usize,
    caller_json: *const c_char,
    request_json: *const c_char,
    user_verified: u8,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises NUL-terminated strings valid for the call.
        let path = unsafe { text(path) }?;
        // SAFETY: the caller promises `root_key_len` readable bytes at `root_key` valid for the call.
        let key = unsafe { bytes(root_key, root_key_len) }?;
        // SAFETY: as above, for the strings.
        let caller = unsafe { text(caller_json) }?;
        // SAFETY: as above.
        let request = unsafe { text(request_json) }?;
        let value = ops::create_passkey(
            Path::new(path),
            &L::layout(),
            key,
            caller,
            request,
            user_verified == 1,
        )?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json_bytes(&value)?) }
    })
}

/// A generated password as JSON `{"password"}` (see `ops::generate`) from the options JSON. The buffer holds the
/// password; `rkvp_buffer_free` zeroes it.
///
/// # Safety
///
/// `options_json` is a NUL-terminated UTF-8 string valid for the call; `out` points to writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_generate_password(
    options_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: the caller promises a NUL-terminated string valid for the call.
        let options = unsafe { text(options_json) }?;
        let json = ops::generate(options)?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer` by the caller's promise.
        unsafe { publish(out, json) }
    })
}

/// Zeroes and frees a buffer Rust returned, and sets it back to empty. NULL and an already-empty buffer are ignored.
///
/// # Safety
///
/// `buffer` is NULL or points to an `RkvpBuffer` that a function of this library filled and that has not been freed,
/// and the caller has not changed `data` or `len`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_buffer_free(buffer: *mut RkvpBuffer) {
    if buffer.is_null() {
        return;
    }
    // SAFETY: not null; the caller promises it points to a live `RkvpBuffer`.
    let slot = unsafe { &mut *buffer };
    if !slot.data.is_null() {
        let raw = std::ptr::slice_from_raw_parts_mut(slot.data, slot.len);
        // SAFETY: by the caller's promise `data` and `len` are what `publish` made from a `Box<[u8]>` of exactly this
        // length, not yet freed, so `raw` is that allocation and this call is its single owner.
        let mut owned = unsafe { Box::from_raw(raw) };
        owned.zeroize();
    }
    *slot = RkvpBuffer::EMPTY;
}

/// Defines the path-based host ABI functions over the host's layout.
/// `$layout` is the path of a `fn() -> Layout`. Invoke it exactly once in the static library a host links.
#[macro_export]
macro_rules! export_layout_abi {
    ($layout:path) => {
        #[doc(hidden)]
        pub struct RkvpHostLayout;

        impl $crate::HostLayout for RkvpHostLayout {
            fn layout() -> $crate::Layout {
                $layout()
            }
        }

        /// `rkvp_vault_open` of the header.
        ///
        /// # Safety
        ///
        /// The pointers meet the contract of `rightkit_vault_provider_ffi::vault_open`.
        #[no_mangle]
        pub unsafe extern "C" fn rkvp_vault_open(
            path: *const ::std::ffi::c_char,
            root_key: *const u8,
            root_key_len: usize,
            out_vault: *mut *mut $crate::RkvpVault,
        ) -> i32 {
            // SAFETY: this function's contract is `vault_open`'s, passed through unchanged.
            unsafe { $crate::vault_open::<RkvpHostLayout>(path, root_key, root_key_len, out_vault) }
        }

        /// `rkvp_password_fill_at` of the header.
        ///
        /// # Safety
        /// The pointers meet the contract of `rightkit_vault_provider_ffi::selected_password_fill`.
        #[no_mangle]
        pub unsafe extern "C" fn rkvp_password_fill_at(
            path: *const ::std::ffi::c_char,
            root_key: *const u8,
            root_key_len: usize,
            record_id: *const ::std::ffi::c_char,
            service_url: *const ::std::ffi::c_char,
            expected_user: *const ::std::ffi::c_char,
            out: *mut $crate::RkvpBuffer,
        ) -> i32 {
            // SAFETY: selected_password_fill's exact pointer contracts are passed through.
            unsafe {
                $crate::selected_password_fill::<RkvpHostLayout>(
                    path,
                    root_key,
                    root_key_len,
                    record_id,
                    service_url,
                    expected_user,
                    out,
                )
            }
        }

        /// `rkvp_password_candidates_at` of the header.
        ///
        /// # Safety
        /// All pointers meet the contract of `indexed_password_candidates`.
        #[no_mangle]
        pub unsafe extern "C" fn rkvp_password_candidates_at(
            request: *const $crate::RkvpChooserRequest,
            out: *mut $crate::RkvpBuffer,
        ) -> i32 {
            // SAFETY: the exact request and output contracts are passed through.
            unsafe { $crate::indexed_password_candidates::<RkvpHostLayout>(request, out) }
        }

        /// `rkvp_save_login` of the header.
        ///
        /// # Safety
        ///
        /// The pointers meet the contract of `rightkit_vault_provider_ffi::save_login`.
        #[no_mangle]
        pub unsafe extern "C" fn rkvp_save_login(
            path: *const ::std::ffi::c_char,
            root_key: *const u8,
            root_key_len: usize,
            target_json: *const ::std::ffi::c_char,
            title: *const ::std::ffi::c_char,
            username: *const ::std::ffi::c_char,
            password: *const ::std::ffi::c_char,
            out: *mut $crate::RkvpBuffer,
        ) -> i32 {
            // SAFETY: this function's contract is `save_login`'s, passed through unchanged.
            unsafe {
                $crate::save_login::<RkvpHostLayout>(
                    path,
                    root_key,
                    root_key_len,
                    target_json,
                    title,
                    username,
                    password,
                    out,
                )
            }
        }

        /// `rkvp_login_update_candidate` of the header.
        ///
        /// # Safety
        /// The pointers meet the contract of `rightkit_vault_provider_ffi::login_update_candidate`.
        #[no_mangle]
        pub unsafe extern "C" fn rkvp_login_update_candidate(
            path: *const ::std::ffi::c_char,
            root_key: *const u8,
            root_key_len: usize,
            target_json: *const ::std::ffi::c_char,
            username: *const ::std::ffi::c_char,
            out: *mut $crate::RkvpBuffer,
        ) -> i32 {
            // SAFETY: login_update_candidate's exact pointer contracts are passed through.
            unsafe {
                $crate::login_update_candidate::<RkvpHostLayout>(
                    path,
                    root_key,
                    root_key_len,
                    target_json,
                    username,
                    out,
                )
            }
        }

        /// `rkvp_update_login` of the header.
        ///
        /// # Safety
        /// The pointers meet the contract of `rightkit_vault_provider_ffi::update_login`.
        #[no_mangle]
        pub unsafe extern "C" fn rkvp_update_login(
            path: *const ::std::ffi::c_char,
            root_key: *const u8,
            root_key_len: usize,
            target_json: *const ::std::ffi::c_char,
            record_id: *const ::std::ffi::c_char,
            revision: u64,
            username: *const ::std::ffi::c_char,
            password: *const ::std::ffi::c_char,
            out: *mut $crate::RkvpBuffer,
        ) -> i32 {
            // SAFETY: update_login's exact pointer contracts are passed through.
            unsafe {
                $crate::update_login::<RkvpHostLayout>(
                    path,
                    root_key,
                    root_key_len,
                    target_json,
                    record_id,
                    revision,
                    username,
                    password,
                    out,
                )
            }
        }

        /// `rkvp_vault_items` of the header.
        ///
        /// # Safety
        /// The pointers meet the contract of `rightkit_vault_provider_ffi::vault_items`.
        #[no_mangle]
        pub unsafe extern "C" fn rkvp_vault_items(
            path: *const ::std::ffi::c_char,
            root_key: *const u8,
            root_key_len: usize,
            request_json: *const ::std::ffi::c_char,
            out: *mut $crate::RkvpBuffer,
        ) -> i32 {
            // SAFETY: vault_items's exact pointer contracts are passed through.
            unsafe {
                $crate::vault_items::<RkvpHostLayout>(
                    path,
                    root_key,
                    root_key_len,
                    request_json,
                    out,
                )
            }
        }

        /// `rkvp_passkey_register` of the header.
        ///
        /// # Safety
        /// The pointers meet the contract of `rightkit_vault_provider_ffi::passkey_register`.
        #[no_mangle]
        pub unsafe extern "C" fn rkvp_passkey_register(
            vault_path: *const ::std::ffi::c_char,
            root_key: *const u8,
            root_key_len: usize,
            request_json: *const ::std::ffi::c_char,
            user_verified: u8,
            out: *mut $crate::RkvpBuffer,
        ) -> i32 {
            // SAFETY: passkey_register's exact pointer contracts are passed through.
            unsafe {
                $crate::passkey_register::<RkvpHostLayout>(
                    vault_path,
                    root_key,
                    root_key_len,
                    request_json,
                    user_verified,
                    out,
                )
            }
        }

        /// `rkvp_signals_apply` of the header.
        ///
        /// # Safety
        /// The pointers meet the contract of `rightkit_vault_provider_ffi::signals_apply`.
        #[no_mangle]
        pub unsafe extern "C" fn rkvp_signals_apply(
            vault_path: *const ::std::ffi::c_char,
            root_key: *const u8,
            root_key_len: usize,
            out: *mut $crate::RkvpBuffer,
        ) -> i32 {
            // SAFETY: signals_apply's exact pointer contracts are passed through.
            unsafe {
                $crate::signals_apply::<RkvpHostLayout>(vault_path, root_key, root_key_len, out)
            }
        }

        /// `rkvp_passkey_create` of the header.
        ///
        /// # Safety
        ///
        /// The pointers meet the contract of `rightkit_vault_provider_ffi::passkey_create`.
        #[no_mangle]
        pub unsafe extern "C" fn rkvp_passkey_create(
            path: *const ::std::ffi::c_char,
            root_key: *const u8,
            root_key_len: usize,
            caller_json: *const ::std::ffi::c_char,
            request_json: *const ::std::ffi::c_char,
            user_verified: u8,
            out: *mut $crate::RkvpBuffer,
        ) -> i32 {
            // SAFETY: this function's contract is `passkey_create`'s, passed through unchanged.
            unsafe {
                $crate::passkey_create::<RkvpHostLayout>(
                    path,
                    root_key,
                    root_key_len,
                    caller_json,
                    request_json,
                    user_verified,
                    out,
                )
            }
        }
    };
}
