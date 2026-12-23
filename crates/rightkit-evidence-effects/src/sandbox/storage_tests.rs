#![cfg(target_os = "macos")]

use super::*;

/// CI provisions one exclusive private directory; environment alone never
/// exempts its path, ownership, mode or ancestors from native validation.
fn ci_ipc_run_storage(path: &Path) -> Result<PathBuf, SandboxGap> {
    use std::os::unix::fs::MetadataExt;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if path.parent() != Some(Path::new("/private/tmp"))
        || !name.starts_with("li-ci.")
        || name.len() != 14
        || !name[6..].bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        return Err(ipc_error(
            "CI IPC storage must be /private/tmp/li-ci.<8 alphanumeric characters>",
        ));
    }
    let canonical = canonical_owned_path(path)?;
    let meta = std::fs::symlink_metadata(&canonical).map_err(ipc_error)?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o7777 != 0o700 {
        return Err(ipc_error(
            "CI IPC storage must be effective-owner mode 0700",
        ));
    }
    Ok(canonical)
}

/// No arbitrary temporary fallback. CI explicitly provisions private IPC
/// storage through `RIGHTKIT_CI_IPC_STORAGE`; without it the storage tests skip.
fn ipc_run_storage() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("RIGHTKIT_CI_IPC_STORAGE")?);
    ci_ipc_run_storage(&path).ok()
}

use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::DirBuilderExt};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Option<Self> {
        static NEXT_FIXTURE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let storage = ipc_run_storage()?;
        let created = (0..32).find_map(|_| {
            let sequence = NEXT_FIXTURE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = storage.join(format!(
                "ipc-test-{}-{:x}-{:x}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                sequence
            ));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => Some(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(error) => panic!("create private storage test fixture: {error}"),
            }
        });
        Some(Self(created.expect(
            "unable to allocate unique private storage test fixture",
        )))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ci_storage_requires_private_canonical_owned_root() {
    use std::os::unix::fs::PermissionsExt;
    struct CiStorage(PathBuf);
    impl Drop for CiStorage {
        fn drop(&mut self) {
            // Retained namespaces must survive even fixture teardown.
            let _ = fs::remove_dir(&self.0);
        }
    }
    let seed = format!("{}:{:?}", std::process::id(), std::time::SystemTime::now());
    let suffix = hex::encode(Sha256::digest(seed.as_bytes()));
    let path = PathBuf::from(format!("/private/tmp/li-ci.{}", &suffix[..8]));
    fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
    let storage = CiStorage(path);
    assert_eq!(ci_ipc_run_storage(&storage.0).unwrap(), storage.0);
    let namespace = storage.0.join("li-0123456789abcdef");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&namespace)
        .unwrap();
    assert!(
        ci_ipc_run_storage(&namespace).is_err(),
        "must be a direct /private/tmp child"
    );
    assert!(
        fs::remove_dir(&storage.0).is_err(),
        "nonempty storage must be retained"
    );
    fs::remove_dir(&namespace).unwrap();
    fs::set_permissions(&storage.0, fs::Permissions::from_mode(0o750)).unwrap();
    assert!(ci_ipc_run_storage(&storage.0).is_err());
    fs::set_permissions(&storage.0, fs::Permissions::from_mode(0o700)).unwrap();
    let alias = storage
        .0
        .with_file_name(format!("li-ci.{}", &suffix[8..16]));
    std::os::unix::fs::symlink(&storage.0, &alias).unwrap();
    let rejected_alias = ci_ipc_run_storage(&alias);
    fs::remove_file(&alias).unwrap();
    assert!(rejected_alias.is_err());
    assert!(ci_ipc_run_storage(Path::new("/private/tmp/not-ci-root")).is_err());
    assert!(ci_ipc_run_storage(Path::new("/tmp/li-ci.12345678")).is_err());
    let path = storage.0.clone();
    drop(storage);
    assert!(!path.exists(), "empty fixture storage must be removed");
}

#[test]
fn native_acl_controls_empty_allow_deny_and_lookup_failure() {
    use std::{
        ffi::{c_char, c_int, c_void, CString},
        os::unix::ffi::OsStrExt,
    };
    unsafe extern "C" {
        fn acl_from_text(text: *const c_char) -> *mut c_void;
        fn acl_set_file(path: *const c_char, kind: c_int, acl: *mut c_void) -> c_int;
        fn acl_free(acl: *mut c_void) -> c_int;
        fn filesec_init() -> *mut c_void;
        fn filesec_free(filesec: *mut c_void);
        fn filesec_set_property(
            filesec: *mut c_void,
            property: c_int,
            value: *const c_void,
        ) -> c_int;
        fn chmodx_np(path: *const c_char, filesec: *mut c_void) -> c_int;
    }
    let Some(fixture) = Fixture::new() else {
        println!("SKIP: RIGHTKIT_CI_IPC_STORAGE is not provisioned");
        return;
    };
    let path = fixture.0.join("acl-control");
    fs::create_dir(&path).unwrap();
    let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
    // Native removal creates an explicit absent-ACL control, distinct
    // from an allocated ACL containing zero entries.
    let filesec = unsafe { filesec_init() };
    assert!(!filesec.is_null());
    let configured = unsafe { filesec_set_property(filesec, 5, std::ptr::dangling::<c_void>()) };
    assert_eq!(configured, 0);
    let removed = unsafe { chmodx_np(c_path.as_ptr(), filesec) };
    let error = std::io::Error::last_os_error();
    unsafe { filesec_free(filesec) };
    assert_eq!(removed, 0, "{error}");
    require_empty_acl(&path).unwrap();
    let set = |text: String| {
        // Test-only setters on an exclusively owned disposable fixture;
        // production contains no ACL mutation API.
        let text = CString::new(text).unwrap();
        let acl = unsafe { acl_from_text(text.as_ptr()) };
        assert!(!acl.is_null(), "{}", std::io::Error::last_os_error());
        let status = unsafe { acl_set_file(c_path.as_ptr(), 0x100, acl) };
        let error = std::io::Error::last_os_error();
        assert_eq!(unsafe { acl_free(acl) }, 0);
        assert_eq!(status, 0, "{error}");
    };
    set("!#acl 1\n".into());
    require_empty_acl(&path).unwrap();
    for tag in ["allow", "deny"] {
        // Format is Apple Libc posix1e/acl_translate.c: user:uuid:name:uid:tag:permissions.
        set(format!("!#acl 1\nuser:::{}:{tag}:read\n", unsafe {
            libc::geteuid()
        }));
        assert!(
            require_empty_acl(&path).is_err(),
            "even deny-only ACL must fail closed"
        );
        let error = canonical_owned_path(&path).unwrap_err().as_str();
        assert!(error.contains("nonempty IPC ancestor ACL"), "{error}");
        assert!(error.contains(path.to_str().unwrap()), "{error}");
        set("!#acl 1\n".into());
        require_empty_acl(&path).unwrap();
    }
    assert!(matches!(
        require_empty_acl(&fixture.0.join("absent")),
        Err(SandboxGap::IpcNamespaceInvalid(_))
    ));
}
