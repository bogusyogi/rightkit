//! Mini mode for one window: it becomes small, stays above other windows and sits in a corner of its screen. Leaving it
//! puts the window back where it was, and remembers the small one's size and corner for the next time.
//!
//! The app decides what turns it on (a button, a global shortcut) and what follows it. While it is on, the window's
//! geometry is not saved as its normal one.

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, TryLockError};
use std::time::Duration;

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
    was: Full,
    /// Where and how large it was when neither full screen nor maximised: desktop pixels, logical size. None if mini
    /// mode failed before they could be read.
    normal: Option<(PhysicalPosition<i32>, LogicalSize<f64>)>,
    /// It got all the way into mini mode, so where it is now is worth remembering.
    arrived: bool,
}

/// A monitor's work area in desktop pixels, and its scale.
#[derive(Debug, Clone, Copy)]
struct Area {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: f64,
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
    /// Held while the window is being changed, which waits for the main thread. The main thread never waits for it.
    before: Mutex<Option<Before>>,
    on: AtomicBool,
}

impl MiniWindow {
    /// `file` keeps how the small window was left; the app names it.
    pub fn new(file: PathBuf, spec: MiniSpec) -> Self {
        Self {
            spec,
            file,
            before: Mutex::new(None),
            on: AtomicBool::new(false),
        }
    }

    /// Safe on any thread, also while `set` runs.
    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::SeqCst)
    }

    /// Turns mini mode on or off. `Ok(false)` when it already was. A window with child web views is a [`Window`], not
    /// a `WebviewWindow`, so the caller passes that.
    ///
    /// Call it off the main thread (an async command, or `spawn_blocking`): it waits for the window to be out of full
    /// screen and maximised, which takes a while on macOS, and on the main thread that cannot finish while it waits. A
    /// call from the main thread is refused with [`MiniError::MainThread`].
    ///
    /// [`MiniError::Busy`] and [`MiniError::NotReleased`] leave everything as it was. After any other failure on the
    /// way in, mini mode counts as on: turning it off restores the window.
    pub fn set<R: Runtime>(&self, window: &Window<R>, on: bool) -> Result<bool, MiniError> {
        // Rust names the process's first thread "main", which is where the event loop runs.
        if std::thread::current().name() == Some("main") {
            return Err(MiniError::MainThread);
        }
        let mut before = match self.before.try_lock() {
            Ok(before) => before,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return Err(MiniError::Busy),
        };
        if before.is_some() == on {
            return Ok(false);
        }
        if on {
            hold_state(window);
            let was = match leave_full(window) {
                Ok(was) => was,
                Err(e) => {
                    release_state(window);
                    return Err(e);
                }
            };
            // Kept before anything more is changed, so a step that fails half way can still be undone.
            let saved = before.insert(Before {
                was,
                normal: None,
                arrived: false,
            });
            self.on.store(true, Ordering::SeqCst);
            let scale = window.scale_factor().map_err(text)?;
            saved.normal = Some((
                window.outer_position().map_err(text)?,
                window.inner_size().map_err(text)?.to_logical(scale),
            ));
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
            // The small window may itself have been made full screen or maximised: that is not its size.
            let now = leave_full(window)?;
            if saved.arrived && now == Full::default() {
                if let Err(e) = self.remember(window) {
                    eprintln!("rightkit-tauri-shell: the small window was not remembered: {e}");
                }
            }
            window.set_always_on_top(false).map_err(text)?;
            window
                .set_min_size(Some(self.spec.normal_smallest))
                .map_err(text)?;
            if let Some((at, size)) = saved.normal {
                // The monitor it was on may be gone or at another scale. Moved first, so the size is applied there.
                let (at, size) = back_to(at, size, &areas(window)?);
                window.set_position(at).map_err(text)?;
                window.set_size(size).map_err(text)?;
            }
            if saved.was.maximized {
                window.maximize().map_err(text)?;
            }
            if saved.was.fullscreen {
                window.set_fullscreen(true).map_err(text)?;
            }
            // Dropped only now: a failed restore keeps what is needed to try again.
            *before = None;
            self.on.store(false, Ordering::SeqCst);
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

    fn remember<R: Runtime>(&self, window: &Window<R>) -> Result<(), MiniError> {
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
        let bytes = serde_json::to_vec(&place).map_err(|e| MiniError::Window(e.to_string()))?;
        rightkit_fs::atomic_write_private(&self.file, &bytes)
            .map_err(|e| MiniError::Window(e.to_string()))
    }
}

/// Why [`MiniWindow::set`] did not do what was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MiniError {
    /// Another call is changing the window. Nothing was done; ask again.
    Busy,
    /// The call came from the main thread. Nothing was done.
    MainThread,
    /// The window did not leave full screen or maximised in time. It was asked to go back.
    NotReleased,
    /// A window call or the file failed.
    Window(String),
}

