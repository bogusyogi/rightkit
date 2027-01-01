//! The names an installed app owns. The crates of the ingestion engine name no product: the app
//! supplies one [`IngestHostConfig`] and every process installs it first.
//!
//! Except for [`IngestText`], these values are an installed app's data. Changing one looks like a lost library, key, licence
//! or sync zone.

use std::sync::OnceLock;

pub use crate::text::{
    AccountText, AddText, CliText, DocumentText, EngineText, FileText, JobText, LicenceText,
    QueueText, SyncText,
};
pub use rightkit_media_fetch::text::FetchText;

/// The CloudKit names both ends of the sync share. The phone app declares the same ones.
#[derive(Debug, Clone, Copy)]
pub struct CloudNames {
    pub container: &'static str,
    pub zone: &'static str,
    pub subscription: &'static str,
    /// The on/off and device identity file in the sync folder.
    pub settings_file: &'static str,
    /// The key of the job-request state inside the sync ledger's `extras`.
    pub requests_extras_key: &'static str,
    /// The device name this computer publishes when it has none of its own.
    pub default_device_name: &'static str,
}

/// The licence identity both processes must agree on to open the same record.
#[derive(Debug, Clone, Copy)]
pub struct LicenceNames {
    /// The key the licence service matches and every token is minted for.
    pub app_key: &'static str,
    /// The brand host the licence client calls (HTTPS only).
    pub host: &'static str,
    /// The credential-store service that holds the licence record and the device id.
    pub credential_service: &'static str,
    /// The account that holds the device id in that service.
    pub device_account: &'static str,
    /// The argument with which the engine asks the app's own executable for its entitlements. Empty:
    /// the app has no paid features, so nobody is asked and everything is open.
    pub entitlements_arg: &'static str,
}

/// The sentences the user reads, in the app's words. A `{name}` in a field's description is a mark the
/// app puts where the value goes.
#[derive(Debug, Clone, Copy)]
pub struct IngestText {
    /// A phone's request on this computer, by the job's stage.
    pub stage_queued: &'static str,
    pub stage_detecting: &'static str,
    pub stage_downloading: &'static str,
    pub stage_fetched: &'static str,
    pub stage_transcribing: &'static str,
    pub stage_writing: &'static str,
    pub stage_done: &'static str,
    pub stage_failed: &'static str,
    pub stage_cancelled: &'static str,
    /// Sync waits because another iCloud account is signed in.
    pub sync_account_changed: &'static str,
    pub sign_in_needs_pro: &'static str,
    pub cookie_import_needs_pro: &'static str,
    pub transcribe_saved_needs_pro: &'static str,
    pub timed_formats_need_pro: &'static str,
    /// The file a download replaces is open in another program.
    pub existing_file_in_use: &'static str,
    /// No speech service runs on this computer.
    pub speech_unavailable: &'static str,
    /// The speech service failed; `{error}` is its error.
    pub speech_failed: &'static str,
    /// The folder the speech service shares was not found; `{error}` is the reason.
    pub speech_folder_unavailable: &'static str,
    /// The stage line while speech waits or runs; `{position}` is the place in the queue.
    pub speech_starting: &'static str,
    pub speech_paused_for_dictation: &'static str,
    pub speech_loading_model: &'static str,
    pub speech_waiting: &'static str,
    pub speech_running: &'static str,
    /// No browser that can hold a sign-in was found.
    pub no_sign_in_browser: &'static str,
    /// A second submit of an active link; `{input}` is the link.
    pub already_queued: &'static str,
    pub update_needs_pro: &'static str,
    /// An install without a check before it.
    pub update_not_checked: &'static str,
    /// An install of an update that a later check replaced.
    pub update_check_stale: &'static str,
    /// The sentences of the media downloads.
    pub fetch: FetchText,
    pub engine: EngineText,
    pub sync: SyncText,
    pub files: FileText,
    pub documents: DocumentText,
    pub cli: CliText,
    pub jobs: JobText,
    pub queue: QueueText,
    pub accounts: AccountText,
    pub add: AddText,
    pub licence: LicenceText,
}

impl IngestText {
    /// Every sentence is its own field name: for tests and checks, which have no app.
    pub const FIELD_NAMES: Self = Self {
        stage_queued: "stage_queued",
        stage_detecting: "stage_detecting",
        stage_downloading: "stage_downloading",
        stage_fetched: "stage_fetched",
        stage_transcribing: "stage_transcribing",
        stage_writing: "stage_writing",
        stage_done: "stage_done",
        stage_failed: "stage_failed",
        stage_cancelled: "stage_cancelled",
        sync_account_changed: "sync_account_changed",
        sign_in_needs_pro: "sign_in_needs_pro",
        cookie_import_needs_pro: "cookie_import_needs_pro",
        transcribe_saved_needs_pro: "transcribe_saved_needs_pro",
        timed_formats_need_pro: "timed_formats_need_pro",
        existing_file_in_use: "existing_file_in_use",
        speech_unavailable: "speech_unavailable",
        speech_failed: "speech_failed: {error}",
        speech_folder_unavailable: "speech_folder_unavailable: {error}",
        speech_starting: "speech_starting",
        speech_paused_for_dictation: "speech_paused_for_dictation: {position}",
        speech_loading_model: "speech_loading_model",
        speech_waiting: "speech_waiting: {position}",
        speech_running: "speech_running",
        no_sign_in_browser: "no_sign_in_browser",
        already_queued: "already_queued: {input}",
        update_needs_pro: "update_needs_pro",
        update_not_checked: "update_not_checked",
        update_check_stale: "update_check_stale",
        fetch: FetchText::FIELD_NAMES,
        engine: EngineText::FIELD_NAMES,
        sync: SyncText::FIELD_NAMES,
        files: FileText::FIELD_NAMES,
        documents: DocumentText::FIELD_NAMES,
        cli: CliText::FIELD_NAMES,
        jobs: JobText::FIELD_NAMES,
        queue: QueueText::FIELD_NAMES,
        accounts: AccountText::FIELD_NAMES,
        add: AddText::FIELD_NAMES,
        licence: LicenceText::FIELD_NAMES,
    };
}

