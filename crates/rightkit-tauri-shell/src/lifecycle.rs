//! Startup / shutdown order and RunEvent routing.
//!
//! Startup (plugin `setup`, then Tauri creates windows):
//!
//! 1. single-instance arbitration (a second launch forwards argv and exits before anything heavy)
//! 2. shared state managed, 3. native menu, 4. tray
//! 5. engine started off the UI thread (never blocks first paint), 6. watchdog
//! 7. each webview becomes ready: native hardening, saved geometry restored, window shown
//!    (unless launched with `--background`)
//! 8. deep links queued from argv are delivered when the frontend calls `rk_shell_ready`; file paths
//!    from argv (and later from second launches and macOS open-file events) wait for
//!    `rk_shell_open_paths_ready` and reach the renderer broker-granted (see [`crate::open_paths`])
//!
//! Shutdown (`quit` -> `ExitRequested` -> `Exit`): mark exiting (new engine calls refused), save
//! window geometry, stop the engine (bounded), remove the tray, release the single-instance
//! service.
//!
//! Mechanisms: host `tray.rs` Quit (engine shutdown before exit), `hub_window` (close hides,
//! Dock reopen restores), host `RunEvent::Reopen`, host `window_state` save hooks.

use crate::shell_window::shell_window;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, RunEvent, Runtime, WindowEvent, Wry};

use crate::quit::{ExitStep, QuitAction, QuitStep};
use crate::{ShellState, EVENT_DEEP_LINK, EVENT_MENU, EVENT_QUIT_REQUESTED, EVENT_SECOND_INSTANCE};

/// True when this launch asked to stay in the tray (`--background`). A restart after an update repeats the first
/// launch's arguments; when the window was open at that moment, this launch shows it again.
pub fn launched_in_background() -> bool {
    !REOPENS_WINDOW.get().copied().unwrap_or(false)
        && std::env::args().any(|a| a == crate::autostart::BACKGROUND_ARG)
}

static REOPENS_WINDOW: OnceLock<bool> = OnceLock::new();
const REOPEN_FILE: &str = "reopen-window";
/// An older note is from a restart that never came; the login start after it stays hidden.
const REOPEN_WITHIN: Duration = Duration::from_secs(10 * 60);

/// Before a restart for an update: note that a window is open, minimized counts, for the next launch.
#[cfg(feature = "update")]
pub(crate) fn note_open_window(app: &AppHandle<Wry>) {
    let open = app
        .webview_windows()
        .values()
        .any(|w| w.is_visible().unwrap_or(false) || w.is_minimized().unwrap_or(false));
    let Some(state) = app.try_state::<ShellState>() else {
        return;
    };
    if open {
        if let Err(e) = write_reopen_note(state.windows.dir()) {
            eprintln!("rightkit-tauri-shell: the window may stay hidden after the update: {e}");
        }
    }
}

/// The install failed, so no restart follows.
#[cfg(all(windows, feature = "update"))]
pub(crate) fn forget_open_window(app: &AppHandle<Wry>) {
    if let Some(state) = app.try_state::<ShellState>() {
        let _ = std::fs::remove_file(state.windows.dir().join(REOPEN_FILE));
    }
}

/// At setup, before any window is ready.
pub(crate) fn take_open_window(dir: &Path) {
    let _ = REOPENS_WINDOW.set(take_reopen_note(dir, REOPEN_WITHIN));
}

#[cfg(any(feature = "update", test))]
fn write_reopen_note(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(REOPEN_FILE), b"")
}

fn take_reopen_note(dir: &Path, within: Duration) -> bool {
    let path = dir.join(REOPEN_FILE);
    let fresh = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age <= within);
    // A note that cannot be removed does not count, or every login start would open the window.
    std::fs::remove_file(&path).is_ok() && fresh
}

static OWNER_REVEAL: OnceLock<fn() -> (bool, bool)> = OnceLock::new();
static TESTER_DRIVES: AtomicBool = AtomicBool::new(false);

pub fn set_owner_reveal(f: fn() -> (bool, bool)) {
    let _ = OWNER_REVEAL.set(f);
}

/// The shell was told a tester drives this process ([`crate::ShellBuilder::owner_session`]).
pub(crate) fn note_tester() {
    TESTER_DRIVES.store(true, Ordering::SeqCst);
}

/// The host's [`set_owner_reveal`] answer. Without one, a session a tester drives or one an
/// extension presents as hidden holds back both reveals; the person's own holds back neither.
fn owner_reveal() -> (bool, bool) {
    OWNER_REVEAL.get().map_or_else(
        || {
            let closed = TESTER_DRIVES.load(Ordering::SeqCst) || crate::startup_extension::hidden();
            (closed, closed)
        },
        |answer| answer(),
    )
}

pub fn qa_hidden() -> bool {
    owner_reveal().0
}

pub fn qa_background() -> bool {
    owner_reveal().1
}

/// The policy of a host that puts a window on screen: a hidden session stays out of the Dock.
pub fn activation_in_session(hidden: bool) -> Activation {
    if hidden {
        Activation::Accessory
    } else {
        Activation::Regular
    }
}

/// Whether a window takes a notice now: it is visible, or the session is hidden and no window of
/// it ever will be.
pub fn takes_notices(hidden: bool, visible: Option<bool>) -> bool {
    hidden || visible.unwrap_or(false)
}

#[cfg(test)]
mod session_tests {
    use super::*;

    #[test]
    fn each_session_kind_has_its_launch_rights() {
        let rights = |owner_hidden| launch_rights(SessionKind::from_owner(owner_hidden));
        let person = LaunchRights {
            claim_instance: true,
            activate: true,
            discover: true,
            start_identity: true,
            yield_when_hidden: true,
        };
        // No owner session in the environment is the person's own launch.
        assert_eq!(SessionKind::from_owner(None), SessionKind::default());
        assert_eq!(rights(None), person);
        assert_eq!(
            rights(Some(false)),
            LaunchRights {
                claim_instance: false,
                yield_when_hidden: false,
                ..person
            }
        );
        assert_eq!(
            rights(Some(true)),
            LaunchRights {
                claim_instance: false,
                activate: false,
                discover: false,
                start_identity: false,
                yield_when_hidden: false,
            }
        );
    }

    #[test]
    fn a_hidden_session_stays_out_of_the_dock_and_takes_every_notice() {
        assert_eq!(activation_in_session(true), Activation::Accessory);
        assert_eq!(activation_in_session(false), Activation::Regular);
        assert!(takes_notices(true, Some(false)) && takes_notices(true, None));
        assert!(takes_notices(false, Some(true)));
        assert!(!takes_notices(false, Some(false)) && !takes_notices(false, None));
    }
}

/// Why the shell is bringing a window up. Every source asks the same guard ([`reveal_mode`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RevealSource {
    /// macOS Dock reopen (`RunEvent::Reopen`).
    Reopen,
    /// The OS handed the app a URL or file (`RunEvent::Opened`).
    Opened,
    /// A second launch forwarded to the primary.
    SecondInstance,
    /// The main webview became ready.
    ShowOnReady,
    /// Tray menu "Show" or a tray click.
    Tray,
    /// The `rk_shell_window` `show` command from the renderer.
    WindowCommand,
    /// `windows::open` (create or re-reveal a secondary window).
    OpenWindow,
    /// `WindowStateStore::restore_with` visibility options.
    Restore,
    /// A host call to `windows::reveal`.
    Api,
}

/// What the guard allows for one reveal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevealMode {
    /// Nothing: no show, no unminimise, no focus, no activation.
    Forbidden,
    /// QA background: native order-back only; never unminimise or focus.
    Background,
    /// Ordinary production reveal.
    Foreground,
}

/// The documented truthy values for a never-show environment variable, compared exactly
/// (ASCII case-insensitive, no trimming).
pub const NEVER_SHOW_TRUTHY: [&str; 4] = ["1", "true", "yes", "on"];

