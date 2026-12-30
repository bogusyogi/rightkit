# Changelog

## 0.4.3

- A small change to the vendor MCP pipe.
- Carried from CodeRight's harness comparison (branch `ooga` of bogusyogi/coderight). Not compiled.

## 0.4.2

- The event model, protocol clients, CLI discovery and driver host core moved to the new `rightkit-agent-driver-host` crate and are re-exported under their existing paths; features are unchanged. Not compiled.
- Requires `rightkit-agent-coding-tools` 0.4.

## 0.4.1 (unpublished)

- Fixed: for a Claude session `ApprovalResolved` could arrive after the result of the turn it unblocked. It now comes before anything the CLI answers.
- **Breaking:** `RecoveryError` gains a `StorageUnavailable` variant (code `storage_unavailable`, constructor `RecoveryError::storage_unavailable`) for a busy or failed storage read, which was reported as a stale generation. Not compiled.
- `CliDelegationPolicy::unapplied_fields` names the configured fields resolution does not apply yet (`roleRoutes`, `maxParallelPerProvider`). Not compiled.
- Fixed (not compiled): an attestation address with a `|` inside one of its fields no longer equals another input's address. Addresses for inputs without `|` are unchanged. Not compiled.
- Changed (not compiled): a `CliProviderId` read from data is refused unless it is 1-64 ASCII letters, digits, `-`, `_` or `.`; unknown but well-formed ids still load. Not compiled.
- **Breaking:** `RejectedHintReason` has a new variant `NotInRegistry`; an unregistered provider reports it instead of `NotInAllowedSet`. Not compiled.

- Security (not compiled): a profile label is checked when a profile is read; only an `allow_*` answer approves; a Claude tool rule cannot be an option of the program.
- Security (not compiled): a Claude launch passes `--setting-sources ""` unless the host names sources, and the delegation policy refuses a launch without it. The CLI's default loads the project's own settings, hooks included. A host that relied on the user's own Claude settings must now name the source (`setting_sources: ["user"]`).

- Fixed (not compiled): the text of a file attached to an ACP prompt is passed to the agent; only its address was.

- Security: the approval pipe's name and key come from the system's random source, not the time-based id generator. Not compiled.
- `vendor_mcp_pipe` also works on macOS and Linux (a Unix socket in a folder only this user can enter), and reads its variable names from the host's prefix (default `RIGHTKIT`, as before). `VendorMcpHandler::pipe_app` names the Windows pipe (default `coderight`, as before). Moved from `rightkit-agent-server`, which now uses it. Not compiled.

- Fixed (not compiled): a session title with a line break or control character is refused by `session_control_frame` as it is by `rename_session`; both use one title check. Not compiled.
- Changed (not compiled): forking a Claude session streams the copy to the new file, and listing sessions re-reads only the transcripts that changed. Not compiled.
- Changed (not compiled): an Antigravity turn registers the host's MCP server once per process instead of probing `agy mcp list` on every turn. Not compiled.
- Changed (not compiled): a probe's stdout is kept up to 4 MiB and the rest is drained, as stderr already was. Not compiled.
- Fixed (not compiled): a damaged or old-schema Claude harness binding record is skipped, so the other bindings still list. Not compiled.
- Fixed (not compiled): a locked Claude launch refuses any extra value after `--allowedTools` or `--tools`, not only the first. Not compiled.
- Fixed (not compiled): a Claude assistant line's tool calls are read with the same fail-closed parser as the stream. Not compiled.
- Changed (not compiled): a vendor stdout frame is capped at 64 MiB; a longer line is a `cli_process_frame_too_large` error. Not compiled.
- Fixed (not compiled): a transcript line that is not UTF-8 is counted in `skipped_lines`, and the rest of the file still counts. Not compiled.
- Fixed (not compiled): interrupting a child native agent returns `not_supported` instead of reporting success. Not compiled.
- Fixed (not compiled): the login credential check matches a prefix only at the start of a token, and redaction removes every prefix. Not compiled.
- Fixed (not compiled): the commandcode `models` probe is bounded by the same budget as the other probes. Not compiled.
- A child agent's model-emitted provider hint is refused when permit_model_provider_hints is off, as it already is for root agents. Not compiled.
- The Claude MCP helper token is no longer placed in the Claude process argument list. Not compiled.
- Cline reports signed out unless its auth status shows a signed-in account. Not compiled.
- A CLI agent session stays usable after a turn that was dropped before it ended. Not compiled.
- A Codex resume request now reopens the existing thread instead of starting a new one. Not compiled.
- The agy host MCP entry is re-pointed when an existing entry launches a different executable. Not compiled.
- Agy turns cap token counts at the 32-bit maximum instead of wrapping. Not compiled.

