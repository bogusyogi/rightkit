# Changelog


## 0.3.2

- `flatten_to_rgb` is public: an app that decodes the picture itself lays a transparent one on the right background, as `decode_encoded` does.

## 0.3.1

- Fix: on macOS, memory could build up on a long-lived thread that recognised many images. Each Vision request now drains its own autorelease pool. Not compiled.
- Feature `page`: `page::PageOcr`, page recognition as a host service.
- On a Mac a tall screenshot came back as "no text"; it is now read in overlapping horizontal bands, row by row and left to right. Not compiled.
- Dark text on a transparent background came back as "no text"; transparent pictures are now laid on white, or on black when what borders the transparency is light. Not compiled.

## 0.3.0

- Breaking for dependents: dependency requirements `rightkit-onnx` 0.2 -> 0.3. 0.2.4 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.3.0 instead of changing 0.2.4 in place (#1572). No source change in this crate since 0.2.4.

## 0.2.4 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.
- Removed `tests/worker_events.rs` (shell-backed fake workers and error-mapping unit tests); `tests/native_e2e.rs` against the real OS backend stays.

## 0.2.3

- ort `=2.0.0-rc.14` (via `rightkit-onnx` 0.2.6, Orthic-Labs/ember#230). NOT BUILT OR RUN. Both ONNX fallback session builders (`support/session.rs`, CPU and Windows DirectML) now call `Session::builder(rightkit_onnx::ort_environment()?)`, since rc.14 sessions need an environment handle. `Cargo.toml` requires `rightkit-onnx` 0.2.6. No public API change.

## 0.2.2

- Republished on the renamed dependencies: `rightkit-onnx` (was `rightkit-ort`). The 0.2.1 on crates.io was packaged before the renames and still named the old crates.
All notable changes to `rightkit-ocr`. Versions follow Cargo semver; while the
version is `0.x`, a minor bump may carry breaking changes.

## 0.2.1

Additive. No existing signature, variant, message or behavior changes; the
`WorkerCommand` struct gains one public field (see below).

- Worker lifecycle events: `WorkerCommand::run_observed(bytes, &events)` reports
  `WorkerEvent` values (`Spawned { pid }`, `Waiting`, `Responded { bytes, elapsed }`,
  `Exited { code, success }`, `TimedOut`) to any `WorkerEvents` implementation,
  including a plain closure. It returns `WorkerRun { lines, record }` on success and
  `WorkerFailure { kind, message, record }` on failure, where `record` is a
  `RunRecord` with the same facts. `WorkerCommand::run` is unchanged and delegates
  to it.
- Typed error kinds: `OcrErrorKind` (`#[non_exhaustive]`) with `OcrError::kind()`,
  `OcrErrorKind::from_message`, `is_backend_unavailable`, and `as_str`. Kinds include
  `MacosVisionUnavailable`, `WindowsOcrUnavailable`, `UnsupportedPlatform`,
  `NoFallbackConfigured`, `WorkerTimeout`, `WorkerOutputExceeded`, `WorkerProtocol`,
  `WorkerFailed`, `RequestTooLarge`, `Provenance`, `Artifact`, and `Runtime`. The
  `BlankPage` kind is reserved: no path returns it yet, because a verified blank page
  is `Ok` with no lines.
- Deprecated for keying: the `...-unavailable:` and `ocr-unsupported-platform:` prefix
  constants. They remain in every error's `Display` text for compatibility. Match
  `OcrErrorKind` instead.
- Canary deadline: `WorkerCommand` gains a public `canary_deadline` field
  (default `WORKER_DEADLINE`, so behavior is unchanged), `with_canary_deadline`, and
  `for_canary()`. The router runs canaries under that deadline instead of the request's
  deadline. Struct-literal construction of `WorkerCommand` must now set the field; use
  `WorkerCommand::new`.
- Healthy-verdict hook: `NativeHealthHook` (`cached_verdict`, `record_verdict`) with
  `Ocr::with_health_hook`. The hosts own the cache; `probe_native` consults it first and
  reports only definite verdicts. The crate keeps no cache.
- Known limit: the child's own watchdog stays at `WORKER_DEADLINE` (90 s), so a
  parent deadline above 90 s is still cut short by the child.

## 0.2.0

- Resolve the ONNX model provenance: `OcrArtifactManifest::pp_ocr_v6()` records
  PP-OCRv6, the PaddlePaddle det/rec repos and Apache-2.0, tied to the upstream
  LFS digests. `OcrEngine::load` now uses it instead of failing closed.
- Breaking: `OnnxConfig` gains a `lease_hook` field. New `ModelLeaseHook` trait,
  `OnnxConfig::with_lease_hook`, `OcrEngine::load_with_lease`.
- Additive: `Ocr::is_available`, `Ocr::recognize_with_provenance` (`OcrOutcome`),
  `Ocr::validate_fallback`, `OcrEngine::validate_sessions`.

## 0.1.2

First crates.io release line. Ships the `native` feature (Apple Vision on macOS,
`Windows.Media.Ocr` on Windows, with per-line geometry), the `onnx` feature
(verified two-stage PP-OCR detector and recognizer through `rightkit-ort`, with
SHA-256 artifact checks), the isolated worker, and the `rightkit-ocr` binary.

Earlier history is in the git log of this repository; this file starts at the
publication point.
