# For the RightKit agent: the specific changes CodeRight's plan needs

3 December 2026. One document. It replaces the earlier `RIGHTKIT_MEMBRANE_AND_CODERIGHT_DELTAS.md`, whose owner paragraph predates Adrian's answers.

**Why RightKit gets a document at all.** Nothing here is about Pulse's product; that went to Pulse. This exists because CodeRight's engine code lives in RightKit crates: `coderight/engine/` is twelve thin members over 55 exact-pinned crates. When CodeRight's plan says "fix the output reducer", the file is in this repository. One Membrane item is here for the same reason: the Pulse-specific discovery code is in `rightkit-memory-client`.

This does not ask RightKit to define or change its role. It is not permission to build, run or publish. Read the cited lines before acting; confirm any quoted ruling in Adrian's transcript.

Read at: RightKit `9d7c557`, CodeRight `6ce5868`, Pulse `3a9e52f`.

## A. Gaps inside crates CodeRight already links

In CodeRight's priority order.

| # | Crate and file | What was read | What is asked | CodeRight package |
|---|---|---|---|---|
| R1 | `rightkit-agent-coding-tools/src/code_mode/` | CodeRight's design note: the first stage decides reach from `is_read_only()`, which is true for network and interactive tools, so a script can read a secret and send it out | A closed local-read allowlist enforced at dispatch. Refuse network and interactive tools directly, by alias and by nesting. First security item; code mode is not released until its journey passes | SBX-2 |
| R2 | `rightkit-agent-coding-tools/src/output_compaction.rs:251-257` | `apply_command_rule` has one arm: `git status`. The rest of the reducer is sound | Rules for cargo build, check, test and clippy; pytest and unittest; jest, vitest and tsc; npm and pnpm install; git log, diff and push; pip. Each keeps every failing name, error location and the exit status, collapses repeats with a count, and ends with the handle of the full output. Deterministic | OUT-2 |
| R3 | `rightkit-agent-coding-tools/src/registry/lazy_loading.rs:68-80, 306-341` | Off Anthropic routes, a promoted tool is added to the tools array and a 16-schema recency window removes older ones. Either edit changes the provider's cache key (CodeRight #430) | Ruled shape: a small basic set always sent, plus one tool that lists what else is available at that moment and calls it by name. The extras may come and go; the list sent to the model never changes. So: return the schema from `tool_search` and dispatch through one fixed entry, and stop binding promoted tools into the block. A host option for the default per route. `mcp_call` already works this way | TSB-2 |
| R4 | `rightkit-agent-server/` (the child budget default) | CodeRight's sessions contract: a child agent is stopped at $0.10 a call by default, with 44 such stops recorded | Remove the default money cap (ruled: no ceiling by default). Keep call, concurrency and wall-clock caps. Persist reservations across a restart | ORC-3 |
| R5 | `rightkit-agent-coding-tools/src/effect_receipt_store.rs:14-19` | The undo conflict ledger is a process-wide map. A restart forgets it | Persist receipts in the session store, bounded per session as today. Refuse a rewind while another session holds a lease on an overlapping folder | EFX-2 |
| R6 | `rightkit-agent-server/` | No `runtime-budget.json` and no `continuous` key. `docs/RUNTIME-BUDGETS.md` says an always-on crate declares and measures; the app-side adoption check is wired and lists no crate | Declare the server always-on with ceilings, a `status` pointer and a bench that prints the `RESULT budget` line. The ceilings come from CodeRight's baseline measurement | KRN-2 |
| R7 | `rightkit-agent-server/src/daemon/idle_eviction.rs`; CodeRight `STATUS.md` Q-7 and B-27 | About 4.8 MB a session recorded as never released; the eviction loop is written, unbuilt and unmeasured. Resume loads the whole event log | Build and measure eviction in the same window as R6. Fold the log on resume in bounded memory | KRN-2, EFX-2 |
| R8 | `rightkit-llm/src/agent_providers/anthropic_client.rs:50-67`; engine core `read_cache.rs` | One retention for every breakpoint. `client.rs` sends `prompt_cache_key` only. The environment overlay re-sends every refresh (STATUS B-35). The read cache skips the concurrent path (B-34) | Retention per breakpoint class. OpenAI's cache options where documented. An unchanged environment gives an identical prefix. Concurrent duplicate reads share the cache | CCH-2 |
| R9 | `rightkit-agents/src/driver_host/host_options.rs:57-61` | CodeRight sets `windows_job_best_effort` on, so a vendor CLI that cannot join its job runs without the limit | Put the child in the job before it runs, so the strict setting can be the default | SBX-2 |
| R10 | `rightkit-agent-coding-tools/src/sandbox/windows_appcontainer.rs` | CodeRight's contract measured 14,252 sandbox profile mappings on one machine and no call to `remove_unused_appcontainer_profiles` | Call the sweep at start and when a workspace is released | SBX-2 |
| R11 | `rightkit-agents/src/driver_host/` | Drivers for claude, cline, codex, commandcode, cursor, grok; an `agy` harness; an ACP transport. No file names Muse | Ruled routes: Claude through the SDK protocol (exists), Antigravity through its CLI (the `agy` harness), Muse through its CLI (a new driver). A capability record per driver with three values, the probe and the vendor version. No Codex CLI driver work: Codex is reached by native sign-in. Grok Build later | DLG-3 |
| R12 | `rightkit-agent-server/src/api_sessions/sse.rs`, `auth.rs`, `api_health.rs` | CodeRight's client contract records (31 October): silent retry forever, an empty 404 for a non-live session, cursor edge cases, one global rate bucket, a token accepted in a URL, three unstated bypasses of the bearer gate, no build version on health | Implement revision 2 of the wire contract once CodeRight writes it. Recheck each defect at head first | WIR-2 |
| R13 | `rightkit-agent-server/src/provider_client.rs:634-700` | No marker for dropped context; the pull's reason is discarded; a context-off turn leaves no durable receipt | The marker, the kept reason and the receipt | CTX-2 |
| R14 | `rightkit-agent-engine-core/src/engine_loop.rs`, `rightkit-terminal-ui` | Four rulings in CodeRight's sessions contract without journeys | A progressing stream may pass 180 seconds; one iteration budget on every route and for children; Esc on a question declines only the question; a `/btw` side question is read-only on the shared prefix | TUI-2 |

