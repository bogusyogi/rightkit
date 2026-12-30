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
    let mut out = empty();
    // SAFETY: both strings are NUL-terminated and outlive the call; `out` is writable for one buffer.
    let status = unsafe { rkvp_vault_enrol(path.as_ptr(), password.as_ptr(), &mut out) };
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
    let mut vault = Vault::create_in_memory(&secret, "Personal", KdfParams::minimum())?;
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

#[test]
fn an_items_request_goes_through_the_boundary_and_bad_json_is_refused() -> TestResult {
    let secret = ["synthetic", "items", "1"].join("-");
    let vault = Vault::create_in_memory(&secret, "Personal", KdfParams::minimum())?;
    let root = *vault.export_root_key()?.expose();
    let folder = std::env::temp_dir().join(format!("rkvp-abi-items-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let file = folder.join("example.vault");
    std::fs::write(&file, vault.to_bytes()?)?;
    let path = CString::new(file.to_str().ok_or("temp path is not UTF-8")?)?;

    let browse = CString::new(r#"{"op":"browse"}"#)?;
    let mut out = empty();
    // SAFETY: the strings are NUL-terminated, `root` is 32 readable bytes and `out` is writable; all outlive the call.
    let status = unsafe {
        rkvp_vault_items(
            path.as_ptr(),
            root.as_ptr(),
            root.len(),
            browse.as_ptr(),
            &mut out,
        )
    };
    assert_eq!(status, Status::Ok.code());
    // SAFETY: the library filled `out` with `len` readable bytes, not yet freed.
    let reply = serde_json::from_slice::<serde_json::Value>(unsafe {
        std::slice::from_raw_parts(out.data, out.len)
    });
    // SAFETY: `out` was filled by the library and not freed.
    unsafe { rkvp_buffer_free(&mut out) };
    assert_eq!(
        reply?.get("total").and_then(serde_json::Value::as_u64),
        Some(0)
    );

    let bad = CString::new("{")?;
    // SAFETY: as above.
    let status = unsafe {
        rkvp_vault_items(
            path.as_ptr(),
            root.as_ptr(),
            root.len(),
            bad.as_ptr(),
            &mut out,
        )
    };
    assert_eq!(status, Status::InvalidArgument.code());
    assert!(out.data.is_null() && out.len == 0);
    std::fs::remove_dir_all(&folder)?;
    Ok(())
}

#[cfg(feature = "record-store")]
fn write_hot_rollback_journal(
    db_path: &std::path::Path,
) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let db = std::fs::read(db_path)?;
    let ps_bytes = db.get(16..18).ok_or("sqlite header too short")?;
    let raw_ps = u16::from_be_bytes([
        *ps_bytes.first().ok_or("missing page size byte 0")?,
        *ps_bytes.get(1).ok_or("missing page size byte 1")?,
    ]);
    let page_size: usize = if raw_ps == 1 {
        65_536
    } else {
        usize::from(raw_ps)
    };
    if page_size < 512 || db.len() < page_size {
        return Err("invalid sqlite page size".into());
    }
    let page_count = u32::try_from(db.len() / page_size)?;
    let page1 = db.get(..page_size).ok_or("missing page 1")?;
    let nonce: u32 = 0x1122_3344;
    let mut cksum: u32 = nonce;
    let mut x = page_size.saturating_sub(200);
    while x > 0 {
        let byte = *page1.get(x).ok_or("page checksum offset out of range")?;
        cksum = cksum.wrapping_add(u32::from(byte));
        x = x.saturating_sub(200);
    }
    let mut journal = Vec::with_capacity(512 + 4 + page_size + 4);
    journal.extend_from_slice(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]);
    journal.extend_from_slice(&1u32.to_be_bytes());
    journal.extend_from_slice(&nonce.to_be_bytes());
    journal.extend_from_slice(&page_count.to_be_bytes());
    journal.extend_from_slice(&512u32.to_be_bytes());
    journal.extend_from_slice(&u32::try_from(page_size)?.to_be_bytes());
    journal.resize(512, 0u8);
    journal.extend_from_slice(&1u32.to_be_bytes());
    journal.extend_from_slice(page1);
    journal.extend_from_slice(&cksum.to_be_bytes());
    let mut os = db_path.as_os_str().to_os_string();
    os.push("-journal");
    let journal_path = std::path::PathBuf::from(os);
    std::fs::write(&journal_path, &journal)?;
    Ok(journal_path)
}

#[cfg(feature = "record-store")]
#[test]
fn record_store_chooser_and_hot_journal_refusal_work_through_the_c_abi() -> TestResult {
    use rightkit_vault_provider_ffi::RkvpChooserRequest;
    use zeroize::Zeroizing;

    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Err(err) = std::fs::remove_dir_all(&self.0) {
                eprintln!("abi test cleanup failed: {}", err.kind());
            }
        }
    }

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let folder = Cleanup(std::env::temp_dir().join(format!(
        "rkvp-abi-record-store-{}-{nanos}",
        std::process::id()
    )));
    std::fs::create_dir_all(&folder.0)?;
    let vault_file = folder.0.join("example.vault");
    let index_file = folder.0.join("chooser.sqlite");
    let index_key = [0x6bu8; 32];
    let secret = ["synthetic", "record", "store", "1"].join("-");

    let mut vault =
        Vault::create_record_store(&vault_file, &secret, "Personal", KdfParams::minimum())?;
    let collection = vault
        .collections()?
        .first()
        .map(|c| c.id.clone())
        .ok_or("no collection")?;
    vault.attach_web_chooser_index(index_file.clone(), Zeroizing::new(index_key));
    vault.rebuild_web_chooser_index()?;

    let mut login_one = ItemDraft {
        id: None,
        collection: collection.clone(),
        kind: ItemKind::Login,
        title: "Example One".to_string(),
        username: Some("alice@example.com".to_string()),
        origins: vec!["https://example.com".to_string()],
        fields: Default::default(),
        secrets: Default::default(),
        meta: None,
        keep_history: true,
    };
    let _prev = login_one.secrets.insert(
        layout().login_password_field,
        SecretString::new(secret.clone()),
    );
    let record_one_id = vault.save(login_one, 1_700_000_000)?.id;

    let mut login_two = ItemDraft {
        id: None,
        collection,
        kind: ItemKind::Login,
        title: "Example Two".to_string(),
        username: Some("bob@example.org".to_string()),
        origins: vec!["https://other.example.org".to_string()],
        fields: Default::default(),
        secrets: Default::default(),
        meta: None,
        keep_history: true,
    };
    let _prev = login_two.secrets.insert(
        layout().login_password_field,
        SecretString::new(["synthetic", "other", "pass"].join("-")),
    );
    let _record_two = vault.save(login_two, 1_700_000_001)?;
    let root = Zeroizing::new(*vault.export_root_key()?.expose());
    drop(vault);

    let c_vault = CString::new(vault_file.to_str().ok_or("non-utf8 vault path")?)?;
    let c_index = CString::new(index_file.to_str().ok_or("non-utf8 index path")?)?;
    let c_origin = CString::new("https://example.com")?;
    let c_other = CString::new("https://other.example.org")?;
    let c_record_one = CString::new(record_one_id.as_str())?;
    let c_user = CString::new("alice@example.com")?;
    let request = RkvpChooserRequest {
        vault_path: c_vault.as_ptr(),
        index_path: c_index.as_ptr(),
        root_key: root.as_ptr(),
        root_key_len: root.len(),
        index_key: index_key.as_ptr(),
        index_key_len: index_key.len(),
        service_url: c_origin.as_ptr(),
    };

    let mut out = empty();
    // SAFETY: request and its pointed strings/buffers outlive the call; out is writable.
    let status = unsafe { rkvp_password_candidates_at(&request, &mut out) };
    assert_eq!(status, Status::Ok.code());
    assert!(!out.data.is_null() && out.len > 0);
    // SAFETY: out was populated by the library and has not been freed.
    let raw_candidates = unsafe { std::slice::from_raw_parts(out.data, out.len) };
    let candidates_text = std::str::from_utf8(raw_candidates)?;
    assert!(!candidates_text.contains(secret.as_str()));
    let candidates: serde_json::Value = serde_json::from_str(candidates_text)?;
    // SAFETY: out was allocated by this library and has not been freed.
    unsafe { rkvp_buffer_free(&mut out) };
    assert_eq!(
        candidates
            .get("passwords")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(
        candidates
            .pointer("/passwords/0/record_id")
            .and_then(serde_json::Value::as_str),
        Some(record_one_id.as_str())
    );

    // SAFETY: every C string and key slice outlives the call; out is writable.
    let status = unsafe {
        rkvp_password_fill_at(
            c_vault.as_ptr(),
            root.as_ptr(),
            root.len(),
            c_record_one.as_ptr(),
            c_origin.as_ptr(),
            c_user.as_ptr(),
            &mut out,
        )
    };
    assert_eq!(status, Status::Ok.code());
    // SAFETY: out was populated by the library and has not been freed.
    let fill_reply = serde_json::from_slice::<serde_json::Value>(unsafe {
        std::slice::from_raw_parts(out.data, out.len)
    });
    // SAFETY: out was allocated by this library and has not been freed.
    unsafe { rkvp_buffer_free(&mut out) };
    assert!(
        fill_reply?
            .get("password")
            .and_then(serde_json::Value::as_str)
            == Some(secret.as_str())
    );

    // Wrong origin is refused before releasing any secret.
    // SAFETY: every C string and key slice outlives the call; out is writable.
    let status = unsafe {
        rkvp_password_fill_at(
            c_vault.as_ptr(),
            root.as_ptr(),
            root.len(),
            c_record_one.as_ptr(),
            c_other.as_ptr(),
            c_user.as_ptr(),
            &mut out,
        )
    };
    assert_eq!(status, Status::OriginMismatch.code());
    assert!(out.data.is_null() && out.len == 0);

    // Missing path fails closed with NotFound and creates no file.
    let missing_file = folder.0.join("missing.vault");
    let c_missing = CString::new(missing_file.to_str().ok_or("non-utf8 missing path")?)?;
    // SAFETY: every C string and key slice outlives the call; out is writable.
    let status = unsafe {
        rkvp_password_fill_at(
            c_missing.as_ptr(),
            root.as_ptr(),
            root.len(),
            c_record_one.as_ptr(),
            c_origin.as_ptr(),
            c_user.as_ptr(),
            &mut out,
        )
    };
    assert_eq!(status, Status::NotFound.code());
    assert!(!missing_file.exists());

    // Hot DELETE rollback journal forces every provider C ABI entrypoint to fail closed with
    // RecoveryRequired (13) without mutating the database or its journal.
    let db_before = std::fs::read(&vault_file)?;
    let journal_path = write_hot_rollback_journal(&vault_file)?;
    let journal_before = std::fs::read(&journal_path)?;

    assert_eq!(
        // SAFETY: request and out meet the ABI contracts.
        unsafe { rkvp_password_candidates_at(&request, &mut out) },
        Status::RecoveryRequired.code()
    );
    assert!(out.data.is_null() && out.len == 0);

    assert_eq!(
        // SAFETY: all input strings, key bytes, and out meet the ABI contracts.
        unsafe {
            rkvp_password_fill_at(
                c_vault.as_ptr(),
                root.as_ptr(),
                root.len(),
                c_record_one.as_ptr(),
                c_origin.as_ptr(),
                c_user.as_ptr(),
                &mut out,
            )
        },
        Status::RecoveryRequired.code()
    );
    assert!(out.data.is_null() && out.len == 0);

    let mut handle: *mut RkvpVault = std::ptr::null_mut();
    assert_eq!(
        // SAFETY: path, root, and handle meet the ABI contracts.
        unsafe { rkvp_vault_open(c_vault.as_ptr(), root.as_ptr(), root.len(), &mut handle) },
        Status::RecoveryRequired.code()
    );
    assert!(handle.is_null());

    assert_eq!(std::fs::read(&vault_file)?, db_before);
    assert_eq!(std::fs::read(&journal_path)?, journal_before);

    // Owner open recovers the hot journal; subsequent C ABI calls succeed again.
    let recovered = Vault::open_owner(&vault_file)?;
    drop(recovered);
    assert!(!journal_path.exists());

    assert_eq!(
        // SAFETY: request and out meet the ABI contracts.
        unsafe { rkvp_password_candidates_at(&request, &mut out) },
        Status::Ok.code()
    );
    assert!(!out.data.is_null() && out.len > 0);
    // SAFETY: out was allocated by this library and has not been freed.
    unsafe { rkvp_buffer_free(&mut out) };
    Ok(())
}
