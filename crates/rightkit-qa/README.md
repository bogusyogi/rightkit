# rightkit-qa

## Status: one build (ADR-0005 revision 6, accepted 2026-12-04)

There is one build of an app, and QA drives the installed package output of it. The app links `rightkit-control`, which ships: its owner door (`control-<app>-owner`) opens only for an owner pass on that machine and offers eyes and hands, with no script evaluation, no fixtures and no mock. This crate is the runner side: snapshot and restore of the real data, journeys, receipts, and scenarios with `door = "owner"` ("Scenarios on the owner door" below).

Everything in this file that names `qa-native`, the `control` feature, `rightkit_qa::embedded`, a dev or QA build, `--build-ui`, the IPC fixture or the mock server describes the **legacy in-app service** (`door = "service"`), which the ADR withdraws. Those sections are marked "legacy in-app service". The code behind them stays in this crate only so an app that has not moved still builds; it is refused in every release, and no app should adopt it. The sections are: "Migrating from `rightkit-qa-driver`", "Per-app QA inputs", "Finding the dev build", "Windows: driving a real Tauri app" and "Mocks and validators".

## In-app screenshots (0.10.10)

Opt-in `in-app-shot` exports `rightkit_qa::in_app_shot::{ShotHost, ShotWindowSpec, ShotOptions, capture, options_from_env, parse_args, parse_window, parse_delay, default_path}` & `command_args::{parse, text, non_blank, flag}`. Keep window labels, title aliases, file names, delay & command handlers in app code. Grammar supports `--shot [path]`, `--shot=<path>`, `--shot-window`, `--shot-delay-ms` & `--shot-foreground`.

Windows capture searches only current-process windows with host-supplied exact titles, caps pixel buffers at 256 MiB & writes PNG to requested path. Other platforms return Windows-only capture error; option & command argument readers remain available. Enable only through opt-in QA features; release tooling must exclude this feature. Dependency floor: optional `tiny-skia` 0.12; Windows `windows-sys` 0.61.2 with GDI & XPS features. Rust floor remains 1.98.0.

## Credential owner intake (0.10.9)

Feature `credential-owner` exports `rightkit_qa::credential_owner`: `dispatch`, `OwnerHost`, `DeclaredSet`, `OwnerWindowsTarget`, `SnapshotStore`, `MacAppIdentity`, `ExpectedRunner`, `MacRunnerIdentity` & `WindowsRunnerIdentity`. Call `dispatch` first in app `main`, before normal startup; `--rightkit-qa-credentials` must be its sole argument. Keep this feature out of release artifacts through release tooling; source configuration alone does not enforce that exclusion.

`OwnerHost::new(app, declared, snapshot_store, version, runner)` validates host-owned configuration & rejects native credential-slot collisions under both macOS & Windows rules, including derived chunk slots. Protocol `rightkit.qa.credential-owner/2` carries metadata only; snapshot, restore & completion use separate launches, with per-app owner exclusion & canonical snapshot-target checks. Owner-required operations must never fall back to credential reads or restores inside runner process.

No supported snapshot-store isolation or signed independent runner has been established. Use `ExpectedRunner::unconfigured()` until independently trusted runner release metadata exists: every order, including `health`, refuses `runner_proof_unavailable`. Even with runner proof, macOS refuses `isolation_not_established` unless the signed app's snapshot slots are proven readable by that app only (rightkit-credentials 0.5.11 access proof and isolated write; written, not yet run on a Mac); Windows refuses `snapshot_store_unisolated`. This is an API intake, with no behavior-complete claim.

Integration prerequisites: independently signed runner identity & immutable release record (Windows also requires signed executable SHA-256, publisher EKU & CA pins); proven snapshot-store isolation; runner protocol-v2 metadata parsing, completion sequencing, recovery exclusion & legacy-v1 recovery. Dependency floors are `rightkit-daemon` 0.9.1, `rightkit-fs` 0.4.17 (`credential-owner` enables `lock`) & `rightkit-credentials` 0.5.6. Qualify those dependencies & real installed-host behavior before claiming operational support.

This version provides the app-side library. A signed runner & proven native snapshot-store isolation are required before enabling owner-bound snapshot & restore.

> **Legacy in-app service. Migrating from `rightkit-qa-driver` (0.6.0).** The embedded QA control server moved here, behind the dev-only `control` feature. It never ships: it carries the same release marker (`RIGHTKIT-QA-CONTROL-SERVER-PRESENT`) and `right-release` refuses it in both its binary and its source layer. `rightkit-qa-driver` 0.5.0 is a deprecated shim, so a version bump alone compiles; do the change below to leave it.
>
> In the app's `Cargo.toml`, replace
> `rightkit-qa-driver = { version = "0.4", optional = true, default-features = false, features = ["qa-control", "wv2-0_38"] }`
> with
> `rightkit-qa = { version = "0.6", optional = true, default-features = false, features = ["control", "wv2-0_38"] }`
> and the feature line `qa-native = ["dep:rightkit-qa-driver", "rightkit-qa-driver/qa-control"]` with
> `qa-native = ["dep:rightkit-qa", "rightkit-qa/control"]`. Keep `optional = true` and keep `qa-native` out of `default`. An app that already lists `rightkit-qa` under `[dev-dependencies]` keeps that line; the optional `[dependencies]` entry is additional. Feature names `wv2-0_38` and `wv2-0_39` are unchanged.
>
> Import changes (the only paths apps use today):
>
> | Before | After |
> |---|---|
> | `rightkit_qa_driver::embedded::Control` | `rightkit_qa::embedded::Control` |
> | `rightkit_qa_driver::embedded::ENV_SERVICE` | `rightkit_qa::embedded::ENV_SERVICE` |
> | `rightkit_qa_driver::embedded::{QA_CONTROL_MARKER, METHODS, SECRET_SELECTORS, MAX_BATCH_STEPS, effect_kind, Mouse, Button, PlacementGate, ViewportCfg, ViewportOutcome, ViewportWindow, PLACEMENT_EVENT}` | the same names under `rightkit_qa::embedded::` |
> | `rightkit_qa_driver::admission`, `events`, `lease`, `lease_store` | `rightkit_automation::control::{admission, events, lease, lease_store}` |
> | `rightkit_qa_driver::mac` | `rightkit_automation::macos::background` (macOS) |
> | `rightkit_qa_driver::offscreen` (launch, report types) | `rightkit_automation::offscreen`; the Tauri helpers `start_for_window` and `start_from_env` stay in `rightkit_qa_driver::offscreen` (feature `tauri-plugin`) |
> | `rightkit_qa_driver::json`, `keys` | `rightkit_automation::json`, `rightkit_automation::keys::appkit` |
> | `rightkit_qa_driver::webdriver`, `cli` and the `rightkit-qa-driver` binary | no replacement yet; they stay in the shim |
>
> Registration code is otherwise unchanged: `rightkit_qa::embedded::Control::<tauri::Wry>::new().build_if_enabled()` inside `#[cfg(feature = "qa-native")]`. `rightkit-qa guard` accepts either shape. Tier 2 of `rightkit-automation` is `rightkit_qa::in_app::ServiceBridge` (feature `control`), registered with `Automation::add_in_app`.

Rust QA harness for Right Suite applications. It owns declarative scenarios (`harness::Harness::scenario`), engine and app control (`control`; the in-app server behind the dev-only `control` feature), run locking and orphan sweeps, isolated app profiles and temp companions (`storage`), process handling, paid-provider mocks (`mock`), loudness, WAV, and PNG validators, and hashed evidence.

**Use it** in an app's end-to-end and UI tests, compiled through the broker and run outside it with `rightkit-qa run-tests` (never executed under `rustright cargo test`, which holds a broker slot for the whole run), when the test must run the real engine or the installed app and record evidence.

**Do not use it** as a general test runner or as a substitute for unit tests. Scenarios that launch a real app need an interactive user session: a macOS login session (see the macOS UI section below) or a Windows desktop session (see the Windows section).

## Features

