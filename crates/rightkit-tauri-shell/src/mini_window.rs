//! Mini mode for one window: it becomes small, stays above other windows and sits in a corner of its screen. Leaving it
//! puts the window back where it was, and remembers the small one's size and corner for the next time.
//!
//! The app decides what turns it on (a button, a global shortcut) and what follows it. While it is on, the window's
//! geometry is not saved as its normal one.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use tauri::{LogicalSize, Manager, PhysicalPosition, PhysicalSize, Runtime, Window};

use crate::ShellState;

/// What the app decides. Logical pixels.
#[derive(Debug, Clone, Copy)]
pub struct MiniSpec {
    /// Size of the small window the first time.
    pub size: LogicalSize<f64>,
    /// Smallest size the small window can be dragged to.
    pub smallest: LogicalSize<f64>,
    /// The window's usual minimum size (`minWidth` and `minHeight` in `tauri.conf.json`), put back on leaving. A
    /// remembered small size is not larger than this.
    pub normal_smallest: LogicalSize<f64>,
    /// Distance from the edges of the screen's work area.
    pub margin: f64,
}

/// The window as it was before mini mode.
struct Before {
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    maximized: bool,
    /// It got all the way into mini mode, so where it is now is worth remembering.
    arrived: bool,
}

/// How the small window was left. Logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Place {
    width: f64,
    height: f64,
    right: bool,
    bottom: bool,
}

impl Place {
    fn first(spec: &MiniSpec) -> Self {
        Place {
            width: spec.size.width,
            height: spec.size.height,
            right: true,
            bottom: true,
        }
    }

    /// A size from a file is held to what the window can be.
    fn size(self, spec: &MiniSpec) -> LogicalSize<f64> {
        let fit = |v: f64, least: f64, most: f64| {
            if v.is_finite() {
                v.min(most).max(least)
            } else {
                least
            }
        };
        LogicalSize::new(
            fit(self.width, spec.smallest.width, spec.normal_smallest.width),
            fit(
                self.height,
                spec.smallest.height,
                spec.normal_smallest.height,
            ),
        )
    }
}

/// Mini mode of one window.
pub struct MiniWindow {
    spec: MiniSpec,
    file: PathBuf,
    before: Mutex<Option<Before>>,
}

impl MiniWindow {
    /// `file` keeps how the small window was left; the app names it.
    pub fn new(file: PathBuf, spec: MiniSpec) -> Self {
        Self {
            spec,
            file,
            before: Mutex::new(None),
        }
    }

    pub fn is_on(&self) -> bool {
        self.before().is_some()
    }

    fn before(&self) -> MutexGuard<'_, Option<Before>> {
        self.before.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Turns mini mode on or off; `Ok(false)` when it already was. A window with child web views is a [`Window`], not a
    /// `WebviewWindow`, so the caller passes that. If a step fails, mini mode counts as on: turning it off restores the
    /// window.
    pub fn set<R: Runtime>(&self, window: &Window<R>, on: bool) -> Result<bool, String> {
        let mut before = self.before();
        if before.is_some() == on {
            return Ok(false);
        }
        let text = |e: tauri::Error| e.to_string();
        if on {
            let as_it_was = Before {
                maximized: window.is_maximized().map_err(text)?,
                position: window.outer_position().map_err(text)?,
                size: window.inner_size().map_err(text)?,
                arrived: false,
            };
            hold_state(window);
            // Kept before anything is changed, so a step that fails half way can still be undone.
            let saved = before.insert(as_it_was);
            if window.is_fullscreen().map_err(text)? {
                window.set_fullscreen(false).map_err(text)?;
            }
            if saved.maximized {
                window.unmaximize().map_err(text)?;
            }
            window
                .set_min_size(Some(self.spec.smallest))
                .map_err(text)?;
            let place = self.place();
            let size = place.size(&self.spec);
            window.set_size(size).map_err(text)?;
            if let Some(screen) = window.current_monitor().map_err(text)? {
                let scale = screen.scale_factor();
                let area = screen.work_area();
                window
                    .set_position(corner(
                        place,
                        area.position,
                        area.size,
                        size.to_physical(scale),
                        (self.spec.margin * scale) as i32,
                    ))
                    .map_err(text)?;
            }
            window.set_always_on_top(true).map_err(text)?;
            saved.arrived = true;
        } else if let Some(saved) = before.as_ref() {
            if saved.arrived {
                if let Err(e) = self.remember(window) {
                    eprintln!("rightkit-tauri-shell: the small window was not remembered: {e}");
                }
            }
            window.set_always_on_top(false).map_err(text)?;
            window
                .set_min_size(Some(self.spec.normal_smallest))
                .map_err(text)?;
            window.set_size(saved.size).map_err(text)?;
            window.set_position(saved.position).map_err(text)?;
            if saved.maximized {
                window.maximize().map_err(text)?;
            }
            // Dropped only now: a failed restore keeps what is needed to try again.
            *before = None;
            release_state(window);
        }
        Ok(true)
    }

