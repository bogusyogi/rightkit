# Changelog

## 0.6.9

- Split: the database-free modules moved to `rightkit-job-supervisor` 0.1.0 and are re-exported under the same names and features; no API change for consumers. Not compiled.

## 0.6.8

- Fix (Windows): a waiter in the cross-process line no longer fails with "Access is denied" while the waiter ahead of it deletes its ticket.
- Built on `rightkit-disk-cleanup` 0.3.
- Test: an unrenewed lease stops counting after `TTL` and is pruned after `PRUNE_AFTER`.
- Test: a lease dated in the future, as after a clock set back, does not count as alive.

## 0.6.7
- Additive: `SupervisorConfig::with_lazy_start(bool)` (off by default) boots generation 1 automatically on the first `call` when the supervisor has never been started, keeping idle hosts free of a resident engine process until work arrives.

## 0.6.6
- Additive, moved from an app, not compiled: `worker_cli::{Answer, Shape, answer}`, a `worker request` answer read back.
- Additive, moved from a host, not compiled: `cancel_dry_run`, the answer of a cancel method's dry run.
- Additive, moved from a host, not compiled: `run_cli_framed`, `run_cli` answering one bounded JSON line with the contract's exit-code classes, bounded by a `Framing` value.

## 0.6.5
- Additive, moved from a host, not compiled: feature `inventory`, module `inventory_worker` (the read worker's `status`, `processes` and `scan` operations and their limits).
- Fix: boot-stage notes were sent as lifecycle events, so during a restart a host read the old crash as a failed start, and could then miss a real crash. They are no longer sent; only transitions are. Not compiled.
- Additive, moved from a host: `Dispatcher::with_max_in_flight` (a request past the cap answers a retryable `busy`; `shutdown` and `ping` are never refused) and `Dispatcher::with_init_method` (it succeeds at most once, then `already_initialised`). Both off by default. Written, not compiled.
- Moved from a host, written, not compiled: `worker_cli`, `Fit::halving`, `read_worker::{unsupported, invalid, internal}`.
- Additive, moved from a host: `From<JobError> for ServiceError` (feature `service`). Written, not compiled.
- Fix: a job whose settlement journal file cannot be read is no longer run again; it counts as unsettled until the file reads, is set aside or is gone (`UnsettledRecovery::Rerun` still runs it). Recovery reads the file again; no reopen is needed.
- Fix: a job cancelled around a retryable error ends cancelled, not paused, and the pause error is not written onto it; the write checks the row in its own transaction and the outcome is read after it.
- Fix: `set_ext_later` reports what became of the held extension write it merged into: `Written`, its error when given up, or `Deferred` while still held, even if another flush gives it up right afterwards. A refused held delete of the same job does not count.
- Fix: `job.recover` goes on to the later jobs when one job fails, including while being examined. It replies `{"jobs": [...], "errors": [{"job_id", "error"}]}`: `jobs` holds jobs only; `errors` is new and empty when nothing failed.
- Fix: `job.wait` returns `bad_input` for a negative or huge `wait_timeout_s` instead of panicking.
- Fix: of two concurrent `ack` calls, the first stays in `acked_by`; the second no longer overwrites it.
- Additive, from Prana. Feature `service` also gives `read_worker`: a read-only worker over `rightkit-daemon` that runs one operation at a time in a child killed at its deadline, holds responses under a byte cap, and serves and requests with idle exit (`ReadWorker`, `serve`, `request`, `exec_op`). The app passes its names and operations. The feature now needs `rightkit-child-process`.

- `exit_code_for`: the process exit code for a `JobError`.
- Added: `run_cli_delivered` (exit 3 when the result cannot be written), `read_only_reply` (`--version` and `--help` before a host opens its stores) and `exit_with_error` (the CLI error envelope).

## 0.6.4

- F06 (audit R2 W2-03, bogusyogi/rightkit#2099), `lease`: two clients no longer share a lease. A client name that is not already safe (only ASCII letters, digits, `-`, `_`, at most 64 characters) gets its safe characters followed by `-` and a 16-hex-digit hash of the whole name; before, `a.b` and `ab` both wrote `ab`. Pruning and `any_alive` read only regular files with lease names, so another program's file, a directory or a link in the folder is never deleted or counted. A renew writes a temporary file and renames it over the lease, so a link planted at the lease path is replaced, not written through. Leftover temporary files are pruned after `PRUNE_AFTER`.

## 0.6.3

- `JobError` keeps its optional `details` boxed, so the error stays under clippy's 128-byte `result_large_err` threshold for every crate returning `JobResult` (bogusyogi/rightkit#2055; rightkit-agent-task-journal 0.1.3 failed lint on it). `with_details`, `details` and `to_json` are unchanged.

## 0.6.2

- Released with the `rightkit-fs` 0.5 dependency already on main (the published previous version still required `rightkit-fs` ^0.4, so consumers carried two `rightkit-fs` versions; bogusyogi/pulse#643).

## 0.6.1

- Outbound client frames now retain `Zeroizing` ownership through encoding & writer queues, wiping on write completion, failed enqueue, queue destruction & unwind. Caller timeout can precede release of queued or blocked-write buffers.
- Added the opt-in `input-file` feature for CLI input from a regular UTF-8 file of at most 1 MiB. Expansion keeps text in memory, preserves option values, and refuses conflicting inputs and the stdin sentinel.

## 0.6.0

- Changed: the dispatcher builds its hello, event and response frames through `rightkit_sidecar::wire::Frame` instead of `json!` literals. The bytes on the wire are unchanged.

- Added: feature `serve` (implies `protocol`, no store): `Dispatcher`, `serve`, `serve_report`, `run_cli`, `CommandSet`, `EventEmitter` and the related types are available without the database. `contract` now means `serve` plus `store` and adds only `JobCommands`, `PayloadMapper` and `JOB_METHODS`; every existing `contract` and `service` consumer builds unchanged (the dispatcher code stays in `contract.rs`, the `job.*` commands moved to `job_commands.rs`, same public paths).
- Added: `Dispatcher::with_hello_fields(..)` (extra hello fields such as an engine instance id; `type`, `engine`, `version` and `contract_version` stay the dispatcher's own) and `EventEmitter::emit_for_session(session_id, event)` (event frame with a top-level `session_id`).
- Fixed: `serve` / `serve_report` answer an oversized request under its own request id (read from the frame head) with `frame_too_large`, instead of id 0, so the caller fails at once rather than at its timeout; a rejected malformed or non-UTF-8 line is wiped from the read buffer.
- Added: `SupervisorConfig::with_shutdown_request_timeout(d)` and `EngineClient::shutdown_detailed_with(request_timeout, grace)`: the wait for the engine's reply to the `shutdown` request can be bounded apart from `shutdown_grace`, which still bounds each kill and reap step. A wedged engine then costs `request + grace` rather than `2 * grace`. Default unchanged (the request wait is `shutdown_grace`).
- Fixed: lines on the engine's stdout before hello that are not frames (text, or JSON that is not an object) no longer fail the boot with `engine_protocol`. They are reported to the protocol-error sink (`ignored before hello: ...`) and skipped until `hello_timeout`, as the reader already does after hello. A well-formed frame that is not hello is still `first frame was not hello`.
- Fixed: a spent restart budget on an `OnDemand` engine is no longer terminal. A call that finds the engine down with the budget spent answers a retryable `restart_budget_spent` error and leaves the lifecycle `Down` with no `Terminal::Failed`; the first call after the budget window has moved on starts the engine again. Always-on (`Automatic`) hosts still latch `Terminal::Failed` when the budget is spent.
- Added: `EngineSupervisor::demand_ready()`: register demand for the engine (restarting an `OnDemand` engine that is down), then wait for `Ready`. `wait_ready` is still not demand.

- Breaking for dependents: dependency requirements `rightkit-crash` 0.3 -> 0.4, `rightkit-daemon` 0.5 -> 0.8. 0.5.4 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.6.0 instead of changing 0.5.4 in place (#1572). No source change in this crate since 0.5.4.

## 0.5.4

- Publishes the source changes made since 0.5.3 was published under the same version number (src/lib.rs).

## 0.5.3 (unpublished)

Issues #1010, #1012, #1077, #1078, #1162, #406, #734, #805, #1020, #1072, #1079, #1080, #1103, #1114, #1482. Source only: not compiled or run here; the root integration owns the check batch.

- `Dispatcher::queue_depth()` and `queue_depth_peak()` (#1280): the number of requests being run now and the most that ran at once, lock-free atomics read as numbers. The dispatcher queues nothing of its own, so the depth is the work it holds. Additive.
- `Dispatcher::with_request_dry_run()` (#1010, opt-in): a request whose `params.dry_run` is JSON `true` runs as a dry run, next to the process flag. Applied in `call_conn`, so `serve` and `run_cli` both take it. Off: unchanged.
- `Dispatcher::with_doctor_readiness(ReadinessFn)` (#1012): `run_cli doctor` exits 1 when the predicate says the report is not ready; the report is printed as before. The `ReadinessFn` type is exported.
- `Dispatcher::with_error_redactor(ErrorRedactor)` (#1077): applied to every error `call_conn` returns (window frames and `run_cli`). The `ErrorRedactor` type is exported.
- `run_cli --help` / `-h` / `help` prints a plain-text usage block (engine, version, canonical methods, each method's help line from `with_method_meta`), exit 0; `<method> --help` prints that method's help (#1078).
- Inline activity registry (#1162): `ActivityOptions::counts(done, total, CountUnit)`, `kind`, `cancellable`; `InlineJobGuard::set_counts` and `set_cancellable`; `ActivitySnapshot` gains `counts`, `kind`, `cancellable`. `cancellable` defaults to true and does not gate `cancel()`. New exports `Counts`, `CountUnit`.
- `OneShot` (feature `doctor`, #1020): runs `<engine> <words> [--input <json> | --input - with stdin]` once and returns `RawOutput { code, stdout, stderr }`. A payload over `max_arg_bytes` (default 8 KiB) goes on stdin through a writer thread; without a payload stdin is null; stdout and stderr are drained, each capped (default 64 MiB); the whole call is bounded by `timeout` and the tree is killed on expiry; a timeout, an unfinished pipe, a read error or a truncated stream is an error, never partial output. `run_doctor` is unchanged.
- `EngineSupervisor::call_raw_with(method, params_json, CallOptions)` and `RawParams::serialize(&value, cap) -> Zeroizing<Vec<u8>>` (#1072): a post-boot call whose params are the caller's pre-serialized JSON, never a `serde_json::Value`; the serializer counts first and allocates once, so nothing reallocates an unwiped copy.
- `EngineClient` outbound `Value` frames (#734): the request frame is serialized straight into a buffer allocated at its final size (no intermediate encoder buffer, no clone of `params`), which the writer thread wipes after the write, as the raw path already did. The `details` field of `JobError` and `WireError` already existed (`JobError::with_details`, `dispatch` reads `error.details`).
- `SupervisorConfig::defer_first_start(key)` (#1103): the first spawn waits until `set_snapshot` has registered a snapshot under `key`; `start_background` returns at once, a call answers `not_ready` after `ready_wait`, `shutdown` ends the wait. `start` blocks until ready, so use `start_background` when the snapshot arrives later.
- `ChildSupervisor` / `ChildSupervisorConfig` (#1114): spawn, generation, restart budget, lifecycle events and idempotent bounded `stop` for a resident child that cannot say hello, with a caller-supplied readiness probe (`ChildBoot`, `ChildSession`, `with_on_ready` for the streams); `start`, `start_background`, `restart` (no budget spent), `stop`, `status`, `wait_ready`, `subscribe_lifecycle`.
- `SubmitOptions::job_id` (#1079; on the options, not `NewJob`, because apps build `NewJob` as a full literal): a caller-chosen job id, validated as a plain path component and refused with `job_exists` when taken. `StoreConfig::clock(f)` and `StoreConfig::now()`: one injectable clock behind every timestamp the store writes (job `created_at`/`updated_at`, events, submission and artifact rows, acks, held-settlement projections and journals, the import fallback). `ClockFn` is exported.
- `JobTable::delete(conn, job_id, DeleteMode::AnyStatus | Terminal, Expect)` (#1080): `delete_terminal` for any status, on the caller's connection, same savepoint and `PruneReport`; `delete_terminal` is `delete(.., Terminal, ..)`. `DeleteMode` is exported.
- Owner epochs, `Recovery::Uncertain`, transactional outbox and `take_frame_io` (#406, from the Pulse journal design): `StoreConfig::owner_epochs()` with `JobStore::claim_owner_epoch()` (the claim also raises the attempt generation of every non-terminal job, so an older owner's writes fail `stale_attempt`) and `owner_epoch()`; `StatusModel::with_uncertain()`, the held status `UNCERTAIN` and `Recovery::Uncertain` (a lost runner or a retryable handler error after an attempt began parks the job `uncertain` for `resolve` instead of failing it; `Resubmit` returns it to `Resume`); `StoreConfig::outbox()` with `JobTable::outbox_append` (on the caller's transaction), `outbox_read`, `outbox_pending`, `outbox_advance` (monotonic), `outbox_prune`, `OutboxEntry` and `JobStore` wrappers; `take_frame_io()` (feature `protocol`) moves stdin/stdout into private frame reader and writer and puts `/dev/null`/`NUL` and stderr in their place. All opt-in; tables exist only when enabled.
- #805 needs no change: `JobLocks::with_fifo_scope(FifoScope::CrossProcess)` (0.4.1, `src/lock_queue.rs`) is the keyed cross-process FIFO. #1482: this release builds on `rightkit-daemon` 0.5 (`Cargo.toml`); publication is the remaining step.

## 0.5.2 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.5.1 — unpublished

All additive. A supervisor with no launch frame configured writes and behaves exactly as in 0.5.0.

- Added: `lease` module (no feature): file-based visibility leases (`renew`, `any_alive`, `client_file_name`, `TTL` 10 s, `PRUNE_AFTER` 60 s), moved from Pulse's live-activity lease. A visible client renews `<folder>/<client>`; pollers in other processes read the folder.
- Added: `SupervisorConfig::with_launch_frame(provider)`, where `provider: Fn(generation: u64) -> Result<LaunchFrame, JobError>` is called once per boot generation (a restart calls it again, so each generation gets current settings), before the engine is spawned. The supervisor writes the frame as the engine's first stdin line, on a writer thread, right after the process starts and ahead of any snapshot replay, handshake call or request. The write counts against `hello_timeout`; a child that never reads stdin ends the boot at that bound. Needed by engines that must have their configuration before slow startup work and say hello only afterwards (HeardRight loads its model before hello; HeardRight `docs/plans/2026-10-23-release-switches.md`, items D1/D2).
- Added: `LaunchFrame::new(schema, version, &params)` serialises `{"type":"launch","schema":..,"version":..,"params":..}` into zeroizing bytes without reallocating (no stray copy of the payload), `LaunchFrame::from_json_line` for a pre-serialised line, `MAX_LAUNCH_FRAME_BYTES` (4096, the line without its newline) and `LAUNCH_FRAME_FAILED` (`launch_frame_failed`). The supervisor refuses a frame that is empty, over 4 KiB or contains `\n` / `\r` before it spawns anything.
- Failure: a provider that errors or panics, a refused frame, and a write that fails or times out fail the boot with `launch_frame_failed` through the normal restart budget. The payload, and a provider error's message, are never logged: no error text, exit reason, stderr tail or lifecycle event carries them (the provider error's `code` only).
- Added (feature `protocol`, engine side): `read_launch_frame::<T>(reader, schema, max_version, limit) -> Result<T, LaunchError>` reads exactly one line (at most `limit` bytes) and returns the frame's `params`. `LaunchError` (`#[non_exhaustive]`): `Eof`, `Oversize`, `Io`, `Malformed`, `WrongType`, `WrongSchema`, `VersionTooNew { found, max }`; no variant or message contains frame text.
- Tests: `tests/launch_frame.rs` (frame first on stdin ahead of a snapshot and a handshake call; provider once per generation; provider error, panic, multi-line, oversize and empty frames fail before any spawn and spend restart budget; payload absent from errors, status and lifecycle events; `hello_timeout` bound; no-frame stdin unchanged); `src/supervisor.rs` `launch_frame_tests` (blocked writer, broken pipe, line checks); `src/launch.rs` reader cases. The fixture gains `FX_LAUNCH` and `FX_RECORD_STDIN`.

## 0.5.0 — unpublished staging

- BREAKING: public `rightkit-daemon` types change identity. `DispatcherHandler` implements `rightkit_daemon::Handler` (`src/service.rs:33`, exported at `src/lib.rs:80-81` under feature `service`), and `HostFactory::connect_service` returns `rightkit_daemon::Client` and `rightkit_daemon::ServiceError` (`src/ffi.rs:153-156`, feature `ffi`). The daemon dependency is 0.4.0 (`Cargo.toml:52`); published 0.4.0 pins `rightkit-daemon ^0.3.0`. The 0.4.1 entries below were never published and ship under this number.

## 0.4.1 — 2026-10-20

- Added: `SupervisorConfig::with_handshake` — a per-generation handshake evaluated after snapshot replay and before Ready, sending pre-serialized, zeroized params that the supervisor never retains; Required or BestEffort (BestEffort tolerates only an engine error response; transport failure always fails the boot) (HeardRight #796.1).
- Added: `JobTable::delete_terminal(conn, job_id, Expect)` — deletes a terminal job and its crate-owned side rows (`job_events`, `rk_job_submissions` when `external_id` is declared, the artifact rows, `rk_job_meta`, `rk_job_deleting`; the job row last) in one nested savepoint on the caller's connection, so rolling back the caller's transaction restores them. Only `complete`, `failed` and `cancelled` are terminal: any other status (including a held one, or a retryable status the app named like a failure) is refused with `illegal_transition` and nothing is written. Rows only: no files, pins, cancel tokens or hooks; the returned `PruneReport` lists the removed artifact rows with their paths. `Expect` fence and revision apply (`stale_attempt`, `revision_conflict`).
- Added: typed job queries on a caller connection — `JobTable::query(conn, &JobQuery) -> JobPage` and `JobTable::count(conn, &JobQuery) -> u64`. `JobQuery` (`#[non_exhaustive]` builder) takes `status_in`, `ext_eq` / `ext_null` / `ext_not_null` on declared extension columns, `attempts_below` / `attempts_at_least`, `order(JobOrder)`, `limit` and `after(JobCursor)`. `JobOrder` is `CreatedAsc`, `CreatedDesc` (default), `DueAsc`, and `CoalesceAsc` / `CoalesceDesc { column, fallback }` (`COALESCE(column, fallback)` over a declared nullable column and a same-typed declared NOT NULL column, or `created_at` for a TEXT column). Identifiers are only declared column names, every value is a bound parameter, and filters apply in the `WHERE` clause before the limit. The order is the sort key then `job_id`, so paging with `JobCursor` neither skips nor repeats a row; a cursor carries a fingerprint of the table, filters and order and is refused with `cursor_mismatch` for any other query (`invalid_cursor` when malformed). `limit` is `1..=MAX_QUERY_LIMIT` (10 000, default `DEFAULT_QUERY_LIMIT` 50) and out-of-range is refused, not clamped; `count` ignores limit and cursor and is uncapped.
- Fixed: a `JobCursor` issued for a long TEXT sort key (or a long `job_id`) was refused by its own decoder: the cursor hex-encodes both, so a key past about 2 KiB exceeded the decoder's fixed 4096-byte cap and a page walk failed with `invalid_cursor` at the first long key. Issuance and acceptance now share one domain: the decoder has no fixed length cap and checks only the shape it issues (four fields, a 32-hex-digit fingerprint, hex key and id). Test: `tests/table_query.rs` `page_walk_over_long_text_keys_and_long_job_ids` (written without running Cargo; not yet run).
- Fixed: `serve` / `serve_report` retained one `JoinHandle` per completed long request for the life of a connection. Finished long-request threads are now joined as each frame is admitted (never waiting on a running one), so retained handles are at most the requests still running plus those admitted since the last frame; a resident sidecar with open stdin no longer grows with completed requests. The bounded drain (`with_drain_timeout`) now joins only threads that have finished and detaches the rest instead of joining every handle once the running count reaches 0, so it cannot block past its deadline; `ServeReport::detached` still counts running requests (bogusyogi/rightkit#802).
- Added: activity registry on `InlineCancelRegistry` (also named `ActivityRegistry`), store-free (Ember). `register_with(id, ActivityOptions)` registers an inline request with a `label`, initial `message` and `progress`, and optionally the caller's own `cancel_flag` (`register` is unchanged and still makes a fresh flag). The `InlineJobGuard` gains `set_label`, `set_message`, `set_progress` (clamped to `0.0..=1.0`, NaN clears) and `report(progress, message)`. The registry gains `list()` (an `ActivitySnapshot` per registration in registration order: `id`, `seq`, `label`, `message`, `progress`, `cancelled`, `elapsed`), `get(id)`, `len`, `is_empty`, and `revision()`, a counter that rises on every register, release, cancel and update, so a UI polls it and re-lists only on change. `ActivityOptions` and `ActivitySnapshot` are `#[non_exhaustive]`. A guard now identifies its registration by a unique token rather than its flag, so a stale guard can never release a later registration of the same id, including one that reused the same flag.
- Added: cross-process arrival order for job-lock waiters (GenRight #11). `JobLocks::with_fifo_scope(FifoScope::CrossProcess)` (default `FifoScope::Process`, the old behaviour; `FifoScope` is `#[non_exhaustive]`) makes `acquire` / `acquire_cancellable` serve waiters in arrival order across processes and across separate `JobLocks` values on one directory. Each waiter takes a ticket file (`<dir>/<job id>.queue/<seq>-<pid>.ticket`, locked while the waiter is in line, so a crashed waiter's ticket reads as unlocked and is swept by the next waiter); ticket creation and the dead-ticket sweep run under a short `queue.mutex`; only the head waits on the job lock file, whose exclusion is unchanged. A timed-out, cancelled or killed waiter leaves the line. Every process that waits on a directory must opt in: a `FifoScope::Process` waiter and `try_lock` join no line. `JobLocks::remove` and `sweep` remove an emptied `.queue` directory. `JobLocks::fifo_scope()` reads the scope.
- Added: `EventEmitter` (GenRight #8), from `Dispatcher::event_emitter()`. `emit(event)` sends an unsolicited `{"type":"event","event":..}` frame (no `id`; `EngineClient` delivers it as an unsolicited event) on the connection `serve` / `serve_report` is serving, from any thread, whole-frame under the writer lock and after `hello`. It is refused with `not_serving` when no connection is served (nothing is queued), and with `frame_too_large` / `bad_input` when the frame cannot be written; `is_connected()` reads the binding. Clones share the binding; a later `serve` on the same dispatcher rebinds it.
- Tests: `tests/table_query.rs`, `tests/table_delete.rs` (written without running Cargo; not yet run); `src/contract.rs` `serve_reap_tests` and `tests/m4_contract.rs` serve-drain cases for #802 (written without running Cargo; not yet run); `tests/inline_activity.rs`, `tests/job_lock_fifo.rs` (in-process separate `JobLocks`, cancel/timeout leaving the line, swept dead tickets, and child-process arrival order including a killed head waiter), `tests/event_emitter.rs`, all written without running Cargo and not yet run.

## 0.4.0 (published)

- Job errors carry structured details, and local validation rejects invalid jobs before dispatch.

## 0.3.2 (2026-10-17)

All additive; a store, runner or config that uses none of it behaves as in 0.3.2.

- **Job writes on a caller's connection or transaction (bogusyogi/rightkit#466, #493).** New `JobTable` (also `JobStore::table()`): the job table's operations without the store's mutex or connection. `enqueue`, `transition`, `complete`, `fail`, `set_ext`, `begin_submission`, `accept_submission`, `fail_submission`, `hold_submission`, `resolve`, and the reads `record`, `get`, `find_by_request`, each take a `&rusqlite::Connection` (a `&Transaction` derefs to it), so a job change commits or rolls back together with the app's own rows (quota, rate limit), including rows in an encrypted (SQLCipher) database the app opened. `StoreHook` runs on the caller's connection, so a hook's writes join the same transaction. `JobTable::new(&StoreConfig)` builds one without a store; `JobTable::init_schema(conn)` creates the schema and runs `app_schema`. `JobStore` runs the same code, so the two read and write the same rows. Process state stays with `JobStore` (cancel tokens, coalesced progress, write-behind, delivery pins, prune); `enqueue` on a caller connection refuses `SubmitOptions::prune`.
- **Caller-named job table.** `StoreConfig::jobs_table(name)` (default `jobs`) names the table; an existing table is adopted additively. Index names of the default table are unchanged. `StoreConfig::unique(columns)` (repeatable) declares extra UNIQUE constraints over core or declared extension columns, created as unique indexes at schema init, so they also land on an existing table. Extension columns are declared as before with `StoreConfig::column`.
- **Due-time query.** `StoreConfig::due_column(col)` names a declared TEXT or INTEGER extension column (for example `next_attempt_at`). `JobTable::due(conn, &now, limit)` and `JobStore::due(&now, limit)` list jobs whose column is not NULL and `<= now`, in an unheld non-terminal status, oldest due first, with `now` injected. `JobTable::due_with` limits it to named runnable statuses.
- **Row revision with compare-and-swap.** `StoreConfig::row_revision(col)` adds an `INTEGER NOT NULL DEFAULT 0` column that rises by one on every write the crate makes to the job row. `Expect::new().revision(n)` (with `.fenced(generation)` for the attempt fence) passed to a `JobTable` write refuses it with `JobError::revision_conflict` (code `REVISION_CONFLICT`, `JobError::is_revision_conflict()`) when the row is not at `n`; the `UPDATE` itself also matches the revision it was read at. `JobTable::revision_of(&record)` reads it. The column cannot be written through `Ext` or `Transition`.
- **Cancellable inline requests (bogusyogi/rightkit#483).** Feature-free `InlineCancelRegistry` and `InlineJobGuard`: cancellation by job id for requests that have no persisted row. Clones share registrations; a duplicate active id is rejected with `job_exists`; cancellation is a cooperative `AtomicBool`; `cancel`, `cancel_all`; dropping the guard releases the id, including on unwind.
- **Discovered engine doctor probes (bogusyogi/rightkit#482).** New `doctor` feature (included by `supervisor`; selectable alone for store-free callers, pulling only `rightkit-child-process`): `run_doctor`, `parse_doctor`, `DoctorOptions` and `DoctorProbe`. The engine path must be absolute (PATH is never searched). Runtime, stdout and cleanup are bounded; a non-zero exit is valid when stdout is valid doctor JSON. `DoctorProbe` caches only `capabilities`, keyed by binary identity (canonical path, size, mtime, and on Unix inode and ctime); readiness and errors are never cached, and every `probe` runs doctor live.
- Tests: `tests/job_table.rs` (named table and unique constraint, a rolled-back caller transaction removing the job and an app row, a hook writing in the caller transaction, hold/resolve/complete/fail on a caller connection, due ordering and filters, revision conflict, store and table sharing rows), `tests/inline_cancel.rs`, `tests/doctor_probe.rs` (Unix executables; parser and registry unit tests are platform independent).

## 0.3.2

All additive; a store, runner or config that uses none of it behaves as in 0.3.1 (Orthic-Labs/rightkit#169). Written without running Cargo, CI-only.

- **Lock files no longer outlive the job.** The runner removes `<id>.lock` once the job's terminal state is stored (also for a job found already terminal, and for a held terminal write that lands later). New `JobLocks::remove(job_id)` (deletes a free lock file, never a held one), `JobLocks::sweep(keep)` (removes every unheld `<id>.lock` whose id `keep` rejects, returns the ids) and `Runner::sweep_job_locks()` (keeps the locks of non-terminal jobs, clears the rest) for files left by crashes and by earlier versions. Only call them for finished or gone jobs. A lock file that cannot be removed (Windows, while another process has it open) stays for the sweep.
- **Work-directory claims and cleanup.** `StoreConfig::work_root(root)` (repeatable, absolute) names a directory of per-request work directories, `<root>/<request_id>`. `JobStore::claimed_paths_with` claims them (`ClaimScope::NonTerminal`: non-terminal jobs; `ClaimScope::All`: every job in the store), so `Runner::sweep_unclaimed_with` over the root keeps them; `JobStore::delete` / `delete_with` remove the job's work directory (reported in `DeleteReport::removed`) and treat the root like an artifact root for path checks. A request id that is not a single plain path component gets no directory; `keep_files` and `prune` leave files alone. `StoreConfig::work_roots()` reads them.
- **Store-unavailable admission.** `JobStore::admit(new, ext, opts)` is `submit_with` that, when storage refuses the insert with a `db` or `io` error, holds the job in memory under a job id chosen at once (`Admitted::Held(ProvisionalJob)`) and inserts it under that id when storage recovers. `provisional_jobs()` lists held jobs, `cancel_provisional(id)` withdraws one, a repeated `request_id` of a held job returns it again.
- **Write-behind for non-terminal writes.** `JobStore::set_ext_later(job_id, fence, ext)` (checkpoint in extension columns; a later held write for the job is merged into the earlier one) and `JobStore::delete_later(job_id, opts)` hold a write that storage refuses (`Settlement::Deferred`, `DeleteLater::Deferred`). Held writes are retried in order after the next successful store write and on `JobStore::flush_deferred()` (`DeferredFlush`: applied, admitted ids, dropped with reason, pending); `pending_deferred()` lists them. Bounded by `MAX_DEFERRED_OPS` (256); past it the storage error is returned. They are memory only (no journal, unlike held terminal writes), so a crash loses them; `shutdown_detailed()` flushes them and lists the rest in the new `SettlementShutdown::deferred`, and `is_clean()` is false while any remain.
- **Per-kind recovery class.** `StoreConfig::recovery_for_kind(kind, Recovery)` (and `kind_recovery(kind)`) sets the recovery class for every job of a `NewJob::kind`, so cleanup, uninstall and upgrade kinds are opted out of re-run after a crash (`Recovery::Never`: failed as `interrupted`, never handed to a handler twice) in one place, including jobs submitted through the engine contract, which carries no class. It applies when `SubmitOptions::recovery` is left at `Resume`; an explicit class is kept; a kind not named, and a store that names none, behave as in 0.3.1. Per-job `Recovery::Never` at submit is unchanged. Runtime budget on the Mac and the Dell is not measured here.
- **Warm lane idle-unload (Orthic-Labs/rightkit#337).** New `StagedHandler::warmed(&lane) -> bool` (default `false`), called once on the lane thread right after `new_lane`. When it returns `true` the pool arms the idle timer at once, so a lane warmed at start (model loaded, shared lease taken) that never runs a job still gets `idle` after `PoolConfig::idle_after`, the same as a used lane; it was armed only after a job had computed. A handler that does not override it, and a pool without `idle_after`, behave as before.
- Tests: `tests/lock_cleanup.rs`, `tests/work_root.rs`, `tests/deferred.rs`, `tests/recovery.rs` (per-kind class), `tests/pool.rs` (warmed lane idles with no job, unwarmed unused lane never idles, warmed lane idles again after a job).


## 0.3.1

- Requires `rightkit-crash` 0.3.0 (was 0.2.2), so a fresh resolution no longer reaches a release that names renamed-away crates.
## 0.3.0 (Breaking: `default-features = false` no longer includes the store)

Renamed from rightkit-jobs; 0.2.7 remains published under the old name.

- **Breaking: default features are now empty (`default = []`).** 0.2.x built `store`, `service` and `supervisor` by default. Name what you use: `store` (job store, runner, pool; pulls `rightkit-db`, `rightkit-fs`, `uuid`), `supervisor` (`EngineSupervisor` / `EngineClient`), `contract` (dispatcher; implies `store` and `protocol`), `service` (`DispatcherHandler`; implies `contract`). `rightkit-shell`'s `engine` feature now names `supervisor`. `rightkit-db` is now pulled with `bundled` and `statement-cache` named here, because that crate's default is empty too.

(Unpublished; entries below were previously listed under Unreleased. Pulse Swift facade and M3/M4 items were written without running Cargo, CI-only.)

- **Reaper-thread spawn failure is `Unconfirmed`, not reaped.** When the reaper thread cannot be spawned, the exit record now stays `reaped: false` and the token stays held (it was recorded as reaped). Not testable without forcing thread-spawn failure; reviewed by reading.
- **Reaper wait errors are `Unconfirmed`, not reaped.** When the reaper thread's wait itself fails, the exit record stays `reaped: false` and the live token stays held (it keeps counting against `with_max_unreaped_children`); it was recorded as reaped.
- `with_max_unreaped_children` docs now say what the code does: a boot is refused only when MORE than `n` are unconfirmed (`n` itself is allowed). Tests pin both sides of the boundary.
- **ffi:** `rkp_host_start` reserves its host slot under the same lock as the `MAX_HOSTS` check (concurrent starts can no longer overshoot). The connection cap returns the new `RKP_TOO_MANY_CONNECTIONS` (12) instead of `RKP_TOO_MANY_HOSTS`; the Swift facade surfaces unknown codes as `PulseError.native(code:message:)`, so it needs no change. `out_host`, `out_conn` and out buffers are zeroed on entry. Documented: event callbacks must not block; the deadline cannot preempt a running callback.
- **Handshake replay is bounded** to `MAX_REPLAY_PASSES` (8) passes; a snapshot that keeps changing during boot now fails the boot with `handshake_failed` instead of replaying forever.

Rust side of the locked "LEGION CHOSEN Pulse Swift facade" design. Off by default; no default changes. Not linked into Swift or adopted by Pulse.

- **`ffi` feature (`rightkit_jobs::ffi`).** `extern "C"` entry points matching `PulseNativeABI` (`rkp_versions`, `rkp_register_snapshot`, `rkp_host_start` / `_snapshot` / `_call` / `_lifecycle` / `_shutdown`, `rkp_service_connect` / `_call`, `rkp_release_host` / `_connection`, `rkp_buf_free`). Opaque never-reused `u64` handles, Rust-owned buffers, one monotonic deadline per call (`timeout_ms` fixed at entry), borrowed event bytes with callback quiescence at return, `Resume` (keep the engine when only the wait times out) / `Never` (timeout kills as wedged). The embedding library installs a `HostFactory` (engine command, snapshot method, service connect); none of that is in the ABI.
- **Generation fencing.** A registered snapshot older than the current one is refused; a host started under an older generation reports `recovering` and refuses calls (`RKP_STALE_GENERATION`) once a newer one is registered.
- **Bounded reaping.** A shutdown past its budget reports `Unconfirmed` with the unreaped count; the host stays counted and a reaper retries a fixed number of times. At most `MAX_HOSTS` live plus unconfirmed hosts: starting another is refused (`RKP_TOO_MANY_HOSTS`).
- Tests: `tests/ffi.rs` (requires `ffi`) and `ffi::tests`. The service mutex-wait deadline fix is in `rightkit-daemon` (see its changelog); `rkp_service_call` uses `Client::call_events_until`.


- Additive: `ExitObserver` callback and `SupervisorConfig::with_exit_observer`; `EngineSupervisor` reports abnormal engine exits (not shutdown) with the restart decision and count. Off-by-default `crash` feature adds `CrashExitObserver`, forwarding to `rightkit_crash::record_helper_exit`.

### M3/M4 owner gaps, additive; written without running Cargo, CI-only

Locked M3/M4 design (READINESS "LEGION CHOSEN M3/M4 DESIGN"), implemented one design point at a time. All additions are opt-in; no default changes.

- **Restart policy (M3).** The supervisor reports each generation that reaches `Ready` to `RestartTracker::ready`, so `rightkit-process`'s new `RestartPolicy::with_consecutive_failures(cap, cooldown)` and `with_reset_budget_on_ready()` take effect: a replacement that fails before ready counts toward the cap, a ready generation resets it. Policies built without those calls behave as before. Tests: `tests/m3_supervision.rs` (cap ends a never-ready run before the rolling budget; a crash after ready does not count).
- **Contract readiness and snapshots (M3).** `SupervisorConfig::require_current_contract_version()` (shorthand for `require_contract_version(CONTRACT_VERSION)`) and `with_mandatory_contract_check()`: with the latter `start`/`start_background` refuse to boot, spawning nothing, unless a version was configured (`contract_check_required`, not retryable). Snapshots now carry a revision: a `set_snapshot` that arrives while a generation is replaying (after the replay list was copied) is replayed to that generation before it reports `Ready`; the final check and the switch to `Ready` happen under one lock. Before, that generation booted on the superseded value and only a later restart saw the update. Tests: `tests/m3_supervision.rs` (update during a slow replay reaches the engine; no-update replay is one call per snapshot; the gate refuses without a version, passes with the current one, and a wrong-version engine is still refused). Fixture gains `slow_set:<ms>`, `env` and `slow_progress`.
- **Child environment (M3).** `SupervisorConfig::require_scrubbed_env()`: a spawn closure whose command did not clear the inherited environment (`OwnedCommand::env_allowlist` / `env_allowlist_with_defaults`) fails the boot with `env_not_scrubbed`, terminal, nothing spawned. Off by default; the default still inherits. Tests: `tests/m3_supervision.rs` (engine sees only the allowlist plus explicit variables; unscrubbed command refused; inherited without the requirement).
- **Deadlines (M3).** The default is unchanged: one absolute deadline per call. New opt-in `EngineSupervisor::call_with_progress_deadline` / `EngineClient::call_progress_frames` take a `ProgressDeadline { idle, max_total }`: the call times out after `idle` without an event tagged with *its own* request id (unsolicited events and other requests' events never count), and `max_total`, when set, still caps it. Replaces ScrapeRight's app-side inactivity reset for calls that report their own progress. Tests: `tests/m3_supervision.rs` (own progress extends it; the same call misses an absolute deadline; silence and `max_total` time out; unrelated chatter does not extend it). Fixture gains `chatter`.
- **Write ACK, response timeout, bounded stop and reap (M3; two design points, one change).**
  - A request write that does not complete within the call's deadline kills the engine that is not reading, as before, but the kill is now bounded (`EngineClient::set_kill_bound`, default 2 s; the supervisor uses `shutdown_grace`) instead of a blocking `terminate_tree`, and the call fails with the new code `DELIVERY_UNKNOWN` (`delivery_unknown`, not retryable) instead of `timeout`: the engine may have received none, part or all of the request. `keep_alive_on_timeout` still applies only after the write succeeded (a response timeout stays `timeout`, retryable, engine kept). The lifecycle records the exit as `rpc_timeout_kill`. This changes the code of a stalled-write failure from `timeout` to `delivery_unknown`; a caller that matched `timeout` for that case must also match the new code.
  - A killed child the OS has not reported gone within its bound is no longer recorded or reported as reaped. It moves to a reaper thread owned by the client, `ChildExit::reaped` stays false and `ShutdownReport` says `Unconfirmed` until the reaper has waited it; the supervisor's unreaped count and the live-token release follow the real wait. (Before, `retire` recorded `reaped: true` after a bounded wait that had timed out, and the stalled-write path never released its token.) Pulse's leak-then-poison pattern is not needed: the child is retained and counted, never leaked.
  - `SupervisorConfig::with_max_unreaped_children(n)` (default 4): a boot is refused (`unreaped_children`, spends restart budget) while more than `n` engine processes are unconfirmed, so a stuck child cannot accumulate replacements.
  - Tests: `tests/m3_supervision.rs` (stalled write is bounded, reports `delivery_unknown`, the engine is replaced and reaped; response timeout after a write keeps the same engine and stays `timeout`; a zero-grace kill ends Killed or Unconfirmed and is reaped later, no zombie), unit tests in `src/supervisor.rs` (cap refuses at more than `n`, allows `n`). Fixture gains `deaf`. The OS-never-reports-gone case cannot be produced from a test; the cap is tested at the counter.
- **Framing and event correlation (M4).** New `MAX_FRAME_LIMIT` (256 MiB) and `finite_frame_limit`. `SupervisorConfig::with_frame_limit`, `Dispatcher::with_frame_limit` and the client connect now bound the limit to it, so `usize::MAX` ("no limit", as CutRight passed) gives the ceiling instead of an unbounded allocation driven by the peer; `SupervisorConfig::effective_frame_limit()` and `Dispatcher::frame_limit()` read the value in force. The 16 MiB default and any limit under the ceiling are unchanged. Behaviour change: a limit above 256 MiB is now 256 MiB. Event correlation (events carry the request id and reach only that call's callback) was already the rule; it is now covered by a test. Tests: `tests/m3_supervision.rs`, `tests/m4_contract.rs`.
- **Disconnect cancellation (M4).** `Dispatcher::with_drain_timeout(d)` bounds how long `serve` waits for long requests after EOF or `shutdown`: the connection-closed and shutdown hooks still run first, then `serve` waits at most `d` and returns, leaving running requests detached (not stopped: cancellation stays cooperative). New `serve_report` returns `ServeReport { detached }`; `serve` is unchanged and, without a drain timeout, still joins every request thread however long they take. Durable jobs are not affected by a disconnect unless the request set `cancel_on_disconnect`. Tests: `tests/m4_contract.rs` (default still waits; a bounded drain returns while the request runs and the hook fired; requests that finish in time are not detached).
- **CLI and commands: one command table (M4).** `Dispatcher::with_alias(alias, method)` serves an alias of a method on window frames and the CLI alike (the handler receives the canonical name; an alias keeps its target's long-request and `shutdown` behaviour; it never shadows a served name or built-in, `methods()` does not list it, and an alias to an unserved method is `unknown_method` / CLI exit 2). `Dispatcher::with_method_meta(method, json)` attaches app-owned metadata, served in the built-in `doctor` payload as `method_meta` (only when set) and read with `method_meta()`. CodeRight's registry aliases and Ember's command metadata map here; CodeRight's per-command context and the method names and handlers stay app-owned. Tests: `tests/m4_contract.rs`.
- **Interrupted work (M3): no change.** `Recovery::Resume | Never` is already chosen per job at submit and stored (`NewJob::recovery`, `JobStore::recovery`); `tests/recovery.rs` covers it. PostRight's domain delivery/retry state stays in its own dispatch.

### a paused job stays paused; an unlistable journal fails the open

Two fixes from a consumer's independent read of the runner and the journal (ScrapeRight, 2026-10-12). Nothing here was compiled or run locally; verification is the CI run.

- **A retryable handler error keeps the job paused when its bookkeeping write is refused.** The runner recorded the error text (and, for a host hand-off, refunded the attempt) with `?`, so a storage error on that write (disk full, database locked) replaced `RunOutcome::Paused` with an `Err`, and a caller treated a resumable job as a hard failure. A storage error on the refund, on the diagnostic write or on the read-back is now tolerated and the run returns `Paused` with the job as it was read at the start; any other error (a lost fence) still ends the run.
- **A settlement journal that exists and cannot be listed fails `JobStore::open`.** `replay_journal` returned silently when the directory could not be read and skipped entries whose listing failed, so after a crash a job with a durable Done or Cancelled in the journal was not held and recovery could run it again. Only a missing directory means "no journal" now; any other listing error is returned (code `io`) and the store does not open. This is a behaviour change: an application that ignored an unreadable `<db>.settlements` directory now gets an error at open.

### settle-later: an owner settle cannot lose to a concurrent flush or runner

Fix, found by ScrapeRight's review of `store/settle.rs` at snapshot c9f222a1. Nothing here was compiled or run locally; verification is the CI run. No signature or field changed.

- **Owner settle against a flush.** A flush copied a held write, released the pending lock, committed the copy and removed the entry by job id. An owner settle that replaced the held outcome in between was told `Deferred`, the flush then stored the replaced outcome and removed the owner's entry and its journal file. An owner settle now holds the flush lock from before it looks at the held write until it has committed or is held (released before any sink runs), so the two never interleave: the flush either sees the owner's outcome, or has finished and the owner is told the row is already terminal (`illegal_transition`, or idempotent for the same status). Test: `tests/settle_flush_order.rs`.
- **Owner settle against the runner.** `upsert_entry` released the pending lock between finding no held write and inserting, so a runner holding its own outcome in the gap won and the owner was still told `Deferred`. Look and insert are now one step under the lock. No deterministic test: the gap cannot be opened from outside the crate.
- **Second pass, from an independent read of the fix above (`docs/audits/2026-10-12-astra-jobs-settle-9177feaa.md`).** The runner's settle takes the flush lock too, from its look at the held writes to its commit or hold: without it an owner whose write storage refused could hold its outcome in that window, and the runner's commit, then the flush after it, dropped the owner's accepted outcome. `discard_unclaimed_settlement` runs under the flush lock, so a flush cannot commit an entry after it was discarded, and a discard cannot remove the journal file of an owner settle held meanwhile. Lock order is flush, pending, connection, everywhere.
- Known and not fixed here (ledger 207): two stores or two processes replaying one journal directory are not coordinated; a failed journal rewrite followed by a failed removal of the old file can replay the replaced outcome after a crash; a runner that adopts a held write and then attaches its event can attach it to an owner's replacement; a busy database stalls every settle of that store, because the flush lock is held across the database wait.

### settle-later journal: an unreadable file is not a bad file

Fix. Nothing here was compiled or run locally; verification is the CI run. No signature or field changed.

- Replaying the settle-later journal at open no longer sets a file aside because it could not be read. Before, any read error renamed `<job>.json` to `<job>.json.bad`, which hid a finished job's terminal outcome behind a transient refusal (on Windows, a file another process is replacing can be refused for an instant). Now only a file that was read and fails to parse or validate is renamed. A file that cannot be read stays where it is, is listed by `pending_settlements()` (and `shutdown_detailed().unsettled`, so `is_clean()` is false) with an empty `status` and the read error, and is read again, once and without a sleep, by each explicit `flush_pending_settlements()`; a file that reads then is held and written like any other, and a file that has vanished is forgotten. A file that has vanished between the listing and the read is skipped, as before.
- Limit: until the file reads, the store does not know the outcome, so a runner cannot be told to leave that job alone; `UnsettledRecovery` applies only to entries that were read.
- Test: `tests/settle_unreadable_journal.rs` (a directory at `<job>.json` stands in for a read error that is not `NotFound` on every platform).

### handler-owned outcomes, settle-later, claim scopes, open-failure classification, terminal-only keep_total

Nothing here was compiled or run locally; verification is the CI run. Four additions and one fix, written for an adopter whose handlers settle jobs themselves. Behaviour changes for existing callers are listed first.

**Behaviour changes (read these).**

- **`PrunePolicy::keep_total(n)` now counts and removes terminal rows only.** It keeps the `n` newest terminal rows; active jobs neither count toward `n` nor are removed by it. The 0.2.9 text bounded the whole table (`n` minus the active count), so with 201 active rows and `keep_total(200)` the first completion was pruned the moment it landed. 0.2.9 is not published, and no GenRight, PostRight, CutRight or ScrapeRight call of `keep_total` exists in the checkouts; the bound is now the same as `keep_latest(n)`. `tests/prune.rs` changed with it.
- **A terminal write that fails on storage no longer ends `Runner::run` with `Err`.** With a `db` or `io` error the runner now holds the write (see Settle later) and returns the new `RunOutcome::Unsettled(job)`; the job's lock stays held instead of being released. `Runner::with_settle_later(false)` restores the 0.2.9 behaviour (the error, the job left `running` and recoverable). Errors that are not storage errors (a hook refusal, `stale_attempt`, `illegal_transition`) are returned as before.
- **New public enum variants.** `RunOutcome::Unsettled(Job)` and `Staged::Handled(HandlerOutcome)`. An exhaustive `match` on either needs a new arm; the compiler says so. No GenRight, PostRight or CutRight source matches on either.
- **`JobError` gains a private field** (`open_failure()` reads it). Equality still compares `code`, `message`, `retryable` and `origin` only. Code that built a `JobError` as a struct literal outside the crate must use `JobError::new`, `retryable`, `supervisor` and `with_origin` (the 0.2.8 note already said literals need the new `origin` field). No such literal exists in the four apps.
- **The runner writes its terminal lifecycle event in the same transaction as the terminal state** (`complete`, `failed`, `cancelled` after a failed write, `interrupted`), and `RunOutcome::Finished` carries the row that transaction wrote. Before, the event was a second commit and `Finished` a re-read, so a row removed in between lost both. The event rows, their order and their text are the same.
- **`prune` and `submit` with `SubmitOptions::prune` skip a terminal row whose runner is still announcing it** (between its terminal write and the end of `Runner::run`, including the sink call). The guard lives in the process that runs the job.
- **Opening a store reads `<database file>.settlements/` when it exists.** The directory is created only when a terminal write is held, so a store that never held one is untouched.

**Trial-build fixes (settle-later).**

- **An explicit owner settle replaces a held write.** `JobStore::settle_terminal` / `settle_terminal_fenced` and `JobControl::settle` used to leave the first held transition standing (merging only the claim and sink), so a generic `FAILED` the runner had journalled beat a later, more specific `Cancelled` with extension values. Now, while the row is non-terminal, the explicit settle replaces the held write, extension values and fence included, rewrites the journal file (removing it if the rewrite fails), keeps the claim and sink, and swaps a carried lifecycle event for one for the new status (`settled by owner`). It is tried at once and the stale held write is dropped when storage accepts it. The runner's own write still never replaces a held one. Once the terminal row is stored, a settle to a different status now fails with `illegal_transition` (before: silently `Written(None)`), and the same status stays idempotent.
- **A replay inside a run returns the restored row.** New `RunOutcome::Restored(JobRecord)`: when `Runner::run` finds a held write from the journal and it lands (or the row is already terminal) it returns the stored record with its extension values instead of `Finished(Job)`. This is a new enum variant (exhaustive matches need an arm); `RunOutcome::job()` and `to_value()` cover it.
- Tests: `tests/settle_owner.rs`.

**Handler-owned outcomes.**

- New `HandlerOutcome` (`#[non_exhaustive]`): `Done(Value)`, `Settled`, `Pending(String)`. New provided `JobHandler::run_outcome(&self, &Job, &Arc<JobControl>) -> JobResult<HandlerOutcome>`; its default is `run_shared` with `Ok(v)` read as `Done(v)`, so a handler that implements only `run` behaves as before. `Runner` calls `run_outcome`.
- `Settled`: the handler already wrote the terminal state. The runner writes nothing (no `COMPLETE`, no `FAILED`), verifies the row is terminal, releases the lock and emits the usual terminal lifecycle event with the message `settled by handler`. A row that is not terminal is a handler bug: the job is failed with the new typed error `handler_unsettled` (`HANDLER_UNSETTLED`); a row in a held status counts as `Pending`.
- `Pending(reason)`: the runner writes nothing, releases the lock, emits `paused` with `pending: <reason>` and returns `RunOutcome::Paused`. A `Recovery::Never` job that is not held cannot be `Pending` (recovery would fail it as `interrupted`): it is failed with `handler_unsettled`.
- `Staged::Handled(HandlerOutcome)` from `StagedHandler::prepare`, and provided `StagedHandler::compute_outcome` (default: `compute` read as `Done`); the pool adapter implements `run_outcome`, and its `run_shared` refuses a non-`Done` outcome with `pool_misuse`.
- The `hold_submission` / `resolve` API already expressed "pending" for a held job and is reused; `Pending` adds the case of a job that is not held.

**Settle later.**

- A terminal write refused with a `db` or `io` error is kept in memory with the job's lock held, retried when the store next completes a write and on `JobStore::flush_pending_settlements() -> FlushReport { settled, dropped, pending }` (also `Runner`), with no timer and no sleep. A flush stops at the first storage error. The retry writes the state and the lifecycle event in one transaction and delivers the event to the runner's sink once.
- Bounded: `MAX_PENDING_SETTLEMENTS` (64) entries and `MAX_PENDING_SETTLEMENT_BYTES` (4 MiB); past either, the error is returned. Opportunistic retries run immediately for an entry's first three tries and at most once a second after that; an explicit flush always tries.
- Handlers: `JobControl::settle(&Transition) -> JobResult<Settlement>` and `JobStore::settle_terminal` / `settle_terminal_fenced` write a terminal transition and return `Settlement::{Written, Deferred}`. After `Deferred` the handler returns `HandlerOutcome::Settled`; the runner takes over the claim and returns `Unsettled`.
- Restart: each held write is journaled, one file per job, in `<database file>.settlements/` with `rightkit_fs::atomic_write_with` (temp, `fsync`, rename, owner-only). `JobStore::open*` reads the journal and writes the recorded transitions, so a finished job is settled instead of run again. A still-refused entry stays pending and unclaimed; `Runner::with_unsettled_recovery`: `UnsettledRecovery::Settle` (default: recovery skips the job, `run` returns `Unsettled`) or `Rerun` (discard it and recover the job as unfinished).
- Shutdown: `JobStore::shutdown_detailed()`, `Runner::shutdown_detailed()` and `StagedPool::shutdown_detailed()` flush once and return `SettlementShutdown { settled, dropped, unsettled: Vec<UnsettledJob> }` ("finished, unsettled", with `durable`). `StagedPool::shutdown` and drop flush once too. `JobStore::pending_settlements()` lists the held writes at any time.
- Limit: if the journal cannot be written either, the entry is memory-only (`durable == false`) and a crash loses it; the next open sees an unfinished job.

**Claim scopes.** New `ClaimScope::{All, NonTerminal}` (`NonTerminal` is the default), `JobStore::claimed_paths_with(scope)` and `Runner::sweep_unclaimed_with(root, scope)`. `claimed_paths()` and `sweep_unclaimed(root)` are `NonTerminal` and unchanged. `All` adds the artifact paths of every job row still in the store, and `<scratch_root>/<job_id>` of each row when a scratch root is configured.

**Typed open failures.** New `JobError::open_failure() -> Option<OpenFailure>` with `OpenFailure::{Corrupt, Unreadable(UnreadableCause), StorageUnavailable(StorageProblem), Other}` (`#[non_exhaustive]`), derived from the `DbError` or SQLite error behind the `JobError`. `code` is unchanged. `Unreadable` holds only `PermissionDenied` or `IoReadFailure`; every storage cause is `StorageUnavailable`.

**Tests.** `tests/handler_outcome.rs` (no second write: row, event log and hook count; a typed handler bug for `Settled` on a non-terminal row; `Pending` plain, held and `Never`; the pool), `tests/settle_later.rs` (injected failing terminal write held, retried by flush and by the next write, bounded, claim held, shutdown report, restart applies the journal, parked and `Rerun` recovery, handler-deferred write, non-storage errors not held, opt-out), `tests/terminal_announce.rs` (201 active rows with `keep_total(200)`: one terminal event, row readable from the sink; a prune from inside the sink skips the row being announced), `tests/claim_scope.rs`, `tests/open_failure.rs`; unit tests for the classification in `src/error.rs`; `tests/prune.rs` updated for the terminal-only bound.

### keyset paging, atomic terminal import, rightkit-db re-exports

Additive. Nothing here was compiled or run locally; verification is the CI run. No existing signature, field, wire frame or `JOB_METHODS` entry changed; `ListFilter` gained no field (apps build it as a full literal).

- **Keyset paging.** New `JobStore::list_page(&ListFilter, Option<&Cursor>) -> ListPage { records, next: Option<Cursor> }`. A page ends with the key of its last row (`created_at`, `rowid`: the order `list` has always had, both written once at insert), and the next page is every row strictly below it: `WHERE (created_at, rowid) < (?, ?)`, no `OFFSET`, so a page costs the same at any depth and `list_records`'s 1,000-row cap no longer bounds a walk. The cursor is a position, not a row: it survives deletion of the row it was cut from, and under concurrent writes a row that exists for the whole walk and does not change is returned exactly once, a row inserted, changed or deleted meanwhile at most once. `Cursor` is an opaque string (`as_str`, `Display`, `Cursor::parse`, `FromStr`, serde as a plain string) bound to the filter and sort it was issued for: a malformed one fails with `invalid_cursor` (`INVALID_CURSOR`), one from a different `status`/`request_id` filter or sort with `cursor_mismatch` (`CURSOR_MISMATCH`). `limit` may change between pages. `list_records` and `list` are `list_page(f, None)` and return what they always did; `truncated` is `next.is_some()`. The listing has one sort order, newest first; the cursor carries a sort tag so a future order is refused rather than misread. Known limit: `rowid` is the tie-breaker (the table has a text primary key), and `VACUUM` may renumber such rowids; nothing in this crate vacuums.
- **Schema: two additive indexes, created at open.** `CREATE INDEX IF NOT EXISTS rk_jobs_created ON jobs(created_at)` and `rk_jobs_status_created ON jobs(status, created_at)` in the same `IF NOT EXISTS` batch as `jobs_status` (the crate has no schema-version number; `user_version` is the app's). Before this the listing query was a full scan plus a temporary sort for every call, because `(?1 IS NULL OR request_id=?1)` cannot use an index; the query now names only the filters that are set and SQLite seeks on `request_id`, on `status` plus the order, or on the order alone. A first open on a large existing table pays one index build per index. Older versions ignore the indexes. `Adoption::added_columns` is unchanged (indexes are not columns).
- **Atomic terminal import.** `JobStore::import_terminal(&ImportRecord) -> JobRecord`, `import_terminal_with(&ImportRecord, &ImportOptions) -> Imported { record, existed }`, `import_terminal_batch(&[ImportRecord], &ImportOptions) -> Vec<Imported>` (at most `MAX_IMPORT_BATCH` = 1000 records). One transaction inserts the job row directly in `complete`, `failed` or `cancelled` with its error, result, timestamps, payload, extension values and artifact rows; a non-terminal status is refused (`bad_input`) and so is every invalid field (an id that is not a single file-name-safe token, a timestamp not in `YYYY-MM-DDTHH:MM:SSZ`, a `failed` job without an error, a `complete` job with one, unknown, mistyped or missing required extension columns, a repeated or foreign artifact). An existing id, or a request id already in the table, fails with `job_exists` (`JOB_EXISTS`) and writes nothing. `ImportOptions::new().idempotent()` treats an identical stored record (every field the record states, including the extension columns it names, its artifacts and its timestamps when given) as success with `existed: true`, so an interrupted import can be run again; a different one is still `job_exists`, naming the first field that differs. A batch validates every record first and then commits all or none; its errors name the record by position and id. The job is never queued (there is no queue in the store; `non_terminal_ids` and the runner's recovery do not list it), no event is written (no `started`), the attempt generation is 0, and `StoreHook::on_create`, `on_attempt` and `on_transition` are not called. New provided `StoreHook::on_import(conn, &JobRecord)` runs in the same transaction (an error rolls back the whole import or batch). `ImportRecord` is `#[non_exhaustive]` with constructors `complete`, `failed`, `cancelled`, `new` and chained setters.
- **`rightkit_jobs::db`.** Re-exports, as the same types, the `rightkit-db` types in this crate's public API so a consumer needs no `rightkit-db` dependency: `DbOptions` and the types its fields are built from (`CacheProfile`, `DurabilityProfile`, `IntegrityCheck`, `JournalSelect`, `ConnInit`), `RecoveryPolicy` (still also at the root), `QuarantineStamp`, `SidecarPolicy`, `UnreadablePolicy`, `UnreadableCause`, `StorageProblem`, `RecoveryAction`, and `DbError`. `rightkit_jobs::rusqlite` was already re-exported.
- **`JobStore::open_recovering_unreadable(&DbOptions, StoreConfig, RecoveryPolicy, UnreadablePolicy) -> (JobStore, OpenRecovery { quarantined, action })`.** `open_recovering` plus the opt-in policy for a database that cannot be read (permission denied, I/O read failure). The default `UnreadablePolicy::Fail` fails with the new `db_unreadable` code (`DB_UNREADABLE`) and never touches the file; `QuarantineAfter { attempts }` moves it aside only after that many consecutive failed opens. A busy database is retried for up to 30 seconds, as in every open. `From<DbError> for JobError` maps `DbError::Unreadable` to `db_unreadable`; no existing open can produce that variant, so every existing error keeps its `db` code. **Needs the `rightkit-db` that ships `UnreadablePolicy`** (unreleased in the tree when written; this crate's `rightkit-db` requirement still reads `0.4.0`).
- **Tests:** `tests/paging.rs` (2,500 rows with inserts, deletes and status changes between pages; ties; filters; cursor errors), `tests/import_terminal.rs` (atomicity, idempotence, validation, batch bound, hook), `tests/reexport.rs` (names only `rightkit_jobs` paths); unit tests for the cursor codec, the query plan (no sort, an `rk_jobs_` index) and the error mapping.

### owned delete cleanup

Additive. Nothing here was compiled or run locally; verification is the CI run. A store with no roots configured behaves exactly as 0.2.9.

- **`delete` owns file cleanup.** New `StoreConfig::artifact_root(path)` (repeatable) and `StoreConfig::scratch_root(path)` (the `<root>/<job_id>` layout `Runner::sweep_orphan_scratch` uses); both must be absolute. When either is set, `JobStore::delete` also removes the job's artifact files and its scratch directory. Only paths strictly inside a configured root are touched, with symlinks in the parent path resolved first; a recorded path outside every root (or with `..`, or relative) fails the delete with `path_outside_root` and deletes nothing. A symlink artifact or scratch directory is unlinked, never followed. A file also recorded by another job is left for it (`DeleteReport::shared`). `<artifact_root>/<job_id>` is removed when empty.
- **New `JobStore::delete_with(job_id, &DeleteOptions { keep_files })` -> `DeleteReport`** (`prune`, `removed`, `already_gone`, `kept`, `shared`, `scratch_removed`). `keep_files: true` removes rows only. `delete` is `delete_with(default)` and still returns `PruneReport`.
- **Crash-safe order.** `begin_delete` (validate, cancel a live job, write the mark in new crate-owned table `rk_job_deleting`), files removed, `complete_delete` (rows and mark removed in one transaction). New `JobStore::pending_deletions()` and `JobStore::finish_deletions()`: the recovery pass; call it at startup. The job row stays visible until the last step. `prune` still never deletes files.
- **Schema:** `CREATE TABLE IF NOT EXISTS rk_job_deleting` at open (reserved name, `DELETING_TABLE`). No existing column changed.
- **Tests:** `tests/delete_files.rs`.

Version bump for the feature split (7775d90f), which changed what `default-features = false` selects without a version change. Nothing here was compiled or run locally; verification is the CI run.

- **Breaking.** Before the split, a dependent that wrote `rightkit-jobs = { version = "0.2", default-features = false }` still got the persistent job layer (`JobStore`, `Runner`, `StagedPool`, `StoreConfig`, the `rusqlite`/`db` re-exports). The layer now sits behind the `store` feature, so that dependency loses those items and fails to compile. Migration: add `features = ["store"]` (`rightkit-jobs = { version = "0.3.0", default-features = false, features = ["store"] }`), or drop `default-features = false` to keep the default set (`store`, `service`, `supervisor`).
- Dependents that use the default features are unaffected.

## 0.2.9 (staged pool, delete and rejection, held jobs, per-job resume and sweep)

Additive only. No existing signature, wire frame, `JOB_METHODS` entry or schema column changed;
the new state uses the existing `jobs`, `rk_job_submissions` and events tables (UPDATE and INSERT
only, no `ALTER` or `CREATE`). A 0.2.8 database opens unchanged.

- **Staged pool (`pool` module).** `pool::StagedPool`, `pool::PoolConfig` (`new(limit)`,
  `handoff(n)`, `idle_after(d)`, `on_outcome(f)`), `pool::StagedHandler` (`new_lane`, `prepare`,
  `compute`, `idle`) and `pool::Staged` (`Done(Value)` or `Compute(P)`). Admission is FIFO and
  bounded by a limit closure read on every admission. Prepare runs on parallel threads; compute
  runs on one thread-affine lane through a bounded hand-off. Each job still runs through
  `Runner::run`, so locks, fencing and lifecycle are unchanged. Shutdown withdraws buffered work,
  which stays recoverable. Also exported at the root as `OutcomeFn`, `PoolConfig`, `Staged`,
  `StagedHandler`, `StagedPool`.
- **`JobHandler::run_shared(&self, job, ctl: &Arc<JobControl>)`** (provided method). `Runner`
  calls it; the default calls `run`, so existing handlers are unchanged. A handler that hands the
  control to another thread overrides it.
- **Delete and rejection.** `JobStore::delete(job_id) -> JobResult<PruneReport>`: a non-terminal
  job is cancelled first (hook sees `cancelled`), then its rows are removed in one transaction and
  its cancel token is set. Artifact files are not deleted. `JobStore::submit_rejected(&NewJob,
  &Ext, &JobError) -> JobResult<JobRecord>`: insert, `on_create`, move to `failed` with the error
  and a `rejected` event, in one transaction, so the job never runs.
- **Bounded total.** `PrunePolicy::keep_total(n)`: bounds the whole table to `n` rows, keeping
  active jobs; inside `SubmitOptions::prune` the incoming row counts.
- **Recovering open.** `JobStore::open_recovering(&DbOptions, StoreConfig, RecoveryPolicy) ->
  JobResult<(JobStore, Option<PathBuf>)>`: an unreadable database is moved aside and a fresh store
  is created; the second value is where the old file went. `RecoveryPolicy` is re-exported from
  `rightkit-db` at the root.
- **Per-job resume and sweep.** `Runner::resume_recoverable_each() -> JobResult<Vec<(String,
  JobResult<RunOutcome>)>>`: every recoverable job is attempted, oldest first, and each keeps its
  own result, so one failure does not stop the rest. `Runner::sweep_unclaimed(root) ->
  JobResult<Vec<PathBuf>>` removes child directories of `root` that hold no path claimed by a
  non-terminal job; `JobStore::claimed_paths() -> JobResult<Vec<PathBuf>>` lists those paths.
  `resume_recoverable` and `sweep_orphan_scratch` are unchanged.
- **Held state.** `StatusModel::hold(status)` and `StatusModel::is_held(&str)`: a held status is
  non-terminal and leaves only through `JobStore::resolve(job_id, &Resolution, to:
  Option<&str>) -> JobResult<JobRecord>`; any other move returns `illegal_transition`. Entered
  with `JobStore::hold_submission(job_id, &JobError, to)` and
  `hold_submission_fenced(job_id, generation, &JobError, to)`. The runner neither lists nor runs
  a held job (`run` returns `RunOutcome::Paused`). `cancel`, `delete` and single-flight supersede
  skip or refuse it. `Resolution` (`#[non_exhaustive]`): `Resubmit`, `Abandon(JobError)`,
  `Adopt(Value)`. `StoreHook::on_resolve` (provided) runs in the same transaction as the move; an
  error rolls the resolution back and the job stays held.

## 0.2.8 (additions for long-running desktop jobs)

- **`EngineSupervisor::shutdown()` never leaves an unreaped engine behind `Down`.** It now
  returns only after every engine process the supervisor spawned has been waited, including one a
  monitor thread was mid-reap on, one being booted, and a second concurrent caller (before, `Down`
  could be reported while the child was still a zombie, so `kill -0 <pid>` still succeeded).
  New, additive: `shutdown_detailed() -> ShutdownReport` (`outcome`: `Exited`, `Killed`,
  `NoEngine`, `AlreadyShuttingDown`, `Unconfirmed`; `pid`, `exit_status`, `reaped`, `unreaped`),
  `unreaped_children()`, and on `EngineClient` `child_exit()`, `exit_status()`, `is_reaped()`,
  `wait_reaped()`. If the stated bound passes with a process still unwaited the outcome is
  `Unconfirmed` and the terminal state is `Failed`, not `Stopped`. `kill -0` is not a liveness
  check for a child of the same process (a zombie answers it); use these.
- **Recovery class.** `JobStore::submit_with(&NewJob, &Ext, &SubmitOptions)` takes
  `Recovery::Resume` (default, unchanged behaviour) or `Recovery::Never`. Once a `Never` job has
  begun an attempt, `Runner::resume_recoverable`, `Runner::recoverable_ids` and `Runner::run`
  fail it (`failed`, error code `INTERRUPTED` = `interrupted`, an `interrupted` event, the store
  hook's `on_transition`) and never hand it to a handler again; a retryable handler error fails
  it the same way instead of pausing. A `Never` job that never began still runs. The class is in
  the new crate-owned table `rk_job_meta`; the app's `jobs` table is not altered, and every row
  written by 0.2.7 reads as `Resume`. Downgrading to 0.2.7 would let it resume such jobs again.
  `recoverable_ids` is no longer purely passive for `Never` jobs.
- **Pruning.** `JobStore::prune(&PrunePolicy)` (`older_than`, `keep_latest`; either limit
  removes a job, a policy with neither is refused) deletes terminal jobs with their events,
  artifact rows, submission rows and metadata in one transaction. Artifact files are never
  deleted; `PruneReport::artifacts` returns the rows and paths. `SubmitOptions::prune` applies
  the same bound inside the submit transaction (`Submitted::pruned`).
- **Progress durability.** `StoreConfig::progress_policy(ProgressPolicy)`: `relaxed_durability`
  (WAL only) and `coalesce(interval)` apply to `JobControl::progress` ticks that carry a fraction.
  Default is unchanged. Transitions, results, runner lifecycle events and `Never` markers stay
  fully durable, and pending ticks are flushed in the commit of the next state change.
  `JobStore::progress_fenced`, `flush_progress`, `progress_stats`.
- **Cancel token.** `JobControl::cancel_token()` / `JobStore::cancel_token(id)`: an atomic flag
  set by `JobStore::cancel` and by a single-flight supersede in the same process.
  `JobControl::is_cancelled` checks it first, then the database (cross-process cancel), which is
  the source of truth.
- **Single-flight.** `SubmitOptions::single_flight(key)`: the new job cancels every non-terminal
  job with the same key (error code `SUPERSEDED`). A running predecessor is cancelled in the
  database at once and signalled; its late result is discarded; nothing waits for it.
- **Features.** New `contract` (gates `rightkit-framed-sidecar`: `Dispatcher`, `serve`,
  `run_cli`, ...) and `supervisor` (gates `rightkit-process`: `EngineSupervisor`,
  `EngineClient`, re-exports; implies `contract`). `service` now implies `contract`. Default is
  `service` + `supervisor`, the same build as before. `default-features = false` is now the
  store and runner only; consumers that serve the contract without defaults add `contract`.

## 0.2.8 (supervisor and contract)

- **Progress events carry the request id.** `EngineClient::call_with_frames` and
  `call_timeout_frames` take an `OnEventFrame` callback that receives an `EventFrame { id, event }`
  for each event, so a host can rebuild the engine's `{id, event}` frame. `CallOptions::on_frame`
  is the supervisor form. The payload-only `on_event` API is unchanged, and one call may set both.
- **Contract version gate.** `ClientOptions::require_contract_version` and
  `SupervisorConfig::require_contract_version` take a `u32` or a `&str`. A hello that does not
  advertise the required version fails the connect with `CONTRACT_VERSION_MISMATCH`
  (`contract_version_mismatch`, not retryable); during a restart it spends restart budget.
  `ClientOptions` is no longer `Copy`, because it can hold the requirement and the sink.
- **Status: restarts and terminal state.** `SupervisorStatus` gains `restarts: u32` (restarts the
  policy scheduled since the supervisor was created, retries of a failed first boot included) and
  `terminal: Option<Terminal>`.
  `Terminal::Failed { reason }` marks a `Down` that will not restart by itself: a failed first
  `start()`, a spent restart budget, a crash with restarts disabled, or a spent on-demand budget.
  `Terminal::Stopped` marks an explicit `shutdown`. `Lifecycle` and `lifecycle()` are unchanged, so
  both terminal states still read as `Down`.
- **Non-blocking start.** `EngineSupervisor::start_background()` moves the supervisor to `Booting`
  and returns a `Readiness` handle at once. `ready()` waits for the outcome, `wait_timeout()` bounds
  the wait, and `try_ready()` polls. `start()` still blocks until `Ready`.
- **First-boot failures retry by default.** A failed first boot (spawn, hello, handshake) spends
  restart budget like a crash. `start()` and `Readiness` resolve once the engine is `Ready` or the
  supervisor is `Down`, and `Down` carries the last boot error. `SupervisorConfig::with_initial_failure(InitialFailure::Terminal)`
  restores the old give-up-at-once behaviour. A contract mismatch is terminal on every boot.
- **Errors say where they arose.** `JobError` gains `origin: ErrorOrigin` (`Engine` for errors the
  engine answered with, `Supervisor` for errors the shell raised: `down`, `not_ready`, `timeout`,
  `engine_exited`, `engine_write`, `io`, `frame_too_large`, `hello_timeout`, `engine_protocol`,
  `contract_version_mismatch`). Set `JobError::supervisor` and `with_origin` to build one. Struct
  literals of `JobError` need the new field.
- **Engine error replies always carry a message.** A reply with no `code` uses the fallback code
  (`engine_error`, or `ClientOptions::with_fallback_error_code` / `SupervisorConfig::with_fallback_error_code`).
  A reply with no usable `message` reads `engine reported failure without detail`.
- **Malformed stdout lines are reported.** `ClientOptions::with_protocol_error_sink` and
  `SupervisorConfig::with_protocol_error_sink` receive a `ProtocolError { line, message }` for each
  line that is not a JSON frame. The reader still drops the line and resynchronises.
- **Re-exports.** `OwnedCommand`, `RestartMode`, `RestartPolicy` and `JobAssignmentMode` from
  `rightkit-process` are re-exported, so a host needs no direct `rightkit-process` pin to build a
  supervisor or set a job-assignment mode (CutRight uses `BestEffort`).

## 0.2.7

- The job lock uses `rightkit_fs::FileLock` (same POSIX record lock on unix, `LockFileEx` on
  Windows, process-wide registry). The crate no longer contains `unsafe` or a direct `libc`
  dependency. No owner side file is written (`rightkit-fs` `json` feature is not used by this
  crate). Behaviour is unchanged.
- New default-on feature `service` gates `DispatcherHandler` and the `rightkit-daemon`
  dependency. Engines that only speak stdio/CLI can build with `default-features = false`.
- `store::now()` formats the UTC timestamp with std; the `time` dependency is gone. Output
  (`YYYY-MM-DDTHH:MM:SSZ`) is unchanged.

## 0.2.6

- **`nix` removed.** The job lock calls `libc::fcntl(F_SETLK)` directly (same POSIX record lock), retrying on `EINTR`. Behaviour is unchanged.

## 0.2.4 — unpublished

- **Job locks no longer look busy after a fork.** `JobLocks::try_lock` used `flock`, which
  belongs to the open file description. A child forked by another thread (for example a
  `rightkit-process` spawn with `pre_exec`) inherits the lock descriptor until it execs, so a
  job whose lock was just released could report `WouldBlock`. That made `recoverable_ids` and
  `resume_recoverable` skip the job, and `run` return `locked_elsewhere`. Locks are now POSIX
  record locks (`fcntl F_SETLK`, through `nix`), which belong to the process and are not
  inherited. A process-wide registry keeps in-process exclusion, and every acquire and release
  runs under it, so one process never holds two descriptors on one lock file. Windows keeps
  `LockFileEx` through `File::try_lock`.
- Adds a `unix` dependency on `nix` (pinned `=0.30.1`, `fs` feature, already in the workspace).

## 0.2.3 — staged, unpublished

- **Attempt fencing.** Every run start advances a durable attempt generation stored on the
  job (`jobs.attempt_gen`, added additively on adoption). Writes made through `JobControl`
  (`transition`, `set_ext`, `progress`, `begin_submission`, `accept_submission`,
  `fail_submission`, `add_artifact`) carry that generation and are rejected with the new
  `stale_attempt` error (`STALE_ATTEMPT`, non-retryable) once a newer attempt owns the job.
- **Watchdog keeps ownership until fenced.** When the stall watchdog abandons an attempt, the
  runner fences it (`JobStore::fence`) before releasing the job lock. The abandoned worker
  thread can keep running, but its late writes no longer reach the job or its event stream.
- **Store API.** New `JobStore::{generation, fence, begin_run_fenced, transition_fenced,
  set_ext_fenced, record_error_fenced, refund_attempt_fenced, fail_fenced, complete_fenced,
  begin_submission_fenced, accept_submission_fenced, fail_submission_fenced, add_event_fenced,
  add_artifact_fenced}`. The unfenced methods are unchanged.
- Known gap: `JobControl::store()` returns the raw store, whose unfenced methods bypass the
  fence. Handlers must write through `JobControl`.

## 0.2.2

- Prior release; see git history.
