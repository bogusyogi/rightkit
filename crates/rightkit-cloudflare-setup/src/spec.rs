//! Declarative multi-Worker Cloudflare setup specifications and SHA-256 bundle validation.
//!
//! No application names, account IDs, hostnames, or device IDs are embedded here.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use rightkit_http::Secret;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::SetupError;

/// Plain-text binding written alongside the Worker script tag as defense-in-depth ownership proof.
pub const OWNERSHIP_BINDING_NAME: &str = "RIGHTKIT_SETUP_OWNER";
/// Plain-text binding recording the public UID of a verified TURN key created by this crate (never the secret token).
pub const MANAGED_TURN_KEY_UID_BINDING: &str = "RIGHTKIT_MANAGED_TURN_KEY_ID";
/// Plain-text binding recording a newly created TURN key UID while its secrets are being installed.
pub const PENDING_TURN_KEY_UID_BINDING: &str = "RIGHTKIT_PENDING_TURN_KEY_ID";
/// Plain-text binding recording a retired crate-created TURN key UID awaiting deletion.
pub const PREVIOUS_TURN_KEY_UID_BINDING: &str = "RIGHTKIT_PREVIOUS_TURN_KEY_ID";
/// Plain-text binding recording D1 database names this crate is about to create and bind.
pub const PENDING_D1_BINDING: &str = "RIGHTKIT_PENDING_D1_NAMES";
/// Plain-text binding recording R2 bucket names this crate is about to create and bind.
pub const PENDING_R2_BINDING: &str = "RIGHTKIT_PENDING_R2_NAMES";

pub(crate) fn is_reserved_binding_name(name: &str) -> bool {
    matches!(
        name,
        OWNERSHIP_BINDING_NAME
            | MANAGED_TURN_KEY_UID_BINDING
            | PENDING_TURN_KEY_UID_BINDING
            | PREVIOUS_TURN_KEY_UID_BINDING
            | PENDING_D1_BINDING
            | PENDING_R2_BINDING
    )
}

/// Complete Cloudflare setup plan for one or more Workers.
#[derive(Clone, Debug)]
pub struct SetupPlan {
    /// Ownership tag attached to every Worker this plan creates and checked before any mutation.
    /// Must be 1..=64 ASCII characters from `[A-Za-z0-9._:-]`.
    pub owner_tag: String,
    /// Optional explicit Cloudflare account ID. When `None`, setup selects the sole account
    /// returned by `GET /accounts` or fails with [`SetupError::MultipleAccounts`].
    pub account_id: Option<String>,
    /// Ordered list of Workers to create or upgrade in place.
    pub workers: Vec<WorkerSpec>,
    /// Refuses paid-only features (such as non-SQLite Durable Object `new_classes`) when `false` (default).
    pub allow_paid_plan: bool,
}

impl SetupPlan {
    /// Validate plan-level and per-Worker invariants before making any network calls.
    pub fn validate(&self) -> Result<(), SetupError> {
        validate_tag(&self.owner_tag)?;
        if let Some(acct) = &self.account_id {
            validate_account_id(acct)?;
        }
        if self.workers.is_empty() {
            return Err(SetupError::InvalidConfig(
                "setup plan must declare at least one Worker".into(),
            ));
        }
        let mut seen_names = BTreeSet::new();
        for worker in &self.workers {
            worker.validate(self.allow_paid_plan)?;
            if !seen_names.insert(worker.name.as_str()) {
                return Err(SetupError::InvalidConfig(format!(
                    "duplicate Worker name \"{}\" in setup plan",
                    worker.name
                )));
            }
        }
        Ok(())
    }
}

/// Declarative specification for one Cloudflare Worker and its bound resources.
#[derive(Clone, Debug)]
pub struct WorkerSpec {
    /// Worker script name (`[a-z0-9][a-z0-9-]{0,62}`).
    pub name: String,
    /// Prebuilt Worker files and pinned SHA-256 hashes verified before upload.
    pub bundle: WorkerBundle,
    /// D1 database bindings and optional ordered SQL migrations.
    pub d1: Vec<D1BindingSpec>,
    /// R2 bucket bindings.
    pub r2: Vec<R2BindingSpec>,
    /// Durable Object namespace bindings exposed by this Worker.
    pub durable_objects: Vec<DurableObjectBinding>,
    /// Ordered Durable Object schema migrations (e.g. tag `v1`, `new_sqlite_classes`).
    pub durable_object_migrations: Vec<DurableObjectMigration>,
    /// Plain-text environment variables (`plain_text` bindings).
    pub vars: BTreeMap<String, String>,
    /// Worker secrets uploaded via `PUT .../secrets` (never logged or returned in plaintext).
    pub secrets: Vec<SecretSpec>,
    /// Optional Cloudflare Realtime TURN key wired directly into two Worker secrets.
    pub turn_key: Option<TurnKeySpec>,
    /// Optional cron trigger expressions (e.g. `17 3 * * *`).
    pub crons: Vec<String>,
    /// Whether to enable the Worker's `*.<subdomain>.workers.dev` route after verifying ownership.
    pub enable_workers_dev: bool,
}

