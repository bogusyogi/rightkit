# Changelog

## 0.4.1

- Fixed: `temporal` now parses UTC timestamps into validated `(epoch_secs, nanos)` instants (checking calendar month/day including leap years and clock ranges, normalizing fractional trailing zeros) and uses instant ordering for interval validation, supersession checks, and as-of queries.
- Fixed: `temporal` candidate resolution now excludes rows with `invalid_at <= as_of` or `expires_at <= as_of` independently of `valid_at` availability before the unknown-start fallback, so expired facts never shadow valid facts in subsequent scopes.

## 0.4.0

- Breaking for dependents: needs `rightkit-context-protocol` 0.4, and types of that crate are in the public API.

## 0.3.0 (unpublished)
- Fixed: sealing a store, and `export_encrypted_copy` and `export_plaintext_copy`, failed with `unable to open database` when a directory on the path was a link (macOS `/var` is one). A link at the destination's own name is still refused. Not compiled.

- Fixed: two requests replaying the same queued context events no longer fail the slower one (`membrane event outbox acknowledgement conflict`), which could also stop a store from opening. Not compiled.
- Fixed: sealing the store encrypts the upgrade backups beside it (`<store>.pre-*.bak`) too; they stayed readable without the key. `seal_unfinished` reports such a backup beside an encrypted store, so a store sealed earlier is settled at the next start. Not compiled.
- **Data loss:** `seal_plaintext_store` refuses a store that another connection has open, keeps everyone else out until the store is replaced (on Windows until just before the rename), and no longer deletes the write-ahead log of another program. `store_is_sealed` no longer drops the locks this process has on the store: with encryption on, a store reopened in the resident could lose its write-ahead log to the next command that closed it. The caller must own the store. `settle_interrupted_seal` takes the key as an `Option`; new `seal_unfinished`. Both also cover the plaintext backup a killed seal was still writing, which stayed on the disk for good. Not compiled.
- **Breaking:** opening a store upgrades it in place from schema 1 to 2, also for a read-only open. A program still on 0.2.5 sets an upgraded store aside and starts with an empty one, so ship every program that opens the store together.
- Changed: an older store (schema 1) is upgraded in place to schema 2 (row-scope columns; purge lineage, profile grant, agent namespace and sensitive partition tables) after a checked backup: `quick_check` on the backup, every memory compared after the upgrade, three backups kept. Read-only opens upgrade first. A newer store is left untouched and the open fails with `StoreNewerError` (`STORE_NEWER`, `store_newer_error`). The store is no longer set aside on a schema mismatch.
- A build that runs 0.2.5 or earlier sets a schema 2 store aside as mismatched. Every host that opens one store needs 0.3.0 before the first upgrade.
- Added: encryption at rest for hosts that build `rightkit-db` with SQLCipher (`db::StoreKeyProvider`, `install_key_provider`, `MAIN_KEY_LABEL`, `seal_plaintext_store`, `settle_interrupted_seal`, `export_encrypted_copy`, `export_plaintext_copy`, `store_is_sealed`), sensitive partitions (`open_sensitive_partition`) and `db::open_store_read_only`.
- Added: `purge_store` with `PurgeReport` and `PURGE_CONFIRMATION`; purge lineage, profile grant, agent namespace, scope stamping and visibility functions in `memdb`; `memdb::RecallLog` with `MemDb::log_recall_to`; `install_store_host_name` for the refusal wording.
- Fixed: a failed rotation or removal of a prompt telemetry cursor is reported on stderr; the cursor rotation and the replacement record use `rightkit-fs` publication.

## 0.2.5

