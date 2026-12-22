//! A legal receipt kept as four optional text fields inside the app's own settings document, and
//! the manifest read from the app's bundled acceptance contract. The app supplies how the fields
//! are read and written; the stored names stay its own.

use serde::Deserialize;

use super::legal::{
    DeclaredDocument, EligibilityBasis, LegalManifest, LegalReceiptStore, LegalRecord,
};
use super::HostError;

/// The receipt as the settings document holds it. All `None` is "no receipt".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReceiptFields {
    pub version: Option<String>,
    pub documents_hash: Option<String>,
    pub accepted_at: Option<String>,
    /// `individual` or `enterprise`.
    pub eligibility_basis: Option<String>,
}

impl ReceiptFields {
    fn of(record: &LegalRecord) -> Self {
        let basis = match record.eligibility_basis {
            EligibilityBasis::Individual => "individual",
            EligibilityBasis::Enterprise => "enterprise",
        };
        Self {
            version: Some(record.version.clone()),
            documents_hash: Some(record.documents_hash.clone()),
            accepted_at: Some(record.accepted_at.clone()),
            eligibility_basis: Some(basis.to_string()),
        }
    }

    /// A missing field or an unknown basis is no receipt.
    fn record(self) -> Option<LegalRecord> {
        let eligibility_basis = match self.eligibility_basis.as_deref() {
            Some("individual") => EligibilityBasis::Individual,
            Some("enterprise") => EligibilityBasis::Enterprise,
            _ => return None,
        };
        Some(LegalRecord {
            version: self.version?,
            documents_hash: self.documents_hash?,
            accepted_at: self.accepted_at?,
            eligibility_basis,
        })
    }
}

/// The store over the app's field read and write.
pub struct SettingsFieldsReceiptStore {
    pub read: fn() -> ReceiptFields,
    pub write: fn(ReceiptFields) -> Result<(), String>,
}

impl SettingsFieldsReceiptStore {
    fn put(&self, fields: ReceiptFields) -> Result<(), HostError> {
        (self.write)(fields).map_err(|_| {
            HostError::new(
                "legal_store_failed",
                "the legal receipt could not be stored",
            )
        })
    }
}

impl LegalReceiptStore for SettingsFieldsReceiptStore {
    fn load(&self) -> Result<Option<LegalRecord>, HostError> {
        Ok((self.read)().record())
    }

    fn save(&self, record: &LegalRecord) -> Result<(), HostError> {
        self.put(ReceiptFields::of(record))
    }

    fn clear(&self) -> Result<(), HostError> {
        self.put(ReceiptFields::default())
    }

    fn import_once(
        &self,
        _build: &mut dyn FnMut() -> Option<LegalRecord>,
    ) -> Result<Option<LegalRecord>, HostError> {
        self.load()
    }
}

impl LegalManifest {
    /// Read `{acceptanceVersion, materialSha256, documents}` as declared.
    pub fn from_contract_json(json: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Contract {
            acceptance_version: String,
            material_sha256: String,
            documents: Vec<DeclaredDocument>,
        }
        let contract: Contract = serde_json::from_str(json).map_err(|error| error.to_string())?;
        Self::new(
            contract.acceptance_version,
            contract.material_sha256,
            contract.documents,
        )
        .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(basis: Option<&str>) -> ReceiptFields {
        ReceiptFields {
            version: Some("1".to_string()),
            documents_hash: Some("abc".to_string()),
            accepted_at: Some("2026-01-02T03:04:05.006Z".to_string()),
            eligibility_basis: basis.map(str::to_string),
        }
    }

    #[test]
    fn a_stored_receipt_reads_and_writes_back_unchanged() {
        for basis in ["individual", "enterprise"] {
            let record = stored(Some(basis)).record().expect("an accepted receipt");
            assert_eq!(ReceiptFields::of(&record), stored(Some(basis)));
        }
    }

    #[test]
    fn missing_or_unknown_fields_are_no_receipt() {
        assert_eq!(ReceiptFields::default().record(), None);
        assert_eq!(stored(None).record(), None);
        assert_eq!(stored(Some("other")).record(), None);
        let mut partial = stored(Some("individual"));
        partial.accepted_at = None;
        assert_eq!(partial.record(), None);
    }
}
