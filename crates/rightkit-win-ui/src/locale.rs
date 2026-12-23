//! The signed-in user's locale.

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetUserDefaultLocaleName(locale_name: *mut u16, locale_name_len: i32) -> i32;
}

/// The user's locale tag such as `en-GB`; empty when Windows gives none.
pub fn user_locale_name() -> String {
    let mut buffer = [0u16; 85];
    // SAFETY: `buffer` is a live array of `buffer.len()` UTF-16 units and exactly that length is
    // passed, so the call writes at most `buffer.len()` units, a NUL-terminated name, and returns
    // its length with the NUL, or 0 on failure.
    let written = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    if written <= 1 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..written as usize - 1])
}
