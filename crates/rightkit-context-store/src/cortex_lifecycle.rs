//! Governed Cortex proposal intake, independently signed review and bounded
//! recovery. The event-store proposal table remains the single pending queue;
//! canonical memory effects use the existing admission transaction.
//!
//! A wire caller's reviewer/authority strings never confer review permission.
//! Trust is loaded from an installation-owned file, never a request path.

use crate::digest::digest_bytes;
use crate::digest::digest_str;
use crate::store::MemoryEventContext;
use crate::store::MemoryLifecycleInputV1;
use crate::MemoryStore;
use rightkit_adapt::multiwriter::proposal_emission as multiwriter_proposal_emission;
use rightkit_adapt::multiwriter::validate_proposal_emission as validate_multiwriter_emission;
use rightkit_adapt::multiwriter::WriterRequestV1;
use rightkit_adapt::multiwriter::MULTIWRITER_KIND;
use rightkit_crypto::ed25519_verify;
use rightkit_db::rusqlite;
use rightkit_db::rusqlite::params;
use rightkit_db::rusqlite::Connection;
use rightkit_db::rusqlite::OptionalExtension;
use rightkit_db::rusqlite::TransactionBehavior;
use rightkit_memory_core::MemoryTier;
use rightkit_memory_store::temporal::validate_fact_proposal;
use rightkit_memory_store::temporal::TemporalInstantV1;
use rightkit_memory_store::temporal::TemporalValidityReceiptV1;
use rightkit_memory_store::temporal::TemporalValidityV1;
use rightkit_memory_store::TemporalFact;
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use serde_json::Value;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::PathBuf;
mod governance;
mod memory_sources;
pub use governance::drain_installation_background_proposals;
pub use governance::{admit_temporal, apply_suppression};
pub use governance::{drain_background_proposals, recall_recipe, resolve_memory};
pub(crate) use memory_sources::pii_matches;
pub(crate) use memory_sources::redact_pii;
pub use memory_sources::{
    add_quarantine_record_columns, agent_memory_sources_for_on, agent_memory_sources_on,
    ensure_memory_schema, erase_agent_memory_source_on, erase_agent_memory_sources_on,
    erase_all_agent_memory_sources_on, insert_agent_memory_source_on,
    insert_agent_memory_source_pending_on, migrate_agent_sources, replay_purges_on,
    scrub_purged_pages,
};
pub use memory_sources::{
    agent_memory_push, agent_memory_push_with_input, proposal_status, propose, propose_multiwriter,
    propose_temporal, purge_memory, recover_pending, review, trust_path,
};
pub use memory_sources::{bind_temporal_scope, temporal_admission_receipt};
pub use memory_sources::{fail, storage};

