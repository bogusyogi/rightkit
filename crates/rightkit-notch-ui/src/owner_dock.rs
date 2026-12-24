//! The docked window as a read-only view for the program that started the host
//! (`rightkit_automation::owner_view`): the caller is admitted, one window is made that is on no
//! display, drawn like a docked panel, and each picture request is answered from the last frame.
//! Nothing is read from the desktop and no input is taken.

use crate::dock::{self, DockHost};
use crate::monitors;
use crate::panels::notch_bounds;
use rightkit_automation::offscreen::{Rect, offscreen_frame};
use rightkit_automation::owner_view::{self, Frames};
use rightkit_win_ui::canvas::Canvas;
use rightkit_win_ui::raii::{ClassGuard, OwnedWindow, hwnd_key};
use rightkit_win_ui::surface;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{E_FAIL, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, HTTRANSPARENT, MA_NOACTIVATE, PostQuitMessage,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_GETOBJECT, WM_MOUSEACTIVATE, WM_NCHITTEST, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{Error, PCWSTR};

/// The limits of one picture.
const MAX_PIXELS: usize = 2_097_152;
const MAX_PNG_BYTES: usize = 8 * 1024 * 1024;

static PASSIVE: AtomicBool = AtomicBool::new(false);
static FRAME: Frames = Frames::new(MAX_PIXELS, MAX_PNG_BYTES);

/// What the view needs from the host besides its docked windows.
pub trait OwnerHost: DockHost {
    /// Answers `WM_GETOBJECT` for the one window.
    fn accessibility(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM)
    -> Option<LRESULT>;
}

/// The host's own words for the view.
pub struct View {
    /// The one command line argument that asks for it.
    pub argument: &'static str,
    /// The bytes the caller writes first.
    pub introduction: &'static [u8],
    /// The window's title.
    pub title: PCWSTR,
}

/// Whether this process is the owner's view, whose frames go to [`publish`] and not the screen.
pub fn active() -> bool {
    PASSIVE.load(Ordering::Relaxed)
}

/// Runs the view until the caller closes its pipe, then tears the windows down. `prepare` loads
/// what drawing needs, after the caller is admitted; `read` takes the readings the one frame
/// shows. Ends 2 for other arguments, 3 for a caller not admitted, 1 when the view failed.
pub fn run<H: OwnerHost>(
    view: &View,
    parent_proven: impl FnOnce() -> bool,
    prepare: impl FnOnce(),
    read: impl FnOnce(),
) -> ExitCode {
    PASSIVE.store(true, Ordering::Relaxed);
    if let Err(code) = owner_view::admit(view.argument, view.introduction, parent_proven) {
        return ExitCode::from(code);
    }
    prepare();
    let result = serve::<H>(view, read);
    dock::teardown(&H::HOST);
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn serve<H: OwnerHost>(view: &View, read: impl FnOnce()) -> Result<(), Error> {
    // SAFETY: null module name asks Windows for this executable's module handle.
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }?.into();
    let _class = ClassGuard::register(H::CLASS, Some(window_proc::<H>), instance)?;
    let monitors = monitors::enumerate(H::LAST_ERROR).ok_or_else(Error::from_thread)?;
    let placed = dock::desired_placements(&H::HOST, &monitors)
        .into_iter()
        .next()
        .ok_or_else(Error::from_thread)?;
    let docked = notch_bounds(monitors::work_area(placed.spec.bounds), placed.slot);
    let displays: Vec<_> = monitors
        .iter()
        .map(|m| {
            let b: RECT = m.bounds.into();
            Rect::new(
                b.left as f64,
                b.top as f64,
                (b.right - b.left) as f64,
                (b.bottom - b.top) as f64,
            )
        })
        .collect();
    let frame = offscreen_frame(&displays, (docked.width() as f64, docked.height() as f64))
        .map_err(|_| Error::from_thread())?;
    // SAFETY: the class is registered above and outlives this window. No
    // parent, menu or creation data is supplied. Both strings are static.
    let window = OwnedWindow::adopt(unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            H::CLASS,
            view.title,
            WS_POPUP,
            frame.x as i32,
            frame.y as i32,
            docked.width(),
            docked.height(),
            None,
            None,
            Some(instance),
            None,
        )
    }?);
    let key = window.key();
    H::HOST.state(|held, _| {
        held.panels.push(dock::Panel::new(
            placed.spec.id,
            placed.spec.bounds,
            placed.slot,
            window,
        ));
    });
    read();
    let reading = H::HOST.read();
    dock::redraw(&H::HOST, key, &reading);
    if !H::HOST.state(|held, _| {
        held.panels
            .iter()
            .any(|p| p.window.key() == key && p.published.is_some())
    }) {
        return Err(Error::from_thread());
    }
    let number = u32::try_from(key).map_err(|_| Error::from(E_FAIL))?;
    if number == 0
        || !owner_view::window_is_offscreen(key)
        || owner_view::reply(number, b'W', &[]).is_err()
    {
        return Err(Error::from(E_FAIL));
    }
    // SAFETY: this is the thread that created the panel and owns its message queue.
    let ui_thread = unsafe { GetCurrentThreadId() };
    std::thread::Builder::new()
        .name("notch-owner".into())
        .spawn(move || {
            FRAME.serve(number, key);
            // SAFETY: this ends only our own message loop when the caller closes its
            // pipe or sends a request outside the read-only protocol.
            if !owner_view::quit_message_loop(ui_thread) {
                std::process::exit(1);
            }
        })
        .map_err(|_| Error::from(E_FAIL))?;
    dock::message_loop()
}

/// Presents a panel's frame and keeps it for the next picture, for [`DockHost::present`] while
/// [`active`].
pub fn publish(window: HWND, canvas: &Canvas) -> Result<(), Error> {
    let mut frame =
        surface::Surface::new(canvas.width, canvas.height).ok_or_else(|| Error::from(E_FAIL))?;
    frame.copy_from(canvas);
    FRAME.publish(
        hwnd_key(window),
        canvas.width,
        canvas.height,
        &canvas.pixels,
        || frame.present(window, None, 255),
        || Error::from(E_FAIL),
    )
}

/// Puts a panel's frame where this process shows it: kept for the caller's next picture while
/// [`active`], else drawn on the screen.
pub fn show(window: HWND, canvas: &Canvas) -> Result<(), Error> {
    if active() {
        publish(window, canvas)
    } else {
        surface::present(window, canvas, None)
    }
}

extern "system" fn window_proc<H: OwnerHost>(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Windows supplies the window procedure arguments; all delegated calls preserve them.
    unsafe {
        match message {
            WM_GETOBJECT => {
                if let Some(result) = H::accessibility(hwnd, message, wparam, lparam) {
                    return result;
                }
            }
            WM_NCHITTEST => return LRESULT(HTTRANSPARENT as isize),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                dock::hide_or_show::<H>(hwnd, true, "owner display change");
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}
