//! Shared host services behind one caller policy (feature `host-services`).
//!
//! Every Right Suite app hand-wrote the same privileged Tauri commands: settings get/save, API-key
//! slots, logs, licence, update. Each copy decided on its own which window may call it. This module
//! registers those services ONCE, under one [`HostCallerPolicy`], and the shell's [`crate::handler!`]
//! macro lists their commands, so an app neither re-declares the commands nor re-implements the
//! check.
//!
//! ```ignore
//! let services = HostServices::builder()
//!     .settings(
//!         SettingsHostService::new(SettingsBridge::new(document, MySchema)),
//!         ServiceTrust::for_labels(["settings"]),
//!     )
//!     .secrets(
//!         SecretsService::new(my_store, [ApiKeySlot::new(SecretRef::new("myapp", "openai"))])
//!             .with_writer(my_writer),
//!         ServiceTrust::for_labels(["settings"]),
//!     )
//!     .logs(ServiceTrust::for_labels(["main", "settings"]))
//!     .build()?;
//! services.install(app.handle())?;            // in the app's setup, after the shell plugin
//! // invoke_handler: rightkit_tauri_shell::handler![...]  (nothing extra to list)
//! ```
//!
//! # Who is calling
//!
//! The caller is read from Tauri's native invocation context: the `Webview` the IPC layer injects
//! into the command (its label and current URL) plus the shell's own registries. The renderer's
//! arguments are never consulted ([`policy`]). Every command here gathers the facts first, asks
//! [`HostServices::service_for`] (or the secrets and settings wrappers over it), and only then
//! touches its service, so a refused caller reaches no store, no document and no credential.
//!
//! # Registration points for later services
//!
//! The licence service is native-owned and shipped here (feature `license`): the five
//! `rightkit_license_*` commands and the `rightkit://license-changed` event over
//! `rightkit_license::LicenseClient`, registered with `HostServicesBuilder::license_client`
//! (the `license` module states the rules; no token or key ever reaches the renderer). Native
//! models & crash services have concrete registration methods under features `models` &
//! `host-services` + `crash`; their commands run through `service_for` & the shared handler chain.
//!
//! # The shell's own commands
//!
//! [`HostServicesBuilder::guard_shell_commands`] turns on [`guard_shell_command`] for every
//! `rk_shell_*` command: each one asks the policy, with the native caller, BEFORE it reads state
//! or has any effect (`rk_shell_clipboard_read` included). Off by default, so existing apps are
//! unchanged; an app that renders untrusted content next to its own windows enables it. One command
//! is exempt on purpose: [`SHELL_GUARD_EXEMPT`] (`rk_shell_open_external`, which the injected
//! hardening script calls from every webview, content webviews included, and which carries its
//! own scheme and size policy).
//!
//! # What is NOT here
//!
//! * No generic credential get or export, no arbitrary file path, SQL, shell command or
//!   authorization-header command exists in this module ([`secrets`] states the secret rules).
//! * No thread or timer: external settings edits are noticed when the app calls
//!   [`settings::SettingsBridge::poll_external`] (or on the next `get`).

#[cfg(feature = "license")]
pub mod account;
#[cfg(feature = "app-lock")]
pub mod app_lock;
#[cfg(feature = "app-update")]
pub mod app_update;
#[cfg(all(feature = "host-services", feature = "crash"))]
pub mod crash;
pub mod legal;
pub mod legal_fields;
#[cfg(feature = "license")]
pub mod license;
#[cfg(feature = "license")]
pub mod license_access;
#[cfg(feature = "license")]
pub mod license_client_setup;
#[cfg(feature = "license")]
pub mod license_registration;
#[cfg(feature = "license")]
pub mod license_runtime;
#[cfg(feature = "license")]
pub mod license_stored_setup;
#[cfg(all(feature = "license", feature = "update-license"))]
pub mod license_suite;
#[cfg(all(feature = "license", feature = "app-update"))]
pub mod licensed_start;
#[cfg(feature = "models")]
pub mod models;
pub mod policy;
#[cfg(feature = "pro-bridge")]
pub mod pro_bridge;
#[cfg(feature = "pro-bridge")]
pub mod pro_bridge_wiring;
#[cfg(feature = "license")]
mod pro_gate;
pub mod secrets;
pub mod settings;
/// The first-run completion flag over one app-settings document.
pub mod setup_flag;

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, Webview, Wry};

use crate::caller_gate::{self, CallerError, CallerFacts, Denial};
use crate::error::ShellError;

#[cfg(feature = "license")]
pub use account::AccountHostService;
#[cfg(feature = "app-update")]
pub use app_update::{AppUpdateHostService, BootStatus};
#[cfg(all(feature = "host-services", feature = "crash"))]
pub use crash::CrashHostService;
pub use legal::{
    CreateRequest as LegalCreateRequest, DeclaredDocument, DocumentReceiptStore, LegacyReceiptKeys,
    LegalClock, LegalManifest, LegalRead, LegalReceiptService, LegalReceiptStore, LegalRecord,
    SystemLegalClock,
};
#[cfg(feature = "license")]
pub use license::{LicenseHostService, LicenseOps, EVENT_LICENSE_CHANGED};
#[cfg(feature = "license")]
pub use license_registration::{
    registered_http_client, registered_license_client, registered_license_client_unless_guarded,
    LicenseRegistration,
};
#[cfg(feature = "models")]
pub use models::{DeclaredModel, ModelEntry, ModelState, ModelsHostService, EVENT_MODELS_ENTRY};
pub use policy::{
    is_shell_guard_exempt, HostCallerPolicy, ServiceId, ServiceTrust, SHELL_GUARD_EXEMPT,
};
#[cfg(feature = "pro-bridge")]
pub use pro_bridge::{
    HelperCondition, ProBridge, ProBridgeConfig, ProBridgeHost, ProBridgeHostService,
};
pub use secrets::{
    ApiKeySlot, SecretPresence, SecretStore, SecretStoreError, SecretValue, SecretWriter,
    SecretsError, SecretsService, WriteIntent,
};
pub use settings::{
    import_legacy_settings, DefaultOnSetting, SettingsBridge, SettingsChange, SettingsDescription,
    SettingsError, SettingsHostService, SettingsSchema, SettingsSnapshot, SettingsSubscription,
    StaticSchema,
};

/// The error every host command rejects with: `{ "code", "message", "details"? }`. The first two
/// fields are the shape of [`ShellError`], so a renderer that handles shell errors handles these.
/// `details` carries typed facts for the codes that have them (`revision_conflict`:
/// `{ expected, actual }`). The message never carries a secret value or a file path.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostError {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl HostError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid", message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new("unsupported", message)
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::new("other", message)
    }
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for HostError {}

impl From<CallerError> for HostError {
    /// A refused caller is `permission_denied`, the code [`ShellError`] gives it.
    fn from(e: CallerError) -> Self {
        Self::new("permission_denied", e.to_string())
    }
}

impl From<ShellError> for HostError {
    fn from(e: ShellError) -> Self {
        Self::new(e.code(), e.message().to_owned())
    }
}

type Slot = Arc<dyn Any + Send + Sync>;

/// The registered host services and their caller policy. Managed Tauri state, installed once with
/// [`HostServices::install`].
pub struct HostServices {
    #[cfg(feature = "app-lock")]
    app_lock: Option<Arc<app_lock::NativeAppLock>>,
    policy: HostCallerPolicy,
    slots: BTreeMap<ServiceId, Slot>,
}

impl HostServices {
    pub fn builder() -> HostServicesBuilder {
        HostServicesBuilder::default()
    }

    /// The central caller policy.
    pub fn policy(&self) -> &HostCallerPolicy {
        &self.policy
    }

    /// The instance registered for `id`, as type `T`. `None` when nothing is registered, the
    /// service was registered with trust only (logs), or it was registered as another type. This
    /// does NOT check a caller: command code uses [`HostServices::service_for`].
    pub fn service<T: Any + Send + Sync>(&self, id: ServiceId) -> Option<Arc<T>> {
        self.slots.get(&id).cloned()?.downcast::<T>().ok()
    }

