//! One running copy per signed-in user: a named mutex with an owner-only DACL, refused when
//! the existing object is not restricted to the user, and the token identity behind that check.

use std::ffi::c_void;
use windows::core::{Error, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, E_INVALIDARG,
    HANDLE, HLOCAL, LPARAM, WPARAM,
};
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows::Win32::Security::{
    EqualSid, GetAce, GetTokenInformation, IsValidSid, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER,
    ACL, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

/// Where a failure to close a handle is reported: the operation, the error and what it was for.
pub type Report = fn(&str, &Error, &str);

struct LocalAllocGuard(*mut c_void);

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is non-null and was allocated by the Win32 call this guard was
            // created for (LocalAlloc or a Convert*/GetSecurityInfo allocation); it is freed
            // once, here.
            unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }
}

pub struct UserSecurity {
    token_user: Vec<u8>,
    sid_string: String,
}

impl UserSecurity {
    pub fn current(report: Report) -> Result<Self, Error> {
        let mut token = HANDLE::default();
        // SAFETY: `GetCurrentProcess` returns a pseudo handle that needs no closing, and
        // `token` is a valid out-pointer for the opened token handle.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }?;
        struct TokenHandle(HANDLE, Report);
        impl Drop for TokenHandle {
            fn drop(&mut self) {
                // SAFETY: the handle came from `OpenProcessToken` and is closed once, here.
                if let Err(error) = unsafe { CloseHandle(self.0) } {
                    (self.1)("CloseHandle", &error, "user_security_token");
                }
            }
        }
        let token = TokenHandle(token, report);
        let mut needed = 0u32;
        // SAFETY: `token.0` is an open token handle; a null buffer with length 0 is the
        // documented size query, and `needed` is a valid out-pointer.
        if unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut needed) }.is_ok() {
            return Err(Error::new(
                E_INVALIDARG,
                "TokenUser probe succeeded with no buffer",
            ));
        }
        if needed == 0 || needed > 64 * 1024 {
            return Err(Error::new(E_INVALIDARG, "unexpected TokenUser size"));
        }
        let mut buffer = vec![0u8; needed as usize];
        // SAFETY: `buffer` is writable for `needed` bytes (the length the probe asked for),
        // `token.0` is an open token handle, and `needed` is a valid out-pointer.
        unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                needed,
                &mut needed,
            )
        }?;
        // SAFETY: `buffer` holds a TOKEN_USER that `GetTokenInformation` just filled and is at
        // least `size_of::<TOKEN_USER>()` bytes; `read_unaligned` needs no alignment.
        let sid = unsafe {
            std::ptr::read_unaligned(buffer.as_ptr().cast::<TOKEN_USER>())
                .User
                .Sid
        };
        // SAFETY: `sid` is non-null (checked first) and points into `buffer`, which is alive.
        if sid.0.is_null() || !unsafe { IsValidSid(sid) }.as_bool() {
            return Err(Error::new(E_INVALIDARG, "invalid token user SID"));
        }
        let sid_string = crate::current_user_sid()
            .map_err(|e| Error::new(E_INVALIDARG, format!("current user SID: {e}")))?;
        Ok(Self {
            token_user: buffer,
            sid_string,
        })
    }

    pub fn sid_string(&self) -> &str {
        &self.sid_string
    }

    pub(crate) fn sid(&self) -> PSID {
        // SAFETY: `token_user` holds a TOKEN_USER filled by `GetTokenInformation` in
        // `current` and is at least `size_of::<TOKEN_USER>()` bytes; `read_unaligned` needs
        // no alignment.
        unsafe {
            std::ptr::read_unaligned(self.token_user.as_ptr().cast::<TOKEN_USER>())
                .User
                .Sid
        }
    }
}

fn system_sid() -> PSID {
    const SYSTEM_SID: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
    PSID(SYSTEM_SID.as_ptr().cast::<c_void>().cast_mut())
}

fn administrators_sid() -> PSID {
    const ADMINISTRATORS_SID: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0];
    PSID(ADMINISTRATORS_SID.as_ptr().cast::<c_void>().cast_mut())
}

#[derive(Debug)]
pub struct TrustError {
    pub reason: &'static str,
    pub source: Option<Error>,
}