- Fixed (Prana M-J38, RightKit #2499, bogusyogi/prana#799): Prana agent sources now round-trip through the neutral form. `import_neutral` accepts `raw_sha256` as bare hex or one `sha256:` prefix and keeps its spelling. A source deduplicated onto another memory keeps a distinct body, carried as an optional wire-only `raw_body` that `export_neutral` writes only when it differs from `content`; import verifies `raw_sha256` against it, else `content`. Other lines and the public Rust API are unchanged.
- Added (Prana MEM-1, bogusyogi/pulse#803, B-J18): tombstones travel through the neutral form. `export_neutral` writes one `NeutralTombstone` line (`rightkit.memory.neutral-tombstone.v1`: `id`, `deleted_at`) per `deletions` row after the memory lines, and its count includes them. `import_neutral` records a tombstone line on the target's `deletions` list (`Inserted`, or `AlreadyPresent` the second time), never deleting: a tombstone whose id is live in the target is rejected as `tombstone_conflict`, and a store with no `deletions` table as `no_tombstone_list`. A tombstone whose `deleted_at` is not the `YYYY-MM-DDTHH:MM:SSZ` UTC form the store writes (empty, not a date, an impossible date or time, lowercase, an offset, a fraction or trailing text) is rejected as `invalid_deleted_at` before anything is written, so its id is not recorded and cannot later block a live import of that id (orthic#36 review of #2374). Memory lines and their rules are unchanged. No unit tests, per the 2026-11-03 rule; the journey is Pulse's B-J18.

## 0.2.4

- Fixed (Prana MEM-2, bogusyogi/pulse#814): rows written before scopes existed (no subject, no household) were invisible to every caller once scopes were enforced, contrary to Membrane's `docs/contracts/memory-scope.md` ("existing memories stay visible to their owner exactly as today"). `CallerScopeV1` gains `owner` (serde default false) and `as_owner()`; `can_read` and `visibility_filter` show those rows to the owner only. `mint` is unchanged and mints a non-owner. Additive.

## 0.2.3

- Added to `scope` (Prana MEM-1; additive, nothing existing changes): `CallerScopeV1` (subject, household, agent, workspace descriptor, purpose, cleared sensitive domains; `mint` validates, `can_read` and `visibility_filter` apply one rule in code and as a SQL predicate over the row columns, `agent_namespace` is the private namespace per agent), `RowScopeV1` (the row columns), `ProfileGrantV1` with `resolve_profile_access` (identity card only unless an active grant names the specialist), `PurgeLineageV1` with `PURGE_SURFACES`, and `SensitivePartitionV1` (own file, own key label per sensitive domain). Re-exported from the crate root. Written, not compiled. No unit tests, per the 2026-11-03 rule.

## 0.2.2

- Temporal fact operations accept the resident writer connection (`temporal::TemporalDatabase`, `TemporalFactStore<D = MemDb>`; the default store type is unchanged, so existing callers compile as before). Fact admission, validity queries, conflict resolution, lineage and supersession keep their rules; signed dates reuse `rightkit-time` 0.1.4.
- Observable event writes accept an explicit database path (`db::record_observable_event_at_path`), and hosts that select paths before opening a store get `companion_db_path(memory_path, fallback_stem, suffix)` (the host supplies the stem and suffix; the previous names stay the default for existing callers) and `scope::workspace_root_from(explicit, config_path, schema_version)` for workspace root validation with a caller-selected config path and accepted schema version.

## 0.2.1

- Added `neutral` (RK-7; additive, nothing existing changes): `export_neutral` writes one JSON line per memory (format `rightkit.memory.neutral.v1`, named after the crate family's `rightkit.<area>.<thing>.vN` schemas and distinct from `membrane.cortex-backup.v3`; import also accepts the Membrane dry-run's draft name `membrane.memory-export.v0-draft` but export never writes it; `name_source` is `id_suffix_after_scope_prefix` or `id_unqualified_legacy` and `updated` is `null` when the store has none, both as in the Membrane dry-run export of the v27 set-aside store: body byte-exact with its SHA-256, provenance, identity, lifecycle, usage, and the dropped-embedding evidence), reading any layout read-only (`export_neutral_from_path` opens the file read-only and never creates it); `import_neutral` adds lines to a current-layout store without wiping or updating anything, idempotent on id plus body hash, one transaction per line, and returns per line `Inserted`, `AlreadyPresent` or `Rejected` with a code (hash or byte mismatch, id with a different body, deleted or quarantined id, identity or agent-source collision). Imported rows have no embedding (the caller re-embeds); the FTS5 projection is written; the `links` table is left to the caller reindex. The backup restore (`restore_cortex`, which wipes first) is not used. Written, not compiled. No unit tests, per the 2026-11-03 rule.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-context-protocol` 0.1 -> 0.2, `rightkit-logs` 0.3 -> 0.4. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572). No source change in this crate since 0.1.1.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `cortex-store` (engine).
