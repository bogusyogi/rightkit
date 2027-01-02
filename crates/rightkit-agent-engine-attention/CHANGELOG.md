# Changelog

## 0.3.0

- **Breaking**: the services over a paired phone left this crate for the product that owns the device link: `duty_host`, `phone_act`, `phone_door` and the task halves of `phone_ask` and `phone_relay` (`AskTask`, `RelayHost` and what they carry). The parameter checks, keys and retry rules of `phone_ask` and `phone_relay`, the inbox, the duty state, `host` and `act_plan` stay. The crate no longer depends on `rightkit-device-link-core`, and feature `host` no longer pulls the task journal, owner approvals, presence or waits. Not compiled.

## 0.2.8

- Re-export the inbox, shared state lock and quiet-hours settings from `rightkit-agent-inbox`.

## 0.2.7
- Fixed: reading the attention files no longer renames a file the system would not read just now, and a snooze is refused rather than written over one. Not compiled.
- **Security**: an act whose item id or action label holds a line break is refused when planned and when a signature is checked, so its digest cannot collide with another. Not compiled.

- Fixed: a repeat of any finding a merged inbox item holds is recognised by its facts, so it is not a second item. Not compiled.
- Fixed: a human request revision whose locator cannot be minted is refused before the request changes. Not compiled.
- Fixed, not compiled: the default source-trust header is the daemon's, `x-rightkit-agent-source-trust`; under the other name a lowered trust was not seen.
- **Fixed** (not compiled): a revised human request drops the earlier proof, so a new one can satisfy it.
- **Fixed** (not compiled): a snooze (and a wake or reopening) reaches the other synced computer; items carry `changedAt`.
- Removed, from the integration branch only (never published): `inbox_api::{needs_gate, submit_gate}` are removed. The one agent-off refusal is `require_on` in `rightkit-agent-task-journal` (`src/request.rs`).
- Changed before its first release, not compiled: `ActHost::peers` replaces `is_peer` (an unreadable list trusts no computer), and `ActHost::stamp` and `RelayHost::stamp` are told the submitter: a phone-signed act is the owner's, from no process.
- Additive, moved from a host, not compiled: with feature `host`, `From<inbox::HumanWake>` for `rightkit_agent_task_journal::AnsweredWait`.
- Additive, moved from a host, not compiled: `act_plan::submit_act`.
- Additive, moved from a host, not compiled: `inbox_api::{raise_receipted, read, item_call}`, and with feature `host` `inbox_api::{job_error, job_refusal}`.
- Additive, moved from a host, not compiled: `duty_host::CapabilitySwitches::from_switches`.
- Additive, moved from a host, not compiled: `cli::{InboxCli, run, tool_of}`, the `inbox` command itself.
- Additive, written, not compiled: `phone_door` (the phone method names, `DoorHost`, `route`, `target_names`), and the inbox rules `inbox_api::{HostApprovals, receipts_on}`.
- Additive, written, not compiled: `phone_door` (the phone method names, `DoorHost`, `route`, `target_names`), and the inbox rules `inbox_api::{WIDE_APPROVAL_SCOPES, receipts_switch}`.
- Additive, written, not compiled: feature `host` (`duty_host`, `phone_act`, the phone question and relayed request services), `host::HostSink`, the human request methods and finding helpers in `inbox_api`, and `act_plan::{plan_act, plan_signed_act, ActPlan}`.
- Data loss fixed: `FileInboxStore` answers an error for an `inbox.json` it cannot read or parse, and leaves the file in place. It set the file aside and went on with an empty Inbox, which sync could take for the deletion of every item on every computer. Until the file is repaired, the Inbox reports that error. Whoever removes the file instead must, with the app closed, remove the Inbox's sync ledger with it, so that the items are downloaded again.
- `cli`: the Inbox command line options as `inbox.*` params, from the app; written, not compiled.
- Additive: `inbox_api` (`list`, `get`, `dismiss`, `snooze`, `load`), the owner's Inbox reads and changes from a client's JSON params.
- Additive: feature `sync`, module `synced` (`InboxRows`): the Inbox as a `rightkit-sync` family.

- Additive: `inbox::synced_version` and `inbox::merge_synced_items`, the merge of items replicated from another device.
Written, not compiled.

