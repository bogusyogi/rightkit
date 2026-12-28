//! Generic CLI example driving `rightkit-cloudflare-setup` end to end:
//! OAuth PKCE loopback sign-in (default browser only, OS credential store),
//! browserless token refresh, multi-Worker plan apply, var updates, and managed cleanup.
//!
//! No application names, account IDs, hostnames, or secrets are hardcoded here.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use rightkit_cloudflare_setup::{
    CloudflareAuthConfig, CloudflareSession, CloudflareSetupClient, D1BindingSpec,
    DurableObjectBinding, DurableObjectMigration, PinnedWorkerFile, R2BindingSpec, SecretPolicy,
    SecretSource, SecretSpec, SetupError, SetupPlan, SqlMigration, TurnKeySpec, WorkerBundle,
    WorkerSpec,
};
use rightkit_credentials::{Config as CredConfig, Namespace, Store as CredStore};
use rightkit_http::Secret;
use rightkit_oauth::credentials::Resolution;
use serde::Deserialize;

#[derive(Deserialize)]
struct JsonPlan {
    owner_tag: String,
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    allow_paid_plan: bool,
    workers: Vec<JsonWorkerSpec>,
}

#[derive(Deserialize)]
struct JsonWorkerSpec {
    name: String,
    bundle_dir: PathBuf,
    main_module: String,
    compatibility_date: String,
    #[serde(default)]
    compatibility_flags: Vec<String>,
    files: Vec<PinnedWorkerFile>,
    #[serde(default)]
    d1: Vec<JsonD1Spec>,
    #[serde(default)]
    r2: Vec<JsonR2Spec>,
    #[serde(default)]
    durable_objects: Vec<DurableObjectBinding>,
    #[serde(default)]
    durable_object_migrations: Vec<DurableObjectMigration>,
    #[serde(default)]
    vars: BTreeMap<String, String>,
    #[serde(default)]
    secrets: Vec<JsonSecretSpec>,
    #[serde(default)]
    turn_key: Option<JsonTurnKeySpec>,
    #[serde(default)]
    crons: Vec<String>,
    #[serde(default)]
    enable_workers_dev: bool,
}

#[derive(Deserialize)]
struct JsonD1Spec {
    binding: String,
    database_name: String,
    #[serde(default)]
    migrations_dir: Option<PathBuf>,
}

#[derive(Deserialize)]
struct JsonR2Spec {
    binding: String,
    bucket_name: String,
}

#[derive(Deserialize)]
struct JsonSecretSpec {
    name: String,
    #[serde(default)]
    env_var: Option<String>,
    #[serde(default)]
    generate_hex_bytes: Option<usize>,
    #[serde(default)]
    store_entry: Option<String>,
    #[serde(default)]
    overwrite: bool,
}

#[derive(Deserialize)]
struct JsonTurnKeySpec {
    key_name: String,
    id_secret_name: String,
    token_secret_name: String,
    #[serde(default)]
    fallback_token_env: Option<String>,
}

fn load_migrations(dir: &Path) -> Result<Vec<SqlMigration>, SetupError> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| SetupError::Io(format!("cannot read migrations dir: {e}")))?;
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| SetupError::Io(e.to_string()))?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("sql") {
            if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                files.push((name.to_owned(), path));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = Vec::with_capacity(files.len());
    for (name, path) in files {
        let sql = std::fs::read_to_string(&path)
            .map_err(|e| SetupError::Io(format!("cannot read migration \"{name}\": {e}")))?;
        out.push(SqlMigration { name, sql });
    }
    Ok(out)
}

