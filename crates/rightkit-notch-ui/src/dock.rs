//! One docked window per display: which displays get one, making, moving and destroying them with
//! retry, following the active display, docking to the work area, folding after the pointer leaves
//! and resizing in place when the notch is minimised. Then keeping them on show: hiding under
//! full-screen programs, healing a cloaked or covered window, drawing only what changed, and the
//! motion and working-arc timers. The hover card beside them is [`card_window`].
//!
//! The host keeps a [`Dock`] inside its own state lock, so one lock still covers the panels and
//! whatever else the host decides from, and drives it with the functions here through
//! [`DockHost`].

use crate::card_window::{self, CardHost, Cards};
use crate::interaction::{Interaction, PointerHost};
use crate::layout::{self, Badges, CellView, Edge, Handle};
use crate::monitors;
use crate::motion;
use crate::panels::{
    Bounds, MonitorSpec, Placed, Placement, ReconcileGate, Retry, RetryReport, Slot,
    desired_hidden, interval_ms, notch_bounds, plan_placements,
};
use crate::render;
use crate::survey;
use crate::throttle::{Log, RepeatGate, StallWatch};
use rightkit_overlay::OverlayStyle;
use rightkit_win_ui::canvas::Canvas;
use rightkit_win_ui::raii::{OwnedWindow, hwnd_from_key};
use rightkit_win_ui::surface::TextPainter;
use rightkit_win_ui::timer;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{E_FAIL, HINSTANCE, HWND, POINT, RECT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect, IsWindowVisible, MSG,
    SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, TranslateMessage,
};
use windows::core::{Error, PCWSTR};

/// How long after a resize in place a pointer that "left" may only have been outrun by the window.
const RESIZE_SETTLE: Duration = Duration::from_millis(400);
/// A picture this old is published again.
const REPUBLISH_AFTER: Duration = Duration::from_secs(300);
/// The least time between two repairs of one window.
const HEAL_EVERY: Duration = Duration::from_secs(120);
/// The motion timer while something moves, and while only a slow pulse does.
const MOTION_MS: u32 = 16;
const PULSE_MS: u32 = 125;
const ACTIVITY_MS: u32 = 50;
const ACTIVITY_PERIOD_MS: u128 = 1200;

/// Where the working arc and an animated card are in their cycle, in turns.
pub fn phase() -> f32 {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    (ms % ACTIVITY_PERIOD_MS) as f32 / ACTIVITY_PERIOD_MS as f32
}

/// What a panel window was last drawn from: a frame equal to it is not drawn again.
#[derive(PartialEq)]
pub struct Picture {
    views: Vec<CellView>,
    edge: Edge,
    folded: bool,
    dpi: u32,
    badges: Badges,
    handle: Option<Handle>,
    press: Option<render::Press>,
    pose: motion::Pose,
}

/// The two parts of drawing a panel, for a host that measures them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Render,
    Publish,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum MotionTimer {
    #[default]
    Off,
    Fast,
    Slow,
}

/// What the pointer is doing on the panels, as their pictures and springs take it.
#[derive(Clone, Copy, Default)]
struct Pointer {
    /// The panel and cell hovered.
    hover: Option<(isize, usize)>,
    menu_open: bool,
    /// The panel being dragged.
    carried: Option<isize>,
    handle: Option<(isize, Handle)>,
    /// The panel with the pointer in the minimise button's zone.
    mini: Option<(isize, Handle)>,
    pressed: Option<(isize, render::Press)>,
}

fn pointer<H: DockHost>(host: &H) -> Pointer {
    host.state(|dock, _| Pointer {
        hover: dock.ui.hover,
        menu_open: dock.card.menu.is_some(),
        carried: dock.ui.drag.as_ref().map(|d| d.panel),
        handle: dock.ui.handle,
        mini: dock.ui.mini,
        pressed: dock.ui.pressed,
    })
}

/// One display's window.
pub struct Panel {
    /// The display's device name.
    pub id: String,
    pub bounds: Bounds,
    pub slot: Slot,
    /// Whether the window is hidden, as far as the system took it.
    pub visibility: Retry<bool>,
    /// The picture on the window; `None` draws it again.
    pub drawn: Option<Picture>,
    pub published: Option<Instant>,
    pub healed: Option<Instant>,
    pub window: OwnedWindow,
}

impl Panel {
    /// A window not yet shown or drawn.
    pub fn new(id: String, bounds: Bounds, slot: Slot, window: OwnedWindow) -> Self {
        Self {
            id,
            bounds,
            slot,
            visibility: Retry::new(true),
            drawn: None,
            published: None,
            healed: None,
            window,
        }
    }
}

/// The docked windows and what their keeping remembers.
pub struct Dock<A> {
    pub card: Cards<A>,
    pub(crate) ui: Interaction,
    pub panels: Vec<Panel>,
    /// The windows are going: nothing is made any more.
    pub shutting_down: bool,
    /// The last reconcile left something undone.
    pub retry: bool,
    /// Hidden panels are on show for something that cannot wait.
    pub revealed: bool,
    /// A panel is hidden by the settings or a full-screen program, revealed or not.
    pub hidden_naturally: bool,
    badges: Badges,
    motion: MotionTimer,
    card_frames: bool,
    fine: timer::FinePeriod,
    working: bool,
    heal_log: RepeatGate,
    gate: ReconcileGate,
    fold_outside: u32,
    followed: Option<String>,
    fit: u32,
    resized: Option<Instant>,
}

