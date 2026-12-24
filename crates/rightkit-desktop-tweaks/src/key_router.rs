//! A host's keyboard and mouse routing on the shared hooks of `rightkit-hotkeys`: the burst
//! paste, the screenshot capture keys and their two shortcuts, snippet forwarding, the wheel's
//! mouse, and when the key hook and the screenshot thread are installed and removed. The host
//! gives the features as [`Routes`]; events are logged through [`crate::services`].

use crate::{keys, services};
use rightkit_hotkeys::windows::HookDecision;
use rightkit_hotkeys::windows::hook_host::{
    self, GroupFailure, GroupHost, KeyHandlers, MouseWants, ShortcutGroup,
};
use rightkit_hotkeys::windows::hub::{self, KeyContext};
use rightkit_hotkeys::{KeyEventDetail, MouseEvent, MouseKind};
use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

const VK_V: u32 = 0x56;
const PRE_ORDER: i32 = 50;
const POST_ORDER: i32 = 200;
const MOUSE_SNIPPETS: u8 = 1;
const MOUSE_WHEEL: u8 = 2;

/// A key of a host's own Alt shortcut.
#[derive(Clone, Copy, Debug)]
pub struct Chord {
    pub vk: u32,
    pub shift: bool,
    pub repeat: bool,
}

/// Takes a host's own Alt shortcut; `true` swallows the key.
pub type ChordHandler = fn(Chord) -> bool;

