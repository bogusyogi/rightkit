//! Idempotent, resumable, ownership-checked Cloudflare multi-Worker setup orchestrator.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use rightkit_http::Secret;
use serde_json::{json, Value};

use crate::api::{
    encode_pending_do_migrations, CloudflareAccount, CloudflareApiClient, WorkerSettings,
};
use crate::error::SetupError;
use crate::spec::{
    D1BindingSpec, R2BindingSpec, SecretPolicy, SecretSource, SetupPlan, TurnKeySpec, WorkerSpec,
    MANAGED_TURN_KEY_UID_BINDING, OWNERSHIP_BINDING_NAME,
};

/// Result for one provisioned Worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerSetupOutcome {
    pub name: String,
    pub url: Option<String>,
    pub created: bool,
    pub d1_databases: BTreeMap<String, String>,
    pub r2_buckets: BTreeMap<String, String>,
    pub secrets_written: Vec<String>,
    pub secrets_preserved: Vec<String>,
    pub turn_key_created: bool,
    pub turn_key_preserved: bool,
    pub old_turn_key_deleted: bool,
    pub migrations_applied: Vec<String>,
}

/// Complete result of running [`CloudflareSetupClient::apply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupReport {
    pub account_id: String,
    pub workers_subdomain: Option<String>,
    pub workers: Vec<WorkerSetupOutcome>,
}

/// Optional callback invoked when a generated secret is asked to be persisted in an OS credential store.
pub trait SecretSink {
    fn store_secret(&self, entry_name: &str, value: &Secret) -> Result<(), SetupError>;
}

#[cfg(feature = "secrets")]
impl SecretSink for rightkit_credentials::Store {
    fn store_secret(&self, entry_name: &str, value: &Secret) -> Result<(), SetupError> {
        self.set_str(entry_name, value.expose())
            .map_err(|e| SetupError::CredentialStore(e.to_string()))
    }
}

/// High-level direct Cloudflare setup client.
pub struct CloudflareSetupClient<'a> {
    api: CloudflareApiClient,
    secret_sink: Option<&'a dyn SecretSink>,
}

impl<'a> CloudflareSetupClient<'a> {
    /// Construct a setup client pointing directly at `api.cloudflare.com`.
    pub fn new() -> Self {
        Self {
            api: CloudflareApiClient::new(),
            secret_sink: None,
        }
    }

    /// Construct a setup client using a custom [`CloudflareApiClient`] (for tests).
    pub fn with_api(api: CloudflareApiClient) -> Self {
        Self {
            api,
            secret_sink: None,
        }
    }

    /// Attach a [`SecretSink`] (such as `rightkit_credentials::Store`) for storing generated secrets.
    pub fn with_secret_sink(mut self, sink: &'a dyn SecretSink) -> Self {
        self.secret_sink = Some(sink);
        self
    }

    /// List Cloudflare accounts accessible to `token`.
    pub fn list_accounts(&self, token: &Secret) -> Result<Vec<CloudflareAccount>, SetupError> {
        self.api.list_accounts(token)
    }

