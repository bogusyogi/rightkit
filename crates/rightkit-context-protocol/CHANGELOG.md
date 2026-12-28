# Changelog

## Unreleased

- **Breaking** for exhaustive matches: `ResidentOp::Embed` with `EmbedArgs`, `EmbedRole`, `EmbedDataV1`, `EMBED_MAX_TEXTS` and `EMBED_MAX_TEXT_BYTES`.

## 0.3.0

- New feature `observable` (default on): the `ObservableEventEnvelopeV1` constructors and the `rightkit-logs` dependency. Not compiled.
- **Breaking:** the hook dispatch result and host response are generic over the event name (`HookEventName`, default `HookEvent`); A response without `hookSpecificOutput` now reads back. Not compiled.
- **Breaking:** token, character and ceiling counts are `u64` (were `u32`). New `ContextCandidateSetV1::from_host_value` reads a host's set, dropping keys the contract does not name. Not compiled. (RightKit audit.)
- `rightkit-fs` with the tree's one feature list (`fs`, `lock`, `json`, `digest`, `transaction`, `app-dirs`). Not compiled.

## 0.2.2

- Additive patch (O30): every `^0.2` requirement accepts it. A block's `recoveryHandle` is not added to context packet v1: the v1 schema `context-packet.v1.schema.json` is byte-identical to 0.2.1 (its `$defs.block` keeps `additionalProperties: false`), `BlockV1` and `ContextPacketV1` are unchanged and keep `deny_unknown_fields`, so a v1 writer never emits `recoveryHandle` and a v1 reader refuses a block that carries it.
- Context packet v2: `ContextPacketV2` and `BlockV2` (v1 plus an optional `recoveryHandle`, the retained-original handle of a reduced block), schema `context-packet.v2.schema.json` (`schemaVersion` const 2), golden fixture `context-packet.v2.golden.json`, and a `ContextPacketV2` entry appended to `SHAPES`.
- Explicit negotiation: `ContextPacketVersion` (default `V1`); `ContextPacketVersion::negotiate(accepted)` chooses V2 only when the caller lists 2 and keeps V1 for an empty list; `from_schema_version` reads a packet's version; `ContextPacketVersionError` names an unsupported version (`Unsupported`, `NoneAccepted`). `ContextPacketV2::from(v1)` lifts a packet with no handles; `ContextPacketV1::try_from(v2)` refuses a block with a handle (`RecoveryHandleRequiresV2`). Constants `CONTEXT_PACKET_V1_SCHEMA_VERSION`, `CONTEXT_PACKET_V2_SCHEMA_VERSION`, `CONTEXT_PACKET_SCHEMA_VERSIONS`.

## 0.2.1

- Released with the `rightkit-fs` 0.5 dependency already on main (the published previous version still required `rightkit-fs` ^0.4, so consumers carried two `rightkit-fs` versions; bogusyogi/pulse#643).

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-logs` 0.3 -> 0.4. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572). No source change in this crate since 0.1.1.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `membrane-protocol` (engine).
