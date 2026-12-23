//! The native agreement receipt behind the shell's `rightkit_legal_receipt_*` commands. The page
//! declares what it showed; the shell compares it with the manifest compiled in here, stamps the
//! time and stores the record in `legal-receipt.json`.
//!
//! Earlier versions kept the receipt in the page's own storage. The page hands that one over once,
//! before its first read, so nobody who accepted the current agreement is asked again. After any
//! read the receipt document exists, and the shell takes no second hand-over.

use rightkit_app_settings::Document;
use rightkit_tauri_shell::caller_gate;
use rightkit_tauri_shell::host::{
    legal::{legal_for, EligibilityBasis},
    DocumentReceiptStore, HostError, HostServices, LegalManifest, LegalReceiptService, LegalRecord,
};
use serde::Deserialize;
use std::sync::{Mutex, PoisonError};
use tauri::{Manager, Webview, Wry};

const RECEIPT_FILE: &str = "legal-receipt.json";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contract {
    acceptance_version: String,
    material_sha256: String,
}

/// The record earlier versions kept in the page's storage.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageReceipt {
    legal_acceptance_version: String,
    legal_accepted_at: String,
    legal_eligibility_basis: EligibilityBasis,
    legal_material_sha256: String,
}

/// The page's receipt between the hand-over and the read that stores it.
static HANDED_OVER: Mutex<Option<LegalRecord>> = Mutex::new(None);

fn manifest() -> Result<LegalManifest, String> {
    let config = crate::shell_config::config();
    let manifest = LegalManifest::from_browser_manifest_json(config.legal_manifest)
        .map_err(|e| e.to_string())?;
    let contract: Contract =
        serde_json::from_str(config.legal_contract).map_err(|e| e.to_string())?;
    if contract.acceptance_version != manifest.version()
        || contract.material_sha256 != manifest.documents_hash()
    {
        return Err("legal-contract.json is out of step with legal-manifest.json".into());
    }
    Ok(manifest)
}

/// The service to register. A failure must stop the start: without it the agreement cannot be
/// recorded and the user would be locked at the gate.
pub fn service() -> Result<LegalReceiptService, String> {
    let path = crate::contract::app_data_root().join(RECEIPT_FILE);
    let document = Document::open_path(path, crate::shell_config::config().legal_namespace)
        .map_err(|e| e.to_string())?;
    let store = DocumentReceiptStore::new(document);
    Ok(
        LegalReceiptService::new(manifest()?, store).with_legacy_import(|| {
            HANDED_OVER
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        }),
    )
}

/// Takes the receipt an earlier version kept in the page's storage. The page forgets its copy only
/// when this succeeds.
#[tauri::command]
pub async fn legal_receipt_hand_over(
    webview: Webview<Wry>,
    receipt: String,
) -> Result<(), HostError> {
    let caller = caller_gate::gather(&webview)?;
    let service = {
        let host = webview.state::<HostServices>();
        legal_for(&host, "read", &caller.facts())?
    };
    let page: PageReceipt = serde_json::from_str(&receipt)
        .map_err(|_| HostError::invalid(crate::text().licence.agreement_unreadable))?;
    tauri::async_runtime::spawn_blocking(move || {
        *HANDED_OVER.lock().unwrap_or_else(PoisonError::into_inner) = Some(LegalRecord {
            version: page.legal_acceptance_version,
            documents_hash: page.legal_material_sha256,
            accepted_at: page.legal_accepted_at,
            eligibility_basis: page.legal_eligibility_basis,
        });
        service.read_state().map(drop)
    })
    .await
    .map_err(|_| HostError::other(crate::text().licence.agreement_not_imported))?
}