    /// Apply a multi-Worker [`SetupPlan`] idempotently and safely.
    pub fn apply(&self, token: &Secret, plan: &SetupPlan) -> Result<SetupReport, SetupError> {
        plan.validate()?;

        let account_id = self.resolve_account_id(token, plan.account_id.as_deref())?;
        let needs_subdomain = plan.workers.iter().any(|w| w.enable_workers_dev);
        let workers_subdomain = self.api.get_workers_subdomain(token, &account_id)?;
        if needs_subdomain && workers_subdomain.is_none() {
            return Err(SetupError::NoWorkersSubdomain);
        }

        // Snapshot existing scripts and tagged Workers upfront so D1/R2 ownership checks can verify
        // whether an already-existing database or bucket is bound to a Worker we own.
        let existing_scripts = self.api.list_workers(token, &account_id)?;
        let mut script_migration_tags: BTreeMap<String, Option<String>> = BTreeMap::new();
        for s in &existing_scripts {
            script_migration_tags.insert(s.id.clone(), s.migration_tag.clone());
        }

        let mut tagged_worker_settings: BTreeMap<String, WorkerSettings> = BTreeMap::new();
        for script in &existing_scripts {
            if let Some(settings) = self.api.get_worker_settings(token, &account_id, &script.id)? {
                if settings.has_tag(&plan.owner_tag) {
                    tagged_worker_settings.insert(script.id.clone(), settings);
                }
            }
        }

        // Pre-verify every target Worker name BEFORE creating any D1/R2 resources so a foreign Worker
        // stops the run cleanly with zero side effects.
        let mut target_existing_settings: BTreeMap<String, Option<WorkerSettings>> = BTreeMap::new();
        for worker in &plan.workers {
            let settings = self
                .api
                .get_worker_settings(token, &account_id, &worker.name)?;
            if let Some(existing) = &settings {
                if !existing.has_tag(&plan.owner_tag) {
                    return Err(SetupError::ForeignWorker {
                        worker_name: worker.name.clone(),
                        expected_tag: plan.owner_tag.clone(),
                    });
                }
            }
            target_existing_settings.insert(worker.name.clone(), settings);
        }

        let mut outcomes = Vec::with_capacity(plan.workers.len());
        for worker in &plan.workers {
            let existing = target_existing_settings
                .remove(&worker.name)
                .flatten();
            let current_mig_tag = script_migration_tags
                .get(&worker.name)
                .and_then(|t| t.as_deref());
            let outcome = self.apply_one_worker(
                token,
                &account_id,
                &plan.owner_tag,
                workers_subdomain.as_deref(),
                worker,
                existing,
                current_mig_tag,
                &tagged_worker_settings,
            )?;
            // Refresh tagged settings cache so subsequent Workers in the same plan see updated bindings.
            if let Some(updated) =
                self.api
                    .get_worker_settings(token, &account_id, &worker.name)?
            {
                if updated.has_tag(&plan.owner_tag) {
                    tagged_worker_settings.insert(worker.name.clone(), updated);
                }
            }
            outcomes.push(outcome);
        }

        Ok(SetupReport {
            account_id,
            workers_subdomain,
            workers: outcomes,
        })
    }

    /// Set, update, or remove plain-text vars on an already-managed Worker without re-uploading code.
    ///
    /// Refuses immediately with [`SetupError::ForeignWorker`] if the Worker lacks `owner_tag`.
    pub fn set_worker_vars(
        &self,
        token: &Secret,
        account_id: &str,
        owner_tag: &str,
        worker_name: &str,
        updates: &BTreeMap<String, Option<String>>,
    ) -> Result<(), SetupError> {
        crate::spec::validate_tag(owner_tag)?;
        crate::spec::validate_worker_name(worker_name)?;
        for key in updates.keys() {
            crate::spec::validate_binding_name(key)?;
            if key == OWNERSHIP_BINDING_NAME || key == MANAGED_TURN_KEY_UID_BINDING {
                return Err(SetupError::InvalidConfig(format!(
                    "cannot modify reserved ownership binding \"{key}\""
                )));
            }
        }
        let Some(existing) = self
            .api
            .get_worker_settings(token, account_id, worker_name)?
        else {
            return Err(SetupError::Api {
                operation: format!("update vars on \"{worker_name}\""),
                status: 404,
                code: None,
                message: format!("Worker \"{worker_name}\" does not exist"),
            });
        };
        if !existing.has_tag(owner_tag) {
            return Err(SetupError::ForeignWorker {
                worker_name: worker_name.to_owned(),
                expected_tag: owner_tag.to_owned(),
            });
        }

        let mut bindings: Vec<Value> = existing
            .bindings
            .into_iter()
            .filter(|b| {
                // Keep non-secret bindings (secrets are preserved via keep_bindings: ["secret_text"]).
                let btype = b.get("type").and_then(Value::as_str);
                if btype == Some("secret_text") {
                    return false;
                }
                if btype == Some("plain_text") {
                    if let Some(name) = b.get("name").and_then(Value::as_str) {
                        if updates.contains_key(name) {
                            return false;
                        }
                    }
                }
                true
            })
            .collect();

        for (name, val) in updates {
            if let Some(text) = val {
                bindings.push(json!({
                    "type": "plain_text",
                    "name": name,
                    "text": text,
                }));
            }
        }

        let tags = existing.tags;
        self.api
            .patch_worker_settings(token, account_id, worker_name, &bindings, &tags)
    }

