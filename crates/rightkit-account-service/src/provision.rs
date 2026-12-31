//! What is created in the user's Cloudflare account, and the seam that creates it.

use std::collections::BTreeMap;

use async_trait::async_trait;
use rightkit_account_client::AppProfile;
use rightkit_cloudflare_setup::{
    apply_over, D1BindingSpec, DurableObjectBinding, DurableObjectMigration, R2BindingSpec, Reply,
    Secret, SecretPolicy, SecretSource, SecretSpec, SetupPlan, WorkerBundle, WorkerSpec,
};
use serde_json::Value;

use crate::cloudflare::CF_API_BASE;
use crate::error::{Error, Result};
use crate::{HttpCall, Outbound};

/// Daily clean-up of expired pairing slots, challenges and throttle rows (S11).
pub const CLEANUP_CRON: &str = "17 3 * * *";

/// One set-up or upgrade of a user's vault Worker.
pub struct ProvisionRequest {
    /// Whose vault: the Worker, its database, bucket and settings are named for it.
    pub app: &'static AppProfile,
    /// The id of the Cloudflare account it goes to, which the person owns.
    pub cloudflare_account: String,
    /// File path to SHA-256 hex of the Worker bundle the client expects to be installed.
    pub bundle_hashes: BTreeMap<String, String>,
    /// Plain-text bindings.
    pub vars: BTreeMap<String, String>,
    /// `ENROLMENT_CLAIM_SECRET`, generated for this request.
    pub claim_secret: String,
    pub crons: Vec<String>,
    pub now_ms: i64,
}

#[async_trait(?Send)]
pub trait Provisioner {
    /// Create or upgrade the Worker, its database, bucket and schedule with `access_token`, and
    /// return its `https://` origin. The token is revoked by the caller afterwards.
    async fn provision(&self, access_token: &str, request: &ProvisionRequest) -> Result<String>;
}

/// Where the host keeps the vault Worker bundle it installs.
#[async_trait(?Send)]
pub trait BundleSource {
    async fn load(&self) -> Result<WorkerBundle>;
}

/// The vault Worker's name in `@rightkit/cloudflare-workers`, and the folder of its files there.
#[cfg(any(
    all(feature = "server", not(target_arch = "wasm32")),
    all(feature = "worker-host", target_arch = "wasm32")
))]
const VAULT_WORKER: &str = "vault-sync";

/// `manifest.json` of `@rightkit/cloudflare-workers`: the Workers it holds, by name.
#[cfg(any(
    all(feature = "server", not(target_arch = "wasm32")),
    all(feature = "worker-host", target_arch = "wasm32")
))]
#[derive(serde::Deserialize)]
struct Package {
    schema: String,
    workers: BTreeMap<String, Manifest>,
}

/// One Worker of the package: what it needs and its files.
#[cfg(any(
    all(feature = "server", not(target_arch = "wasm32")),
    all(feature = "worker-host", target_arch = "wasm32")
))]
#[derive(serde::Deserialize)]
pub(crate) struct Manifest {
    main_module: String,
    compatibility_date: String,
    #[serde(default)]
    compatibility_flags: Vec<String>,
    pub files: Vec<ManifestFile>,
}

#[cfg(any(
    all(feature = "server", not(target_arch = "wasm32")),
    all(feature = "worker-host", target_arch = "wasm32")
))]
#[derive(serde::Deserialize)]
pub(crate) struct ManifestFile {
    pub path: String,
    content_type: String,
    sha256: String,
}

#[cfg(any(
    all(feature = "server", not(target_arch = "wasm32")),
    all(feature = "worker-host", target_arch = "wasm32")
))]
impl Manifest {
    pub fn read(json: &[u8]) -> Result<Self> {
        let mut package: Package = serde_json::from_slice(json).map_err(|_| Error::storage())?;
        if package.schema != "rightkit-cloudflare-workers/1" {
            return Err(Error::storage());
        }
        package
            .workers
            .remove(VAULT_WORKER)
            .ok_or_else(Error::storage)
    }

