# Changelog

## 0.4.2

- Needs `rightkit-memory-client` 0.6, which declares the memory tier and row itself and no longer depends on `rightkit-memory-core` or `rightkit-chat-bridge`.

## 0.4.1

- Fixed: builds with `rightkit-agent-engine-protocol` 0.5.2, whose `ToolCall` has `extra_content`.

## 0.4.0

- Breaking: needs `rightkit-agent-coding-tools` 0.4 and `rightkit-agent-engine-core` 0.5, whose types this API shows.

## 0.3.1

- Fixed: `MobileRuntime::resolve_inbox_work` now acquires the engine mutex before removing the deferred receiver and completes removal and resolution synchronously with no `.await` in between, so cancelling the future while waiting on the mutex never strands the pending call.

## 0.3.0

- Breaking for dependents: needs `rightkit-agent-orchestration` 0.3, `rightkit-agent-engine-core` 0.4, `rightkit-memory-client` 0.4, and types of at least one of them are in the public API.
- Security: `git2` 0.22 with libgit2 2.0 (RUSTSEC-2026-0706). Reading status or a diff still leaves the repository's index file alone, although libgit2 now refreshes it by default.

## 0.2.0

- Fixed: a session id with a path separator or a bare `.` or `..` is refused by `MobileRuntime::new`. Not compiled.
- Fixed: an unreadable journal fails the open instead of reading as empty. Not compiled.
- Fixed: the engine's tool registry applies the same mobile filter as the schema. Not compiled.
- Fixed: a dropped goal audit puts the goal back to its earlier state. Not compiled.
- Fixed: a Foundation Models call past its wall clock fails as a bridge error (iOS only). Not compiled.

- **Fixed** (not compiled): a turn with more events than the conduit holds is journalled whole, and the journal and event drain go on after a gap instead of stopping for good.
- Fix: a file fetched with `lfsFetch` showed as modified, blocked pull, switch, merge and rebase, and could be committed as raw bytes. It now counts as unchanged, keeps its content unless the operation changes that file, and staging an edited LFS file is refused. Not compiled.
- Fix: `push` and `tagPush` sent the pointer of a file added with `lfsTrack` without its content. A push adding an LFS file that origin never had is now refused with the file named, because upload is not supported. Not compiled.
- Fix: a save made to a fetched LFS file while pull, switch or merge was swapping it, or while it was being filled, could be overwritten. The file is now read again right before each write, and a changed one is left alone. Not compiled.
- Fix: staging a hunk of an edited text LFS file committed raw text over its pointer. `stageHunk` now refuses it, as `stage` does. Not compiled.
- Fix: pull, switch, merge and revert silently replaced a file Git ignores when the incoming change added that path. They now stop and name the file, unless it already holds the same content. Not compiled.
- Fix: an app closed while `pull` was downloading left fetched LFS files as pointers. They are swapped only after the download. Not compiled.
- Fix: `stage` could add raw bytes over an LFS pointer while the file was conflicted. It now refuses. Not compiled.
- Fix: the refused push of a new LFS file did not say that reverting it changes nothing. It does now. Not compiled.

