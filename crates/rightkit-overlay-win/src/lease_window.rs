//! The windows of a lease: the pill with its line and one button, and the click-through border
//! shown while the screen is held. Layout and stages are [`crate::lease_banner`]; the host owns
//! every word and colour and ends the lease.

use crate::lease_banner::{self, PILL_H, PILL_W};
use crate::native::{self, OnError, Popups};
use crate::Rgba;
use rightkit_overlay::OverlayStyle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, WM_COMMAND,
};

const ID_END: usize = 1;
const PUMP_EVERY: Duration = Duration::from_millis(30);

static CLICKED: AtomicBool = AtomicBool::new(false);

/// The window classes, title and colours of the host's banner.
#[derive(Clone, Copy, Debug)]
pub struct LeaseLook<'a> {
    pub pill_class: &'a str,
    pub border_class: &'a str,
    pub title: &'a str,
    pub pill: Rgba,
    pub border: Rgba,
}

/// What the banner says now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseView {
    pub line: String,
    pub button: String,
    /// The agent holds the screen: the border shows.
    pub held: bool,
}

/// The windows now on screen, for the host's accessibility tree.
#[derive(Debug)]
pub struct LeaseParts<'a> {
    pub pill: isize,
    pub borders: &'a [isize],
    pub button: Option<isize>,
}

/// What the host saw while the banner was up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaseTick {
    /// Carry on; `Some` replaces what the banner says.
    Keep(Option<LeaseView>),
    /// The lease is over.
    Over,
}

/// Why the banner came down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseEnd {
    /// The person pressed the button.
    Pressed,
    /// `tick` said the lease is over, or the windows could not be made.
    Over,
}

/// Registers the two window classes. Call once per process, before [`show`].
pub fn register(look: &LeaseLook<'_>, on_error: OnError<'_>) -> bool {
    native::register(look.pill_class, look.pill, proc, on_error)
        && native::register(look.border_class, look.border, proc, on_error)
}

fn draw_border(popups: &mut Popups<'_>, look: &LeaseLook<'_>, strips: [lease_banner::Frame; 4]) {
    for strip in strips {
        let Some(window) = popups.popup(
            look.border_class,
            look.title,
            strip,
            OverlayStyle::CLICK_THROUGH,
            true,
        ) else {
            continue;
        };
        popups.set_alpha(window, 255);
        native::show_noactivate(window);
    }
}

/// Shows the banner and pumps messages on this thread until the button is pressed or `tick`,
/// asked every `every`, ends it. `on_change` runs when the banner appears and after each change.
pub fn show(
    look: &LeaseLook<'_>,
    first: &LeaseView,
    every: Duration,
    mut on_change: impl FnMut(&LeaseView, &LeaseParts<'_>),
    mut tick: impl FnMut() -> LeaseTick,
    on_error: OnError<'_>,
) -> LeaseEnd {
    let Some(strips) = lease_banner::border_strips(
        native::metric(SM_XVIRTUALSCREEN),
        native::metric(SM_YVIRTUALSCREEN),
        native::metric(SM_CXVIRTUALSCREEN),
        native::metric(SM_CYVIRTUALSCREEN),
    ) else {
        return LeaseEnd::Over;
    };
    CLICKED.store(false, Ordering::SeqCst);
    let mut popups = Popups::new(on_error);
    let Some(pill) = popups.popup(
        look.pill_class,
        look.title,
        lease_banner::pill_frame(native::metric(SM_CXSCREEN)),
        OverlayStyle::PASSIVE,
        false,
    ) else {
        return LeaseEnd::Over;
    };
    let message = native::control(
        pill,
        "STATIC",
        &first.line,
        (14, 10, PILL_W - 130, PILL_H - 20),
        0,
    );
    let button = native::control(
        pill,
        "BUTTON",
        &first.button,
        (PILL_W - 108, (PILL_H - 28) / 2, 90, 28),
        ID_END,
    );
    native::show_noactivate(pill);

    let mut bordered = false;
    if first.held {
        draw_border(&mut popups, look, strips);
        bordered = true;
    }
    on_change(
        first,
        &LeaseParts {
            pill,
            borders: &popups.windows[1..],
            button,
        },
    );

    let mut next_tick = Instant::now() + every;
    loop {
        native::pump();
        if CLICKED.load(Ordering::SeqCst) {
            return LeaseEnd::Pressed;
        }
        if Instant::now() >= next_tick {
            next_tick = Instant::now() + every;
            match tick() {
                LeaseTick::Keep(Some(now)) => {
                    if now.held && !bordered {
                        draw_border(&mut popups, look, strips);
                        bordered = true;
                    }
                    if let Some(message) = message {
                        popups.set_text(message, &now.line);
                    }
                    if let Some(button) = button {
                        popups.set_text(button, &now.button);
                    }
                    on_change(
                        &now,
                        &LeaseParts {
                            pill,
                            borders: &popups.windows[1..],
                            button,
                        },
                    );
                }
                LeaseTick::Keep(None) => {}
                LeaseTick::Over => return LeaseEnd::Over,
            }
        }
        rightkit_wait::named("the next window message").settle(PUMP_EVERY);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_COMMAND {
        if wparam & 0xFFFF == ID_END {
            CLICKED.store(true, Ordering::SeqCst);
        }
        return 0;
    }
    // SAFETY: the arguments are the ones the system passed to this window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