impl TrustError {
    fn api(code: u32) -> Self {
        let hresult = HRESULT((0x8007_0000u32 | code) as i32);
        Self {
            reason: "security_info",
            source: Some(Error::from_hresult(hresult)),
        }
    }
    fn tag(reason: &'static str) -> Self {
        Self {
            reason,
            source: None,
        }
    }
    pub fn describe(&self) -> String {
        match &self.source {
            Some(e) => format!("{}:0x{:08X}", self.reason, e.code().0 as u32),
            None => self.reason.to_string(),
        }
    }
}

pub fn verify_restricted_handle(handle: HANDLE, ctx: &UserSecurity) -> Result<(), TrustError> {
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `handle` is a valid kernel object handle supplied by the caller; every out
    // pointer refers to a live local, and the descriptor it returns is freed by `_sd` below.
    let code = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor),
        )
    };
    let _sd = LocalAllocGuard(descriptor.0);
    if code != ERROR_SUCCESS {
        return Err(TrustError::api(code.0));
    }
    verify_restricted_parts(owner, dacl, ctx)
}

/// Whether the file or folder at `path` (a link is opened, never followed) belongs to the current
/// user and passes [`verify_restricted_handle`]. Anything that cannot be checked is `false`.
pub fn is_restricted_path(path: &std::path::Path, report: Report) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    const READ_CONTROL: u32 = 0x0002_0000;
    const SHARE_ALL: u32 = 0x7;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let Ok(identity) = UserSecurity::current(report) else {
        return false;
    };
    let Ok(file) = std::fs::OpenOptions::new()
        .access_mode(READ_CONTROL)
        .share_mode(SHARE_ALL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    else {
        return false;
    };
    verify_restricted_handle(HANDLE(file.as_raw_handle()), &identity).is_ok()
}

const WRITE_BITS: u32 =
    0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x4000_0000 | 0x1000_0000;

