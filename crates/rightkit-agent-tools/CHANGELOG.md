# Changelog

## Unreleased

- Breaking: `right-ctl qa open` refuses a session without `--suite-root`, and a dev entry that has no data folder of its own (`rightkit_qa_host::isolated`), before it starts or writes anything. It needs `--sha256`, the digest of the file Gate stored, and checks it again before every later start of that file. Such a session copied the owner's data, which QA may not read (Adrian, 2 January 2027). A session that an earlier version opened can still be closed and restored.

## 0.5.5

- `right-ctl qa do` answers a failed order with the cause as its code: the door's own (`request_timeout`, `connection_closed`, a refusal by the app), `qa_no_session`, `qa_app_ended` or `qa_door_closed`. Every one of them was `qa_session`, which is all a tester shows.
- Added: `right-ctl qa second --app <name>` starts the dev app once more beside the session's running one and answers `{"second": {"code": N}}`, for the test of a single-instance app. The start gets a launch file of its own and the argument `--qa-session-second`: the dev entry admits it as it admits `--qa-session`, takes no hold of its own, and runs the app. A start that has not ended in 30 seconds is stopped.

## 0.5.4

- `right-ctl qa close` waits up to 60 s, not 10, for processes the dev app started: a browser that is still closing on a loaded computer is no failure. One that stays is still reported.

## 0.5.3

- Fixed: `right-ctl qa open` leaves no session behind when the system kills the dev app at its start and the app cannot answer for its restore either. Such a session could never be closed.
- `right-ctl qa close` says why the app could not verify its restore, and counts the processes it saw end (`helpers`).
- The README describes the public commands that a shipped app hosts.

## 0.5.2

- Fixed: `right-ctl --suite-root DIR qa open` passes the folder on to the app it starts, in the launch file and as `RIGHTKIT_SUITE_ROOT`. A dev app built with rightkit-qa-host 0.4.0 or older refuses such a session.

## 0.5.1

- Host public commands with signed caller and per-command allowlists outside the dev session.

## 0.5.0

- Require terminal snapshot or isolation information at private session close. A boolean alone, pending recovery or running helpers cannot qualify. Pair with rightkit-qa-host 0.3 and keep the previous binary for hosts still on the old protocol.

## 0.4.17

- Fixed: `right-ctl qa do` exits 1 when a step fails. It printed the failure and exited 0, so a script took a failed journey for a passed one.

## 0.4.16

- Fixed (Windows): `right-ctl qa close` and `qa restart` took about 14 seconds and ended a Tauri app by force, because the close request also closed the window its event loop runs on (`rightkit-child-process` 0.5.23).
## 0.4.15

- Fix: `right-ctl qa restart` and `qa close` ask the dev app to quit at once. They waited 10 seconds before asking, at every restart and every close. An app that does not quit, or has no window to ask, is ended after 2 more seconds a step, not 10.

## 0.4.14

- `speech.transcribe` (`right-ctl <app> transcribe <file>`) also answers `srt` and `vtt`, the captions the speech service already returned. Additive.

## 0.4.13

- `right-ctl qa`: a session lock held for a moment (the copy a just-forked child has until it execs) is waited for, up to 2 s, instead of reported as another command running.
- Security (not compiled): `task_submit` asks nobody, so it takes the job kinds `agent.request` and `storage.snapshot` only. An acting run is `task_act`, which asks the owner. A host that submitted another kind through this tool gives that kind its own asking tool.

## 0.4.12