/// True when an environment value means "never show": exactly one of [`NEVER_SHOW_TRUTHY`]
/// (`1`, `true`, `yes`, `on`), ASCII case-insensitive. Anything else (unset, empty, `0`, padded or
/// unrecognised text) is off.
pub fn env_means_never_show(value: Option<&OsStr>) -> bool {
    let Some(value) = value.and_then(|v| v.to_str()) else {
        return false;
    };
    NEVER_SHOW_TRUTHY
        .iter()
        .any(|truthy| value.eq_ignore_ascii_case(truthy))
}

/// True when the value is exactly `expected` (case-sensitive, no trimming).
pub fn env_equals(value: Option<&OsStr>, expected: &str) -> bool {
    value.is_some_and(|v| v == OsStr::new(expected))
}

/// The host's say over window visibility, evaluated by [`ShowPolicy::mode`].
#[derive(Debug, Clone)]
pub struct ShowPolicy {
    /// Host-declared: the shell never shows, unminimises or focuses a window, and on macOS the app
    /// is a Prohibited-activation app.
    pub never_show: bool,
    /// Extra environment variables that mean never-show when set to a truthy value (see [`env_means_never_show`]).
    pub never_show_env: Vec<String>,
    /// Environment variables that mean never-show only when set to exactly the paired value
    /// (see [`env_equals`]), for a harness whose variable uses its own token.
    pub never_show_env_values: Vec<(String, String)>,
    /// Whether `Reopen` and `Opened` may reveal at all (also needs the module).
    pub reveal_on_reopen: bool,
}

impl Default for ShowPolicy {
    fn default() -> Self {
        Self {
            never_show: false,
            never_show_env: Vec::new(),
            never_show_env_values: Vec::new(),
            reveal_on_reopen: true,
        }
    }
}

impl ShowPolicy {
    /// True when never-show is declared by the host or by any registered environment variable.
    pub fn is_never_show(&self, env: &dyn Fn(&str) -> Option<OsString>) -> bool {
        self.never_show
            || self
                .never_show_env
                .iter()
                .any(|name| env_means_never_show(env(name).as_deref()))
            || self
                .never_show_env_values
                .iter()
                .any(|(name, expected)| env_equals(env(name).as_deref(), expected))
    }

    /// [`ShowPolicy::is_never_show`] against the process environment.
    pub fn never_show_now(&self) -> bool {
        self.is_never_show(&|name: &str| std::env::var_os(name))
    }

    /// The one decision. Never-show beats everything; the reopen opt-out beats QA mode.
    pub fn mode(
        &self,
        source: RevealSource,
        qa_background: bool,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> RevealMode {
        if self.is_never_show(env) {
            return RevealMode::Forbidden;
        }
        if matches!(source, RevealSource::Reopen | RevealSource::Opened) && !self.reveal_on_reopen {
            return RevealMode::Forbidden;
        }
        if qa_background {
            RevealMode::Background
        } else {
            RevealMode::Foreground
        }
    }

    /// [`ShowPolicy::mode`] against the process environment and `RIGHTKIT_QA_BACKGROUND`.
    pub fn mode_now(&self, source: RevealSource) -> RevealMode {
        if session_forbids_showing() {
            return RevealMode::Forbidden;
        }
        self.mode(source, qa_background(), &|name: &str| {
            std::env::var_os(name)
        })
    }
}

/// THE guard. Every path that shows, unminimises or focuses a window (reopen, opened, second
/// instance, show-on-ready, tray, the window command, `windows::open`, `windows::reveal`, restore)
/// asks this function and does exactly what the answer allows. Without `ShellState` (a standalone
/// helper outside the plugin) the default policy applies.
pub fn reveal_mode<R: Runtime>(app: &AppHandle<R>, source: RevealSource) -> RevealMode {
    match app.try_state::<ShellState>() {
        Some(state) => state.show_policy.mode_now(source),
        None => ShowPolicy::default().mode_now(source),
    }
}

/// True when the host forbade showing windows (builder flag or registered environment variable).
pub fn never_show<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<ShellState>()
        .is_some_and(|state| state.show_policy.never_show_now())
}

/// A hidden session's windows stay off the desktop on Windows, where the page runs without being
/// shown. On macOS they are ordered behind the others: a page that is never shown draws no frames.
fn session_forbids_showing() -> bool {
    cfg!(windows) && crate::startup_extension::hidden()
}

/// Whether a window may be maximized, restored, minimized or put in fullscreen now. One that is
/// kept hidden may not: Windows shows a hidden window when its state changes.
pub(crate) fn may_change_state<R: Runtime>(app: &AppHandle<R>, visible: bool) -> bool {
    visible || !(never_show(app) || session_forbids_showing())
}

/// A Dock reopen with no visible window is the only reopen that asks to reveal.
pub fn reopen_wants_reveal(has_visible_windows: bool) -> bool {
    !has_visible_windows
}

/// macOS: make the app Prohibited (no Dock icon, no menu bar, never frontmost) when never-show
/// applies. Idempotent; called at plugin setup and again when each webview is ready.
#[cfg(target_os = "macos")]
pub(crate) fn enforce_never_show(app: &AppHandle<Wry>, policy: &ShowPolicy) {
    if policy.never_show_now() {
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn enforce_never_show(_app: &AppHandle<Wry>, _policy: &ShowPolicy) {}

/// macOS: start under the Accessory policy (no Dock icon) for an app that starts with no window.
#[cfg(target_os = "macos")]
pub(crate) fn enforce_start_accessory(app: &AppHandle<Wry>) {
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn enforce_start_accessory(_app: &AppHandle<Wry>) {}

/// How a launch takes part in single-instance arbitration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceMode {
    /// The host turned single instance off: no claim, no forward.
    Disabled,
    /// Claim the primary, or forward to it and exit (the default).
    Arbitrate,
    /// A hidden QA launch (`RIGHTKIT_QA_HIDDEN=1`) of an app that opted in with
    /// `qa_instance_exempt`: it neither claims the primary nor forwards to the running instance, so
    /// it can never be revealed by, or reveal, the user's own copy.
    QaExempt,
}

/// Pure decision for [`InstanceMode`].
pub fn instance_mode(single_instance: bool, qa_exempt: bool, qa_hidden_env: bool) -> InstanceMode {
    match (single_instance, qa_exempt && qa_hidden_env) {
        (false, _) => InstanceMode::Disabled,
        (true, true) => InstanceMode::QaExempt,
        (true, false) => InstanceMode::Arbitrate,
    }
}

/// Who drives this process and whether its windows are on screen. The default is the person.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    #[default]
    Person,
    /// A tester drives it and its windows are on screen.
    Owner,
    /// A tester drives it and nothing is on screen.
    Hidden,
}

impl SessionKind {
    /// `owner_hidden`: `None` without an owner session, else whether that session is hidden.
    pub fn from_owner(owner_hidden: Option<bool>) -> Self {
        match owner_hidden {
            None => Self::Person,
            Some(false) => Self::Owner,
            Some(true) => Self::Hidden,
        }
    }
}

/// What a launch may do beside the person's own copy of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaunchRights {
    /// Claim the single instance, or forward to the running one.
    pub claim_instance: bool,
    /// Activate the app over the others (macOS).
    pub activate: bool,
    /// Look for the person's other devices.
    pub discover: bool,
    /// Start the person's identity.
    pub start_identity: bool,
    /// A window process that stands in for the engine leaves once nothing of it is on screen, so
    /// that the resident application takes over.
    pub yield_when_hidden: bool,
}