impl WorkerSpec {
    /// Validate names, bundle hashes, free-plan constraints, and binding uniqueness.
    pub fn validate(&self, allow_paid_plan: bool) -> Result<(), SetupError> {
        validate_worker_name(&self.name)?;
        self.bundle.verify_hashes()?;

        let mut binding_names = BTreeSet::new();
        for d1 in &self.d1 {
            validate_binding_name(&d1.binding)?;
            validate_resource_name("D1 database", &d1.database_name)?;
            if !binding_names.insert(d1.binding.as_str()) {
                return Err(SetupError::InvalidConfig(format!(
                    "duplicate binding \"{}\" on Worker \"{}\"",
                    d1.binding, self.name
                )));
            }
            let mut mig_names = BTreeSet::new();
            for m in &d1.migrations {
                validate_migration_name(&m.name)?;
                if m.sql.trim().is_empty() {
                    return Err(SetupError::InvalidConfig(format!(
                        "empty D1 migration SQL for \"{}\" on Worker \"{}\"",
                        m.name, self.name
                    )));
                }
                if !mig_names.insert(m.name.as_str()) {
                    return Err(SetupError::InvalidConfig(format!(
                        "duplicate D1 migration \"{}\" on Worker \"{}\"",
                        m.name, self.name
                    )));
                }
            }
        }
        for r2 in &self.r2 {
            validate_binding_name(&r2.binding)?;
            validate_r2_bucket_name(&r2.bucket_name)?;
            if !binding_names.insert(r2.binding.as_str()) {
                return Err(SetupError::InvalidConfig(format!(
                    "duplicate binding \"{}\" on Worker \"{}\"",
                    r2.binding, self.name
                )));
            }
        }
        for dob in &self.durable_objects {
            validate_binding_name(&dob.binding)?;
            if dob.class_name.trim().is_empty() {
                return Err(SetupError::InvalidConfig(format!(
                    "empty Durable Object class_name for binding \"{}\" on Worker \"{}\"",
                    dob.binding, self.name
                )));
            }
            if !binding_names.insert(dob.binding.as_str()) {
                return Err(SetupError::InvalidConfig(format!(
                    "duplicate binding \"{}\" on Worker \"{}\"",
                    dob.binding, self.name
                )));
            }
        }
        for var_name in self.vars.keys() {
            validate_binding_name(var_name)?;
            if is_reserved_binding_name(var_name) {
                return Err(SetupError::InvalidConfig(format!(
                    "var name \"{var_name}\" is reserved for rightkit-cloudflare-setup ownership tracking"
                )));
            }
            if !binding_names.insert(var_name.as_str()) {
                return Err(SetupError::InvalidConfig(format!(
                    "duplicate binding \"{var_name}\" on Worker \"{}\"",
                    self.name
                )));
            }
        }
        let mut seen_tags = BTreeSet::new();
        for mig in &self.durable_object_migrations {
            if mig.tag.trim().is_empty() {
                return Err(SetupError::InvalidConfig(format!(
                    "empty Durable Object migration tag on Worker \"{}\"",
                    self.name
                )));
            }
            if !seen_tags.insert(mig.tag.as_str()) {
                return Err(SetupError::InvalidConfig(format!(
                    "duplicate Durable Object migration tag \"{}\" on Worker \"{}\"",
                    mig.tag, self.name
                )));
            }
            if !allow_paid_plan && !mig.new_classes.is_empty() {
                return Err(SetupError::PaidPlanRequired {
                    operation: format!("Durable Object migration \"{}\" on \"{}\"", mig.tag, self.name),
                    message: "non-SQLite Durable Object classes (`new_classes`) require a paid Workers plan; use `new_sqlite_classes` for the free plan".into(),
                });
            }
        }
        let mut seen_secrets = BTreeSet::new();
        for sec in &self.secrets {
            validate_binding_name(&sec.name)?;
            if !seen_secrets.insert(sec.name.as_str()) {
                return Err(SetupError::InvalidConfig(format!(
                    "duplicate secret \"{}\" on Worker \"{}\"",
                    sec.name, self.name
                )));
            }
            if let SecretSource::GenerateRandomHex { bytes, .. } = &sec.source {
                if *bytes < 16 || *bytes > 128 {
                    return Err(SetupError::InvalidConfig(format!(
                        "generated secret \"{}\" byte length must be between 16 and 128",
                        sec.name
                    )));
                }
            }
        }
        if let Some(turn) = &self.turn_key {
            if turn.key_name.trim().is_empty() || turn.key_name.len() > 128 {
                return Err(SetupError::InvalidConfig(format!(
                    "invalid TURN key name on Worker \"{}\"",
                    self.name
                )));
            }
            validate_binding_name(&turn.id_secret_name)?;
            validate_binding_name(&turn.token_secret_name)?;
            if turn.id_secret_name == turn.token_secret_name {
                return Err(SetupError::InvalidConfig(format!(
                    "TURN key id_secret_name and token_secret_name must differ on Worker \"{}\"",
                    self.name
                )));
            }
        }
        Ok(())
    }
}

