# Changelog

## 0.4.0

- The public registry and access methods now use rightkit-agent-gateway 0.5 types.

## 0.3.0
- **Breaking:** `DraftFailure::Unimplemented` (reason `internal`) is what the default `forward`, `modify` and `fetch_attachment` return, instead of `no_credentials`. Not compiled.

- Fixed, not compiled: a mail that has left is never reported as failed because its record could not be written; an exported attachment gets its name only after the scan; without a host no raw markup reaches an agent; `store_failed` is reported by that name.
- **Security:** pairing an agent with an account the app does not have is refused again, before anything is created, and `registry::set_accounts` refuses to add one. The rule was a foreign key of the `agent_accounts` table and went when accounts became grants in 0.2.0; such a grant would have opened the mailbox to the agent once the account was connected.
- **Security:** `attach_file` refuses a network or device path in every slash form. `\/server\share` and `/\server\share` passed, and Windows opens both as a network path, which could offer the user's login to that server when the approval card was made. On Windows only a plain drive path (`C:\...`) is accepted.

## 0.2.0

- Breaking: on `rightkit-agent-gateway` 0.4.0 (bogusyogi/rightkit#2126). An agent's profile and accounts are views of its grant in `rightkit-agent-tools`. Added `registry::migrate_to_grants(conn)` and `GrantMigration`: the host (MailRight) runs it once at start-up, after the mail store's schema, before any agent call. The registry functions keep their signatures.

## 0.1.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.1.0 requires 0.4.7. The 0.1.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.1.0 (unpublished)

- New crate: MailRight's mail verbs, moved unchanged from `rightkit-agent-gateway` 0.2.0 when that name became the gateway core (`rightkit-agent-gateway` 0.3.0). Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-platform-redraw.md.
- Runs on the core: `registry` and `pairing` are the core's at this crate's `Profile` levels (`Profile` implements `gate::Level`); the gate's method, profile and account checks are the core's `lookup`, `allow_level` and `allow_scope` over a `Method` table, with the same wire codes (`gate::Denied` maps to `AgentError`); the audit row is the core's `audit::record` and `gate::conclude(Logging::Required)`; `access`, `audit` and `redact` are re-exported from the core; `content` wraps through the core's wrapper; `draft::invisible_or_control` is the core's.
- Deleted as duplicates of the core: `registry.rs`, `pairing.rs`, `audit.rs`, `access.rs`, `redact.rs` and the wrapper half of `content.rs` (now thin wrappers or re-exports).
- Renamed, wire-visible: `Agent.accounts` is `Agent.scopes`; the Settings views are the core's (`AgentView.scopes` instead of `accounts`, `AuditView.scope` instead of `account_id`); `audit::Entry.account_id` is `scope`. Agent wire codes and messages are unchanged.

## Earlier versions, as `rightkit-agent-gateway`

## 0.2.0 (unpublished)

- Breaking: approvals use the `rightkit-approvals` 0.2.0 core's record and rules instead of their own copy. Decision 3 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Approvals") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/approvals-core-design.md.
- `approval_store::Approval` is now the core's `Record` (a type alias); `MailApproval` reads it in this crate's words (`agent_id()`, `account_id()`, `draft_id()`, `kind()`, `status()`, `created_at()`, `expires_at()`); `result_id` is `result`. The table is unchanged: `SqlStore` implements the core `Store` trait over `agent_approvals` (kept here rather than as a feature of the core because it needs `rusqlite` through `rightkit-db` and this app's table).
- Deleted as duplicates: the status-string state machine (`finish`, `claim_approve`, `insert_pending`, `get`, `list_pending`, `count_pending`, the free `sweep`). The claim is the core's `rules::decide` (one guarded UPDATE, unexpired and from this run); creating a request is `rules::file` with the per-agent pending cap; status moves are `SqlStore::move_row`. Kept here as mail policy: the send and delete windows, the decline cooldown, `live_for_draft`, the drafts and attach-path tables.
- Behaviour unchanged, except new approval ids are 32 hex characters (were 22 base64url characters).
- `SqlStore` implements the core's new `Store::claimed` (none) and refuses a move to or from the core's `State::Claimed` (`move_row`): the table has no claimed status; its `approved` row is the send in flight, settled by `sweep`.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from MailRight (src-tauri agent: access, approval flow, attachments, audit, content, drafts, export, forward, gate, import, mutate, outcome, pairing, read handlers, registry, send requests).