/// Only the person's launch takes the single instance and yields when hidden. A hidden one also
/// leaves the screen, the network discovery and the identity alone.
pub fn launch_rights(session: SessionKind) -> LaunchRights {
    let on_screen = session != SessionKind::Hidden;
    LaunchRights {
        claim_instance: session == SessionKind::Person,
        activate: on_screen,
        discover: on_screen,
        start_identity: on_screen,
        yield_when_hidden: session == SessionKind::Person,
    }
}

/// Whether the main window is shown when its webview is ready.
///
/// `explicit` is what the host passed to `show_on_ready` (`None`: never called). An explicit choice
/// is the host's visibility decision, so `RIGHTKIT_QA_HIDDEN` only decides when the host said
/// nothing. A login launch (`--background`) and a disabled module always keep the window hidden.
pub fn show_on_ready_decision(
    explicit: Option<bool>,
    module_enabled: bool,
    background_arg: bool,
    qa_hidden_env: bool,
) -> bool {
    if !module_enabled || background_arg {
        return false;
    }
    explicit.unwrap_or(!qa_hidden_env)
}

/// Whether the `ShowOnReady` behaviour is installed. `lifecycle_only` turns the module off, and
/// only the host's explicit `show_on_ready(true)` brings it back; every other module set is
/// decided by the module alone.
pub fn show_on_ready_installed(
    module_in_set: bool,
    lifecycle_only: bool,
    explicit: Option<bool>,
) -> bool {
    module_in_set || (lifecycle_only && explicit == Some(true))
}

/// Whether the startup cache repair runs: the host's explicit choice, else on, except under
/// `lifecycle_only` where the host owns its cache.
pub fn repair_cache_enabled(explicit: Option<bool>, lifecycle_only: bool) -> bool {
    explicit.unwrap_or(!lifecycle_only)
}

/// What happened to the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Hidden,
    Revealed,
}

/// macOS activation policy, mirrored so the decision is testable on every host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    /// Dock icon and menu bar (a normal app).
    Regular,
    /// No Dock icon, no menu bar: a background app.
    Accessory,
}

/// The activation policy a hide or reveal asks for, when the host chose "hide to background".
/// `other_visible`: some other window is still on screen, so the app must stay in the Dock.
pub fn activation_for(
    hide_to_background: bool,
    visibility: Visibility,
    other_visible: bool,
) -> Option<Activation> {
    if !hide_to_background {
        return None;
    }
    match visibility {
        Visibility::Hidden if other_visible => None,
        Visibility::Hidden => Some(Activation::Accessory),
        Visibility::Revealed => Some(Activation::Regular),
    }
}

/// Remembers the policy last applied so only real changes reach the OS.
#[derive(Debug, Default)]
pub struct ActivationTracker {
    accessory: AtomicBool,
}

impl ActivationTracker {
    /// A tracker for a process that starts under `accessory` (see `ShellBuilder::start_accessory`).
    pub fn starting(accessory: bool) -> Self {
        Self {
            accessory: AtomicBool::new(accessory),
        }
    }

    /// The change to apply for `want`, or `None` when it is no change.
    pub fn transition(&self, want: Option<Activation>) -> Option<Activation> {
        match want? {
            Activation::Accessory => {
                (!self.accessory.swap(true, Ordering::SeqCst)).then_some(Activation::Accessory)
            }
            Activation::Regular => self
                .accessory
                .swap(false, Ordering::SeqCst)
                .then_some(Activation::Regular),
        }
    }
}

/// Called after the main window is hidden or revealed: apply the macOS activation policy for a
/// "hide to background" host, then run the host's visibility callback.
pub(crate) fn note_visibility(app: &AppHandle<Wry>, visibility: Visibility) {
    let state = app.state::<ShellState>();
    let other_visible = app
        .webview_windows()
        .iter()
        .any(|(label, w)| *label != state.main_label && w.is_visible().unwrap_or(false));
    // A never-show host stays Prohibited: hide/reveal never changes the activation policy.
    let want = if state.show_policy.never_show_now() {
        None
    } else {
        activation_for(state.hide_to_background, visibility, other_visible)
    };
    if let Some(change) = state.activation.transition(want) {
        apply_activation(app, change);
    }
    if let Some(cb) = &state.on_visibility {
        cb(app, visibility);
    }
}

#[cfg(target_os = "macos")]
fn apply_activation(app: &AppHandle<Wry>, change: Activation) {
    let policy = match change {
        Activation::Regular => tauri::ActivationPolicy::Regular,
        Activation::Accessory => tauri::ActivationPolicy::Accessory,
    };
    let _ = app.set_activation_policy(policy);
}

#[cfg(not(target_os = "macos"))]
fn apply_activation(_app: &AppHandle<Wry>, _change: Activation) {}

/// Begin a quit from a host-side request (tray Quit): drain when the host opted in, else exit now.
pub(crate) fn request_quit(app: &AppHandle<Wry>, source: &'static str) {
    let state = app.state::<ShellState>();
    let alive = !app.webview_windows().is_empty();
    // Tray and menu Quit are the user's; "exit-requested" is a restart asking to leave.
    if source != "exit-requested" {
        state.quit.user_quit();
        if close_main_to_quit(app, &state) {
            return;
        }
    }
    match state.quit.request(&state.exiting, alive) {
        QuitStep::ExitNow => quit(app),
        QuitStep::AlreadyDraining => {}
        QuitStep::Drain => {
            if !start_drain(app, source) {
                state.quit.finish();
                quit(app);
            }
        }
    }
}

/// With [`crate::ShellBuilder::quit_through_close`], ask the main window to close. False when the
/// option is off or there is no window to ask.
fn close_main_to_quit(app: &AppHandle<Wry>, state: &ShellState) -> bool {
    if !state.quit_through_close || state.exiting.load(Ordering::SeqCst) {
        return false;
    }
    let Some(window) = shell_window(app, &state.main_label) else {
        return false;
    };
    state.quit_close_sent.store(true, Ordering::SeqCst);
    let asked = window.close().is_ok();
    if !asked {
        state.quit_close_sent.store(false, Ordering::SeqCst);
    }
    asked
}

/// A `SIGTERM` quits as the menu does, instead of ending the process before the page can save.
#[cfg(target_os = "macos")]
fn quit_on_terminate(app: &AppHandle<Wry>) {
    use tokio::signal::unix::{signal, SignalKind};
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(mut terminate) = signal(SignalKind::terminate()) else {
            return;
        };
        while terminate.recv().await.is_some() {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || request_quit(&handle, "terminate"));
        }
    });
}

/// The app the `applicationShouldTerminate:` answer below acts on.
#[cfg(target_os = "macos")]
static TERMINATE_APP: OnceLock<AppHandle<Wry>> = OnceLock::new();

/// Dock Quit, a log out and `terminate:` ask the app delegate first. Tao's delegate has no answer, so
/// macOS ends the app before any window is asked. This adds one; a delegate that has its own keeps it.
#[cfg(target_os = "macos")]
fn answer_should_terminate(app: &AppHandle<Wry>) {
    use objc2::ffi::class_addMethod;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{class, msg_send, sel};

    // `NSApplicationTerminateReply`.
    const CANCEL: usize = 0;
    const NOW: usize = 1;

    extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
        let Some(app) = TERMINATE_APP.get() else {
            return NOW;
        };
        let state = app.state::<ShellState>();
        if state.exiting.load(Ordering::SeqCst) || shell_window(app, &state.main_label).is_none() {
            return NOW;
        }
        // Not here: AppKit is waiting for this answer. The quit runs as the menu's does, and exits
        // the app itself once the main window is gone.
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            let quitting = handle.clone();
            let _ = handle.run_on_main_thread(move || request_quit(&quitting, "terminate"));
        });
        CANCEL
    }

    if TERMINATE_APP.set(app.clone()).is_err() {
        return;
    }
    // SAFETY: `RunEvent::Ready` arrives on the main thread. The function has the signature AppKit calls
    // `applicationShouldTerminate:` with, which `Q@:@` describes, and lives as long as the process.
    // `class_addMethod` changes nothing when the class already has the method.
    unsafe {
        let ns_app: Option<Retained<AnyObject>> =
            msg_send![class!(NSApplication), sharedApplication];
        let Some(ns_app) = ns_app else { return };
        let delegate: Option<Retained<AnyObject>> = msg_send![&*ns_app, delegate];
        let Some(delegate) = delegate else { return };
        let answer: Imp = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(should_terminate);
        let class: *const AnyClass = delegate.class();
        let _ = class_addMethod(
            class.cast_mut(),
            sel!(applicationShouldTerminate:),
            answer,
            c"Q@:@".as_ptr(),
        );
    }
}