    /// Where the package keeps `file`.
    pub fn place(file: &ManifestFile) -> String {
        format!("{VAULT_WORKER}/{}", file.path)
    }

    /// The bundle, given what each of [`Self::files`] holds, in order. The set-up checks the hashes.
    pub fn bundle(self, contents: Vec<Vec<u8>>) -> WorkerBundle {
        WorkerBundle {
            main_module: self.main_module,
            compatibility_date: self.compatibility_date,
            compatibility_flags: self.compatibility_flags,
            parts: self
                .files
                .into_iter()
                .zip(contents)
                .map(
                    |(file, content)| rightkit_cloudflare_setup::WorkerModulePart {
                        content,
                        name: file.path,
                        content_type: file.content_type,
                        sha256: file.sha256,
                    },
                )
                .collect(),
        }
    }
}

/// `rightkit-cloudflare-setup`, making its calls through the host's [`Outbound`].
pub struct CloudflareSetupProvisioner<O, B> {
    pub outbound: O,
    pub bundles: B,
}

/// The Worker's Durable Object class for the live line.
const LIVE_LINE: &str = "LiveLine";

/// Cloudflare refuses a Worker that names a class its code does not export, and a bundle older than the live line has none.
fn exports_live_line(bundle: &WorkerBundle) -> bool {
    bundle
        .parts
        .iter()
        .filter(|part| part.name == bundle.main_module)
        .any(|part| {
            part.content
                .windows(LIVE_LINE.len())
                .any(|at| at == LIVE_LINE.as_bytes())
        })
}

/// The plan for one vault. The client's hashes must be those of `bundle`.
fn plan(bundle: WorkerBundle, request: &ProvisionRequest) -> Result<SetupPlan> {
    let app = request.app;
    let ours = bundle.parts.len() == request.bundle_hashes.len()
        && bundle
            .parts
            .iter()
            .all(|part| request.bundle_hashes.get(&part.name) == Some(&part.sha256));
    if !ours {
        return Err(Error::new(
            409,
            "bundle_mismatch",
            "the app expects another version of the vault",
        ));
    }
    let live = exports_live_line(&bundle);
    Ok(SetupPlan {
        owner_tag: app.owner_tag.to_owned(),
        account_id: Some(request.cloudflare_account.clone()),
        allow_paid_plan: false,
        workers: vec![WorkerSpec {
            name: app.worker_name.to_owned(),
            bundle,
            d1: vec![D1BindingSpec {
                binding: "DB_0".to_owned(),
                database_name: app.database_name.to_owned(),
                // The Worker applies its own migrations on first request.
                migrations: Vec::new(),
            }],
            // No bucket: Cloudflare gives one only after a checkout with a payment method, which a new account has not
            // been through. The Worker keeps the vault without it and answers `blob_store_unavailable` for files. A bucket
            // the Worker already has is added by the provisioner.
            r2: Vec::new(),
            durable_objects: live
                .then(|| DurableObjectBinding {
                    binding: "LIVE".to_owned(),
                    class_name: LIVE_LINE.to_owned(),
                })
                .into_iter()
                .collect(),
            durable_object_migrations: live
                .then(|| DurableObjectMigration {
                    tag: "v1".to_owned(),
                    new_sqlite_classes: vec![LIVE_LINE.to_owned()],
                    ..DurableObjectMigration::default()
                })
                .into_iter()
                .collect(),
            vars: request.vars.clone(),
            secrets: vec![SecretSpec {
                name: "ENROLMENT_CLAIM_SECRET".to_owned(),
                source: SecretSource::Provided(Secret::new(request.claim_secret.clone())),
                policy: SecretPolicy::Overwrite,
            }],
            turn_key: None,
            crons: request.crons.clone(),
            enable_workers_dev: true,
        }],
    })
}

#[async_trait(?Send)]
impl<O: Outbound, B: BundleSource> Provisioner for CloudflareSetupProvisioner<O, B> {
    async fn provision(&self, access_token: &str, request: &ProvisionRequest) -> Result<String> {
        let mut plan = plan(self.bundles.load().await?, request)?;
        if let Some(worker) = plan.workers.first_mut() {
            worker.r2 = bound_buckets(
                &self.outbound,
                access_token,
                &request.cloudflare_account,
                &worker.name,
            )
            .await?;
        }
        apply(&self.outbound, plan, access_token, request.now_ms).await
    }
}

