# Changelog

## 0.1.7

Closes the gaps against the pre-port Pulse code (bogusyogi/pulse#774).

- Fixed (RG-01, RG-02): every refusal and prompt that said "the app" now names the host product, read at run time from `rightkit_app_host::host().product_name()` (`RightKit` until a host is installed): "turned off in <product> Settings (remoteTools)", "enter your <product> PIN", "<product>'s state folder is not available", "<product>'s chat store", the screen, document, terminal, secure-box and approval texts. The ChatGPT gateway sender reads "ChatGPT via <product> gateway (unverified)" (plain ASCII, at most 54 characters) and its stamp "relayed by <product>'s ChatGPT gateway". `gptchat::STAMP` (a constant) is now the function `gptchat::stamp()`. The unlock text that names the command line reads it from the chat bridge's brand instead of a fixed name.
- Fixed (RG-03): a relocated folder is protected from remote reads again. The host names the environment variables that hold such folders in the new `GatewayConfig::protected_folder_env_vars` (empty by default); the crate spells none itself, so a release binary carries only what the host chose. A host that builds `GatewayConfig` field by field must add the field.
- Fixed (AU-01): every Activity line carries `event_id` (a random UUID) again, including the saved-login and saved-card steps; the hub's Activity page keys rows by it. `audit::record_secret` is now this crate's own function (same signature and limits as `rightkit-owner-approvals`) and no longer a re-export.
- Fixed (SC-01): the macOS accessibility and automation permission descriptions name the engine program again ("to the engine (`pulse-engine`), not to the notch"), read from `GatewayConfig::engine_executable`.
- Fixed (SL-02): `settings::hard_floor` protects every app until the host has installed its `GatewayConfig` (new `config::is_configured`), so an unconfigured process launches and controls nothing. A configured host is unchanged.
- Changed: requires `rightkit-owner-approvals` 0.1.4 (the PIN service refusal defaults), so 0.1.7 cannot resolve to the older hooks.

## 0.1.6

- Fixed: the confinement deny list no longer reads `MEMBRANE_STATE_ROOT`. A release Membrane ignores that override (compiled out of its release build), and the name is a release-switch S4 selector the gate refuses in release binaries (Pulse win package scan, 2026-11-26). Membrane's own data folder (`AppDirs`, Orthic Labs/Membrane) stays protected.

## 0.1.5

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.1.4

- Dependencies added: `rightkit-google-apis` 0.2.3, `rightkit-google-identity` 0.3.0 (for the `google` and `google_write` modules), `rightkit-time` 0.1.5. `rightkit-owner-approvals` requirement 0.1.3. `ring` removed (no source used it). Not added: `rightkit-web-session`, which the `web_read` module needs for `clean_site`; it would close a cycle, because `rightkit-web-session` already depends on this crate. Not compiled.

## 0.1.3 (unpublished)

- Runs on the gateway core `rightkit-agent-gateway` 0.3.0 (without its `sql` feature). Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-platform-redraw.md. `Origin` is the core's (re-exported, same variants and words); `redact` is the core's (re-exported; it moved there from `rightkit-owner-approvals`, unchanged); the read-only door check is the core's `gate::allow_door` (code `read_only_tool` unchanged); the activity row goes through the core's `audit::AuditSink` (`audit::ActivityFile`, same JSON line) and `gate::conclude(Logging::BestEffort)`; the unverified-sender stamp is the core's `content::stamped` (same text). `audit::record` and `audit::record_args` return the sink's `Result` (always `Ok`: best effort). Deleted as duplicates: the local `Origin` enum and the hand-built activity line.

- The approval queue (`approvals`) runs on the `rightkit-approvals` 0.2.0 core instead of its own copy. Decision 3 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Approvals") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/approvals-core-design.md. Deleted as duplicates: the `Held` request, decision and used-id lists, `prune_held`, the dedupe, cap, decide, take and session-lookup code, and `bind_of` (now the core's, re-exported here). The engine's record is the core's `MemoryStore`; filing, deciding and using go through `rules::file`, `rules::decide` (with `approval_sig::SignedApproval` as the proof for `method: "sig"`) and `rules::take`; session grants through `rules::session`. `request_digest` is the core's `Request::display_digest` under the `pulse.approval.request.v1` tag, byte for byte the same digest.
- Public API unchanged. Rules unchanged: ten-minute act validity after the decision, ten-minute pending life, thirty-minute session idle, thirty-day standing idle, unlock until its time or its chat, sixteen pending at most, refusals visible five minutes, 256 used ids remembered; the same refusal codes.
- Request ids are now 32 hex characters from the OS random source (were 16, with a clock fallback). If the random source fails, no request is filed (`approval_entropy`).

## 0.1.2 (unpublished)

- rightkit#1483: sysinfo 0.40 and rightkit-system-monitor 0.2.0. `System::new()` and `process_sampler::with_processes` now return `Result`; where the OS gives no process table: listings are empty, `procs.list` refuses with `unavailable`, an action-time identity check finds nothing to act on, and a process that cannot be shown gone counts as alive.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from Pulse (pulse-core remote/*). No test-mode feature: no `RIGHTKIT_CLAUDE_BIN`/`PATH` Claude lookup, no settings-from-file override.
