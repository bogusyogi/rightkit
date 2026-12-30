# Changelog

## 0.5.1

- New modules `harness_options`, `loop_tree` (it replaces `tool_loop_idempotency`), `own_files`, `priced_compaction` and `warm_cache`.
- `record_step` stores each reply as the next request repeats it (`AssistantStepRecorded`), so a resumed session sends its history unchanged.
- A turn a loop guard ended fails with its own kind. The local skills a user's message triggers are named to the model.
- Carried from CodeRight's harness comparison (branch `ooga` of bogusyogi/coderight). Not compiled.
## 0.5.0

- Breaking: needs `rightkit-agent-coding-tools` 0.4, whose types this API shows.

## 0.4.1

- Compaction moved to `rightkit-agent-compaction` and turn recovery, verification and tool policy to `rightkit-agent-turn-recovery`. Every public path and feature is re-exported unchanged. Not compiled.

## 0.4.0

- Breaking for dependents: needs `rightkit-hooks` 0.5, and types of that crate are in the public API.

## 0.3.0
- Security: `rquickjs` 0.15, whose QuickJS fixes use-after-free bugs (RUSTSEC-2026-0709). A script that gets stuck after an `await` is still stopped at its deadline.
- Fixed: `CompactionRolloutLineage::truncate_at` cuts at the fork's own segment, so a session that compacted more than once keeps its later segments up to the fork. Not compiled.

- Fixed: an application that fails on the store or the authority is not kept as a receipt, so the same proposal can be retried; applications run one at a time. Not compiled.
- Fixed: when the guidance store cannot be re-listed after a commit, every projection reports failed instead of regenerating from pre-mutation records. Not compiled.
- Fixed: an assurance ledger that cannot be read opens as an error, not as an empty ledger; an empty repository scope allows no path. Not compiled.
- Fixed: a refine or pinned fold keeps pinned messages in the transcript; preserved tool output has every closing `tool_output` tag escaped. Not compiled.
- Fixed: transcript messages carry the time they were made, not the placeholder `t`. Not compiled.
- Fixed: two tool calls with one id in one response no longer both run under that id; an identical repeat is dropped. Not compiled.
- Changed: the interpreter for Python files is probed once per project root, and each file is hashed once per staleness check. Not compiled.

- Fixed, not compiled: a tool result that is not stored within 30 s stops the turn instead of being sent to the provider; `Conduit::durable_settled` returns whether it settled; a summary keeps an obligation only by its whole id or its text.
- **Fixed** (not compiled): the required test run has its own budget (10 min, `VerifyBudgets::per_test`; all units 11 min) instead of 15 s, and a host sets the budgets with `host_options::set_verify_budgets`.

- **Security** (not compiled): an image reaches the model only from `ToolResult::image_data_urls`, set by the image tools, and arrives fenced as a tool's; a `data_url:` line in any tool's text is no longer attached.

- **Security** (not compiled): every assurance ledger line is signed with a key of the host kept outside the workspace and checked when read; a line written by hand no longer counts as proof. Ledgers written before this are not trusted.

