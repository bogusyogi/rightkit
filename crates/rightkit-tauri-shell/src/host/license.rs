//! The native licence commands and event (feature `license`): the shell owns them, apps do not.
//!
//! Five commands over `rightkit_license::LicenseClient` (`status`, `activate`, `refresh`,
//! `deactivate`, `request_trial`) and one event, [`EVENT_LICENSE_CHANGED`], are what
//! `@rightkit/license` 0.3.0 calls and listens to. An app builds its `LicenseClient` (public key,
//! host, device identity), registers it with
//! [`HostServicesBuilder::license_client`](super::HostServicesBuilder::license_client) and lists
//! nothing else: `handler!` carries the commands.
//!
//! # Secrets stay native
//!
//! The licence key and the trial e-mail enter once, as arguments of `activate` and
//! `request_trial`, and are validated here (length and control characters, the limits the renderer
//! client applies) before the client sees them. Every credential the server issues is held by the
//! client in the OS credential store. The commands answer only the client's fixed-schema views
//! (`LicenseView`, `RefreshView`, `TrialView`, none of which carries a token, a key or a device id)
//! and reject with its closed `CommandError` (`{ code, reason?, message }`, message a code, never
//! text). Nothing in this module reads, returns, logs or emits a token.
//!
//! # Who is calling
//!
//! The first call of every command is [`license_for`] over the facts of the invoking `Webview`
//! (label and current URL from Tauri's native context, never an argument). A caller the
//! [`HostCallerPolicy`] does not trust for the action is refused with
//! `forbidden` before the client is touched: no lock is taken, no network is used, no record is
//! read. The service's trust (labels, origins, actions) is the app's; a registered content
//! webview is refused whatever its label.
//!
//! # The event
//!
//! [`EVENT_LICENSE_CHANGED`] (`{ "view": LicenseView }`) is emitted after the client signals a
//! licence change (`LicenseClient::invalidation`): an activation, refresh, deactivation, lease
//! renewal or import, whichever native code ran it, and also an attempt that may have changed the
//! stored record. The payload is a fresh `status()` read taken after the client released its
//! lock. It goes to each open webview the policy trusts for `status` and to no other (a content
//! webview never hears of the licence). A delivery failure never fails an operation.
//!
//! The listener runs on the thread that finished the licence operation (the app's, or an engine
//! verifier's), and `status()` itself can signal again on that same thread (the client flushes a
//! pending change when it reads), so the listener must never block on anything it may already
//! hold. [`ChangeCoalescer`] is how: a signal marks "a read is owed" and at most one thread at a
//! time (the one that wins a `try_lock`) performs read-then-emit rounds until nothing is owed.
//! A signal that finds the turn taken (another thread, or this one re-entered) returns at once and
//! the holder's next round covers it. No lock is held while waiting, and none across a signal, so
//! the main-thread round trip each webview costs (`webview.url()`) cannot deadlock with an
//! operation the app runs on the main thread. Events leave in the order their reads were taken, so
//! the last event a window receives is the newest state; signals that arrive together may share
//! one event.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError, Weak};

use rightkit_license::{
    CommandError, DrainReport, LicenseClient, LicenseError, LicenseInvalidation, LicenseView,
    LinkRequestOutcome, PendingReleaseQueue, RefreshView, RejectReason, SecretString, TrialView,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Webview, Wry};

use super::policy::{HostCallerPolicy, ServiceId};
use super::HostServices;
use crate::caller_gate::{self, CallerError, CallerFacts, Denial};

/// The event the licence view changes are announced on.
pub const EVENT_LICENSE_CHANGED: &str = "rightkit://license-changed";

/// The longest licence key (characters) the commands accept, as the renderer client does.
pub const MAX_KEY_CHARS: usize = 4096;

/// The longest trial e-mail address (characters) the commands accept.
pub const MAX_EMAIL_CHARS: usize = 320;

/// The longest device label (characters) a link redemption accepts.
pub const MAX_LABEL_CHARS: usize = 256;

/// What the licence commands need from the client. [`LicenseClient`] is the one real
/// implementation; the seam lets a test count the calls a refused caller must not cause.
pub trait LicenseOps: Send + Sync {
    fn status(&self) -> LicenseView;
    fn activate(&self, key: SecretString) -> Result<LicenseView, LicenseError>;
    fn refresh(&self) -> Result<RefreshView, LicenseError>;
    fn deactivate(&self) -> Result<LicenseView, LicenseError>;
    fn request_trial(&self, email: &str) -> Result<TrialView, LicenseError>;
    /// The change counter the event follows; `None` means no event is ever emitted.
    fn invalidation(&self) -> Option<LicenseInvalidation>;
    /// Issue a Windows link code on this device (#1130). Default: unsupported, so an app with its own
    /// `LicenseOps` keeps its policy until it opts in.
    fn link_request(&self) -> Result<LinkRequestOutcome, LicenseError> {
        Err(LicenseError::Unsupported)
    }
    /// Send every row of the app's pending-release queue to the server and delete the settled ones
    /// (#1036). Default: unsupported.
    fn drain_pending_releases(
        &self,
        _queue: &dyn PendingReleaseQueue,
    ) -> Result<DrainReport, LicenseError> {
        Err(LicenseError::Unsupported)
    }
    /// Remove the licence with the release persisted to `queue` first (#1036). Default: the plain
    /// `deactivate`, so an app with its own `LicenseOps` keeps its policy until it opts in.
    fn deactivate_with_queue(
        &self,
        _queue: &dyn PendingReleaseQueue,
    ) -> Result<LicenseView, LicenseError> {
        self.deactivate()
    }
    /// Redeem a link code issued by an Apple device on this one (#1130). Default: unsupported.
    fn link_redeem(
        &self,
        _code: &str,
        _device_label: Option<&str>,
    ) -> Result<LicenseView, LicenseError> {
        Err(LicenseError::Unsupported)
    }
}