- Fix: pull and branch switch update the files. They moved the branch and left the old files, so the next commit undid the pulled changes. Pull takes the current branch's own branch on origin, never another one, and says so when there is none. `diff` shows the changes against the last commit instead of every file, and stops at 512 KiB instead of failing. Not compiled.
- **Security:** the Responses route masks secrets in its request, as the other two routes now do in `rightkit-llm`. Not compiled.
- Additive, moved from a host, not compiled: `binding_c_string` and `receipt_c_string` on the context-off runtime. (bogusyogi/coderight#567)
- `context_off`: the phone context binding, with the schema strings passed in. Moved from a host, not compiled.
- `android::host` and `export_android_natives!`: the JNI surface bound with `RegisterNatives` to a class the host names.
- The `android` feature takes `jni` 0.22.4 boolean arguments as `bool`.

- Requires `rightkit-agent-coding-tools` 0.3.0.
- Requires `rightkit-agent-config` 0.2.0.
- Requires `rightkit-agent-engine-core` 0.3.0.
- Requires `rightkit-agent-engine-protocol` 0.5.0.
- Requires `rightkit-agent-orchestration` 0.2.0.
- Requires `rightkit-llm` 0.9.0.
- Requires `rightkit-memory-client` 0.3.0.
- A successful tool result is journalled as soon as it is published, not at the next batch of events. Not compiled.
- An absolute storageDir outside the app's private folder is no longer described as an app-private path in the error. Not compiled.

## 0.1.3

- Builds against `rightkit-memory-client` 0.2.0. No change to this crate's own API or behaviour.
- OUT-2, EFX-2 and AND-3: written behind switches that are off (#2025).

## 0.1.2 (unpublished)

A superset of CodeRight's private `coderight-mobile-runtime` 0.1.0, so that crate can become a thin static library over this one. **Defaults unchanged** for a host that sets none of the new once-per-process options (module `host_options`; each setter returns `false` and changes nothing when a choice was already made, the first call winning), with the exceptions listed under "Stricter for every host". Every existing `host_mobile_*` C symbol keeps its name and signature; no existing Rust item is removed or re-typed.

New in the Rust API:

- Every C entry point (`ffi`, `team_fleet`, `wasm`) is now also an ordinary Rust function named like its symbol without the `host_mobile_` prefix (`ffi::runtime_new` for `host_mobile_runtime_new`, `ffi::string_free`, ...), carrying the doc and `# Safety` contract; the `host_mobile_*` symbol is a `#[no_mangle]` one-line wrapper around it. A host static library can export its own symbol names by wrapping the Rust functions. New default-on feature `c-abi` gates the crate's own `host_mobile_*` symbols: a host that exports its own names depends on this crate with `default-features = false`, so no second copy of the symbols is linked. `wasm::ExecuteFn`, `wasm::FreeFn`, `ffi::WebkitRenderFn` and `ffi::WebkitFreeFn` are public; `wasm::install_wasm_executor` and `ffi::install_webkit_renderer` are `unsafe fn`s (their callbacks are called from Rust with pointers Rust owns); the C symbol `host_mobile_install_wasm_executor` stays declared without `unsafe`, as before.
- New C symbols: `host_mobile_runtime_resolve_question`, `host_mobile_runtime_resolve_plan`, `host_mobile_audit_log_read`, `host_mobile_install_webkit_renderer`; Rust `MobileRuntime::resolve_question` / `resolve_plan`, `audit_log::read_all`, `llm::assist_client_with_response_format`.
- `RuntimeConfig` gains `bundled_skills_dir` (`bundledSkillsDir`, an absolute read-only skills folder searched after the workspace skills) and `workspace_trust` (`workspaceTrust`: `trusted`, `untrusted`; see below).
- `git`: new typed operations `merge`, `mergeContinue`, `mergeAbort`, `rebase`, `rebaseContinue`, `rebaseAbort`, `conflicts`, `resolve`, `revert`, `stageHunk`, `stashList`, `stashCreate`, `stashApply`, `stashDrop`, `tagList`, `tagCreate`, `tagDelete`, `tagPush`, `log`, `commitDetail`, `progress`, `cancel`; `clone`, `fetch`, `pull`, `push` take an `operationId` for progress and cancellation, a rejected push is an error, a failed or cancelled clone leaves its (previously empty) destination empty, and `status` reports `repoState`. Merges and rebases start only on a clean tree and on an explicit request; nothing is forced; every path is an exact repository path.
- `audit_log`: record kind `authorizationDecision` (`allow`, `deny`, `card`, the policy rule text; never arguments), written for tool approvals and policy denials.
- `interaction` and `subagent` modules: the on-device `ask_user` / `exit_plan_mode` bridge and the in-process, model-only `spawn_subagent` spawner (one child at a time, at most eight iterations, the parent's permission mode, workspace trust, interrupt and remaining cost ceiling, no approval cards, no GitHub or Cloudflare credential, no MCP server, no `ask_user` / `exit_plan_mode` / `spawn_subagent`).
- `small_model`: structured (JSON Schema) answers for follow-up, classify and progress-audit assists, with a plain-text fallback.

Host options (all default `false`): `set_interactive_tools` (wires `ask_user` and `exit_plan_mode`; off leaves both out of the schema), `set_subagents` (wires `spawn_subagent`; off leaves it out), `set_git_loopback_fixture` (a git request may carry `loopbackBase` `http://127.0.0.1:<port>/`; off refuses any request that does), `set_small_model_structured_output`, `set_browser_control_capability` (the capability list names `browserControl` as unavailable).

Naming: the workspace state folder (`.rightkit` by default: runtime storage, skills, runtime-state exclusion from git status and stash), the product name in the system prompts and in the HTTP `User-Agent` of the Responses route (`Agent` by default), and the reference and reflog names git writes (`refs/<host slug>/premerge` and `prerebase`, `<app name> fast-forward pull`, `... merge`, `... pre-merge HEAD`, `... pre-rebase HEAD`) come from `rightkit-agent-config` (`state_dir_name`, `app_name`, `host_slug`), which the crate now requires (0.1.5). For the default host every one of them is the value it had.

Stricter for every host:

- An absent or empty `workspaceTrust` is `untrusted` (the engine default `trusted` is no longer inherited): effectful tools raise an ask instead of auto-allowing under `acceptEdits` and `autoSafe`.
- An approved plan leaves Plan mode only when the session is in Plan mode.
- `host_mobile_git_execute`, `host_mobile_runtime_new` and `host_mobile_runtime_submit` catch a panic and return the error envelope, an error and a failed turn instead of aborting the app.
- The capability report's `wasmCompute` is available only when both the host reports it and the callback is installed (was: the callback alone).
- The journal and the audit log are still best-effort, but the first failure of the process is written to standard error instead of being discarded; the interrupt flag is stored even when no receiver is attached.
- Lint waivers and discarded results removed: the crate-wide `collapsible_match` allow, `let _ =` and underscore-named parameters in the code this release touches.

## 0.1.1 (unpublished)

- Requires `rightkit-mcp` 0.9.0 (agent MCP server options, bearer config, prompts and the CodeRight sync; see its changelog).
- Requires `rightkit-llm` 0.6.0 (provider host settings; see its changelog). No behaviour change.
- Depends on `rightkit-memory-client` 0.1.0, CodeRight's memory client under its new name (it was published as `rightkit-memory` 0.1.x; that name is now the memory engine). No behaviour change. Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation.
- Requires `rightkit-agent-engine-protocol` 0.2.0 (its approval records carry the approvals core's `Binding`, a mandatory digest, instead of an optional `payload_digest`) and `rightkit-agent-engine-core` 0.1.1. Decision 4 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Agent engine") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-engine-contract-design.md.
- Depends on `rightkit-agent-orchestration` with `coding-core` instead of `coding`: it imports only `teams`, `small_model_utility`, `goal_loop`, `session_recap`, `diff_walkthrough` and `watchdog`, none of which needs `rightkit-repo-graph`, so the tree-sitter grammars and the embedding runtime leave its dependency tree. No public API or behaviour change.
- The OS credential store is no longer linked: the crate no longer names `rightkit-llm`'s `agent_providers-os-keyring` or `rightkit-mcp`'s `agent_mcp-os-keyring`, and requires rightkit-agent-coding-tools 0.1.8, rightkit-agent-orchestration 0.1.6 and rightkit-agent-engine-core 0.1.3, which leave it out too. With default features the dependency tree has no `*-os-keyring` feature, no `rightkit-credentials` and no `keyring` package, which an iOS app needs. New opt-in feature `os-keyring` brings it back for a host that has a credential store. No public item changes.

## Unreleased

- Accepted steering a turn did not deliver is kept: collect it with `ffi::runtime_take_undelivered_steers` or `MobileRuntime::take_undelivered_steers` (bogusyogi/coderight#584).
- `ffi::execution_targets` (`host_mobile_execution_targets`) lists each execution target with its label and disclosure (bogusyogi/coderight#580).
- `ffi::runtime_steer` (`host_mobile_runtime_steer`) and `MobileRuntime::steer` give a running turn guidance without stopping it (bogusyogi/coderight#584).
- `ffi::runtime_pending_credentials` and `ffi::runtime_resolve_credential` (and `MobileRuntime::pending_credentials` / `resolve_credential`) list and answer credential requests (bogusyogi/coderight#585).
- Breaking: removed the rollback that reversed nothing: `ffi::branch_plan_rollback`, `ffi::branch_execute_rollback`, their `host_mobile_*` symbols, and `branching::{plan_rollback, execute_rollback, RollbackError, RollbackStep}` (bogusyogi/rightkit#1988).
- Depends on `rightkit-agent-orchestration` with its `coding` feature and imports `diff_walkthrough`, `small_model_utility`, `teams`, `goal_loop`, `session_recap` and `watchdog` from `coding::`, where they live (it did not compile).

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- Synced with CodeRight: the prepaid token-plan credential is removed (`ProviderConfig::token_plan`, `MobileRuntime::token_plan_credential` / `update_token_plan_credential`, the two `host_mobile_runtime_*token_plan_credential` FFI functions, `client_for_with_token_plan`); the image-provider key is again taken from any exact image endpoint.
- First RightKit release, moved from `coderight-mobile-runtime` (CodeRight).
- Skills come from the host: `host_mobile_skills_catalog_list` and `host_mobile_skills_catalog_search` ask the host-installed `rightkit_agent_host_traits::SkillCatalog`; `scope` is now a free-form string and the list is empty when no catalog is installed.
