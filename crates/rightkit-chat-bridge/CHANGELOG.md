# Changelog

## 0.2.13

- Fix (bogusyogi/pulse#795): a message sent from a plain terminal is marked UNVERIFIED in its header even on this computer ("UNVERIFIED sender: a terminal, not a chat; it cannot carry your user's words ..."), and never shows a "the user said" block: a terminal sender (`from.session` is `chat::CLI_CALLER_ID`) is never verified, whatever the envelope claims (`Origin::terminal`). A sender on this computer that was not proven from its process is also marked. The `reply` refusal for a terminal message now says `said` cannot confirm it and points to `--as-chat`.
- Additive (bogusyogi/pulse#795): `chat send --as-chat <chat>`, for a terminal that speaks for a chat on this computer. The chat must be live in this user's roster; a command that runs inside a chat may name only its own chat; `--from` and `--as-chat` together are refused. The message is from that chat's id, so `said <id>` reads that chat's transcript and `reply <id>` routes there, but it is not verified and carries no stamped user words, so it shows UNVERIFIED.
- Fix (bogusyogi/pulse#793): `chat reply` is accepted from a Claude chat whose whole process restarted (a resume after a quit) and whose session id changed with it, when that chat's registry file carries the chat name and folder the reply route recorded (`ReplyRoute::to_cwd`, new, saved with the route) and the process that received the message is verifiably gone (`chat::route_restarted`). Only the addressed chat's own successor can use the route: a live receiving process, a different name or folder, or a caller not proven from its own registry file is still refused. Before, only the same live process (`route_successor`) was accepted. Routes saved before 0.2.13 have no folder and keep the old rule. Replies to a restarted sender were already keyed by its chat id.
- Fix (bogusyogi/pulse#693): the chat tick's background pass no longer runs its stages one behind another in one thread. The sweep of this computer's chats (`local_chats`), the reply restore, queued reply retries and receipts, and the link poll each run on their own thread (`chat-scan`, `chat-delivery`, `chat-links`), each skipped while its last run is still going, so a 30 to 80 s sweep no longer holds receipts, replies or the link poll. `chat.tick.slow` and `chat.tick.recovered` name the lane (`background_scan`, `background_delivery`, `background_links`).
- Fix (bogusyogi/pulse#693): one sweep of this computer's chats runs at a time. A receive, send or reply that met an old scan while another sweep was running swept every profile, thread and harness again for itself, so one slow sweep became many and each message waited on them (refused after up to 218 s, queued 48 s); it now takes the last scan at once. Only a caller with no scan at all sweeps unaided.
- Fix (bogusyogi/pulse#693): the link poll for the page waits at most 20 s for any link (`links::list_all_within`), so a dead link no longer holds the list for an ssh timeout; one pass over queued replies, and one over the receipt outbox, posts for at most 20 s and leaves the rest for the next pass, so one slow link cannot hold every other reply and receipt behind it.
- Fix (bogusyogi/pulse#644): `restore_reply_listeners` and `receipts::prune` no longer run inside `chat::hub::start`; a thread (`chat-start-housekeeping`) runs them after the heartbeat, so a start returns in the registration and heartbeat time, and the delivery pass repeats the restore until it has happened. `receipts::prune` takes the lock of `receipts::background`, so a watch is never reported twice. `chat.hub.slow_start` is written from that thread (`offStartPath: true`) when the two calls take 1 s or more.
- Docs (bogusyogi/pulse#583): `muse::muse_wake_command` says what the code does. Muse has no wake entry (it returns `None`; nothing calls it), so an idle Muse chat is held and `museWakeIdle` changes only the receipt wording; no wake or Muse delivery path was added. The Pulse chat contract (`docs/contracts/chat.md` C-D15) is corrected to match.
- Not compiled or run.

## 0.2.12

- Fix (bogusyogi/pulse#729): the `agy` turn that carries a message no longer inherits the sender's chat variables (`CLAUDE*`, `CODEX_THREAD_ID`, the hook harnesses' `<KIND>_SESSION_ID`); they made a command run by that turn take the sender's chat for its own. The call runs through `rightkit_child_process::run_command` with those variables removed.
- Additive (bogusyogi/pulse#693): `chat.receive` with `state: refused` carries `reason`, a fixed word: `chat_off`, `expired`, `own_sender`, `chat_gone`, `id_conflict`, or `delivery` (the chat's own delivery refused it). Before, the log could not say why a refused message was refused.
- Additive (bogusyogi/pulse#693): a roster sweep (`roster::local_sessions`) that takes 2 s or more logs `chat.roster.slow` with the time of each source (`processesMs`, `claudeMs`, `desktopMs`, `codexMs`, `harnessMs`, `antigravityMs`), so a stall of the hub's `local_chats` stage names its slow source.
- Additive (bogusyogi/pulse#615): a Codex rollout stored as `rollout-*.jsonl.zst` is read like a `.jsonl`: `chat read`, `chat said` and the roster's busy/idle check decompress it in memory (`ruzstd`, a pure-Rust decoder) up to 64 MiB; a rollout recorded as `<name>.jsonl` that exists only as `<name>.jsonl.zst` is found.
- Additive (bogusyogi/pulse#644): `chat.hub.slow_start` also records `restoreMs` (`restore_reply_listeners`) and `pruneMs` (`receipts::prune`), so a slow start names the call to fix.
- Fix (bogusyogi/pulse#447): the hook-seen folders are also capped at 4 MiB of files (with the 1000-file and 14-day caps), and reply routes at 32 MiB (with the 10,000-file and 30-day caps); oldest go first, the newest always stays, and only Pulse's own `*.json` routes are removed. Not compiled.

## 0.2.11

- Fix: a Claude Code chat started as a background job (`kind: "bg"` in its session file) is listed and can be messaged; a spare job with no chat in it (`spare: true`) stays unlisted. Before, only `kind: "interactive"` terminal chats were listed, so such a chat could send and never receive (bogusyogi/rightkit#1975).
- The `chat.peers.sweep` log event also records `scanMs`, `peersMs` and `listingMs`, so a slow answer names its slow step (bogusyogi/pulse#769).
- Fix (pulse#773): an idle Antigravity chat or hook-harness chat (Muse) that was active within 6 hours is no longer refused as `stale_recipient`; before, only idle Codex chats had that exemption, so a send was refused while the error said "last active 1 min ago; more than 6 hours is stale". The refusal text now names the real reason: "more than 6 hours is stale" only when the chat was last active more than 6 hours ago.
- Fix (pulse#729): an `agy` run that exits with an error that is not a running turn leaves the message in the chat inbox and answers `held`, not `refused`; `refused` stays for an invalid conversation id.
- Fix (pulse#449): `Store::open_default` no longer calls `rightkit_fs::sweep_stale_temps`. It removes nothing and on Windows takes a process snapshot per dead-writer temp name on every open (every chat scan, status write and peer request).
- Fix (pulse#774): chat refusals, receipts and errors name the host product again instead of "the app", through the brand (`@product@`, `@cli@`): the hub and control timeouts, the device-link lookup note, the journal and delivery receipts, the install and uninstall notes ("no Pulse hooks" and "no Pulse state folder" read right again), and the hook delivery lines. `ChatError::NotFound` reads `no chat matches "<x>"; see `<cli> chat peers``. `install::TRUST_NOTE` is now the function `install::trust_note()`.
- Additive (pulse#777): `chat send --self` and `chat inbox --self`. `send --self [<text>…] [--from CHAT] [--stdin] [--json]` delivers into this computer's own QA inbox, a reserved session (`chat::SELF_SESSION`, `qa-self`) whose inbox file sits in the chat inbox folder beside every chat's, so QA can send a real message that reaches no chat. It is the only recipient (no chat, `--to`, `--device`, `--kind`, `--all`, `--file` or `--even-if-stale` with it) and takes the send path of a chat send (Chat-off refusal, envelope limits, sender proof and stamp, delivery record, trace, receipt); only the last hand-off differs (`chat::send_self_traced`). The receipt is `delivered` once the message is written to the QA inbox, and `chat trace <id>` and `chat receipt <id>` work for it. `inbox --self` reads it in the shape of `inbox`. `peers` never lists it and `--all` never reaches it; a send to the QA inbox does not count as chat activity.
- Removed the unit test module `listed_kind_tests` (tests on fake data are not kept).

## 0.2.10

- A command run inside an Antigravity chat is that chat: `agy` is a chat process and `ANTIGRAVITY_CONVERSATION_ID` names its conversation, so `whoami`, `reply` and `send` no longer take the sender to be the chat that messaged it (bogusyogi/pulse#729).
- An Antigravity turn that is still running when agy stops waiting is `delivered`, not `refused`, and agy waits 30 s for it, not 150 s.

## 0.2.9

- Fix: a message to an Antigravity chat is posted with `agy --conversation <id> --print <text> --print-timeout 150s --output-format json`, and the receipt comes from agy's own `status` (`delivered` on `SUCCESS`, `refused` otherwise with agy's error text). The earlier `agy agentapi send-message` entry only works from inside Antigravity: from outside it failed with `ANTIGRAVITY_LS_ADDRESS is not set`, so every send was refused (bogusyogi/pulse#729).

## 0.2.8

- Fix: a hook harness whose hook runs detached (Muse on Windows: the plugin launcher's parent has exited) registers the live harness process, the one naming the session on its command line (`muse resume <id>`) or the only one running, instead of the exited launcher, which made a running Muse chat look gone ("no chat matches", 2026-11-30).

## 0.2.7

- Additive: Antigravity chats (`chat::antigravity`, kind `antigravity`). The roster lists Antigravity's conversations from its own indexes (`~/.gemini/antigravity-cli/conversation_summaries.db` and `~/.gemini/antigravity/conversation_summaries.db`, read-only, merged by id): every running one, and with terminal chats on the idle ones changed within the terminal window. A message reaches one through Antigravity's own entry, `agy agentapi send-message <conversation id> <text>` (no console window, 30 s limit): `queued` when agy accepts it, `refused` with agy's reason, `unsupported` when agy is not installed. A running turn is listed `live`/`busy`, anything else `stale`/`idle` (bogusyogi/pulse#643).

## 0.2.6

- Fix (bogusyogi/pulse#644): a Chat start slower than 1 s is logged as `chat.hub.slow_start` (`doneMs`, `registeredMs`, `heartbeatMs`) instead of being set as Chat's last error, which apps show to the user as an error (Pulse J-001 failed on it).

## 0.2.5

- Fix (bogusyogi/pulse#582): every engine call of the command line is bounded. `confirm` bounds each call to 20 s (an engine that never answers ends as unknown); the device-link lookup and the member-role lookup that `status` and `peers` make wait at most `PEERS_WAIT`.
- Fix (bogusyogi/pulse#622): a send to an idle chat in another Claude Desktop profile reports `held` (the wake said `unsupported`, the send ended `held`), and the receipt names the release: open the chat in that profile, or `chat inbox --session <id> --ack`.
- `chat policy list|get|set` (bogusyogi/pulse#589) is already in this crate (`cli::policy`); no change.

## 0.2.4

- `test-overrides` also lets `RIGHTKIT_CODEX_BIN` name the Codex CLI, and adds `codex` on the search path to the candidates, for end-to-end journeys (bogusyogi/pulse#643). A release build reads neither.

## 0.2.3

- `test-overrides` feature: `RIGHTKIT_CHAT_SSH` names a program run instead of ssh, for end-to-end journeys (bogusyogi/pulse#643). Not compiled into a release build.

## 0.2.2

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.2.1

- Requires `rightkit-hooks` 0.3.0.
- Fix (`deliver_claude::defuse_tags`): a closing tag was looked for only in the next few characters, so a long body let a forged closing tag through; the look-ahead is now 4096 characters and compares only the closing tag's length (bogusyogi/pulse#278).
- `claude_chats`: `touches_account`, `AccountWatch` and `run_account_switch`, so a host follows a Claude account switch (moved from Pulse, bogusyogi/pulse#308).
- `chat`: the fixes Pulse made to its copy after the port, carried in: #461, #520, #582, #612, #615, #619, #621, #623, #627, #638, the chat trace (`trace`, `trace_view`, `chat.trace`), stale-recipient refusal, Linux headless hub, and the `harness-vectors` feature.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-app-settings` 0.3 -> 0.4, `rightkit-daemon` 0.5 -> 0.8, `rightkit-logs` 0.3 -> 0.4. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572). No source change in this crate since 0.1.1.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from Pulse (pulse-core chat/ and claude_chats.rs).