    /// Delete a Worker ONLY if it carries `owner_tag`. Refuses untagged/foreign Workers.
    pub fn delete_managed_worker(
        &self,
        token: &Secret,
        account_id: &str,
        owner_tag: &str,
        worker_name: &str,
    ) -> Result<bool, SetupError> {
        crate::spec::validate_tag(owner_tag)?;
        crate::spec::validate_worker_name(worker_name)?;
        let Some(existing) = self
            .api
            .get_worker_settings(token, account_id, worker_name)?
        else {
            return Ok(false);
        };
        if !existing.has_tag(owner_tag) {
            return Err(SetupError::ForeignWorker {
                worker_name: worker_name.to_owned(),
                expected_tag: owner_tag.to_owned(),
            });
        }
        self.api.delete_worker(token, account_id, worker_name)?;
        Ok(true)
    }

    fn resolve_account_id(
        &self,
        token: &Secret,
        explicit: Option<&str>,
    ) -> Result<String, SetupError> {
        if let Some(id) = explicit {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                return Err(SetupError::InvalidConfig(
                    "explicit account_id must not be empty".into(),
                ));
            }
            return Ok(trimmed.to_owned());
        }
        let accounts = self.api.list_accounts(token)?;
        match accounts.as_slice() {
            [] => Err(SetupError::Api {
                operation: "list accounts".into(),
                status: 404,
                code: None,
                message: "no Cloudflare accounts are accessible to this sign-in".into(),
            }),
            [only] => Ok(only.id.clone()),
            many => Err(SetupError::MultipleAccounts {
                accounts: many
                    .iter()
                    .map(|a| (a.id.clone(), a.name.clone()))
                    .collect(),
            }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_one_worker(
        &self,
        token: &Secret,
        account_id: &str,
        owner_tag: &str,
        workers_subdomain: Option<&str>,
        worker: &WorkerSpec,
        existing_settings: Option<WorkerSettings>,
        current_migration_tag: Option<&str>,
        tagged_workers: &BTreeMap<String, WorkerSettings>,
    ) -> Result<WorkerSetupOutcome, SetupError> {
        let created = existing_settings.is_none();

        // 1. Ensure D1 databases (create new, or reuse ONLY if already bound to a tagged Worker).
        let mut d1_map = BTreeMap::new();
        for d1 in &worker.d1 {
            let uuid = self.ensure_d1_database(token, account_id, d1, tagged_workers)?;
            d1_map.insert(d1.binding.clone(), uuid);
        }

        // 2. Ensure R2 buckets (create new, or reuse ONLY if already bound to a tagged Worker).
        let mut r2_map = BTreeMap::new();
        for r2 in &worker.r2 {
            self.ensure_r2_bucket(token, account_id, r2, tagged_workers)?;
            r2_map.insert(r2.binding.clone(), r2.bucket_name.clone());
        }

        // 3. Preserve any existing crate-recorded TURN key UID binding on upgrades.
        let previous_managed_turn_uid = existing_settings
            .as_ref()
            .and_then(|s| s.plain_text_var(MANAGED_TURN_KEY_UID_BINDING))
            .map(str::to_owned);

        // 4. Build bindings, tags, and pending Durable Object migrations.
        let mut bindings = build_worker_bindings(
            worker,
            owner_tag,
            &d1_map,
            &r2_map,
            previous_managed_turn_uid.as_deref(),
        );
        let tags = merge_owner_tag(
            existing_settings.as_ref().map(|s| s.tags.as_slice()),
            owner_tag,
        );
        let pending_do_migration =
            encode_pending_do_migrations(current_migration_tag, &worker.durable_object_migrations);

        // 5. Upload prebuilt Worker bundle (preserves existing secrets on upgrades).
        self.api.upload_worker(
            token,
            account_id,
            &worker.name,
            &worker.bundle,
            &bindings,
            &tags,
            pending_do_migration.as_ref(),
            !created,
        )?;

        // 6. Apply optional ordered D1 SQL migrations idempotently.
        let mut migrations_applied = Vec::new();
        for d1 in &worker.d1 {
            if !d1.migrations.is_empty() {
                if let Some(uuid) = d1_map.get(&d1.binding) {
                    let applied = self.apply_d1_migrations(token, account_id, uuid, d1)?;
                    migrations_applied.extend(applied);
                }
            }
        }

        // 7. Reconcile Worker secrets (never overwrite existing CreateIfMissing secrets).
        let mut existing_secret_names = if worker.secrets.is_empty() && worker.turn_key.is_none() {
            BTreeSet::new()
        } else {
            self.api
                .list_worker_secrets(token, account_id, &worker.name)?
        };
        let mut secrets_written = Vec::new();
        let mut secrets_preserved = Vec::new();
        for sec in &worker.secrets {
            let already_present = existing_secret_names.contains(&sec.name);
            if already_present && sec.policy == SecretPolicy::CreateIfMissing {
                secrets_preserved.push(sec.name.clone());
                continue;
            }
            let value = match &sec.source {
                SecretSource::Provided(s) => s.clone(),
                SecretSource::GenerateRandomHex { bytes, store_entry } => {
                    let generated = generate_random_hex_secret(*bytes)?;
                    if let Some(entry_name) = store_entry {
                        let sink = self.secret_sink.ok_or_else(|| {
                            SetupError::CredentialStore(format!(
                                "no credential store configured to save generated secret \"{entry_name}\""
                            ))
                        })?;
                        sink.store_secret(entry_name, &generated)?;
                    }
                    generated
                }
            };
            self.api
                .put_worker_secret(token, account_id, &worker.name, &sec.name, &value)?;
            existing_secret_names.insert(sec.name.clone());
            secrets_written.push(sec.name.clone());
        }

        // 8. Reconcile optional Realtime TURN key.
        let (turn_key_created, turn_key_preserved, old_turn_key_deleted) =
            if let Some(turn_spec) = &worker.turn_key {
                self.reconcile_turn_key(
                    token,
                    account_id,
                    &worker.name,
                    turn_spec,
                    &existing_secret_names,
                    previous_managed_turn_uid.as_deref(),
                    &mut bindings,
                    &tags,
                )?
            } else {
                (false, false, false)
            };

        // 9. Apply cron triggers if specified.
        if !worker.crons.is_empty() {
            self.api
                .put_worker_schedules(token, account_id, &worker.name, &worker.crons)?;
        }

        // 10. Enable workers.dev subdomain if requested (ownership already verified above).
        let url = if worker.enable_workers_dev {
            self.api
                .set_worker_subdomain_enabled(token, account_id, &worker.name, true)?;
            workers_subdomain.map(|sub| format!("https://{}.{sub}.workers.dev", worker.name))
        } else {
            None
        };

        Ok(WorkerSetupOutcome {
            name: worker.name.clone(),
            url,
            created,
            d1_databases: d1_map,
            r2_buckets: r2_map,
            secrets_written,
            secrets_preserved,
            turn_key_created,
            turn_key_preserved,
            old_turn_key_deleted,
            migrations_applied,
        })
    }

    fn ensure_d1_database(
        &self,
        token: &Secret,
        account_id: &str,
        spec: &D1BindingSpec,
        tagged_workers: &BTreeMap<String, WorkerSettings>,
    ) -> Result<String, SetupError> {
        let existing = self.api.list_d1_databases(token, account_id)?;
        if let Some(found) = existing.iter().find(|d| d.name == spec.database_name) {
            let owned = tagged_workers.values().any(|w| w.binds_d1(&found.uuid));
            if !owned {
                return Err(SetupError::ForeignResource {
                    kind: "D1 database",
                    name: spec.database_name.clone(),
                });
            }
            return Ok(found.uuid.clone());
        }
        let created = self
            .api
            .create_d1_database(token, account_id, &spec.database_name)?;
        Ok(created.uuid)
    }

    fn ensure_r2_bucket(
        &self,
        token: &Secret,
        account_id: &str,
        spec: &R2BindingSpec,
        tagged_workers: &BTreeMap<String, WorkerSettings>,
    ) -> Result<(), SetupError> {
        let existing = self.api.list_r2_buckets(token, account_id)?;
        if existing.iter().any(|name| name == &spec.bucket_name) {
            let owned = tagged_workers
                .values()
                .any(|w| w.binds_r2(&spec.bucket_name));
            if !owned {
                return Err(SetupError::ForeignResource {
                    kind: "R2 bucket",
                    name: spec.bucket_name.clone(),
                });
            }
            return Ok(());
        }
        self.api
            .create_r2_bucket(token, account_id, &spec.bucket_name)
    }

    fn apply_d1_migrations(
        &self,
        token: &Secret,
        account_id: &str,
        database_uuid: &str,
        spec: &D1BindingSpec,
    ) -> Result<Vec<String>, SetupError> {
        self.api.query_d1(
            token,
            account_id,
            database_uuid,
            "CREATE TABLE IF NOT EXISTS _rightkit_migrations (name TEXT PRIMARY KEY, sha256 TEXT NOT NULL, applied_at INTEGER NOT NULL);",
            &[],
        )?;
        let rows_resp = self.api.query_d1(
            token,
            account_id,
            database_uuid,
            "SELECT name FROM _rightkit_migrations;",
            &[],
        )?;
        let mut applied_names = BTreeSet::new();
        for block in &rows_resp {
            if let Some(results) = block.get("results").and_then(Value::as_array) {
                for row in results {
                    if let Some(name) = row.get("name").and_then(Value::as_str) {
                        applied_names.insert(name.to_owned());
                    }
                }
            }
        }
        let mut newly_applied = Vec::new();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_millis()).unwrap_or(0))
            .unwrap_or(0);
        for mig in &spec.migrations {
            if applied_names.contains(&mig.name) {
                continue;
            }
            self.api
                .query_d1(token, account_id, database_uuid, &mig.sql, &[])?;
            let digest = crate::spec::sha256_hex(mig.sql.as_bytes());
            self.api.query_d1(
                token,
                account_id,
                database_uuid,
                "INSERT OR IGNORE INTO _rightkit_migrations (name, sha256, applied_at) VALUES (?, ?, ?);",
                &[json!(mig.name), json!(digest), json!(now_ms)],
            )?;
            newly_applied.push(mig.name.clone());
        }
        Ok(newly_applied)
    }

