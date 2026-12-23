# graph.db size audit (blueprint-oss-gap, size)

Source: `src/migrations.rs` (schema v1 plus v2), `src/store.rs` (writers and full loader), and a grep of every `FROM` / `JOIN` / `INSERT` for each table in `src/`. Nothing here was run: no graph was opened or measured, so the "likely dominant" lines are inferred from row shape and index count, not from `dbstat`. The Dell totals (pulse 749 MB, rightkit 3.21 GB, `wf_e064` 2.41 GB) are in `/Volumes/D/scratch/membrane-issues-20261212/blueprint-oss-gap.md`. Measure with `SELECT name, SUM(pgsize) FROM dbstat GROUP BY name` on a copy before dropping anything.

Reading code, "read" means a `SELECT` whose result reaches an answer or a decision. "Written only" means the crate inserts or updates it and no query reads the content back.

## Readers by table

| Table | What reads it | Never read |
|---|---|---|
| `files` | `store::load_generation` (all columns), `indexed_read` (path, node_id, name lookups), `refresh_view`, `engine`, `delta_store`, `doc_claims`, `inventory_check` | `qualified_name`, `confidence` and `evidence` on file rows are loaded whole but no query filters on them |
| `symbols` | `load_generation`, `indexed_read` (id, path, `lower(name)`, `lower(qualified_name)`, LIKE), `file_structure`, `text_verbs`, `refresh_view`, `delta_store` | `evidence` and `extra` JSON are read only by the full loader |
| `edges` | `load_generation` (ordered by rowid), `indexed_read` (COUNT by source/target), `rank5_edges` (`tier`, `site_path`, `site_line`, `input_hash`), `text_verbs`, `refresh_view`, `framework_refresh` | virtual column `site_start_byte` (no reader anywhere); `idx_edges_gen_source_kind_tier` has no query using `(generation_id, source, kind, tier)` outside the full loader |
| `annotation_nodes` | `load_generation`, `indexed_read` id check, `store::annotation payload` by id | |
| `refs` | `ref_rows.rs`: distinct files by name, unresolved count by name | `qualifier`, `start_byte`, `line` are written, not selected |
| `vectors` | none | the whole table: no `INSERT` exists in this crate; only `DELETE FROM vectors` in `clear_generation_rows` |
| `symbol_search` (FTS5) | none | the whole table: no `INSERT`, no `MATCH` in this crate; only `DELETE` in `clear_generation_rows`. Search runs from `symbols` and `lower(...)` indexes |
| `symbol_terms` | none | the whole table: no `INSERT`, no `SELECT`; only `DELETE`. Its covering index and `idx_symbol_terms_symbol` are empty weight |
| `provider_ranks` | `load_generation` (rank order for provider conflicts) | |
| `node_provider` | `delta_store`, `store_delta` (owner lookups during refresh) | |
| `generation` | `read_generation_envelope`, `load_generation`, `lib_generated_docs` (manifest, repoRoot, document marker) | |
| `generation_leaf` | `merkle_ledger` (directory digests), `lib_application_snapshots` (leaves), `graph_views` | |
| `file_state` | `store_delta` per-path row at refresh | all columns are read once per path at refresh (`store_delta.rs:128`) and never in answers |
| `fact_owner` | `store_delta`, `delta_store`: by `source_path` (and provider) at refresh | `freshness_domain`, `repo_root`, `generation_id` indexes have no reader beside `idx_fact_owner_path` and `idx_fact_owner_provider_path` |
| `dependency_index` | `store_delta` (one read; deletes by source or dependent) | |
| `watch_state` | `store_delta`, `freshness_barrier`, `incremental_phase2` (key/value flags) | |
| `event_journal` | `freshness_barrier`: `COUNT(*) WHERE applied=0`; `UPDATE` to mark applied | rows are never read back; applied rows are never deleted, so the table only grows. No `INSERT` in this crate (the host writes it) |
| `generation_receipt` | none | the whole table: `freshness_barrier` inserts one per barrier and nothing selects it; never trimmed |
| `artifact_state` | `store` (document-projection fingerprint) | |
| `documents`, `claims`, `claim_code_edges`, `document_supersession` | `store` document load, `orientation_sections`, `lib_generated_docs`, `doc_claims` | |
| `named_snapshot` | `lib_application_snapshots` (get, list, `changes_since`), `store::read_named_snapshots` carried across rebuild | `identity_json` (every leaf digest plus the semantic graph) is read only by `get_snapshot` and `changes_since` for the one name asked |
| `task_seed_vectors` | `hybrid_task` (prompt cache) | |
| `meta` | `migrations::schema_version` | |

## Likely dominant on disk (unmeasured)

1. `edges`: one row per relation, each with a JSON `evidence` array and `extra`, plus two composite indexes (`idx_edges_gen_target_kind_tier`, `idx_edges_gen_source_kind_tier`) that repeat `generation_id` and a `site_path` string per entry.
2. `symbols`: `labels`, `evidence`, `extra` JSON per row plus `idx_symbols_lower_name`, `idx_symbols_lower_qualified`, `idx_symbols_ordinal`.
3. `fact_owner`: one row per node and edge with five indexes; the `repo_root` index stores the root string per entry.
4. `generation_leaf`, `refs`, `file_state`: one row per file or reference.
5. `event_journal` and `generation_receipt`: unbounded, never trimmed.
6. `named_snapshot`: one full identity per user-named snapshot; never trimmed automatically (below).

The loader also materialises `files`, `symbols`, `annotation_nodes` and `edges` in full (`store.rs` `load_generation`), so what is large on disk is large in memory. That matches the Dell's 226,026 entities per incremental load.

## What can be dropped without changing an answer

- `vectors`, `symbol_search`, `symbol_terms`: never filled by this crate and never read. Empty today; dropping them removes dead indexes. A schema change, so it needs a version bump and a rebuild, and is not done here.
- `edges.site_start_byte`: virtual, unread, costs nothing on disk; harmless.
- `generation_receipt` and applied `event_journal` rows: retain a bounded tail. Not done here; the writer is `freshness_barrier.rs`, outside this lane.
- `named_snapshot`: not trimmed. Each row is a snapshot the user created with `snapshot create <name>` and later asks for by name (`snapshot get`, `changes --since <name>`); it cannot be rebuilt from source, and nothing here may delete it. Trimming old generations needs an owner decision (an explicit prune verb or a documented cap), not a rule that runs on every open.

## Retention done in this lane

- Snapshots: no automatic deletion. An earlier version deleted snapshots of older generations on every writer open; that was removed because it lost user data silently.
- Whole-directory pruning (`graph_dir::prune_orphaned_graphs`): the state directory of a repository that was deleted, after seven days without a write. A whole deleted tree counts only on Windows and macOS with a `volume.id` record matching the nearest existing ancestor; a graph without one (every graph built before 0.4.5, until its next full build) needs the parent to exist. The kept (requesting) repository is never removed.
- Set-aside stores (`graph.db.replaced-<ms>` and sidecars): deleted after a build publishes, and by the prune under the construction lease, only beside a complete and checkpointed generation. One that cannot be read, has a newer schema, or holds a named snapshot the current store lacks, stays. `graph.db.corrupt-*` stores are not deleted.
- Idle workflow checkouts: for a `wf_*` state directory whose checkout still exists and in which nothing was written for three days, only the `graph` subdirectory is removed (`graph.db`, `full-constructions.jsonl`, `map.html`, all derived from source, so the next request rebuilds it). The findings baselines beside it stay. The graph stays whole when its store holds any named snapshot, or when that cannot be read.
