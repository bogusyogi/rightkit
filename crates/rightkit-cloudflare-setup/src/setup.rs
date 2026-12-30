//! Idempotent, resumable, ownership-checked Cloudflare multi-Worker setup orchestrator.

use std::collections::{BTreeMap, BTreeSet};

use crate::http::Secret;
use serde_json::{json, Value};

use crate::api::{
    encode_pending_do_migrations, CloudflareAccount, CloudflareApiClient, UploadWorkerRequest,
    WorkerSettings,
};
use crate::error::SetupError;
use crate::spec::{
    is_reserved_binding_name, sha256_hex, validate_account_id, validate_binding_name, validate_tag,
    validate_worker_name, D1BindingSpec, R2BindingSpec, SecretPolicy, SecretSource, SetupPlan,
    TurnKeySpec, WorkerSpec, MANAGED_TURN_KEY_UID_BINDING, OWNERSHIP_BINDING_NAME,
    PENDING_D1_BINDING, PENDING_R2_BINDING, PENDING_TURN_KEY_UID_BINDING,
    PREVIOUS_TURN_KEY_UID_BINDING,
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

#[cfg(all(feature = "secrets", not(target_arch = "wasm32")))]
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
    /// `(clock, random seed)` when a run must repeat exactly (`drive.rs`).
    fixed: Option<(i64, [u8; 32])>,
    secrets_made: std::cell::Cell<u32>,
}