| Feature | Default | Pulls in | Effect |
|---|---|---|---|
| `browser` | off | `rightkit-browser`, `tokio` | Chrome (CDP) targets for browser scenarios. Off by default because it pulls `tokio` and `chromiumoxide`. |
| `control` | off | `tauri` 2 | QA ONLY, NEVER SHIPPED. The embedded Tauri control server (`embedded`) and the tier-2 `InApp` client (`in_app::ServiceBridge`). Emits the release marker `RIGHTKIT-QA-CONTROL-SERVER-PRESENT`; `right-release` refuses any build that carries it. |
| `android` | alias (the module is always compiled) | nothing extra | `android` module: `adb`-backed Android journeys (install the test APK, `am start`, logcat by pid into the run dir, control-server port forward, force-stop at teardown; an uninstall only when asked, because it deletes the app's data). Test packages only (`TestPackage`); device chosen by serial. Needs the Android SDK platform-tools (`ANDROID_HOME` or `ANDROID_SDK_ROOT`) at run time. |
| `wv2-0_38`, `wv2-0_39` | off | `windows` and `webview2-com` 0.38 / 0.39 (Windows only) | WebView2 generation for Tauri 2.11 / 2.12+; enable exactly one with `control` on Windows. |

Other dependencies include `rightkit-sidecar`, `rightkit-daemon`, `rightkit-child-process`, `getrandom`, and `png`. `rightkit-automation` supplies the foreground-app reads and the shared input and lease types; on Windows, `windows-sys` is a target dependency. The app under test links `rightkit-qa` with `control` (optional, from `qa-native`), not the harness (see the Windows section).

## Platform support

- macOS: UI launch through `open`, and companions under `/private/tmp/rightkit-qa/`. The `cfg(target_os = "macos")` branches are in `src/audio.rs`, `src/control.rs`, `src/storage.rs`, `src/util.rs`, `src/workspace.rs`, and `src/bin/rightkit-qa.rs`.
- Windows: real Tauri app UI driving through the app's embedded control server, with `rightkit-qa-driver` linked into the app. See [Windows: driving a real Tauri app](#windows-driving-a-real-tauri-app). The `cfg(windows)` branches are in `src/control.rs`, `src/process.rs`, `src/suite.rs`, `src/storage.rs`, `src/workspace.rs`, `src/scenario.rs`.
- Unix: `cfg(unix)` branches are in `src/process.rs`, `src/storage.rs`, and `src/snapshot.rs`. Companions use the system temp directory.

Published version: see `INDEX.md` at the repository root. Release notes are in `CHANGELOG.md`.

## Ownership: this crate versus `@rightkit/qa`

Both runners stay. Pick by what the test drives.

| Surface | Owner | Evidence in code |
|---|---|---|
| macOS native app (a real `.app` launched from the login session) | `rightkit-qa` (`control::launch`, via `open` and the in-app `rightkit-qa-driver` server) | `cfg(target_os = "macos")` in `src/control.rs`, `src/storage.rs`, `src/audio.rs` |
| Windows WebView2 (Tauri) app | `rightkit-qa` (`control::launch` against the app's embedded control server on a named pipe; foreground checks via `GetForegroundWindow`) | `cfg(windows)` in `src/control.rs`, `src/process.rs`, `src/suite.rs`; the Windows section below |
| Engine (CLI words, framed stdio sidecar) | `rightkit-qa` (`engine::EngineTarget`) | `src/engine.rs` |
| Browser page (any web app in Chrome for Testing) | `@rightkit/qa` and `@rightkit/qa-chrome` (`launchChromeForTesting`, `QaBrowserSession`, `QaPage`). This crate reaches Chrome only through the optional `browser` feature (`rightkit-browser`, CDP), for Rust tests that need a page. | `packages/qa/src/page.ts`, `packages/qa-chrome/src/index.ts`; `src/browser.rs` |
| Pane, frame and paint checks on a browser page | `@rightkit/qa` (`panes`, `frames`, `paint`) | `packages/qa/src/index.ts` exports |
| Run storage, evidence bundles, run lock, owned-process cleanup | Both, each in its own language and format; evidence from one is not read by the other | `src/evidence.rs`, `src/lock.rs`; `packages/qa/src/evidence.ts`, `ownership.ts` |

A test chooses its runner by its target.

## Examples

`examples/control-test-app` and `examples/genright` are example apps and configs. `examples/genright/rightkit-qa.toml` is the one-build shape (`door = "owner"`). `examples/control-test-app` exercises the legacy in-app service and is kept for it only. The `tauri-custom-protocol` recipe (a second, QA build of the UI) is removed: the one build embeds its frontend.

`sidecar_command` picks its frame shape from the sidecar's hello. A `contract_version` field means the rightkit-job-queue contract (`request {id, method, params}` → `response {id, ok, result | error}`); an `rpc_version` field means GenRight's legacy frames (`method:{method:"command", params:{name,input}}`, answered by `status: ok|err`). A hello with neither uses the jobs contract, and a silent engine then gets an error that names the shape. Set `legacy_status_frames = true` on `sidecar_start` or on one `sidecar_command` to force the legacy frames, or `legacy_status_frames = false` on either to force the jobs contract.

## Run storage

Run roots, harness evidence, captures & summaries remain under `<managed>/runs/<app>/<run-id>`. App homes, profiles, service/port files, live logs & app-provided output paths use an owned internal system-temp companion recorded as `appRoot` in `.rightkit-run.json`. On macOS, companions always use `/private/tmp/rightkit-qa/<app-prefix>-<random>` with short names so launchd can open app files & control socket paths fit `sockaddr_un`.

**Home retention and location.** Marker-driven pruning only reaches homes whose run record still exists. `workspace::create` also sweeps `<tmp>/rightkit-qa/` (at most every 10 minutes; `RIGHTKIT_QA_HOME_SWEEP=0` skips): homes with no run record or a finished run, older than 24 h, are removed, then the oldest finished homes while the total exceeds 4 GB. Live runs, young homes and directories without a `.rightkit-app.json` binding are kept. Run `rightkit-qa homes` to see what would go and `rightkit-qa homes --apply` to remove it (`--dir`, `--max-gb`, `--young-hours`). `RIGHTKIT_QA_HOME_ROOT=<absolute dir>` puts homes under `<dir>/rightkit-qa/`; the default stays internal because a launchd-started app cannot open its log on an external volume (`src/control.rs`, `launch`). The per-app retention lock only guards the prune pass: a run start never waits for it.

Finish copies app logs to managed `evidence/`, app-written evidence to `evidence/app/` & app captures to `captures/` before releasing ownership. Disposal removes temp companions; failed copies or cleanup preserve ownership metadata for recovery. Retention & orphan pruning validate companion bindings & protect live runs.

## Run kinds, evidence location and retention

**Two run kinds.** A run is `functional` or `visual`.

* `functional` is the default. It checks clicks, state and text and takes **no screenshots and no screen recordings**. A scenario step that would capture (`ui_screenshot`, `browser_screenshot`, a `screenshot` or `record*`/`capture*`/`video*` method inside `ui_batch`) is **refused** with an error that names the step, the scenario and how to change the kind; nothing is skipped silently, so the evidence never changes behind the author's back. The failure screenshot the suite used to take when a UI scenario failed is a capture too: functional runs do not take it.
* `visual` is the audit-visual run that captures screens (`ui_screenshot`, `browser_screenshot`, the failure screenshot).

Choose the kind per scenario with `kind = "functional"|"visual"` at the top of the `.scenario.toml`, or for the run with `rightkit-qa run --kind functional|visual` (`SuiteOptions::kind`). Resolution: `--kind` wins; without it the run is `visual` when any selected scenario declares `kind = "visual"`, else `functional`. A scenario that declares nothing takes the run's kind; one that declares `functional` stays functional inside a visual run; one that declares `visual` inside an explicit `--kind functional` run fails with a clear error (the explicit request is not widened). The kind is printed in the run header, written to `results.json`, bound into the evidence identity (`identity.runKind`) and recorded in the run marker. Plain Rust tests: `Harness::with_run_kind` records the kind (default `functional`); the harness itself never captures anything. Direct API calls (`Control::screenshot_png`, `Control::batch`) are not gated: the rule belongs to the scenario runner.

**Where evidence lives.** Each run writes only into its own directory `<managed root>/runs/<app>/<run-id>/` (the managed root is `RIGHTKIT_MANAGED_ROOT` or the platform default, never the app checkout). The `evidence_dir` key of `rightkit-qa.toml` and `QaConfig::evidence_root`, which pointed into the app checkout (`<app>/.cache/rightkit-qa`) and were not used for suite or harness evidence, are removed in 0.5.0; an old `evidence_dir` key is ignored. The paths the crate still touches inside an app repo are read-only inputs and ordinary build output: `.cache/qa/settings.env`, `.cache/e2e/settings.env` and `rightkit-qa.settings.env` (settings files, see below), and `target/` from `--build`/`--build-ui`. Apps must git-ignore them. Add this to the app's `.gitignore`:

```gitignore
# rightkit-qa: local settings and build output, never committed
/.cache/
/target/
/rightkit-qa.settings.env
```

**The run marker.** Every run directory carries `.rightkit-run.json`: `app`, `runId`, `kind` (`functional|visual`), `createdAt` (start, ms), `completedAt` (end, ms), `outcome` (`passed|failed`; `skipped` for a harness run in which every scenario skipped), plus the lease fields the run lock uses. Markers written before 0.5.0 have no kind and no outcome.

**Retention.** `retention::prune_runs(managed_root, app, dry_run)` applies one rule to `<managed root>/runs`, and `rightkit-qa prune-runs [--app KEY] [--root DIR] [--dry-run]` is the same call for a schedule (no `--app` prunes every app; no `--root` uses the managed root default):

* only a directory that carries a valid marker naming its own app and run id is ever considered; nothing else is touched or deleted, whatever it holds;
* every failed run is kept, a run with no recorded outcome (still running, or an older marker) and an active run are kept;
* of the passing runs, the newest per app and kind is kept, the other passing runs are deleted;
* a `skipped` run holds no evidence and is deleted;
* nothing outside `<managed root>/runs` is touched, a `runs` directory that is a link (or resolves elsewhere) is refused, an app or run directory that is a link is skipped and never followed, and a link inside a run is removed as itself.

The suite (`run_suite`) and the Rust harness run `retention::prune_runs_after_job` right after each job ends; it never fails the job. The older count and byte-cap prune at run start (`storage::prune*`, the `sweep` command) stays as the disk-safety valve, but it now keeps failed runs by the count rule too: only the byte cap can still evict one, oldest first.

## Snapshot and restore of the real data (journeys, rightkit#1437)

Adrian, 2026-11-03: "dev mode, is mine. im the fucking owner, my data. no dummy data, no fucking made up shit. real data. snapshot and restore." (GATE-CONTRACT GC-A10.) A journey run runs on the installed dev app and the owner's real data, so `journeys run` wraps the run in a snapshot and restore. An app opts in with `[snapshot]` in `rightkit-qa.toml`:

```toml
[snapshot]
app_name = "ViewRight"          # data, config and local folders, from rightkit-fs AppDirs (account home, no environment)
process_names = ["ViewRight"]   # required: the run refuses to start while one of these is running
# process_names = ["~/AppData/Local/Programs/Pulse/Pulse.exe"]   # an entry with a path separator names one executable, not every process of that image name
# flat = true, include_cache = true, extra_paths = ["/abs/folder"]
# suite_shared = true           # also the suite shared folder, Orthic Labs/shared (shared models, service records)

[[snapshot.credentials]]        # real OS store items (Keychain / Credential Manager), by the app's namespace
service = "app.orthic.viewright"
accounts = ["license-device-id"]

[snapshot.android]              # an Android app: its package data dir on the emulator or device
package = "app.orthic.viewright.dev"   # a debuggable test package (last segment dev, qa, test or debug)
serial = "emulator-5554"               # required; the snapshot never picks "the only attached device"
```

`process_names` entries are image names (`ViewRight`, `viewright.exe`, matched without case or `.exe`) or, when the entry has a `/` or `\`, executable paths. Name a path when the app shares its image name with a helper that runs on its own: Pulse's app is `~/AppData/Local/Programs/Pulse/Pulse.exe` and its hook-run CLI is `.../Pulse/Helpers/pulse.exe`, so `process_names = ["~/AppData/Local/Programs/Pulse/Pulse.exe"]` refuses while the app runs and lets the helper pass, where the bare name `pulse` refuses on both. A path is absolute or `~/...` under the account home, `/` and `\` are alike, and on Windows case and a trailing `.exe` do not count; there are no wildcards, so list each installed binary. A process whose path the runner cannot read (another user's or a protected one) matches a path entry by its image name, so an unreadable process that might be the app still refuses. Bare names and paths can be mixed. A helper that does not share the app's name is still named, as before.

`suite_shared = true` adds the suite shared folder (`Orthic Labs/shared`, resolved for the account like the suite's own root, never from the environment): declare it when the app reads or writes the shared model store or service records, and list every suite app that can touch it in `process_names`. `[snapshot.android]` copies the package's private data dir with `adb exec-out run-as <package> tar` into the snapshot folder, records a path and sha256 listing of the dir on the device (taken before and after the copy, so a dir that changed while copied refuses the start), and the restore force-stops the package, empties the dir, unpacks the tar with `adb shell run-as <package> tar -xf -` and lists it again: a listing that differs fails the run. It refuses a package that is running, a release build (`run-as` refuses it) and a package whose last segment is not a test one; it never uninstalls (an uninstall deletes the data); and it leaves out the top-level `lib` entry, which can be a symlink into the installed APK. The manifest hash covers the Android copy, and the receipt records `snapshot.android`.

What happens, in order:

1. **Start-up recovery.** Every `rightkit-qa` process except a scenario worker first looks for restore markers under `<managed root>/snapshots/<app>/restore-marker.json`. A marker whose owner process is gone is restored (state `armed` or `restoring`) or discarded (state `snapshotting`, when live data was only read) before anything else runs. A recovery that fails stops the start with the marker kept. A marker whose owner is alive is left alone.
2. **Arm** (after the build, before anything launches). Refuses while a `process_names` process runs. Claims the marker with `create_new` and writes it **before touching anything**: snapshot id, app, owner pid and command line, live paths, credential sets. Copies each data root into `<managed root>/snapshots/<app>/<id>/roots/<n>` (on `/Volumes/D`, or `D:` on Windows, with the managed root), hashes the copy against the source, re-reads the source to prove it did not change during the copy, and exports the declared credential items into an owner-only `credentials.json` in the same folder. Only then does the marker read `armed`, with the sha256 of `manifest.json`. A failure before that removes only the snapshot's own files. A symlink or junction inside a Windows data root, an unreadable keychain item (a prompt would be needed) or a guard variable that denies the store refuses the start.
3. **Restore** (when the run ends in any way: pass, fail, error, panic; `Drop` covers an early return). Re-checks the manifest hash against the marker and re-hashes the snapshot copy; only then does it touch live data. It puts back every missing or different file, symlink and folder, deletes everything the run added (a folder that did not exist is removed), restores unix modes, re-sets each credential item (or deletes one that was absent), verifies the data against the manifest and each credential by value, and only then removes the marker and the snapshot. A restore that fails fails the run and keeps the marker.
4. **A kill or crash** leaves the marker; step 1 restores it at the next start.

The snapshot never deletes the owner's data without a verified copy. Limits: the copy is the whole folder (models and caches included, so `include_cache` is off by default); the credential read needs the OS store to answer without a prompt, which a Keychain item with an app-only ACL may not allow; and the owner must not use the app while a run is in progress, because the restore puts back the snapshot.

## QA runs on the owner's real data

There are no throwaway homes, data directories or scenario worlds. Adrian, 2026-11-03: "dev mode, is mine. im the fucking owner, my data. no dummy data, no fucking made up shit. real data. snapshot and restore." (rightkit#1437, GC-A10.) The app and its engine run on the real per-user folders and the real credential store; the snapshot above is what protects them.

* **No launch without a snapshot.** `control::launch`, every engine launch (`EngineTarget::cli`, `run`, `start_sidecar`) and the `start_daemon` and `spawn` steps call `snapshot::require_armed()` first and refuse when no verified snapshot is armed in this process (or, in a scenario worker, named by `RIGHTKIT_QA_SNAPSHOT_MARKER` and still `armed`). `Harness::with_snapshot(&SnapshotConfig)` arms one for Rust tests.
* **A snapshot is mandatory.** `rightkit-qa run` and `journeys run` refuse an app whose `rightkit-qa.toml` has no `[snapshot]`, with the config to add in the message.
* **The engine is told no data directory.** `[engine] data_dir_env`, `data_dir_arg` and `forbidden_args` were removed; a config that still names one is refused at load. `CliOptions::data_dir` is gone.
* **The scenario slot.** Each scenario still gets a run-owned slot (`worker::World`): a temp directory, a port range, a control socket and token file, and a process marker. It holds no app data, and no `HOME`, profile, `TMPDIR` or data-folder variable is moved. `${data_dir}` and `Ctx::data_dir` are the app's real data folder (`QaConfig::real_data_dir`), where steps read logs and state. Scenarios run one at a time (`pool::host_pool_size` is always one worker): two instances of one app cannot share one data folder.
* **The receipt records the snapshot.** `rightkit.journeys.receipt/2` carries `snapshot` (id, manifest sha256, credentials sha256, folders and items restored, `restore_verified`) in place of `isolation`, and each journey's `launch` (control endpoint, port range, marker, `RIGHTKIT_*` launch environment, control-token handling) in place of `world`. The restore runs, and is verified, before the receipt is written. Adapter protocol 2 replaces `start.isolation` with `start.snapshot_id` (`RIGHTKIT_JOURNEYS_SNAPSHOT_ID`).

**Permission dialogs.** `StopReport::permission_dialog()` reports a macOS dialog agent (`UserNotificationCenter`, `CoreServicesUIAgent`, ...) seen in the sampled foreground names: positive evidence only. `Control::assert_no_permission_dialog()` is a **no-op today**: `rightkit-qa-driver` lists windows per pid, not by owner name, so there is no reliable live detector (TODO in `dialog::live_permission_dialog_check`).

### QA home hygiene

Each run-owned scratch home carries `.rightkit-home.json` (owner pid, start time). A home is removed when its run ends, pass or fail (`Harness` drop, `suite::run`, `workspace::dispose`); `Harness::with_keep_failed_home(true)` or `RIGHTKIT_QA_KEEP_FAILED_HOME=1` keeps only the failed run's home and prints its path and size. At run start, before the run is created, `storage::preflight_home_root` removes homes whose owner is dead and that are older than 2 hours (`RIGHTKIT_QA_HOME_MAX_AGE_SECS`; a live pid is never touched), then refuses to start with a `storage::RootOverCap` error if the run's own product holds more than `RIGHTKIT_QA_ROOT_CAP_BYTES` (default 4 GB, `0` disables) or all homes together exceed `RIGHTKIT_QA_ROOT_CEILING_BYTES` (default 32 GB). See "QA root limits" below. `RIGHTKIT_QA_HOME_SWEEP=0` skips the sweep. `storage::clean(dry_run)` / `rightkit-qa clean [--dry-run] [--max-age-hours N]` run the sweep by hand. Deletion happens only inside the `rightkit-qa` root, never by a caller's path, and never follows a symlink out of it. A harness that is never dropped (a `static`) leaves its home to the next run's sweep.

## Commands for consumer scripts, microphone input and display preferences

- `rightkit-qa install [--to DIR] [--json]` puts `rightkit-qa` and `rightkit-qa-interactive` at a stable root (default `<managed root>/agent-bin`) and writes `rightkit-qa.install.json` (version and sha256 of each file), so a script calls them by one path on both hosts. `rightkit-qa exec [--timeout-s N] [--cwd DIR] [--max-output-bytes N] [--json] -- <program> [args]` runs one program in an owned process tree that is killed at the deadline (exit 1 on timeout). `rightkit-qa proc kill-tree --pid N --expect-command TEXT [--json]` ends a process tree only when the pid's command line still contains `TEXT` (exit 3 when it does not, or when the host cannot say). `rightkit-qa control call --service NAME --method M [--params JSON] [--token-file FILE]` sends one order to an embedded control server that is already running and prints the reply; `@rightkit/qa` wraps it as `controlCall`. `rightkit-qa release-kept --app A --run ID` drops the keep request of a `--keep-data` run (kept runs expire after 7 days).
- `mic_play` step and `mic` module (rightkit#1451): play one of the owner's recordings as the app's microphone input through a virtual loopback device the owner installed (BlackHole on macOS, VB-Cable on Windows), with `sox -t coreaudio|waveaudio`. `[audio.mic]` in `rightkit-qa.toml` names `recordings` (the owner's own folder: a file outside it is refused), `device` and an optional `player`. `rightkit-qa` ships and generates no audio: "no dummy data" applies to a fixture WAV too. The app is unchanged and carries no hook; the scenario selects the loopback device as the app's input like a user, and the app's stored selection is restored by the snapshot. The step result and `mic-play-<n>.json` record the file, its sha256, the device and the start and end times.
- `rightkit-qa display-prefs [--json] [--require reduceMotion=false]... [--allow-write-on-ci]` (macOS, `display_prefs`): reads `reduceMotion`, `reduceTransparency`, `increaseContrast`, `differentiateWithoutColor` and the scroller style (`AppleShowScrollBars`), and with `--require` fails closed on a difference. It writes the expected values only on a CI machine and with `--allow-write-on-ci`.
- `Control::pass_legal_gate(eligibility, wait)` passes the suite's first-run legal gate when it shows, and `RIGHTKIT_QA_MUTE=1` makes the embedded control plugin mute every media element of the page (`embedded::QA_MUTE_JS`). `http` accepts `expect_status`.

## Rust integration tests

`harness::Harness::scenario(name, tier, requires, |sc| ...)` wraps a `#[test]` body with tier gating, requires-skip, a per-scenario evidence directory (`<evidence root>/<slug>/evidence.json`, hashed artifacts), an orphan-process check and a `summary.jsonl` skip ledger. A skipped scenario prints `[qa] SKIP name: reason`, because libtest reports it as `ok`. `scenario` returns an `Outcome` that is `#[must_use]`: a dropped `Skipped` is a false pass. End the test with `.require_ran()`, which panics on a skip unless the skip is for another known OS (`platform:` requirement; `Outcome::skipped_for_other_platform()`), or inspect the value. That other-OS reason wins over any other skip reason, so a platform-gated scenario on the wrong host is recognised however else it is gated. The Harness bridge (`journeys`) reads the same line: a bridged test that printed `<prefix> SKIP` or `NOTRUN` is `skipped`, never `passed`.

## Settings under `rustright cargo`

`rustright cargo test` starts the test binary with a scrubbed environment and refuses nested managed builds. Do not pass knobs as environment variables there. Use this pattern instead (a test run outside the broker with `rightkit-qa run-tests` keeps the caller's environment and takes `--env KEY=VALUE` or `[run_tests] env`, but the settings file works the same in both):

1. Declare tiers as cargo features of the test crate (`full = []`, `paid = []`), and pass them with `Harness::with_feature_tiers(&[("full", cfg!(feature = "full")), ("paid", cfg!(feature = "paid"))])`. Run them with `rustright cargo test -p my-e2e --features full,paid`. The `fast` tier always runs.
2. Put knobs in a `KEY=VALUE` settings file and read them through `settings::Settings` (`get`, `require`, `get_bool`, `get_u64`, `get_f64`, `get_list`, `get_path`). `requires = ["env:KEY"]` is answered from the same file.
3. Build binaries under test first with a separate `rustright cargo build -p <bin>`, then locate them next to the test executable's `deps/` directory.

Search order (the first existing file wins; files are not merged):

1. `RIGHTKIT_QA_SETTINGS` (a path; an error if it is set and the file is missing)
2. `<root>/.cache/qa/settings.env`
3. `<root>/.cache/e2e/settings.env`
4. `<root>/rightkit-qa.settings.env`

A non-empty process environment variable overrides the file for a single key. This only applies to direct, unmanaged settings. The harness reads `RIGHTKIT_QA_TIER` to override tier selection (`Harness::with_tier_key` renames it); legacy `RIGHTKIT_QA_EVIDENCE` is accepted by settings for compatibility but managed harness runs always write evidence under their managed run root.

## Running tests outside the broker (`run-tests`)

The broker compiles; it does not run end-to-end tests. A test binary that runs minutes inside `rustright cargo test` holds a broker slot for all of them (Pulse, 2026-10-23: 55 minutes with 15 builds queued behind it), and a real-app test cannot even start there (no GUI session, scrubbed environment). `rightkit-qa run-tests` is the one shared form of the copies the apps wrote by hand (`scripts/run-ui-tests.sh`, PostRight `run-e2e.sh`, ViewRight `qa-native.sh`, Pulse `gate.sh` with `run-test-bins.py`):

```sh
rightkit-qa run-tests --app genright -p genright-e2e --test fast_smoke -- --test-threads=1 --nocapture
```

1. **Compile** `cargo test --no-run --message-format=json <cargo args>` through `rustright cargo` when it resolves on `PATH` (plain cargo on a host without it, unless `--require-broker`), or read an existing listing with `--from-cargo-json <file>` and compile nothing. The command passes the same compile-only validator as `journeys run`.
2. **Run** every test executable of the listing outside any broker job: from its package directory as cargo does, up to `--parallel` (default 2) at a time, each under its own deadline (`--binary-timeout-s`, default 1800) and all under a total one (`--total-timeout-s`, default 7200), the whole process tree killed at a deadline and when `run-tests` itself dies. Arguments after `--` go to every binary (`--skip`, `--exact`, a filter, `--nocapture`); `--env KEY=VALUE`, `--unset-env`, `--cwd package|workspace|<dir>` and `--isolate-tmp` control what each one sees.
3. **Record** one receipt, `rightkit.run-tests.receipt/1`, with each binary's argv, exit, duration, output files and `test result:` counts, in the managed run storage under `runs/<app>-run-tests/<run id>/` (a separate app key, so its retention never evicts the app's journeys receipt), and print one summary line per binary.

Exit 0 when every binary passed; 1 when one failed, timed out or could not start (also: `--deny-ignored` with an ignored test, or a run in which no test ran unless `--allow-empty`); 2 for a setup error, including a compile that listed no test binary; 3 when the compile failed. Defaults live in `rightkit-qa.toml`:

```toml
[run_tests]
parallel = 2
binary_timeout_s = 1800
total_timeout_s = 7200
test_args = ["--test-threads=1"]   # used when the command line has no `--`
env = { GENRIGHT_QA = "1" }
```

The flags, the config keys, the receipt and the check rule that refuses E2E under `cargo test` are in `docs/run-tests.md`.

## UI scenarios against a real app (macOS)

Scenarios that launch a real `.app` (`control::launch`) must run from the user's login session. Under `rustright cargo test`, the test binary runs in the build broker's context, where `open` has no GUI session and exits 1. Build through the broker and run the binary yourself; `rightkit-qa run-tests` does both and keeps your shell's environment (see "Running tests outside the broker" above):

```sh
rightkit-qa run-tests --app cutright -p cutright-e2e --test ui -- --nocapture
```

On macOS, `control::launch` stages raw binaries & supplied `.app` bundles under `<appRoot>/apps/<launch-id>/`, then passes every harness-owned home/temp/profile path through `open --env NAME=VALUE`. `HOME`/`USERPROFILE` point to `appRoot`; data/profile keys point to `appRoot/data`; `TMPDIR`/`TMP`/`TEMP` point to `appRoot/tmp`. `RIGHTKIT_SUITE_ROOT` points to `appRoot/suite-<launch-id-prefix>` (including `runtime/<service>/service.json`); live stdout/stderr use `appRoot/app-<launch-id-prefix>.log`. The launcher cwd & harness scratch directories also use `appRoot`.

Caller-supplied `LaunchSpec::env` still rejects credential keys & allows only `RIGHTKIT_*` keys on macOS, plus the app keys the config declares in `[ui] env_keys = ["APP_QA_FLAG", ...]` (non-secret; `launch_declared`; a declared key that names a credential is still refused, and `rightkit-qa guard` requires each declared key to be a release-forbidden switch, class S1 to S4, in the app's `switches.json`). Absolute caller paths must live inside `appRoot`; callers cannot replace suite/service identity or move isolation paths outside it. `${data_dir}` & `${evidence_dir}` scenario templates use internal companion paths; artifacts are copied into managed evidence before hashing so disposal cannot invalidate them. App-specific QA knobs are scenario `inputs` (`RIGHTKIT_<APP>_*` keys; `rightkit-daemon` has no `test_selector!` or `test-mode` since 0.5.3, so an app reads such a key itself, behind its own `qa-native` feature); see [Per-app QA inputs](#per-app-qa-inputs).

Focus for keyboard and accessibility scenarios: a hidden window is never key, so `:focus`, `:focus-visible` and `document.hasFocus()` do not match. Opt in with `focus = true` on `ui_launch` (or `[ui] focus = true`, or `LaunchSpec { focus: true, .. }`); default is off. After the page is ready the harness calls the control method `focus` (also `Control::focus_window`). macOS: activates the app, makes the window key and the webview first responder, and leaves the window's frame and alpha alone, so an off-screen window stays off-screen; activation can change the frontmost app, so a focused launch does not claim `owned_never_frontmost` and `ui_stop` skips that proof. Windows: enables Chromium focus emulation (`Emulation.setFocusEmulationEnabled`) and moves WebView2 focus into the page; there is deliberately no `SetForegroundWindow`, so the user's foreground window is untouched. The launcher also sets `RIGHTKIT_QA_FOCUS=1`.

Precondition on macOS: the window must be able to become key, so the run needs the logged-in graphical session and macOS must let the app activate. macOS can refuse activation while a person is using another app, in particular when the runner was started in the background; the focus step then fails with `window did not become key (app active: .., window visible: .., window can become key: ..)`. `app active: false` means activation had not happened when the window was checked; `window can become key: false` is the app's window configuration.

Hidden launches: the app must not take focus itself. When `rightkit_control::owner_session()` reports `hidden` (never an environment variable: release code must not read a QA selector name), skip any `set_focus()`/`show()` on startup, and build with `activate_ignoring_other_apps(false)` on macOS (see `crates/rightkit-qa/examples/control-test-app/src/main.rs`). Compare paths with `std::fs::canonicalize`: the QA data dir lives under `/var/folders`, which macOS resolves to `/private/var/folders`.

`Control::wait_for_text(Some("#status"), "Ready", timeout)` waits for visible text (`None` searches the whole body).

## Per-app QA inputs (legacy in-app service)

> Legacy: withdrawn by ADR-0005 revision 6. See "Status" at the top. An app on the one build uses none of this.

An app sometimes needs a QA-only input that a scenario chooses, such as which data source a QA build reads. Three parts make it safe:

1. **The app reads it itself, behind its own `qa-native` feature (legacy in-app service only; an app on the one build reads no QA input, and classes S1 to S4 are refused in its binary).** `rightkit_daemon::test_selector!` and the daemon's `test-mode` are gone (rightkit-daemon 0.5.3, rightkit#1437), so a release build must carry neither the read nor the name: fence the `std::env::var` read with the app's QA feature.
2. **The app declares the key in its `switches.json`** as a QA switch (class S1 to S4 with `compiledOut` naming the app's QA feature; see `packages/release/README.md`).
3. **A scenario sets it in an `[inputs]` table**, or `inputs = { .. }`, placed before the first `[[step]]` (an inline `inputs = { .. }` written after one belongs to that step and is ignored):

```toml
name = "postright engine source"
target = "ui"

[inputs]
RIGHTKIT_POSTRIGHT_DATA_SOURCE = "engine"

[[step]]
kind = "ui_launch"
```

The `RIGHTKIT_` prefix is required because a macOS launch carries only `RIGHTKIT_*` keys. `Scenario::load` refuses the file with `<path>: inputs.<KEY>: <why>` when an entry breaks one of these rules:

| Part | Rule |
| --- | --- |
| Key shape | `RIGHTKIT_` then upper-case letters and digits in words joined by single underscores (`^RIGHTKIT_[A-Z0-9]+(_[A-Z0-9]+)*$`), at most 64 bytes. |
| Key owner | Not a name `rightkit-qa` or `rightkit-daemon` sets or reads itself: the control channel and token file, the pool world (`RIGHTKIT_QA_WORLD*`, ports, tokens), `RIGHTKIT_UNDER_TEST`, the test roots (`RIGHTKIT_QA_DATA_DIR`, `RIGHTKIT_QA_HOME`, `RIGHTKIT_SUITE_ROOT`, `RIGHTKIT_RUN_ROOT`), what the workspace sets for every launch, and the runner's own settings. The list is `RESERVED_INPUT_KEYS` in `src/scenario.rs`. |
| Key meaning | Names no credential: no `TOKEN`, `SECRET`, `PASSWORD`, `PASSWD`, `API_KEY`, `APIKEY`, `PRIVATE_KEY` or `CREDENTIAL` anywhere in the name (the launch guard's list, `control::key_names_credential`). Secrets never travel in a launch environment. |
| Value | A string (a number, boolean or array is a load error) of at most 1024 bytes with no NUL, CR or LF. Taken literally: no `${...}` expansion; an absolute path must still lie inside the QA app home, which the launch refuses otherwise. |

`ui_launch` applies them to the launched app's environment, in this order, a later layer replacing an earlier value for the same key: `[ui].env`, the config `env`, the data-dir variable (`[engine].data_dir_env`), the scenario `inputs`, then the step's own `env`. So a step can still override an input for one launch. Inputs reach the app only through `ui_launch`; an engine `cli` or sidecar step takes its own `env`. The launch guards still apply to the result: an absolute path value must lie inside the QA app home, and a key the harness already gave the app a different value for is refused at launch.

## Finding the dev build (legacy in-app service)

> Legacy: withdrawn by ADR-0005 revision 6. See "Status" at the top. An app on the one build uses none of this.

`right-release dev` builds into the RightKit build broker's own target root, and the managed test runner scrubs the environment, so a journey cannot assume `target/debug/<app>`. `QaConfig::resolve_ui_binary()` (module `binary`) returns the first valid of: `RIGHTKIT_QA_APP_BINARY` / `RIGHTKIT_QA_UI_BINARY` / `ui.binary_env`; the pointer file `.rightkit-qa-app-binary` (or `ui.pointer_file`) under the app root, one path on its first non-empty line; the newest dev-profile executable (`release`, `release-iterate`, `debug`, `dev`) in the broker workspace `<managed root>/rightkit-build-control/ws/<key>/g/<gen>/<t|target>/[<triple>/]<profile>/` whose `identity.json` `canonicalRoot` is the app's cargo workspace (`ui.workspace_root`, default `src-tauri` then the app root); then `ui.binaries`. The result carries a `BinarySource` saying which won. Add the pointer file to the app's `.gitignore`. The broker's receipts name no artifact paths, so the target tree is what is read. A `release` directory is accepted (the dev build is the release profile plus `qa-native`, GC-A07); the control marker, not the directory, separates a QA build from a shipping one. Every candidate must also carry the control marker `RIGHTKIT-QA-CONTROL-SERVER-PRESENT` (Latin-1 or UTF-16LE): with one dev profile a plain dev build and the control build both write `target/<triple>/debug/<bin>`, so a binary without the marker is skipped (broker, app root) or an error (env, pointer). `--build-ui` copies the built executable (and a sibling `.pdb`) to `<app root>/.rightkit-qa-bin/<triple-or-host>/<bin>` (outside the broker target tree, which is garbage-collected) through a temp file and rename, and writes `.rightkit-qa-app-binary` under the app root pointing at it. **Git-ignore `.rightkit-qa-app-binary` and `.rightkit-qa-bin/` in the app** (the crate never edits an app's `.gitignore`).

### Naming the binary yourself

`SuiteOptions::ui_binary`, `--ui-binary` and `RIGHTKIT_QA_UI_BINARY` name the app executable and skip the resolver's checks (file name, `release` directory, QA marker): the caller said which file. They do not skip the installed-app refusal. A path under `/Applications`, `~/Applications`, `ProgramFiles`, `ProgramFiles(x86)`, `ProgramW6432`, `%LOCALAPPDATA%\Programs` or `%LOCALAPPDATA%\<Product>` (where `right-release dev` installs a Windows app; the product folders are `[ui] installed_dirs`, by default the `productName` of the app's `tauri.conf.json`, plus `RIGHTKIT_QA_INSTALLED_DIRS`, a `;` list `right-release qa` sets from the release config) is refused by `suite::explicit_ui_binary` before any scenario starts, unless installed-QA mode is on (`RIGHT_RELEASE_QA_STAGE=installed`, set by `right-release qa --stage installed`).

## Scenario steps for seeded state and accessibility

- `engine_seed` seeds engine state before the app starts, in a `target = "ui"` scenario. `commands` is an array of `cli` step tables (`command` or `args`, `input`, `env`, `allow_error`, `timeout_s`), run in order against the scenario's data dir, which `ui_launch` then hands the app. The step is refused once the app is running. A `ui` scenario that uses it needs the engine binary (`--engine`, `RIGHTKIT_QA_ENGINE`, `[engine].binary` or `--build`); one that does not is unchanged. Each command's transcript is an evidence log (`NN-seed-MM.log`).
- `ui_focus_ring` reports whether the focused element shows a visible indicator: `focused`, `visible`, `kind` (`outline`, `box-shadow`, `none`), `reason`, `focus_visible`, the element's `tag`, `id`, `role`, `name`, and the computed `outline` and `box_shadow`. `selector` adds `matches`; `screenshot = true` saves a capture as evidence (visual scenarios only; credential elements are masked by the control server). Assert with `[[step.expect]]` on `visible`.
- `ui_contrast` measures a selector's text colour against its effective background (the element's and its ancestors' `background-color` over a white canvas, the element's opacity applied) with the WCAG 2.x ratio. It fails below `min`, else the `level` threshold (`AA` default: 4.5, or 3.0 for large text; `AAA`: 7.0, or 4.5). Large text is read from the font size and weight unless `large` is set. `report_only = true` reports `ratio`, `passes`, `fg` and `bg` without failing. A background image is flagged (`background_image`) because it cannot be measured here.
- `ui_assert_ax` asserts over the `ax` nodes: `role` (case-insensitive), `name` (exact after whitespace collapse), `name_contains`, `named = true` (non-empty name), `disabled`, `min_count` (default 1) and `max_count`. A miss lists the roles and names that exist.

The same checks are available to Rust tests as `rightkit_qa::a11y` (`contrast_ratio`, `parse_css_color`, `focus_ring_verdict`, `AxQuery`, `ax_assert`).

## Scenarios on the owner door (0.10.20, ADR-0005)

A scenario drives the **installed** app through the owner door of `rightkit-control` (`control-<app>-owner`, Windows). The in-app control service is not used and no QA copy of the app exists.

**Launch.** `ui_launch` takes `door = "owner"` (or `[ui] door = "owner"` in `rightkit-qa.toml`; the default is `"service"`, the in-app service of earlier versions). The binary is `binary` on the step, else `--ui-binary` / `RIGHTKIT_QA_UI_BINARY`, else the `[ui] binaries` entry under the installed product folder. With `[ui] door = "owner"` that file is launched in place and is not copied to the stash (the owner door is driven on the installed package output); the installed-app refusal still applies outside installed-QA mode. The runner requires an armed snapshot, an owner pass for this machine (`right-ctl-pass mint`) and no running copy of the app, then starts the app with the run token (`RIGHTKIT_QA_CONTROL_TOKEN_FILE`, an owner-only file; the journey world's `control.token` when the scenario runs in a world), and writes the launch options into that same file after the token (`hidden=1` for `mode = "hidden"`, `mute=1`, and `label=` from `[ui] window_label`; rightkit-control 0.6.3, protocol 2, reads them there, and no option travels in the environment), and waits for the owner door and for the window (`ready`, a CSS selector, default `body *`). The step's `env`, the scenario `inputs` and `[ui] env` reach the app as before; a key the launch owns, or one that names a credential, is refused. `ui_launch` returns `pid`, `service`, `door`, `mode`, `focus`, `health` and `log`. `ui_stop` (and the end of the scenario) quits the app and fails unless the process and the endpoint are gone, no process named in `[snapshot] process_names` is left, and, for `mode = "hidden"` without `focus`, the window was never in front. `mode = "background"` shows the window without that proof.

**Linux.** The same launch and the same orders through `rightkit-control`'s Linux owner door (0.10.24 with rightkit-control 0.6.4). No snapshot, no installed-app search and no running-copy refusal: the binary is `RIGHTKIT_QA_APP_BINARY`, `[ui] binary_env` or an absolute `[ui] binaries.linux`, the app gets a private home kept for the QA home (`rkqa-linux-home` beside the run directory; a fresh start empties it), and it runs on the caller's display and session bus or on a private `Xvfb`, `dbus-daemon` and unlocked Secret Service with its own `XDG_RUNTIME_DIR` (host packages `xvfb`, `dbus-x11` and `gnome-keyring`; the keyring is kept in the account's data folder under `rightkit-qa/keyring`). The pass is minted at launch from the Linux owner key in `RIGHTKIT_OWNER_KEY`, which the owner sets and the app never receives; without it the launch refuses and the door stays shut. Run concurrent copies of an app that takes a per-user lock as separate Linux users.

**Surfaces.** Every `ui_*` step on the owner door takes `target`: absent or `"webview"` is the app's webview; any other value is the label of a window the app declared with `native_window` or `native_window_in` (the notch of Pulse is `target = "notch"`). `window` names the webview window.

| Field | Webview | Native window |
|---|---|---|
| `selector` | CSS | the AutomationId of the element |
| `text` | the exact text of the element (whitespace collapsed) | the element's exact name or value |
| `role` (+ `name`) | the control's role locator | the UI Automation role (+ exact name) |
| `x`, `y` | viewport pixels | screen pixels, as the `ax` frames give them |
| `index` | refused | which element when several match (0-based); without it a click or move on several is an error |

**Attribute filters.** A selector may end in `[attr=value]` groups: `button[data-nav-id=storage]`, `notch.wheel.segment[id=hub]`, `[kind="shortcut"]`. On a webview they become CSS attribute selectors with the value quoted. On a native window the part before the first `[` is the AutomationId (empty: any) and each `attr` is a `key=value` line of the element's UI Automation HelpText (`attrs`); `name`, `role`, `value` and `text` answer when the HelpText has no such key. A CSS operator (`^=`, `*=`, `~=`) is not a filter and the selector is passed through.

**`ui_dom`** (`selector`, `text` or `role`; `all`) returns `{target, count, elements}`. `count` is the number of matches; `elements` holds the first match, or every match with `all = true`. **`ui_ax`** returns `{target, visible, frame, truncated, count, elements, nodes}` where `nodes` is the same list as `elements`. An element is `{id, text, visible, box, attrs, state, ...}` on both surfaces:

- `id`: the element's `id` attribute (webview) or AutomationId (native).
- `text`: the shown text (webview) or the name, else the value (native).
- `visible`; `box`: `{x, y, width, height}`; `attrs`: the DOM attributes or the HelpText lines.
- `state`: `{checked, disabled, value, open, focused}`. On a native window `checked` and `focused` read the HelpText keys `checked` and `focused` (`true` or `false`); `open` is `null`.
- `ui_ax` elements also carry `role`, `name`, `enabled`, `disabled` and `rect`, so `ui_assert_ax` (which accepts `target`) runs on either surface.

**Input.** `ui_click`, `ui_move`, `ui_key` and `ui_type` take `target`. On the webview they use the control's pointer and key orders (`ui_click` also takes `button`, `count`, `modifiers`; `ui_drag` and `ui_wheel` are webview only). On a native window they send the `native_input` order (`{label, action: click|move|key|type, target, text?, key?}`): the target is the AutomationId when `selector` is a plain AutomationId that names one element, else the centre of the element's box as `{x, y}`. A native click is one click of one button: `button = "left"` (default), `"middle"` or `"right"`, no `count` or `modifiers`. It is posted to the window as messages, which a low-level mouse hook never sees; `requires_idle = true` on the step sends it as system input instead (the control moves the cursor to the point, sends the button, and restores the cursor and focus), and only while the user has been idle for 30 s and no full-screen app is in front, otherwise the step ends `skipped: user active` as a chord does. `ui_key` on a native window whose `key` contains `+` (`alt+space`) is a chord: the `native_input` order with `action: "chord"` and `requires_idle` (default `true`; `false` is refused), real system input for the app's global hotkeys, sent by the control only when the user has been idle for 30 s and no full-screen app is in front, with focus and cursor restored after it. It takes no `selector`; follow it with a `ui_wait` for the expected UI. When the user is active nothing is sent and the step ends with an error that starts `skipped: user active` (with the idle time): the step is not a pass, the scenario stops there and the journey stays not proven; a release lane retries when the user is idle. `ui_key` and `ui_type` on a native window may name `selector`; on the webview `ui_type` types into the focused element.

**Other steps.** `ui_wait` waits in the webview (`selector`/`text`/`role`, `state`, `equals`, `attribute`, `non_empty`, `timeout_s`, `poll_ms`, `finish_animations`). `ui_screenshot` takes `target` and `mask` (a list of CSS selectors, webview only). `ui_command` accepts `name = "set_viewport"` (`args = { width, height }`, returns `innerWidth` and `innerHeight`) and `name = "focus"`. The steps that run script in the page (`ui_eval`, `ui_wait_eval`, `ui_contrast`, `ui_focus_ring`, `ui_batch`, `ui_measure_paint`, `ui_assert_pane`, `ui_resolve_frame`, `ui_eval_in_frame`, `ui_auth_probe`) are refused on the owner door, which has no order that runs script. On the in-app service, `target`, `text`, `role` and `ui_wait` are refused by name.

**Assertions.** `[[step.expect]]` takes `gte`, `lte`, `len_gte`, `len_lte`, `len_eq`, `not_contains`, `box_inside` and `box_disjoint` besides `eq`, `ne`, `contains`, `exists` and `not_empty`; each operand may be `"${name.path}"`. `gte` and `lte` compare a number; `len_*` count an array, string (bytes) or object (keys); `not_contains` is the opposite of `contains`; `box_inside` takes a box (`{x, y, width, height}`, `[x, y, w, h]`, or an element with a `box`) and passes when the value at `path` (a box, or an element) lies inside it to within 0.5 px, for example `{ path = "elements[0]", box_inside = "${panel.elements[0].box}" }`. `box_disjoint` takes a box in the same shapes and passes when the value at `path` does not intersect it, that is when the two are apart on the x axis or on the y axis (edges that only touch pass; an overlap of 0.5 px or less is forgiven), for example `{ path = "elements[0]", box_disjoint = "${ring.elements[0].box}" }`.

## Windows: driving a real Tauri app (legacy in-app service)

> Legacy: withdrawn by ADR-0005 revision 6. See "Status" at the top. An app on the one build uses none of this.

The Windows leg drives a real Tauri app through the app's own in-app control server. Pulse's hub runs it on its Windows CI runner (`scripts/gate.sh` in the Pulse repository, test `hub/qa-e2e/tests/ui.rs`), so the pattern is in use, not only planned.

### App side: the `qa-native` feature

**The harness drives only builds compiled with `control`.** `rightkit-qa` is an internal development tool, not a user automation surface. The app-side half is the embedded server (`rightkit_qa::embedded`), which exists only in a binary built with the explicit `rightkit-qa/control` feature, which only an app's `qa-native` feature may enable. A normal build has no server, so this harness can neither launch-and-control it nor attach to it, and `right-release` refuses to seal or upload a release or update build that carries one. The only supported automation surface for users is the app's own command line or plugin. See `docs/CONTROL-SERVER.md`, "QA control never ships".

Pulse's hub uses this pattern (`hub/src-tauri/Cargo.toml`, `hub/src-tauri/src/lib.rs`):

- A feature, `qa-native = ["dep:rightkit-qa", "rightkit-qa/control"]`, with `rightkit-qa` optional and declared with `default-features = false`. It is off by default, and no default feature may reach it. Dev lanes enable it explicitly (`--features qa-native`); release and update lanes never do. A dev build may contain the server, including a release-derived profile such as `release-iterate`.
- `rightkit-qa` gets the `control` feature and exactly one `wv2-*` feature on Windows. Use `wv2-0_38` for Tauri 2.11 and `wv2-0_39` for Tauri 2.12+. The crate's `compile_error!` in `src/embedded/win_view.rs` rejects a build with neither. The `wv2-*` feature must match the `windows` and `webview2-com` generation the app's Tauri resolves, so WebView2 types cross the Tauri boundary. Pulse selects `wv2-0_39`.
- The plugin is registered only inside a `#[cfg(feature = "qa-native")]` block. The gate may sit on the statement or on the function or block that contains it:

```rust
if let Some(plugin) = rightkit_qa::embedded::Control::<tauri::Wry>::new().build_if_enabled() {
    builder = builder.plugin(plugin);
}
```

The plugin binds the window named by `.window("label")`, else by the launcher's `[ui] window_label`, else the window the app declares in its Tauri config (`main` if declared, else the first window whose `create` is not `false`), else `main`. `rightkit-qa` always exports `[ui] window_label` (default `main`), so an app launched by the runner whose window is not `main` sets `[ui] window_label`; the declared-window step serves a control build started without the runner. An app that builds its window only in code is not in the config and sets one of the first two.

**Contract check.** `rightkit-qa guard [--backend control|wdio] [--app-root <dir>] [--config <toml>]` (`src/guard.rs`) reads the app's `Cargo.toml` and Rust sources and fails on: a registration with no `qa-native` gate (`use` lines and comments are ignored); a `rightkit-qa` (or legacy `rightkit-qa-driver`) dependency that is not optional, or that enables `control` (`qa-control`) without being optional; a missing `qa-native` feature, or one that does not enable `dep:rightkit-qa` and `rightkit-qa/control` (or list `control` in the dependency's features); `qa-native` reachable from `default`, directly or through another feature; any other feature that enables the dependency; a missing runtime flag; and a release or build package script that enables `qa-native`. It also rejects rightkit-tauri-shell developer inspection in a shipped build: `dev-inspect`, `rightkit-tauri-shell/dev-inspect` or `dev-native` reachable from `default`, a non-optional `rightkit-tauri-shell` dependency that lists `dev-inspect`, and a release-named package script that enables `dev-inspect` or `dev-native`. It also checks what the QA build would actually run: a `build.devUrl` in `tauri.conf.json` needs tauri's `custom-protocol` feature reachable from `qa-native` (else QA drives the dev server, not the built app); a `qa`/`test`/`e2e` script that builds with `qa-native` may not run `tauri dev`, and must build the frontend first when a `devUrl` exists; a first window not labelled `main` needs `.window("<label>")` in the registration or `[ui] window_label`; and each `[ui] env_keys` entry must be a release-forbidden switch in `switches.json`. With `--app-root <dir>` no config is needed: the guard finds `src-tauri/Cargo.toml` (else `Cargo.toml`), `tauri.conf.json`, `package.json` and `switches.json` itself and reads every `*.rs` under the crate's `src`, so an app needs no wrapper test and a registration in a second file is seen. `--config` adds `[ui]` overrides (`cargo_toml`, `rust_sources`, `package_json`, `window_label`, `env_keys`). Each message names the file and the change to make. The check cannot prove that a release build lacks the server; `right-release`'s marker scan does that.

- `build_if_enabled()` returns `None` unless the launcher sets `RIGHTKIT_CONTROL_SERVICE`, so a normal launch of a debug build does not listen. When enabled, the server is a `rightkit-daemon` host: a discovery record at `<suite>/runtime/<name>/service.json`, a current-user named pipe on Windows, no TCP listener and no bearer token. It fails closed when no absolute suite root exists.
- Input goes to the webview from inside the process (on Windows through WebView2's `Input.dispatch*`), not through OS input events.
- Apps still on `rightkit-qa-driver` (Pulse pins an older version) use the legacy feature `qa-control`; check the feature names against the version the app pins.

### Faking engine replies: the IPC fixture

Tauri freezes `__TAURI_INTERNALS__.invoke`, so a test cannot replace it. In a `control` build with `RIGHTKIT_CONTROL_SERVICE` set, the control plugin injects `window.__RK_QA_IPC__` (`src/embedded/ipc_fixture.js`), which wraps `window.fetch`, the writable transport under every Tauri command. Add rules from the harness:

```rust
control.ipc_fixture_add(&serde_json::json!({
    "cmd": "get_settings",
    "args": {"scope": "mandatory"},            // optional subset match
    "replies": [{"kind": "ok", "value": {"ready": false}}, {"kind": "error", "value": "boom"}],
    "times": 5                                  // optional; replies run in order, the last repeats
}))?;
let calls = control.ipc_fixture_log()?;         // [{cmd, args}, ...]
control.ipc_fixture_clear()?;
```

Unmatched commands reach the real engine. Rules live in the page, so a reload or navigation drops them: add them again afterwards. The script is never injected without the service env, never assigns invoke, ipc or postMessage, and ships in no release build (no `control` feature; `right-release` refuses `QA_CONTROL_MARKER` binaries).

### Harness side

- Launch with `control::launch(&LaunchSpec { binary, mode: Mode::Hidden, env, startup_timeout, label, focus: false }, &ws, sc.tracker())`, then `Control::wait_eval(js, timeout)` until the app's shell is up (Pulse waits for `nav.rk-nav`). `Control::eval` and `wait_for_text` read the page. `wait_eval`/`wait_for_text` wait in the page in one round trip (an app on a driver older than 0.4 is polled every 25 ms instead), `Control::batch(&[(method, params)])` and the `ui_batch` scenario step send many steps in one round trip, `screenshot_png` receives the image inline, and `RIGHTKIT_QA_PACE_MS` or `Control::set_pace_ms` restores a gap between input events (default none). `examples/control-test-app/bench/` holds the fixed latency benchmark scenarios.
- Gate each scenario with `requires = ["platform:windows"]` or `platform:darwin` (`platform:macos` is an alias of `darwin`; `linux` is accepted; any other value is an unmet requirement, not a silent skip). A scenario whose requirement is not met prints its `[qa] SKIP` line.
- Hidden launch: `Mode::Hidden` sets `RIGHTKIT_QA_HIDDEN=1` and `RIGHTKIT_QA_BACKGROUND=1` in the child environment (`launch_env` in `src/control.rs`). Pulse runs the hidden launch on a Windows runner (its hub journey drives a hidden WebView2 through the embedded control server). On Windows the harness samples the foreground window's owning pid every 20 ms (`GetForegroundWindow` + `GetWindowThreadProcessId`) and `StopReport::owned_never_frontmost` is true only when no sample found the started pid in front and no foreground owner was unreadable; a moment with no foreground window counts as nothing owned in front. It checks the started pid only, not helper processes, and does not stop the app taking focus (that is the app's job, below). Pulse's hub skips `set_focus()` under the flag but still calls `show()` on its main window, so do not read "hidden" as "no window".
- Isolated data dir: `workspace::create(&sc.scratch("ws"), None, "<app-key>")` puts HOME, USERPROFILE, LOCALAPPDATA and WEBVIEW2_USER_DATA_FOLDER inside the workspace. On Windows those paths come back in `\\?\` verbatim form, but WebView2 and the Win32 settings code take plain drive paths only. Pulse rewrites `ws.home`, `ws.data_dir` and each `ws.env` value with the prefix removed (`plain_workspace` in `tests/ui.rs`). Expect the same in any app that hands these paths to WebView2 or Win32.
- App-specific knobs go through `LaunchSpec::env` under `RIGHTKIT_<APP>_*` keys. Pulse passes `RIGHTKIT_PULSE_QA_HOME`, which the debug QA build reads to set its HOME and USERPROFILE.
- `hub/qa-e2e` is its own cargo workspace (`[workspace]` in its `Cargo.toml`). rightkit-qa declares `windows-sys` 0.61.2 as a caret requirement (`Cargo.toml:47`, not an exact pin), and Pulse's comment says its Windows crate pins do not resolve next to the hub's `pulse-core`. Pulse pins `rightkit-qa` exactly in that manifest; it is held at `=0.2.12` until a Windows run on 0.2.16 passes.

### Running

- CI (Pulse `scripts/gate.sh`, `run_hub_qa`): build the debug app with `cargo build --features qa-native,custom-protocol` in `hub/src-tauri`, then run `cargo test --test ui -- --nocapture` in `hub/qa-e2e` with `RIGHTKIT_MANAGED_ROOT`, `PULSE_QA_SHOTS` and `RIGHTKIT_QA_EVIDENCE` set. The gate calls plain `cargo` because its runner has no `rightkit` CLI. That is the gate's stated exception, not the local rule.
- The gate does not accept a silent pass. A skipped scenario exits `ok` (see Rust integration tests), so the gate also requires a `"passed"` receipt in `evidence.json` and at least eight screenshots (so those scenarios are `kind = "visual"`; a functional run takes none).
- A hidden WebView2 app cannot be launched from a non-interactive session (SSH, a service, session 0 or a non-visible window station). The app process starts and the control server may answer, but the webview never produces a ready window, so `control::launch` ends with `app window never became ready` after `startup_timeout`. On Windows that error now says when the harness itself is in such a session. Start the run from the logged-in user's desktop session instead, for example a one-shot scheduled task created with `schtasks /create /it` (interactive token), run once, and deleted afterwards. Do not read the timeout as an app defect before checking the session.
- Local host: start the run from the user's interactive desktop session, not over SSH. Over SSH use `rightkit-qa-interactive` (next bullet).
- **From SSH (session 0): `rightkit-qa-interactive`.** `RIGHTKIT_QA_INTERACTIVE=1 rightkit-qa-interactive --timeout-secs 1800 --pass-env FOO -- <journey program> [args...]` runs the whole journey command (harness and app together, so window-ready checks, pid tracking and the control server share one session) in the logged-on user's session through a one-shot Task Scheduler task, streams its stdout and stderr and exits with its exit code. In an interactive session, or off Windows, it just runs the program. Without the opt-in a session-0 run fails with the clear session-0 error. `rightkit-qa-interactive status` prints the session facts and the decision.
  - The task is `\RightKit\QA\<uuid>`, `LogonType InteractiveToken`, `RunLevel LeastPrivilege`, for the current account, no triggers (started by `/run`), with a hard time limit. No password is stored or asked for. It runs only when the SSH account is the account logged on at the console; otherwise the run refuses with a clear error. The task and its temp files are removed on success, error, timeout and panic, and a still-running journey is killed by pid. A hard kill of the parent process cannot run that cleanup: delete a leftover with `schtasks /delete /tn "\RightKit\QA\<uuid>" /f` (the task's time limit bounds it meanwhile).
  - The task runs `rightkit-qa-interactive __child <spec.json>`, not a shell: the program and its arguments are JSON data spawned as argv, so a journey argument is never parsed by `cmd.exe` or a shell. A `.cmd` or `.bat` program is still started through `cmd.exe` by the OS, with Rust's argument escaping.
  - Scheduled tasks do not inherit the SSH environment. Forwarded: every `RIGHTKIT_*` variable, each `--pass-env NAME`, and each `--env K=V` (explicit wins). Everything else comes from the logged-on user's own environment.
  - Git Bash cannot execute `rustright.cmd`. That shim is not generated in this repository; the POSIX `rustright` sh shim belongs next to it in the tool that installs the CLI.

### Limits and gaps

- The harness drives webview windows only. Pulse observed that native-drawn surfaces are outside its reach: the Windows notch draws its panels on the desktop rather than in a webview, so the control server cannot drive them.
- Pressed-state checks on Windows are advisory. Pulse's `tests/ui.rs` reports a control with no pressed state as advisory, because whether a hidden WebView2 produces `:active` is unmeasured.
- Installed-package lane: shipped and proven on macOS only; the Windows installed run (sealed NSIS installer) is not proven in this dispatch and is tracked in #424. `right-release qa --stage installed` mounts the sealed DMG or runs the sealed NSIS installer into throwaway folders and runs `rightkit-qa journeys run` against it (`packages/release/release-qa-installed.mjs`, installed-QA mode `RIGHT_RELEASE_QA_STAGE=installed`, `installed.rs`); `journeys run` drives the installed dev copy at its fixed path under a mandatory snapshot and restore (GATE-CONTRACT GC-A10; `run-tests --credential-owner <installed executable>` binds the owner identity into the restore marker). Gap ledger row 56 is closed.

## Mocks and validators (legacy in-app service)

> Legacy: withdrawn by ADR-0005 revision 6. See "Status" at the top. An app on the one build uses none of this.

- `mock::MockServer::start_with(|req, base| Reply)` serves dynamic, stateful and binary (`Reply::bytes`) responses for paid-provider contracts. `MockServer::start(routes)` keeps the static JSON routes; `MockServer::start_static(vec![(method, path, Reply)])` serves static binary replies.
- Every `200` reply to `GET`/`HEAD` honours a single HTTP `Range` (`bytes=a-b`, `a-`, suffix `-n`): `206` with `Content-Range`, `416` when unsatisfiable, the full `200` when `Range` is absent, malformed, multi-range or its `If-Range` does not match the reply's `ETag`. `Reply::ignore_range()` models a server without resume; `Reply::cut_after(n)` drops the connection after `n` body bytes.
- `loudness`: pure-Rust ITU-R BS.1770-4 integrated loudness, EBU loudness range, sample peak and true peak. It is checked against ffmpeg `ebur128` to within 0.2 LU.
- `media`: WAV decode and stats, PNG non-trivial (pure Rust), and decoded-frame non-uniformity. ffmpeg is only needed to decode compressed audio and video, and its binary path is always passed in.
- `media` interval detectors (pure Rust, no ffmpeg): `silence_intervals` (ffmpeg `silencedetect`-style), `clipped_runs`, `black_intervals` and `freeze_intervals` over decoded RGB24 frames. Loudness intervals are not provided.
- `mock::MockServer::start_opts(MockOptions, handler)`: a chosen port, `431`/`413`/`501` request limits, a `503` connection cap, linger on close, `Reply::drop_connection()` (no response), a per-request `on_request` log hook and a `shutdown_handle()`. `MockServer::start_with` keeps its old behaviour (no limits). A standalone `serve` process that stops on stdin close is not provided here.
- `frametrace` (Windows PresentMon, caller-supplied path): `start`, `confirm_running`, `stop` returning `FrameStats` (p50/p95/p99, drops). Targets PresentMon 1.x flags; not wired to a CLI subcommand.
- `tart` (macOS clean-machine VMs through the `tart` CLI): `CleanVm::clone_from`, `run`, `ssh`, `copy_in`, `copy_out`, `destroy`. Not wired to a CLI subcommand and not written to evidence receipts.

The browser target reaches a local dev server only through `browser::allow_loopback_origin` / `BrowserTarget::launch_for_origins`. That allowance is scoped to one scheme, host and port.

Publication status is tracked in `INDEX.md`.

## Runtime budget

Generated from `runtime-budget.json`; edit that file, then run `node packages/release/runtime-budgets.mjs sync <crate-dir>`.

- Resident memory ceiling: 45.0 MiB.
- CPU ceiling (idle, steady state): 1%.
- Wake-ups ceiling: 1 per second.
- Disk operations ceiling: 1 operations per second.
- Required scale: 10,000 commands or more.
- Required hosts: macOS and Windows.
- Status exposure: `Sidecar::status()` in `src/engine.rs`; exposes resident memory, idle CPU, wake-ups, disk operations.
- Measured: win32/x64 (13th Gen Intel(R) Core(TM) i9-13900H), rightkit-qa 0.6.4 at 21bc142d718f, 10,000 commands (synthetic bench at the declared requiredScale (crates/rightkit-qa/benches/budget.rs)), synthetic, `rustright cargo test --profile release-iterate -p rightkit-qa --bench budget`, 2026-10-17, evidence b3f5d51148d1: resident memory 11.6 MiB, idle CPU 0.052%, wake-ups 1.565 per second, disk operations 0 operations per second.
- Measured: darwin/arm64 (Mac18,5), rightkit-qa 0.6.4 at 9ba23463a5d0, 10,000 commands (synthetic bench at the declared requiredScale (crates/rightkit-qa/benches/budget.rs)), synthetic, `rustright cargo test --profile release-iterate -p rightkit-qa --bench budget`, 2026-10-17, evidence a4f153ff71ec: resident memory 13.9 MiB, idle CPU 0%, wake-ups 0.033 per second, disk operations n/a (not measurable on this host).
- Measured: darwin/arm64 (Mac18,5), rightkit-qa 0.7.1 at fa003289a62c, 10,000 commands (one --stdio engine sidecar, 10000 echo commands, 30 s idle window (synthetic bench)), synthetic, `rustright cargo test -p rightkit-qa --profile dev --bench budget -- 10000 30`, 2026-10-19, evidence 613ff8b29e24: resident memory 14.3 MiB, idle CPU 0%, wake-ups 0.033 per second, disk operations n/a (not measurable on this host).

## Runtime budget status

Windows 0.7.1 is not yet measured, so the publish refusal for rightkit-qa stays deferred (`ci/runtime-budget-deferred.json`, rightkit#808).

## QA root limits

Homes live under `<tmp>/rightkit-qa/` (`/private/tmp/rightkit-qa` on macOS). Two limits are checked when a run starts, after the dead-home sweep.

- **Per-product cap** (`RIGHTKIT_QA_ROOT_CAP_BYTES`, default 4 GB, `0` disables). A run for app X is refused only when X's own homes hold more than the cap. A home belongs to the product named by the `app` in its `.rightkit-app.json` binding, else by the label in its directory name (`<app cut to 16 characters>-<suffix>`). Other products' homes never count, so another app's leftovers cannot block a run.
- **Root ceiling** (`RIGHTKIT_QA_ROOT_CEILING_BYTES`, default 32 GB, `0` disables). Every run is refused when all homes together exceed it, because the disk is at risk. The refusal names the largest homes with their product. The cap is checked first.

A refusal says which product's homes it counted, the total, the largest homes, and that `rightkit-qa clean` removes the homes of dead runs. It is a `storage::RootOverCap` (`kind`, `app`, `total_bytes`, `home_count`, `limit_bytes`, `largest`); `?` turns it into `rightkit_qa::Error`.

**Setting limits in code.** A test run under `rustright cargo` does not receive the environment variables, so set them on the harness: `Harness::new(..)?.with_root_cap_bytes(8_000_000_000).with_root_ceiling_bytes(0)` (`0` disables a limit), or `workspace::create_with_limits(.., storage::RootLimits::default().with_cap_bytes(..))`. A value set in code wins over the environment variable; a limit left unset falls back to the variable, then the default. The harness sweeps when it is built and checks its limits once, at the first scenario that runs (a skipped scenario does not check), so the setters take effect when chained after `new`. A refused scenario writes a failed evidence record, removes its own home and panics with the refusal.

**The sweep removes more.** `storage::clean_homes` (run at every start, and by `rightkit-qa clean`) removes a home that has no `.rightkit-home.json` owner marker (written before it existed, or missing a file) when all of these hold: it is a plain directory directly inside `rightkit-qa` (never a symlink, never outside it); its name is `<label>-<16 lowercase hex>` or `<label>-<6 letters or digits>` (the two runners' patterns); no pid its records name is alive (the `ownerPid` of the run record its binding points at, and the pid of a home marker that has no binding); and nothing in it, the directory included, was modified within `RIGHTKIT_QA_HOME_MAX_AGE_SECS` (default 2 hours). Not checked: which processes have the home as working directory or an open file (there is no process-table walk), and the run record's lease (a 24 hour timer, not evidence of a live process; it is what kept cancelled runs counted). An app that holds a home and writes nothing for two hours, or a recorded pid that is reused by an unrelated live process, is the residual risk: the first is removed, the second is kept. Homes with an owner marker keep the earlier rule (pid dead and run older than the window).

## Suite hooks: app-defined steps, setup and teardown

```rust
use rightkit_qa::suite::{run_suite, SuiteHooks, SuiteOptions};
let hooks = SuiteHooks::default()
    .setup(|ctx, _scenario| { ctx.vars.insert("mock_url".into(), "http://127.0.0.1:9".into()); Ok(()) })
    .step("mock_admin", |ctx, params| Ok(serde_json::json!({"url": ctx.vars["mock_url"], "action": params.get("action")})))
    .teardown(|_ctx, _scenario| Ok(()));
let report = run_suite(&cfg, &SuiteOptions { hooks, ..Default::default() })?;
```

A custom step's return value feeds `[[step.expect]]` and `save` like a built-in's. `util::hmac_sha256` and `util::secret_forms` (with base64 at all three stream alignments) are available to mocks and secret-absence steps.

## Scenario steps, the pool and the step plugin (ADR-0001 Wave 2)

**Engine steps.** `cli` is served by the scenario's persistent `--stdio` sidecar, one per distinct `env` set, started on first use; it is not a process per call. `lifecycle = "cold"` with exactly one `cold_reason` launches a cold process for that command instead (`startup`, `restart`, `recovery`, `role-change`, `store-lock`, `cli-entry`, `non-method`); `cold_reason` without `lifecycle = "cold"` is refused, and an undeclared cold launch makes the scenario `errored`. `cold_cli` is always cold and takes `cold_reason` (or `reason`). `restart` closes the `env` set's sidecar and opens a new one now; `kill` kills it and the next call recovers; both are counted as declared restarts. `parity` (`command` or `args`, `input`, `env`, `timeout_s`) runs one served method cold and in-session and fails on any difference in body, error class or exit code. A scenario that starts more engine processes than it declared (env sets + declared restarts + declared cold launches + store-lock reopens + its own `sidecar_start` sidecars) is `errored`, and so is one whose sidecar failed to start, died or went silent. Every `cli` call's whole stdout and stderr is written to `NN-cli.log` in the scenario's log directory; the evidence also holds `engine-starts.json` (the counts, per env set) and the sidecars' stderr files.

**Built-in steps** (every app gets them; an app plugin may not declare these kinds):

| Kind | What it does |
|---|---|
| `http` | One plain-HTTP request to a daemon's public listener or a loopback `port`: `method`, `path`, `headers`, `body` or `form`, `sign = { secret, header, prefix }` (HMAC-SHA256), `timeout_s`. Result `{ status, headers, body, json }`. |
| `engine_log` | Wait (`wait_s`) for an `event` line, with `fields`, in a JSON-lines log under the data dir; `forbid` substrings and `forbid_held` (every secret the scenario has read or made) must not appear. |
| `start_daemon`, `stop_daemon` | Run the engine as a long-lived listener (`command`, `args`, `env`, `env_remove`, `port_flag`, `ready_event`, `public_port`, `secret_files`, `hold_files`, `listen_timeout_s`), tracked by the scenario and stopped bounded (stdin closed, then killed if it will not exit). Sets `${<id>_url}`, `${<id>_port}`, `${<id>_pid}`. |
| `mock_admin` | One request to an `/__admin/` path of the scenario's mock (`id`, `method`, `path`, `body`). An app that registers a custom step of the same name through `SuiteHooks` still gets its own handler first. |
| `secret_absent` | Prove a `needle` (at least 12 characters) is in no file of the data and log directories, in no saved result named in `vars` and in no `cli` step log, in every encoding in `forms` (`raw`, `base64`, `url`, `hex`, `sha256`). `min_files` and `min_cli_logs` stop an empty scan from passing; a cut log fails the step. |

**The step plugin, protocol v1** (`plugin` module). An app adds its own step kinds with one persistent plugin process per scenario, started by the runner inside the scenario's tracker (so inside the job). JSON lines over its stdio, stdout the protocol channel and nothing else, stderr captured to `plugin.stderr.log`. The runner sends `hello` (the plugin answers with its `name`, `version` and `kinds`: lower-case letters, digits and `_`, none a built-in or a core kind), then `setup`, one `step` per app step (`kind`, `params` with `${...}` resolved, `vars`), `teardown` and `shutdown`. The plugin answers each request with `result { id, value, set_vars }` or `error { id, message }`. While a request is open it may send `spawn` requests (`start`, `write`, `close_stdin`, `read`, `pid`, `wait`, `kill`); the runner starts and tracks the child and answers `spawn_result`. The plugin may not start processes itself. A `verdict`, `status`, `ok` or `pass` field in any message is ignored: a step passes or fails by `result` versus `error` and the scenario's own `expect`. A plugin that crashes, hangs, answers out of order or breaks the protocol makes the step `errored` (the error text carries `[errored]`). Write one with `plugin::StepPlugin` and `plugin::serve_stdio`. A library caller names it in `SuiteOptions::plugin`; there is no `[plugin]` config key yet.

**The pool and `[host]`.** Scenarios run through a work queue, each in a world of its own: a data dir, home and temp dir, a port range, a control socket and token file, and an environment marker (`RIGHTKIT_QA_WORLD`), all under the run's home. There is no app-wide run lock. `[host]` in `rightkit-qa.toml` (unknown keys are refused): `workers` (pool size; absent, it is `min(cores, commit headroom / peak_mb)` capped by a per-OS start value, 2 on Windows and 4 on macOS), `peak_mb` (default 1024), `port_base` (default 41000) and `ports_per_world` (default 16). Port ranges are handed out per run, so two concurrent runs of one app on one host need different `port_base` values. macOS runs with UI scenarios stay serial unless `workers` is set, because they share one fixed QA app bundle.

**Tokens.** A scenario that uses a machine-wide resource declares it: `tokens = ["focus"]` in the scenario file, from `focus`, `audio`, `gui-session`, `clipboard`, `credentials`. The pool never runs two scenarios that name the same token at once; a scenario that names none takes no lock and never waits. An unknown or repeated token refuses the run when the file is loaded.

**Qualifying runs and the worker.** `rightkit-qa run --qualifying` (or `RIGHTKIT_QA_QUALIFYING=1`, or the library's `run_suite_qualifying`) is judged by the strict rule (only `passed` passes; the only tolerated skip is a scenario for another OS) and runs each scenario in a supervised worker: `rightkit-qa worker <world dir>`, the same executable, started by the runner and never by hand. The runner writes `scenario.json`, holds the Job Object (Windows, no breakaway) or process group (Unix) and the deadlines, records every process the scenario left behind before cleanup, and reads `outcome.json`. A worker that exits without an outcome, with a refused one, past a deadline or with a survivor is `errored`. A passing scenario with a survivor is `errored` in a worker even when `kill_orphans` is set. A worker cannot carry in-process `SuiteHooks`, so a qualifying run with hooks is refused: declare the app's steps in its plugin. Ordinary runs stay in this process.

**Windows process cleanup.** `process::run_owned` settles a finished or terminated command through its Job Object first (it lists the members, terminates the job in-process, and gives it two seconds to empty) and runs `taskkill` only for a member that survives that, or when no job exists. A command that left nothing behind spawns no helper at all. Survivors are recorded as orphans before they are stopped.

## End-to-end journeys

The proof of an app is a declared list of user journeys (`docs/E2E-TESTING-STANDARD.md`). This crate owns the manifest reader, the adapter helper and the receipt validator; the Node mirror lives in `@rightkit/qa`. `journeys run` is implemented (see "Running journeys"); `census` and `gate` are not.

**`journeys.toml`** (app root, `journeys::manifest`). `rightkit-qa journeys check [--root DIR]` validates it and `journeys-map.toml` (when present): unique immutable ids, known platforms (`macos`, `windows`, `linux`, `ios`), surface (`native-ui`, `web`, `engine`, `cli`, `installed`, `phone`), tier and runner, an optional `class` (`core` or `gate:<name>`), a `state` (`runnable`, the default, or `declared`: in the catalogue but not built, so no `entry`, never selected or required by a run, refused by `journeys run`, and not `release_critical`), entries that exist and stay inside the app root (a glob needs its fixed directory; required for a runnable journey), every `adapter` reference resolving, `data = "real"` refused, a `native-ui` journey declaring a built binary (an adapter with `artifacts`) and not building through vite, vitest or storybook, tombstone shape, and mapping journeys that exist. Unknown keys are errors. Exit 0 only when there is no issue.

**Adapter helper** (`journeys::adapter`, linked by the app's own test target). The runner sets `RIGHTKIT_JOURNEYS_PROTOCOL=1`, `RIGHTKIT_JOURNEYS_SELECTION` and `RIGHTKIT_JOURNEYS_RESULTS`.

```rust
use rightkit_qa::journeys::adapter::{journey_from_outcomes, Isolation, Reporter, Selection, StartInfo};
let sel = Selection::read()?;                 // zero selected journeys is an error
let mut rep = Reporter::from_env(&sel)?;      // the runner pre-creates the file empty
rep.start(StartInfo { adapter: "app-scenarios".into(), adapter_version: "1".into(),
    artifacts: vec![/* ArtifactDigest::of("engine", path)? */], isolation: Isolation::from_env()? })?;
for j in &sel.journeys {
    let outcomes = run_the_apps_scenarios(&j.entry);          // the app's own hooks, unchanged
    rep.journey(&journey_from_outcomes(&j.id, &outcomes))?;   // 1:1, never softened
}
rep.end()?;                                   // errors if a selected journey was not reported
```

The adapter exits 0 once the protocol is complete, whether or not journeys failed; the verdict comes from the records. `Isolation::from_env` only attests that `RIGHTKIT_QA_DATA_DIR` is set and absolute; the runner still checks the directory against the guard.

**Receipt** (`journeys::receipt`). `rightkit-qa journeys validate-receipt <receipt.json> [--tree <40-hex>] [--manifest <path>] [--results <file>] [--evidence-root <dir>] [--allow-dirty]` re-checks every rule of D5 and exits 0 only for an accepted pass. `--results` defaults to `results.jsonl` beside the receipt and `--evidence-root` to the receipt's directory. Without the results file, the manifest (`--manifest`, default the path the receipt records) or an evidence root the receipt is refused as incomplete (`results_unverified`), because those inputs cannot be re-checked. The adapter declaration also accepts `path` for `executable` and `artifacts`, and an optional `sources` list for carry-forward (the gate, not implemented, treats a missing list as stale); `manifest::change_hash` computes a tombstone `before_after_sha256` from canonical JSON of `{id, before, after}`. Problem codes: the D5 codes (`zero_executed`, `missing_result`, `duplicate_result`, `unselected_result`, `skipped`, `protocol_violation`, `stale_results`, `artifact_mismatch`, `artifact_not_from_build`, `source_mismatch`, `isolation`, `adapter_exit`) plus `journey_failed`, `empty_journey`, `schema`, `counts_mismatch`, `verdict_mismatch`, `receipt_results_mismatch`, `selection_invalid`, `no_launch`, `results_unverified`, `evidence_mismatch`, `dirty_tree` and `host_mismatch`. In code: `journeys::validate_receipt(&receipt, &ValidateOptions { .. })` returns a `Validation`; accept only when `passed()` is true.

## Running journeys (ADR-0001)

Decision record: `docs/design/ADR-0001-shared-e2e-runner.md` (rev 3). `docs/E2E-TESTING-STANDARD.md` section 8 maps its earlier decisions D1 to D11 to what ADR-0001 keeps and changes.

Wave 2 is implemented: the worker, the pool, the built-in steps, the step plugin and all five steps of `journeys run` (select, source identity, broker build and build record, launch, collect into a validated receipt). Anything still marked **planned** below is not in the code. Open items before the first app pilot are tracked in bogusyogi/rightkit#942. The `--build` and `--build-ui` flags of `rightkit-qa run` remain for non-qualifying runs only; qualifying runs refuse them.

### Build in the broker, run outside it

Compilation and execution are separate lanes that meet only through a build record.

- **Build lane (broker, compile only).** `rightkit-qa journeys run` builds through the broker, then launches and collects outside it; `--prepare-only` stops after the build record. The broker program (`rustright`, or the `rightkit` alias) is found on `PATH`, including `.cmd` shims on Windows, and the record stores the path actually run. The runner issues only `rustright|rustright cargo build`, `rustright cargo test --no-run --message-format=json`, or the declared frontend build. It writes a build record: binary paths, sha256 values computed by the runner, git tree, lockfile hashes, features, toolchain, the broker request id and an attested exit of 0. Binaries are copied into a run store that garbage collection does not touch.
- **Unit lane (broker, `cargo test`).** Pure logic and contracts only, with no process launches. The broker's per-invocation `cargo test` cap (`testRunCapMs`) exists but is off by default; per-repository rollout is RustRight ADR-0002 and Adrian's decision.
- **Runner lane (outside the broker).** `rightkit-qa run` never invokes cargo. It re-hashes every binary at launch, refuses any binary without the QA marker, and runs in the logged-in session. Qualifying runs refuse `--build`, `--build-ui` and `--kill-orphans`. Today `--build` and `--build-ui` still compile through `build_engine`.

### Worker contract (ruling D-g)

- In a qualifying run each scenario runs in its own worker (ruling D-a). The worker is the same `rightkit-qa` executable, run as `rightkit-qa worker <world dir>`. The contract types are in `worker.rs`, the runner side in `supervise.rs`, the worker side in `worker_main.rs` and `suite::run_spec`.
- The runner writes `scenario.json` into the world directory: the resolved scenario, the world and the tokens.
- The worker writes `outcome.json` and exits. It does not decide the verdict of the run.
- The runner holds the tokens, the Job Object (Windows, breakaway denied, so a breakaway spawn fails) or the process group (Unix), and the deadlines. A hard step or scenario deadline kills the whole tree and marks the scenario `errored`.
- Each worker gets a fresh sandbox: data, home, temp, ports and control socket.
- The step plugin (ruling D-b, protocol v1) is one persistent process per scenario, inside the job. It speaks JSON lines over stdio (`hello`, `setup`, `step`, `teardown`, `spawn`, `spawn_result`, `shutdown`). It may not spawn processes itself; a one-off child goes through a `spawn` request, so the runner starts and tracks it. Verdict fields in plugin messages are ignored. Journeys declare it with `runner = "scenario"`.

### Results: CheckStatus values (ruling D-f)

| Status | Wire value | Counts as a pass | State today |
|---|---|---|---|
| Passed | `passed` | yes | implemented |
| Failed | `failed` | no | implemented |
| Skipped | `skipped` | no | implemented; a skip is never a pass, and a platform the journey does not declare is not selected |
| Errored | `errored` | no | implemented (a plugin crash, an engine start overrun, a survivor, a worker that did not report) |
| Not run | `missing` | no | implemented; the name `missing` stays on the wire (ruling D-d) |

Only `passed` counts. There is no retry to green. Wrappers check `status != Passed`, not `status == Failed`. Until the runner lands, a wrapper fails on any status except `Passed` and except a `Skipped` for another platform (`suite.rs:420-447`; W0-B adds a typed skip kind). The Node mirror `packages/qa/src/evidence.ts` changes in the same release as the Rust enum.

### Budgets

Implemented in `budget.rs`: per-step budgets come from the journey's `[budget]`, and once a step kind has at least 20 samples on a host its budget becomes 2 times the p95, never below `MIN_ENFORCE_MS` (100 ms: a step that recorded 0 ms must not derive a 0 ms limit); overruns warn during the warn window and fail after it. The targets below are the starting values.

- **Warm** is runner time only, from the start of `rightkit-qa run` to the receipt, with a valid build record already present. **Cold** is warm plus the broker build from a warm cargo cache, including queue time. PostRight targets are warm under 1 minute and cold under 5 minutes, measured separately on the Mac and the Dell.
- Per-host budgets are warnings for about a week, then enforced at about 2 times the p95 per step kind.
- The unit-test cap is 600 s per invocation to start with, retuned to about 3 times the measured p95 per host after the first week.
- Reference measurement (postright `ca1839f`, per the Sage verdict on rev 2): PostRight serial on the Dell ran 211 passed and 1 skipped in 304 s, with 411 engine starts for 3,066 cli calls. One process per step had taken 4,323 s.
- Run store and evidence have a numeric size cap, set by the RightKit owner, with a cleanup after each run. Target directories outside the broker are a violation, not a capped resource.
- Journeys are selected from changed files through `journeys-map.toml`. A full run happens nightly and before release.

### Tokens, world marker and resources

- **World marker (D-c).** Every scenario process carries an environment world marker. On Unix, survivors are found by a same-user scan (macOS `KERN_PROCARGS2`, Linux `/proc/<pid>/environ`), by the process group and by descent from registered roots; on Windows the Job Object lists every member. Any survivor or unknown owner fails the scenario, and survivors are recorded before cleanup. Limits of the marker scan: macOS hides the environment of Apple platform binaries (`/bin/*`, `/usr/bin/*`) from a same-user reader, so an escaped Apple binary is invisible to it; Linux skips a process the kernel marks non-readable; a process that scrubs its environment is invisible to it. Those are caught only through the process group or descent from a registered root.
- **Runner-owned processes.** The engine `--stdio` sidecar and the step plugin are registered as runner-owned. A mid-scenario `assert_no_orphans` step does not count them while they are live, but still counts anything they left behind; teardown checks every process strictly. A live UI app, daemon or `spawn` child still fails a mid-scenario `assert_no_orphans`.
- **Run token (D-e).** The runner issues a per-run token. It is a user-only file in the world directory, and the embedded control server accepts orders only with it (`crates/rightkit-qa/src/embedded/mod.rs`). It stops accidental ad-hoc driving. It is not protection against a same-user process.
- **Resource tokens.** Shared machine state is declared, not assumed: `focus`, `audio`, `gui-session`, `clipboard` and `credentials`. A scenario that uses one declares it, and `journeys check` refuses undeclared use. `native.lock` is dropped. Under QA isolation an app must trip the guard (`Deny` or the memory store). Only scenarios that need the real OS credential store take the `credentials` token.
- **Launch rule (planned, bogusyogi/rightkit#942).** A process that carries the world marker and no run token counts as launched from inside `cargo test`, and the runner refuses it. The run token is injected today, but the check is not implemented yet. Bridge-run binaries (the Harness bridge, ADR item 8) carry both and are exempt only until their declared removal date.
- **Pool.** N = min(cores, free memory and commit divided by the measured peak per scenario). Starts at 2 on the Dell and 4 on the Mac until measured.

### Commands

| Command | State |
|---|---|
| `rightkit-qa journeys check`, `journeys validate-receipt` | implemented (see "End-to-end journeys") |
| `rightkit-qa journeys run [--prepare-only]` | implemented (qualifying; `--help` prints usage and runs nothing) |
| `rightkit-qa journeys census`, `gate` | planned |
| `rightkit-qa journeys new`, `record` | planned |
| `rightkit-qa worker <world dir>` | implemented (started by a qualifying run, never by hand) |
| explore mode | library only (`journeys::run::RunMode::Explore`): writes no receipt and records a TOML scenario; no CLI flag yet |