/// The host's features, as the router calls them. Those called on the hook thread must return
/// at once.
#[derive(Clone, Copy)]
pub struct Routes {
    /// The tag on the host's own injected input.
    pub own_tag: usize,
    /// The global screenshot shortcuts, by place.
    pub shot_keys: [&'static str; 2],
    /// `(save_find_tab_close, guards)`, read live.
    pub switches: fn() -> (bool, bool),
    /// Starts the screenshot thread; dropping what it returns stops it.
    pub start_shots: fn() -> Option<Box<dyn Any + Send>>,
    /// The screenshot shortcut at this place was pressed.
    pub shot_pressed: fn(usize),
    /// Which screenshot shortcuts another program holds changed.
    pub held_changed: fn(),
    /// A key down while a capture may be up; `true` swallows it.
    pub capture_key: fn(u32, bool) -> bool,
    /// Whether the clipboard strip is in front.
    pub strip_foreground: fn() -> bool,
    pub burst_v_up: fn(),
    pub burst_active: fn() -> bool,
    /// Pastes the next of the copy burst; `true` swallows the key.
    pub burst_paste_key: fn() -> bool,
    /// A key down for snippet expansion: virtual key and scan code.
    pub snippet_key: fn(u32, u32),
    /// A left click, which ends what snippet expansion holds.
    pub snippet_click: fn(),
    /// Installs or removes type-ahead with the key hook.
    pub type_ahead: fn(bool),
    /// The wheel's mouse events; `true` swallows one.
    pub wheel_mouse: fn(&MouseEvent) -> bool,
}

struct Running {
    shots: Option<Box<dyn Any + Send>>,
}

static ROUTES: OnceLock<Routes> = OnceLock::new();
static CHORD: OnceLock<ChordHandler> = OnceLock::new();
static RUNNING: Mutex<Running> = Mutex::new(Running { shots: None });
static HANDLERS: KeyHandlers = KeyHandlers::new();
/// The region and the toolbar shortcut, in this order.
static SHOT_KEYS: OnceLock<ShortcutGroup<2>> = OnceLock::new();
static MOUSE: MouseWants = MouseWants::new();

static MAC_SHORTCUTS: AtomicBool = AtomicBool::new(true);
static SCREENSHOT_KEYS: AtomicBool = AtomicBool::new(true);
static SNIPPETS_ON: AtomicBool = AtomicBool::new(false);
static LAUNCHER_HOOK: AtomicBool = AtomicBool::new(false);

/// Gives the router the host's features, once, before anything else here.
pub fn install(routes: Routes) {
    if ROUTES.set(routes).is_ok() {
        hub::set_own_tag(routes.own_tag);
        let _ = keys::set_options_source(routes.switches);
    }
}

/// Ends the routing when dropped: hooks, shortcuts and the screenshot thread.
pub struct Keys;

impl Drop for Keys {
    fn drop(&mut self) {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        HANDLERS.remove();
        keys::apply(keys::Shortcuts::default());
        if let Some(routes) = ROUTES.get() {
            (routes.type_ahead)(false);
        }
        if let Some(group) = SHOT_KEYS.get() {
            group.release();
        }
        running.shots = None;
        MOUSE.remove();
    }
}

pub fn start(mac_shortcuts: bool, screenshot_keys: bool, handler: ChordHandler) -> Keys {
    if CHORD.set(handler).is_err() {
        services::log_info("keys_extra_handler_already_set", &[]);
    }
    apply(mac_shortcuts, screenshot_keys);
    Keys
}

/// Makes the hooks, the shortcuts and the screenshot thread match the two switches and what the
/// launcher and snippets need.
pub fn apply(mac_shortcuts: bool, screenshot_keys: bool) {
    let Some(routes) = ROUTES.get() else {
        return;
    };
    let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    if screenshot_keys && running.shots.is_none() {
        running.shots = (routes.start_shots)();
    }
    let shots_on = screenshot_keys && running.shots.is_some();
    MAC_SHORTCUTS.store(mac_shortcuts, Ordering::Relaxed);
    SCREENSHOT_KEYS.store(shots_on, Ordering::Relaxed);
    if !shots_on && running.shots.is_some() {
        running.shots = None;
    }
    SHOT_KEYS
        .get_or_init(|| ShortcutGroup::new(routes.shot_keys))
        .sync(
            shots_on,
            GroupHost {
                pressed: shot_key_pressed,
                failed: shot_key_failed,
                held_changed: routes.held_changed,
            },
        );
    let launcher = LAUNCHER_HOOK.load(Ordering::Relaxed);
    let want_hook = mac_shortcuts || shots_on || launcher || SNIPPETS_ON.load(Ordering::Relaxed);
    if want_hook {
        if HANDLERS.install(&[(PRE_ORDER, pre_event), (POST_ORDER, post_event)]) {
            (routes.type_ahead)(true);
        }
    } else {
        HANDLERS.remove();
        (routes.type_ahead)(false);
    }
    let (save_find_tab_close, guards) = (routes.switches)();
    keys::apply(keys::Shortcuts {
        mac: mac_shortcuts,
        save_find_tab_close,
        guards,
    });
    if want_hook && !hub::keyboard_running() {
        services::log_info("keys_hook_unavailable", &[]);
    }
}

fn reapply() {
    apply(
        MAC_SHORTCUTS.load(Ordering::Relaxed),
        SCREENSHOT_KEYS.load(Ordering::Relaxed),
    );
}

pub fn reinstall() {
    hook_host::report(hub::reinstall(), "hook_reinstalled", services::log_info);
}

pub fn check_alive() {
    hook_host::report(
        hub::check_alive(),
        "hook_dead_reinstalled",
        services::log_info,
    );
}

pub fn launcher_needs_hook(on: bool) {
    if !hook_host::off_hook("launcher_needs_hook", services::log_info) {
        return;
    }
    if LAUNCHER_HOOK.swap(on, Ordering::Relaxed) != on {
        reapply();
    }
}

pub fn snippets_need_hook(on: bool) {
    if !hook_host::off_hook("snippets_need_hook", services::log_info) {
        return;
    }
    if SNIPPETS_ON.swap(on, Ordering::Relaxed) != on {
        reapply();
        mouse_wanted(MOUSE_SNIPPETS, on);
    }
}

pub fn wheel_needs_mouse(on: bool) {
    if !hook_host::off_hook("wheel_needs_mouse", services::log_info) {
        return;
    }
    mouse_wanted(MOUSE_WHEEL, on);
}

/// Whether the screenshot keys are on and their thread runs.
pub fn screenshots_on() -> bool {
    SCREENSHOT_KEYS.load(Ordering::Relaxed)
}

/// The screenshot shortcuts another program holds, as one list; empty when none.
pub fn shot_keys_held_elsewhere() -> String {
    SHOT_KEYS
        .get()
        .map_or_else(String::new, |group| group.held_elsewhere())
}

fn shot_key_pressed(place: usize) {
    let Some(routes) = ROUTES.get() else {
        return;
    };
    if (routes.strip_foreground)() || place >= routes.shot_keys.len() {
        return;
    }
    keys::break_alt_tap();
    (routes.shot_pressed)(place);
}

fn shot_key_failed(failure: GroupFailure<'_>) {
    match failure {
        GroupFailure::Unavailable(error) => {
            services::log_info("screenshot_hotkeys_unavailable", &[("error", error)]);
        }
        GroupFailure::Invalid(error) => {
            services::log_info("screenshot_hotkey_invalid", &[("error", error)]);
        }
        GroupFailure::Refused(why) => {
            services::log_info("screenshot_hotkey_refused", &[("why", why)]);
        }
    }
}

fn mouse_wanted(who: u8, on: bool) {
    MOUSE.want(who, on, mouse_event, services::log_info);
}

fn mouse_event(event: &MouseEvent, wants: u8) -> HookDecision {
    let Some(routes) = ROUTES.get() else {
        return HookDecision::Pass;
    };
    if wants & MOUSE_SNIPPETS != 0 && matches!(event.kind, MouseKind::LeftDown | MouseKind::LeftUp)
    {
        (routes.snippet_click)();
    }
    if wants & MOUSE_WHEEL != 0 && (routes.wheel_mouse)(event) {
        return HookDecision::Swallow;
    }
    HookDecision::Pass
}

fn pre_event(event: &KeyEventDetail, cx: &KeyContext) -> HookDecision {
    let Some(routes) = ROUTES.get() else {
        return HookDecision::Pass;
    };
    let vk = event.vk;
    if !event.down {
        if vk == VK_V {
            (routes.burst_v_up)();
        }
        return HookDecision::Pass;
    }
    if SNIPPETS_ON.load(Ordering::Relaxed) {
        (routes.snippet_key)(vk, event.scan_code);
    }
    if (routes.capture_key)(vk, cx.repeat) {
        return HookDecision::Swallow;
    }
    let alt = event.alt_down;
    if vk == VK_V
        && !alt
        && cx.ctrl
        && !cx.shift
        && !cx.win
        && (routes.burst_active)()
        && !(routes.strip_foreground)()
    {
        return if (routes.burst_paste_key)() {
            HookDecision::Swallow
        } else {
            HookDecision::Pass
        };
    }
    if vk == VK_V {
        let flag = |b: bool| if b { "1" } else { "0" };
        let class = keys::foreground_class();
        services::log_info(
            "keys_v_press",
            &[
                ("alt", flag(alt)),
                ("ctrl", flag(cx.ctrl)),
                ("win", flag(cx.win)),
                ("altVk", &format!("{:#x}", cx.alt_vk)),
                ("mac", flag(MAC_SHORTCUTS.load(Ordering::Relaxed))),
                ("class", &class),
            ],
        );
    }
    if !alt || cx.ctrl || cx.win {
        return HookDecision::Pass;
    }
    if keys::alt_paste_chord(event, cx) && (routes.burst_active)() && (routes.burst_paste_key)() {
        return HookDecision::Swallow;
    }
    HookDecision::Pass
}

fn post_event(event: &KeyEventDetail, cx: &KeyContext) -> HookDecision {
    keys::alt_chord(event, cx, |vk, shift, repeat| {
        CHORD
            .get()
            .is_some_and(|handler| handler(Chord { vk, shift, repeat }))
    })
}
