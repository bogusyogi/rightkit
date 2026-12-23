//! Files dropped on a window (`WM_DROPFILES`).

use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP,
};

/// Lets the window receive `WM_DROPFILES`.
pub fn accept(window: isize) {
    // SAFETY: plain call on a window handle; a stale handle just does nothing.
    unsafe { DragAcceptFiles(HWND(window as *mut std::ffi::c_void), true) };
}

/// The files of a `WM_DROPFILES` message and the client point they landed on. Releases the drop.
pub fn take(hdrop: isize) -> (Vec<PathBuf>, (i32, i32)) {
    let drop = HDROP(hdrop as *mut std::ffi::c_void);
    let mut files = Vec::new();
    let mut point = POINT::default();
    // SAFETY: `drop` is the live HDROP delivered with WM_DROPFILES; every buffer is sized
    // from the length the shell reports; DragFinish releases it exactly once at the end.
    unsafe {
        let _dropped_in_client = DragQueryPoint(drop, &mut point);
        let count = DragQueryFileW(drop, u32::MAX, None);
        for index in 0..count {
            let length = DragQueryFileW(drop, index, None) as usize;
            if length == 0 {
                continue;
            }
            let mut buffer = vec![0u16; length + 1];
            let copied = DragQueryFileW(drop, index, Some(&mut buffer)) as usize;
            if copied > 0 && copied <= length {
                files.push(PathBuf::from(std::ffi::OsString::from_wide(
                    &buffer[..copied],
                )));
            }
        }
        DragFinish(drop);
    }
    (files, (point.x, point.y))
}