- Additive, moved from a host, not compiled: `utility_specs::{cleanup_specs, uninstall_specs, assist_specs, inbox_specs, task_specs}`, the tool rows of an assistant's utilities, and `exposure::admit`, one call decided against a list of rows.
- Additive, moved from a host, not compiled: `CommandHostSlot::for_session`; the slot of an owner session serves nothing.
- Additive, moved from a host, not compiled: `FileCommands::run_cli` and `dispatcher` with `CliNames`, a desktop app's whole command line, exit codes included. The contract it prints is built here from the app's `CliDeclaration`: identity and tool summaries are the app's; schemas, effects, exit codes and output conventions are not.
- Additive, security: `exposure::refuse_fields` refuses tool arguments that carry a named field at any depth, for hosts that looked at the top level only. The refusal code is `tool_not_allowed`: a host that answered `not_allowed` maps it. Written, not compiled.
- Additive, moved from a host, not compiled: `file_open::OpenService`, the app's local service for the open command (caller list, gate, path check, delivery).
- Additive, moved from a host, not compiled: feature `file-commands` with `file_commands::FileCommands`, the `info` and `open` command set of an app's command line.

## 0.4.11
- Fixed: on Windows, `right-ctl qa close` starts the restore with no console window.

- Security: `file_open::existing_file` and `checked_open_path` refuse a network or device path from its text, before the disk is asked. On Windows, looking at such a path contacts that server. A file on a mapped drive keeps its drive name, so it still opens.
- `right-ctl qa`: the session's `app.log` holds the dev app's standard output too, not only its errors, and a restart adds to it. `open` and `close` answer its path as `log`.
- `right-ctl qa close` fails while a process the dev app started is still running, and names it. The restore is done and verified before that check.
- Added to the `right-ctl` CLI: `qa restart --app <name>` quits the dev app and starts it again on the session's data. It needs `rightkit-qa-host` 0.1.1 in the dev app; an app that does not accept is not stopped. The library is unchanged.
- Compatible number kept on purpose: `ToolboxProvider` (feature `mcp-provider`, off by default) implements the trait of `rightkit-mcp` 0.11 instead of 0.10. No app and no other RightKit crate uses it; 0.5.0 would move every app that pins the crate.
- Additive, from Prana. `ToolSpec::object`: a tool whose input is a closed JSON object, with a reversible consequence.

- `file_open`: the command-line client that asks a running app to open a file, and the check of the service path it talks to.
- `app_contract`: `AppTool::for_use` and `ToolUse` derive a tool's effect, approval, availability and idempotency from what the call does.

## 0.4.10

