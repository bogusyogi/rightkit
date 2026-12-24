//! The updater, renderer logs and host services, and the hold on the shell's own link routes.

use std::time::Duration;

use rightkit_license::{
    LicenseClient, LicenseRequirement, UpdateAuthConfig, UpdateAuthError, UpdateAuthProvider,
};
use rightkit_tauri_shell::host::{CrashHostService, HostServices, ServiceTrust};
use rightkit_tauri_shell::logs_commands::{LogsConfig, NamedLog};
use rightkit_tauri_shell::update::{
    LicenseAuthority, TauriUpdateConfig, TauriUpdateTransport, UpdateHost, UpdatePolicy,
};
use tauri::AppHandle;

use super::{desktop, legal, settings, ShellConfig};

/// Whole-download deadline of the native updater (it is also the check's timeout).
const UPDATE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// Where updates are checked and downloaded. A check host and an artifact host MUST differ: the
/// provider reads a host in both lists as a check and would send the activation token to the
/// artifact.
pub struct UpdateConfig {
    /// The product key of the RightKit update policy.
    pub product: &'static str,
    /// Where the update manifest is checked. The check carries the activation token for a licensed
    /// install.
    pub check_hosts: &'static [&'static str],
    /// Where artifacts are served from.
    pub artifact_hosts: &'static [&'static str],
    /// The app's path on the artifact hosts.
    pub artifact_prefix: &'static str,
}

/// Fixed hosts, exact Pro for any request that carries a credential. A patch takes the public
/// route and needs no licence.
fn update_auth_config(updates: &UpdateConfig) -> Result<UpdateAuthConfig, UpdateAuthError> {
    let owned =
        |hosts: &[&str]| -> Vec<String> { hosts.iter().map(|host| (*host).to_string()).collect() };
    Ok(UpdateAuthConfig::new(
        owned(updates.check_hosts),
        owned(updates.artifact_hosts),
        updates.artifact_prefix,
    )?
    .with_requirement(LicenseRequirement::pro()))
}

/// Where the native updater reads its endpoint and verification key: the one `plugins.updater` block
/// of tauri.conf.json that the updater plugin itself uses, so there is no second copy to drift.
fn updater_config(app: &AppHandle) -> Result<TauriUpdateConfig, String> {
    let updater = app
        .config()
        .plugins
        .0
        .get("updater")
        .ok_or("tauri.conf.json has no plugins.updater block")?;
    let endpoint = updater["endpoints"][0]
        .as_str()
        .ok_or("plugins.updater.endpoints[0] is missing")?;
    let public_key = updater["pubkey"]
        .as_str()
        .ok_or("plugins.updater.pubkey is missing")?;
    let endpoint = tauri::Url::parse(endpoint)
        .map_err(|_| "plugins.updater.endpoints[0] is not a URL".to_string())?;
    Ok(TauriUpdateConfig {
        endpoint,
        public_key: public_key.to_owned(),
        timeout: UPDATE_TIMEOUT,
        check_timeout: UPDATE_TIMEOUT,
    })
}

/// The native update host (RightKit M13, ledger A543): the Tauri updater's signature check and
/// installer behind `rightkit-tauri-shell`'s `UpdateHost`, with every request authorized by the
/// licence client. Patches are public, feature updates need exact Pro, and the renderer never sees a
/// header, a token, a URL or a licence revision.
fn update_host(
    app: &AppHandle,
    client: &LicenseClient,
    updates: &UpdateConfig,
) -> Result<UpdateHost, String> {
    // What an update request may carry, decided inside one hold of the licence operation lock.
    let provider = UpdateAuthProvider::new(
        client,
        update_auth_config(updates).map_err(|e| e.to_string())?,
    );
    let transport = TauriUpdateTransport::new(app.clone(), updater_config(app)?)
        .map_err(|_| "the update transport could not be configured".to_string())?
        .with_suite_keys();
    UpdateHost::new(
        UpdatePolicy::right_suite(updates.product).map_err(|e| e.to_string())?,
        LicenseAuthority::new(provider),
        transport,
    )
    .map_err(|e| e.to_string())
}

/// The renderer log runtime (`rightkit_logs_*`): the log file, its size cap and the extra key
/// fragments redacted on top of the suite's (`path`, `root`, `url`, `query`, `text`, `output`).
fn logs_config(path: std::path::PathBuf, build: &str) -> LogsConfig {
    let host = rightkit_mail_engine::host::host();
    let mut config = LogsConfig::new(host.identity.product_name, host.identity.app_version, path);
    config.build = build.to_string();
    config.max_file_bytes = rightkit_mail_engine::logs::MAX_TELEMETRY_BYTES;
    for fragment in host.extra_redacted_keys {
        config
            .redaction
            .additional_key_fragments
            .insert(fragment.to_string());
    }
    config
}

