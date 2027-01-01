# Changelog

## 0.4.1

- Needs `rightkit-memory-client` 0.6, which declares the memory tier and row itself and no longer depends on `rightkit-memory-core` or `rightkit-chat-bridge`.

## 0.4.0

- Split into `rightkit-context-store`, `-ledger`, `-pipeline` and `-signals`; this crate re-exports them under the same paths.
- Breaking: `MemoryStore` checkpoint methods are now the `checkpoint::CheckpointStore` trait; import it to call them.
- Breaking: public functions that took more than seven arguments take one `…Args` struct with the same names, for example `RecordReceiptArgs` and `SearchArgs`.
- Breaking for dependents: needs `rightkit-repo-graph` 0.7 and `rightkit-context-federation` 0.5, and types of at least one of them are in the public API.

## 0.3.1

- Fixed: a context pull kept its recovery store (`push-artifacts.sqlite`) in the repository it read, so the repository graph was stale right after the pull. The store is now under the state root. A handle from the old place is not found after the update; pull again.
- Fixed: on a computer where the state folder did not exist yet, Windows kept the memory store's key under the plain path and looked for it under the canonical one at the next start, so the encrypted store could not be opened. The folder is made before the key is named, and a key kept under the plain path is still found.
- Fixed: include `tests/llmlingua_golden.json` in the packaged crate so library tests compiled from the unpacked package (including `--features llmlingua-onnx`) find the embedded golden reference file.

## 0.3.0

- Breaking for dependents: needs `rightkit-context-protocol` 0.4, `rightkit-repo-graph` 0.6, `rightkit-context-core` 0.4, `rightkit-context-federation` 0.4, `rightkit-context-provider-sdk` 0.3, `rightkit-hooks` 0.5, `rightkit-memory-core` 0.4, `rightkit-memory-store` 0.4, `rightkit-memory-client` 0.4, and types of at least one of them are in the public API.
- Added: the resident answers `embed` from its one search model, and `embed_busy` at once while it loads or is occupied. It asks for a load only when the request says so.

- Additive: `RunHistory::default_journals` and `RunHistory::this_device`.
- Added: `ledger::pilot` scores a list of tasks against admitted Cortex facts without and with raw transcript bodies, citing session, event and lookup ref for each found fact. It reads only and trains or deletes nothing. Tested on made-up data on Linux; no real pilot has run.

- Additive: `blueprint check-docs` (`blueprint_documents::check_documents`) reports each Markdown document of a Git repository as current, superseded (with its replacement), referring to a missing file, or uncertain for owner review. It only reads.

- Added: `run_history`, a durable typed store of Legion and Gate run records, read from their journals without changing them, with per-device problems, quarantine, and a parity report against the old store. Tested on Linux only.

## 0.2.2

- Fixed: `blueprint export mermaid` ignored the word and wrote the HTML map. A word after `export` is now its format, and an unknown one is refused.

## 0.2.1

- Fixed: a message another agent's chat sent was kept in the history as the user's own words. It is skipped now, as injected context already was; the parser version rises, so stored transcripts are read again. Tested on Linux only.

## 0.2.0

