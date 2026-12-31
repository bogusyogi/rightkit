# Changelog

## 0.1.3

- `LiveSession` gains `chat_warm`.

## 0.1.2

- `SessionReader` gains `list` and `storage`.

## 0.1.1

- Add `handoff`: restart recovery of an orphaned handoff, the saga callbacks and the quiescence signals (moved from `rightkit-agent-server-collaboration`).
- Add `session_end`: clean-up a crate registers to run when a session is deleted.

## 0.1.0

- Extracted from `rightkit-agent-server`. Live session ownership, run budgets and engine-side rewind commands.
- Own `session_reader::SessionReader`, the handle that folds a session, reads its fold archives and puts a side question to it.
