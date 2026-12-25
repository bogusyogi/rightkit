//! rightkit-automation: brand-neutral desktop automation for Rust, on macOS and
//! Windows, with no Python or Node runtime. Moved here from HeardRight's
//! `heardright_platform` and `heardright-command-host` (see `docs/MOVED_FROM.md`);
//! HeardRight's locked rules travel with it (`docs/LOCKED_RULES.md`).
//!
//! Observe: apps, windows, accessibility trees with stable element ids (macOS AX,
//! Windows UIA), the focused element, per-window screenshots (redacted).
//! Act through an input ladder that never goes up a tier unless the caller
//! allowed it and records which tier ran:
//!   1. semantic AX / UIA action (no input events)
//!   2. in-app control channel (the `in_app::InApp` trait, implemented by the caller)
//!   3. per-pid / per-window addressed events (never the global queue)
//!   4. foreground input, only with explicit opt-in
//!
//! Every effect passes, in order: kill switch, allowlist and deny list, **lease
//! fence** (`lease`), freshness guard, secure-field / **credential** / risk gates,
//! the caller's **admission hook** (`admission`, CodeRight EFF-001), then runs and
//! is *settled*; receipts name the tier and the gate that refused. Lifecycle events
//! (`events`: started, stopped, target exited, denied, lease granted/fenced) go to the
//! caller's journal; counters are content-free; nothing is uploaded.
//! Product policy (dictation, command classification, pill UI) stays in the product.
//!
//! Outside the engine: [`control`] is the EFF-001 effect gate, the PTY-002 input lease
//! (with a durable store) and the allowlist as an admission hook; [`offscreen`] launches
//! and qualifies a window placed outside every display; `macos::background` is raw
//! per-pid input and AX reads behind that gate. Every effect they run honours the kill switch
//! (`policy::kill`), and the allowlist applies wherever a gate is built on
//! `control::policy_hook::PolicyAdmission`. This crate has no dependency on any QA crate.
//!
//! Threading (macOS): NSWorkspace publishes the app list and frontmost app through
//! the main run loop. Call from the main thread of a CLI/test, or from any thread of
//! an app whose main loop is running.
//!
//! Hosting: in-process only, no daemon. `launch` uses the short-lived system `open`
//! (macOS) and, only if `CGWindowListCreateImage` is missing, `screencapture`; both
//! are waited children (a strict zero-child profile should not call `launch`).

pub mod admission;
pub mod capture_safety;
pub mod clipboard;
pub mod control;
pub mod delivery;
#[cfg(feature = "desktop-context")]
pub mod desktop;
pub mod engine;
pub mod events;
pub mod focus;
pub mod foreign;
pub mod hands;
pub mod in_app;
pub mod input_watch;
pub mod json;
pub mod keys;
pub mod lease;
pub mod marker;
pub mod media_keys;
pub mod model;
pub mod offscreen;
pub mod owner_view;
#[cfg(feature = "paths")]
pub mod paths;
pub mod platform;
pub mod png;
pub mod policy;
pub mod proof;
pub mod redact;
pub mod screen;
pub mod screen_methods;
pub mod secret;
pub mod sensitive;
pub mod text_select;
pub mod uia_text;
pub mod verify;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod win;

pub use admission::{Admission, Admit, AllowAll, EffectKind, EffectRequest, Settled};
pub use capture_safety::{probe_capture_safety, CaptureSafety, CaptureSafetyReport};
pub use delivery::{
    DeliveryOptions, DeliveryOutcome, DeliveryRecord, FocusPin, HeldClipboard, Why,
};
pub use engine::{ActOptions, ActOutcome, Automation, Guard};
pub use events::{DeniedBy, Journal, LifecycleEvent, MemoryJournal, Metrics};
pub use focus::{FocusReport, FocusWatch};
pub use hands::{
    resolve_unique, ActionLedger, AttemptResult, CaptureTicket, CaptureTickets, Climb,
    ClimbOutcome, Hands, HeldStep, LedgerEntry, LedgerState, MachineForegroundLease, ResolveError,
    RungAttempt, StepScope,
};
pub use input_watch::{InputWatch, OwnerInput, SystemInputWatch};
pub use lease::{
    Candidate, Fence, ForegroundGrant, ForegroundLease, ForegroundState, LadderPlan, Lease,
    LeaseRequest, LeaseStatus, OnTakeback, Rung, StepChooser, StepContext, StepVerdict, LADDER,
};
pub use media_keys::{send_media_key, MediaKey};
pub use model::*;
pub use platform::{ClipSnapshot, InputEvent, Platform};
pub use policy::{
    classify_risk, credential_label, kill, killed, looks_secret, redact, reset_kill, Attempt,
    EvidenceSink, Indicator, JsonlEvidence, MemoryEvidence, MemoryIndicator, Policy, Receipt,
    ResultKind, SessionEvent,
};
pub use redact::{MaskText, Redactor, ShotContext, ShotReport};
pub use secret::{origin_of_url, FieldOrigin, Secret};
pub use text_select::{
    ControlIdentity, DocumentSnapshot, ObservedSelection, SelectionProof, TextSelectError,
    TextSelectResult,
};
pub use verify::{
    compare, observe_compare, Delta, Observed, Verdict, VerifiedOutcome, WindowState,
};

#[cfg(target_os = "macos")]
pub type NativeTextTarget = macos::text_select::TextTarget;
#[cfg(windows)]
pub type NativeTextTarget = win::text_select::TextTarget;

#[cfg(target_os = "macos")]
pub type NativePlatform = macos::MacPlatform;
#[cfg(windows)]
pub type NativePlatform = win::WinPlatform;

/// The real backend for this OS.
#[cfg(any(target_os = "macos", windows))]
pub fn native(policy: Policy) -> Automation<NativePlatform> {
    Automation::new(NativePlatform::new(), policy)
}

// Check branch only: selects this crate for a hosted run; never merged.
