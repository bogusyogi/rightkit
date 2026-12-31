# Changelog

## 0.3.7

- Documentation: journeys use a separate test profile that the test host passes in (OD-54). No code change.

## 0.3.6
- Additive, moved from a host, not compiled: `SettledAppRoot`, the one app root of a process (run-mode decision, suite kept alive, one root or error for every caller).

## 0.3.5
- Additive: `CachedAppRoot::resolve_below`, for a host that resolves from `%LOCALAPPDATA%` alone. Not compiled.
- Additive, moved from a host: `helper::CachedHelper`. Not compiled or run.
- Moved from a host, written, not compiled: `CachedAppRoot`.
- Add `process::{Identity, ProcessIdentity}`: the set-once identity of one copy of an app, the service and credential namespace names derived from it, and its mode, suite and private data folders. `data_dir` refuses an app folder that is a link, belongs to someone else, or has a sibling whose name differs only in case.
## 0.3.4 — 2026-12-22
- Add `AppRoot::lock_writer_within(wait)`: takes the writer lock, waiting a bounded time for another holder.

## 0.3.3 — 2026-12-22

- A migration stopped mid-copy no longer leaves its temporary file behind for good: the state file names the file being written, and the next run removes that one and no other. Temporary files left by earlier versions are not removed.
- New `AppRoot::remove_stopped_copy(src)`: removes that file under the writer lock without running the migration, so free space can be measured first.
- Satisfy Rust 1.100.1 `clippy::needless_bool` in `same_link_target` (#2382).

## 0.3.2 — 2026-12-22

- Add `AppRoot::migrate_at_launch` for an app's startup: a finished migration is recognised without the writer lock, a root that already holds the app's store is left alone, a launch waits for another launch that is migrating, and an interrupted copy is removed and made again. The state file records what the destination held before the copy (`destination_before`), so only copied entries are ever removed. `migrate_from` and `migrate_from_with` are unchanged.

## 0.3.0

- Update the filesystem re-exports to `rightkit-fs` 0.5.0. Callers of `app_dirs::AppId::new` supply `Some(SUITE_DIR_NAME)` for a suite-nested layout or `None` for a flat layout. Existing suite and app root layouts are preserved.

## 0.2.1

- Add `injected_root::AppDataRoot` for hosts that inject a resolved root at startup & use a per-process temp root before injection.

## 0.2.0

- Removed `valid_service_name` and `MAX_SERVICE_NAME_LEN`: they are `rightkit-daemon`'s and this crate never used them. The crate is unpublished, so no deprecated copy is kept.
- `mode::AppId` carries the layout an app really has, additively: `without_org()` (flat `<per-user local folder>/<dir_name>`, the folder `rightkit_fs::app_dirs::AppDirs::local` gives), `with_legacy_names(..)` (an existing legacy folder is used when the current one is missing), and `with_dev_dir(..)` plus `dev_variant()` (the dev or QA folder, chosen at compile time). `mode::roots` resolves a flat app through `rightkit-fs` `app_dirs`, so HeardRight's installed `<Local AppData>\HeardRightNext` and `~/Library/Application Support/HeardRightNext` come from here; an organisation-layout app resolves to the same `<Orthic Labs>/<dir_name>` as before. `ModeInput` gains the provided methods `app_dirs` and `is_dir` so tests inject the base folders of any OS.
- `AppRoot::for_app(&AppRoots)`: the app root for whatever folder `mode::roots` resolved, with the same name check, case-conflict check, private directory, writer lock, containment and cutover as `AppRoot::new`.
- Docs: corrected what the Windows per-user folder resolution of `rightkit_fs::app_dirs` reads (the `User Shell Folders` value expanded against the account's environment block, not the process environment, and not `SHGetKnownFolderPath` for Local AppData), and what unifying it with the suite base would need. No base folder changed.
- `app_dirs` is documented as the public entry for the per-user folders. Its code stays in `rightkit-fs`: moving it here would make `rightkit-fs` depend on this crate (a cycle).

## 0.1.0 (unpublished)

- New crate. Run mode, the suite root, app roots and root cutover moved here from `rightkit-daemon` 0.7.0 with `git mv` (`mode.rs`, `suite.rs`, `app_root.rs`, `root_cutover.rs`; 4,643 lines), with the exclusive lock file they share with the daemon's host election (`LockedFile`, `try_lock_exclusive`, from `discovery.rs`, now the public `lock` module). The 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/reports/family-foundation-runtime.md, rightkit-daemon section) found this path and run-mode policy in the local-service crate, linked by ViewRight and ScrapeRight only for `mode`, `AppRoot` and `Suite` and by `rightkit-models` only for `Suite::resolve`; its action: "Move mode/Suite/AppRoot/root_cutover to one roots crate (or rightkit-fs) and make daemon, models and qa depend on that."
- Why a crate and not `rightkit-fs`: the moved code needs the `windows` crate (reparse tags in the app-root migration) and `getrandom` (the cutover id), which `rightkit-fs` does not depend on, and it builds on the `rightkit-fs` `fs` and `transaction` layers; it is app policy (the `Orthic Labs` suite, run mode, migration and cutover protocols), not a filesystem primitive.
- Paths: `rightkit_daemon::mode` is `rightkit_roots::mode`; `rightkit_daemon::{Suite, SuiteError, AppRoot, AppRootError, RootCutover, CutoverParticipant, ...}` are `rightkit_roots::{...}` with the same names. `rightkit-daemon` 0.8.0 re-exports all of them under the old paths for one release; they are the same types.
- Newly public, because `rightkit-daemon` uses them from outside the crate: `make_private_dir`, `passwd_home_dir` (macOS and Linux), `lock::{LockedFile, try_lock_exclusive}`. They were crate-private in rightkit-daemon.
- Re-exported from `rightkit-fs`, beside `Suite` and `AppRoot`: `app_dirs` and `StateDir`, the two other root implementations. They are not merged; the README ("Three root implementations") lists where they overlap.
- No behaviour change: every root an existing install resolves (HeardRight's, ViewRight's) resolves to the same path.
