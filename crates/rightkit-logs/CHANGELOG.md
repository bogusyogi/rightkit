# Changelog

## 0.4.11

- Security: under a secret name, `secrets` leaves code readable where it used to mask it: a type after `name:` that code goes on after (`private_key: &PrivateKey)`), a member of `self` (`token: self.current_token,`), the name itself or an index. A call whose name is a long mix of letters and digits is masked again (`token=aB3dE5…(x)`). New: `is_code_expression`, `is_type_annotation`.

## 0.4.10

- The README no longer names a script that was removed with the Node release tool. The code is the same.

## 0.4.9
- **Not compiled:** a value under a name that ends in `sha256`, `sha1`, `sha512`, `digest` or `hash` is no longer taken for a secret only because the name also holds `auth`, `key` or the like: a record's own digests made the memory store refuse it.
- Security (not compiled): `secrets` also masks the password of `user:password@host:port` written with no scheme and of `curl -u`/`--user`, and no longer masks code under a secret name (a call, a type, `<string>`).
- Security (not compiled): `validate_endpoint` reads the URL with the `url` crate (new dependency) and refuses what it cannot read; cleartext needs a loopback host written literally.

- Not compiled: `secrets` no longer masks harmless coding text (type and schema words; digits under token, key and secret names; names ending in `tokens`, `_count`, `_limit`, `_expiry`, `_type`, `_id`; `secretary`, which is not the word `secret`). Named values keep their name for every caller, `whole` included. Added: URL passwords of any length, `Basic` under a quoted `Authorization`, `pin` as a name.
- Security, not compiled: new `secrets`, the one table of secret shapes for the workspace; every other scanner calls it. `scrub_text` and the functions over it now also redact what it finds (more shapes, `name=value` and quoted values under secret names, key blocks to their end).
- Security (not compiled): `http://localhost:80@evil.example` passed as loopback and logs went to evil.example in cleartext.

## 0.4.8
- Additive, moved from a host, not compiled: `activity::Moves::from_runs`.
- Security: signature, token and credential query values (`?X-Amz-Signature=`, `&sig=`) are now redacted on a path with no scheme, and URLs written with escaped slashes (`https:\/\/`) are redacted like other URLs. Not compiled or run.
- Security: URL redaction (`redact_url_text` and every text scrub) stopped at a comma, bracket or apostrophe inside a query, fragment or `user:password@`, or in the path before a query, leaving the rest readable. Such a URL now runs to whitespace, a double quote, a backtick or an angle bracket; closing punctuation at its end stays outside. Not compiled or run.
- Additive, written, not compiled: `activity::{assemble, Source, Moves}`, reading a history's sources into one timeline.
- Fixed (Windows): crash and diagnostic reports named Windows 11 as "Windows 10". A build from 22000 is now named Windows 11. Not compiled.
- Additive, moved from a host: `EventFile`, a capped JSONL event file written off the calling thread, and `stderr_sink`, a child's standard error into a rotating file. Not compiled or run.

- Additive, from a host: `activity`, `line_log`, `switch_log`. Written, not compiled.
- Additive, moved from a host: `kv`, `key=value` event lines and a note when a log rotation fails. Not compiled or run.
- Additive, moved from a host: `ChangedLines`, which writes a line only when it differs from the last one under its key. Not compiled or run.
- Additive, moved from an app, written, not compiled: `webview_batch` and `WebviewEvent`, log events from a web page. Written, not compiled.
- Security: `redact_json_pairs` and `redact_json_pairs_with_marker` missed a secret when an earlier quote in the text opened nothing (`the 5" disk: {"access_token": ...`), and `redact_json_pairs` left a value that was cut off before its closing quote readable. Both now share one scan. Not compiled or run.
- Additive, moved from a host: `read_last_lines`, the last lines of a log, each cut to a length, and `read_capped_text`, a size-limited read of a file or of its end. Not compiled or run.