    fn place(&self) -> Place {
        std::fs::read_to_string(&self.file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_else(|| Place::first(&self.spec))
    }

    fn remember<R: Runtime>(&self, window: &Window<R>) -> Result<(), String> {
        let text = |e: tauri::Error| e.to_string();
        let Some(screen) = window.current_monitor().map_err(text)? else {
            return Ok(());
        };
        let area = screen.work_area();
        let at = window.outer_position().map_err(text)?;
        let own = window.inner_size().map_err(text)?;
        let size = own.to_logical::<f64>(screen.scale_factor());
        let place = Place {
            width: size.width,
            height: size.height,
            right: far_half(area.position.x, area.size.width, at.x, own.width),
            bottom: far_half(area.position.y, area.size.height, at.y, own.height),
        };
        let bytes = serde_json::to_vec(&place).map_err(|e| e.to_string())?;
        rightkit_fs::atomic_write_private(&self.file, &bytes).map_err(|e| e.to_string())
    }
}

/// Save what a move just before this left to be saved later, then stop saving.
fn hold_state<R: Runtime>(window: &Window<R>) {
    if let Some(shell) = window.try_state::<ShellState>() {
        if shell.modules.contains(crate::Module::WindowState) {
            shell
                .windows
                .save_now_or_warn(window.app_handle(), window.label());
        }
        shell.windows.hold(window.label());
    }
}

fn release_state<R: Runtime>(window: &Window<R>) {
    if let Some(shell) = window.try_state::<ShellState>() {
        shell.windows.release(window.label());
    }
}

/// The chosen corner of a work area, `margin` away from its edges.
fn corner(
    place: Place,
    area: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    window: PhysicalSize<u32>,
    margin: i32,
) -> PhysicalPosition<i32> {
    let along = |far: bool, start: i32, length: u32, own: u32| {
        let room = length.saturating_sub(own) as i32;
        start
            + if far {
                (room - margin).max(0)
            } else {
                margin.min(room)
            }
    };
    PhysicalPosition::new(
        along(place.right, area.x, size.width, window.width),
        along(place.bottom, area.y, size.height, window.height),
    )
}

/// Whether the middle of a window lies in the far half of its screen.
fn far_half(start: i32, length: u32, window: i32, own: u32) -> bool {
    i64::from(window) * 2 + i64::from(own) > i64::from(start) * 2 + i64::from(length)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: MiniSpec = MiniSpec {
        size: LogicalSize {
            width: 480.0,
            height: 310.0,
        },
        smallest: LogicalSize {
            width: 320.0,
            height: 220.0,
        },
        normal_smallest: LogicalSize {
            width: 960.0,
            height: 560.0,
        },
        margin: 16.0,
    };

    // rk-test: pure
    #[test]
    fn it_sits_in_the_corner_and_never_leaves_the_screen() {
        let first = Place::first(&SPEC);
        let window = PhysicalSize::new(480, 310);
        let at = |x, y, w, h| {
            corner(
                first,
                PhysicalPosition::new(x, y),
                PhysicalSize::new(w, h),
                window,
                16,
            )
        };
        assert_eq!(at(0, 0, 1920, 1040), PhysicalPosition::new(1424, 714));
        assert_eq!(at(-1920, 100, 1920, 1080), PhysicalPosition::new(-496, 854));
        assert_eq!(at(0, 0, 400, 300), PhysicalPosition::new(0, 0));
        let top_left = Place {
            right: false,
            bottom: false,
            ..first
        };
        let area = (PhysicalPosition::new(100, 0), PhysicalSize::new(1920, 1040));
        assert_eq!(
            corner(top_left, area.0, area.1, window, 16),
            PhysicalPosition::new(116, 16)
        );
    }

    // rk-test: pure
    #[test]
    fn the_nearest_corner_and_a_sane_size_are_remembered() {
        assert!(far_half(0, 1920, 1424, 480));
        assert!(!far_half(0, 1920, 100, 480));
        assert!(far_half(-1920, 1920, -496, 480));
        let odd = Place {
            width: f64::NAN,
            height: 9e9,
            ..Place::first(&SPEC)
        };
        assert_eq!(odd.size(&SPEC), LogicalSize::new(320.0, 560.0));
        assert_eq!(Place::first(&SPEC).size(&SPEC), SPEC.size);
    }
}