#[derive(Debug, Clone, Copy)]
pub struct IngestHostConfig {
    /// The name shown to the user in messages.
    pub product: &'static str,
    /// The folder in the user's data directory that holds settings, history and logs.
    pub data_folder: &'static str,
    /// The engine's name in its `hello` frame, its log family and its stderr prefix.
    pub engine_name: &'static str,
    /// The version of the app's engine binary, reported in `hello` and in crash reports: not this
    /// crate's.
    pub engine_version: &'static str,
    /// The release version of the app, shown by its health report.
    pub app_version: &'static str,
    /// The file name of the app's desktop executable, without a suffix.
    pub app_binary: &'static str,
    /// The marker file that records the browser kind inside a sign-in profile.
    pub browser_marker: &'static str,
    /// The user agent of the app's plain HTTP requests.
    pub user_agent: &'static str,
    /// The environment variable that overrides the bundled TLS client library.
    pub tls_client_env: &'static str,
    pub licence: LicenceNames,
    pub cloud: CloudNames,
    pub text: IngestText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostConfigError {
    /// A name is empty.
    EmptyName(&'static str),
    /// The data folder or a file name holds a path separator.
    NotAFileName(&'static str),
}

impl std::fmt::Display for HostConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName(field) => write!(f, "the ingest host config has no {field}"),
            Self::NotAFileName(field) => {
                write!(
                    f,
                    "the ingest host config's {field} is not a plain file name"
                )
            }
        }
    }
}

impl std::error::Error for HostConfigError {}

/// The release version a `package.json` states, else `fallback`: for an app whose release version is its
/// package's and not a crate's. The text is kept for the life of the process, as [`IngestHostConfig`] needs.
pub fn package_version(package_json: &str, fallback: &'static str) -> &'static str {
    serde_json::from_str::<serde_json::Value>(package_json)
        .ok()
        .and_then(|package| package.get("version")?.as_str().map(str::to_owned))
        .map_or(fallback, |version| Box::leak(version.into_boxed_str()))
}

static HOST: OnceLock<IngestHostConfig> = OnceLock::new();

/// Validate and store the config. First call in every process; the first config stays.
pub fn install(config: IngestHostConfig) -> Result<(), HostConfigError> {
    for (field, value) in [
        ("product", config.product),
        ("engine_name", config.engine_name),
        ("licence.app_key", config.licence.app_key),
        ("licence.host", config.licence.host),
        (
            "licence.credential_service",
            config.licence.credential_service,
        ),
        ("licence.device_account", config.licence.device_account),
        ("cloud.container", config.cloud.container),
        ("cloud.zone", config.cloud.zone),
        ("cloud.subscription", config.cloud.subscription),
        (
            "cloud.requests_extras_key",
            config.cloud.requests_extras_key,
        ),
    ] {
        if value.is_empty() {
            return Err(HostConfigError::EmptyName(field));
        }
    }
    for (field, value) in [
        ("data_folder", config.data_folder),
        ("app_binary", config.app_binary),
        ("browser_marker", config.browser_marker),
        ("cloud.settings_file", config.cloud.settings_file),
    ] {
        if value.is_empty() || value.contains(['/', '\\']) || value == "." || value == ".." {
            return Err(HostConfigError::NotAFileName(field));
        }
    }
    HOST.get_or_init(|| config);
    Ok(())
}

/// The installed config. There is no default: a guessed one would open another data folder or
/// credential item, so a process that skipped [`install`] ends here.
pub fn host() -> &'static IngestHostConfig {
    match HOST.get() {
        Some(config) => config,
        None => {
            eprintln!("no ingest host is installed (host::install)");
            std::process::abort();
        }
    }
}

#[cfg(test)]
mod version_tests {
    use super::package_version;

    #[test]
    fn the_stated_version_wins_over_the_fallback() {
        assert_eq!(package_version(r#"{"version":"2.1.0"}"#, "0.0.1"), "2.1.0");
        assert_eq!(package_version(r#"{"name":"x"}"#, "0.0.1"), "0.0.1");
        assert_eq!(package_version("not json", "0.0.1"), "0.0.1");
    }
}
