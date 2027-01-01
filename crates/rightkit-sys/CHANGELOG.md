# Changelog

## 0.1.3

- New, off by default (`system` feature): `system`, our own reading of processes, memory, CPU, host name, disks and network
  interfaces in place of `sysinfo`, compared with it on the same machine. See `SYSTEM-MIGRATION.md`. No crate uses it yet.
- Test: a `TaggedHeap` block stays counted under the tag that allocated it through `realloc` and `dealloc`.

## 0.1.2

- New `process::prefer_over_other_programs`: Windows' high priority class with power throttling off, for a program the person waits on.

## 0.1.1

- Additive, Windows and macOS not compiled: `heap::SwitchedHeap`, a `TaggedHeap` with a start-time environment opt-out, `heap::tagging`, and an off-by-default periodic reclaim (`heap::{reclaim, start_reclaim, reclaim_state}`).
- Fix: a `start_reclaim` whose thread cannot start no longer reports reclaim as on, and can be called again.

## 0.1.0 (unpublished)

- Additive, written, not compiled: `host::hostname` on Windows, `win::{find_program_window, find_hidden_program_window}`. Written, not compiled.
- New crate. `heap`: `TaggedHeap` global allocator that counts live bytes and blocks per caller-chosen tag, plus the process heap totals. `process`, `thread`, `host`: exit hook, handle count, background thread priority, host name, effective user id, single-thread environment removal. `stop_signal` (Unix), `console`, `win`, `win_event`, `win_token` (`windows-api` feature), `darwin` (macOS).
