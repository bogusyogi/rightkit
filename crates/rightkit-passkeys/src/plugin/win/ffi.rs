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
use std::sync::OnceLock;

use windows::core::{s, w, GUID, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK,
};

use crate::plugin::host::{bounded_len, ApiError};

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

/// The resolved entry points. A missing one is `None`; its caller returns [`ApiError::Missing`].
#[derive(Default)]
pub struct Api {
    add: Option<AddFn>,
    free_add: Option<FreeAddFn>,
    get_signing_key: Option<KeyFn>,
    get_verification_key: Option<KeyFn>,
    free_public_key: Option<FreeBytesFn>,
    perform_verification: Option<VerifyFn>,
    free_verification: Option<FreeBytesFn>,
    state: Option<StateFn>,
    remove: Option<RemoveFn>,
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
    unsafe {
        Api {
            add: resolve(module, s!("WebAuthNPluginAddAuthenticator")),
            free_add: resolve(module, s!("WebAuthNPluginFreeAddAuthenticatorResponse")),
            get_signing_key: resolve(module, s!("WebAuthNPluginGetOperationSigningPublicKey")),
            get_verification_key: resolve(module, s!("WebAuthNPluginGetUserVerificationPublicKey")),
            free_public_key: resolve(module, s!("WebAuthNPluginFreePublicKeyResponse")),
            perform_verification: resolve(module, s!("WebAuthNPluginPerformUserVerification")),
            free_verification: resolve(module, s!("WebAuthNPluginFreeUserVerificationResponse")),
            state: resolve(module, s!("WebAuthNPluginGetAuthenticatorState")),
            remove: resolve(module, s!("WebAuthNPluginRemoveAuthenticator")),
        }
    }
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
    /// A key blob the OS returns for `clsid`, copied and freed with `WebAuthNPluginFreePublicKeyResponse`.
    fn key_blob(&self, call: Option<KeyFn>, clsid: &GUID) -> Result<Vec<u8>, ApiError> {
        let call = call.ok_or(ApiError::Missing)?;
        let mut len = 0u32;
        let mut ptr: *mut u8 = core::ptr::null_mut();
        // SAFETY: `clsid` is a live GUID reference and both out-pointers are live locals.
        let hr = unsafe { call(clsid, &mut len, &mut ptr) };
        if let Some(error) = failed(hr) {
            return Err(error);
        }
        let copied = copy_out(ptr, len);
        if let (false, Some(free)) = (ptr.is_null(), self.free_public_key) {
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
        let perform = self.perform_verification.ok_or(ApiError::Missing)?;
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
        if let (false, Some(free)) = (ptr.is_null(), self.free_verification) {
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
        let add = self.add.ok_or(ApiError::Missing)?;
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
        if let Some(free) = self.free_add {
            // SAFETY: the response the OS just returned, freed once.
            unsafe { free(response) };
        }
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
