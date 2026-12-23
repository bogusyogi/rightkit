# rightkit-sys

Safe functions over small platform calls: tagged heap accounting, process and thread calls, console and stop signals, Windows windows, events and tokens, and macOS notifications, polling and permissions.

- `heap`: `TaggedHeap` global allocator that counts live bytes and blocks per caller-chosen tag, plus the process heap totals.
- `process`, `thread`, `host`: exit hook, handle count, background thread priority, host name, effective user id, single-thread environment removal.
- `stop_signal` (Unix), `console`, `win`, `win_event`, `win_token` (`windows-api` feature), `darwin` (macOS).
