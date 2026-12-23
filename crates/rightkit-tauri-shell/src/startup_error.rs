//! Native fatal-startup dialog and the window icon (#498): what an app shows when it cannot start,
//! before any webview exists, and the icon the taskbar and Dock use for a window.
//!
//! The dialog is the platform's own: `MessageBoxW` on Windows, `display alert` through `osascript` on
//! macOS. Its text is passed as separate arguments, never spliced into a script, so a message with
//! quotes or AppleScript cannot change what runs. Elsewhere the message goes to stderr.
//!
//! With [`StartupErrorOptions::give_up_after`] the dialog also closes itself, so an unattended launch
//! cannot hang on it.

use std::time::Duration;

/// The macOS dialog [`show_with`] draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum MacosDialog {
    /// `display alert ... as critical` (the default).
    #[default]
    AlertCritical,
    /// `display dialog` with the title bar text, one `OK` default button and the stop icon.
    DialogStop,
}

/// Look and stderr text of the dialog for [`show_with`]. `Default` is exactly what [`show`] does.
#[derive(Clone, Debug, Default)]
pub struct StartupErrorOptions {
    macos_dialog: MacosDialog,
    windows_foreground: bool,
    stderr_prefix: String,
    failure_note: bool,
    time_limit: Option<Duration>,
}

impl StartupErrorOptions {
    /// The defaults of [`show`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Which dialog macOS shows (default [`MacosDialog::AlertCritical`]).
    #[must_use]
    pub fn macos_dialog(mut self, dialog: MacosDialog) -> Self {
        self.macos_dialog = dialog;
        self
    }

    /// Windows only: add `MB_SETFOREGROUND` so the box comes to the front of a process that has no
    /// window yet (default off).
    #[must_use]
    pub fn windows_foreground(mut self, on: bool) -> Self {
        self.windows_foreground = on;
        self
    }

    /// Text put at the start of every stderr line, for example `"[myapp] "` (default empty).
    #[must_use]
    pub fn stderr_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.stderr_prefix = prefix.into();
        self
    }

    /// macOS only: when `osascript` cannot be started, print `could not show the start-up error: <error>`
    /// instead of the title and message (default off: the title and message are printed).
    #[must_use]
    pub fn failure_note(mut self, on: bool) -> Self {
        self.failure_note = on;
        self
    }

    /// Close the dialog by itself after `limit` (whole seconds, rounded up, at least one). The
    /// message is then always printed to stderr first, as `<stderr_prefix><message>`, and a dialog
    /// that cannot be shown prints `<stderr_prefix>the alert was not shown (<error>)`.
    ///
    /// Each platform's own time limit is used, so no deadline kills the process under the user:
    /// `giving up after` through `osascript` on macOS, a `WScript.Shell` popup through PowerShell
    /// on Windows (text in environment variables, never on the command line) and `zenity
    /// --timeout` elsewhere. The dialog is an owned child of `rightkit-child-process`.
    #[must_use]
    pub fn give_up_after(mut self, limit: Duration) -> Self {
        self.time_limit = Some(limit);
        self
    }
}

/// Show a blocking, modal error dialog with `title` and `message`. Returns once the person dismisses
/// it. Use it only when the app cannot continue; the app then exits.
pub fn show(title: &str, message: &str) {
    show_with(title, message, &StartupErrorOptions::default());
}

/// [`show`] with the dialog style and stderr text chosen through [`StartupErrorOptions`].
pub fn show_with(title: &str, message: &str, options: &StartupErrorOptions) {
    if let Some(limit) = options.time_limit {
        show_timed(title, message, options, limit);
        return;
    }
    #[cfg(windows)]
    show_windows(title, message, options);
    #[cfg(target_os = "macos")]
    show_macos(title, message, options);
    #[cfg(not(any(windows, target_os = "macos")))]
    eprintln!("{}{title}: {message}", options.stderr_prefix);
}