- Fixed: a hook receipt lists only the blocks whose whole text reached the agent; a cut-off block, or one whose text sits inside another block, is no longer listed. Not compiled.
- Fixed: a ChatGPT export whose node lists a missing child no longer panics the sync; the child is skipped. Not compiled.
- Fixed: a conversion over the size limit reads as budget_exhausted, not as an unavailable source. Not compiled.
- Fixed: a failed read of the owner index state is an error, not an unpublished-index omission. Not compiled.
- Fixed: a skill document whose keywords are not a JSON array fails the catalog, instead of losing its keywords silently. Not compiled.
- Fixed: a literal search releases each document's source after scanning it. Not compiled.
- Uses the one set of context types; a host's candidate set is still read with extra keys dropped. Not compiled. (RightKit audit.)
- Security, not compiled: the pushed-memory secret check takes its shapes from `rightkit_logs::secrets`. Transcripts the ledger already stored are not redacted again.
- Additive, from a host, not compiled: `push::compress::llmlingua_assets_from_store` (feature `llmlingua-onnx`) fetches the catalogued model into the host\'s named store.
- Fixed: `blueprint path A B` answered found with an empty path; the two words are now its `from` and `to`.
- Fixed (Windows): tools installed with npm or pnpm (`eslint`, `tsc`, `typescript-language-server`, `pyright`) did not start, because the `sh` script beside their `.cmd` was picked. The `.cmd`'s node script is now run with `node.exe`, with read access to its `node_modules`; a `.cmd` with no such script is not run, because `cmd.exe` would read file names as commands. Not compiled.
- Fixed (data loss): Adapt insights were stored under the detector's name, so a later issue from the same detector replaced the earlier one and two in one batch failed it. Each is now stored under its issue id. Records already stored under a detector name are left as they are; applying that issue again adds a second record under its id. Batch ids now start `adapt-insights-v2-`, so a batch applied before can be applied again instead of being refused as a conflict. Not compiled.
- Fixed (privacy): deleting or quarantining a memory left its full text in the search index, and deleting left its link targets. Both now go with the row. Index rows left by earlier deletions stay until a `reindex`; the immutable record of what an agent pushed is still removed only by erase or purge. Not compiled.
- Fixed: rewriting a memory without naming an authority or influence reset them to `A2` and `reference`, and `curate` also turned the record into a plain `consolidated_memory`. A rewrite now keeps what is stored, and `curate` leaves `adapt` records alone. Not compiled.
- Fixed (data loss): a memory restored from quarantine came back as a plain `memory` record, so learned preferences and insights stopped being delivered. Quarantine now keeps the record's family, producer and type (three new nullable columns on `memory_quarantine`, added on open; no row is rewritten and the schema version is unchanged) and restore and backup carry them. Rows quarantined earlier have no record of their type. Not compiled.
- Fixed (secret exposure): a text too close to an existing memory was put in quarantine without the secret check, so a key or password in it was written to the store and its backups. Every write is now checked first; such a text is refused with `memory_secret_refused`, which names the kind of secret, and nothing is stored. Not compiled.