fn load_plan(path: &Path) -> Result<SetupPlan, SetupError> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| SetupError::Io(format!("cannot read plan file: {e}")))?;
    let parsed: JsonPlan = serde_json::from_str(&raw)
        .map_err(|e| SetupError::InvalidConfig(format!("invalid plan JSON: {e}")))?;
    let mut workers = Vec::with_capacity(parsed.workers.len());
    for w in parsed.workers {
        let bundle = WorkerBundle::load_pinned(
            &w.bundle_dir,
            w.main_module,
            w.compatibility_date,
            w.compatibility_flags,
            &w.files,
        )?;
        let mut d1 = Vec::with_capacity(w.d1.len());
        for db in w.d1 {
            let migrations = match db.migrations_dir {
                Some(dir) => load_migrations(&dir)?,
                None => Vec::new(),
            };
            d1.push(D1BindingSpec {
                binding: db.binding,
                database_name: db.database_name,
                migrations,
            });
        }
        let r2 = w
            .r2
            .into_iter()
            .map(|b| R2BindingSpec {
                binding: b.binding,
                bucket_name: b.bucket_name,
            })
            .collect();
        let mut secrets = Vec::with_capacity(w.secrets.len());
        for s in w.secrets {
            let policy = if s.overwrite {
                SecretPolicy::Overwrite
            } else {
                SecretPolicy::CreateIfMissing
            };
            let source = if let Some(env_name) = s.env_var {
                let val = env::var(&env_name).map_err(|_| {
                    SetupError::InvalidConfig(format!("missing env var \"{env_name}\" for secret"))
                })?;
                SecretSource::Provided(Secret::new(val))
            } else if let Some(bytes) = s.generate_hex_bytes {
                SecretSource::GenerateRandomHex {
                    bytes,
                    store_entry: s.store_entry,
                }
            } else {
                return Err(SetupError::InvalidConfig(format!(
                    "secret \"{}\" must specify env_var or generate_hex_bytes",
                    s.name
                )));
            };
            secrets.push(SecretSpec {
                name: s.name,
                source,
                policy,
            });
        }
        let turn_key = w.turn_key.map(|t| {
            let fallback_api_token = t
                .fallback_token_env
                .and_then(|name| env::var(name).ok())
                .filter(|v| !v.trim().is_empty())
                .map(Secret::new);
            TurnKeySpec {
                key_name: t.key_name,
                id_secret_name: t.id_secret_name,
                token_secret_name: t.token_secret_name,
                fallback_api_token,
            }
        });
        workers.push(WorkerSpec {
            name: w.name,
            bundle,
            d1,
            r2,
            durable_objects: w.durable_objects,
            durable_object_migrations: w.durable_object_migrations,
            vars: w.vars,
            secrets,
            turn_key,
            crons: w.crons,
            enable_workers_dev: w.enable_workers_dev,
        });
    }
    Ok(SetupPlan {
        owner_tag: parsed.owner_tag,
        account_id: parsed.account_id,
        workers,
        allow_paid_plan: parsed.allow_paid_plan,
    })
}

fn flag_value(args: &[String], name: &str) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == name {
            return iter.next().cloned();
        }
    }
    None
}

fn open_store(service: &str) -> Result<CredStore, SetupError> {
    let ns = Namespace::new(service).map_err(|e| SetupError::CredentialStore(e.to_string()))?;
    Ok(CredStore::open(CredConfig::new(ns)))
}

fn open_session(args: &[String]) -> Result<(CloudflareSession, CredStore), SetupError> {
    let client_id = flag_value(args, "--client-id")
        .ok_or_else(|| SetupError::InvalidConfig("--client-id is required".into()))?;
    let service = flag_value(args, "--service")
        .unwrap_or_else(|| "rightkit-cloudflare-setup".to_owned());
    let account_key = flag_value(args, "--account-key")
        .unwrap_or_else(|| "cloudflare-oauth".to_owned());
    let cfg = CloudflareAuthConfig::new(client_id).with_account_key(account_key);
    let store = open_store(&service)?;
    let session_store = open_store(&service)?;
    let session = CloudflareSession::with_credential_store(cfg, session_store)?;
    Ok((session, store))
}

fn resolve_or_sign_in(session: &CloudflareSession, interactive: bool) -> Result<Secret, SetupError> {
    match session.resolve()? {
        Resolution::Token { token, .. } => Ok(token),
        Resolution::NeedsSignIn { .. } if interactive => {
            session.sign_in(Duration::from_secs(300))
        }
        Resolution::NeedsSignIn { .. } => Err(SetupError::InvalidConfig(
            "no stored Cloudflare OAuth token; run sign-in or pass --interactive".into(),
        )),
    }
}

