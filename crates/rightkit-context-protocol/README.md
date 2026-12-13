# rightkit-context-protocol

Context protocol contract: typed scope-grant, candidate-set, packet, receipt and knowledge-emission shapes, their canonical JSON Schemas, and the canonical byte/digest contract.

Moved into RightKit from `membrane-protocol` (engine) on 2026-11-01.


The **contract source of truth** for the Membrane protocol's five typed shapes.

| Shape               | Rust type                 | JSON Schema                                       | Golden fixture                                  |
|---------------------|---------------------------|---------------------------------------------------|-------------------------------------------------|
| ScopeGrant          | `ScopeGrantV1`            | `schemas/scope-grant.v1.schema.json`              | `schemas/registry/scope-grant.v1.golden.json`         |
| ContextCandidateSet | `ContextCandidateSetV1`   | `schemas/context-candidate-set.v1.schema.json`    | `schemas/registry/context-candidate-set.v1.golden.json` |
| ContextPacket       | `ContextPacketV1`         | `schemas/context-packet.v1.schema.json`           | `schemas/registry/context-packet.v1.golden.json`      |
| ContextPacket (v2)  | `ContextPacketV2`         | `schemas/context-packet.v2.schema.json`           | `schemas/registry/context-packet.v2.golden.json`      |
| ContextReceipt      | `ContextReceiptV1`        | `schemas/context-receipt.v1.schema.json`          | `schemas/registry/context-receipt.v1.golden.json`     |
| KnowledgeEmission   | `KnowledgeEmissionV1`     | `schemas/knowledge-emission.v1.schema.json`       | `schemas/registry/knowledge-emission.v1.golden.json`  |

Packet v1 is the default and stays frozen. Packet v2 adds an optional per-block `recoveryHandle` and is written only after the caller negotiates it: `ContextPacketVersion::negotiate(&[1, 2])` picks v2, an empty list keeps v1, and a list without 1 or 2 is refused. `BlockV1` keeps `deny_unknown_fields`, so a v1 reader refuses a block that carries `recoveryHandle`; `ContextPacketV1::try_from(v2)` refuses the same way, and `ContextPacketV2::from(v1)` lifts a v1 packet with no handles.

The Rust types in `src/types.rs` are authoritative. Everything else — the JSON
Schemas, the golden fixtures, the TypeScript binding — is derived from and
pinned to them.

## Layout

- `src/types.rs` — the five shapes (serde, `camelCase`, `deny_unknown_fields`).
- `src/canonical.rs` — the canonical-byte serializer (`canonicalize`) and the
  `sha256:` digest. This is the cross-language byte contract.
- `src/lib.rs` — the `SHAPES` registry embedding each schema + fixture, and the
  `CanonicalSerialize` trait (`.canonical_json()` / `.canonical_digest()`).
- `tests/roundtrip.rs` — per-shape: schema-validate the fixture, deserialize to
  the Rust type, re-serialize, and require byte-identical canonical form; plus a
  pinned-digest test.
- `tests/common/mod.rs` — a dependency-free minimal JSON-Schema validator.

## Verify

```sh
cargo test
```

Both suites read the **same** fixture files and assert the **same** canonical
`sha256:` digests, so a contract drift fails on both sides. See
[`docs/reference/protocol/source-of-truth.md`](https://github.com/Orthic-Labs/Membrane/blob/main/docs/reference/protocol/source-of-truth.md)
for the full story.