fn verify_restricted_parts(
    owner: PSID,
    dacl: *mut ACL,
    ctx: &UserSecurity,
) -> Result<(), TrustError> {
    // SAFETY: `owner` is non-null (checked first) and points into the security descriptor
    // the caller keeps alive for this call.
    if owner.0.is_null() || !unsafe { IsValidSid(owner) }.as_bool() {
        return Err(TrustError::tag("owner_unknown"));
    }
    // SAFETY: `owner` was validated above; `ctx.sid()` points into `ctx`'s live token buffer.
    if unsafe { EqualSid(owner, ctx.sid()) }.is_err() {
        return Err(TrustError::tag("foreign_owner"));
    }
    if dacl.is_null() {
        return Err(TrustError::tag("missing_dacl"));
    }
    // SAFETY: `dacl` is non-null (checked above) and points at the ACL inside the security
    // descriptor the caller keeps alive for this call.
    let acl = unsafe { &*dacl };
    if acl.AceCount == 0 {
        return Err(TrustError::tag("empty_dacl"));
    }
    for index in 0..u32::from(acl.AceCount) {
        let mut ace: *mut c_void = std::ptr::null_mut();
        // SAFETY: `dacl` is a valid ACL (above), `index` is below its `AceCount`, and `ace` is
        // a valid out-pointer.
        if unsafe { GetAce(dacl, index, &mut ace) }.is_err() || ace.is_null() {
            return Err(TrustError::tag("ace_walk"));
        }
        // SAFETY: `ace` is non-null and `GetAce` returned it as an ACE inside `dacl`, which
        // starts with an ACE_HEADER.
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        if u32::from(header.AceType) != ACCESS_ALLOWED_ACE_TYPE {
            return Err(TrustError::tag("non_allow_ace"));
        }
        let sid = PSID(
            // SAFETY: the ACE type was checked to be ACCESS_ALLOWED, so `ace` is an
            // ACCESS_ALLOWED_ACE; only the address of its inline `SidStart` is taken.
            unsafe { &raw const (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart }
                .cast::<c_void>()
                .cast_mut(),
        );
        // SAFETY: `sid` is non-null (checked first) and points inside the ACE, which lives in
        // the caller's descriptor.
        if sid.0.is_null() || !unsafe { IsValidSid(sid) }.as_bool() {
            return Err(TrustError::tag("ace_sid_invalid"));
        }
        // SAFETY: (all three) `sid` was validated above; `ctx.sid()` points into `ctx`'s live
        // token buffer, and the system and administrators SIDs are static byte arrays.
        let allowed = unsafe { EqualSid(sid, ctx.sid()) }.is_ok()
            // SAFETY: as above.
            || unsafe { EqualSid(sid, system_sid()) }.is_ok()
            // SAFETY: as above.
            || unsafe { EqualSid(sid, administrators_sid()) }.is_ok();
        // SAFETY: the ACE type was checked to be ACCESS_ALLOWED, so `ace` is an
        // ACCESS_ALLOWED_ACE and `Mask` lies inside it.
        let mask = unsafe { (*ace.cast::<ACCESS_ALLOWED_ACE>()).Mask };
        if !allowed && mask & WRITE_BITS != 0 {
            return Err(TrustError::tag("broad_dacl"));
        }
    }
    Ok(())
}

pub enum InstanceError {
    AlreadyRunning,
    Failed(Error),
}

pub struct InstanceLock {
    handle: HANDLE,
    report: Report,
}

/// The copy that holds the lock: its window, what asks it to close, and how long it may take.
pub struct OlderCopy {
    pub class: PCWSTR,
    pub title: String,
    /// Posted to the window in this order, without parameters.
    pub messages: &'static [u32],
    pub wait: std::time::Duration,
    /// What the wait is for, as the wait is named.
    pub waiting_for: &'static str,
}

impl InstanceLock {
    /// [`InstanceLock::acquire`], where the newest copy wins: when another holds the lock, asks
    /// its window to close and waits for the lock. `older` is asked only then, and `found` hears
    /// that its window exists.
    pub fn acquire_newest_wins(
        name: fn(&str) -> String,
        report: Report,
        older: impl FnOnce() -> OlderCopy,
        found: impl FnOnce(),
    ) -> Result<Self, InstanceError> {
        match Self::acquire(name, report) {
            Err(InstanceError::AlreadyRunning) => {}
            other => return other,
        }
        let older = older();
        let title: Vec<u16> = older
            .title
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: both strings are NUL-terminated and outlive the call.
        let window = unsafe { FindWindowW(older.class, PCWSTR(title.as_ptr())) };
        if let Ok(window) = window {
            found();
            for &message in older.messages {
                // SAFETY: PostMessageW is given no pointers, only a window handle, a message id
                // and two zero parameters; a handle that has gone makes it return an error.
                let posted = unsafe { PostMessageW(Some(window), message, WPARAM(0), LPARAM(0)) };
                if let Err(error) = posted {
                    report("PostMessageW", &error, "retire_older");
                }
            }
        }
        let deadline = std::time::Instant::now() + older.wait;
        loop {
            match Self::acquire(name, report) {
                Err(InstanceError::AlreadyRunning) if std::time::Instant::now() < deadline => {
                    rightkit_wait::named(older.waiting_for)
                        .settle(std::time::Duration::from_millis(100));
                }
                other => return other,
            }
        }
    }

    /// Takes the per-session mutex `name` builds from the current user's SID.
    pub fn acquire(
        name: impl FnOnce(&str) -> String,
        report: Report,
    ) -> Result<Self, InstanceError> {
        let identity = UserSecurity::current(report).map_err(InstanceError::Failed)?;
        let name = name(identity.sid_string());
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let attrs = crate::owner_only_security_attributes()
            .map_err(|e| InstanceError::Failed(Error::new(E_INVALIDARG, e.to_string())))?;
        // SAFETY: `attrs` holds a valid SECURITY_ATTRIBUTES and descriptor that stay alive
        // until the call returns, and `wide` is NUL-terminated and outlives the call.
        let handle = unsafe {
            CreateMutexW(
                Some(attrs.as_ptr().cast::<SECURITY_ATTRIBUTES>()),
                false,
                PCWSTR(wide.as_ptr()),
            )
        }
        .map_err(InstanceError::Failed)?;
        // SAFETY: reads this thread's last-error value; nothing ran between the call above
        // and this one.
        let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let lock = Self { handle, report };
        if exists {
            if let Err(error) = verify_restricted_handle(handle, &identity) {
                let reason = error.describe();
                drop(lock);
                return Err(InstanceError::Failed(Error::new(
                    HRESULT(0x8007_0005u32 as i32),
                    reason,
                )));
            }
            drop(lock);
            return Err(InstanceError::AlreadyRunning);
        }
        Ok(lock)
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        // SAFETY: `self.handle` is the mutex handle `CreateMutexW` returned and is closed
        // once, here.
        if let Err(error) = unsafe { CloseHandle(self.handle) } {
            (self.report)("CloseHandle", &error, "instance_lock");
        }
    }
}