#[cfg(windows)]
fn show_windows(title: &str, message: &str, options: &StartupErrorOptions) {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            hwnd: *mut std::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            kind: u32,
        ) -> i32;
    }
    const MB_OK: u32 = 0x0000_0000;
    const MB_ICONERROR: u32 = 0x0000_0010;
    const MB_SETFOREGROUND: u32 = 0x0001_0000;
    let kind = MB_OK
        | MB_ICONERROR
        | if options.windows_foreground {
            MB_SETFOREGROUND
        } else {
            0
        };
    let wide = |s: &str| -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let text = wide(message);
    let caption = wide(title);
    // SAFETY: both buffers are NUL-terminated UTF-16 and live for the call; a null owner window makes
    // the box application-modal.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), kind);
    }
}

#[cfg(target_os = "macos")]
fn show_macos(title: &str, message: &str, options: &StartupErrorOptions) {
    // The script is fixed; the two strings travel as argv, so no text reaches the script source.
    let (script, first, second) = macos_script(title, message, options);
    let status = std::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            script,
            "-e",
            "end run",
            "--",
            first,
            second,
        ])
        .stdout(std::process::Stdio::null())
        .status();
    if let Err(e) = status {
        let prefix = &options.stderr_prefix;
        if options.failure_note {
            eprintln!("{prefix}could not show the start-up error: {e}");
        } else {
            eprintln!("{prefix}{title}: {message}");
        }
    }
}

/// Which desktop's alert [`timed_alert`] builds.
#[derive(Clone, Copy)]
enum Desktop {
    Mac,
    Windows,
    Other,
}

const THIS_DESKTOP: Desktop = if cfg!(windows) {
    Desktop::Windows
} else if cfg!(target_os = "macos") {
    Desktop::Mac
} else {
    Desktop::Other
};

const MESSAGE_ENV: &str = "RIGHTKIT_STARTUP_ERROR_MESSAGE";
const TITLE_ENV: &str = "RIGHTKIT_STARTUP_ERROR_TITLE";

/// The command of one self-closing alert.
struct TimedAlert {
    program: &'static str,
    args: Vec<String>,
    env: Vec<(&'static str, String)>,
}

fn timed_alert(
    desktop: Desktop,
    title: &str,
    message: &str,
    options: &StartupErrorOptions,
    limit: Duration,
) -> TimedAlert {
    // Zero means "never close" to the popup, so the limit is at least one second.
    let seconds = limit
        .as_secs()
        .saturating_add(u64::from(limit.subsec_nanos() > 0))
        .clamp(1, i32::MAX as u64);
    let owned = |args: &[&str]| args.iter().map(|a| (*a).to_string()).collect::<Vec<_>>();
    match desktop {
        Desktop::Mac => {
            let (script, first, second) = macos_script(title, message, options);
            let script = format!("{script} giving up after {seconds}");
            TimedAlert {
                program: "/usr/bin/osascript",
                args: owned(&[
                    "-e",
                    "on run argv",
                    "-e",
                    &script,
                    "-e",
                    "end run",
                    "--",
                    first,
                    second,
                ]),
                env: Vec::new(),
            }
        }
        Desktop::Windows => {
            // 16 is the stop icon; 0x10000 is MB_SETFOREGROUND.
            let kind = if options.windows_foreground {
                16 | 0x10000
            } else {
                16
            };
            let script = format!(
                "(New-Object -ComObject WScript.Shell).Popup($env:{MESSAGE_ENV}, {seconds}, $env:{TITLE_ENV}, {kind}) | Out-Null"
            );
            TimedAlert {
                program: "powershell.exe",
                args: owned(&["-NoProfile", "-NonInteractive", "-Command", &script]),
                env: vec![
                    (MESSAGE_ENV, message.to_string()),
                    (TITLE_ENV, title.to_string()),
                ],
            }
        }
        Desktop::Other => TimedAlert {
            program: "zenity",
            args: owned(&[
                "--error",
                "--no-markup",
                &format!("--title={title}"),
                &format!("--timeout={seconds}"),
                "--text",
                message,
            ]),
            env: Vec::new(),
        },
    }
}

fn show_timed(title: &str, message: &str, options: &StartupErrorOptions, limit: Duration) {
    let prefix = &options.stderr_prefix;
    eprintln!("{prefix}{message}");
    let plan = timed_alert(THIS_DESKTOP, title, message, options, limit);
    let mut alert = rightkit_child_process::OwnedCommand::new(plan.program);
    if cfg!(windows) {
        alert.windows_hide();
    }
    alert.command_mut().args(&plan.args).envs(plan.env);
    if let Err(error) = alert.spawn().and_then(|mut child| child.wait()) {
        eprintln!("{prefix}the alert was not shown ({error})");
    }
}

/// The fixed AppleScript of a dialog and the two argv strings it reads, in order.
fn macos_script<'a>(
    title: &'a str,
    message: &'a str,
    options: &StartupErrorOptions,
) -> (&'static str, &'a str, &'a str) {
    match options.macos_dialog {
        MacosDialog::AlertCritical => (
            "display alert (item 1 of argv) message (item 2 of argv) as critical",
            title,
            message,
        ),
        MacosDialog::DialogStop => (
            "display dialog (item 1 of argv) with title (item 2 of argv) buttons {\"OK\"} default button \"OK\" with icon stop",
            message,
            title,
        ),
    }
}