impl<'a> CloudflareSetupClient<'a> {
    /// Construct a setup client pointing directly at `api.cloudflare.com`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new() -> Self {
        Self::with_api(CloudflareApiClient::new())
    }

    /// Construct a setup client using a custom [`CloudflareApiClient`] (for tests).
    pub fn with_api(api: CloudflareApiClient) -> Self {
        Self {
            api,
            secret_sink: None,
            fixed: None,
            secrets_made: std::cell::Cell::new(0),
        }
    }

    pub(crate) fn fixed(mut self, now_ms: i64, seed: [u8; 32]) -> Self {
        self.fixed = Some((now_ms, seed));
        self
    }

    fn now_ms(&self) -> i64 {
        match self.fixed {
            Some((now, _)) => now,
            // No clock of its own on wasm32: `drive.rs` always fixes one there.
            #[cfg(target_arch = "wasm32")]
            None => 0,
            #[cfg(not(target_arch = "wasm32"))]
            None => std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| i64::try_from(d.as_millis()).unwrap_or(0))
                .unwrap_or(0),
        }
    }

    fn random_secret(&self, bytes: usize) -> Result<Secret, SetupError> {
        let Some((_, seed)) = self.fixed else {
            return generate_random_hex_secret(bytes);
        };
        let n = self.secrets_made.get();
        self.secrets_made.set(n.wrapping_add(1));
        let mut out = String::with_capacity(bytes * 2 + 64);
        let mut block = 0u32;
        while out.len() < bytes * 2 {
            let mut input = seed.to_vec();
            input.extend_from_slice(&n.to_be_bytes());
            input.extend_from_slice(&block.to_be_bytes());
            out.push_str(&sha256_hex(&input));
            block += 1;
        }
        out.truncate(bytes * 2);
        Ok(Secret::new(out))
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
        // whether an already-existing database or bucket is bound to (or recorded as pending on) a
        // Worker we own.
        let existing_scripts = self.api.list_workers(token, &account_id)?;
        let mut script_migration_tags: BTreeMap<String, Option<String>> = BTreeMap::new();
        for s in &existing_scripts {
            script_migration_tags.insert(s.id.clone(), s.migration_tag.clone());
        }

        let mut tagged_worker_settings: BTreeMap<String, WorkerSettings> = BTreeMap::new();
        for script in &existing_scripts {
            if let Some(settings) = self
                .api
                .get_worker_settings(token, &account_id, &script.id)?
            {
                if settings.has_tag(&plan.owner_tag) {
                    tagged_worker_settings.insert(script.id.clone(), settings);
                }
            }
        }

        // Pre-verify every target Worker name and Durable Object migration tag BEFORE creating any
        // D1/R2 resources so a foreign Worker or unknown migration tag stops with zero side effects.
        let mut target_existing_settings: BTreeMap<String, Option<WorkerSettings>> =
            BTreeMap::new();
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
            let current_mig_tag = script_migration_tags
                .get(&worker.name)
                .and_then(|t| t.as_deref());
            let _ =
                encode_pending_do_migrations(current_mig_tag, &worker.durable_object_migrations)?;
            target_existing_settings.insert(worker.name.clone(), settings);
        }

        let mut outcomes = Vec::with_capacity(plan.workers.len());
        for worker in &plan.workers {
            let existing = target_existing_settings.remove(&worker.name).flatten();
            let current_mig_tag = script_migration_tags
                .get(&worker.name)
                .and_then(|t| t.as_deref());
            let outcome = self.apply_one_worker(
                token,
                &WorkerApplyCtx {
                    account_id: &account_id,
                    owner_tag: &plan.owner_tag,
                    workers_subdomain: workers_subdomain.as_deref(),
                    worker,
                    existing_settings: existing,
                    current_migration_tag: current_mig_tag,
                    tagged_workers: &tagged_worker_settings,
                },
            )?;
            if let Some(updated) = self
                .api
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
        validate_account_id(account_id)?;
        validate_tag(owner_tag)?;
        validate_worker_name(worker_name)?;
        for key in updates.keys() {
            validate_binding_name(key)?;
            if is_reserved_binding_name(key) {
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
        validate_account_id(account_id)?;
        validate_tag(owner_tag)?;
        validate_worker_name(worker_name)?;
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
            validate_account_id(trimmed)?;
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
            [only] => {
                validate_account_id(&only.id)?;
                Ok(only.id.clone())
            }
            many => Err(SetupError::MultipleAccounts {
                accounts: many
                    .iter()
                    .map(|a| (a.id.clone(), a.name.clone()))
                    .collect(),
            }),
        }
    }

    fn apply_one_worker(
        &self,
        token: &Secret,
        ctx: &WorkerApplyCtx<'_>,
    ) -> Result<WorkerSetupOutcome, SetupError> {
        let account_id = ctx.account_id;
        let owner_tag = ctx.owner_tag;
        let workers_subdomain = ctx.workers_subdomain;
        let worker = ctx.worker;
        let existing_settings = ctx.existing_settings.as_ref();
        let current_migration_tag = ctx.current_migration_tag;
        let tagged_workers = ctx.tagged_workers;
        let created = existing_settings.is_none();

        // 1. Validate DO migrations before touching any D1/R2 resource.
        let pending_do_migration =
            encode_pending_do_migrations(current_migration_tag, &worker.durable_object_migrations)?;

        // 2. Inspect existing R2 buckets and D1 databases up front. Any pre-existing name MUST be
        //    either bound to a tagged Worker OR listed in a tagged Worker's pending-intent binding.
        let existing_r2 = if worker.r2.is_empty() {
            Vec::new()
        } else {
            self.api.list_r2_buckets(token, account_id)?
        };
        let existing_d1 = if worker.d1.is_empty() {
            Vec::new()
        } else {
            self.api.list_d1_databases(token, account_id)?
        };

        let mut d1_to_create: Vec<&D1BindingSpec> = Vec::new();
        let mut d1_map = BTreeMap::new();
        for d1 in &worker.d1 {
            if let Some(found) = existing_d1.iter().find(|d| d.name == d1.database_name) {
                let owned = tagged_workers
                    .values()
                    .any(|w| w.binds_d1(&found.uuid) || w.has_pending_d1(&d1.database_name));
                if !owned {
                    return Err(SetupError::ForeignResource {
                        kind: "D1 database",
                        name: d1.database_name.clone(),
                    });
                }
                d1_map.insert(d1.binding.clone(), found.uuid.clone());
            } else {
                d1_to_create.push(d1);
            }
        }

        let mut r2_to_create: Vec<&R2BindingSpec> = Vec::new();
        let mut r2_map = BTreeMap::new();
        for r2 in &worker.r2 {
            if existing_r2.iter().any(|name| name == &r2.bucket_name) {
                let owned = tagged_workers
                    .values()
                    .any(|w| w.binds_r2(&r2.bucket_name) || w.has_pending_r2(&r2.bucket_name));
                if !owned {
                    return Err(SetupError::ForeignResource {
                        kind: "R2 bucket",
                        name: r2.bucket_name.clone(),
                    });
                }
            } else {
                r2_to_create.push(r2);
            }
            r2_map.insert(r2.binding.clone(), r2.bucket_name.clone());
        }

        let tags = merge_owner_tag(existing_settings.map(|s| s.tags.as_slice()), owner_tag);
        let turn_tracking = TurnTrackingUids {
            managed: existing_settings
                .and_then(|s| s.plain_text_var(MANAGED_TURN_KEY_UID_BINDING))
                .map(str::to_owned),
            pending: existing_settings
                .and_then(|s| s.plain_text_var(PENDING_TURN_KEY_UID_BINDING))
                .map(str::to_owned),
            retired: existing_settings
                .and_then(|s| s.plain_text_var(PREVIOUS_TURN_KEY_UID_BINDING))
                .map(str::to_owned),
        };

        // 3. Record intent FIRST on the tagged Worker before creating any absent D1/R2 resource.
        //    Because every name in d1_to_create / r2_to_create was just confirmed absent, recording
        //    them on our tagged Worker proves ownership if the network drops or process is killed
        //    after Cloudflare creates a database/bucket and before the final upload completes.
        //    The Worker's workers.dev route is only enabled at step 10, so an unbound Worker is
        //    never reachable. Nothing ever needs to be deleted on failure.
        let mut worker_exists_now = !created;
        if !d1_to_create.is_empty() || !r2_to_create.is_empty() {
            let pending_d1 = merge_pending_names(
                existing_settings.and_then(|s| s.plain_text_var(PENDING_D1_BINDING)),
                d1_to_create.iter().map(|d| d.database_name.as_str()),
            );
            let pending_r2 = merge_pending_names(
                existing_settings.and_then(|s| s.plain_text_var(PENDING_R2_BINDING)),
                r2_to_create.iter().map(|r| r.bucket_name.as_str()),
            );
            if let Some(existing) = existing_settings {
                let mut intent_bindings: Vec<Value> = existing
                    .bindings
                    .iter()
                    .filter(|b| b.get("type").and_then(Value::as_str) != Some("secret_text"))
                    .cloned()
                    .collect();
                set_reserved_var(
                    &mut intent_bindings,
                    PENDING_D1_BINDING,
                    pending_d1.as_deref(),
                );
                set_reserved_var(
                    &mut intent_bindings,
                    PENDING_R2_BINDING,
                    pending_r2.as_deref(),
                );
                self.api.patch_worker_settings(
                    token,
                    account_id,
                    &worker.name,
                    &intent_bindings,
                    &tags,
                )?;
            } else {
                let mut intent_bindings = vec![json!({
                    "type": "plain_text",
                    "name": OWNERSHIP_BINDING_NAME,
                    "text": owner_tag,
                })];
                set_reserved_var(
                    &mut intent_bindings,
                    PENDING_D1_BINDING,
                    pending_d1.as_deref(),
                );
                set_reserved_var(
                    &mut intent_bindings,
                    PENDING_R2_BINDING,
                    pending_r2.as_deref(),
                );
                self.api.upload_worker(
                    token,
                    &UploadWorkerRequest {
                        account_id,
                        worker_name: &worker.name,
                        bundle: &worker.bundle,
                        bindings: &intent_bindings,
                        tags: &tags,
                        migration: None,
                        preserve_secrets: false,
                    },
                )?;
                worker_exists_now = true;
            }
        }

        // 4. Create the absent R2 buckets and D1 databases (already recorded as ours on the Worker).
        for r2 in r2_to_create {
            self.api
                .create_r2_bucket(token, account_id, &r2.bucket_name)?;
        }
        for d1 in d1_to_create {
            let info = self
                .api
                .create_d1_database(token, account_id, &d1.database_name)?;
            d1_map.insert(d1.binding.clone(), info.uuid);
        }

        // 5. Upload the full Worker bundle with all bindings (D1 + R2 + DO + vars + extra vars from
        //    set_worker_vars) and clear PENDING_D1_BINDING / PENDING_R2_BINDING now that they are bound.
        let mut bindings = build_worker_bindings(
            worker,
            owner_tag,
            existing_settings,
            &d1_map,
            &r2_map,
            &turn_tracking,
        );
        self.api.upload_worker(
            token,
            &UploadWorkerRequest {
                account_id,
                worker_name: &worker.name,
                bundle: &worker.bundle,
                bindings: &bindings,
                tags: &tags,
                migration: pending_do_migration.as_ref(),
                preserve_secrets: worker_exists_now,
            },
        )?;

        // 6. Apply optional ordered D1 SQL migrations (atomic batch per migration + sha256 check).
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
                    let generated = self.random_secret(*bytes)?;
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
                    &TurnReconcileCtx {
                        account_id,
                        worker_name: &worker.name,
                        spec: turn_spec,
                        existing_secret_names: &existing_secret_names,
                        tracking: &turn_tracking,
                        tags: &tags,
                    },
                    &mut bindings,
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
            "SELECT name, sha256 FROM _rightkit_migrations;",
            &[],
        )?;
        let mut applied_hashes: BTreeMap<String, String> = BTreeMap::new();
        for block in &rows_resp {
            if let Some(results) = block.get("results").and_then(Value::as_array) {
                for row in results {
                    if let (Some(name), Some(hash)) = (
                        row.get("name").and_then(Value::as_str),
                        row.get("sha256").and_then(Value::as_str),
                    ) {
                        applied_hashes.insert(name.to_owned(), hash.to_owned());
                    }
                }
            }
        }
        let mut newly_applied = Vec::new();
        let now_ms = self.now_ms();
        for mig in &spec.migrations {
            let digest = sha256_hex(mig.sql.as_bytes());
            if let Some(recorded_sha) = applied_hashes.get(&mig.name) {
                if recorded_sha != &digest {
                    return Err(SetupError::InvalidConfig(format!(
                        "D1 migration \"{}\" was modified after being applied (recorded sha256 {}, plan sha256 {})",
                        mig.name, recorded_sha, digest
                    )));
                }
                continue;
            }
            // Send migration DDL/DML and its record in one single D1 batch query so Cloudflare
            // rolls back the entire batch on error (never leaving an unrecorded half-applied migration).
            let sql_body = mig.sql.trim();
            let sep = if sql_body.ends_with(';') { "\n" } else { ";\n" };
            let batch_sql = format!(
                "{sql_body}{sep}INSERT INTO _rightkit_migrations (name, sha256, applied_at) VALUES ('{}', '{}', {now_ms});",
                mig.name, digest
            );
            self.api
                .query_d1(token, account_id, database_uuid, &batch_sql, &[])?;
            newly_applied.push(mig.name.clone());
        }
        Ok(newly_applied)
    }

    fn reconcile_turn_key(
        &self,
        token: &Secret,
        ctx: &TurnReconcileCtx<'_>,
        bindings: &mut Vec<Value>,
    ) -> Result<(bool, bool, bool), SetupError> {
        let account_id = ctx.account_id;
        let worker_name = ctx.worker_name;
        let spec = ctx.spec;
        let existing_secret_names = ctx.existing_secret_names;
        let previous_managed_turn_uid = ctx.tracking.managed.as_deref();
        let pending_turn_uid = ctx.tracking.pending.as_deref().filter(|s| !s.is_empty());
        let retired_turn_uid = ctx.tracking.retired.as_deref().filter(|s| !s.is_empty());
        let tags = ctx.tags;

        // 1. Finish deleting any retired PREVIOUS TURN key first so we never overwrite an
        //    undeleted PREVIOUS record. Propagate delete errors; only clear PREVIOUS once gone.
        let mut old_deleted = false;
        if let Some(old_uid) = retired_turn_uid {
            old_deleted = self.delete_turn_key_if_present(
                token,
                spec.fallback_api_token.as_ref(),
                account_id,
                old_uid,
            )?;
            set_reserved_var(bindings, PREVIOUS_TURN_KEY_UID_BINDING, None);
            self.api
                .patch_worker_settings(token, account_id, worker_name, bindings, tags)?;
        }

        // 2. Never promote a PENDING record based on secret names alone: secrets cannot be read
        //    back, so a crash between writing TURN_KEY_ID and TURN_KEY_API_TOKEN (or a lost reply)
        //    could leave a mismatched pair. If PENDING exists, always delete it (propagating errors
        //    so we never lose track of the key) and issue a fresh verified pair.
        let had_pending = pending_turn_uid.is_some();
        if let Some(stale_pending) = pending_turn_uid {
            let _ = self.delete_turn_key_if_present(
                token,
                spec.fallback_api_token.as_ref(),
                account_id,
                stale_pending,
            )?;
            set_reserved_var(bindings, PENDING_TURN_KEY_UID_BINDING, None);
            self.api
                .patch_worker_settings(token, account_id, worker_name, bindings, tags)?;
        }

        let has_id = existing_secret_names.contains(&spec.id_secret_name);
        let has_token = existing_secret_names.contains(&spec.token_secret_name);
        if !had_pending && has_id && has_token {
            return Ok((false, true, old_deleted));
        }

        // 3. Create a new TURN key (fallback token is used ONLY on MissingPermission / HTTP 403,
        //    never on Unauthorized / HTTP 401).
        let (created, turn_api_token) =
            match self.api.create_turn_key(token, account_id, &spec.key_name) {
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

        // 4. Verify live ICE credential minting BEFORE writing Worker secrets.
        //    If verification fails, delete the broken new key (if delete fails, record PENDING so
        //    the next run deletes it) and leave Worker secrets and any old key untouched.
        if let Err(err) = self.api.verify_turn_key(&created.uid, &created.api_token) {
            if self
                .api
                .delete_turn_key(turn_api_token, account_id, &created.uid)
                .is_err()
            {
                set_reserved_var(bindings, PENDING_TURN_KEY_UID_BINDING, Some(&created.uid));
                let _ =
                    self.api
                        .patch_worker_settings(token, account_id, worker_name, bindings, tags);
            }
            return Err(err);
        }

        // 5. Record PENDING_TURN_KEY_UID_BINDING on the tagged Worker BEFORE uploading secrets.
        //    If either secret write fails or its reply is lost, LEAVE PENDING in place (do NOT
        //    delete the key or clear PENDING here) so the next run deterministically deletes the
        //    pending key and installs a fresh, consistent pair.
        set_reserved_var(bindings, PENDING_TURN_KEY_UID_BINDING, Some(&created.uid));
        if let Err(err) =
            self.api
                .patch_worker_settings(token, account_id, worker_name, bindings, tags)
        {
            let _ = self
                .api
                .delete_turn_key(turn_api_token, account_id, &created.uid);
            return Err(err);
        }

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

        // 6. Both secrets landed cleanly. Promote PENDING -> MANAGED and record any prior
        //    crate-managed UID as PREVIOUS before deleting the old key.
        let old_to_delete = previous_managed_turn_uid
            .filter(|uid| !uid.is_empty() && *uid != created.uid)
            .map(str::to_owned);
        set_reserved_var(bindings, MANAGED_TURN_KEY_UID_BINDING, Some(&created.uid));
        set_reserved_var(bindings, PENDING_TURN_KEY_UID_BINDING, None);
        set_reserved_var(
            bindings,
            PREVIOUS_TURN_KEY_UID_BINDING,
            old_to_delete.as_deref(),
        );
        self.api
            .patch_worker_settings(token, account_id, worker_name, bindings, tags)?;

        // 7. Delete the old TURN key ONLY if this crate created it, then clear PREVIOUS.
        if let Some(old_uid) = old_to_delete {
            let deleted_now = self.delete_turn_key_if_present(
                turn_api_token,
                spec.fallback_api_token.as_ref(),
                account_id,
                &old_uid,
            )?;
            old_deleted = old_deleted || deleted_now;
            set_reserved_var(bindings, PREVIOUS_TURN_KEY_UID_BINDING, None);
            self.api
                .patch_worker_settings(token, account_id, worker_name, bindings, tags)?;
        }

        Ok((true, false, old_deleted))
    }

    fn delete_turn_key_if_present(
        &self,
        primary_token: &Secret,
        fallback_token: Option<&Secret>,
        account_id: &str,
        key_uid: &str,
    ) -> Result<bool, SetupError> {
        let (keys, delete_token) = match self.api.list_turn_keys(primary_token, account_id) {
            Ok(list) => (list, primary_token),
            Err(err @ SetupError::MissingPermission { .. }) => {
                if let Some(fb) = fallback_token {
                    (self.api.list_turn_keys(fb, account_id)?, fb)
                } else {
                    return Err(err);
                }
            }
            Err(err) => return Err(err),
        };
        if keys.iter().any(|k| k.uid == key_uid) {
            self.api
                .delete_turn_key(delete_token, account_id, key_uid)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for CloudflareSetupClient<'_> {
    fn default() -> Self {
        Self::new()
    }
}

struct WorkerApplyCtx<'a> {
    account_id: &'a str,
    owner_tag: &'a str,
    workers_subdomain: Option<&'a str>,
    worker: &'a WorkerSpec,
    existing_settings: Option<WorkerSettings>,
    current_migration_tag: Option<&'a str>,
    tagged_workers: &'a BTreeMap<String, WorkerSettings>,
}

struct TurnTrackingUids {
    managed: Option<String>,
    pending: Option<String>,
    retired: Option<String>,
}

struct TurnReconcileCtx<'a> {
    account_id: &'a str,
    worker_name: &'a str,
    spec: &'a TurnKeySpec,
    existing_secret_names: &'a BTreeSet<String>,
    tracking: &'a TurnTrackingUids,
    tags: &'a [String],
}

