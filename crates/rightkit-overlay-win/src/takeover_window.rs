//! The windows of a takeover: four dimming shades around the lit rectangle and a card with the
//! host's two lines and buttons. The host owns every word and colour, reads the request
//! ([`crate::takeover_request`]) and ends it.

use crate::native::{self, OnError, Popups};
use crate::takeover_layout::{card_area, shade_bands, Px};
use crate::Rgba;
use rightkit_overlay::OverlayStyle;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WM_COMMAND,
};

pub const CARD_W: i32 = 320;
pub const CARD_H: i32 = 134;
const ID_DONE: usize = 1;
const ID_STOP: usize = 2;
const ID_TOGGLE: usize = 3;
const PUMP_EVERY: Duration = Duration::from_millis(30);

static CLICKED: AtomicUsize = AtomicUsize::new(0);

/// The window classes, title and colours of the host's takeover.
#[derive(Clone, Copy, Debug)]
pub struct TakeoverLook<'a> {
    pub shade_class: &'a str,
    pub card_class: &'a str,
    pub title: &'a str,
    pub shade: Rgba,
    pub shade_alpha: u8,
    pub card: Rgba,
}

/// The card's words, already translated.
#[derive(Clone, Copy, Debug)]
pub struct TakeoverCopy<'a> {
    pub heading: &'a str,
    pub waiting: &'a str,
    /// The show-all button; `None` when there is nothing to toggle.
    pub toggle: Option<&'a str>,
    pub stop: &'a str,
    pub done: &'a str,
}

/// Where a takeover sits, and how often the host is asked about it.
#[derive(Clone, Copy, Debug)]
pub struct TakeoverPlace {
    /// The desktop the shades cover.
    pub all: Px,
    /// The rectangle left lit.
    pub hole: Px,
    /// Whether the shades are shown.
    pub dim: bool,
    /// How often `tick` runs.
    pub every: Duration,
}

/// The windows now on screen, for the host's accessibility tree.
#[derive(Debug)]
pub struct TakeoverParts<'a> {
    pub card: isize,
    pub shades: &'a [isize],
    pub toggle: Option<isize>,
    pub stop: Option<isize>,
    pub done: Option<isize>,
}

/// What the host saw while the windows were up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TakeoverTick {
    /// Carry on; `Some` replaces the waiting line.
    Keep(Option<String>),
    /// The lit rectangle moved: take the windows down so they can be shown again.
    Moved,
    /// The request is over.
    Gone,
}

/// Why the windows came down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeoverEnd {
    Done,
    Stopped,
    Toggled,
    Moved,
    Gone,
}

/// The primary display in pixels.
pub fn primary_screen() -> Px {
    Px {
        l: 0,
        t: 0,
        r: native::metric(SM_CXSCREEN),
        b: native::metric(SM_CYSCREEN),
    }
}

/// The desktop across all displays in pixels.
pub fn virtual_desktop() -> Px {
    let l = native::metric(SM_XVIRTUALSCREEN);
    let t = native::metric(SM_YVIRTUALSCREEN);
    Px {
        l,
        t,
        r: l + native::metric(SM_CXVIRTUALSCREEN),
        b: t + native::metric(SM_CYVIRTUALSCREEN),
    }
}

/// Registers the two window classes. Call once per process, before [`show`].
pub fn register(look: &TakeoverLook<'_>, on_error: OnError<'_>) -> bool {
    native::register(look.shade_class, look.shade, proc, on_error)
        && native::register(look.card_class, look.card, proc, on_error)
}

/// Shows the shades (when `place.dim`) and the card around `place.hole`, then pumps messages on
/// this thread until a button is pressed or `tick`, asked every `place.every`, ends it. `on_shown` runs once the
/// windows are visible.
pub fn show(
    look: &TakeoverLook<'_>,
    copy: &TakeoverCopy<'_>,
    place: TakeoverPlace,
    on_shown: impl FnOnce(&TakeoverParts<'_>),
    mut tick: impl FnMut() -> TakeoverTick,
    on_error: OnError<'_>,
) -> TakeoverEnd {
    let TakeoverPlace {
        all,
        hole,
        dim,
        every,
    } = place;
    if !hole.solid() || !all.solid() {
        return TakeoverEnd::Gone;
    }
    CLICKED.store(0, Ordering::SeqCst);

    let mut popups = Popups::new(on_error);
    for band in shade_bands(all, hole)
        .into_iter()
        .filter(|band| dim && band.solid())
    {
        let frame = (band.l, band.t, band.w(), band.h());
        let Some(shade) = popups.popup(
            look.shade_class,
            look.title,
            frame,
            OverlayStyle::PASSIVE,
            true,
        ) else {
            return TakeoverEnd::Gone;
        };
        popups.set_alpha(shade, look.shade_alpha);
    }

    let area = card_area(all, hole, CARD_W, CARD_H);
    let frame = (area.l, area.t, area.w(), area.h());
    let Some(card) = popups.popup(
        look.card_class,
        look.title,
        frame,
        OverlayStyle::PASSIVE,
        false,
    ) else {
        return TakeoverEnd::Gone;
    };
    let wide = CARD_W - 28;
    let note = native::control(card, "STATIC", copy.waiting, (14, 38, wide, 22), 0);
    let toggle = copy
        .toggle
        .and_then(|name| native::control(card, "BUTTON", name, (14, 62, wide, 24), ID_TOGGLE));
    native::control(card, "STATIC", copy.heading, (14, 12, wide, 24), 0);
    let stop = native::control(
        card,
        "BUTTON",
        copy.stop,
        (CARD_W - 14 - 100 - 8 - 100, 96, 100, 28),
        ID_STOP,
    );
    let done = native::control(
        card,
        "BUTTON",
        copy.done,
        (CARD_W - 14 - 100, 96, 100, 28),
        ID_DONE,
    );
    for window in &popups.windows {
        native::show_noactivate(*window);
    }
    on_shown(&TakeoverParts {
        card,
        shades: &popups.windows[..popups.windows.len() - 1],
        toggle,
        stop,
        done,
    });

    let mut next_tick = Instant::now() + every;
    loop {
        native::pump();
        match CLICKED.load(Ordering::SeqCst) {
            ID_DONE => return TakeoverEnd::Done,
            ID_STOP => return TakeoverEnd::Stopped,
            ID_TOGGLE => return TakeoverEnd::Toggled,
            _ => {}
        }
        if Instant::now() >= next_tick {
            next_tick = Instant::now() + every;
            match tick() {
                TakeoverTick::Keep(line) => {
                    if let (Some(note), Some(line)) = (note, line) {
                        popups.set_text(note, &line);
                    }
                }
                TakeoverTick::Moved => return TakeoverEnd::Moved,
                TakeoverTick::Gone => return TakeoverEnd::Gone,
            }
        }
        rightkit_wait::named("the next message pump of the takeover overlay").settle(PUMP_EVERY);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_COMMAND {
        let id = wparam & 0xFFFF;
        if matches!(id, ID_DONE | ID_STOP | ID_TOGGLE) {
            CLICKED.store(id, Ordering::SeqCst);
        }
        return 0;
    }
    // SAFETY: default handling of the unchanged message.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
