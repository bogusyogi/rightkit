//! Single-instance claim and forwarded-launch handling for an app's `run()`. Moved from host
//! `app_run.rs` (`single_instance_identifier`, `claim_single_instance`, `handle_forwarded_launch`
//! and the four statics that deferred a forwarded launch until startup finished).
//!
//! The claim is made before the Tauri builder exists, so a launch forwarded early is parked until
//! setup binds the app handle. On macOS a forwarded launch is also held until the native startup
//! continuation is ready. Host inputs: the identifier, the reveal call, the event sink and the
//! fixed stderr line for a refused claim.

use crate::SingleInstanceGuard;
use crate::{ClaimFailure, ClaimOptions, ClaimOutcome, InstanceMessage, SingleInstance};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Take the primary claim for a process that runs beside the app (a QA or developer session) and
/// must not forward to it. A live copy is the error `running_message`; launches that arrive while
/// the guard is held are ignored.
pub fn hold(identifier: &str, running_message: &str) -> Result<SingleInstanceGuard, String> {
    hold_with_options(
        identifier,
        ClaimOptions::with_legacy(identifier).holding_legacy(),
        running_message,
    )
}

/// [`hold`] with the caller's [`ClaimOptions`], for an app whose older builds claimed under a
/// different identifier (`ClaimOptions::with_legacy("com.example.older")`).
pub fn hold_with_options(
    identifier: &str,
    options: ClaimOptions,
    running_message: &str,
) -> Result<SingleInstanceGuard, String> {
    match SingleInstance::claim_with_options(
        identifier,
        options,
        InstanceMessage::from_process(),
        |_message| {},
    ) {
        ClaimOutcome::Primary(guard) => Ok(guard),
        ClaimOutcome::Forwarded => Err(running_message.to_string()),
        ClaimOutcome::Failed(failure) => Err(failure.to_string()),
    }
}

/// Host event sink: `(event, detail)`.
pub type EventSink = fn(&str, &str);

/// The single-instance identity of a build whose QA runs must not forward to (and exit for) the
/// user's running app: `base` when `suite_root` is `None` or empty, else `<base>.qa-<hash of
/// suite_root>`. The host decides whether a QA build exists and where the suite root comes from.
pub fn scoped_identifier(base: &str, suite_root: Option<&str>) -> String {
    use std::hash::{Hash, Hasher};
    match suite_root {
        Some(root) if !root.is_empty() => {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            root.hash(&mut hasher);
            format!("{base}.qa-{:016x}", hasher.finish())
        }
        _ => base.to_string(),
    }
}

/// Claim the single-instance primary. A launch that reaches a live primary (this build or an older
/// one on `tauri-plugin-single-instance`) is forwarded and this process exits 0. A live copy that
/// did not accept this launch exits 1 after printing `refused_line` to stderr (a fixed line: the
/// detail can name a per-user service folder, it is in the sink's line). When arbitration could not
/// run, `None` is returned so the user is not locked out of launching. Returns the guard that must
/// live for the whole run.
pub fn claim_or_exit(
    identifier: &str,
    on_forwarded: impl Fn() + Send + Sync + 'static,
    sink: EventSink,
    refused_line: &str,
) -> Option<SingleInstanceGuard> {
    claim_or_exit_with(identifier, move |_| on_forwarded(), sink, refused_line)
}

/// [`claim_or_exit`] whose callback also receives the second launch's arguments and folder.
///
/// The arguments come from another process: check them as untrusted input and never treat them as
/// permission. The callback runs on a service thread, possibly before this function returns, and
/// the second launch waits for it, so only queue the message and return.
///
/// Several launches can arrive before setup has the app handle. Append each to a bounded queue the
/// app owns (for example `Mutex<Vec<InstanceMessage>>`) and drain it in order from setup.
/// [`ForwardedLaunch`] keeps only the latest payload. URLs can go straight to
/// [`open_url::deliver_second_instance`](crate::open_url::deliver_second_instance), which needs no
/// app handle.
///
/// One limit: while an older plugin-based copy is running, two new copies started at once can lose
/// one launch's arguments. That launch exits 0 after reaching the other new copy, which then exits
/// too and forwards only its own arguments to the old copy.
pub fn claim_or_exit_with(
    identifier: &str,
    on_forwarded: impl Fn(InstanceMessage) + Send + Sync + 'static,
    sink: EventSink,
    refused_line: &str,
) -> Option<SingleInstanceGuard> {
    let outcome = SingleInstance::claim_with_options(
        identifier,
        ClaimOptions::with_legacy(identifier).holding_legacy(),
        InstanceMessage::from_process(),
        on_forwarded,
    );
    match outcome {
        ClaimOutcome::Primary(guard) => Some(guard),
        ClaimOutcome::Forwarded => {
            sink("single_instance_forwarded", "exiting");
            std::process::exit(0);
        }
        ClaimOutcome::Failed(failure @ (ClaimFailure::Forward(_) | ClaimFailure::Legacy(_))) => {
            // A live copy exists but did not accept this launch: never become a second primary.
            sink("single_instance_failed", &failure.to_string());
            eprintln!("{refused_line}");
            std::process::exit(1);
        }
        ClaimOutcome::Failed(failure) => {
            // Arbitration could not run; do not lock the user out of launching.
            sink("single_instance_unarbitrated", &failure.to_string());
            None
        }
    }
}