impl<A: Clone> Dock<A> {
    pub const fn new() -> Self {
        Self {
            card: Cards::new(),
            ui: Interaction::new(),
            panels: Vec::new(),
            shutting_down: false,
            retry: false,
            revealed: false,
            hidden_naturally: false,
            badges: Badges {
                update: false,
                permissions: false,
            },
            motion: MotionTimer::Off,
            card_frames: false,
            fine: timer::FinePeriod::new(),
            working: false,
            heal_log: RepeatGate::new(Duration::from_secs(3600)),
            gate: ReconcileGate::new(),
            fold_outside: 0,
            followed: None,
            fit: 0,
            resized: None,
        }
    }

    /// The DPI the panel `key` is drawn at.
    pub(crate) fn dpi_of(&self, key: isize) -> Option<u32> {
        self.panels
            .iter()
            .find(|p| p.window.key() == key)
            .map(|p| p.slot.dpi)
    }

    /// Each panel's window with its display's bounds, as a survey wants them.
    pub fn surroundings(&self) -> Vec<(isize, Bounds)> {
        self.panels
            .iter()
            .map(|p| (p.window.key(), p.bounds))
            .collect()
    }

    /// The windows are sized for the cells as they are now.
    pub fn note_fit(&mut self) {
        self.fit = fit_code();
    }

    /// The message loop has ended: gives back the fine timer period.
    pub fn end_fine_period(&self) {
        self.fine.set(false);
    }

    fn sync_fine_period(&self) {
        self.fine
            .set(self.motion == MotionTimer::Fast || self.card_frames);
    }

    /// Whether the windows were resized in place a moment ago.
    pub fn just_resized(&self) -> bool {
        self.resized.is_some_and(|at| at.elapsed() < RESIZE_SETTLE)
    }
}

impl<A: Clone> Default for Dock<A> {
    fn default() -> Self {
        Self::new()
    }
}

/// The user's choices that place the windows.
pub trait DockSettings {
    /// One window, on one display, rather than one on each.
    fn main_display_only(&self) -> bool;
    /// The display that one window is pinned to.
    fn preferred_display(&self) -> Option<&str>;
    /// Panels fold to a pill when the pointer leaves.
    fn folds(&self) -> bool;
    /// The notch's size, as a factor on the display's DPI.
    fn scale(&self) -> f32;
    /// Where the window of `monitor` goes, edge and per mille along it; `None` when that display
    /// has none.
    fn place(&self, monitor: &str) -> Option<(Edge, u16)>;
    /// The user keeps the notch minimised.
    fn minimise_wanted(&self) -> bool;
    /// The panels are wanted on screen at all.
    fn visible(&self) -> bool;
    /// Seconds between refreshes while a panel is on screen, within the application's limits.
    fn refresh_seconds(&self) -> u32;
}

/// What the application supplies to the docked windows.
pub trait DockHost: CardHost + PointerHost + Sized {
    /// The host, for window procedures, which get no context.
    const HOST: Self;
    /// The class the application registered for the panel windows.
    const CLASS: PCWSTR;
    /// The controller's timer that watches for the pointer to leave open panels.
    const FOLD_TIMER: usize;
    /// The controller's timer that paces refreshes.
    const REFRESH_TIMER: usize;
    const FOLD_POLL_MS: u32;
    /// Polls in a row outside before the panels fold.
    const FOLD_GRACE_TICKS: u32;
    /// The controller's timers for the springs and for the working arc.
    const MOTION_TIMER: usize;
    const ACTIVITY_TIMER: usize;
    const LOG: Log;
    const WIN32_ERROR: fn(&str, &Error, &str);
    const LAST_ERROR: fn(&str, &str);
    type Settings: DockSettings + Clone;
    /// Runs `f` under the application's state lock.
    fn state<R>(&self, f: impl FnOnce(&mut Dock<Self::Action>, &Self::Settings) -> R) -> R;
    /// The window title of the panel on `monitor`.
    fn title(&self, monitor: &str) -> String;
    /// A panel window was made.
    fn created(&self, window: isize);
    /// The window whose thread owns the timers.
    fn controller(&self) -> Option<HWND>;
    /// Refreshes every panel and re-arms the refresh timer.
    fn refresh(&self);
    fn stalls(&self) -> &StallWatch;
    fn read(&self) -> Self::Reading;
    /// The cells of an open panel.
    fn views(&self, reading: &Self::Reading) -> Vec<CellView>;
    /// Turns the views' arcs for a refresh in progress.
    fn sweep(&self, views: &mut [CellView]);
    /// Whether such a turn is still moving.
    fn sweeping(&self) -> bool;
    /// One frame of the turns; true while they move.
    fn sweep_step(&self) -> bool;
    /// The line naming a gauge past its warning level.
    fn warning(&self, reading: &Self::Reading) -> Option<String>;
    fn badges(&self) -> Badges;
    /// Something the cells show is working, so its arc spins.
    fn working(&self) -> bool;
    /// Something cannot wait, so hidden panels come on show for it.
    fn toast_up(&self) -> bool;
    fn folds_for_fullscreen(&self) -> bool;
    /// What surrounds a panel.
    fn survey(&self, key: isize, bounds: Bounds, own: &[isize]) -> survey::Found;
    /// Whether every panel is hidden by the settings or a full-screen program.
    fn all_hidden(&self, hidden: bool);
    fn with_text<R>(&self, f: impl FnOnce(&mut TextPainter) -> R) -> Option<R>;
    /// Puts a panel's picture on its window.
    fn present(&self, window: HWND, canvas: &Canvas) -> Result<(), Error>;
    /// Runs one part of drawing a panel.
    fn measured<R>(&self, work: Work, f: impl FnOnce() -> R) -> R;
}

