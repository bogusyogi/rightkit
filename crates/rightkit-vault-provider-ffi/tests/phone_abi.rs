//! The phone calls of the C ABI: a bundle header opened with the password, installed once, and the refusals.
use std::ffi::CString;

use rightkit_password_vault::{KdfParams, Vault};
use rightkit_vault_provider_ffi::{
    rkvp_buffer_free, rkvp_phone_install, rkvp_phone_live_begin, rkvp_phone_live_wait,
    rkvp_phone_prepare, rkvp_phone_sync, rkvp_signal_queue, rkvp_unlock_header, RkvpBuffer,
};
use rightkit_vault_sync::wire::base64_encode;
use rightkit_vault_sync::{Config, DeviceKeys, SyncClient};
use serde_json::{json, Value};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const PASSWORD: &str = "made up words for a test vault";
const OK: i32 = 0;
const INVALID: i32 = 1;
const UNLOCK_FAILED: i32 = 3;
const VAULT_FORMAT: i32 = 5;

fn empty() -> RkvpBuffer {
    RkvpBuffer {
        data: std::ptr::null_mut(),
        len: 0,
    }
}

fn unlock(request: &Value, out: &mut RkvpBuffer) -> Result<i32, std::ffi::NulError> {
    let request = CString::new(request.to_string())?;
    // SAFETY: a NUL-terminated string and a writable buffer.
    Ok(unsafe { rkvp_unlock_header(request.as_ptr(), out) })
}

#[test]
fn a_header_opens_with_the_password_and_installs_once() -> TestResult {
    let dir = tempfile::tempdir()?;
    let desktop = dir.path().join("desktop.rkpv");
    let kdf = KdfParams::minimum();
    let vault = Vault::create(&desktop, PASSWORD, "Personal", kdf)?;
    let account = vault.account().to_string();
    let file: Value = serde_json::from_slice(&vault.skeleton_bytes()?)?;
    let header = json!({
        "format": file.pointer("/format"),
        "vaultId": file.pointer("/account"),
        "kdf": {
            "memoryKib": file.pointer("/kdf/memory_kib"),
            "iterations": file.pointer("/kdf/iterations"),
            "lanes": file.pointer("/kdf/lanes"),
        },
        "suite": file.pointer("/suite"),
        "integrity": file.pointer("/integrity"),
        "saltHex": file.pointer("/salt"),
        "rootKey": file.pointer("/root_key"),
    })
    .to_string();
    let mut request = json!({
        "account": account,
        "header_json": header,
        "password": "not the password at all",
    });
    let mut out = empty();
    assert_eq!(unlock(&request, &mut out)?, UNLOCK_FAILED);
    assert!(out.data.is_null());
    if let Some(slot) = request.get_mut("password") {
        *slot = json!(PASSWORD);
    }
    assert_eq!(unlock(&request, &mut out)?, OK);
    assert_eq!(out.len, 32);
    // SAFETY: the buffer was filled by the call above.
    let root = unsafe { std::slice::from_raw_parts(out.data, out.len) }.to_vec();
    // SAFETY: filled once, freed once.
    unsafe { rkvp_buffer_free(&mut out) };

    let phone = dir.path().join("phone.rkpv");
    let state = dir.path().join("phone.sync");
    let device = DeviceKeys::from_seeds(&[3; 32], &[4; 32])?;
    let joined = SyncClient::join(
        &account,
        device,
        DeviceKeys::from_seeds(&[1; 32], &[2; 32])?.id().clone(),
        Config::default(),
    )?;
    let install = CString::new(
        json!({
            "vault_path": phone,
            "state_path": state,
            "account": account,
            "header_json": header,
            "snapshot_json": serde_json::to_string(&joined.snapshot())?,
            "sign_seed_b64": base64_encode(&[3; 32]),
            "enc_seed_b64": base64_encode(&[4; 32]),
        })
        .to_string(),
    )?;
    // SAFETY: a NUL-terminated string and 32 readable bytes.
    let status = unsafe { rkvp_phone_install(install.as_ptr(), root.as_ptr(), root.len()) };
    assert_eq!(status, OK);
    assert!(phone.exists() && state.exists());
    // SAFETY: as above.
    let again = unsafe { rkvp_phone_install(install.as_ptr(), root.as_ptr(), root.len()) };
    assert_ne!(again, OK);

    let plain = CString::new(
        json!({
            "vault_path": phone,
            "state_path": state,
            "account": account,
            "origin": "http://sync.example.com",
            "sign_seed_b64": base64_encode(&[3; 32]),
            "enc_seed_b64": base64_encode(&[4; 32]),
        })
        .to_string(),
    )?;
    // SAFETY: as above, and a writable buffer.
    let status = unsafe { rkvp_phone_sync(plain.as_ptr(), root.as_ptr(), root.len(), &mut out) };
    assert_eq!(
        status, INVALID,
        "a sync server that is not https is refused"
    );
    Ok(())
}

#[test]
fn a_signal_that_is_not_one_is_refused() -> TestResult {
    let dir = tempfile::tempdir()?;
    let vault = CString::new(dir.path().join("v.rkpv").to_string_lossy().into_owned())?;
    let good = CString::new(r#"{"kind":"unknown","rp_id":"example.com","credential_id":"AA"}"#)?;
    let bad = CString::new(r#"{"kind":"delete_everything"}"#)?;
    // SAFETY: NUL-terminated strings.
    let queued = unsafe { rkvp_signal_queue(vault.as_ptr(), good.as_ptr()) };
    assert_eq!(queued, OK);
    // SAFETY: as above.
    let status = unsafe { rkvp_signal_queue(vault.as_ptr(), bad.as_ptr()) };
    assert!(status == INVALID || status == VAULT_FORMAT);
    Ok(())
}

#[test]
fn a_drop_needs_no_request_and_a_wait_with_a_bad_one_is_refused() -> TestResult {
    // SAFETY: NULL is the call that drops what is held.
    assert_eq!(unsafe { rkvp_phone_prepare(std::ptr::null()) }, OK);
    // The seed that opens things does not come before the person is verified.
    let early = json!({
        "state_path": "nowhere", "account": "a", "origin": "https://sync.example",
        "sign_seed_b64": base64_encode(&[1; 32]), "enc_seed_b64": base64_encode(&[2; 32]),
    });
    let early = CString::new(early.to_string())?;
    // SAFETY: a NUL-terminated string.
    assert_eq!(unsafe { rkvp_phone_prepare(early.as_ptr()) }, INVALID);
    let request = CString::new("{}")?;
    let mut live = std::ptr::null_mut();
    // SAFETY: a NUL-terminated string, no mark and a writable pointer.
    let code = unsafe { rkvp_phone_live_begin(request.as_ptr(), std::ptr::null(), &mut live) };
    assert_eq!(code, INVALID);
    assert!(live.is_null());
    let mut out = empty();
    // SAFETY: no handle and a writable buffer.
    assert_eq!(unsafe { rkvp_phone_live_wait(live, &mut out) }, INVALID);
    assert!(out.data.is_null());
    Ok(())
}