/// Set a window's icon (the taskbar and title bar on Windows, the Dock while it is shown on macOS)
/// from PNG bytes the app bundles (#498). Decoding is Tauri's (`image-png`). A bad image is an error,
/// and the window keeps the icon it had.
pub fn set_window_icon(
    window: &tauri::WebviewWindow<tauri::Wry>,
    png: &[u8],
) -> Result<(), crate::ShellError> {
    let image = tauri::image::Image::from_bytes(png)
        .map_err(|e| crate::ShellError::Invalid(format!("window icon: {e}")))?;
    window
        .set_icon(image)
        .map_err(|e| crate::ShellError::Other(format!("window icon: {e}")))
}

/// [`set_window_icon`] for any Tauri runtime, from an already decoded image, and on Windows also
/// the native icon messages: the window's own small (`ICON_SMALL`, `ICON_SMALL2`) and big
/// (`ICON_BIG`) icons are set with `WM_SETICON`, which some Windows shells need before the taskbar
/// stops showing a cached icon. The window owns those handles afterwards; they are never
/// destroyed here. Both steps are always tried; the first error is returned.
pub fn set_window_icon_native<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    icon: &tauri::image::Image<'_>,
) -> Result<(), crate::ShellError> {
    let tauri_result = window
        .set_icon(icon.clone())
        .map_err(|e| crate::ShellError::Other(format!("window icon: {e}")));
    #[cfg(windows)]
    let native_result = wm_seticon(window, icon);
    #[cfg(not(windows))]
    let native_result = Ok(());
    tauri_result.and(native_result)
}

