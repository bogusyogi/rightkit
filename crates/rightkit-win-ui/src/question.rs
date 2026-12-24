//! A topmost yes or no system question. The host supplies the wording.

use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW,
};
use windows::core::HSTRING;

/// `true` only when Yes was pressed. Blocks the calling thread.
pub fn yes_no(title: &str, text: &str) -> bool {
    let text = HSTRING::from(text);
    let title = HSTRING::from(title);
    // SAFETY: both strings outlive the call; there is no owner window, and the box is topmost so
    // it is not hidden behind a topmost window that asked.
    let answer = unsafe {
        MessageBoxW(
            None,
            &text,
            &title,
            MB_YESNO | MB_ICONQUESTION | MB_TOPMOST | MB_SETFOREGROUND,
        )
    };
    answer == IDYES
}
