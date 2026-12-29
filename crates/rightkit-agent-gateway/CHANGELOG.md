# Changelog

## 0.5.0

- The registry converts grants from rightkit-agent-tools 0.5. Keep grant types from that line together.

## 0.4.1 (unpublished)

- Security, not compiled: `redact` also masks what `rightkit_logs::secrets` finds (named values from 8 characters).
- Additive, moved from a host, not compiled: `Origin::of_caller`.
- Security, additive: `redact::sign_in_codes` finds the sign-in codes of a mail and `redact::mask_values` masks them in each part of it, with every other secret; `redact::SecretScan` looks for a secret in a text that comes in pieces. Not compiled.
- Security, additive: `redact::redact_window` masks a part of a text with what stands around it in view; `redact::secrets`, `redact::mask`, `redact::visible`, `redact::into_text` and `redact::CONTEXT` for several parts of one text. `redact` keeps its form; it now also masks the key lines before a PEM END marker whose BEGIN was cut off, looks for a PEM block's end over at most 64 KiB, and finds ASCII secrets in text that holds NUL bytes, as UTF-16 does. Written, not run.

## 0.4.0

- Breaking (Grants decision, 7 December 2026, bogusyogi/rightkit#2126 step 2): an agent's level, scopes, tools and enabled skills are views of its grant in `rightkit-agent-tools` 0.4.8, the one grant record. This crate keeps pairing, keys and transport only; the public functions keep their signatures. `create_agent` writes the `agents` row without a `profile` and creates the grant at `Level::LOWEST`; `set_profile`, `set_scopes`, `set_tools`, `enable_skill` and `disable_skill` write through to the grant; `revoke` also revokes the grant; `get_agent`, `list_agents`, `verify_key`, `tools_of` and `skills_of` read it. **A host runs `registry::migrate_to_grants::<Level>(conn)` once at start-up, after its own schema**: it creates the grant tables (`GRANTS_SCHEMA`), moves each agent's `profile`, `agent_accounts`, `agent_tools` and `agent_skills` rows into its grant with their times, then drops those tables and the `agents.profile` column (`GrantMigration` reports what it did). It skips agents that already have a grant, so it is safe to run every start and after an interrupted run.
- Deprecated: `registry::AGENT_TOOLS_DDL` and `registry::AGENT_SKILLS_DDL` (the migration moves and drops those tables).
- The gate's refusal codes are unchanged. Tests: the migration keeps every agent's level, scopes, times, tools and skills and is idempotent; the setters write through to the grant; a fresh host needs no old tables.

## 0.3.3

- Additive, Breaking: none.
- Added (TGW-2): `gate::allow_skill_tool` and `access::admit_skill_tool` (a skill's step must pass the agent's own tool list first, then the skill's pinned list; a skill only narrows). `access::ExposedTools::runs_elsewhere` (default false) and `Admitted::runs_elsewhere`. `registry::AGENT_SKILLS_DDL`, `enable_skill`, `disable_skill`, `skills_of` and `EnabledSkill`: the skill version and digest enabled per agent; a row adds no tool.
- Written, not compiled.

## 0.3.2

- Additive, Breaking: none.
- Added (feature `sql`): `registry::isolation_of` (an agent's own relative file, process and memory names, derived from its id), `registry::AGENT_TOOLS_DDL`, `registry::set_tools` and `registry::tools_of` (the tools an agent may use; no row means none), and `access::ExposedTools` with `access::admit_tool`, the tool-table form of gate steps 3 to 5 over the reviewed exposure table of `rightkit-agent-tools`. A held-back tool answers `unknown_method`; a tool off the agent's list answers `scope_not_allowed`.
- Written, not compiled.

## 0.3.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.3.0 requires 0.4.7. The 0.3.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.3.0 (unpublished)

- Wire compatibility for one release: `pairing::AgentView` serializes `scopes` and also its 0.2 name `accounts` (same value), and `pairing::AuditView` serializes `scope` and also `account_id`. Both now implement `Deserialize` and accept either name or both (the new name wins), so MailRight's agents settings and any reader of the 0.2 field names keep working. The old names go in the next breaking release.
- Tests build with `rightkit-db/bundled` as a dev-dependency: without `rightkit-mail` in the graph nothing else selected a SQLite provider, so the Windows test link failed (`LNK1181: sqlite3.lib`). The library still leaves the provider to the host.

- Breaking: the package is now the gateway core, with no product verbs. Taken on the recommended option of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/reports/family-agent-platform.md, "rightkit-agent-gateway"), pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-platform-redraw.md.
- The mail verbs that versions 0.1 and 0.2 held (drafts, send, forward, delete, label, attachments, the mail approval policy and the `GatewayHost` seam) moved unchanged to the new crate `rightkit-mail-gateway` 0.1.0, which runs on this core.
- Kept here, generalised: the agent registry (`registry`: `Agent<P>` and `Verified<P>` over any `gate::Level`; `accounts` is `scopes`, `set_accounts` is `set_scopes`), pairing (`pairing`, generic over the level; `AgentView.scopes`, `AuditView.scope`), the connection seam (`access`), the SQL audit (`audit::SqlAudit`, `audit::page`; `Entry.account_id` is `Entry.scope`, plus `origin` and `fields`), `registry::invisible_or_control`. All under feature `sql` (default).
- New: `gate` (the ordered checks `lookup`, `allow_level`, `allow_scope`, `allow_door` over a static `Method` table; `Denied` with stable codes; `conclude` writes one audit row per call, `Logging::Required` or `Logging::BestEffort`), `audit::AuditSink` (a sink trait for a table or a log file), `Origin` (the door, from `rightkit-remote-gateway`), `content` (the untrusted wrapper with the source as a parameter, `Budget`, and `stamped` for Pulse's unverified-sender line).
- `redact` is one module: the secret masking that was `rightkit-owner-approvals::redact` (moved unchanged) plus MailRight's leak check (`find_secret`, `text_has_secret`, `assert_clean`, unchanged markers) that was this crate's `redact`.

## 0.2.0 (unpublished)

- MailRight's mail gateway; see `rightkit-mail-gateway`'s CHANGELOG for its history.