#[cfg(windows)]
fn wm_seticon<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    icon: &tauri::image::Image<'_>,
) -> Result<(), crate::ShellError> {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn CreateIcon(
            instance: *mut c_void,
            width: i32,
            height: i32,
            planes: u8,
            bits_per_pixel: u8,
            and_bits: *const u8,
            xor_bits: *const u8,
        ) -> *mut c_void;
        fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    }
    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;
    const ICON_SMALL2: usize = 2;
    let fail = |what: String| crate::ShellError::Other(format!("window icon WM_SETICON: {what}"));
    let make = || -> Result<*mut c_void, crate::ShellError> {
        let rgba = icon.rgba();
        let pixels = (icon.width() as usize)
            .checked_mul(icon.height() as usize)
            .ok_or_else(|| fail("icon dimensions overflow".into()))?;
        if rgba.len() != pixels * 4 {
            return Err(fail(format!(
                "icon buffer length mismatch: {} bytes for {}x{}",
                rgba.len(),
                icon.width(),
                icon.height()
            )));
        }
        let mut bgra = Vec::with_capacity(rgba.len());
        let mut and_mask = Vec::with_capacity(pixels);
        for px in rgba.as_chunks::<4>().0 {
            bgra.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
            and_mask.push(px[3].wrapping_sub(u8::MAX));
        }
        // SAFETY: the masks are `pixels` bytes and `pixels * 4` bytes for a 1-plane 32-bit icon of
        // the stated size, and live for the call; Windows copies them.
        let handle = unsafe {
            CreateIcon(
                std::ptr::null_mut(),
                icon.width() as i32,
                icon.height() as i32,
                1,
                32,
                and_mask.as_ptr(),
                bgra.as_ptr(),
            )
        };
        if handle.is_null() {
            return Err(fail("CreateIcon failed".into()));
        }
        Ok(handle)
    };
    let hwnd = window
        .hwnd()
        .map_err(|e| fail(format!("window HWND unavailable: {e}")))?
        .0;
    let small = make()?;
    let big = make()?;
    // SAFETY: `hwnd` is this window's live handle and the icon handles were just created; the
    // window owns them after the messages, so they are not destroyed here.
    unsafe {
        SendMessageW(hwnd.cast(), WM_SETICON, ICON_SMALL, small as isize);
        SendMessageW(hwnd.cast(), WM_SETICON, ICON_SMALL2, small as isize);
        SendMessageW(hwnd.cast(), WM_SETICON, ICON_BIG, big as isize);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOSTILE: &str = "it failed\" & (do shell script \"id\") & \"'; calc; '";

    fn minutes() -> Duration {
        Duration::from_secs(120)
    }

    #[test]
    fn a_time_limit_is_off_unless_asked_for() {
        assert_eq!(StartupErrorOptions::new().time_limit, None);
        assert_eq!(
            StartupErrorOptions::new()
                .give_up_after(minutes())
                .time_limit,
            Some(minutes())
        );
    }

    #[test]
    fn the_mac_alert_gives_up_and_keeps_text_out_of_the_script() {
        let plan = timed_alert(
            Desktop::Mac,
            "Cannot start",
            HOSTILE,
            &StartupErrorOptions::new(),
            minutes(),
        );
        assert_eq!(plan.program, "/usr/bin/osascript");
        assert_eq!(
            plan.args[3],
            "display alert (item 1 of argv) message (item 2 of argv) as critical giving up after 120"
        );
        assert_eq!(plan.args[6..], ["--", "Cannot start", HOSTILE]);
    }

    #[test]
    fn the_windows_popup_gives_up_and_keeps_text_out_of_the_command_line() {
        let plan = timed_alert(
            Desktop::Windows,
            HOSTILE,
            HOSTILE,
            &StartupErrorOptions::new(),
            minutes(),
        );
        assert!(plan.args.iter().all(|arg| !arg.contains("it failed")));
        assert!(plan.args[3].contains(", 120, "));
        assert!(plan.args[3].ends_with(", 16) | Out-Null"));
        assert_eq!(
            plan.env,
            [
                (MESSAGE_ENV, HOSTILE.to_string()),
                (TITLE_ENV, HOSTILE.to_string())
            ]
        );
    }

    #[test]
    fn zenity_gives_up_without_markup() {
        let plan = timed_alert(
            Desktop::Other,
            "Cannot start",
            "<b>no</b>",
            &StartupErrorOptions::new(),
            minutes(),
        );
        assert_eq!(
            plan.args,
            [
                "--error",
                "--no-markup",
                "--title=Cannot start",
                "--timeout=120",
                "--text",
                "<b>no</b>"
            ]
        );
    }

    #[test]
    fn a_limit_under_a_second_never_means_forever() {
        for limit in [Duration::ZERO, Duration::from_millis(1)] {
            let plan = timed_alert(Desktop::Other, "t", "m", &StartupErrorOptions::new(), limit);
            assert_eq!(plan.args[3], "--timeout=1");
        }
    }
}