/// The launch argument that follows `flag`.
fn argument_after(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1).cloned())
}

fn launch_args() -> Vec<String> {
    std::env::args().collect()
}

/// A `flag value` launch argument that is handed out once.
pub struct OnceArgument {
    flag: &'static str,
    taken: AtomicBool,
}

impl OnceArgument {
    pub const fn new(flag: &'static str) -> Self {
        Self {
            flag,
            taken: AtomicBool::new(false),
        }
    }

    pub fn take(&self) -> Option<String> {
        if self.taken.swap(true, Ordering::SeqCst) {
            return None;
        }
        argument_after(&launch_args(), self.flag)
    }
}

/// The page of the app a launch asks for, and how a later launch passes it to the running copy.
pub struct LaunchRoute {
    /// `flag page` on the command line.
    pub flag: &'static str,
    /// A launch with this argument asks for no page.
    pub background_flag: &'static str,
    pub pages: &'static [&'static str],
    /// The page of a launch that names none, or one that is not in `pages`.
    pub default: &'static str,
    /// The action and argument name of the forwarded message.
    pub action: &'static str,
    pub argument: &'static str,
}

impl LaunchRoute {
    fn known(&self, page: Option<&str>) -> String {
        page.filter(|page| self.pages.contains(page))
            .unwrap_or(self.default)
            .to_string()
    }

    pub fn background(&self) -> bool {
        launch_args().iter().any(|a| a == self.background_flag)
    }

    /// The page as this process's arguments name it, not checked.
    pub fn named(&self) -> Option<String> {
        argument_after(&launch_args(), self.flag)
    }

    pub fn requested(&self) -> String {
        self.known(self.named().as_deref())
    }

    /// The page this launch asks a running copy to show: none for a background launch.
    pub fn asked(&self) -> Option<String> {
        self.asked_by(&launch_args())
    }

    fn asked_by(&self, args: &[String]) -> Option<String> {
        (!args.iter().any(|a| a == self.background_flag))
            .then(|| self.known(argument_after(args, self.flag).as_deref()))
    }

    fn of_message(&self, message: &InstanceMessage) -> Option<String> {
        (message.action.as_deref() == Some(self.action)).then(|| {
            self.known(
                message
                    .args
                    .get(self.argument)
                    .and_then(serde_json::Value::as_str),
            )
        })
    }

    /// Claims `identifier`, or forwards this launch and its page to the copy that holds it. While
    /// the claim is held `on_page` hears the page each later launch asks for.
    pub fn claim(
        &'static self,
        identifier: &str,
        on_page: impl Fn(String) + Send + Sync + 'static,
    ) -> ClaimOutcome {
        let mut message = InstanceMessage::from_process();
        if let Some(page) = self.asked() {
            message = message
                .with_action(self.action)
                .with_arg(self.argument, page);
        }
        SingleInstance::claim_with(identifier, message, move |message| {
            if let Some(page) = self.of_message(&message) {
                on_page(page);
            }
        })
    }
}

/// Where a forwarded launch waits until the app can show itself. One `static` per app.
pub struct ForwardedLaunch<T = ()> {
    state: Mutex<ForwardState<T>>,
}

struct ForwardState<T> {
    app: Option<tauri::AppHandle>,
    pending: Option<T>,
    startup_ready: bool,
    dispatching: bool,
}

impl<T> ForwardState<T> {
    fn take_ready(&mut self) -> Option<(tauri::AppHandle, T)> {
        if self.pending.is_none() || (cfg!(target_os = "macos") && !self.startup_ready) {
            return None;
        }
        let app = self.app.clone()?;
        self.pending.take().map(|payload| (app, payload))
    }
}

impl Default for ForwardedLaunch {
    fn default() -> Self {
        Self::new()
    }
}

impl ForwardedLaunch {
    pub const fn new() -> Self {
        Self::with_startup_ready(false)
    }

    /// A second launch was forwarded to this primary: show the app via `show` (on macOS on the
    /// main thread, and only once the startup continuation is ready; until then it is parked).
    pub fn forwarded(&self, show: fn(&tauri::AppHandle), sink: EventSink) {
        let (app, deferred) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.pending = Some(());
            let deferred = cfg!(target_os = "macos") && state.app.is_some() && !state.startup_ready;
            (state.take_ready(), deferred)
        };
        if deferred {
            sink("single_instance_deferred", "startup_pending");
        }
        let Some((app, ())) = app else {
            return;
        };
        #[cfg(target_os = "macos")]
        {
            let show_app = app.clone();
            if let Err(error) = app.run_on_main_thread(move || show(&show_app)) {
                // A failed enqueue did not deliver this launch. Retain it for the next
                // forwarded launch, bind or startup-ready notification to retry.
                self.state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .pending = Some(());
                sink("single_instance_schedule_failed", &error.to_string());
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = sink;
            show(&app);
        }
    }

