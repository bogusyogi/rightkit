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
