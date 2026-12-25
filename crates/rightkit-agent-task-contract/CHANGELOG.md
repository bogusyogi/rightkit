# Changelog

## 0.1.6

- Security (not compiled): `task submit --kind agent.act` started an acting run with `task_act` switched off. A submitted act passes the same switch.
- `engine_source::sealed_body` takes the device id as a `Result` and refuses a missing one `no_device_id`. Not compiled.

- Additive, moved from an app, not compiled: `task_cli::tool_name` and `TaskHost::admit`, asked before a command runs.
- Fix: `task ask -- <text>` and `act` printed the help and sent nothing, with exit 0, when the text held `-h` or `--help`. Text after `--` is sent. Not compiled.
- Additive, written, not compiled: `relay_task::{direct_envelope, direct_body, DirectAsk}` and `Principal::local_client`.
- `task_cli::{CliError, Failure}` are now `rightkit-app-cli`'s `args::CliFailure` and `engine::Failure`, with the same fields and variants. Written, not compiled.
- Additive, from a host: `engine_source::sealed_body`. Written, not compiled.
- Added `engine_source::build_host_event_envelope` (written, not compiled).
- `task journal` reads the journal summary through the engine method `task.journal`. Moved from a host. Not compiled.
- `task list [--after N] [--limit N]` calls the engine's `task.list` and prints its answer; it no longer reports the command as unsupported. Written, not compiled.

## 0.1.5

Compiled and clippy-clean on Linux (stable, ignoring the 1.98 floor). Not installed; no journey run. Additive.

- R11 A14. `EvaluationOutcome` has five values: act, wait, look for more, satisfied, no longer valid. An `Evaluation` record holds the work, the revision judged, the outcome and the evidence ids, so staying quiet is recorded rather than absent.
- R11 A25. `needs_independent_check(has_typed_check, reversible)` is true only for work with no typed check that cannot be undone. `AcceptanceTerms` fixes the terms digest and the doer before the work starts. `IndependentReview::admits` refuses each of these: a review of other work, changed terms, terms fixed after the review, a self-graded review, a review not run in a clean context, and a rejection.

- R11 A16 (binding section 4b). `principal::RecordOrigin` has four levels, lowest to highest: third party, agent, system of record, owner.
  - `inherit` gives a derived record the lowest origin among its inputs; a record with no inputs counts as third party.
  - `may_be_accepted`, `may_satisfy_precondition` and `may_authorise` state the 4b table. Only the owner authorises.
  - `key_values_need_approval` is true when any payee, amount, recipient or target traces to a third party.
- `principal::still_open(journal_open, journal_revision, acting_on_revision)` is the liveness read before acting from stored state (`01` section 8).

- R11 A8 (intent-and-work `03` section 1).
  - `Period` and `PeriodKind` cover monthly, quarterly and yearly periods, with keys like `2026-11`, `2026-Q4` and `2026`. A period is the business period, not the month of filing.
  - `periods_owed(kind, watermark, today)` returns every period after the watermark up to the current one, so one catch-up run skips no owed period.
  - `DueRule::resolve` gives the day N months after the period ends, clamped to the month's length, in the jurisdiction's time zone. Without a source the date is `Unverified` and never invented.
  - `PeriodEvidence::complete` needs a filing acknowledgment plus either a payment receipt or nil-liability evidence; filing and payment are kept apart.

## 0.1.4

Compiled and clippy-clean on Linux (stable, ignoring the 1.98 floor). Not installed; no journey run. Additive: every existing type, field and wire form is unchanged, and `TaskLinks` and `Responsibility` are not touched.

- R11 A7. `responsibility::WorkLinks` is a separate record keyed by `WorkRef::{Task, Duty}`, so no frozen record changes. It carries:
  - a required `WorkOrigin` (Push receipt, rule, message or parent work);
  - a typed `CheckRef` (check id, arguments, target);
  - `WorkDue` (due time, period key, jurisdiction time zone);
  - Membrane entity ids;
  - a `ProgressBasis` (measured, checklist, weighted leaves, manual estimate, unknown). `percent` never shows 100 before the final check passes, and unknown shows none;
  - durable `blocked_by` edges. A record that blocks itself is refused.
