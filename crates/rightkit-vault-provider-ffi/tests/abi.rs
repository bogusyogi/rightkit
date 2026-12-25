//! The C ABI a host links, called the way a C program calls it.
use std::ffi::{c_char, CString};

use rightkit_password_vault::{ItemDraft, ItemKind, KdfParams, SecretString, Vault};
use rightkit_vault_provider::{Layout, Status};
use rightkit_vault_provider_ffi::{
    rkvp_abi_version, rkvp_buffer_free, rkvp_generate_password, rkvp_password_fill,
    rkvp_vault_close, rkvp_vault_enrol, rkvp_vault_fill_items, rkvp_vault_identities, RkvpBuffer,
    RkvpVault, ABI_VERSION,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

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

fn empty() -> RkvpBuffer {
    RkvpBuffer {
        data: std::ptr::null_mut(),
        len: 0,
    }
}

#[test]
fn the_abi_version_and_the_header_agree() {
    assert_eq!(rkvp_abi_version(), ABI_VERSION);
    let header = include_str!("../include/rightkit_vault_provider_ffi.h");
    assert!(header.contains(&format!("#define RKVP_ABI_VERSION {ABI_VERSION}\n")));
}

#[test]
fn the_swift_packages_copy_of_the_header_is_the_same_file() -> TestResult {
    // Only inside the RightKit repository; the published crate carries no Swift package beside it.
    let swift = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../swift/RightKitSwift");
    if swift.is_dir() {
        let copy = std::fs::read_to_string(
            swift.join("Sources/CRightKitVaultProviderFFI/include/rightkit_vault_provider_ffi.h"),
        )?;
        assert_eq!(
            copy,
            include_str!("../include/rightkit_vault_provider_ffi.h")
        );
    }
    Ok(())
}

#[test]
fn null_arguments_are_refused_not_followed() {
    let mut out = empty();
    let mut handle: *mut RkvpVault = std::ptr::null_mut();
    // SAFETY: a null path and a null key with length 0 are the refusals under test; `handle` and `out` are valid.
    let status = unsafe { rkvp_vault_open(std::ptr::null(), std::ptr::null(), 0, &mut handle) };
    assert_eq!(status, Status::InvalidArgument.code());
    assert!(handle.is_null());
    // SAFETY: a null handle is refused before use; `out` is valid for one buffer.
    let status = unsafe { rkvp_vault_identities(std::ptr::null(), &mut out) };
    assert_eq!(status, Status::InvalidArgument.code());
    assert!(out.data.is_null() && out.len == 0);
    // SAFETY: a null handle is refused before use; `out` is valid for one buffer.
    let status = unsafe { rkvp_vault_fill_items(std::ptr::null(), &mut out) };
    assert_eq!(status, Status::InvalidArgument.code());
    // SAFETY: a null request is explicitly refused; output is valid.
    let status = unsafe { rkvp_password_candidates_at(std::ptr::null(), &mut out) };
    assert_eq!(status, Status::InvalidArgument.code());
    assert!(out.data.is_null() && out.len == 0);
    // SAFETY: NULL is documented as ignored.
    unsafe { rkvp_vault_close(std::ptr::null_mut()) };
    // SAFETY: NULL is documented as ignored.
    unsafe { rkvp_buffer_free(std::ptr::null_mut()) };
}

#[test]
fn a_missing_vault_file_answers_not_found_and_leaves_no_handle() -> TestResult {
    let path = CString::new("/nonexistent/rightkit-vault-provider-ffi-test.vault")?;
    let key = [3u8; 32];
    let mut handle: *mut RkvpVault = std::ptr::null_mut();
    // SAFETY: `path` is NUL-terminated, `key` is 32 readable bytes and `handle` is writable; all outlive the call.
    let status = unsafe { rkvp_vault_open(path.as_ptr(), key.as_ptr(), key.len(), &mut handle) };
    assert_eq!(status, Status::NotFound.code());
    assert!(handle.is_null());
    Ok(())
}

#[test]
fn enrolment_of_a_missing_file_leaves_no_root_key() -> TestResult {
    let path = CString::new("/nonexistent/rightkit-vault-provider-ffi-enrol.vault")?;
    let password = CString::new(["synthetic", "password"].join("-"))?;
    // A Secret Key made at run time, so the refusal under test is the missing file, not a malformed key.
    let kit_text = rightkit_password_vault::SecretKey::generate()?.to_kit_string();
    let kit = CString::new(kit_text.as_str())?;
    let mut out = empty();
    // SAFETY: the three strings are NUL-terminated and outlive the call; `out` is writable for one buffer.
    let status =
        unsafe { rkvp_vault_enrol(path.as_ptr(), password.as_ptr(), kit.as_ptr(), &mut out) };
    assert_eq!(status, Status::NotFound.code());
    assert!(out.data.is_null() && out.len == 0);
    Ok(())
}

#[test]
fn a_returned_buffer_is_emptied_and_a_second_free_is_harmless() -> TestResult {
    let options = CString::new("{}")?;
    let mut out = empty();
    // SAFETY: `options` is NUL-terminated and outlives the call; `out` is writable for one buffer.
    let status = unsafe { rkvp_generate_password(options.as_ptr(), &mut out) };
    assert_eq!(status, Status::Ok.code());
    assert!(!out.data.is_null() && out.len > 0);
    // SAFETY: `out` was filled by the library and not freed.
    unsafe { rkvp_buffer_free(&mut out) };
    assert!(out.data.is_null() && out.len == 0);
    // SAFETY: an emptied buffer is documented as ignored.
    unsafe { rkvp_buffer_free(&mut out) };
    Ok(())
}

#[test]
fn text_that_is_not_utf8_is_refused() {
    let bad = [0xffu8, 0xfe, 0x00];
    let mut out = empty();
    // SAFETY: `bad` is NUL-terminated and outlives the call; `out` is writable for one buffer.
    let status = unsafe { rkvp_generate_password(bad.as_ptr().cast::<c_char>(), &mut out) };
    assert_eq!(status, Status::InvalidArgument.code());
    assert!(out.data.is_null() && out.len == 0);
}

#[test]
fn a_login_is_filled_through_the_boundary_for_its_exact_origin_only() -> TestResult {
    let secret = ["synthetic", "pass", "1"].join("-");
    let (mut vault, _kit) = Vault::create_in_memory(&secret, "Personal", KdfParams::minimum())?;
    let collection = vault
        .collections()?
        .first()
        .map(|c| c.id.clone())
        .ok_or("no collection")?;
    let mut login = ItemDraft {
        id: None,
        collection,
        kind: ItemKind::Login,
        title: "Example".to_string(),
        username: Some("alice@example.com".to_string()),
        origins: vec!["https://example.com".to_string()],
        fields: Default::default(),
        secrets: Default::default(),
        meta: None,
        keep_history: true,
    };
    login.secrets.insert(
        layout().login_password_field,
        SecretString::new(secret.clone()),
    );
    let record = CString::new(vault.save(login, 1_700_000_000)?.id)?;
    let root = *vault.export_root_key()?.expose();
    let folder = std::env::temp_dir().join(format!("rkvp-abi-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let file = folder.join("example.vault");
    std::fs::write(&file, vault.to_bytes()?)?;
    let path = CString::new(file.to_str().ok_or("temp path is not UTF-8")?)?;

    let mut handle: *mut RkvpVault = std::ptr::null_mut();
    // SAFETY: `path` is NUL-terminated, `root` is 32 readable bytes and `handle` is writable; all outlive the call.
    let status = unsafe { rkvp_vault_open(path.as_ptr(), root.as_ptr(), root.len(), &mut handle) };
    assert_eq!(status, Status::Ok.code());
    assert!(!handle.is_null());

    let mut second: *mut RkvpVault = std::ptr::null_mut();
    // SAFETY: as above, with a second handle slot.
    let status = unsafe { rkvp_vault_open(path.as_ptr(), root.as_ptr(), root.len(), &mut second) };
    assert_eq!(status, Status::Locked.code());
    assert!(second.is_null());

    let origin = CString::new("https://example.com")?;
    let other = CString::new("https://other.example.org")?;
    let mut out = empty();
    // SAFETY: `handle` is live, the strings are NUL-terminated, a null user is allowed and `out` is writable.
    let status = unsafe {
        rkvp_password_fill(
            handle,
            record.as_ptr(),
            other.as_ptr(),
            std::ptr::null(),
            &mut out,
        )
    };
    assert_eq!(status, Status::OriginMismatch.code());
    assert!(out.data.is_null() && out.len == 0);
    // SAFETY: as above.
    let status = unsafe {
        rkvp_password_fill(
            handle,
            record.as_ptr(),
            origin.as_ptr(),
            std::ptr::null(),
            &mut out,
        )
    };
    assert_eq!(status, Status::Ok.code());
    assert!(!out.data.is_null());
    // SAFETY: the library filled `out` with `len` readable bytes, not yet freed.
    let json = unsafe { std::slice::from_raw_parts(out.data, out.len) };
    let reply: serde_json::Value = serde_json::from_slice(json)?;
    assert_eq!(
        reply.get("password").and_then(serde_json::Value::as_str),
        Some(secret.as_str())
    );
    // SAFETY: `out` was filled by the library and not freed.
    unsafe { rkvp_buffer_free(&mut out) };
    // SAFETY: `handle` is live and closed once.
    unsafe { rkvp_vault_close(handle) };

    let expected = CString::new("alice@example.com")?;
    let wrong_user = CString::new("other@example.com")?;
    let missing = CString::new("item_missing")?;
    for (id, site, user, expected_status) in [
        (&record, &other, &expected, Status::OriginMismatch),
        (&record, &origin, &wrong_user, Status::UserMismatch),
        (&missing, &origin, &expected, Status::NoRecord),
    ] {
        // SAFETY: every text input is NUL-terminated, root holds the supplied 32 readable bytes, out is writable.
        let status = unsafe {
            rkvp_password_fill_at(
                path.as_ptr(),
                root.as_ptr(),
                root.len(),
                id.as_ptr(),
                site.as_ptr(),
                user.as_ptr(),
                &mut out,
            )
        };
        assert_eq!(status, expected_status.code());
        assert!(out.data.is_null() && out.len == 0);
    }
    // SAFETY: every text input is NUL-terminated; root and out meet the ABI contracts.
    let status = unsafe {
        rkvp_password_fill_at(
            path.as_ptr(),
            root.as_ptr(),
            root.len(),
            record.as_ptr(),
            origin.as_ptr(),
            expected.as_ptr(),
            &mut out,
        )
    };
    assert_eq!(status, Status::Ok.code());
    assert!(!out.data.is_null() && out.len > 0);
    // SAFETY: the library filled out with len readable bytes and holds ownership until free.
    let reply = serde_json::from_slice::<serde_json::Value>(unsafe {
        std::slice::from_raw_parts(out.data, out.len)
    });
    // SAFETY: out was allocated by this library and has not been freed.
    unsafe { rkvp_buffer_free(&mut out) };
    let reply = reply?;
    assert!(reply.get("password").and_then(serde_json::Value::as_str) == Some(secret.as_str()));
    assert!(out.data.is_null() && out.len == 0);
    std::fs::remove_dir_all(&folder)?;
    Ok(())
}
