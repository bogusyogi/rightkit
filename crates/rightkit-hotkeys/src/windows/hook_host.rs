//! What a host of the [`hub`](super::hub) keeps around its handlers: calls refused from inside a
//! hook, handlers installed only while a feature needs them, the report of a reinstall, and a
//! group of global shortcuts with the list another program holds.

use std::cell::Cell;
use std::sync::atomic::{AtomicI32, AtomicU8, Ordering};
use std::sync::{Mutex, PoisonError};

use super::hub::{self, HandlerId, KeyContext};
use super::{GlobalHotkeys, HookDecision, HookError};
use crate::{KeyEventDetail, MouseEvent};

/// A diagnostic line: event name and fields.
pub type Log = fn(&str, &[(&str, &str)]);

thread_local! {
    static ON_HOOK: Cell<bool> = const { Cell::new(false) };
}

struct HookScope;

impl HookScope {
    fn enter() -> Self {
        ON_HOOK.set(true);
        Self
    }
}

impl Drop for HookScope {
    fn drop(&mut self) {
        ON_HOOK.set(false);
    }
}

/// False, and logged, when the caller is inside a handler installed by this module: installing
/// or removing hooks from there is refused.
pub fn off_hook(name: &str, log: Log) -> bool {
    let on_hook = ON_HOOK.get();
    if on_hook {
        log("keys_call_refused_on_hook", &[("call", name)]);
    }
    !on_hook
}

/// Logs what [`hub::reinstall`] or [`hub::check_alive`] did, under `event`.
pub fn report((keyboard, mouse, error): (bool, bool, Option<HookError>), event: &str, log: Log) {
    if let Some(error) = error {
        log("keys_hook_install", &[("error", &format!("{error:?}"))]);
    }
    if keyboard || mouse {
        log(
            event,
            &[
                ("keyboard", if keyboard { "yes" } else { "no" }),
                ("mouse", if mouse { "yes" } else { "no" }),
            ],
        );
    }
}

/// A key handler and its place in the hub's order.
pub type OrderedKeyHandler = (i32, fn(&KeyEventDetail, &KeyContext) -> HookDecision);

/// Key handlers that are installed together and removed together.
pub struct KeyHandlers {
    installed: Mutex<Vec<HandlerId>>,
}

impl KeyHandlers {
    pub const fn new() -> Self {
        Self {
            installed: Mutex::new(Vec::new()),
        }
    }

    /// Adds `handlers` when none are installed; true when this call added them.
    pub fn install(&self, handlers: &[OrderedKeyHandler]) -> bool {
        let mut installed = self
            .installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !installed.is_empty() {
            return false;
        }
        for &(order, handler) in handlers {
            installed.push(hub::add_key_handler(order, move |event, cx| {
                let _scope = HookScope::enter();
                handler(event, cx)
            }));
        }
        true
    }

    pub fn remove(&self) {
        let mut installed = self
            .installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for id in installed.drain(..) {
            hub::remove(id);
        }
    }
}

impl Default for KeyHandlers {
    fn default() -> Self {
        Self::new()
    }
}

/// One mouse handler shared by features, installed while any of their bits is wanted.
pub struct MouseWants {
    wants: AtomicU8,
    installed: Mutex<Option<HandlerId>>,
}

impl MouseWants {
    pub const fn new() -> Self {
        Self {
            wants: AtomicU8::new(0),
            installed: Mutex::new(None),
        }
    }

    /// Sets or clears the bit `who`. `handler` gets each event with the bits wanted then.
    pub fn want(
        &'static self,
        who: u8,
        on: bool,
        handler: fn(&MouseEvent, u8) -> HookDecision,
        log: Log,
    ) {
        let mut installed = self
            .installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let wants = if on {
            self.wants.fetch_or(who, Ordering::Relaxed) | who
        } else {
            self.wants.fetch_and(!who, Ordering::Relaxed) & !who
        };
        if wants == 0 {
            if let Some(id) = installed.take() {
                hub::remove(id);
            }
        } else if installed.is_none() {
            *installed = Some(hub::add_mouse_handler(0, move |event| {
                let _scope = HookScope::enter();
                handler(event, self.wants.load(Ordering::Relaxed))
            }));
            if let Some(error) = hub::last_install_error() {
                log("keys_mouse_hook_unavailable", &[("error", &error)]);
            }
        }
    }