    #[allow(clippy::too_many_arguments)]
    fn reconcile_turn_key(
        &self,
        token: &Secret,
        account_id: &str,
        worker_name: &str,
        spec: &TurnKeySpec,
        existing_secret_names: &BTreeSet<String>,
        previous_managed_turn_uid: Option<&str>,
        bindings: &mut Vec<Value>,
        tags: &[String],
    ) -> Result<(bool, bool, bool), SetupError> {
        let has_id = existing_secret_names.contains(&spec.id_secret_name);
        let has_token = existing_secret_names.contains(&spec.token_secret_name);
        if has_id && has_token {
            return Ok((false, true, false));
        }

        // Create a new TURN key (falling back to caller's fallback token ONLY on MissingPermission).
        let (created, turn_api_token) = match self
            .api
            .create_turn_key(token, account_id, &spec.key_name)
        {
            Ok(k) => (k, token),
            Err(err @ SetupError::MissingPermission { .. }) => {
                if let Some(fb) = spec.fallback_api_token.as_ref() {
                    (
                        self.api.create_turn_key(fb, account_id, &spec.key_name)?,
                        fb,
                    )
                } else {
                    return Err(err);
                }
            }
            Err(err) => return Err(err),
        };

        // Put the new key ID and one-time API token straight into Worker secrets.
        let key_id_secret = Secret::new(created.uid.clone());
        self.api.put_worker_secret(
            token,
            account_id,
            worker_name,
            &spec.id_secret_name,
            &key_id_secret,
        )?;
        self.api.put_worker_secret(
            token,
            account_id,
            worker_name,
            &spec.token_secret_name,
            &created.api_token,
        )?;

        // Check the new key actually mints ICE server credentials BEFORE touching any old key.
        self.api.verify_turn_key(&created.uid, &created.api_token)?;

        // Record the crate-created public TURN key UID on the tagged Worker (never the secret token).
        bindings.retain(|b| {
            !(b.get("type").and_then(Value::as_str) == Some("plain_text")
                && b.get("name").and_then(Value::as_str) == Some(MANAGED_TURN_KEY_UID_BINDING))
        });
        bindings.push(json!({
            "type": "plain_text",
            "name": MANAGED_TURN_KEY_UID_BINDING,
            "text": created.uid,
        }));
        self.api
            .patch_worker_settings(token, account_id, worker_name, bindings, tags)?;

        // Delete the previous TURN key ONLY if this crate created it (recorded on the tagged Worker)
        // and its UID differs from the newly created key.
        let mut old_deleted = false;
        if let Some(old_uid) = previous_managed_turn_uid {
            if !old_uid.is_empty() && old_uid != created.uid {
                let existing_keys = self.api.list_turn_keys(turn_api_token, account_id)?;
                if existing_keys.iter().any(|k| k.uid == old_uid) {
                    self.api
                        .delete_turn_key(turn_api_token, account_id, old_uid)?;
                    old_deleted = true;
                }
            }
        }

        Ok((true, false, old_deleted))
    }
}