/// Prebuilt ESM / WebAssembly Worker bundle with pinned SHA-256 digests.
#[derive(Clone, Debug)]
pub struct WorkerBundle {
    /// Entrypoint module filename (for example `"index.js"`).
    pub main_module: String,
    /// Cloudflare `compatibility_date` (for example `"2026-12-01"`).
    pub compatibility_date: String,
    /// Optional Cloudflare `compatibility_flags`.
    pub compatibility_flags: Vec<String>,
    /// All module files in the bundle (`.js`, `.mjs`, `.wasm`, nested `worker/...`, `snippets/...`).
    pub parts: Vec<WorkerModulePart>,
}

/// One prebuilt file inside a [`WorkerBundle`].
#[derive(Clone)]
pub struct WorkerModulePart {
    /// Relative POSIX module path inside the Worker bundle (for example `"index.js"`, `"worker/shim.mjs"`).
    pub name: String,
    /// MIME type (`"application/javascript+module"`, `"application/wasm"`, `"application/json"`, etc.).
    pub content_type: String,
    /// Raw file bytes.
    pub content: Vec<u8>,
    /// Expected 64-character lower-case hex SHA-256 digest pinned by the caller.
    pub sha256: String,
}

impl fmt::Debug for WorkerModulePart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkerModulePart")
            .field("name", &self.name)
            .field("content_type", &self.content_type)
            .field("bytes", &self.content.len())
            .field("sha256", &self.sha256)
            .finish()
    }
}

/// Declarative file descriptor for loading a prebuilt Worker directory with pinned SHA-256 digests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedWorkerFile {
    pub path: String,
    pub content_type: String,
    pub sha256: String,
}

impl WorkerBundle {
    /// Load prebuilt files from `dir` against caller-pinned relative paths and SHA-256 hashes,
    /// verifying every digest immediately.
    pub fn load_pinned(
        dir: &Path,
        main_module: impl Into<String>,
        compatibility_date: impl Into<String>,
        compatibility_flags: Vec<String>,
        pinned_files: &[PinnedWorkerFile],
    ) -> Result<Self, SetupError> {
        let mut parts = Vec::with_capacity(pinned_files.len());
        for pinned in pinned_files {
            validate_module_path(&pinned.path)?;
            let full = dir.join(&pinned.path);
            let content = std::fs::read(&full).map_err(|e| {
                SetupError::Io(format!(
                    "failed to read Worker file \"{}\": {e}",
                    pinned.path
                ))
            })?;
            parts.push(WorkerModulePart {
                name: pinned.path.clone(),
                content_type: pinned.content_type.clone(),
                content,
                sha256: pinned.sha256.clone(),
            });
        }
        let bundle = Self {
            main_module: main_module.into(),
            compatibility_date: compatibility_date.into(),
            compatibility_flags,
            parts,
        };
        bundle.verify_hashes()?;
        Ok(bundle)
    }