- R11 A21. `responsibility::DurableWait` carries the earliest and latest times, `CancelCondition`s, the satisfaction `CheckRef`, the last event assessed and the next check. `decide` returns one of: not yet, waiting, resume after re-validation, expired or cancelled. Cancellation wins, then expiry, so a signal after the latest time never resumes the work. Resuming tells the host to re-validate the claim generation, any revocation and the starting authority first.

## 0.1.3

Written, not compiled, not installed, no journey run. Additive: every existing type, field, constant and wire form is unchanged, so the crates that depend on `0.1` keep building, and a host that pins `=0.1.2` is untouched until it repins. New behaviour is data and pure rules only; no switch is needed here (the protected request kinds are refused by `HumanRequest::check_create` unless the host passes `protected_kinds_enabled`). Package CON-1 of the Prana plan, binding delta C01, C15, C40.

- Person and household ids: `PersonScope { person_id, household_id }` (`principal`), carried by every new record. `check_id` / `IdError` give one identifier rule (non-blank, at most 256 bytes, no control character).
- Thread and message (`thread`): `Thread` (one per person, `thread_id_for`), `Message` (origin device, `MessageAuthor`, order number from `Thread::next_message`, optional task id), `AuthorKind`.
- Claim (`claim`): `Claim` (holder, generation, membership revision, expiry, confirmed, `ClaimBasis`), `Claim::permits` (stale generation, stale membership, expired, unconfirmed with an effect that cannot be undone), `Claim::beats` (always-on computer, then lower device id), `schedule_occurrence_id`, `mail_occurrence_id`. `OwnerComputer` (the one owner of unattended work that cannot be undone; `OwnerComputer::choose`, `may_run`).
- Effect (`effect`): `Effect` with `EffectState` `intended`, `done`, `failed`, `uncertain`, `reconciled`; `effect_key(task_id, operation)` (never from worker or attempt; also the idempotency key); `ObservedOutcome`; the legal-transition table; `Effect::check_retry` (held while `intended` or `uncertain`), `advance` (refuses another claim generation), `reconcile`; the `Reconciler` trait; the `owner` field, required when unattended and not reversible.
- Human request (`human_request`): `HumanRequest` as R4 `14` section 3 writes it, the eleven `RequestKind`s, `RequestState` with its table, `InputField` with `FieldVisibility` (`agent_allowed`, `restricted_evidence`, `trusted_only`), `ActionBinding`, `DeliveryPolicy`, `HumanResponse`, `HumanReceipt`, and `ModelVisibleResult` (`Pending`, `Provided`, `Verified`, `Denied`, `Expired`, `Cancelled`, `NeedsReview`). Rules: `check_create`, `check_response`, `check_receipt`, `model_view`, `wakes_task`, `revised`, `dedup_key`.
- Responsibility (`responsibility`): `Responsibility` (accountable agent, goal, success condition, `ResponsibilityTrigger`, `ResponsibilityBudget`, `QuietHours`, `ResponsibilityState`, optional owner computer) and its transition table.
- Artifact (`artifact`): `ArtifactRef` with `ArtifactScope` and `ArtifactVisibility`; `ArtifactScope::permits` for a reader (person, agent, task, selected domains).
- Connector account (`principal`): `ConnectorAccount` with `ConnectorState` (`pending`, `connected`, `degraded`, `needs-reconnect`, `scope-upgrade-required`, `revoked`), its transition table, `permits`, `state_at`. Holds handles and scope names, never a token.
- Placement and tool target (`device`): `ToolTarget` (hands only), `PlacementRequest` (capabilities, grants, apps, platforms, `Locality`, `Mobility`), `DeviceOffer`, `Placement::{Run, Wait}` by eligibility (always-on first, then in use, then lower device id).
- Run profile, handoff and task links (`task`): `RunProfileRef`, `HandoffEnvelope` (delegation or owner move, acknowledged by the receiver), `TaskLinks` (person scope, origin device, runner, thread message, profile, owner; kept beside the envelope so its wire form is unchanged).
- Direct request (`task`, `intent`): `DirectRequest` builds the task envelope of a typed request (owner principal, `direct` intent with the prompt as the quote, idempotency key from the request id), with `is_uuid_text`, and `Intent::direct`. It is what Pulse's `prana.ask.*` path built by hand in `agent_request.rs`, with the same refusals and messages.
- Unchanged: the ten statuses and their transitions, the four effect classes, `ApprovalBinding`, `DeviceRef`, `PrincipalKind`, `VoiceHandoff`, `TaskEnvelope` (`TASK_ENVELOPE_SCHEMA_VERSION` stays 2).
- Left to the host (not logic of this crate): the journal tables that store these records, the sync round that confirms a claim, the provider reconcilers, the gateway, links and forms of human requests, and the switches.