/// Emit `quit-requested` and arm the bound. False when the renderer cannot be reached.
fn start_drain(app: &AppHandle<Wry>, source: &'static str) -> bool {
    let state = app.state::<ShellState>();
    let Some(bound) = state.quit.bound() else {
        return false;
    };
    let payload = serde_json::json!({"source": source, "boundMs": bound.as_millis() as u64});
    if app.emit(EVENT_QUIT_REQUESTED, payload).is_err() {
        return false;
    }
    let handle = app.clone();
    state.quit.arm_bound(move || quit(&handle));
    true
}

/// The renderer finished draining (or never will): exit.
pub(crate) fn finish_quit(app: &AppHandle<Wry>) {
    let state = app.state::<ShellState>();
    // `exiting` first: a quit request racing this one must see ExitNow, not start a new drain.
    state.exiting.store(true, Ordering::SeqCst);
    state.quit.finish();
    quit(app);
}

pub fn quit(app: &AppHandle<Wry>) {
    let state = app.state::<ShellState>();
    state.exiting.store(true, Ordering::SeqCst);
    match state.quit.quit_action() {
        QuitAction::Restart => restart_now(app),
        QuitAction::Exit => app.exit(0),
        QuitAction::Nothing => {}
    }
}

/// Restart the app, through the quit drain when the host opted in: the restart happens when the
/// renderer finishes or the drain bound passes. Tauri cannot hold a restart once it is requested,
/// so the drain has to run before it.
#[cfg(feature = "update")]
pub(crate) fn request_restart(app: &AppHandle<Wry>) {
    match app.try_state::<ShellState>() {
        Some(state) => {
            state.quit.restart_on_quit();
            request_quit(app, "exit-requested");
        }
        None => restart_now(app),
    }
}

/// Free the single-instance claims, then restart. On the main thread: a release hook may need it,
/// and the drain bound expires on its own thread.
fn restart_now(app: &AppHandle<Wry>) {
    // This restart launches the new copy itself: a waiting helper relaunch would add a second.
    if let Some(state) = app.try_state::<ShellState>() {
        state.quit.cancel_relaunch();
    }
    let handle = app.clone();
    let restart = move || {
        crate::single_instance::SingleInstance::destroy();
        handle.request_restart();
    };
    if app.run_on_main_thread(restart).is_err() {
        app.request_restart();
    }
}

pub(crate) fn deliver_links<'a>(app: &AppHandle<Wry>, raw: impl IntoIterator<Item = &'a str>) {
    let state = app.state::<ShellState>();
    let raw: Vec<&str> = raw.into_iter().collect();
    crate::open_url::deliver(&raw);
    state.deep.push_all(raw, &state.schemes);
    flush_links(app);
}

/// The page of the main webview is gone (reloaded, navigated or destroyed): links and paths wait
/// until the next one says it listens.
pub(crate) fn renderer_gone(app: &AppHandle<Wry>, label: &str) {
    let Some(state) = app.try_state::<ShellState>() else {
        return;
    };
    let pending = app.try_state::<crate::open_paths::PendingOpenPaths>();
    forget_ready(
        label,
        &state.main_label,
        &state.frontend_ready,
        pending.as_deref(),
    );
}

/// What [`renderer_gone`] forgets: only the main page's loss resets readiness.
fn forget_ready(
    label: &str,
    main_label: &str,
    frontend_ready: &AtomicBool,
    pending: Option<&crate::open_paths::PendingOpenPaths>,
) {
    if label != main_label {
        return;
    }
    frontend_ready.store(false, Ordering::SeqCst);
    if let Some(pending) = pending {
        pending.reset_ready();
    }
}

/// `rk_shell_ready`: only the main webview's call says that links may be sent.
pub(crate) fn mark_links_ready(caller: &str, main_label: &str, frontend_ready: &AtomicBool) {
    if caller == main_label {
        frontend_ready.store(true, Ordering::SeqCst);
    }
}

pub(crate) fn flush_links(app: &AppHandle<Wry>) {
    let state = app.state::<ShellState>();
    send_queued_links(&state.frontend_ready, &state.deep, &state.schemes, |link| {
        app.emit(EVENT_DEEP_LINK, link).is_ok()
    });
}

/// Send the queued links once the page listens. A link that cannot be sent, and everything after
/// it, goes back in the queue in order.
fn send_queued_links(
    frontend_ready: &AtomicBool,
    queue: &crate::deep_link::DeepLinkQueue,
    schemes: &[String],
    mut send: impl FnMut(&crate::deep_link::DeepLink) -> bool,
) {
    if !frontend_ready.load(Ordering::SeqCst) {
        return;
    }
    let mut links = queue.drain().into_iter();
    while let Some(link) = links.next() {
        if !send(&link) {
            let kept: Vec<_> = std::iter::once(link)
                .chain(links)
                .chain(queue.drain())
                .collect();
            queue.push_all(kept.iter().map(|l| l.raw.as_str()), schemes);
            return;
        }
    }
}

/// An app's second-instance callback: (app, argv, cwd).
pub(crate) type SecondInstanceFn<A> = std::sync::Arc<dyn Fn(&A, &[String], &str) + Send + Sync>;

/// Second-launch routing: URLs reach the open-URL hub first, then the app's callback owns the
/// rest; without one the `default` (event, deep links, reveal) runs.
pub(crate) fn route_second_instance<A>(
    app: &A,
    custom: Option<&SecondInstanceFn<A>>,
    argv: &[String],
    cwd: &str,
    default: impl Fn(&A, &[String], &str),
) {
    crate::open_url::deliver_second_instance(argv);
    match custom {
        Some(f) => f(app, argv, cwd),
        None => default(app, argv, cwd),
    }
}

/// The argument of the second launch an installer makes to have the running instance save first
/// ([`crate::ShellBuilder::prepare_setup_on_second_instance`]).
pub const PREPARE_SETUP_ARG: &str = "--prepare-setup";
/// Sent to the page for that launch.
pub const EVENT_PREPARE_SETUP: &str = "prepare-setup";

/// True when a second launch's `argv` carries [`PREPARE_SETUP_ARG`] exactly; `argv[0]` is the
/// executable and is not looked at.
pub fn wants_prepare_setup(argv: &[String]) -> bool {
    argv.iter().skip(1).any(|arg| arg == PREPARE_SETUP_ARG)
}

/// A host's say over whether a second launch reveals the main window: (app, argv, cwd) -> reveal.
pub(crate) type RevealDecider<A> =
    std::sync::Arc<dyn Fn(&A, &[String], &str) -> bool + Send + Sync>;

/// True when the default second-launch behaviour should reveal and focus the main window.
pub(crate) fn second_instance_reveals<A>(
    decider: Option<&RevealDecider<A>>,
    app: &A,
    argv: &[String],
    cwd: &str,
) -> bool {
    decider.is_none_or(|f| f(app, argv, cwd))
}

/// Holds what arrives before the app is ready; [`LaunchPark::open`] hands it back once, in the order
/// it arrived. A later item is not held, so it can overtake ones still being handled.
pub(crate) struct LaunchPark<T>(Mutex<Option<Vec<T>>>);

