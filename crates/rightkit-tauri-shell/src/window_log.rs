//! What happened to each window, one line per step, in `window.log` beside the window state. A close button that does
//! nothing then leaves the same trace in every app: whether the close was asked for, refused, or ended the window.

use std::path::PathBuf;

use tauri::{AppHandle, Manager, RunEvent, WindowEvent, Wry};

use crate::startup_log::StartupLog;

const LOG: StartupLog = StartupLog {
    file_name: "window.log",
    max_bytes: 256 * 1024,
    max_line_chars: 300,
};

struct Folder(PathBuf);

/// The steps are kept in `folder` from here on.
pub(crate) fn keep_in(app: &AppHandle<Wry>, folder: PathBuf) {
    app.manage(Folder(folder));
}

/// Record one step of the window `label`. The shell records `created`, `close_asked`, `close_refused`, `hidden` and
/// `closed` itself; an app that builds a window on its own adds `create_failed` with the error.
pub fn note(app: &AppHandle<Wry>, label: &str, step: &str, detail: &str) {
    let Some(folder) = app.try_state::<Folder>() else {
        return;
    };
    let line = line(label, std::process::id(), detail);
    if let Err(error) = LOG.record_in(&folder.0, step, &line) {
        eprintln!(
            "[window] {step} {line}: not written to {}: {error}",
            LOG.file_name
        );
    }
}

fn line(label: &str, pid: u32, detail: &str) -> String {
    let line = format!("window={label} pid={pid} {detail}");
    line.trim_end().to_owned()
}

/// The steps the event loop tells.
pub(crate) fn event(app: &AppHandle<Wry>, event: &RunEvent) {
    if let RunEvent::WindowEvent { label, event, .. } = event {
        match event {
            WindowEvent::CloseRequested { .. } => note(app, label, "close_asked", ""),
            WindowEvent::Destroyed => note(app, label, "closed", ""),
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "../tests/private/window_log.rs"]
mod tests;