## 0.4.0

- rk#2407: a Claude reply's `redacted_thinking` and server tool blocks were dropped, and a line holding only one reached the host as an empty reply. Redacted thinking is now a thinking event with no text, and server or MCP connector calls and their results are tool calls and tool results (the encrypted fields left out). Not compiled.
- rk#2407: text on the same Claude line as a server or connector tool call was lost; it now also arrives as the completed reply (from `parse_claude_stream_events` and the Claude harness; the CLI adapter and stream transport, which take one event per line, give the reply where the only calls are server or connector calls). Not compiled.
- rk#2407: a connector call showed only the bare tool name, so two servers' tools looked alike; it is now named `mcp__<server>__<tool>`. Not compiled.
- Breaking: `AgentEvent::SessionInit`, `ResultDetail`, `RateLimit` and `ApprovalRequested::details` hold their payload in a `Box`, so an event stays small. The serialized form is unchanged.
- rk#1292: `TaskBoard` reads Claude `TaskUpdate` `addBlockedBy` and `addBlocks`, and `status: deleted` removes the task and releases what it blocked (before, both were ignored and the task stayed ready). Test: `tests/idle_lanes.rs` (feature `claude`).
- rk#2408: `SessionControl::SetEffort` and `SetThinking` change effort and the thinking budget mid-session; `ClaudeExtras::thinking_display` passes `--thinking-display`; `InitializeResponse::model_efforts` and `SessionInit::effort` report what the model supports and what the session runs at.
- rk#2412: `SessionControl` / `SessionReply`, `ClaudeRootRuntime::control` and `take_control_reply`: settings read, plugin and skill reloads, file rewind (`ClaudeExtras::file_checkpointing`), stop and background tasks, cancel a queued message (`interrupt_cancelling_queued` drops all of them), rename.
- rk#2415: hooks as host callbacks (`ClaudeRootRuntime::set_hooks`, `hooks_value`, `parse_hook_callback`, `hook_reply_frame`).
- rk#2417: new module `claude_sessions`: list, info, read, rename and fork of saved Claude Code sessions.
- rk#2418: `ClaudeExtras` and `ClaudeLaunchExtras` gain `agents`, `agent`, `betas`, `sandbox`, `no_session_persistence`, `task_budget`, `debug` and `debug_file`.
- rk#2414: `ClaudeExtras::json_schema` and `ClaudeLaunchExtras::json_schema` pass `--json-schema`; `structured_output` is read into `ResultSummary` and `TurnCompletedWithUsage`; `TurnFailureReason::structured_output_retries_exhausted` names the retry failure.
- rk#2419: tool progress and summaries, subagent and background task reports, notifications, status and compaction detail reach the host as `SessionNotice`s; `tool_progress` and `tool_use_summary` are no longer skipped as housekeeping. `NormalizedEventKind::RateLimit` carries the overage, threshold, scope and credit fields in `details`.
- rk#2409: `system/api_retry`, `session_writes_lost`, `model_refusal_fallback` and `model_refusal_no_fallback` are typed (`AgentEvent::Notice`, `NormalizedEventKind::Notice`, `HarnessProgressKind::Notice`, `SessionNotice`).
- rk#2405: any end of a turn (interrupted, completed or failed) now clears the pending-interrupt flag in `ClaudeRootRuntime`.
- rk#2416: every user frame sent to Claude Code carries a `uuid` (minted when the caller gives none), so the `claude` feature now enables `rightkit-agent-engine-protocol`.
- rk#704: `discovery::probe_with` takes a `Command` customiser for its probe runs; `probe` is unchanged.
- rk#2402: a withdrawn approval (`control_cancel_request`) is reported (`AgentEvent::ApprovalWithdrawn`, `NormalizedEventKind::ApprovalWithdrawn`, `HarnessProgressKind::ApprovalWithdrawn`). `Session` drops the pending request, so it can no longer be approved.
- rk#2403: `keep_alive` is accepted and produces no event.
- rk#2404: telemetry `system` subtypes (and `task_*`) no longer fail closed when they carry a tool id or another payload key.
- rk#2405: `terminal_reason` `aborted_streaming` / `aborted_tools` marks a turn interrupted; the host event is `TurnInterrupted` even when `is_error` is set.
- rk#2408: `ClaudeExtras::effort`, `ClaudeExtras::max_thinking_tokens` and `set_max_thinking_tokens_frame`.
- rk#2410: `SessionInit` and `ClaudeSessionInit` carry `claude_code_version` and `api_key_source`. Breaks struct literals that name every field.
- rk#2418 (first slice): `ClaudeExtras::setting_sources`, `continue_session`, `plugin_dirs`.
- rk#2419 (worker slice): `RateLimitInfo` gains nine optional fields (breaks struct literals that name every field); notes checked against SDK 0.3.351.
- rk#2406: control requests other than `can_use_tool` get one answer: `elicitation` is declined, the rest get an error (`AgentEvent::UnhandledControlRequest`, `unhandled_control_reply`). `Session` and `ClaudeRootRuntime` send it.
- rk#2409 (slice 1): assistant `error` and the result's `stop_reason`, `terminal_reason` and `api_error_status` are read; `TurnFailed` states them in `reason`.
- rk#2407: thinking (live and finished) and tool arguments reach the host.
- rk#2411: approval requests carry `ApprovalDetails`; an allow can save permission updates (`Session::approve_with_updates`, `updatedPermissions` in the daemon answer). `auto` and `bypassPermissions` stay refused, also as suggested or returned updates.
- rk#2416: `UserContent`, `user_content_frame`, `Session::send_user_content`, `ClaudeRootRuntime::send_user_content`, with size limits.
- rk#2413: `ClaudeRootRuntime` sends `initialize` once per process and keeps account, models and commands.
- rk#2412 (groups 1 and 2): `ControlQuery` / `ControlAnswer`, `ClaudeRootRuntime::query` and `take_control_answer`: context usage, session cost, usage, models, MCP status, reconnect, toggle.
- Review fixes: subagent partial events arrive as `AgentEvent::SubagentStreamEvent` and are left out of the host's main turn; pending approvals are dropped (and denied) when a turn ends, and a withdrawal cannot be undone by a failed write; permission updates are rebuilt from known fields (`rebuild_permission_update`); a later good reply clears a reply error; the locked delegation launch refuses `--plugin-dir` and `--setting-sources` (`LaunchPolicyViolation::ForbiddenLaunchFlag`).
- `ClaudeLaunchExtras` passes `effort`, `max_thinking_tokens`, `setting_sources`, `continue_session` and `plugin_dirs` to the argv.
- Breaking: `TurnFailed` (`NormalizedEventKind`, `HarnessProgressKind`) has a `reason` field. New variants on `NormalizedEventKind` (`ApprovalWithdrawn`, `ThinkingDelta`, `ThinkingCompleted`, `ToolArgumentsDelta`, `AssistantError`), `HarnessProgressKind` (`ApprovalWithdrawn`, `ThinkingDelta`, `ThinkingCompleted`, `ToolArgumentsDelta`), `ControlKind::Query` and `AgentEvent`. New fields on `AgentEvent::ApprovalRequested` and `CanUseTool` / `ClaudePermissionRequest` (`details`), `ClaudePermissionDecision::Allow` (`updated_permissions`), `ResultSummary`, `InitializeResponse` (`commands`) and `ClaudeLaunchExtras`.
- Behaviour: a thinking-only assistant line yields `ThinkingCompleted`, not an empty `AssistantCompleted`; a `tool_use` block start on the partial stream yields `ToolArgumentsDelta`.
- Requires `rightkit-agent-coding-tools` 0.3.0.
- Requires `rightkit-agent-config` 0.2.0.
- Requires `rightkit-agent-engine-protocol` 0.5.0.