/// Displays changed: brings the windows in line with them and draws.
pub fn display_changed<H: DockHost>(host: &H) {
    reconcile(host);
    host.refresh();
}

/// Makes, moves and destroys windows until they match the displays and the settings. A call while
/// one runs makes that one run again.
pub fn reconcile<H: DockHost>(host: &H) {
    if !host.state(|dock, _| !dock.shutting_down && dock.gate.request()) {
        return;
    }
    loop {
        let ok = match monitors::enumerate(H::LAST_ERROR) {
            Some(found) => apply_monitor_set(host, &desired_placements(host, &found)),
            None => false,
        };
        let again = host.state(|dock, _| {
            dock.retry = !ok;
            dock.gate.finish()
        });
        if !again {
            break;
        }
    }
}

/// The device names of the displays.
pub fn device_names<H: DockHost>() -> Vec<String> {
    monitors::enumerate(H::LAST_ERROR)
        .unwrap_or_default()
        .into_iter()
        .map(|spec| spec.id)
        .collect()
}

/// The notch under a screen point: its edge and its window's rectangle; `None` when the panel of
/// that display is not shown.
pub fn spot_at<H: DockHost>(host: &H, point: (i32, i32)) -> Option<(Edge, (i32, i32, i32, i32))> {
    let panels: Vec<(isize, Bounds, Slot)> = host.state(|dock, _| snapshot(dock));
    for (key, bounds, slot) in panels {
        if point.0 < bounds.left
            || point.0 >= bounds.right
            || point.1 < bounds.top
            || point.1 >= bounds.bottom
        {
            continue;
        }
        let hwnd = hwnd_from_key(key);
        let mut rect = RECT::default();
        // SAFETY: plain queries on a window this process owns.
        let shown = unsafe { IsWindowVisible(hwnd) }.as_bool();
        // SAFETY: `rect` is a live local RECT that the call writes; a window handle that has gone makes it return an error.
        if !shown || unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return None;
        }
        return Some((slot.edge, (rect.left, rect.top, rect.right, rect.bottom)));
    }
    None
}

fn snapshot<A: Clone>(dock: &Dock<A>) -> Vec<(isize, Bounds, Slot)> {
    dock.panels
        .iter()
        .map(|p| (p.window.key(), p.bounds, p.slot))
        .collect()
}