fn run() -> Result<(), SetupError> {
    let args: Vec<String> = env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("help");
    let interactive = args.iter().any(|a| a == "--interactive");

    match cmd {
        "sign-in" => {
            let (session, _) = open_session(&args)?;
            let _token = session.sign_in(Duration::from_secs(300))?;
            println!("{{\"ok\":true,\"action\":\"sign-in\"}}");
            Ok(())
        }
        "refresh" => {
            let (session, _) = open_session(&args)?;
            let _token = session.refresh_without_browser()?;
            println!("{{\"ok\":true,\"action\":\"refresh\"}}");
            Ok(())
        }
        "apply" => {
            let plan_path = flag_value(&args, "--plan")
                .ok_or_else(|| SetupError::InvalidConfig("--plan <path> is required".into()))?;
            let plan = load_plan(Path::new(&plan_path))?;
            let (session, cred_store) = open_session(&args)?;
            let token = resolve_or_sign_in(&session, interactive)?;
            let client = CloudflareSetupClient::new().with_secret_sink(&cred_store);
            let report = client.apply(&token, &plan)?;
            let workers_json: Vec<serde_json::Value> = report
                .workers
                .iter()
                .map(|w| {
                    serde_json::json!({
                        "name": w.name,
                        "url": w.url,
                        "created": w.created,
                        "d1_count": w.d1_databases.len(),
                        "r2_count": w.r2_buckets.len(),
                        "secrets_written": w.secrets_written,
                        "secrets_preserved": w.secrets_preserved,
                        "turn_key_created": w.turn_key_created,
                        "turn_key_preserved": w.turn_key_preserved,
                        "old_turn_key_deleted": w.old_turn_key_deleted,
                        "migrations_applied": w.migrations_applied,
                    })
                })
                .collect();
            let out = serde_json::json!({
                "ok": true,
                "workers_subdomain": report.workers_subdomain,
                "workers": workers_json,
            });
            println!("{out}");
            Ok(())
        }
        "set-var" => {
            let worker = flag_value(&args, "--worker")
                .ok_or_else(|| SetupError::InvalidConfig("--worker is required".into()))?;
            let owner_tag = flag_value(&args, "--owner-tag")
                .ok_or_else(|| SetupError::InvalidConfig("--owner-tag is required".into()))?;
            let account_id = flag_value(&args, "--account-id")
                .ok_or_else(|| SetupError::InvalidConfig("--account-id is required".into()))?;
            let key = flag_value(&args, "--key")
                .ok_or_else(|| SetupError::InvalidConfig("--key is required".into()))?;
            let value = flag_value(&args, "--value");
            let (session, _) = open_session(&args)?;
            let token = resolve_or_sign_in(&session, interactive)?;
            let client = CloudflareSetupClient::new();
            let mut updates = BTreeMap::new();
            updates.insert(key, value);
            client.set_worker_vars(&token, &account_id, &owner_tag, &worker, &updates)?;
            println!("{{\"ok\":true,\"action\":\"set-var\",\"worker\":\"{worker}\"}}");
            Ok(())
        }
        "delete-managed" => {
            let worker = flag_value(&args, "--worker")
                .ok_or_else(|| SetupError::InvalidConfig("--worker is required".into()))?;
            let owner_tag = flag_value(&args, "--owner-tag")
                .ok_or_else(|| SetupError::InvalidConfig("--owner-tag is required".into()))?;
            let account_id = flag_value(&args, "--account-id")
                .ok_or_else(|| SetupError::InvalidConfig("--account-id is required".into()))?;
            let (session, _) = open_session(&args)?;
            let token = resolve_or_sign_in(&session, interactive)?;
            let client = CloudflareSetupClient::new();
            let deleted = client.delete_managed_worker(&token, &account_id, &owner_tag, &worker)?;
            println!("{{\"ok\":true,\"deleted\":{deleted}}}");
            Ok(())
        }
        _ => {
            eprintln!("Usage: cf_setup <sign-in|refresh|apply|set-var|delete-managed> --client-id <id> [options]");
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