    /// Check `facts` may run `action` of `id` and, only then, hand back the service instance. The
    /// first call of every host command.
    pub fn service_for<T: Any + Send + Sync>(
        &self,
        id: ServiceId,
        action: &str,
        facts: &CallerFacts<'_>,
    ) -> Result<Arc<T>, HostError> {
        self.policy.decide(id, action, facts)?;
        self.service::<T>(id).ok_or_else(|| {
            HostError::unsupported(format!("service {id} has no instance of the expected kind"))
        })
    }

    /// Attach the settings change emitter (when a settings service is registered) and manage the
    /// services as Tauri state. Fails when host services were already installed: they register
    /// once.
    pub fn install(self, app: &AppHandle<Wry>) -> Result<(), HostError> {
        if app.try_state::<HostServices>().is_some() {
            return Err(HostError::invalid("host services are already installed"));
        }
        if let Some(settings) = self.service::<SettingsHostService>(ServiceId::SETTINGS) {
            let trust = self.policy.trust_of(ServiceId::SETTINGS).cloned();
            settings.attach_emitter(app.clone(), trust);
        }
        #[cfg(feature = "license")]
        {
            if let Some(license) = self.service::<LicenseHostService>(ServiceId::LICENSE) {
                license.attach_emitter(app.clone());
            }
        }
        #[cfg(feature = "app-update")]
        {
            // The boot probation of an update that just installed: counted once per start.
            if let Some(service) = self.service::<AppUpdateHostService>(ServiceId::APP_UPDATE) {
                service.evaluate(&app.package_info().version.to_string());
            }
        }
        if app.manage(self) {
            Ok(())
        } else {
            Err(HostError::invalid("host services are already installed"))
        }
    }
}

/// Builds [`HostServices`]. Every service is registered once; trust is checked when
/// [`HostServicesBuilder::build`] runs.
#[derive(Default)]
pub struct HostServicesBuilder {
    #[cfg(feature = "app-lock")]
    app_lock: Option<Arc<app_lock::NativeAppLock>>,
    policy: HostCallerPolicy,
    slots: BTreeMap<ServiceId, Slot>,
    duplicates: Vec<ServiceId>,
}

impl HostServicesBuilder {
    /// Register native OS-auth app-lock with explicit trusted-window action policy.
    #[cfg(feature = "app-lock")]
    pub fn app_lock(mut self, service: app_lock::NativeAppLock, trust: ServiceTrust) -> Self {
        let id = crate::app_lock::SERVICE;
        if self.slots.contains_key(&id) || self.policy.trust_of(id).is_some() {
            self.duplicates.push(id);
            return self;
        }
        self.policy = self.policy.with_service(id, trust);
        self.slots.insert(id, service.service.clone());
        self.app_lock = Some(Arc::new(service));
        self
    }

    /// Register any service as a typed slot with its trust: the generic registration point.
    pub fn service<T: Any + Send + Sync>(
        mut self,
        id: ServiceId,
        trust: ServiceTrust,
        instance: T,
    ) -> Self {
        if self.slots.contains_key(&id) || self.policy.trust_of(id).is_some() {
            self.duplicates.push(id);
            return self;
        }
        self.policy = self.policy.with_service(id, trust);
        self.slots.insert(id, Arc::new(instance));
        self
    }

    /// Register the settings bridge.
    pub fn settings(self, service: SettingsHostService, trust: ServiceTrust) -> Self {
        self.service(ServiceId::SETTINGS, trust, service)
    }

    /// Register the secret slots, presence and clear. `set` is accepted only from a caller the
    /// settings service also trusts, so register the settings service too.
    pub fn secrets(self, service: SecretsService, trust: ServiceTrust) -> Self {
        self.service(ServiceId::SECRETS, trust, service)
    }

    /// Register the trust of the renderer log commands (`logs_commands`, feature `logs`). The
    /// runtime stays the managed `LogsRuntime`; only the caller policy moves here.
    pub fn logs(mut self, trust: ServiceTrust) -> Self {
        if self.policy.trust_of(ServiceId::LOGS).is_some() {
            self.duplicates.push(ServiceId::LOGS);
            return self;
        }
        self.policy = self.policy.with_service(ServiceId::LOGS, trust);
        self
    }

    /// Slot for the licence service. The shell's own licence commands need a
    /// `LicenseHostService` here (`HostServicesBuilder::license_client` builds it); any other
    /// type is stored but every `rightkit_license_*` command then answers `unsupported`.
    pub fn license<T: Any + Send + Sync>(self, trust: ServiceTrust, instance: T) -> Self {
        self.service(ServiceId::LICENSE, trust, instance)
    }

    /// Register the native licence client behind the five `rightkit_license_*` commands
    /// (`status`, `activate`, `refresh`, `deactivate`, `request_trial` are the trust's actions) and
    /// the `rightkit://license-changed` event (feature `license`). Trust the window that manages
    /// the licence; a registered content webview is refused regardless.
    #[cfg(feature = "license")]
    pub fn license_client(
        self,
        trust: ServiceTrust,
        client: rightkit_license::LicenseClient,
    ) -> Self {
        self.service(ServiceId::LICENSE, trust, LicenseHostService::new(client))
    }

    /// [`HostServicesBuilder::license_client`] for a client that may not have started: the failure
    /// goes to `unavailable`, no licence service is registered, so its commands answer
    /// `unsupported`, and the app still runs as a free install.
    #[cfg(feature = "license")]
    pub fn license_client_or_free(
        self,
        trust: ServiceTrust,
        client: Result<rightkit_license::LicenseClient, String>,
        unavailable: impl FnOnce(String),
    ) -> Self {
        match client {
            Ok(client) => self.license_client(trust, client),
            Err(error) => {
                unavailable(error);
                self
            }
        }
    }

    /// Register the Pro bridge behind the five `pro_bridge_*` commands (feature `pro-bridge`); the
    /// trust's actions are the command names without the `pro_bridge_` prefix. Trust the window that
    /// shows the Apple-devices setting; a registered content webview is refused regardless. The app
    /// keeps its own `Arc` to run the launch algorithm.
    #[cfg(feature = "pro-bridge")]
    pub fn pro_bridge(self, trust: ServiceTrust, bridge: Arc<pro_bridge::ProBridge>) -> Self {
        self.service(
            ServiceId::PRO_BRIDGE,
            trust,
            pro_bridge::ProBridgeHostService::new(bridge),
        )
    }

    /// Register the native account session client behind the nine `rightkit_account_*` commands
    /// (feature `license`). Trust the window that manages the account; a registered content webview
    /// is refused regardless.
    #[cfg(feature = "license")]
    pub fn account_client(
        self,
        trust: ServiceTrust,
        client: rightkit_license::AccountSessionClient,
    ) -> Self {
        self.service(ServiceId::ACCOUNT, trust, AccountHostService::new(client))
    }

    /// Slot for the update service.
    pub fn update<T: Any + Send + Sync>(self, trust: ServiceTrust, instance: T) -> Self {
        self.service(ServiceId::UPDATE, trust, instance)
    }

    /// [`HostServicesBuilder::update`] for an update host that may have failed to build: the app
    /// then runs without one (update checks answer with an error) and `sink` gets `error_event`
    /// with the reason. `ready` runs only for a built host, before it is registered.
    pub fn update_or_log<T: Any + Send + Sync>(
        self,
        trust: ServiceTrust,
        host: Result<T, String>,
        error_event: &str,
        sink: fn(&str, &str),
        ready: impl FnOnce(),
    ) -> Self {
        match host {
            Ok(host) => {
                ready();
                self.update(trust, host)
            }
            Err(error) => {
                sink(error_event, &error);
                self
            }
        }
    }