fn setup_failed() -> Error {
    Error::new(502, "setup_failed", "Cloudflare set-up did not finish")
}

/// The buckets the Worker already has. An upload drops every bucket it is not given, so an answer that cannot be read
/// stops the set-up.
async fn bound_buckets<O: Outbound>(
    outbound: &O,
    access_token: &str,
    account: &str,
    worker: &str,
) -> Result<Vec<R2BindingSpec>> {
    let reply = outbound
        .send(HttpCall {
            method: "GET",
            url: format!("{CF_API_BASE}/accounts/{account}/workers/scripts/{worker}/settings"),
            headers: vec![("authorization", format!("Bearer {access_token}"))],
            body: None,
        })
        .await
        .map_err(|_| setup_failed())?;
    if reply.status == 404 {
        return Ok(Vec::new());
    }
    if reply.status != 200 {
        return Err(setup_failed());
    }
    let body: Value = serde_json::from_slice(&reply.body).map_err(|_| setup_failed())?;
    let settings = body
        .get("result")
        .filter(|r| r.is_object())
        .ok_or_else(setup_failed)?;
    settings
        .get("bindings")
        .and_then(Value::as_array)
        .ok_or_else(setup_failed)?
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("r2_bucket"))
        .map(|b| -> Result<R2BindingSpec> {
            let text = |name: &str| b.get(name).and_then(Value::as_str).map(str::to_owned);
            Ok(R2BindingSpec {
                binding: text("name").ok_or_else(setup_failed)?,
                bucket_name: text("bucket_name").ok_or_else(setup_failed)?,
            })
        })
        .collect()
}

async fn apply<O: Outbound>(
    outbound: &O,
    plan: SetupPlan,
    access_token: &str,
    now_ms: i64,
) -> Result<String> {
    let report = apply_over(
        &plan,
        &Secret::new(access_token),
        now_ms,
        |call| async move {
            let reply = outbound
                .send(HttpCall {
                    method: call.method,
                    url: call.url,
                    headers: call.headers,
                    body: call.body,
                })
                .await
                .map_err(|e| e.code.to_owned())?;
            Ok(Reply {
                status: reply.status,
                body: reply.body,
            })
        },
    )
    .await
    // The setup error can quote Cloudflare's reply, so only a fixed message goes back.
    .map_err(|_| setup_failed())?;
    report
        .workers
        .into_iter()
        .next()
        .and_then(|w| w.url)
        .ok_or_else(Error::upstream)
}