fn build_worker_bindings(
    worker: &WorkerSpec,
    owner_tag: &str,
    existing_settings: Option<&WorkerSettings>,
    d1_map: &BTreeMap<String, String>,
    r2_map: &BTreeMap<String, String>,
    turn_tracking: &TurnTrackingUids,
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
    // Carry forward extra plain_text vars set out-of-band via `set_worker_vars` (such as
    // OWNER_ROOT_SIGN_KEY) so subsequent `apply` upgrades never drop them.
    if let Some(existing) = existing_settings {
        for b in &existing.bindings {
            let is_plain = b.get("type").and_then(Value::as_str) == Some("plain_text");
            if !is_plain {
                continue;
            }
            if let (Some(name), Some(text)) = (
                b.get("name").and_then(Value::as_str),
                b.get("text").and_then(Value::as_str),
            ) {
                if !worker.vars.contains_key(name) && !is_reserved_binding_name(name) {
                    bindings.push(json!({
                        "type": "plain_text",
                        "name": name,
                        "text": text,
                    }));
                }
            }
        }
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
    if let Some(uid) = turn_tracking.managed.as_deref() {
        bindings.push(json!({
            "type": "plain_text",
            "name": MANAGED_TURN_KEY_UID_BINDING,
            "text": uid,
        }));
    }
    if let Some(uid) = turn_tracking.pending.as_deref() {
        bindings.push(json!({
            "type": "plain_text",
            "name": PENDING_TURN_KEY_UID_BINDING,
            "text": uid,
        }));
    }
    if let Some(uid) = turn_tracking.retired.as_deref() {
        bindings.push(json!({
            "type": "plain_text",
            "name": PREVIOUS_TURN_KEY_UID_BINDING,
            "text": uid,
        }));
    }
    bindings
}

fn merge_pending_names<'a>(
    existing: Option<&str>,
    adding: impl Iterator<Item = &'a str>,
) -> Option<String> {
    let mut set = BTreeSet::new();
    if let Some(raw) = existing {
        for name in raw.split(',').filter(|s| !s.is_empty()) {
            set.insert(name.to_owned());
        }
    }
    for name in adding {
        if !name.is_empty() {
            set.insert(name.to_owned());
        }
    }
    if set.is_empty() {
        None
    } else {
        Some(set.into_iter().collect::<Vec<_>>().join(","))
    }
}

fn set_reserved_var(bindings: &mut Vec<Value>, name: &str, value: Option<&str>) {
    bindings.retain(|b| {
        !(b.get("type").and_then(Value::as_str) == Some("plain_text")
            && b.get("name").and_then(Value::as_str) == Some(name))
    });
    if let Some(text) = value {
        bindings.push(json!({
            "type": "plain_text",
            "name": name,
            "text": text,
        }));
    }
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