impl Default for CloudflareSetupClient<'_> {
    fn default() -> Self {
        Self::new()
    }
}

fn build_worker_bindings(
    worker: &WorkerSpec,
    owner_tag: &str,
    d1_map: &BTreeMap<String, String>,
    r2_map: &BTreeMap<String, String>,
    managed_turn_uid: Option<&str>,
) -> Vec<Value> {
    let mut bindings = Vec::new();
    for d1 in &worker.d1 {
        if let Some(uuid) = d1_map.get(&d1.binding) {
            bindings.push(json!({
                "type": "d1",
                "name": d1.binding,
                "id": uuid,
            }));
        }
    }
    for r2 in &worker.r2 {
        if let Some(bucket_name) = r2_map.get(&r2.binding) {
            bindings.push(json!({
                "type": "r2_bucket",
                "name": r2.binding,
                "bucket_name": bucket_name,
            }));
        }
    }
    for dob in &worker.durable_objects {
        bindings.push(json!({
            "type": "durable_object_namespace",
            "name": dob.binding,
            "class_name": dob.class_name,
        }));
    }
    for (name, text) in &worker.vars {
        bindings.push(json!({
            "type": "plain_text",
            "name": name,
            "text": text,
        }));
    }
    bindings.push(json!({
        "type": "plain_text",
        "name": OWNERSHIP_BINDING_NAME,
        "text": owner_tag,
    }));
    if let Some(uid) = managed_turn_uid {
        bindings.push(json!({
            "type": "plain_text",
            "name": MANAGED_TURN_KEY_UID_BINDING,
            "text": uid,
        }));
    }
    bindings
}

fn merge_owner_tag(existing: Option<&[String]>, owner_tag: &str) -> Vec<String> {
    let mut tags: Vec<String> = existing.map(<[String]>::to_vec).unwrap_or_default();
    if !tags.iter().any(|t| t == owner_tag) {
        tags.push(owner_tag.to_owned());
    }
    tags
}

fn generate_random_hex_secret(bytes: usize) -> Result<Secret, SetupError> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf)
        .map_err(|e| SetupError::Io(format!("OS random generator failed: {e}")))?;
    Ok(Secret::new(hex::encode(&buf)))
}