/// The vars of a single-owner vault Worker sized for the free plan.
pub(crate) fn worker_vars(
    app: &AppProfile,
    ticket_public_key_hex: &str,
    web_origin: &str,
) -> BTreeMap<String, String> {
    [
        ("DEPLOYMENT_MODE", "single-owner"),
        ("CF_PLAN", "free"),
        ("APP_PROFILE", app.id),
        ("ALLOWED_APPS", app.id),
        ("RECOVERY_APP", app.id),
        ("MAX_SAVE_RECORDS", "35"),
        ("RATE_LIMIT_PER_MINUTE", "1200"),
        ("ACCOUNT_STORAGE_CAP_BYTES", "262144000"),
        ("FILE_STORAGE_CAP_BYTES", "1073741824"),
        ("BLOB_SPILL_BYTES", "65536"),
        ("WEB_ORIGINS", web_origin),
        ("ACCESS_TICKET_PUBLIC_KEY", ticket_public_key_hex),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect()
}

#[cfg(test)]
mod tests {
    use rightkit_account_client::{PRANA, WARD};
    use rightkit_cloudflare_setup::{sha256_hex, WorkerModulePart};

    use super::*;

    #[test]
    fn the_live_line_is_asked_for_only_when_the_bundle_has_it() -> Result<()> {
        for (code, live) in [
            ("export default {}", 0),
            ("export { LiveLine, app as default }", 1),
        ] {
            let hash = sha256_hex(code.as_bytes());
            let bundle = WorkerBundle {
                main_module: "index.js".to_owned(),
                compatibility_date: "2026-04-01".to_owned(),
                compatibility_flags: Vec::new(),
                parts: vec![WorkerModulePart {
                    name: "index.js".to_owned(),
                    content_type: "application/javascript+module".to_owned(),
                    content: code.as_bytes().to_vec(),
                    sha256: hash.clone(),
                }],
            };
            let made = plan(
                bundle,
                &ProvisionRequest {
                    app: &WARD,
                    cloudflare_account: "0123456789abcdef0123456789abcdef".to_owned(),
                    bundle_hashes: BTreeMap::from([("index.js".to_owned(), hash)]),
                    vars: worker_vars(&WARD, &"ab".repeat(32), "https://ward.example.com"),
                    claim_secret: "made-up-claim-secret-0123456789abcdef".to_owned(),
                    crons: vec![CLEANUP_CRON.to_owned()],
                    now_ms: 0,
                },
            )?;
            assert!(made.validate().is_ok());
            assert!(made
                .workers
                .iter()
                .all(|w| w.durable_objects.len() == live
                    && w.durable_object_migrations.len() == live));
        }
        Ok(())
    }

    #[test]
    fn the_plan_passes_the_setup_crate_checks_and_pins_the_bundle() -> Result<()> {
        let code = b"export default {}".to_vec();
        let hash = sha256_hex(&code);
        let bundle = WorkerBundle {
            main_module: "index.js".to_owned(),
            compatibility_date: "2026-04-01".to_owned(),
            compatibility_flags: Vec::new(),
            parts: vec![WorkerModulePart {
                name: "index.js".to_owned(),
                content_type: "application/javascript+module".to_owned(),
                content: code,
                sha256: hash.clone(),
            }],
        };
        let request = |app: &'static AppProfile| ProvisionRequest {
            app,
            cloudflare_account: "0123456789abcdef0123456789abcdef".to_owned(),
            bundle_hashes: BTreeMap::from([("index.js".to_owned(), hash.clone())]),
            vars: worker_vars(app, &"ab".repeat(32), "https://ward.example.com"),
            claim_secret: "made-up-claim-secret-0123456789abcdef".to_owned(),
            crons: vec![CLEANUP_CRON.to_owned()],
            now_ms: 0,
        };
        let made = plan(bundle.clone(), &request(&WARD))?;
        assert!(made.validate().is_ok());
        // Ward's names are the released ones; Prana's share none with them.
        let names = |plan: &SetupPlan| {
            plan.workers
                .iter()
                .flat_map(|w| {
                    [plan.owner_tag.clone(), w.name.clone()]
                        .into_iter()
                        .chain(w.d1.iter().map(|d| d.database_name.clone()))
                        .chain(w.r2.iter().map(|r| r.bucket_name.clone()))
                })
                .collect::<Vec<_>>()
        };
        let ward = ["ward-vault", "ward-vault", "ward-vault-db"];
        assert_eq!(names(&made), ward);
        let prana = plan(bundle.clone(), &request(&PRANA))?;
        assert!(prana.validate().is_ok());
        assert!(names(&prana).iter().all(|n| !ward.contains(&n.as_str())));
        for (plan, id) in [(&made, "ward"), (&prana, "prana")] {
            assert!(plan.workers.iter().all(|w| {
                ["ALLOWED_APPS", "RECOVERY_APP", "APP_PROFILE"]
                    .iter()
                    .all(|k| w.vars.get(*k).is_some_and(|v| v == id))
            }));
        }
        assert!(made.workers.iter().all(|w| w.crons == [CLEANUP_CRON]));

        let mut other = request(&WARD);
        other
            .bundle_hashes
            .insert("index.js".to_owned(), "00".repeat(32));
        assert!(plan(bundle, &other).is_err_and(|e| e.code == "bundle_mismatch"));
        Ok(())
    }
}
