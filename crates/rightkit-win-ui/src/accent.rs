//! The accent colour the user chose in Windows.

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::w;

/// The accent colour as `0xRRGGBB`.
pub fn system_accent() -> windows::core::Result<u32> {
    let mut abgr = 0u32;
    let mut size = 4u32;
    // SAFETY: the value and size pointers are to live locals of the four bytes asked for.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut abgr).cast()),
            Some(&mut size),
        )
    }
    .ok()?;
    Ok(((abgr & 0xFF) << 16) | (abgr & 0xFF00) | ((abgr >> 16) & 0xFF))
}

/// The accent colour, else `fallback`. `unreadable` hears why, the first time in the process.
pub fn system_accent_or(fallback: u32, unreadable: impl FnOnce(&str)) -> u32 {
    static REPORTED: std::sync::Once = std::sync::Once::new();
    match system_accent() {
        Ok(rgb) => rgb,
        Err(error) => {
            REPORTED.call_once(|| unreadable(&error.to_string()));
            fallback
        }
    }
}
