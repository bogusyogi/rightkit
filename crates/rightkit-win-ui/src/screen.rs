//! What is on the screen: monitor rectangles, the window under a point, and a GDI copy of a
//! region with the pointer drawn onto it.

use crate::diag;
use crate::raii::hwnd_key;
use crate::surface::Surface;
use std::ffi::c_void;
use std::mem::size_of;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CAPTUREBLT, DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC, HDC, HGDIOBJ, HMONITOR,
    ROP_CODE, ReleaseDC, SRCCOPY,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, EnumWindows, GWL_EXSTYLE, GetClassNameW,
    GetCursorInfo, GetIconInfo, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, HICON, ICONINFO, IsIconic, IsWindowVisible, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};
use windows::core::BOOL;

unsafe extern "system" fn push_monitor(_: HMONITOR, _: HDC, rect: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: invoked synchronously by EnumDisplayMonitors; `data` is the caller's Vec.
    unsafe {
        let out = &mut *(data.0 as *mut Vec<RECT>);
        if !rect.is_null() {
            out.push(*rect);
        }
    }
    true.into()
}

/// Every monitor's rectangle in virtual screen coordinates; empty when they cannot be listed.
pub fn monitor_rects() -> Vec<RECT> {
    let mut monitors: Vec<RECT> = Vec::new();
    // SAFETY: the callback only pushes into `monitors`, which outlives the call.
    let ok = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(push_monitor),
            LPARAM(&mut monitors as *mut _ as isize),
        )
    }
    .as_bool();
    if !ok {
        diag::last_error("EnumDisplayMonitors", "screen");
        monitors.clear();
    }
    monitors
}

struct PickContext {
    point: POINT,
    pid: u32,
    found: Option<(RECT, isize)>,
}

unsafe extern "system" fn pick_window(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: EnumWindows supplies live handles; `data` is the caller's PickContext. Read-only
    // window queries only.
    unsafe {
        let context = &mut *(data.0 as *mut PickContext);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return true.into();
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == context.pid {
            return true.into();
        }
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        use rightkit_overlay::ex_style as ex;
        if ex_style & (ex::NOACTIVATE | ex::TRANSPARENT | ex::TOOLWINDOW) != 0 {
            return true.into();
        }
        let mut class = [0u16; 64];
        let length = GetClassNameW(hwnd, &mut class).max(0) as usize;
        let name = String::from_utf16_lossy(&class[..length]);
        if matches!(name.as_str(), "Progman" | "WorkerW") {
            return true.into();
        }
        let mut cloaked = 0u32;
        // A failed query leaves `cloaked` at zero: the window counts as shown.
        drop(DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        ));
        if cloaked != 0 {
            return true.into();
        }
        let mut rect = RECT::default();
        let framed = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
        .is_ok();
        if !framed && GetWindowRect(hwnd, &mut rect).is_err() {
            return true.into();
        }
        let POINT { x, y } = context.point;
        if rect.right > rect.left
            && rect.bottom > rect.top
            && x >= rect.left
            && x < rect.right
            && y >= rect.top
            && y < rect.bottom
        {
            context.found = Some((rect, hwnd_key(hwnd)));
            return false.into();
        }
        true.into()
    }
}

/// The rectangle around all monitors.
pub fn virtual_rect() -> RECT {
    // SAFETY: plain system metrics queries.
    let (x, y, w, h) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

/// The frontmost ordinary window of another process under `point`, with its visible frame and
/// handle value. The desktop, tool, click-through, non-activating, minimised and cloaked
/// windows are passed over.
pub fn window_at(point: (i32, i32)) -> Option<(RECT, isize)> {
    let mut context = PickContext {
        point: POINT {
            x: point.0,
            y: point.1,
        },
        // SAFETY: a plain query of this process's id.
        pid: unsafe { GetCurrentProcessId() },
        found: None,
    };
    // SAFETY: `context` outlives the call and its address is what pick_window reads back as a
    // PickContext; EnumWindows does not keep it. Stopping early reports an error, ignored.
    drop(unsafe { EnumWindows(Some(pick_window), LPARAM(&mut context as *mut _ as isize)) });
    context.found
}

/// A copy of the screen region, layered windows included. Alpha is as GDI leaves it.
pub fn copy_region(left: i32, top: i32, width: i32, height: i32) -> Option<Surface> {
    let surface = Surface::new(width as usize, height as usize)?;
    // SAFETY: plain GDI; the screen DC is released on every path.
    unsafe {
        let screen = GetDC(None);
        if screen.0.is_null() {
            diag::last_error("GetDC", "screen_copy");
            return None;
        }
        let result = BitBlt(
            surface.dc(),
            0,
            0,
            width,
            height,
            Some(screen),
            left,
            top,
            ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0),
        );
        let _released = ReleaseDC(None, screen);
        let _flushed = GdiFlush();
        if let Err(error) = result {
            diag::win32_error("BitBlt", &error, "screen_copy");
            return None;
        }
    }
    Some(surface)
}

/// Draws the visible pointer onto a copy whose top left is at `(left, top)` on the screen.
pub fn draw_pointer(surface: &Surface, left: i32, top: i32) {
    let mut cursor = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..CURSORINFO::default()
    };
    // SAFETY: `cursor` is a live CURSORINFO with its size set.
    if let Err(error) = unsafe { GetCursorInfo(&mut cursor) } {
        diag::win32_error("GetCursorInfo", &error, "screen_pointer");
        return;
    }
    if cursor.flags != CURSOR_SHOWING {
        return;
    }
    let pointer = HICON::from(cursor.hCursor);
    let mut info = ICONINFO::default();
    // SAFETY: `info` is a live ICONINFO; the handle is the cursor the system just reported.
    if let Err(error) = unsafe { GetIconInfo(pointer, &mut info) } {
        diag::win32_error("GetIconInfo", &error, "screen_pointer");
        return;
    }
    for bitmap in [info.hbmMask, info.hbmColor] {
        if !bitmap.is_invalid() {
            // SAFETY: GetIconInfo made this bitmap for the caller; it is deleted once.
            let _deleted = unsafe { DeleteObject(HGDIOBJ::from(bitmap)) };
        }
    }
    // SAFETY: the surface's DC is live, and the cursor handle belongs to the system.
    let drawn = unsafe {
        DrawIconEx(
            surface.dc(),
            cursor.ptScreenPos.x - left - info.xHotspot as i32,
            cursor.ptScreenPos.y - top - info.yHotspot as i32,
            pointer,
            0,
            0,
            0,
            None,
            DI_NORMAL,
        )
    };
    if let Err(error) = drawn {
        diag::win32_error("DrawIconEx", &error, "screen_pointer");
    }
    // SAFETY: GdiFlush takes no arguments.
    let _flushed = unsafe { GdiFlush() };
}

/// The number a display's device name ends in (`\\.\DISPLAY2` gives `2`).
pub fn display_number(device: &str) -> Option<&str> {
    let start = device.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    Some(&device[start..]).filter(|digits| !digits.is_empty())
}
