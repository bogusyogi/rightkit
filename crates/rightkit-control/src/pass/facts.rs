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

#[cfg(not(windows))]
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

#[cfg(not(windows))]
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
