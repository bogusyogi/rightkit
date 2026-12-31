//! What a dedicated offscreen QA binary (`offscreen-qa`) does in place of the desktop: its windows are never shown, so the pointer
//! is the last one posted to them, and each finished frame goes to a picture file. Never part of an installed app.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use super::bitmap::bitmap;

/// The folder that gets the newest frame of each overlay, as `<overlay name>.bmp`.
const FRAMES: &str = "RIGHTKIT_OFFSCREEN_FRAMES";

/// Keeps the newest frame of the overlay `name`. The file is replaced whole, so a reader never sees half a picture.
pub(super) fn keep_frame(name: &str, pixels: &[u32], stride: usize, width: usize, height: usize) {
    let Some(folder) = std::env::var_os(FRAMES).map(PathBuf::from) else {
        return;
    };
    let Some(file) = bitmap(pixels, stride, width, height) else {
        return;
    };
    let part = folder.join(format!("{name}.part"));
    if std::fs::write(&part, file).is_ok() {
        let _ = std::fs::rename(&part, folder.join(format!("{name}.bmp")));
    }
}

/// The one pointer of the process, in screen pixels: where the last posted move put it.
static POINTER: Mutex<Option<(i32, i32)>> = Mutex::new(None);

pub(super) fn post_pointer(at: Option<(i32, i32)>) {
    *POINTER.lock().unwrap_or_else(PoisonError::into_inner) = at;
}

/// The pointer of an offscreen QA binary: the last one posted to an overlay, in physical screen pixels.
pub fn pointer() -> Option<(i32, i32)> {
    *POINTER.lock().unwrap_or_else(PoisonError::into_inner)
}