    /// Register boot probation and the fetch bridge (feature `app-update`): the
    /// `rightkit_boot_*` and `rightkit_app_update_fetch` commands. Trust the window that runs the
    /// app's update flow; a registered content webview is refused regardless.
    #[cfg(feature = "app-update")]
    pub fn app_update(self, trust: ServiceTrust, service: AppUpdateHostService) -> Self {
        self.service(ServiceId::APP_UPDATE, trust, service)
    }

    /// Register the native model store & declared catalog (feature `models`).
    #[cfg(feature = "models")]
    pub fn models(self, trust: ServiceTrust, service: ModelsHostService) -> Self {
        self.service(ServiceId::MODELS, trust, service)
    }

    /// Register the native legal receipt (`rightkit_legal_receipt_read`, `_create`, `_reset`). Trust
    /// the window that shows the legal gate; a registered content webview is refused regardless.
    pub fn legal(self, trust: ServiceTrust, service: LegalReceiptService) -> Self {
        self.service(ServiceId::LEGAL, trust, service)
    }

    /// Register renderer crash capture under caller policy (features `host-services` & `crash`).
    #[cfg(all(feature = "host-services", feature = "crash"))]
    pub fn crash(self, trust: ServiceTrust, service: CrashHostService) -> Self {
        self.service(ServiceId::CRASH, trust, service)
    }

    /// Also guard the shell's privileged `rk_shell_*` commands for these windows (see
    /// [`HostCallerPolicy::guard_shell_commands`]).
    pub fn guard_shell_commands(mut self, trust: ServiceTrust) -> Self {
        self.policy = self.policy.guard_shell_commands(trust);
        self
    }

    /// Validate every trust and finish. Fails on a service registered twice or a trust that would
    /// trust every window.
    pub fn build(self) -> Result<HostServices, HostError> {
        if let Some(id) = self.duplicates.first() {
            return Err(HostError::invalid(format!(
                "service {id} is registered more than once"
            )));
        }
        self.policy.validate().map_err(HostError::invalid)?;
        Ok(HostServices {
            #[cfg(feature = "app-lock")]
            app_lock: self.app_lock,
            policy: self.policy,
            slots: self.slots,
        })
    }
}

/// The `HostServices` managed by the app, or the refusal a command answers when there are none.
pub(crate) fn managed(app: &AppHandle<Wry>) -> Result<tauri::State<'_, HostServices>, CallerError> {
    app.try_state::<HostServices>()
        .ok_or(CallerError::Forbidden(Denial::HostServicesNotInstalled))
}

/// Check the invoking webview may run `action` of `service`. The caller is read from the native
/// invocation context ([`caller_gate::gather`]).
pub fn authorize(
    webview: &Webview<Wry>,
    service: ServiceId,
    action: &str,
) -> Result<(), CallerError> {
    let app = webview.app_handle();
    let host = managed(app)?;
    let owned = caller_gate::gather(webview)?;
    host.policy().decide(service, action, &owned.facts())
}

/// [`authorize`], except that an app which installed no host services keeps the shell-wide app
/// caller gate. The renderer log commands use it, so `logs` without `host-services` setup behaves
/// as before.
pub fn authorize_or_app_gate(
    webview: &Webview<Wry>,
    service: ServiceId,
    action: &str,
) -> Result<(), CallerError> {
    if webview.app_handle().try_state::<HostServices>().is_none() {
        return caller_gate::require_app_caller(webview);
    }
    authorize(webview, service, action)
}

/// Check the invoking webview may run the shell command `command`. Allowed while no host services
/// are installed, [`HostCallerPolicy::guard_shell_commands`] was not enabled, or `command` is in
/// [`SHELL_GUARD_EXEMPT`]. Every `rk_shell_*` command calls it first (`commands::guard_command`),
/// before it reads state or has any effect.
pub fn guard_shell_command(webview: &Webview<Wry>, command: &str) -> Result<(), CallerError> {
    let app = webview.app_handle();
    let Some(host) = app.try_state::<HostServices>() else {
        return Ok(());
    };
    if host.policy().shell_trust().is_none() || is_shell_guard_exempt(command) {
        return Ok(());
    }
    let owned = caller_gate::gather(webview)?;
    shell_command_for(&host, command, &owned.facts())
}

/// The decision [`guard_shell_command`] takes over already gathered facts: allowed while the guard
/// is off or `command` is exempt ([`SHELL_GUARD_EXEMPT`]), otherwise only for a trusted app window
/// on a trusted origin with `command` enabled.
/// Pure, so a test exercises the denial of a content window, a foreign origin or a disabled
/// command without a webview.
pub fn shell_command_for(
    host: &HostServices,
    command: &str,
    facts: &CallerFacts<'_>,
) -> Result<(), CallerError> {
    host.policy().decide_shell(command, facts)
}

/// Run blocking work off the command thread.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, HostError> + Send + 'static,
) -> Result<T, HostError> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| HostError::other(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::NavPolicy;

    struct Probe(u32);

    fn trust() -> ServiceTrust {
        ServiceTrust::for_labels(["main"])
    }

    #[test]
    fn a_slot_is_typed_and_registered_once() {
        let services = HostServices::builder()
            .license(trust(), Probe(7))
            .build()
            .unwrap();
        assert_eq!(services.service::<Probe>(ServiceId::LICENSE).unwrap().0, 7);
        // Another type under the same id is not the instance.
        assert!(services.service::<String>(ServiceId::LICENSE).is_none());
        assert!(services.service::<Probe>(ServiceId::UPDATE).is_none());

        let twice = HostServices::builder()
            .license(trust(), Probe(1))
            .license(trust(), Probe(2))
            .build();
        assert!(twice.is_err());
    }

    #[test]
    fn a_trust_that_would_admit_every_window_does_not_build() {
        let bad = HostServices::builder()
            .update(ServiceTrust::for_labels(["*"]), Probe(1))
            .build();
        assert!(bad.is_err());
        let none = HostServices::builder()
            .service(
                ServiceId::MODELS,
                ServiceTrust::for_labels(Vec::<String>::new()),
                Probe(1),
            )
            .build();
        assert!(none.is_err());
    }

    #[test]
    fn service_for_checks_the_caller_before_it_hands_out_the_instance() {
        let services = HostServices::builder()
            .service(ServiceId::CRASH, trust(), Probe(3))
            .build()
            .unwrap();
        let nav = NavPolicy::default();
        let good = tauri::Url::parse("tauri://localhost/").unwrap();
        let bad = tauri::Url::parse("https://evil.example/").unwrap();
        fn facts<'a>(label: &'a str, url: &'a tauri::Url, nav: &'a NavPolicy) -> CallerFacts<'a> {
            CallerFacts {
                label,
                is_app_window: true,
                content_labels: &[],
                url: Some(url),
                nav,
            }
        }
        let ok =
            services.service_for::<Probe>(ServiceId::CRASH, "report", &facts("main", &good, &nav));
        assert_eq!(ok.unwrap().0, 3);
        let foreign =
            services.service_for::<Probe>(ServiceId::CRASH, "report", &facts("main", &bad, &nav));
        assert_eq!(foreign.err().unwrap().code, "permission_denied");
        let other_window =
            services.service_for::<Probe>(ServiceId::CRASH, "report", &facts("popup", &good, &nav));
        assert_eq!(other_window.err().unwrap().code, "permission_denied");
    }

    #[test]
    fn host_errors_keep_the_shell_error_wire_shape() {
        let e = HostError::new("revision_conflict", "stale")
            .with_details(serde_json::json!({"expected": 1, "actual": 2}));
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["code"], "revision_conflict");
        assert_eq!(v["message"], "stale");
        assert_eq!(v["details"]["actual"], 2);
        let plain = serde_json::to_value(HostError::invalid("x")).unwrap();
        assert!(plain.get("details").is_none());
        let from_shell: HostError = ShellError::Unsupported("nope".into()).into();
        assert_eq!(from_shell.code, "unsupported");
        let from_caller: HostError = CallerError::Forbidden(Denial::ContentWebview).into();
        assert_eq!(from_caller.code, "permission_denied");
        assert!(from_caller.message.starts_with("forbidden: "));
    }
}

