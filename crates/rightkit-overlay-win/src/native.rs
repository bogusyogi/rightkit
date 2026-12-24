//! Plain Win32 popups with system controls: what the takeover and lease windows are built from.
//! Every window belongs to the calling thread, which pumps its own messages.

use crate::Rgba;
use rightkit_overlay::{OverlayRect, OverlayStyle};
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{
    GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, SYSTEMTIME, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, GetStockObject, DEFAULT_GUI_FONT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetSystemMetrics, LoadCursorW, PeekMessageW,
    RegisterClassW, SendMessageW, SetLayeredWindowAttributes, SetWindowTextW, ShowWindow,
    TranslateMessage, IDC_ARROW, LWA_ALPHA, MSG, PM_REMOVE, SW_SHOWNOACTIVATE, WM_SETFONT,
    WNDCLASSW, WS_CHILD, WS_VISIBLE,
};

/// A Win32 failure: the call's name and the thread's last error code.
pub type OnError<'a> = &'a dyn Fn(&str, u32);

pub(crate) type Proc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn report(on_error: OnError<'_>, op: &str) {
    // SAFETY: reads the calling thread's last error code.
    on_error(op, unsafe { GetLastError() });
}

pub(crate) fn module() -> Option<HINSTANCE> {
    // SAFETY: a null module name asks for the calling process's own module handle.
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    (!module.is_null()).then_some(module)
}

pub(crate) fn local_time() -> SYSTEMTIME {
    let mut now = SYSTEMTIME::default();
    // SAFETY: `GetLocalTime` only writes the struct it is given.
    unsafe { GetLocalTime(&mut now) };
    now
}

pub(crate) fn metric(index: i32) -> i32 {
    // SAFETY: `GetSystemMetrics` takes a metric id and reads no memory.
    unsafe { GetSystemMetrics(index) }
}

/// Registers a window class with a solid background. The brush and the class live as long as the
/// process.
pub(crate) fn register(name: &str, background: Rgba, proc: Proc, on_error: OnError<'_>) -> bool {
    let Some(instance) = module() else {
        return false;
    };
    let name = wide(name);
    let colour =
        u32::from(background.r) | (u32::from(background.g) << 8) | (u32::from(background.b) << 16);
    let class = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: std::ptr::null_mut(),
        // SAFETY: a null instance with a predefined cursor id loads a shared system cursor.
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        // SAFETY: a plain colour value; the brush lives as long as the registered class.
        hbrBackground: unsafe { CreateSolidBrush(colour) },
        lpszMenuName: std::ptr::null(),
        lpszClassName: name.as_ptr(),
    };
    // SAFETY: `class` is fully initialised and `name` outlives the call, which copies it.
    if unsafe { RegisterClassW(&class) } == 0 {
        report(on_error, "RegisterClassW");
        return false;
    }
    true
}

/// The popups of one showing, destroyed together on drop.
pub(crate) struct Popups<'a> {
    pub(crate) windows: Vec<isize>,
    on_error: OnError<'a>,
}

impl<'a> Popups<'a> {
    pub(crate) fn new(on_error: OnError<'a>) -> Self {
        Self {
            windows: Vec::new(),
            on_error,
        }
    }

    /// A topmost popup that never takes focus. `layered` makes it layered and applies the style's
    /// click-through.
    pub(crate) fn popup(
        &mut self,
        class: &str,
        title: &str,
        (x, y, width, height): (i32, i32, i32, i32),
        style: OverlayStyle,
        layered: bool,
    ) -> Option<isize> {
        let instance = module()?;
        let plain = OverlayStyle {
            click_through: false,
            ..style
        };
        let rect = OverlayRect {
            x,
            y,
            width,
            height,
        };
        let hwnd = rightkit_overlay::windows::create_overlay_window(
            instance as isize,
            class,
            title,
            rect,
            if layered { plain } else { style },
        );
        if hwnd == 0 {
            report(self.on_error, "CreateWindowExW");
            return None;
        }
        if layered {
            rightkit_overlay::windows::apply_style(hwnd, style);
        }
        self.windows.push(hwnd);
        Some(hwnd)
    }

    pub(crate) fn set_alpha(&self, window: isize, alpha: u8) {
        // SAFETY: `window` is a live layered window this thread created.
        if unsafe { SetLayeredWindowAttributes(window as HWND, 0, alpha, LWA_ALPHA) } == 0 {
            report(self.on_error, "SetLayeredWindowAttributes");
        }
    }

    pub(crate) fn set_text(&self, control: isize, text: &str) {
        let text = wide(text);
        // SAFETY: `control` is a live window of this thread; `text` is NUL-terminated and outlives
        // the call.
        if unsafe { SetWindowTextW(control as HWND, text.as_ptr()) } == 0 {
            report(self.on_error, "SetWindowTextW");
        }
    }
}

impl Drop for Popups<'_> {
    fn drop(&mut self) {
        for window in self.windows.drain(..) {
            // SAFETY: created by this thread and destroyed once, here.
            if unsafe { DestroyWindow(window as HWND) } == 0 {
                report(self.on_error, "DestroyWindow");
            }
        }
    }
}

/// A child `STATIC` or `BUTTON` in the system's UI font. `frame` is left, top, width, height.
pub(crate) fn control(
    parent: isize,
    class: &str,
    text: &str,
    (x, y, width, height): (i32, i32, i32, i32),
    id: usize,
) -> Option<isize> {
    let instance = module()?;
    let class = wide(class);
    let text = wide(text);
    // SAFETY: both strings are NUL-terminated and outlive the call; `parent` is a live window of
    // this thread and the menu argument carries the child id.
    let child = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE,
            x,
            y,
            width,
            height,
            parent as HWND,
            id as *mut c_void,
            instance,
            std::ptr::null(),
        )
    };
    if child.is_null() {
        return None;
    }
    // SAFETY: a stock object is shared and never needs deleting.
    let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) };
    // SAFETY: WM_SETFONT carries a font handle and a redraw flag, no pointers.
    unsafe { SendMessageW(child, WM_SETFONT, font as usize, 1) };
    Some(child as isize)
}

pub(crate) fn show_noactivate(window: isize) {
    // SAFETY: shows a window this thread created, without activating it.
    unsafe { ShowWindow(window as HWND, SW_SHOWNOACTIVATE) };
}

pub(crate) fn pump() {
    // SAFETY: MSG is a plain C structure for which all zeroes is a valid value.
    let mut message: MSG = unsafe { std::mem::zeroed() };
    // SAFETY: `message` is a live MSG; a null window filter reads this thread's own queue.
    while unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
        // SAFETY: `message` was just filled by PeekMessageW and outlives both calls.
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}