/// The work area changed: docks every window to it again.
pub fn redock<H: DockHost>(host: &H) {
    let panels = host.state(|dock, _| snapshot(dock));
    for (key, bounds, slot) in panels {
        let target = notch_bounds(monitors::work_area(bounds), slot);
        // SAFETY: SetWindowPos is given no pointers, only the handle of a panel window owned by
        // the dock, a rectangle by value and flags; a failure keeps the old spot and is logged.
        let moved = unsafe {
            SetWindowPos(
                hwnd_from_key(key),
                None,
                target.left,
                target.top,
                target.width(),
                target.height(),
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
        if let Err(error) = moved {
            (H::WIN32_ERROR)("SetWindowPos", &error, "redock");
        }
        host.state(|dock, _| {
            if let Some(panel) = dock.panels.iter_mut().find(|p| p.window.key() == key) {
                panel.drawn = None;
            }
        });
    }
    host.refresh();
}

/// The windows the settings ask for on these displays.
pub fn desired_placements<H: DockHost>(host: &H, found: &[MonitorSpec]) -> Vec<Placed> {
    let (settings, open) = host.state(|dock, settings| {
        let open: Vec<String> = dock
            .panels
            .iter()
            .filter(|p| !p.slot.folded)
            .map(|p| p.id.clone())
            .collect();
        (settings.clone(), open)
    });
    let size = settings.scale();
    let only = if settings.main_display_only() {
        let pinned = settings
            .preferred_display()
            .filter(|id| found.iter().any(|spec| spec.id == *id))
            .map(str::to_string);
        pinned
            .or_else(monitors::foreground_id)
            .or_else(monitors::primary_id)
    } else {
        None
    };
    found
        .iter()
        .filter(|spec| only.as_deref().is_none_or(|id| spec.id == id))
        .filter_map(|spec| {
            let (edge, along) = settings.place(&spec.id)?;
            Some(Placed {
                spec: spec.clone(),
                slot: Slot {
                    edge,
                    along,
                    folded: settings.folds() && !open.contains(&spec.id),
                    dpi: notch_dpi(monitors::dpi(spec.bounds), size),
                },
            })
        })
        .collect()
}

fn notch_dpi(monitor: u32, size: f32) -> u32 {
    ((monitor as f32 * size).round() as u32).clamp(48, 480)
}

/// With one window that follows the active display, moves it when another display becomes active.
pub fn follow_foreground<H: DockHost>(host: &H) {
    let following = host.state(|_, settings| {
        settings.preferred_display().is_none() && settings.main_display_only()
    });
    if !following {
        return;
    }
    let Some(now) = monitors::foreground_id() else {
        return;
    };
    let changed = host.state(|dock, _| {
        let changed = dock.followed.as_deref() != Some(now.as_str());
        dock.followed = Some(now);
        changed
    });
    if changed {
        reconcile(host);
    }
}

fn apply_monitor_set<H: DockHost>(host: &H, desired: &[Placed]) -> bool {
    let existing: Vec<Placed> = host.state(|dock, _| {
        dock.panels
            .iter()
            .map(|p| Placed {
                spec: MonitorSpec {
                    id: p.id.clone(),
                    bounds: p.bounds,
                },
                slot: p.slot,
            })
            .collect()
    });
    let mut all_ok = true;
    for action in plan_placements(&existing, desired) {
        if host.state(|dock, _| dock.shutting_down) {
            return true;
        }
        match action {
            Placement::Destroy(id) => {
                let removed = host.state(|dock, _| {
                    dock.panels
                        .iter()
                        .position(|p| p.id == id)
                        .map(|i| dock.panels.remove(i))
                });
                if let Some(mut removed) = removed {
                    motion::forget(removed.window.key());
                    if let Err(error) = removed.window.try_destroy() {
                        (H::WIN32_ERROR)("DestroyWindow", &error, "remove monitor");
                        host.state(|dock, _| dock.panels.push(removed));
                        all_ok = false;
                    }
                }
            }
            Placement::Move(placed) => {
                let key = host.state(|dock, _| {
                    dock.panels
                        .iter()
                        .find(|p| p.id == placed.spec.id)
                        .map(|p| p.window.key())
                });
                if let Some(key) = key {
                    let target = notch_bounds(monitors::work_area(placed.spec.bounds), placed.slot);
                    // SAFETY: SetWindowPos is given no pointers, only a window handle of this process, a rectangle by value and flags; a
                    // failure comes back as the error handled below.
                    let moved = unsafe {
                        SetWindowPos(
                            hwnd_from_key(key),
                            None,
                            target.left,
                            target.top,
                            target.width(),
                            target.height(),
                            SWP_NOACTIVATE | SWP_NOZORDER,
                        )
                    };
                    match moved {
                        Ok(()) => host.state(|dock, _| {
                            if let Some(p) = dock.panels.iter_mut().find(|p| p.id == placed.spec.id)
                            {
                                p.bounds = placed.spec.bounds;
                                p.slot = placed.slot;
                                p.drawn = None;
                            }
                        }),
                        Err(error) => {
                            (H::WIN32_ERROR)(
                                "SetWindowPos",
                                &error,
                                &format!("move monitor={}", placed.spec.id),
                            );
                            all_ok = false;
                        }
                    }
                }
            }
            Placement::Create(placed) => match create_panel(host, &placed) {
                Ok(panel) => host.state(|dock, _| dock.panels.push(panel)),
                Err(error) => {
                    (H::WIN32_ERROR)(
                        "CreatePanel",
                        &error,
                        &format!("monitor={}", placed.spec.id),
                    );
                    all_ok = false;
                }
            },
        }
    }
    all_ok
}

fn create_panel<H: DockHost>(host: &H, placed: &Placed) -> Result<Panel, Error> {
    let spec = &placed.spec;
    // SAFETY: GetModuleHandleW(None) takes no pointer (a null name asks for this executable) and returns its module handle.
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }?.into();
    let target = notch_bounds(monitors::work_area(spec.bounds), placed.slot);
    let window = OwnedWindow::overlay(
        H::CLASS,
        &host.title(&spec.id),
        (target.left, target.top, target.width(), target.height()),
        OverlayStyle::PASSIVE,
        instance,
    )?;
    host.created(window.key());
    Ok(Panel::new(
        spec.id.clone(),
        spec.bounds,
        placed.slot,
        window,
    ))
}

/// Destroys every panel and makes no more.
pub fn teardown<H: DockHost>(host: &H) {
    let (panels, card) = host.state(|dock, _| {
        dock.shutting_down = true;
        let card = dock.card.window.take();
        (std::mem::take(&mut dock.panels), card)
    });
    drop(panels);
    drop(card);
}

/// Folds a panel to its pill or opens it, and watches an opened one for the pointer leaving.
pub fn set_folded<H: DockHost>(host: &H, key: isize, folded: bool) {
    let next = host.state(|dock, _| {
        let panel = dock.panels.iter().find(|p| p.window.key() == key)?;
        if panel.slot.folded == folded {
            return None;
        }
        let slot = Slot {
            folded,
            ..panel.slot
        };
        Some((notch_bounds(monitors::work_area(panel.bounds), slot), slot))
    });
    let Some((target, slot)) = next else {
        return;
    };
    // SAFETY: SetWindowPos is given no pointers, only a window handle of this process, a rectangle by value and flags; a
    // failure comes back as the error handled below.
    let moved = unsafe {
        SetWindowPos(
            hwnd_from_key(key),
            None,
            target.left,
            target.top,
            target.width(),
            target.height(),
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
    if let Err(error) = moved {
        (H::WIN32_ERROR)("SetWindowPos", &error, "fold");
        return;
    }
    host.state(|dock, _| {
        if let Some(panel) = dock.panels.iter_mut().find(|p| p.window.key() == key) {
            panel.slot = slot;
            panel.drawn = None;
        }
        dock.fold_outside = 0;
    });
    if folded {
        host.state(|dock, _| {
            dock.ui.hover = None;
            dock.ui.handle = None;
        });
    }
    redraw_all(host, &[key]);
    if let Some(controller) = host.controller() {
        if folded {
            card_window::sync(host);
        } else {
            timer::set(controller, H::FOLD_TIMER, H::FOLD_POLL_MS);
        }
    }
}

/// After the settings changed: open panels fold at the next poll unless the pointer is on them.
pub fn refold_after_settings<H: DockHost>(host: &H) {
    let pending = host.state(|dock, settings| {
        let pending = settings.folds() && dock.panels.iter().any(|p| !p.slot.folded);
        if pending {
            dock.fold_outside = H::FOLD_GRACE_TICKS - 1;
        }
        pending
    });
    if !pending {
        return;
    }
    if let Some(controller) = host.controller() {
        timer::set(controller, H::FOLD_TIMER, H::FOLD_POLL_MS);
    }
}

/// One poll of the fold timer: folds the open panels once the pointer has stayed away.
pub fn fold_tick<H: DockHost>(host: &H) {
    let mut cursor = POINT::default();
    // SAFETY: `cursor` is a live local POINT that the call writes.
    if unsafe { GetCursorPos(&mut cursor) }.is_err() {
        return;
    }
    let (keep, card) = host.state(|dock, _| {
        let keep = dock.card.menu.is_some()
            || dock.ui.drag.is_some()
            || dock.card.hover
            || dock
                .card
                .shown
                .as_ref()
                .is_some_and(|c| c.popup || c.notice);
        let card = dock.card.window_key().filter(|_| dock.card.shown.is_some());
        (keep, card)
    });
    let (open, folds) = host.state(|dock, settings| {
        let open: Vec<isize> = dock
            .panels
            .iter()
            .filter(|p| !p.slot.folded)
            .map(|p| p.window.key())
            .collect();
        (open, settings.folds())
    });
    if open.is_empty() || !folds {
        if let Some(controller) = host.controller() {
            timer::kill(controller, H::FOLD_TIMER);
        }
        return;
    }
    let over = |key: isize| {
        let mut rect = RECT::default();
        // SAFETY: `rect` is a live local RECT that the call writes; a window handle that has gone makes it return an error.
        unsafe { GetWindowRect(hwnd_from_key(key), &mut rect) }.is_ok()
            && cursor.x >= rect.left
            && cursor.x < rect.right
            && cursor.y >= rect.top
            && cursor.y < rect.bottom
    };
    let inside = keep || open.iter().any(|key| over(*key)) || card.is_some_and(over);
    let fold = host.state(|dock, _| {
        if inside {
            dock.fold_outside = 0;
            false
        } else {
            dock.fold_outside += 1;
            dock.fold_outside >= H::FOLD_GRACE_TICKS
        }
    });
    if fold {
        for key in open {
            set_folded(host, key, true);
        }
    }
}

/// Which cells and how much room the windows were sized for.
fn fit_code() -> u32 {
    layout::count() as u32 * 2 + u32::from(layout::lead() > 0.0)
}

/// Minimises the notch or restores it, keeping each window where it is.
pub fn apply_minimised<H: DockHost>(host: &H, on: bool) {
    layout::set_minimised(on);
    host.state(|dock, _| {
        dock.ui.hover = None;
        dock.ui.press = None;
        dock.ui.pressed = None;
    });
    card_window::hide(host);
    refit(host);
    sync_motion(host);
}

/// Brings the minimised state and the windows' size in line with the settings. A preview keeps the
/// state it shows.
pub fn sync_minimised<H: DockHost>(host: &H, previewing: bool) {
    if !previewing {
        let wanted =
            host.state(|_, settings| settings.minimise_wanted()) && layout::minimise_available();
        layout::set_minimised(wanted);
    }
    let code = fit_code();
    if host.state(|dock, _| std::mem::replace(&mut dock.fit, code)) != code {
        redock(host);
    }
}

/// Resizes the open windows where they stand and takes each one's new place along its edge.
fn refit<H: DockHost>(host: &H) {
    let panels = host.state(|dock, _| {
        dock.resized = Some(Instant::now());
        dock.fit = fit_code();
        snapshot(dock)
    });
    for (key, bounds, slot) in &panels {
        if slot.folded {
            continue;
        }
        let hwnd = hwnd_from_key(*key);
        let mut rect = RECT::default();
        // SAFETY: `rect` is a live local RECT that the call writes; a window handle that has gone makes it return an error.
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            continue;
        }
        let monitor = monitors::work_area(*bounds);
        let (width, height) = layout::panel_size(slot.edge, false, slot.dpi);
        let along = layout::along_for_origin(
            slot.edge,
            (monitor.left, monitor.top, monitor.right, monitor.bottom),
            (width, height),
            (rect.left, rect.top),
        );
        let next = Slot { along, ..*slot };
        let mut target = notch_bounds(monitor, next);
        if slot.edge.is_vertical() {
            let top = rect
                .top
                .clamp(monitor.top, (monitor.bottom - height).max(monitor.top));
            (target.top, target.bottom) = (top, top + height);
        } else {
            let left = rect
                .left
                .clamp(monitor.left, (monitor.right - width).max(monitor.left));
            (target.left, target.right) = (left, left + width);
        }
        // SAFETY: SetWindowPos is given no pointers, only a window handle of this process, a rectangle by value and flags; a
        // failure comes back as the error handled below.
        let moved = unsafe {
            SetWindowPos(
                hwnd,
                None,
                target.left,
                target.top,
                target.width(),
                target.height(),
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
        if let Err(error) = moved {
            (H::WIN32_ERROR)("SetWindowPos", &error, "minimise");
            continue;
        }
        host.state(|dock, _| {
            if let Some(panel) = dock.panels.iter_mut().find(|p| p.window.key() == *key) {
                panel.slot = next;
                panel.drawn = None;
            }
        });
    }
    let keys: Vec<isize> = panels.iter().map(|panel| panel.0).collect();
    redraw_all(host, &keys);
}

/// Reads the badges; true when they changed.
pub fn refresh_badges<H: DockHost>(host: &H) -> bool {
    let next = host.badges();
    host.state(|dock, _| {
        let changed = dock.badges != next;
        dock.badges = next;
        changed
    })
}

/// Brings hidden panels on or off show when what cannot wait has changed; true when it
/// refreshed them.
pub fn sync_reveal<H: DockHost>(host: &H) -> bool {
    let toast = toast_up(host);
    if host.state(|dock, _| dock.revealed) == toast {
        return false;
    }
    host.refresh();
    true
}

/// Something cannot wait: the application says so, or a revealed card is still going back in.
fn toast_up<H: DockHost>(host: &H) -> bool {
    host.toast_up() || host.state(|dock, _| dock.revealed && dock.card.flow.closing.is_some())
}

/// One pass over the panels: hides or shows each, heals, draws and lets the card follow. Returns
/// the milliseconds until the next pass.
pub fn refresh<H: DockHost>(host: &H) -> u32 {
    let refreshing = Instant::now();
    let stalls = host.stalls();
    stalls.pass_started();
    stalls.timed("badges", 0, || refresh_badges(host));
    let reveal = stalls.timed("toast", 0, || toast_up(host));
    host.state(|dock, _| dock.revealed = reveal);
    let reading = stalls.timed("usage", 0, || host.read());
    let card = host.state(|dock, _| dock.card.window_key());
    let (targets, settings_visible, cadence) = host.state(|dock, settings| {
        let targets: Vec<(isize, Bounds, Retry<bool>)> = dock
            .panels
            .iter()
            .map(|p| (p.window.key(), p.bounds, p.visibility))
            .collect();
        (targets, settings.visible(), settings.refresh_seconds())
    });
    let mut own: Vec<isize> = targets.iter().map(|t| t.0).collect();
    own.extend(card);

    let warning = stalls.timed("warning", 0, || host.warning(&reading));
    motion::set_warning(warning.is_some());
    layout::set_warning(warning);
    let mut outcomes = Vec::with_capacity(targets.len());
    let mut naturally_hidden = false;
    let mut all_naturally_hidden = !targets.is_empty();
    for (key, bounds, mut visibility) in targets {
        let hwnd = hwnd_from_key(key);
        let found = stalls.timed("survey", key, || host.survey(key, bounds, &own));
        let suppressed = settings_visible && found.fullscreen && host.folds_for_fullscreen();
        let natural = desired_hidden(settings_visible, suppressed);
        naturally_hidden |= natural;
        all_naturally_hidden &= natural;
        let hidden = natural && !reveal;
        if hidden {
            stalls.timed("dismiss", key, || card_window::dismiss_for(host, key));
        } else {
            if !visibility.applied() {
                stalls.timed("heal", key, || heal(host, key, found));
            }
            stalls.timed("draw", key, || redraw(host, key, &reading));
        }
        if visibility.needs(hidden) {
            let result = stalls.timed("show", key, || set_hidden(hwnd, hidden));
            let ok = result.is_ok();
            match visibility.record(hidden, ok) {
                RetryReport::Failed => {
                    if let Err(error) = &result {
                        (H::WIN32_ERROR)(
                            "SetWindowPos",
                            error,
                            if hidden { "hide" } else { "show" },
                        );
                    }
                }
                RetryReport::Recovered(count) => (H::LOG)(
                    "info",
                    "panel_transition_recovered",
                    &[
                        ("op", if hidden { "hide" } else { "show" }),
                        ("failures", count.to_string().as_str()),
                    ],
                ),
                RetryReport::Applied | RetryReport::StillFailing(_) => {}
            }
            if ok && !hidden {
                host.state(|dock, _| {
                    if let Some(panel) = dock.panels.iter_mut().find(|p| p.window.key() == key) {
                        panel.drawn = None;
                    }
                });
                stalls.timed("draw", key, || redraw(host, key, &reading));
            }
        }
        outcomes.push((key, visibility));
    }

    host.state(|dock, _| dock.hidden_naturally = naturally_hidden);
    host.all_hidden(all_naturally_hidden);
    let all_hidden = all_naturally_hidden && !reveal;
    motion::set_panels_hidden(all_hidden);
    if motion::pulsing() && host.state(|dock, _| dock.motion) == MotionTimer::Off {
        set_motion_timer(host, MotionTimer::Slow);
    }
    let (total, hidden_count) = host.state(|dock, _| {
        for (key, visibility) in outcomes {
            if let Some(panel) = dock.panels.iter_mut().find(|p| p.window.key() == key) {
                panel.visibility = visibility;
            }
        }
        (
            dock.panels.len(),
            dock.panels
                .iter()
                .filter(|p| p.visibility.applied())
                .count(),
        )
    });
    card_window::sync(host);
    stalls.pass_done(refreshing.elapsed(), |panel| {
        host.state(|dock, _| {
            dock.panels
                .iter()
                .find(|p| p.window.key() == panel)
                .map(|p| p.id.clone())
        })
    });
    interval_ms(cadence, total, hidden_count)
}

/// Repairs a shown window that the system cloaked or something covers, and publishes an old
/// picture again.
fn heal<H: DockHost>(host: &H, key: isize, found: survey::Found) {
    let hwnd = hwnd_from_key(key);
    let now = Instant::now();
    let known = host.state(|dock, _| {
        let panel = dock.panels.iter().find(|p| p.window.key() == key)?;
        Some((
            panel.id.clone(),
            panel
                .published
                .map(|at| now.duration_since(at))
                .filter(|age| *age >= REPUBLISH_AFTER),
            panel
                .healed
                .is_none_or(|at| now.duration_since(at) >= HEAL_EVERY),
        ))
    });
    let Some((monitor, stale, may_act)) = known else {
        return;
    };
    let mut acted = false;
    if may_act {
        let cloaked = found.cloaked;
        if cloaked != 0 {
            let moved = if cloaked & 2 != 0 {
                let card = host.state(|dock, _| dock.card.window_key());
                let mut targets = vec![hwnd];
                targets.extend(card.map(hwnd_from_key));
                monitors::move_to_foreground_desktop(&targets, |hresult| {
                    (H::LOG)(
                        "info",
                        "com_init_failed",
                        &[("hresult", format!("{hresult:#x}").as_str())],
                    );
                })
            } else {
                Err(Error::from(E_FAIL))
            };
            if let Some(held) = host.state(|dock, _| dock.heal_log.due(key, "cloaked")) {
                (H::LOG)(
                    "info",
                    "panel_self_heal",
                    &[
                        ("reason", "cloaked"),
                        ("monitor", monitor.as_str()),
                        ("cloaked", cloaked.to_string().as_str()),
                        ("moved", moved.is_ok().to_string().as_str()),
                        ("suppressed", held.to_string().as_str()),
                    ],
                );
            }
            acted = true;
        } else if let Some(cover) = found.cover {
            let raised = rightkit_overlay::windows::reassert_topmost(hwnd.0 as isize);
            if let Some(held) = host.state(|dock, _| dock.heal_log.due(key, "covered")) {
                (H::LOG)(
                    "info",
                    "panel_self_heal",
                    &[
                        ("reason", "covered"),
                        ("monitor", monitor.as_str()),
                        ("by", cover.as_str()),
                        ("raised", raised.to_string().as_str()),
                        ("suppressed", held.to_string().as_str()),
                    ],
                );
            }
            acted = true;
        }
    }
    let republish = acted || stale.is_some();
    host.state(|dock, _| {
        if let Some(panel) = dock
            .panels
            .iter_mut()
            .find(|p| p.window.key() == key)
            .filter(|_| republish)
        {
            panel.drawn = None;
            if acted {
                panel.healed = Some(now);
            }
        }
    });
}

/// Draws the panels on show, from a fresh reading.
pub fn redraw_shown<H: DockHost>(host: &H) {
    let shown: Vec<isize> = host.state(|dock, _| {
        dock.panels
            .iter()
            .filter(|p| !p.visibility.applied())
            .map(|p| p.window.key())
            .collect()
    });
    redraw_all(host, &shown);
}

/// The badges may have changed, and the card with them.
pub fn badges_changed<H: DockHost>(host: &H) {
    let changed = refresh_badges(host);
    card_window::sync(host);
    if changed {
        host.refresh();
    }
}

/// Runs this thread's message loop until `WM_QUIT`.
pub fn message_loop() -> Result<(), Error> {
    let mut message = MSG::default();
    loop {
        // SAFETY: `message` is a live MSG owned by this thread, which the call writes; no window filter is given.
        let result = unsafe { GetMessageW(&mut message, None, 0, 0) }.0;
        match result {
            0 => return Ok(()),
            -1 => return Err(Error::from_thread()),
            _ => {
                // SAFETY: `message` is the MSG that GetMessageW just filled on this thread; translating and
                // dispatching it only read it and call the window procedures of this thread's windows.
                unsafe {
                    let _translated = TranslateMessage(&message).as_bool();
                    DispatchMessageW(&message);
                }
            }
        }
    }
}

/// Draws these panels from one reading.
fn redraw_all<H: DockHost>(host: &H, keys: &[isize]) {
    let reading = host.read();
    for key in keys {
        redraw(host, *key, &reading);
    }
}

/// Draws one panel, unless it would look as it already does. An empty picture is refused.
pub fn redraw<H: DockHost>(host: &H, key: isize, reading: &H::Reading) {
    sync_motion(host);
    let mut pose = motion::pose(key);
    let slot = host.state(|dock, _| {
        dock.panels
            .iter()
            .find(|p| p.window.key() == key)
            .map(|p| p.slot)
    });
    let Some(slot) = slot else {
        return;
    };
    let mut views = if slot.folded {
        Vec::new()
    } else {
        host.views(reading)
    };
    host.sweep(&mut views);
    if !views.iter().any(|view| view.warn) {
        pose.warn = 0.0;
    }
    let pointer = pointer(host);
    let handle = pointer
        .handle
        .filter(|h| h.0 == key && !slot.folded)
        .map(|h| h.1);
    let press = pointer
        .pressed
        .filter(|p| p.0 == key && !slot.folded)
        .map(|p| p.1);
    let sweeping = host.sweeping();
    let picture = host.state(|dock, _| {
        let panel = dock.panels.iter().find(|p| p.window.key() == key)?;
        let picture = Picture {
            views,
            edge: slot.edge,
            folded: slot.folded,
            dpi: slot.dpi,
            badges: dock.badges,
            handle,
            press,
            pose,
        };
        if !sweeping && panel.drawn.as_ref() == Some(&picture) {
            return None;
        }
        Some(picture)
    });
    let Some(picture) = picture else {
        return;
    };
    if sweeping {
        run_motion(host);
    }
    let rendered = host.measured(Work::Render, || {
        host.with_text(|text| {
            render::render_notch(
                &picture.views,
                picture.edge,
                picture.folded,
                picture.badges,
                picture.dpi,
                text,
                (picture.handle, picture.press, &picture.pose),
            )
        })
    });
    let Some(canvas) = rendered else {
        return;
    };
    if canvas.pixels.iter().all(|pixel| pixel >> 24 == 0) {
        (H::LOG)(
            "info",
            "panel_empty_bitmap",
            &[
                ("width", canvas.width.to_string().as_str()),
                ("height", canvas.height.to_string().as_str()),
                ("folded", picture.folded.to_string().as_str()),
            ],
        );
        return;
    }
    let presented = host.measured(Work::Publish, || host.present(hwnd_from_key(key), &canvas));
    match presented {
        Ok(()) => host.state(|dock, _| {
            if let Some(panel) = dock.panels.iter_mut().find(|p| p.window.key() == key) {
                panel.published = Some(Instant::now());
                panel.drawn = Some(picture);
            }
        }),
        Err(error) => (H::WIN32_ERROR)("UpdateLayeredWindow", &error, "panel"),
    }
}

/// Hides a window, or shows it without giving it the focus.
pub fn set_hidden(hwnd: HWND, hidden: bool) -> Result<(), Error> {
    let key = hwnd.0 as isize;
    let done = if hidden {
        rightkit_overlay::windows::hide(key)
    } else {
        rightkit_overlay::windows::show_noactivate(key)
    };
    if done {
        Ok(())
    } else {
        Err(Error::from_thread())
    }
}

/// [`set_hidden`], reporting a failure under `context`.
pub fn hide_or_show<H: DockHost>(hwnd: HWND, hidden: bool, context: &str) {
    if let Err(error) = set_hidden(hwnd, hidden) {
        (H::WIN32_ERROR)("SetWindowPos", &error, context);
    }
}

/// Aims each panel's springs at what the pointer is doing and runs the timer while they move.
pub fn sync_motion<H: DockHost>(host: &H) {
    let pointer = pointer(host);
    let wanted: Vec<(isize, usize, motion::Targets)> = host.state(|dock, _| {
        dock.panels
            .iter()
            .map(|panel| {
                let key = panel.window.key();
                let carried = pointer.carried == Some(key);
                let targets = if panel.slot.folded {
                    motion::Targets::default()
                } else {
                    motion::Targets {
                        hovered: pointer
                            .hover
                            .filter(|h| h.0 == key && !carried && !pointer.menu_open)
                            .map(|h| h.1),
                        hug: if carried {
                            motion::HUG_CARRIED
                        } else if pointer.handle.is_some_and(|h| h.0 == key) {
                            motion::HUG_HOVER
                        } else {
                            0.0
                        },
                        bulb: if carried || pointer.handle.is_some_and(|h| h.0 == key) {
                            1.0
                        } else {
                            0.0
                        },
                        mini: if !carried && pointer.mini.is_some_and(|m| m.0 == key) {
                            1.0
                        } else {
                            0.0
                        },
                        carried,
                    }
                };
                (key, layout::count(), targets)
            })
            .collect()
    });
    let mut moving = false;
    for (key, count, targets) in wanted {
        moving |= motion::retarget(key, count, targets);
    }
    if moving {
        run_motion(host);
    } else if motion::pulsing() && host.state(|dock, _| dock.motion) == MotionTimer::Off {
        set_motion_timer(host, MotionTimer::Slow);
    }
}

/// Something moves: the motion timer runs at its frame rate.
pub fn run_motion<H: DockHost>(host: &H) {
    set_motion_timer(host, MotionTimer::Fast);
}

fn set_motion_timer<H: DockHost>(host: &H, state: MotionTimer) {
    if host.state(|dock, _| std::mem::replace(&mut dock.motion, state)) == state {
        return;
    }
    if let Some(controller) = host.controller() {
        match state {
            MotionTimer::Off => timer::kill(controller, H::MOTION_TIMER),
            MotionTimer::Fast => {
                timer::set(controller, H::MOTION_TIMER, MOTION_MS);
            }
            MotionTimer::Slow => {
                timer::set(controller, H::MOTION_TIMER, PULSE_MS);
            }
        }
    }
    host.state(|dock, _| dock.sync_fine_period());
}

/// One frame of the motion timer.
pub fn step_motion<H: DockHost>(host: &H) {
    let (moved, moving) = motion::step();
    let sweeping = host.sweep_step();
    let keys: Vec<isize> = if sweeping {
        host.state(|dock, _| dock.panels.iter().map(|panel| panel.window.key()).collect())
    } else {
        moved
    };
    if !keys.is_empty() {
        redraw_all(host, &keys);
    }
    if moving || sweeping {
        set_motion_timer(host, MotionTimer::Fast);
    } else {
        set_motion_timer(
            host,
            if motion::pulsing() {
                MotionTimer::Slow
            } else {
                MotionTimer::Off
            },
        );
    }
}

/// The card's frame timer started or stopped: it needs the fine timer period too.
pub(crate) fn set_card_frames<H: DockHost>(host: &H, running: bool) {
    host.state(|dock, _| {
        dock.card_frames = running;
        dock.sync_fine_period();
    });
}

/// Starts or stops the working arc's timer as [`DockHost::working`] says.
pub fn sync_activity<H: DockHost>(host: &H) {
    let wanted = host.working();
    if host.state(|dock, _| std::mem::replace(&mut dock.working, wanted)) == wanted {
        return;
    }
    if let Some(controller) = host.controller() {
        if wanted {
            timer::set(controller, H::ACTIVITY_TIMER, ACTIVITY_MS);
        } else {
            timer::kill(controller, H::ACTIVITY_TIMER);
        }
    }
}

/// One frame of the working arc.
pub fn activity_tick<H: DockHost>(host: &H) {
    if !host.working() {
        sync_activity(host);
    }
    render::set_activity_start(phase());
    let keys: Vec<isize> = host.state(|dock, _| {
        dock.panels
            .iter_mut()
            .map(|panel| {
                panel.drawn = None;
                panel.window.key()
            })
            .collect()
    });
    redraw_all(host, &keys);
}
