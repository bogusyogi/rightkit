//! The WebAuthn plugin API of `webauthn.dll`, declared by hand, plus the one message box the registration commands use.
//!
//! WHY BY HAND: the `windows` crate 0.62.2 in Cargo.lock has no `WebAuthNPlugin*` function and no `WEBAUTHN_PLUGIN_*`
//! struct (its `Win32_Networking_WindowsWebServices` module stops at the WebAuthn client API). Every name, struct and
//! signature below is copied from `webauthnplugin.h` and `pluginauthenticator.h` of Windows SDK 10.0.26100.0
//! (`C:\Program Files (x86)\Windows Kits\10\Include\10.0.26100.0\um`), and the call sequence from Microsoft's
//! PasskeyManager sample (`microsoft/Windows-classic-samples`, `Samples/PasskeyManager/cpp`). The version-1 structs
//! are used, not the `_2` ones: the `_2` functions need OS build 26100.8524 or later (microsoft/webauthn README).
//!
//! WHY RESOLVED AT RUN TIME: the functions are looked up in `webauthn.dll` (System32 only) with `GetProcAddress`. A
//! Windows build without them gives a clean `ApiError::Missing` instead of a loader failure that would keep the COM
//! server from starting at all.
//!
//! The raw structs are private. Callers get safe functions that take plain Rust values and build the structs
//! themselves, so a pointer the OS will read never comes from outside this file.

