# Changelog

## 0.4.1

- New `session_memory` module and `registry/core_diet`.
- Re-exports `harness_options`, `syntax` and `test_change_flag` from `rightkit-agent-tool-spi` and `symbol_index` from `rightkit-agent-tools-vcs`, where the modules the comparison added now live.
- Carried from CodeRight's harness comparison (branch `ooga` of bogusyogi/coderight). Not compiled.

## 0.4.0

- Breaking: BrowserStore holds type-erased sessions.
- Requires `rightkit-pdf` 0.5.0.

- Internal restructure, same public API: `include!` fragments are real modules and no source file exceeds 2,500 lines.

## 0.3.3

- Security: `git2` 0.22 with libgit2 2.0 (RUSTSEC-2026-0706). Reading status or a diff still leaves the repository's index file alone, although libgit2 now refreshes it by default.

## 0.3.2

- Security: `rquickjs` 0.15, whose QuickJS fixes use-after-free bugs (RUSTSEC-2026-0709). A script that gets stuck after an `await` is still stopped at its deadline.
- Additive: `BrowserSession::console_error_count`. Not compiled.
- Fixed: `git_write` push stops after 10 minutes: the sideband and negotiation steps abort, and a timeout says the remote may still have taken the push. Not compiled.
- Fixed: copy and move keep a replaced destination for undo only when it is UTF-8 and at most 8 MiB; otherwise the answer says undo cannot restore it. Not compiled.
- Fixed: the `git_lfs_fetch` schema names the pointer paths committed in HEAD, which is what the fetch accepts. Not compiled.
- Fixed: `config` set keeps every key under concurrent sets, and a crash no longer truncates `agent-config.json`. Not compiled.
- Fixed: `context7` percent-encodes non-ASCII text as UTF-8 and always clamps `tokens` to 1..=20000. Not compiled.
- Fixed: `run_program` refuses before any program effect runs when no context worker exists and the fallback is off. Not compiled.
- Fixed: `dev_tunnel_proxy` refuses a second concurrent start for one session and provider. Not compiled.
- Fixed: `git_lfs` skips ignored trees on a repository with no commits; cached objects are not downloaded again; a non-HTTPS object address is refused. Not compiled.
- Fixed: `git_clone` runs off the async runtime, sends the GitHub token only to GitHub, and a failed clone into the workspace root keeps the root. Not compiled.
- Fixed: `git_history` masks secrets in commit messages; `git_read` status lists at most 500 entries; `git init` creates nothing outside the workspace through a link; `branch_switch` leaves HEAD on the old branch when a checkout is refused. Not compiled.
- Fixed: `github` `create_pr` without `base` uses the repository's default branch. Not compiled.
- Fixed: a completed handoff no longer blocks the next one, and a poisoned handoff lock no longer panics. Not compiled.
- Fixed: `list_files` stops after 5 seconds and says so. Not compiled.
- Fixed: `cloudflare` config never prints its API token in Debug output. Not compiled.
- Fixed: `cloud_workspace::retire_runs` drops a session's runs, and each run keeps at most 10,000 events. Not compiled.
- Fixed: edits over 10 MB match exactly only, receipt summaries are capped at 4 KiB, settled batches leave no journal file, unused path locks are dropped, `finalize_artifact` with its option on refuses an artifact with no verdict, and `git_merge` records changes made before a failure. Not compiled.
- Security (not compiled): Fly.io app, machine and volume names cannot name another resource; the revision of a folder covers every byte of its files.
- Fixed (not compiled): `browser_open` refuses while the operator has paused the workspace (`browser::set_store_paused`); a browser it opened during a pause acted on.
- **Security** (not compiled): an image reaches the model only from `ToolResult::image_data_urls`, set by the image tools, and arrives fenced as a tool's; a `data_url:` line in any tool's text is no longer attached.
- Fixed (not compiled): `merge_abort` puts back only what the merge changed; it was a hard reset that also dropped unrelated work.
- Fixed (not compiled): staging a change over 256 KiB reported a failure although it was staged.
- Fixed (not compiled): Fly.io `list_apps` asked a wrong address and `destroy_machine` lost `force=true`; the query was sent inside the path.
- Security (not compiled): the file tool never deletes, trashes or moves the workspace folder itself, approved or not.
- **Breaking:** the `github` tool takes its API address from `ToolContext::github_api_base` (https only, default github.com), no longer from a `base_url` argument.
- What the candidate holds on top of the published 0.3.1.
- Dev tunnel stop and status now find a tunnel started by another tool instance in the same session. Not compiled.
- A write or edit is refused, not recorded over an earlier unknown receipt, when the session's receipts cannot be read. Not compiled.
- GitHub tool: owner and repo must be plain names, and path, branch, ref and state values are encoded so they cannot reach another endpoint. Not compiled.
- Cloud endpoint check reports reachable only when the credential is accepted; a 401 or 403 is not reachable. Not compiled.
- Computer tool results no longer repeat the screenshot as base64 text; the image is attached once. Not compiled.
- git_diff reports files over 1 MiB as binary instead of loading them into the diff. Not compiled.
- LFS object IDs must be lowercase hex, as the LFS spec requires; uppercase IDs are refused. Not compiled.
- Requires `rightkit-pdf` 0.4.0. Not compiled.

## 0.3.1
- Security fixed, not compiled: the destructive-input guard of `process` `input` judges what the agent typed since its last line end together with the new input, again when input held for a typing person is written, and a refused call writes nothing. A key is no longer refused by itself, so editor and pager keys go through (rule and limits: README, "Typed input guard"). Not compiled.