- `model_request::model_request_params`: the closed set of human requests a model may make, with their bounds. Additive.
- **Fixed**: `PATCH /attention/items/{id}/state` answers 404 for an id with no notification row and writes nothing, instead of adding an empty item. Not compiled.
- **Fixed**: `PATCH .../state` answers 500 and writes nothing when `notifications.json` is still present but could not be read or set aside; it used to overwrite it with one row. Not compiled.
- **Fixed**: a snooze date must be a four-digit year and a real day of its month; an impossible date no longer overflows. Not compiled.
- **Fixed**: a failed notification list in the duty pass is reported as `RouteFailed`, and `lastRoutedAt` is not advanced by that pass. Not compiled.

## 0.2.6

Written, not compiled, not installed, no journey run. Additive; no existing signature or wire shape changes.

- 0.2.5 on crates.io was published without `ATTENTION_ROUTES`, which landed after that publish, so a host that needs it (`rightkit-agent-server`) cannot resolve it from 0.2.5. This release carries it and nothing else new.
- `ATTENTION_ROUTES`: every method and path `attention_routes` mounts, for a host that merges the router to check its contract against (rightkit#2201, orthic#36 proposal 111). Available without the `server` feature. A unit test reads the `.route(...)` calls in `src/server.rs` and fails when they and the list differ. Additive.

## 0.2.5

Compiled and clippy-clean on Linux (stable, ignoring the 1.98 floor); not installed, no journey run. Additive; no existing signature or wire shape changes.

- R11 A17 and A22. `raise_with` and `RaiseOptions` add three things to raising an item: a `Deferral` (raised already snoozed to a stated time, with the reason), an `AttentionReceipt` (the condition that matched, the evidence read, what is missing, when Prana looks again and why it deferred), and a `merge_key` (related events inside `MERGE_WINDOW_SECS`, 15 minutes, join one open item with all their evidence and facts). `raise` is unchanged and calls `raise_with` with no options.
- `InboxItem` gains optional `receipt` and `merge_key`, skipped when absent, so stored items read unchanged.
- `view` sorts an item into one of the three computed views, `InboxView::{Decide, Review, Watch}`: a human request or urgent item needs a decision, an item with proposed actions is prepared for review, anything else is watched. No store sits behind the views.

## 0.2.4

Written, not compiled, not installed, no journey run. Additive; no existing signature or wire shape changes.

- Package ATT-2, additive. A file given for an `ArtifactInput` is held apart: the final answer leaves the request `validating`, with nothing visible to a model, until a trusted verifier commits a receipt. `HumanRecord` gains `task_resumed_at_ms` (default none, omitted when none). New `task_waits_on_human`, `human_wakes` (ended requests whose task is not resumed yet; an unanswered request past its expiry ends here) and `acknowledge_human_wake`, also on `Inbox`, so a wait costs no model call and survives an engine restart. `act_plan::choose_act` refuses an item that carries a human request (`human_request`).
- `duty`: header records the C17 retirement plan. No behaviour change.

## 0.2.3

Written, not compiled, not installed, no journey run. Package ATT-1 of the Prana plan (R4 `14` section 3, binding delta C40; R5 A-13 and C-04). Additive for hosts that call the crate and do not build an `InboxItem` by hand (none in this repository does): every existing function, signature, route and wire shape is unchanged; an item without a human request serialises exactly as before.

- New dependency `rightkit-agent-task-contract` 0.1.3 (the frozen `HumanRequest`, `HumanResponse`, `HumanReceipt`, `ModelVisibleResult` and the rules on them). It does not depend on this crate.
- Human requests (`inbox`): `InboxItem` gains `human: Option<HumanRecord>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`, so stored `inbox.json` files still load). `HumanRecord` holds the request, its responses, its receipt, its live opaque locators (hash only: `LocatorRecord`, bound to one request revision, tenant, person and kind) and its protected sessions (hash only: `SessionRecord`, single use, audience-bound, short-lived), so one `InboxStore::update` changes them together and there is no second workflow store.
- The eight ports as `HumanRequestPorts` on `Inbox<S>` and as pure functions over the item list: `request_human_input` (`raise_human_request`; dedup by task, step, kind and revision; the four protected kinds refused while `HumanPolicy::protected_kinds_enabled` is false), `list_pending` (`list_pending_human_requests`), `get_authorized_view` (`get_authorized_human_view`; read only, so a GET, HEAD or preview never redeems; every locator or person mismatch reads `Refused`), `submit_response` (`submit_human_response`; idempotent by key, partial answers stay pending, a protected request needs a protected session redeemed with the final answer, a late answer after cancel, expiry or revocation resumes nothing; a kind or effect that needs verification stays `validating`), `begin_protected_session` (`begin_protected_human_session`; refused without host-verified step-up above ordinary sensitivity), `commit_verified_receipt` (`commit_verified_human_receipt`; only a verifier named in `HumanPolicy::trusted_verifiers`; commits `verified`, `denied` or `needs_review`, never a person's `provided`), `cancel` (`cancel_human_request`, with revoke), `redeliver` (`redeliver_human_request`; a fresh locator replaces the earlier ones, bounded by `DeliveryPolicy::max_reminders` and `reminder_interval_ms`). Also `revise_human_request` (a new revision voids the old locators and sessions).
- Item state follows the request: satisfied is `Handled`; denied, cancelled and revoked are `Dismissed`; expired is `Expired`. `tick` marks a waiting request expired with its item. `dismiss` on a waiting human request is a denial; `mark_handled` on one changes nothing (handled is reached by satisfaction). `record_delivery` moves a `pending` request to `presented`. Dedupe and snooze logic are unchanged.
- Locators and session tokens take 256 bits of caller-supplied `Entropy` (an all-zero value is refused; the crate reads no random source). `RequestRef`, `SessionGrant` and `Redelivery` redact the token in `Debug`.
- Routing to the devices in use (C-04): `PhonePushPreference` (`WhenNothingInUse` default, `AfterUntouched`, `Always`), `devices_in_use`, `route_item_for_devices_in_use`, `route_pass_for_devices_in_use` and `Inbox::poll_for_devices_in_use`. An alert shows on every device in use (a computer or a phone with real input inside `recent_input_secs` and presence `Available`), not only the one with the newest input; the phone is pushed per the preference while something is in use, and always when nothing is. `route_item`, `route_pass` and `Inbox::poll` are unchanged. `RouteReason` gains no variant; a device in use of any kind reports `ComputerInUse`.
- Not ported: `#[cfg(test)]` code (end-to-end journeys only). `server.rs` and `lib.rs` are unchanged: no route is added for the ports, which are the host's wiring.

## 0.2.2

Taken from the CodeRight app's copy (`coderight-attention`) so that copy can be deleted. Additive; defaults unchanged. Written, not compiled.

- A snooze now expires. `parse_snooze_until` (private) reads an RFC 3339 timestamp (`Z` or a numeric offset, optional fraction), `unix:<secs>` or bare epoch seconds; `snooze_active` and `now_unix_secs` (private) decide whether a stored snooze still holds. `build_attention_items` now builds through `build_attention_items_at(workspace_root, density, now_secs)`, which no longer hides an item behind a snooze whose end has passed or that names no readable time (the item shows in its own state, `snoozedUntil` is `null`). Before, a stored snooze hid its item until someone unsnoozed it.
- `POST /attention/items/{id}/snooze` answers 400 when `snoozeUntil` is not one of those forms (checked after the workspace root, before anything is written), so a snooze can never be stored that could not expire.
- `snooze_id` and `unsnooze_id` (private, `lib.rs`) take `lock_attention_state()` for the whole read-modify-write of `snooze.json`; the snooze and unsnooze handlers call them instead of holding the lock inline. Same locking as before.
- Public API, `AttentionConfig` defaults (`.rightkit`, `x-rightkit-source-trust`, `agent`), the route set, the request and response shapes and the OpenAPI fragments are unchanged. `#[cfg(test)]` code in CodeRight's copy (`snooze_expiry_tests`: `concurrent_snoozes_are_not_lost`, `snooze_until_parses_rfc3339_unix_and_offsets`, `an_expired_snooze_no_longer_hides_the_item`) is not ported (0.1.1 ruling: end-to-end tests only).
- Behaviour change for existing hosts of the routes (`rightkit-agent-server`): an expired snooze stops hiding its item, and a snooze with an unreadable `snoozeUntil` is refused with 400.
- A host that names itself with `configure(AttentionConfig { .. })` gets its state folder, trust header and default source; nothing in this release reads a product name.

## 0.2.1

- Adds dependency `rightkit-crypto` 0.1.4 (`sha256` and `hex_encode`, for the safe alert id and the act digest). Additive: the modules `phone_ask`, `phone_relay`, `act_plan` and `duty` are public from this change. `rightkit-assist` now requires 0.2.1. Not compiled.

## 0.2.0

- Breaking, so a minor release: the axum routes are no longer in the default build, and published `rightkit-agent-server` 0.1.1 requires `^0.1.0` without `server`, so a patch release would have broken its fresh builds. `rightkit-time` requirement raised to 0.1.5 (`zones::offset_at`, used by the `/attention` route and `zone_offset_secs`). `rightkit-agent-server` and `rightkit-assist` now require 0.2.0.
- `rightkit-fs` requirement relaxed from `0.5.0` to `>=0.4.15, <0.6`: this crate only calls `atomic_write`, which both have, so a host on 0.4.15 (Pulse's engine) does not gain a second `rightkit-fs`. `rightkit-agent-server` still needs 0.5.0. Written, not compiled.
- The axum routes (`attention_routes`, `AttentionRouterState`) now sit behind the new non-default feature `server`; `axum` is an optional dependency. A host that wants only `inbox`, routing and the stores no longer pulls axum. Breaking for a caller of the routes that does not enable `server` (in-tree: `rightkit-agent-server` now does; `rightkit-assist` uses only `inbox`). The route code moved to `src/server.rs`, unchanged. Written, not compiled.

- Added `inbox` (RK-3; additive, nothing existing changes): the agent Inbox item (finding, rule, evidence ids, proposed actions with the approval each needs, state, dedupe key, snooze-until, expiry); dedupe on check id plus sorted fact ids, where an open key never gets a second item and a dismissed, handled or expired key stays closed; a snooze that returns the item when it passes, and expiry; quiet hours in local civil time (via `rightkit-time`, with a caller-supplied zone offset function) that hold an alert and release it when the window ends; pure routing rules for "Alerts follow you" (computer in use, phone otherwise, phone after an untouched wait, urgent to both, quiet hours hold) with the two times as settings; an `InboxStore` trait with file-backed and in-memory stores. New dependency: `rightkit-time`. Written, not yet compiled. No unit tests, per the 2026-11-03 rule.
- `inbox` follow-up (RK-3; still unreleased and uncompiled): an item whose expiry falls inside a quiet-hours hold is delivered once after the hold and then expires, instead of expiring undelivered (`tick` now takes the routing settings and a quiet-hours release function, and reports `expiry_deferred`); quiet-hours windows are read in their own zone (`quiet_release_at`, `quiet_hours_release_at` and `Inbox::poll` now take `offset_for(zone, unix)` in place of `offset_secs_at(unix)`; none had a consumer); new optional `InboxItem` fields `confidence` (low, medium, high) and `missing_information`; new `quiet_windows_contain`.
- Added `quiet_hours_active_in_zones(workspace_root, now_seconds, offset_for)`, which honours each window's timezone through a caller-supplied offset function. `quiet_hours_active` keeps its signature and is deprecated: it reads every window as UTC. The list route still has no zone source and reads windows as UTC.
- The `/attention` list route now reads each window in its own zone through `rightkit_time::zones::offset_at` (DST-correct for UTC, Asia/Kolkata, Europe/London, America/New_York; any other zone, or a DST zone outside 2026 and 2027, falls back to UTC). New public `zone_offset_secs(zone, unix)` for use as `offset_for`, and `quiet_hours_release_for_workspace(workspace_root, now)` (when the stored quiet hours end, `None` when not in force). Needs the unreleased `rightkit-time` `zones::offset_at`. Written, not compiled.
- `PresenceState` gains `Locked` (additive; a locked screen). Routing already counts only `Available` as a computer in use, so `Locked` is not in use. Written, not compiled.

## 0.1.3

- Taken from the CodeRight app's newer copy: attention files are written with `rightkit_fs::atomic_write` (a crash can no longer leave a half-written file; the notification-state update used a plain write before), and `lock_attention_state()` serialises the read-modify-write of the notifications and snooze files across concurrent requests. New dependency: `rightkit-fs`. Behaviour change for existing callers: none beyond the safer writes.

## 0.1.2
- Synced with CodeRight: a damaged state or notification file is set aside as `<name>.damaged-<unix seconds>` before the default is used, so a default is never saved over the only copy; a trusted-source refusal returns the authority's own status instead of a blanket 401.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `coderight-attention` (engine).
