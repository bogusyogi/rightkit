# Changelog

## 0.7.10

- Requires the task journal and attention releases that no longer link a product's device link (`rightkit-agent-task-journal` 0.3.0, `rightkit-agent-engine-attention` 0.3.0). Not compiled.

## 0.7.9

- Follows the merge of `rightkit-agent-server-live` and `rightkit-agent-server-launch` into `rightkit-agent-server-session` 0.2.0.
- Follows the merge of `rightkit-agent-server-provider` into `rightkit-agent-server-config` 0.2.0.
- Follows the merge of `rightkit-agent-server-client` and `rightkit-agent-server-run` into `rightkit-agent-server-cli` 0.2.0.
- Follows the merge of `rightkit-agent-server-stores` into `rightkit-agent-server-contract` 0.1.4.
- `rightkit-agent-server-services` is dissolved: its modules now come from `session`, `contract`, `workspace` and `log`.

## 0.7.8

- Mutating requests are counted by the idle-eviction fence, so an idle sweep waits for them instead of evicting under them.
- The access, collaboration and extension routes are mounted on their own contexts.

## 0.7.7

- The projects, automation, runtime and session-routes routers are mounted with their own contexts. No public name changed.

## 0.7.6

- Requires the crates that share what moved out of the session routes: `-collaboration` 0.1.2 registers the clean-up that `-session-routes` 0.1.3 runs for a deleted session. With an older one beside it, the browser notes of a deleted session would stay in memory.

## 0.7.5

- Takes the reshaped parts: extensions 0.2.0, runtime 0.2.0, host 0.7.5. No public name changed.

## 0.7.4

- Bind the context fold routes to the session handle. Routes, statuses and token auth are unchanged.
- Keep interactive and headless session execution together. Delegate persistent settings and ACP and RPC transports to their own crates.
- Delegate HTTP route handling to dedicated crates while preserving the public entry points and route contracts.

## 0.7.3

- Separate live session ownership and persistent daemon resources from HTTP handlers. Preserve server entry points and wire formats.

## 0.7.2

- Separate host identity, CLI declarations, model routing, memory context, event storage and process supervision. Commands and HTTP routes still use the same concrete session state.

## 0.7.1

- The terminal interface moved to the new crate `rightkit-agent-server-tui`; this crate re-exports it under the same paths. Needs `rightkit-agent-server-contract` 0.1.1, which now holds the rewind types.
- The harness fixes of December 2026: model switching and configuration commands in a running session, a check of permission rules, release of ended sessions, and the provider's own reasoning blocks kept with each stored reply.
- Fixed: in a workspace that itself lies below a folder called `target` or `node_modules`, every change counted as generated. Only the place inside the workspace counts now.

## 0.7.0

- Breaking: needs `rightkit-agent-coding-tools` 0.4; browser sessions in server state are type-erased.

## 0.6.3

- Internal: every `include!` fragment is now a module, and source files are at most 2,500 lines; public paths are unchanged.
- Host options, store writes, session leases, project binding, model policy and terminal status state now live in `rightkit-agent-server-contract`; public paths are unchanged.

## 0.6.2

- Plugin packages are unpacked under resource limits: 64 MiB compressed, 4096 entries, 32 MiB per file and 64 MiB in total. Only regular files and directories are accepted, and a refused package leaves nothing behind. A `file://` URL is read no further than 64 MiB.

## 0.6.1

- Preserve untracked diffs and counts when an untracked file is edited again by checking Git index membership for `WorkspaceMutationKind::Modified` in `DaemonRunChangesSink::record_mutations`.
- Prevent slice panics and zero-window loops in `/run-changes/diff-body` (`diff_body_checked`, which replaces `diff_body`): reject `window == 0` with `400 Bad Request`, bind cursors to `<rev>:<offset>` (signaling `409 Conflict` on revision change), clamp offsets, and use saturating addition.
- Truncate multi-byte UTF-8 diffs at valid character boundaries (`floor_char_boundary`) in `RunChangeStore::inventory` and at the common storage boundary.
- Enforce `MAX_DIFF_BYTES` while streaming Git diff stdout and at the `RunChangeStore` persistence boundary while preserving full addition/deletion counts, and refuse single-hunk apply on truncated entries.
- Store `"pending_review"` instead of `"hold"` for `GateOutcome::HoldForReview` workflow optimization proposals so `ProposalStore::list_pending_review` returns workflow-created holds.
- Add optional `idempotencyKey` (or `Idempotency-Key` header) support to `POST /remote/channels/{id}/fanout` with durable deduplication via `machine_request_idempotency` so redelivered remote updates return the prior sequence without submitting a duplicate turn.

## 0.6.0

- Breaking for dependents: needs `rightkit-context-protocol` 0.4, `rightkit-hooks` 0.5, `rightkit-agent-orchestration` 0.3, `rightkit-agent-engine-core` 0.4, `rightkit-memory-client` 0.4, `rightkit-github` 0.4, and types of at least one of them are in the public API.
- Fixed: a hook answer the daemon could not read in full is an error instead of "no decision" (`rightkit-hooks` 0.5.0).

## 0.5.0