- Requires `rightkit-child-process` 0.5.20: an older version has no `run_git_read` and the build failed against it. Not compiled.
- Security: listing the skills of a workspace could start a program its git config names. It now starts none. Not compiled.
- Security: provenance and blueprint reads could start a program the workspace's git config names. Those reads now start none. Not compiled.
- `ledger::doc_spine::recall_in_root` searches one registered repository root inside the query, before its row limit.
- Fixed (data loss): a memory that differs from another only in a number, path, identifier, negation or the case of an identifier was dropped as its duplicate and reported as stored. It is now kept in quarantine and the error names both. One that says what it replaces (`supersedes`) is not held against that memory, and restoring from quarantine now puts the text beside the one it differs from. Answers name the memory a text joined: `memory push` gives `already-stored` (same text) or `deduplicated`, with `dedup.joinedTo`; `put` gives `joined`; the lifecycle receipt `joined`; `import` counts `imported`, `joined` and `inQuarantine` and no longer stops at a conflict. Not compiled.
- **Data loss:** `cortex_key::install` seals the store, and settles an interrupted seal, only while it holds the owner lock. Before, turning encryption on while a resident had the store open replaced the file under it, and what the resident saved after that was gone at its restart. The seal is now refused with a sentence that says what to do. Not compiled.
- Fixed (data loss): kept chat history is no longer deleted because the source manifest stopped listing its folder (deleted, renamed, on a disk that is not mounted). It stays, is reported as `source_unavailable`, and can be read once the source is listed again. Deletion for a withdrawn permission needs the new manifest field `revoked` (source ids). A host that relied on leaving a source out to delete it must send it. Not compiled.
- The registry path comes from `rightkit_memory_client::enrolment::registry_file` (same path). Written, not compiled.
- `release_identity` reads the build stamp through `rightkit-app-cli` (new dependency); same values. Not compiled.
- **Breaking:** `adapt recall` uses its query, which was ignored: only records whose rule shares a whole word with it are returned, and the others are reported as `query_nonmatch`. `adapt_service::inspect_preferences` takes the query.
- Fixed: git reads run with `GIT_OPTIONAL_LOCKS=0`, so one killed at its deadline no longer leaves an empty `.git/index.lock` in the user's repository.
- **Breaking:** requires `rightkit-context-federation` 0.3 and `rightkit-memory-store` 0.3, and `rightkit-repo-graph` 0.5 is in the public API.
- Every program that opens the graph folder moves to `rightkit-repo-graph` 0.5.0 in the same release; each stored graph is rebuilt once.
- The orphaned profile registry refusal is a host rule: `authorization::RegistryRules` and `install_registry_rules`. The default refuses, as before.
- A host sets `RIGHTKIT_CONTEXT_HOST_COMPONENT` (recorded with stored vectors) and `RIGHTKIT_CONTEXT_HOST_COMMAND` (the command named in hints). Build information, stored provenance and the resident endpoint report `RIGHTKIT_CONTEXT_HOST_BUILD` instead of this crate's version. The serving and install refusals name the host.
- `NativeFederation::explicit_pull` is present; the pull path already called it.
- Removed `pull::federation::run_memory_candidates`, which printed candidates without the caller filter and had no caller.
- **Breaking:** the resident no longer serves `POST /memory-candidates`, which returned memory candidates without the caller filter.
- The resident installs the host's state root before anything else it starts, so no graph is read or written under a repository's `.agent`.
- **Breaking:** the release identity is the shipped `build-stamp.json`, else `dev` with a zero commit; the build script no longer derives one from git, a snapshot file, `RIGHTKIT_CONTEXT_ENGINE_ROOT` or `RIGHTKIT_CONTEXT_SOURCE_*`.
- **Breaking:** the review input override is `<PREFIX>_BACKGROUND_REVIEW_INPUT` under the host's `RIGHTKIT_CONTEXT_ENV_PREFIX`; `BACKGROUND_REVIEW_INPUT_ENV` is replaced by `BACKGROUND_REVIEW_INPUT_SWITCH`.
- **Breaking:** session transcripts are admitted only from the hosts the build names in `RIGHTKIT_CONTEXT_TRANSCRIPT_HOSTS` (comma separated; unset, none); `session_transcript::append` takes the accepted hosts.
- **Breaking:** background review reads its configuration and writes its observations and proposals only beneath the workspace root; `CONFIG_PATH_ENV`, `OBSERVATIONS_PATH_ENV`, `BACKGROUND_REVIEW_PROPOSALS_PATH_ENV` and `BACKGROUND_SEMANTIC_PROVIDER_ENDPOINT_ENV` and their environment overrides are gone.
- Graph status carries each root's answer label, sensors and conditions; a rebuilding graph is not reported current; doctor reports the running model state; the catalog also looks under profile folders; the installation manifest lists ContextPacketV2; new `graph_health::plain_search_fallback`.
- Blueprint: every verb answers in process (`blueprint_one_shot` returns values), with change delivery, confined reads and evidence receipts (`blueprint_delivery`, `blueprint_reads`, `blueprint_wire`); the resident starts its code sensors. A host may set `RIGHTKIT_CONTEXT_HOST_BUILD` and `RIGHTKIT_CONTEXT_ROUTED_CHECK_LABEL`. New `release_identity::engine_identity`.
- Serve: the resident starts the search model, stop signals and console close go through `rightkit-sys`, the observation routes read the context catalog, the analysis directory follows the resident workspace, and failed `resident.json` refreshes and worker panics are reported.
- Resident: Blueprint supervision restarts and rebuilds failed watchers with backoff, keeps a preserved generation on a memory deferral, caps the build footprint and snapshot size, reports coverage and per-root errors; the Ledger owner is retried and its passes are reported under `ledger` in status. **Breaking:** `start_endpoint` takes the state root (the handler reads the resident store when a request arrives) and `EndpointContext` is gone. Nested repositories ignored by a parent are no longer skipped when a binding names them.
- Pull: an explicit pull uses the explicit provider set and full memory text, can name what did not fit (`omissionsUnnamed` with a recovery handle), finds a push resolver by itself, scopes recovery to the enrolled binding, answers without a memory store, and carries `providerReport` and the Blueprint `answerLabel`. `run_federate_value` and its helpers take structured arguments; `hook_mode_federate_authorized` takes `HookCaller` and `HookBudget`.
- Hook and pull answers carry `contextIdentities` and name what was left out (`omissions`, `omissionsUnnamed`, `recovery`); pull answers from the Blueprint graph when no memory store exists yet; a failed hook heartbeat or context receipt is logged.
- The background review runner admits curation through `GuardedProposalAdmission` (protected memories, circuit breaker, dry-run route) and skips a job whose protected set cannot be read; a runner panic is reported.
- CLI: every Blueprint verb of the host's `blueprint` command is mapped (`blueprint_args`, `blueprint_verb_writes`), and a graph-reading verb over a repository with no graph answers `membrane.blueprint.not_built.v1`. New commands `memory export-neutral` / `import-neutral` / `review-list` / `review-decide` / `review-prepare` (new module `memory_review`), `profile-grant` / `profile-revoke` / `profile-access` and `installation show`. `ingest-skills`, `skill-read` and `reindex` read the installed skill library. `curate` is guarded: protected memories become review proposals and `--acknowledge` clears the dry-run hold. `SERVING_REFUSAL` is public; the caller name is read from `<PREFIX>_CLIENT`.
- `POST /remember` and `push_memory_request` take the host's admission path through the new `cli::push_memory_into`: trust scan, secret refusal (`memory_secret_refused`), the owner key (`ownerKey`, refused with 403 `owner_key_invalid`, and refused from a non-owner caller), the named caller's private scope and row stamp, and idempotent admission. The answer is `{id, scope, caller, tier, name, keywords, provenance, requestId, sourceRecordId, status}` instead of the stored entry. New `cli::write_scope_for`. The text is stored byte for byte as sent; before, `/remember` and `push_memory_request` stored it trimmed.
- Memory reads are filtered to the caller: `op_memory_search` (and the new `memory_search_as`), `get_memory_in_process`, `list_memories_in_process` `memory_scopes_in_process` and the durable `recall`, `get` and `list` commands show a named caller only its own and permitted rows, under scopes without its private prefix. Search ranks by both arms when the store has an embedding model and each item carries `provenance`; the answer carries `caller`.
- `memory delete` takes `erase`, `purge` and `sourceOf`/`source`; new `cli::purge_memory_in_process`.
- `blueprint_delivery`, `blueprint_reads` and `blueprint_wire` (change delivery, conditions, waivers, bounded reads and evidence receipts over the graph work store), moved from an app. The `graph_health` entry for a root carries `answerLabel`, `sensors` and `conditions`. The receipt schema is `<product folder>EvidenceReceiptV1`. Not compiled.
- Pull memory candidates are filtered to what the session caller may see. `authorization` gains `session_memory_caller_for`, `mint_caller_scope`, `memory_visibility` and the named-caller rules; the host's `<PREFIX>_CALLER` names the caller and `<PREFIX>_MEMORY_SCOPE=off` turns the filter off.
- `MemoryStore` gains memory purge and its replay, `erase_source`, `.vectors.sqlite3` vector files, skill library ingest and read, `remember_with_provenance`, `remember_placed`, `fact_status`, guarded consolidation and the `Off`, `Loading`, `FetchFailed` and `InUse` model states.
- New module `cortex_key`: `install(&KeySettings, state_root, main_store)` keeps the main store's key in the OS credential store and seals or settles the store. Requires `rightkit-credentials` 0.5.17.
- New modules `resident_model`, `memory_provenance` and `review_guard`; `freshness` records committed writes.
- A host sets `RIGHTKIT_CONTEXT_ENV_PREFIX`, `RIGHTKIT_CONTEXT_HOST_NAME`, `RIGHTKIT_CONTEXT_MODEL_LEASE_NAME` and `RIGHTKIT_CONTEXT_MODEL_STORE_APP` when it builds.
- **Breaking:** `record_external_lifecycle` takes `ExternalOutcome` and `ExternalRecord`; `try_put_attributed_lifecycle_observed` takes `PutRecord`; `try_list_bounded` takes a caller scope; `remember_consolidated` takes a scope; `try_put_with_metadata_observed` takes `PutRecord`; `MemoryStore::db` is public. `ModelReadiness` gains `Off`, `Loading`, `FetchFailed` and `InUse`; `MemoryHealth` gains `model`, `AgentPushInputV1` gains `row_scope`, `producer` and `name`, `AdmissionDispositionV1` gains `id` and `existing_id`.
- `POST /remember_consolidated` reads `scope`.
- `sensor_hub` (the resident code sensors over a `SensorHost`, with its language-server client) and `sensor_parse` (analyser output to problems) are new.
- `markdown` and `lifecycle_log` are public.
- `push::compress::install_token_counter` lets a host name the token counter for Push budgets and the basis recorded beside its counts (`compress::token_basis`, `PrepEntry.token_basis`); the default stays the word count, `lexical_whitespace_v1`.
- `compress_to_budget` returns text already within budget unchanged, gives blank lines no cost, keeps a trimmed line's break and refits until the output is within budget.
- `compress::compress_with_model` runs the ONNX model or fails; the ONNX path keeps protected spans verbatim. `compress::install_llmlingua_assets` lets a host supply the model and tokenizer.
- Packet reduction fits each block to its share of a declared budget, including recovery markers and whole-response framing. `packet_selection::retain_omissions`, `recovery_binding` and `finalize_receipts` are public.
- `membrane_push_resolve` also looks in the shared store and the session scope, answers with `<product>.context.resolve.v1` and reports `expired`, `not_found` or `denied`.
- Agent memory source rows no longer hold a foreign key to `memories`; an older table is rebuilt in place with its rows.
- Query-aware compression also keeps links, `path:line` citations and fenced blocks.