| R23 | `rightkit-agent-server/src/api_sessions/` | No entry point for a delegated coding request. Pulse holds two approval scopes today and will add a coding one | Accept Prana's typed request through the existing authenticated transport: correlation and idempotency ids, workspace, effect ceiling, limits. Return the session id and a durable receipt; a repeated id returns the same session, a conflicting payload is refused. CodeRight alone settles effects. Opens after Prana's window CW3-A | DEL-3 |
| R24 | `rightkit-agent-engine-runtime-middleware/src/lib.rs:289-451` | Every record rewrites the whole span store file and eviction sorts it (CodeRight STATUS B-30); a throttle exists, the rewrite remains | Append or batch, with bounded eviction. Same window as R6 | KRN-2 |
| R25 | `rightkit-agent-policy/src/`, the shell tool | CodeRight STATUS B-17: killing the owning daemon is denied lexically and indirection still passes; `daemon.port` is in the deny lists but the shell and Bypass path is unverified | Deny by process identity, not by command text, and prove the token file unreadable from the shell in every mode | SBX-2 |

## B. Crates that exist and CodeRight does not link yet

| # | Crate | What CodeRight will do | What is asked | CodeRight package |
|---|---|---|---|---|
| R15 | `rightkit-mesh`, `rightkit-device-link-core` | Give its ServiceHost an endpoint under Pulse's device circle, after Prana's window CW2b | A way for a second host to register a method table and protocol name without the `pulse-link` feature | LNK-2 |
| R16 | `rightkit-agent-engine-mobile-runtime`, `rightkit-android` (0.3.4 staged, 0.3.3 published) | Build an Android app that mirrors the iPhone, engine included (ruled) | An Android surface on the mobile runtime beside its C interface; publish `rightkit-android` 0.3.4; say how a second app uses the mesh FFI's Android joiner | AND-3 |
| R17 | `rightkit-approvals` (in CodeRight's locks at 0.2.2) | Carry a paired device's proof over the binding CodeRight already computes | A device `Proof` over the link and a display payload by reference, if Prana's APR-2 does not add them | APR-3 |
| R18 | `rightkit-daemon` | Serve the desktop and CLI over the current-user-only pipe or socket (ruled), after the phone link | CodeRight's manifest notes the pipe transport cannot serve its HTTP daemon. Say what is missing | WIR-3 |
| R19 | `rightkit-spend` | Reserve before fan-out and unattended runs only when the owner has set a limit | An optional feature on the orchestration crate that takes a ledger, off by default | ORC-3 |

## C. Membrane: one file

Ruled on 3 December: Membrane is a shared runtime whose source and product stay in Pulse; a CodeRight-only machine may use it through one-shot calls; no resident without Pulse.

Most of what that needs is already neutral in this repository and should not be touched: the state root (`rightkit-context-runtime/src/paths.rs`), the suite shared root (`rightkit-roots/src/suite.rs`), the resident's discovery file (`rightkit-context-client/src/lib.rs`). Create no new framework, registry, store or installer.

| # | What is asked | Where |
|---|---|---|
| R20 | Replace the Pulse-specific binary discovery (environment override, `notch-state.json`, `resident.json`, the Helpers path) with the location Pulse's delivery proposal names. Verify owner, artifact and protocol; a binary's own word is not enough | `rightkit-memory-client/src/membrane.rs:11-13` |
| R21 | Replace the single reason `off: pulse not installed` with typed outcomes: disabled, absent, incompatible, untrusted, unavailable | Same file, line 24 |
| R22 | Keep one-shot semantics: a request that was certainly not sent may use the same-store path; an uncertain write is never repeated | `rightkit-context-client` |

These wait on Pulse's delivery proposal and on Adrian's yes to it. CodeRight's packages MBR-1 and MBR-3 wait on them.

## D. Coordination, no code

1. **Prana's windows** republish crates that are in CodeRight's locks: `rightkit-agent-engine-attention`, `rightkit-agent-tools`, `rightkit-agent-task-contract`, `rightkit-approvals`, `rightkit-credentials`, `rightkit-browser`, `rightkit-agent-local-models`, `rightkit-agent-skills`, `rightkit-agent-recipes`, `rightkit-scheduler`. CodeRight repins after each window. The changes must stay additive for it.
2. **CodeRight's engine lock is wrong at head** (`6ce5868`): `engine/Cargo.toml:75` pins `rightkit-credentials` at `=0.5.12` while `engine/Cargo.lock` holds 0.5.11, and the lock carries `rightkit-sandbox` twice, 0.6.5 and 0.7.0. CodeRight's PIN-0 owns the fix; the gate may refuse the build until then.
3. **Grok Build.** Three ports here come from `xai-org/grok-build`: the shell command parser in `rightkit-agent-policy`, image-history eviction in the engine core, and the worktree pool in the tools crate. The donor was merged with Cursor's harness on 30 November. When the public repository syncs past that date, diff the three areas against the pin (`8adf9013`).
4. **The RightKit working tree handed to this review was incomplete**: 192 of 237 crate folders. The commit's objects were complete and were read instead. Most likely an interrupted upload.

## Where CodeRight's plan is

`CodeRight_Final/`: `BINDING_DELTA.md` section 5 (corrections with evidence) and section 7.1 (depend or extend), `DISPATCH_BOARD.md` sections 4, 6 and 9, and the work orders named above.