impl LicenseOps for LicenseClient {
    fn status(&self) -> LicenseView {
        LicenseClient::status(self)
    }
    fn activate(&self, key: SecretString) -> Result<LicenseView, LicenseError> {
        LicenseClient::activate_as_configured(self, key)
    }
    fn refresh(&self) -> Result<RefreshView, LicenseError> {
        LicenseClient::refresh(self)
    }
    fn deactivate(&self) -> Result<LicenseView, LicenseError> {
        LicenseClient::deactivate(self)
    }
    fn request_trial(&self, email: &str) -> Result<TrialView, LicenseError> {
        LicenseClient::request_trial_as_configured(self, email)
    }
    fn link_request(&self) -> Result<LinkRequestOutcome, LicenseError> {
        LicenseClient::link_request(self)
    }
    fn link_redeem(
        &self,
        code: &str,
        device_label: Option<&str>,
    ) -> Result<LicenseView, LicenseError> {
        LicenseClient::link_redeem(self, code, device_label)
    }
    fn drain_pending_releases(
        &self,
        queue: &dyn PendingReleaseQueue,
    ) -> Result<DrainReport, LicenseError> {
        LicenseClient::drain_pending_releases(self, queue)
    }
    fn deactivate_with_queue(
        &self,
        queue: &dyn PendingReleaseQueue,
    ) -> Result<LicenseView, LicenseError> {
        LicenseClient::deactivate_with_queue(self, queue)
    }
    fn invalidation(&self) -> Option<LicenseInvalidation> {
        Some(LicenseClient::invalidation(self))
    }
}

/// The registered licence service: the client behind the five commands and the event.
pub struct LicenseHostService {
    ops: Arc<dyn LicenseOps>,
    /// The app's durable pending-release queue (#1036); `None` answers `unsupported`.
    queue: Option<Arc<dyn PendingReleaseQueue + Send + Sync>>,
    /// Runs before every `status()` read; see [`LicenseHostService::with_before_status`].
    before_status: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// The counts of one pending-release drain, in the renderer's shape (`PendingReleaseDrain` in
/// `@rightkit/license`). Counts only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingReleaseDrainView {
    pub attempted: u32,
    pub settled: u32,
    pub kept: u32,
    pub acknowledge_failed: u32,
}

impl From<DrainReport> for PendingReleaseDrainView {
    fn from(report: DrainReport) -> Self {
        Self {
            attempted: report.attempted,
            settled: report.settled,
            kept: report.kept,
            acknowledge_failed: report.acknowledge_failed,
        }
    }
}

impl LicenseHostService {
    pub fn new(client: LicenseClient) -> Self {
        Self {
            ops: Arc::new(client),
            queue: None,
            before_status: None,
        }
    }

    /// Lend the app's durable pending-release queue (#1036). Without it
    /// `rightkit_license_retry_pending_releases` answers `unsupported`.
    pub fn with_release_queue(mut self, queue: Arc<dyn PendingReleaseQueue + Send + Sync>) -> Self {
        self.queue = Some(queue);
        self
    }

    /// A service over any [`LicenseOps`] (a test double).
    pub fn with_ops(ops: Arc<dyn LicenseOps>) -> Self {
        Self {
            ops,
            queue: None,
            before_status: None,
        }
    }

    /// Run `hook` before every status read: the `rightkit_license_status` command and the fresh
    /// read behind every change event ([`LicenseHostService::on_change`]). For work the view
    /// should already reflect, such as retrying the in-place import of an older stored record
    /// that failed at launch, so the view and the native gates come from the same record. Nothing
    /// else changes: the hook has no result and cannot refuse the read. It runs on the thread that
    /// reads (a command's blocking thread, or the thread that finished a licence operation), so
    /// it must be cheap when there is nothing to do and must not block on a lock a licence
    /// operation may hold. Set it before [`LicenseHostService::on_change`], which captures it.
    /// Default: none.
    pub fn with_before_status(mut self, hook: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.before_status = Some(hook);
        self
    }

    /// The licence as it stands. No network.
    pub fn status(&self) -> LicenseView {
        if let Some(hook) = &self.before_status {
            hook();
        }
        self.ops.status()
    }

