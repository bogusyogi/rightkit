# Changelog

## 0.2.5

- `rightkit-fs` with the tree's one feature list (`fs`, `lock`, `json`, `digest`, `transaction`, `app-dirs`). Not compiled.

## 0.2.4

Written, not compiled, not installed, no journey run. Additive: no existing type, field, function or wire form changes. Package APR-2 of the Prana plan.

- Payment (`mandate`): `SPEND_KIND` and `is_spend`; `Route` (`Here`, `Forward`, `Wait`) and `Mandate::route` (only the executor computer spends against a mandate); `Payment` (`Reserved`, `Refused`, `Forward`, `Wait`); `reserve_payment` (executor test, owner signature, verdict and reservation in one step, written to the executor's `MandateStore` before the payment runs; a repeat of the same effect key takes nothing twice), `settle_payment` and `release_payment`; `MandateStore` and `MemoryMandates`.
- Class check (`authority`): `recheck_class` and `begin_class` add the class of the effect: for send, publish, delete and spend the approval must be one act's, whatever the record holds, and a record filed for one class is refused (`Error::Different`) for an effect of another. `recheck` and `begin` are unchanged.
- `rules::check_answer_for`: `check_answer` with the kind and class, so a scope-wide answer is refused for a spend kind as well.

## 0.2.3

Written, not compiled, not installed, no journey run. Additive: no type, field, function or wire form changes, so every crate that depends on `0.2` keeps building. Package APR-1 of the Prana plan, binding delta C02, C15, C18.

- The four answers (`model`, `rules`): `Answer` (`Once`, `Conversation`, `Always`, `Deny`) with `Answer::grant` mapping onto `Grant::Once`, `Idle`, `Open` (deny gives none) and `AnswerTerms` for the two timed lengths; `Grant::is_scope_wide` and `Grant::answer`. `Class` (`Send`, `Publish`, `Delete`, `Class::PROTECTED`, `Class::of_kind`): a scope-wide answer for these classes is refused (`approval_scope_class`). `rules::answer` decides with an answer, `rules::check_answer` checks one beforehand, `rules::session_for` never finds a scope-wide grant for a protected class. `rules::decide` and `rules::session` are unchanged.
- Mandate (`mandate`, new): `Mandate` (words, action, target, currency, per-act limit, cumulative limit, `Period`, executor computer, expiry, revision, signature set by the signer), `Mandate::validate`, `digest`, `binding`, `request` (kind `mandate`, through the same card), `preview` and `check` (`Verdict::{Allowed, Exceeds, Mismatch}`; action, currency, target, executor, expiry and period are compared in code). `MandateLedger` with `reserve` (keyed by the effect key; a repeat takes nothing twice), `settle`, `release` and `spent_minor`: for the executor computer's journal only.
- Rule preview (`model`): `RulePreview` and `Example`: the words, the compiled rule and allow, ask and deny examples at the boundary values, with a digest and a binding bound to its revision (`RulePreview::check`, `digest`, `binding`).
- Left to the host: signing and verifying the mandate (`rightkit-owner-approvals`), the journal that stores the ledger, forwarding a payment to the executor, reading the outside service for a payment of unknown outcome, the switch, the card.

## 0.2.2

- `authority`: the execution re-check (`recheck`, `begin`, `Approver`, `Authority`, `Rechecked`), published (it landed after 0.2.1 shipped).

## 0.2.1

- Fix (`FileStore`): two moves out of the same state could both succeed. The rival check and the marker were separate steps, and an approval's `.approved` and a refusal's `.closed`, or a claim's `.claimed` and a revocation's `.closed`, were not rivals at all, so an approve and a deny of one request, or a claim and a revocation of one approval, both returned `true`. Every move out of a state now first creates that state's guard file with `create_new` (`<request>.json.from-pending`, `.from-approved`, `.from-claimed`, holding the move), and only its creator writes the descriptive marker after it; a reader follows a guard whose marker is not written yet, so a move cut short by a crash is still read as made. Records written by 0.2.0 read as before.

## 0.2.0

- Breaking: the crate is now the one approvals core every app uses. Decision 3 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Approvals") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/approvals-core-design.md.
- The model: `Request` (id, kind, scope, `Origin` {door, filer, client}, `Binding`, summary, display-only detail, created, deadline), `Record` (a request plus its `State`: pending, approved, denied, done, failed, expired; the `Grant` an approval gives: one act, idle session, until a time, until revoked; reason; result), `Change` (one move).
- The reference rule (Pulse's): an approval is bound to a digest of the exact arguments, the destination, the expiry and the revision (`Binding`, `Binding::check`, `Binding::digest`, `bind_of`, the length-prefixed SHA-256 that `rightkit-remote-gateway` used); a decision is bound to the display digest of what the decider was shown (`Request::display_digest`, with the app's own domain tag).
- The rules, once (`rules`): `file` (a repeat of a waiting request gets the same id; pending cap, overall or per client), `decide` (only a pending, unexpired request; proof and display digest checked; one compare-and-set), `take` (an approval is spent by one act for the same kind, scope, door, filer, destination, arguments and revision; with a proof a pending request is decided and used in one move), `session` (a live session grant, refreshed by use). Refusals: `Error` (typed) and `Refusal` (stable code; moved here from `rightkit-owner-approvals`, which re-exports it).
- The stores: the `Store` trait (insert, get, pending, approved, an atomic `transition`, touch), `MemoryStore` (Pulse's in-memory queue, with `Retention` caps) and `FileStore` (feature `file`, on by default: GenRight's file layout, one owner-only file per request and a `create_new` marker per move). MailRight's SQL store implements the trait in `rightkit-agent-gateway` (it needs `rusqlite` and the app's table, which the core should not pull).
- The proof: the `Proof` trait. Its implementations live with their key material: the launch-secret token in `rightkit-media-gen-approvals`, the signed approver key in `rightkit-owner-approvals` (`approval_sig::SignedApproval`).
- Moved out: everything GenRight-specific (the `studio.approvals.*` and `studio.blender.spec.*` commands, `arm`, `gate`, `issue`, `consume`, `register_kind`, `eyes`, the `blender_finish` kind and the `rightkit-media-gen`, `rightkit-daemon`, `rightkit-child-process`, `rightkit-contracts` and `time` dependencies) is now `rightkit-media-gen-approvals` 0.1.0, built on this core, with the same paths under `rightkit_media_gen_approvals::`.
- No product names, wire tags or command names in this crate.
- Folded in from `rightkit-daemon`'s `approval` module (`ApprovalCoordinator`, deleted there in 0.8.0; no crate, recipe or app used it), as app-neutral rules: `State::Claimed` and `rules::claim` (every check of `take`, but the record is claimed, not done; one claimant wins), `rules::settle` with `rules::Outcome` (`Done`; `Failed`, reason `failed`; `Unknown`, reason `unknown_outcome`; `Error::Unclaimed` when nothing is claimed), `rules::recover` (settles claims nobody settled, after a crash or past a timeout, as the app's reconciler answers, else as unknown; never retried), `rules::revoke` and `rules::revoke_where` (a pending or approved request withdrawn before use: `Denied` with the app's reason, no proof), and audit before effect as a store wrapper (`Audit`, `Audited`: the row is durable before each filing and move; a failed append changes nothing). `Store` gains the required `claimed()`; `MemoryStore` never drops a claimed record, `FileStore` writes a `.claimed` marker that excludes `.used` and `.closed` until it is settled. Dropped as app policy or already covered: the per-revision decision binding (the display digest and the pending compare-and-set), the cross-request nonce ledger (a `Proof` spends its own nonce), principals with account scope and named approvers (the `Proof`), per-action lifetimes and required fields, detail redaction. See the design note, "Daemon approval workflow folded in".

## Unreleased

- Additive (RK-5, blueprint AG-4 and AG-6, rule 7): the exact-effect binding and the authority re-check at execution. No version bump.
  - `args_digest` and `canonical_json`: a domain-tagged SHA-256 of the canonical text of JSON arguments (keys sorted at every depth, no whitespace), for `Binding::args`; `Binding::of_effect(args, destination, expires_ms, revision)` builds the whole binding. A draft's recipient, subject or body changing changes the digest.
  - `authority` (`recheck`, `begin`, `void_changed`; `Authority`, `Approver`, `Rechecked`): the host calls `recheck` immediately before it runs the effect, or `begin`, which then claims the approval in the same call. It re-checks that the record is still approved, given for this kind, scope, door and filer, bound to the same arguments digest, destination and revision (any difference voids the approval for good: denied, reason `binding_changed`), carries an arguments digest and an expiry, is a one-act grant (`Grant::Once`; a session grant never approves one exact effect), is unexpired, that the host's `Authority` re-verifies the signature against the keys enrolled now (a revoked key fails), and that the approver is the owner: an owner key, or a paired device that is active, owner-paired and not a guest (`Approver::is_owner`). Any doubt refuses; there is no setting that skips a step. No new `Error` variant: the authority's refusal and `approver_not_owner` come as `Error::Proof`.
  - End-to-end test `tests/exact_effect_e2e.rs` (not run: written without a build).
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from GenRight (`genright-studio` approvals.rs).
- `eyes`: the human-eyes gate (`studio.eyes.*`: status, request, approve, reject, rework, list_pending, export_check; `gate_state`, `ensure_exportable`, `review_gate` on `rightkit-contracts`' `eyes_gate`), moved from `genright-studio` `eyes.rs`. `eyes` is a built-in approval kind.