impl<T> LaunchPark<T> {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(Some(Vec::new())))
    }

    /// `None` when the item was parked, the item itself once the park is open.
    pub(crate) fn offer(&self, item: T) -> Option<T> {
        match self.0.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            Some(waiting) => {
                waiting.push(item);
                None
            }
            None => Some(item),
        }
    }

    pub(crate) fn open(&self) -> Vec<T> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_default()
    }
}

/// Second launches held until the app is ready, and how this app answers one.
pub(crate) struct ParkedLaunches {
    pub(crate) park: std::sync::Arc<LaunchPark<(Vec<String>, String)>>,
    pub(crate) custom: Option<SecondInstanceFn<AppHandle<Wry>>>,
    pub(crate) decider: Option<RevealDecider<AppHandle<Wry>>>,
}

/// A second launch reached the primary: its existing files go to the open-paths queue (granted by
/// the broker once the renderer is ready), then the usual routing runs. The paths are delivered
/// whether the host replaces the default behaviour with `on_second_instance` or not.
pub(crate) fn on_second_launch(
    app: &AppHandle<Wry>,
    custom: Option<&SecondInstanceFn<AppHandle<Wry>>>,
    argv: &[String],
    cwd: &str,
    decider: Option<&RevealDecider<AppHandle<Wry>>>,
) {
    crate::open_paths::deliver_argv(app, argv, cwd);
    route_second_instance(app, custom, argv, cwd, |app, argv, cwd| {
        on_second_instance(app, argv, cwd, decider)
    });
}

pub(crate) fn on_second_instance(
    app: &AppHandle<Wry>,
    argv: &[String],
    cwd: &str,
    decider: Option<&RevealDecider<AppHandle<Wry>>>,
) {
    let _ = app.emit(
        EVENT_SECOND_INSTANCE,
        serde_json::json!({"argv": argv, "cwd": cwd}),
    );
    deliver_links(app, argv.iter().skip(1).map(String::as_str));
    if second_instance_reveals(decider, app, argv, cwd) {
        crate::windows::reveal_with(app, None, RevealSource::SecondInstance);
    }
}

pub(crate) fn on_menu_event(app: &AppHandle<Wry>, id: &str) {
    if id == crate::menu::ID_QUIT {
        request_quit(app, "menu");
        return;
    }
    let state = app.state::<ShellState>();
    let _ = app.emit(EVENT_MENU, serde_json::json!({"id": id}));
    if let Some(cb) = &state.on_menu {
        cb(app, id);
    }
}

/// Let the next close request of the window `label` past the close hook. Returns `false` when an
/// approval is already waiting for that window's close, so a repeated request leaves one, not two.
#[must_use]
pub(crate) fn approve_close(state: &ShellState, label: &str) -> bool {
    let mut approved = state
        .close_approved
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if approved.iter().any(|l| l == label) {
        return false;
    }
    approved.push(label.to_owned());
    true
}

/// Drop an unused approval: the close failed or its window is gone, so a later window with the same
/// label must ask the close hook itself.
pub(crate) fn forget_close_approval(state: &ShellState, label: &str) {
    state
        .close_approved
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|l| l != label);
}

/// Whether the app's close hook (see [`crate::ShellBuilder::on_close_requested`]) keeps the window
/// open for this close request. A label the app approved with `rk_shell_force_close` closes once,
/// without asking the hook again.
fn close_vetoed(app: &AppHandle<Wry>, state: &ShellState, label: &str) -> bool {
    let Some(hook) = state.close_hook.as_ref() else {
        return false;
    };
    {
        let mut approved = state
            .close_approved
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(at) = approved.iter().position(|l| l == label) {
            approved.remove(at);
            return false;
        }
    }
    !matches!(hook(app, label), crate::CloseDecision::Allow)
}

/// Feed the idle machine a minimise or restore of the main window (only for a host that asked with
/// `IdleOptions::start_on_minimize` or `IdleTrigger::Minimised`).
fn note_minimized_for_idle(app: &AppHandle<Wry>, label: &str) {
    let state = app.state::<ShellState>();
    if label != state.main_label
        || !state
            .idle
            .as_ref()
            .is_some_and(|h| h.options.minimise_enabled())
    {
        return;
    }
    if let Some(w) = shell_window(app, label) {
        crate::idle::note_minimized(app, w.is_minimized().unwrap_or(false));
    }
}

/// Set at `RunEvent::Ready`, from when the configured windows exist.
#[cfg(any(target_os = "macos", target_os = "ios"))]
static APP_READY: AtomicBool = AtomicBool::new(false);

/// Reveal for a run event, on a new thread: Tauri holds its plugin lock during the event and
/// building the window again takes it (`run_on_main_thread` would run inline, under the same lock).
/// Nothing before `Ready`: a file opened at launch arrives then, and recreating `main` would make
/// Tauri panic on the configured window's label.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn reveal_after_event(app: &AppHandle<Wry>, source: RevealSource) {
    if !APP_READY.load(Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || crate::windows::reveal_with(&app, None, source));
}

