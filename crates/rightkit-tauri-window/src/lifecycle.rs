//! Shared reveal policy. A shell can lend its existing policy to the window
//! service without copying the flags or exposing its application state.

use std::ffi::{OsStr, OsString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use tauri::{AppHandle, Manager, Runtime};

type Lookup<R> = fn(&AppHandle<R>) -> Option<&ShowPolicy>;
struct PolicySource<R: Runtime>(Lookup<R>);

/// Install the lookup before publishing the host state. Helpers used without a
/// host keep the default policy.
pub fn bind_policy<R: Runtime>(app: &AppHandle<R>, lookup: Lookup<R>) {
    app.manage(PolicySource(lookup));
}

fn policy<R: Runtime>(app: &AppHandle<R>) -> Option<&ShowPolicy> {
    let source = app.try_state::<PolicySource<R>>()?;
    (source.0)(app)
}

static OWNER_REVEAL: OnceLock<fn() -> (bool, bool)> = OnceLock::new();
static TESTER_DRIVES: AtomicBool = AtomicBool::new(false);

pub fn set_owner_reveal(f: fn() -> (bool, bool)) {
    let _ = OWNER_REVEAL.set(f);
}

/// The shell was told a tester drives this process (`ShellBuilder::owner_session`).
pub fn note_tester() {
    TESTER_DRIVES.store(true, Ordering::SeqCst);
}

/// The host's [`set_owner_reveal`] answer. Without one, a session a tester drives or one an
/// extension presents as hidden holds back both reveals; the person's own holds back neither.
fn owner_reveal() -> (bool, bool) {
    OWNER_REVEAL.get().map_or_else(
        || {
            let closed = TESTER_DRIVES.load(Ordering::SeqCst) || crate::presentation::hidden();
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
    match policy(app) {
        Some(policy) => policy.mode_now(source),
        None => ShowPolicy::default().mode_now(source),
    }
}

/// True when the host forbade showing windows (builder flag or registered environment variable).
pub fn never_show<R: Runtime>(app: &AppHandle<R>) -> bool {
    policy(app).is_some_and(ShowPolicy::never_show_now)
}

/// A hidden session's windows stay off the desktop on Windows, where the page runs without being
/// shown. On macOS they are ordered behind the others: a page that is never shown draws no frames.
fn session_forbids_showing() -> bool {
    cfg!(windows) && crate::presentation::hidden()
}

/// Whether a window may be maximized, restored, minimized or put in fullscreen now. One that is
/// kept hidden may not: Windows shows a hidden window when its state changes.
pub fn may_change_state<R: Runtime>(app: &AppHandle<R>, visible: bool) -> bool {
    visible || !(never_show(app) || session_forbids_showing())
}

/// A Dock reopen with no visible window is the only reopen that asks to reveal.
pub fn reopen_wants_reveal(has_visible_windows: bool) -> bool {
    !has_visible_windows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restoration_reads_the_policy_of_the_registered_host() {
        let app = tauri::test::mock_app();
        let app = app.handle();
        bind_policy(app, |app| {
            app.try_state::<ShowPolicy>().map(|state| state.inner())
        });
        assert!(!never_show(app));
        app.manage(ShowPolicy {
            never_show: true,
            ..ShowPolicy::default()
        });
        assert_eq!(
            reveal_mode(app, RevealSource::Restore),
            RevealMode::Forbidden
        );
        assert!(!may_change_state(app, false));
        assert!(may_change_state(app, true));
    }
}
