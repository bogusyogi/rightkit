# Changelog

## 0.4.3

- Requires the task journal and attention releases that no longer link a product's device link (`rightkit-agent-task-journal` 0.3.0, `rightkit-agent-engine-attention` 0.3.0). Not compiled.

## 0.4.2

- A call whose Activity record cannot be written answers `audit_failed` instead of its result; uses rightkit-remote-gateway-tools 0.1.1 (bogusyogi/prana#654).

## 0.4.1

- Settings, owner settings, the protected store, approvals, unlock, the activity trail, folder confinement and the files, terminal, process, screen, app, media and clipboard tools moved to `rightkit-remote-gateway-tools`, re-exported at the same paths. No behaviour change. Not compiled.

## 0.4.0

- Use rightkit-agent-gateway 0.5 and rightkit-agent-tools 0.5. Callers of the MCP server supply ToolSpec from that line.

## 0.3.0

- **Breaking:** `Settings` has a new public field, `transcript_archive`, off by default.
- Additive: owner setting `transcriptArchive` (`Settings::transcript_archive`), off by default.
- Added: `take_over` (`TakeOver`, `Offer`, `PauseAck`, `take`, `publish`, `current`), the chat card that hands one chat's screen to the user. `take` pauses that chat's screen, clipboard, launch, media and fill tools, waits for its running calls, ends a foreground lease and only then has a `PauseAck` (bound to the chat and that pause). Refused until Resume; `screen.act` stays refused until the same chat's own `screen.observe`. Callers that name no chat are refused while any chat is paused. Tested on Linux; not run on macOS or Windows.
- Fixed: a phone send naming a bare id that two kinds of chat hold went to whichever was listed first; it is now refused.

## 0.2.1

- Changed: the approval for `files.patch` and `files.manage` names each file by its full path, and a change that names more than one approval can show is refused.
- Changed: `apps.launch` asks on every door for a Windows program named by its file path; an installed app opens at the local door as before.

## 0.2.0
- Security (not compiled): the page-read grant, the secret-typing page host and the `files.fetch` download host are read with `rightkit_http::parse_url_target` (requires `rightkit-http` 0.4.4).
- Additive, moved from a host app, not compiled: `approvals::ShownRequest::unlock_answer` and `unlock::hub_signed_recovery_params`.
- Moved from a host, not compiled: `approvals::{serve_session_request, outcome_state}`, `cli::REMOTE_TOOL_METHODS`, `owner_settings::{CLI_COMMANDS, TIGHTEN_ONLY}`, `agent_run::NeedAnswer::find` and feature `profile` with `Settings::profile_access`.
- **Breaking**: `cli::act` takes no tool list; it runs the methods of `REMOTE_TOOL_METHODS` that have no command words of their own.
- `owner_door` takes the screen spot and lease method names from `rightkit_automation::screen_methods`; the public names are unchanged. Not compiled.
- Additive (feature `engine-door`), from a host, written, not compiled: `owner_door` (`OwnerDoor::owner`, `OwnerDoor::METHODS`, `approval`, the method names and `APPROVAL_QUERY_METHODS`), the engine's answers to the `remote.*` and `screen.*` methods and to other programs' approval questions. Both take the host's `gate::Gate`: a read-only engine answers none of them, and `owner` refuses every method to a program that is not one of the two owner surfaces.
- Additive, moved from an app, not compiled: `cli::cli_failure` and `memory::runnable_profile_areas`.
- Comments only: the protected keys, prefixes and owner commands name `RightKitSwift`'s `RemoteGatewayPolicy.swift` as the Mac copy.
- Additive, moved from a host app, not compiled: `owner_settings::{hub_challenge_params, hub_signed_params, hub_setting_change}`, `OwnerChannel::take_piped_key` and `unlock::hub_pin_recovery`, the hub's side of an owner's change.
- **Breaking**: `agent_secrets::entry::SecureEntry` has a `ready` field, asked before any secret prompt. Requires `rightkit-owner-approvals` 0.1.6.
- Additive, moved from a host, not compiled: `chat_phone::NoChat`, the refusing stand-in for a build without chat.

- Additive: `agent_run::{stamp_submitter_for, require_identified_submitter, ASSISTANT_MODE_TOOLS, ASSISTANT_RUN_LIMITS, profile_card_kind}`, a host engine's submitter checks, mode tool lists and run limits. Written, not compiled.

- The Windows app no longer keeps its own copy of `settings::PROTECTED_KEYS` and `PROTECTED_PREFIXES`; comments only. Not compiled.
- Security: `apps.launch` read and ran programs and shortcuts on network shares. A network path, a mapped drive or a link that leads to a network path is now refused, and so is a shortcut not named by its full path. A link that leads to a mapped drive letter is not yet refused. Not compiled.
- `files.read` by line: past the first 64 MiB of a file it answered as if the file ended there. It now answers `too_large`. Not compiled.
- Security: an approval could show text in another order than it is typed or run, through direction overrides or invisible characters. Approval summaries blank them, and `chat_term_write` and `chat_start` refuse text that holds them. Not compiled.
- `chat_term_write`: tmux took a final `;` as a command separator, so it was not typed. The text is typed as approved. Not compiled.
- Security: `browser.do` asks for a click on a control named for the Bin or Trash, emptying or discarding. Not compiled. (audit 022-3)
- Security: what counts as a text field is whether it can be written into, not its role (a web page is not one; on Windows a writable cell is); `set_value` is not asked before it writes; `browser.do` asks for a character, Delete or Backspace outside a text field. Not compiled. (audit 022-3)
- Security: outside a text field `screen.act` asks for a letter or digit (a button mnemonic) and for Delete and Backspace; `browser.do` asks for Alt chords. Not compiled. (audit 022-3)
- Security: `screen.act` reads `keys` with the parser that sends them (`space+shift` is Space), asks for Command, Control, Alt and Windows-key shortcuts outside moving, selecting, copy, paste, find and undo, writes text for a named text field without asking, and reads the focus again just before keys are posted. Not compiled. (audit 022-3)
- Breaking: `browser_tools::Intent::Press` has the field `in_text_field`; a Space anywhere else is asked. Not compiled. (audit 022-3)
- Security: `screen.act` judges Space, Return and their chords, also inside typed text and `set_value`, on the control that has the focus when they are sent, not the one of the snapshot: a Tab and then a Space no longer presses Send or Delete without the approval. A focus that cannot be read, or that an earlier key of the same call can move, is asked. Not compiled. (audit 022-3)
- Fix: `term.stop`, the idle expiry and switching terminals off stop a program that never reads its input while a write to it waits. They waited for that write, which could end only with the program, and the stuck expiry then stopped no other session either. Not compiled. (audit 042-3)
- Security: `google.mail_list`, `google.mail_read` and `google.calendar_list` mask secrets as the other tools do, and in a mail also a sign-in code; the answers gain `redactions`. `files.info` gives no `sha256` for a file that holds what looks like a secret and says so in `sha256Withheld`; it still gives size and time. Not compiled.
- Additive, written, not compiled: feature `engine-door` (`engine_door`: `Door`, `RecoverySurfaces`, `take_settings`), `approvals::{item_digest, pending_rows, is_agent_client, withdraw_agent_requests, decline_held, local_proof}` and `unlock::recover_security`.
- Additive, written, not compiled: owner approval list, answer, revoke and check in `approvals` (`owner_list`, `owner_answer`, `owner_revoke`, `owner_check`).
- Additive: `cli` (files, docs, chat read and act command words) and `agent_tools` (routing of memory, Google and page-read tools); written, not compiled.
- Additive, moved from an app, written, not compiled: `agent_secrets::entry` (a login, one-time code or card from the system prompt to the engine), `approvals::ShownRequest`, and `OwnerChannel::{send, run}` with `HubHost` and `HubWords`. Written, not compiled.
- Security: a secret is masked whatever part of it a caller asks for. `files.read` (bytes and lines), `files.info` `tail`, `files.find` in content mode, `docs.read`, `term.*` output for the gateway, `chat_term_read` and the edit hint of `files.patch` looked at the returned part only, so a window that began inside a key returned the rest of it. A window that is not UTF-8 is masked before it becomes base64. A content search and the match of a `files.patch` edit no longer confirm a guess at a secret; an edit whose `old` touches one is `edit_not_found`. `term.read` with a cursor past the end returns nothing instead of failing. With `~/.config` or `~/.cargo` approved, the `gh`, `gcloud` and Cargo credentials in it stay refused (`sensitive_path`). The answers keep their fields. Written, not run.
- `chat_phone::PhoneChat` (a paired phone's chats) and `screen::spot_call`, from the app; written, not compiled.
- Additive, from a host: `agent_run` (feature `agent-run`), the tool-using agent runner behind `AgentRunHost`. Written, not compiled.
- Additive, from a host: `agent_catalog` (the tools an agent run is offered, their schemas, owner switches and no-effect codes) and `agent_effects` (feature `agent-effects`). Written, not compiled.
- Security: the never-typed and never-read rules are now `rightkit_automation::sensitive`, replacing a stale copy. Unspaced Social Security, Social Insurance and Aadhaar numbers are refused; so is any other nine-digit number that could be a Social Security number. "Meeting at 10:30 on Friday" is no longer read as a tax ID. Now allowed: a 4-4-4 number that fails the Aadhaar checksum, and a PAN split apart or joined to other letters.
- **Breaking:** the public API carries `rightkit-google-identity` 0.4 (`Home`) and `rightkit-google-apis` 0.3 (`WritePolicy::limits`). The gateway reads the name a host sets on `rightkit-chat-bridge` 0.3; a name set on 0.2 is not seen.
- Additive: `owner_settings` carries the hub's end of the owner channel, moved from an app: `hub_route`, `OwnerChannel`, `queued_hub_command`, `hub_result_wait` and `take_hub_result`. Requires `rightkit-wait`. Not compiled.
- `safetyRecheck` and `workLinks` are owner-only settings (`PROTECTED_KEYS`).
- The `admit.grants` entries of a device owner challenge carry `relay`, so a Touch ID signer can rebuild the signed grant line (prana#457). Needs `rightkit-device-link-types` 0.1.5.
- Added: `approvals::decide_wide`, `act_granted` and `revoke_act_grants`. The owner's answer for a conversation or always is kept in engine memory and approves later acts of the same tool, door and client as they are filed. A process asking through the socket cannot file an `act:` session.
- Added `screen::spot_frame` and `screen::spot_input` (bogusyogi/pulse#355): while a spot takeover waits, the owner app can give the paired phone a picture of the handed region only and deliver its taps and typing into that window. Requires `rightkit-automation` 0.7.12. Input raises the handed window itself, refuses a tap that another window covers and refuses typing unless the focused element is inside the handed region.
- Added (bogusyogi/prana#339): the Mac owner app command `restorePrevious` (put back the app the last update replaced) is in `OWNER_COMMANDS`, so it is only taken from the owner app's hub.
Written, not compiled.

- `mcp_server` (feature `mcp-server`, off by default): the ChatGPT gateway as a stdio MCP server, `serve(Server)`: the tool table with its schemas and MCP annotations, the strict argument reading, the refusals for tools not offered, and the bounded calls. A host passes its names, instructions and utility tools. Needs `rightkit-mcp` 0.10.3 and `rightkit-agent-tools` 0.4.10.
- `domains`: the specialist book and the gates of the health, finance and people tools. A host installs `set_host_names` first; without a state folder every book operation is refused `storage`.
- `memory::push_call`, `memory::search_call` and `memory::profile_areas`: the gate, the specialist's own scope, and no private scope in any other run's search.
- `google::run_for_agent`, `google_write::run_for_agent` (ten sends an hour, fifty a day), `web_read::read_for_agent` and `browser_tools::agent_gate`: the door and switch checks of those host tools.
- `set_host_names`, `protected_store::flag`.
- `remoteReadOnly` now refuses `memory.push`, `browser.start`, `browser.go`, `browser.do`, `browser.handoff`, `google.mail_draft`, `google.mail_label`, `google.mail_archive`, `google.mail_send` and `google.calendar_add` itself, not only when the host's `HostTools::changes_things` names them.

## 0.1.11

- Requires `rightkit-agent-gateway` 0.4.0 (bogusyogi/rightkit#2126). This crate uses the gateway without its `sql` registry, so nothing changes for it or for Pulse.

## 0.1.10

- Added (A03, Adrian 7 December 2026; bogusyogi/pulse#835): the owner-only setting `assistantModelCallsPerDay` (`settings::KEY_ASSISTANT_MODEL_CALLS_PER_DAY`, in `PROTECTED_KEYS`), your own daily limit on the assistant's model calls, one UTC day. Default 200 (`DEFAULT_ASSISTANT_MODEL_CALLS_PER_DAY`), ceiling 10,000; a value below 1 or unreadable reads as the default. `Settings` gains `assistant_model_calls_per_day`. A host passes it to `rightkit-assist` 0.1.2's `PollHost::model_calls_per_day`. Owner-only because raising it lets the assistant spend more.
- Fixed (Prana CLI-3, bogusyogi/pulse#821): the crate's tool manifest (`data/remote-tools.json`) had fallen behind Pulse's `core/remote-tools.json`, so `run` refused `memory.search`, the seven `browser.*` tools and the eight `google.*` tools as `unknown_tool`, and `memory.push` as `not_built`, before a host's own tool hook could run them; the agent's in-app tools never reached Pulse's handlers. The 16 rows are added (product names made neutral) and `memory.push` is built with its engine method. None is offered through the gateway (`gateway` stays unset, as Pulse's rows say). A host without a tool hook still answers `not_built` for them.

## 0.1.9

- Added (bogusyogi/rightkit#2055): the Prana owner-only settings `agentSpecialists`, `agentMemoryScoped` and `ruleDeviceConfirm` (`settings::KEY_AGENT_SPECIALISTS`, `KEY_AGENT_MEMORY_SCOPED`, `KEY_RULE_DEVICE_CONFIRM`) join `PROTECTED_KEYS`, and `agentDomains` joins `PROTECTED_PREFIXES`, so every `agentDomains*` switch is owner-only.

## 0.1.8

- Added (bogusyogi/pulse#701): the owner-only setting `ownerCheck` (`both` default, `hello`, `pin`; `settings::KEY_OWNER_CHECK`, in `PROTECTED_KEYS`). With `hello`, a PIN answer to an unlock, a device approval, an approval or a protected-setting change is refused `pin_not_allowed` while an owner-check key (Windows Hello or Touch ID) is enrolled; with no key enrolled, or an unreadable owner-check state, the PIN still works, so the owner is never locked out. Choosing `hello` with no key enrolled is refused `owner_key_missing`, and choosing `pin` with no PIN set is refused `pin_not_set`. Saving a login or card (`agent_secrets::put`) keeps accepting the PIN in every mode (`unlock::confirm_pin_unrestricted`), because it has no Hello path. Leaving `hello` loosens (needs the owner check). With `pin` a signed owner check still verifies. `Settings` gains `owner_check`. PIN management (`pin_set`, `authorise_recovery`) is unchanged.
- Added (bogusyogi/pulse#701): `unlock::pin_is_lost`, true when the engine recorded a PIN as set and its credential item is gone, so a host can show the lost state before any PIN call.
- Fixed (bogusyogi/pulse#701): a lost PIN can be reset with an enrolled owner-check key. `remote.security.recover` (`authorise_recovery`) now verifies its `recover` signature first against the enrolled owner-check keys (Windows Hello, or the Mac's Touch ID or login-password key; no PIN needed, before or after a restart) and falls back to the proven approver keys. The challenge, the signed action (`pulse.recover.v1`, the new PIN's digest) and the engine-process client are unchanged, so the Mac notch's existing signature still works. The `pin_lost` and `recovery_needs_proof` texts no longer say Windows Hello cannot sign a reset. `rightkit-owner-approvals` is unchanged (0.1.4).
- Fixed (bogusyogi/pulse#654): a call whose Activity record cannot be written answers `audit_failed` instead of its result (`Logging::Required`); it used to answer unrecorded.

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