impl fmt::Display for MiniError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MiniError::Busy => f.write_str("the window is already being changed"),
            MiniError::MainThread => f.write_str("mini mode cannot be changed on the main thread"),
            MiniError::NotReleased => f.write_str("the window did not leave full screen in time"),
            MiniError::Window(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for MiniError {}

fn text(e: tauri::Error) -> MiniError {
    MiniError::Window(e.to_string())
}

/// How often a window that was asked to leave full screen or maximised is looked at again, and how many times.
const PAUSE: Duration = Duration::from_millis(50);
const LOOKS: u32 = 100;

/// Whether a window is full screen and maximised.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Full {
    fullscreen: bool,
    maximized: bool,
}

/// The part of a window that changes later than the call asking for it.
trait Enlarged {
    /// What was last asked of it.
    fn asked_fullscreen(&self) -> Result<bool, MiniError>;
    /// Full screen, or still on the way out of it.
    fn still_fullscreen(&self) -> Result<bool, MiniError>;
    fn maximized(&self) -> Result<bool, MiniError>;
    fn fill_screen(&self, on: bool) -> Result<(), MiniError>;
    fn fill_area(&self, on: bool) -> Result<(), MiniError>;
    fn pause(&self);

    /// Looks until `still` says no.
    fn until_not(&self, still: fn(&Self) -> Result<bool, MiniError>) -> Result<(), MiniError> {
        for look in 0..=LOOKS {
            if !still(self)? {
                return Ok(());
            }
            if look < LOOKS {
                self.pause();
            }
        }
        Err(MiniError::NotReleased)
    }
}

/// Takes the window out of full screen and out of maximised and waits until it is out of both: only then are its bounds
/// its own. Returns what it was in. A window that does not get out is asked to go back.
fn leave_full(window: &impl Enlarged) -> Result<Full, MiniError> {
    let mut was = Full {
        fullscreen: window.asked_fullscreen()?,
        maximized: false,
    };
    let left = (|| {
        if was.fullscreen {
            window.fill_screen(false)?;
        }
        window.until_not(Enlarged::still_fullscreen)?;
        // Asked after full screen: leaving it can bring a maximised window back.
        was.maximized = window.maximized()?;
        if was.maximized {
            window.fill_area(false)?;
            window.until_not(Enlarged::maximized)?;
        }
        Ok(())
    })();
    if let Err(e) = left {
        let back = (|| {
            if was.maximized {
                window.fill_area(true)?;
            }
            if was.fullscreen {
                window.fill_screen(true)?;
            }
            Ok::<(), MiniError>(())
        })();
        if let Err(again) = back {
            eprintln!("rightkit-tauri-shell: the window was not put back: {again}");
        }
        return Err(e);
    }
    Ok(was)
}

impl<R: Runtime> Enlarged for Window<R> {
    fn asked_fullscreen(&self) -> Result<bool, MiniError> {
        self.is_fullscreen().map_err(text)
    }

    fn still_fullscreen(&self) -> Result<bool, MiniError> {
        // macOS: the window library answers "no" as soon as it has asked; AppKit knows when the window is out.
        #[cfg(target_os = "macos")]
        if in_fullscreen_space(self)? {
            return Ok(true);
        }
        self.asked_fullscreen()
    }

    fn maximized(&self) -> Result<bool, MiniError> {
        self.is_maximized().map_err(text)
    }

    fn fill_screen(&self, on: bool) -> Result<(), MiniError> {
        self.set_fullscreen(on).map_err(text)
    }

    fn fill_area(&self, on: bool) -> Result<(), MiniError> {
        if on {
            self.maximize().map_err(text)
        } else {
            self.unmaximize().map_err(text)
        }
    }

    fn pause(&self) {
        std::thread::sleep(PAUSE);
    }
}

