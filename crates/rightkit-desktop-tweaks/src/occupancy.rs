//! What is over a monitor or over one of the host's own windows, read from the live window list.

use crate::screen::{Occupancy, classify_window, is_shell_class_name, is_tool_window_ex_style};
use rightkit_win_ui::raii::hwnd_key;
use std::mem::size_of;
use windows::Win32::Foundation::{ERROR_SUCCESS, GetLastError, HWND, LPARAM, RECT, SetLastError};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_HWNDPREV, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
    WINDOW_LONG_PTR_INDEX, WS_EX_TOPMOST,
};
use windows::core::BOOL;

struct ScanContext<'a> {
    monitor: RECT,
    own: &'a [isize],
    decided: bool,
    blocked: bool,
}

/// Whether the topmost ordinary window on `monitor` covers it. `own` are the host's windows,
/// which are skipped. A failed window list is reported through `on_error` and reads as false.
pub fn monitor_has_fullscreen_occupancy(
    monitor: RECT,
    own: &[isize],
    on_error: fn(&str, &str),
) -> bool {
    let mut context = ScanContext {
        monitor,
        own,
        decided: false,
        blocked: false,
    };
    // SAFETY: `enum_visible_window` runs synchronously inside the call and only reads window attributes; the
    // LPARAM is the address of `context`, a live local that nothing else touches until the call returns.
    let result = unsafe {
        EnumWindows(
            Some(enum_visible_window),
            LPARAM(&mut context as *mut _ as isize),
        )
    };
    if result.is_err() && !context.decided {
        on_error("EnumWindows", "occupancy_scan");
    }
    context.blocked
}

unsafe extern "system" fn enum_visible_window(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: EnumWindows supplies live HWNDs, and `data` is the address of the `ScanContext` that
    // `monitor_has_fullscreen_occupancy` passed and keeps alive for the whole call, with nothing else using
    // it meanwhile; the other calls take only a window handle and no pointers.
    unsafe {
        let ctx = &mut *(data.0 as *mut ScanContext);
        if ctx.decided {
            return false.into();
        }
        if !IsWindowVisible(hwnd).as_bool() || ctx.own.contains(&hwnd_key(hwnd)) {
            return true.into();
        }
        let Some(is_shell) = is_shell_desktop_window(hwnd) else {
            ctx.decided = true;
            return false.into();
        };
        if is_shell {
            return true.into();
        }
        SetLastError(ERROR_SUCCESS);
        let owned = match GetWindow(hwnd, GW_OWNER) {
            Ok(owner) => !owner.0.is_null(),
            Err(_) if GetLastError() == ERROR_SUCCESS => false,
            Err(_) => {
                ctx.decided = true;
                return false.into();
            }
        };
        let Some(ex_style) = query_window_style(hwnd, GWL_EXSTYLE) else {
            ctx.decided = true;
            return false.into();
        };
        if owned || is_tool_window_ex_style(ex_style) {
            return true.into();
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut _,
            size_of::<u32>() as u32,
        )
        .is_err()
        {
            ctx.decided = true;
            return false.into();
        }
        if cloaked != 0 {
            return true.into();
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            ctx.decided = true;
            return false.into();
        }
        let Some(style) = query_window_style(hwnd, GWL_STYLE) else {
            ctx.decided = true;
            return false.into();
        };
        match classify_window(rect, ctx.monitor, style) {
            Occupancy::Outside => true.into(),
            Occupancy::Covers => {
                ctx.decided = true;
                ctx.blocked = true;
                false.into()
            }
            Occupancy::Partial => {
                ctx.decided = true;
                false.into()
            }
        }
    }
}

fn query_window_style(hwnd: HWND, index: WINDOW_LONG_PTR_INDEX) -> Option<u32> {
    // SAFETY: SetLastError, GetWindowLongPtrW and GetLastError take only a handle or an index and no
    // pointers; a handle that has gone gives 0 with an error code, which is read straight after the call.
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let value = GetWindowLongPtrW(hwnd, index);
        if value == 0 && GetLastError() != ERROR_SUCCESS {
            return None;
        }
        Some(value as u32)
    }
}

fn is_shell_desktop_window(hwnd: HWND) -> Option<bool> {
    let mut class = [0u16; 256];
    // SAFETY: `class` is a live, writable array whose length the call is given, so it writes within it; a window handle that
    // has gone makes it return 0.
    let length = unsafe { GetClassNameW(hwnd, &mut class) };
    if length <= 0 {
        return None;
    }
    let name = String::from_utf16_lossy(&class[..length as usize]);
    Some(is_shell_class_name(&name))
}

/// What covers the host's topmost window `hwnd`: `"not_topmost"` when it lost the flag, else the
/// class of the nearest window above it that overlaps it and belongs to another process.
pub fn covering_window(hwnd: HWND, own: &[isize]) -> Option<String> {
    let style = query_window_style(hwnd, GWL_EXSTYLE)?;
    if style & WS_EX_TOPMOST.0 == 0 {
        return Some("not_topmost".to_string());
    }
    let mut mine = RECT::default();
    // SAFETY: `mine` outlives the call.
    unsafe { GetWindowRect(hwnd, &mut mine) }.ok()?;
    // SAFETY: no arguments.
    let pid = unsafe { GetCurrentProcessId() };
    let mut above = hwnd;
    for _ in 0..rightkit_overlay::MAX_COVERING_WALK {
        // SAFETY: GW_HWNDPREV on a live handle; Err means nothing is above.
        above = unsafe { GetWindow(above, GW_HWNDPREV) }.ok()?;
        if above.0.is_null() {
            return None;
        }
        // SAFETY: `above` came from the window list just now.
        let visible = unsafe { IsWindowVisible(above) }.as_bool();
        if !visible || own.contains(&hwnd_key(above)) {
            continue;
        }
        let mut other = 0u32;
        // SAFETY: `other` outlives the call.
        unsafe { GetWindowThreadProcessId(above, Some(&mut other)) };
        if other == pid {
            continue;
        }
        let mut cloaked = 0u32;
        // SAFETY: `cloaked` outlives the call and has the size the attribute needs.
        let cloak_ok = unsafe {
            DwmGetWindowAttribute(
                above,
                DWMWA_CLOAKED,
                &mut cloaked as *mut _ as *mut _,
                size_of::<u32>() as u32,
            )
        }
        .is_ok();
        let mut rect = RECT::default();
        // SAFETY: `rect` outlives the call.
        if (cloak_ok && cloaked != 0) || unsafe { GetWindowRect(above, &mut rect) }.is_err() {
            continue;
        }
        let overlaps = rect.left < mine.right
            && rect.right > mine.left
            && rect.top < mine.bottom
            && rect.bottom > mine.top;
        if overlaps {
            let mut class = [0u16; 128];
            // SAFETY: the buffer outlives the call.
            let length = unsafe { GetClassNameW(above, &mut class) }.max(0) as usize;
            return Some(String::from_utf16_lossy(&class[..length]));
        }
    }
    None
}
