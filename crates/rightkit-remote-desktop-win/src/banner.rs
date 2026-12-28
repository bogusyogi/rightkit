//! A small window above every other, with one line of text and buttons, shown while a device sees
//! this computer.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::mpsc;
use std::thread::JoinHandle;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetSystemMetrics, PostThreadMessageW, RegisterClassW, TranslateMessage, HMENU, MSG,
    SM_CXSCREEN, SM_CYSCREEN, WINDOW_EX_STYLE, WINDOW_STYLE, WM_COMMAND, WM_QUIT, WNDCLASSW,
    WS_BORDER, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

const CLASS: PCWSTR = w!("RightKitRemoteDesktopBanner");
const FIRST_BUTTON: usize = 100;

type Press = Box<dyn Fn(usize)>;

thread_local! {
    static PRESS: RefCell<Option<Press>> = const { RefCell::new(None) };
}

/// The shown banner; dropping it removes the window.
pub struct Banner {
    thread: u32,
    join: Option<JoinHandle<()>>,
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_COMMAND {
        if let Some(index) = (wparam.0 & 0xffff).checked_sub(FIRST_BUTTON) {
            PRESS.with(|press| {
                if let Some(press) = press.borrow().as_ref() {
                    press(index);
                }
            });
            return LRESULT(0);
        }
    }
    // SAFETY: the system's own arguments, passed on unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn create(text: &str, buttons: &[String]) -> windows::core::Result<HWND> {
    // SAFETY: every pointer handed to the system outlives its call; the class and its procedure
    // live as long as the process.
    unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None)?);
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: CLASS,
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as usize as *mut c_void),
            ..Default::default()
        };
        // Zero only means the class is already registered.
        RegisterClassW(&class);
        let dpi = GetDpiForSystem().max(96) as i32;
        let scale = |value: i32| value * dpi / 96;
        let count = i32::try_from(buttons.len()).unwrap_or(0);
        let width = scale(380 + 150 * count);
        let height = scale(52);
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            CLASS,
            WS_POPUP | WS_BORDER | WS_VISIBLE,
            (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
            GetSystemMetrics(SM_CYSCREEN) - height - scale(72),
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )?;
        let child = |class: PCWSTR, label: &str, x: i32, w: i32, id: usize| {
            let label = wide(label);
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                PCWSTR(label.as_ptr()),
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0),
                x,
                scale(11),
                w,
                scale(30),
                Some(window),
                Some(HMENU(id as *mut c_void)),
                Some(instance),
                None,
            )
        };
        child(w!("STATIC"), text, scale(14), scale(350), 0)?;
        for (index, label) in buttons.iter().enumerate() {
            let at = scale(370 + 150 * i32::try_from(index).unwrap_or(0));
            child(w!("BUTTON"), label, at, scale(140), FIRST_BUTTON + index)?;
        }
        Ok(window)
    }
}

impl Banner {
    /// Shows `text` with `buttons`; `press` gets the index of a pressed button on the banner's
    /// thread. `None` when the window cannot be made.
    pub fn show(
        text: String,
        buttons: Vec<String>,
        press: impl Fn(usize) + Send + 'static,
    ) -> Option<Self> {
        let (ready, made) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("remote-desktop-banner".to_owned())
            .spawn(move || {
                PRESS.with(|slot| *slot.borrow_mut() = Some(Box::new(press)));
                let Ok(window) = create(&text, &buttons) else {
                    let _ = ready.send(None);
                    return;
                };
                // SAFETY: takes no arguments.
                let _ = ready.send(Some(unsafe { GetCurrentThreadId() }));
                let mut message = MSG::default();
                // SAFETY: `message` is writable and the window belongs to this thread.
                unsafe {
                    while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                    let _ = DestroyWindow(window);
                }
            })
            .ok()?;
        let thread = made.recv().ok().flatten()?;
        Some(Self {
            thread,
            join: Some(join),
        })
    }
}

impl Drop for Banner {
    fn drop(&mut self) {
        // SAFETY: posts a plain quit message to the banner's own thread.
        let posted = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if posted.is_ok() {
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }
}
