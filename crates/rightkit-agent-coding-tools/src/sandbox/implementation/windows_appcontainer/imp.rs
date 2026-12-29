    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use rightkit_sandbox::{
        sweep_stale_appcontainer_ancestor_aces_for_owner, AncestorLeasePolicy,
        AppContainerAncestorLease,
    };
    use windows::core::{HRESULT, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, HANDLE, HLOCAL, INVALID_HANDLE_VALUE,
    };
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::Isolation::{
        CreateAppContainerProfile, DeleteAppContainerProfile,
        DeriveAppContainerSidFromAppContainerName,
    };
    use windows::Win32::Security::{FreeSid, PSID, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES};
    use windows::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
        ResumeThread, UpdateProcThreadAttribute, CREATE_NO_WINDOW, CREATE_SUSPENDED,
        CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST,
        PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, STARTF_USESTDHANDLES, STARTUPINFOEXW,
        STARTUPINFOW_FLAGS,
    };
mod profile;
#[allow(unused_imports)]
pub use profile::*;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalDrives() -> u32;
    }

    #[link(name = "userenv")]
    unsafe extern "system" {
        fn GetAppContainerFolderPath(app_container_sid: PCWSTR, folder_path: *mut PWSTR) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(value: *const c_void);
    }

    /// Append one argument using the CommandLineToArgvW quoting rules.
    ///
    /// Quoting every argument unconditionally is wrong: `cmd.exe` reads a quoted
    /// `"/c"` as a file name rather than a switch, so the child starts and then
    /// immediately fails. Quote only when the argument is empty or contains
    /// whitespace or a quote, and double any backslashes that precede a quote.
    fn append_quoted_arg(out: &mut String, arg: &str) {
        let needs_quotes = arg.is_empty() || arg.contains([' ', '\t', '"']);
        if !needs_quotes {
            out.push_str(arg);
            return;
        }
        out.push('"');
        let mut backslashes = 0usize;
        for c in arg.chars() {
            match c {
                '\\' => {
                    backslashes += 1;
                    out.push('\\');
                }
                '"' => {
                    // Escape the quote and every backslash that runs into it.
                    for _ in 0..=backslashes {
                        out.push('\\');
                    }
                    backslashes = 0;
                    out.push('"');
                }
                _ => {
                    backslashes = 0;
                    out.push(c);
                }
            }
        }
        // Trailing backslashes would otherwise escape the closing quote.
        for _ in 0..backslashes {
            out.push('\\');
        }
        out.push('"');
    }

    fn wide(value: &str) -> Vec<u16> {
        OsStr::new(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// Copy the user's global git config into the container profile folder.
    /// Best effort: a missing or unreadable source leaves git config-less.
    fn mirror_global_git_config(profile_folder: &Path) {
        let source = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|home| PathBuf::from(home).join(".gitconfig"));
        let target = profile_folder.join(".gitconfig");
        match source.and_then(|source| std::fs::read(source).ok()) {
            Some(bytes) => {
                if std::fs::read(&target).ok().as_deref() != Some(bytes.as_slice()) {
                    if let Err(error) = std::fs::write(&target, bytes) {
                        tracing::warn!(path = %target.display(), %error, "sandbox: could not mirror global git config");
                    }
                }
            }
            None => {
                let _ = std::fs::remove_file(&target);
            }
        }
    }

    fn confined_environment(
        cwd: &Path,
        profile_folder: &Path,
        extra_env: &[(String, String)],
        git_ceilings: &[PathBuf],
    ) -> Vec<u16> {
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let system_drive = Path::new(&system_root)
            .components()
            .next()
            .map(|component| component.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_else(|| "C:".into());
        let cwd_drive = cwd
            .components()
            .next()
            .map(|component| component.as_os_str().to_string_lossy().into_owned())
            .filter(|drive| drive.ends_with(':'))
            .unwrap_or_else(|| system_drive.clone());
        let system32 = Path::new(&system_root).join("System32");
        let cwd = cwd.display().to_string();
        let mut entries = Vec::new();
        // CreateProcess requires hidden per-drive current-directory entries
        // when a custom environment block is supplied. Preserve every logical
        // drive, using requested cwd for its drive and a root for others.
        let logical_drives = unsafe { GetLogicalDrives() };
        for index in 0..26 {
            if logical_drives & (1 << index) == 0 {
                continue;
            }
            let drive = format!("{}:", (b'A' + index as u8) as char);
            let value = if drive.eq_ignore_ascii_case(&cwd_drive) {
                cwd.clone()
            } else {
                format!("{drive}\\")
            };
            entries.push(format!("={drive}={value}"));
        }
        if !entries
            .iter()
            .any(|entry| entry.starts_with(&format!("={cwd_drive}=")))
        {
            entries.push(format!("={cwd_drive}={cwd}"));
        }
        entries.extend([
            format!("ComSpec={}\\cmd.exe", system32.display()),
            format!("Path={}", confined_path(&system32, &system_root)),
            format!("SystemDrive={system_drive}"),
            format!("SystemRoot={system_root}"),
            format!("LOCALAPPDATA={}", profile_folder.display()),
            format!("TEMP={}", profile_folder.join("Temp").display()),
            format!("TMP={}", profile_folder.join("Temp").display()),
            format!("windir={system_root}"),
        ]);
        // Git reads `$HOME/.gitconfig`, falling back to USERPROFILE. A traverse
        // lease on the user profile lets the confined child see that file but
        // never open it, and git then aborts every command. Point HOME at the
        // container's own profile folder and mirror the user's global config
        // there so identity and aliases still apply.
        if !extra_env
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("HOME"))
        {
            mirror_global_git_config(profile_folder);
            entries.push(format!("HOME={}", profile_folder.display()));
        }
        // Non-secret machine/user facts that command resolution and common
        // tooling depend on. PATHEXT is required for PowerShell/cmd to resolve
        // `git` to `git.exe`; secrets remain scrubbed because only this
        // allowlist (never the full parent environment) is forwarded.
        for key in [
            "USERPROFILE",
            "APPDATA",
            "HOMEDRIVE",
            "HOMEPATH",
            "PATHEXT",
            "PSModulePath",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
            "CommonProgramFiles",
            "CommonProgramFiles(x86)",
            "CommonProgramW6432",
            "ProgramData",
            "PUBLIC",
            "ALLUSERSPROFILE",
            "USERNAME",
            "USERDOMAIN",
            "COMPUTERNAME",
            "OS",
            "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE",
        ] {
            if let Some(value) = std::env::var_os(key) {
                entries.push(format!("{key}={}", value.to_string_lossy()));
            }
        }
        // Node resolves every module through realpath, which on Windows lstat()s
        // the drive root; AppContainer tokens cannot read `C:\` attributes, so
        // any confined Node child (plugins, MCP servers, hooks) dies with EPERM.
        // Keep paths as given instead. Caveat: symlinked node_modules layouts
        // (pnpm) resolve by link path under this flag.
        const NODE_SANDBOX_FLAGS: &str = "--preserve-symlinks --preserve-symlinks-main";
        let caller_node_options = extra_env
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("NODE_OPTIONS"))
            .map(|(_, value)| value.clone());
        entries.push(match caller_node_options {
            Some(value) => format!("NODE_OPTIONS={value} {NODE_SANDBOX_FLAGS}"),
            None => format!("NODE_OPTIONS={NODE_SANDBOX_FLAGS}"),
        });
        // Git stops discovery at each ceiling without statting it, so a
        // workspace under an ancestor RightKit could not lease never reaches
        // that inaccessible directory. Caller-supplied ceilings are kept.
        let caller_git_ceilings = extra_env
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("GIT_CEILING_DIRECTORIES"))
            .map(|(_, value)| value.clone());
        let ceilings: Vec<String> = git_ceilings
            .iter()
            .map(|path| path.display().to_string())
            .chain(caller_git_ceilings)
            .filter(|value| !value.is_empty())
            .collect();
        if !ceilings.is_empty() {
            // Git on Windows separates GIT_CEILING_DIRECTORIES entries with ';'.
            // The leading empty entry tells Git not to resolve the entries that
            // follow, which would otherwise stat the unleasable ancestors.
            entries.push(format!("GIT_CEILING_DIRECTORIES=;{}", ceilings.join(";")));
        }
        entries.extend(
            extra_env
                .iter()
                .filter(|(key, _)| {
                    !key.eq_ignore_ascii_case("NODE_OPTIONS")
                        && !key.eq_ignore_ascii_case("GIT_CEILING_DIRECTORIES")
                        && !key.eq_ignore_ascii_case(&super::sandbox_read_roots_env_name())
                })
                .map(|(key, value)| format!("{key}={value}")),
        );
        entries.sort_by_key(|entry| entry.to_ascii_lowercase());

        let mut block = Vec::new();
        for entry in entries {
            block.extend(OsStr::new(&entry).encode_wide());
            block.push(0);
        }
        block.push(0);
        block
    }

    /// Confined `Path`: the system directories first (so they cannot be
    /// shadowed), then the caller's effective PATH so user-installed tools such
    /// as `git` and `ping` resolve exactly as in the user's own shell.
    fn confined_path(system32: &Path, system_root: &str) -> String {
        confined_path_from(system32, system_root, std::env::var_os("PATH"))
    }

    /// Pure core of [`confined_path`]: PATH entries only name directories, so
    /// forwarding them widens no filesystem grant (ACL leases are separate).
    fn confined_path_from(
        system32: &Path,
        system_root: &str,
        inherited: Option<std::ffi::OsString>,
    ) -> String {
        let mut dirs: Vec<String> = vec![
            system32.display().to_string(),
            system_root.to_string(),
            system32.join("Wbem").display().to_string(),
            system32
                .join("WindowsPowerShell")
                .join("v1.0")
                .display()
                .to_string(),
        ];
        if let Some(inherited) = inherited {
            for dir in std::env::split_paths(&inherited) {
                let dir = dir.display().to_string();
                if dir.is_empty() || dirs.iter().any(|d| d.eq_ignore_ascii_case(&dir)) {
                    continue;
                }
                dirs.push(dir);
            }
        }
        dirs.join(";")
    }

    /// An AppContainer profile plus its SID, which together form the confinement
    /// boundary for one driver.
    pub struct AppContainerProfile {
        name: String,
        sid: PSID,
        /// Canonical workspace root this profile was prepared for. Empty until
        /// `for_workspace` completes; requested working directories are
        /// validated against it before translation onto `launch_dir`.
        workspace_root: PathBuf,
        /// The workspace alias a confined child must start beneath. Empty
        /// means the caller-supplied cwd; otherwise a junction whose ancestors
        /// the container token can read (see `ensure_workspace_alias`).
        launch_dir: PathBuf,
        /// Whether launches from this profile carry the `internetClient`
        /// capability (outbound network). Off unless a caller opts in per
        /// command; the profile SID itself never changes.
        network: bool,
        /// ACL grants made for this profile's commands. Revoked when the
        /// profile and every process spawned from it are gone.
        leases: std::sync::Arc<LeaseSet>,
    }

    const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
    const SE_FILE_OBJECT: u32 = 1;
    const GRANT_ACCESS: i32 = 1;
    const SET_ACCESS: i32 = 2;
    const REVOKE_ACCESS: i32 = 4;
    /// `SE_GROUP_ENABLED` — attribute for a capability SID in the token.
    const SE_GROUP_ENABLED: u32 = 0x0000_0004;
    /// Well-known `internetClient` capability SID: outbound network for an
    /// AppContainer (no inbound, no private-network/LAN servers).
    const INTERNET_CLIENT_CAPABILITY_SID: &str = "S-1-15-3-1";
    const NO_MULTIPLE_TRUSTEE: i32 = 0;
    const TRUSTEE_IS_SID: i32 = 0;
    const TRUSTEE_IS_UNKNOWN: i32 = 0;
    const SUB_CONTAINERS_AND_OBJECTS_INHERIT: u32 = 0x3;
    const FILE_GENERIC_READ: u32 = 0x0012_0089;
    const FILE_GENERIC_WRITE: u32 = 0x0012_0116;
    const FILE_GENERIC_EXECUTE: u32 = 0x0012_00a0;
    const DELETE: u32 = 0x0001_0000;
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const GENERIC_WRITE_ACCESS: u32 = 0x4000_0000;
    const OPEN_EXISTING_CREATION: u32 = 3;
    const ACL_REVISION: u8 = 2;
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0x0;
    const OBJECT_INHERIT_ACE: u8 = 0x1;
    const CONTAINER_INHERIT_ACE: u8 = 0x2;
    const NO_PROPAGATE_INHERIT_ACE: u8 = 0x4;
    const INHERIT_ONLY_ACE: u8 = 0x8;

    #[repr(C)]
    struct TrusteeW {
        multiple_trustee: *mut TrusteeW,
        multiple_trustee_operation: i32,
        trustee_form: i32,
        trustee_type: i32,
        name: *mut u16,
    }

    #[repr(C)]
    struct ExplicitAccessW {
        access_permissions: u32,
        access_mode: i32,
        inheritance: u32,
        trustee: TrusteeW,
    }

    /// Win32 `ACL` header — the descriptor-borrowed DACL layout walked when
    /// deciding whether a grant is already present.
    #[repr(C)]
    struct Acl {
        acl_revision: u8,
        _sbz1: u8,
        acl_size: u16,
        ace_count: u16,
        _sbz2: u16,
    }

    /// Win32 `ACCESS_ALLOWED_ACE`; `sid_start` is the first DWORD of the
    /// variable-length SID stored inline at the ACE tail.
    #[repr(C)]
    struct AccessAllowedAce {
        header: AceHeader,
        mask: u32,
        sid_start: u32,
    }

    /// Win32 `ACE_HEADER` — the leading bytes every ACE in an ACL shares.
    #[repr(C)]
    struct AceHeader {
        ace_type: u8,
        ace_flags: u8,
        ace_size: u16,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn GetAce(acl: *mut c_void, index: u32, ace: *mut *mut c_void) -> i32;
        fn EqualSid(sid1: *mut c_void, sid2: *mut c_void) -> i32;
        fn GetNamedSecurityInfoW(
            path: *mut u16,
            object_type: u32,
            information: u32,
            owner: *mut *mut c_void,
            group: *mut *mut c_void,
            dacl: *mut *mut c_void,
            sacl: *mut *mut c_void,
            descriptor: *mut *mut c_void,
        ) -> u32;
        fn SetEntriesInAclW(
            count: u32,
            entries: *mut ExplicitAccessW,
            old_acl: *mut c_void,
            new_acl: *mut *mut c_void,
        ) -> u32;
        fn ConvertStringSidToSidW(string_sid: *const u16, sid: *mut PSID) -> i32;
        fn InitializeSecurityDescriptor(descriptor: *mut c_void, revision: u32) -> i32;
        fn SetSecurityDescriptorDacl(
            descriptor: *mut c_void,
            present: i32,
            dacl: *mut c_void,
            defaulted: i32,
        ) -> i32;
        fn SetFileSecurityW(path: *const u16, information: u32, descriptor: *mut c_void) -> i32;
        fn SetNamedSecurityInfoW(
            path: *mut u16,
            object_type: u32,
            information: u32,
            owner: *mut c_void,
            group: *mut c_void,
            dacl: *mut c_void,
            sacl: *mut c_void,
        ) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
        fn CreateFileW(
            name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security: *const c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn DeviceIoControl(
            device: *mut c_void,
            control_code: u32,
            in_buffer: *const c_void,
            in_buffer_size: u32,
            out_buffer: *mut c_void,
            out_buffer_size: u32,
            bytes_returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }

    /// `SetNamedSecurityInfoW` performs a read-modify-write of the DACL, so
    /// concurrent grants in this process must serialize or they silently
    /// lose each other's ACEs.
    static ACL_GRANT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Noninheriting grants must update only the object itself.
    /// SetNamedSecurityInfoW propagates the directory's inherited ACLs through
    /// existing descendants even for a non-inheriting ACE. On a repository or
    /// drive ancestor that walks unrelated trees before the first Git/provider
    /// call, and repeats on revocation. SetFileSecurityW does not propagate.
    /// Inheriting workspace/image grants still use the propagating API.
    unsafe fn write_path_dacl(path: *mut u16, dacl: *mut c_void, inheritance: u32) -> u32 {
        if inheritance != 0 {
            return unsafe {
                SetNamedSecurityInfoW(
                    path,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    dacl,
                    std::ptr::null_mut(),
                )
            };
        }
        // SECURITY_DESCRIPTOR is pointer-aligned absolute descriptor storage;
        // InitializeSecurityDescriptor initializes its revision/control fields.
        let mut descriptor = windows::Win32::Security::SECURITY_DESCRIPTOR::default();
        let descriptor = std::ptr::from_mut(&mut descriptor).cast::<c_void>();
        // SAFETY: descriptor owns correctly sized/aligned storage; path is
        // NUL-terminated & dacl stays allocated through the synchronous write.
        unsafe {
            if InitializeSecurityDescriptor(descriptor, 1) == 0
                || SetSecurityDescriptorDacl(descriptor, 1, dacl, 0) == 0
                || SetFileSecurityW(path, DACL_SECURITY_INFORMATION, descriptor) == 0
            {
                return windows::Win32::Foundation::GetLastError().0;
            }
        }
        0
    }

    /// The outcome of one `apply_sid_path_grant` call. Callers ignore the
    /// payload; returning it lets tests prove whether the DACL was rewritten
    /// without a process-global counter that would race across parallel
    /// tests.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum GrantWrite {
        /// The request was merged and `SetNamedSecurityInfoW` rewrote the
        /// object's DACL.
        Written,
        /// The live DACL already covered the request — no merge ran and no
        /// tree-wide inheritance propagation was paid for.
        Skipped,
    }

    /// `S-1-15-2-1` — ALL APPLICATION PACKAGES. Every lowbox token satisfies
    /// this SID, so one grant covers every workspace container while the
    /// leaf workspace DACL stays the access boundary. A single well-known
    /// ACE also keeps concurrent preparations across processes merging the
    /// same ACE instead of losing each other's per-container ACEs.
    fn app_packages_sid() -> std::io::Result<PSID> {
        let wide: Vec<u16> = "S-1-15-2-1".encode_utf16().chain(Some(0)).collect();
        let mut sid = PSID(std::ptr::null_mut());
        // SAFETY: `wide` is NUL-terminated and `sid` is a valid out-pointer;
        // a successful result is a LocalAlloc buffer the caller frees.
        if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(sid)
    }

    /// Whether an allow ACE's flag/mask pair already grants everything a
    /// request for `permissions` with `inheritance` would produce.
    ///
    /// The ACE must reach the object itself (no `INHERIT_ONLY`), hold every
    /// requested permission bit, and propagate at least as deep as
    /// requested — a `NO_PROPAGATE` ACE stops at immediate children and can
    /// never cover an unbounded propagation request. Anything narrower still
    /// takes the merge path so a grant is never silently weakened.
    fn ace_covers_grant(ace_flags: u8, ace_mask: u32, permissions: u32, inheritance: u32) -> bool {
        if ace_flags & INHERIT_ONLY_ACE != 0 {
            return false;
        }
        if ace_mask & permissions != permissions {
            return false;
        }
        let scope = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
        let requested_scope = (inheritance as u8) & scope;
        if ace_flags & scope & requested_scope != requested_scope {
            return false;
        }
        requested_scope == 0
            || (inheritance as u8) & NO_PROPAGATE_INHERIT_ACE != 0
            || ace_flags & NO_PROPAGATE_INHERIT_ACE == 0
    }

    /// Scan `dacl` — borrowed from a live `GetNamedSecurityInfoW` security
    /// descriptor — for an allow ACE that already covers a grant of
    /// `permissions`/`inheritance` to `sid`.
    ///
    /// SAFETY: `dacl` must be null or point at a valid DACL inside a
    /// security descriptor that outlives the call; `sid` must be a valid
    /// SID.
    unsafe fn dacl_covers_grant(
        dacl: *mut c_void,
        sid: PSID,
        permissions: u32,
        inheritance: u32,
    ) -> bool {
        if dacl.is_null() {
            return false;
        }
        // SAFETY: dacl points at the ACL inside the caller's live
        // descriptor; only the fixed header is read here.
        let (revision, acl_size, ace_count) = unsafe {
            let acl = dacl as *const Acl;
            ((*acl).acl_revision, (*acl).acl_size, (*acl).ace_count)
        };
        // Only the standard ACL layout is walked — anything else falls back
        // to the merge path.
        if revision != ACL_REVISION {
            return false;
        }
        for index in 0..u32::from(ace_count) {
            let mut ace: *mut c_void = std::ptr::null_mut();
            // SAFETY: index stays below AceCount and ace is a valid
            // out-pointer; the returned pointer borrows from the ACL.
            if unsafe { GetAce(dacl, index, &mut ace) } == 0 || ace.is_null() {
                continue;
            }
            // The ACE must lie inside the ACL before its bytes are trusted.
            let offset = (ace as usize).wrapping_sub(dacl as usize);
            if offset >= usize::from(acl_size) {
                continue;
            }
            // SAFETY: ace is DWORD-aligned inside the kernel-produced DACL,
            // which stores every ACE contiguously, so the fixed
            // ACCESS_ALLOWED_ACE prefix is readable before its fields are
            // trusted.
            let allowed = unsafe { &*(ace as *const AccessAllowedAce) };
            if allowed.header.ace_type != ACCESS_ALLOWED_ACE_TYPE
                || usize::from(allowed.header.ace_size) < std::mem::size_of::<AccessAllowedAce>()
                || offset + usize::from(allowed.header.ace_size) > usize::from(acl_size)
            {
                continue;
            }
            if !ace_covers_grant(
                allowed.header.ace_flags,
                allowed.mask,
                permissions,
                inheritance,
            ) {
                continue;
            }
            // SAFETY: the ACE is ACCESS_ALLOWED and spans at least the
            // inline SID start inside the ACL; `sid` is a live SID. Both
            // are valid EqualSid operands.
            if unsafe { EqualSid(&allowed.sid_start as *const u32 as *mut c_void, sid.0) } != 0 {
                return true;
            }
        }
        false
    }

    /// Merge one allow ACE for `sid` into `path`'s DACL — unless the live
    /// DACL already covers the request, in which case nothing is written.
    ///
    /// The skip matters on the confined-spawn hot path: `for_workspace` and
    /// `prepare_launch` re-grant the same roots for every launch, and an
    /// unconditional `SetNamedSecurityInfoW` propagates the descriptor
    /// across the entire workspace and toolchain trees each time. The
    /// descriptor is re-read on every call — never cached — so a skip only
    /// ever reflects current kernel state, and any request the stored ACEs
    /// do not fully cover still merges and propagates exactly as before.
    fn apply_sid_path_grant(
        path: &Path,
        sid: PSID,
        permissions: u32,
        inheritance: u32,
    ) -> std::io::Result<GrantWrite> {
        let _grant_guard = ACL_GRANT_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            let mut old_dacl = std::ptr::null_mut();
            let mut descriptor = std::ptr::null_mut();
            let get_result = GetNamedSecurityInfoW(
                wide_path.as_mut_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut old_dacl,
                std::ptr::null_mut(),
                &mut descriptor,
            );
            if get_result != 0 {
                return Err(std::io::Error::from_raw_os_error(get_result as i32));
            }

            if dacl_covers_grant(old_dacl, sid, permissions, inheritance) {
                let _ = LocalFree(descriptor);
                return Ok(GrantWrite::Skipped);
            }

            let mut entry = ExplicitAccessW {
                access_permissions: permissions,
                access_mode: GRANT_ACCESS,
                inheritance,
                trustee: TrusteeW {
                    multiple_trustee: std::ptr::null_mut(),
                    multiple_trustee_operation: NO_MULTIPLE_TRUSTEE,
                    trustee_form: TRUSTEE_IS_SID,
                    trustee_type: TRUSTEE_IS_UNKNOWN,
                    name: sid.0.cast(),
                },
            };
            let mut new_dacl = std::ptr::null_mut();
            let merge_result = SetEntriesInAclW(1, &mut entry, old_dacl, &mut new_dacl);
            if merge_result != 0 {
                let _ = LocalFree(descriptor);
                return Err(std::io::Error::from_raw_os_error(merge_result as i32));
            }

            let set_result = write_path_dacl(wide_path.as_mut_ptr(), new_dacl, inheritance);
            let _ = LocalFree(new_dacl);
            let _ = LocalFree(descriptor);
            if set_result != 0 {
                return Err(std::io::Error::from_raw_os_error(set_result as i32));
            }
        }
        Ok(GrantWrite::Written)
    }

    /// Prefix an I/O error with the failing step, preserving its kind and
    /// raw OS code text so launch refusals name the exact operation.
    fn step_error(step: impl std::fmt::Display, error: std::io::Error) -> std::io::Error {
        std::io::Error::new(error.kind(), format!("{step}: {error}"))
    }

    /// Strip the `\\?\` verbatim prefix `canonicalize` adds; ACL APIs and
    /// junction targets want plain drive-letter spellings.
    fn plain_path(path: &Path) -> PathBuf {
        let text = path.to_string_lossy();
        match text.strip_prefix("\\\\?\\") {
            Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
            _ => path.to_path_buf(),
        }
    }

    /// Whether `path` already carries an ACE for `sid` that grants write
    /// access — a stale over-broad grant (for example a leftover Modify ACE)
    /// that a read-only request must not inherit.
    fn path_has_write_grant(path: &Path, sid: PSID) -> bool {
        path_dacl_grants(path, sid, FILE_GENERIC_WRITE)
    }

    /// Whether ALL APPLICATION PACKAGES already holds read/execute on `path`
    /// itself, so every AppContainer can load an image from it without a
    /// per-profile lease (Program Files, for example, whose DACL the user
    /// cannot change).
    fn app_packages_can_read_execute(path: &Path) -> bool {
        let Ok(sid) = app_packages_sid() else {
            return false;
        };
        let covered = path_dacl_grants(path, sid, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE);
        // SAFETY: app_packages_sid returns a LocalAlloc SID owned here.
        unsafe { LocalFree(sid.0) };
        covered
    }

    fn path_dacl_grants(path: &Path, sid: PSID, permissions: u32) -> bool {
        let mut wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: wide_path is NUL-terminated; out-pointers are valid; the
        // descriptor is freed after the borrowed DACL is inspected.
        unsafe {
            let mut dacl = std::ptr::null_mut();
            let mut descriptor = std::ptr::null_mut();
            if GetNamedSecurityInfoW(
                wide_path.as_mut_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut descriptor,
            ) != 0
            {
                return false;
            }
            let covered = dacl_covers_grant(dacl, sid, permissions, 0);
            let _ = LocalFree(descriptor);
            covered
        }
    }

    fn grant_sid_path_access(path: &Path, sid: PSID, writable: bool) -> std::io::Result<()> {
        let permissions = if writable {
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE
        } else {
            FILE_GENERIC_READ | FILE_GENERIC_EXECUTE
        };
        let inheritance = if path.is_dir() {
            SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            0
        };
        apply_sid_path_grant(path, sid, permissions, inheritance).map(|_| ())
    }

    /// Parse a string SID. The caller frees it with `LocalFree`.
    fn sid_from_string(text: &str) -> std::io::Result<PSID> {
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let mut sid = PSID(std::ptr::null_mut());
        // SAFETY: `wide` is NUL-terminated and `sid` is a valid out-pointer;
        // success yields a LocalAlloc buffer the caller frees.
        if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(sid)
    }

    /// Owns SIDs allocated by `ConvertStringSidToSidW` for the duration of a
    /// launch (capability SIDs referenced by the attribute list).
    struct OwnedSids(Vec<PSID>);

    impl Drop for OwnedSids {
        fn drop(&mut self) {
            for sid in self.0.drain(..) {
                // SAFETY: each SID came from ConvertStringSidToSidW and is
                // freed exactly once here.
                unsafe { LocalFree(sid.0) };
            }
        }
    }

    /// Token capabilities for one launch; owns the capability SIDs the
    /// `SECURITY_CAPABILITIES` structure points into. The heap buffers do not
    /// move when the set does, so the embedded pointers stay valid for its
    /// lifetime.
    pub(crate) struct CapabilitySet {
        _sids: OwnedSids,
        _attrs: Vec<SID_AND_ATTRIBUTES>,
        capabilities: SECURITY_CAPABILITIES,
    }

    impl CapabilitySet {
        /// A fresh `SECURITY_CAPABILITIES` view valid while `self` lives.
        pub(crate) fn security_capabilities(&self) -> SECURITY_CAPABILITIES {
            SECURITY_CAPABILITIES {
                AppContainerSid: self.capabilities.AppContainerSid,
                Capabilities: self.capabilities.Capabilities,
                CapabilityCount: self.capabilities.CapabilityCount,
                Reserved: 0,
            }
        }
    }

    /// Whether the directory tree under `root` holds at most `budget`
    /// entries. Bounded walk; reparse points are not followed.
    fn tree_within_budget(root: &Path, budget: usize) -> bool {
        let mut stack = vec![root.to_path_buf()];
        let mut seen = 0usize;
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                seen += 1;
                if seen > budget {
                    return false;
                }
                if let Ok(kind) = entry.file_type() {
                    if kind.is_dir() && !kind.is_symlink() {
                        stack.push(entry.path());
                    }
                }
            }
        }
        true
    }

    /// Merge one explicit entry (`REVOKE_ACCESS`) into
    /// `path`'s DACL. Unlike [`apply_sid_path_grant`] there is no coverage
    /// skip: a revoke must always rewrite so inherited copies are removed
    /// from the whole tree.
    fn apply_sid_path_entry(
        path: &Path,
        sid: PSID,
        access_mode: i32,
        permissions: u32,
        inheritance: u32,
    ) -> std::io::Result<()> {
        let _grant_guard = ACL_GRANT_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            let mut old_dacl = std::ptr::null_mut();
            let mut descriptor = std::ptr::null_mut();
            let get_result = GetNamedSecurityInfoW(
                wide_path.as_mut_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut old_dacl,
                std::ptr::null_mut(),
                &mut descriptor,
            );
            if get_result != 0 {
                return Err(std::io::Error::from_raw_os_error(get_result as i32));
            }
            let mut entry = ExplicitAccessW {
                access_permissions: permissions,
                access_mode,
                inheritance,
                trustee: TrusteeW {
                    multiple_trustee: std::ptr::null_mut(),
                    multiple_trustee_operation: NO_MULTIPLE_TRUSTEE,
                    trustee_form: TRUSTEE_IS_SID,
                    trustee_type: TRUSTEE_IS_UNKNOWN,
                    name: sid.0.cast(),
                },
            };
            let mut new_dacl = std::ptr::null_mut();
            let merge_result = SetEntriesInAclW(1, &mut entry, old_dacl, &mut new_dacl);
            if merge_result != 0 {
                let _ = LocalFree(descriptor);
                return Err(std::io::Error::from_raw_os_error(merge_result as i32));
            }
            let set_result = write_path_dacl(wide_path.as_mut_ptr(), new_dacl, inheritance);
            let _ = LocalFree(new_dacl);
            let _ = LocalFree(descriptor);
            if set_result != 0 {
                return Err(std::io::Error::from_raw_os_error(set_result as i32));
            }
        }
        Ok(())
    }

    /// Process-wide reference counts of live ACL grants. One grant may back
    /// several concurrent commands (same workspace); the ACE is revoked only
    /// when the last command using it ends.
    struct LeaseEntry {
        count: usize,
        writable: bool,
        /// Held while this process needs the ACE; other processes see it.
        mark: GrantMark,
    }

    /// The profile SID depends only on the workspace path, so several processes share one ACE (or
    /// loopback exemption). Each keeps a named mutex open while it needs it; the one that lets go
    /// last removes it. A process that dies loses its handles, and with them its marks.
    struct GrantMark(*mut c_void);

    // SAFETY: an owned kernel handle, only closed in `drop`; any thread may close a mutex handle.
    unsafe impl Send for GrantMark {}

    impl GrantMark {
        fn name(key: &str, writable: bool) -> Vec<u16> {
            let mode = if writable { "w" } else { "r" };
            let hash = workspace_hash(Path::new(key));
            wide(&format!(
                "Local\\rightkit-agent-grant-use.{hash:016x}.{mode}"
            ))
        }

        fn hold(key: &str, writable: bool) -> std::io::Result<Self> {
            let name = Self::name(key, writable);
            // SAFETY: a NUL-terminated name that outlives the call; default security attributes.
            let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self(handle))
        }

        fn held_anywhere(key: &str, writable: bool) -> bool {
            let name = Self::name(key, writable);
            // SAFETY: a NUL-terminated name that outlives the call.
            let open = unsafe { OpenMutexW(MUTEX_SYNCHRONIZE, 0, name.as_ptr()) };
            if open.is_null() {
                return false;
            }
            // SAFETY: `open` came from OpenMutexW and is closed once.
            unsafe { CloseRawHandle(open) };
            true
        }
    }

    impl Drop for GrantMark {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreateMutexW and is closed once.
            unsafe { CloseRawHandle(self.0) };
        }
    }

    /// Longest wait for another process to finish one ACL or exemption change. Rewriting the
    /// inherited entries of a large tree takes a while; a stuck process must not stop every launch.
    const GRANT_LOCK_WAIT_MS: u32 = 60_000;

    /// Owned by one thread of one process at a time, so that looking for marks and changing the
    /// ACL or exemption list happen as one step. `scope` is the folder whose ACL changes (whatever
    /// the SID, as each change rewrites the whole list), or `loopback` for the one exemption list.
    /// One name for every permission rewrite: inherited entries cross folders, so nested roots must not change at once.
    const ACL_CHANGES: &str = "acl";

    struct GrantLock(*mut c_void);

    impl GrantLock {
        fn take(scope: &str) -> std::io::Result<Self> {
            Self::take_within(scope, GRANT_LOCK_WAIT_MS)
        }

        fn take_within(scope: &str, wait_ms: u32) -> std::io::Result<Self> {
            let hash = workspace_hash(Path::new(scope));
            let name = wide(&format!("Local\\rightkit-agent-grant-change.{hash:016x}"));
            // SAFETY: a NUL-terminated name that outlives the call; default security attributes.
            let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: `handle` is the live mutex above. An abandoned mutex is owned too.
            let error = match unsafe { WaitRawHandle(handle, wait_ms) } {
                // WAIT_OBJECT_0, WAIT_ABANDONED
                0 | 0x80 => return Ok(Self(handle)),
                // WAIT_FAILED
                u32::MAX => std::io::Error::last_os_error(),
                _ => std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "another process is still changing this sandbox access",
                ),
            };
            // SAFETY: closed once; it was never owned.
            unsafe { CloseRawHandle(handle) };
            Err(error)
        }
    }

    impl Drop for GrantLock {
        fn drop(&mut self) {
            // SAFETY: this thread owns the mutex since `take`; released and closed once.
            unsafe {
                ReleaseRawMutex(self.0);
                CloseRawHandle(self.0);
            }
        }
    }

    type LeaseMap = std::collections::HashMap<String, LeaseEntry>;

    fn lease_registry() -> &'static std::sync::Mutex<LeaseMap> {
        static REGISTRY: std::sync::OnceLock<std::sync::Mutex<LeaseMap>> =
            std::sync::OnceLock::new();
        REGISTRY.get_or_init(Default::default)
    }

    /// One per-command allow ACL entry for a container SID (a grant on a
    /// workspace/tool folder/approved path). Dropping the last lease on a key
    /// revokes the entry, so grants no longer outlive the command that needed
    /// them. No DENY entry is ever written: a lowbox token is checked in a
    /// second pass that honours only allow entries for its container SID,
    /// capability SIDs and ALL APPLICATION PACKAGES, so a DENY ACE is inert
    /// against an AppContainer process (RightKit #887). A protected secret
    /// inside a grant is refused instead (`refuse_protected_secrets_within`).
    pub(crate) struct GrantLease {
        key: String,
        writable: bool,
        sid_text: String,
        path: PathBuf,
    }

    fn lease_key(sid_text: &str, path: &Path) -> String {
        format!("allow|{sid_text}|{}", lease_path_key(path))
    }

    /// Fail closed when `granted_root` is, or contains, a protected secret
    /// location (`.ssh`, cloud credentials, browser profiles, ...). Called
    /// before any ACE is written for the root.
    fn refuse_protected_secrets_within(granted_root: &Path) -> std::io::Result<()> {
        let protected = crate::sandbox::secret_paths_within(granted_root);
        if protected.is_empty() && !crate::sandbox::path_is_protected_secret(granted_root) {
            return Ok(());
        }
        let listed = protected
            .iter()
            .take(3)
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "{} holds a protected location ({listed}) and cannot be granted: a deny entry                  does not bind an AppContainer process, so the grant is refused",
                granted_root.display()
            ),
        ))
    }

    /// Case-folded, separator-normalised lease-registry key (Windows paths).
    fn lease_path_key(path: &Path) -> String {
        path.to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase()
    }

    impl GrantLease {
        fn acquire(
            sid: PSID,
            sid_text: &str,
            path: &Path,
            writable: bool,
        ) -> std::io::Result<Self> {
            let key = lease_key(sid_text, path);
            let mut registry = lease_registry()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            match registry.get_mut(&key) {
                Some(entry) => {
                    if writable && !entry.writable {
                        let _change = GrantLock::take(ACL_CHANGES)?;
                        let mark = GrantMark::hold(&key, true)?;
                        grant_sid_path_access(path, sid, writable)?;
                        entry.mark = mark;
                        entry.writable = true;
                    }
                    entry.count += 1;
                }
                None => {
                    // No live lease in any process holds a write on this key, so a
                    // write-capable ACE for this SID is stale (leaked by a
                    // crashed run): remove it before granting the narrower
                    // read/execute access.
                    let _change = GrantLock::take(ACL_CHANGES)?;
                    if !writable
                        && !GrantMark::held_anywhere(&key, true)
                        && path_has_write_grant(path, sid)
                    {
                        apply_sid_path_entry(
                            path,
                            sid,
                            REVOKE_ACCESS,
                            0,
                            if path.is_dir() {
                                SUB_CONTAINERS_AND_OBJECTS_INHERIT
                            } else {
                                0
                            },
                        )
                        .map_err(|e| {
                            step_error(format!("revoke stale write ACE on {}", path.display()), e)
                        })?;
                    }
                    let mark = GrantMark::hold(&key, writable)?;
                    grant_sid_path_access(path, sid, writable).map_err(|e| {
                        step_error(
                            format!(
                                "grant {} ACE on {}",
                                if writable { "modify" } else { "read/execute" },
                                path.display()
                            ),
                            e,
                        )
                    })?;
                    registry.insert(
                        key.clone(),
                        LeaseEntry {
                            count: 1,
                            writable,
                            mark,
                        },
                    );
                }
            }
            Ok(Self {
                key,
                writable,
                sid_text: sid_text.to_string(),
                path: path.to_path_buf(),
            })
        }
    }

    impl Drop for GrantLease {
        fn drop(&mut self) {
            let mut registry = lease_registry()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let Some(entry) = registry.get_mut(&self.key) else {
                return;
            };
            entry.count = entry.count.saturating_sub(1);
            if entry.count > 0 {
                return;
            }
            let writable = entry.writable;
            let change = GrantLock::take(ACL_CHANGES);
            // Closes this process's mark before looking for anyone else's.
            drop(registry.remove(&self.key).map(|entry| entry.mark));
            // Without the lock nothing says who else holds the grant: it stays.
            let revoked = change.and_then(|_change| {
                if GrantMark::held_anywhere(&self.key, true) {
                    return Ok(());
                }
                let readers = GrantMark::held_anywhere(&self.key, false);
                if readers && !writable {
                    return Ok(());
                }
                // Readers elsewhere keep read and execute, and lose this process's write.
                let (mode, permissions) = if readers {
                    (SET_ACCESS, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE)
                } else {
                    (REVOKE_ACCESS, 0)
                };
                let inheritance = if self.path.is_dir() {
                    SUB_CONTAINERS_AND_OBJECTS_INHERIT
                } else {
                    0
                };
                let sid = sid_from_string(&self.sid_text)?;
                let outcome = apply_sid_path_entry(&self.path, sid, mode, permissions, inheritance);
                // SAFETY: sid came from ConvertStringSidToSidW; freed once.
                unsafe { LocalFree(sid.0) };
                outcome
            });
            if let Err(error) = revoked {
                tracing::warn!(
                    path = %self.path.display(),
                    %error,
                    "sandbox: failed to revoke a per-command ACL grant"
                );
            }
        }
    }

    /// The live leases of one profile; shared with every process spawned from
    /// it so the grants live exactly as long as the longest-running command.
    #[derive(Default)]
    pub(crate) struct LeaseSet {
        items: std::sync::Mutex<Vec<GrantLease>>,
        /// Physical-ancestor traverse leases from RightKit, one per leased path.
        /// Each removes exactly its own ACEs when this set drops.
        ancestors: std::sync::Mutex<Vec<(PathBuf, AppContainerAncestorLease)>>,
        /// Deepest ancestor RightKit could not lease for each leased path, as
        /// exported to sandboxed children via `GIT_CEILING_DIRECTORIES`.
        git_ceilings: std::sync::Mutex<Vec<PathBuf>>,
        /// Loopback exemption for a network-enabled container (see
        /// [`LoopbackLease`]); empty for network-denied launches.
        loopback: std::sync::Mutex<Vec<LoopbackLease>>,
        /// Pinned read-root uses held by this profile's launches; each drop
        /// releases one user of the process-wide pinned lease.
        pins: std::sync::Mutex<Vec<PinUse>>,
        /// This set's claim on its workspace profile, so the profile can be deleted once the
        /// workspace was released and the last launch is gone. Declared last: the grants above
        /// are revoked first.
        profile_use: std::sync::Mutex<Option<ProfileUse>>,
    }

    struct PinnedEntry<T> {
        value: T,
        users: usize,
        release_requested: bool,
    }

    /// Process-wide table of shared leases keyed by grant. `acquire` builds
    /// the value once (the expensive ACL application) and later calls reuse
    /// it; the value is dropped (revoking its ACEs) only after a release
    /// request once no launch still uses it.
    pub(crate) struct PinnedTable<T> {
        entries: std::sync::Mutex<std::collections::HashMap<String, PinnedEntry<T>>>,
    }

    impl<T> Default for PinnedTable<T> {
        fn default() -> Self {
            Self {
                entries: Default::default(),
            }
        }
    }

    impl<T> PinnedTable<T> {
        pub(crate) fn acquire<R>(
            &self,
            key: &str,
            make: impl FnOnce() -> std::io::Result<T>,
            view: impl FnOnce(&T) -> R,
        ) -> std::io::Result<R> {
            let mut entries = self
                .entries
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if !entries.contains_key(key) {
                let value = make()?;
                entries.insert(
                    key.to_string(),
                    PinnedEntry {
                        value,
                        users: 0,
                        release_requested: false,
                    },
                );
            }
            let entry = entries.get_mut(key).expect("entry inserted above");
            entry.users += 1;
            entry.release_requested = false;
            Ok(view(&entry.value))
        }

        /// One launch finished with `key`; drops the value if a release was
        /// requested and this was the last user.
        pub(crate) fn release_user(&self, key: &str) {
            let dropped = {
                let mut entries = self
                    .entries
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let Some(entry) = entries.get_mut(key) else {
                    return;
                };
                entry.users = entry.users.saturating_sub(1);
                if entry.users == 0 && entry.release_requested {
                    entries.remove(key)
                } else {
                    None
                }
            };
            drop(dropped);
        }

        /// Remove every idle entry now and every busy one at its last user.
        pub(crate) fn request_release_all(&self) {
            let dropped: Vec<PinnedEntry<T>> = {
                let mut entries = self
                    .entries
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let idle: Vec<String> = entries
                    .iter()
                    .filter(|(_, entry)| entry.users == 0)
                    .map(|(key, _)| key.clone())
                    .collect();
                for entry in entries.values_mut() {
                    entry.release_requested = true;
                }
                idle.iter().filter_map(|key| entries.remove(key)).collect()
            };
            drop(dropped);
        }
    }

    fn pinned_read_roots() -> &'static PinnedTable<LeaseSet> {
        static TABLE: std::sync::OnceLock<PinnedTable<LeaseSet>> = std::sync::OnceLock::new();
        TABLE.get_or_init(Default::default)
    }

    /// One launch's use of a pinned read root.
    struct PinUse {
        key: String,
    }

    impl Drop for PinUse {
        fn drop(&mut self) {
            pinned_read_roots().release_user(&self.key);
        }
    }

    /// Revoke the pinned interpreter read-root leases (daemon shutdown or
    /// tests). Idle grants are revoked immediately; grants still used by a
    /// running command are revoked when its last launch ends.
    pub fn release_pinned_read_roots() {
        // The shared sandbox's pins (`pin_interpreter_read_roots`) hold their own ACEs on the
        // interpreter folders; drop them too. The count is not needed.
        rightkit_sandbox::PinHandle::release_all();
        pinned_read_roots().request_release_all();
    }

    /// Owner prefix of the per-workspace profiles this module creates. Only ACEs
    /// for SIDs derived from this prefix are swept as stale; live leases are kept.
    const WORKSPACE_OWNER_PREFIX: &str = "rightkit-agent.sandbox.workspace.";

    /// Keeps the typed `SandboxError` reachable through `io::Error::get_ref`, so
    /// `AncestorAccess` is never flattened into an untyped message.
    fn ancestor_io_error(error: rightkit_sandbox::SandboxError) -> std::io::Error {
        let kind = match &error {
            rightkit_sandbox::SandboxError::AncestorAccess { .. } => {
                std::io::ErrorKind::PermissionDenied
            }
            _ => std::io::ErrorKind::Other,
        };
        std::io::Error::new(kind, error)
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn GetProcessHeap() -> *mut c_void;
        fn HeapFree(heap: *mut c_void, flags: u32, memory: *mut c_void) -> i32;
    }

    /// `LOAD_LIBRARY_SEARCH_SYSTEM32` (documented value 0x00000800): resolve only from System32,
    /// never the application directory or the current directory, so a planted DLL cannot be loaded.
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

    /// `NetworkIsolation*AppContainer*` entry points, resolved at run time so
    /// the crate has no link-time dependency on `FirewallAPI.dll`.
    struct LoopbackApi {
        get: unsafe extern "system" fn(*mut u32, *mut *mut SID_AND_ATTRIBUTES) -> u32,
        set: unsafe extern "system" fn(u32, *mut SID_AND_ATTRIBUTES) -> u32,
    }

    fn loopback_api() -> std::io::Result<&'static LoopbackApi> {
        static API: std::sync::OnceLock<Result<LoopbackApi, String>> = std::sync::OnceLock::new();
        API.get_or_init(|| {
            let name = wide("FirewallAPI.dll");
            // SAFETY: `name` is NUL-terminated; the module stays loaded for
            // the life of the process.
            let module = unsafe {
                LoadLibraryExW(
                    name.as_ptr(),
                    std::ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            };
            if module.is_null() {
                return Err(format!(
                    "load FirewallAPI.dll: {}",
                    std::io::Error::last_os_error()
                ));
            }
            // SAFETY: `module` is a live module handle and every name is a
            // NUL-terminated ASCII export name.
            let (get, set) = unsafe {
                (
                    GetProcAddress(
                        module,
                        c"NetworkIsolationGetAppContainerConfig"
                            .as_ptr()
                            .cast::<u8>(),
                    ),
                    GetProcAddress(
                        module,
                        c"NetworkIsolationSetAppContainerConfig"
                            .as_ptr()
                            .cast::<u8>(),
                    ),
                )
            };
            if get.is_null() || set.is_null() {
                return Err(
                    "FirewallAPI.dll lacks the NetworkIsolation AppContainer exports".into(),
                );
            }
            // SAFETY: the exports have exactly these signatures (netfw.h).
            Ok(unsafe {
                LoopbackApi {
                    get: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "system" fn(*mut u32, *mut *mut SID_AND_ATTRIBUTES) -> u32,
                    >(get),
                    set: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "system" fn(u32, *mut SID_AND_ATTRIBUTES) -> u32,
                    >(set),
                }
            })
        })
        .as_ref()
        .map_err(|message| std::io::Error::other(message.clone()))
    }

    /// Add (`add`) or remove the container from Windows' loopback-exempt list.
    /// Windows blocks loopback for every AppContainer — `internetClient` only
    /// opens the external network — so a network-enabled command that must
    /// reach a local service needs this exemption. The list is replaced
    /// wholesale by the API, so the current list is read, merged, and written
    /// back. Writing it requires elevation; unelevated callers get
    /// `ERROR_ACCESS_DENIED` and the container simply has no loopback.
    fn update_loopback_exemption(sid: PSID, add: bool) -> std::io::Result<()> {
        let api = loopback_api()?;
        let mut count = 0u32;
        let mut list: *mut SID_AND_ATTRIBUTES = std::ptr::null_mut();
        // SAFETY: out-pointers are valid; a success result yields an
        // heap-allocated array released below with HeapFree.
        let status = unsafe { (api.get)(&mut count, &mut list) };
        if status != 0 {
            return Err(step_error(
                "read the loopback exemption list",
                std::io::Error::from_raw_os_error(status as i32),
            ));
        }
        let existing: &[SID_AND_ATTRIBUTES] = if list.is_null() || count == 0 {
            &[]
        } else {
            // SAFETY: the API returned `count` contiguous entries at `list`.
            unsafe { std::slice::from_raw_parts(list, count as usize) }
        };
        let mut merged: Vec<SID_AND_ATTRIBUTES> = Vec::with_capacity(existing.len() + 1);
        let mut present = false;
        for entry in existing {
            // SAFETY: both SIDs are valid for the duration of the call.
            if unsafe { EqualSid(entry.Sid.0, sid.0) } != 0 {
                present = true;
                if !add {
                    continue;
                }
            }
            merged.push(SID_AND_ATTRIBUTES {
                Sid: entry.Sid,
                Attributes: entry.Attributes,
            });
        }
        if add && !present {
            merged.push(SID_AND_ATTRIBUTES {
                Sid: sid,
                Attributes: 0,
            });
        }
        let result = if add == present {
            // Already in the requested state.
            Ok(())
        } else {
            // SAFETY: `merged` holds `len` valid entries whose SIDs outlive
            // this call (API-owned until freed below, or `sid`).
            let status = unsafe { (api.set)(merged.len() as u32, merged.as_mut_ptr()) };
            if status == 0 {
                Ok(())
            } else {
                Err(step_error(
                    if add {
                        "add the container to the loopback exemption list"
                    } else {
                        "remove the container from the loopback exemption list"
                    },
                    std::io::Error::from_raw_os_error(status as i32),
                ))
            }
        };
        if !list.is_null() {
            // NetworkIsolationGetAppContainerConfig allocates the array and
            // every SID on the process heap; the caller frees each with
            // HeapFree. NetworkIsolationFreeAppContainers belongs to the
            // differently shaped Enum result and corrupts the heap here.
            // SAFETY: `list` holds `count` entries from that call; each SID
            // and the array are freed exactly once, after their last use.
            unsafe {
                let heap = GetProcessHeap();
                for entry in std::slice::from_raw_parts(list, count as usize) {
                    if !entry.Sid.0.is_null() {
                        HeapFree(heap, 0, entry.Sid.0);
                    }
                }
                HeapFree(heap, 0, list.cast());
            }
        }
        result
    }

    /// Process-wide reference counts of live loopback exemptions, plus the
    /// containers whose exemption could not be established (not retried: the
    /// failure is environmental, typically a missing elevation).
    #[derive(Default)]
    struct LoopbackRegistry {
        live: std::collections::HashMap<String, (usize, GrantMark)>,
        failed: std::collections::HashSet<String>,
    }

    fn loopback_registry() -> &'static std::sync::Mutex<LoopbackRegistry> {
        static REGISTRY: std::sync::OnceLock<std::sync::Mutex<LoopbackRegistry>> =
            std::sync::OnceLock::new();
        REGISTRY.get_or_init(Default::default)
    }

    /// A loopback exemption held for the lifetime of a profile's commands and
    /// removed when the last one in any process ends, like every other grant.
    pub(crate) struct LoopbackLease {
        sid_text: String,
    }

    fn loopback_key(sid_text: &str) -> String {
        format!("loopback|{sid_text}")
    }

    impl LoopbackLease {
        fn acquire(sid: PSID, sid_text: &str) -> std::io::Result<Option<Self>> {
            let mut registry = loopback_registry()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if registry.failed.contains(sid_text) {
                return Ok(None);
            }
            if let Some((count, _)) = registry.live.get_mut(sid_text) {
                *count += 1;
                return Ok(Some(Self {
                    sid_text: sid_text.to_string(),
                }));
            }
            let _change = GrantLock::take("loopback")?;
            let mark = GrantMark::hold(&loopback_key(sid_text), false)?;
            if let Err(error) = update_loopback_exemption(sid, true) {
                registry.failed.insert(sid_text.to_string());
                return Err(error);
            }
            registry.live.insert(sid_text.to_string(), (1, mark));
            Ok(Some(Self {
                sid_text: sid_text.to_string(),
            }))
        }
    }

    impl Drop for LoopbackLease {
        fn drop(&mut self) {
            let mut registry = loopback_registry()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let Some((count, _)) = registry.live.get_mut(&self.sid_text) else {
                return;
            };
            *count = count.saturating_sub(1);
            if *count > 0 {
                return;
            }
            let change = GrantLock::take("loopback");
            drop(registry.live.remove(&self.sid_text));
            let outcome = change.and_then(|_change| {
                if GrantMark::held_anywhere(&loopback_key(&self.sid_text), false) {
                    return Ok(());
                }
                let sid = sid_from_string(&self.sid_text)?;
                let outcome = update_loopback_exemption(sid, false);
                // SAFETY: sid came from ConvertStringSidToSidW; freed once.
                unsafe { LocalFree(sid.0) };
                outcome
            });
            if let Err(error) = outcome {
                tracing::warn!(
                    "[sandbox] failed to remove the loopback exemption for {}: {error}",
                    self.sid_text
                );
            }
        }
    }

    /// Create a directory junction (mount-point reparse point) at `link`
    /// targeting `target`, without spawning `mklink`. `link` must not exist;
    /// on failure the empty directory is removed again.
    fn create_junction(link: &Path, target: &Path) -> std::io::Result<()> {
        std::fs::create_dir(link)?;
        let outcome = (|| {
            let wide_link = wide(&link.to_string_lossy());
            // SAFETY: opening the empty directory just created above, with
            // OPEN_REPARSE_POINT so the reparse write lands on the link itself.
            let handle = unsafe {
                CreateFileW(
                    wide_link.as_ptr(),
                    GENERIC_WRITE_ACCESS,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING_CREATION,
                    FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                    std::ptr::null_mut(),
                )
            };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE.0 {
                return Err(std::io::Error::last_os_error());
            }
            let result = (|| {
                // The substitute name must use the NT namespace spelling.
                let target_text = target.to_string_lossy();
                let substitute: Vec<u16> = format!("\\??\\{target_text}").encode_utf16().collect();
                let print: Vec<u16> = target_text.encode_utf16().collect();
                // REPARSE_DATA_BUFFER for a mount point:
                //   tag u32 | data-len u16 | reserved u16
                //   | subst-offset u16 | subst-len u16
                //   | print-offset u16 | print-len u16 | path buffer
                // The path buffer stores each name NUL-terminated — Windows
                // rejects a buffer whose names are packed without the
                // terminators (ERROR_INVALID_REPARSE_DATA).
                let subst_bytes = substitute.len() * 2 + 2;
                let print_bytes = print.len() * 2 + 2;
                let data_len = (8 + subst_bytes + print_bytes) as u16;
                let mut buffer = Vec::<u8>::with_capacity(8 + usize::from(data_len));
                buffer.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
                buffer.extend(data_len.to_le_bytes());
                buffer.extend(0u16.to_le_bytes());
                buffer.extend(0u16.to_le_bytes());
                buffer.extend(((substitute.len() * 2) as u16).to_le_bytes());
                buffer.extend((subst_bytes as u16).to_le_bytes());
                buffer.extend(((print.len() * 2) as u16).to_le_bytes());
                for unit in &substitute {
                    buffer.extend(unit.to_le_bytes());
                }
                buffer.extend(0u16.to_le_bytes());
                for unit in &print {
                    buffer.extend(unit.to_le_bytes());
                }
                buffer.extend(0u16.to_le_bytes());
                let mut returned = 0u32;
                // SAFETY: `handle` is a live directory handle and `buffer`
                // holds a well-formed mount-point reparse buffer.
                if unsafe {
                    DeviceIoControl(
                        handle,
                        FSCTL_SET_REPARSE_POINT,
                        buffer.as_ptr().cast(),
                        buffer.len() as u32,
                        std::ptr::null_mut(),
                        0,
                        &mut returned,
                        std::ptr::null_mut(),
                    )
                } == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            })();
            // SAFETY: handle is owned here and closed exactly once.
            unsafe {
                let _ = CloseHandle(HANDLE(handle));
            }
            result
        })();
        if outcome.is_err() {
            let _ = std::fs::remove_dir(link);
        }
        outcome
    }

    /// Root beneath which per-workspace launch junctions live. `%SystemRoot%`
    /// and `%SystemRoot%\Temp` carry `ALL APPLICATION PACKAGES` ACEs on stock
    /// Windows, so PowerShell's ancestor probe succeeds under this root even
    /// though it fails under `C:\Users`.
    fn workspace_alias_root() -> PathBuf {
        let system_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        system_root.join("Temp").join("rightkit-agent")
    }

    /// The workspace alias a confined child must start beneath to observe the
    /// workspace.
    ///
    /// PowerShell's FileSystem provider normalizes the startup directory by
    /// probing file attributes on every ancestor (the same check Microsoft
    /// documents in PowerShell issue #876). A lowbox token satisfies allow
    /// ACEs only for its container SID, ALL (RESTRICTED) APPLICATION
    /// PACKAGES, and S-1-15-3-* capability SIDs — Everyone and user groups
    /// do not help — and a workspace ancestor such as `C:\Users` carries no
    /// usable ACE while also refusing unelevated ACL changes. When any
    /// ancestor denies the probe, PowerShell silently falls back to the
    /// drive root and every relative command runs against the wrong
    /// directory.
    ///
    /// The workspace itself is already granted, so a directory junction
    /// under `%SystemRoot%\Temp\host app` — a root the token can read and
    /// the caller can write — aliases the workspace with ancestors that are
    /// all covered. The child then lands on the workspace contents while
    /// the workspace DACL keeps full confinement on every real object.
    /// The alias must be established or the launch refused: launching with
    /// the profile-rooted path would reproduce that drive-root fallback, so
    /// preparation returns an error rather than a different directory.
    fn ensure_workspace_alias(root: &Path, hash: u64) -> std::io::Result<PathBuf> {
        ensure_workspace_alias_at(&workspace_alias_root(), root, hash)
    }

    /// Ensure `base\ws-<hash>` is a junction resolving to `root`. The alias
    /// root and junction are granted to ALL APPLICATION PACKAGES — every
    /// container token can traverse them, while each workspace's own DACL
    /// remains the access boundary for real objects. Returns the verified
    /// junction.
    ///
    /// Concurrent first use races on the same link name: one caller creates
    /// it while others observe it mid-creation. Losers re-check the link
    /// until it resolves to `root`; a foreign or stale entry is removed once
    /// and recreated; a link that never settles is an error — never a
    /// different launch directory.
    fn ensure_workspace_alias_at(base: &Path, root: &Path, hash: u64) -> std::io::Result<PathBuf> {
        let sid = app_packages_sid()?;
        let outcome = settle_workspace_alias(base, root, sid, hash);
        // SAFETY: `sid` came from ConvertStringSidToSidW's LocalAlloc buffer
        // and is freed exactly once here.
        unsafe { LocalFree(sid.0) };
        outcome
    }

    fn settle_workspace_alias(
        base: &Path,
        root: &Path,
        sid: PSID,
        hash: u64,
    ) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(base)?;
        apply_sid_path_grant(
            base,
            sid,
            FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
            SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        )?;
        let link = base.join(format!("ws-{hash:016x}"));
        // Strip the verbatim prefix so the junction stores a plain
        // drive-letter target.
        let target_text = {
            let text = root.to_string_lossy();
            text.strip_prefix("\\\\?\\")
                .map(str::to_owned)
                .unwrap_or_else(|| text.into_owned())
        };
        let target = Path::new(&target_text);
        for _attempt in 0..40 {
            if link.symlink_metadata().is_ok() {
                match std::fs::read_link(&link) {
                    Ok(current)
                        if std::fs::canonicalize(&current)
                            .map(|resolved| resolved == root)
                            .unwrap_or(false) =>
                    {
                        apply_sid_path_grant(
                            &link,
                            sid,
                            FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
                            0,
                        )?;
                        return Ok(link);
                    }
                    Ok(_) => {
                        // A junction at our name pointing somewhere else:
                        // remove it and retry creation.
                        std::fs::remove_dir(&link)?;
                        continue;
                    }
                    Err(_) => {
                        // Mid-creation race (peer holds the handle with no
                        // sharing, so removal fails) or a stale plain
                        // directory: remove when possible, else wait.
                        if std::fs::remove_dir(&link).is_ok() {
                            continue;
                        }
                    }
                }
            } else {
                match create_junction(&link, target) {
                    Ok(()) => {
                        apply_sid_path_grant(
                            &link,
                            sid,
                            FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
                            0,
                        )?;
                        return Ok(link);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Err(std::io::Error::other(format!(
            "workspace launch alias {} did not settle to {}",
            link.display(),
            root.display()
        )))
    }

    /// Whether a `CreateAppContainerProfile` failure may adopt an existing
    /// profile. Kept as a pure decision so the policy is testable without
    /// calling into userenv.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum CreateDisposition {
        /// `ERROR_ALREADY_EXISTS` — the profile is registered, so deriving
        /// its SID is adoption of a real profile, not a guess.
        Adopt,
        /// Any other error — including the concurrent-creation race, which
        /// userenv reports under varying HRESULTs (`E_UNEXPECTED`,
        /// `HRESULT_FROM_WIN32(10)` observed so far). Retried briefly so the
        /// next call lands on create/adopt; if the error persists it is
        /// returned, never converted into an adopted profile — SID
        /// derivation is not a creation-readiness check.
        RetryOrFail,
    }

    fn classify_create_error(code: HRESULT) -> CreateDisposition {
        if code == HRESULT::from_win32(ERROR_ALREADY_EXISTS.0) {
            CreateDisposition::Adopt
        } else {
            CreateDisposition::RetryOrFail
        }
    }

    impl Drop for AppContainerProfile {
        fn drop(&mut self) {
            if !self.sid.is_invalid() {
                // SAFETY: sid came from CreateAppContainerProfile or
                // DeriveAppContainerSidFromAppContainerName and is freed once.
                unsafe { FreeSid(self.sid) };
            }
        }
    }

    /// A process confined to an AppContainer.
    pub struct ConfinedProcess {
        process: HANDLE,
        thread: HANDLE,
        pid: u32,
        /// Keeps the profile's ACL grants alive until this process is gone;
        /// the last drop revokes them.
        _leases: std::sync::Arc<LeaseSet>,
    }

    // SAFETY: process and thread are owned kernel handles. Windows permits
    // waiting on, terminating, and closing these handles from any thread;
    // this value is not cloned, so ownership remains exclusive.
    unsafe impl Send for ConfinedProcess {}

    impl ConfinedProcess {
        pub fn pid(&self) -> u32 {
            self.pid
        }

        pub fn handle(&self) -> HANDLE {
            self.process
        }

        /// Resume a process created suspended (see
        /// [`AppContainerProfile::spawn_confined_with_options`]).
        pub fn resume(&self) -> std::io::Result<()> {
            // SAFETY: self.thread is the live primary-thread handle returned
            // by CreateProcessW and owned by this value.
            if unsafe { ResumeThread(self.thread) } == u32::MAX {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }

        /// Wait for exit and return the exit code.
        pub fn wait(&self) -> std::io::Result<u32> {
            use windows::Win32::System::Threading::{
                GetExitCodeProcess, WaitForSingleObject, INFINITE,
            };
            // SAFETY: self.process is a live process handle owned by this value.
            unsafe { WaitForSingleObject(self.process, INFINITE) };
            let mut code = 0u32;
            // SAFETY: same handle; code is a valid out-param.
            unsafe { GetExitCodeProcess(self.process, &mut code) }
                .map_err(|error| std::io::Error::other(format!("exit code: {error}")))?;
            Ok(code)
        }
    }

    impl Drop for ConfinedProcess {
        fn drop(&mut self) {
            for handle in [self.thread, self.process] {
                if !handle.is_invalid() && handle != INVALID_HANDLE_VALUE {
                    // SAFETY: handles came from CreateProcessW; closed once.
                    let _ = unsafe { CloseHandle(handle) };
                }
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // AppContainer profile clean-up. A workspace profile (`WORKSPACE_OWNER_PREFIX` + hash of the
    // workspace root) is created or adopted on every launch and was never deleted, so one
    // registry mapping and one folder piled up per workspace ever used. With the host option
    // [`set_profile_sweep`] on, the host calls [`release_workspace_profile`] when a workspace is
    // released: the profile is deleted once nothing holds it (every launch holds a named mutex
    // for as long as its leases live, across processes of the logon session), and RightKit's own
    // sweep, `remove_unused_appcontainer_profiles`, runs once at first use and after each release.
    // Off until the host turns it on: nothing is deleted and no sweep runs.
    // -----------------------------------------------------------------------------------------

    static PROFILE_SWEEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Turn the AppContainer profile clean-up on or off for this process. Off until the host
    /// sets it.
    pub fn set_profile_sweep(enabled: bool) {
        PROFILE_SWEEP.store(enabled, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether the AppContainer profile clean-up is on.
    pub fn profile_sweep() -> bool {
        PROFILE_SWEEP.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Run RightKit's sweep of unused `rightkit.sandbox.*` profiles once, when the clean-up is on.
    /// A failure is logged and never blocks a launch. Returns `None` when the clean-up is off or
    /// the sweep failed.
    pub fn sweep_unused_profiles() -> Option<rightkit_sandbox::ProfileSweepReport> {
        if !profile_sweep() {
            return None;
        }
        match rightkit_sandbox::remove_unused_appcontainer_profiles() {
            Ok(report) => {
                tracing::debug!(
                    removed = report.removed.len(),
                    kept = report.kept.len(),
                    "sandbox: unused AppContainer profiles swept"
                );
                Some(report)
            }
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "sandbox: AppContainer profile sweep failed; continuing"
                );
                None
            }
        }
    }

    /// The first-use sweep: once per process, before the first workspace profile is prepared.
    fn sweep_unused_profiles_at_start() {
        static START: std::sync::Once = std::sync::Once::new();
        if profile_sweep() {
            START.call_once(|| {
                let _ = sweep_unused_profiles();
            });
        }
    }

    /// FNV-1a over the lower-cased UTF-16 form of the canonical workspace root; the profile and
    /// the workspace alias are named from it.
    fn workspace_hash(canonical_root: &Path) -> u64 {
        let mut hash = 0xcbf29ce484222325u64;
        for unit in canonical_root
            .to_string_lossy()
            .to_ascii_lowercase()
            .encode_utf16()
        {
            for byte in unit.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x100000001b3);
            }
        }
        hash
    }

    /// Declare a workspace released: delete its profile now when nothing holds it, otherwise when
    /// the last launch that holds it ends, then run the sweep. Call it before the workspace folder
    /// is removed (the name comes from the canonical path). A later launch for the same root
    /// takes the profile back. Does nothing while the clean-up is off.
    pub fn release_workspace_profile(workspace_root: &Path) {
        if !profile_sweep() {
            return;
        }
        let canonical_root =
            std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
        let name = format!(
            "{WORKSPACE_OWNER_PREFIX}{:016x}",
            workspace_hash(&canonical_root)
        );
        {
            let _lifecycle = profile_lifecycle()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            released_profiles()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(name.clone());
            delete_released_profile_if_unheld(&name);
        }
        let _ = sweep_unused_profiles();
    }

    /// Serializes claiming, releasing and deleting a workspace profile within this process.
    /// Lock order: this one first, then [`released_profiles`].
    fn profile_lifecycle() -> &'static std::sync::Mutex<()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        &LOCK
    }

    /// Profiles whose workspace was released and that are waiting for their last holder.
    fn released_profiles() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
        static SET: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
            std::sync::OnceLock::new();
        SET.get_or_init(Default::default)
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(
            attributes: *const c_void,
            initial_owner: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn OpenMutexW(desired_access: u32, inherit_handle: i32, name: *const u16) -> *mut c_void;
        #[link_name = "CloseHandle"]
        fn CloseRawHandle(handle: *mut c_void) -> i32;
        #[link_name = "WaitForSingleObject"]
        fn WaitRawHandle(handle: *mut c_void, milliseconds: u32) -> u32;
        #[link_name = "ReleaseMutex"]
        fn ReleaseRawMutex(handle: *mut c_void) -> i32;
    }

    /// `SYNCHRONIZE`: enough to open a mutex only to see that it exists.
    const MUTEX_SYNCHRONIZE: u32 = 0x0010_0000;

    /// The named mutex a holder keeps open for as long as it uses the workspace profile.
    fn profile_mark_name(profile: &str) -> String {
        format!("Local\\rightkit-agent-profile-use.{profile}")
    }

    /// One launch set's hold on a workspace profile: a named mutex kept open until it drops.
    pub(crate) struct ProfileUse {
        name: String,
        mark: *mut c_void,
    }

    // SAFETY: `mark` is an owned kernel handle that is only closed in `drop`; Windows permits
    // closing a mutex handle from any thread.
    unsafe impl Send for ProfileUse {}

    impl ProfileUse {
        /// Hold `profile`, when it is a workspace profile and the mark could be made. `None`
        /// otherwise, and a profile nobody could prove held is never deleted.
        fn claim(profile: &str) -> Option<Self> {
            if !profile.starts_with(WORKSPACE_OWNER_PREFIX) {
                return None;
            }
            let _lifecycle = profile_lifecycle()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let wide_mark = wide(&profile_mark_name(profile));
            // SAFETY: a NUL-terminated name that outlives the call; default security attributes.
            let mark = unsafe { CreateMutexW(std::ptr::null(), 0, wide_mark.as_ptr()) };
            if mark.is_null() {
                return None;
            }
            released_profiles()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(profile);
            Some(Self {
                name: profile.to_string(),
                mark,
            })
        }
    }

    impl Drop for ProfileUse {
        fn drop(&mut self) {
            let _lifecycle = profile_lifecycle()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            // SAFETY: `mark` came from CreateMutexW and is closed once.
            unsafe { CloseRawHandle(self.mark) };
            self.mark = std::ptr::null_mut();
            let released = released_profiles()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .contains(&self.name);
            if released && profile_sweep() {
                delete_released_profile_if_unheld(&self.name);
            }
        }
    }

    /// Delete `name` when no process holds its mark. The caller holds [`profile_lifecycle`].
    /// A mark that cannot be proven absent keeps the profile.
    fn delete_released_profile_if_unheld(name: &str) {
        let wide_mark = wide(&profile_mark_name(name));
        // SAFETY: a NUL-terminated name that outlives the call.
        let open = unsafe { OpenMutexW(MUTEX_SYNCHRONIZE, 0, wide_mark.as_ptr()) };
        if !open.is_null() {
            // Held by another launch or process: it deletes the profile when it lets go.
            // SAFETY: `open` came from OpenMutexW and is closed once.
            unsafe { CloseRawHandle(open) };
            return;
        }
        let wide_name = wide(name);
        // SAFETY: a NUL-terminated name that outlives the call.
        let deleted = unsafe { DeleteAppContainerProfile(PCWSTR(wide_name.as_ptr())) };
        released_profiles()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(name);
        match deleted {
            Ok(()) => tracing::debug!(
                profile = name,
                "sandbox: released workspace profile deleted"
            ),
            Err(error) => tracing::debug!(
                profile = name,
                error = %error,
                "sandbox: released workspace profile could not be deleted"
            ),
        }
    }

    #[cfg(test)]
    mod appcontainer_restored_tests;
