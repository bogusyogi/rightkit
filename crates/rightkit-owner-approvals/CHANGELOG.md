# Changelog

## 0.1.6
- A phone is offered no schedule to confirm: what it would sign does not say what runs. `schedule.pending` answers an empty list, confirming answers `approve_on_computer`, and no alert names a schedule. A schedule row may carry `action` for the computer's card. Not compiled.
- Fix: against an engine without `duty.alert_next` the inbox queue asked every 2 s and logged each time; it now stops until the engine restarts. Not compiled.
- Additive, moved from a host: `pending::{Asker, Heading, heading}`, who a card of waiting requests names and when it counts them. Tests for the grants of a narrow approval. Not compiled or run.
- Changed before its first release, not compiled: `phone_held::ApprovalLists::ready` has no default. A host that left it out listed schedules and rules while switched off; now it does not compile.
- Additive, moved from a host, not compiled: `phone_held::ApprovalLists::ready`, the host's switch, asked before every read of the schedule and rule lists.
- Additive, moved from a host, not compiled: `inbox_queue::{Grant, approval_grants}`, `browser_queue::Offer` and `BrowserCard::{offers, closable}`.
- Additive, moved from a host: `pending::{Payment::rows, PaymentRow, PaymentLimit}`, what a payment card discloses. Not compiled.
- Additive, moved from an app, not compiled: `owner_proof::send_change` (ask this computer's key, then send the change) and `owner_proof::approval_answer_params` (the `approval.answer` parameters, with the `os` method signed here).
- Additive, written, not compiled: `phone_held::route`, the method router over the held, schedule and rule calls.
- Additive, moved from an app (bogusyogi/prana#774): `OwnerProof::asks_this_computer`, `owner_proof::pin_asks_this_computer` and `HelloOwnerKey::pin_recovery_params`. Not compiled.
- `HelloOwnerKey` no longer replaces the enrolled key when its status or the local public key cannot be read; it returns the error. Written, not compiled.

- New modules `worker`, `owner_queue`, `browser_queue`, `phone_queue`, `pairing_queue` and `inbox_queue`, moved from a host: the threads that poll the waiting lists, choose the card and carry the owner's answer. `CallFailure` carries the failure text and tells "never reached" from "unknown"; `Engine::poll`; `PinStep`, `Why::text`, `pending::dollars`, `Payment::card_text`; `CardQueue::dismiss_shown` returns the ids it took down. Not compiled or run.
- Fix (audit rightkit-033-2): `AskQueue::present` answers `Show` again when the number of asks waiting behind the shown one changes; it answered `Keep`, so the card kept a stale count. Not compiled or run.
- Additive, written, not compiled: `phone_held` (signed phone approvals over a host trait) and the answer words in `phone_challenge`.
- Additive, moved from an app, written, not compiled: `owner_proof` (the parameters of an owner's change) and, on Windows, `hello_owner_key::HelloOwnerKey` (enrol, bind and sign with the Windows Hello owner-check key through the engine). Written, not compiled.
- New module `key_file_write` (Unix): the root-owned phone key file change through `sudo`, with the read-back and restore, taken over from the app. Not compiled.
- New module `pending_queue`, moved from a host: `CardQueue` and `AskQueue` (which waiting request the approval card shows), `UnlockWays`. New module `unlock`: the deny, signed and PIN approval, settings repair and PIN reset calls, confirmed by the engine's reply. Not compiled or run.
- New module `pending`: the open approval requests (with the ten-minute expiry), payment claims, waiting privileged commands, phone message asks and the decision confirmation check, moved from Pulse's Windows shell.
- New module `windows_hello` (Windows): owner-presence confirmation and signing of the approval message with the enrolled Hello key, with the refusals unchanged. Adds the WinRT `windows` features it needs. Not compiled.

## 0.1.5

- Additive: `seal_mandate` and `check_mandate_seal`.

## 0.1.4

- Fix (pulse#774 SL-01): the default PIN hook (before `set_hooks`) now refuses (`pin_unavailable`) instead of answering "no PIN is set", so a process without a PIN service never replaces an owner key on possession alone; every `pin_is_set` caller already refuses or goes to the PIN or signature path on an error.
- Additive (pulse#774 WL-01): `set_cli_command(name)`, the host's command-line name; the "not enrolled" refusals say "run `{name} admin enrol` here" when it is set.
- The "switched off here" refusals and the macOS keychain partition refusal name the host's product name (`rightkit_app_host::host().product_name()`) instead of "the app".

## 0.1.3

- Additive: the `phone_challenge` module (public from this change). Version bump for the Pulse pins and for the dependants that now require 0.1.3 (`rightkit-remote-gateway` 0.1.4, `rightkit-web-session` 0.1.2, `rightkit-device-link-core`). Not compiled.

## Unreleased

- Additive (RK-5): the owner-key side of the `rightkit-approvals` execution re-check. `approval_sig::DecisionEvidence` keeps a signed approval decision (`of`, `to_value`, `from_value`) and `approval_sig::OwnerKeyAuthority { evidence, domain }` implements `rightkit_approvals::authority::Authority`: it re-verifies the kept signature against the approver keys enrolled now, without spending a nonce, and refuses a revoked, development or unproven key and a record whose display digest is not the one signed. No version bump; the wire format is unchanged. The paired-device half (owner-paired, never guest) is the host's `Authority`, from the pairing registry.

## 0.1.2 (unpublished)

- Breaking: `redact` moved to the gateway core, `rightkit-agent-gateway` 0.3.0 (`rightkit_agent_gateway::redact`, unchanged), next to MailRight's leak check: one redaction module for the gateways. Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-platform-redraw.md. `rightkit-remote-gateway` re-exports it under its old path.

- `Refusal` and `Result` are now the `rightkit-approvals` 0.2.0 core's, re-exported here under the same paths (same fields, same methods): one refusal type for every approval path. Decision 3 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Approvals") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/approvals-core-design.md.
- New `approval_sig::SignedApproval`: a signed approval as the core's `Proof` (the enrolled key signed kind `approve` for the record's own id and client and for the display digest the owner was shown). `rightkit-remote-gateway` decides with it.
- No behaviour change; the signed wire format (`pulse.approval.v1` lines) is unchanged.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from Pulse (pulse-core remote approval_sig, redact, audit, protected_guard).
