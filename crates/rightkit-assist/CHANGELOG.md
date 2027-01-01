# Changelog

## 0.1.5

- Requires the task journal and attention releases that no longer link a product's device link (`rightkit-agent-task-journal` 0.3.0, `rightkit-agent-engine-attention` 0.3.0). Not compiled.

## 0.1.4

- Fixed `calendar_poll::event_print` to include `event.cancelled`, and added `google::events_with_deleted` (requiring `rightkit-google-apis` 0.3.1) so cancelled calendar events retire their stored facts without retiring live events omitted by pagination.
- Fixed `calendar_checks::calendar_conflict` (with `LocalDateTime::{utc_offset_secs, utc_unix_secs}`) to compute `expires_at` and day cutoffs from the true UTC end instant of offset-bearing events while keeping local wall-clock time for display text.

## 0.1.3
- Fixed: a decision check's date must exist in its month (`2026-02-31` is refused). Not compiled.
- Fixed: a proposed mail trigger's sender must be an address or `@domain`; a plain word that could never match is refused. Not compiled.
- Fix, not compiled: `google::found` takes `rightkit_google_apis::discovery::Checked` (from `discover_checked`), not `Discovery`. It dropped `unread`, `left_out` and `listing_full`, so mail a reconcile did not read was passed over with no record.
- Additive, moved from an app, not compiled: feature `host`, `host_errors::job_error`, an `ApiError` or `ReplayRefusal` as the job error a host answers with. Adds `rightkit-job-queue` with that feature.

- Additive, moved from a host, not compiled: `rule_admin::call_job` (feature `journal`).

- Additive, moved from a host, not compiled: `rule_admin::{call, MethodHost, Capability, capabilities, ExampleWords, examples}`, `rule_runner::{engine_prompt, PromptWords}`, the `rule.propose`, `rule.disable` and `rule.remove` names in `methods`, and feature `journal` with `rule_admin::JournalQueue`.
- Moved from a host, not compiled: `owner_api::call` and `host_pass::{replay_signal, ReplayRun, ReplayRefusal, ReplayWords}`. The host supplies the refusal sentences.
- Changed before its first release: `host_pass::reported_pass` takes `ready` and `duty` first and does nothing unless both allow. Its lock, state folder, clock (`fn() -> i64`) and sign-in code are passed as `host_pass::PassRun`. Not compiled.
- Additive, written, not compiled: `methods` (the `assist.*`, `duty.*`, `schedule.*` and `rule.*` names, `changes_things`, `owner_ui_only`) and `rule_runner::{raise_run, FinishedRun}`.
- Additive, moved from a host, not compiled: `cli`, the `assist` command (dispatch, engine methods, answer reading, the two-step brief, the tool each subcommand is admitted as).
- Additive, from a host: `google`, `host_pass`, and additions to `rule_admin`, `rule_runner` and `synced`. Written, not compiled.
- Additive: `cli_request`, command-line words read into schedule, rule, sender, brief, signal and fact params; written, not compiled.
- `synced`: a mail cursor that could not be saved is offered again, and one that cannot be read no longer stops the family's sync for good.
- Additive, from a host: the engine-run checks and Inbox items in `rule_runner` (`check_run_submit`, `brief_items`, `prepared_item`). Written, not compiled.
- Additive: `noticing` (`run_pass`, `replay`, `Recheck`, `spawn`), `calendar::organizer_is_self` and `PollState::calls_on`. New dependency `rightkit-wait`.
- Additive: feature `sync`, module `synced` (`FactRows`, `InstructionRows`, `CursorRows`): these records as `rightkit-sync` families, same row ids and bodies.

