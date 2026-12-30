//! What is created in the user's Cloudflare account, and the seam that creates it.

use std::collections::BTreeMap;

use async_trait::async_trait;
use rightkit_cloudflare_setup::{
    apply_over, D1BindingSpec, R2BindingSpec, Reply, Secret, SecretPolicy, SecretSource,
    SecretSpec, SetupPlan, WorkerBundle, WorkerSpec,
};

use crate::error::{Error, Result};
use crate::{HttpCall, Outbound};

/// The app id the vault Worker is claimed under.
pub const VAULT_APP: &str = "ward";
/// Daily clean-up of expired pairing slots, challenges and throttle rows (S11).
pub const CLEANUP_CRON: &str = "17 3 * * *";
const OWNER_TAG: &str = "ward-vault";
const WORKER_NAME: &str = "ward-vault";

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

/// The plan for one vault. The client's hashes must be those of `bundle`.
fn plan(bundle: WorkerBundle, request: &ProvisionRequest) -> Result<SetupPlan> {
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
        owner_tag: OWNER_TAG.to_owned(),
        account_id: None,
        allow_paid_plan: false,
        workers: vec![WorkerSpec {
            name: WORKER_NAME.to_owned(),
            bundle,
            d1: vec![D1BindingSpec {
                binding: "DB_0".to_owned(),
                database_name: "ward-vault-db".to_owned(),
                // The Worker applies its own migrations on first request.
                migrations: Vec::new(),
            }],
            r2: vec![R2BindingSpec {
                binding: "BLOBS".to_owned(),
                bucket_name: "ward-vault-blobs".to_owned(),
            }],
            durable_objects: Vec::new(),
            durable_object_migrations: Vec::new(),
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
        let plan = plan(self.bundles.load().await?, request)?;
        let outbound = &self.outbound;
        let report = apply_over(
            &plan,
            &Secret::new(access_token),
            request.now_ms,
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
        let made = plan(bundle.clone(), &request)?;
        assert!(made.validate().is_ok());
        assert!(made.workers.iter().all(|w| w.crons == [CLEANUP_CRON]));

        request
            .bundle_hashes
            .insert("index.js".to_owned(), "00".repeat(32));
        assert!(plan(bundle, &request).is_err_and(|e| e.code == "bundle_mismatch"));
        Ok(())
    }
}