use core::ffi::c_void;
use std::os::windows::io::IntoRawHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use windows::core::{s, w, BOOL, GUID, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Console::{
    AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE,
    STD_OUTPUT_HANDLE,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GetClassNameW, MessageBoxW, PostMessageW, IDNO, IDYES, MB_ICONERROR,
    MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNOCANCEL,
    WM_CLOSE,
};

use crate::plugin::ceremony::Choice;
use crate::plugin::engine::SyncedCredential;
use crate::plugin::host::{
    bounded_len, diagnose_missing_exports, ApiError, BuildFloorDiagnostic, WindowsBuild,
};

/// `WEBAUTHN_PLUGIN_REQUEST_TYPE_CTAP2_CBOR` (`pluginauthenticator.h`).
pub const WEBAUTHN_PLUGIN_REQUEST_TYPE_CTAP2_CBOR: i32 = 1;

/// `WEBAUTHN_PLUGIN_OPERATION_REQUEST` (pluginauthenticator.h). `requestType` is `WEBAUTHN_PLUGIN_REQUEST_TYPE`, whose
/// only value is `CTAP2_CBOR = 1`.
#[repr(C)]
pub struct OperationRequest {
    pub hwnd: *mut c_void,
    pub transaction_id: GUID,
    pub cb_request_signature: u32,
    pub pb_request_signature: *const u8,
    pub request_type: i32,
    pub cb_encoded_request: u32,
    pub pb_encoded_request: *const u8,
}

/// `WEBAUTHN_PLUGIN_OPERATION_RESPONSE`. The caller owns the struct; `pb_encoded_response` is the plugin's buffer,
/// allocated with `CoTaskMemAlloc` (the sample hands over a COM-allocated buffer the same way).
#[repr(C)]
pub struct OperationResponse {
    pub cb_encoded_response: u32,
    pub pb_encoded_response: *mut u8,
}

/// `WEBAUTHN_PLUGIN_CANCEL_OPERATION_REQUEST`.
#[repr(C)]
pub struct CancelRequest {
    pub transaction_id: GUID,
    pub cb_request_signature: u32,
    pub pb_request_signature: *const u8,
}

/// `WEBAUTHN_PLUGIN_ADD_AUTHENTICATOR_OPTIONS` (webauthnplugin.h). `rclsid` is a `REFCLSID`, a pointer.
#[repr(C)]
struct AddAuthenticatorOptions {
    authenticator_name: PCWSTR,
    clsid: *const GUID,
    plugin_rp_id: PCWSTR,
    light_theme_logo_svg: PCWSTR,
    dark_theme_logo_svg: PCWSTR,
    cb_authenticator_info: u32,
    pb_authenticator_info: *const u8,
    c_supported_rp_ids: u32,
    pp_supported_rp_ids: *const PCWSTR,
}

/// `WEBAUTHN_PLUGIN_ADD_AUTHENTICATOR_RESPONSE`: the operation-signing public key, allocated by the OS.
#[repr(C)]
struct AddAuthenticatorResponse {
    cb_op_sign_pub_key: u32,
    pb_op_sign_pub_key: *mut u8,
}

/// `WEBAUTHN_PLUGIN_USER_VERIFICATION_REQUEST` (version 1). `rguidTransactionId` is a `REFGUID`, a pointer.
#[repr(C)]
struct UserVerificationRequest {
    hwnd: *mut c_void,
    transaction_id: *const GUID,
    username: PCWSTR,
    display_hint: PCWSTR,
}

/// `WEBAUTHN_PLUGIN_CREDENTIAL_DETAILS` (webauthnplugin.h).
#[repr(C)]
struct CredentialDetails {
    cb_credential_id: u32,
    pb_credential_id: *const u8,
    rp_id: PCWSTR,
    rp_name: PCWSTR,
    cb_user_id: u32,
    pb_user_id: *const u8,
    user_name: PCWSTR,
    user_display_name: PCWSTR,
}

/// `WebAuthNPluginAuthenticatorAddCredentials`: `(REFCLSID, DWORD, PCWEBAUTHN_PLUGIN_CREDENTIAL_DETAILS)`.
type AddCredentialsFn =
    unsafe extern "system" fn(*const GUID, u32, *const CredentialDetails) -> HRESULT;

type AddFn = unsafe extern "system" fn(
    *const AddAuthenticatorOptions,
    *mut *mut AddAuthenticatorResponse,
) -> HRESULT;
type FreeAddFn = unsafe extern "system" fn(*mut AddAuthenticatorResponse);
/// `WebAuthNPluginGetOperationSigningPublicKey` and `WebAuthNPluginGetUserVerificationPublicKey`:
/// `(REFCLSID, DWORD*, PBYTE*)`.
type KeyFn = unsafe extern "system" fn(*const GUID, *mut u32, *mut *mut u8) -> HRESULT;
/// `WebAuthNPluginFreePublicKeyResponse` and `WebAuthNPluginFreeUserVerificationResponse`: `(PBYTE)`.
type FreeBytesFn = unsafe extern "system" fn(*mut u8);
type StateFn = unsafe extern "system" fn(*const GUID, *mut i32) -> HRESULT;
type RemoveFn = unsafe extern "system" fn(*const GUID) -> HRESULT;
type VerifyFn =
    unsafe extern "system" fn(*const UserVerificationRequest, *mut u32, *mut *mut u8) -> HRESULT;

#[derive(Default)]
struct RawExports {
    add: Option<AddFn>,
    free_add: Option<FreeAddFn>,
    get_signing_key: Option<KeyFn>,
    get_verification_key: Option<KeyFn>,
    free_public_key: Option<FreeBytesFn>,
    perform_verification: Option<VerifyFn>,
    free_verification: Option<FreeBytesFn>,
    state: Option<StateFn>,
    remove: Option<RemoveFn>,
    add_credentials: Option<AddCredentialsFn>,
    remove_all_credentials: Option<RemoveFn>,
}

/// The resolved entry points. Every allocating export is stored only as a pair with its matching `free_*` export; a
/// partial table resolves to `None` and its caller returns [`ApiError::Missing`] rather than allocating without a
/// matching free function.
#[derive(Default)]
pub struct Api {
    add: Option<(AddFn, FreeAddFn)>,
    get_signing_key: Option<(KeyFn, FreeBytesFn)>,
    get_verification_key: Option<(KeyFn, FreeBytesFn)>,
    perform_verification: Option<(VerifyFn, FreeBytesFn)>,
    state: Option<StateFn>,
    remove: Option<RemoveFn>,
    credentials: Option<(AddCredentialsFn, RemoveFn)>,
}

/// The address of the export `name` of `module`, as the function pointer type `F`.
///
/// SAFETY: `F` must be the `extern "system"` function pointer type that matches the export's real signature.
unsafe fn resolve<F: Copy>(module: HMODULE, name: PCSTR) -> Option<F> {
    if core::mem::size_of::<F>() != core::mem::size_of::<usize>() {
        return None;
    }
    // SAFETY: `module` is a loaded module handle and `name` a NUL-terminated export name.
    let found = unsafe { GetProcAddress(module, name) }?;
    let address = found as usize;
    // SAFETY: `F` is pointer-sized (checked above) and the caller guarantees it matches the export's signature.
    Some(unsafe { core::mem::transmute_copy::<usize, F>(&address) })
}

fn load() -> Api {
    // System32 only: a planted webauthn.dll beside the exe or on PATH is never loaded.
    // SAFETY: the name is a static wide string and the flag restricts the search path.
    let loaded = unsafe { LoadLibraryExW(w!("webauthn.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) };
    let Ok(module) = loaded else {
        return Api::default();
    };
    // The module handle is deliberately never freed: the entry points must stay valid for the process lifetime.
    // SAFETY: for every `resolve` here, each field's type is the signature of the export it is bound to, from
    // webauthnplugin.h (functions) and pluginauthenticator.h (structs) of SDK 10.0.26100.0.
    let raw = unsafe {
        RawExports {
            add: resolve(module, s!("WebAuthNPluginAddAuthenticator")),
            free_add: resolve(module, s!("WebAuthNPluginFreeAddAuthenticatorResponse")),
            get_signing_key: resolve(module, s!("WebAuthNPluginGetOperationSigningPublicKey")),
            get_verification_key: resolve(module, s!("WebAuthNPluginGetUserVerificationPublicKey")),
            free_public_key: resolve(module, s!("WebAuthNPluginFreePublicKeyResponse")),
            perform_verification: resolve(module, s!("WebAuthNPluginPerformUserVerification")),
            free_verification: resolve(module, s!("WebAuthNPluginFreeUserVerificationResponse")),
            state: resolve(module, s!("WebAuthNPluginGetAuthenticatorState")),
            remove: resolve(module, s!("WebAuthNPluginRemoveAuthenticator")),
            add_credentials: resolve(module, s!("WebAuthNPluginAuthenticatorAddCredentials")),
            remove_all_credentials: resolve(
                module,
                s!("WebAuthNPluginAuthenticatorRemoveAllCredentials"),
            ),
        }
    };
    Api::from_raw(raw)
}

pub fn api() -> &'static Api {
    static API: OnceLock<Api> = OnceLock::new();
    API.get_or_init(load)
}

/// The largest key or verification blob accepted from the OS (a 4096-bit RSA public blob is about 530 bytes, an
/// RSA-3072 signature 384).
const MAX_BLOB: usize = 4096;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(core::iter::once(0)).collect()
}

fn copy_out(ptr: *const u8, len: u32) -> Result<Vec<u8>, ApiError> {
    let len = bounded_len(len, MAX_BLOB).ok_or(ApiError::BadResult)?;
    if ptr.is_null() {
        return Err(ApiError::BadResult);
    }
    // SAFETY: the OS returned `len` readable bytes at `ptr`; the pointer is non-null and `len` is bounded above.
    Ok(unsafe { core::slice::from_raw_parts(ptr, len) }.to_vec())
}

fn failed(hr: HRESULT) -> Option<ApiError> {
    hr.is_err().then_some(ApiError::Hresult(hr.0))
}

impl Api {
    /// Pairs every allocating export with its matching `free_*` export so partial export tables fail closed.
    fn from_raw(raw: RawExports) -> Self {
        Api {
            add: raw.add.zip(raw.free_add),
            get_signing_key: raw.get_signing_key.zip(raw.free_public_key),
            get_verification_key: raw.get_verification_key.zip(raw.free_public_key),
            perform_verification: raw.perform_verification.zip(raw.free_verification),
            state: raw.state,
            remove: raw.remove,
            // Not required to serve ceremonies, so not part of `is_complete`.
            credentials: raw.add_credentials.zip(raw.remove_all_credentials),
        }
    }

    /// Whether every required plugin authenticator export and its paired `free_*` export resolved.
    pub fn is_complete(&self) -> bool {
        self.add.is_some()
            && self.get_signing_key.is_some()
            && self.get_verification_key.is_some()
            && self.perform_verification.is_some()
            && self.state.is_some()
            && self.remove.is_some()
    }

    /// Builds a Windows build-floor diagnostic (`>= 10.0.26100.6725`) when any required export is missing, using the
    /// supplied OS version reading.
    pub fn build_floor_diagnostic_with(
        &self,
        detected: Option<WindowsBuild>,
    ) -> Option<BuildFloorDiagnostic> {
        (!self.is_complete()).then(|| diagnose_missing_exports(detected))
    }

    /// Returns a Windows build-floor diagnostic (`>= 10.0.26100.6725`) when any required export is missing.
    pub fn build_floor_diagnostic(&self) -> Option<BuildFloorDiagnostic> {
        self.build_floor_diagnostic_with(detected_windows_build())
    }

    /// A key blob the OS returns for `clsid`, copied and freed with `WebAuthNPluginFreePublicKeyResponse`.
    fn key_blob(
        &self,
        pair: Option<(KeyFn, FreeBytesFn)>,
        clsid: &GUID,
    ) -> Result<Vec<u8>, ApiError> {
        let (call, free) = pair.ok_or(ApiError::Missing)?;
        let mut len = 0u32;
        let mut ptr: *mut u8 = core::ptr::null_mut();
        // SAFETY: `clsid` is a live GUID reference and both out-pointers are live locals.
        let hr = unsafe { call(clsid, &mut len, &mut ptr) };
        if let Some(error) = failed(hr) {
            return Err(error);
        }
        let copied = copy_out(ptr, len);
        if !ptr.is_null() {
            // SAFETY: `ptr` is the buffer the OS just returned and it is freed once.
            unsafe { free(ptr) };
        }
        copied
    }

    /// The public key the OS signs this plugin's requests with, fetched from the OS (never from a request).
    pub fn operation_signing_key(&self, clsid: &GUID) -> Result<Vec<u8>, ApiError> {
        self.key_blob(self.get_signing_key, clsid)
    }

    /// The public key that verifies the result of [`Api::perform_user_verification`] for this plugin.
    pub fn user_verification_key(&self, clsid: &GUID) -> Result<Vec<u8>, ApiError> {
        self.key_blob(self.get_verification_key, clsid)
    }

    /// Windows Hello verification for this transaction (`WebAuthNPluginPerformUserVerification`). The OS shows the
    /// prompt with `username` and `hint`, blocks until the person answers, and returns a signature over the SHA-256 of
    /// the operation's encoded request (as the Microsoft sample verifies it). `window` is the caller's window from the
    /// request when the plugin shows no UI of its own.
    pub fn perform_user_verification(
        &self,
        window: isize,
        transaction: &GUID,
        username: &str,
        hint: &str,
    ) -> Result<Vec<u8>, ApiError> {
        let (perform, free) = self.perform_verification.ok_or(ApiError::Missing)?;
        let username = wide(username);
        let hint = wide(hint);
        let request = UserVerificationRequest {
            hwnd: window as *mut c_void,
            transaction_id: transaction,
            username: PCWSTR(username.as_ptr()),
            display_hint: PCWSTR(hint.as_ptr()),
        };
        let mut len = 0u32;
        let mut ptr: *mut u8 = core::ptr::null_mut();
        // SAFETY: `request` points at the live GUID and the two NUL-terminated strings above, all of which outlive the
        // call; both out-pointers are live locals.
        let hr = unsafe { perform(&request, &mut len, &mut ptr) };
        if let Some(error) = failed(hr) {
            return Err(error);
        }
        let copied = copy_out(ptr, len);
        if !ptr.is_null() {
            // SAFETY: `ptr` is the buffer the OS just returned and it is freed once.
            unsafe { free(ptr) };
        }
        copied
    }

    /// Registers the plugin (`WebAuthNPluginAddAuthenticator`). The caller needs the package identity of the MSIX that
    /// declares the COM server. Returns the size of the operation-signing public key the OS issued; the key itself is
    /// re-read from the OS on every verification, never stored by this package. `authenticator_info` is the CBOR
    /// `authenticatorGetInfo`. No logo, no plugin RP ID (only a nested WebAuthn call from the plugin needs one) and no
    /// RP ID restriction.
    pub fn add_authenticator(
        &self,
        name: &str,
        clsid: &GUID,
        authenticator_info: &[u8],
    ) -> Result<usize, ApiError> {
        let (add, free_add) = self.add.ok_or(ApiError::Missing)?;
        let name = wide(name);
        let options = AddAuthenticatorOptions {
            authenticator_name: PCWSTR(name.as_ptr()),
            clsid,
            plugin_rp_id: PCWSTR::null(),
            light_theme_logo_svg: PCWSTR::null(),
            dark_theme_logo_svg: PCWSTR::null(),
            cb_authenticator_info: u32::try_from(authenticator_info.len())
                .map_err(|_| ApiError::BadResult)?,
            pb_authenticator_info: authenticator_info.as_ptr(),
            c_supported_rp_ids: 0,
            pp_supported_rp_ids: core::ptr::null(),
        };
        let mut response: *mut AddAuthenticatorResponse = core::ptr::null_mut();
        // SAFETY: `options` points at the NUL-terminated name, the GUID and the info bytes, all of which outlive the
        // call; `response` is a live local.
        let hr = unsafe { add(&options, &mut response) };
        if let Some(error) = failed(hr) {
            return Err(error);
        }
        if response.is_null() {
            return Err(ApiError::BadResult);
        }
        // SAFETY: the OS returned a non-null response struct, which stays valid until it is freed below.
        let key = copy_out(unsafe { (*response).pb_op_sign_pub_key }, unsafe {
            (*response).cb_op_sign_pub_key
        });
        // SAFETY: the response the OS just returned, freed once via the paired free export.
        unsafe { free_add(response) };
        key.map(|key| key.len())
    }

    /// `AUTHENTICATOR_STATE` of this plugin: 0 disabled, 1 enabled. The person enables it in Settings.
    pub fn state(&self, clsid: &GUID) -> Result<i32, ApiError> {
        let state = self.state.ok_or(ApiError::Missing)?;
        let mut value = 0i32;
        // SAFETY: a live GUID reference and a live out-pointer.
        let hr = unsafe { state(clsid, &mut value) };
        match failed(hr) {
            Some(error) => Err(error),
            None => Ok(value),
        }
    }

    /// Replaces the system's list of this plugin's passkeys with `list`: what Windows shows in its own account
    /// chooser. Names only, never a key.
    pub fn replace_credentials(
        &self,
        clsid: &GUID,
        list: &[SyncedCredential],
    ) -> Result<(), ApiError> {
        let (add, remove_all) = self.credentials.ok_or(ApiError::Missing)?;
        // The wide strings live here until the call returns; the structs point into them.
        let texts: Vec<[Vec<u16>; 3]> = list
            .iter()
            .map(|c| {
                [
                    wide(&c.rp_id),
                    wide(&c.user_name),
                    wide(&c.user_display_name),
                ]
            })
            .collect();
        let mut details = Vec::with_capacity(list.len());
        for (c, [rp_id, user_name, display_name]) in list.iter().zip(&texts) {
            details.push(CredentialDetails {
                cb_credential_id: u32::try_from(c.credential_id.len())
                    .map_err(|_| ApiError::BadResult)?,
                pb_credential_id: c.credential_id.as_ptr(),
                rp_id: PCWSTR(rp_id.as_ptr()),
                rp_name: PCWSTR(rp_id.as_ptr()),
                cb_user_id: u32::try_from(c.user_handle.len()).map_err(|_| ApiError::BadResult)?,
                pb_user_id: c.user_handle.as_ptr(),
                user_name: PCWSTR(user_name.as_ptr()),
                user_display_name: PCWSTR(display_name.as_ptr()),
            });
        }
        let count = u32::try_from(details.len()).map_err(|_| ApiError::BadResult)?;
        // SAFETY: a live GUID reference.
        let hr = unsafe { remove_all(clsid) };
        if let Some(error) = failed(hr) {
            return Err(error);
        }
        if count == 0 {
            return Ok(());
        }
        // SAFETY: `count` structs whose pointers reach into `list` and `texts`, all alive for the call.
        let hr = unsafe { add(clsid, count, details.as_ptr()) };
        match failed(hr) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Removes the registration (`WebAuthNPluginRemoveAuthenticator`).
    pub fn remove_authenticator(&self, clsid: &GUID) -> Result<(), ApiError> {
        let remove = self.remove.ok_or(ApiError::Missing)?;
        // SAFETY: a live GUID reference.
        let hr = unsafe { remove(clsid) };
        match failed(hr) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

/// Asks which account signs in, one account per box: Yes takes it, No shows the next, Cancel stops. The text is the
/// relying party, the account and the position only, and the buttons are Windows' own, so no wording is the app's.
/// `cancelled` is polled while a box is up: once true the box is closed and the answer is `Cancelled`.
pub fn choose_account(
    window: isize,
    rp_id: &str,
    accounts: &[String],
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Choice {
    // SAFETY: plain Win32 query with no pointers.
    let thread = unsafe { GetCurrentThreadId() };
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                if cancelled() {
                    close_dialogs(thread);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let choice = ask_each(window, rp_id, accounts, cancelled);
        done.store(true, Ordering::SeqCst);
        choice
    })
}

/// Closes the message boxes `thread` shows. A box with a Cancel button answers a close as Cancel.
fn close_dialogs(thread: u32) {
    unsafe extern "system" fn close(window: HWND, _: LPARAM) -> BOOL {
        let mut class = [0u16; 16];
        // SAFETY: `window` is the handle the enumeration passed and `class` is a live buffer of the length given.
        let len = unsafe { GetClassNameW(window, &mut class) };
        let len = usize::try_from(len).unwrap_or(0);
        // `#32770` is the dialog class; the thread's other windows (input method helpers) are left alone.
        if class
            .get(..len)
            .is_some_and(|name| name.iter().copied().eq("#32770".encode_utf16()))
        {
            // SAFETY: posting a message to a window handle; a handle that has gone is refused harmlessly.
            let _posted = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        BOOL(1)
    }
    // SAFETY: the callback has the signature the call wants and reads no `lparam`.
    let _all = unsafe { EnumThreadWindows(thread, Some(close), LPARAM(0)) };
}

fn ask_each(
    window: isize,
    rp_id: &str,
    accounts: &[String],
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Choice {
    let title = wide(rp_id);
    for (index, account) in accounts.iter().enumerate() {
        if cancelled() {
            break;
        }
        let text = wide(&format!("{account}\n\n{}/{}", index + 1, accounts.len()));
        // SAFETY: both strings are NUL-terminated and outlive the call; a window handle of 0 means no owner.
        let answer = unsafe {
            MessageBoxW(
                Some(HWND(window as *mut c_void)),
                PCWSTR(text.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_YESNOCANCEL | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
            )
        };
        if answer == IDYES && !cancelled() {
            return Choice::Picked(index);
        }
        if answer != IDNO {
            break;
        }
    }
    Choice::Cancelled
}

/// A message box with no owner window, for the registration commands: the binary is a GUI-subsystem program so that the
/// OS can start it as a COM server without a console window, which leaves it nowhere else to print.
pub fn show_notice(title: &str, text: &str, error: bool) {
    let title = wide(title);
    let text = wide(text);
    let icon = if error {
        MB_ICONERROR
    } else {
        MB_ICONINFORMATION
    };
    // SAFETY: both strings are NUL-terminated and outlive the call; there is no owner window.
    let _shown = unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | icon,
        )
    };
}

/// Attaches a GUI-subsystem provider process to its parent's console when standard output or error handles are not
/// already redirected, so non-interactive CLI runs can write to the caller's terminal. Redirected handles (pipes,
/// files) are left alone, and absence of a parent console is harmless.
pub(crate) fn attach_parent_console() {
    // SAFETY: plain Win32 call with no pointers; fails harmlessly when the parent has no console.
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_err() {
        return;
    }
    for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: plain Win32 query on a standard handle constant.
        if unsafe { GetStdHandle(which) }.is_ok() {
            continue;
        }
        if let Ok(console) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
            let handle = HANDLE(console.into_raw_handle());
            // SAFETY: `handle` is an open write handle to `CONOUT$`, intentionally leaked so the standard stream
            // remains valid for the lifetime of the process.
            let _ = unsafe { SetStdHandle(which, handle) };
        }
    }
}

fn reg_string(key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut bytes: u32 = 0;
    // SAFETY: `key` and `name` are static NUL-terminated wide strings; `pvdata` is null so only the required byte size
    // is written to `bytes`.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    if bytes == 0 || bytes > 512 {
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize) / 2 + 1];
    let mut len = u32::try_from(buf.len().checked_mul(2)?).ok()?;
    // SAFETY: `buf` is writable for `len` bytes, matching `pcbdata`.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    }
    .ok()
    .ok()?;
    let units = (len as usize / 2).min(buf.len());
    let slice = buf.get(..units)?;
    Some(
        String::from_utf16_lossy(slice)
            .trim_end_matches('\0')
            .to_string(),
    )
}

fn reg_dword(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value: u32 = 0;
    let mut len = u32::try_from(core::mem::size_of::<u32>()).ok()?;
    // SAFETY: `value` is a writable 4-byte local matching `len`.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut len),
        )
    }
    .ok()
    .ok()?;
    (len == 4).then_some(value)
}