// The host services (PK04): the settings bridge over a real `Document`, the write-only secret slots
// over an in-memory credential store, and the caller policy that fronts both. Runs on the plain-Rust
// cores with `CallerFacts` built by hand, exactly what the Tauri commands build from the invoking
// webview.
#[cfg(test)]
mod host_services_tests {
    use super::policy::{ServiceId, ServiceTrust};
    use super::secrets::{
        secrets_for, ApiKeySlot, SecretPresence, SecretStore, SecretStoreError, SecretValue,
        SecretWriter, SecretsError, SecretsService, WriteIntent,
    };
    use super::settings::{
        settings_for, SettingsBridge, SettingsChange, SettingsError, SettingsHostService,
        SettingsSchema, SettingsSnapshot, SettingsSubscription, StaticSchema,
    };
    use super::{HostError, HostServices};
    use crate::caller_gate::CallerFacts;
    use crate::NavPolicy;
    use rightkit_app_settings::{
        Document, Edit, Error as StoreError, OnCorrupt, Schema, SecretRef, SettingsBackend,
        StoreOptions, Stored,
    };
    use serde_json::{json, Value};
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    const NS: &str = "demo";

    fn doc_path(dir: &Path) -> PathBuf {
        dir.join("settings.json")
    }

    fn open(dir: &Path) -> Document {
        Document::open_path(doc_path(dir), NS).unwrap()
    }

    fn schema() -> StaticSchema {
        StaticSchema::new(1)
    }

    fn bridge(dir: &Path, schema: StaticSchema) -> SettingsBridge {
        SettingsBridge::new(open(dir), schema)
    }

    type Seen = Arc<Mutex<Vec<SettingsChange>>>;

    fn record(bridge: &SettingsBridge) -> (Seen, SettingsSubscription) {
        let seen: Seen = Arc::default();
        let sink = Arc::clone(&seen);
        let sub = bridge.subscribe(move |c| sink.lock().unwrap().push(c.clone()));
        (seen, sub)
    }

    fn values(snapshot: &SettingsSnapshot) -> &serde_json::Map<String, Value> {
        snapshot.values.as_object().unwrap()
    }

    #[cfg(feature = "license")]
    #[test]
    fn a_licence_client_that_did_not_start_registers_nothing_and_is_reported() {
        let mut said = None;
        let builder = crate::host::HostServices::builder().license_client_or_free(
            crate::host::ServiceTrust::for_labels(["main"]),
            Err("no store".to_string()),
            |error| said = Some(error),
        );
        assert_eq!(said.as_deref(), Some("no store"));
        assert!(!builder.slots.contains_key(&crate::host::ServiceId::LICENSE));
    }

    // ---- settings bridge ----------------------------------------------------------------------

