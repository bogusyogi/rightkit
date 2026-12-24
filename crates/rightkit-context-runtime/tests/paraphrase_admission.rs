//! Cortex admission through the production store, with deterministic stored vectors.
//! Fixture embeddings isolate admission policy from model availability/inference.

use rightkit_context_runtime::cortex_lifecycle::{agent_memory_push, resolve_memory};
use rightkit_context_runtime::store::{
    provenance_support_count, MemoryLifecycleOperation, MemoryLifecycleOperationV1,
    VerifiedMemoryActor,
};
use rightkit_context_runtime::{ApprovedProposalAdmissionV1, MemDb, MemoryStore};
use rightkit_db::rusqlite;
use rightkit_memory_core::{Embedder, HashEmbedder, MemoryTier};
use serde_json::{json, Value};
use std::sync::Arc;

const SCOPE: &str = "paraphrase-scope";
const ORIGINAL: &str = "Keep database backups on a daily schedule.";
const PARAPHRASE: &str = "Save a copy of stored records every day.";

// A supplied fixture backend and temporary SQLite:
// no process environment changes or model downloads.
struct FixtureEmbedder;

impl Embedder for FixtureEmbedder {
    fn embed(&self, _text: &str) -> Vec<f32> {
        let mut vector = vec![0.0; 8];
        vector[0] = 1.0;
        vector
    }

    fn dim(&self) -> usize {
        8
    }

    fn model_id(&self) -> &'static str {
        "paraphrase-admission-fixture"
    }
}

fn open(embedder: Arc<dyn Embedder>) -> (tempfile::TempDir, MemoryStore) {
    let dir = tempfile::tempdir().expect("temporary Cortex root");
    let store = MemoryStore::try_open_with_embedder(
        MemDb::open(dir.path().join("cortex.sqlite3")).expect("open Cortex SQLite"),
        embedder,
    )
    .expect("open MemoryStore");
    (dir, store)
}

fn fixture() -> (tempfile::TempDir, MemoryStore) {
    open(Arc::new(FixtureEmbedder))
}

fn put(store: &MemoryStore, name: &str, text: &str, scope: &str, refs: &[&str]) -> String {
    store
        .try_put_with_metadata(
            name,
            text,
            scope,
            MemoryTier::Semantic,
            "2026-10-08T00:00:00Z",
            &refs
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>(),
        )
        .expect("admit memory")
}

/// Removes the store's sidecar vector index, so that a row edited by hand below is the only
/// record of its embedding. The index would otherwise still hold the vector written at admission.
fn drop_vector_index(dir: &tempfile::TempDir) {
    std::fs::remove_file(dir.path().join("cortex.sqlite3.vectors.sqlite3"))
        .expect("remove the sidecar vector index");
}

fn count(store: &MemoryStore, table: &str) -> i64 {
    assert!(matches!(table, "memories" | "memory_quarantine"));
    store
        .db()
        .lock()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("count durable rows")
}

fn disposition_event(store: &MemoryStore, kind: &str) -> Value {
    let encoded: String = store
        .db()
        .lock()
        .query_row(
            "SELECT meta FROM memory_event_log WHERE event_kind=?1 ORDER BY event_id DESC LIMIT 1",
            [kind],
            |row| row.get(0),
        )
        .expect("durable disposition event");
    serde_json::from_str(&encoded).expect("disposition JSON")
}

