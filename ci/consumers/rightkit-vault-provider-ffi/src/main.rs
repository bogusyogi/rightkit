//! Uses the published crate as a host's static library and its caller would, with made-up names and no vault.
use std::ffi::CString;

use rightkit_vault_provider_ffi::{
    rkvp_abi_version, rkvp_buffer_free, rkvp_generate_password, Layout, RkvpBuffer, RkvpVault,
    ABI_VERSION,
};

fn layout() -> Layout {
    Layout {
        vault_dir: "vault".into(),
        vault_file: "example.vault".into(),
        passkey_record_field: "record".into(),
        passkey_rp_id_field: "rp_id".into(),
        passkey_credential_id_field: "credential_id".into(),
        login_password_field: "password".into(),
        app_bindings_field: "apps".into(),
    }
}

rightkit_vault_provider_ffi::export_layout_abi!(layout);

fn check(ok: bool, what: &str) -> Result<(), String> {
    ok.then_some(()).ok_or_else(|| what.to_string())
}

fn main() -> Result<(), String> {
    check(rkvp_abi_version() == ABI_VERSION, "the ABI version")?;

    let path = CString::new("no-such-folder/example.vault").map_err(|e| e.to_string())?;
    let key = [3u8; 32];
    let mut handle: *mut RkvpVault = std::ptr::null_mut();
    // SAFETY: `path` is NUL-terminated, `key` is 32 readable bytes and `handle` is writable; all outlive the call.
    let status = unsafe { rkvp_vault_open(path.as_ptr(), key.as_ptr(), key.len(), &mut handle) };
    check(status != 0 && handle.is_null(), "a missing vault gives no handle")?;

    let options = CString::new("{}").map_err(|e| e.to_string())?;
    let mut out = RkvpBuffer {
        data: std::ptr::null_mut(),
        len: 0,
    };
    // SAFETY: `options` is NUL-terminated and outlives the call; `out` is writable for one buffer.
    let status = unsafe { rkvp_generate_password(options.as_ptr(), &mut out) };
    check(status == 0 && !out.data.is_null(), "a password is generated")?;
    // SAFETY: `out` was filled by the library and not freed.
    unsafe { rkvp_buffer_free(&mut out) };
    check(out.data.is_null() && out.len == 0, "the buffer is emptied")?;

    println!("rightkit-vault-provider-ffi 0.1.0 registry consumer: ok");
    Ok(())
}