    /// Activate `key`. A key that is empty, too long or holds a control character is refused as
    /// `keyNotAccepted` without a client call.
    pub fn activate(&self, key: String) -> Result<LicenseView, LicenseError> {
        if !plausible(&key, MAX_KEY_CHARS) {
            return Err(LicenseError::Rejected {
                reason: RejectReason::KeyNotAccepted,
            });
        }
        self.ops.activate(SecretString::new(key))
    }

    pub fn refresh(&self) -> Result<RefreshView, LicenseError> {
        self.ops.refresh()
    }

    /// Retry every release in the app's queue (#1036). `unsupported` when the app lent no queue.
    pub fn retry_pending_releases(&self) -> Result<PendingReleaseDrainView, LicenseError> {
        let queue = self.queue.as_deref().ok_or(LicenseError::Unsupported)?;
        self.ops.drain_pending_releases(queue).map(Into::into)
    }

    /// Remove the licence. With a lent queue the release is queued before the local tombstone, so
    /// an offline removal cannot leak the seat; without one, as the client's plain `deactivate`.
    pub fn deactivate(&self) -> Result<LicenseView, LicenseError> {
        match self.queue.as_deref() {
            Some(queue) => self.ops.deactivate_with_queue(queue),
            None => self.ops.deactivate(),
        }
    }

    /// Issue a link code on this device. No input to check.
    pub fn link_request(&self) -> Result<LinkRequestOutcome, LicenseError> {
        self.ops.link_request()
    }

    /// Redeem `code` on this device. A code that is empty, too long or holds a control character, or
    /// a device label that is too long or holds one, is refused as `keyNotAccepted` without a call.
    pub fn link_redeem(
        &self,
        code: &str,
        device_label: Option<&str>,
    ) -> Result<LicenseView, LicenseError> {
        let label_refused = device_label.is_some_and(|label| {
            label.chars().count() > MAX_LABEL_CHARS || label.chars().any(char::is_control)
        });
        if !plausible(code, MAX_KEY_CHARS) || label_refused {
            return Err(LicenseError::Rejected {
                reason: RejectReason::KeyNotAccepted,
            });
        }
        self.ops.link_redeem(code, device_label)
    }

    /// Ask for a trial key by e-mail. An address that is empty, too long or holds a control
    /// character is answered `accepted: false` without a client call.
    pub fn request_trial(&self, email: &str) -> Result<TrialView, LicenseError> {
        if !plausible(email, MAX_EMAIL_CHARS) {
            return Ok(TrialView {
                accepted: false,
                message: rightkit_license::MessageCode::TrialRefused,
            });
        }
        self.ops.request_trial(email)
    }

    /// Announce every licence change on [`EVENT_LICENSE_CHANGED`] (see the module documentation).
    pub(crate) fn attach_emitter(&self, app: AppHandle<Wry>) {
        self.on_change(move |view| emit_changed(&app, view));
    }

    /// Call `emit` with a fresh `status()` read after every change the client signals, ordered
    /// and coalesced by [`ChangeCoalescer`]: `emit` never runs twice at once, never runs for a
    /// read older than one already emitted, and a re-entrant or concurrent signal neither blocks
    /// nor is lost. `attach_emitter` (crate-private) is this with the Tauri emit; a test
    /// passes its own.
    pub fn on_change(&self, emit: impl Fn(&LicenseView) + Send + Sync + 'static) {
        let Some(invalidation) = self.ops.invalidation() else {
            return;
        };
        // Weak, so the listener the client keeps does not keep the client alive.
        let ops: Weak<dyn LicenseOps> = Arc::downgrade(&self.ops);
        let before_status = self.before_status.clone();
        let pump = ChangeCoalescer::default();
        invalidation.subscribe(move |_generation| {
            pump.signal(|| {
                if let Some(ops) = ops.upgrade() {
                    if let Some(hook) = &before_status {
                        hook();
                    }
                    emit(&ops.status());
                }
            });
        });
    }
}

/// Serialises "read the licence, then emit it" without ever blocking a signal.
///
/// A plain mutex around the read and the emit deadlocks: `status()` can signal again on the same
/// thread (the client flushes a pending change at the end of every read), and the emit makes a
/// main-thread round trip per webview. This holds the turn only through `try_lock`, and records
/// that a read is owed in `pending` BEFORE trying, so a signal is never lost: whoever holds the
/// turn keeps running rounds while `pending` is set, and re-checks it once after letting go.
#[derive(Default)]
pub struct ChangeCoalescer {
    turn: Mutex<()>,
    pending: AtomicBool,
}

impl ChangeCoalescer {
    /// Record that a read is owed and, when no other round is running (on this thread or another),
    /// run `round` (one read plus its emit) until nothing is owed. Returns at once when another
    /// round holds the turn: that round will perform the owed read after it finishes its own.
    pub fn signal(&self, mut round: impl FnMut()) {
        self.pending.store(true, Ordering::SeqCst);
        loop {
            let turn = match self.turn.try_lock() {
                Ok(turn) => turn,
                Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                // Another round (or this thread, re-entered from inside `round`) holds the turn.
                Err(TryLockError::WouldBlock) => return,
            };
            while self.pending.swap(false, Ordering::SeqCst) {
                round();
            }
            drop(turn);
            // A signal between the last swap and the unlock saw the turn taken and returned.
            if !self.pending.load(Ordering::SeqCst) {
                return;
            }
        }
    }
}

