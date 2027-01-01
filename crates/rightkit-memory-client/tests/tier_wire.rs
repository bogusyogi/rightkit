//! The tier and the memory row as they cross to the engine: the JSON is the contract, since the
//! engine declares its own Rust types for the same shape.

use rightkit_memory_client::backend::types::{default_scope, MemoryEntry, MemoryTier};

#[test]
fn a_tier_is_written_by_its_name_and_read_in_any_case() {
    for (tier, name, rank) in [
        (MemoryTier::Working, "Working", 0),
        (MemoryTier::Episodic, "Episodic", 1),
        (MemoryTier::Semantic, "Semantic", 2),
    ] {
        assert_eq!(serde_json::to_string(&tier).unwrap(), format!("\"{name}\""));
        assert_eq!(tier.as_str(), name);
        assert_eq!(tier.rank(), rank);
        assert_eq!(MemoryTier::parse(&name.to_uppercase()), Some(tier));
    }
    assert_eq!(MemoryTier::parse("durable"), None);
}

#[test]
fn a_row_keeps_its_field_names_and_an_old_row_still_loads() {
    let row = MemoryEntry {
        id: "m-1".into(),
        tier: MemoryTier::Episodic,
        content: "the kettle is blue".into(),
        keywords: vec!["kettle".into()],
        score: 0.5,
        created_at: "2027-01-01T00:00:00Z".into(),
        access_count: 3,
        embedding: Some(vec![0.25, 0.75]),
        scope_id: "made-up-project".into(),
    };
    let json = serde_json::to_value(&row).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "id": "m-1",
            "tier": "Episodic",
            "content": "the kettle is blue",
            "keywords": ["kettle"],
            "score": 0.5,
            "created_at": "2027-01-01T00:00:00Z",
            "access_count": 3,
            "embedding": [0.25, 0.75],
            "scope_id": "made-up-project"
        })
    );
    assert_eq!(serde_json::from_value::<MemoryEntry>(json).unwrap(), row);

    let old: MemoryEntry = serde_json::from_value(serde_json::json!({
        "id": "m-0", "tier": "Working", "content": "x", "keywords": [],
        "score": 1.0, "created_at": "2026-01-01T00:00:00Z", "access_count": 0
    }))
    .unwrap();
    assert_eq!(old.embedding, None);
    assert_eq!(old.scope_id, default_scope());
    assert_eq!(default_scope(), "global");
}
