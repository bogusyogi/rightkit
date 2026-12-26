//! The legal receipt as the dictation settings document holds it (feature `host-services`).
//!
//! Moved from HeardRight `host_services.rs` and `settings.rs`.

use rightkit_app_settings::StoreHandle;
use rightkit_dictation_core::settings::SettingsBlob;
use rightkit_tauri_shell::host::legal_fields::ReceiptFields;

/// The receipt fields `blob` holds.
pub fn read(blob: SettingsBlob) -> ReceiptFields {
    ReceiptFields {
        version: blob.legal_acceptance_version,
        documents_hash: blob.legal_material_sha256,
        accepted_at: blob.legal_accepted_at,
        eligibility_basis: blob.legal_eligibility_basis,
    }
}

/// [`write()`] `fields` and save, as one settings transaction.
pub fn save(store: &StoreHandle<SettingsBlob>, fields: ReceiptFields) -> Result<(), String> {
    store.transact(|blob| {
        write(blob, fields);
        Ok(())
    })
}

/// Put `fields` into `blob`; the host saves it.
pub fn write(blob: &mut SettingsBlob, fields: ReceiptFields) {
    blob.legal_acceptance_version = fields.version;
    blob.legal_material_sha256 = fields.documents_hash;
    blob.legal_accepted_at = fields.accepted_at;
    blob.legal_eligibility_basis = fields.eligibility_basis;
}
