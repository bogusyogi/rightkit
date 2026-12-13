//! Registry consumer for rightkit-memory-core 0.2.2: builds against the published API only.
use rightkit_memory_core::{
    estimate_tokens, plan, ContextPacketV1, ContextPacketVersion, ContextPacketVersionError,
    Embedder, HashEmbedder, MemoryEntry, MemoryTier, PlannerInput,
};

fn check(ok: bool, what: &str) {
    if !ok {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
    println!("ok: {what}");
}

fn main() {
    check(estimate_tokens("") == 0, "empty text costs no tokens");
    check(
        estimate_tokens("a few words of text") > 0,
        "text costs tokens",
    );
    let e = HashEmbedder::new();
    check(
        e.embed("same input") == e.embed("same input"),
        "the hash embedder is deterministic",
    );
    let _ = std::mem::size_of::<MemoryEntry>();
    check(
        MemoryTier::parse("Working") == Some(MemoryTier::Working)
            && MemoryTier::parse("unknown").is_none(),
        "tier names parse, unknown names do not",
    );
    check(
        MemoryTier::Episodic.as_str() == "Episodic",
        "a tier's wire name is its serde name",
    );

    let input: Option<PlannerInput> = serde_json::from_value(serde_json::json!({
        "candidate_set": {
            "schemaVersion": 1,
            "traceId": "55555555-5555-4555-8555-555555555555",
            "indexedAt": "2026-12-13T00:00:00Z",
            "task": "Read the planner",
            "mode": "repo",
            "provider": "blueprint",
            "freshness": { "revision": "r1", "indexedAt": "2026-12-13T00:00:00Z", "stale": false },
            "providerCeiling": { "maxCandidates": 8, "maxEstimatedTokens": 4096 },
            "candidates": [{
                "id": "cand-planner",
                "layer": 1,
                "sourceKind": "code",
                "sourceRef": "src/planner.rs:1-40",
                "sourceHash": "sha256:0000000000000000000000000000000000000000000000000000000000000021",
                "trustClass": "local_trusted",
                "instructionPolicy": "none",
                "providerScore": 0.9,
                "estimatedTokens": 40,
                "protected": false,
                "exact": true,
                "recoverable": true,
                "resolver": "source_read",
                "text": "pub fn plan() {}"
            }],
            "omissions": []
        },
        "max_tokens": 4096
    }))
    .ok();
    check(input.is_some(), "a planner input parses");
    let output = input.as_ref().and_then(|input| plan(input).ok());
    check(
        output.as_ref().is_some_and(|o| !o.packet.blocks.is_empty()),
        "the planner admits the candidate",
    );
    let Some(output) = output else {
        unreachable!();
    };
    let v1 = serde_json::to_value(&output.packet).unwrap_or_default();
    check(
        v1["schemaVersion"] == 1 && !v1.to_string().contains("recoveryHandle"),
        "the planner's default packet is v1 and never serializes recoveryHandle",
    );
    let mut v2 = output.packet_v2();
    check(
        v2.schema_version == 2 && v2.blocks.iter().all(|b| b.recovery_handle.is_none()),
        "the planner's v2 packet has schemaVersion 2 and no handle until one is set",
    );
    check(
        ContextPacketV1::try_from(v2.clone())
            .is_ok_and(|p| serde_json::to_value(&p).unwrap_or_default() == v1),
        "a v2 packet without handles converts back to the identical v1 packet",
    );
    v2.blocks[0].recovery_handle = Some("mr://anchor/21".into());
    let v2_value = serde_json::to_value(&v2).unwrap_or_default();
    check(
        v2_value["blocks"][0]["recoveryHandle"] == "mr://anchor/21",
        "a v2 block serializes its recoveryHandle",
    );
    check(
        matches!(
            ContextPacketV1::try_from(v2),
            Err(ContextPacketVersionError::RecoveryHandleRequiresV2 { ref block }) if block == "cand-planner"
        ),
        "converting a v2 block with recoveryHandle to v1 is refused",
    );
    check(
        ContextPacketVersion::default() == ContextPacketVersion::V1
            && ContextPacketVersion::negotiate(&[]) == Ok(ContextPacketVersion::V1)
            && ContextPacketVersion::negotiate(&[1, 2]) == Ok(ContextPacketVersion::V2)
            && ContextPacketVersion::negotiate(&[3])
                == Err(ContextPacketVersionError::NoneAccepted { accepted: vec![3] }),
        "packet v1 stays the default, v2 only when negotiated, other versions are refused",
    );
    println!("rightkit-memory-core consumer: all checks passed");
}