/// Non-empty, within `max` characters, no control character: the shape the renderer client also
/// requires. The client applies its own trimming and plausibility checks on top.
fn plausible(text: &str, max: usize) -> bool {
    !text.is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control)
}

/// `{ "view": LicenseView }`, the event payload.
#[derive(Clone, Serialize)]
struct LicenseChanged {
    view: LicenseView,
}

/// True when a webview with `facts` may hear [`EVENT_LICENSE_CHANGED`]: the policy would let it
/// call `status`.
pub fn hears_license_changes(policy: &HostCallerPolicy, facts: &CallerFacts<'_>) -> bool {
    policy.decide(ServiceId::LICENSE, "status", facts).is_ok()
}

fn emit_changed(app: &AppHandle<Wry>, view: &LicenseView) {
    let Some(host) = app.try_state::<HostServices>() else {
        return;
    };
    for (label, webview) in app.webviews() {
        let Ok(owned) = caller_gate::gather(&webview) else {
            continue;
        };
        if hears_license_changes(host.policy(), &owned.facts()) {
            let _ = app.emit_to(
                label,
                EVENT_LICENSE_CHANGED,
                LicenseChanged { view: view.clone() },
            );
        }
    }
}

/// The licence service `facts` may use for `action` (`status`, `activate`, `refresh`,
/// `deactivate`, `request_trial`); the first call of every licence command. A refused caller is
/// `forbidden`; an app with no licence service registered, or one registered as another type, is
/// `unsupported`.
pub fn license_for(
    host: &HostServices,
    action: &str,
    facts: &CallerFacts<'_>,
) -> Result<Arc<LicenseHostService>, LicenseError> {
    match host.policy().decide(ServiceId::LICENSE, action, facts) {
        Ok(()) => {}
        Err(CallerError::Forbidden(Denial::ServiceNotRegistered)) => {
            return Err(LicenseError::Unsupported)
        }
        Err(CallerError::Forbidden(_)) => return Err(LicenseError::Forbidden),
    }
    host.service::<LicenseHostService>(ServiceId::LICENSE)
        .ok_or(LicenseError::Unsupported)
}

// ---- commands -------------------------------------------------------------------------------

fn license_service(
    webview: &Webview<Wry>,
    action: &str,
) -> Result<Arc<LicenseHostService>, CommandError> {
    let app = webview.app_handle();
    // No host services, or an unreadable caller, is never a licence caller.
    let host = super::managed(app).map_err(|_| LicenseError::Unsupported.to_command_error())?;
    let owned =
        caller_gate::gather(webview).map_err(|_| LicenseError::Forbidden.to_command_error())?;
    license_for(&host, action, &owned.facts()).map_err(|e| e.to_command_error())
}

/// Run blocking client work off the command thread. A panic in it leaves the stored record
/// unproven, so it is answered as `unresolved`.
async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, LicenseError> + Send + 'static,
) -> Result<T, CommandError> {
    match tauri::async_runtime::spawn_blocking(work).await {
        Ok(result) => result.map_err(|e| e.to_command_error()),
        Err(_) => Err(LicenseError::Unresolved.to_command_error()),
    }
}

/// The licence as it stands.
#[tauri::command]
pub async fn rightkit_license_status(webview: Webview<Wry>) -> Result<LicenseView, CommandError> {
    let service = license_service(&webview, "status")?;
    off_thread(move || Ok(service.status())).await
}

/// Activate a licence key (it is zeroed after use). Answers the new view.
#[tauri::command]
pub async fn rightkit_license_activate(
    webview: Webview<Wry>,
    key: String,
) -> Result<LicenseView, CommandError> {
    let service = license_service(&webview, "activate")?;
    off_thread(move || service.activate(key)).await
}

/// Re-validate with the licence service. Answers the new view and what happened.
#[tauri::command]
pub async fn rightkit_license_refresh(webview: Webview<Wry>) -> Result<RefreshView, CommandError> {
    let service = license_service(&webview, "refresh")?;
    off_thread(move || service.refresh()).await
}

/// Retry the releases that still have to reach the server (#1036). Answers the counts of the pass
/// (`attempted`, `settled`, `kept`, `acknowledgeFailed`); never touches the stored licence.
#[tauri::command]
pub async fn rightkit_license_retry_pending_releases(
    webview: Webview<Wry>,
) -> Result<PendingReleaseDrainView, CommandError> {
    let service = license_service(&webview, "retry_pending_releases")?;
    off_thread(move || service.retry_pending_releases()).await
}

/// Free this device's seat and tombstone the stored licence. Answers the new view.
#[tauri::command]
pub async fn rightkit_license_deactivate(
    webview: Webview<Wry>,
) -> Result<LicenseView, CommandError> {
    let service = license_service(&webview, "deactivate")?;
    off_thread(move || service.deactivate()).await
}