/// Register the shell's log runtime on `telemetry.log` in the data folder (called from setup,
/// before the renderer can write). The named logs are the files Settings → Diagnostics can tail,
/// clear and reveal; the window sends only the name.
fn install_logs(app: &AppHandle, build: &str) -> Result<(), String> {
    let data = rightkit_mail_store::db::data_dir();
    let files = &rightkit_mail_engine::host::host().files;
    let named = [
        ("diagnostics", files.diagnostics_log),
        ("telemetry", files.telemetry_log),
        ("startup", files.startup_log),
    ]
    .map(|(name, file)| NamedLog::new(name, data.join(file)));
    let config = logs_config(data.join(files.telemetry_log), build);
    rightkit_tauri_shell::logs_commands::install(app, config.with_named_logs(named))
        .map_err(|e| format!("renderer log runtime: {e}"))
}

/// Register the host services after the shell plugin and the engine exist (`setup`): the native
/// legal receipt, the licence client and the update host, under one caller policy. The legal
/// receipt is required (the first-run gate cannot be satisfied without it): a failure there fails
/// setup. The licence and update services degrade: without them the app is the free app, and their
/// commands answer `unsupported`.
pub(super) fn install_host_services(app: &AppHandle, config: &ShellConfig) -> Result<(), String> {
    // The windows the host services answer: the one app window. A registered content webview is
    // refused whatever its label.
    let trust = || ServiceTrust::for_labels([config.main_label]);
    // The renderer log runtime the shell's `rightkit_logs_*` commands write to (its caller trust is
    // `.logs(..)` below).
    install_logs(app, config.log_build)?;
    let mut builder = HostServices::builder()
        // Every `rk_shell_*` command is checked against the same policy. The app renders
        // untrusted mail next to its own UI; `rk_shell_open_external` stays exempt (the hardening
        // script calls it from any page, and it carries its own scheme and size policy).
        .guard_shell_commands(trust())
        .legal(
            trust(),
            legal::legal_receipt_service(&config.legal).map_err(|e| e.to_string())?,
        )
        // The UI preference document (`rightkit_settings_*`); the renderer cannot boot without it.
        .settings(settings::settings_service(&config.settings)?, trust())
        // Renderer logs (`rightkit_logs_*`) and renderer errors (`rightkit_crash_window_error`,
        // bounded and rate-limited by rightkit-crash), for the main window only.
        .logs(trust())
        .crash(
            trust(),
            CrashHostService::new(rightkit_mail_engine::crash_config()),
        );
    match rightkit_mail_engine::licence::license_client() {
        Ok(client) => {
            // A held run has no updater at all: nothing can check or download on its own.
            if !rightkit_mail_engine::outside::held() {
                match update_host(app, &client, &config.updates) {
                    Ok(host) => builder = builder.update(trust(), host),
                    Err(error) => rightkit_mail_engine::write_startup_diag(&format!(
                        "native updater not installed: {error}"
                    )),
                }
            }
            builder = builder.license_client(trust(), client);
        }
        Err(error) => rightkit_mail_engine::write_startup_diag(&format!(
            "licence client not installed: {error}"
        )),
    }
    builder
        .build()
        .and_then(|services| services.install(app))
        .map_err(|e| e.to_string())
}

/// The shell's own link routes (`rk_shell_open_external`, new windows, external navigation) do
/// not pass through `open_external`. An address goes to the composer (on macOS a click in an email
/// arrives here); while outside changes are held every other link opens nothing.
pub(super) fn hold_external_links(
    shell: rightkit_tauri_shell::ShellBuilder,
) -> rightkit_tauri_shell::ShellBuilder {
    shell.opener(MailOpener).external_open_policy(|url| {
        if desktop::is_mailto(url) {
            return Ok(());
        }
        rightkit_mail_engine::outside::refuse("external link")
            .map_err(rightkit_tauri_shell::ExternalRefusal)
    })
}

/// The system handler for everything but `mailto:`, which stays in this app.
struct MailOpener;

impl rightkit_tauri_shell::ExternalOpener for MailOpener {
    fn open(&self, target: &str) -> Result<(), String> {
        if desktop::is_mailto(target) {
            desktop::emit_mailto(&[target.to_owned()]);
            return Ok(());
        }
        rightkit_tauri_shell::SystemOpener.open(target)
    }
}

#[cfg(test)]
mod services_tests;