## 0.3.2 (unpublished)

- `signed_in_from_output` in the Cline and Grok providers returns the negated condition instead of an `if` guard around a bool literal (`clippy::needless_bool`). The result is the same for every input.

## 0.3.1

- Windows job best effort is never silent (rightkit#2108, rightkit#2149): uncapped vendor launches are counted and reported (`UncappedChildren`, `set_windows_suspended_launch`). Delegate capability reports (`delegate_capabilities`: `DelegateCapabilityReport`, `DelegateCapability`, `CapabilitySupport`, `DELEGATE_CAPABILITY_NAMES`) and registration lines for the CodeRight halves (DLG-3, #2025). Additive.
- Released because `main` carried these changes unpublished under the 0.3.0 version number, and `rightkit-agent-server` 0.3.4 uses them: its package verify against crates.io failed (qualify run 48271050836).

## 0.3.0

Breaking, with no call site in this repository: `driver_host::claude_harness::HarnessSpawner` and `ClaudeHarnessSupervisor` take CodeRight's `ChildSupervisor` design (below), so `ClaudeRootRuntime::open` takes the new spawner type; `driver_host::cli_runtime::account_identity::SubscriptionAccount` gains three public fields. `rightkit-agent-server`, the only dependent that uses `driver_host`, builds none of these and names no re-typed item. The `driver_host` module is now a superset of CodeRight's private crate `coderight-driver-host` for a host that sets the options below. Nothing here was compiled or run; the gate is the first compile.

Names and persisted formats (no "CodeRight" string literal in this crate; a host that never names itself gets exactly the 0.2.8 strings):
- New `driver_host::host_names`: `mcp_server_name`, `mcp_tool_scope`, `run_scoped_policy`, `denied_vendor_subprocess_env_vars`, `forbidden_byok_env_vars`, `disable_vendor_clis_env_name`, `internal_model_id_env_name`, `gateway_token_env_name`, `exclusive_gateway_label`, `host_probe_id`, `tool_ceiling_label`, `stderr_prefix`, `display_name`, `recovery_name`, `is_default_host`. Each reads `rightkit_agent_config::{env_prefix, host_slug, app_name, env_name}` when called, never in an earlier static. For the host `CODERIGHT` (`CodeRight`): MCP server and tool scope `coderight` / `mcp__coderight`, the run-scoped policy CodeRight's own text, `CODERIGHT_DISABLE_VENDOR_CLIS`, `CODERIGHT_INTERNAL_MODEL_ID`, `exclusive_coderight_gateway`, probe ids `pos.coderight_*` (the memory probe stays `pos.rightkit_memory`), tool ceiling `coderight_mcp`, stderr prefix `coderight-driver-host`.
- The environment denied to a vendor subprocess (`LaunchSpec::env_remove` of every launch, `harness_denied_env_vars`, the Cline, Cursor, Grok and Command Code adapters, `auth::forbidden_env_var_set`, `strip_forbidden_env`, the ambient-environment tripwires) is now the constant list plus the daemon token, gateway token and driver instance secret under the host's prefix, always keeping the `RIGHTKIT_` three. It never shrinks: a `CODERIGHT` host strips `CODERIGHT_DAEMON_TOKEN`, `CODERIGHT_GATEWAY_TOKEN` and `CODERIGHT_DRIVER_INSTANCE_SECRET` as well. The constants `RUN_SCOPED_POLICY`, `DENIED_VENDOR_SUBPROCESS_ENV_VARS`, `FORBIDDEN_BYOK_ENV_VARS`, `HOST_MCP_TOOL_SCOPE` and `HOST_MCP_SERVER_NAME` stay as the default host's values.
- `DriverBinding`, `ClaudeHarnessBindingRecord` and `HarnessProgressEvent` write the host session id under `hostSessionId` (default host) or `<host slug>SessionId` (`coderightSessionId`, which is what CodeRight's files and events carry), and read both keys, so an existing CodeRight record loads unchanged. A record that carries both keys with different values is refused when read (the error names both keys); equal values are accepted, and a record with neither key is refused as before. A named host's records serialise through a JSON value, so the order of their keys follows how `serde_json` is built (derived order with the renamed key last under `preserve_order`, alphabetical without it); nothing reads the order. The Rust field stays `host_session_id`.
- `HarnessIsolationMode::label` returns `exclusive_<host slug>_gateway` (the label stored in attestation rows and hashed into the attestation address). `profile::managed_profile_root` falls back to `rightkit_agent_config::state_dir_name()` instead of `.rightkit`. Messages that said `Agent` or `Host` name `host_names::display_name` / `recovery_name`; the executor's mismatch message no longer contains `CodeRight`.

Options (`driver_host::host_options`, once per process, each setter returns `false` when already set; default = 0.2.8 behaviour):
- `set_linked_profiles(true)`: linked Claude profiles (`account_identity::{AccountSource, claude_platform_of, user_home, is_default_claude_home, read_linked_claude_identity, DiscoveredFolder, discover_claude_folders, linked_profile_home}`, `SubscriptionAccount::{source, folder, platform}` serialised only with the option on); a launch under a linked or default Claude folder sets or removes `CLAUDE_CONFIG_DIR` as CodeRight does; the persistent harness pins `HOME` only for a profile under the managed root; the sandbox home is looked up as `CLAUDE_CONFIG_DIR` before `HOME`; the Claude adapter applies the account environment on launch.
- `set_windows_job_best_effort(true)`: a Windows vendor that cannot join the engine's process-limit job runs without that cap (logged). Default: the launch fails and the tree is ended.
- `set_ignore_sdk_housekeeping_messages(true)`: the eight Agent SDK messages that carry nothing a turn depends on are skipped instead of failing the stream.
- `set_built_in_providers(ids)`: only the listed built-in providers are offered by `built_in::{iter, spec_for, seed_registry}`, `built_in_provider_ids`, `profile_layouts` and `home_layout`, the subscription account list and the vendor login (`login_routes`). CodeRight chooses `["claude"]`. Without it all six are offered.

Behaviour that follows the tools crate's options (`rightkit_agent_coding_tools` 0.2.0): with `shell::set_anchor_children_to_parent` a vendor launch registers the parent-death signal (Linux), is spawned on the anchor thread and has its process group tied to the host; with `shell::set_strip_parent_claude_session_env` the Claude launch also removes the variables of a parent Claude Code session (`CLAUDE_HOST_SESSION_ENV`).

Changes for every host (fixes or stricter):
- `StdioProcessIo` owns the vendor tree through RightKit's `OwnedCommand` on Windows too, and an adapter-backed launch passes `launch.env` through the credential guard (a managed Claude profile never gets an API key or token beside it).
- `ClaudeHarnessSupervisor` is `rightkit_job_queue::ChildSupervisor` (new dependency `rightkit-job-queue` 0.6.2, feature `supervisor`): spawn through `OwnedCommand`, monotonic generations, stop-then-boot restart, a bounded idempotent stop that reports whether the child was reaped. `claude_harness::supervisor::stdio_harness_command` builds the vendor command for the spawner.
- `ClaudeHarnessSupervisor::restart` stops the old child first and boots the next generation only when that stop reaped it (or none was running); when the old process was not reaped it returns `Err` (`cli_process_shutdown`) and spawns nothing, as 0.2.8 did. `ClaudeHarnessSupervisor::new` now returns `Result<Self, HarnessError>` (its restart policy is built with a fallible constructor; nothing panics), and `ClaudeRootRuntime::open` propagates it.
- The first process generation is 1 (0.2.8 started at 0); the binding records it as `processGeneration` on every start and restart. A stored record with `processGeneration` 0 (or any other number) still loads: the field is a plain integer that is not validated on reopen, and the next start overwrites it with the new supervisor's generation.
- The default qualification suites are functions, `qualification::default_negative_probes` and `default_positive_probes`, that read the host's names when called; the statics `DEFAULT_NEGATIVE_PROBES` and `DEFAULT_POSITIVE_PROBES` stay as the default host's 0.2.8 value. The Cline, Cursor, Grok and Command Code suites and the vendor CLI detection snapshot are built per host naming, so a host that names itself after an earlier call gets its own names.
- A host that chose `set_linked_profiles` looks up the sandbox home from `CLAUDE_CONFIG_DIR` then `HOME` only (never `CODEX_HOME` or `COMMANDCODE_HOME`), as CodeRight does; with the option off the order is unchanged.
- `AuthenticatedCliExecutor::recover_agent` logs a failed provider shutdown after a session mismatch instead of discarding it (`tracing`, now enabled by the `driver_host` feature).
- Removed the dead `agy_harness::events::result_response_text` and `agy_harness::launch::mcp_server_json` (both only had a test-only caller) and an unused import in `providers/claude.rs`.

Requirements: `rightkit-agent-config` 0.1.6, `rightkit-child-process` 0.5.17, `rightkit-job-queue` 0.6.2 (new). Not ported: tests (CodeRight's eight, listed in the lead's report) and `coderight_driver_host::init_tool_conventions` (CodeRight's own `coderight-tool-host`).

## 0.2.8

- `Session::spawn_with_child` starts a session over any `SessionChild` (a host-confined child); `SessionChild` is implemented for `OwnedChild`; `Session::spawn_with` is unchanged.

## 0.2.7 (2026-11-16)

- Requires rightkit-mcp 0.10.0 and rightkit-agent-config 0.1.3. No behaviour change.

## 0.2.6

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.2.5 (unpublished)

- Requires `rightkit-agent-engine-protocol` 0.2.0, whose approval records carry the approvals core's `Binding` (mandatory digest) instead of an optional `payload_digest`. Decision 4 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Agent engine") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-engine-contract-design.md.

## 0.2.4

Wave 2 batch w2-01 (CodeRight port): issues #567, #571, #695, #706, #707, #1117, #1118, #1292.
Source-level only: nothing here was compiled or run; the gate is the first compile.

- Build fixes: `event.rs` imports `BTreeMap` and `rate_limit.rs` imports `RateLimitInfo`; `claude.rs` imports `Receiver` for `answer_can_use_tool`. These were missing at 0.2.3 (#571).
- Build fix: `vendor_mcp_pipe::VendorMcpPipe::start` takes a new `vendor_mcp_pipe::VendorMcpHandler` trait instead of the unnameable `rightkit_mcp::mcp_server::McpStdioServer`; the host implements the trait for its MCP server. Feature `agent_host` now enables `driver_host`, which `VendorMcpPipe::attach` needs for `LaunchSpec`.
- #567: `claude::ClaudeExtras` gains `mcp_config` (`--mcp-config`, refused when empty or starting with `-`), `strict_mcp_config` (`--strict-mcp-config`) and `account: Option<ClaudeAccount>`. `ClaudeAccount::{OAuthToken, ApiKey}` sets one credential variable and removes the other (`claude::launch_env`); `SessionConfig` applies it to Claude sessions. The credential is redacted in `Debug`. Empty credentials are refused by `build_args_with`.
- #571: `AgentEvent::ApprovalRequested` gains `tool_use_id`, `agent_id` and `blocked_path` (Claude `can_use_tool` fields, unverified wire placement; Codex sets `tool_use_id` from `itemId`). Breaking for exhaustive struct patterns; use `..`. `answer_can_use_tool` keeps the `Receiver` form; `answer_can_use_tool_async` (feature `driver_host` or `agent_host`) takes a `tokio::sync::oneshot::Receiver`. Both fail closed with `NO_ANSWER_MESSAGE` on no receiver, timeout or dropped sender.
- #695: `Session::spawn_with(config, launcher)` where `launcher: FnOnce(Command) -> io::Result<OwnedChild>` receives the prepared command and returns the started child, so a host can confine the CLI. `Session::spawn` delegates to it. An async twin is not included: #1117's acceptance is the `Session` surface with a sandbox launcher.
- #706: Claude frame builders (`user_turn_frame`, `interrupt_frame`, `permission_*_frame`, `initialize_frame`, `set_model_frame`, `set_permission_mode_frame`) return frames without a line break; the writer adds it. Breaking for callers that appended their own. `next_request_id_with(prefix, kind)` keeps a host's id shape. `try_parse_control_response` returns a `ParseError` for a missing `response`, `request_id`, or subtype, and for an unknown subtype; `parse_control_response` is unchanged. `ClaudeAccountIdentity` reads `account` or `accountInfo` and adds `subscription_type`, `token_source`, `api_key_source` (breaking for struct literals). `InterruptReceipt` adds `pending` (the queued messages as sent). Under `UnknownPolicy::FailClosed`, a `system` message without a subtype, or an `init` without a session id, is refused; a required payload key counts only when non-null.
- #707: `rate_limit::RateLimitState` now serialises as camelCase JSON tagged by `state` and takes CodeRight's rules: observed data wins; `probe_failed` leaves `Unsupported` alone; `mark_unsupported` replaces every state, `Known` included. `driver_host::RateLimitState` delegates to it and inherits the same rules.
- #1117: `SessionExtras` gains `env_clear` and `env_allow`: an empty environment with only the allowed names inherited from this process. `Session::steer(text) -> Result<bool>`: Claude queues the text for the running turn; Codex sends `turn/steer` (`threadId`, `expectedTurnId`, `input`; unverified against a live run) and returns `false` with nothing sent when no turn is active.
- #1118: Codex maps `mcpServer/startupStatus/updated` to `AgentEvent::McpStartup`, `account/rateLimits/updated` to `AgentEvent::RateLimitWindows` (primary and secondary: used percent, window minutes, reset time), `turn/plan/updated` to `AgentEvent::PlanUpdated`. `turn/completed` and `turn/failed` emit `ResultDetail` with the failure text before `Result`. Finished `commandExecution`, `mcpToolCall`, `dynamicToolCall` and `fileChange` items emit `ToolResultContent` with their output text. Codex field names follow the pinned 0.161.0 snapshot; unverified against a live run.
- #1292: new module `tasks`: `TaskBoard` folds `AgentEvent`s (Claude `TaskCreate`, `TaskUpdate`, `TodoWrite`, `update_plan`; Codex `PlanUpdated`; subagent start and finish) into one task list with blockers and explicit `assign`. `idle_lanes()` returns `Observation::Known` only once the session has started, a task list was reported, and the host set the capacity with `set_capacity`; otherwise `Observation::Unknown`, never idle.
- `AgentEvent` gains variants `RateLimitWindows`, `McpStartup`, `PlanUpdated`; the enum is `non_exhaustive`, so exhaustive matches outside the crate need a wildcard arm.

## 0.2.3

- `find_binaries` skips empty and relative `PATH` entries, so a CLI planted in the working directory is not found (#704).
- `session::BYOK_ENV_VARS` covers the CodeRight `FORBIDDEN_BYOK_ENV_VARS` set: Bedrock, Vertex, AWS, Google, OpenAI base and org, xAI, Cursor, OpenRouter, MiniMax, TinyFish and host secrets (#705).

## Unreleased

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.2.2

- Add `agent_host` feature: modules vendor_mcp_pipe (moved from an agent host binary).

## 0.2.1 (unreleased)

- Features `agent_acp` (Agent Client Protocol types) and `driver_host` (external coding-agent CLI drivers: runtime profiles, login routes, ACP contract, harnesses) moved from CodeRight `coderight-acp` and `coderight-driver-host`.
- Sync with the product: the `agent_acp` feature is removed (nothing used it; the driver host keeps its own ACP transport). `driver_host`: Claude sign-in is not offered (`login_routes` has no `claude` route; `NativeLoginUi` and `begin_native_login` are gone from the adapter trait); vendor sign-in is time-limited (`LOGIN_TIMEOUT`, `LoginError::TimedOut`) and runs with the vendor's config-directory variable pointing at the managed home; `StdioProcessIo::capture_bounded` and `BoundedCapture` replace unbounded captures (probes time out after 10 s); vendor driver stderr goes to the log; Claude harness control frames (`ControlKind`, `ControlState`, `ControlRejection`); new `scan_claude_account_usage`. New dependency `tracing` (feature `driver_host`).

## 0.2.0 (2026-10-17)

- `discovery::run_bounded` uses `rightkit-child-process` in every feature configuration for whole-tree termination & native output readers that cancel & join after a bounded drain window. Each stream retains at most `discovery::PROBE_OUTPUT_CAP` (64 KiB); descendants retaining pipe writers cannot leave drain threads behind. Dependency minimum is `rightkit-child-process` 0.5.1.
- Breaking: `claude::answer_can_use_tool` now takes `Option<Receiver<PermissionAnswer>>` instead of an arbitrary callback. It spawns no worker; timeout/disconnect still denies. Hosts dispatch requests & own producer cancellation/cleanup. The callback wrapper was removed because safe Rust cannot cancel arbitrary callback code at a deadline.
- `session::SessionConfig::extras: SessionExtras` (new field; build with `SessionConfig::new` and assign fields). It holds `claude: ClaudeExtras`, `env_remove` and `unknown_policy`. `SessionConfig` struct literals no longer compile.
- `session::SessionConfig::scrub_byok_env` and `session::BYOK_ENV_VARS`: removes credential-class variables before spawn. The scrub is opt-in per launch; inherited variables are not removed by default. The list (`ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `OPENAI_API_KEY`, `CODEX_API_KEY`) includes two names whose CLI behavior is unverified.
- `claude::ClaudeOptions` is restored to its 0.2.0 field set, so exhaustive literals compile again. The six added options (`tools`, `no_chrome`, `fork_session`, `resume_session_at`, `max_turns`, `fallback_model`) moved to `claude::ClaudeExtras` (`#[non_exhaustive]`), used through `claude::build_args_with`.
- `codex::parse_line_with` and `CodexClient::with_policy`: under `UnknownPolicy::FailClosed`, an unknown notification in the `turn/`, `item/`, `serverRequest/` families or `error` is refused with `ParseError::unknown_required` (the client returns `ClientError::Parse`; a session emits `SessionEvent::Error` and drops the line). The family list is this crate's classification, not a Codex schema fact.
- `codex`: `turn/failed` always yields a terminal `Result` with `is_error: true` and subtype `failed`, plus `RateLimit` when the error is a usage limit. Previously a non-usage `turn/failed` was `Unknown`, and a usage-limit one was `RateLimit` only. The session also clears its active turn on `turn/failed`.

## 0.2.0

- Feature `session` (new, pulls in `claude`, `codex` and `rightkit-child-process`): `session::Session`, a blocking thread-based session over either vendor CLI. `Session::spawn(SessionConfig)` starts the CLI through `OwnedCommand` (it owns its process tree), `events()` is a single-consumer `mpsc::Receiver<SessionEvent>` of vendor-neutral `AgentEvent`s plus `Error` and `Closed`, `send_user_message`, `approve` / `deny` (`ApprovalDecision::{Allow, AllowForSession, Deny { message, interrupt }}`), `cancel` (interrupt the turn, release pending approvals), `pending_approvals`, `session_id`, `pid`, `exit_status` and `shutdown(grace)` (close stdin, polite stop, forced tree kill, reap; dropping the `Session` also kills the tree). Attach to an existing conversation with `ClaudeOptions::resume_session_id` or `CodexOptions::resume_thread_id`.
- `claude`: `ClaudeOptions::host_approvals` (adds `--permission-prompt-tool stdio`), `permission_allow_frame`, `permission_deny_frame`. The one spelling of that flag is the literal `stdio` control channel, never an MCP tool; `tests/scope.rs` now pins that instead of banning the flag.
- `codex`: `CodexOptions`, `build_args`, `thread_params`, `approval_response_frame`, `error_response_frame`; `CodexClient::respond_approval` reuses the frame builder. Server requests that are not approvals are refused with JSON-RPC `-32601` so the server never waits on them.
- Tests: `tests/session.rs` drives both backends against a scripted fake CLI (the test binary re-executing itself); no real `claude` or `codex` is run.
- Unverified (nothing was compiled or run when written; CI is the first compile, and neither CLI was run): the `claude -p --input-format stream-json --permission-prompt-tool stdio` handshake and the `can_use_tool` request / `control_response` shapes follow the Agent SDK docs and the fixtures, not a recorded live session; Claude has no wire id for allow-for-session, so it is treated as allow; `control_cancel_request` is not handled (a pending approval the CLI withdrew stays listed until answered or `cancel`); Codex `app-server` method names, the `turn/started` turn id location and decision strings follow the 0.161.0 schema snapshot and the public app-server page, not a live run.

## 0.1.0

- First release. Lane 1 of the rightkit-agents design: protocol clients and fixtures, no session lifecycle yet.
- `AgentEvent`: one vendor-neutral, `#[non_exhaustive]` event model (init, text, thinking, tool use and result, subagent start and finish, approvals, usage, compaction, result with permission denials, stderr, unknown). Unknown vendor messages surface as `Unknown`; they never fail parsing.
- Feature `claude`: Claude Code `stream-json` `StreamParser`, stdin frame writers, and `build_args` with `ConfigMode::Full` (user config loads) or `ConfigMode::Bare` (`--bare`). Lifted from CodeRight's driver_host and adapted.
- Feature `codex`: Codex `app-server` JSON-RPC `CodexClient` over any reader and writer, with the schema pinned to codex-cli 0.161.0. Lifted from CodeRight's driver_host and adapted.
- Recorded fixtures (subagents, permission denials, budget hit, approvals, the 0.161.0 schema snapshot) and a test-only fake CLI (the test binary re-executes itself and replays a fixture over stdio; the parent skips the libtest banner up to a sentinel line, parsers stay strict). Nothing test-only ships.
- Scope invariant test: no HTTP client, async runtime, vendor SDK, MCP or Node dependency, and no vendor API host in the source.
- Nothing in this release was compiled or run when written; CI is the first compile.
