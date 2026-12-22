//! Offline proof for `rightkit-mail-engine` 0.1.0: the public API only.

use rightkit_mail_engine::build_info::{from_raw, BuildInfo, RawBuild};
use rightkit_mail_engine::events::{wire_message, RuntimeEvent};
use rightkit_mail_engine::host::{
    install, AiConfig, CredentialNames, DataFiles, EventNames, GoogleClient, HostConfigError,
    LicencePolicy, MailHostConfig, MailIdentity, MailLabels, Revocations, ServiceNames,
};
use rightkit_mail_engine::AiAction;
use rightkit_roots::mode::AppId;

fn build() -> BuildInfo {
    from_raw(RawBuild {
        version: "1.0.0",
        requested: "dev",
        overrides: "0",
        commit: "unknown",
        short: "unknown",
        dirty: "",
        time: "unknown",
        profile: "release",
    })
}

fn prompt(_: AiAction) -> &'static str {
    "Summarise."
}

fn config() -> MailHostConfig {
    MailHostConfig {
        identity: MailIdentity {
            app: AppId::with_dir("example", "Example"),
            product_name: "Example",
            app_version: "1.0.0",
            bundle_id: "app.example.mail",
            mac_team_id: "EXAMPLE000",
            shell_exe_stem: "example",
            core_exe_stem: "example-core",
            log_prefix: "example",
            previous_app: None,
            legacy_instance_id: None,
        },
        credentials: CredentialNames {
            keychain_service: "app.example.mail",
            name_prefix: "Example/",
            windows_prefix: "Example",
            db_key: "Example/db-key",
            db_key_recovery: "Example/db-key-recovery",
            db_key_legacy_pending: "Example/db-key-pending",
            app_lock_enabled: "Example/app-lock",
            device_id: "Example/device-id",
            oauth_prefix: "Example/oauth/",
            translate_prefix: "Example/translate/",
            ai_key: "Example/ai-key",
            agent_keychain_service: "app.example.agent",
            agent_key: "Example/Agent/key",
            agent_key_windows_account: "Agent/key",
        },
        services: ServiceNames {
            ui_service: "example-ui",
            shell_label: "example-shell",
            core_label: "example-core",
            agent_service: "example-agent",
            agent_caller: "example-caller",
            agent_owner: "example-owner",
        },
        files: DataFiles {
            database: "example.sqlite",
            diagnostics_log: "diagnostics.log",
            startup_log: "startup.log",
            telemetry_log: "telemetry.log",
            crash_dir: "crashes",
            image_cache: "images",
            license_dir: "license",
            locks_dir: "locks",
            device_lock_file: "device.lock",
            image_placeholder_key: "placeholder",
        },
        events: EventNames {
            sync_started: "sync-started",
            sync_complete: "sync-complete",
            sync_failed: "sync-failed",
            threads_invalidated: "threads-invalidated",
            service_degraded: "service-degraded",
            approval_pending: "approval-pending",
            lock_changed: "lock-changed",
            model_install_progress: "model-install-progress",
        },
        licence: LicencePolicy {
            app_key: "example",
            revocations: Revocations::NoneDeclared,
            free_accounts: None,
        },
        google: GoogleClient {
            id: None,
            secret: None,
        },
        ai: AiConfig {
            default_base_url: "https://ai.example.invalid",
            default_model: "example-model",
            prompt,
        },
        labels: MailLabels {
            locked: "Example is locked.",
            pro_required: "This needs Example Pro.",
            engine_restarting: "Example is restarting.",
            engine_stopped: "Example stopped.",
        },
        build,
        image_scheme: "exampleimg",
        image_user_agent: "Example",
        embed_model_base_url: None,
        extra_redacted_keys: &[],
    }
}

fn check(ok: bool, what: &str) {
    if !ok {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
}

fn main() {
    let mut wrong_database = config();
    wrong_database.files.database = "other.sqlite";
    check(
        install(wrong_database) == Err(HostConfigError::DatabaseName),
        "a mismatched database name is refused",
    );
    let mut empty_list = config();
    empty_list.licence.revocations = Revocations::Listed(&[]);
    check(
        install(empty_list) == Err(HostConfigError::EmptyRevocationList),
        "an empty revocation list is refused",
    );
    check(install(config()) == Ok(()), "a complete host installs");
    let (name, payload) = wire_message(&RuntimeEvent::ThreadsInvalidated);
    check(
        name == "threads-invalidated" && payload == serde_json::json!({}),
        "the host's event name is used",
    );
    let (name, _) = wire_message(&RuntimeEvent::LockChanged { locked: true });
    check(name == "lock-changed", "the lock event name is used");
    println!("ok: host and events");
}
