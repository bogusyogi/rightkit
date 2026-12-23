//! First-run acceptance of the app's legal documents (RightKit M14, ledger A452).
//!
//! The receipt is native. `rightkit-tauri-shell`'s `LegalReceiptService` owns
//! `rightkit_legal_receipt_{read,create,reset}`: the renderer DECLARES what it showed
//! (`createNativeLegalReceiptPort`), the service compares the declaration with the manifest built
//! here from the app's manifest file (version, hash and the document list, field for field),
//! stamps its own UTC time and stores the record in a settings document of its own
//! (atomic write, backup, cross-process lock). A fresh install holds no receipt.

use rightkit_app_settings::Document;
use rightkit_tauri_shell::host::{
    DeclaredDocument, DocumentReceiptStore, HostError, LegalManifest, LegalReceiptService,
};
use serde::Deserialize;

/// The legal documents the app requires, and where the receipt is kept.
pub struct LegalConfig {
    /// The text of the app's manifest file.
    pub manifest_text: &'static str,
    /// The `acceptanceVersion` this build requires.
    pub acceptance_version: &'static str,
    /// The receipt document, in the data folder.
    pub receipt_file: &'static str,
    pub receipt_namespace: &'static str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFile {
    acceptance_version: String,
    documents: Vec<ManifestDocument>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestDocument {
    id: String,
    role: String,
    title: String,
    version: String,
    sha256: String,
    public_url: String,
    treatment: String,
    material: bool,
}

/// The native manifest: the document set the gate shows, in manifest order, as the renderer
/// declares it (`publicUrl` is the declared `url`). The documents hash covers the material documents
/// only, so new third-party notices never ask for the agreement again.
fn manifest_from(config: &LegalConfig) -> Result<LegalManifest, HostError> {
    let file: ManifestFile = serde_json::from_str(config.manifest_text)
        .map_err(|_| HostError::invalid("the legal manifest is not readable"))?;
    if file.acceptance_version != config.acceptance_version {
        return Err(HostError::invalid(
            "the legal manifest is not the acceptance version this build requires",
        ));
    }
    let documents = file
        .documents
        .into_iter()
        .map(|d| DeclaredDocument {
            id: Some(d.id),
            role: Some(d.role),
            title: Some(d.title),
            url: Some(d.public_url),
            version: Some(d.version),
            sha256: Some(d.sha256),
            treatment: Some(d.treatment),
            material: Some(d.material),
        })
        .collect();
    let material = LegalManifest::from_browser_manifest_json(config.manifest_text)?;
    LegalManifest::new(
        file.acceptance_version,
        material.documents_hash(),
        documents,
    )
}

/// The receipt service the host registers: the manifest above over the receipt document. A fresh
/// install holds no receipt, so the first-run gate shows until the renderer declares acceptance.
pub(super) fn legal_receipt_service(
    config: &LegalConfig,
) -> Result<LegalReceiptService, HostError> {
    let manifest = manifest_from(config)?;
    let document = Document::open_path(
        rightkit_mail_store::db::data_dir().join(config.receipt_file),
        config.receipt_namespace,
    )
    .map_err(|error| {
        rightkit_mail_engine::write_perf_diag(&format!("legal receipt open failed: {error}"));
        HostError::new(
            "legal_store_failed",
            "the legal receipt could not be opened",
        )
    })?;
    Ok(LegalReceiptService::new(
        manifest,
        DocumentReceiptStore::new(document),
    ))
}

#[cfg(test)]
mod legal_tests;
