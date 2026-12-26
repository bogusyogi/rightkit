//! The seam between the mail engine and the app that hosts it: everything that names the product,
//! and the values only the app crate can expand at compile time. One app per process, as
//! `rightkit-mail-store` already assumes. [`install`] comes first in every process.

use std::sync::OnceLock;

use rightkit_roots::mode::AppId;

use crate::ai::AiAction;
use crate::build_info::BuildInfo;

#[derive(Clone, Copy)]
pub struct MailIdentity {
    pub app: AppId,
    pub product_name: &'static str,
    pub app_version: &'static str,
    pub bundle_id: &'static str,
    pub mac_team_id: &'static str,
    pub shell_exe_stem: &'static str,
    pub core_exe_stem: &'static str,
    pub log_prefix: &'static str,
    /// Where 0.1.x kept the database; it is copied into `app`'s folder once (`data_move`).
    pub previous_app: Option<AppId>,
    /// The single-instance id 0.1.x holds while it runs.
    pub legacy_instance_id: Option<&'static str>,
}

#[derive(Clone, Copy)]
pub struct CredentialNames {
    pub keychain_service: &'static str,
    /// Stripped from the account name on Windows.
    pub name_prefix: &'static str,
    pub windows_prefix: &'static str,
    pub db_key: &'static str,
    /// Keeps the previous database key after a key change.
    pub db_key_recovery: &'static str,
    /// Where 0.1.x staged a new database key.
    pub db_key_legacy_pending: &'static str,
    pub app_lock_enabled: &'static str,
    pub device_id: &'static str,
    /// Plus the account id.
    pub oauth_prefix: &'static str,
    /// Plus the provider.
    pub translate_prefix: &'static str,
    pub ai_key: &'static str,
    pub agent_keychain_service: &'static str,
    pub agent_key: &'static str,
    pub agent_key_windows_account: &'static str,
}

#[derive(Clone, Copy)]
pub struct ServiceNames {
    pub ui_service: &'static str,
    pub shell_label: &'static str,
    pub core_label: &'static str,
    pub agent_service: &'static str,
    pub agent_caller: &'static str,
    pub agent_owner: &'static str,
}

/// Names relative to the resolved data folder.
#[derive(Clone, Copy)]
pub struct DataFiles {
    /// Must equal `"<app id>.sqlite"`.
    pub database: &'static str,
    pub diagnostics_log: &'static str,
    pub startup_log: &'static str,
    pub telemetry_log: &'static str,
    pub crash_dir: &'static str,
    pub image_cache: &'static str,
    pub license_dir: &'static str,
    pub locks_dir: &'static str,
    pub device_lock_file: &'static str,
    /// Image cache key of the "tracker blocked" placeholder.
    pub image_placeholder_key: &'static str,
}

#[derive(Clone, Copy)]
pub struct EventNames {
    pub sync_started: &'static str,
    pub sync_complete: &'static str,
    pub sync_failed: &'static str,
    pub threads_invalidated: &'static str,
    pub service_degraded: &'static str,
    pub approval_pending: &'static str,
    pub lock_changed: &'static str,
    pub model_install_progress: &'static str,
}

/// An empty `Listed` is an install error.
#[derive(Clone, Copy)]
pub enum Revocations {
    NoneDeclared,
    Listed(&'static [&'static str]),
}

#[derive(Clone, Copy)]
pub struct LicencePolicy {
    pub app_key: &'static str,
    pub revocations: Revocations,
    /// How many accounts can be connected without Pro; `None` is no limit.
    pub free_accounts: Option<usize>,
}

/// The build-time Google client. No `Debug`: it holds the secret.
#[derive(Clone, Copy)]
pub struct GoogleClient {
    pub id: Option<&'static str>,
    pub secret: Option<&'static str>,
}

#[derive(Clone, Copy)]
pub struct AiConfig {
    pub default_base_url: &'static str,
    pub default_model: &'static str,
    pub prompt: fn(AiAction) -> &'static str,
}

impl AiConfig {
    /// The OpenAI defaults, as mail-ui's `AI_DEFAULTS` shows them.
    pub const OPENAI_BASE_URL: &'static str = "https://api.openai.com/v1";
    pub const OPENAI_MODEL: &'static str = "gpt-4o-mini";
}

/// Messages that name the product.
#[derive(Clone, Copy)]
pub struct MailLabels {
    pub locked: &'static str,
    pub pro_required: &'static str,
    pub engine_restarting: &'static str,
    pub engine_stopped: &'static str,
}

#[derive(Clone, Copy)]
pub struct MailHostConfig {
    pub identity: MailIdentity,
    pub credentials: CredentialNames,
    pub services: ServiceNames,
    pub files: DataFiles,
    pub events: EventNames,
    pub licence: LicencePolicy,
    pub google: GoogleClient,
    pub ai: AiConfig,
    pub labels: MailLabels,
    pub build: fn() -> BuildInfo,
    pub image_scheme: &'static str,
    pub image_user_agent: &'static str,
    pub embed_model_base_url: Option<&'static str>,
    /// Log key fragments redacted on top of the suite's.
    pub extra_redacted_keys: &'static [&'static str],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostConfigError {
    NotInstalled,
    DatabaseName,
    EmptyRevocationList,
}

impl std::fmt::Display for HostConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            HostConfigError::NotInstalled => "no mail host is installed",
            HostConfigError::DatabaseName => "the database file name does not match the app id",
            HostConfigError::EmptyRevocationList => "the revocation list is empty",
        })
    }
}

impl std::error::Error for HostConfigError {}

static HOST: OnceLock<MailHostConfig> = OnceLock::new();

/// Validate and store the config and register the mail-store host. First call in every process;
/// a second call is a no-op.
pub fn install(config: MailHostConfig) -> Result<(), HostConfigError> {
    if config.files.database != format!("{}.sqlite", config.identity.app.id()) {
        return Err(HostConfigError::DatabaseName);
    }
    if matches!(config.licence.revocations, Revocations::Listed(ids) if ids.is_empty()) {
        return Err(HostConfigError::EmptyRevocationList);
    }
    // The first config stays. The store registration runs once, whoever touched `host` first.
    HOST.get_or_init(|| config);
    crate::store_host::install();
    Ok(())
}

/// The installed config. Every process installs it before anything else runs. There is no
/// default: a guessed host would open another data folder or credential item, so a process
/// that skipped [`install`] ends here.
pub fn host() -> &'static MailHostConfig {
    match HOST.get() {
        Some(config) => config,
        None => {
            eprintln!("no mail host is installed (host::install)");
            std::process::abort();
        }
    }
}

/// Install the panic hook for this process. Never panics before [`install`].
pub fn install_crash_hook(kind: rightkit_crash::ProcessKind) -> Result<(), HostConfigError> {
    HOST.get().ok_or(HostConfigError::NotInstalled)?;
    crate::crash::install(kind);
    Ok(())
}