    /// Verify structure, relative paths, presence of `main_module`, and every part's SHA-256 digest.
    pub fn verify_hashes(&self) -> Result<(), SetupError> {
        validate_module_path(&self.main_module)?;
        if self.compatibility_date.trim().is_empty() {
            return Err(SetupError::BundleIntegrity(
                "compatibility_date must not be empty".into(),
            ));
        }
        if self.parts.is_empty() {
            return Err(SetupError::BundleIntegrity(
                "Worker bundle contains no files".into(),
            ));
        }
        let mut seen = BTreeSet::new();
        let mut found_main = false;
        for part in &self.parts {
            validate_module_path(&part.name)?;
            if !seen.insert(part.name.as_str()) {
                return Err(SetupError::BundleIntegrity(format!(
                    "duplicate Worker module part \"{}\"",
                    part.name
                )));
            }
            if part.name == self.main_module {
                found_main = true;
            }
            if !is_hex_64_lower(&part.sha256) {
                return Err(SetupError::BundleIntegrity(format!(
                    "invalid pinned SHA-256 hex digest for \"{}\"",
                    part.name
                )));
            }
            let actual = sha256_hex(&part.content);
            if actual != part.sha256 {
                return Err(SetupError::BundleIntegrity(format!(
                    "SHA-256 mismatch for \"{}\": expected {}, got {}",
                    part.name, part.sha256, actual
                )));
            }
        }
        if !found_main {
            return Err(SetupError::BundleIntegrity(format!(
                "main_module \"{}\" is missing from bundle parts",
                self.main_module
            )));
        }
        Ok(())
    }
}

/// D1 database binding and optional ordered SQL migrations.
#[derive(Clone, Debug)]
pub struct D1BindingSpec {
    pub binding: String,
    pub database_name: String,
    pub migrations: Vec<SqlMigration>,
}

/// One ordered SQL migration applied idempotently to a D1 database.
#[derive(Clone, Debug)]
pub struct SqlMigration {
    pub name: String,
    pub sql: String,
}

/// R2 bucket binding.
#[derive(Clone, Debug)]
pub struct R2BindingSpec {
    pub binding: String,
    pub bucket_name: String,
}

/// Durable Object namespace binding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableObjectBinding {
    pub binding: String,
    pub class_name: String,
}

/// One Durable Object migration step.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableObjectMigration {
    pub tag: String,
    #[serde(default)]
    pub new_sqlite_classes: Vec<String>,
    #[serde(default)]
    pub new_classes: Vec<String>,
    #[serde(default)]
    pub renamed_classes: Vec<RenamedClass>,
    #[serde(default)]
    pub deleted_classes: Vec<String>,
}

/// Class rename inside a Durable Object migration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenamedClass {
    pub from: String,
    pub to: String,
}

/// Policy for uploading a Worker secret when that secret name already exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretPolicy {
    /// Upload only if the secret name is not yet configured on the Worker.
    CreateIfMissing,
    /// Always overwrite the secret value on the Worker.
    Overwrite,
}

/// Source of a Worker secret value.
#[derive(Clone)]
pub enum SecretSource {
    /// Caller-provided secret value.
    Provided(Secret),
    /// Generate `bytes` of OS cryptographic randomness encoded as lower-case hex.
    /// If `store_entry` is `Some(name)` and a credential store is configured on the setup client,
    /// the generated secret is persisted in the OS credential store under that entry name.
    GenerateRandomHex {
        bytes: usize,
        store_entry: Option<String>,
    },
}

impl fmt::Debug for SecretSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provided(_) => f.write_str("Provided([redacted])"),
            Self::GenerateRandomHex { bytes, store_entry } => f
                .debug_struct("GenerateRandomHex")
                .field("bytes", bytes)
                .field("store_entry", store_entry)
                .finish(),
        }
    }
}

/// Worker secret specification.
#[derive(Clone, Debug)]
pub struct SecretSpec {
    pub name: String,
    pub source: SecretSource,
    pub policy: SecretPolicy,
}

/// Cloudflare Realtime TURN key specification wired straight into two Worker secrets.
#[derive(Clone)]
pub struct TurnKeySpec {
    /// Label for the Cloudflare Realtime TURN key (for example `"signal-turn"`).
    pub key_name: String,
    /// Worker secret name receiving the TURN key ID (for example `"TURN_KEY_ID"`).
    pub id_secret_name: String,
    /// Worker secret name receiving the one-time TURN API token (for example `"TURN_KEY_API_TOKEN"`).
    pub token_secret_name: String,
    /// Optional fallback Cloudflare API token used ONLY for TURN key creation/deletion if the
    /// primary OAuth sign-in lacks Realtime TURN key permissions. Never logged or persisted.
    pub fallback_api_token: Option<Secret>,
}

