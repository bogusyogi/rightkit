# Changelog

## Unreleased

- `windows_kws_control_replay` runs the search for the command under the runtime's `CONTROL_ALIGNMENT_BUDGET`. It had no limit, so it did not show that 400 ms ended searches in the app. `--budget-ms=N` replaces it. Needs the next rightkit-dictation-runtime.

## 0.4.2

- Requires rightkit-dictation-runtime 0.4.9, which loads the macOS speech detector again. The example uses its public setup call. (bogusyogi/rightkit#3725)

## 0.4.1

- The number before this one is on crates.io with other code: everything since that publication is in this version.
- Fixed, not compiled: a replay whose input and output are one file is refused; it emptied the file.

## 0.4.0

- Breaking: the re-exported runtime and inference modules come from `rightkit-dictation-runtime` 0.4.0 and `rightkit-dictation-inference` 0.3.0.
- Dependency requirements raised to the versions published with this release.
- Requires `rightkit-dictation-inference` 0.3.0.

## 0.3.1

- `replay_cli::run`: the guardrail replay command line as a library entry. Moved from HeardRight. (bogusyogi/heardright#349)

## 0.3.0

- A02 (Adrian, 7 December 2026; bogusyogi/rightkit#2099): `rightkit-dictation-runtime` is the one canonical path for the inference, command-host and runtime modules. This crate's re-exports of them are duplicates, documented as such in `lib.rs`, and are removed at its next major. Publishing this version is also what lets HeardRight lock one runtime: the published 0.2.1 still requires runtime `^0.2`, so HeardRight's lock carries runtime 0.3.0 and 0.2.10.
- Breaking for dependents: dependency requirement `rightkit-dictation-runtime` 0.2 -> 0.3. 4ba45d868 raised the requirement to 0.3.0 without a version bump, so the published 0.2.1 still requires `^0.2.4` and an app on runtime 0.3.0 resolved both runtimes (HeardRight, 3 Dec). No source change in this crate since 0.2.1.

## 0.2.1

- Re-export the shared `kws_cascade` API for native engine consumers.
- Add `configure_host` so a sidecar supplies its startup configuration in one call.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-automation` 0.6 -> 0.7, `rightkit-daemon` 0.5 -> 0.8, `rightkit-dictation-command-host` 0.1 -> 0.2, `rightkit-dictation-core` 0.2 -> 0.3, `rightkit-dictation-inference` 0.1 -> 0.2, `rightkit-dictation-runtime` 0.1 -> 0.2, `rightkit-dictation-text-pipeline` 0.1 -> 0.2, `rightkit-onnx` 0.2 -> 0.3. 0.1.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.0 in place (#1572). No source change in this crate since 0.1.0.

## Unreleased

- The `guardrail_replay` usage line is a code span, so rustdoc no longer reads `<path>` as an unclosed HTML tag under `-D warnings` (Mac release compile 2026-11-07).
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `heardright-engine` (tauri-app-next).
- Sherpa removed: the `rust-kws` cargo feature is removed and the `sherpa_kws` re-export is `kws` (`kws::Kws`). The `sherpa_kws_probe_replay` example is deleted; the KWS probe examples lose their `--backend` option and the `backend` column. Test-mode directory override is `RIGHTKIT_KWS_DIR`.
- Staged in the unreleased 0.1.0 section: this crate has not been published, so the removal is not a version bump.