- An installed binary is also one beside the engine binary on Linux or in a trusted shared runtime copy. The host names both at build time with `RIGHTKIT_CONTEXT_ENGINE_BINARY` and `RIGHTKIT_CONTEXT_SHARED_RUNTIME_DIR`.
- `paths` carries the resident workspace and the skill library root.
- Memory writes carrying secret material are refused with `memory_secret_refused` before they are embedded or stored, and `POST /remember` reports a failed write instead of returning an id.
- Recovery uses the resident workspace once a resident sets it, adds `RecoveryStore::shared`, and reads the push session from the variable named by `RIGHTKIT_CONTEXT_PUSH_SESSION_ENV`. The store opens when a parent of its folder is a symbolic link, as macOS `/var` is; its own folder must still be a real directory.
- `sensor_compile_control`, `sensor_one_shot`, `sensor_supervisor` and `wake` are public.
- Uses `rightkit-memory-store` 0.3.0. A host names itself once at startup with `memdb::install_store_host_name`.

- **Breaking for installed data:** the data folder name is a build parameter, `RIGHTKIT_CONTEXT_PRODUCT_DIR` (`paths::PRODUCT_DIR_NAME`, default `rightkit-context`). A host that shipped before this release sets it to its own product name, or its databases are looked for in a new place.
- `ledger::service` and `ledger::provider` are public. The resident owner is installed by `install_owner_attempt`, which a resident retries until it succeeds; `owner_status` reports the last failure, and `active_owner` answers `membrane_unavailable:retrying` until then.
- `ledger::service::register_source` (waits out a busy writer for a bounded time), `open_cli_reader` and `LedgerDb::open_default_reader`.
- The ledger query builds its `MATCH` expression and weighted bm25 with `rightkit-search`.
- Transcript lane: archived Codex rollouts (`.jsonl.zst`) are read and their citations verify; a current message that lost its search chunks gets them back; a failed WAL scrub or `secure_delete` after an erasure is an error, not silence.
- A ledger work-budget handler that cannot be installed is an error.
- Written, not compiled.
- Security: a path from outside that is a network path is refused from its text, before the disk is asked, unless it is or lies below a root in the installation registry; `\\.\` and `\??\` paths are always refused. On Windows, looking at `\\server\share` contacts that server and can send it the user's login. On Windows only; elsewhere two leading slashes are an ordinary path. Covers `/federate` `repo`, the `pull` and hook `cwd`, the `blueprint` op's `cwd` and file, every path a `blueprint` query names (`--repo-root`, `--repo <id>=<root>`, `--path`, positional words; so a search for text shaped like a network path is refused too, a `// ` comment marker apart), and the anchor and freshness routes. Drive paths, mapped letters included, are unchanged. A repository on a share or under `\\wsl.localhost` must be enrolled.
- PDF text with octal escapes is read as the character they name, not as its digits. Not compiled.
- HTML documents no longer put script, style or comment text into the ledger. Not compiled.
- Large unbroken blocks, such as a table with no blank lines, are split into projections in much less time. Not compiled.
- A section read whose byte budget is smaller than the next character returns that character instead of an empty page. Not compiled.
- One file whose name holds a control character no longer stops the markdown corpus from indexing. Not compiled.
- A document reference that names a Windows device, such as CON or nul.txt, is refused. Not compiled.
- A recall budget in a host payload above 32768 tokens is clamped to 32768. Not compiled.
- A provider whose name only contains another provider's name is no longer reported as that provider in the startup orientation. Not compiled.