#[test]
fn paraphrase_merges_provenance_then_noops_without_rewriting_original() {
    let (_dir, store) = fixture();
    let id = put(&store, "original", ORIGINAL, SCOPE, &["source-one"]);
    assert_eq!(
        put(
            &store,
            "reworded",
            PARAPHRASE,
            SCOPE,
            &["source-two", "source-one"]
        ),
        id
    );
    let event = disposition_event(&store, "admission_update_metadata_only");
    assert_eq!(event["disposition"], "update_metadata_only");
    assert_eq!(event["exact"], false);
    assert!(event["similarity"].as_f64().unwrap() >= 0.92);

    assert_eq!(
        put(&store, "repeated", PARAPHRASE, SCOPE, &["source-two"]),
        id
    );
    assert_eq!(
        disposition_event(&store, "admission_no_op")["disposition"],
        "no_op"
    );
    assert_eq!(count(&store, "memories"), 1);
    assert_eq!(count(&store, "memory_quarantine"), 0);
    let (body, refs): (String, String) = store
        .db()
        .lock()
        .query_row(
            "SELECT content,source_ids FROM memories WHERE id=?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(body.as_bytes(), ORIGINAL.as_bytes());
    let refs: Vec<String> = serde_json::from_str(&refs).unwrap();
    assert_eq!(refs, vec!["source-one", "source-two"]);
    assert_eq!(provenance_support_count(&refs), 2);
}

fn assert_quarantined(original: &str, incoming: &str) {
    let (_dir, store) = fixture();
    let id = put(&store, "original", original, SCOPE, &["source-one"]);
    assert!(store
        .try_put("changed", incoming, SCOPE, MemoryTier::Semantic)
        .is_err());
    assert_eq!(count(&store, "memories"), 1);
    assert_eq!(count(&store, "memory_quarantine"), 1);
    let event = disposition_event(&store, "admission_conflict_quarantined");
    assert_eq!(event["disposition"], "conflict_quarantined");
    assert_eq!(event["conflicts_with"], id);
    assert!(event["similarity"].as_f64().unwrap() >= 0.92);
    let quarantined: String = store
        .db()
        .lock()
        .query_row("SELECT content FROM memory_quarantine", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(quarantined.as_bytes(), incoming.as_bytes());
    let canonical: String = store
        .db()
        .lock()
        .query_row("SELECT content FROM memories WHERE id=?1", [&id], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(canonical.as_bytes(), original.as_bytes());
}

#[test]
fn number_difference_stays_out_of_active_truth() {
    assert_quarantined(
        "Keep database backups for 30 days.",
        "Retain stored record copies for 60 days.",
    );
}

#[test]
fn negation_difference_stays_out_of_active_truth() {
    assert_quarantined(ORIGINAL, "Never save a copy of stored records every day.");
}

#[test]
fn different_scope_never_merges() {
    let (_dir, store) = fixture();
    let first = put(&store, "original", ORIGINAL, SCOPE, &[]);
    let second = put(&store, "reworded", PARAPHRASE, "other-scope", &[]);
    assert_ne!(first, second);
    assert_eq!(count(&store, "memories"), 2);
    assert_eq!(count(&store, "memory_quarantine"), 0);
}

#[test]
fn semantic_embedder_absent_preserves_hash_backend_lexical_behavior() {
    let (_dir, store) = open(Arc::new(HashEmbedder::new()));
    let first = put(&store, "original", ORIGINAL, SCOPE, &[]);
    let second = put(&store, "reworded", PARAPHRASE, SCOPE, &[]);
    assert_ne!(first, second);
    assert_eq!(
        put(
            &store,
            "exact",
            "  KEEP database backups on a daily schedule.  ",
            SCOPE,
            &[]
        ),
        first
    );
    assert_eq!(count(&store, "memories"), 2);
    assert_eq!(count(&store, "memory_quarantine"), 0);
}

#[test]
fn missing_stored_embeddings_preserve_lexical_only_behavior() {
    let (dir, store) = fixture();
    let first = put(&store, "original", ORIGINAL, SCOPE, &[]);
    store
        .db()
        .lock()
        .execute("UPDATE memories SET embedding_q=NULL", [])
        .unwrap();
    drop_vector_index(&dir);
    assert_ne!(put(&store, "reworded", PARAPHRASE, SCOPE, &[]), first);
    assert_eq!(put(&store, "exact", ORIGINAL, SCOPE, &[]), first);
    assert_eq!(count(&store, "memories"), 2);
}

#[test]
fn foreign_model_embeddings_are_not_semantic_candidates() {
    let (dir, store) = fixture();
    let first = put(&store, "original", ORIGINAL, SCOPE, &[]);
    store
        .db()
        .lock()
        .execute(
            "UPDATE memories SET embed_model='different-model' WHERE id=?1",
            [&first],
        )
        .unwrap();
    drop_vector_index(&dir);
    assert_ne!(put(&store, "reworded", PARAPHRASE, SCOPE, &[]), first);
    assert_eq!(count(&store, "memories"), 2);
}

#[test]
fn cosine_below_floor_is_not_a_candidate_even_with_material_difference() {
    let (dir, store) = fixture();
    let first = put(&store, "original", ORIGINAL, SCOPE, &[]);
    // Incoming fixture vectors are [1, 0, ...], so this stored vector has cosine 0.90.
    let mut vector = [0.0_f32; 8];
    vector[0] = 0.90;
    vector[1] = (1.0_f32 - 0.90_f32 * 0.90_f32).sqrt();
    let blob = rightkit_memory_core::QuantizedVector::quantize(&vector).to_bytes();
    store
        .db()
        .lock()
        .execute(
            "UPDATE memories SET embedding_q=?2 WHERE id=?1",
            rusqlite::params![&first, blob],
        )
        .unwrap();
    drop_vector_index(&dir);
    let second = put(
        &store,
        "reworded",
        "Never save a copy of stored records every day.",
        SCOPE,
        &[],
    );
    assert_ne!(first, second);
    assert_eq!(count(&store, "memories"), 2);
    assert_eq!(count(&store, "memory_quarantine"), 0);
}

#[test]
fn inactive_memories_are_not_semantic_candidates() {
    let (_dir, store) = fixture();
    let first = put(&store, "original", ORIGINAL, SCOPE, &[]);
    store
        .db()
        .lock()
        .execute(
            "UPDATE memories SET lifecycle_state='retired' WHERE id=?1",
            [&first],
        )
        .unwrap();
    assert_ne!(put(&store, "reworded", PARAPHRASE, SCOPE, &[]), first);
    assert_eq!(count(&store, "memories"), 2);
    assert_eq!(count(&store, "memory_quarantine"), 0);
}

#[test]
fn approved_proposal_preserves_semantic_duplicate_and_conflict_dispositions() {
    let (_dir, store) = fixture();
    let id = put(&store, "original", ORIGINAL, SCOPE, &[]);
    let duplicate = store
        .admit_approved_proposal(
            "duplicate-proposal",
            &json!({"text":PARAPHRASE,"scopeId":SCOPE}).to_string(),
        )
        .unwrap();
    assert!(matches!(
        duplicate, ApprovedProposalAdmissionV1::Duplicate { existing_id } if existing_id == id
    ));
    let conflict = store
        .admit_approved_proposal(
            "conflict-proposal",
            &json!({"text":"Never save a copy of stored records every day.","scopeId":SCOPE})
                .to_string(),
        )
        .unwrap();
    assert!(matches!(
        conflict, ApprovedProposalAdmissionV1::Conflict { existing_id } if existing_id == id
    ));
    assert_eq!(count(&store, "memories"), 1);
    assert_eq!(count(&store, "memory_quarantine"), 1);
}

#[test]
fn merged_agent_pushes_recover_each_original_body_byte_for_byte() {
    let (_dir, store) = fixture();
    let original = format!("  {ORIGINAL}\n");
    let reworded = format!("{PARAPHRASE}\r\n");
    let first = agent_memory_push(
        &store,
        "fixture-repo",
        SCOPE,
        "first",
        "fixture-agent",
        &original,
    )
    .unwrap();
    let second = agent_memory_push(
        &store,
        "fixture-repo",
        SCOPE,
        "second",
        "fixture-agent",
        &reworded,
    )
    .unwrap();
    assert_eq!(first["memoryId"], second["memoryId"]);
    assert_eq!(count(&store, "memories"), 1);
    for (receipt, submitted) in [(&first, &original), (&second, &reworded)] {
        let resolved = resolve_memory(
            &store,
            SCOPE,
            receipt["memoryId"].as_str().unwrap(),
            receipt["contentHash"].as_str().unwrap(),
            0,
            12_000,
        )
        .unwrap();
        assert_eq!(
            resolved["content"].as_str().unwrap().as_bytes(),
            submitted.as_bytes()
        );
    }
    let sources: i64 = store
        .db()
        .lock()
        .query_row(
            "SELECT COUNT(*) FROM cortex_agent_memory_source_v1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sources, 2);
}

/// One changed word at the end of a text this long leaves the two 0.92 alike by their words.
fn retention(days: u32) -> String {
    format!(
        "The nightly job copies every table of the main store to the second disk, checks each copy \
         by reading it back, writes the result to the log and then removes all copies older than \
         {days}"
    )
}

fn hash_store() -> (tempfile::TempDir, MemoryStore) {
    open(Arc::new(HashEmbedder::new()))
}

#[test]
fn a_text_that_differs_only_in_a_detail_is_kept_in_quarantine_not_dropped() {
    for (original, incoming) in [
        (retention(30), retention(60)),
        (
            "Call loadCache first.".to_owned(),
            "Call loadcache first.".to_owned(),
        ),
    ] {
        let (_dir, store) = hash_store();
        let id = put(&store, "original", &original, SCOPE, &[]);
        let error = store
            .try_put("changed", &incoming, SCOPE, MemoryTier::Semantic)
            .expect_err("not stored");
        assert!(error.contains(&id), "{error}");
        assert_eq!(count(&store, "memories"), 1);
        assert_eq!(count(&store, "memory_quarantine"), 1);

        // A person who restores it wants both.
        let changed = format!("{SCOPE}/changed");
        assert!(store.restore_quarantined(&changed).unwrap());
        assert_eq!(count(&store, "memories"), 2);
        assert_eq!(count(&store, "memory_quarantine"), 0);
    }
}

#[test]
fn a_text_joins_the_memory_that_says_the_same_even_beside_a_closer_conflict() {
    let (_dir, store) = hash_store();
    let thirty = put(&store, "thirty", &retention(30), SCOPE, &[]);
    store
        .try_put("sixty", &retention(60), SCOPE, MemoryTier::Semantic)
        .expect_err("a conflict");
    let sixty = format!("{SCOPE}/sixty");
    assert!(store.restore_quarantined(&sixty).unwrap());
    assert_eq!(put(&store, "again", &retention(30), SCOPE, &[]), thirty);
    assert_eq!(put(&store, "again", &retention(60), SCOPE, &[]), sixty);
}

#[test]
fn a_push_of_the_same_text_names_the_memory_it_joined() {
    let (_dir, store) = hash_store();
    let push = |request: &str, text: &str| {
        agent_memory_push(&store, "repo", SCOPE, request, "agent", text).unwrap()
    };
    let first = push("first", ORIGINAL);
    assert_eq!(first["status"], "stored");
    assert_eq!(first["dedup"]["joinedTo"], Value::Null);
    let second = push("second", ORIGINAL);
    assert_eq!(second["status"], "already-stored");
    assert_eq!(second["dedup"]["joinedTo"], first["memoryId"]);
    let third = push("third", &ORIGINAL.to_uppercase());
    assert_eq!(third["status"], "deduplicated");
    assert_eq!(third["dedup"]["joinedTo"], first["memoryId"]);
}

#[test]
fn texts_of_one_name_wait_in_quarantine_side_by_side_and_each_comes_back_whole() {
    let (_dir, store) = hash_store();
    put(&store, "original", &retention(30), SCOPE, &[]);
    for days in [60, 90, 90] {
        store
            .try_put("changed", &retention(days), SCOPE, MemoryTier::Semantic)
            .expect_err("a conflict");
    }
    let waiting = store.quarantined_ids();
    assert_eq!(waiting.len(), 2, "{waiting:?}");
    for id in &waiting {
        assert!(store.restore_quarantined(id).unwrap());
    }
    assert_eq!(count(&store, "memories"), 3);
    assert_eq!(count(&store, "memory_quarantine"), 0);
}

#[test]
fn a_restore_never_replaces_another_text_of_the_same_name() {
    let (_dir, store) = hash_store();
    put(&store, "original", &retention(30), SCOPE, &[]);
    store
        .try_put("changed", &retention(60), SCOPE, MemoryTier::Semantic)
        .expect_err("a conflict");
    let changed = put(&store, "changed", PARAPHRASE, SCOPE, &[]);
    assert!(store.restore_quarantined(&changed).is_err());
    assert_eq!(count(&store, "memories"), 2);
    assert_eq!(count(&store, "memory_quarantine"), 1);
}

#[test]
fn an_approved_proposal_admitted_twice_leaves_its_memory_as_it_is() {
    let (_dir, store) = hash_store();
    let admit = || {
        store
            .admit_approved_proposal(
                "proposal",
                &json!({"text":ORIGINAL,"scopeId":SCOPE}).to_string(),
            )
            .unwrap()
    };
    let ApprovedProposalAdmissionV1::Admitted { memory_id } = admit() else {
        panic!("admitted");
    };
    let name = memory_id.rsplit('/').next().unwrap();
    assert_eq!(put(&store, name, PARAPHRASE, SCOPE, &[]), memory_id);
    assert!(matches!(
        admit(), ApprovedProposalAdmissionV1::Duplicate { existing_id } if existing_id == memory_id
    ));
    let text: String = store
        .db()
        .lock()
        .query_row("SELECT content FROM memories", [], |row| row.get(0))
        .unwrap();
    assert_eq!(text, PARAPHRASE);
}

#[test]
fn a_conflicting_text_with_a_secret_is_refused_and_never_waits_in_quarantine() {
    let (_dir, store) = fixture();
    put(&store, "original", ORIGINAL, SCOPE, &[]);
    let text = format!("Never {PARAPHRASE} password={}", "Zx9Qv7Lm2Rt8Wb4Kd6");
    let error = store
        .try_put("changed", &text, SCOPE, MemoryTier::Semantic)
        .expect_err("refused");
    assert!(error.starts_with("memory_secret_refused"), "{error}");
    assert_eq!(count(&store, "memories"), 1);
    assert_eq!(count(&store, "memory_quarantine"), 0);
}

fn lifecycle(store: &MemoryStore, operation: MemoryLifecycleOperation, id: &str) {
    let actor =
        VerifiedMemoryActor::from_execution_context("human", "A1", "manifest", "session", "trace")
            .unwrap();
    store
        .execute_lifecycle_operation(
            &MemoryLifecycleOperationV1 {
                operation,
                memory_id: id.to_owned(),
                replacement_id: None,
                scope_id: None,
                expected_content_sha256: None,
                reason_ref: "review".to_owned(),
                content: None,
                tier: None,
            },
            &actor,
        )
        .expect("lifecycle operation");
}

fn record_of(store: &MemoryStore, id: &str) -> (String, String, String) {
    store
        .db()
        .lock()
        .query_row(
            "SELECT artifact_family, producer, record_type FROM memories WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
}

#[test]
fn a_restore_from_quarantine_gives_back_what_the_record_was() {
    let (_dir, store) = hash_store();
    let id = put(&store, "insight", ORIGINAL, SCOPE, &[]);
    store
        .db()
        .lock()
        .execute(
            "UPDATE memories SET artifact_family='adapt', producer='adapt_native',
                    record_type='insight_issue' WHERE id=?1",
            [&id],
        )
        .unwrap();
    let before = record_of(&store, &id);
    lifecycle(&store, MemoryLifecycleOperation::Quarantine, &id);
    assert!(store.restore_quarantined(&id).unwrap());
    assert_eq!(record_of(&store, &id), before);
}

fn standing_of(store: &MemoryStore, id: &str) -> (String, String) {
    store
        .db()
        .lock()
        .query_row(
            "SELECT authority, content FROM memories WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

#[test]
fn a_rewrite_keeps_the_authority_and_kind_of_the_record() {
    let (_dir, store) = hash_store();
    let plain = put(&store, "plain", "The release ships today.", SCOPE, &[]);
    let sealed = put(&store, "sealed", "Reviewers met yesterday.", SCOPE, &[]);
    store
        .db()
        .lock()
        .execute_batch(
            "UPDATE memories SET authority='A1';
             UPDATE memories SET record_type='note' WHERE content LIKE 'The release%';
             UPDATE memories SET artifact_family='adapt', record_type='taste_preference'
              WHERE content LIKE 'Reviewers%';",
        )
        .unwrap();

    store.dream_now("2026-12-24").unwrap();

    assert_eq!(standing_of(&store, &sealed).1, "Reviewers met yesterday.");
    let (authority, content) = standing_of(&store, &plain);
    assert_eq!(authority, "A1");
    assert!(!content.contains("today"), "{content}");
    assert_eq!(record_of(&store, &plain).2, "note");

    put(&store, "plain", PARAPHRASE, SCOPE, &[]);
    assert_eq!(
        standing_of(&store, &plain),
        ("A1".into(), PARAPHRASE.into())
    );
}

fn indexed(store: &MemoryStore, id: &str) -> i64 {
    store
        .db()
        .lock()
        .query_row(
            "SELECT COUNT(*) FROM cortex_fts5 WHERE record_id=?1",
            [id],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn a_memory_that_leaves_the_store_leaves_the_text_index() {
    let (_dir, store) = hash_store();
    let deleted = put(&store, "deleted", ORIGINAL, SCOPE, &[]);
    let parked = put(&store, "parked", &retention(30), SCOPE, &[]);
    assert_eq!(
        (indexed(&store, &deleted), indexed(&store, &parked)),
        (1, 1)
    );

    assert!(store.try_delete(&deleted).unwrap());
    lifecycle(&store, MemoryLifecycleOperation::Quarantine, &parked);
    assert_eq!(
        (indexed(&store, &deleted), indexed(&store, &parked)),
        (0, 0)
    );

    assert!(store.restore_quarantined(&parked).unwrap());
    assert_eq!(indexed(&store, &parked), 1);
}