/// Whether AppKit still counts the window as full screen.
#[cfg(target_os = "macos")]
fn in_fullscreen_space<R: Runtime>(window: &Window<R>) -> Result<bool, MiniError> {
    use objc2_app_kit::{NSWindow, NSWindowStyleMask};

    let (answer, asked) = std::sync::mpsc::channel();
    let target = window.clone();
    window
        .run_on_main_thread(move || {
            let full = target.ns_window().map(|handle| {
                // SAFETY: Tauri returns the live NSWindow of this window; used here, on the main thread, only.
                unsafe { handle.cast::<NSWindow>().as_ref() }
                    .is_some_and(|w| w.styleMask().contains(NSWindowStyleMask::FullScreen))
            });
            if answer.send(full).is_err() {
                eprintln!("rightkit-tauri-shell: nothing waited for the window's state");
            }
        })
        .map_err(text)?;
    asked
        .recv_timeout(Duration::from_secs(5))
        .map_err(|e| MiniError::Window(format!("main thread unavailable: {e}")))?
        .map_err(text)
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

/// The work areas of the monitors that are there now, the window's own first.
fn areas<R: Runtime>(window: &Window<R>) -> Result<Vec<Area>, MiniError> {
    let current = window.current_monitor().map_err(text)?;
    let all = window.available_monitors().map_err(text)?;
    Ok(current
        .into_iter()
        .chain(all)
        .map(|monitor| {
            let area = monitor.work_area();
            Area {
                x: area.position.x,
                y: area.position.y,
                width: area.size.width,
                height: area.size.height,
                scale: monitor.scale_factor(),
            }
        })
        .collect())
}

/// Where a window goes back to: on the monitor that holds most of where it was, else the first; no larger than that work
/// area and wholly inside it. The size is logical, so it looks the same at another scale.
fn back_to(
    at: PhysicalPosition<i32>,
    size: LogicalSize<f64>,
    areas: &[Area],
) -> (PhysicalPosition<i32>, LogicalSize<f64>) {
    let shared = |start: i32, own: f64, from: i32, length: u32| {
        let end = (i64::from(start) + own as i64).min(i64::from(from) + i64::from(length));
        (end - i64::from(start).max(i64::from(from))).max(0)
    };
    let overlap = |a: &Area| {
        shared(at.x, size.width * a.scale, a.x, a.width)
            * shared(at.y, size.height * a.scale, a.y, a.height)
    };
    let Some(area) = areas.iter().copied().reduce(|best, next| {
        if overlap(&next) > overlap(&best) {
            next
        } else {
            best
        }
    }) else {
        return (at, size);
    };
    let width = (size.width * area.scale).min(f64::from(area.width));
    let height = (size.height * area.scale).min(f64::from(area.height));
    let inside = |v: i32, from: i32, length: u32, own: f64| {
        v.min(from + (f64::from(length) - own) as i32).max(from)
    };
    (
        PhysicalPosition::new(
            inside(at.x, area.x, area.width, width),
            inside(at.y, area.y, area.height, height),
        ),
        LogicalSize::new(width / area.scale, height / area.scale),
    )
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
    use std::cell::Cell;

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
    fn it_sits_in_the_chosen_corner_and_never_leaves_the_screen() {
        let window = PhysicalSize::new(480, 310);
        // right, bottom, work area (x, y, width, height), expected position
        for (right, bottom, (x, y, w, h), expected) in [
            (true, true, (0, 0, 1920, 1040), (1424, 714)),
            (true, true, (-1920, 100, 1920, 1080), (-496, 854)),
            (true, true, (0, 0, 400, 300), (0, 0)),
            (false, false, (100, 0, 1920, 1040), (116, 16)),
        ] {
            let place = Place {
                right,
                bottom,
                ..Place::first(&SPEC)
            };
            let at = corner(
                place,
                PhysicalPosition::new(x, y),
                PhysicalSize::new(w, h),
                window,
                16,
            );
            assert_eq!((at.x, at.y), expected);
        }
    }

    // rk-test: pure
    #[test]
    fn the_nearest_corner_and_a_sane_size_are_remembered() {
        for (start, length, window, far) in [
            (0, 1920, 1424, true),
            (0, 1920, 100, false),
            (-1920, 1920, -496, true),
        ] {
            assert_eq!(far_half(start, length, window, 480), far);
        }
        for ((width, height), expected) in [
            ((480.0, 310.0), (480.0, 310.0)),
            ((f64::NAN, 9e9), (320.0, 560.0)),
            ((1.0, f64::INFINITY), (320.0, 220.0)),
        ] {
            let place = Place {
                width,
                height,
                ..Place::first(&SPEC)
            };
            assert_eq!(place.size(&SPEC), LogicalSize::new(expected.0, expected.1));
        }
    }

    /// A window on a fake clock: it is out of full screen `slow` pauses after being asked.
    struct Fake {
        fullscreen: Cell<bool>,
        maximized: Cell<bool>,
        slow: u32,
        to_go: Cell<u32>,
        waited: Cell<u32>,
    }

    impl Enlarged for Fake {
        fn asked_fullscreen(&self) -> Result<bool, MiniError> {
            Ok(self.fullscreen.get())
        }
        fn still_fullscreen(&self) -> Result<bool, MiniError> {
            Ok(self.fullscreen.get() || self.to_go.get() > 0)
        }
        fn maximized(&self) -> Result<bool, MiniError> {
            Ok(self.maximized.get())
        }
        fn fill_screen(&self, on: bool) -> Result<(), MiniError> {
            self.fullscreen.set(on);
            self.to_go.set(if on { 0 } else { self.slow });
            Ok(())
        }
        fn fill_area(&self, on: bool) -> Result<(), MiniError> {
            self.maximized.set(on);
            Ok(())
        }
        fn pause(&self) {
            self.to_go.set(self.to_go.get().saturating_sub(1));
            self.waited.set(self.waited.get() + 1);
        }
    }

    // rk-test: pure
    #[test]
    fn bounds_are_read_only_once_it_is_out_of_full_screen() {
        let both = Full {
            fullscreen: true,
            maximized: true,
        };
        // pauses the exit takes, outcome, pauses waited, what the window is in afterwards
        for (slow, outcome, waited, after) in [
            (0, Ok(both), 0, Full::default()),
            (1, Ok(both), 1, Full::default()),
            (LOOKS + 1, Err(MiniError::NotReleased), LOOKS, {
                // Asked back into full screen; maximised was never touched.
                Full {
                    fullscreen: true,
                    maximized: true,
                }
            }),
        ] {
            let window = Fake {
                fullscreen: Cell::new(true),
                maximized: Cell::new(true),
                slow,
                to_go: Cell::new(0),
                waited: Cell::new(0),
            };
            assert_eq!(leave_full(&window), outcome, "exit takes {slow}");
            assert_eq!(window.waited.get(), waited, "exit takes {slow}");
            let now = Full {
                fullscreen: window.fullscreen.get(),
                maximized: window.maximized.get(),
            };
            assert_eq!(now, after, "exit takes {slow}");
        }
    }

    // rk-test: pure
    #[test]
    fn it_goes_back_onto_a_monitor_that_is_there() {
        let area = |x, width, height, scale| Area {
            x,
            y: 0,
            width,
            height,
            scale,
        };
        let laptop = area(0, 1920, 1040, 1.0);
        let dense = area(0, 3840, 2080, 2.0);
        let left = area(-2560, 2560, 1400, 1.0);
        // was at, logical size, monitors, position, logical size
        for (at, size, areas, to, back) in [
            // Nothing changed.
            (
                (100, 50),
                (1200.0, 800.0),
                vec![laptop],
                (100, 50),
                (1200.0, 800.0),
            ),
            // Its monitor is gone.
            (
                (-2000, 50),
                (1200.0, 800.0),
                vec![laptop],
                (0, 50),
                (1200.0, 800.0),
            ),
            // Another monitor is the window's own now, but the one it was on is still there.
            (
                (-2000, 50),
                (1200.0, 800.0),
                vec![laptop, left],
                (-2000, 50),
                (1200.0, 800.0),
            ),
            // The scale doubled: the same logical size, moved to fit.
            (
                (900, 50),
                (1600.0, 900.0),
                vec![dense],
                (640, 50),
                (1600.0, 900.0),
            ),
            // Larger than what is there.
            (
                (300, 300),
                (2560.0, 1400.0),
                vec![laptop],
                (0, 0),
                (1920.0, 1040.0),
            ),
            // No monitor reported.
            ((5, 5), (960.0, 560.0), vec![], (5, 5), (960.0, 560.0)),
        ] {
            let (position, logical) = back_to(
                PhysicalPosition::new(at.0, at.1),
                LogicalSize::new(size.0, size.1),
                &areas,
            );
            assert_eq!((position.x, position.y), to, "from {at:?}");
            assert_eq!((logical.width, logical.height), back, "from {at:?}");
        }
    }
}
