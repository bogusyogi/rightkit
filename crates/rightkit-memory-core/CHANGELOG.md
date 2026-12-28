# Changelog

## 0.4.0

- Breaking for dependents: needs `rightkit-context-protocol` 0.4, and types of that crate are in the public API.
- Dependency: `rusqlite` 0.41 -> 0.43, with fixes for use-after-free bugs. A consumer that names `rusqlite` types directly moves to 0.43 with this release.

## 0.3.0

- Fixed: a loaded graph keeps only evidence relations in the closed vocabulary with bound provenance, as admission does. Not compiled.
- Fixed: `canonical_neighbors` reads admitted evidence relations, so a raw edge with a canonical label is not governed evidence. Not compiled.
- Fixed: a `HashEmbedder` of another size has its own pipeline fingerprint; the 256-dim fingerprint is unchanged. Not compiled.
- **Fixed** (not compiled): the daily date rewrite no longer crashes on text with a letter whose lower case is longer, such as "İ".
- Fixed: equal-score entries come back in id order in every retrieval path, so the same query returns the same entries at the cut-off. Not compiled.
- Fixed: `hybrid_search` returns seeds first, in id order, and a neighbour never displaces a seed. Not compiled.
- Fixed: novelty and curation near-duplicate checks tokenize each baseline event once, not once per candidate or pair. Not compiled.
- Fixed: removing an index row moves one row, not every later row. Not compiled.

- **Breaking:** `PlannerInput::overlay_identity_unreadable` and `PlannerOutput::overlay_identity_diagnostic` are new public fields. Not compiled.
- **Breaking:** the planner's contract types are `rightkit-context-protocol`'s, re-exported at the same paths. Counts are `u64`; packet shapes refuse unknown keys and keep `deliveryMode`, `lane` and `reconciliation`. Not compiled. (RightKit audit.)
- `rightkit-fs` with the tree's one feature list (`fs`, `lock`, `json`, `digest`, `transaction`, `app-dirs`). Not compiled.
- A memory candidate is no longer built from a window whose events span more than one scope. Not compiled.
- Rewards given to the memory routing policy now change which tier later queries use; an unrewarded policy routes as before. Not compiled.

## 0.2.2

- Additive patch (O30): every `^0.2` requirement accepts it. The planner's `BlockV1` does not gain `recovery_handle`: `BlockV1`, `ContextPacketV1`, `PlannerInput`, `PlannerOutput` and `PlannerError` are unchanged, and the packet `plan` emits stays v1 and serializes exactly as in 0.2.1.
- Context packet v2, mirroring `rightkit-context-protocol` 0.2.2: `ContextPacketV2` and `BlockV2` (v1 plus an optional `recovery_handle`, serialized as `recoveryHandle`). The planner emits it only on the v2 path, `PlannerOutput::packet_v2()`, which sets `schemaVersion` 2 and leaves every handle empty for the reducer to fill.
- Explicit negotiation: `ContextPacketVersion` (default `V1`) with `negotiate(accepted)` (V2 only when the caller lists 2; an empty list keeps V1) and `from_schema_version`, and `ContextPacketVersionError` for an unsupported version. `ContextPacketV2::from(v1)` lifts; `ContextPacketV1::try_from(v2)` refuses a block with a handle (`RecoveryHandleRequiresV2`). Constants `CONTEXT_PACKET_V1_SCHEMA_VERSION`, `CONTEXT_PACKET_V2_SCHEMA_VERSION`, `CONTEXT_PACKET_SCHEMA_VERSIONS`.

## 0.2.1

- Released with the `rightkit-fs` 0.5 dependency already on main (the published previous version still required `rightkit-fs` ^0.4, so consumers carried two `rightkit-fs` versions; bogusyogi/pulse#643).

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-embed` 0.6 -> 0.7. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572).
- Breaking: embedding and retrieval are behind the new feature `embed`, off by default: the modules `embed` and `retriever` and their re-exports (`Embedder`, `HashEmbedder`, `EmbedProviderReport`, `MemoryRetriever`, `CortexProjection`, `LexicalHit`, `ProjectedEntry`, `ProjectedKind`), and with them the `rightkit-embed` dependency (its ONNX inference and SQLite vector stack). `rightkit-memory-client`, which needs only `MemoryEntry`, `MemoryTier` and `default_scope`, no longer pulls that stack into `rightkit-agent-engine-mobile-runtime` (a staticlib) and `rightkit-agent-server`. A crate that uses those items enables `features = ["embed"]` (`rightkit-memory` and `rightkit-context-runtime` do). `EMBEDDING_MAX_SEQUENCE_TOKENS` stays at the root (defined in `fingerprint`; `embed::EMBEDDING_MAX_SEQUENCE_TOKENS` with the feature).

## 0.1.1

- `MemoryTier::as_str` and `MemoryTier::parse`, and `PartialEq` on `MemoryEntry`, so the memory client (`rightkit-memory-client`) uses these types instead of declaring its own copies. Additive. Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `cortex-core` (engine).
