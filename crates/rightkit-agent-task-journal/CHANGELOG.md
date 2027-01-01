# Changelog

## 0.3.0

- **Breaking**: the journal links no mesh and no device link. The host supplies who the paired devices are and carries the records: `PeerTrust`, `RecordStore`, `PeerInfo`, `Change` and `MeshError` are this crate's own neutral types (`host_link`), and `Carrier::new` and `JournalRecordStore::new` take the host's `PeerTrust`. The device-link replay store (`replay`: `JournalReplay`, `JournalLink`) left for the host that owns the device link. `check_ask` takes the host's owner-pairing check in place of a registry path; `verify_ask_origin` is gone. Features `mesh-sync` and `link-replay` pull nothing. Not compiled.

## 0.2.0 (unpublished)
- Fixed: a failing change query is a store error, so a push no longer reports a failing store as reached. Not compiled.
- Fixed: two processes on one run-start breaker file can no longer both admit past the burst or hourly limit; the admit takes an inter-process file lock. Not compiled.
- Fixed: the MCP shim exits nonzero when its stdio server fails, instead of 0. Not compiled.
- Fixed: a run's scratch folder is kept while the run holds its live mark, even when it stays quiet for an hour. Not compiled.
- Fixed: a superseded executor's heartbeat returns false while the task waits, as its tool events already do. Not compiled.
- Fixed: parked task files refuse a task id that is not a plain name, so none is written outside the store folder. Not compiled.
- Fixed: `resume_context` reports `callsAlreadyMade` as `"unknown"` when a receipt cannot be read or parsed. Not compiled.
- Fixed: a relayed request is refused as expired when the clock reads before 1970. Not compiled.
- Fixed: `Journal::erase` keeps each mandate's spent budget, so an erase does not reset the cap. Not compiled.
- Additive, moved from an app, not compiled: `answer_run::answer_kept`, `answer_once` that keeps the exchange and words `no_provider` with the host's setup text.
- Moved from a host, not compiled: `suite::{check_submit, Submit}`, with `Runs::{check_request, check_act, check_ask, check_engine, check_relay}` (every `Runs` implementer adds them), and `SwitchedWork::{record_wait, record_answered}`.
- Additive, moved from a host, not compiled: `require_on` (the `agent_off` refusal) and `text_result`.
- Additive, moved from a host, not compiled: `SwitchedWork`, the work store behind the host's switch and path.
- Additive, from a host, written, not compiled: `FinishedSinks::keep_answer` (`finished` calls it first for a task that succeeded) and `task_methods` (feature `engine-methods`: `METHODS`, the method names, `MethodHost`, `call`), the task, agent and thread methods as an engine serves them. `call` takes the host's `gate::Gate` and its journal if it has one, and itself refuses a read-only engine and an engine without a journal; which programs may call stays with the door (`access::may_call`).
- Additive: `suite` (`KINDS`, `KindSpec`, `execute`, `Runs`, `finished`, `FinishedSinks`, `resume_agents`, `agent_state`, `RegistryPath`, `ask_over_routes`, the breaker and queue limits), an assistant engine's task kinds, and `OwnerThread::keep_fresh_exchange`. Written, not compiled.
- `Carrier` no longer stops for good on a record sealed under a lost, replaced sync key: it skips it, counts it and never writes over it, and counts each local change to that name it does not send. The names are dropped with the zone that held them. A record under a newer key still ends the round. Written, not compiled.
- `JournalService::resume_answered` hands an answer on again for a task that is `waiting-device` or `cancel-requested`; only `accepted`, `leased`, `running` and `waiting-user` hold it back. Written, not compiled.
- Additive: `Journal::erase`, for the wipe of a revoked computer: every task, record and event of the open journal, and their traces in its files. Only link requests that have not expired keep their row of ids, so none runs twice. Written, not compiled.