    pub fn remove(&self) {
        if let Some(id) = self
            .installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            hub::remove(id);
        }
    }
}

impl Default for MouseWants {
    fn default() -> Self {
        Self::new()
    }
}

/// Why a shortcut of a [`ShortcutGroup`] is not held.
pub enum GroupFailure<'a> {
    /// The hotkey thread could not start.
    Unavailable(&'a str),
    Invalid(&'a str),
    Refused(&'a str),
}

/// What the host of a [`ShortcutGroup`] supplies.
#[derive(Clone, Copy)]
pub struct GroupHost {
    /// The shortcut at this place in the group was pressed.
    pub pressed: fn(usize),
    pub failed: fn(GroupFailure<'_>),
    /// The list another program holds changed.
    pub held_changed: fn(),
}

/// A fixed set of global shortcuts registered and released together.
pub struct ShortcutGroup<const N: usize> {
    shortcuts: [&'static str; N],
    ids: [AtomicI32; N],
    held_elsewhere: Mutex<String>,
    registered: Mutex<Option<GlobalHotkeys>>,
}

impl<const N: usize> ShortcutGroup<N> {
    pub const fn new(shortcuts: [&'static str; N]) -> Self {
        Self {
            shortcuts,
            ids: [const { AtomicI32::new(0) }; N],
            held_elsewhere: Mutex::new(String::new()),
            registered: Mutex::new(None),
        }
    }

    /// The shortcuts another program holds, comma separated; empty when none.
    pub fn held_elsewhere(&self) -> String {
        self.held_elsewhere
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Registers the group when it is wanted and either not registered or partly refused, and
    /// releases it when it is not wanted.
    pub fn sync(&'static self, wanted: bool, host: GroupHost) {
        let mut registered = self
            .registered
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let refused = !self.held_elsewhere().is_empty();
        if !wanted {
            *registered = None;
            self.set_held(String::new(), host);
        } else if registered.is_none() || refused {
            *registered = None;
            *registered = self.register(host);
        }
    }

    pub fn release(&self) {
        *self
            .registered
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn set_held(&self, next: String, host: GroupHost) {
        let mut held = self
            .held_elsewhere
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *held != next {
            *held = next;
            drop(held);
            (host.held_changed)();
        }
    }

    fn register(&'static self, host: GroupHost) -> Option<GlobalHotkeys> {
        let hotkeys = match GlobalHotkeys::new(move |id| {
            if let Some(place) = self
                .ids
                .iter()
                .position(|held| held.load(Ordering::Relaxed) == id)
            {
                (host.pressed)(place);
            }
        }) {
            Ok(hotkeys) => hotkeys,
            Err(error) => {
                (host.failed)(GroupFailure::Unavailable(&error));
                return None;
            }
        };
        let mut held = Vec::new();
        for (&text, slot) in self.shortcuts.iter().zip(&self.ids) {
            let chord = match crate::parse_chord(text) {
                Ok(chord) => chord,
                Err(error) => {
                    (host.failed)(GroupFailure::Invalid(&error.to_string()));
                    continue;
                }
            };
            match hotkeys.register(&chord) {
                Ok(id) => slot.store(id, Ordering::Relaxed),
                Err(error) => {
                    slot.store(0, Ordering::Relaxed);
                    (host.failed)(GroupFailure::Refused(&error.message()));
                    held.push(text);
                }
            }
        }
        self.set_held(held.join(", "), host);
        Some(hotkeys)
    }
}