- Additive: `owner_api`, the reads of signals and facts and the edits of the sender lists and owner addresses from a client's JSON params.
- Fixed: a failed reconcile no longer drops the mail cursor; a message given up after repeated fetch failures (not one the source says is gone) is kept as a `triage_failed` signal; `last_ok_at` moves only on a complete pass; a recovery through `PollHost::reconcile` lists up to 500 messages, not 25.
- Fixed: a mail that cannot be read is kept in `PollState::pending` (at most 1000, local to the computer) and the cursor moves on; `Found` carries `unread`, `left_out` and `listing_full`; a full listing is read again through `PollHost::reconcile` with the limit doubling from 500 to 8000 and the cursor held. The synced cursor row now holds the last complete pass that left nothing pending.
- Not fixed: a host that sets none of the new `Found` fields still loses what its own reconcile does not list. A host without `reconcile` (also after a stale cursor, which starts it from a baseline), or a listing still full at 8000, leaves older mail unread; `unlisted_since_ms` records it, is cleared only by a later recovery that lists everything since it, and is not synced. Admitted signals are not synced, so a computer that takes over can handle a mail again unless `holds_claim` refuses it. A pending mail whose claim another computer holds stays pending, because the crate cannot learn that it was handled; while it does, no row is synced, and it counts toward the 1000.
- Source change: `Counts` has a new field, `incomplete`; `Found` and `PollState` have new fields (build `Found` with `..Found::default()`).
- Additive: `rule_admin`, proposing, approving, disabling and removing standing instructions, what an approval covers, the holdback check and the log-only and brief-key files (same names and shapes).
- Written, not compiled.
- A hotel reservation that follows a very deeply nested block in a mail is now found. Not compiled.

## 0.1.2