- **Behaviour:** when the paired devices cannot be read, `Carrier::round` ends with `SyncError::Persistence` and moves no cursor past what was not carried; before, records were skipped for good. The same holds when the journal's database fails: `JournalRecordStore::put` answers `MeshError::Store` for it, and `Malformed` only for a refused record. Not compiled, not tested.
- **Breaking**, from a host: `KindFacts` has `background_wait_secs` and `FinishedTask` has `journal`. `JournalHost::yields` follows the kind's facts by default. `rightkit-time` is no longer optional. Written, not compiled.
- Additive, from a host: `owner_question` (`OwnerQuestions`: posting a typed question as a task, its result, the answers kept in the thread), `answer_run` (feature `cli-run`: a question answered with every tool off, behind `AnswerHost`), `JournalService::resume_answered` over `ResumeHost`, `KindFacts::{new, settles_when_lost, lost_run_is_clean, yields}`, `RunBreaker::admit_run`, `OwnerThread::{keep_reply, keep_phone_question, keep_exchange, require_not_stopped}`. Written, not compiled.
- Additive, from a host: `ParkedStore::seal_holds`/`resume`, `parked::{Leftovers, answer_wait}`, `check_ask`, `with_routing`, `ask_queue_full`, `relay_body` (`RelayRequest`), `run_relay_task`, `job_error`, and `From<JobError>` and `From<AcceptError>` for `TaskError`. Written, not compiled.
- Additive, from a host: `Journal::emergency_stop` and `AutomationStop::to_json`. Written, not compiled.
- `Journal` is a device-link `RequestJournal` with `link-replay` (written, not compiled).
- **Breaking:** requires `rightkit-device-link-core` 0.2; with `link-replay`, its `ReplayStore` is in the public API. `tool-broker` requires `rightkit-mcp` 0.11.
- Additive, from Prana: `effect_ledger::EffectLedger` over the host's `EffectRules`. Written, not compiled.
- Additive, from Prana: feature `cli-run`, module `agent_cli` (`resolve_claude`, `resolve_codex`, `answer_only_spec`, `codex_no_tools_spec`, `tool_server_spec`, `RunScratch`, `PreparedRun`, `run_once`, `map_cli` over the host's `CliWords`). Module `run_gate` (`RunGate`, `Refusal`, `Watch`, `WaitBounds`) under `tool-broker`; `receipts::append_audit` and `audit_files`; `owner_thread::derived_message_id` and `is_uuid`. Written, not compiled.

- Additive, from Prana: `parked::ParkedStore` (the files a waiting run keeps); feature `tool-broker`, module `broker` (`start`, `BrokerQueue::serve` over a `ToolBridge`, `shim_main`, `kill_marked`); feature `link-replay`, module `replay` (`JournalReplay`, `JournalLink`). Written, not compiled.

- Additive: `claude_cli::strip_disallow_all` and `only_server_tools_args`, `tool_result::split_image` and `cap_text`, `receipts::shows_no_effect` and `finished_calls`. Not compiled here.
- Additive, feature `drive-sync`: `Carrier` and `CarrierReport`, the journal records over a `rightkit_sync::Backend` change feed with persisted cursors. Adds optional dependencies `rightkit-sync` and `rightkit-time`. Not compiled here.
- Additive: `parse_request_params`, `check_request`, `request_result` for the tools-off question task. Not compiled here.
- Additive: `claude_cli::codex_candidates`, where the Codex CLI is usually installed. Not compiled here.
- Additive: `run_relay`, forwarding a verified relay task to its target and following it to the end. Adds `rightkit-wait`. Not compiled here.
- Additive: `WorkStore` (`WorkJournal`, `WaitRecord`), work links and durable waits in one private file, with their decisions. Not compiled here.
- Additive: `RunCtl::tool_event` records one tool call of a run as a `task.tool` event (new entry in `TOPICS`). It moves no status. Not compiled here.
- Additive: a persisted stop of all automation (`Journal::set_automation_stopped`, `automation_stop`, `AutomationStop`). While stopped, lanes other than `General` accept (`automation_stopped`) and claim nothing, across restarts, until resumed. Schema version unchanged.
- Additive: `breaker::RunBreaker`, the circuit breaker over run starts; the state file keeps its `starts` / `tripped` shape.
- Additive: `routes::over_routes`, one request over the primary and fallback model routes.
- Additive: `owner_thread::OwnerThread`, posting, reading and linking the owner's thread, and the paged task list.
- New dependency `rightkit-crypto`; `rightkit-fs` with `fs`.
- Written, not compiled.
- An effect row this build cannot read no longer stops the reconciliation of the other effects when the journal opens. Not compiled.
- A failed reconciliation of a held effect is now logged as a warning with its effect key and error code. Not compiled.
- A tool pick whose request or tool list is too large is refused instead of being recorded. Not compiled.

## 0.1.3

- Prana JRN-2 (additive). Claims (`grant_claim`, confirm by acknowledgements or after a sync round, `permit_effect`), effects written `intended` first and settled by the contract's `Reconciler` (`begin_effect`, `finish_effect`, `hold_lost_effects` on open, `reconcile_effect`, `reconcile_held`), the owner computer and its acknowledged handoff (`effect_owner_elsewhere` for an unattended irreversible effect elsewhere), mandate reservations and tool-pick rows (`JournalHost::tool_choice`, defaulted). New feature `mesh-sync`: `JournalRecordStore` implements `rightkit_mesh::RecordStore` for trusted, non-guest peers over `SYNC_COLLECTIONS`, bodies sealed by a host `RecordSeal`. Schema version unchanged (3). Not compiled here.

## 0.1.2

Written, not compiled, not installed, no journey run. Additive: no existing table, column, function or event changes; a journal at schema 2 gains three tables through one migration (schema 3). Package JRN-1 of the Prana plan, binding delta C01, C14, C15, C23. Depends on `rightkit-agent-task-contract` 0.1.3 (now the minimum).

- Schema 3 (`JOURNAL_SCHEMA_VERSION` 3), migration `journal_v3_records`, with a `down`. Up creates `pulse_records`, `pulse_mandate_reservations` and `pulse_tool_picks` and one metadata key (`record_seq`, made at first write). `rollback_journal(conn, 2)` drops exactly those, offline, and loses their rows; export first. A binary that reads schema 2 refuses a schema 3 journal (`journal_schema_newer`) until it is rolled back.
- Shared records (`pulse_records`): one row per record, `(collection, record_id)`, a version that only rises, a local change number for sync reads, a tombstone flag, the contract record as JSON, and the parent and place it belongs to. Collections: thread, message, task (task links), claim, human-request, approval, mandate, effect, schedule, instruction, device, grant. `put_record`, `get_record`, `tombstone_record` (erases the body; wins over any live version and refuses later writes), `changes_since`, `head_seq`, `apply_remote` (stores only; a tombstone beats a live copy, a higher version beats a lower, equal versions settle by writer id then body so both sides converge; never starts a run).
- Typed calls over it, each inside the caller's transaction: `post_message` (one thread per person, next order number, a retried message id is the same message, the thread advances with it), `link_message_task`, `read_messages`, `begin_task` (task links with origin device and runner, and the first claim, in one unit; a claim on the originating computer must be confirmed on the `Originated` basis), `put_claim` (keyed by occurrence id for schedules and mail so competing claims collide on one record; older generation refused; same generation competes by `Claim::beats`), `confirm_claim`, `set_runner`, `put_effect` (states move only by the contract's table; the key, digest, class and claim generation are fixed), `effects_for_task`, `held_effects`, `check_effect_retry` (`intended` and `uncertain` block a retry).
- Mandate reservation rows, local to the executor computer and never replicated: `reserve_mandate` holds budget atomically with the cap check, refuses any computer but the executor, a second currency and a repeat of an effect key with other terms; `settle_reservation`, `release_reservation`, `mandate_spent`. An effect of unknown outcome keeps its reservation.
- Tool-pick rows, local and never replicated: `record_tool_pick` (request, the closed list of tools offered, the tool used, the outcome of a finished task; one row per task), `tool_picks_unexported`, `mark_tool_picks_exported`.
- Left to the callers (not in this crate's write set or not its logic): wiring `agent_request.rs` and the engine methods to these calls, sealing records at rest with the circle key and the trusted-peer check on reads (the `RecordStore` over this journal), the sync round that confirms a background claim, the provider reconcilers, the export files.

## 0.1.1

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.1.0 (unpublished)

- New crate: Pulse's durable task journal (`engine/src/journal/mod.rs`, `worker.rs`, `schema.rs`, `link_replay.rs`), moved out of Pulse. A `JobStore` at a caller-chosen path with the task rows, the `pulse_task_events` outbox, `pulse_journal_meta` and `pulse_link_requests` (table names unchanged, so an existing journal opens as it is; schema version 2), owner epoch fencing, restart recovery, the cancel and drain rules, the retention sweeps, and the four lane workers (`JournalService`).
- The product is behind `JournalHost`: logging, the event bus, the kind table (`KindFacts`), per-kind submit checks, the lost-run receipt, the per-origin queue limit, the device-bound task hooks and the finished-task hook. The task kinds, their executors and the device-link transport stay in the application.
- Device-link replay uses the crate's own `LinkEntry`, `LinkOutcome`, `LinkRecord` and `LinkSubmit`; the application maps them to its transport's types.
- Written, not compiled.
