# Changelog

## 0.1.1

- Additive: `memory` module (`MemoryPressure`, `pressure()`, `is_memory_low()`) reading OS memory pressure via `GlobalMemoryStatusEx` on Windows and `kern.memorystatus_vm_pressure_level` on macOS.

## 0.1.0 (unpublished)

- Additive, written, not compiled: `host::hostname` on Windows, `win::{find_program_window, find_hidden_program_window}`. Written, not compiled.
- New crate. `heap`: `TaggedHeap` global allocator that counts live bytes and blocks per caller-chosen tag, plus the process heap totals. `process`, `thread`, `host`: exit hook, handle count, background thread priority, host name, effective user id, single-thread environment removal. `stop_signal` (Unix), `console`, `win`, `win_event`, `win_token` (`windows-api` feature), `darwin` (macOS).
