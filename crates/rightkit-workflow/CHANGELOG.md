# Changelog

## 0.2.6

- Fixed: `Journal::open` acquires a non-blocking exclusive writer lock on a sidecar `.lock` file before replaying or repairing the tail and holds it until drop, returning a `WouldBlock` busy error on overlapping opens.
- Fixed: `Command::{Grant, Perform, Observe, Cancel}` carry `#[serde(default)] run_id` and `WorkerEndpoint` keys its fence and cancellation maps by `(run_id, step, take)`, with additive `ControllerLink::grant_for_run` and `RemoteDriver::{for_run, with_run_id}`, so a previous run's higher fence no longer blocks a fresh run starting at fence 1 on a reused worker.
- Fixed: `IdempotencyKey::new` percent-escapes `%` and `/` in `run_id` and `step` so distinct tuples like `("a/b", "c", 0)` and `("a", "b/c", 0)` never collide while preserving the existing key spelling for ordinary IDs across reconnect retries.

## 0.2.5

- Fixed: issuing an enrolment grant drops the used and expired grants, so the controller's grant map no longer grows for the life of the process. Not compiled.
- `rightkit-fs` with the tree's one feature list (`fs`, `lock`, `json`, `digest`, `transaction`, `app-dirs`). Not compiled.
- Hex fields in the remote wire protocol accept only hex digits; a sign or other character is refused. Not compiled.

## 0.2.4

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.3 requires 0.4.9. The 0.2.3 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.3 (unreleased)

- Removed test-only code: `WorkflowRunRow::for_test` (Adrian, 2026-11-03: "make sure no debug assertions in their respective apps/ repos"; "My decision was no unit tests. Only e2e."; "dev mode, is mine. im the fucking owner, my data. no dummy data ... real data. snapshot and restore."). Release behaviour unchanged.

## 0.2.2 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.2.1 (unreleased)

- Features `control_plane` (agent workflow compiler, pure reducer, domain model, import/export) and `control_plane_host` moved from CodeRight `coderight-workflow` and `coderight-workflow-host`.

## 0.2.0

- New feature `sequence` (off by default, no new dependencies): `Sequence`, `SequenceRun::open` and `run_next`, a linear run over non-GUI steps that reuses the journal (`Dispatched` fsynced before `perform`), per-step idempotency keys and resume. `run_next` runs one step per call and returns `Advanced`, `Done`, `Stopped` or `Unresolved`, so a restart at every boundary is normal.
- `Gate::before_perform(step, key)` runs before a step's first dispatch (for a budget reservation) and can stop the run without writing anything for that step. It is not called when a dispatched step resumes. Implementations must be idempotent on the key.
- `ReplayPolicy::{Unresolved, ReissueOnce}` decides what happens to a step whose outcome was never observed: report it, or reissue it once in a new take.

## 0.1.0

Renamed from rightkit-scenario (never published).

- First published release. Scenario interpreter and durable state machine for the RightKit scenario runtime (RK8): `perform` separated from `observe_until`, per-step idempotency keys, an append-only fsynced journal with torn-write truncation, leases with fencing tokens, cooperative cancellation with a deadline, retake replay with postcondition comparison, and the `WorkerTransport` trait boundary for remote workers.
