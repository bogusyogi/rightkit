# rightkit-chat-bridge

Chat between AI chats: envelopes, linked computers and the device link, native delivery into running Claude and Codex chats (hooks, desktop), receipts, the chat skill and hook installer. The host app supplies its brand and state folder.

Moved into RightKit from Pulse (pulse-core chat/ and claude_chats.rs) on 2026-11-01.

## Sender permission mode

A message pushed into a Claude chat states the sender's own permission mode, `bypass` or `prompting`. The sender's Claude hook (`chat claude-hook`) reports it; a report older than 10 minutes, or a sender that cannot be proven, is unknown. A message with an unknown mode is not written to the chat's socket: a busy chat gets it through its hook, otherwise it waits in the chat's chat inbox. A linked computer's mode is that computer's report, believed only from a verified sender.

## What the host app supplies

* `rightkit_app_host::install(...)` once at start: the state folder, the account home and the published settings (`hubLog` is read from them).
* `rightkit_chat_bridge::chat::brand::set_brand(Brand { ... })` once at start: the display name, the command agents run, install paths, wire identifiers and the text of the chat skill (`skill_markdown`; the bridge never ships a skill of its own). The default brand keeps the identifiers existing installs already use.