pub(crate) fn run_event(app: &AppHandle<Wry>, event: &RunEvent) {
    let state = app.state::<ShellState>();
    match event {
        // The configured windows exist and the app's setup has run. A reveal before this is lost, and
        // one that recreates `main` makes Tauri panic on the configured window's label.
        RunEvent::Ready => {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            APP_READY.store(true, Ordering::SeqCst);
            #[cfg(target_os = "macos")]
            if state.quit_through_close {
                quit_on_terminate(app);
                answer_should_terminate(app);
            }
            if let Some(parked) = app.try_state::<ParkedLaunches>() {
                let waiting = parked.park.open();
                if !waiting.is_empty() {
                    let app = app.clone();
                    let (custom, decider) = (parked.custom.clone(), parked.decider.clone());
                    // Not here: Tauri holds its plugin lock during this event, and building a window
                    // takes it. `run_on_main_thread` would run inline, under the same lock.
                    std::thread::spawn(move || {
                        for (argv, cwd) in waiting {
                            on_second_launch(&app, custom.as_ref(), &argv, &cwd, decider.as_ref());
                        }
                    });
                }
            }
        }
        RunEvent::WindowEvent { label, event, .. } => match event {
            WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
                if state.modules.contains(crate::Module::WindowState) {
                    state.windows.schedule_save(app.clone(), label.clone());
                }
                if matches!(event, WindowEvent::Resized(_)) {
                    if let Some(w) = app.get_webview_window(label) {
                        if state.modules.contains(crate::Module::Frameless) {
                            state.traffic.reapply(&w);
                        }
                    }
                    note_minimized_for_idle(app, label);
                }
            }
            WindowEvent::Focused(false) => note_minimized_for_idle(app, label),
            WindowEvent::Focused(true) => {
                if let Some(w) = app.get_webview_window(label) {
                    if state.modules.contains(crate::Module::Frameless) {
                        state.traffic.reapply(&w);
                    }
                }
                if *label == state.main_label {
                    crate::idle::note_visible(app);
                }
            }
            WindowEvent::CloseRequested { api, .. } => {
                if *label == state.main_label {
                    let quitting = state.quit_close_sent.swap(false, Ordering::SeqCst);
                    state.quit_when_closed.store(quitting, Ordering::SeqCst);
                }
                // The app's close hook runs first: a vetoed or deferred close changes nothing else.
                if close_vetoed(app, &state, label) {
                    api.prevent_close();
                } else {
                    if state.modules.contains(crate::Module::WindowState) {
                        let _ = state.windows.save_now(app, label);
                    }
                    if *label == state.main_label
                        && crate::surface::close_hides(app, state.close_to_tray, label)
                        && !state.exiting.load(Ordering::SeqCst)
                        && !state.quit_when_closed.load(Ordering::SeqCst)
                    {
                        api.prevent_close();
                        let destroyed = shell_window(app, label)
                            .and_then(|w| crate::windows::hide_or_destroy(app, &w).ok())
                            .unwrap_or(false);
                        if !destroyed {
                            crate::idle::note_hidden(app, true);
                        }
                        note_visibility(app, Visibility::Hidden);
                    }
                }
            }
            // A display was rescaled or moved: shown overlays are brought back where they belong.
            #[cfg(feature = "overlay")]
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(overlays) = app.try_state::<crate::overlay_host::OverlayService>() {
                    let _ = overlays.monitors_changed(app);
                }
            }
            // An app's drop policy replaces the default grant-everything delivery below.
            WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, position })
                if state.file_drop.is_some() =>
            {
                if let Some(policy) = &state.file_drop {
                    crate::open_paths::deliver_drop(
                        app,
                        &state,
                        policy,
                        label,
                        paths,
                        (position.x, position.y),
                    );
                }
            }
            WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, position }) => {
                let granted: Vec<String> = paths
                    .iter()
                    .filter_map(|p| std::fs::canonicalize(p).ok())
                    .filter_map(|p| state.broker.grant_normalized(p).ok())
                    .collect();
                let scale = shell_window(app, label)
                    .and_then(|w| w.scale_factor().ok())
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .unwrap_or(1.0);
                let _ = app.emit_to(
                    label.as_str(),
                    crate::EVENT_DROP,
                    serde_json::json!({
                        "paths": granted,
                        "x": position.x / scale,
                        "y": position.y / scale,
                    }),
                );
            }
            WindowEvent::Destroyed => {
                renderer_gone(app, label);
                forget_close_approval(&state, label);
                crate::windows::release_modal(app, label);
                #[cfg(feature = "viewer")]
                crate::content_webview::forget(label);
                if let Some(surfaces) = app.try_state::<crate::surface::SurfaceRegistry>() {
                    surfaces.forget(label);
                }
                if *label == state.main_label && state.quit_when_closed.load(Ordering::SeqCst) {
                    quit(app);
                }
            }
            _ => {}
        },
        RunEvent::ExitRequested { api, code, .. } => {
            // `code == None`: the last window closed. A tray-resident app keeps running.
            // A `DestroyAndRecreate` host keeps running with no window: its main window comes back on reveal.
            if code.is_none()
                && (state.destroy_on_close
                    || crate::surface::close_hides(app, state.close_to_tray, &state.main_label))
                && !state.exiting.load(Ordering::SeqCst)
            {
                api.prevent_exit();
                return;
            }
            // Opt-in drain: ask the renderer to flush first. `exiting` set by finish/force/bound
            // makes this return ExitNow, so the exit that follows never prompts twice.
            let restart_exit = *code == Some(tauri::RESTART_EXIT_CODE);
            let step = state.quit.request_exit(
                restart_exit,
                &state.exiting,
                !app.webview_windows().is_empty(),
            );
            let drain_started = step == QuitStep::Drain && start_drain(app, "exit-requested");
            match state
                .quit
                .exit_step(step, drain_started, restart_exit, &state.exiting)
            {
                ExitStep::KeepForDrain | ExitStep::AlreadyDraining => {
                    api.prevent_exit();
                    return;
                }
                ExitStep::HoldAndRestart => {
                    api.prevent_exit();
                    restart_now(app);
                    return;
                }
                ExitStep::Proceed => {}
            }
            if let Some(surfaces) = app.try_state::<crate::surface::SurfaceRegistry>() {
                surfaces.cancel_fallbacks();
            }
            for w in app.webview_windows().keys() {
                if state.modules.contains(crate::Module::WindowState) {
                    let _ = state.windows.save_now(app, w);
                }
            }
        }
        RunEvent::Exit => shutdown(app),
        #[cfg(target_os = "macos")]
        RunEvent::Reopen {
            has_visible_windows,
            ..
        } => {
            if reopen_wants_reveal(*has_visible_windows) {
                reveal_after_event(app, RevealSource::Reopen);
            }
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        RunEvent::Opened { urls } => {
            // `file://` URLs are documents to open, not links: they wait for the renderer in the
            // open-paths queue and arrive broker-granted. Everything else is a link.
            let opened = crate::open_paths::split_opened_urls(urls);
            if !opened.links.is_empty() {
                deliver_links(app, opened.links.iter().map(String::as_str));
            }
            crate::open_paths::deliver_candidates(app, opened.files);
            reveal_after_event(app, RevealSource::Opened);
        }
        _ => {}
    }
}

fn shutdown(app: &AppHandle<Wry>) {
    let state = app.state::<ShellState>();
    state.exiting.store(true, Ordering::SeqCst);
    // Taken first: the ordered shutdown below must not count against its time limit.
    let relaunch = state.quit.take_relaunch(std::time::Instant::now());
    // The watchdog first: a slow ordered exit is not a UI stall, and its threads must not outlive
    // the app. Bounded by `WatchdogConfig::shutdown_bound`.
    let _ = crate::watchdog::shutdown();
    #[cfg(feature = "overlay")]
    if let Some(overlays) = app.try_state::<crate::overlay_host::OverlayService>() {
        overlays.dispose_all();
    }
    #[cfg(feature = "engine")]
    if let Some(engine) = &state.engine {
        let _ = engine.shutdown_ordered();
    }
    if state.tray.is_some() {
        let _ = app.remove_tray_by_id(crate::tray::TRAY_ID);
    }
    // A relaunch that waited for the quit drain lets its helper go on and releases the claim here.
    if let Some(relaunch) = relaunch {
        relaunch();
    }
    // Releasing the claims frees the single-instance record.
    crate::single_instance::release_all();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::Arc;

    type Calls = Arc<Mutex<Vec<(Vec<String>, String)>>>;

    #[test]
    fn only_the_exact_argument_after_the_executable_asks_for_setup() {
        let argv = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert!(wants_prepare_setup(&argv(&["app", "--prepare-setup"])));
        assert!(wants_prepare_setup(&argv(&[
            "app",
            "file.txt",
            "--prepare-setup"
        ])));
        assert!(!wants_prepare_setup(&argv(&["--prepare-setup"])));
        assert!(!wants_prepare_setup(&argv(&["app", "--prepare-setup=1"])));
        assert!(!wants_prepare_setup(&argv(&["app"])));
    }

    #[test]
    fn a_launch_during_setup_waits_and_later_ones_pass_through() {
        let park = LaunchPark::new();
        assert_eq!(park.offer(1), None);
        assert_eq!(park.offer(2), None);
        assert_eq!(park.open(), [1, 2]);
        assert_eq!(park.offer(3), Some(3));
        assert!(park.open().is_empty());
    }

    #[test]
    fn a_reopen_note_counts_once_and_only_while_it_is_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("shell");
        assert!(!take_reopen_note(&state, REOPEN_WITHIN));
        write_reopen_note(&state).unwrap();
        assert!(take_reopen_note(&state, REOPEN_WITHIN));
        assert!(!take_reopen_note(&state, REOPEN_WITHIN));
        write_reopen_note(&state).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert!(!take_reopen_note(&state, Duration::from_millis(1)));
        assert!(!state.join(REOPEN_FILE).exists(), "an old note goes too");
    }

    #[test]
    fn links_and_paths_wait_again_once_the_main_page_is_gone() {
        let links = AtomicBool::new(true);
        let paths = crate::open_paths::PendingOpenPaths::new();
        assert!(paths.mark_ready_and_drain().is_empty());

        forget_ready("settings", "main", &links, Some(&paths));
        assert!(links.load(Ordering::SeqCst));
        assert!(paths.is_ready());

        forget_ready("main", "main", &links, Some(&paths));
        assert!(!links.load(Ordering::SeqCst));
        let path = std::path::PathBuf::from("/later/one.md");
        assert!(paths.queue_or_take(vec![path.clone()]).is_empty());
        assert_eq!(paths.mark_ready_and_drain(), vec![path]);
    }

    #[test]
    fn only_the_main_page_makes_links_ready() {
        let ready = AtomicBool::new(false);
        mark_links_ready("settings", "main", &ready);
        assert!(!ready.load(Ordering::SeqCst));
        mark_links_ready("main", "main", &ready);
        assert!(ready.load(Ordering::SeqCst));
    }

    #[test]
    fn links_that_cannot_be_sent_stay_queued_in_order() {
        let schemes = vec!["app".to_string()];
        let queue = crate::deep_link::DeepLinkQueue::default();
        queue.push_all(["app://one", "app://two", "app://three"], &schemes);
        let ready = AtomicBool::new(true);
        let mut sent = Vec::new();
        send_queued_links(&ready, &queue, &schemes, |link| {
            let ok = link.host != "two";
            if ok {
                sent.push(link.raw.clone());
            }
            ok
        });
        assert_eq!(sent, ["app://one"]);
        send_queued_links(&ready, &queue, &schemes, |link| {
            sent.push(link.raw.clone());
            true
        });
        assert_eq!(sent, ["app://one", "app://two", "app://three"]);
    }

    #[test]
    fn default_runs_without_a_callback() {
        let ran = Cell::new(0);
        let argv = vec!["app".to_owned()];
        route_second_instance(&(), None, &argv, "/w", |_, a, c| {
            assert_eq!((a, c), (&argv[..], "/w"));
            ran.set(ran.get() + 1);
        });
        assert_eq!(ran.get(), 1);
    }

    #[test]
    fn custom_callback_gets_argv_and_cwd_and_suppresses_default() {
        let calls: Calls = Arc::default();
        let c = calls.clone();
        let cb: SecondInstanceFn<()> =
            Arc::new(move |_, a, cwd| c.lock().unwrap().push((a.to_vec(), cwd.to_owned())));
        let argv = vec!["app".to_owned(), "--x".to_owned()];
        route_second_instance(&(), Some(&cb), &argv, "/work", |_, _, _| {
            panic!("default focus behaviour must not run")
        });
        assert_eq!(*calls.lock().unwrap(), vec![(argv, "/work".to_owned())]);
    }

    #[test]
    fn the_default_second_launch_reveals_unless_the_host_declines() {
        let argv = vec!["app".to_owned()];
        assert!(second_instance_reveals::<()>(None, &(), &argv, "/w"));
        let yes: RevealDecider<()> = Arc::new(|_, _, _| true);
        let no: RevealDecider<()> = Arc::new(|_, a, cwd| a.len() > 5 && cwd == "/w");
        assert!(second_instance_reveals(Some(&yes), &(), &argv, "/w"));
        assert!(!second_instance_reveals(Some(&no), &(), &argv, "/w"));
    }
}

