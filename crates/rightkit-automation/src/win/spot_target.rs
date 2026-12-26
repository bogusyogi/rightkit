//! Which part of the screen a request about "that app" means: its frontmost window, or the
//! control with focus in it.

use std::ffi::c_void;
use std::mem::size_of;
use windows::core::{BOOL as WinBool, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    GWL_EXSTYLE, WS_EX_TOOLWINDOW,
};

struct Front<'a> {
    app: &'a str,
    image_path: fn(u32) -> Option<String>,
    own: u32,
    found: Option<(RECT, HWND)>,
    prefix: Option<(RECT, HWND)>,
}

fn version_strings(path: &str, keys: &[&str]) -> Vec<String> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the calls.
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None) } as usize;
    if size == 0 || size > 1 << 20 {
        return Vec::new();
    }
    let mut block = vec![0u64; size.div_ceil(8)];
    // SAFETY: `block` is at least `size` bytes (rounded up to whole u64 cells) and writable; `wide` is
    // NUL-terminated.
    if unsafe {
        GetFileVersionInfoW(
            PCWSTR(wide.as_ptr()),
            None,
            size as u32,
            block.as_mut_ptr().cast(),
        )
    }
    .is_err()
    {
        return Vec::new();
    }
    let query = |sub_block: &str| -> Option<(*mut c_void, u32)> {
        let name: Vec<u16> = sub_block.encode_utf16().chain(std::iter::once(0)).collect();
        let mut found: *mut c_void = std::ptr::null_mut();
        let mut length = 0u32;
        // SAFETY: `block` is the version information just read; the answer points into it and
        // `block` outlives every use below.
        let ok = unsafe {
            VerQueryValueW(
                block.as_ptr().cast(),
                PCWSTR(name.as_ptr()),
                &mut found,
                &mut length,
            )
        }
        .as_bool();
        (ok && !found.is_null()).then_some((found, length))
    };
    let mut tables = vec!["040904b0".to_string()];
    if let Some((pair, _)) = query("\\VarFileInfo\\Translation").filter(|(_, bytes)| *bytes >= 4) {
        // SAFETY: one (language, code page) pair of u16s lies at `pair`.
        let (language, code_page) = unsafe {
            let at = pair.cast::<u16>();
            (at.read_unaligned(), at.add(1).read_unaligned())
        };
        tables.insert(0, format!("{language:04x}{code_page:04x}"));
    }
    let mut out = Vec::new();
    for key in keys {
        for table in &tables {
            let Some((text, units)) = query(&format!("\\StringFileInfo\\{table}\\{key}")) else {
                continue;
            };
            // SAFETY: a string value is `units` UTF-16 units at `text`, inside `block`.
            let slice = unsafe { std::slice::from_raw_parts(text.cast::<u16>(), units as usize) };
            let value = String::from_utf16_lossy(slice)
                .trim_end_matches('\0')
                .trim()
                .to_lowercase();
            if !value.is_empty() {
                out.push(value);
                break;
            }
        }
    }
    out
}

fn process_names(pid: u32, image_path: fn(u32) -> Option<String>) -> Vec<String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    const MAX_CACHED_PATHS: usize = 256;
    let path = image_path(pid).unwrap_or_default();
    if path.is_empty() {
        return Vec::new();
    }
    let key = path.to_lowercase();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache.lock().ok().and_then(|map| map.get(&key).cloned()) {
        return hit;
    }
    let file = key.rsplit('\\').next().unwrap_or("");
    let mut names = vec![file.strip_suffix(".exe").unwrap_or(file).to_string()];
    names.extend(version_strings(&path, &["FileDescription", "ProductName"]));
    if let Ok(mut map) = cache.lock() {
        // Bounded: past the limit the cache starts afresh, so a long run keeps a fixed size.
        if map.len() >= MAX_CACHED_PATHS {
            map.clear();
        }
        map.insert(key, names.clone());
    }
    names
}

