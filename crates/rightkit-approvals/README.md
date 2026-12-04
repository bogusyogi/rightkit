# rightkit-approvals

One approvals core for every app. An agent, a tool or a job asks; the user decides in the app; the act
runs once. The record and the rules live here once; apps differ only in where records are stored and how
the decider is proven.

* **Model.** `Request` (id, kind, scope, `Origin` {door, filer, client}, `Binding`, summary, display-only
  detail, created, deadline) and `Record` (the request, its `State`: pending, approved, claimed, denied,
  done, failed, expired; the `Grant` an approval gives; a reason code; a result).
* **Binding (the reference rule).** An approval is bound to a digest of the exact arguments, the
  destination, the expiry and the revision (`Binding`, `bind_of`: length-prefixed SHA-256). The act about
  to run presents its binding and must match (`Binding::check`). A decision is bound to the display
  digest of what the decider was shown (`Request::display_digest`, under the app's own domain tag).
* **Execution re-check** (`authority`). Immediately before an effect runs the host calls `recheck` (or
  `begin`, which also claims): still approved and unexpired, exact binding (a changed draft voids the
  approval, reason `binding_changed`), the host's `Authority` re-verifies the signature against keys
  enrolled now, and the approver is the owner (an owner key, or an owner-paired, active, non-guest
  paired device). `args_digest` and `Binding::of_effect` build the binding for JSON arguments.
* **Rules** (`rules`): `file` (repeat of a waiting request gets the same id; pending cap), `decide` (only
  a pending, unexpired request; proof and display digest checked; one compare-and-set), `take` (spent by
  one act for the same kind, scope, door, filer, destination, arguments and revision; with a proof a
  pending request is decided and used in one move), `session` (a live session grant, refreshed by use),
  `claim`, `settle` and `recover` (an act whose outcome is known only after it ran claims the approval,
  one claimant wins, and settles it done or failed; a claim nobody settles is settled after a crash or
  timeout as the app's reconciler says, else as `unknown_outcome`; never retried), `revoke` and
  `revoke_where` (a pending or approved request withdrawn before use).
* **Four answers.** `Answer` (once, this conversation, always here, deny) maps onto `Grant` (`Once`,
  `Idle`, `Open`); `rules::answer` decides with one. A conversation-wide or standing answer is refused for
  `Class::PROTECTED` (send, publish, delete).
* **Mandate** (`mandate`). A standing instruction to pay: per-act limit, cumulative limit over a `Period`,
  one executor computer, expiry, signature (signed in `rightkit-owner-approvals`). `Mandate::check` answers
  allowed, exceeds or mismatch; `MandateLedger` reserves budget before a payment and settles after, by effect
  key, in the executor's journal only. `RulePreview` holds the allow, ask and deny examples shown at
  confirmation.
* **Audit before effect.** `Audited` wraps any store so the app's `Audit` row is durable before every
  filing and every move; a failed append changes nothing.
* **Stores.** The `Store` trait (atomic `transition`), `MemoryStore` (nothing on disk approves; a restart
  forgets) and `FileStore` (feature `file`, default: one owner-only file per request, a `create_new`
  marker per move). An app's database implements the trait (MailRight's SQL store does, in
  `rightkit-agent-gateway`).
* **Proof.** The `Proof` trait: a launch-secret token (`rightkit-media-gen-approvals`), a signed approver
  key (`rightkit-owner-approvals`, `approval_sig::SignedApproval`), the engine-checked PIN. A decision
  made by a call from the app's own window needs none.

Who uses it: Pulse's remote-tool queue (`rightkit-remote-gateway`, `MemoryStore`), GenRight's draft and
delivery approvals (`rightkit-media-gen-approvals`, `FileStore`), MailRight's send, forward, delete and
attach approvals (`rightkit-agent-gateway`, SQL). Pulse's `ApprovalBinding` (`rightkit-agent-engine`)
converts to the core `Binding`; CodeRight's payload digest (`rightkit-agent-policy`) is `bind_of`. The
claim-and-settle workflow of `rightkit-daemon`'s former `approval` module is folded in here.

Design note: `docs/audits/2026-11-11-shape-matrix/reports/approvals-core-design.md`. Version 0.1.0 of
this crate was GenRight's approvals; they are now `rightkit-media-gen-approvals`.
