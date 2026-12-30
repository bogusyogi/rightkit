//! What is created in the user's Cloudflare account, and the seam that creates it.

use std::collections::BTreeMap;

use async_trait::async_trait;
use rightkit_account_client::{AppProfile, WARD};
use rightkit_cloudflare_setup::{
    apply_over, D1BindingSpec, R2BindingSpec, Reply, Secret, SecretPolicy, SecretSource,
    SecretSpec, SetupPlan, WorkerBundle, WorkerSpec,
};

use crate::error::{Error, Result};
use crate::{HttpCall, Outbound};

/// The app id the vault Worker is claimed under.
pub const VAULT_APP: &str = WARD.id;
/// Daily clean-up of expired pairing slots, challenges and throttle rows (S11).
pub const CLEANUP_CRON: &str = "17 3 * * *";

/// One set-up or upgrade of a user's vault Worker.
pub struct ProvisionRequest {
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

/// `rightkit-cloudflare-setup`, making its calls through the host's [`Outbound`].
pub struct CloudflareSetupProvisioner<O, B> {
    pub outbound: O,
    pub bundles: B,
}

/// [`CloudflareSetupProvisioner`] under another app's names.
pub struct AppProvisioner<O, B> {
    app: &'static AppProfile,
    inner: CloudflareSetupProvisioner<O, B>,
}

impl<O, B> CloudflareSetupProvisioner<O, B> {
    /// Install `app`'s vault Worker; without this call it is Ward's.
    pub fn for_app(self, app: &'static AppProfile) -> AppProvisioner<O, B> {
        AppProvisioner { app, inner: self }
    }
}

/// The request's vars, naming `app`. Ward's are passed on unchanged.
fn app_vars(app: &AppProfile, vars: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut vars = vars.clone();
    if app.id != WARD.id {
        for name in ["ALLOWED_APPS", "RECOVERY_APP", "APP_PROFILE"] {
            vars.insert(name.to_owned(), app.id.to_owned());
        }
    }
    vars
}

/// The plan for one vault. The client's hashes must be those of `bundle`.
fn plan(app: &AppProfile, bundle: WorkerBundle, request: &ProvisionRequest) -> Result<SetupPlan> {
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
    Ok(SetupPlan {
        owner_tag: app.owner_tag.to_owned(),
        account_id: None,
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
            r2: vec![R2BindingSpec {
                binding: "BLOBS".to_owned(),
                bucket_name: app.bucket_name.to_owned(),
            }],
            durable_objects: Vec::new(),
            durable_object_migrations: Vec::new(),
            vars: app_vars(app, &request.vars),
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
        let plan = plan(&WARD, self.bundles.load().await?, request)?;
        apply(&self.outbound, plan, access_token, request.now_ms).await
    }
}

#[async_trait(?Send)]
impl<O: Outbound, B: BundleSource> Provisioner for AppProvisioner<O, B> {
    async fn provision(&self, access_token: &str, request: &ProvisionRequest) -> Result<String> {
        let plan = plan(self.app, self.inner.bundles.load().await?, request)?;
        apply(&self.inner.outbound, plan, access_token, request.now_ms).await
    }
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
    .map_err(|_| Error::new(502, "setup_failed", "Cloudflare set-up did not finish"))?;
    report
        .workers
        .into_iter()
        .next()
        .and_then(|w| w.url)
        .ok_or_else(Error::upstream)
}

/// The vars of a single-owner vault Worker sized for the free plan.
pub(crate) fn worker_vars(
    ticket_public_key_hex: &str,
    web_origin: &str,
) -> BTreeMap<String, String> {
    [
        ("DEPLOYMENT_MODE", "single-owner"),
        ("CF_PLAN", "free"),
        ("ALLOWED_APPS", VAULT_APP),
        ("RECOVERY_APP", VAULT_APP),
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
    use rightkit_cloudflare_setup::{sha256_hex, WorkerModulePart};

    use super::*;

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
        let mut request = ProvisionRequest {
            bundle_hashes: BTreeMap::from([("index.js".to_owned(), hash)]),
            vars: worker_vars(&"ab".repeat(32), "https://ward.example.com"),
            claim_secret: "made-up-claim-secret-0123456789abcdef".to_owned(),
            crons: vec![CLEANUP_CRON.to_owned()],
            now_ms: 0,
        };
        let made = plan(&WARD, bundle.clone(), &request)?;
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
        let ward = [
            "ward-vault",
            "ward-vault",
            "ward-vault-db",
            "ward-vault-blobs",
        ];
        assert_eq!(names(&made), ward);
        assert!(made.workers.iter().all(|w| w.vars == request.vars));
        let prana = plan(&rightkit_account_client::PRANA, bundle.clone(), &request)?;
        assert!(prana.validate().is_ok());
        assert!(names(&prana).iter().all(|n| !ward.contains(&n.as_str())));
        assert!(prana.workers.iter().all(|w| {
            ["ALLOWED_APPS", "RECOVERY_APP", "APP_PROFILE"]
                .iter()
                .all(|k| w.vars.get(*k).is_some_and(|v| v == "prana"))
        }));
        assert!(made.workers.iter().all(|w| w.crons == [CLEANUP_CRON]));

        request
            .bundle_hashes
            .insert("index.js".to_owned(), "00".repeat(32));
        assert!(plan(&WARD, bundle, &request).is_err_and(|e| e.code == "bundle_mismatch"));
        Ok(())
    }
}