unsafe extern "system" fn front_window(hwnd: HWND, data: LPARAM) -> WinBool {
    // SAFETY: EnumWindows passes live handles; `data` is the address of the caller's `Front`,
    // which outlives the enumeration.
    let state = unsafe { &mut *(data.0 as *mut Front) };
    // SAFETY: `hwnd` is the live handle EnumWindows passed; plain queries.
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
        return WinBool(1);
    }
    // SAFETY: `hwnd` is the live handle EnumWindows passed; a plain query.
    if (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32) & WS_EX_TOOLWINDOW.0 != 0 {
        return WinBool(1);
    }
    let mut cloaked = 0u32;
    // SAFETY: `cloaked` is a live, writable u32 of the size given.
    drop(unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
    });
    if cloaked != 0 {
        return WinBool(1);
    }
    let mut pid = 0u32;
    // SAFETY: `pid` is a live, writable u32.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == state.own {
        return WinBool(1);
    }
    let mut frame = RECT::default();
    // SAFETY: `frame` is a live, writable RECT of the size given.
    let framed = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut frame as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if !framed
        // SAFETY: `frame` is a live, writable RECT.
        && unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut frame) }
            .is_err()
    {
        return WinBool(1);
    }
    if frame.right - frame.left < 40 || frame.bottom - frame.top < 40 {
        return WinBool(1);
    }
    if !state.app.is_empty() {
        let names = process_names(pid, state.image_path);
        if !names.iter().any(|name| name == state.app) {
            if state.prefix.is_none() && names.iter().any(|name| name.starts_with(state.app)) {
                state.prefix = Some((frame, hwnd));
            }
            return WinBool(1);
        }
    }
    state.found = Some((frame, hwnd));
    WinBool(0)
}

/// The visible frame and handle of the frontmost window of `app` (an exe name, file description
/// or product name, else a prefix of one; any app when empty), skipping this process's windows,
/// tool windows and cloaked windows. `image_path` answers a process id's executable path.
pub fn front_window_rect(app: &str, image_path: fn(u32) -> Option<String>) -> Option<(RECT, HWND)> {
    let wanted = app.trim().to_lowercase();
    let mut state = Front {
        app: wanted.strip_suffix(".exe").unwrap_or(&wanted),
        image_path,
        // SAFETY: a plain query of this process's id.
        own: unsafe { GetCurrentProcessId() },
        found: None,
        prefix: None,
    };
    // SAFETY: `state` outlives the call and its address is what front_window reads back as `Front`;
    // EnumWindows does not keep it.
    drop(unsafe {
        EnumWindows(
            Some(front_window),
            LPARAM(&mut state as *mut Front as isize),
        )
    });
    state.found.or(state.prefix)
}

/// The frame of the focused control of the top-level window `top`, clipped to `window`, when it
/// is at least 8 pixels each way and covers at most nine tenths of the window.
pub fn focused_control_rect(top: HWND, window: RECT) -> Option<RECT> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetGUIThreadInfo, GetWindowRect, GA_ROOT, GUITHREADINFO,
    };
    let mut pid = 0u32;
    // SAFETY: `pid` is a live, writable u32.
    let thread = unsafe { GetWindowThreadProcessId(top, Some(&mut pid)) };
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a live GUITHREADINFO with its size set.
    unsafe { GetGUIThreadInfo(thread, &mut info) }.ok()?;
    let focus = info.hwndFocus;
    // SAFETY: a plain query of a handle read from `info`.
    if focus.0.is_null() || unsafe { GetAncestor(focus, GA_ROOT) } != top {
        return None;
    }
    let mut frame = RECT::default();
    // SAFETY: `frame` is a live, writable RECT.
    unsafe { GetWindowRect(focus, &mut frame) }.ok()?;
    let rect = RECT {
        left: frame.left.max(window.left),
        top: frame.top.max(window.top),
        right: frame.right.min(window.right),
        bottom: frame.bottom.min(window.bottom),
    };
    if rect.right - rect.left < 8 || rect.bottom - rect.top < 8 {
        return None;
    }
    let area = |r: &RECT| i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
    (area(&rect) * 10 <= area(&window) * 9).then_some(rect)
}