#[cfg(test)]
mod lifecycle_host_tests {
    use super::{
        activation_for, instance_mode, repair_cache_enabled, show_on_ready_decision,
        show_on_ready_installed, Activation, ActivationTracker, InstanceMode, Visibility,
    };
    use crate::modules::{Module, ModuleSet};
    use crate::Shell;
    use tauri::plugin::Plugin;

    #[test]
    fn lifecycle_only_defaults_show_on_ready_and_cache_repair_off_unless_the_host_turns_them_on() {
        // show on ready: (module in set, lifecycle_only, explicit)
        assert!(!show_on_ready_installed(false, true, None));
        assert!(!show_on_ready_installed(false, true, Some(false)));
        assert!(show_on_ready_installed(false, true, Some(true)));
        // Not lifecycle_only: the module alone decides, an explicit call does not resurrect it.
        assert!(show_on_ready_installed(true, false, None));
        assert!(!show_on_ready_installed(false, false, Some(true)));
        // cache repair: (explicit, lifecycle_only)
        assert!(!repair_cache_enabled(None, true));
        assert!(repair_cache_enabled(Some(true), true));
        assert!(!repair_cache_enabled(Some(false), true));
        assert!(repair_cache_enabled(None, false));
        assert!(!repair_cache_enabled(Some(false), false));
    }

    #[test]
    fn hide_to_background_goes_accessory_on_hide_and_regular_on_reveal() {
        assert_eq!(
            activation_for(true, Visibility::Hidden, false),
            Some(Activation::Accessory)
        );
        assert_eq!(
            activation_for(true, Visibility::Revealed, false),
            Some(Activation::Regular)
        );
    }

    #[test]
    fn another_visible_window_keeps_the_app_regular_and_the_default_changes_nothing() {
        assert_eq!(activation_for(true, Visibility::Hidden, true), None);
        for v in [Visibility::Hidden, Visibility::Revealed] {
            for other in [false, true] {
                assert_eq!(
                    activation_for(false, v, other),
                    None,
                    "default must not change policy"
                );
            }
        }
    }

    #[test]
    fn the_tracker_applies_only_real_changes() {
        let t = ActivationTracker::default();
        assert_eq!(
            t.transition(Some(Activation::Regular)),
            None,
            "already regular"
        );
        assert_eq!(
            t.transition(Some(Activation::Accessory)),
            Some(Activation::Accessory)
        );
        assert_eq!(t.transition(Some(Activation::Accessory)), None);
        assert_eq!(t.transition(None), None);
        assert_eq!(
            t.transition(Some(Activation::Regular)),
            Some(Activation::Regular)
        );
    }

    #[test]
    fn qa_exemption_skips_arbitration_only_for_a_hidden_qa_launch_that_opted_in() {
        // single instance off stays off.
        assert_eq!(instance_mode(false, true, true), InstanceMode::Disabled);
        // Default: a hidden QA launch still arbitrates, as before.
        assert_eq!(instance_mode(true, false, true), InstanceMode::Arbitrate);
        assert_eq!(instance_mode(true, false, false), InstanceMode::Arbitrate);
        // Opted in: neither forwarded to nor claiming the running instance.
        assert_eq!(instance_mode(true, true, true), InstanceMode::QaExempt);
        assert_eq!(instance_mode(true, true, false), InstanceMode::Arbitrate);
    }

    #[test]
    fn qa_hidden_does_not_override_a_host_that_sets_visibility_explicitly() {
        // (explicit, module on, --background, RIGHTKIT_QA_HIDDEN)
        assert!(
            !show_on_ready_decision(None, true, false, true),
            "default still obeys the QA env"
        );
        assert!(show_on_ready_decision(None, true, false, false));
        assert!(
            show_on_ready_decision(Some(true), true, false, true),
            "explicit show wins over QA env"
        );
        assert!(!show_on_ready_decision(Some(false), true, false, false));
        // The login launch and the module switch still apply.
        assert!(!show_on_ready_decision(Some(true), true, true, false));
        assert!(!show_on_ready_decision(Some(true), false, false, false));
    }

    #[test]
    fn lifecycle_only_drops_the_named_modules_and_leaves_show_on_ready_to_the_host() {
        let set = ModuleSet::lifecycle_only();
        for dropped in [
            Module::JsHardening,
            Module::NavigationPolicy,
            Module::Presence,
            Module::Watchdog,
            Module::WindowState,
        ] {
            assert!(!set.contains(dropped), "{} must be off", dropped.name());
        }
        // The host owns its windows, so ShowOnReady is off unless it calls show_on_ready(true).
        // RevealOnReopen stays on; the host opts out of it.
        assert!(!set.contains(Module::ShowOnReady));
        assert!(set.contains(Module::RevealOnReopen));
        assert!(set.contains(Module::Broker));
        // Other sets are unchanged: the full set shows on ready, and state-only keeps reopen.
        assert!(ModuleSet::all().contains(Module::ShowOnReady));
        assert!(ModuleSet::all()
            .without(Module::Watchdog)
            .contains(Module::ShowOnReady));
        assert!(ModuleSet::state_only().contains(Module::RevealOnReopen));
        assert!(!ModuleSet::state_only().contains(Module::ShowOnReady));
        // The full set is untouched.
        assert_eq!(ModuleSet::all().names().len(), Module::ALL.len());
    }