- Security fixed, not compiled: the destructive-input guard of `process` `input` judges what the agent typed since its last line end together with the new input, again when input held for a typing person is written, and a refused call writes nothing. A key is no longer refused by itself, so editor and pager keys go through (rule and limits: README, "Typed input guard"). Not compiled.
- Security fixed, not compiled: when a line held two secrets, such as a JSON password and token, only the first was masked; every one is masked now, and a quoted object key such as `"key": "PROJ-1234"` is no longer masked. Not compiled.
- Security fixed, not compiled: a fetched or mask-checked JSON pair such as `"api_key": "..."` and an env line such as `DB_PASSWORD=...` were not masked, so the value reached the agent. Both forms are masked now; ordinary prose is not. Not compiled.
- Data loss fixed: with a command in the background, a late or unrelated turn end could end the running turn, and a turn start abandoned half-way lost the command's tracking. A turn now ends by its own id (`new_file_tracking_turn`, `begin_turn_file_tracking(session, turn)`, new `settle_turn_file_tracking`), and a start or end that is abandoned still finishes. Not compiled.
- Data loss fixed, not compiled: after `cp big.mp4 assets/ && rm big.mp4` (or a cross-volume move, or gzip) a rewind deleted the only copy. When content a command removed or overwrote cannot be put back, no new file is removed; they are named. Not compiled.
- Data loss fixed, not compiled: a driver's background command could let a rewind undo your own edit, also for a driver with no turns (new `settle_file_tracking_outside_turn`). Not compiled.
- Fixed, not compiled: `rm -r conf && echo x > conf` lost the removal of the files in `conf`; a workspace that is a link had no new files removed by a rewind. Not compiled.
- Fixed, not compiled: a retired skill copy in a later folder served its files; with more than 400 configuration files the guard could rewrite an unchanged script and drop its executable bit. Not compiled.
- Data loss fixed, not compiled: a rewind after a shell command could delete a file the command had not created (one that only stopped being ignored, or a moved file too large to hold). Only a file that was absent before and was created, or comes back elsewhere, is removed; the others are named.
- Data loss fixed, not compiled: with a command in the background, a rewind could undo earlier turns' work and your own edits. Each turn is recorded from its own start; what changes between turns is named and left alone. Hosts must call `begin_turn_file_tracking`, `background_changes_since_turn` and `rebase_background_file_tracking`.
- Data loss fixed, not compiled: with more than 400 configuration files the guard could remove one that had always been there.
- Fixed, not compiled: a PTY command's changes are recorded; the verifier's read-only shell and the configuration guard refuse background and PTY commands; a command does not run when its `workdir` cannot be entered; a retired skill serves none of its files.
- Security fixed, not compiled: typed input (`process` `input`) to a background shell skipped the destructive guard, so a refused command such as `rm -rf /` ran when typed into a running shell in Bypass. The guard now refuses that input with "Blocked by destructive guard", also when control keys such as Ctrl-C come first, and the daemon self-protection check applies to it. Not compiled.
- **Security:** typed input still passed `kill -9 -1`, `kill 0`, the host's `stop` command, `sh x.sh` on a catastrophic script, and `rm -rf /` behind a control or arrow key. It now gets the shell tool's command refusals, and line-editing keys that change the typed text are refused. Not compiled.
- Typed input: a command behind an open quote and Ctrl-C ran unchecked, and clearing the line with Ctrl-U before typing was refused. Text after Ctrl-C or Ctrl-D is now checked on its own, and an erase key is refused only when text comes before it. Not compiled.
- Fixed, not compiled: `browser_fetch` ran HTML extraction on every text type, so raw source, JSON and plain text lost their tags and indentation and were joined onto one line. Only HTML and XHTML go through the reader now. Not compiled.

## 0.3.0
- **Security:** resolving a merge conflict at a path that is a link wrote to the file the link led to, also outside the workspace. The link is now replaced by the resolved file. Not compiled.
- **Security:** `browser_act action=upload` gives a page no file that the agent may not read. The read deny list (`.env`, keys, configured globs) did not hold there, so a page could be handed such a file and send it on. A path relative to the workspace now works too. Not compiled.