- **Security:** the host an approval card names is read with the `url` crate (new dependency); an unreadable address is named as such. Not compiled.
- **Changed:** after a stop, and so after a revoke, which reaches a running engine as a stop, no `PostToolUse`, `PostToolUseFailure`, `PostToolBatch` or `FileChanged` hook starts, neither the command hooks the engine runs nor the hooks its `PostToolUse` event feeds, and no verifier starts; `main` ran them for the calls that had finished. A `PostToolBatch` or `FileChanged` hook already running runs to its end or its own timeout; a running `PostToolUse` hook is cut, as before. Several hooks configured on one event run as one chain, so the rest of a chain already running still starts. One `post_edit_verification` observation and a note to the model name the skipped hooks and the edited files left unverified. Not compiled.
- **Security:** through a link inside the workspace, an Allow for the target alone ran the call and hid an Ask or Deny for the path as written; both paths are judged now, so an Allow must cover both. Not compiled.
- **Security:** on Mac and Linux an absolute path such as `/ws/up/../../private/k.png` read as outside the workspace while it opened a file inside; that file is judged now. Not compiled.
- **Security:** a write tool with no statement of its arguments, such as a host's own, changed an existing test file without asking; it asks again. Not compiled.
- **Security:** an Allow such as `docs/*` let the agent write a link outside it, such as `CLAUDE.md` pointing into `docs`, and the write replaced the link. An Allow must now cover the link too. Not compiled.
- **Security:** on Mac and Linux, `src/link/../key.png` was judged as `src/key.png` while a tool could open the file beside the link's target. Both are now judged: a Deny on either holds, an Allow must cover both. Not compiled.
- **Security:** a file rule could be missed when the agent wrote the file another way: an absolute path for a relative rule or the reverse, `..`, `//`, `\`, a link, or a name Windows trims such as `private./key.txt`; an approval rule matching one way could hide a Deny matching another. Each rule is now judged on the file the disk opens, the first matching rule wins once, and the path as written can only make the answer stricter. Not compiled.
- An Allow for a folder now covers its files however the call writes them (relative, absolute, `./`), and no longer a file a link there leads to, such as `src/link/key` when `src/link` points at `secrets`: the rules must allow that file too. Not compiled.
- **Security:** a relative rule no longer counts the folders above the workspace when the call wrote a relative path. Not compiled.
- The build could take a `rightkit-agent-policy` too old for this version; it now requires 0.2.6. Not compiled.
- The approval card for a change on GitHub, such as `merge_pr`, said "A file change". It now says the call reaches an outside service and cannot be taken back. Not compiled.
- Fixed: after a rewind, reading a file again could answer "unchanged since earlier read" although its content was no longer in context; the file is sent again. Not compiled. (audit viewright-005-2)
- Fixed: after rewinding a nearly full session the next turn could summarize the now short history, because the old context size stayed; the size is estimated again, an inline image as one image and not as its base64 text. Not compiled. (audit viewright-005-3)
- Fixed: stopping a turn while a tool ran dropped the finished reply's tokens and cost from the totals and the budget; they are counted once, at the prices of that request, with its `turnUsage`. Not compiled. (audit viewright-005-4)
- Fixed: after a compaction the token counters fell to the summary call's own numbers; `UsageUpdated` carries the session totals. Not compiled. (audit viewright-005-5)
- Fixed: stopping a turn that had called no tool, or stopping between turns, could kill a background shell from an earlier turn such as a dev server; only the shells the stopped turn started are killed. A stop sent to an idle session no longer ends shells of a finished turn: a host that removes a session ends them itself. Not compiled. (audit viewright-005-7)
- Fixed: a reply with more subagent calls than the limit left a tool result without its call, which providers can refuse; the call stays with its error result. Not compiled. (audit viewright-005-9)
- Fixed: stopping a turn while an approval card was open left the card waiting; it is resolved as cancelled. Not compiled. (audit viewright-005-10)
- **Security:** a skill's deny entry such as `Bash(rm *)`, `Write` or `mcp__server` matched no tool, so it blocked nothing. The whole tool is denied now (an argument rule is not matched), Claude Code tool names stand for the host's tools, and an `mcp_call` is denied under the MCP tool's name too. Not compiled.
- **Security:** a skill's deny entry for an MCP server written with `-` or capitals, or with a `*` inside (`mcp__chrome-devtools__*`, `mcp__*__*create*`, `Bash*`), blocked nothing. MCP names are now cleaned like tool names and `*` matches anywhere, Claude Code names included. Not compiled.
- **Security:** denying `AskUserQuestion`, `Agent`, `Skill`, `CronCreate`, `ListMcpResourcesTool` and other Claude Code names blocked nothing, `Edit` left `undo_edit`, `Read` left `view_image` and `WebFetch` left `recursive_fetch`. They are blocked now, and a deny entry that matches no built-in tool is logged. Not compiled.
- **Security:** a skill that denied `Write` or `Edit` left `file_service`, which copies, moves and deletes files. The whole tool is denied now; allowing `Write` or `Edit` does not open it. Not compiled.
- Fixed: a skill with `allowed-tools: Read` or another bare Claude Code name refused the host's own tool for it. The name now allows it. Not compiled.
- **Security:** the session mask reads a tool call's arguments as JSON, so a value under a name such as `password` (a number too) and a key used as a member name are masked, reversibly, and a restored value with quotes or line breaks leaves the arguments valid JSON. New `SecretRedactor::restore_json`. Not compiled.
- **Security:** a key placeholder in an `image_generate` prompt is no longer turned back into the key, as for the other tools that send their arguments to a third party. Not compiled.
- **Security:** a `command` argument counts only where the tool takes one. "Allow for this session" on another tool is bound to the exact call, not to a `command` the model added, and such a key satisfies no permission or ABAC rule. The same holds for every argument the tool does not declare. Rules read what each tool states it acts on (`tool_statement` in `rightkit-agent-coding-tools`), never what an argument is called. An allow must cover every command and file the call acts on, and each is judged on its own by permission and ABAC rules, the strictest answer deciding: the files of a patch (a `path` beside it used to stand in for them), both ends of a copy or move, each operation of a `file_service` batch. For a tool without a statement, such as every MCP tool, a rule written for an argument can refuse but no longer allow, and the user is asked; a rule that allows the whole tool works as before. A patch to an existing test file now asks like any other edit of one. The effects line of an approval leaves out undeclared arguments, lists paths outside the project first, and names both hosts when a call's `host` and `url` differ.
- **Security:** a command in `task_create`, and a script for `schedule_cron`, are judged like a shell call: the same card, the same rules (`shell(...)` holds for them), guardrails and skill limits. In auto-safe mode any command ran without a card.
- Security: while a call is still being judged, the check for a new test file reads only below the workspace. A path to another computer (`\\server\share`, any mix of slashes), outside the workspace or through `..` is judged by its text, and an entry that cannot be read no longer counts as a new file, which had allowed the write (bogusyogi/coderight#567).
- A provider status error that arrives after reply content is retried even when the transport re-sent the same request earlier; it used to fail the run (bogusyogi/coderight#556).
- "Approve and clear context" stays cleared after a restart: replaying it no longer brings back skill reads, open obligations or summaries from before it. Such a `sessionCompacted` event now carries `retained_turns` = `u32::MAX` (bogusyogi/coderight#66).
- A steer that arrives while Stop hooks run is delivered in the same turn; new `SessionEngine::steer_message` and `close_steer_channel` let a host take back undelivered steering (bogusyogi/coderight#584).
- `SessionEngine::authorize_external_tool_call_with_details` puts a vendor CLI's wording on the approval card.
- `set_answer_malformed_tool_calls` (off by default): a tool call with arguments that are not JSON is answered with an error result, without approval or execution, at most twice in a row (#1984).
- `set_compaction_pins_open_tasks` (off by default): every compaction summary ends with the open tasks this session created (#2311).
- A streamed reply stopped by the provider's safety policy no longer runs its tool calls.
- `turnUsage` names the provider that answered, taken from the client's `message_origin` (bogusyogi/coderight#605).
- `PostToolUse` and `PostToolUseFailure` command hooks run in the engine and are waited for, as in Claude Code: they read the call's arguments and result, their block reason or context reaches the model, and their errors are stored as `hookError`. A call that was refused fires neither. For an MCP call their matcher sees the qualified name (`mcp__server__tool`), as `PreToolUse` does, no longer `mcp_call`. Stopping the turn stops the hooks.
- Fixed: context from a tool-call hook reaches the model after every result of the reply. Standing between two results it made the later result read as interrupted.
- `Stop`, `SubagentStop`, `UserPromptSubmit`, `SessionStart` and `SessionEnd` hooks read Claude Code's fields for those events on standard input.
- Requires `rightkit-agent-coding-tools` 0.3.0.
- Requires `rightkit-agent-config` 0.2.0.
- Requires `rightkit-agent-engine-protocol` 0.5.0.
- Requires `rightkit-hooks` 0.4.0.
- The post-edit observation no longer reports a fan-out as clean when a required verifier produced no verdict, even when another verifier on the same file came back clean. Not compiled.
- The designer prompt no longer has the agent fetch or install npm packages; uipro-cli and impeccable must already be on the host's PATH. Not compiled.
- A tripped compaction breaker now stops automatic compaction attempts for the session; manual compaction still runs and a success clears it. Not compiled.
- With the predating-config option set, a config file that was already broken and is still broken is listed as an optional unavailable check instead of a clean verdict. Not compiled.

## 0.2.8

Needs rightkit-agent-coding-tools 0.2.9.

- A session with a human client subscribed counts as attended for credential prompts (`CredentialRequester::attended`). Before, the session's requester kept the default `false`, so a shell command never got a stdin to answer on and a password prompt (`shell::set_shell_password_prompts`) never raised the masked credential card: the command waited for input until it timed out.
- Donor citations in the compaction comments name the donors they were taken from (coderight#70). Comment and doc text only; no behaviour change.

## 0.2.7

Needs rightkit-agent-coding-tools 0.2.8.

- A successful `task_create`, `task_update` or `task_stop` publishes the workspace's durable task graph (the records `task_list` reads, in id order) as one `TaskGraphUpdated`, on the single-call and the concurrent dispatch path alike. Before, only `todo_write` published a graph, so the session history and the UI never showed the durable tasks.

## 0.2.6

- A stream retried because it went quiet past the provider's idle limit now says so: its `providerRetrying` reason is `stream idle timeout (no progress for 120s)` (the limit the provider adapter reported), where before every retried stream read `stream interrupted`, so a stalled turn looked like a dropped connection. Other retried cuts keep `stream interrupted`. New `failure::stream_retry_reason`.
- An error the provider transport's own status ladder already retried (a 429 or 5xx at stream establishment, re-sent by the host's `status_retries`) is no longer replayed by the engine's stream retry. The two ladders multiplied: a persistent 429 or 529 was sent 16 times (4 transport attempts for each of 4 engine attempts) and the run took far longer to fail. The same held for a rate limit or overload reported inside the stream before any content, which the Anthropic adapter re-sends itself. The engine now sees the transport's status retry notices for the request (`rate limited`, `HTTP <status>`, or the adapter's error text) and surfaces a status error after that ladder. A stream cut mid-way is still retried by the engine as before, and so is a status error the transport did not retry. New `failure::is_status_retry_reason` and `failure::is_status_failure`.
- A stream the provider ended on purpose without a completion is no longer replayed: a bare `[DONE]` with no content (OpenAI-compatible) and a `stop_reason` with no `message_stop` after it (Anthropic, from `rightkit-llm` 0.7.4). A replay gets the same stream back, so the request was sent four times before the run failed (CodeRight's ADR on providers, CR4: a begun stream that ended this way is not replayed). A stream cut before its end is still retried.
- Each `image_history_budget` observation has its own id (`image-budget-<event seq>`). The id was `image-budget-<iteration>`, and the iteration restarts with every turn, so the first request of each turn reused the same id and a reader keyed on the id kept one observation per iteration number instead of one per request. The iteration is now the observation's `iteration` field.

## 0.2.5

Needs `rightkit-agent-engine-protocol` 0.4.2.

- A hook that fails without blocking now stores a `hookError` event, with the hook event, the hook's label when the engine's message names it, the tool call for `PreToolUse`, and the redacted cause (bogusyogi/coderight#170, #1980). This covers `UserPromptSubmit`, `PreToolUse` on both the single and the concurrent dispatch path, and the events the engine runs in its own turn: `SessionStart`, `Stop`, `SubagentStop`, `PreCompact`, `PostCompact`, `PreModelRequest`, `PostModelRequest`, `PostToolBatch`, `FileChanged` and `Interrupt`. `SessionEnd`, `PermissionRequest` and `PermissionDenied` hooks run detached from the turn and still only log. Before, the error reached only `tracing` or stderr, and on the single `PreToolUse` path a runtime span, so no client could show it. The `tracing` and stderr lines and the runtime span stay.
- `conduit::seq_of` returns `ProtocolEvent::seq()` instead of matching every kind, so it compiles against later protocol versions.

## 0.2.4

Additive; an engine whose host never calls the new methods behaves as 0.2.3.

- `Engine::provider_tools_published` and `Engine::promote_provider_tools_at_idle`: a host can now adopt a published tool catalog or MCP manager between turns. The manager it replaces, and the MCP pool leases that manager holds, are dropped at once. Before, they were dropped only at the session's next provider turn, so after an MCP config reload an idle session held twice its leases (bogusyogi/coderight#171). Prompt, context and world-state text published at the same time still waits for the next provider boundary and is applied in its usual order.
- `ProviderBoundaryReceiver::tools_published`: notified each time a tool catalog or MCP manager is sent.

## 0.2.3

Harness calibration, first part (bogusyogi/orthic#42 HRN-5). Additive; with the new option off the engine behaves as 0.2.2.

- `host_options::set_rounds_left_note`: once per turn, when three full rounds or fewer of the iteration budget are left, the engine adds a note before the next model call saying how many are left, that a read-only round costs a quarter, and that the turn stops when none are left (`IterationBudget::low_budget_note`). Off by default: the model hears nothing until the budget is spent.
- The doc of `EngineConfig::effort` described a thinking token budget per level; it now says the provider adapter shapes the hint (`output_config.effort` beside adaptive thinking on Anthropic).

## 0.2.2

- Prompt-cache plumbing (CCH-2, behind options that are off by default, #2025): `WarmStartPolicy`, `set_concurrent_sharing` and `concurrent_sharing_enabled`, `answer_side_question`, `elided_read_notice`; registration lines for the CodeRight halves; a checked division for the prompt-size permille (clippy 1.99). Additive.
- Released because `main` carried these changes unpublished under the 0.2.1 version number, and `rightkit-agent-server` 0.3.4 uses them: its package verify against crates.io failed (qualify run 48271050836).

## 0.2.1

- New host option `verify_path_env_disabled` (default `false`, behaviour unchanged): when set, the verifiers do not read `<PREFIX>_VERIFY_PATH` and resolve executables on `PATH` only, so a host's release build can refuse an environment variable that chooses which programs the verifiers run.

## 0.2.0

Upstreamed from CodeRight's private engine copy, in three parts (the turn loop and session controls; tool dispatch, approval and verification; compaction, transcript, usage and the shared files). A host that does nothing keeps the pre-0.2.0 behaviour except for the items under "Applies to every host". Every choice that is not a fix or strictly stricter sits behind a once-per-process option in the new `host_options` module (`set_<name>(true)`, first call wins, `false` until set, documented there); a CodeRight host sets the options listed at the end.

### Breaking (a host that builds these by hand, matches them exhaustively or names them)

- `LlmStreamEvent` gains `UsageCost`, `RateLimit` and `ToolArgumentsPartial`; an exhaustive `match` needs three arms.
- `LlmRequestMetadata` gains `cache_retention: Option<CacheRetention>` (build it with `..Default::default()`).
- `CompactionCommandV1` gains `instructions: Option<String>` (the `/compact <text>` focus; `None` for an automatic trigger and for a manual compaction without text).
- `compactor_breaker::MAX_AUTOCOMPACT_FAILURES_ENV` and `compactor_output_budget::MODEL_MAX_OUTPUT_TOKENS_ENV` become `MAX_AUTOCOMPACT_FAILURES_ENV_SUFFIX` and `MODEL_MAX_OUTPUT_TOKENS_ENV_SUFFIX`: the variable names are `rightkit_agent_config::env_name(<suffix>)`, so a host that names itself reads `<PREFIX>_MAX_AUTOCOMPACT_FAILURES`, and a host that does not reads the same `RIGHTKIT_...` names as before.
- `adapt_consumer::APPLICATION_RECEIPT_DOMAIN` (a constant, `"coderight.adapt_consumer.application_receipt.v1"`) becomes `application_receipt_domain()`, `<host>.adapt_consumer.application_receipt.v1`. A host that has not named itself now derives receipt ids with `rightkit.` where it derived them with `coderight.`; a receipt id stored by an earlier version no longer equals the id derived for the same proposal, so a replay of an already-applied proposal is processed again instead of short-circuiting to the cached receipt. A host that names itself `coderight` derives today's ids.
- `IterationBudget::refund(amount, reason)` loses `reason`; `IterationBudget::{remaining, audit_trail}` and `BudgetEvent` are removed (the audit trail was never read).
- `LoopDetectorConfig` gains `tool_await_secs: Option<u64>` (`[turn] tool-timeout-secs`; `None` keeps the deadline derived from the turn's iteration budget). `DecayingObservationProjection` gains `protect_tokens` and `prune_min_tokens` (set by `new`). Build both with their constructors or `Default`.
- Requires `rightkit-agent-config` 0.1.5 and `rightkit-hooks` 0.3.1 (new dependency edge to `rightkit-agent-config`; new dependency `serde_yaml` 0.9). `qualification` now forwards `rightkit-agent-coding-tools/qualification`; the post-effect crash fault point (EVT006) is compiled only with `host` and `qualification`, it used to need `host` alone.
- Log targets are `rightkit_turn`, `rightkit_provider`, `rightkit_hook` and `rightkit_tool` (CodeRight's were `coderight_*`): a `RUST_LOG` filter names them.

### New

- Public: `host_options` (21 options, below), `CacheRetention` and `LlmRequestMetadata::cache_retention`, `LlmClient::message_origin`, `LlmStreamEvent::{UsageCost, RateLimit, ToolArgumentsPartial}`, `ModelPrices`, `UsageAccount::{use_prices, set_long_context_tier, record_with_retention, bill_last_record, cost_is_billed, cost_source, cost_is_known}` and `ONE_HOUR_CACHE_WRITE_FACTOR` (a provider-billed request prices at the provider's own charge and counts as known cost for `exceeds_budget`; default accounting is unchanged until a host calls them), `Transcript::{push_nudge, push_nudge_at, tag_last_assistant_origin, pop_reasoning_only_assistant}`, `transcript::{is_nudge, loop_warning_nudge, LOOP_WARNING_NUDGE_FIELD}`, `FallibleSummarizer::set_instructions`, `CompactionModelPolicy::with_user_limits`, `compaction_policy::is_silent_usage_overflow`, `Conduit::durable_settled`, `WireProjection::project_with_window`, `DecayingObservationProjection::with_token_window`, `image_eviction::without_inline_image_payloads`, `cache::fnv1a_64`, `GOAL_REMINDER_PREFIX`, `TURN_LIMIT_OBSERVATION_KIND`, `agents::website_designer_system_prompt()` (the designer prompt with the host's product name and state folder; the constant stays), `admission_trace::{stages, reached_execute, canonically_ordered}` (read access to the dispatch seam's admission stages), and the re-exports `failure::{is_retryable_stream_failure, stream_retry_delay}` at the crate root with `classify_failure` and `FailureKind`.
- An approval card carries the effects of the call (`effects`), and the engine records a repeated-call observation and an `allowed` policy event for an allow that came from an explicit rule; the added fields are optional and unset for a client that does not read them.
- `<PREFIX>_VERIFY_PATH` overrides the search path the verifiers resolve their programs on.
- Structured-config checks (JSON with the comment- and trailing-comma-tolerant form for `tsconfig*`, `jsconfig*`, `.eslintrc*` and `.vscode/`, TOML, YAML) on a file an edit just changed: the edit result reports a file that no longer parses (`post_edit_diagnostics`, private).

### Behind options (default off, the pre-0.2.0 behaviour)

Turn loop: `hook_errors_as_tracing` (a non-blocking hook error is a `tracing` event on `rightkit_hook`, not a line on standard error), `completion_repair_cap` (the completion gate's refusals are bounded at eight repairs per turn, then the turn finishes with a warning: the looser setting), `reset_loop_counters_per_turn` (a new user message resets the stall and idempotency counters), `loop_progress_resets_repeats` (a repeated call that returned something new counts as progress).

Tool dispatch and approval: `wide_read_tool_inline_limit` (read/search/list/sub-agent results stay inline up to 32 KB instead of 4,000 bytes), `inline_file_diagnostics` (an edit result carries the language server's diagnostics for the files it changed), `abac_allow_authorizes` (an ABAC allow is a positive authorization, like a permission rule: the looser setting), `mcp_auth_unsupervised` (`mcp_auth` is not cut off by the turn-budget deadline), `mcp_read_only_hint_concurrent` (an `mcp_call` the server marked `readOnlyHint` runs beside other reads, skipping the serial path's replay suppression, mutation-diagnostics transaction and reviewer record: the looser setting).

Verification: `trimmed_builtin_verifiers` (the built-in Rust verifiers are `cargo check`, `cargo fmt --check` and `cargo metadata`, without clippy and `cargo test --workspace --lib`), `scope_cargo_to_touched_packages` (`cargo check` and `cargo fmt` run on the touched packages, `-p <package>`), `config_error_predating_edit_not_reported` (a config file that already failed the same way before the edit is not reported, in the edit result or in the verification).

Compaction: `compaction_input_budget`, `compaction_tail_byte_budget`, `compaction_carry_prior_summary`, `compaction_newest_evidence_first`, `bound_obligation_results`, `pre_compaction_tool_clearing` (with `DecayingObservationProjection::with_token_window`, `protect_tokens` and `prune_min_tokens`; the host's `TOOL_PROTECT_TOKENS` and `TOOL_PRUNE_MIN_TOKENS` environment variables), `compaction_full_reserve_trigger` (context occupancy counts input only, the reserve boundary sits a full reserve below the send gate, the prefire boundary a fixed lead below the trigger; also changes `PostCallEnvelope::context_tokens` and `UsageAccount::context_tokens`; the default keeps completion tokens as context and the margin `min(window / 16, 16384)`), `compaction_flat_image_tokens` (the trigger counts each inline image at a flat 765 tokens, the default estimates the base64 text at its length and adds the flat cost only when the measured context is below that estimate), and `todo_write_result_trusted` (a `todo_write` result is not wrapped as untrusted data: the looser setting).

### Applies to every host

Stricter or fixes, unconditional:
- Secret redaction no longer restores a secret into the arguments of a web, browser or MCP tool; the admission trace is bounded at 16,384 entries; the output the engine keeps of a blocked call is bounded; an unconditional ABAC allow for the shell tool still passes the command classifier outside Bypass; an MCP deny rule matches the qualified tool name too; a hook-serial rule applies only with a `PreToolUse` hook configured and fails closed on an invalid hook configuration; a failure is classified by HTTP status first.
- The loop detector's hard stop is checked before dispatch; output-limit, empty-reply and stream retries are bounded; a usage-reported full window compacts before the next request; hook context and the gate text are bounded; the optional-verifier note is shown once; a "model capacity unavailable" refusal no longer triggers compaction.
- Compaction: a preserved tool output leaves compaction as a pinned user message quoting it as untrusted data (not a system message), and is not counted as a user turn; observation masking applies only before the retained tail (it masked by user-turn count as if it were a message count); a tool result's trust envelope is keyed by the call's tool name, as the durable event records it, so a resumed session sends the same bytes (a full prompt-cache miss before); a provider that reuses a tool-call id across turns has the repeat of an earlier call dropped and a different call re-keyed (`<id>~<n>`) and run; the prompt-cache break detector measures idle gaps send to send, treats a gap past the requested lifetime and a model switch as expected, and reports the break; the masking marker keeps a one-line preview (up to 120 characters of the output's first line) and the stored path; the compaction summarizer's request carries `CacheRetention::None`; `UsageAccount` prices a provider-billed request at the provider's charge, applies the long-prompt tier and the one-hour cache-write rate.
- Behaviour that was serial now overlaps, with every permission, approval and assurance check unchanged: read-only calls run concurrently unless a `PreToolUse` hook is configured (before: whenever a hook bus existed, which is every session), and consecutive read-only calls streamed in one reply run as one batch.
- Harness messages (nudges, loop warnings) are pushed with `push_nudge`; a pending steer between calls stops the remaining calls; the assistant's interim or final completion event is emitted once the turn's fate is known; `PostToolBatch` and `FileChanged` hooks run; `Conduit::durable_settled` is awaited every iteration.

Naming (default output unchanged): the state folder is `rightkit_agent_config::state_dir_name()` (the restore-point store), summaries and prompts use `app_name()`, receipt issuer ids are `host_issuer()`; what a host cannot set: the `__cr_bridge` and `__cr_tools` globals of the code-mode JavaScript sandbox, and the `RIGHTKIT_HOOK_*` names of the hook variables (the hooks crate maps them to the host's prefix).

Lint cleanup: removed the `let _ =` discards (conduit, engine_composition, engine_loop, engine_session_controls, lineage_budget, engine_loop_dispatch, assurance and approval paths), the `unused_mut` waiver in the compactor, the `unused_imports` waiver in `engine.rs`, the `_reserve` binding in `compaction_policy`, the write-only `closed_ledger_digest` field of the assurance broker, and the `deprecated` waiver on `cache::fnv1a` (the legacy hash is spelled out in the crate; its values are unchanged). Dead code removed with what only it reached: `diagnostic_infrastructure_failures`, the iteration budget audit trail, the dead fields of `GoalContinuationUpdate`.

### Options a CodeRight host sets (`host_options::set_*(true)`), with the sibling crates' own setters

`hook_errors_as_tracing`, `completion_repair_cap`, `reset_loop_counters_per_turn`, `loop_progress_resets_repeats`, `wide_read_tool_inline_limit`, `inline_file_diagnostics`, `abac_allow_authorizes`, `mcp_auth_unsupervised`, `mcp_read_only_hint_concurrent`, `trimmed_builtin_verifiers`, `scope_cargo_to_touched_packages`, `config_error_predating_edit_not_reported`, `compaction_input_budget`, `compaction_tail_byte_budget`, `compaction_carry_prior_summary`, `compaction_newest_evidence_first`, `bound_obligation_results`, `pre_compaction_tool_clearing`, `compaction_full_reserve_trigger`, `compaction_flat_image_tokens`, `todo_write_result_trusted`; and `rightkit_agent_coding_tools::tool_options::set_edit_test_file_additions(true)`.

### Not changed

`compaction_policy::reserve_boundary` collapses to zero when `reserve + min(window / 16, 16384) >= window` (every turn then compacts until the no-gain stop; `with_user_limits` keeps the reserve under half the window). Neither this nor the prefire boundary equal to the trigger when the reserve boundary binds is changed under the default; `compaction_full_reserve_trigger` has neither problem.

## 0.1.4

- Requires `rightkit-hooks` 0.3.0 (the deprecated destructive guard is removed). No behaviour change.

## 0.1.3 (2026-11-16)

- Breaking for a host outside this repository that took `default-features = false` and relied on the implied OS keyring: the `rightkit-mcp` dependency no longer names `agent_mcp-os-keyring`, so a build without `host` no longer links the OS credential store (`rightkit-credentials`). New feature `os-keyring` (`rightkit-agent-coding-tools/os-keyring`, `rightkit-mcp/agent_mcp-os-keyring`, `rightkit-hooks/agent_hooks-os-keyring`); `host` implies it, so a default-features user is unchanged.
- Requires rightkit-agent-coding-tools 0.1.8 and rightkit-hooks 0.2.11.
- Lint clean without `host`: the Sentinel launch imports, the command-verifier output parsers (`parse_compiler_line` and its helpers, `parse_lsp_finding_line`), `interpreter_read_roots` and the interactive-terminal process kind are compiled only under the `host` feature, the one configuration that uses them, and two `return` statements that only existed for the host-off branch became tail expressions. `cargo clippy --no-default-features --all-targets -- -D warnings` (the build an iOS host links through rightkit-agent-engine-mobile-runtime) now passes. All gated items are crate-private; no public item, feature or behaviour changes.

## 0.1.2 (2026-11-16)

- Requires rightkit-mcp 0.10.0. Names `agent_mcp-os-keyring` explicitly, so the build is unchanged. No behaviour change.
- The package no longer ships `src/steering.rs` (the live steering queue is `api_sessions/steering.rs` in rightkit-agent-server) and `src/evidence_replay.rs`, neither of which `src/lib.rs` declared nor anything called. No public item, feature or behaviour changes; the compiled library is unchanged.

## 0.1.1 (unpublished)

- Requires `rightkit-mcp` 0.9.0 (agent MCP server options, bearer config, prompts and the CodeRight sync; see its changelog).
- Builds against `rightkit-agent-engine-protocol` 0.4.0: the events and approval records it emits leave the new optional fields unset (`effects`, `cost_billed`, `ttft_ms`, `total_ms`, `rate_limit`, `cache_ttl_ms`, `PendingApprovalContext` flat-shape fields), and `seq_of` handles `ToolArgumentsPartial` and `SubAgentOutput`. No behaviour change.

- A tool call that waits for approval is bound by the approvals core's rule: its `PendingApprovalContext` carries
  a mandatory `rightkit_approvals::Binding` (the effect payload digest of the exact final payload, and the
  destination: the call's network host, else the tool) built with `rightkit_agent_engine_protocol::effect_binding`,
  instead of an optional `payload_digest`. Requires `rightkit-agent-engine-protocol` 0.2.0. Decision 4 of the
  2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Agent engine") taken on the
  recommended option, pending the owner's confirmation; design note:
  docs/audits/2026-11-11-shape-matrix/reports/agent-engine-contract-design.md.

## Unreleased

- Builds against the protocol's new `origin` and `phase` fields: the assistant messages and completion events the engine emits carry `origin: None` and `phase: final`. No behaviour change.

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `coderight-engine` (CodeRight).
- Skills come from the host: skill triggers, hints and effect enforcement take the skills a host-installed `rightkit_agent_host_traits::SkillCatalog` reports as triggered; with no catalog installed no skill triggers.
- Synced with CodeRight: approvals wait with no timer and are denied at once when no human client is attached (`Conduit::subscribe_human`, `unattended` / `detached` / `cancelled` reasons); the graduated stall ladder is replaced by a `repeated_call` Ask on the fourth identical call; `ToolPolicyEvent` records for hook blocks and sandbox refusals; session-scoped history snapshots before write tools; `PreModelRequest` / `PostModelRequest` / `PostCompact` / `Interrupt` / `PermissionRequest` hooks; `tool_search` no longer taints content provenance; test-file protection spares new files; auto-approval cache removed; bounded gate and verifier text; `SessionEngine::set_os_sandbox_enforced`; rewind keeps the removed tail for redo.
