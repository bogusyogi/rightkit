# Changelog

## 0.1.11
- `diagnosticSourceRevealable`: whether a report source offers its folder. Moved from an app; additive. Written, not compiled.

- `installWebviewLogging`: crash capture, a flush on `pagehide`, `webview_started` and `device_id_unavailable`, once per window. Moved from an app; additive. Written, not compiled.

## 0.1.10

- Security: `scrubWindowCrashText` now ends URLs as `scrubLogText` does, and both redact signature, token and credential query values on a path with no scheme and URLs with escaped slashes. Not compiled or run.
- Security: `scrubLogText` stopped redacting a URL at a comma, bracket or apostrophe inside its query, fragment or `user:password@` (and at the `]` of an IPv6 host), leaving the rest readable. Matches `rightkit-logs` 0.4.8. Not compiled or run.
- `diagnosticReportText`, `diagnosticSourceLevel` and the `DiagnosticReport` types: a host's crash and log report. Moved from an app; additive. Written, not compiled.
- `installRendererLogging`: logs `app_started` and `renderer_error` events with no message or stack. Additive.

## 0.1.9
Additive; existing exports unchanged.

- Added `createNamedLogs({ invoke, logs, maxBytes? })` with `list`, `reveal`, `tail` and `clear` over the host's named logs (`rightkit-tauri-shell` 0.8.16), the constants `RIGHTKIT_LOGS_TAIL_COMMAND`, `RIGHTKIT_LOGS_CLEAR_NAMED_COMMAND` and `RIGHTKIT_LOGS_REVEAL_COMMAND`, and the types `NamedLogFile`, `NamedLogsConfig` and `NamedLogs`. `list` and `reveal` fit the `logFiles` option of the `@rightkit/settings-ui` diagnostics section. Only log names cross to the host. A log that cannot be read is listed with `unavailableText` as its tail.

## 0.1.8
Correctness fixes (audit R2 W2-01, findings F02 and F03, bogusyogi/rightkit#2099). No export or option changes.

- F02: field sanitisation is bounded and cycle-safe. A value is dropped past 6 levels of nesting, after 512 values in one event, or when it refers back to an object that contains it; an object is read for at most 64 keys and a string is scrubbed from its first 4,096 characters. Non-finite numbers become `null`. A getter or proxy that throws no longer breaks the caller: the event is kept without its fields. Before this, a cyclic or very deep field overflowed the stack inside `log()`.
- F03: writes, `collectDiagnostics()` and `clear()` run one after another. `clear()` waits for a write already in flight, so cleared events cannot reappear, and `collectDiagnostics()` includes every event logged before it was called, even while a flush was running. A failed write is no longer silent: its events are counted and the next batch starts with a `logs_dropped` marker whose `dropped_count` includes them and whose `failed_write_count` names them.

## 0.1.7
Additive; existing exports unchanged.

- Added `reportRenderCrash({ logs, invoke, boundary, command? })`: builds the `onError(error, info)` handler for a render-crash boundary. It writes one content-free `render_crash` log line naming the boundary, flushes, and sends a scrubbed report (message at most 1000 characters, component stack at most 8000) through the app's crash command (default `RIGHTKIT_CRASH_WINDOW_ERROR_COMMAND`). It never throws. Types `RenderCrashReportConfig`, `RenderCrashInfo`. The host supplies its own boundary label.

## 0.1.6 — unpublished staging

- Add opt-in `createDiagnosticsRecorder`: 80-entry persistent renderer history with static event allowlists, content-free projection, bounded legacy migration, dedup, lifecycle flushes, privacy toggling, & explicit persistence results.
- Document composition with existing crash capture through one app privacy gate for recorder & native forwarding.
- Preserve structured crash codes & readable rejection reasons with bounded, cycle-safe private formatting, guarded property access, & intact-value scrubbing before truncation.
- Tests: `crates/rightkit-logs/tests/scrub-parity.v1.json` is the single shared JS/Rust vector file (37 entries, replacing the 7 pairs duplicated in each suite). `index.test.ts` runs it against `scrubLogText`, `crash.test.ts` runs the `windowCrash` subset against `scrubWindowCrashText`, and the Rust `scrub_parity` suite runs it against `scrub_text`. No runtime change; the file is not part of the npm package.
- Docs: the README entry table lists every export (recorder, crash capture, both scrubbers, the crash command constant and the exported types) and describes the parity vectors.

## 0.1.5 (2026-10-19)

- Repairs crash capture and log redaction handling.

## Unreleased

- Owner gap OG16-5, JavaScript side (additive, nothing installed by default). `installWindowCrashCapture({ invoke, ... })` captures `window` `error` and `unhandledrejection`, scrubs the text (known secrets via `redactValues`, bearer tokens, JWTs, emails, long hex, home paths, URL query and fragment), caps message and stack size, rate-limits (5 per minute, 25 per page by default) and sends one `{ report }` to the app-registered `rightkit_crash_window_error` command (`RIGHTKIT_CRASH_WINDOW_ERROR_COMMAND`). Send failures are swallowed. Rust half: `rightkit-crash` feature `window-errors`.