impl fmt::Debug for TurnKeySpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnKeySpec")
            .field("key_name", &self.key_name)
            .field("id_secret_name", &self.id_secret_name)
            .field("token_secret_name", &self.token_secret_name)
            .field(
                "fallback_api_token",
                &self.fallback_api_token.as_ref().map(|_| "[redacted]"),
            )
            .finish()
    }
}

/// Compute the lower-case 64-character hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

pub(crate) fn is_hex_64_lower(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn validate_account_id(account_id: &str) -> Result<(), SetupError> {
    if account_id.is_empty() || account_id.len() > 64 {
        return Err(SetupError::InvalidConfig(
            "account_id must be 1..=64 ASCII characters".into(),
        ));
    }
    if !account_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(SetupError::InvalidConfig(format!(
            "account_id \"{account_id}\" contains invalid path characters"
        )));
    }
    Ok(())
}

pub(crate) fn validate_migration_name(name: &str) -> Result<(), SetupError> {
    if name.is_empty() || name.len() > 128 {
        return Err(SetupError::InvalidConfig(format!(
            "D1 migration name \"{name}\" must be 1..=128 characters"
        )));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(SetupError::InvalidConfig(format!(
            "D1 migration name \"{name}\" must contain only [A-Za-z0-9._-]"
        )));
    }
    Ok(())
}

pub(crate) fn validate_tag(tag: &str) -> Result<(), SetupError> {
    if tag.is_empty() || tag.len() > 64 {
        return Err(SetupError::InvalidConfig(
            "owner_tag must be 1..=64 ASCII characters".into(),
        ));
    }
    if !tag
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
    {
        return Err(SetupError::InvalidConfig(format!(
            "owner_tag \"{tag}\" contains unsupported characters"
        )));
    }
    Ok(())
}

pub(crate) fn validate_worker_name(name: &str) -> Result<(), SetupError> {
    if name.is_empty() || name.len() > 63 {
        return Err(SetupError::InvalidConfig(format!(
            "Worker name \"{name}\" must be 1..=63 characters"
        )));
    }
    let bytes = name.as_bytes();
    let first_ok = bytes
        .first()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let last_ok = bytes
        .last()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let all_ok = bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-');
    if !first_ok || !last_ok || !all_ok {
        return Err(SetupError::InvalidConfig(format!(
            "Worker name \"{name}\" must match [a-z0-9][a-z0-9-]*[a-z0-9]"
        )));
    }
    Ok(())
}

pub(crate) fn validate_binding_name(name: &str) -> Result<(), SetupError> {
    if name.is_empty() || name.len() > 128 {
        return Err(SetupError::InvalidConfig(format!(
            "binding name \"{name}\" must be 1..=128 characters"
        )));
    }
    let bytes = name.as_bytes();
    let first_ok = bytes
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_');
    let all_ok = bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_');
    if !first_ok || !all_ok {
        return Err(SetupError::InvalidConfig(format!(
            "binding name \"{name}\" must be an ASCII identifier"
        )));
    }
    Ok(())
}

fn validate_resource_name(kind: &str, name: &str) -> Result<(), SetupError> {
    if name.is_empty() || name.len() > 63 {
        return Err(SetupError::InvalidConfig(format!(
            "{kind} name \"{name}\" must be 1..=63 characters"
        )));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(SetupError::InvalidConfig(format!(
            "{kind} name \"{name}\" contains invalid characters"
        )));
    }
    Ok(())
}

fn validate_r2_bucket_name(name: &str) -> Result<(), SetupError> {
    if name.len() < 3 || name.len() > 63 {
        return Err(SetupError::InvalidConfig(format!(
            "R2 bucket name \"{name}\" must be 3..=63 characters"
        )));
    }
    let bytes = name.as_bytes();
    let first_ok = bytes
        .first()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let last_ok = bytes
        .last()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let all_ok = bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-');
    if !first_ok || !last_ok || !all_ok {
        return Err(SetupError::InvalidConfig(format!(
            "R2 bucket name \"{name}\" must be lower-case alphanumeric and hyphens"
        )));
    }
    Ok(())
}

fn validate_module_path(path: &str) -> Result<(), SetupError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains('\\')
        || path.contains('\0')
        || path
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(SetupError::BundleIntegrity(format!(
            "invalid Worker module path \"{path}\""
        )));
    }
    Ok(())
}