- **Fixed**: on Windows a sub-agent or an isolated session got no worktree of its own when its workspace was named by a `\\?\` path, because git refuses such a path.
- The browser workspace counts console errors without copying every session's console.
- Deleting a session drops its browser pause, host policy, navigation trust, viewport, zoom, action log and annotations, which were kept for the life of the daemon.
- A reload request names the daemon's published listener (`127.0.0.1:<port>`) instead of the lock file path.
- Resuming a session whose record is busy or unreadable reports `storage_unavailable` instead of `process_generation_stale`.
- Setting a CLI delegation policy with `roleRoutes` or `maxParallelPerProvider` is refused with 400, and the daemon logs the field names, because resolution does not apply them yet.
- An ACP permission request the client never answers is denied after 5 minutes, so the prompt no longer hangs.
- ACP accepts at most 64 requests at once (the rest get a busy error), and each new ACP session gets a unique id.
- Removing an API key deletes the key before its account entry, so a failed delete can be retried.
- Benchmark and compare runs: `repeats` outside 1 to 10 is refused; agent and verify steps time out; a failed history write is an error; a failed verify reports its stderr; the terminal-bench workspace is private and removed after the run; compare refuses a workspace that is not a directory and more than 8 models; sessions a run creates are torn down.
- Bakeoff traces are created new with owner-only permissions, and each run writes to its own folder.
- A bakeoff worktree that fails leaves no registration in the repository.
- A failed read of the benchmark list is an error, not an empty history.
- Annotation text reaches the agent wrapped as untrusted, and an annotation is marked sent only after the send succeeds.
- Viewports above 16384 px or a scale above 4 are refused, and dev-server probes run at the same time.
- Plain user text that looks like a JSON array is no longer rewritten as content parts.
- A schema type list accepts any listed type, and an object schema with `additionalProperties: false` and no properties accepts no keys.
- Export keeps the rest of a message with an unclosed system-reminder tag.
- A hook counts as having a timeout only when it declares one.
- A notification dismiss holds the attention lock, so an overlapping write is not lost.
- A tasks file above 16 MiB is refused before it is read.
- A shell that appears or disappears counts as an environment change.
- A failed partial-reply save is logged and not marked as written.
- Out-of-order event reads and seen-file writes no longer block a runtime worker or interleave.

- Fixed: when a project rule cannot be saved, the answer says that it stays allowed in this session.
- Fixed: a shared store that cannot be read or merged is an error and left as it is, where other processes' changes were lost; an ACP session id cannot name another daemon address.
- Fixed: a pause also stops the agent's own tool from opening a browser.
- Fixed: the rule that keeps a chat on the home of its account no longer takes the client's `threadStarted: false` over a turn the daemon holds, stored or being accepted.
- Security: an already saved `local_dev` entry for a non-loopback MCP server is listed as unreviewed.
- Fixed: a new session id such as `CONIN$` or `COM¹` was accepted. The device-name check is now `rightkit_fs::names::is_windows_reserved_name`.
- Security: an MCP server at `https://localhost.evil.example` was saved as `local_dev` and trusted. Local now means the parsed host is loopback.
- The web client core adds `showSession`, `startSession` (create, list, open) and `sendsOnKey`, moved from a host. An error while opening a session at sign-in now goes back to sign-in; before, it was unhandled.
- The web client core keeps the page state a host page kept and the rules over it: `pageState`, `handleEvent`, `applyChange`, `openSession`, `refreshSessions`, `enter`, `signInWith`, `start`, `answerCard`, the settle rules, `stopTurn`, `browseAt` and `fileText`. Moved from a host, not compiled.
- The web client core keeps a transcript at the bottom only for a reader who is near it (`keepAtBottom`).
- The web client core has the rules a host page kept: `keepRenewed`, `canWrite`, `canStop`, `settleFirst`, `listSessions`, `defaultWorkspace`, `sessionRow`, `keepSessionAddress`, `usageParts`, `runSlash`, `browseRoot`, `forkBefore`, `rewindTo`, `undoTurn`, `redoTurn` and `pickMode`.
- In the web client a stored event could be skipped after a reconnect, because live text moved the resume position. Live events no longer move it.
- `attach` (and `logs` when it lagged) stopped printing events without a word after the daemon asked for a resync. It now reads the missed events from the daemon's log and keeps tailing.
- **Data loss:** undoing a file the agent created over 512 KiB could delete your own edit when the edit kept the file's length, because the undo compared sizes only. The undo now compares a hash of the whole file. An entry saved before this fix carries a size token, so its undo is now refused and it stays for review. (audit rightpass-017-33)
- With the workflow gate off (the default), the API document and `/api/contract` still listed 46 workflow routes that answered 404. They now list the workflow routes only on a daemon that mounted them (rightkit#2385).
- Fixed: a scheduled result sent to Telegram was refused with HTTP 400 when it had 4096 characters or fewer but more than 4096 UTF-16 units (emoji and some other characters count twice), and the run was recorded as failed. The cut now counts UTF-16 units, as Telegram does. (audit rightpass-013-1)
- A notice (rate limit, cache miss) or your own message (push, `/stop`, `!cmd`) in the middle of an answer left its first part unfinished, so later output stayed out of scrollback. A notice no longer splits it; your message settles the first part, which is not shown again. A viewed sub-agent's text is now its own plain-text block and never joins the answer. (audit viewright-007-1)
- A second orchestration run in one session reused the first run's lesson ids, so an approval was lost and the new lesson could not be approved; each run now has its own ids.
- A coding worker still at work after 5 minutes was stopped and started again on its half-done edits, up to the retry limit. It now has the configured `max-wall-clock-minutes`.
- A cron schedule with a set hour ran twice when the clocks went back and was skipped when they went forward. It now runs once each time.
- Deleting, killing, archiving, evicting or restarting a session now ends its background shells itself, those of finished turns too; interactive terminals are left alone. The engine's stop no longer ends a finished turn's shells. (audit viewright-005-7)
- **Data loss:** closing the app or losing the connection while a prompt was being sent left its turn open, and a later rewind could undo your own edits. The turn now ends with the request.
- A late turn end, an old driver process or a second agent could end the running turn, which then lost restore points. Each end now closes its own turn.
- A file rewind or redo names the folder that keeps what it replaced (`keptDir` in the reply, a line in the terminal).
- **Data loss:** with a command in the background, a rewind after a driver turn (driver, agent-runtime or vendor CLI) could undo your own edits. Each such turn is now recorded from its own start to its end.
- A rewind names the files changed after the last turn while a background command runs, and leaves them.
- **Security:** an MCP hook could run a server that does not allow the session's channel. It is now refused and logged.
- A sub-agent whose caller stopped waiting (a juror or coder that timed out) was never reported as finished, stayed unfinished on the agent rail and lost its worktree cleanup, while its slot was freed although it could still be running. It is now interrupted, reported and cleaned up, and its slot is freed once it has stopped. (audit viewright-009-2)
- A sub-agent that printed two command lines in a row was marked as looping, which kept its run out of the qualifying records. Only a repeated line counts now. (audit viewright-001-2)
- With URL and MCP hooks together, events published while the MCP servers loaded reached neither, and a missing process governor also dropped the URL hooks. URL hooks now start at once and MCP hooks receive the held events. (audit viewright-009-6)
- A session on a user-declared Direct model could not resume after the model listing failed, or after a server changed a listing field such as `created`. The fingerprint now covers the model's identity only. Sessions bound by an earlier version are refused once. (audit viewright-009-7)
- `http://[::1]` was refused as needing TLS, and a private IPv6 address was saved without approval. IPv6 addresses are now judged as IPv4 ones are. (audit viewright-009-8)
- A hook file that was invalid or changed since approval showed as no hooks in the status, list and test routes. They now return the error. (audit viewright-009-10)
- **Security, breaking:** a running session switched to bypass (`/yolo`, Shift+Tab, the `permission-mode` route) went on working in your folder, without the worktree a bypass session gets. In a repository with a commit the switch is now refused (403, `bypass_refused_not_isolated`) unless the session has its own worktree; start a new session in bypass mode. Sandboxed workspaces, and folders that are no repository or have no commit, switch as before.
- **Security, breaking:** a bypass session in a repository with a commit whose worktree git could not make (a submodule, Linux without Landlock) ran in the workspace itself. It is now refused: every prompt, scheduled run or sub-agent task is answered with "Session refused" and the reason, and no engine starts. A folder that is no git repository or has no commit runs in place, as before.
- **Security:** `run --worktree` and `apply` went to whatever repository the folder's git config named, and `run --worktree` made folders there and added to its `info/exclude` outside the sandbox. A repository other than the one whose `.git` is nearest above the folder is now refused, and `info/exclude` is written only after the sandboxed `git worktree add` has succeeded.
- Fixed: a conductor run's goal and summary were remembered in global scope, so another repository could recall them. They are now kept in the run's workspace scope.
- Fixed: the terminal's live shell output stopped updating after 64 KiB. It now follows the command to its end.
- Fixed: `--oss` and `--local-provider` without a subcommand were usage errors. They now start the session, also with `-p`.
- Fixed: on Windows, `-p "text"` dropped piped input without saying so. A piped or redirected input is now appended to the prompt.
- Fixed: `run --continue` continued the newest session of any workspace, running it against this one. It now takes the newest session of the run's workspace.
- Fixed: in a sub-agent chat an approval or question was never shown, so the turn waited forever and stopping it left the agent running. It is now refused at once and the chat says so; stopping the turn stops the agent, and a second press still waits for it when the first gave up.
- Fixed: after a sub-agent turn that failed before it started, or did not settle, Stop returned without stopping the chat's own turn. Both are now stopped.
- Fixed: `/new` in a chat whose folder has no repository entry started the new chat in the launch directory. It now starts in that chat's folder.
- Fixed: after switching chats during a turn, typed text was pushed into the old chat's turn and its streamed reply appeared in the new chat. Such text is now queued and the reply stays with its own chat.
- Fixed: `/model <route>::<model>` and `/preset` accepted a model that a declared route does not list, then failed with "unknown route". The model is now selected, as with `--model`.
- **Security:** a command could replace a session's isolation worktree with a link to another repository's worktree, and the next resume worked there with the workspace's trust. Such a link is now refused and the session runs in the workspace folder.
- **Security:** a sub-agent stored its parent's worktree, or a worktree at a path the caller named, as its own folder, so a resume followed a link a command had put there, out of the workspace. It is now not resumed when that folder, under its top session's workspace or in an engine worktree, is missing or reached through a link.
- **Security:** a sub-agent given a relative worktree path such as `wt` stored it as written, so a resume followed a link later put at that name. The full path is now stored; an older relative one is resumed from the top session's workspace and refused when it does not lie under it or is not that session's direct child.
- **Security:** a fork of a sub-session copied its stored folder without checking it, so it could start in a linked folder. Such a fork is now refused with 403. This check runs when the fork is made: a folder swapped for a link after the fork is not caught when the fork is resumed.
- A Bypass switch refused because of a linked worktree folder reported the code `bypass_refused_untrusted`. It now reports `bypass_refused_linked_worktree`.
- **Security:** a `--yolo` session whose state or `worktrees` folder was a link ran in the real tree without isolation. It is now made in Ask mode, switching it to Bypass is refused, so a `--yolo` run stops with that reason, and nothing is made through the link.
- A run naming a stored session that could not be resumed showed only "HTTP 409". The message now says the id is taken and to look in the log.
- One failed read of the trust file, such as while another process replaced it, made a new session untrusted. It is now read up to three times; a missing or damaged file still grants nothing.
- **Security:** trust that was revoked, or whose record was deleted, stayed in a running daemon until restart, and environments and `GET /workspace/trust` did not read the trust file again. New sessions and `GET /workspace/trust` now follow the file, as does an environment with no running session in its folder; a running session keeps the trust it started with, and so does an environment in its folder. A missing or damaged file grants nothing.
- An agent on `opencode` got no key when the engine's key was for `opencode-go`, or the reverse. The two share their host and now share that key again.
- **Security:** switching to a model or agent whose provider had no saved key sent the engine's key (for example OpenRouter's) to that provider's address, from `/model`, a new session and the planner. The engine's key now goes only to the engine's own base URL; otherwise no key is sent and the request fails. A key saved under an id outside the provider catalog is no longer sent to the engine's address. (audit scraperight 008-2)
- **Data loss:** a `--yolo` session that was resumed went on in the original folder, without the edits it had made in its isolation worktree. It now goes on in that worktree, still in Ask or Plan mode. (audit scraperight 008-3)
- A running daemon refused bypass for a folder trusted with `trust` on the command line until it was restarted. It now reads the trust file again. (audit scraperight 008-4)
- **Security:** a session started with its own tool limit (`--own-toolset`) had every tool after a resume. The limit is stored and read back. (audit scraperight 008-5)
- **Security:** a `!{...}` command that would destroy the machine or the home folder ran in bypass mode or after approval; it is now refused like in the shell tool.
- In the web client, approving a plan right after picking a mode such as Ask could switch the chat to accept-edits; `resolvePlan` now waits for the pick before approving, and if the pick fails sends nothing and leaves the plan pending.
- Approving a plan set accept-edits even after the user had picked another mode such as Ask; it now switches only a chat still in Plan mode.
- In the web client a message sent right after a mode pick could run in the old mode; `sendMessage` and `submitDraft` now wait for the pick, and send nothing if it fails.
- Approving a plan answered before the chat had left Plan mode, so the screen could read Plan again, and a mode picked at once could be overwritten; `resolve-plan` now switches to accept-edits before it answers.
- **Data loss:** a text file that is not UTF-8 (an old Windows file, for example) was given out for editing with every foreign character replaced, and a save wrote that back over the whole file. `GET /workspace/file` now answers it as `binary` with a reason and no content, and `PUT /workspace/file` answers 415 for it. (audit rightkit16-007-1)
- On Windows the workspace routes find a trust decision stored under the plain path; they looked for `\\?\C:\...` and answered 403.
- **Security:** the tools of an `expose = "direct"` MCP server reach the model only on a channel the server allows, as calls to them do. (audit 031-1b)
- **Security:** on macOS and Linux a worktree outside the workspace is made and removed by git inside the sandbox, with that folder as the one extra place to write, as on Windows. Before, git ran outside it, so a filter an agent had written into `.git/config` ran with the user's full rights. What this changes for the user: a workspace whose `.git` lies outside its folder (a subfolder, a linked worktree, a submodule) is refused on every system with a sentence that says why; on macOS and Linux a target folder that is not empty is refused before git starts; under the Strict tier git has no network, so a checkout that has to download Git LFS files or the objects of a partial clone fails; on Linux arm64 the Strict tier refuses the launch. The list of branches and worktrees no longer fetches or starts a hook, and the list of branches no longer sorts as the repository's config says, which could start a program that config names. (audit mailright-006-1) The branch list no longer shows a line for a detached HEAD or marks a branch of another worktree with `+`. Every managed process and every sandboxed command of the delivery routes runs in the resolved workspace folder, and is refused when a link took the place of that folder or of its sandbox root. The sandbox of a worktree of a bare repository is opened to that repository and no longer to the folder around it; on Windows, where a sandbox has one folder, such a worktree beside its repository is refused. A worktree beside its repository can be read and written on Linux too, and on macOS and Linux a sub-agent started in one gets a worktree of its own.
- **Security:** the sandbox of a process in a linked worktree is opened to its source repository only when that repository names the worktree back. Before, a `.git` file an agent had written could open the folder above the workspace.
- **Data loss, breaking:** the folder of the skills a host bundles is the product's. A new build wrote its texts over the user's edits there. Saving, activating or retiring a bundled skill now writes the user's own copy into the first skill folder, and an edit already standing in the bundled folder is moved there before the new text is written (beside it, as `<slug>.kept-<hash>.txt`, when the user has another skill of that name). Deleting a bundled skill hides it, also from later builds.
- **Data loss, breaking:** `PUT /skills/{slug}` needs `expectedFingerprint`, the `fingerprint` that reading or saving a skill now returns, as for a workspace file. When the skill on disk has another one it answers 409 with the skill as it is now and writes nothing.
- Data loss fixed: pausing, resuming, editing, creating or deleting one schedule erased the bot profile, trigger and lifecycle of every other schedule. Each change goes through `rightkit_scheduler::store` now and touches only its own record. A new expression or time zone also changes the stored trigger, and resume also opens the lifecycle's switch. A schedules file that does not parse is no longer replaced when a bot is saved. `StoredScheduleEntry` and `StoredDeliveryTarget` are gone: use `rightkit_scheduler`'s `ScheduleEntry` and `DeliveryTarget`.
- **Security:** `/mcp` commands send a stored sign-in token only to the server it was issued for. They looked it up by the server's name alone, so a trusted workspace's config that reused the name with another address received it. `/mcp logout` asks for revocation only at the host that issued the token, and says when it did not. (audit 022-1)
- **Data loss:** `POST /skills/install` answers 409 when another skill has that name, in its own skill folder or in a shared one of the user's, instead of overwriting or hiding it; the same text again is no change. A skill the host bundles can still be replaced. Quarantining a proposal replaces only a text the store wrote itself, else 409, and keeps the replaced text in the version record (`previousContent`). Requests that change skills now wait for each other, a skill is saved in one step, one longer than the store reads back answers 413 instead of being written, and a governance store that cannot be read is kept aside instead of written over. (audit 001-1)
- A CLI sub-agent given an existing branch works on it as it stands; before, the branch was reset to the parent's HEAD and lost its unpushed commits. `cleanup` removes only a checkout made for a sub-agent, after the last sub-agent in it has finished, and only when no work in it would be lost; `worktreeNote` in the answer, or the error of a sub-agent that failed, says when it was kept. Git runs off the async threads, and one that hangs holds up only the CLI sub-agents with a worktree in the same repository.
- The worktree of a native sub-agent goes through the same check before it is removed. It now also sees new files that `status.showUntrackedFiles=no` hides, unfinished rebases and merges, commits the sub-agent made and left, and another worktree inside.
- Docs: the start-up steps name `rightkit_agent_config::remove_inherited_provider_hooks` instead of a list of variables. (bogusyogi/coderight#567)
- The web client core gains `submitDraft`, which clears a draft only once it was taken and is unchanged, and `lastRewindPoint`.
- **Security:** `/recap`, the goal audit and every other small-model call, the advisor, planning, routing, the dispatch classifier and the model comparison no longer send a key found in the transcript to the provider: the mask is now in `rightkit-llm`, where every request passes. A plan carries the real value again for the agent that needs it.
- **Security:** the terminal's approval card is chosen by the tool's true name. It took a `command`, `patch` or `content` argument from any tool, so `write_file` with an added `command: "ls"` was shown as the shell command `ls`. Each card now reads only the arguments its tool reads, every other tool is named with all its arguments, and the card shows the tool's own diff and the runtime's effects (paths, leaves the sandbox, cannot be undone), which were dropped before. A long argument is cut on its own with a count, files behind the size limit of a patch preview are named, a new file is shown as new, "always allow" is not offered on a `powershell` card (its rule was written for `shell`), and the working line names a tool it does not know instead of summing it up by its keys.
- Fix: ACP clients get the arguments of a call (`rawInput`) with a permission request and a started call; they were read from a field the wire does not have.
- A workspace search no longer panics when a snippet edge falls inside a non-ASCII character.
- A rewind picks the prompt by message id (`messageId` and `historyRevision` from `GET /sessions/{id}/rewind/points`, both sent back with the point); without an id, text and time must match exactly one prompt, otherwise it is refused. The conversation is cut only while the history is the one the prompt was selected in and no other prompt is waiting; otherwise nothing changes. A redo has the same rule. Both finish even when the client goes away. Files are restored from the selected message's time; a files-only rewind of a prompt no longer in the history uses the time sent, as before. `WEB_CLIENT_CORE_JS` no longer picks another prompt with the same text.
- The file watcher no longer reports files below a folder or file it could not read as removed, and then created.
- A workspace search that could not read a folder or file says `truncated`.
- A failing OS random source during a request (provider check, agent runtime, capability lease, driver start, CLI delegation) fails that request instead of ending the daemon.
- Security: an answer still open when its guest link or web credential ends, by revocation or at the deadline, ends with it. Before, a guest with an open event stream went on reading the live session after the owner revoked the link. A guest link also ends at its `expiresAt` when the computer slept in between; before, the time a Mac or Linux computer was asleep did not count. An answer cut this way fails instead of looking complete, except an event stream, which just ends. The page client stops following on a 401 and calls the optional `sink.ended(error)`.
- A command that ends on a closed pipe writes its journal line and closes its browsers first.
- A CLI sub-agent waiting for approval is recorded as waiting, not completed, and a failed status write is logged.
- A git call that hangs refuses a sub-agent's worktree after 60 seconds instead of blocking the parent turn.
- A codex client version lookup that fails is not retried for 10 minutes.
- A command's `allowed-tools` narrows the session's tools and never widens them, and a command with an empty body no longer changes unrelated turns.
- Stopping a daemon whose identity no longer matches reports it not running; an identity check that errors is an error.
- Concurrent daemon launches share one successful attempt instead of each spawning one.
- A reload is recorded under the SHA-256 of its staged update and refuses an update that changed after hashing; the reload reports that in-flight mutations were not drained.
- A self-review whose provider call takes more than 5 minutes is dropped, and its log line no longer carries the provider's error text.
- A skill verifier reply that is not JSON fails the verification instead of scoring 0.3.
- Fine-tuning trajectories: a failed write is logged, and the export returns 500 on a database error instead of an empty file.
- A stored account whose list could not be read shows its selected account with `unavailable: null` (unknown), not `true`.
- Two comparisons finished in the same millisecond no longer replace each other: ids are UUIDv7, the store keeps 64 unjudged comparisons (the oldest is dropped), and a poisoned lock no longer panics.
- **Breaking:** a benchmark run over its cost budget is classified `budget` (was `deadline`), and its per-run field is `budget` (was `deadline`); a run whose coding verifier failed is `aborted`, not `completed`.
- The executed and corpus bakeoff OpenAPI schemas name `membraneComparison`, `runs` and `resourceMetrics`; the executed bakeoff workspace is documented as evaluated at committed HEAD.
- **Breaking:** `GET /messages` returns the newest 100 rows by default (at most 500 with `limit`), with `total` and `nextOffset`; pass `offset` for the next page.
- A storage error while reading a handoff answers 500, not `eventHighWaterMark: 0`, and the transcript route answers 500, not 404; a session's handoff is looked up by id.
- A "project" answer with a decision other than a plain approval says why no rule was stored in `notRemembered`.
- A failed import that cannot read its sequence removes the row it created, so a retry is not refused with 409.
- Session list, patch, kill and delete no longer block the async worker on SQLite or the seen file; a kill whose status write fails answers 500 and stays live.
- A fork reports `skippedEvents` for parent events it could not copy.
- The soak benchmark route now refuses a lower-trust source, and a real-worker drive must name an existing local folder.
- The fine-tuning export and audit routes now refuse a lower-trust source.
- The legacy review flags --provider, --stream-json, --max-turns and --max-budget-usd no longer appear in review help or shell completions; they are still refused.
- Saving a long list that another process also changed is faster.

## 0.4.0

- Additive, moved from a host: `record_storage_op`. (bogusyogi/coderight#567)
- Security: a `workspaceRoot` on another computer that is not a registered workspace is refused by its text, before the first look that would contact that computer (workspace files, delivery, environments, MCP servers, triggers, drivers, benchmarks, chat import, specs, permission rules, caller workspace). An image a prompt names on another computer is attached only from below the workspace (bogusyogi/coderight#567).
- **Security, breaking:** `PUT /lsp` approves a server only when its entry says `approved: true`; saving the list approves nothing. `allowDiscovered` allows language servers found on `PATH` in the workspace; without it none starts. `servers` is optional and absent leaves `lsp.json` alone; an `lsp.json` that cannot be read answers 409. `GET /lsp` has `discoveredAllowed` and `configError`, and the sources `approval-needed` and `not-allowed`.
- **Security:** saving, creating, renaming and trashing a workspace file refuse a rooted path as text, as reading already did. A save, or a path with a leading space, could make Windows contact the server it named before the workspace check. A save by absolute path is refused now; paths are relative to `workspaceRoot`.
- Fixed: a command hook that runs past its timeout, or whose turn is stopped, is stopped with its whole process tree again. After hooks moved to the engine's chain it kept running.
- Additive. `WEB_CLIENT_CORE_JS` also holds the browser client's stream event dispatch and live-text rules (`streamChanges` returns the changes, the page applies them), approval and plan outcome rules, and guest sign-in.
- Additive. `WEB_CLIENT_CORE_JS` also holds the browser client's card actions (approval, question, plan, fork, rewind), session requests, slash command parsing and file browser rules.
- Additive. `WEB_CLIENT_CORE_JS`: the headless half of a browser client (sign-in token, requests, session event stream, replay, rewind and listing rules). The host page renders and supplies the storage key.
- Adapt observations are sent with the field names the intake accepts; it refused every analyze request before (bogusyogi/coderight#121).
- Resumable attachment uploads (bogusyogi/coderight#850): `POST /attachment-uploads`, `PUT /attachment-uploads/{id}?offset=`, `GET` and `DELETE` on the id, and `POST .../commit`, which checks the SHA-256. `POST /sessions/{id}/messages` takes committed uploads as `uploadIds`. Images only, under 20 MiB, at most 32 held (a new one then replaces the oldest committed); an upload untouched for a day is deleted when the next one starts.
- New routes for the file tree: `POST /workspace/entries` (create a file or folder), `/workspace/entries/rename`, `/workspace/trash` and `/workspace/trash/restore`. Deleted items go to the `trash` folder of the workspace's state directory, one folder per item, and restore moves them back. Nothing is overwritten (409), links, `.git`, secret files and paths outside the workspace are refused, and a restore batch comes back whole or not at all (bogusyogi/coderight#661).
- A Claude Code driver process is sent `initialize` when it starts, and its answer (account, models, commands) is kept. The terminal app and headless run send it before each turn's prompt and keep the answer with the conversation. `POST /sessions/{id}/driver/query` with `"query": "initialize"` reads it; the answer is null until Claude Code has replied (rightkit#2413).
- When `system/init` names a credential (`apiKeySource`) of another kind than the account chosen for the session (an API key under a subscription account, or a signed-in login or another key under an API-key account), the session stream carries a `providerRouteUpdated` event with state `credentialMismatch` and the reason in `detail`, and the terminal app prints it (rightkit#2410).

- The daemon's hook runner serves URL and MCP-tool hooks only. `PostToolUse` and `PostToolUseFailure` command hooks run in the engine, which waits for them (`rightkit-agent-engine-core` 0.3.0). A process a hook leaves in the background no longer holds up the turn.
- A role run reports its outcome in plain words ("Run finished. Sign-off passed and 2 of 2 reviewers approved.") instead of internal scores; the headless exit code recognises the new and the old wording (bogusyogi/coderight#289).
- The API document gives the `/cli-providers` routes and `cli-delegation-policy` named schemas with their fields instead of a bare object (bogusyogi/coderight#713).
- `GET /workspace/recent` lists the folders of stored root sessions, newest activity first (at most 50, only folders that exist and have a trust decision), instead of an empty list (bogusyogi/coderight#641).
- **Breaking:** the workflow router no longer serves a second copy of its routes under `/v1`; only the unprefixed paths the API document lists remain (bogusyogi/coderight#557).
- A rewind of files (`files` or `both`) and a redo are refused while another session holds a lease on an overlapping folder (a running turn or a live capability lease); `POST /sessions/{id}/rewind` answers 409 with `code: workspace_lease_held` and `holderSessionId`.
- Claude Code approval requests carry the CLI's title, description, reason and suggestions on `toolApprovalRequested` (`details`).
- A withdrawn approval closes its card (resolved as `cancelled`), gets no answer, and refuses a later decision. Every control request is answered at most once; other than `can_use_tool`, an elicitation is declined and the rest get an error.
- A failed Claude Code turn's `runFailed` states its class in `kind` and the vendor codes in `hint`; live thinking is sent as reasoning `assistantDelta`.
- `driver/prompt` and `runtime/prompt` take `attachments` (images and PDF) for Claude Code; an over-limit turn is refused whole.
- New owner-only routes `POST /sessions/{id}/driver/model` and `POST /sessions/{id}/driver/query` (context usage, session cost, models, tool-server status).
- A headless or TUI run waits 250 ms, then 500 ms, before reopening a dropped event stream (bogusyogi/coderight#71).
- An external observation with `trusted: false` is refused before it is saved, so it cannot block later intakes.
- "Keep the engine running" (`keepDaemonResident`) is saved as `[daemon] keep-resident` and read at start, so it survives a restart.
- The Adapt `status` (`?scope=`, default `global`), `adjudicate-taste` and `insights` routes call Membrane instead of answering `adapt_not_available`; `adjudicate-taste` takes `workspaceRoot` and reads `manifest` and `decisions` only from inside it (bogusyogi/coderight#395).
- New `host_options::set_membrane_context_delivery_receipt` (off by default): the context pull records a receipt that is marked delivered once the provider accepts the request (bogusyogi/coderight#265).
- Provider turn evidence lists each pulled item (`membrane-item:<id>@<sourceHash>`) after the envelope digest in `loadedContextIdentities` (bogusyogi/coderight#67).
- `memory_save` reports the stored scope and tier when the memory backend places the memory (bogusyogi/coderight#218).
- The daemon hook launcher now writes the event JSON to a command hook's standard input, so a `"stdin": true` hook gets tool arguments too large for the environment.
- The `memory_recall` driver tool asks the memory engine to scope by the session's repository (`recall_for_repository`); an injected memory backend must implement that method or the tool reports `repository_recall_unsupported`.

- A configured provider route matched by its model name now reads its saved key and model prefix under the route's own id, not the caller's, so the turn no longer goes out without a key (rightkit#2191).
- A host that retired `features.workflows-enabled` no longer has the 46 unmounted workflow routes in its API document (rightkit#2385).
- A forked child's first user turn now states the session state the parent told first, git snapshot included, so the shared history is read from the provider cache.
- New `host_options::set_resumable_interrupted_runs` (off by default): a scheduled run that was executing when the daemon stopped is stored as `interrupted` for the user to resume, not `failed`, and is not retried by itself.
- A daemon start settles the tool calls a killed process left unfinished as `interrupted_unknown` (now written in the result summary too), without waiting for the chat to be resumed.
- Requires `rightkit-agent-coding-tools` 0.3.0.
- Requires `rightkit-agent-config` 0.2.0.
- Requires `rightkit-agent-daemon` 0.3.0.
- Requires `rightkit-agent-engine-api-workflows` 0.3.0.
- Requires `rightkit-agent-engine-core` 0.3.0.
- Requires `rightkit-agent-engine-protocol` 0.5.0.
- Requires `rightkit-agent-engine-storage` 0.4.0.
- Requires `rightkit-agent-engine-tasks` 0.4.0.
- Requires `rightkit-agent-learning` 0.2.0.
- Requires `rightkit-agent-orchestration` 0.2.0.
- Requires `rightkit-agents` 0.4.0.
- Requires `rightkit-bot-messaging` 0.4.0.
- Requires `rightkit-github` 0.3.0.
- Requires `rightkit-hooks` 0.4.0.
- Requires `rightkit-llm` 0.9.0.
- Requires `rightkit-memory-client` 0.3.0.
- Requires `rightkit-scheduler` 0.4.0.
- Fixed: where git's data lies outside the workspace (a subfolder of a repository, a linked worktree), a sub-agent's `cleanup` worktree is refused with the reason before git starts. A sub-agent that runs beside others and did not ask for a worktree shares the workspace when none can be made, instead of failing, and the result's `sharedWorkspace` tells the parent why. Sub-agent worktrees are made one at a time: two `git worktree add` at once could fail.

## 0.3.20

Needs `rightkit-agent-engine-core` 0.2.8 and `rightkit-agent-coding-tools` 0.2.9.

- The TUI's `/resume` replays the chosen chat's newest stored page (`RESUME_PAGE_ROWS` events) instead of its whole history, and the Ctrl+T reader pages older history from that page's first event. Before, the whole chat replayed, the reader was never told where the replay began, and a resumed long chat whose first entries had left memory said "earlier lines not loaded" with no way to page them. New `TurnHost::take_resume_floor` (default `None`: the whole history replays).
- In fullscreen, a left press outside the transcript (on the composer) reaches the composer, so a press, drag and release there selects text and Delete removes it. Before, the transcript's selection handler took every left press in fullscreen and the composer never saw one.
- A pasted clipboard image is saved in a private folder this process creates with a unique name (0700 on Unix). Before, every process shared `<temp>/{app}-clipboard`: on a machine with more than one account the first one owned it, so the paste failed for the others, and their pasted images were readable by anyone.
- A sub-agent's descendants appear in the roster of every live ancestor session, not only its direct parent (rightkit#2278). When a child spawns a grandchild, the root session's `AgentRosterUpdated` carries a row for the grandchild with `parentSessionId` set to the child; usage, tool calls and the final status of the grandchild update that row, and the root's rollup counts it. A client renders the full tree from the root stream without polling `GET /sessions?includeSubagents=true`. Rows for direct children are unchanged and carry no `parentSessionId`. Unit tests in `src/agent_roster.rs` check `AgentRoster::ensure_under` (a descendant row carries its parent, a direct child's row does not, usage/tool/status updates reach the descendant's row, one row per id in spawn order). `SubAgentSpawned` and the other sub-agent events still go only to the spawning agent's stream.
- Test only: a fork row carries the parent's `permissionMode` and `driverKind` (coderight#708). The test sits in `src/api_sessions/lifecycle.rs`.
- Requires `rightkit-llm` 0.8.0 (dependency requirement raised for the breaking `codex_originator` return). **Host action:** this crate is a library; `run` does not name a ChatGPT originator, and it has no default. A host binary that offers ChatGPT/Codex sign-in must call `rightkit_llm::agent_providers::set_codex_originator("<its own product label>")` once at start-up, before `run`, as CodeRight does with `coderight`. Without it ChatGPT sign-in is refused with an OAuth error naming the fix and chatgpt.com requests carry no `originator`; no host is sent under another product's name. Providers other than ChatGPT are unaffected. No code change in this crate.
- `tui_host`: the terminal UI follows `rightkit-terminal-ui` 0.3.0 (the 2026-12-13 mockup restyle). The rule above the composer is a hairline in the `Border` tone instead of `Dim`; the composer keeps its one rule and footer row, so the inline viewport height arithmetic is unchanged. Requires `rightkit-terminal-ui` 0.3.0.
- `tui_host`: the footer row is dim throughout: the model name, the permission mode (`Ask`, `Plan`, `Accept edits`, `Auto` were plain or green) and the startup glyph (it was the brand accent). Only `Bypass` keeps a colour, red and bold. The order of the row, its text and its width arithmetic are unchanged.
- `tui_host`: the queue list rows (`queue_list_lines`) draw the `┆` rail and the `queued · N` tag dim instead of amber, with the message text in the terminal's own colour. Row count and text are unchanged, so `layout_rects` needs no change.

## 0.3.19

Needs `rightkit-agent-skills` 0.2.3.

- New `POST /sessions/{id}/side-question` (`{"question"}` → `{"answer"}`): the live engine answers one read-only question on the session's own request prefix (`SessionEngine::answer_side_question`), between turns, with nothing written back. `404` when the session is not live, `409` while a turn runs, `422` when the model gave no answer.
- In fullscreen, a route picker (`/model`, `/effort`) and the other chat-view key owners get keys as they do inline, and Esc closes an open picker, card or prompt before it leaves fullscreen. Before, a picker opened in fullscreen received no keys: the first Esc turned fullscreen off and only then could the picker be closed.
- The TUI's `/side` (`/btw`) uses it on both hosts. Before, it forked the chat and ran an ephemeral turn: the fork was offered the write tools, opened and deleted a session in the store, and appended a task envelope to the workspace's assurance log.

## 0.3.18

Needs `rightkit-agent-engine-core` 0.2.6, `rightkit-agent-coding-tools` 0.2.7 and `rightkit-llm` 0.7.4.

- The browser client's files are served on the owner listener without a bearer, as the LAN listener already served them. A browser opening the `{app} web` URL (`/web#token=..`) sends no header on that page load (the token is in the fragment, which the page reads itself), so the page answered 401 and the client could not load. Only the files the host declared (`host_options::set_web_client_assets`) are public; every API call the page makes stays behind the bearer.
- A stalled provider stream's retry notice in the terminal names the idle timeout (from engine-core 0.2.6).
- `{app} completion <shell>` no longer offers the subcommands a host option removed (`acp-server`, the plugin marketplace verbs, `mcp status`). The help already hid them and the binary refuses them as unrecognised, but the completion generators list hidden subcommands, so a shell completed a command that then failed. New `cli::completion_command`.
- When a daemon the CLI auto-started exits before it serves, the CLI repeats the last lines that daemon wrote (from the scrubbed `daemon-autostart.log`, at most 12) as `[{app}] daemon: ..` on stderr, after "exited early". Before, the terminal showed only "exited early" and "No running daemon found", and the reason (a missing per-user data directory, a database folder that cannot be created, a database in both folders) was only in the log.
- A database in both the old and the new folder is refused before anything is written: the refusal no longer leaves a `db-folder-move.lock` behind in the new folder, so both folders stay exactly as they were.
- A startup that cannot place the database (no per-user data directory, a folder that cannot be created) prints its reason before it exits with status 2 on the `serve` path too. `serve` tees stderr through a pipe, and exiting without draining it lost the line, so the daemon died silently.
- A message with an image is accepted up to the wire contract's limits (R39): at most 8 attachments and 20 MiB per decoded image; past them `POST /sessions/{id}/messages` answers `413 attachment_too_large` with the reason. Before, the loopback listener cut any request body over 1 MiB (the client saw a broken pipe) and the route kept axum's 2 MB default, so an ordinary screenshot could not be sent. The listener's cap is now 32 MiB (the largest body a route takes, also the largest request Anthropic's Messages API accepts), the messages route takes up to 32 MiB, and every other route keeps its own limit. `/sessions/import`'s 32 MiB limit is now reachable too, and an oversized browser annotation gets its typed `413` instead of a cut connection.
- `/runtime/resource-metrics` reports `daemon.wakeups.perSecond` as a number for an idle daemon: with fewer than two wakeups the telemetry window has no rate, and the figure is the wakeups since `serve` began over the time since (0 for a daemon that has not woken). Before it was `null`, which a budget check cannot compare.
- `{app} provider test <id>` without a stored key says `No key is set for this provider.` before anything else; for a provider with no endpoint to probe it said that instead, though the missing key is the thing to fix.
- A second writing sub-agent that runs beside another child gets its own worktree by default (ORCH-07) only when the parent workspace has a commit to cut it from. In a repository with no commit yet, `git worktree add .. HEAD` failed with "invalid reference: HEAD" and the child failed although its caller never asked for isolation; it now shares the parent workspace, as it did before ORCH-07. An isolation the caller asks for is unchanged.
- Deleting a session ends its engine task. Before, the task ended only when every holder of the session's message channel had dropped it, and a clone outlived the delete, so the task kept running and the opt-in auto-commit on exit (A204, `auto-commit-on-exit = true`) never ran. The delete now signals the task, which stops at its next idle point and then auto-commits.
- `{app} rpc --approval-timeout-secs N` is honoured among the trailing `run` flags too (`rpc --model X --approval-timeout-secs 3`). Before, everything after the first `run` flag went to the `run` child, so the timer stayed at 300 s and the child got a flag it does not know. `run` has no flag of that name; the last value given wins, and a bare `--` still ends option parsing.

## 0.3.17

Key bindings in the terminal (behaviour change, bogusyogi/coderight#259):

- Alt+P opens the model picker, as Option+P / Alt+P does in Claude Code. It is the new remappable action `model`.
- Before, the projects keymap action was documented on Alt+P, but a hard-coded Alt+P handler ran first and printed the plan view, so the projects home never opened from that key.
- The plan view is now `/plan`, which shows the plan the model keeps with its todo tool, or "No plan yet.".
- `projects` ships without a default chord: Ctrl+B (the sidebar) and the new `/projects` command open the projects home. A user binding in `[tui.keymap]` still puts it on any chord.

## 0.3.16

- A session created without a model, which runs on the daemon's own engine, now hands that engine's route to its sub-agents in single-model mode (bogusyogi/coderight#68). Before, its children re-derived a provider from the model's name, so `claude-*` went to OpenRouter. With a daemon started as `--model anthropic-direct::claude-haiku-5-5`, every executed and corpus bakeoff worker was refused with 401 and the bakeoff answered "live execution cost is unavailable". The route is the one `--provider` or the `provider::model` form of `--model` named, and is used only while the child's model is the engine's model. A configured boss model that replaces it drops the route.
- A session bound to the daemon engine's own route, whose workspace does not configure that route, uses the engine's base URL and key (bogusyogi/coderight#68). A bakeoff worker runs in a disposable worktree without the project's `.coderight/config.toml`. Before, it fell through to the provider catalog, which has no entry for a configured route name such as `anthropic-direct`, and every request failed with "invalid provider URL: relative URL without a base".
- An executed bakeoff compares a worker's answer without the `[sub-agent result] {...}` outcome trailer the worker adds for its parent (bogusyogi/coderight#68). Before, the trailer was part of the compared response, so no answer could match its expected text, and every task was reported as `wrong_output`.
- `hookError` is listed in the contract's `ProtocolEvent` kinds, and the terminal shows it as one line: "Hook error (the turn went on): <cause>" (bogusyogi/coderight#170).

## 0.3.15

- `POST /schedules` refuses a time zone outside the supported set with 400 and its reason, `unsupported IANA time zone: <zone>` for an Area/City name, as the scheduler contract (D28) states. Before, every validation failure in schedule creation answered "schedule create refused: Bad Request".
- A sub-agent that runs inside an engine-owned isolation worktree (its bypass-mode parent's, or the one a parallel writer gets) is not isolated a second time. Before, a bypass-mode child got its own worktree nested inside that one: the first of two parallel writers wrote where neither the parent nor its result trailer (`worktree: null`) pointed, and the second wrote one level below the worktree its trailer named (bogusyogi/coderight#558, `journeys/d24_sess`).
- An executed or corpus bakeoff puts its disposable worktrees under the repository's `<state dir>/worktrees/`. Before, it put them in the system temp folder, which the benchmark command sandbox does not let `git worktree add` write to, so every live bakeoff failed with 502 before its first provider call (bogusyogi/coderight#68, #50).
- A corpus bakeoff whose executor or verifier fails answers with that failure's message after "corpus bakeoff execution failed: ", and the daemon logs it. Before, the 502 carried no reason and nothing was logged (bogusyogi/coderight#68).
- A bakeoff whose live cost is missing names the worker sessions without a metered cost, with each one's model and transcript length. A failed draft names its own failure, and a worker's error text is kept ("live agent execution failed: <error>"). Before, both answered only "live execution cost is unavailable" (bogusyogi/coderight#68).
- `POST /runtime/executed-bakeoff` answers a failed executor or verifier with its message in `{"error": ...}`, as the corpus route does. Before, the 502 had an empty body (bogusyogi/coderight#68).
- Resume reads a stored log twice, a page at a time, and never holds it whole (bogusyogi/coderight#375, audit M12). The first read learns the ids, seqs and still-unsettled calls that resume needs. The second read rebuilds the transcript and the model context from one page of rows at a time. Before, every page was gathered into one list, folded twice, and stored payloads were put back in full, so resuming a 109 MiB log grew the daemon by about 430 MiB. Recovery behaviour is unchanged: interrupted effects are settled, a leftover partial reply is kept, and undecodable rows are quarantined, all as before. A log that ends at a different seq on the second read than on the first is refused, not rebuilt from a mix.
- After an MCP config reload (`POST /mcp/servers` and the other lifecycle routes), an idle session adopts its new MCP manager at once, so the old manager's pool leases are released. Before, the old manager and its leases stayed until the session's next provider turn, and the pool entry showed twice the session count (bogusyogi/coderight#171 FM-100).
- A TUI's plugin status and toast slots are filled before its first turn. `POST /commands/execute` takes an optional `workspaceRoot`. A plugin command uses it when its session is not stored yet, and only if the folder is an existing, trusted directory. The terminal sends the folder its turns run in with each slot refresh. Before, a session that had sent no message had no stored workspace, so every slot command was refused ("runs in a session's workspace") and the footer stayed empty (bogusyogi/coderight#137 A201, `journeys/d24_tui`).
- The terminal reads an empty plugin slot list again after 10 seconds, not 60. Its first list is taken as it starts, often before its host answers, and a plugin's slots then waited a whole minute to appear.
- Depends on rightkit-agent-coding-tools 0.2.6 and rightkit-agent-engine-core 0.2.4.

## 0.3.14

- A one-shot schedule whose misfire policy is `skip` no longer runs after downtime. A one-shot due while no daemon ran (its time is before this daemon's schedule runner started, or more than a minute past) is recorded once as `skipped` and never claimed. Before, a one-shot was due on any tick after its time, whatever its misfire policy, so a `skip` one-shot ran as soon as the daemon came back. A retry of a run that did start is unaffected (bogusyogi/coderight `journeys/d24_daemon`).
- `POST /sessions/{id}/kill` stops the session's whole subtree. Every live descendant, a background sub-agent included, is interrupted with it. Before, only the killed session was interrupted, so a background child kept running its tools until they timed out and then reported `completed` (bogusyogi/coderight#287 DFX-03, `journeys/d24_sess`).
- A scheduled agent prompt that reaches no engine (the session has no usable provider key and is answered with the missing-key notice) is recorded as a failed run, so retries and the run list see it. Before, the run stayed `submitted` with nothing left to finish it.
- Depends on rightkit-agent-coding-tools 0.2.5, which stops the foreground shell of a killed session with its whole process session.

## 0.3.13

- `POST /qualification/matrix/run` with no capabilities named runs every row of the matrix as written. Before, it looked each row up by its capability, so the two `read_file` rows both ran as `read_file.allowed`, and `read_file.outside_workspace` (the `/etc/hosts` probe) was never run or reported (bogusyogi/coderight#278, `journeys/d24_eng`).
- The daemon writes held-back runtime-middleware records within about a second. The store is rewritten at most once a second, and a span or observation recorded inside that second was written only when the next record arrived or at shutdown. A span recorded right after a write, such as the guard being switched back on, could stay in memory indefinitely (bogusyogi/coderight#539, `journeys/d24_daemon`).

## 0.3.12

- A session created with a `parentSessionId` and no permission mode starts in AutoSafe, as the engine configuration and the create-time Bypass refusal already assumed. Before, its live mode was seeded with Bypass, so over `POST /sessions` such a child ran a destructive shell command with no approval, in a trusted or an untrusted workspace (bogusyogi/coderight `journeys/w1orch` and `journeys/a`). A child forked or delegated by a session still takes its parent's mode, never above it. The scheduled-run verifier, which names no mode, now runs in AutoSafe.
- Side calls to the provider (the session title, the skill loop, background review) redact secret-shaped values before the request leaves, as a turn does. Before, the title request sent the first user message raw, so a token pasted into a session reached the provider unredacted (bogusyogi/coderight `journeys/w24fixed`).
- A request that goes out with no Membrane context because Membrane was unavailable when the daemon started now records one durable `context_degraded` receipt, as contract rule 26 requires. Before, the degraded path never reached request authorization, which is where the receipt is written, so such a session recorded none. A request rebuilt for a retry still records one receipt (bogusyogi/coderight `journeys/d24_prov`, #262).

## 0.3.11

- The automatic session title is generated on the engine the session runs on. Before, it took the daemon-wide provider only, so a session whose engine came from its own route (a `route::model` selection, a bare model a configured route declares, or a qualified Direct route) on a daemon with no daemon-wide default was never titled and published no `sessionTitleUpdated` (bogusyogi/coderight#692). With a daemon-wide default the title uses it as before.

## 0.3.10

- A session titled "CLI session" is given a generated title after its first answer, like an empty, "New session" or "Default session" title. `run` and `exec` create their sessions with that title, so before, a session started from the command line kept "CLI session" for good and published no `sessionTitleUpdated` (bogusyogi/coderight#692). The terminal's session picker and the browser client already treated the name as unnamed.

## 0.3.9

- The told `Session state` record keys each turn by its user event's sequence number (`seq:<n>`), not its timestamp. Timestamps have second resolution, so two turns sent within one second shared a key. A resumed process then rebuilt the later turn with the earlier turn's state line, and the rebuilt history no longer matched what the model was sent (bogusyogi/coderight#790, the loop-warning resume in `w38`). A record written by 0.3.7 or 0.3.8 is still read by timestamp when a turn has no sequence key.

## 0.3.8

- An auxiliary daemon (`serve --db <path>` on a database other than the default) publishes its discovery record beside that database as `<database file>.daemon.port`, atomic and owner-only like the primary's file. It removes the record on exit only while the record is still its own. `stop --db <path>` reads that record and stops the daemon with the same cooperative-then-pinned-signal steps as `stop`. Before, an auxiliary daemon wrote no record, so nothing could stop it except a raw signal. The primary's `<state root>/daemon.port` is never written or removed by an auxiliary daemon, even one whose database sits in the state root (bogusyogi/rightkit#1979, bogusyogi/coderight#699).
- The terminal's "Session folder is gone" card: Fork here now forks into the folder the terminal runs in (`POST /sessions/{id}/fork` with `workspaceRoot`), as the card says. Before, the fork kept the deleted folder (bogusyogi/coderight#691).

## 0.3.7

- A resumed session keeps the provider's cached prefix. The `Session state` text told with a user turn (the line, plus the start-of-session git snapshot the first time) is stored with the session, as `toldSessionState` in `config_json`. A resumed process rebuilds each earlier turn with the text it carried and tells the state again only when it differs from what the model was last told. Before, a resumed process rebuilt earlier turns without the line and re-told it with its first message, which cost one cache miss on every resume (bogusyogi/coderight#790, bogusyogi/rightkit#1983). A fork copies the record together with the parent's config, so a fork's copied turns rebuild the same way.

## 0.3.6

- The contract gives a response schema to the 74 routes that listed none and a request schema to the 34 write routes that listed none (the accounts, clients, file-system watch, execution terminal lease and workflow control-plane routes, and `POST /adapt/proposals/apply`, `/delegations/coding`, `/qualification/matrix/run`, `/internal/takeover`, `GET /context/discovery`, `/diagnostics/denials`, `/notifications/push-events/{id}`, `/provider-extensions`). Each schema is written from the handler's own types. `GET /health/machine/status`, `/health/machine/info` and `GET /openapi.json` reuse the schemas of the routes they alias. A body-less route that answers 204 documents an empty object.
- The arms are direct matches in `openapi_response_schema` and `openapi_request_schema`; the helpers they call are in `src/api_contract/served_schemas.rs`. No route, handler or behaviour changes.
- Clippy on Rust 1.100 is clean: the secret-file check returns its last condition directly, and the fullscreen selection highlight walks the selection lines it indexes (a selection on a transcript shorter than the viewport no longer indexes past its end).

## 0.3.5

Harness calibration, first part (bogusyogi/orthic#42 HRN-5). Additive; with the new options off the prompts are byte for byte those of 0.3.4. Requires `rightkit-agent-engine-core` 0.2.3 and `rightkit-agent-coding-tools` 0.2.3.

- `SessionRow` carries `permissionMode`: the live session's mode in the spelling `POST /sessions/{id}/permission-mode` accepts (`plan`, `ask`, `accept-edits`, `auto-safe`, `bypass`). Every live session has a mode channel, so a live row is never null. A client reads the mode from the row instead of remembering the last value it set (coderight#708). The engine takes up a new mode at the start of its next turn, so during a turn the row can show a mode the engine has not used yet. Unit tests check that the row carries every mode in a spelling the route parses, and that the contract lists them.
- Dormant rows in `GET /sessions` and stored rows from the session binding also carry `permissionMode`. For a session that is not live, it is the mode the session resumes in (sessions rule 35): a stored Ask or Plan, and Ask for every other stored mode or none. A test lists stored sessions and reads their binding rows. The `session` in the fork response carries it too, with `driverKind`, and the contract states which mode a row that is not live shows.
- `host_options::set_fable_directive_plain`: fable mode keeps effort `high` but appends a short directive (depth, evidence, a finishing criterion) instead of the longer one with self-review rituals and emphasis words.
- `host_options::set_posture_states_limits`: the session posture states how the iteration budget is charged (a read-only round counts as a quarter) and, for a scheduled run, its wall-clock limit (`max_seconds`, the figure the scheduler interrupts at); the reminder on each user turn says how long the session has run, computed from stored times so a rebuilt turn reads the same.
- `SessionRuntimeOptions::wall_clock_limit_s` carries a scheduled run's limit into the session; the scheduler computes it once (`scheduled_timeout_seconds`) for the posture and for its interrupt.
- `PausedBotSchedule` in the contract requires only `id` and `kind`; `expression`, `atUnixMs` and `paused` have serde defaults, so a package without them is valid input (#2232). Export still sends all five.
- `CreateExecutionWorkspaceResponse` lists the `workspaceRoot` and `storePath` that `POST /execution/workspaces` sends (#2238).
- Unit tests check both schemas against the type and the real handler.
- The contract (`GET /api/contract`, `/api/openapi.json`) lists the 101 routes the router mounted without listing them: accounts, clients, file-system watches, the execution terminal lease, session tasks and plugins, runtime metrics and the workflow API among them (#2201). The workflow run event stream is declared as `text/event-stream`.
- A unit test reads the router's own `.route(...)` calls and fails for any served route the contract leaves out, except those `data/option-gated-routes.json` marks `contract: false`.
- The same check counts the routes of the merged attention router, from `rightkit_agent_engine_attention::ATTENTION_ROUTES` (that crate's own test keeps the list equal to its router). Requires `rightkit-agent-engine-attention` 0.2.6.
- The attention requirement is 0.2.6 (was 0.2.5): the 0.2.5 on crates.io has no `ATTENTION_ROUTES`, so the crate's own tests did not build against the registry.
- Requires `rightkit-daemon` 0.9.6 (was 0.9.4): `PresenceClient::attach_as` and `Presence::hosting_count` first exist in 0.9.6; `membrane_binding/resident_host.rs` calls `hosting_count`, and `cli_presence.rs` and `api_clients.rs` call `attach_as`.

## 0.3.4

- Builds against `rightkit-memory-client` 0.2.0.
- Linux trust for Membrane (orthic#27 P5): `host_options::set_membrane_signed_manifest_check` takes the app's check of the signed runtime-artifact manifest, which the Membrane locator uses on a platform with no OS code signature. A compiled value; an app that sets none has no trusted Membrane on Linux.
- Clean under clippy 1.99 `-D warnings` at default features (#2135). The uncalled Membrane binding types are removed; `MembraneOutcomeV1` and its conversion stay.
- R26: the host field in the terminal footer, headless output and stream event; the host id is the host's identity, not its state folder name (#2104).
- WIR-2, APR-3, PSH-3, DEL-3, CCH-2, TUI-2, KRN-2 (R6, R24), CTX-2, LNK-2 and MBR-3: written behind switches that are off (#2025).
- EFX-2: effect receipts are stored before the effect and read as unknown until it finishes; durable storage is behind a host option (#2106).
- SBX-2: a Windows job's best-effort mode is never silent; uncapped vendor launches are counted and reported as a degraded sandbox (#2108).
- SBX-2: the browser client gets a scoped, short-lived credential instead of the daemon token, behind a host option (#2109).

## 0.3.3

- The seeded `default` session starts on the configured default model, as a session created over HTTP does, so its provider id resolves from a `[provider-routes]` entry. Before, it reported the default model with no provider id, and a client that requires one for a config route (CodeRight desktop) showed the model as unavailable and sent nothing.

## 0.3.2

- No blanket lint allowance: the crate-level `#![allow(dead_code, unused)]` and the module-level allows in `workflow/` and `api_workflows/` are gone, and the crate compiles with `-D warnings` on macOS, Linux and Windows in every feature state. Dead items found on the way are deleted, among them the unused workflow trigger inbox, the never-constructed native and conductor workflow adapters, two dead membrane-binding files and several unused helpers; items only tests or one feature use are gated with their users.
- The A2A attempt id is logged when a node deadline cancels it; the terminal-bench stub (feature `benchmarks` off) logs the request it refuses; `GET /runtime/context/adapt/status` no longer parses a query it ignored.

## 0.3.1 (unpublished)

Closes the review of 0.3.0: two stores no longer move with the environment unless the host allows it, two routes become options, five environment names are read only when they can matter, and a host's tools can read which routes its options remove. Written, not compiled.

- Stores: `<PREFIX>_TELEGRAM_BINDINGS` (the Telegram chat bindings file) and `<PREFIX>_PEER_TEAM_STORE_ROOT` (the peer-team store folder) now resolve through the same resolver as the other stores and follow `host_options::state_store_paths_from_environment`: with the option off the environment is not read for them at all. The peer-team store no longer falls back to a folder under the working directory: with no state root the store is unavailable and every `/peer-teams` route answers 503. (The Telegram bindings keep their last resort under the state folder name relative to the working directory, as CodeRight has it.)
- New options in `host_options`, each defaulting to 0.3.0's behaviour: `peer_teams` (default `true`; with `false` the six `/peer-teams` routes are not mounted) and `membrane_background_review` (default `true`; with `false` `POST /runtime/membrane/background-review`, which makes a provider call, is not mounted). Neither route has a contract entry in this crate, and nothing in this crate calls either route (no command, slash command or timer).
- Workflow environment names are read only when workflows are enabled for the process (`features.workflows_enabled`): `<PREFIX>_WORKFLOW_TRIGGER_SHADOW`, `<PREFIX>_WORKFLOW_SCHEDULE_CUTOVER` and the three `<PREFIX>_A2A_*` names. With workflows off none of them is read. `workflow_schedule_cutover_enabled` and `try_build_daemon_a2a_adapter` take the daemon state and the feature gate for this.
- The harness radar protocol suggestion names the host (`rightkit_agent_config::app_name()`), where CodeRight's text said CodeRight.
- Database folder: this server's earlier `<data>/RightKit` folder is looked at only while the host has no database of its own, so a host whose own database exists is never refused because a second one sits in `<data>/RightKit`.
- Cargo features, both in `default`: `state-store-env` and `workflow-a2a-env`. Turning `state-store-env` off removes every read of `<PREFIX>_{TEAM,MESSAGE,INSTINCTS,PERMISSION_RULE,PERMISSION_DENIAL,WORKSPACE_TRUST}_STORE`, `<PREFIX>_RUN_CHANGES_DIR`, `<PREFIX>_TELEGRAM_BINDINGS` and `<PREFIX>_PEER_TEAM_STORE_ROOT`, the names themselves and the workspace trust rule that follows the override: the stores sit under the state root and `host_options::state_store_paths_from_environment` has no effect. Turning `workflow-a2a-env` off removes the reads of `<PREFIX>_A2A_TRUST_ROOT_PUBKEY`, `<PREFIX>_A2A_DESCRIPTOR_JSON` and `<PREFIX>_A2A_EXECUTOR_URL`, the names, `try_build_daemon_a2a_adapter`, `Ed25519TrustRootVerifier` and `TrustedRemoteTransport` (these three are public only with the feature): the dispatcher gets no A2A adapter. A host that wants them gone writes `default-features = false` and lists the features it still wants.
- New `data/option-gated-routes.json` (shipped in the crate): per option, the method and path of every route that exists only while the option is on, the operation ids of those the contract lists, and the option's default. `removed_by_options` (the contract) is built from it, so the contract and the file cannot differ, and a unit test checks that every entry matches an endpoint table (or none, for a route the contract does not list), that the operation id is the one the OpenAPI document gives it, and that every option name is a real getter. Covered options: `mcp_public_server`, `plugin_marketplace`, `adapt_routes`, `peer_teams`, `membrane_background_review`, `cloud_workspaces`, `guest_shares`, `browser_consent_routes`, `license_status_route`.

## 0.3.0 (unpublished)

CodeRight's binary (`engine/bins/coderight`, 36356aa9b) is merged into this crate, so a host binary is a thin `main` that names itself and calls `run`. A fix, a hardening or a stricter check of CodeRight's applies to every host, and a product convention goes behind a host option that defaults to this crate's earlier behaviour. What CodeRight deliberately deleted is deleted here for every host (see "Deleted for every host"). Written, and not yet reviewed after the fix pass below.

- Breaking: `run` takes only the `HostIdentity`. The skill catalog and the skill host are no longer passed: the slash-command table, custom commands and skill manifests are `rightkit-agent-skills`, and a host that wants its own skill catalog installs it with `rightkit-agent-host-traits` before `run`. `run` now also: scrubs the licence variables first, names the hook and terminal-UI crates from the configuration names, redacts crash reports with every key the host holds and keeps the newest 20, exits quietly with status 141 on a closed pipe, installs the stderr tracing (info for `serve`, off otherwise; the command word skips `-c`, `--config`, `--caller` and their values). A host names its environment prefix, state folder and display name (`rightkit_agent_config::ensure_host_names`) and sets the options of the shared crates first; the crate documentation lists the order.
- New public module `host_options` (once-per-process setters and getters, each defaulting to this crate's behaviour): `query_token_on_sse_route`, `yes_flag_is_auto_approve`, `custom_command_template_arguments`, `custom_commands_claude_user_folder`, `membrane_context_fills_window`, `message_origin_on_replies`, `role_model_split_open_to_all`, `license_enforced`, `stamp_event_schema_version`, `shared_user_skill_dirs`, `provider_keys_from_environment`, `doctor_block_exits_with_one`, `mcp_public_server`, `destructive_cli_verbs_need_yes`, `daemon_endpoint_from_environment`, `cloud_workspaces`, `guest_shares`, `lan_listener`, `browser_consent_routes`, `license_status_route`, `rpc_mode`, `remote_ssh`, `cli_contract`, `active_stream_limit`, `bundled_skills`, `tool_registry_controls`, `web_client_assets`, and, from the fix pass, `state_store_paths_from_environment`, `plugin_marketplace`, `adapt_routes`, `acp_server`, `legacy_auto_approve_flags`, `license_file_clock`, `legacy_token_header`, `unattended_turns_auto_safe`, `notifications_dropped_in_quiet_hours`, `embedder_runtime_setup`. The two options for CodeRight's context pull (`conductor_context_pull`, `memory_recall_unverified_items`) are gone: the code has one path, CodeRight's.
- New public `scrub_inherited_licence_env`: a host calls it right after naming itself; `run` repeats it harmlessly. `HostIdentity::with_version` sets the version the server reports (`--version`, health and status routes, crash reports, MCP server info, the call journal); without it the version of this library is reported.
- The tool registry controls (`host_options::set_tool_registry_controls`) run once on every registry the server builds (session tools, tool listing, driver gateways, onboarding), so a host can replace tools the shared tools crate registers with its own bounded versions.
- Sessions: `POST /sessions/{id}/clone` is gone (`fork` replaces it; the response fields are renamed); the event stream skips rows it cannot decode and lists them as `skippedSeqs`; rewind restores through the history store; approvals check authority, then the remember flag (400), then guest links (403), then the session (404); the 310 second approval timeout on Claude `can_use_tool` is dropped; sessions hold a lease and start-up marks sessions left running as interrupted. The CLI JSON error is `{error:{code,message,retryable}}` (`cli.error.v1` is gone); `--context-mode` is removed; `web` replaces `web-url`; `/cli-runtime/matrix-cell` and `cli-runtime` are removed; the plugin marketplace (routes, commands, provenance fields) stays behind `plugin_marketplace` and `mcp status` behind `mcp_public_server`; `acp-server` stays behind `acp_server`; `run` and `review` keep `--auto-approve` behind `legacy_auto_approve_flags`. `recipe run --auto-approve` and `run --bypass-approvals` are removed for every host. A removed command or flag is hidden from the help and refused as an unrecognised subcommand or unexpected argument.
- Daemon: the single-owner takeover is CodeRight's: it stops only the daemon the published discovery record names, through `rightkit_daemon::stop_identity` with the expected executable, and never bypasses the lock; the reload saga is `rightkit_daemon::reload` with CodeRight's launch and activation hooks (`daemon/reload.rs`, `daemon/lifecycle_backend.rs`); the worker journal is `.rkj` (an old `.jsonl` journal is removed at start); ordered shutdown and idle eviction take CodeRight's shapes (`HandoffAttempt`, `EvictionDrain`); the router carries no CORS layer, because the loopback host (`loopback_adapter`, over `rightkit_daemon::loopback`) applies CORS, the Host and Origin checks and the per-class request rate before it; `tower-http` and the `auth::RateLimiter` are gone.
- Optional modules a host turns on with options: the forge connection and cloud workspace routes, guest share links with the guest-only LAN listener (`serve --lan`, `discover`), the browser consent routes and `/browser-consent`, `GET /license/status`, the `rpc` command, the `ssh` command, the `contract` command with the per-call journal and dry-run receipts, and the `/web` client files.
- Other wire changes: process rows carry nullable lease fields; browser workspace errors have codes and named shared browser profiles are removed; the qualification matrix is `ops006.v2` (six more rows); schedule handlers return message bodies; new `/runtime/instincts` and `/runtime/admission-trace`; workspace skill routes `/workspace/skills*`.
- Fixes and hardening taken from CodeRight: a route's provider key is read only from the host's credential source (a name outside `<PREFIX>_<NAME>_API_KEY` finds nothing); the Github sign-in no longer reads the `gh` CLI or `GH_TOKEN`; scheduled runs in an untrusted workspace fail early, and an untrusted workspace gets no workflow mapping or admission; webhook and scheduled sessions run in `ask` (`auto-safe` where the host sets `unattended_turns_auto_safe`); the background provider and the projection are egress-checked (a private LAN base URL is refused unless approved); a LAN query-string token and an overflowing `share --expires` are refused; the per-workspace policy refuses paths the default deny list names; an approval card's letter keys decide only while the composer is empty, from 400 ms after the first draw (the 0.2.0 rule), so a key typed over a draft never decides it.
- Environment names that were literal `RIGHTKIT_` are read under the host's prefix: `A2A_EXECUTOR_URL`, `A2A_TRUST_ROOT_PUBKEY`, `A2A_DESCRIPTOR_JSON`, `WORKFLOW_SCHEDULE_CUTOVER`, `PEER_TEAM_STORE_ROOT`. The generic webhook header names in the API contract follow the host (`X-<App>-Signature-256`, `-Delivery-Id`, `-Event`). The ACP version refusal names the host.
- Dependencies: adds `rightkit-agent-skills` 0.2.0, `rightkit-agent-engine-history` 0.1.6, `rightkit-agent-tools` 0.4.4 (no default features), `tower` 0.5 (`util`), and the `lan-discovery` feature of `rightkit-daemon`; enables the `host` feature of `rightkit-agent-coding-tools`; drops `tower-http` and `rightkit-agent-host-traits`. Requirements are raised to the versions CodeRight's binary was built against: `rightkit-agent-config` 0.1.6, `rightkit-agent-engine-core` 0.2.1, `rightkit-agent-coding-tools` 0.2.1, `rightkit-agent-orchestration` 0.1.8, `rightkit-llm` 0.7.2, `rightkit-hooks` 0.3.1, `rightkit-agent-policy` 0.2.4, `rightkit-agent-engine-protocol` 0.4.1, `rightkit-agent-engine-storage` 0.3.1, `rightkit-agent-engine-attention` 0.2.2, `rightkit-memory-client` 0.1.1, `rightkit-bot-messaging` 0.3.2, `rightkit-daemon` 0.9.4 and the other path crates named in the manifest.
- Removed: the `dogfood_inventory` dump (CodeRight deleted `__dogfood-inventory`), the `Command::CliRuntime` definition, `DaemonState::gateway_credentials`, `ContextMode`, and the local `blueprint_tools` copy (the Membrane read aliases come from `rightkit-memory-client`). `memory_save` is this crate's own tool (`memory_save_tool`): it refuses every write whose origin is not the user's own session unless the operator approved that exact call (`rightkit_agent_policy::memory_write_is_authorized`), for every host; the shared tool of `rightkit-memory-client` asks only for outside content and writes provenance records, and is not registered.

### Fix pass after review (security and parity)

Deleted for every host (CodeRight deleted them; only stale lines of this crate's earlier snapshot kept them): the per-turn, sub-agent, conductor and gateway memory injection (`retrieve_session_memory`, `retrieve_workspace_memory`, the receipt types, `MemoryProvenanceStore` and its tuples, `daemon_memory_block_provider`), the turn and execution journal (`journal.rs`, `journal_dir`, `with_journal_dir`, recovery markers; the prompt prefix it wrote was unredacted), the twin's reload saga and takeover signal path, the Telegram base URL override (`<PREFIX>_TELEGRAM_API_BASE`), the `TINYFISH_API_KEY` environment read, the `<PREFIX>_SERVE_FORCE` message, the codex client-version environment override, `recipe run --auto-approve`, `--bypass-approvals`, the H9 retention callback and the compaction decision provider's unused fields, `blueprint_init`, the unused `DelegationClaim` and `issue_child_lease`, and the `/web` files being public on the loopback listener (they need the bearer, as every other route does).

Behind an option whose default keeps this crate's earlier behaviour and which CodeRight turns off (see `host_options` for each): `state_store_paths_from_environment` (the `<PREFIX>_*_STORE` and `<PREFIX>_RUN_CHANGES_DIR` overrides; with it on, the workspace trust store has one resolver every trust check reads), `plugin_marketplace` (always requires `trustAccepted`, verifies the entry signature before recording `signed`, checks the target version and the manifest version against the plugin-id character set in the handler; the CLI sends `trustAccepted` for a marketplace verb only with `--yes`), `adapt_routes` (the six Adapt routes confine every client-supplied file to the workspace named by `workspaceRoot`, which must be a workspace the engine knows; `insights` is on every host), `acp_server`, `legacy_auto_approve_flags`, `license_file_clock` (with it on a licence owner that names no licence directory is Free, and a missing ledger file of an initialised install refuses whether or not a mark was delivered), `embedder_runtime_setup`. Behind an option that defaults off and that CodeRight turns on: `legacy_token_header`, `unattended_turns_auto_safe`, `notifications_dropped_in_quiet_hours`.

Other: stored approval events carry `reason: null` as CodeRight stores them; the Settings API leaves out the budget keys the host retired (`rightkit_agent_config::retired_config_keys`); the isolation-mode label accepted from a stored attestation is the host's own; one name for the state folder (`rightkit_agent_config::state_dir_name()`; `run` refuses an identity that declares another); the database is also looked for in this server's earlier `<data>/RightKit` folder; the presence heartbeat falls back to 10 seconds; `--remote-bin` is checked; the unused dependency `rightkit-agent-engine-api-sessions` is dropped. The README of the consumer under `ci/consumers/rightkit-agent-server` and its pin are not changed here.

## 0.2.0 (unpublished)

- Requires `rightkit-agents` 0.3.0 (dependency requirement raised; this crate names no re-typed item).

- Requires `rightkit-agent-engine-core` 0.2.0: the two `CompactionCommandV1` literals set `instructions: None`. No behaviour change here.

- Requires `rightkit-agent-coding-tools` 0.2.0. The resource-profile variable is read under the host's environment prefix (`process_resource_profile_env_name()`), the workspace task file is found under the host's state folder name, and the process list reads each lease once per row.

- Requires `rightkit-agent-config` 0.1.5: the `ProviderRouteConfig` and `AgentOverride` literals (onboarding, local models, promotion, settings) fill the fields 0.1.5 added from `Default`. No behaviour change here.

- Requires `rightkit-terminal-ui` 0.2.0 (breaking; see its changelog). The event match covers the new `ToolArgumentsPartial` and `RateLimit` variants (no row; this host emits neither), the two `Usage` literals set `completion: 0`, `cost_billed: false`, `rate_limit: None`, `cache_ttl_ms: None` (no source on the wire event here), session picker rows carry `root` with `unread` and `pinned` false, and the `*` pin key answers "Pinning sessions is not available in this host." (no pin store). Approval cards now get `with_composer_had_text` from the composer's state after each key, so the letter keys `y a s n t` decide while the composer is empty, from 400 ms after the first draw, in addition to digits, arrows with Enter, Esc and Ctrl-Y/Ctrl-N; the card names the permission mode (`Ask mode`). The dead click test for the removed `copy · c` row is gone; the `c` key still copies. Written, not compiled.

- Desktop notifications raised during quiet hours are held, not dropped: the row is stored with `releaseAt` (Unix seconds, when the quiet hours end, each window read in its own zone) and the `/notifications` list leaves it out until then. `NotificationRow` gains optional `release_at`. The append now holds `lock_attention_state` across its read-modify-write. Written, not compiled.

- `doctor` hooks probe: proves the destructive-command guard refuses `rm -rf /` through `rightkit_agent_policy::catastrophic_reason` and reports `block` when it does not, instead of constructing the deprecated `rightkit_hooks::agent_hooks::DestructiveGuard` and always reporting `pass` (rightkit#1687). Evidence id `destructive_guard_default` is now `destructive_guard_refuses_root_delete`.
- Requires `rightkit-bot-messaging` 0.3.1 (webhook delivery records no longer keep the URL path; see its changelog). No other change: the new host options stay off.
- Requires `rightkit-mcp` 0.9.0 (agent MCP server options, bearer config, prompts and the CodeRight sync; see its changelog).
- Requires `rightkit-llm` 0.6.0 (provider host settings; see its changelog). Handles the new `ProviderError::QuotaExceeded` (a definite refusal, so a model fallback is allowed), drops the stream events that only a host option produces (`UsageCost`, `RateLimit`, `ToolArgumentsPartial`; this client turns none on), sets `ProviderRequestMetadata::response_schema` to `None`, and reads the key-store service through `key_migration::service()`. No behaviour change.
- Builds against `rightkit-agent-engine-protocol` 0.4.0: events it emits leave the new optional fields unset (`tool_call_id`, `AgentRosterRow` `provider`/`cost_usd`, roster `main`/`total_cost_usd`/`cost_known`, `ArtifactVerdict::confidence`), and the event matches handle `ToolArgumentsPartial` and `SubAgentOutput`. No behaviour change.

- Builds against the protocol's new `origin` and `phase` fields: assistant messages and completion events it emits carry `origin: None` and `phase: final`. No behaviour change.

- Fix: the machine-status and execution-observation schema ids are the wire formats of the crates that own them (`rightkit-agent-engine-api-platform::openapi::MACHINE_STATUS_SCHEMA`, `rightkit-agent-engine-runtime-middleware::EXECUTION_OBSERVATION_SCHEMA`), no longer derived from the host app name, so an app other than `coderight` no longer disagrees with them. Unchanged for `coderight`.

- Breaking: product names are host-supplied. Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-server-redraw.md.
  - `run(identity, skill_catalog, skill_host)` takes a new first argument, `HostIdentity` (new public module `host_identity`, re-exported with `HarnessRadarData`). Every `coderight` the library wrote now comes from it: the command name in messages and the clap command name, the `[{app}]` log tag and the `{app}> ` prompt, the state folder `.{app}` (workspace and home: schedules, notifications, worktrees, skills, hooks, commands, plugins, constitution, understanding, sandbox settings, stores), `~/.config/{app}`, `{app}.db`, wire schema ids and labels (`{app}.context-status.v1`, `{app}.error.v1`, `{app}.cli.*`, `{app}.session_handoff.v1`, `{app}.trigger/v1`, `{app}:cron`, ...), HTTP headers (`x-{app}-capability-token`, `x-{app}-driver-instance`, `x-{app}-client-id`, `x-{app}-authenticated`, the generic webhook headers), hash domains (inference selection, foreground memory cursor, background provider authority, trigger dedupe, bake-off corpus secret), thread names, temp folders, the MCP server name and the `mcp__{app}__` tool prefix, `{app}-daemon`, the transcript host and event type, the licence app id (`license::expected_app()`, was `EXPECTED_APP`), and the Github sign-in credential namespace.
  - An app that passes `HostIdentity::new("coderight")` gets byte-identical paths, ids, headers and digests to 0.1.1, except two internal names: the tracing targets are `agent_server.workflow.*` and `agent_server.router_seam` (were `coderight.*`; tracing needs a constant), and the no-tools sentinel in a CLI run's allowed-tool list is `__host_no_tools__`. Before `run`, or in a library use without it, the neutral name `agent-server` applies.
  - The Github App client id is no longer in the library (it was a constant in `src/github_signin.rs`): pass it with `with_github_client_id`; without one sign-in reports that it is not configured.
  - The OpenRouter `HTTP-Referer` was CodeRight's repository URL: it is `with_homepage`'s value, and none is sent without one.
  - Doc comments and help text say `{app}` for the app name (151 lines).
  - Left: four names owned by other crates (`coderight_agent_id` of `rightkit-agents`' driver binding record and `rightkit-agent-engine-storage`'s column; `metadata.coderight` of `rightkit-agent-host-traits`' skill manifest).
- Data out of the library:
  - The harness-radar watch-list (`data/assets__harness-radar__*`, CodeRight's `assets/harness-radar`) is deleted; the app passes its own with `HostIdentity::with_harness_radar`, and without one `/runtime/harness-radar` is an empty feed. The refresh prompt no longer names CodeRight's repository paths.
  - Deleted, unused since the tests were removed: the six `cli-json` fixtures and the bot profile fixture.
  - The steering queue was source kept under `data/`: it is `src/api_sessions/steering.rs`. The built-in role packs are `data/role-packs/*.v1.toml`.
- New feature `benchmarks` (off by default): the evaluation harness (`api_benchmarks`: role benchmark, promotion, compare and judge, terminal-bench, executed and corpus bake-offs, soak) and the benchmark history. Without it the routes and their OpenAPI entries are absent, `/benchmarks` reports none recorded, `/terminal-bench run` and a skill proposal's terminal-bench run answer 501, and a skill proposal's role benchmark is scored but not recorded. CodeRight enables it to keep 0.1.1's surface.

- Requires `rightkit-doctor` 0.2.0 (the one engine doctor report; `rightkit-engine-host` 0.2.0 deleted its copy). No behaviour change here.
- Private copies deleted in favour of the crates that own them ("no duplicate code"). Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-platform-redraw.md.
  - `src/github_app` (11 files, 3.5k lines, 95-100% identical to `rightkit-github`): deleted; the only caller, the TUI's pull-request pane, uses `rightkit_github::forge_client`. Its forge requests now say `User-Agent: rightkit-github-forge-client/0.1` (was `coderight-forge-client/0.1`).
  - `src/github_signin.rs` (the device-flow sign-in, a copy of `rightkit-github::signin`): now a thin host module that installs this host's client id, the `coderight` credential namespace and `RIGHTKIT_DISABLE_OS_KEYCHAIN` with `signin::configure` and calls the crate. Same credential entry, same flow.
  - `src/scheduler/model.rs` and `time.rs` (copies of `rightkit-scheduler`'s model and time) and the bot profile and schedule lifecycle types at the top of `api_schedules.rs` (identical to `rightkit-scheduler::profile`): now re-exports of `rightkit-scheduler`. The runner (execution, delivery, lifecycle, persistence) stays here for now.
  - `src/membrane_binding/host_observation.rs` (the H9/H10 v1 observation shapes, a copy of `rightkit-context-protocol::host_observation`): now a re-export; `HostReceiptProvenanceV1` is the protocol's `HostObservationProvenanceV1` (same fields, same JSON). Validation errors are the protocol's typed errors.
  - `src/telegram` (the long-poll loop, the Bot API calls, the HTTP daemon client and the runtime status, 0.7k lines): moved to `rightkit-bot-messaging` (`telegram_poll`); `telegram_task` passes the binding store path (`RIGHTKIT_TELEGRAM_BINDINGS`, else the state root) and re-exports the status types.
- Requires `rightkit-github` 0.1.1, `rightkit-scheduler` 0.1.2, `rightkit-context-protocol` 0.1.1 and `rightkit-bot-messaging` 0.1.2 (new or raised).

- Renamed dependencies, no behaviour change: CodeRight's learning crate is `rightkit-agent-learning` 0.1.0 (was `rightkit-adapt` 0.1.x) and its memory client is `rightkit-memory-client` 0.1.0 (was `rightkit-memory` 0.1.x); requires `rightkit-agent-engine-api-workflows` 0.2.0. The harness-radar feed (watch-list parsing, diffing, proposals), CodeRight's backlog intake that `rightkit-adapt` 0.1.x carried, is this crate's private module `harness_radar_feed`; its only user was this crate's `/runtime/harness-radar` routes. Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation.
- Requires `rightkit-agent-engine-protocol` 0.2.0 (its approval records carry the approvals core's `Binding`, a mandatory digest, instead of an optional `payload_digest`) and `rightkit-agent-engine-core` 0.1.1. "Approve for session" on a tool with no command always installs the payload grant: every pending approval now carries its core binding, so the branch that approved once without a grant (no digest) is gone. Decision 4 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Agent engine") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-engine-contract-design.md.

## 0.1.1 (unpublished)

- Follows its dependencies' current API (commit 87c88e95, rightkit#1560): `host_agent_id` on `DriverBindingRow`, `SpawnRuntimeKind::HostNative`, `ensure_host_mcp_registered` and `HOST_MCP_SERVER_NAME` (the MCP server is `rightkit`, the Claude tool prefix `mcp__rightkit`), the five-field unauthenticated `/health`, the budget fields read from the persisted config, the hooks dry run over an `IdentifiedHook` list, the generic `ImportRequest`, the new `PluginError` and `ToolPolicyEvent` variants, `try_update` for `fetch_update`. The isolation-mode parser accepts both `exclusive_rightkit_gateway` and the stored legacy `exclusive_coderight_gateway`.
- `DriverRuntimeEvent::Normalized` carries a `Box<NormalizedEvent>` (clippy::large_enum_variant; the dependency boxes the same payload in `CodexMessage::Notification`). Internal type; the library's public API is otherwise unchanged.
- Fix, data loss: saving a workspace-scoped local-model route (`POST` provider route, workspace scope) and the toolset saves read their starting config from `<workspace>/.coderight/config.toml` but `ConfigLoader::update_workspace_from` writes `<workspace>/.rightkit/config.toml`; with no `.coderight/config.toml` the save started from `HostConfig::default()` and replaced the whole `.rightkit/config.toml` with defaults plus the one change. Both now read, write and report `<workspace>/.rightkit/config.toml` (the file `load_files_for_workspace` reads), and the settings config-status listing names that path. No migration of a `.coderight/config.toml`: app-settings never read it.
- Fix: the workspace task listing reads `<workspace>/.rightkit/tasks.json`, the file the `task_tools` of rightkit-agent-tools write (it read `.coderight/tasks.json`, which nothing writes).
- Dependency requirements raised to the versions that contain the APIs above: `rightkit-agents` 0.2.4, `rightkit-agent-tools` 0.3.3, `rightkit-agent-engine-storage` 0.1.1, `rightkit-agent-engine-protocol` 0.1.1, `rightkit-agent-engine-api-platform` 0.1.1, `rightkit-agent-plugins` 0.1.1, `rightkit-hooks` 0.2.3, `rightkit-logs` 0.3.9.
- `list_mcp_sources` (rightkit#1245) joins the MCP gateway tool list (`--no-mcp` removes it), the TUI render classes and the `research-gateway`, `mcp-discovery` and default read-only toolsets, next to `list_mcp_tools`.
- Removed the whole `tests/` tree, the `coderight` and `ops004_driver_fixture` harness binaries, the `e2e` test target, the `e2e-harness` feature and the dev-dependencies (`base64`, `tiny_http`, `portable-pty`, `vt100`, the test copy of `rightkit-app-settings`) (Adrian, 2026-11-03: "My decision was no unit tests. Only e2e."; "no dummy data, no fucking made up shit. real data."). Every file was cargo-driven against fakes (the scripted and mock LLM providers, `FakeMembrane`, `FakeHttp`), an isolated temporary suite root (the `test_isolation` module no longer exists) and a harness binary with empty skill services, so none drove the real installed app. The real end-to-end run is the owner app's `rightkit-qa` journey against the installed build, under snapshot and restore. The library API is unchanged.
- Removed test-only code: `NodeDispatchContext::for_test` and its `Default` impl (Adrian, 2026-11-03: "make sure no debug assertions in their respective apps/ repos"; "My decision was no unit tests. Only e2e."; "dev mode, is mine. im the fucking owner, my data. no dummy data ... real data. snapshot and restore."). Release behaviour unchanged.

- rightkit#1501: the licence snapshot is delivered over the daemon's private IPC and the loopback HTTP route `/internal/license-snapshot` (bearer token only, no peer identity) is retired. New module `license_ipc` hosts service `engine-license-<port>` with method `license.snapshot` (`rightkit_daemon::LICENSE_SNAPSHOT_METHOD`, allowed for app `coderight`); its handler calls `LicenseGate::deliver_from_owner(cx, &policy.host_expectation(), frame)`, which runs the daemon's peer check (same user, the owner's executable pinned by pid and start time, and the code signature from `PeerPolicy`) before a byte of the frame is read. `DeliveryError::Unauthenticated` is the `forbidden` wire error. `LicenseGate::deliver` is now private. Launch locators: `LicenseLocators` gains `owner: Option<OwnerLocator>` read from `RIGHTKIT_LICENSE_OWNER_EXE` plus `RIGHTKIT_LICENSE_OWNER_TEAM` (macOS team id) and/or `RIGHTKIT_LICENSE_OWNER_SIGNER` (Windows signer); they carry the licence prefix, so they are removed from the environment with the rest. Without an executable and a signing identity no service is hosted and the daemon stays Free. The owner side (CodeRight) delivers `reply_snapshot` after launch and after every licence invalidation, and must pass the new locators.

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0

- Initial release: engine binary library moved from CodeRight.
- Licensing: the daemon no longer reads the owner's credential store (preflight C3-05). It holds an
  `EngineSnapshotCell` and verifies the owner's snapshot with `EngineEntitlements::from_snapshot`
  over the owner's read-only anti-rollback ledger. The owner delivers the snapshot as a
  `rightkit_credentials::handoff` Reply frame to `POST /internal/license-snapshot` (per-launch
  bearer token) and gets the Ack frame back. Until the first delivery the gate is not Pro.
- The only licence launch locator is `RIGHTKIT_LICENSE_DIR`; `LicenseLocators` lost the credential
  service and account fields. `LicenseGate::open` no longer opens any credential store, and
  `with_parts` is replaced by `with_config`. The `rightkit-device` dependency is dropped and
  `rightkit-license` is used with `engine-snapshot` instead of `client`.
