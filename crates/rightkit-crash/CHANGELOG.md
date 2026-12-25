# Changelog

## 0.4.7
- Additive, moved from a host, not compiled: `diag_list::source_folder`.
- Additive, moved from a host, not compiled: `report_place`, the thread and location of a panic report.
- Additive, moved from a host, not compiled: `window_log_entry`, the event name and fields a host logs for a renderer report.
- Additive, moved from a host, not compiled: `log_line_config`, a crash configuration whose record is one scrubbed line handed to the host's log, with no report file or backtrace.
## Unreleased

- Additive, moved from a host, not compiled: `crash_dir_in`. (bogusyogi/coderight#567)
- Additive, written, not compiled: `diag_list::{pass, watch, SCAN_EVERY}`, the hourly OS crash report watch with its seen state.

## 0.4.6

- Additive, moved from a host, not compiled: `diag_list::{METHOD, params, DEFAULT_ROWS, MAX_ROWS, Row, rows, Source, sources}`, the reader side of the list.
- Additive, moved from a host, not compiled: `contain_panics`.
- Additive, moved from a host, not compiled: `panic_location`, `run_off_thread` and `dump_helper::run_if_requested`. (bogusyogi/prana#774)
- Additive, written, not compiled: `attach_report_sink` and `CrashConfig::with_attached_sink`, a report receiver attached after the hook is installed. Moved from a host.
- Additive, written, not compiled: `diag_list` (the new-OS-report pass and the merged diagnostics list). Moved from a host.
- Additive, moved from a host, not compiled: `WindowErrorReport::kind_name`. (bogusyogi/coderight#567)

## 0.4.5

- `panic_log_line` and `window_error_log_line`: content-free one-line summaries of a panic and a window error. Moved from HeardRight. (bogusyogi/heardright#349)

## 0.4.4

- Added: `os_reports`, the OS's own crash and resource reports about an app's processes, by name and time only: macOS DiagnosticReports (`.diag`, `.crash`, `.ips`; kind from the name or an old `.diag`'s `Event:` line) and Windows Error Reporting `AppCrash_`/`AppHang_` folders, for host-given process prefixes, newest first, with readable and unreadable folder counts. Moved from Pulse's `engine/src/diag_reports.rs` (bogusyogi/pulse#643).

## 0.4.3

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.4.2 (unpublished)

- Added bounded diagnostics ZIP export behind the existing support-bundle feature. The host supplies report metadata, filenames and limits. Native dumps require explicit opt-in.

## 0.4.1

- Changed: `admit_crash_artifacts` no longer fails the whole call when a `sample_*` file cannot be written into `staging`: the partial file is removed and the name is listed in `AdmittedCrashArtifacts::skipped`, as a `dump_*` file that cannot be copied already is (an app that skipped such a sample and carried on keeps that behaviour, and now also learns which file was left out). A report that cannot be written, or a `staging` that cannot be created, still fails the call. Kept on purpose: a partly copied `dump_*` is removed and listed, never left in the bundle (safer than leaving a truncated dump, and invisible to the user).

## 0.4.0

- New: `CrashConfig::abort_after_report(bool)` (default `false`): the panic hook calls `std::process::abort()` after recording (and after any chained hook), so an app no longer wraps the hook to get that.
- New: `CrashConfig::sample_secs(u8)` (default 1, unchanged; held to 1 to 3 because the capture is abandoned after 6 s): the macOS `sample` duration for the panic hook, the hang watchdog and `capture_native_for_pid`. Windows is unaffected. Checked, not run, for macOS.
- Changed: `admit_crash_artifacts` skips a `dump_*` file it cannot copy (partial copy removed) and names it in the new `AdmittedCrashArtifacts::skipped`, instead of failing the whole call; reports and samples that cannot be written still fail it.

- Breaking for dependents: dependency requirements `rightkit-logs` 0.3 -> 0.4. 0.3.8 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.4.0 instead of changing 0.3.8 in place (#1572). No source change in this crate since 0.3.8.

## 0.3.8 (unpublished)

- Support bundle redaction counts (#793): `BundleManifest::redactions` (`rightkit_logs::RedactionCounts`, per kind) is the merge of the diagnostics collection (settings and log events), `summary.json` and every app section, counted with `rightkit_logs::scrub_value_counted`; the same counts are written to `redactions.json` in the bundle root (counts only; the name is reserved against `ExtraFile`). Requires `rightkit-logs` 0.3.9.
- Removed the `rightkit-logs` `testing` dev-dependency and the `MockServer` upload test from `tests/crash_e2e.rs` (Adrian: no mocks, e2e against real endpoints only). No replacement upload e2e was written: no real crash endpoint is configured for this crate to test against.

- Added `admit_crash_artifacts(crash_dir, staging, include_native_dumps) -> AdmittedCrashArtifacts` (#1028): the support bundle's crash admission rules as a public function an app calls for its own archive. Scrubbed reports (`crash_*.json`, pending and `submitted/`), `dump_*` copies, `sample_*` re-scrubbed with the withheld marker on failure. Failure rule: an unreadable or non-report file is skipped; a file that cannot be written into staging fails the call naming it. `build_support_bundle` now uses it internally (same output). Added `build_support_bundle_with_extras(options, sections, &BundleExtras)` with `ExtraFile` (raw files copied into the bundle root, names validated, no collisions), `root_dir_name`, and switches to omit `diagnostics.json`, `summary.json` or the `crash/` folder; `BundleExtras::default()` is the existing layout. Additive; `SupportBundleOptions` is unchanged. Not compiled here.

- Added `CaughtPanicScope::enter()` (#794): an RAII guard. While it lives on a thread, the panic hook records no crash report and writes no notice for panics that thread catches (`catch_unwind`, or a blocking join's `JoinError`). Hold it only around the catch on that thread; it does not follow a task across `.await`.
- Added `build_support_bundle_with_sections(options, &[(name, Value)])` (#793). Each app section is scrubbed, written to `sections/<name>.json`, SHA-256 digested (via `rightkit-crypto`, new dependency) and listed in `sections/index.json` and `BundleManifest::sections` (`SectionDigest`). Names are validated and must be unique. `build_support_bundle` is unchanged (passes no sections). Not done: a per-kind redaction-count summary, because `rightkit-logs` `scrub_value` returns no counts; that needs `rightkit-logs` to expose counts first.

## 0.3.7 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.
- Added: feature `diagnostics` (off by default) with `init_diagnostics(DiagnosticsConfig) -> Diagnostics`, one call that wires a process's crash capture and logs so apps stop hand-wiring both. `DiagnosticsConfig::new(kind, app_name, app_version, data_root)` derives `<data_root>/crashes` for reports and `<data_root>/logs/<app slug>-<kind>.YYYY-MM-DD.jsonl` for rightkit-logs' daily-rolling `tracing` files (3 kept); both halves stay public fields to adjust. The panic hook is installed first, then the global subscriber; each recorded crash report is also written to the log as one `error` event (target `rightkit_crash`, fields `kind`, `process_kind`, `location`, `crash_message`, all already redacted), after any sink the app set. A log setup failure never fails startup: one stderr line, `Diagnostics::log_error`, crash capture unaffected. `Diagnostics` exposes `crash_config`, `crash_dir`, `log_dir` and `tracing` (the `TracingGuard` for `status` and `clear`). Adds `tracing` and enables `rightkit-logs/tracing` only with the feature. Tests: `diagnostics::tests` and `tests/diagnostics.rs` (a real panic lands in the report and the daily log). CI row added in `ci/gate.config.json`.

## 0.3.6 — 2026-10-21

- Hang watchdog review fixes: the native capture removes the configured `redact_values` from the macOS sample; recording consent, the stop flag and the loop's registration are re-checked right before each write step; a late check is detected by more than max(2 intervals, 1 interval + 250 ms) since the previous check (first check measured from start), independent of the threshold; a loop whose last `Heartbeat` dropped is skipped via an atomic flag (the drop never waits for a report and briefly takes the registry lock; a report already in progress may still complete); hangs no longer use the `CrashConfig` sink: new `HangOptions::on_hang(Fn(&HangEvent))` and `HangEvent` (loop name, stall duration, report path, recovered flag) are called synchronously on the watchdog thread for each hang and recovery, and callbacks must return promptly; `stop()`/drop set stop and wait for the watchdog thread, including any `on_hang` callback and native capture in progress, so once it returns no callback runs and nothing is written; report, sample, dump and hang-tail file names gain a process-wide sequence number (`next_file_seq`) so reports within one second never overwrite each other; the crate is declared `continuous = "held-resource"` with a resources table.
- A check that runs far later than scheduled (system sleep, suspended process) is skipped, so resuming from sleep is not reported as a hang. On Windows the all-threads minidump needs the `rightkit-dump-helper` binary next to the app (see `set_dump_helper`); without it the hang report is still written.
- Loop names have configured secrets removed before filtering; a hang skipped while recording was off is reported once it is back on.
- Added: hang watchdog (resolves #882), additive and non-breaking. `HangWatchdog::start(config, HangOptions)`, `HangWatchdog::heartbeat(name) -> Heartbeat` (`beat()` is one atomic store; dropping the last clone unregisters the loop), `HangWatchdog::pump_via(name, post)` for event loops the app cannot beat itself (Tauri: `run_on_main_thread`), `stop()`/drop joins promptly. A loop silent for the threshold (default 10 s, minimum 2 s) records one `hang` report per episode through `record_report`, takes the all-threads native capture (Windows minidump, macOS `sample`; on by default), writes the scrubbed tail of the configured log files to an owner-only `sample_hang_logs_*.txt`, and logs `hang` and `hang-recovered` lines on stderr. Respects `set_recording_enabled`. Adds a watcher thread (`rightkit-hang-watchdog`) and, for `pump_via`, a poster thread (`rightkit-hang-pump`) per call; neither runs unless the app starts the watchdog. Tests not run here.

## 0.3.5 — 2026-10-21

- Fixed: renderer report limits no longer truncate credentials before redaction. Oversized fields and query/fragment-bearing sources are omitted; intact accepted fields retain shared scrubbing. Field inspection stays bounded. Regression coverage includes generic and configured secrets crossing caps or source delimiters, plus UTF-8 boundaries (#841).

## 0.3.4 — 2026-10-20

- Changed: known-value redaction (`CrashConfig::redact_values`) now uses `rightkit_logs::KnownSecrets` instead of a private copy. A secret is also removed in its percent-encoded and JSON- or Debug-escaped forms, and overlapping secrets leave no fragment. Requires `rightkit-logs` 0.3.4 (the manifest floor; `KnownSecrets` is public from 0.3.4). Test: `report::tests::encoded_and_escaped_forms_of_a_known_secret_are_removed_from_a_report`.

## 0.3.3 (published)

- Serializes idempotent crash-report handoff.
- Changed: `chain_default_hook` now defaults to `false` in release builds, so a panic payload no longer reaches stderr unless the app opts in; builds with debug assertions still chain. `chain_default_hook(true)` restores the old release behaviour.


## 0.3.2 (2026-10-17)

- **Non-chaining panic hook (rightkit#513).** New `CrashConfig::chain_default_hook(bool)` (default `true`, nothing changes). With `false` the panic hook does not call the previous hook; it writes one fixed stderr line that names the app and says a crash report was recorded, so the panic payload is not printed. Additive: the struct keeps its private fields and `new`. Tests not run here.
- **Scrub-before-bundle (#227), already in place.** Support bundles scrub every `sample_*` text on its way in (`bundle.rs:119-123`, test `an_unscrubbed_sample_in_the_crash_folder_is_scrubbed_on_its_way_into_the_bundle`). No code change in this entry.

## 0.3.2

- Android native-crash and ANR records (Orthic-Labs/rightkit#156): `record_android_exits`, `AndroidExit`, `AndroidExitReason`, `reduce_trace`, `unseen_exits`. The Kotlin shell passes the entries of `getHistoricalProcessExitReasons` (crash 4, native crash 5, ANR 6) at launch; each unseen one becomes a redacted report through `record_report`, with a cursor file so it is recorded once. Tombstone traces keep the header and backtrace only (stack contents, memory, registers, memory map, open files and logs are dropped). The OS detects the ANR, so no thread of ours runs and no `unsafe` signal handler exists. No new dependency; the logic is host-tested on every OS, the Android shell side is not built or run. The Windows dump helper and the `support-bundle` and `window-errors` features are not needed on Android (use `--no-default-features`).

## 0.3.1

- Privacy fix (#227), macOS native sample: no unscrubbed byte is ever written to the crash folder, the folder a support bundle is built from. `sample` now writes to a private `0700` directory in the OS temp directory (refused if it would fall inside the crash folder) that is deleted on every path; the old hidden `.sample_raw_*.raw` file inside the crash folder is gone. When scrubbing fails (read error, scrubber panic, or a `redact_values` secret still present in the output) the sample is dropped and the `sample_*.txt` file holds only `sample withheld: scrub failed`, with `native_capture_note` set to `sample_scrub_failed` or `sample_read_failed`. If even that file cannot be written the capture returns `None` (`sample_publish_failed`). `prune` and the next capture also sweep stale raw directories from the temp directory and leftover `.sample_raw_*.raw` from 0.3.0 and earlier.
- Support bundle: `sample_*` text copied under `include_native_dumps` is scrubbed again on the way in (an older release may have left one unscrubbed), written straight from memory to staging, and replaced by the marker if that fails. Windows minidumps are unchanged.
- Tests (run on every host, not only macOS): fixture with home paths, an email, a token and a bearer credential is scrubbed before it reaches the crash folder; a scrubber panic, a leaky scrubber and an unreadable raw file each yield the marker and never raw text; no file under the crash folder or the temp base holds raw fixture data; raw directory is private, outside the crash folder and deleted; bundle re-scrub test reads the produced ZIP. Breaking: none.

## 0.3.0

- Requires `rightkit-logs` 0.3.0 (was 0.2.2), so a fresh resolution no longer reaches a release that names renamed-away crates.
- **Breaking (0.x minor):** `SupportBundleOptions::policy` is `rightkit_logs::CollectionPolicy` from rightkit-logs 0.3.
- `record_window_error` forces native capture off for the report it writes: a renderer (JS) error never triggers a native sample or minidump, whatever `CrashConfig::native_capture` says. Test: `window_error_never_captures_native`.

## 0.2.2

- Owner gap OG16-5, Rust side (additive, default off, no new dependency). Feature `window-errors`: `record_window_error(&CrashConfig, &WindowErrorGate, &WindowErrorReport)` records a renderer error forwarded by the webview as a `window_error` or `window_rejection` report with `process_kind = window`, through `record_report` (owner scrub, `redact_values`, retention, sink). The webview is an untrusted caller, so the message (1000 chars), stack (8 KiB) and source (query and fragment stripped) are bounded again, and `WindowErrorGate` allows at most 5 reports per minute and 25 per process by default. The app registers its own Tauri command that deserializes a `WindowErrorReport` and calls it; nothing is recorded until it does. The JavaScript half is `installWindowCrashCapture` in `@rightkit/logs`.

- Owner gaps OG16-7, OG16-9, OG16-2 (additive, no breaking change). `CrashConfig::redact_values(Vec<String>)`: app-supplied known secrets (API keys, database keys, tokens) are replaced with `[redacted]` in every report field, the final serialized value handed to the file and the sink, and the macOS native sample text, on top of the pattern scrub (empty strings ignored; `Debug` never prints them; same contract as `rightkit-http` `ClientConfig::redact_values`). Fallback crash directory: when `crash_dir` cannot be created or written, reports go to a private per-app folder in the OS temp directory (`fallback_crash_dir(app_name)`, `0700` on Unix, refused if it is a symlink or not the current user's), announced by one `rightkit-crash:` stderr line; if the fallback is also unusable the stderr line says no report file was written. Apps list it at next launch with `list_pending(&fallback_crash_dir(app))`. `capture_native_for_pid(&CrashConfig, kind, pid)`: native sample (macOS) or minidump (Windows) of a child process the parent names, through the same single-flight guard and, on macOS, the same scrub-before-publish path as the panic hook; the Windows dump stays unscrubbed and local. The helper must still be alive when called.
- Process-kind coverage. Additive: `ProcessKind` (`Window`, `Engine`, `Helper`), `CrashConfig::process_kind`, `install_process_hook` (one install path per process kind) and `record_helper_exit` (supervisor-side report for a helper that exits abnormally, with helper name, exit status and restart count). Reports carry an optional `process_kind` (omitted when unset; older reports still parse). Breaking: none.
- macOS native sample privacy fix. `sample` now writes to a hidden, owner-only raw file (`.sample_raw_*.raw`) that the support bundle, `prune` and `list_pending` do not match; only scrubbed bytes are published, atomically and owner-only, as `sample_*.txt`. Previously a failed read or write during scrubbing left the unscrubbed sample under a bundle-eligible name and still reported it as captured. Now any failure returns `None`, deletes the raw file, keeps nothing and is reported through the new additive `CrashReport::native_capture_note` field (omitted from JSON when empty; older reports still parse) and one `rightkit-crash:` stderr line. `prune` and the next macOS capture sweep raw files older than five minutes. Windows minidumps are unchanged (never scrubbed, bundled only on explicit opt-in); the README now says so. Breaking: none (new public field on `CrashReport`, which apps do not construct themselves).
- Panic hook fixes (consumer-reported). A sink whose thread cannot be spawned now runs inline instead of losing the record; the re-entrancy guard is per thread, so a panic on another thread during a slow sink is recorded (the sink thread holds its own guard, so a sink panic still cannot recurse); the file record is written before the sink runs, so under `panic = "abort"` it survives a panicking sink, and `with_sink` documents unwind-only containment; sink-only mode no longer creates `crash_dir`. Additive: `CrashConfig::capture_backtrace(bool)` (default `true`, unchanged behaviour) skips the unbounded backtrace capture in the panic hook. `rightkit-logs` requirement raised to `0.2.2`. Breaking: none.
- Panic capture hardening: the re-entrancy flag is cleared by a drop guard, so a failed record no longer disables later reports; reports are written owner-only (0600 on Unix, current-user-only DACL on Windows) through `rightkit-fs` atomic writes; `set_recording_enabled` / `recording_enabled` add a runtime off switch (default on). Additive: `CrashConfig::with_sink` hands each redacted report to a host callback (run on a bounded thread, so a sink panic is contained), and `CrashConfig::write_report_file(false)` turns off the `crash_dir` file. Breaking: none.

## 0.2.1

- **`support-bundle` feature (default on).** The `zip` dependency is now optional behind `support-bundle`, which gates `build_support_bundle`, `SupportBundleOptions`, `BundleManifest` and `create_zip` (about 200 lines). Panic capture, pending-report handoff, native capture and retention are unchanged without it. Default builds are unchanged.