- **Security:** in auto-safe mode the `github` tool could merge or open a pull request and post comments with no approval card. Each action that changes GitHub now asks. Not compiled.
- **Security:** with network, `media_fetch` and `web_extract` took a cloud-metadata or LAN address, any scheme, and a model-chosen `binary` or `extra_args`. The address must now be `http` or `https` and pass the `browser_fetch` guard, and `binary` and `extra_args` are refused on a media launch with network (still ignored under the hardened argument rules). Redirects and DNS inside the program are not checked. Not compiled.
- `recursive_fetch` stopped after one page when the start address redirected to another origin (`http` to `https`, bare domain to `www`), and a `#top` link could fetch the start page twice. It now crawls the origin the start page ended on, once per page. Not compiled.
- Linux: with `shell_withhold_secrets`, a launch given network in a Strict workspace (the media fetch tools) could read the withheld secret files. They stay withheld. Not compiled.
- Windows: one stuck process blocked every sandboxed launch on the machine for good. The lock is now one per granted folder and one for the loopback list, and gives up after 60 seconds. Not compiled.
- A write refused on a file with a line over 2,000 characters asked to read the same range again, which could not help. It now names the line and asks for an exact `old_string`. Not compiled.
- Every printed `repl` result started with a blank line. It no longer does. Not compiled.
- `recursive_fetch` left multi-line scripts and styles in the text, resolved relative links against the site root, followed `mailto:` and `javascript:` as pages and recorded error responses as pages. Each is fixed. Not compiled.
- `media_fetch` and `web_extract` ran without network in a default session, so they could not reach their URL. These two now launch with network: under the Strict tier their process runs as Workspace-Write, the sandbox's way of giving network; the other media tools are unchanged. Not compiled.
- Windows: the `lsp` tool picked the shell script npm installs beside `typescript-language-server.cmd` and `pyright-langserver.cmd`, which cannot be started, and reported the server as available. A bare name now means `.exe` or `.cmd`. Not compiled.
- `read_file` recorded a file as fully read although it had cut a long line (and, with the fixed caps, counted the "line truncated" rows as lines), so `write_file` could drop text never shown. A read with a cut line is partial now; `edit_file` still works on such a file. Not compiled.
- **Security:** a PTY child (`shell` with `execution_channel: "pty"`, the operator terminal) inherited provider keys, daemon tokens and licence variables on the Linux and Windows backends and on the streamed Windows PTY without a sandbox. Every PTY now drops what a piped launch drops, with or without `set_scrub_inherited_credentials`; the streamed Windows PTY without a sandbox leaves such a name set to an empty value. Not compiled.
- Linux: a confined vendor driver could not open `/dev/null` or read the name-lookup files, so it failed or could not resolve hosts. It gets the device and `/etc` file lists the Strict shell already has: write `/dev/null`, `/dev/zero`, `/dev/full`; read `/dev/urandom`, `/dev/random` and `/etc/{gitconfig,alternatives,ld.so.cache,passwd,group,nsswitch.conf,hosts,resolv.conf,localtime}`. Not compiled.
- Windows: when two processes ran confined commands in one workspace, the first to finish removed the sandbox's access, and the other's command got "access denied". The file grant and the loopback exemption are now removed only when no process in the session still uses them; if only readers remain, write is removed. Not compiled.
- `research_report` renumbered sources when a URL was given twice, so the `[n]` citations in the text named the wrong source. Every source keeps its number; a repeat points to the first. Not compiled.
- The Python `repl` on Windows read code with the ANSI code page, so non-ASCII text was written wrongly or ended the session. It runs with `-X utf8`. Not compiled.
- A `repl` session was ended, and its variables lost, when anything other than the helper's reply reached its output: a child process, a raw write, `console.info` or `console.table`. Replies are marked, other output is returned as stdout, and Node's whole console is captured. Not compiled.
- With lazy loading, a `tool_search` with no query loaded the names in its index and could use up the session's 48 places, so a later search loaded nothing. Only what a query finds is loaded now; core tools are never counted and eager tools take no request slot. Not compiled.
- `schedule_cron` crashed on a step of zero (`*/0`) and refused comma lists and month or weekday names that the runner accepts. It checks an expression with `rightkit_scheduler::time::validate_cron` now; stored schedules are unchanged. Not compiled.
- New `shell::WriteGrantSandboxAdapter`: the native sandbox with one extra folder a program may write (`granting`; Linux, macOS). **Breaking:** `repository_root::worktree_add_refusal` takes the granted folders as a list. New `repository_root::{settled_folder, in_open_temporary_folder, worktree_data_refusal}`, which name that folder without following a link later and say why a repository cannot have one. Not compiled. (audit mailright-006-1)
- **Security:** `repository_root::linked_worktree_source` believes a worktree's `.git` file only when the repository it names has that worktree, and never names a folder inside the worktree or the parent of a shared folder that is no `.git`. New `shell::WriteGrantSandboxAdapter::settled` (all systems) holds a launch to resolved folders: one that was swapped for a link, even for the moment in which the sandbox is prepared, refuses it. New `linked_worktree_data`: git's folder for a linked worktree. Not compiled.
- `workspace_checkpoint` keeps at most 200 checkpoints per workspace, and of file versions that only they hold at most 2 GiB; the oldest automatic ones go first, then those made by hand, record and ref together. Besides these it keeps the newest one of a session and the way back from a restore of the last seven days, and each one with a file no newer checkpoint has. None goes whose removal frees nothing. `CheckpointRecord` gains `sequence`. Not compiled.
- Data loss fixed: `schedule_cron` erased every other schedule's bot profile, recipe and unknown fields when it registered or cancelled one, and wrote back schedules deleted elsewhere. It uses `rightkit_scheduler::store` now. A trigger that names a time zone keeps it when the call names none. `schedule_cron_tool::ScheduleLifecycleState` is `rightkit-scheduler`'s. Not compiled.
- Fix: `workspace_checkpoint` keeps files that git tracks although `.gitignore` names them. A checkpoint left them out, and a restore then deleted them, with the edits. A restore leaves what is staged as it was, and does not start when the workspace as it is now cannot be saved first. Each checkpoint has a ref (`refs/<slug>/checkpoints/<id>`), so `git gc` no longer deletes it. Not compiled.
- Fixed: `invoke_skill` no longer finds a skill in a later folder that is retired in the first. Not compiled.
- Fix, not compiled: `ocr_onnx` uses tesseract when the operating system has no text recogniser. Before, the missing recogniser was reported as a failed read. (bogusyogi/coderight#567)
- **Security:** `task_create` starts its command through the `shell` tool, so the destructive guard, the permission check and the content check hold for it. It started the command directly before. Not compiled.
- **Security:** a `schedule_cron` script has the shell's class and its destructive guard, and `repl` code needs approval in auto-safe mode. Both ran there without a card. Not compiled.
- New `tool_statement`: what each built-in tool acts on (files, commands, addresses), for permission rules and approval cards. A background `shell` result carries the shell's id as `process_id`.
- **Security:** `image_generate` masks secrets in the prompt it sends. Not compiled.
- `apply_patch::native_patch` gives a patch in the tool's own format, as the tool will read it, for approval previews; `apply_patch::patch_files` lists the files in it.
- `read_file` reads a PDF's text from its page structure through `rightkit-pdf` instead of scanning the raw bytes for text-like tokens. An encrypted PDF is an error that says `unsupported`; pages whose text cannot be decoded or read are named (bogusyogi/coderight#567).
- **Security:** the Windows loopback code loads `FirewallAPI.dll` from System32 only. The PDF reader in `read_file` no longer panics on a multi-byte character, counts only page dictionaries, and reports a PDF as encrypted only when its trailer or cross-reference stream says so.
- **Security:** `view_image` compares whole folder names (a workspace `/work/app` no longer admits `/work/app-secret`) and refuses a path outside the workspace, or one with `..`. `worktree_enter` and `worktree_exit` refuse a network path and a path or branch that git would read as an option; on Windows a path needs a drive letter or is relative.
- **Security, breaking:** the `lsp` tool no longer takes `server_path` and `server_args`; they started any program as a read-only call. No language server starts without the user: a server named in a workspace's `lsp.json` needs its own approval of exactly its path, arguments and extensions, and a server found on `PATH` needs the user's permission for the workspace. Both are set with `lsp_tool::save_lsp_settings` and kept outside the workspace. Until then the symbol index is used and the status source is `approval-needed` or `not-allowed`. `lsp_tool::load_lsp_workspace_config` returns an error for a file it cannot read. `LspStatusView` has `discovered_allowed` and `config_error`. Relative `PATH` entries are skipped.
- Breaking: `browser_consent::imported_profile_name` is gone; `rightkit_browser::imported_profile_name` is the one rule for it. Two browser profiles never share one private copy. Requires `rightkit-browser` 0.3.17.
- `list_mcp_sources` names the `needs-auth` state (#1245).
- The capability catalog's `apply_patch` description is the tool's own, with its worked example (bogusyogi/coderight#554).
- The capability catalog's `computer` description is the tool's own again.
- `worktree_pool` refuses, with the reason and before git starts, a workspace whose git data lies outside the folder the sandbox lets git write to: a subfolder of a repository, or a linked worktree. New `repository_root::worktree_add_refusal` (feature `host`).
- Breaking: `cloud_workspace::ExecutionTargetDisclosure` has six new fields (`shell_tools`, `background`, `spend`, `retention`, `deletion`, `credentials`), filled by `disclosure_for` (bogusyogi/coderight#581).
- With `shell::set_anchor_children_to_parent`, a managed PTY child (an operator terminal) has its process group tied to the host, so it no longer survives a killed daemon (CodeRight cr#500).
- That tie now covers the terminal's whole session, so jobs an interactive shell put in their own process groups die with the host too (coderight#448). Needs the `rightkit-child-process` release with `tie_session_to_parent`.
- The session tie also covers the streamed PTY backend (`shell::set_managed_pty_streamed`) on macOS and Linux, which was still left untied (coderight#448).
- A piped launch through `process_launch` (an operator process without a terminal) ties its whole session to the host as well as its group, so job-control jobs no longer survive a killed daemon (coderight#448).
- Requires `rightkit-agent-config` 0.2.0.
- Requires `rightkit-agent-engine-protocol` 0.5.0.
- Requires `rightkit-child-process` 0.5.19.
- Requires `rightkit-llm` 0.9.0.
- Requires `rightkit-scheduler` 0.4.0.

## 0.2.9

- `write_file`, `edit_file` and `multi_edit` name their effect receipt in a successful result (`Effect receipt <id>.`). `undo_edit`'s `target_receipt_id` is documented as taken "from a prior write_file/edit_file/multi_edit result", but no result carried it, so a bounded undo could not be asked for.
- Requires `rightkit-llm` 0.8.0 (dependency requirement raised for the breaking `codex_originator` return; no API change here).

## 0.2.8

- With `shell::set_sandbox_policy_confinement` on Linux, a launch whose tier keeps the network (Workspace-Write, which Bypass also maps to) has it again. `SandboxConfig::rightkit_policy` set the network only when denying it, and `rightkit_sandbox::SandboxPolicy` denies it by default with the strict seccomp allowlist, so every such shell, background shell, native launch and streamed PTY got `socket()` refused with EPERM. The policy now says `NetworkPolicy::Allow` when the request does not deny the network.
- New `task_tools::durable_task_nodes(workspace_root)`: the durable task graph as protocol nodes, in id order, for the engine to publish after a task tool changes it.
- Command-aware output compaction folds a run of three or more identical non-blank lines in the output of a command it has no rule for (a progress line a build prints over and over) into one copy and a count, as it already did for the commands it knows. The full output stays recoverable through the handle, which is appended whenever the folding shortened the text. Before, an unrecognised command's output reached the model whole, so 181 copies of the same progress line spent the context.

## 0.2.7

- The request's tool block lists the base tools sorted by name, then the deferred tools `tool_search` promoted, in the order they were first promoted. Before, the whole block was sorted by name, so a promoted tool landed mid-way through it and every byte after that point changed; a prefix cache (OpenAI-style automatic caching, which keys on the request bytes) lost the rest of the block and everything after it at each promotion. A promotion now appends. New `PromotedToolState::promotion_rank`. The per-call schema window (`scoped_for_request`, the 16 most recently scoped) is unchanged.
- `wait_for_subagents` reports a child stopped by `interrupt_subagent` as `cancelled` again. The daemon now appends the child's structured result to the interrupt text (`sub-agent interrupted` then `[sub-agent result] {..}`), and the exact match on the text missed it, so the child read as `failed`.
- The shell's exec-boundary guard no longer reads a here-document's text as commands. `cat <<'EOF'` followed by lines that mention `shutdown -h now` or `rm -rf /` was refused ("`shutdown -h now` runs a file that contains a catastrophic command") although the text is data handed to `cat`. The guard's clause reader now takes the word after `<<` (or `<<-`, quoted or not) as the delimiter and skips the lines up to it; a here-string (`<<<`) stays an operand, and the lexical guard (`catastrophic_reason`) still judges a here-document fed to a shell (`bash <<EOF`).

## 0.2.6

- The `apply_patch` description ends with a worked example, a one-line change to `src/greet.py` with a context line above it, and says that every file is checked before any is changed, so a patch with a line that does not match is refused and nothing is written (bogusyogi/coderight#554).
- The exec-boundary destructive guard names the clause it refused: "`sh x.sh` runs a file that contains a catastrophic command". Before, the message said only "a file that this command runs".

## 0.2.5

- A foreground shell command is stopped with its whole session when the future running it is dropped before the command was reaped. A turn interrupted by a session kill drops its tool call instead of signalling the call's cancel channel, so before, the shell and anything it started (`sleep 300 & …; wait`) kept running after the kill (bogusyogi/coderight#287 DFX-03). The cancel and timeout paths are unchanged.
- `run_program` reports `run_program timed out` when a program is stopped at its deadline by the interrupt handler (a synchronous endless loop such as `while(true){}`). Before, the caller got QuickJS's own uncatchable-exception text (bogusyogi/coderight#259).
- Requires rightkit-child-process 0.5.17 (`signal_session`).

## 0.2.4

Linux shell sandbox fix (rightkit#2220). With `shell::set_sandbox_policy_confinement` on, the local shell could not start `/bin/sh` (`EACCES`): read paths map to `SandboxPolicy::allow_read`, which carries no execute.

- `SandboxConfig::allow_exec` and the `allowed_exec_paths` field: read plus execute. `allow_read` is read only under both Linux confinement paths; before, the crate's own Landlock ruleset gave every read path execute.
- The local shell config, the native launch adapter and the vendor-driver config name the system program folders, the program's own folder and the host executable with `allow_exec`.
- `PreparedLandlock::new` (crate-private) takes the exec paths. Adding a public field to `SandboxConfig` breaks a caller that builds it with a struct literal; `SandboxConfig::new()` and `Default` are unaffected.
- Tests: `local_config_runs_bin_sh` and `read_only_path_is_not_executable`, under both confinement paths.

## 0.2.3

Harness calibration, first part (bogusyogi/orthic#42 HRN-5). Additive; with the new option off the tools behave as 0.2.2.

- `tool_options::set_sequential_thinking_on_request`: `sequentialthinking` becomes a deferred tool, loaded through `tool_search` when the model asks for it, instead of shipping its schema on every request. Off by default.

## 0.2.2

A defect that destroyed user work (bogusyogi/orthic#42, EFF-013). `git_write` `discard` forced a checkout of the given paths and stored no restore point, so the uncommitted work it overwrote could not be put back.

- `discard` now stores a restore point for every file it overwrites before the checkout, in the session's history store, where file writes keep theirs. `undo_edit` on a discarded path writes the uncommitted bytes back exactly; a session rewind restores every discarded file and removes again a file the discard brought back.
- With no restore point nothing is discarded: the call fails with `history_unavailable`. A changed path that is not a regular file (a symlink, a folder where a file was) is refused by name. Before 0.2.2 both were overwritten.
- The checkout is limited to exactly the files that got a restore point: the tracked files under the given paths that are edited or deleted in the working tree. Untracked files are not touched, as before.
- The discard stores an effect receipt before the first file is touched and finishes it after, like a file write (EFX-2), so a bounded `undo_edit` of an earlier receipt is refused once a discard has touched the path.
- Result: `effect` gains `discarded` (the files overwritten, relative to the repository), `restorePoints` and `undo`. `paths` and `applied` are unchanged. A discard of paths with nothing to discard answers `applied: true` with `discarded: []`.
- The full tool description no longer says a discard loses uncommitted edits permanently.

No public item is removed or re-typed. Compiled and tested on Linux by GitHub CI only; not run on Windows or macOS when written.

## 0.2.1

Additive: no public item is removed or re-typed, and a host that sets none of the new options behaves exactly as 0.2.0 does, except where an item below says otherwise. Written and reviewed by reading; not compiled when written.

Options that turn an environment read off (once per process, `false` until the host sets it, the setter returns `false` when a choice was already made; defaults unchanged, the variable is read as before). When on, the variable is not read at all. A release build sets these:

- `tool_options::set_node_env_disabled`: `repl` does not read `<PREFIX>_NODE` (the Node executable it starts).
- `tool_options::set_browser_no_sandbox_env_disabled`: the browser does not read `<PREFIX>_BROWSER_NO_SANDBOX` (starts Chrome without its sandbox when run as root); a root launch is refused and the refusal does not name the variable.
- `tool_options::set_context7_api_base_env_disabled`: `context7` does not read `<PREFIX>_CONTEXT7_API_BASE`.
- `tool_options::set_web_search_url_env_disabled`: `web_search` does not read `<PREFIX>_WEB_SEARCH_<PROVIDER>_URL`.
- `tool_options::set_skills_dir_env_disabled`: the `skill` tool does not read `<PREFIX>_SKILLS_DIR`, and its description does not name it.
- `tool_options::set_resource_profile_env_disabled`: `local_resource_profile_from_env` does not read `<PREFIX>_RESOURCE_PROFILE` and returns Practical.
- `tool_options::set_workspace_trust_store_env_disabled`: `attach_verdict` and `finalize_artifact` do not read `RIGHTKIT_WORKSPACE_TRUST_STORE` and accept the trust store only under the state root. `rightkit-agent-config` still reads that variable itself in a `host` build.
- `shell::set_sandbox_tier_env_disabled`: the shell and the launch adapters do not read `<PREFIX>_SANDBOX_TIER` (the operator's sandbox tier, which can disable confinement).
- `<PREFIX>_MESSAGES_DIR` already has `tool_options::set_send_message_fixed_dir`; `<PREFIX>_SHELL_WITHHOLD_SECRETS` only strengthens a control and has no option.

Environment names this crate reads, all with the host prefix from `rightkit_agent_config::env_name` unless noted (a host declares each in its release manifest): `NODE` (`repl_tool/helpers.rs`, executable), `BROWSER_NO_SANDBOX` (`browser.rs`, weakens a control), `CONTEXT7_API_BASE` (`context7.rs`, endpoint, `host`), `WEB_SEARCH_<PROVIDER>_URL` (`web_search.rs`, endpoint, `host`), `SKILLS_DIR` (`skill_tool.rs`, data root, `host`), `MESSAGES_DIR` (`send_message.rs`, data root, `host`), `RESOURCE_PROFILE` (`process_resource_authority.rs`, resource limits), `SANDBOX_TIER` (`shell/result_sandbox.rs`, weakens a control), `SHELL_WITHHOLD_SECRETS` (`shell/execution_helpers.rs`, Linux, strengthens a control), `QUAL_EFF006_FAULT` (`file_service.rs`, only with `host` and `qualification`), `INTERNAL_RICH_PARSER_WORKER` and `INTERNAL_RICH_PARSER_DOWNSCALE` (`rich_parser_worker.rs`, the private worker protocol, set by this process for its own child; the first is a token gate), `RIGHTKIT_WORKSPACE_TRUST_STORE` (`attach_verdict.rs`, fixed name, `host`), and the standard `http_proxy`/`https_proxy`/`all_proxy`/`no_proxy` and upper-case forms (`browser.rs`, the egress proxy's upstream), `PATH`, `PATHEXT`, `HOME`, `USERPROFILE`, `SystemRoot`, `DISPLAY`, `XAUTHORITY` (operating-system lookups). The launch environment key `<PREFIX>_SANDBOX_READ_ROOTS` is read from a launch's own environment, not the process's, and only interpreter install directories are honoured. `rightkit-agent-config`, `rightkit-mcp` and `rightkit-llm` read further names in a `host` build through their own `host-env` features.

Without `host` (iOS):

- Images are scaled to the provider's longest edge again when `tool_options::set_images_downscaled(true)`, with the same bounded decode as before (declared size over 40 000 000 pixels is sent as it is, decoder allocation capped at 256 MiB). `image` (PNG and JPEG only) is now a dependency of every build, not only `host`.
- `rightkit-sandbox` is taken with `default-features = false, features = ["execution"]`; its `pty` feature (and with it `rightkit-pty` and `openpty`) comes only with `host`. `execution` stays in every build because `ToolContext` carries its launch-adapter types.

Host-named strings. Computed at use time from `rightkit_agent_config::{app_name, host_slug}`; the default host's bytes are unchanged. A host named `CodeRight` (`CodeRight`, `coderight`) gets what CodeRight's own crate wrote:

- `User-Agent`: `<AppName>/0.1` (`Agent/0.1`, `CodeRight/0.1`) for `browser_fetch` and the crate's HTTP clients, `<AppName>/0.1 web_search`, `Mozilla/5.0 (compatible; <AppName>/1.0)` for the crawler, and `<slug>/1.0` for GitHub (`rightkit-agent/1.0`, `coderight/1.0`).
- Workspace checkpoints: the private gitconfig and index files in `.git` are `<slug>-checkpoint.gitconfig` and `<slug>-checkpoint.index`, the commit identity when no git identity is configured is `<slug>-checkpoint <checkpoint@<slug>.local>` (auto-commit: `<slug> <auto-commit@<slug>.local>`), where `<slug>` is `rightkit-agent` for the default host and the host's slug otherwise. Existing checkpoints are found by their record file `<state dir>/checkpoints/<commit id>.json` and restored from the commit object by id; neither the author nor the private files are consulted, so checkpoints made under another name stay listable and restorable. The private files are scratch (the index is deleted after each snapshot, the gitconfig rewritten), so an older one left behind is harmless.
- The REPL traceback file name `<<slug>-repl>`, thread names `<slug>-run-program-js`, `<slug>-pty-reader`, `<slug>-pty-writer`, the worktree temp folder `<slug>-wt-<name>`, the native launch backend `<slug>-native-policy`, the tunnel default label `<slug>-dev-tunnel`, the visible-window error `could not resolve the <slug> executable path`, the legacy `spawn_subagent` `visible` text `` `<slug> attach` ``, and the product name in the tunnel, cloud-workspace and Fly image texts.
- Left as they are: the Windows AppContainer profile owner prefix `rightkit-agent.sandbox.workspace.*`, its `Temp\rightkit-agent` alias folder and its `\\.\pipe\rightkit-agent-appcontainer-*` pipes (operating-system objects and access-control entries, whose rename would orphan entries), the default `set_shell_notice_label` text (the host sets it), and `PROCESS_RESOURCE_PROFILE_ENV` / `SANDBOX_READ_ROOTS_ENV` (the default names; read the `*_env_name()` functions).

## 0.2.0

Taken from CodeRight's private tools crate so that crate can be deleted (bogusyogi/coderight#567). The two had diverged both ways; this release is a superset. Breaking, so a minor release: `FileService::copy_with_intent` takes the workspace root as a fourth argument, `SubagentSpawnOptions` gains `queue_when_full`, `bare`, `fork`, `handoff_summary` and `tool_call_id`, `ToolContext` gains `advisor`, `SendMessageTool`, `SkillTool`, `TeamCreateTool`, `TeamDeleteTool` and `ScheduleCronTool` are built with `new()`, and the two unused crate-private helpers `spawn_windows_appcontainer` and `local_sandbox_config_with_home` are gone. Written and reviewed by reading against both sources; not compiled when written. CodeRight's unit tests are not ported.

Host names: every state-folder and environment name in the crate now comes from `rightkit_agent_config::{state_dir_name, env_name, app_name, host_slug}`, so the defaults are unchanged and a host that names itself gets its own. Name the host before the first tool, registry build or `rich_parser_worker::run_if_requested`. `PROCESS_RESOURCE_PROFILE_ENV` and `SANDBOX_READ_ROOTS_ENV` stay as the default names; read `process_resource_profile_env_name()` and `sandbox_read_roots_env_name()`.

New once-per-process options, all `false` until the host sets them (defaults unchanged):

- `tool_options`: `recursive_fetch_capped_output`, `browser_fetch_markdown_text`, `browser_compact_observations`, `search_workspace_grep` (the `search` tool on `rightkit-search`), `git_write_full_description`, `repl_eval_timeout`, `refuse_unenforced_resource_limits`, `task_store_merged`, `attach_verdict_confidence`, `send_message_fixed_dir`, `spawn_subagent_extended`, `tool_search_on_demand_description`, `tool_schema_strict_enums`, `code_mode_uncompressed_fallback`, `capability_catalog_newer`, `schedule_cron_sunday_seven`, `mcp_listing_newer`, `mcp_definition_pins` (trust-on-first-use pins for MCP tool definitions through `rightkit-agent-config` 0.1.5), `skill_files_and_search`.
- `shell`: `shell_exec_boundary_guard`, `shell_refuse_unenforced_path_deny`, `shell_background_follows_session`, `sandbox_rerun_grant_unix`, `native_vendor_own_executable_read`, `strip_parent_claude_session_env`, `sandbox_policy_confinement`, `managed_pty_streamed`, `sandbox_strict_driver_profile`, `process_lease_ack_counts`, `background_output_base64_when_lossy`, `shell_approval_for_remote_content_only`, and `set_extra_scrubbed_env_names`. `set_shell_protect_config_files` now selects only the restore guard; the looser "only remote content needs approval" rule is the separate option.
- `sleep_tool::set_sleep_honours_cancel`.

For every host (stricter, or a fix):

- `recursive_fetch` compares parsed origins; the prefix test accepted `https://a.com.evil.com` for `a.com`.
- The EFF-006 crash-window fault hook in `file_service` is compiled only with `host` and the new `qualification` feature; it was in every `host` build.
- MCP error text and binary-resource text are framed as untrusted, and only the canonical Pull tool skips the untrusted wrapper.
- The browser sends Chrome's non-loopback traffic through a loopback egress proxy and refuses an `https`, `socks` or unparseable upstream proxy; owned browsers are closed at exit.
- Media tool output is capped per stream; `git_merge` checks the write-deny rules and reports its write targets; `durable_write` classifies `.mcp.json`, hooks, MCP, config, policy, permission-rule and schedule files; a confined copy refuses symlinks and stays inside the workspace roots.
- `task_create` never reuses an id on disk; a workspace restore takes a `before-restore` checkpoint first.
- Skill files are read up to 256 KiB, only from regular files, and a skill with frontmatter is refused when no `SkillCatalog` is installed.
- GitHub `add_comment` without `confirm` is refused before the token is read; Cloudflare and Fly actions are validated before the credential card.
- On Windows `release_pinned_read_roots` also releases `rightkit-sandbox`'s pins; the visible subagent window's whole process tree is ended with it.
- `browser_fetch` JavaScript rendering honours the cancel signal; iOS gets a host-installed WebKit renderer (`install_webkit_renderer`).
- `time` zones follow daylight saving rules.
- `BgShell::try_lease_snapshot_now` reads the lease without blocking or panicking; background output is read in 64 KiB chunks; `set_anchor_children_to_parent` also ties the child's process group and acts on macOS.
- New: `advisor_tool`, `mcp_tools::direct`, `edit_helpers::{edit_only_inserts, edits_only_insert}` public, `SpawnRuntimeKind::HostNative` also reads `code_right_native`.

Dependencies: `rightkit-search` 0.4.6 (`workspace-grep`), `rightkit-agent-config` 0.1.5, `rightkit-child-process` 0.5.16.

## 0.1.9 (2026-11-16)

- Takes the file-tool behaviour of a host's newer in-tree tools crate, each part behind a once-per-process option in `tool_options` that is `false` until the host sets it (the setter returns `false` and changes nothing when a choice was already made). With none set, every description, schema, result and refusal is 0.1.7's, and the registry's schema digest is unchanged. `set_edit_read_discipline`: `read_file` records the windows it returns and reading a file in successive windows from line 1 to the end counts as a complete read (a window that skips lines, or only the last window, never does; the refusal names the next offset to read); an `edit_file`, `multi_edit` or `apply_patch` edit whose text matched exactly or through a HashLine anchor needs no earlier read and is bound to the revision observed before the edit was computed, an edit that matched only through the whitespace or punctuation tolerance needs a complete current read, a write made on a complete read or creating a file leaves a complete read behind, and `apply_patch` observes the file instead of recording a read the model never made; the `read_file`, `edit_file`, `multi_edit` and `write_file` descriptions say so. `set_read_file_windows`: `read_file` scales its caps for a model window under 131 072 tokens (new `ToolContext::model_window_tokens`, `None` by default), takes `allow_large` (1 MiB, no line cap), answers a file with a NUL byte in its first 8 KiB with a binary-file notice and no read receipt, and names the right line to resume at. `set_edit_file_newer`: `edit_file` and `multi_edit` refuse a file over 10 MiB, count the places a replace-all changed and name the tolerant rung of an inexact match, say "already applied" when old_string is missing and the new text is present, keep the file's indentation on a tolerant match, write CRLF only where the matched text or the whole file uses it, name a non-UTF-8 file as the reason it cannot be edited, and refuse a `multi_edit` entry missing `old_string` or `new_string`. `set_edit_test_file_additions`: an exact, insert-only edit that adds whole lines before or after the matched text of a protected test file goes ahead instead of asking. `set_apply_patch_newer`: `apply_patch` accepts a Codex patch (`Update File` and `Add File`; `Delete File` and `Move to` are refused; `Add File` of an existing path is refused), reads a context line of one space plus `---`, `+++` or `*** ` as that text, refuses text before the first header, a header with no lines and an envelope marker used as a path, locates a run of old lines as one contiguous block, keeps each line's own ending (a CRLF file stays CRLF) and refuses a target over 10 MiB. `set_list_files_newer`: `list_files` globs stop `*` and `?` at `/`, walk in path order (a listing cut at `max` is the same every time) and end a truncated listing with a hint. `set_images_downscaled`: `view_image` and `read_file` scale a PNG or JPEG over 2 000 pixels on its longest edge to 2 000 (`host` feature; the rich-parser worker is told through its environment; a declared size over 40 million pixels is not decoded, and the decoder may allocate at most 256 MiB).
- Unconditional: `edit_file`, `multi_edit`, `undo_edit` and `apply_patch` evaluate the permission policy on the resolved workspace-relative path (as `write_file` and `read_file` already did), not the caller's spelling, so a symlink alias or `..` form of a protected test file no longer escapes the policy. The `apply_patch` nearest-line hint skips lines over 1 024 bytes and looks at most 20 000 lines ahead (its edit-distance table grew with the product of two line lengths). New public items: `FileService::record_read_window`, `observe_when_unread`, `require_read_receipt` and `write_with_receipt_intent_from`; `ToolContext::model_window_tokens`. The `host` feature now also enables the optional `image` dependency (PNG and JPEG only).

## 0.1.8 (2026-11-16)

- Breaking for a host outside this repository that relied on the implied OS keyring: the crate no longer names `rightkit-mcp`'s `agent_mcp-os-keyring` or `rightkit-llm`'s `agent_providers-os-keyring` unconditionally, so a build with default features no longer links the OS credential store (`rightkit-credentials`). New feature `os-keyring` adds both; `host` implies it, so a `host` user is unchanged. A host without `host` that needs the keyring names `os-keyring`. Nothing in the crate's own code needs the keyring, so no item changes.
- New host option `shell::set_shell_withhold_secrets` / `shell::shell_withhold_secrets`, once per process, `false` until the host sets it (the setter returns `false` and changes nothing when a choice was already made); the environment variable `<prefix>_SHELL_WITHHOLD_SECRETS=1`, with the prefix of `rightkit_agent_config::set_env_prefix`, turns it on too. Linux, Strict tier, `host` feature: the native command adapter's Landlock ruleset withholds the workspace's `.env`, `*.pem`, `daemon.port`, `daemon.lock` and `<state dir>/runtime` (found by a bounded walk: 8 folders deep, 20,000 entries, `.git`, `node_modules` and `target` skipped), so `cat .env` is a sandbox denial. Landlock cannot deny beneath an allowed folder, so each folder on the path to a withheld file keeps its write rights but not read and execute, and a file a command creates there cannot be read back by that command until the next launch. `SandboxConfig` gains `withheld_read_paths` and `withhold_read`. Off, the grant is exactly 0.1.7's.

## 0.1.7 (2026-11-16)

- New host option `shell::set_shell_change_diff` / `shell::shell_change_diff`, once per process, `false` until the host sets it (the setter returns `false` and changes nothing when a choice was already made). Off, the shell tool's output, schema and file effects are exactly 0.1.6's. On, the workspace is read before each shell command and compared after it (up to 20,000 files of at most 1 MiB, 256 MiB in all; `.git`, `node_modules`, `target`, `.venv`, `__pycache__` and `.rightkit` are skipped, as are files the workspace's ignore files exclude): every file the command changed, created or deleted gets a restore point in the session's history (`rightkit-agent-engine-history` 0.1.3 byte snapshots, so a rewind restores it exactly), a file that could not get one is named in a `[<label>: no restore point could be stored for ...]` notice, and a `[<label>: changed by this command]` notice with the unified diffs (at most 5 files and 4 KiB; `.env*`, binary and over-1 MiB files are named, not shown) is appended. `<label>` is `set_shell_notice_label`. A `run_in_background` command is recorded when it exits or when the host calls the new `shell::settle_background_file_tracking(session_id)` (feature `host`) at the end of a turn or before a rewind.
- Bounded reads: the files the change record compares and records after a command are read at most 1 MiB; a larger file is named as too large to diff and its post-command state is recorded by streaming.
- `undo_edit` restores a snapshot's bytes exactly (a snapshot that is not valid UTF-8 restores instead of failing to read), and refuses to restore an older snapshot over a file the newest edit created. For valid UTF-8 snapshots with no created-file marker above them the result is what 0.1.6 produced.
- Requires `rightkit-agent-engine-history` 0.1.3.
- The package no longer ships `src/browser_control.rs` and `src/mcp_auth.rs`, two tool files that `src/lib.rs` never declared and the registry never registered. No public item, feature or behaviour changes; the compiled library is unchanged.

## 0.1.6 (2026-11-16)

Takes the shell and sandbox-adapter behaviour of a host's newer in-tree tools crate. Every item is behind a once-per-process host option that is `false` until the host sets it (setters return `false` and change nothing when a choice was already made, as with `set_anchor_children_to_parent`), so with no option set every launch, schema and result is what 0.1.5 produced. Set them once at start-up, before the first tool call. A host that wants the newer behaviour turns them on.

Launch adapters and the shell tool (`rightkit_agent_coding_tools::shell`):

- `set_scrub_inherited_credentials`: children of `NativeCommandSandboxAdapter` (Linux and macOS), the shell tool's foreground command and the non-Linux PTY launch no longer inherit a credential, daemon-token or licence variable from this process's environment; a variable the launch sets itself stays.
- `set_harden_children`: Linux children lose `LD_PRELOAD` and `LD_AUDIT` and get a core-dump limit of 0 before exec (macOS drops `DYLD_INSERT_LIBRARIES`), registered before the sandbox hooks. Also applied to launches through `process_launch`.
- `set_honour_disabled_sandbox_tier`: one tier rule for `NativeCommandSandboxAdapter` on every OS (an operator-disabled tier runs unconfined; a network-requiring launch keeps filesystem confinement without the Strict network denial; Windows network access follows the tier).
- `set_session_scratch_tmpdir`: shell commands (foreground, PTY and background) get `TMPDIR`, `TEMP` and `TMP` pointing at `<workspace>/.rightkit/tmp/<session>` (`background` for background shells), with a `.gitignore` of `*` beside it.
- `set_shell_workdir` (a `workdir` argument in the `shell` schema), `set_shell_strict_timeout` (a zero, negative, fractional or non-numeric `timeout_ms` is an `invalid_request` error), `set_shell_report_output_on_kill` (the last 8 KiB of each stream and a hint on a timeout or cancel), `set_shell_stop_leftover_processes` (a bounded wait for pipes held open by processes the command left running), `set_shell_head_tail_capture` (first and last 4 MiB of a stream instead of the first 64 MiB), `set_shell_password_prompts` (with a person attached, a password prompt is answered through the masked credential card and redacted from the output; the command's timeout does not run meanwhile), `set_shell_protect_config_files` (changes a command makes to hook, config, MCP, policy, rule, skill and instruction files are undone when the session's content is not the user's, and remote content alone requires durable-write approval), `set_shell_verifier_read_only` (a `verifier` toolset gets a read-only shell), `set_shell_refuse_unenforced_resource_limits`.
- `set_shell_notice_label`: names the host in the bracketed notices the options above add (default `rightkit`).
- Unconditional: `NativeCommandSandboxAdapter` on Windows refuses a launch that requires a sandbox but names no profile (`SandboxMissing`), as Linux and macOS already did.

Individual tools (`rightkit_agent_coding_tools::tool_options`): `set_send_message_reserved_channels`, `set_write_file_replace_non_utf8`, `set_context7_untrusted_docs`, `set_tool_search_full_index`, `set_finalize_requires_passing_verdict`, `set_output_keeps_tail` (reduced output of a successful command keeps head and tail, and progress-bar `\r` redraws are collapsed).

Traits: `CredentialRequester::attended` (default `false`) and `PlanExit::take_context_reset` / `PlanExit::context_reset_pending` (defaults `None` / `false`) are new provided methods, so existing implementations compile and behave as before. `ToolContext::unenforced_resource_limits_error` is new.

## 0.1.5 (2026-11-16)

- New `shell::set_anchor_children_to_parent` / `shell::anchor_children_to_parent` (feature `host`), fixed once at start-up, off by default. Off, every launch is exactly as before. On, on Linux, children of `NativeCommandSandboxAdapter` (pipe launches) and of the shell tool die with the host process: the kernel SIGKILLs each one (`PR_SET_PDEATHSIG`, registered before the sandbox hooks) and every such spawn is made from one process-lifetime thread, because the signal is tied to the thread that forked. Grandchildren are not covered (the session-wide tree kill reaches them). If that thread cannot start, the launch fails instead of running unanchored. macOS and Windows launches are unchanged. A host that restarts and reattaches background processes must leave it off. A host (CodeRight) turns it on.

## 0.1.4 (2026-11-16)

- Requires rightkit-llm 0.7.0 and rightkit-mcp 0.10.0. Names `agent_mcp-os-keyring` and `agent_providers-os-keyring` explicitly, so the build is unchanged. No behaviour change.

## 0.1.3

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.1.2

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.1.1

- Builds against `rightkit-agent-engine-protocol` 0.4.0: `attach_verdict` leaves `ArtifactVerdict::confidence` unset. No behaviour change.

- Fix: `wrap_untrusted_web_text` fences web text with the protocol's configured untrusted-context tag (`rightkit_agent_engine_protocol::untrusted_context_tag()`, default `rightkit-untrusted-context`); it was a hard-coded `coderight-untrusted-context`. Changes the fence element name for hosts that do not set a tag (from `coderight-untrusted-context` to `rightkit-untrusted-context`).

## 0.1.0 (unpublished)

- New crate. The coding agent's host tools moved here from `rightkit-agent-tools` 0.3.5, where they were the `coding_tools` module behind the `coding_tools` feature. They never referenced the rest of that crate, which was left with the tool contract, gate and backends every app uses, and no longer depends on `rightkit-agent-config` or `rightkit-agent-telemetry` (2026-11-12 shape review).
- Paths: `rightkit_agent_tools::coding_tools::X` is now `rightkit_agent_coding_tools::X`; the module tree under it is unchanged (for example `rightkit_agent_coding_tools::shell::NativeCommandSandboxAdapter`).
- Features: `coding_tools-host` is now `host`, `coding_tools-code-mode` is `code-mode`, `coding_tools-embeddings` is `embeddings`, `coding_tools-test-support` is `test-support`. There is no `coding_tools` feature; the whole crate is the tools. The browser, OCR, media, plugin and PTY dependencies stay behind `host`.
- No behaviour change.