- `model_commands`: `ModelCommands` and `CommandHostSlot`, the model-facing command list and the slot that hosts its service. Moved from HeardRight. (bogusyogi/heardright#349)

## 0.4.9

- Added to the `right-ctl` CLI: `qa open`, `qa do` and `qa close`, one agent session on an app's private dev entry point (rightkit#2472). The library is unchanged.
- On Windows the dev app started by `qa open` does not inherit the output pipe of `right-ctl`, so a caller that captures that output is not held until the app ends.

## 0.4.8

- Additive, Breaking: none.
- Added (Grants decision, 7 December 2026, bogusyogi/rightkit#2126 step 1): `grants`, the one grant record. A `Grant` holds a caller's level, scopes, tool patterns and enabled skills (`SkillGrant`, pinned to version and digest) and is revocable. `GrantView` is the read-only view other crates consume (the agent gateway's levels and scopes become views of it; no second grant store). Every change goes to the `GrantJournal`s as a content-free `GrantEvent`. `Toolbox::allow_grant` applies an active grant's tool patterns to the allowlist.
- Added, feature `grants-sqlite` (off by default): `grants::SqliteGrants` keeps the record in the host's SQLite database (`GRANTS_SCHEMA`: `tool_grants`, `tool_grant_scopes`, `tool_grant_tools`, `tool_grant_skills`) with `create`, `import` (a one-time migration keeping times), `set_level`, `set_scopes`, `set_tools`, `enable_skill`, `disable_skill` and `revoke`, one transaction per write.

## 0.4.7

- R11 A24 (Prana TGW-2, bogusyogi/pulse#835): receipts at the tool boundary are kept as typed episodes for Ledger (Membrane memory/03 section 4). `Toolbox::add_episode_sink` and `Toolbox::call_in_episode(caller, name, args, cancel, &EpisodeContext)`; `call` and `call_cancellable` are unchanged and send an episode with an empty context. A `ToolEpisode` records the task reference, objective, expected state, inputs by reference and revision, caller, agent, tool, subject, effect, `EffectStatus` (intended, done, uncertain, reconciled), argument and output key names and output size (never values), versions, `FailureClass`, predecessors and whether they were verified. Unknown stays unknown: a tool that changes something and fails after it started is `Uncertain`, and `verified_postcondition` is left empty for a verifier to fill. With no sink, no episodes are made. Compiled and clippy-clean on Linux.
- R11 A20 (Prana TGW-1, bogusyogi/pulse#835): the seven obligations and the capability fields join the app contract that exists, each optional so every earlier contract still parses. `AppContract.obligations` (`AppObligations`: emits_events, replays_events, states_origin, keeps_raw_record, accepts_delegation, answers_read_back, honours_forget, holds_no_secret; `role()` -> `AppRole::{Sense, Hand, Outside}`); `AppTool.required_scopes`, `cancellable`, `verification` (`AppVerification::{None, Receipt, ReadBack}`), `schema_revision`. The JSON schema gains the same optional properties. **A struct literal of `AppContract` or `AppTool` needs the new fields** (`obligations: None`, and on a tool `required_scopes: vec![]`, the rest `None`).
- F07 (bogusyogi/rightkit#2099): `CTL_SPEECH_ROLE` is `HostRole::Neutral` (rightkit-speech-client 0.5.3) instead of `HostRole::CutRight`. `right-ctl` no longer borrows CutRight's takeover rank: with a Prana host running it planned a takeover it never performs and returned "no service"; it now uses the running host.
## 0.4.6

- Additive, Breaking: none.
- Added (TGW-2): `Toolbox::enable_exposure_table` switches on the reviewed table for every call (off by default, so a toolbox built today behaves as before): the tool's door list, run-profile list and refusals are decided from its spec fields, and a tool that asks once is refused when no admission hook is set to ask. `Toolbox::list_for_caller` and `ToolboxProvider::list` narrow the listing by door and profile, and the provider shows `ToolSpec::sanitized_description`. `ToolRequest` gains `consequence`, `ask`, `target`, `surface` and `agent` for the admission hook. `ExposureTable::insert` adds a row.
- Written, not compiled.

## 0.4.5

- Additive, Breaking: none. Every tool built today lists unchanged: the new `ToolSpec` fields default to the old behaviour and are left out of its serialised form until set.
- Added: a tool spec gains a consequence class (`Consequence`, the four `rightkit-agent-task-contract` effect classes by their wire names), `Ask` (`Never` or `Once`), a target device (`TargetDevice`: this computer or a paired device id; hands only), the doors it is offered on (`Surface`: `EngineRun`, `Cli`, `Gateway`) and the run profiles it is offered to. Builders: `with_consequence`, `with_target`, `for_callers`, `for_profiles`. `ToolSpec::sanitized_description` strips control and invisible characters and caps length; a description is untrusted text and no policy is read from it.
- Added: `RunProfile`, an agent's or specialist's isolation identity (its own tool list and relative files, processes and memory names, derived from its name). `Caller` gains optional `agent`, `surface` and `profile`, set with `with_agent`, `with_surface`, `with_profile`; `Caller::new` is unchanged.
- Added: `exposure::ExposureTable`, one reviewed table built from registered specs (nothing imported at run time) that feeds the engine's child run, the CLI and the gateway: `from_specs`, `rows`, `visible(surface, profile)` and `decide(tool, subject, caller)`. A `Spend` or `Publication` tool that does not ask once, an `IrreversibleDestruction` tool and any permanent-deletion name (`exposure::permanent_deletion`) are refused on every door. The tool crate's `Toolbox` does not call the table yet.
- Written, not compiled.

## 0.4.4 (2026-11-16)

- Added a read-only CLI entry handler for contract JSON before engine initialization; it does not dispatch or authorize tools.
- Added the typed app CLI contract declaration, embedded JSON Schema and effect approval-floor validation. This validates declarations, not runtime behavior.
- Added a typed completed-call journal backed by the required-lock JSONL store.

- Added `serve_commands_with(suite, &AppProfile, ServiceConfig, CommandServiceOptions, handler)`: `serve_commands` with host options for the wire output of the hosted service. `CommandServiceOptions { health_extra, not_allowed_code, invalid_args_code, empty_command_name }`: `health_extra` adds fields after `ok` and `app` in the `health` reply (default none; `ok` and `app` stay the crate's); `not_allowed_code` is the code of every refusal the service makes itself (default `tool_not_allowed`); `invalid_args_code` is the code of its bad-arguments refusal, a missing command name (default `invalid_arguments`); `empty_command_name` is `EmptyCommandName::InvalidArguments` (default: refused as bad arguments before the command policy) or `EmptyCommandName::Policy` (an empty name is judged by the command policy like any other, so a policy that lists no empty name refuses it as not exposed). Codes the handler returns pass through unchanged. `serve_commands` is `serve_commands_with` with the defaults, byte for byte as before.

## 0.4.3 (2026-11-16)

- Requires rightkit-mcp 0.10.0. No behaviour change.

## 0.4.2

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.4.1

- Requires `rightkit-mcp` 0.8.0 (dependency requirement raised; no API change here).

## 0.4.0

- Breaking, hence 0.4.0 (0.3.5 was never published): the `coding_tools` module and its features left this crate for `rightkit-agent-coding-tools`.

- Added: `serve_commands(suite, &AppProfile, ServiceConfig, handler)` hosts the release-side half of `<app>.health` and `<app>.command` on `rightkit-daemon`: it answers `health`, runs `command{name,args}` only when the profile's command policy and the hard exposure rules allow the name (`AppProfile::command_permitted`, now also what the client tools and `batch` use), and refuses every other method with `tool_not_allowed`. The handler gets `(call context, name, args text)`, the args text as the client sent it. `AppProfile::service_config(role, rank, version)` builds the matching `ServiceConfig` (service `profile.service`, `right-ctl` allowed the profile's enabled methods). An app that hand-wrote this service can drop its method, command and args handling. Additive, Breaking: none.
- Added: `AppProfile::with_speech()` (field `speech`) selects which app gets the `speech.*` tools; the built-in HeardRight profile sets it, so `add_app`, `control_toolbox` and `right-ctl heardright transcribe` behave as before. `right-ctl <app> transcribe` follows the profile, not the app name. A hand-built HeardRight profile must now call `with_speech()` to get `speech.*`.
- Breaking (`speech` feature): `backends::speech::speech_tools(suite, role)` takes the caller's `rightkit_speech_client::HostRole` instead of always sending `CutRight`. `add_app` keeps presenting that role (`CTL_SPEECH_ROLE`); `add_app_as(tb, suite, profile, role)` lets an embedding app pass its own.
- `coding_tools`: the web-fetch envelope calls `rightkit_http::wrap_untrusted_envelope` with the same tag and `tool:` prefix as before; output unchanged (#1572).

- `coding_tools`: the `schedule_cron` tool's time zone code (`normalize_time_zone`, `time_zone_offset_minutes_at` and their helpers, 181 lines identical to `rightkit-scheduler::timezone`) is deleted and re-exported from `rightkit-scheduler` 0.1.2 (new optional dependency, on with `coding_tools`). Same results. Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-platform-redraw.md.

- Requires `rightkit-agent-engine-protocol` 0.2.0, whose approval records carry the approvals core's `Binding` (mandatory digest) instead of an optional `payload_digest`. Decision 4 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Agent engine") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-engine-contract-design.md.

## 0.3.3 (unpublished)

- Added (rightkit#421): feature `mcp-provider` and `ToolboxProvider`, a `rightkit_mcp::ToolProvider` over a `Toolbox` for one `Caller` (src/mcp_provider.rs). `tools/list` is `Toolbox::list_for`; every `tools/call` runs `Toolbox::call_cancellable`, so exposure rules, allowlist, schema and admission apply unchanged; refusals are tool-level errors, an unknown tool is `ToolNotFound`; MCP cancellation reaches the tool's `CancelToken`. M22 decision recorded in the spec adjudication. The `rightkit-mcp` dependency no longer enables `agent_mcp` itself (feature `coding_tools` does), and its floor is 0.7.4.
- Added (rightkit#1245): `coding_tools` tool `list_mcp_sources` reports each MCP source's state (`ready`, `no-tools`, `failed`, `pending`) and tool count from `McpManager::connection_states`, without starting a server or calling a tool; sources the channel permissions hide are omitted. Registered in the always-on set (hidden with the other MCP tools when mobile MCP is off).
- Removed test-only code: feature `coding_tools-test-mode`, `local_provider_mock_base` (the `RIGHTKIT_E2E_LOCAL_PROVIDER_MOCK` endpoint redirect; Cloudflare and Fly.io always use their real API base) and `observe_revision_for_tests` (Adrian, 2026-11-03: "make sure no debug assertions in their respective apps/ repos"; "My decision was no unit tests. Only e2e."; "dev mode, is mine. im the fucking owner, my data. no dummy data ... real data. snapshot and restore."). Release behaviour unchanged.

- Added (rightkit#795): a loopback HTTP transport for apps whose control surface is not a `control-<app>` pipe service (CodeRight). `AppProfile::with_http(HttpEndpoint)` / `AppProfile::http` moves the profile's tools onto `POST <path>` with `{"method","params"}` and an `{"ok","result"|"error"}` answer (wire contract `control-http v1`, `src/backends/http.rs`). `HttpEndpoint::new` and `parse` refuse any non-loopback address; an optional bearer token is read from a named file on every call and is never held in the profile, argv, environment or a log. The profile's methods, command policy, batch checks and the hard exposure rules (no paste or pasteboard tool, dictation layer) apply to both transports unchanged. `right-ctl` selects it with `RIGHT_CTL_HTTP_<APP>=ip:port[/path]` (and `RIGHT_CTL_HTTP_<APP>_TOKEN_FILE`). `AppProfile` gains the public field `http`, so a struct literal needs `http: None`; the constructors set it.
- Documented (rightkit#795): an agent host's own model-facing registry is not exposed through `right-ctl` (the README states the exemption); the host applies `exposure::forbidden` to its own tool and command names so the pasteboard rule holds there too.

## 0.3.4
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.3.2

- Fix: `coding_tools` edit tools (`apply_patch`, `edit_file`, `multi_edit`, `undo_edit`, `write_file`) pass the `.rightkit` state directory to `HistoryStore::new`; with the feature on, the crate did not compile against `rightkit-agent-engine-history`. `invoke` for the web-fetch envelope uses `rightkit_http::wrap_untrusted_web_text_coderight`.

## 0.3.1 (unreleased)

- `coding_tools` sync with the product engine: new `computer` tool (Linux desktop control) and `browser_consent` (`browser_open consent=<id>`, reuse of a user's signed-in profile under a revocable receipt); tools declare `write_targets` (the engine writes the restore point, so `edit_file`, `write_file`, `multi_edit`, `apply_patch` and `notebook` no longer snapshot) and `effect_class` / `approval_class` (also on `ToolCapability`); launch hardening (scrubbed credential env, program directories readable in the Linux sandbox, own-session process trees, device and git-config reads); `ask_user` has no timer and keys answers by question index; `tool_search` is lexical only. Removed: `browser_control_*`, `mcp_auth`, `transcribe`, `browser_act secret_ref`, `browser_fetch headless`, feature `coding_tools-embeddings`.
- Feature `coding_tools` (+ `coding_tools-host`, `-code-mode`, `-embeddings`, `-test-mode`, `-test-support`): the agent's coding tool set (file service, edit/undo, shell, search, browser, MCP bridge, web fetch, code mode) moved from CodeRight `coderight-tools`. `invoke_skill` reads skill manifests through the host-installed `rightkit_agent_host_traits::SkillCatalog` (no catalog installed: the file is returned as written).

## 0.3.0 — unpublished staging

- BREAKING: public `rightkit-daemon` types change identity. `control_toolbox` and `add_app` take `&rightkit_daemon::Suite` (`src/lib.rs:39`, `:48`, `:57`), and `CallContextExt` extends `rightkit_daemon::CallContext` (`src/peer.rs:9`, `:18`, `:35`). The daemon dependency is 0.4.0 (`Cargo.toml:23`); published 0.2.0 pins `rightkit-daemon ^0.3.0`. The automation floor moves to 0.6.0 (`Cargo.toml:24`). The speech-client floor stated in the 0.2.1 entry below is now actually in the manifest: `rightkit-speech-client` 0.4.0 (`Cargo.toml:26`, was 0.3.6, whose daemon line predates 0.4.0). The 0.2.1 entries below were never published and ship under this number.

## 0.2.1 — unpublished staging

- rightkit-speech-client floor 0.4.0 (feature `speech`, on by default), following its transcript 0.4 bump. The speech backend is private (only `Suite`/`Tool` are exported), so no public API change.
- **Exposure hardening: camelCase and PascalCase names.** The hard exposure rules split a name into words on every non-alphanumeric character only, so `pasteText`, `getClipboard`, `startDictation`, `recentTranscripts` and `pushToTalk` were one token each and passed (`paste_text`, `start_dictation` were refused). Names now also split on case boundaries (`pasteText` -> `paste`, `text`), acronym ends (`PTTStart` -> `ptt`, `start`) and letter/digit changes (`paste2text`), so every camelCase form is refused exactly like its snake_case form, for tool names, command names, `batch` command steps and `AppProfile::sensitive` command lists. The words `pasteboard` and `clipboard` are also refused anywhere inside a separator-free name (`getclipboardtext`, `READPASTEBOARD`). A name that hides the word inside a longer all-lowercase run (`pastetext`, `pasteurize`) is still judged by whole words. Behaviour change only; no API change. Tests in `src/exposure.rs` and `src/backends/control.rs`.
- **HeardRight lock is by app name.** A profile registered under the app name `heardright` is always treated as sensitive and dictation-protected, so `AppProfile::standard("heardright")` no longer yields `heardright.eval`, `dom`, `ax`, `screenshot`, `wait` or `batch`, and `add_app` applies the dictation exposure layer to it. `AppProfile::allow_patterns` no longer lists a method the profile does not enable. Built-in `AppProfile::for_app("heardright")` is unchanged.
- **Applicability record (M22, PK15-2).** New `applicability` module: `AgentRole` (`client | host | both | absent`), `ApplicabilityRecord { role, entrypoints }` with `from_value`, `from_manifest` (reads the `M22` key of a `rightkit-mandatory.json`), `unverified_entrypoints`, `missing_entrypoint_files` and `has_agent_surface`, `ApplicabilityError`, and `APPLICABILITY_KEY`. The rules match `right-release ownership-mandatory`; the record is report-only. Additive.
- **Tests (PK15-1, PK15-3).** `tests/desktop_tools.rs` drives `desktop.*` through the toolbox over the simulated desktop: status, apps, windows, snapshot (secure values never read), a semantic press, `max_tier=foreground` refused by the gate (`invalid_arguments`) and by the tool (`tool_not_allowed`), an unlisted app and an unconfirmed risky press refused, and a denied approval changing nothing. `tests/negative_gate.rs`: a paste or pasteboard tool cannot register (snake, kebab, camel and Pascal case) and a paste command is refused for a caller allowed everything; HeardRight `eval` and every generic read is refused under the built-in, a method-requesting and a standard profile.
- The package description no longer names `rightkit-qa-driver` (the `<app>.*` backend is `rightkit-qa`'s `control` server).
- **Docs: `<app>.*` is development/QA-only.** The README no longer claims an always-compiled in-app control service in shipped apps; installed apps are driven through `desktop.*` (M22 review, 2026-10-19).

## 0.2.0

- Tool schemas set `additionalProperties: false`; seven QA control methods are exposed.
- BREAKING: HeardRight's dictation, delivery and history bans no longer apply to every app. Pasteboard and paste names stay refused everywhere (`exposure::forbidden`); the dictation layer applies to a profile with `with_dictation_rules()` (the built-in HeardRight profile) or a toolbox app named with `Toolbox::protect_dictation`. `AppProfile` gains the public `dictation` field. `FORBIDDEN_PHRASES` is renamed `DICTATION_PHRASES`, and dictation tokens moved to `DICTATION_TOKENS`.

## 0.1.5 (2026-10-17)

- Added: `validate_args_strict(schema, args)`: `validate_args` plus unknown-argument rejection (a schema without `additionalProperties` is strict; `true` or a schema object opens it). `validate_args` is unchanged. Closes the Pulse `Args::parse` gap (rightkit#515).
- Agent demo contract (feature `demo`, non-default): `demo.request`, `demo.apps`, `demo.snapshot`, `demo.act`, `demo.batch` and `demo.end` as typed client tools over the host service `rightkit.agent.demo`. Per-session token, typed error codes, and a 20-step batch limit. The wire contract is in `docs/demo-contract.md`. The version bump waits for the owner's release.
- `right-ctl demo <tool> [args]` (feature `demo`). A default or release build contains no demo code.

## 0.1.5

- Added: `CallContextExt::peer_executable()` on `rightkit_daemon::CallContext`, returning the verified executable of the calling process (`Option<PathBuf>`), for a consent prompt that must show which program is asking. It runs the transport's own peer check (`CallContext::verify_peer_executable`: pid and start time recorded at accept, connection still open) and reads the executable the OS found; it replaces probing with an impossible path and reading `found_executable` from the error. `None` fails closed (a device caller, an unreadable or changed process, an unsupported platform). A fact for display and audit, not an authorisation. Needs `rightkit-daemon` 0.2.4 (`verify_peer_executable`), so the dependency floor is now 0.2.4.

## 0.1.3

- `batch` and `wait` control methods (rightkit-qa-driver 0.4): one call for many steps, and one call that waits in the page. A batch is checked step by step against the app profile, so a sensitive app (HeardRight) cannot reach `eval`, `dom`, `ax` or `screenshot` through it; `wait` and `batch` count as generic read channels. `screenshot` accepts `inline`.
- One connection per app profile is reused across tool calls (it was one connect and hello per call).
- README: driving an app is documented as one `right-ctl run` or `batch` call, not one command per step.

## 0.1.2

First published release. Earlier 0.1.x versions were internal to the repository and never reached crates.io.

- One typed `Toolbox` for agents: named tools with JSON argument schemas and an effect class, every call passing one gate (hard exposure rules, per-caller allowlist, argument validation, admission hook, journal).
- Tool families: `<app>.*` over each app's in-app control service through `rightkit-daemon`; `desktop.*` over `rightkit-automation` (feature `automation`); browser and speech tools (features `browser`, `speech`).
- The `right-ctl <app> <command>` CLI.
- MCP hosting removed; the agent surface is the CLI contract.