    #[test]
    fn lifecycle_plugin_injects_no_hardening_script_and_the_full_plugin_keeps_its_script() {
        let lifecycle = Shell::builder("test-lifecycle").build().lifecycle_plugin();
        assert_eq!(lifecycle.name(), "rightkit-shell");
        // Platform scripts only: every profile gets those, the lifecycle one no hardening.
        let script = lifecycle
            .initialization_script_2()
            .map(|script| script.script)
            .unwrap_or_default();
        assert!(!script.contains("root.__rkShell"));
        if let Some(platform) = crate::platform_init_script() {
            assert!(script.contains(&platform));
        }

        let full = Shell::builder("test-lifecycle").build().plugin();
        assert!(full
            .initialization_script_2()
            .unwrap()
            .script
            .contains("root.__rkShell"));
    }

    #[test]
    #[should_panic(expected = "never_show_env")]
    fn an_empty_never_show_environment_name_is_a_startup_error() {
        let _ = Shell::builder("test-vis").never_show_env("");
    }
}

#[cfg(test)]
mod restored_tests {
    use super::*;
    use std::ffi::OsString;

    use crate::windows::{apply_reveal, RevealStyle, RevealTarget};

    const ALL_SOURCES: [RevealSource; 9] = [
        RevealSource::Reopen,
        RevealSource::Opened,
        RevealSource::SecondInstance,
        RevealSource::ShowOnReady,
        RevealSource::Tray,
        RevealSource::WindowCommand,
        RevealSource::OpenWindow,
        RevealSource::Restore,
        RevealSource::Api,
    ];

    const ALL_STYLES: [RevealStyle; 3] = [
        RevealStyle::Full,
        RevealStyle::ShowFocus,
        RevealStyle::ShowOnly,
    ];

    #[derive(Default)]
    struct Recorder {
        calls: Vec<&'static str>,
        order_back_fails: bool,
    }

    impl RevealTarget for Recorder {
        fn prepare(&mut self) {
            self.calls.push("prepare");
        }
        fn app_show(&mut self) {
            self.calls.push("app_show");
        }
        fn unminimize(&mut self) -> Result<(), String> {
            self.calls.push("unminimize");
            Ok(())
        }
        fn show(&mut self) -> Result<(), String> {
            self.calls.push("show");
            Ok(())
        }
        fn focus(&mut self) -> Result<(), String> {
            self.calls.push("focus");
            Ok(())
        }
        fn order_back(&mut self) -> Result<(), String> {
            self.calls.push("order_back");
            if self.order_back_fails {
                Err("no native ordering".into())
            } else {
                Ok(())
            }
        }
    }

    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    fn env_with(name: &'static str, value: &'static str) -> impl Fn(&str) -> Option<OsString> {
        move |n: &str| (n == name).then(|| OsString::from(value))
    }

    /// The style each production caller uses for a source.
    fn style_for(source: RevealSource) -> RevealStyle {
        match source {
            RevealSource::ShowOnReady => RevealStyle::ShowOnly,
            RevealSource::WindowCommand => RevealStyle::ShowFocus,
            _ => RevealStyle::Full,
        }
    }

    fn run(
        policy: &ShowPolicy,
        source: RevealSource,
        qa_background: bool,
    ) -> (RevealMode, Recorder) {
        let mode = policy.mode(source, qa_background, &no_env);
        let mut recorder = Recorder::default();
        let _ = apply_reveal(mode, style_for(source), &mut recorder);
        (mode, recorder)
    }

    #[test]
    fn never_show_makes_zero_window_calls_for_every_source_style_and_qa_mode() {
        let policy = ShowPolicy {
            never_show: true,
            ..ShowPolicy::default()
        };
        for source in ALL_SOURCES {
            for qa_background in [false, true] {
                assert_eq!(
                    policy.mode(source, qa_background, &no_env),
                    RevealMode::Forbidden
                );
                for style in ALL_STYLES {
                    let mut recorder = Recorder::default();
                    let shown = apply_reveal(RevealMode::Forbidden, style, &mut recorder);
                    assert_eq!(shown, Ok(false));
                    assert!(recorder.calls.is_empty(), "{source:?} {style:?}");
                }
                let (_, recorder) = run(&policy, source, qa_background);
                assert!(recorder.calls.is_empty(), "{source:?}");
            }
        }
    }

    #[test]
    fn the_registered_environment_variable_means_never_show() {
        let policy = ShowPolicy {
            never_show_env: vec!["RIGHTKIT_QA_NATIVE_REAL".into()],
            ..ShowPolicy::default()
        };
        let set = env_with("RIGHTKIT_QA_NATIVE_REAL", "1");
        for source in ALL_SOURCES {
            assert_eq!(policy.mode(source, false, &set), RevealMode::Forbidden);
            assert_eq!(policy.mode(source, true, &set), RevealMode::Forbidden);
        }
        // Unset, or set to a false-ish value, or a different variable: not never-show.
        assert_eq!(
            policy.mode(RevealSource::Tray, false, &no_env),
            RevealMode::Foreground
        );
        for off in ["", "0", "false", "OFF", " no ", "native", " 1"] {
            let env = env_with("RIGHTKIT_QA_NATIVE_REAL", off);
            assert_eq!(
                policy.mode(RevealSource::Tray, false, &env),
                RevealMode::Foreground,
                "{off:?}"
            );
        }
        let other = env_with("SOMETHING_ELSE", "1");
        assert_eq!(
            policy.mode(RevealSource::Tray, false, &other),
            RevealMode::Foreground
        );
        // Several names: any one is enough.
        let two = ShowPolicy {
            never_show_env: vec!["A_ONE".into(), "A_TWO".into()],
            ..ShowPolicy::default()
        };
        assert!(two.is_never_show(&env_with("A_TWO", "yes")));
        assert!(!two.is_never_show(&no_env));
    }

    #[test]
    fn env_values_that_mean_never_show() {
        use std::ffi::OsStr;
        assert!(!env_means_never_show(None));
        // Exact match against the documented truthy values only; everything else is off.
        for no in [
            "", "  ", "0", "false", "False", "no", "off", "native", "2", " 1", "1 ", " no ", "y",
            "t", "enabled", "truee",
        ] {
            assert!(!env_means_never_show(Some(OsStr::new(no))), "{no:?}");
        }
        for yes in ["1", "true", "TRUE", "True", "yes", "Yes", "on", "ON"] {
            assert!(env_means_never_show(Some(OsStr::new(yes))), "{yes:?}");
        }
    }

    #[test]
    fn a_registered_name_with_an_explicit_expected_value_matches_only_that_value() {
        use crate::lifecycle::env_equals;
        use std::ffi::OsStr;
        assert!(env_equals(Some(OsStr::new("native")), "native"));
        assert!(!env_equals(Some(OsStr::new("Native")), "native"));
        assert!(!env_equals(Some(OsStr::new("native ")), "native"));
        assert!(!env_equals(Some(OsStr::new("1")), "native"));
        assert!(!env_equals(None, "native"));
        let policy = ShowPolicy {
            never_show_env_values: vec![("QA_MODE".into(), "native".into())],
            ..ShowPolicy::default()
        };
        assert!(policy.is_never_show(&env_with("QA_MODE", "native")));
        // A truthy token is not the expected value, so it is off for this name.
        assert!(!policy.is_never_show(&env_with("QA_MODE", "1")));
        assert!(!policy.is_never_show(&env_with("QA_MODE", "")));
        assert!(!policy.is_never_show(&no_env));
        assert!(!policy.is_never_show(&env_with("OTHER", "native")));
    }
}