    /// Setup has the app handle: remember it and replay a launch that arrived before. On macOS the
    /// replay waits for [`Self::mark_startup_ready`]. Call from Tauri setup (macOS main thread).
    pub fn bind_app(&self, app: &tauri::AppHandle, show: fn(&tauri::AppHandle)) {
        let ready = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.app.get_or_insert_with(|| app.clone());
            state.take_ready()
        };
        if let Some((app, ())) = ready {
            show(&app);
        }
    }

    /// macOS: true once the native startup continuation has run (page loads of the hub wait for it).
    pub fn startup_ready(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .startup_ready
    }

    /// Whether a page load may present the main window: only macOS waits for
    /// [`Self::mark_startup_ready`].
    pub fn page_load_ready(&self) -> bool {
        !cfg!(target_os = "macos") || self.startup_ready()
    }

    /// macOS: the native startup continuation is ready. Shows the app now when a launch was parked.
    /// Call from the native continuation on the macOS main thread.
    pub fn mark_startup_ready(&self, app: &tauri::AppHandle, show: fn(&tauri::AppHandle)) {
        let ready = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.startup_ready = true;
            state.app.get_or_insert_with(|| app.clone());
            state.take_ready()
        };
        if let Some((app, ())) = ready {
            show(&app);
        }
    }
}

impl<T> ForwardedLaunch<T> {
    /// Store just the latest payload until setup binds the app handle. The delivery function
    /// owns dispatch to the native UI thread. Use the same function for every push and bind.
    pub const fn new_payload() -> Self {
        Self::with_startup_ready(true)
    }

    const fn with_startup_ready(startup_ready: bool) -> Self {
        Self {
            state: Mutex::new(ForwardState {
                app: None,
                pending: None,
                startup_ready,
                dispatching: false,
            }),
        }
    }

    pub fn forward_payload(&self, payload: T, deliver: fn(&tauri::AppHandle, T)) {
        let displaced = self.lock().pending.replace(payload);
        drop(displaced);
        self.dispatch_payload(deliver);
    }

    pub fn bind_payload_app(&self, app: &tauri::AppHandle, deliver: fn(&tauri::AppHandle, T)) {
        self.lock().app.get_or_insert_with(|| app.clone());
        self.dispatch_payload(deliver);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ForwardState<T>> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn dispatch_payload(&self, deliver: fn(&tauri::AppHandle, T)) {
        {
            let mut state = self.lock();
            if state.dispatching {
                return;
            }
            state.dispatching = true;
        }
        // Reset the drain claim even if a host callback unwinds.
        struct Drain<'a, T>(Option<&'a ForwardedLaunch<T>>);
        impl<T> Drop for Drain<'_, T> {
            fn drop(&mut self) {
                if let Some(queue) = self.0 {
                    queue.lock().dispatching = false;
                }
            }
        }
        let mut drain = Drain(Some(self));
        loop {
            let delivered = {
                let mut state = self.lock();
                let Some(deliverable) = state.take_ready() else {
                    state.dispatching = false;
                    drain.0 = None;
                    return;
                };
                deliverable
            };
            // Deliver outside the lock. A forwarded callback can enqueue another payload without
            // overtaking this one or starting a competing drain at the setup boundary.
            deliver(&delivered.0, delivered.1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTE: LaunchRoute = LaunchRoute {
        flag: "--page",
        background_flag: "--background",
        pages: &["home", "files"],
        default: "home",
        action: "show-page",
        argument: "page",
    };

    #[test]
    fn an_argument_is_the_word_after_its_flag() {
        let args = ["app", "--page", "files"].map(str::to_owned);
        assert_eq!(argument_after(&args, "--page").as_deref(), Some("files"));
        assert_eq!(argument_after(&args[..2], "--page"), None);
        assert_eq!(argument_after(&args, "--other"), None);
    }

    #[test]
    fn a_background_launch_asks_the_running_copy_for_no_page() {
        let args = ["app", "--page", "files", "--background"].map(str::to_owned);
        assert_eq!(ROUTE.asked_by(&args), None);
        assert_eq!(ROUTE.asked_by(&args[..3]).as_deref(), Some("files"));
        assert_eq!(ROUTE.asked_by(&args[..1]).as_deref(), Some("home"));
    }

    #[test]
    fn a_forwarded_launch_opens_a_known_page_or_the_default() {
        let message = InstanceMessage::from_process();
        assert_eq!(ROUTE.of_message(&message), None);
        let message = message.with_action("show-page");
        assert_eq!(ROUTE.of_message(&message).as_deref(), Some("home"));
        let named = message.clone().with_arg("page", "files");
        assert_eq!(ROUTE.of_message(&named).as_deref(), Some("files"));
        let unknown = message.with_arg("page", "../x");
        assert_eq!(ROUTE.of_message(&unknown).as_deref(), Some("home"));
    }
}