- R11 A1 (intent-and-work `01` section 5). `signal::Source::Repository` and `repository_signal(repository, branch, revision, seen_at)` add a repository signal source: one signal per new revision on a watched branch, admitted as `Outside`.
  - A refresh that sees the same revision again dedupes to the same signal.
  - The watcher that calls it (Blueprint's refresh, later GitHub webhooks) is the host's.
  - Today's pipeline steps act only on mail and calendar signals, so a repository signal is admitted and waits until a check handles it.

- R11 A2 (intent-and-work `01` section 5). The new `decision_checks` module adds checks that take a decision's parameters, plus a registry for them.
  - A `DecisionCheck` names its typed parameters (`ParamSpec`: text, integer, boolean, date) and whether it needs a target.
  - `DecisionCheckRegistry::run(&CheckRef, &CheckInput)` validates the reference before running anything. It refuses an unknown check, a missing or unknown argument, a wrong type and a missing target.
  - Findings come back as `NewInboxItem`, like the compiled-in checks, which are unchanged.

- R11 A16 (RK-D21; binding section 4b). `Fact::record_origin` places a fact on the shared `RecordOrigin` scale from `rightkit-agent-task-contract` 0.1.5. The owner's channel read by code counts as owner; a model's answer counts as agent; any other sender counts as third party, whoever extracted it.
  - `record_origin_of(Provenance)` converts a provenance value.
  - `inherited_origin(facts)` gives a finding, occurrence or summary the lowest origin among its facts.
  - Requires task-contract 0.1.5.

Written, not compiled, not installed, no journey run. Prana package AST-2 (binding delta C15, R5 B-06 and the noticing half of C-02). Adds dependency `rightkit-agent-task-contract` 0.1.3 (default features); the lock file is not updated, which needs a cargo run. No unit tests (end-to-end journeys only). Additive for source that builds against 0.1.1 except the two items marked.

- `facts`: `Bill` (biller, amount in minor units, currency, due date), `Bill::from_batch` (each money fact the owner owes, above zero, with a due date, billed by the first vendor party of the same signal), `FactBody::Bill`, `Fact::bill()`, `FactBody::is_kept_once()`. A new enum variant: an exhaustive match over `FactBody` or `instruction::FactKind` in a host needs an arm. Nothing here pays or compares a bill with a mandate; that is B-04's check.
- `pipeline`: `store_facts` derives the bill facts of a signal, and a booking or a bill whose body equals one already held from another signal is not stored again, so the same flight or bill in a second message (a forward, a resend) adds no fact and no second Inbox item. The same message twice was already one signal.
- `instruction`: `mail_claim_id` and `schedule_claim_id` (the contract's `mail:<message id>` and `schedule:<id>:<minute>`, the ids two computers collide on); `StandingInstruction::engine_source(occurrence_key)` (the `IntentSource::Engine` a firing's run carries) and `responsibility_trigger()`; `FactKind::Bill`. A responsibility's life: `ResponsibilityLedger` over the contract's `Responsibility` (`create` as proposed, `activate`, `pause`, `cancel` which is the contract's retired, `may_start` for state, quiet hours and the instruction's revision, `record_outcome` once per occurrence, `outcomes_of`), `ResponsibilityOutcome`, `LedgerError`. The ledger is the host's to store beside `AssistState` (`state.rs` is not changed).
- `rule_runner`: `RuleHost` gains three methods with defaults: `holds_claim` (checked before a schedule minute fires; false fires nothing and logs `rules.claim_not_held`), `may_start` (the responsibility's state and quiet hours, asked outside the store lock) and `occurrence_finished` (called when an occurrence ends, or is reaped as uncertain). `fire_schedule` now reads the instructions from a snapshot before it fires.
- A03 (Adrian, 7 December 2026: "MODEL_CALLS_PER_DAY becomes a setting, default 200, worded as the user's own limit with where to change it."; audit R2, bogusyogi/rightkit#2099): the daily limit on model calls is the user's setting. `PollHost::model_calls_per_day()` (default method, so existing hosts compile unchanged) returns it; `DEFAULT_MODEL_CALLS_PER_DAY` is 200 and `MODEL_CALLS_PER_DAY` stays as its old name for the default. A limit of 0 means the model is never asked. The wait code is still `daily_cap` (`DAILY_LIMIT_CODE`); `daily_limit_text(limit, where_to_change)` words it as the user's own limit with where to change it. The setting, its screen and the host's words for where it lives belong to the host (Pulse half: a bogusyogi/pulse issue).
- R11 A13 (Prana AST-2, bogusyogi/pulse#835): an owner approval binds to the rule's content, not its revision alone. `OwnerApproval` gains `content_digest` and `scope` (serde default empty; **a struct literal of `OwnerApproval` needs both**). `StandingInstruction::content_digest()` (id, revision, trigger, condition, action), `approval_matches()`; `is_active` needs the approval to name this content (an approval with no digest, written before 0.1.2, still counts for its revision on its own computer); `approve` stamps the digest and refuses an approval naming other content. `merge_synced(local, incoming)` -> `SyncedRule::{Take, Keep, Conflict}`: an approval travels only with the content it names, a higher revision without one arrives unapproved, and the same revision with different content is a conflict for the owner.
- `poll`: `PollHost::reconcile` and `PollHost::holds_claim`, both with defaults. A source that returns `CURSOR_STALE` from `discover` no longer fails every pass: the cursor is dropped and the pass reconciles from the last good pass (less `SLACK_MS`, never before `not_before_ms`), at most `RECONCILE_MAX` messages, skipping what is already admitted; a host without `reconcile` falls back to a baseline and logs `assist.cursor_recovery_baseline`. `PollState` gains `recoveries` and `last_recovery_at` (serde default; a struct literal of `PollState` needs `..Default::default()`). A mail whose claim is not held is left alone and the cursor is held back.

## 0.1.1 (unreleased; `publish = false` until the name is approved)

- `publish = false` removed (owner approval to publish the crates Pulse needs). Requires `rightkit-agent-engine-attention` 0.2.1; `rightkit-fs` now enables `fs` as well as `digest` (`file_store` writes private files). Not compiled.
- Calendar signals (AG-2; additive). A calendar event is structured, so code settles it with no model call.
  - `calendar`: `InboundEvent` (the fields of `rightkit-google-apis`'s `CalEvent` plus `cancelled` and `organizer_is_self`), `new_signal` (source `calendar`, message id `<calendar id>/<event id>`, trust `Owner` when the owner organizes the event, else `Outside`), `extract` (a typed `CalendarEntry`; an all-day end is Google's exclusive date turned back one day; a cancelled event gives none; title and location are cleaned and capped).
  - `facts`: `CalendarEntry` and `FactBody::Event`; `Fact::event()`; `instruction::FactKind::Event`. A new enum variant: an exhaustive match over `FactBody` or `FactKind` in a host needs an arm.
  - `pipeline`: `prepare_calendar(state, signal_id, &InboundEvent, now) -> RunReport` (new, sorted, then triaged by code; a cancelled or unreadable event ends `no_work`; `used_model` false; no instruction fires, as instructions trigger on mail) and `refresh_calendar` (reset, drop the signal's facts, run again, for an event that moved or was cancelled).
  - `calendar_checks` (re-exported ids in `checks`): `trip.event` (a booking still ahead that no entry of the owner's covers; a flight within three days of a hotel stay belongs to that trip), `trip.event_dates` (an entry whose location names a hotel's city or name, with dates one to three days off the booking's), `calendar.conflict` (two timed entries in the same zone that overlap). Findings are built from dates and times only, never from a title or location. An entry from an outsider (provenance untrusted) does not count as covering a trip, only as a possible conflict. The booking checks stay quiet until a calendar-entry fact exists, because before that "no entry" would only mean "not read yet"; a calendar with no entries at all therefore raises nothing.
- Version 0.1.1 so a host can tell the calendar side from 0.1.0; still `publish = false`. Written, not compiled. No unit tests, per the 2026-11-03 rule.

## 0.1.0 (unreleased)

- First version (RK-2, the noticing loop; blueprint 2026-11-24). Pure logic and storage traits: no network, no model calls, no clock reads.
  - `signal`: one signal per event, unique on (source, account, message id), states `new -> sorted -> triaged | no_work | triage_failed`.
  - `sort`: the owner's sender lists and mail headers settle travel, customer, bill and bulk; bulk becomes `no_work` with no model call; a sender whose authentication failed is not matched against the lists.
  - `markup`, `booking`: a bounded HTML reader and structured booking extraction (schema.org hotel and flight reservations from JSON-LD and microdata): dates, places, reference.
  - `triage`: the request for a tools-off model (allowlisted headers and up to 8 KB of plain text inside an escaped untrusted wrapper), the output JSON schema, a strict validator, one retry then `triage_failed`. Output can only be typed facts.
  - `facts`: typed facts (booking, party, commitment, money) with provenance (`owner`, `known_sender`, `untrusted`) and the source message id; a date is a local date plus a zone.
  - `checks`: run after each fact insert; first check `trip.dates`, producing `NewInboxItem` findings for the attention Inbox. Finding text is built from dates only.
  - `instruction`: standing instructions (trigger, condition, action, revision), inert until owner-approved and voided by a revision; occurrences keyed by a digest of instruction, revision and trigger, queued once or skipped, never overlapped.
  - `state`: `AssistState` behind the `AssistStore` trait, with `MemoryAssistStore`.
  - `pipeline`: `prepare`, `apply_answer` and `replay` for one signal.
  - The triage output shape is written once, as const field tables in `triage`: `output_schema()` renders them as JSON Schema and `validate()` walks the same tables. No schema-derivation crate is a dependency, so there is no second hand-kept copy.
- Depends on `rightkit-agent-engine-attention` (the unreleased `inbox` module), `rightkit-fs` (`digest` feature), `rightkit-time`, `serde`, `serde_json`. No new external dependency.
- Written, not compiled. No unit tests, per the 2026-11-03 rule.