    #[test]
    fn an_empty_store_reads_as_revision_zero_and_a_patch_commits_revision_one() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(dir.path(), schema());
        let first = b.get().unwrap();
        assert_eq!(first.revision, Some(0));
        assert!(values(&first).is_empty());
        let saved = b.patch(&json!({"theme": "dark"}), Some(0)).unwrap();
        assert_eq!(saved.revision, Some(1));
        assert_eq!(values(&saved)["theme"], "dark");
        assert_eq!(b.get().unwrap(), saved);
    }

    #[test]
    fn a_stale_revision_is_a_typed_conflict_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(dir.path(), schema());
        b.patch(&json!({"a": 1}), None).unwrap();
        let before = fs::read(doc_path(dir.path())).unwrap();
        let err = b.patch(&json!({"a": 2}), Some(0)).unwrap_err();
        assert_eq!(
            err,
            SettingsError::Conflict {
                expected: 0,
                actual: 1,
                opaque: false,
            }
        );
        assert_eq!(fs::read(doc_path(dir.path())).unwrap(), before);
        let wire = HostError::from(err);
        assert_eq!(wire.code, "revision_conflict");
        let details = wire.details.unwrap();
        assert_eq!(details["expected"], 0);
        assert_eq!(details["actual"], 1);
    }

    #[test]
    fn a_patch_that_fails_validation_stores_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(
            dir.path(),
            schema().validate_with(|candidate| {
                match candidate.get("theme").and_then(Value::as_str) {
                    None | Some("light") | Some("dark") => Ok(()),
                    Some(_) => Err("theme must be light or dark".into()),
                }
            }),
        );
        b.patch(&json!({"theme": "dark"}), None).unwrap();
        let before = fs::read(doc_path(dir.path())).unwrap();
        let err = b.patch(&json!({"theme": "neon"}), None).unwrap_err();
        assert_eq!(err.code(), "validation_failed");
        assert_eq!(err.to_string(), "theme must be light or dark");
        assert_eq!(fs::read(doc_path(dir.path())).unwrap(), before);
        assert_eq!(b.get().unwrap().revision, Some(1));
    }

    #[test]
    fn validation_sees_the_complete_candidate_not_just_the_patch() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(
            dir.path(),
            schema().validate_with(|candidate| {
                if candidate.contains_key("lo") && candidate.contains_key("hi") {
                    let lo = candidate["lo"].as_i64().unwrap();
                    let hi = candidate["hi"].as_i64().unwrap();
                    if lo > hi {
                        return Err("lo exceeds hi".into());
                    }
                }
                Ok(())
            }),
        );
        b.patch(&json!({"lo": 1, "hi": 5}), None).unwrap();
        // Each key alone is fine; together with the stored one the document is not.
        assert_eq!(
            b.patch(&json!({"lo": 9}), None).unwrap_err().code(),
            "validation_failed"
        );
        assert_eq!(b.get().unwrap().revision, Some(1));
    }

    #[test]
    fn a_document_from_a_newer_build_is_refused_for_reads_and_writes_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        open(dir.path())
            .put(9, json!({"theme": "future"}), None)
            .unwrap();
        let before = fs::read(doc_path(dir.path())).unwrap();
        let b = bridge(dir.path(), schema());
        let expected = SettingsError::NewerSchema {
            found: 9,
            supported: 1,
        };
        assert_eq!(b.get().unwrap_err(), expected);
        assert_eq!(
            b.patch(&json!({"theme": "dark"}), None).unwrap_err(),
            expected
        );
        assert_eq!(b.reset(&["theme".into()], None).unwrap_err(), expected);
        let described = b.describe();
        assert!(!described.writable);
        assert_eq!(described.refusal, Some("newer_schema"));
        assert_eq!(fs::read(doc_path(dir.path())).unwrap(), before);
    }

    #[test]
    fn an_oversized_value_or_document_is_refused_before_it_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(
            dir.path(),
            schema().max_value_bytes(16).max_document_bytes(64),
        );
        let err = b
            .patch(&json!({"note": "x".repeat(100)}), None)
            .unwrap_err();
        assert!(
            matches!(err, SettingsError::ValueTooLarge { limit: 16, .. }),
            "{err:?}"
        );
        assert_eq!(HostError::from(err).code, "value_too_large");
        assert!(
            open(dir.path()).get().unwrap().is_none(),
            "nothing was written"
        );

        // Each value fits; the document does not.
        b.patch(&json!({"a": "0123456789"}), None).unwrap();
        b.patch(&json!({"b": "0123456789"}), None).unwrap();
        let err = b
            .patch(&json!({"c": "0123456789", "d": "0123456789"}), None)
            .unwrap_err();
        assert!(
            matches!(err, SettingsError::DocumentTooLarge { .. }),
            "{err:?}"
        );
        assert_eq!(b.get().unwrap().revision, Some(2));
    }

    #[test]
    fn keys_the_schema_does_not_allow_and_malformed_requests_are_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(dir.path(), schema().keys(["theme"]));
        for bad in [json!({"other": 1}), json!({"": 1}), json!({"a\nb": 1})] {
            assert_eq!(b.patch(&bad, None).unwrap_err().code(), "invalid", "{bad}");
        }
        for not_an_object in [json!([1]), json!("x"), json!(null), json!(3)] {
            assert_eq!(
                b.patch(&not_an_object, None).unwrap_err().code(),
                "invalid",
                "{not_an_object}"
            );
        }
        assert_eq!(b.reset(&[], None).unwrap_err().code(), "invalid");
        assert_eq!(
            b.reset(&["other".into()], None).unwrap_err().code(),
            "invalid"
        );
        assert!(open(dir.path()).get().unwrap().is_none());
    }

    #[test]
    fn null_removes_a_key_and_reset_returns_it_to_the_frontends_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(dir.path(), schema());
        b.patch(&json!({"a": 1, "b": 2, "c": 3}), None).unwrap();
        let after_null = b.patch(&json!({"a": null}), None).unwrap();
        assert!(!values(&after_null).contains_key("a"));
        let after_reset = b
            .reset(&["b".into(), "missing".into()], after_null.revision)
            .unwrap();
        assert_eq!(after_reset.values, json!({"c": 3}));
        assert_eq!(after_reset.revision, after_null.revision.map(|r| r + 1));
        // Resetting nothing that is stored changes nothing and commits no revision.
        let again = b.reset(&["b".into()], None).unwrap();
        assert_eq!(again.revision, after_reset.revision);
    }

    #[test]
    fn reset_cannot_remove_what_validation_requires() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(
            dir.path(),
            schema().validate_with(|c| {
                if c.contains_key("required") {
                    Ok(())
                } else {
                    Err("required is missing".into())
                }
            }),
        );
        b.patch(&json!({"required": true, "x": 1}), None).unwrap();
        assert_eq!(
            b.reset(&["required".into()], None).unwrap_err().code(),
            "validation_failed"
        );
        assert!(b.reset(&["x".into()], None).is_ok());
    }

    #[test]
    fn subscribers_hear_a_commit_only_after_it_is_stored() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(dir.path(), schema());
        let path = doc_path(dir.path());
        let stored_at_notice: Arc<Mutex<Vec<(SettingsChange, u64)>>> = Arc::default();
        let sink = Arc::clone(&stored_at_notice);
        let _sub = b.subscribe(move |change| {
            // A second handle on the same file sees the commit already.
            let revision = Document::open_path(&path, NS)
                .unwrap()
                .get()
                .unwrap()
                .map_or(0, |s| s.revision);
            sink.lock().unwrap().push((change.clone(), revision));
        });
        let saved = b.patch(&json!({"theme": "dark", "n": 1}), None).unwrap();
        let seen = stored_at_notice.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0.keys, ["n", "theme"]);
        assert_eq!(seen[0].0.revision, saved.revision);
        assert_eq!(
            Some(seen[0].1),
            saved.revision,
            "the stored revision when the subscriber ran"
        );
    }

    #[test]
    fn an_unchanged_patch_notifies_nobody_and_commits_no_revision() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(dir.path(), schema());
        b.patch(&json!({"a": 1}), None).unwrap();
        let (seen, _sub) = record(&b);
        let same = b.patch(&json!({"a": 1}), None).unwrap();
        assert_eq!(same.revision, Some(1));
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn an_external_edit_reaches_subscribers_once_and_own_writes_are_not_repeated() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(dir.path(), schema());
        b.patch(&json!({"theme": "light", "keep": 1}), None)
            .unwrap();
        let (seen, _sub) = record(&b);

        // Another process (here a second handle) edits the file.
        open(dir.path())
            .patch(1, &json!({"theme": "dark", "added": true}), None)
            .unwrap();
        let change = b.poll_external().unwrap().expect("an external change");
        assert_eq!(change.keys, ["added", "theme"]);
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_eq!(seen.lock().unwrap()[0], change);
        assert_eq!(b.poll_external().unwrap(), None, "reported once");

        // The bridge's own write is announced by the write, not again by the next poll.
        b.patch(&json!({"keep": 2}), None).unwrap();
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert_eq!(b.poll_external().unwrap(), None);
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn the_first_poll_only_records_a_baseline() {
        let dir = tempfile::tempdir().unwrap();
        open(dir.path()).put(1, json!({"a": 1}), None).unwrap();
        let b = bridge(dir.path(), schema());
        let (seen, _sub) = record(&b);
        assert_eq!(b.poll_external().unwrap(), None);
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn a_write_that_follows_an_external_edit_reports_both_changes() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(dir.path(), schema());
        b.patch(&json!({"a": 1}), None).unwrap();
        let (seen, _sub) = record(&b);
        open(dir.path()).patch(1, &json!({"ext": 1}), None).unwrap();
        b.patch(&json!({"mine": 1}), None).unwrap();
        let all: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .flat_map(|c| c.keys.clone())
            .collect();
        assert!(
            all.contains(&"ext".to_owned()) && all.contains(&"mine".to_owned()),
            "{all:?}"
        );
    }

    #[test]
    fn a_dropped_subscription_stops_notifications() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(dir.path(), schema());
        let (seen, sub) = record(&b);
        b.patch(&json!({"a": 1}), None).unwrap();
        drop(sub);
        b.patch(&json!({"a": 2}), None).unwrap();
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_panicking_subscriber_neither_fails_the_commit_nor_silences_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(dir.path(), schema());
        let _bad = b.subscribe(|_| panic!("subscriber bug"));
        let (seen, _good) = record(&b);
        let saved = b.patch(&json!({"a": 1}), None).expect("the commit stands");
        assert_eq!(saved.revision, Some(1));
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_eq!(b.notify_failures(), 1);
        assert_eq!(open(dir.path()).get().unwrap().unwrap().revision, 1);
    }

    #[test]
    fn a_read_only_bridge_reads_but_refuses_every_mutation() {
        let dir = tempfile::tempdir().unwrap();
        open(dir.path()).put(1, json!({"a": 1}), None).unwrap();
        let before = fs::read(doc_path(dir.path())).unwrap();
        let b = bridge(dir.path(), schema()).read_only(true);
        assert_eq!(b.get().unwrap().revision, Some(1));
        assert!(!b.describe().writable);
        for err in [
            b.patch(&json!({"a": 2}), None).unwrap_err(),
            b.reset(&["a".into()], None).unwrap_err(),
        ] {
            assert_eq!(err.code(), "read_only");
        }
        assert_eq!(fs::read(doc_path(dir.path())).unwrap(), before);
    }

    /// A backend that holds one document and refuses every write, as a read-only volume or store does.
    struct ReadOnlyBackend;

    impl SettingsBackend for ReadOnlyBackend {
        fn load(&self) -> Result<Option<Stored>, StoreError> {
            Ok(None)
        }

        fn patch(
            &self,
            _edit: &mut dyn FnMut(Option<&Stored>) -> Result<Edit, StoreError>,
        ) -> Result<Option<u64>, StoreError> {
            Err(StoreError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "read-only volume C:\\secret\\place",
            )))
        }
    }

    #[test]
    fn a_read_only_backend_is_a_typed_read_only_error_without_the_os_message() {
        let b = SettingsBridge::new(
            Document::with_backend(ReadOnlyBackend, NS).unwrap(),
            schema(),
        );
        assert_eq!(b.get().unwrap().revision, Some(0));
        let err = b.patch(&json!({"a": 1}), None).unwrap_err();
        assert_eq!(err.code(), "read_only");
        let wire = serde_json::to_string(&HostError::from(err)).unwrap();
        assert!(!wire.contains("secret"), "{wire}");
        assert!(!wire.contains("C:"), "{wire}");
    }

    #[test]
    fn a_damaged_settings_file_is_a_storage_error_that_names_no_path() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(doc_path(dir.path()), b"{ not json").unwrap();
        // `Refuse` leaves the file alone and reports it, with the path in the store's own message.
        let options = StoreOptions::new(Schema::new(NS, 1)).on_corrupt(OnCorrupt::Refuse);
        let document = Document::open_path_with(doc_path(dir.path()), &options).unwrap();
        let b = SettingsBridge::new(document, schema());
        let err = b.get().unwrap_err();
        assert_eq!(err.code(), "storage");
        let wire = serde_json::to_string(&HostError::from(err)).unwrap();
        assert!(!wire.contains("settings.json"), "{wire}");
        let temp_name = dir
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(!wire.contains(&temp_name), "{wire}");
        assert_eq!(fs::read(doc_path(dir.path())).unwrap(), b"{ not json");
    }

    #[test]
    fn describe_carries_the_apps_descriptor_limits_and_the_live_revision() {
        let dir = tempfile::tempdir().unwrap();
        let b = bridge(
            dir.path(),
            schema()
                .descriptor(json!({"sections": ["general"]}))
                .max_value_bytes(1000),
        );
        b.patch(&json!({"a": 1}), None).unwrap();
        let d = b.describe();
        assert_eq!(d.schema_version, 1);
        assert_eq!(d.revision, Some(1));
        assert_eq!(d.descriptor, json!({"sections": ["general"]}));
        assert_eq!(d.limits.max_value_bytes, 1000);
        assert!(d.writable);
        assert_eq!(d.refusal, None);
        let wire = serde_json::to_value(&d).unwrap();
        assert_eq!(wire["schemaVersion"], 1);
        assert_eq!(wire["limits"]["maxValueBytes"], 1000);
        assert!(wire.get("refusal").is_none());
    }

    #[test]
    fn the_frontends_schema_version_is_stamped_and_never_downgraded() {
        let dir = tempfile::tempdir().unwrap();
        open(dir.path()).put(1, json!({"a": 1}), None).unwrap();
        let v2 = SettingsBridge::new(open(dir.path()), StaticSchema::new(2));
        v2.patch(&json!({"b": 2}), None).unwrap();
        assert_eq!(open(dir.path()).get().unwrap().unwrap().version, 2);
        // The older build now sees a newer document and refuses it.
        let v1 = bridge(dir.path(), schema());
        assert_eq!(v1.get().unwrap_err().code(), "newer_schema");
    }

    // ---- secrets ------------------------------------------------------------------------------

    #[derive(Default)]
    struct FakeInner {
        present: Mutex<BTreeSet<(String, String)>>,
        calls: AtomicUsize,
        /// What the fake writer was handed. Test-only: the service API has no way to read it back.
        stored: Mutex<Vec<String>>,
        fail_with: Mutex<Option<SecretStoreError>>,
        unavailable: Mutex<bool>,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<FakeInner>);

    impl Fake {
        fn calls(&self) -> usize {
            self.0.calls.load(Ordering::SeqCst)
        }

        fn seed(&self, secret: &SecretRef) {
            self.0
                .present
                .lock()
                .unwrap()
                .insert((secret.service.clone(), secret.account.clone()));
        }

        fn holds(&self, secret: &SecretRef) -> bool {
            self.0
                .present
                .lock()
                .unwrap()
                .contains(&(secret.service.clone(), secret.account.clone()))
        }
    }

    impl SecretStore for Fake {
        fn exists(&self, secret: &SecretRef) -> Result<bool, SecretStoreError> {
            self.0.calls.fetch_add(1, Ordering::SeqCst);
            if *self.0.unavailable.lock().unwrap() {
                return Err(SecretStoreError::Unavailable("keychain locked".into()));
            }
            Ok(self.holds(secret))
        }

        fn delete(&self, secret: &SecretRef) -> Result<(), SecretStoreError> {
            self.0.calls.fetch_add(1, Ordering::SeqCst);
            self.0
                .present
                .lock()
                .unwrap()
                .remove(&(secret.service.clone(), secret.account.clone()));
            Ok(())
        }
    }

    impl SecretWriter for Fake {
        fn store(
            &self,
            secret: &SecretRef,
            value: &SecretValue,
            overwrite: bool,
        ) -> Result<(), SecretStoreError> {
            self.0.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(e) = self.0.fail_with.lock().unwrap().clone() {
                return Err(e);
            }
            if !overwrite && self.holds(secret) {
                return Err(SecretStoreError::AlreadyExists);
            }
            self.seed(secret);
            self.0
                .stored
                .lock()
                .unwrap()
                .push(value.expose().to_owned());
            Ok(())
        }
    }

    fn slot_ref() -> SecretRef {
        SecretRef::new("myapp", "openai")
    }

    fn service(fake: &Fake) -> SecretsService {
        SecretsService::new(fake.clone(), [ApiKeySlot::new(slot_ref()).max_bytes(32)])
            .with_writer(fake.clone())
    }

    fn key(text: &str) -> SecretValue {
        SecretValue::from(text.to_owned())
    }

    const SECRET: &str = "sk-live-0123456789abcdef";

    #[test]
    fn only_declared_slots_can_be_probed_set_or_cleared() {
        let fake = Fake::default();
        let svc = service(&fake);
        let other = SecretRef::new("myapp", "somebody-elses-token");
        assert_eq!(
            svc.presence(&[slot_ref(), other.clone()]),
            Err(SecretsError::SlotNotDeclared)
        );
        assert_eq!(svc.clear(&other), Err(SecretsError::SlotNotDeclared));
        assert_eq!(
            svc.set(&other, &key(SECRET), WriteIntent::Replace),
            Err(SecretsError::SlotNotDeclared)
        );
        // A near-miss is not the slot.
        let near = SecretRef::new("myapp", "OPENAI");
        assert_eq!(svc.clear(&near), Err(SecretsError::SlotNotDeclared));
        assert_eq!(fake.calls(), 0, "the store was never reached");
    }

    #[test]
    fn presence_reports_present_absent_and_unknown_never_a_value() {
        let fake = Fake::default();
        let svc = service(&fake);
        assert_eq!(
            svc.presence(&[slot_ref()]).unwrap(),
            [SecretPresence::Absent]
        );
        fake.seed(&slot_ref());
        assert_eq!(
            svc.presence(&[slot_ref()]).unwrap(),
            [SecretPresence::Present]
        );
        *fake.0.unavailable.lock().unwrap() = true;
        assert_eq!(
            svc.presence(&[slot_ref()]).unwrap(),
            [SecretPresence::Unknown]
        );
        let wire = serde_json::to_value(svc.presence(&[slot_ref()]).unwrap()).unwrap();
        assert_eq!(wire, json!(["unknown"]));
    }

    #[test]
    fn set_states_its_intent_create_refuses_to_replace_and_replace_overwrites() {
        let fake = Fake::default();
        let svc = service(&fake);
        svc.set(&slot_ref(), &key(SECRET), WriteIntent::Create)
            .unwrap();
        assert!(fake.holds(&slot_ref()));
        assert_eq!(
            svc.set(&slot_ref(), &key("another-key"), WriteIntent::Create),
            Err(SecretsError::Exists)
        );
        svc.set(&slot_ref(), &key("another-key"), WriteIntent::Replace)
            .unwrap();
        assert_eq!(
            fake.0.stored.lock().unwrap().as_slice(),
            [SECRET, "another-key"]
        );
        // The intent has no default: a request without one does not parse.
        assert!(serde_json::from_value::<WriteIntent>(json!("overwrite")).is_err());
        assert_eq!(
            serde_json::from_value::<WriteIntent>(json!("replace")).unwrap(),
            WriteIntent::Replace
        );
    }

    #[test]
    fn a_bad_value_never_reaches_the_writer() {
        let fake = Fake::default();
        let svc = service(&fake);
        let too_long = "k".repeat(33);
        for bad in [
            "",
            too_long.as_str(),
            "line\nbreak",
            "tab\tbed",
            "nul\0byte",
        ] {
            let r = svc.set(&slot_ref(), &key(bad), WriteIntent::Replace);
            assert!(
                matches!(r, Err(SecretsError::BadValue(_))),
                "{bad:?}: {r:?}"
            );
        }
        assert_eq!(fake.calls(), 0);
        assert!(svc
            .set(&slot_ref(), &key(&"k".repeat(32)), WriteIntent::Replace)
            .is_ok());
    }

    #[test]
    fn clear_removes_a_declared_slot_and_is_idempotent() {
        let fake = Fake::default();
        let svc = service(&fake);
        fake.seed(&slot_ref());
        svc.clear(&slot_ref()).unwrap();
        assert!(!fake.holds(&slot_ref()));
        svc.clear(&slot_ref()).unwrap();
    }

    #[test]
    fn set_is_unavailable_without_a_writer() {
        let fake = Fake::default();
        let svc = SecretsService::new(fake.clone(), [ApiKeySlot::new(slot_ref())]);
        assert_eq!(
            svc.set(&slot_ref(), &key(SECRET), WriteIntent::Replace),
            Err(SecretsError::WriteUnavailable)
        );
        // Presence and clear still work.
        assert!(svc.presence(&[slot_ref()]).is_ok());
        assert_eq!(
            HostError::from(SecretsError::WriteUnavailable).code,
            "unsupported"
        );
    }

    #[test]
    fn nothing_a_secrets_call_answers_carries_the_secret_not_even_a_store_error() {
        let fake = Fake::default();
        let svc = service(&fake);
        let mut answers: Vec<String> = Vec::new();
        let mut push = |label: &str, text: String| answers.push(format!("{label}: {text}"));

        push(
            "set ok",
            format!(
                "{:?}",
                svc.set(&slot_ref(), &key(SECRET), WriteIntent::Create)
            ),
        );
        push(
            "set exists",
            format!(
                "{:?}",
                svc.set(&slot_ref(), &key(SECRET), WriteIntent::Create)
            ),
        );
        let exists_again = svc
            .set(&slot_ref(), &key(SECRET), WriteIntent::Create)
            .map_err(HostError::from);
        push(
            "set exists wire",
            serde_json::to_string(&exists_again).unwrap(),
        );
        push(
            "presence",
            serde_json::to_string(&svc.presence(&[slot_ref()]).unwrap()).unwrap(),
        );
        push("clear", format!("{:?}", svc.clear(&slot_ref())));

        // A writer that puts the secret into its own error text: the renderer never sees it.
        *fake.0.fail_with.lock().unwrap() = Some(SecretStoreError::Failed(format!(
            "write of {SECRET} failed"
        )));
        let failed = svc
            .set(&slot_ref(), &key(SECRET), WriteIntent::Replace)
            .unwrap_err();
        assert_eq!(failed, SecretsError::StoreFailed);
        push(
            "store failure wire",
            serde_json::to_string(&HostError::from(failed)).unwrap(),
        );
        *fake.0.fail_with.lock().unwrap() = Some(SecretStoreError::Unavailable(format!(
            "locked while writing {SECRET}"
        )));
        let unavailable = svc
            .set(&slot_ref(), &key(SECRET), WriteIntent::Replace)
            .unwrap_err();
        assert_eq!(unavailable, SecretsError::StoreUnavailable);
        push(
            "store unavailable wire",
            serde_json::to_string(&HostError::from(unavailable)).unwrap(),
        );
        push("value debug", format!("{:?}", key(SECRET)));

        for answer in &answers {
            assert!(!answer.contains(SECRET), "{answer}");
            assert!(!answer.contains("write of"), "{answer}");
            assert!(!answer.contains("locked while"), "{answer}");
        }
    }

    // ---- the caller policy in front of both ---------------------------------------------------

    struct Rig {
        host: HostServices,
        fake: Fake,
    }

    fn rig(settings_labels: &[&str], secrets_labels: &[&str]) -> (Rig, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        let host = HostServices::builder()
            .settings(
                SettingsHostService::new(bridge(dir.path(), schema())),
                ServiceTrust::for_labels(settings_labels.iter().copied()),
            )
            .secrets(
                service(&fake),
                ServiceTrust::for_labels(secrets_labels.iter().copied()),
            )
            .build()
            .unwrap();
        (Rig { host, fake }, dir)
    }

    struct Caller {
        label: String,
        content: Vec<String>,
        url: Option<tauri::Url>,
        nav: NavPolicy,
    }

    impl Caller {
        fn new(label: &str, url: &str) -> Self {
            Self {
                label: label.into(),
                content: Vec::new(),
                url: Some(tauri::Url::parse(url).unwrap()),
                nav: NavPolicy::default(),
            }
        }

        fn content_window(mut self) -> Self {
            self.content.push(self.label.clone());
            self
        }

        fn facts(&self) -> CallerFacts<'_> {
            CallerFacts {
                label: &self.label,
                is_app_window: true,
                content_labels: &self.content,
                url: self.url.as_ref(),
                nav: &self.nav,
            }
        }
    }

    const APP_PAGE: &str = "tauri://localhost/settings.html";

    #[test]
    fn the_trusted_settings_window_reaches_settings_and_secrets() {
        let (rig, _dir) = rig(&["settings"], &["settings"]);
        let caller = Caller::new("settings", APP_PAGE);
        for action in ["describe", "get", "patch", "reset", "subscribe"] {
            assert!(
                settings_for(&rig.host, action, &caller.facts()).is_ok(),
                "{action}"
            );
        }
        for action in ["presence", "set", "clear"] {
            assert!(
                secrets_for(&rig.host, action, &caller.facts()).is_ok(),
                "{action}"
            );
        }
    }

    #[test]
    fn a_content_window_is_refused_for_every_settings_and_secrets_action() {
        let (rig, _dir) = rig(&["settings", "html-content"], &["settings", "html-content"]);
        // The content webview's label is even listed as trusted: the shell's content registry wins.
        let hostile = Caller::new("html-content", APP_PAGE).content_window();
        for action in ["describe", "get", "patch", "reset", "subscribe"] {
            let e = settings_for(&rig.host, action, &hostile.facts())
                .err()
                .expect(action);
            assert_eq!(e.code, "permission_denied", "{action}");
        }
        for action in ["presence", "set", "clear"] {
            let e = secrets_for(&rig.host, action, &hostile.facts())
                .err()
                .expect(action);
            assert_eq!(e.code, "permission_denied", "{action}");
        }
        assert_eq!(rig.fake.calls(), 0);
    }

    #[test]
    fn a_content_origin_page_in_any_window_is_refused() {
        let (rig, _dir) = rig(&["settings"], &["settings"]);
        for page in [
            "https://evil.example/",
            "http://tauri.localhost.evil.test/",
            "about:blank",
            "blob:https://evil.example/1",
            "data:text/html,<p>x</p>",
            "file:///C:/Users/me/page.html",
        ] {
            let hostile = Caller::new("settings", page);
            assert!(
                settings_for(&rig.host, "patch", &hostile.facts()).is_err(),
                "{page}"
            );
            assert!(
                secrets_for(&rig.host, "set", &hostile.facts()).is_err(),
                "{page}"
            );
            assert!(
                secrets_for(&rig.host, "clear", &hostile.facts()).is_err(),
                "{page}"
            );
        }
        let mut unreadable = Caller::new("settings", APP_PAGE);
        unreadable.url = None;
        assert!(secrets_for(&rig.host, "set", &unreadable.facts()).is_err());
    }

    #[test]
    fn another_app_window_is_not_trusted_just_for_being_the_apps() {
        let (rig, _dir) = rig(&["settings"], &["settings"]);
        let main = Caller::new("main", "tauri://localhost/");
        assert!(settings_for(&rig.host, "get", &main.facts()).is_err());
        assert!(secrets_for(&rig.host, "presence", &main.facts()).is_err());
    }

    #[test]
    fn a_window_that_is_not_an_app_webview_is_refused_before_the_service_rules() {
        let (rig, _dir) = rig(&["settings"], &["settings"]);
        let mut child = Caller::new("settings", APP_PAGE);
        let mut facts = child.facts();
        facts.is_app_window = false;
        assert!(settings_for(&rig.host, "get", &facts).is_err());
        child.label = "other".into();
        assert!(secrets_for(&rig.host, "set", &child.facts()).is_err());
    }

    #[test]
    fn a_secret_is_written_only_from_a_caller_the_settings_service_also_trusts() {
        // "keys" is trusted for secrets alone, "settings" for both.
        let (rig, _dir) = rig(&["settings"], &["settings", "keys"]);
        let keys = Caller::new("keys", APP_PAGE);
        assert!(secrets_for(&rig.host, "presence", &keys.facts()).is_ok());
        assert!(secrets_for(&rig.host, "clear", &keys.facts()).is_ok());
        let refused = secrets_for(&rig.host, "set", &keys.facts())
            .err()
            .expect("set refused");
        assert_eq!(refused.code, "permission_denied");
        let settings = Caller::new("settings", APP_PAGE);
        assert!(secrets_for(&rig.host, "set", &settings.facts()).is_ok());
    }

    #[test]
    fn a_secret_set_is_refused_when_no_settings_service_is_registered() {
        let fake = Fake::default();
        let host = HostServices::builder()
            .secrets(service(&fake), ServiceTrust::for_labels(["settings"]))
            .build()
            .unwrap();
        let caller = Caller::new("settings", APP_PAGE);
        assert!(secrets_for(&host, "set", &caller.facts()).is_err());
        assert!(secrets_for(&host, "presence", &caller.facts()).is_ok());
    }

    #[test]
    fn enabled_actions_narrow_what_a_trusted_window_may_do() {
        let dir = tempfile::tempdir().unwrap();
        let host = HostServices::builder()
            .settings(
                SettingsHostService::new(bridge(dir.path(), schema())),
                ServiceTrust::for_labels(["settings"]).with_actions(["describe", "get"]),
            )
            .build()
            .unwrap();
        let caller = Caller::new("settings", APP_PAGE);
        assert!(settings_for(&host, "get", &caller.facts()).is_ok());
        assert!(settings_for(&host, "patch", &caller.facts()).is_err());
    }

    #[test]
    fn services_the_app_never_registered_refuse_every_caller() {
        let (rig, _dir) = rig(&["settings"], &["settings"]);
        let caller = Caller::new("settings", APP_PAGE);
        for id in [
            ServiceId::LICENSE,
            ServiceId::UPDATE,
            ServiceId::MODELS,
            ServiceId::CRASH,
        ] {
            let e = rig
                .host
                .service_for::<u8>(id, "any", &caller.facts())
                .expect_err("refused");
            assert_eq!(e.code, "permission_denied", "{id}");
        }
    }

    // ---- canonical preparation, through the real bridge and CAS-backed document ---------------

    type JsonMap = serde_json::Map<String, Value>;
    /// `(current, incoming) -> prepared`, or the refusal reason.
    type PrepareFn = Box<dyn Fn(&JsonMap, &JsonMap) -> Result<JsonMap, String> + Send + Sync>;

    struct PreparingSchema {
        prepare: PrepareFn,
        value_limit: usize,
        document_limit: usize,
    }

    impl SettingsSchema for PreparingSchema {
        fn schema_version(&self) -> u32 {
            1
        }

        fn max_value_bytes(&self) -> usize {
            self.value_limit
        }

        fn max_document_bytes(&self) -> usize {
            self.document_limit
        }

        fn prepare_patch(
            &self,
            current: &serde_json::Map<String, Value>,
            patch: &serde_json::Map<String, Value>,
        ) -> Result<serde_json::Map<String, Value>, String> {
            (self.prepare)(current, patch)
        }

        fn validate(&self, candidate: &serde_json::Map<String, Value>) -> Result<(), String> {
            if candidate.contains_key("raw") {
                Err("raw value was not canonicalized".into())
            } else {
                Ok(())
            }
        }
    }

    fn preparing(
        prepare: impl Fn(
                &serde_json::Map<String, Value>,
                &serde_json::Map<String, Value>,
            ) -> Result<serde_json::Map<String, Value>, String>
            + Send
            + Sync
            + 'static,
    ) -> PreparingSchema {
        PreparingSchema {
            prepare: Box::new(prepare),
            value_limit: 64 * 1024,
            document_limit: 1024 * 1024,
        }
    }

    #[test]
    fn canonical_candidate_is_validated_committed_returned_and_notified() {
        let dir = tempfile::tempdir().unwrap();
        open(dir.path())
            .put(1, json!({"remove": true, "keep": 3}), None)
            .unwrap();
        let b = SettingsBridge::new(
            open(dir.path()),
            preparing(|current, patch| {
                let mut next = current.clone();
                next.remove("remove");
                next.insert(
                    "canonical".into(),
                    json!(patch["raw"].as_str().unwrap().trim()),
                );
                Ok(next)
            }),
        );
        b.get().unwrap();
        let (seen, _sub) = record(&b);
        let saved = b.patch(&json!({"raw": "  normalized  "}), Some(1)).unwrap();
        assert_eq!(saved.values, json!({"keep": 3, "canonical": "normalized"}));
        assert_eq!(b.get().unwrap(), saved);
        assert_eq!(open(dir.path()).get().unwrap().unwrap().value, saved.values);
        assert_eq!(seen.lock().unwrap()[0].keys, ["canonical", "remove"]);
        assert_eq!(seen.lock().unwrap()[0].revision, saved.revision);
    }

    #[test]
    fn stale_revision_never_prepares_or_writes() {
        let dir = tempfile::tempdir().unwrap();
        open(dir.path()).put(1, json!({"keep": 1}), None).unwrap();
        let before = fs::read(doc_path(dir.path())).unwrap();
        let b = SettingsBridge::new(
            open(dir.path()),
            preparing(|_, _| panic!("stale patch prepared")),
        );
        assert!(matches!(
            b.patch(&json!({"raw": 1}), Some(0)),
            Err(SettingsError::Conflict { .. })
        ));
        assert_eq!(fs::read(doc_path(dir.path())).unwrap(), before);
    }

    #[test]
    fn canonical_preparation_retries_from_fresh_base_after_cas_loss() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let b = SettingsBridge::new(
            open(dir.path()),
            preparing(move |current, _| {
                let call = count.fetch_add(1, Ordering::SeqCst);
                if call == 0 {
                    open(&path).put(1, json!({"external": 7}), None).unwrap();
                } else {
                    assert_eq!(current["external"], 7);
                }
                let mut next = current.clone();
                next.insert(
                    "canonical".into(),
                    json!(current.get("external").and_then(Value::as_u64).unwrap_or(0) + 1),
                );
                Ok(next)
            }),
        );
        let saved = b.patch(&json!({"raw": true}), None).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(saved.values, json!({"external": 7, "canonical": 8}));
        assert_eq!(saved.revision, Some(2));
    }

    #[test]
    fn preparation_refusal_and_canonical_limits_write_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut schemas = vec![
            preparing(|_, _| Err("invalid canonical settings".into())),
            preparing(|_, _| {
                Ok(json!({"canonical": "expanded"})
                    .as_object()
                    .unwrap()
                    .clone())
            }),
            preparing(|_, _| {
                Ok(json!({"canonical": "expanded"})
                    .as_object()
                    .unwrap()
                    .clone())
            }),
        ];
        schemas[1].value_limit = 4;
        schemas[2].document_limit = 4;
        for (schema, code) in
            schemas
                .into_iter()
                .zip(["validation_failed", "value_too_large", "document_too_large"])
        {
            let b = SettingsBridge::new(open(dir.path()), schema);
            assert_eq!(b.patch(&json!({"x": 1}), None).unwrap_err().code(), code);
            assert!(!doc_path(dir.path()).exists());
        }
    }
}