## 0.1.2

- Adds dependency `rightkit-crypto` 0.1.4 (`sha256` and `hex_encode`), for the new public modules `act_params`, `engine_source` and `relay_task`. Version stays 0.1.2 per the release table. Not compiled.
- Added `IntentSource::Engine { trigger: EngineTrigger, rule_id, rule_revision, occurrence_key }` (wire `kind: "engine"`), for a run the engine starts from a schedule or a standing instruction the owner approved. It carries no quote, message id or chat: nothing the owner said this time. `EngineTrigger` is `Schedule` or `Signal` (kebab-case). Only the engine builds it, from its own store; the receiver accepts it only while `rule_id` is active at exactly `rule_revision` and runs it with the unattended tool set (Pulse's rule, not enforced here). `IntentSource::validate()` checks an engine source: `rule_id` and `occurrence_key` non-empty, at most 256 bytes (`MAX_ENGINE_ID_BYTES`), no control character, `rule_revision` at least 1 (`IntentSourceError`); other sources are accepted as before. That `occurrence_key` is unique per occurrence is the store's rule: derive the task's idempotency key from it. Existing sources serialize and deserialize unchanged. A new enum variant: an exhaustive match over `IntentSource` in another crate needs an arm (none in this repository). Written, not compiled.

## 0.1.1

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.1.1

- `VoiceLabels::agent_name`: what the refusal of a hand-off that is not an agent request calls the receiving agent ("is submitted to <agent_name>"; empty reads "the agent", as before). `VoiceError::NotAgentRequest` carries it as a new `agent` field. Both additions are source-breaking for struct literals and patterns; the crate is still unpublished and has no dependents.
- Feature `cli`: `TaskHost::texts()` returns `TaskTexts`, with defaults that keep the wording unchanged: `help` (the whole `--help` text, replacing `help()`), `command` (how errors spell the command, default `task`; `app task` gives `(app task --help)`), `kind_required` (the refusal of `submit` without a kind) and `no_device_id`. A host can now reproduce its shipped text exactly.

## 0.1.0 (unpublished)

- New crate: Pulse's task contract, moved out of `rightkit-agent-engine` 0.1.1 when that name became the facade of
  the one agent engine. Decision 4 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md,
  "Agent engine") taken on the recommended option, pending the owner's confirmation; design note:
  docs/audits/2026-11-11-shape-matrix/reports/agent-engine-contract-design.md.
- Paths: `rightkit_agent_engine::X` (0.1.1) is `rightkit_agent_task_contract::X` with the same module names; the
  facade `rightkit-agent-engine` 0.2.0 still re-exports every one of them.
- `ApprovalBinding` carries the approvals core's `Binding` (`binding`) instead of four loose fields
  (`args_hash`, `destination`, `expires_at_ms`, `revision`). The wire format is unchanged (the four keys stay
  flat); `args_hash()` gives the `sha256:<hex>` form and `core_binding()` returns the core record. Reading a
  record now refuses an `args_hash` that is not `sha256:` plus 64 lowercase hex, the form the contract always
  required.
- Product strings out: `VOICE_CHAT` (`heardright:control`) and `VOICE_POLICY_REF` are gone;
  `VoiceHandoff::to_task_envelope` takes the caller's `VoiceLabels { chat, policy_ref }` and refuses empty ones.
  Doc comments no longer name an assistant or a chat product.
- Task command line behind the `cli` feature (off by default), so the contract's default build has no stdin,
  stdout or polling. `TaskHost` gains `voice_labels()` and `submitter_chat()`: the chat-session environment
  variables the command read (`CLAUDE_CODE_SESSION_ID`, `CODEX_THREAD_ID`, `MUSE_SESSION_ID`) are now the
  application's to read. The help text names no agent product.
- One home for `Principal`, `DeviceRef` and `EffectClass`: `rightkit-device-link-types` 0.1.2 re-exports these
  modules instead of keeping its line-for-line copy.