## 0.1.11

- A context pull names each delivered block's `trustClass` and `instructionPolicy` in `detail.sources` (bogusyogi/coderight#67).
- Requires `rightkit-hooks` 0.4.0.

- Requires `rightkit-repo-graph` 0.5.0.

## 0.1.10

- Ledger maintenance (bogusyogi/prana#885): full-text index counts are exact per document and stay shared between unchanged root syncs, so a root sync no longer recounts documents it did not change. Index updates are bounded by rowid, touching only the rows of the documents being changed. Owner publication of the ledger is atomic: a publication either lands whole or leaves the previous state in place.

## 0.1.9

- Transcript lane (pulse#431, MDP-062): provider `claude` is accepted in the manifest and its citations verify by byte range like Codex ones; `MAX_TOOL_BYTES` equals `MAX_TEXT_BYTES` (256 KB); `TxQuery.kind` filters by message kind; files whose source is deleted are marked `source_gone` (was `missing`) and reported as `files_source_gone` / `filesSourceGone`, with `source_gone` on `Citation` and `TxHit`. Written, not compiled.
- `authorization::default_registry_path` takes the home through `rightkit_fs` profile-aware home instead of raw `APPDATA`/`HOME`, so a process started from a `ClaudeProfiles/<name>` shell reads the account's `Cortex/project-registry.json`, not a per-profile copy (pulse#364). No API change. Written, not compiled.
- Transcript lane, Claude Code (orthic#36 O24): a `claude` source now ingests the session `.jsonl` files under its projects root through `transcript_parse::claude_line` (new, public). User and assistant text, `tool_use` and `tool_result` blocks become messages that cite the exact line's byte range and SHA-256, so `verify_citation` re-hashes them and returns `false` when the line changed. A provider other than `codex`, `claude` or `chatgpt` fails with `ledger_transcript_provider_unsupported` in maintenance and in `verify_citation`, instead of being read as a ChatGPT export. Written, not compiled.
- Transcript lane, Off pauses (MDP-062): `maintain` with the manifest absent or disabled returns without touching the store; it no longer purges it. Only `erase_conversation` and `erase_source` delete. `SyncReport.purged_rows` stays and is always 0. Written, not compiled.
- Transcript lane store contract, matched to Pulse: `PARSER_VERSION` is `ledger.transcript-parse.v3` and `STORE_SCHEMA` (now public) is `ledger.transcripts.v3`. `ensure_schema` relabels files stored as `missing` to `source_gone` and records the v3 schema; running it again changes nothing. Tool calls and tool results written from now on are searchable, as `TxQuery.kind` already offered; ones already stored stay unindexed until their text changes or they are erased and re-read. Files stored under v2 are parsed again on the next pass. Written, not compiled.
- `authorization::load_installation_registry` fails with an installation-grant denial whose detail starts with `profile_registry_orphaned` when the raw `APPDATA`/`HOME` registry (a `ClaudeProfiles` shell's own copy) holds a binding (root and repository id) that the account registry lacks. The denial names both files. The profile copy is never ignored without notice. Written, not compiled.
- `authorization::refuse_orphaning_registry_write(account_path, proposed)` (new, public) applies that same rule to a registry value a writer is about to store: it returns the same `profile_registry_orphaned` denial, and is skipped under the same QA registry override. `load_installation_registry` is unchanged. Written, not compiled.

## 0.1.8

- `build.rs` takes the engine root only from `RIGHTKIT_CONTEXT_ENGINE_ROOT`. It no longer guesses an engine checkout from a `crates/` parent: in RightKit's own checkout that guess named RightKit's root, stamped RightKit's commit into the binary and watched git's `HEAD`, so every commit rebuilt this crate and everything above it (bogusyogi/rightkit#2118). Without the variable the build identifies itself from its own sources, as a registry build already did, so a registry build is unchanged. No API change.

## 0.1.7

- `build.rs` no longer watches the repository root directory. Cargo reran the build script, and rebuilt the crate and its dependents, whenever any file in the root changed; it now watches only the inputs it reads (bogusyogi/rightkit#2118). No API or behaviour change.

## 0.1.6

- Requires `rightkit-repo-graph` 0.4.0 (dependency requirement raised; no API change here).

## 0.1.5

- Requires `rightkit-hooks` 0.3.0. No behaviour change.
- `RecoveryStore::with_observer(RecoveryObserver)` (PL-37, additive): a per-store sink for restore observations. A verified restore hands its `RecoveryObservation { verb, before_bytes, after_bytes, metadata, opportunity }` to the store's own observer, once, after the selected bytes were verified and before the final reference is read, instead of the process-wide telemetry sink. Without an observer the store records through the process-wide telemetry as before. Lets Pulse keep its own counters and sink and its `opportunityDigest` (a hash of the verified source digest, which a byte-count callback cannot reproduce). Written, not compiled.
- Accept host-resolved alternate paths after migration & report unreadable candidates. Expose budgeted grant reads, controlled publication recording & installation-scoped pending lookup.
- Controlled publication refreshes the cancellation check and SQLite's busy timeout before begin, insert and commit, and restores the normal timeout afterwards; once commit starts, its result controls the receipt. SQLite's timeout is not a wall-clock guarantee (documented on the budget).
- Memory candidate projection from a resident's own store: `memory_provider::project_memory_candidates` takes the ordered scope chain and memory snapshot, reads dimensions only for the selected candidates and samples repository freshness late; `project_baseline_candidates` with the `BaselinePreferenceInventory` trait ranks baseline preferences from read-only access to eligible memory ids, candidates and live record-to-memory and scope bindings. An inventory failure is a stale omission before any entry read. The trait is trusted input: the resident verifies Adapt provenance first and projection does not authenticate the flags it is given.

## 0.1.4 (2026-11-16)

- The package no longer ships `src/push/mod.rs`, a module root that nothing declared (the crate's `push` is `pull`, which reaches the other `src/push/*.rs` files by `#[path]`; those stay). No public item, feature or behaviour changes; the compiled library is unchanged.

## 0.1.3

- `release_identity::target_triple()` also names `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu` (it reported `unsupported` on Linux). Status JSON `target` and the installation manifest record the real target there; Windows and macOS are unchanged.

## 0.1.2

- Requires `rightkit-repo-graph` 0.3 (was 0.2): its `framework_intelligence::FiFile` now borrows its text. No source change in this crate (#1572).

## 0.1.1

- Enables `rightkit-memory-core`'s `embed` feature (0.2 puts embedding and retrieval behind it), which the store and `adapt` commands use.
- Session transcripts of any agent server's host, not only CodeRight's (`rightkit-agent-server` names its rows after the app it runs in, `<app>_event_v1`): `session_transcript` append accepts a row whose type is `<host>_event_v1` for the host its `host` and provenance source name, records that host as the provenance source, and refuses a batch whose rows name a host other than the stream's. `adapt mine-session` normalizes a stream for the host its rows name (`rightkit-agent-transcript` 0.1.3 `parse_absorbed_rows_for_host`) and records it on the taste review source; reverification parses for the recorded host (CodeRight when none is recorded). CodeRight streams behave as before.
- Depends on `rightkit-adapt` 0.2.0 instead of `rightkit-adapt-taste`: the same code under the name the shape review gives it (`rightkit-adapt-taste` 0.1.2 re-exports `rightkit-adapt`, so the adapt types this crate exposes, such as `PreferenceDeliveryCandidateV1`, are the same items under either path). Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation.

- `paths::resolve` no longer calls `Options::qa_overrides` and `Options::test_root`, which rightkit-fs 0.4.11 removed with the test-mode residue.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `membrane-runtime` (engine).
