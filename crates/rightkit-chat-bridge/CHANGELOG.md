# Changelog

## 0.2.11

- Fix: a Claude Code chat started as a background job (`kind: "bg"` in its session file) is listed and can be messaged; a spare job with no chat in it (`spare: true`) stays unlisted. Before, only `kind: "interactive"` terminal chats were listed, so such a chat could send and never receive (bogusyogi/rightkit#1975).
- The `chat.peers.sweep` log event also records `scanMs`, `peersMs` and `listingMs`, so a slow answer names its slow step (bogusyogi/pulse#769).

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
