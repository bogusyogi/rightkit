//! A read-only view of one of a host's windows, for the program that started the host: an
//! introduction on stdin admits the caller, a window that is never on a display is drawn, and each
//! one-byte request on stdin is answered on stdout with a picture of what was drawn. Nothing is
//! read from the desktop.
//!
//! A reply is the request byte, the window number and the length (both big-endian `u32`), then
//! the bytes.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
#[cfg(windows)]
use std::sync::Mutex;

/// The one request for a picture.
#[cfg(windows)]
const PICTURE: u8 = b'P';

/// Admits the caller when this program got exactly `argument`, `parent_proven` holds and stdin
/// starts with `introduction`; else the exit code to end with: 2 for other arguments, 3 for an
/// unproven or unintroduced caller.
pub fn admit(
    argument: &str,
    introduction: &[u8],
    parent_proven: impl FnOnce() -> bool,
) -> Result<(), u8> {
    if std::env::args_os().skip(1).ne([OsStr::new(argument)]) {
        return Err(2);
    }
    let mut intro = vec![0; introduction.len()];
    if !parent_proven() || io::stdin().read_exact(&mut intro).is_err() || intro != introduction {
        return Err(3);
    }
    Ok(())
}

/// Writes one reply.
pub fn reply(window: u32, op: u8, bytes: &[u8]) -> io::Result<()> {
    let mut output = io::stdout().lock();
    output.write_all(&[op])?;
    output.write_all(&window.to_be_bytes())?;
    output.write_all(&(bytes.len() as u32).to_be_bytes())?;
    output.write_all(bytes)?;
    output.flush()
}

/// Whether this process's window has an area, is on no monitor and is not visible.
#[cfg(windows)]
pub fn window_is_offscreen(window: isize) -> bool {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{MonitorFromRect, MONITOR_DEFAULTTONULL};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible};

    let hwnd = HWND(window as *mut std::ffi::c_void);
    let mut rect = RECT::default();
    // SAFETY: plain window queries into a local rectangle. No pixels are read from the desktop.
    unsafe {
        GetWindowRect(hwnd, &mut rect).is_ok()
            && rect.right > rect.left
            && rect.bottom > rect.top
            && MonitorFromRect(&rect, MONITOR_DEFAULTTONULL).is_invalid()
            && !IsWindowVisible(hwnd).as_bool()
    }
}

/// Posts the quit message to a thread's message loop; `false` when Windows refused.
#[cfg(windows)]
pub fn quit_message_loop(thread: u32) -> bool {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

    // SAFETY: no pointers are passed, only a thread id and a message.
    unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok()
}

#[cfg(windows)]
struct Frame {
    window: isize,
    width: usize,
    height: usize,
    /// Premultiplied `0xAARRGGBB`.
    pixels: Vec<u32>,
}

/// The last frame the host drew, with the limits of a picture of it.
#[cfg(windows)]
pub struct Frames {
    last: Mutex<Option<Frame>>,
    max_pixels: usize,
    max_png_bytes: usize,
}

#[cfg(windows)]
impl Frames {
    pub const fn new(max_pixels: usize, max_png_bytes: usize) -> Self {
        Self {
            last: Mutex::new(None),
            max_pixels,
            max_png_bytes,
        }
    }

    /// Keeps the frame once `present` has shown it, with no picture taken in between.
    pub fn publish<E>(
        &self,
        window: isize,
        width: usize,
        height: usize,
        pixels: &[u32],
        present: impl FnOnce() -> Result<(), E>,
        poisoned: impl FnOnce() -> E,
    ) -> Result<(), E> {
        let Ok(mut last) = self.last.lock() else {
            return Err(poisoned());
        };
        present()?;
        *last = Some(Frame {
            window,
            width,
            height,
            pixels: pixels.to_vec(),
        });
        Ok(())
    }

    /// The window's last frame as a PNG with straight alpha, within the limits.
    fn png(&self, window: isize) -> Option<Vec<u8>> {
        let last = self.last.lock().ok()?;
        let frame = last.as_ref()?;
        let pixels = frame.width.checked_mul(frame.height)?;
        if frame.window != window
            || pixels == 0
            || pixels > self.max_pixels
            || pixels != frame.pixels.len()
        {
            return None;
        }
        let mut rgba = Vec::with_capacity(pixels * 4);
        for &pixel in &frame.pixels {
            let [a, r, g, b] = pixel.to_be_bytes();
            let straight = |c: u8| {
                if a == 0 {
                    return 0;
                }
                ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
            };
            rgba.extend_from_slice(&[straight(r), straight(g), straight(b), a]);
        }
        let png = crate::png::encode_rgba(
            u32::try_from(frame.width).ok()?,
            u32::try_from(frame.height).ok()?,
            &rgba,
        )?;
        (png.len() <= self.max_png_bytes).then_some(png)
    }

    /// Answers picture requests for `window` until stdin closes, another request arrives, the
    /// window is no longer off screen or a reply cannot be written.
    pub fn serve(&self, number: u32, window: isize) {
        let mut request = [0u8];
        while io::stdin().read_exact(&mut request).is_ok() && request == [PICTURE] {
            if !window_is_offscreen(window) {
                break;
            }
            let Some(png) = self.png(window) else { break };
            if !window_is_offscreen(window) || reply(number, PICTURE, &png).is_err() {
                break;
            }
        }
    }
}
