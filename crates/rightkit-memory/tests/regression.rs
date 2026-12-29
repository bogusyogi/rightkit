//! Behavioral regression tests for `rightkit-memory`.
//!
//! Covers the unified public surface re-exported from `rightkit-memory-core`
//! (with the `embed` feature enabled) and `rightkit-memory-store`, including
//! cross-crate lockstep invariants and neutral export/import round-trips.

use std::io::Cursor;

use rightkit_memory::store::{
    export_neutral, import_neutral, memdb, sanitize_match_query, MemDb, NeutralOutcome,
    NeutralSource, NEUTRAL_FORMAT,
};
use rightkit_memory::{
    default_scope, is_canonical_relation, Embedder, HashEmbedder, MemoryEntry, MemoryRegistry,
    MemoryTier, RegistryError, CANONICAL_RELATIONS,
};

#[test]
fn core_memory_tiers_registry_and_hash_embedder_invariants() {
    assert_eq!(default_scope(), "global");
    assert_eq!(MemoryTier::parse("working"), Some(MemoryTier::Working));
    assert_eq!(MemoryTier::parse("EPISODIC"), Some(MemoryTier::Episodic));
    assert_eq!(MemoryTier::parse("Semantic"), Some(MemoryTier::Semantic));
    assert_eq!(MemoryTier::parse("unknown"), None);
    assert_eq!(MemoryTier::Working.as_str(), "Working");
    assert_eq!(MemoryTier::Episodic.as_str(), "Episodic");
    assert_eq!(MemoryTier::Semantic.as_str(), "Semantic");
    assert!(MemoryTier::Working.rank() < MemoryTier::Episodic.rank());
    assert!(MemoryTier::Episodic.rank() < MemoryTier::Semantic.rank());

    // HashEmbedder is re-exported because rightkit-memory enables the `embed` feature.
    let embedder = HashEmbedder::with_dim(64);
    assert_eq!(embedder.dim(), 64);
    let v1 = embedder.embed("rightkit memory engine regression");
    let v2 = embedder.embed("rightkit memory engine regression");
    assert_eq!(v1.len(), 64);
    assert_eq!(v1, v2, "HashEmbedder must be deterministic");
    let norm: f32 = v1.iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-4, "expected unit norm, got {norm}");

    let batch = embedder
        .try_embed_batch(&["alpha", "beta"])
        .expect("batch embed");
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0], embedder.embed("alpha"));
    assert_eq!(batch[1], embedder.embed("beta"));

    // Registry promotion upgrades monotonically and never downgrades.
    let mut registry = MemoryRegistry::new_indexed();
    registry.insert(MemoryEntry {
        id: "mem-1".into(),
        tier: MemoryTier::Working,
        content: "initial fact".into(),
        keywords: vec!["fact".into()],
        score: 0.9,
        created_at: "2026-12-29T00:00:00Z".into(),
        access_count: 0,
        embedding: Some(v1),
        scope_id: default_scope(),
    });
    assert_eq!(registry.len(), 1);
    assert!(registry.vector_index().is_some());

    registry
        .promote("mem-1", MemoryTier::Semantic)
        .expect("promote to semantic");
    assert_eq!(registry.get("mem-1").unwrap().tier, MemoryTier::Semantic);

    // Attempting to promote to a lower tier leaves tier unchanged (no downgrade).
    registry
        .promote("mem-1", MemoryTier::Working)
        .expect("no-op downgrade");
    assert_eq!(registry.get("mem-1").unwrap().tier, MemoryTier::Semantic);

    assert_eq!(
        registry.promote("missing", MemoryTier::Episodic),
        Err(RegistryError::NotFound("missing".into()))
    );
    assert_eq!(registry.record_access("mem-1"), Ok(1));
    assert_eq!(registry.record_access("mem-1"), Ok(2));
    assert_eq!(
        registry.record_access("missing"),
        Err(RegistryError::NotFound("missing".into()))
    );
}

#[test]
fn canonical_relations_stay_in_lockstep_between_core_and_store() {
    assert_eq!(
        CANONICAL_RELATIONS,
        memdb::CANONICAL_RELATIONS,
        "CTX-017 canonical relation lists in rightkit-memory-core and rightkit-memory-store must match"
    );
    for relation in CANONICAL_RELATIONS {
        assert!(is_canonical_relation(relation));
        assert!(memdb::is_canonical_relation(relation));
    }
    assert!(!is_canonical_relation("made_up_relation"));
    assert!(!memdb::is_canonical_relation("made_up_relation"));
}

#[test]
fn store_neutral_export_import_is_additive_idempotent_and_rejects_tampering() {
    assert_eq!(NEUTRAL_FORMAT, "rightkit.memory.neutral.v1");
    assert_eq!(sanitize_match_query("   !!!  "), None);
    assert_eq!(
        sanitize_match_query("hello \"world\" foo_bar"),
        Some("\"hello\" AND \"world\" AND \"foo_bar\"".into())
    );

    let src = MemDb::open_in_memory();
    {
        let conn = src.lock();
        conn.execute_batch(
            "INSERT INTO memories (id, tier, content, keywords, score, created_at, access_count, scope_id)
             VALUES ('global/reg-1', '\"Semantic\"', 'line1\r\nline2 🚀 ', '[\"reg\"]', 0.85, '2026-12-29T00:00:00Z', 1, 'global');",
        )
        .expect("insert source memory");
    }

    let mut exported = Vec::new();
    let count = {
        let conn = src.lock();
        export_neutral(&conn, &mut exported, &NeutralSource::default()).expect("export neutral")
    };
    assert_eq!(count, 1);

    let dst = MemDb::open_in_memory();
    // First import inserts the row.
    let first = {
        let mut conn = dst.lock();
        let mut cursor = Cursor::new(&exported);
        import_neutral(&mut conn, &mut cursor).expect("first import")
    };
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].outcome, NeutralOutcome::Inserted);

    // Second identical import is idempotent (AlreadyPresent, never overwrites).
    let second = {
        let mut conn = dst.lock();
        let mut cursor = Cursor::new(&exported);
        import_neutral(&mut conn, &mut cursor).expect("second import")
    };
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].outcome, NeutralOutcome::AlreadyPresent);

    // Tampering with exported body without updating hash/bytes is rejected cleanly.
    let exported_text = String::from_utf8(exported).expect("utf8 export");
    let tampered = exported_text.replace("line1", "TAMPERED");
    let third = {
        let mut conn = dst.lock();
        let mut cursor = Cursor::new(tampered.as_bytes());
        import_neutral(&mut conn, &mut cursor).expect("tampered import")
    };
    assert_eq!(third.len(), 1);
    assert!(matches!(third[0].outcome, NeutralOutcome::Rejected(_)));
}