pub const MAX_PAYLOAD_BYTES: usize = 65_536;
pub const REVIEW_POLICY: &str = "cortex-reviewed-effect-v1";
const SIGNING_DOMAIN: &[u8] = b"Membrane Cortex reviewed effect v1\0";
const MAX_REVIEW_LIFETIME_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, thiserror::Error)]
#[error("{code}: {message}")]
pub struct LifecycleError {
    pub code: &'static str,
    pub message: String,
    pub retryable: bool,
}
type Result<T> = std::result::Result<T, LifecycleError>;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewerTrustV1 {
    pub schema_version: u32,
    pub installation_id: String,
    pub cortex_store_id: String,
    pub reviewers: Vec<ReviewerKeyV1>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewerKeyV1 {
    pub key_id: String,
    pub public_key_hex: String,
    pub repository_id: String,
    pub scope_id: String,
    pub allowed_operations: Vec<String>,
    pub revoked: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewedEffectV1 {
    pub schema_version: u32,
    pub policy_version: String,
    pub installation_id: String,
    pub cortex_store_id: String,
    pub repository_id: String,
    pub scope_id: String,
    pub operation: String,
    pub target_id: String,
    pub expected_content_hash: String,
    pub expected_control_revision: Option<String>,
    pub key_id: String,
    pub nonce: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub signature_hex: String,
}
impl ReviewedEffectV1 {
    pub fn signing_bytes(&self) -> Result<Vec<u8>> {
        let mut unsigned = self.clone();
        unsigned.signature_hex.clear();
        let mut bytes = SIGNING_DOMAIN.to_vec();
        bytes.extend(serde_json::to_vec(&unsigned).map_err(storage)?);
        Ok(bytes)
    }
}

const AGENT_SOURCE_TABLE: &str = "-- CTX-043 (decision 19): the bytes an agent submitted through
         -- `membrane_memory_push` are the immutable admission record. The
         -- canonical `memories` row the admission pipeline derived from them
         -- is only the lifecycle/retrieval projection of these bytes;
         -- downstream storage must never need them to re-derive what was
         -- pushed. Submission identity is (scope_id, request_id): a body
         -- that dedup-merges into an existing record still keeps its own
         -- immutable source row, and several submissions may bind one
         -- `memory_id`. `caller_input_json` retains the caller-declared
         -- optional fields (keywords/lifecycle) as submitted so the source
         -- record — not the derived projection — carries what the agent
         -- asked for.
         CREATE TABLE IF NOT EXISTS cortex_agent_memory_source_v1(
           memory_id TEXT NOT NULL,
           request_id TEXT NOT NULL,
           repository_id TEXT NOT NULL,
           scope_id TEXT NOT NULL,
           caller_id TEXT NOT NULL,
           raw_body BLOB NOT NULL,
           raw_sha256 TEXT NOT NULL,
           caller_input_json TEXT NOT NULL DEFAULT '{}',
           recorded_at_ms INTEGER NOT NULL,
           PRIMARY KEY(scope_id, request_id)) STRICT;";

const AGENT_SOURCE_GUARDS: &str = "CREATE INDEX IF NOT EXISTS cortex_agent_memory_source_memory_v1
           ON cortex_agent_memory_source_v1(memory_id);
         -- CTX-025: erasure is the only governed delete from the source
         -- table. `MemoryStore::hard_erase` inserts this row's permit inside
         -- its own immediate transaction and removes it again before commit;
         -- a permit exists only while that transaction is open, so no other
         -- writer can ever satisfy the delete trigger's gate.
         CREATE TABLE IF NOT EXISTS cortex_erasure_permit_v1(
           memory_id TEXT PRIMARY KEY, granted_at_ms INTEGER NOT NULL) STRICT;
         CREATE TRIGGER IF NOT EXISTS cortex_agent_memory_source_immutable_update_v1
           BEFORE UPDATE ON cortex_agent_memory_source_v1
           BEGIN SELECT RAISE(ABORT, 'immutable Cortex agent memory source'); END;
         CREATE TRIGGER IF NOT EXISTS cortex_agent_memory_source_immutable_delete_v1
           BEFORE DELETE ON cortex_agent_memory_source_v1
           WHEN NOT EXISTS (SELECT 1 FROM cortex_erasure_permit_v1 permit
                            WHERE permit.memory_id = OLD.memory_id)
           BEGIN SELECT RAISE(ABORT, 'immutable Cortex agent memory source'); END;";

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AgentMemorySourceRowV1 {
    pub memory_id: String,
    pub request_id: String,
    pub repository_id: String,
    pub scope_id: String,
    pub caller_id: String,
    pub raw_body: Vec<u8>,
    pub raw_sha256: String,
    pub caller_input_json: String,
    pub recorded_at_ms: i64,
}

const AGENT_SOURCE_SELECT: &str =
    "SELECT memory_id, request_id, repository_id, scope_id, caller_id,
            raw_body, raw_sha256, caller_input_json, recorded_at_ms
       FROM cortex_agent_memory_source_v1";

pub const PURGE_MAX_MEMORIES: usize = 1024;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeReceiptV1 {
    pub memory_id: String,
    pub purged_ids: Vec<String>,
    pub lineage_ids: Vec<String>,
    pub surfaces: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct AgentPushInputV1 {
    pub keywords: Vec<String>,
    pub lifecycle: Option<MemoryLifecycleInputV1>,
    pub caller_input_json: Option<String>,
    pub row_scope: Option<rightkit_memory_store::scope::RowScopeV1>,
    pub producer: Option<String>,
    pub name: Option<String>,
}

pub const PREGATE_PRODUCERS: &[&str] = &[
    "manual",
    "agent",
    "harness",
    "adapt_native",
    "ingest_hook",
    "dream",
    "episodic",
    "import",
    "checkpoint",
    "system",
];
pub const PREGATE_EPISTEMIC_CLASSES: &[&str] = &["observed", "reported", "inferred", "directive"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum PiiPolicy {
    #[default]
    Off,
    Redact,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PiiMatch {
    start: usize,
    end: usize,
    class: &'static str,
}

#[derive(Default)]
struct PiiEvidence(BTreeMap<&'static str, usize>);
impl PiiEvidence {
    fn receipt(&self, policy: PiiPolicy) -> Value {
        json!({"policy":policy,"redacted":policy == PiiPolicy::Redact && !self.0.is_empty(),
            "classes":self.0.iter().map(|(class, count)| json!({"class":class,"count":count})).collect::<Vec<_>>()})
    }
    fn scan(&mut self, text: &mut String, policy: PiiPolicy) {
        let matches = pii_matches(text);
        for found in &matches {
            *self.0.entry(found.class).or_default() += 1;
        }
        if policy == PiiPolicy::Redact && !matches.is_empty() {
            *text = redact_pii(text, &matches);
        }
    }
    fn scan_value(&mut self, value: &mut Value, policy: PiiPolicy) {
        match value {
            Value::String(text) => self.scan(text, policy),
            Value::Array(values) => {
                for value in values {
                    self.scan_value(value, policy);
                }
            }
            Value::Object(object) => {
                let mut sanitized = serde_json::Map::new();
                for (mut key, mut value) in std::mem::take(object) {
                    self.scan(&mut key, policy);
                    self.scan_value(&mut value, policy);
                    sanitized.insert(key, value);
                }
                *object = sanitized;
            }
            _ => {}
        }
    }
    fn enforce(&self, policy: PiiPolicy) -> Result<()> {
        if policy == PiiPolicy::Deny && !self.0.is_empty() {
            return Err(fail(
                "dlp_denied",
                format!("PII pre-gate denied: {}", self.receipt(policy)),
            ));
        }
        Ok(())
    }
}

type MemoryEffectRecord = (
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
);

pub struct AdmissionRecoveryWorker {
    stop: std::sync::mpsc::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl AdmissionRecoveryWorker {
    pub fn start() -> std::result::Result<Self, String> {
        let (stop, stopped) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().name("cortex-admission-recovery".into()).spawn(move || {
            let mut previously_unavailable = false;
            let mut previously_drain_unavailable = false;
            loop {
                if stopped.try_recv().is_ok() { break; }
                let Some(store) = crate::service::resident_store() else { break; };
                match drain_installation_background_proposals(&store, 8) {
                    Ok(summary) => {
                        if summary["considered"].as_u64().unwrap_or(0) > 0 || previously_drain_unavailable {
                            stderr_line!("cortex-lifecycle {summary}");
                        }
                        previously_drain_unavailable = false;
                    }
                    Err(error) => {
                        if !previously_drain_unavailable {
                            stderr_line!("cortex-lifecycle {}", json!({"operation":"background_proposal_drain","status":"unavailable","code":error.code}));
                        }
                        previously_drain_unavailable = true;
                    }
                }
                match recover_pending(&store, 4) {
                    Ok(summary) => {
                        if summary["considered"].as_u64().unwrap_or(0) > 0 || previously_unavailable {
                            stderr_line!("cortex-lifecycle {summary}");
                        }
                        previously_unavailable = false;
                    }
                    Err(error) => {
                        if !previously_unavailable {
                            stderr_line!("cortex-lifecycle {}", json!({"operation":"cortex_admission_recovery","status":"unavailable","code":error.code}));
                        }
                        previously_unavailable = true;
                    }
                }
                drop(store);
                match stopped.recv_timeout(std::time::Duration::from_secs(30)) {
                    Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        }).map_err(|error| error.to_string())?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}
impl Drop for AdmissionRecoveryWorker {
    fn drop(&mut self) {
        self.stop.send(()).unwrap_or_default();
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                stderr_line!("membrane admission recovery worker panicked");
            }
        }
    }
}

#[cfg(test)]
mod pii_detector_tests {
    use super::*;

    fn has_class(text: &str, class: &str) -> bool {
        pii_matches(text).iter().any(|found| found.class == class)
    }

    #[test]
    fn email_positive_and_negative() {
        for value in [
            "alice@example.com",
            "Contact first.last+tag@sub.example.co.uk.",
        ] {
            assert!(has_class(value, "email"), "{value}");
        }
        for value in [
            "@example.com",
            "alice@localhost",
            "a..b@example.com",
            "a@-example.com",
            "a@example.c",
            "a@example..com",
        ] {
            assert!(!has_class(value, "email"), "{value}");
        }
    }

    #[test]
    fn phones_exclude_versions_dates_and_hashes() {
        for value in [
            "+12025550123",
            "+44 20 7946 0958",
            "(202) 555-0123",
            "202-555-0123",
            "202.555.0123",
            "020 7946 0958",
            "2025550123",
        ] {
            assert!(has_class(value, "phone"), "{value}");
        }
        for value in [
            "v1.2.3",
            "1.234.567.890",
            "version 123.456.7890",
            "hash 2025550123",
            "2026-10-08",
            "2026-10-08 12:30:45",
            "123-4567",
            "v2025550123",
            "a2025550123abcdef",
            "12345678901234567890123456789012",
            "0000000000",
        ] {
            assert!(!has_class(value, "phone"), "{value}");
        }
    }

    #[test]
    fn cards_require_luhn_and_card_length() {
        for value in [
            "4111 1111 1111 1111",
            "378282246310005",
            "4222222222222",
            "4000000000000000006",
            "4111-1111-1111-1111",
        ] {
            assert!(has_class(value, "payment_card"), "{value}");
            assert!(!has_class(value, "phone"), "{value}");
        }
        for value in [
            "4111 1111 1111 1112",
            "378282246310006",
            "0000000000000000",
            "id4111111111111111hash",
        ] {
            assert!(pii_matches(value).is_empty(), "{value}");
        }
        assert!(!has_class("123456789012", "payment_card"));
    }

    #[test]
    fn government_ids_validate_ssn_nino_and_iban() {
        for value in [
            "123-45-6789",
            "AB123456C",
            "AB 12 34 56 C",
            "GB82 WEST 1234 5698 7654 32",
            "DE89370400440532013000",
        ] {
            assert!(has_class(value, "government_id"), "{value}");
        }
        for value in [
            "000-45-6789",
            "666-45-6789",
            "900-45-6789",
            "123-00-6789",
            "123-45-0000",
            "BG123456A",
            "AB123456E",
            "GB83 WEST 1234 5698 7654 32",
            "ZZ82WEST12345698765432",
        ] {
            assert!(!has_class(value, "government_id"), "{value}");
        }
    }

    #[test]
    fn redaction_preserves_utf8_and_reports_counts_without_matches() {
        let mut body = "é alice@example.com, alice@example.com; +12025550123".to_owned();
        let mut evidence = PiiEvidence::default();
        evidence.scan(&mut body, PiiPolicy::Redact);
        assert_eq!(
            body,
            "é [REDACTED:email], [REDACTED:email]; [REDACTED:phone]"
        );
        assert_eq!(evidence.0.get("email"), Some(&2));
        assert_eq!(evidence.0.get("phone"), Some(&1));
        let receipt = evidence.receipt(PiiPolicy::Redact).to_string();
        assert!(!receipt.contains("alice@example.com"));
        assert!(!receipt.contains("12025550123"));
    }

    #[test]
    fn whitespace_separates_complete_unformatted_numbers() {
        let found = pii_matches("4111111111111111 4111111111111111");
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|hit| hit.class == "payment_card"));
        assert_eq!(pii_matches("2025550123 3035550123").len(), 2);
    }
}

#[cfg(test)]
mod agent_source_migration_tests {
    use super::*;

    fn foreign_keys(db: &Connection) -> i64 {
        db.query_row(
            "SELECT COUNT(*) FROM pragma_foreign_key_list('cortex_agent_memory_source_v1')",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn legacy_source_table_loses_its_memory_key_and_keeps_its_rows() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE memories(id TEXT PRIMARY KEY);")
            .unwrap();
        let legacy = AGENT_SOURCE_TABLE.replace(
            "PRIMARY KEY(scope_id, request_id)) STRICT;",
            "PRIMARY KEY(scope_id, request_id), FOREIGN KEY(memory_id) REFERENCES memories(id)) STRICT;",
        );
        db.execute_batch(&legacy).unwrap();
        db.execute_batch(AGENT_SOURCE_GUARDS).unwrap();
        db.execute_batch(
            "INSERT INTO memories VALUES('m');
             INSERT INTO cortex_agent_memory_source_v1
               VALUES('m','r','repo','scope','caller',x'00','sha','{}',1);",
        )
        .unwrap();
        assert_eq!(foreign_keys(&db), 1);

        ensure_memory_schema(&db).unwrap();
        ensure_memory_schema(&db).unwrap();

        assert_eq!(foreign_keys(&db), 0);
        db.execute_batch("DELETE FROM memories WHERE id='m'")
            .unwrap();
        let rows: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM cortex_agent_memory_source_v1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1);
        assert!(db
            .execute_batch("DELETE FROM cortex_agent_memory_source_v1")
            .is_err());
    }
}