/// Reads the running Windows version (`major.minor.build.ubr`) from `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`,
/// returning `None` if the registry values cannot be read or parsed.
pub fn detected_windows_build() -> Option<WindowsBuild> {
    let key = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let build_text = reg_string(key, w!("CurrentBuildNumber"))
        .or_else(|| reg_string(key, w!("CurrentBuild")))?;
    let build = build_text.trim().parse::<u32>().ok()?;
    let major = reg_dword(key, w!("CurrentMajorVersionNumber")).unwrap_or(10);
    let minor = reg_dword(key, w!("CurrentMinorVersionNumber")).unwrap_or(0);
    let revision = reg_dword(key, w!("UBR")).unwrap_or(0);
    Some(WindowsBuild::new(major, minor, build, revision))
}

/// Returns a Windows build-floor diagnostic (`>= 10.0.26100.6725`) if `webauthn.dll` lacks any required plugin
/// authenticator export, or `None` if all exports resolved.
pub fn build_floor_diagnostic() -> Option<BuildFloorDiagnostic> {
    api().build_floor_diagnostic()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::plugin::host::MIN_WINDOWS_BUILD;

    unsafe extern "system" fn noop_add(
        _: *const AddAuthenticatorOptions,
        _: *mut *mut AddAuthenticatorResponse,
    ) -> HRESULT {
        HRESULT(0)
    }

    unsafe extern "system" fn noop_free_add(_: *mut AddAuthenticatorResponse) {}

    unsafe extern "system" fn noop_key(_: *const GUID, _: *mut u32, _: *mut *mut u8) -> HRESULT {
        HRESULT(0)
    }

    unsafe extern "system" fn noop_free_bytes(_: *mut u8) {}

    unsafe extern "system" fn noop_verify(
        _: *const UserVerificationRequest,
        _: *mut u32,
        _: *mut *mut u8,
    ) -> HRESULT {
        HRESULT(0)
    }

    unsafe extern "system" fn noop_state(_: *const GUID, _: *mut i32) -> HRESULT {
        HRESULT(0)
    }

    unsafe extern "system" fn noop_remove(_: *const GUID) -> HRESULT {
        HRESULT(0)
    }

    fn full_raw_exports() -> RawExports {
        RawExports {
            add: Some(noop_add),
            free_add: Some(noop_free_add),
            get_signing_key: Some(noop_key),
            get_verification_key: Some(noop_key),
            free_public_key: Some(noop_free_bytes),
            perform_verification: Some(noop_verify),
            free_verification: Some(noop_free_bytes),
            state: Some(noop_state),
            remove: Some(noop_remove),
            add_credentials: None,
            remove_all_credentials: None,
        }
    }

    #[test]
    fn partial_export_tables_without_paired_free_fail_closed() {
        static ADD_CALLED: AtomicUsize = AtomicUsize::new(0);
        static KEY_CALLED: AtomicUsize = AtomicUsize::new(0);
        static VERIFY_CALLED: AtomicUsize = AtomicUsize::new(0);

        unsafe extern "system" fn counting_add(
            _: *const AddAuthenticatorOptions,
            _: *mut *mut AddAuthenticatorResponse,
        ) -> HRESULT {
            ADD_CALLED.fetch_add(1, Ordering::SeqCst);
            HRESULT(0)
        }
        unsafe extern "system" fn counting_key(
            _: *const GUID,
            _: *mut u32,
            _: *mut *mut u8,
        ) -> HRESULT {
            KEY_CALLED.fetch_add(1, Ordering::SeqCst);
            HRESULT(0)
        }
        unsafe extern "system" fn counting_verify(
            _: *const UserVerificationRequest,
            _: *mut u32,
            _: *mut *mut u8,
        ) -> HRESULT {
            VERIFY_CALLED.fetch_add(1, Ordering::SeqCst);
            HRESULT(0)
        }

        let guid = GUID::from_u128(1);

        let no_free_add = Api::from_raw(RawExports {
            add: Some(counting_add),
            free_add: None,
            ..full_raw_exports()
        });
        assert!(!no_free_add.is_complete());
        assert_eq!(
            no_free_add.add_authenticator("Test", &guid, &[0xa0]),
            Err(ApiError::Missing)
        );
        assert_eq!(ADD_CALLED.load(Ordering::SeqCst), 0);

        let no_free_key = Api::from_raw(RawExports {
            get_signing_key: Some(counting_key),
            get_verification_key: Some(counting_key),
            free_public_key: None,
            ..full_raw_exports()
        });
        assert!(!no_free_key.is_complete());
        assert_eq!(
            no_free_key.operation_signing_key(&guid),
            Err(ApiError::Missing)
        );
        assert_eq!(
            no_free_key.user_verification_key(&guid),
            Err(ApiError::Missing)
        );
        assert_eq!(KEY_CALLED.load(Ordering::SeqCst), 0);

        let no_free_verify = Api::from_raw(RawExports {
            perform_verification: Some(counting_verify),
            free_verification: None,
            ..full_raw_exports()
        });
        assert!(!no_free_verify.is_complete());
        assert_eq!(
            no_free_verify.perform_user_verification(0, &guid, "user", "hint"),
            Err(ApiError::Missing)
        );
        assert_eq!(VERIFY_CALLED.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn complete_and_incomplete_export_tables_drive_build_floor_diagnostic() {
        let complete = Api::from_raw(full_raw_exports());
        assert!(complete.is_complete());
        assert_eq!(
            complete.build_floor_diagnostic_with(Some(WindowsBuild::new(10, 0, 22631, 4602))),
            None
        );

        let incomplete = Api::default();
        assert!(!incomplete.is_complete());
        let diag =
            incomplete.build_floor_diagnostic_with(Some(WindowsBuild::new(10, 0, 26100, 6724)));
        assert_eq!(
            diag.as_ref().map(|d| (d.required, d.meets_floor)),
            Some((MIN_WINDOWS_BUILD, false))
        );
    }

    #[test]
    fn paired_add_always_invokes_free_add_even_on_bad_result() {
        static FREED: AtomicUsize = AtomicUsize::new(0);

        unsafe extern "system" fn alloc_empty_response(
            _: *const AddAuthenticatorOptions,
            out: *mut *mut AddAuthenticatorResponse,
        ) -> HRESULT {
            let boxed = Box::new(AddAuthenticatorResponse {
                cb_op_sign_pub_key: 0,
                pb_op_sign_pub_key: core::ptr::null_mut(),
            });
            // SAFETY: `out` is the caller's live local out-pointer.
            unsafe { *out = Box::into_raw(boxed) };
            HRESULT(0)
        }

        unsafe extern "system" fn free_boxed_response(ptr: *mut AddAuthenticatorResponse) {
            FREED.fetch_add(1, Ordering::SeqCst);
            // SAFETY: `ptr` was created with `Box::into_raw` in `alloc_empty_response` and is freed once.
            drop(unsafe { Box::from_raw(ptr) });
        }

        let api = Api::from_raw(RawExports {
            add: Some(alloc_empty_response),
            free_add: Some(free_boxed_response),
            ..full_raw_exports()
        });
        let guid = GUID::from_u128(2);
        assert_eq!(
            api.add_authenticator("Test", &guid, &[0xa0]),
            Err(ApiError::BadResult)
        );
        assert_eq!(FREED.load(Ordering::SeqCst), 1);
    }
}