- Acceptance tests for per-class retention with the privacy scan (#1278) and for child-process snapshots and pid reuse (#1279). Fixed: on macOS `handle_count` reported the size of the descriptor table, not the open descriptors.

## 0.4.7

- `source_guard`: a build-time check that log calls carry no private text. Moved from HeardRight. (bogusyogi/heardright#349)

## 0.4.6

- Added `KeyTokenRule` and `redact_key_tokens_with(text, rules, salt)` (feature `token-hash`): per-key rules with values that stay readable (`keep`), ASCII case-insensitive matching of keys and kept values (`ignore_case`), separate ASCII case folding of the hashed value (`fold_value`), values that run to the next whitespace so a comma, semicolon or ampersand never leaves a readable tail (`until_space`), and one token space for the aliases of a rule. `redact_key_tokens` is unchanged.

## 0.4.5

- Added the optional `timeline` feature (`timeline::*`): bounded, snapshot-based timeline paging that retains duplicate legacy occurrences through log rotation. The first read freezes up to 3,500 projected rows; later pages keep the same occurrence identities even if the source rotates. Each cursor binds a canonical ordinal to 128 random bits and expires on restart, capacity eviction or two idle minutes; a fresh snapshot gives identical legacy copies fresh ids. Hosts supply their source projections and limits.

## 0.4.4

- Added `RecentJsonl::new(records, max_bytes)` with `read(path)` and `append(path, &Value)`: a count-bounded private JSONL history that keeps raw lines (malformed JSON counts toward retention, invalid UTF-8 is read lossily), reads only the tail of a legacy file over its byte limit, appends under the per-log sidecar lock and replaces a full or oversized log atomically, keeping the newest consecutive lines within both limits. Reading never rewrites the file or creates the lock. The rotation lock helper is shared with `JsonlStore`.
- Added `read_line_tail`, `LineTail` and `LineCutoff`: bounded line-tail reads from an open file with an explicit byte-cutoff policy (a snapshot length keeps a concurrent append out of the read); `tail_bytes` is unchanged.

## 0.4.3

- Added `rotated_generation_path(path, n)` for `app.log.N` paths with original filename encoding & `PlatformIdentity::diagnostics_json()` for captured platform metadata. Existing collection, redaction & snapshot behavior stays unchanged.

- Added opt-in exact-key JSON value and quote-aware text redaction with caller-provided markers.

- Added an opt-in required cross-process lock for JSONL size checks, rotation, and appends.

## 0.4.2

- `ScrubOptions::key_value_min_len` now also ends a token at `;` and accepts any key (everything before the first `=`), so a cookie list (`a=…; b=…`) and keys with other characters are redacted too. ScrapeRight's shipped subprocess-detail rule; it redacts strictly more than 0.4.1 did. Output is unchanged while the option is `None` (the default).

## 0.4.1

- Fixed: `ValueWriter::snapshot` also copies each store's rotated generations (`name.1` newest) beside the current file, so a diagnostics bundle no longer loses the rotated predecessor. New `JsonlStore::generation_paths()`. Additive.
- New: `LogHost`, `LogService`, `DiagnosticHost`, `DiagnosticService`, `HostOperation`, `HostOperationError` (moved from `rightkit-device`, which re-exports them for one release). No new dependency.

## 0.4.0 (unpublished)

- **Breaking:** removed the `agent_telemetry` feature and the `agent_telemetry` module. The agent runtime telemetry is now its own crate, `rightkit-agent-telemetry` 0.1.0: `rightkit_logs::agent_telemetry::X` becomes `rightkit_agent_telemetry::X`. It is CodeRight agent product code, not logging (2026-11-11 shape review, docs/audits/2026-11-11-shape-matrix/reports/family-foundation-runtime.md). The optional `thiserror` dependency is gone with it (it was unused); `rightkit-crypto` and `tracing` stay optional for `token-hash` and `tracing`. The logging API is unchanged.

## 0.3.10

- Publishes the source changes made since 0.3.9 was published under the same version number (src/agent_telemetry/layer.rs, src/agent_telemetry/resource_report.rs).

## 0.3.9 (unpublished)

Issues #1094, #1086. Source only: not compiled or run here; the root integration owns the check batch.

- `ScrubOptions::key_value_min_len: Option<usize>` (#1094, default `None`, output unchanged): a `key=value` token whose value is at least that long and made of ASCII letters, digits, `%`, `_`, `-` is written `key=<redacted>`. The new field is a public struct field: a caller that builds `ScrubOptions` with a struct literal (rather than `..Default::default()`) must add it. No caller in this workspace does. The shared parity vector (`tests/scrub-parity.v1.json`) gets no case in this change.
- `redact_json_pairs(text, keys)` (#1086): redacts the string value of each quoted JSON pair whose key is listed (escape-aware); numbers, booleans and other keys are kept. Exported with `scrub_text_with` and `ScrubOptions`.
- Feature `token-hash` and `scrub::redact_key_tokens(text, keys, salt)` (#520): replaces the value of each listed `key=value` pair in a text line (`account=`, `label=`) with a stable salted token `tok_<24 hex>` (HMAC-SHA256 over key, NUL and value). The salt is the caller's, kept in the OS credential store (`rightkit-credentials` `Store::get_or_create_key`); a salt under 16 bytes redacts instead of hashing. Additive.

Issues #750, #793, #1026, #1027, #1277, #1278, #1279 (wave 3, batch w3-04). Source only: not compiled or run here; the root integration owns the check batch.

- Removed: the `testing` feature and `testing::MockServer` (Adrian: no test-mode code in shipped crates; end-to-end only). Outside enabler to remove: `crates/rightkit-crash/Cargo.toml` dev-dependency feature `testing` and `crates/rightkit-crash/tests/crash_e2e.rs` (uses `MockServer`).
- Redaction counts (#793, for `rightkit-crash` support bundles): `RedactionCounts` (home_dir, url, secret_param, bearer, credential, telegram_token, email, ip, path, user_segment, quoted, key_value, sensitive_key; counts only), `scrub_text_report`, `scrub_value_counted` and `RedactionPolicy::redact_value_counted`. `scrub_value` and `scrub_text_counted` behave and count as before. `CollectionStats::redactions`, `DiagnosticsBundle::redactions` (settings) and `DiagnosticsBundle::redaction_summary()` carry them; both fields are omitted from JSON when empty and default on read. `DiagnosticsBundle` and `CollectionStats` gained a public field: build them with `..Default::default()` or `collect_diagnostics`.
- `ValueWriter` and `LogSink` (#1026, #1027): one bounded queue and worker over several `JsonlStore` files for arbitrary `serde_json::Value` events. Oversized events (default 64 KiB) become a drop record; events a full queue refused are written as one overflow record before the next append; `flush(timeout)`, queue-ordered `snapshot(paths, dest, timeout)` and `clear_paths(paths, timeout)` barriers with deadlines. Decision: failed writes report once per run through `StderrReporter` (or are counted in each store's status); a per-failure stderr line is not offered, because a failing disk would flood stderr from a hot thread. `LogSink` (append, append_sync, flush, clear) is what `rightkit-tauri-shell` `LogsConfig::sink` takes; `ValueWriter` implements it and its `clear` removes every registered file in queue order, which is what leaves no `engine.jsonl` behind. `JsonlStore::append_value_best_effort` added. (needs: rightkit-tauri-shell `LogsConfig::{sink, settings, record_filter, primary_source_name}`.)
- `MetricsStore` (#1277): counters, gauges and fixed-bucket latency histograms (`LATENCY_BUCKETS_MS`), per-window rollup into tiers (default 10 s, 1 min, 15 min, 1 h), time-based retention per tier, a total-size bound that drops the oldest finest-tier records first, and `range(series, from, to, step)`. Series names are `[a-z0-9._-]{1,64}`; samples are numbers, so there is no free text.
- `ClassedLog`, `ClassRule`, `ClassRetention`, `JsonlStore::retain` (#1278): per-event-class per-minute allowance with a count line for the rest (`ClassRule::counts_only` rolls a class into per-minute counts), and per-class maximum age pruning over the current file and rotated predecessors. `scan_privacy` / `scan_store_privacy` flag absolute paths, user names, IPv4 addresses and e-mail addresses by file, line, key path and kind, never the matched text.
- `system::process` (#1279): `process_snapshot(pid)` and `process_snapshot_identity(&ProcessIdentity)` give footprint, resident bytes, CPU seconds, disk bytes and operations, wakeups (macOS), threads and open handles/descriptors of any same-user pid, with its start-time identity; a reused pid returns `None`. GPU time of a foreign process is not exposed by any OS API used here and stays `None`.
- `install_tracing_or_noop` and `install_stderr_tracing_or_noop` (#750): warn-and-continue init. A failed install prints one stderr line and returns a no-op guard (or `false`) instead of an `Err` the caller would ignore. The family-wide daily clear was already `TracingGuard::clear`. Decision for the plan M15 "donor contract": the existing `install_*` stay as the strict contract; the `_or_noop` forms are the donor wrappers.

## 0.3.8 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.3.7 (unreleased)

- Feature `agent_telemetry`: agent runtime telemetry (resource metrics, turn latency, SQLite op latency, wakeups) moved from CodeRight `coderight-telemetry`.

## 0.3.6 (unpublished)

- Dependency: `ureq` 3.4 -> 3.5 (minimum version); no source change. (rightkit#1284)

## 0.3.5 — 2026-10-21

- Corrected package metadata and retained 0.3.4 qualification evidence. Production behavior is unchanged; fresh qualification is required for 0.3.5. The 0.3.4 Windows tracing wake-up overage remains unexplained, and no runtime fix is claimed.

## 0.3.4 — 2026-10-20 (unpublished candidate)

- Added: `JsonlStoreConfig::{new,from_stem,collect}` & `JsonlStore::from_config` compose existing JSONL rotation, count retention & explicit bundle sources. `ConsentStore::with_cache` reuses parsed consent only after freshly read bytes match; reads, cross-process revocation & fail-closed errors remain unchanged. `invalidate_cache` clears shared parsed state. Regression sources: `tests/logging_config.rs` (consumer config, isolated clear, invalid stems, replacement/deletion/corruption & cross-process revoke through Outbox).

- Tests: `tests/scrub-parity.v1.json` is the shared JS/Rust scrub vector file (37 entries, PK11-3); `tests/scrub_parity.rs::shared_vector_file_matches_scrub_text` runs every entry against `scrub_text`, and `@rightkit/logs` runs the same file.
- Added: **public known-value scrub (PostRight M15).** `KnownSecrets` (with `KNOWN_SECRET_MARKER`, `[redacted]`) removes the exact secret strings an app holds from text and JSON: `redact`, `redact_counted`, `is_exposed`, `scrub_text` (known values first, then the pattern scrub), `redact_value` and `scrub_value` (every string and object key). It also removes percent-encoded (upper and lower hex, and the `encodeURIComponent` alphabet) and JSON- or Debug-escaped forms of each secret. Matches are found for every secret at every offset, then overlapping or adjacent spans are merged and replaced once, so a secret inside or overlapping another leaves no fragment and the marker is never rescanned. Empty values are ignored; `Debug` prints only a count. This is the same matching `rightkit-crash` used privately; `rightkit-crash` now calls it. Additive. Tests: `known::tests`, `tests/known_secrets.rs`. Not compiled or run.
- Added: **durable detached capture (GenRight #10).** `DetachedLog`, `DrainReport`, `Drainer`. `DetachedLog::stderr_file()` returns an owner-only append handle on a raw file (`<sink path>.raw`) for `Command::stderr(Stdio::from(..))`, so a detached child needs no draining parent and no pipe. `drain()` moves complete lines into a `RotatingTextWriter` sink with a prefix, optional `KnownSecrets`, and the pattern scrub (the end-of-input credential rule applies to unterminated lines). A saved read position (`<raw>.pos`) lets a restarted process continue; `finish()` drains the rest, including an unfinished last line, and removes the raw file. A fully drained raw file of at least `with_compact_at` bytes (default 4 MiB) is emptied. Drains serialise in-process and across processes (`<raw>.lock`); a write failure keeps the position before the failed line. `spawn_drainer(interval)` drains on a thread until `Drainer::stop`. The raw file holds unscrubbed text until drained: keep it out of any collected directory. Additive. Tests: `tests/detached_capture.rs`. Not compiled or run.
- Fixed: **a detached line longer than 64 KiB is omitted whole, and a multiline known secret is removed fragment by fragment.** `DetachedLog::drain` used to split an over-long line into 64 KiB pieces and scrub each alone, so a known secret or a long credential (`sk-...`) that spanned a cut was written as unmatched fragments. Now, at the first byte past 64 KiB of one line with no newline, with or without known secrets, one `[redacted: long line omitted]` line (with the prefix) is written, no earlier part of the line is written, and the rest of the line is read and discarded in 64 KiB pieces up to its newline (constant memory). The state is saved in the read-position file as `<offset> omit`, so the marker is written once across drains, restarts and compaction; `finish` turns an unterminated over-long line into the marker alone, or writes nothing more if the marker is already out. A line of exactly 64 KiB or less is unchanged (it is no longer split at 64 KiB when its newline is the next byte). `DetachedLog::with_known_secrets` now also removes every non-empty fragment of a secret between CR and LF characters, with its encoded forms, wherever it appears in a line, so `TOP\- Fixed: an empty value no longer takes the next line's `NAME=value` as its secret.\nnBOTTOM` is not written intact; the encoded forms of the whole value are removed as before. Compaction no longer has a durable-state hole: the saved position (`0 guard`, or `0 omit` inside an omitted line) is replaced by atomic rename before the raw file is truncated, so a crash before or after the truncation, or a file that regrows past the old position, cannot make later bytes look like a line start. Bytes a child appends between the length check and the truncation are still dropped, and the first line read from an emptied file (or from a file shorter than the saved position) is replaced by one `[redacted: line after raw-file compaction omitted]` line, so the tail of a dropped line is never written; one line per compaction is the cost. A new child attached to an emptied file keeps the guard. Crate-private `KnownSecrets::for_lines`. Tests: `detached::tests` (crash before and after the truncation, append during compaction, regrowth past the old position, stale positions, cursor text) and `tests/detached_capture.rs` (the old `sk-` prefix test is replaced by a realistic long token spanning the cut with no suffix byte written; known secrets at the cut; the 64 KiB boundary; byte-exact short lines; omission across drain, restart and finish; multiline secrets across drain, restart and finish) and `known::tests::for_lines_*`. Not compiled or run.

## 0.3.3 (published)

- Keeps log files private, scrubs sensitive data, clears through a durable barrier, and persists the outbox.
- Fixed: a writer-owned clear (`TracingGuard::clear`) no longer truncates through an ordinary pathname open. It reopens the active daily file with `rightkit_fs::open_private_append` (a symlink or non-regular file is refused) and truncates that regular-file handle; on Windows it also opens the file with `FILE_FLAG_OPEN_REPARSE_POINT`, rejects any reparse point, and requires the same file identity as the private handle. A link replaced at the active path now fails the clear and its target keeps its bytes. Tests: `tests/tracing_clear_links.rs`. Not compiled or run.
- Fixed: an `Outbox` mutation (`enqueue`, `enqueue_deduped`, `acknowledge`, `record_failure`, `retire_dedupe`) now aborts with the error when the ledger reload under the cross-process lock fails, instead of persisting the cached ledger over events and dedupe receipts another process accepted. `status()` reports the failed reload until a reload succeeds. Test: `tests/outbox_stale_reload.rs`. Not compiled or run.

## 0.3.2 (2026-10-17)

- **URL and OAuth secret text redaction (rightkit#371).** New `redact_url_text(&str) -> String` (re-exported from the crate root): each `scheme://` URL keeps scheme, host and path, loses userinfo and fragment, and a query becomes `?[redacted]`; `name=value` pairs whose name is a known secret parameter (`access_token`, `refresh_token`, `id_token`, `client_secret`, `code`, `state`, `token`, `key`, `password`, and similar) keep the name and the value becomes `[redacted]`. Other text is unchanged. Additive; `RedactionPolicy` and `scrub_text` are unchanged. Tests in `scrub::url_text_tests`. Not compiled or run.

- **Rotate before overflow and a stderr tracing initializer (rightkit#453, for HeardRight).** Additive; defaults unchanged. `JsonlStore::with_rotate_before_overflow(true)` rotates when the current file plus the incoming line would exceed `max_file_bytes`, so the file never grows past the limit, except that a single line longer than the limit is written alone. `JsonlStore::append_bounded(&Value)` does this for one call whatever the setting. With feature `tracing`, `install_stderr_tracing(default_filter)` installs a global subscriber that writes to stderr only, ignores stderr write errors, and filters by `RUST_LOG` (when valid), else `default_filter`, else `info`; it fails only when a global subscriber is already installed. The crate version is not bumped here. Tests: `tests/rotate_before_overflow.rs`, `stderr_tracing::tests`, `tests/stderr_install.rs`. Not compiled or run.

- **`AsyncWriter::flush` is bounded by its timeout (rightkit#511).** The flush marker is queued without blocking, and the whole call waits no longer than `timeout`. Before, a full queue blocked the caller in `send` whatever the timeout. A full queue is retried until the deadline, then `flush` returns `false`. A flush marker never counts as a dropped record.
- **Stderr failure report (rightkit#511).** New `StderrReporter` (`report_once`) and `AsyncWriter::spawn_with_reporter(store, capacity, reporter)`. The first failed append of a run prints `[prefix] append to <path> failed (<error>)` on stderr. Later failures stay silent, including after a success. `failure_status()` stays zeroed in this mode.
- **Recording gate and batch cap (rightkit#390, Rust part).** `AsyncWriter::set_recording(bool)` and `recording()`: while recording is off, `append` queues nothing, returns `false`, and does not count a drop (on by default). New `cap_batch(events, max)` with `DEFAULT_BATCH_CAP` (500) and `LOGS_DROPPED_EVENT`: it keeps the newest records, drops the oldest, and puts one `logs_dropped` warning first, with a `dropped` count. The result never holds more than `max` records. The Tauri commands and the `@rightkit/logs` JavaScript remain outside this crate.
- **Cross-process rotation lock (rightkit#411).** `JsonlStore::with_cross_process_lock()`: a rotation takes an exclusive `<file>.lock` (`std` advisory file lock), re-reads the size under it, and is skipped after 500 ms if another process holds the lock. Appends take no lock. This does not exclude a `rightkit-fs` `FileLock` on the same log, which uses a different primitive and file.
- **Counted scrub with truncation awareness (rightkit#411).** New `scrub_text_counted(&str) -> (String, usize)`. The text matches `scrub_text`, except that a credential prefix which ends the input (`sk-`, `ghp_`, `AKIA`, ...) is redacted at any length, because the input may be a cut piece of a longer key. The count covers home directories, `Bearer` tokens, redacted words and masked user segments. `scrub_text` is unchanged.
- **Tail reader (rightkit#502).** `tail_bytes(path, max_bytes)` and `JsonlStore::tail_bytes(max_bytes)` return the last bytes of a file without reading the rest. A missing file reads as empty. The first byte may fall inside a line.
- **Owner-only log files (rightkit#527).** `JsonlStore::with_owner_only(true)` creates the file owner-only (`0600`, or an owner-only DACL on Windows) through `rightkit_fs::open_private_append`. A symlink or non-regular file at the path is an error. Default off.
- **Raw stderr lines (rightkit#505).** `StderrLine::write(prefix, line)` writes one unscrubbed line in one write, never panics, and ignores a closed stderr. `StderrLine::write_mirrored(&RotatingTextWriter, prefix, line)` also appends the line to a rotating file.
- **Composable stderr layer (rightkit#546, feature `tracing`).** `stderr_layer::<S>(default_filter)` returns a formatted stderr layer with an env filter (`RUST_LOG`, then `default_filter`, then `info`). It installs no global subscriber. The metadata-only OTLP layer (feature `otel`) is not in this change: it needs OpenTelemetry crates that `Cargo.toml` does not declare.
- Already present, no change: Android log directory and logcat mirror (rightkit#204, `android::android_logs_dir`, `android::LogcatLayer`) and rotate-on-open with `stem.N.ext` names (rightkit#239, `RotatingTextWriter::with_rotate_on_open`, `rotate_now`, `RotatedNaming`), both in 0.3.2 below.

## 0.3.2

- **Rotate on open and `stem.N.ext` names for `RotatingTextWriter` (rightkit#239, for Ember).** Additive; defaults unchanged. `with_rotate_on_open(true)` rolls a non-empty current file into generation 1 once, before the first write, so each launch starts a fresh file and a crashed run's log survives as its own file; with `with_generations(2)` three opens leave `x.log`, `x.1.log`, `x.2.log` and a fourth drops the oldest. `rotate_now()` does the same on demand (and counts as the open-time rotation). `with_naming(RotatedNaming::StemNumbered)` names rotated files `app.1.log` (`app.1` with no extension); the default `RotatedNaming::Suffix` keeps `app.log.1`. A failed rotation is returned from `rotate_now`, counted in `status().failed_rotations`, and the write still appends. New exported enum `RotatedNaming`. Tests in `textlog::tests` (naming, retention count and ordering across opens, empty file, `rotate_now`, unusable directory). Not compiled or run; verification is the CI run. `JsonlStore` is unchanged.
- **Android log directory and logcat mirror (rightkit#204).** New `rightkit_logs::android`: `android_logs_dir(files_dir)` returns `<files_dir>/logs` from the injected app files directory (no `HOME`/`XDG`/environment lookup, no filesystem access; `None` for an empty path), matching `rightkit_android::AppPaths::logs_dir`; pass the result as `TracingFileConfig::dir`. Also `LogcatPriority` (maps to `ANDROID_LOG_*` 2 to 6) and `logcat_tag` (23-character cut, `RightKit` default). With the `tracing` feature: `LogcatLayer::new(tag, sink)`, a `tracing_subscriber` layer that mirrors each event, passed through `scrub_text`, to a `LogcatSink`, and `priority_for_level` (TRACE verbose, then DEBUG, INFO, WARN, ERROR).
- Design: no second liblog binding. `rightkit-android` already owns `__android_log_write` and the debug-only switch (`rightkit_android::logcat::write`); an Android app builds the sink as a closure over it, so logcat stays off unless `RightKit.init(debugLogging = true)`. This crate gained no dependency and no `cfg(target_os = "android")` code.
- Tests: `android::tests` and `android::layer::tests` (path injection, priority and level mapping, tag cut, sink receives tag and priority). Not compiled or run; not built for an Android target.

## 0.3.1

- **Android compile pass (rightkit#152).** No source path selects a macOS-only or Linux-only API for `target_os = "android"`: the macOS (`libc` `sysctl`, mach) and Windows (`windows-sys`) code is gated by `target_os` and Android takes the portable fallback in `system/identity.rs` and `system/metrics.rs`; there is no syslog, `os_log`, xattr, keychain or `getpwuid` use. Log directories are always passed in by the caller (the crate has no path discovery), so an Android app passes `Context.getFilesDir()`-based paths. `ureq` is built with `rustls` and no platform verifier, so uploads use the bundled web PKI roots and need no JNI.
- Added: on Android `platform_identity().memory_total_mb` is now read from `/proc/meminfo` (`MemTotal`) instead of 0; other fields stay `"unknown"` there. New private `parse_meminfo_total_mb`, tested on the host (`system::identity::tests`). Linux and other unix targets keep 0.
- Not done, by design: a logcat sink (needs `liblog`; it belongs to the `rightkit-android` bridge, rightkit#149). `system_load_1m` still reads `/proc/loadavg`, which Android may refuse an app; a refusal reads as an absent value. Not built or run for an Android target.


## 0.3.0

- Republished on the renamed dependencies: `rightkit-child-process` (was `rightkit-process`). The 0.2.2 on crates.io was packaged before the renames and still named the old crates.
- **Breaking (0.x minor):** the `process` field of the outbox and file-writer usage records is now `rightkit_child_process::ProcessUsage`.
## 0.2.2

- Added: opt-in full-path redaction. New `scrub::ScrubOptions { redact_paths: bool }` (default `false`) and `scrub::scrub_text_with(&str, &ScrubOptions)`; with `redact_paths` every absolute path token (`/…`, `~/…`, `C:\…`, `\\server\…`) becomes `[path]`, matching the CodeRight support bundle. URLs and ratios such as `1/2` are kept. `scrub_text` is unchanged and keeps the shape-preserving default. Tests: `tests/scrub_parity.rs`. Not compiled or run locally; verification is the CI run.

- Added: `scrub_text` now covers the free-text patterns the CodeRight support bundle redacts and the owner scrubber lacked (owner gap M15 O5). New: `Bearer <token>` drops the token after a whole-word `Bearer` marker (the marker stays; a marker with no token after it is kept); Telegram bot tokens (`<6+ digits>:<20+ alphanumeric, _ or ->`) and `csk-` keys are redacted as `[redacted:credential]`; `or-` keys are redacted when 20+ characters and containing a digit. Additive; signatures are unchanged. Deliberate differences from CodeRight: `scrub_text` masks only the user segment of home directories and keeps other absolute paths' shape (see `tests/scrub_parity.rs`), and short `sk-`/`csk-` words under 12 characters are kept. Tests: `tests/scrub_parity.rs` (one positive and one no-false-positive case per pattern). Not compiled or run locally; verification is the CI run.
- Fix: `identity::install_id` no longer replaces the install id because its file could not be read. Only an absent file (`NotFound`), or a file that was read and holds no valid id (including bytes that are not UTF-8), creates a new id. Any other read error (a permission error, a Windows sharing violation while another process replaces the file, an I/O error) is returned as `Err` and nothing is written. The signature is unchanged (`io::Result<String>`). Before, any read error generated a new id and overwrote the file, silently changing the install's identity.
- Fix: a consent file that cannot be read is no longer indistinguishable from "the user never chose". `ConsentStore::status` still returns `Consent::Unset` (so nothing uploads), but the reason is now kept: new `ConsentStore::last_read_error() -> Option<String>` returns the message of the latest `status` call that failed for a reason other than the file being absent (an unreadable file, or content that is not valid consent state), shared between clones and cleared by the next good read. New `ConsentStore::try_status() -> io::Result<Consent>` returns `Ok(Unset)` for an absent file, the read error for an unreadable one, and `InvalidData` for corrupt content. Additive; nothing retried or slept.
- Tests: `identity::tests` and `consent::tests` (a directory at the path stands in for a read error that is not `NotFound`). Not compiled or run locally; verification is the CI run.
- Added multi-generation rotation (owner gap O2): `JsonlStore::with_generations(n)` keeps `.1` (newest) through `.N` (oldest) predecessors; `0` behaves as `1`. The default is 1, so `JsonlStore::new` rotates exactly as before. `clear` removes every configured generation. Diagnostics collection still reads only `.1`.
- Added a plain-text rotating writer (O3): `RotatingTextWriter::new(path, max_file_bytes).with_generations(n)`, `write_line`, `status() -> StoreStatus`, `path()`. It shares the rotation code, hard cap (twice the rotation size after a failed rotation) and failure counting with `JsonlStore`.
- Added child-process stderr capture (O1): `capture_stderr(reader, Arc<RotatingTextWriter>, prefix) -> io::Result<StderrCapture>` copies a stream (for example `ChildStderr`) on a background thread, one record per line as `prefix` + `scrub_text(line)`, into the rotating writer. `StderrCapture::join()` returns the line count. Lines over 64 KiB are split; non-UTF-8 bytes are replaced; write failures are counted by the writer and never stop the capture.
- Added the opt-in `log-bridge` feature (O6; implies `tracing`, adds `tracing-log`): `init_log_bridge() -> io::Result<()>` installs `tracing_log::LogTracer` so `log::` records reach the tracing subscriber. Default features are unchanged.
- Tests: `textlog::tests` and `tests/rotation_generations.rs`. Not compiled or run locally; verification is the CI run.

- `JsonlStore`: `append_best_effort` no longer prints to stderr; failures are counted and the last message kept in `JsonlStore::status()` (`StoreStatus`). A failed rotation now still appends the event to the current file up to a hard cap of twice the rotation size (then appends are refused and counted), and the rotation failure is counted too. Function signatures are unchanged. Additive: `AsyncWriter::spawn_reporting` with `FailureReporting::Once` reports the first failure of a run once, counts the suppressed rest, and reports the recovery once (`AsyncWriter::failure_status`); `spawn` keeps the default per-failure behaviour.
- Added the optional `tracing` feature (off by default; the default build is unchanged). It adds
  daily-rolling JSONL file logs: `install_tracing` (global subscriber), `tracing_layer` (for apps
  that compose their own subscriber), `TracingFileConfig` and `TracingGuard`.
- Files are `<file_prefix>.YYYY-MM-DD.jsonl` by UTC day. Opening a day's file prunes to the newest
  `max_files` (default 3, today's included), oldest first, touching only names of that exact form.
- Writes go through a bounded, non-blocking worker. A full queue drops and counts the line; dropping
  the guard flushes every accepted line and joins the worker.
- Diagnostics: `tracing_log_sources` and `collect_tracing_diagnostics` collect the same daily files
  through the existing bounded, redacted collection policy.
- Dependencies: `tracing` and `tracing-subscriber` are optional and pulled only by the `tracing`
  feature. The worker and rolling writer are in-crate; `tracing-appender` is not used.
- `TracingFileConfig::queue_lines` (default 128_000, the `tracing-appender` buffered-lines limit; `0` behaves as `1`). The queue was a fixed 8192 lines before this release, so bursts that dropped lines at 8192 now fit. Breaking for struct literals without `..`; use `TracingFileConfig::new` or `..TracingFileConfig::new(dir, prefix)`.
- `tracing_layer_checked::<S>(config) -> io::Result<(layer, TracingGuard)>`: the fallible form of `tracing_layer`. It returns an error for an invalid prefix or filter, an unusable directory or file open, or a worker that cannot start. `install_tracing` already returned `io::Result` on the same failures; `tracing_layer` is unchanged and never fails.
- `TracingGuard::dropped_events()` is documented in the README as the running count of lines dropped because the queue was full.
- Guard shutdown is bounded (ledger #83). Dropping `TracingGuard` queues a stop request with an acknowledgement, retrying for `TracingFileConfig::shutdown_send_timeout` (default 100 ms) on a full queue, then waits `shutdown_wait` (default 1 s) for the writer to flush and acknowledge. On either timeout the guard detaches the worker and adds the lines not yet written to `dropped_events()`. Before, shutdown joined the writer without a bound, so a stalled filesystem hung app exit. Breaking for struct literals of `TracingFileConfig` without `..`, as with `queue_lines`.

## 0.2.1

- Dependencies: `chrono` removed (event timestamps are parsed by a small RFC 3339 parser) and
  `objc2-foundation` removed (macOS physical memory is read with `sysctl hw.memsize`; thermal
  state is read from the kernel's `com.apple.system.thermalpressurelevel` notify key, the source
  behind `NSProcessInfo.thermalState`, which has no sysctl key).
- Internal: crash-safe file replacement now uses `rightkit_fs::atomic_write_with` (only the
  `fs` feature: libc and thiserror, no network dependency). The `http` feature stays the only
  network dependency.
