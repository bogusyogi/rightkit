//! The macOS notify names a companion program posts to this process, and the word posted back
//! about whether the window is visible.

use std::ffi::CString;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, Runtime};

const REPOST: Duration = Duration::from_secs(2);

/// Blocks for the life of the process; run it on its own thread. `visibility` is told when the
/// window labelled `window` shows (again every two seconds while it stays) and when it hides;
/// `notice` is given what was registered for each name posted.
pub fn watch<R: Runtime, T>(
    app: &AppHandle<R>,
    window: &str,
    names: Vec<(String, T)>,
    mut visibility: impl FnMut(bool),
    mut notice: impl FnMut(&T),
) {
    let mut tokens = Vec::new();
    for (name, what) in names {
        let Ok(name) = CString::new(name) else {
            continue;
        };
        let Some(registration) = rightkit_sys::darwin::notify_register(&name) else {
            continue;
        };
        tokens.push((registration.token, what, registration.fd.unwrap_or(-1)));
    }
    let mut visibility_posted: Option<Instant> = None;
    let mut was_visible = false;
    loop {
        let mut timeout: i32 = if was_visible {
            500
        } else if app.get_webview_window(window).is_some() {
            1000
        } else {
            2000
        };
        let fallback = tokens.iter().any(|t| t.2 < 0);
        if fallback {
            timeout = timeout.min(250);
        }
        let fds: Vec<i32> = tokens.iter().filter(|t| t.2 >= 0).map(|t| t.2).collect();
        let mut check_tokens = fallback;
        if fds.is_empty() {
            rightkit_wait::named("a notification or the visibility look")
                .settle(Duration::from_millis(timeout as u64));
        } else {
            let ready = rightkit_sys::darwin::poll_readable(&fds, timeout);
            if !ready.is_empty() {
                check_tokens = true;
                for entry in &ready {
                    let mut dead = entry.broken;
                    if !entry.broken && entry.readable {
                        dead = rightkit_sys::darwin::drain(entry.fd);
                    }
                    if dead {
                        for t in tokens.iter_mut().filter(|t| t.2 == entry.fd) {
                            t.2 = -1;
                        }
                    }
                }
            }
        }
        let visible = app
            .get_webview_window(window)
            .and_then(|window| window.is_visible().ok())
            .unwrap_or(false);
        if visible && (!was_visible || visibility_posted.is_none_or(|at| at.elapsed() >= REPOST)) {
            visibility(true);
            visibility_posted = Some(Instant::now());
        } else if !visible && was_visible {
            visibility(false);
        }
        was_visible = visible;
        for (token, what, _) in tokens.iter().filter(|_| check_tokens) {
            if rightkit_sys::darwin::notify_changed(*token) {
                notice(what);
            }
        }
    }
}