/// Issue a Windows link code on this device, for an Apple-to-Windows Pro move (#1130). The code is
/// shown once and expires; redeem it on the new device with `rightkit_license_link_redeem`.
#[tauri::command]
pub async fn rightkit_license_link_request(
    webview: Webview<Wry>,
) -> Result<LinkRequestOutcome, CommandError> {
    let service = license_service(&webview, "link_request")?;
    off_thread(move || service.link_request()).await
}

/// Redeem a link code an Apple device issued (#1130). Answers the new licence view.
#[tauri::command]
pub async fn rightkit_license_link_redeem(
    webview: Webview<Wry>,
    code: String,
    device_label: Option<String>,
) -> Result<LicenseView, CommandError> {
    let service = license_service(&webview, "link_redeem")?;
    off_thread(move || service.link_redeem(&code, device_label.as_deref())).await
}

/// Ask the licence service to e-mail a trial key. Issues no credential.
#[tauri::command]
pub async fn rightkit_license_request_trial(
    webview: Webview<Wry>,
    email: String,
) -> Result<TrialView, CommandError> {
    let service = license_service(&webview, "request_trial")?;
    off_thread(move || service.request_trial(&email)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use rightkit_license::{LicenseError, MessageCode, RefreshViewOutcome, RejectReason};
    use serde_json::json;

    use crate::host::{
        HostServices, LicenseHostService, LicenseOps, ServiceTrust, EVENT_LICENSE_CHANGED,
    };
    use crate::NavPolicy;

    #[derive(Default)]
    struct Fake {
        calls: AtomicUsize,
        keys: Mutex<Vec<String>>,
        emails: Mutex<Vec<String>>,
    }

    impl Fake {
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
        fn hit(&self) {
            self.calls.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl LicenseOps for Fake {
        fn status(&self) -> LicenseView {
            self.hit();
            LicenseView::disabled()
        }
        fn activate(&self, key: SecretString) -> Result<LicenseView, LicenseError> {
            self.hit();
            self.keys.lock().unwrap().push(key.expose().to_owned());
            Ok(LicenseView::disabled())
        }
        fn refresh(&self) -> Result<RefreshView, LicenseError> {
            self.hit();
            Ok(RefreshView {
                view: LicenseView::disabled(),
                outcome: RefreshViewOutcome::NoCredential,
            })
        }
        fn deactivate(&self) -> Result<LicenseView, LicenseError> {
            self.hit();
            Ok(LicenseView::disabled())
        }
        fn request_trial(&self, email: &str) -> Result<TrialView, LicenseError> {
            self.hit();
            self.emails.lock().unwrap().push(email.to_owned());
            Ok(TrialView {
                accepted: true,
                message: MessageCode::TrialRequested,
            })
        }
        fn invalidation(&self) -> Option<LicenseInvalidation> {
            None
        }
        fn link_redeem(
            &self,
            _code: &str,
            _device_label: Option<&str>,
        ) -> Result<LicenseView, LicenseError> {
            self.hit();
            Ok(LicenseView::disabled())
        }
    }

    const ACTIONS: [&str; 5] = [
        "status",
        "activate",
        "refresh",
        "deactivate",
        "request_trial",
    ];

    #[test]
    fn a_device_label_that_is_too_long_is_refused_without_a_client_call() {
        let fake = Arc::new(Fake::default());
        let service = LicenseHostService::with_ops(fake.clone());
        let too_long = "x".repeat(super::MAX_LABEL_CHARS + 1);
        let refused = service.link_redeem("CODE-1234", Some(&too_long));
        assert!(matches!(
            refused,
            Err(LicenseError::Rejected {
                reason: RejectReason::KeyNotAccepted
            })
        ));
        assert_eq!(fake.calls(), 0);
    }

    fn host(trust: ServiceTrust) -> (HostServices, Arc<Fake>) {
        let fake = Arc::new(Fake::default());
        let service = LicenseHostService::with_ops(fake.clone());
        let host = HostServices::builder()
            .license(trust, service)
            .build()
            .unwrap();
        (host, fake)
    }

    fn url(s: &str) -> tauri::Url {
        tauri::Url::parse(s).unwrap()
    }

    fn facts<'a>(
        label: &'a str,
        content: &'a [String],
        url: Option<&'a tauri::Url>,
        nav: &'a NavPolicy,
    ) -> CallerFacts<'a> {
        CallerFacts {
            label,
            is_app_window: true,
            content_labels: content,
            url,
            nav,
        }
    }

    /// Run `action` the way a command does: the caller check first, then the service.
    fn run(host: &HostServices, action: &str, f: &CallerFacts<'_>) -> Result<(), LicenseError> {
        let service = license_for(host, action, f)?;
        match action {
            "status" => {
                let _ = service.status();
            }
            "activate" => {
                let _ = service.activate("KEY-1234".into())?;
            }
            "refresh" => {
                let _ = service.refresh()?;
            }
            "deactivate" => {
                let _ = service.deactivate()?;
            }
            "request_trial" => {
                let _ = service.request_trial("a@example.com")?;
            }
            other => panic!("unknown action {other}"),
        }
        Ok(())
    }

    #[test]
    fn the_trusted_window_reaches_every_licence_action_once() {
        let (host, fake) = host(ServiceTrust::for_labels(["settings"]));
        let nav = NavPolicy::default();
        let page = url("tauri://localhost/settings.html");
        for (i, action) in ACTIONS.iter().enumerate() {
            run(&host, action, &facts("settings", &[], Some(&page), &nav)).unwrap();
            assert_eq!(fake.calls(), i + 1, "{action}");
        }
        assert_eq!(*fake.keys.lock().unwrap(), vec!["KEY-1234"]);
        assert_eq!(*fake.emails.lock().unwrap(), vec!["a@example.com"]);
    }

    #[test]
    fn a_content_webview_is_forbidden_for_every_action_and_the_client_is_never_touched() {
        // Its label is the trusted one; the registry of content webviews wins.
        let (host, fake) = host(ServiceTrust::for_labels(["settings"]));
        let nav = NavPolicy::default();
        let page = url("tauri://localhost/");
        let content = vec!["settings".to_owned()];
        for action in ACTIONS {
            assert_eq!(
                run(
                    &host,
                    action,
                    &facts("settings", &content, Some(&page), &nav)
                ),
                Err(LicenseError::Forbidden),
                "{action}"
            );
        }
        assert_eq!(fake.calls(), 0);
    }

    #[test]
    fn a_foreign_or_untrusted_origin_is_forbidden_and_the_client_is_never_touched() {
        let (host, fake) =
            host(ServiceTrust::for_labels(["settings"]).with_origins(["tauri://localhost"]));
        let nav = NavPolicy::default();
        let evil = url("https://evil.example/");
        let other_app_origin = url("http://tauri.localhost/");
        for action in ACTIONS {
            for page in [&evil, &other_app_origin] {
                assert_eq!(
                    run(&host, action, &facts("settings", &[], Some(page), &nav)),
                    Err(LicenseError::Forbidden),
                    "{action} {page}"
                );
            }
            assert_eq!(
                run(&host, action, &facts("settings", &[], None, &nav)),
                Err(LicenseError::Forbidden),
                "{action} unreadable url"
            );
        }
        assert_eq!(fake.calls(), 0);
    }

    #[test]
    fn another_window_and_a_non_window_are_forbidden_and_the_client_is_never_touched() {
        let (host, fake) = host(ServiceTrust::for_labels(["settings"]));
        let nav = NavPolicy::default();
        let page = url("tauri://localhost/");
        let mut child = facts("settings", &[], Some(&page), &nav);
        child.is_app_window = false;
        for action in ACTIONS {
            assert_eq!(
                run(&host, action, &facts("main", &[], Some(&page), &nav)),
                Err(LicenseError::Forbidden),
                "{action} main"
            );
            assert_eq!(
                run(&host, action, &child),
                Err(LicenseError::Forbidden),
                "{action} child"
            );
        }
        assert_eq!(fake.calls(), 0);
    }

    #[test]
    fn a_disabled_action_is_forbidden_for_the_trusted_window_and_the_client_is_never_touched() {
        let (host, fake) = host(ServiceTrust::for_labels(["settings"]).with_actions(["status"]));
        let nav = NavPolicy::default();
        let page = url("tauri://localhost/");
        for action in ACTIONS.iter().filter(|a| **a != "status") {
            assert_eq!(
                run(&host, action, &facts("settings", &[], Some(&page), &nav)),
                Err(LicenseError::Forbidden),
                "{action}"
            );
        }
        assert_eq!(fake.calls(), 0);
        run(&host, "status", &facts("settings", &[], Some(&page), &nav)).unwrap();
        assert_eq!(fake.calls(), 1);
    }

    #[test]
    fn an_app_with_no_licence_service_answers_unsupported_to_a_trusted_caller_only() {
        let host = HostServices::builder().build().unwrap();
        let nav = NavPolicy::default();
        let page = url("tauri://localhost/");
        assert!(matches!(
            license_for(&host, "status", &facts("main", &[], Some(&page), &nav)),
            Err(LicenseError::Unsupported)
        ));
        // The shell-wide gate still speaks first: a content webview learns nothing but `forbidden`.
        let content = vec!["main".to_owned()];
        assert!(matches!(
            license_for(&host, "status", &facts("main", &content, Some(&page), &nav)),
            Err(LicenseError::Forbidden)
        ));
    }

    #[test]
    fn a_slot_registered_as_another_type_is_unsupported_not_a_licence_service() {
        struct NotALicence;
        let host = HostServices::builder()
            .license(ServiceTrust::for_labels(["settings"]), NotALicence)
            .build()
            .unwrap();
        let nav = NavPolicy::default();
        let page = url("tauri://localhost/");
        assert!(matches!(
            license_for(&host, "status", &facts("settings", &[], Some(&page), &nav)),
            Err(LicenseError::Unsupported)
        ));
    }

    #[test]
    fn a_key_outside_the_limits_is_not_accepted_and_never_reaches_the_client() {
        let fake = Arc::new(Fake::default());
        let service = LicenseHostService::with_ops(fake.clone());
        let refused = Err(LicenseError::Rejected {
            reason: RejectReason::KeyNotAccepted,
        });
        for key in [
            String::new(),
            "A".repeat(MAX_KEY_CHARS + 1),
            "KEY\u{0}1".to_owned(),
            "KEY\n1".to_owned(),
            "KEY\u{7f}".to_owned(),
        ] {
            assert_eq!(service.activate(key), refused);
        }
        assert_eq!(fake.calls(), 0);
        service.activate("A".repeat(MAX_KEY_CHARS)).unwrap();
        assert_eq!(fake.calls(), 1);
        // The client got the key exactly as sent (it trims and checks it itself).
        assert_eq!(fake.keys.lock().unwrap()[0].len(), MAX_KEY_CHARS);
    }

    #[test]
    fn a_trial_address_outside_the_limits_is_declined_without_a_client_call() {
        let fake = Arc::new(Fake::default());
        let service = LicenseHostService::with_ops(fake.clone());
        for email in [
            String::new(),
            format!("{}@example.com", "a".repeat(MAX_EMAIL_CHARS)),
            "a@example.com\r\nBcc: x@example.com".to_owned(),
        ] {
            let view = service.request_trial(&email).unwrap();
            assert!(!view.accepted);
            assert_eq!(view.message, MessageCode::TrialRefused);
        }
        assert_eq!(fake.calls(), 0);
        assert!(service.request_trial("a@example.com").unwrap().accepted);
    }

    #[test]
    fn only_windows_the_policy_trusts_for_status_hear_the_change_event() {
        let (host, _fake) =
            host(ServiceTrust::for_labels(["settings", "main"]).with_actions(["status"]));
        let nav = NavPolicy::default();
        let page = url("tauri://localhost/");
        let evil = url("https://evil.example/");
        let content = vec!["main".to_owned()];
        let policy = host.policy();
        assert!(hears_license_changes(
            policy,
            &facts("settings", &[], Some(&page), &nav)
        ));
        assert!(hears_license_changes(
            policy,
            &facts("main", &[], Some(&page), &nav)
        ));
        // A content webview, a window the service does not trust, a foreign page and an unreadable
        // page never hear it.
        assert!(!hears_license_changes(
            policy,
            &facts("main", &content, Some(&page), &nav)
        ));
        assert!(!hears_license_changes(
            policy,
            &facts("popup", &[], Some(&page), &nav)
        ));
        assert!(!hears_license_changes(
            policy,
            &facts("settings", &[], Some(&evil), &nav)
        ));
        assert!(!hears_license_changes(
            policy,
            &facts("settings", &[], None, &nav)
        ));
        // No `status` action, no event.
        let (quiet, _) = host_without_status();
        assert!(!hears_license_changes(
            quiet.policy(),
            &facts("settings", &[], Some(&page), &nav)
        ));
    }

    fn host_without_status() -> (HostServices, Arc<Fake>) {
        host(ServiceTrust::for_labels(["settings"]).with_actions(["activate"]))
    }

    /// A client whose `status()` stamps each read and, like the real one flushing a pending change,
    /// signals the invalidation from INSIDE the read on the calling thread.
    struct Signalling {
        invalidation: LicenseInvalidation,
        reads: AtomicUsize,
        /// Reads (1-based) that signal re-entrantly before returning.
        signal_in_reads: Vec<usize>,
    }

    impl Signalling {
        fn new(signal_in_reads: Vec<usize>) -> Arc<Self> {
            Arc::new(Self {
                invalidation: LicenseInvalidation::new(),
                reads: AtomicUsize::new(0),
                signal_in_reads,
            })
        }
    }

    impl LicenseOps for Signalling {
        fn status(&self) -> LicenseView {
            let stamp = self.reads.fetch_add(1, Ordering::SeqCst) + 1;
            if self.signal_in_reads.contains(&stamp) {
                self.invalidation.signal();
            }
            let mut view = LicenseView::disabled();
            view.license_id_suffix = Some(format!("{stamp:04}"));
            view
        }
        fn activate(&self, _key: SecretString) -> Result<LicenseView, LicenseError> {
            Err(LicenseError::Unsupported)
        }
        fn refresh(&self) -> Result<RefreshView, LicenseError> {
            Err(LicenseError::Unsupported)
        }
        fn deactivate(&self) -> Result<LicenseView, LicenseError> {
            Err(LicenseError::Unsupported)
        }
        fn request_trial(&self, _email: &str) -> Result<TrialView, LicenseError> {
            Err(LicenseError::Unsupported)
        }
        fn invalidation(&self) -> Option<LicenseInvalidation> {
            Some(self.invalidation.clone())
        }
    }

    /// Run `work` on its own thread and fail instead of hanging when it does not finish.
    fn finishes_within_seconds(work: impl FnOnce() + Send + 'static) {
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            work();
            let _ = done.send(());
        });
        finished
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the listener deadlocked");
    }

    fn stamps(seen: &Mutex<Vec<String>>) -> Vec<usize> {
        seen.lock()
            .unwrap()
            .iter()
            .map(|s| s.parse().unwrap())
            .collect()
    }

    #[test]
    fn a_signal_from_inside_the_read_does_not_deadlock_and_the_events_stay_ordered() {
        // Read 1 signals again before it returns, exactly as `status()` does when the client had a
        // change pending: the listener re-enters on the same thread while its first round is running.
        let fake = Signalling::new(vec![1]);
        let service = LicenseHostService::with_ops(fake.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        service.on_change(move |view| {
            sink.lock()
                .unwrap()
                .push(view.license_id_suffix.clone().unwrap());
        });
        let invalidation = fake.invalidation.clone();
        finishes_within_seconds(move || invalidation.signal());
        // One read for the outside signal, one owed by the re-entrant signal; each emitted once, in
        // read order, and nothing is left owed.
        assert_eq!(fake.reads.load(Ordering::SeqCst), 2);
        assert_eq!(stamps(&seen), vec![1, 2]);
    }

    #[test]
    fn a_chain_of_reentrant_signals_terminates_and_emits_every_read_in_order() {
        let fake = Signalling::new(vec![1, 2, 3, 4]);
        let service = LicenseHostService::with_ops(fake.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        service.on_change(move |view| {
            sink.lock()
                .unwrap()
                .push(view.license_id_suffix.clone().unwrap());
        });
        let invalidation = fake.invalidation.clone();
        finishes_within_seconds(move || invalidation.signal());
        assert_eq!(stamps(&seen), vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn signals_from_many_threads_never_deadlock_and_events_are_in_read_order() {
        // Every read also signals (a busy client flushing on each status): the worst case.
        let fake = Signalling::new((1..=40).collect());
        let service = LicenseHostService::with_ops(fake.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        service.on_change(move |view| {
            sink.lock()
                .unwrap()
                .push(view.license_id_suffix.clone().unwrap());
        });
        let invalidation = fake.invalidation.clone();
        finishes_within_seconds(move || {
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    let invalidation = invalidation.clone();
                    std::thread::spawn(move || {
                        for _ in 0..50 {
                            invalidation.signal();
                        }
                    })
                })
                .collect();
            for thread in threads {
                thread.join().unwrap();
            }
        });
        let order = stamps(&seen);
        assert!(!order.is_empty());
        // Strictly increasing: an older read is never emitted after a newer one.
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{order:?}");
        // The last read was emitted.
        assert_eq!(*order.last().unwrap(), fake.reads.load(Ordering::SeqCst));
        // Nothing is left owed and the next signal is served: a quiet signal triggers a new read.
        let before = fake.reads.load(Ordering::SeqCst);
        let invalidation = fake.invalidation.clone();
        finishes_within_seconds(move || invalidation.signal());
        let after = fake.reads.load(Ordering::SeqCst);
        assert!(after > before);
        assert_eq!(stamps(&seen).last().copied(), Some(after));
    }

    #[test]
    fn the_coalescer_runs_one_round_per_owed_read_and_returns_when_the_turn_is_taken() {
        let pump = ChangeCoalescer::default();
        let rounds = std::cell::Cell::new(0);
        pump.signal(|| rounds.set(rounds.get() + 1));
        assert_eq!(rounds.get(), 1);
        // Re-entered from inside a round: returns without running a nested round, and the outer
        // loop runs the owed one.
        let outer = std::cell::Cell::new(0);
        pump.signal(|| {
            outer.set(outer.get() + 1);
            if outer.get() == 1 {
                pump.signal(|| panic!("a nested round must not run"));
            }
        });
        assert_eq!(outer.get(), 2);
    }

    #[test]
    fn the_wire_shapes_are_the_closed_ones_the_renderer_client_projects() {
        assert_eq!(EVENT_LICENSE_CHANGED, "rightkit://license-changed");
        // An error is `{ code, message }` (and `reason` only for a rejection), never text.
        assert_eq!(
            serde_json::to_value(LicenseError::Forbidden.to_command_error()).unwrap(),
            json!({"code": "forbidden", "message": "forbidden"})
        );
        assert_eq!(
            serde_json::to_value(LicenseError::Unsupported.to_command_error()).unwrap(),
            json!({"code": "unsupported", "message": "unsupported"})
        );
        assert_eq!(
            serde_json::to_value(
                LicenseError::Rejected {
                    reason: RejectReason::KeyNotAccepted
                }
                .to_command_error()
            )
            .unwrap(),
            json!({"code": "rejected", "reason": "keyNotAccepted", "message": "keyNotAccepted"})
        );
        // A view names no token, key, secret or device id.
        let text = serde_json::to_string(&LicenseView::disabled())
            .unwrap()
            .to_lowercase();
        for word in ["token", "secret", "deviceid", "\"key\""] {
            assert!(!text.contains(word), "{word} in {text}");
        }
    }
}
