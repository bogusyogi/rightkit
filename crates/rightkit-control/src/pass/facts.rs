use std::path::PathBuf;

use super::{MachineFacts, PassError};

#[cfg(windows)]
pub fn pass_path() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let folder =
        unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) }.ok()?;
    let text = unsafe { folder.to_string() }.ok();
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(folder.0 as *const _)) };
    Some(PathBuf::from(text?).join("RightKit").join("owner-pass"))
}

#[cfg(target_os = "macos")]
pub fn pass_path() -> Option<PathBuf> {
    Some(
        account_home()?
            .join("Library")
            .join("Application Support")
            .join("RightKit")
            .join("owner-pass"),
    )
}

#[cfg(target_os = "linux")]
pub fn pass_path() -> Option<PathBuf> {
    Some(
        account_home()?
            .join(".config")
            .join("RightKit")
            .join("owner-pass"),
    )
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn pass_path() -> Option<PathBuf> {
    None
}

#[cfg(windows)]
pub fn machine_facts() -> Result<MachineFacts, PassError> {
    use sha2::{Digest, Sha256};
    let guid = windows_registry::LOCAL_MACHINE
        .open(r"SOFTWARE\Microsoft\Cryptography")
        .and_then(|key| key.get_string("MachineGuid"))
        .map_err(|_| PassError::Missing)?;
    let machine_id_sha256: [u8; 32] = Sha256::digest(guid.as_bytes()).into();
    Ok(MachineFacts {
        machine_id_sha256,
        os_account_sid: current_user_sid()?,
    })
}

#[cfg(target_os = "macos")]
pub fn machine_facts() -> Result<MachineFacts, PassError> {
    let mut uuid = [0u8; 16];
    let wait = libc::timespec {
        tv_sec: 5,
        tv_nsec: 0,
    };
    if unsafe { libc::gethostuuid(uuid.as_mut_ptr(), &wait) } != 0 {
        return Err(PassError::Missing);
    }
    let text = format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        uuid[0], uuid[1], uuid[2], uuid[3], uuid[4], uuid[5], uuid[6], uuid[7], uuid[8], uuid[9],
        uuid[10], uuid[11], uuid[12], uuid[13], uuid[14], uuid[15]
    );
    let digest = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
    let mut machine_id_sha256 = [0u8; 32];
    machine_id_sha256.copy_from_slice(digest.as_ref());
    Ok(MachineFacts {
        machine_id_sha256,
        os_account_sid: unsafe { libc::getuid() }.to_string(),
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn account_home() -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    let mut buffer = vec![0u8; 16 * 1024];
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let status = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        )
    };
    if status != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    let home = unsafe { CStr::from_ptr(entry.pw_dir) }.to_bytes();
    if home.first() != Some(&b'/') {
        return None;
    }
    Some(PathBuf::from(OsStr::from_bytes(home)))
}

#[cfg(target_os = "linux")]
pub fn machine_facts() -> Result<MachineFacts, PassError> {
    let text = std::fs::read_to_string("/etc/machine-id").map_err(|_| PassError::Missing)?;
    let id = text.trim();
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(PassError::Missing);
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, id.as_bytes());
    let mut machine_id_sha256 = [0u8; 32];
    machine_id_sha256.copy_from_slice(digest.as_ref());
    Ok(MachineFacts {
        machine_id_sha256,
        os_account_sid: unsafe { libc::getuid() }.to_string(),
    })
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn machine_facts() -> Result<MachineFacts, PassError> {
    Err(PassError::Missing)
}

#[cfg(windows)]
fn current_user_sid() -> Result<String, PassError> {
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|_| PassError::Missing)?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        let mut buffer = vec![0u8; needed as usize];
        let read = GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        read.map_err(|_| PassError::Missing)?;
        let user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut text = windows::core::PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).map_err(|_| PassError::Missing)?;
        let sid = text.to_string().map_err(|_| PassError::Missing);
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    }
}
