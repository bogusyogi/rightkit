//! `rightkit-hotkeys`: one hotkey foundation for every Right Suite app.
//!
//! * [`chord`] — parse/format chords and single-key push-to-talk aliases (platform display).
//! * [`conflict`] — conflict reporting for registration failures and an in-process registry.
//! * [`hold`] — press/release pairing for press-only APIs; [`register_status`] — typed registration failures.
//! * [`ptt`] — pure push-to-talk policy and the start/end handoff state machine.
//! * [`ptt_timer`] — the single bounded, cancellable push-to-talk arm timer.
//! * [`middle_click`] — pure state machine that keeps the AX link lookup off the event-tap callback.
//! * [`decision`] — pure predicates shared by the platform hooks (fn chord gate, middle button).
//! * [`hook_chord`] — pure chord matcher over raw key events, for chords the OS refuses to register.
//! * `macos` — `CGEventTap` primitive, fn chord tap, middle-mouse tap, Carbon global hotkeys.
//! * `windows` — `WH_KEYBOARD_LL` hook and `RegisterHotKey` registration.
//!
//! Every platform module is `cfg`-gated; the pure modules compile and test everywhere.

pub mod chord;
pub mod conflict;
pub mod conflict_ask;
pub mod decision;
pub mod hold;
pub mod hook_chord;
pub mod hook_detail;
pub mod middle_click;
pub mod portable;
pub mod ptt;
pub mod ptt_timer;
pub mod register_status;
pub mod registration;
pub mod release_edge;
#[cfg(any(target_os = "macos", test))]
mod release_handoff;
pub mod single;
pub mod slots;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

pub use chord::PttAlias;
pub use chord::{
    parse_chord, parse_modifier_token, parse_ptt_key_name, Chord, ChordError, Key, Modifier,
    ParsedModifier, Platform, Side,
};
pub use conflict::{ChordRegistry, ConflictState, HotkeyConflict, RegistryConflict};
pub use hold::{HoldKeys, HoldTracker, HotkeyState, KeyStateSource};
pub use hook_chord::{AlreadyBound, HookChords, HookOutcome};
pub use hook_detail::{is_thread_message, KeyEventDetail, MouseEvent, MouseKind};
pub use register_status::RegisterFailure;
pub use registration::{HotkeyApi, Registrations, UnregisterFailure};
pub use single::{SingleHotkey, SingleRegistrar, SingleStatus, SingleSync};
pub use slots::{ChordSlots, SlotRegistrar, SlotReport};

pub mod tap_hold;

#[cfg(windows)]
pub(crate) mod held_click;
pub(crate) mod lifecycle;

#[cfg(test)]
mod app_restored_tests;
