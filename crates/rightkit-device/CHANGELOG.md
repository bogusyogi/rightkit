# Changelog

## 0.5.4

- `host_service::{PlatformDeviceStore, platform_device_store}` (feature `credentials`): the device id store of this platform, under the host's service and account names. Moved from HeardRight. Additive. (bogusyogi/heardright#349)

## 0.5.3

- F10 (bogusyogi/rightkit#2099): the compatibility re-export of the `rightkit-logs` bridges is removed at the next major, not "the next release" as its comment said; ScrapeRight repoints first (bogusyogi/scraperight#296). Comment only.
- F16a (audit R2 W2-06, bogusyogi/rightkit#2099): first-launch device id creation no longer overwrites a blank credential slot with a plain `set`. The blank entry is removed only while it is still that blank entry (`delete_if_equals`), and the id is added with the atomic `add_if_absent`, so two processes creating at once end with one id: the loser adopts the winner's. A store that cannot compare and delete in one step keeps the previous replace, under the creation lock.

## 0.5.2

- Added `host_service::{LazyDeviceService, SharedDeviceService, device_id_reported, UnsupportedDeviceStore}` for native host integration. Failed store construction is retried on next call; device identity still comes from `DeviceService` & host storage policy. Errors retain existing event names & messages; no device id is logged.
- Raised `rightkit-license` dependency floor to `0.3.3` for hosts adopting both releases.

## 0.5.1

- New `credentials::IdCodec` (`Raw` default, `JsonIdField`) and `CredentialStore::with_codec`: an app whose device id already sits in its credential item as `{"id":"<id>"}` reads and writes the same bytes under the same item. Existing callers are unchanged. The `credentials` feature now also pulls in `serde_json`.

## 0.5.0

- Fixed: a blank stored device id (empty or whitespace only) no longer fails `get_or_create` forever. `credentials::CredentialStore::get` returns `None` for it and `set_if_absent` replaces it (under the `DeviceService` creation lock); a non-blank id is never replaced and a control character is still an error.
- **Breaking:** removed `LicenseVault` (and `vault`, `LicenseState`, `LicenseStatus`, `VaultError`), `AuthorizationService`, `LicenseRecord`, `AuthorizationDenial`, `AuthorizationError`, `guard_paid_command`, `PaidCommandError` and the `LicenseRequirement` / `RevokedIds` re-exports: a second licence authority with no user in any RightKit crate, e2e-app, desktop-app-template or app repo (only docs and an ownership-rule regex mention the names). Licence checks live in `rightkit-license`. The `serde` dependency went with the vault.
- Moved: `LogHost`, `LogService`, `DiagnosticHost`, `DiagnosticService`, `HostOperation` and `HostOperationError` now live in `rightkit-logs`; they stay re-exported here for one release (`rustc` ignores `#[deprecated]` on a re-export, so the deprecation is this note). New dependency on `rightkit-logs` (no default features). Callers: Pulse and ScrapeRight; switch the import to `rightkit_logs`.

## 0.4.2 (unpublished)

- Fixed: `serde` is a dependency; `vault` (always compiled) derives `Serialize` from it and the crate did not compile at all (`unresolved import serde`). A `RevocationError` variant this crate does not know (`#[non_exhaustive]`) is refused as `Unlicensed(Invalid)` instead of failing to compile.
- **New: native licence vault (`vault::LicenseVault`, issue #858).** The signed licence token is verified and held in Rust and never returned to a webview. `install` verifies a token (signature, app, device id or its hash, time, lifecycle, revocation) before any write and leaves the stored token in place when a new one is refused. `status` returns `LicenseStatus` (state `active|missing|invalid|revoked`, tier, features, expiry, reason) with no token material. `require` returns the verified `Entitlement` to native callers only. `remove` deletes the stored token. Apps keep their own command names and wrappers.
- Apps that still hand the token to the webview (`secure_update_license_*`, `@rightkit/license` `StoredLicense`) must adopt the vault; the TypeScript contract change is owned by `@rightkit/license`.

## 0.4.1 (unpublished)


- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.
- **New (feature `license-client`): `impl rightkit_license::DeviceIdSource for DeviceService<CredentialStore>`** (C3-04). `device_id` is `get_or_create` (a failed store is an error, never a fresh id) and `device_id_hash` the lowercase hex SHA-256 the lease routes take, so an app no longer hand-writes the adapter.

## 0.4.0 — unpublished staging

- BREAKING: `credentials::CredentialStore::new(store: rightkit_credentials::Store, ..)` (`src/credentials.rs:25`, `Store` imported at `:4`) takes the `rightkit-credentials` 0.4 `Store`, which changes its identity from 0.3. The credentials dependency is 0.4.0 (`Cargo.toml:18`); published 0.3.1 pins `rightkit-credentials ^0.3.0`. Gated behind feature `credentials` (`src/lib.rs:10-11`).

## 0.3.1 — unpublished staging

- Fix: the `rightkit-license` floor is now `0.2.2`. 0.3.0 declared `0.2.0`, but `src/lib.rs` imports `RevokedIds` and `verify_token_any_device`, which first shipped in 0.2.2. A lock that holds 0.2.0 or 0.2.1 failed with E0432. Cause: the workspace path dependency and a newer lock satisfied the import, and `cargo package --locked` proves only the selected resolution, not the lowest version the manifest permits. No public API change.

## 0.3.0 — unpublished staging

- BREAKING (D23): `AuthorizationDenial` gains variants, so exhaustive matches outside the crate need a new arm; published as a minor bump, not a patch.

- Adds an optional atomic M11 credentials adapter.

Version dates are the dates of the version-bump commits. Publication dates are not recorded in git.

## 0.2.0 (2026-10-17)

Added:
- `device_id_hash(raw) -> String`: lowercase hex SHA-256 of the raw device id, the only form sent to lease, link and Pro-bridge endpoints (rightkit#609). Local FIPS 180-4 implementation, no new dependency; tests use the FIPS vectors.

## 0.1.3

Renamed from rightkit-tauri; 0.1.2 remains published under the old name.

Added:
- `AuthorizationService::authorize_with_clock` is public (M13-O2): hosts pass a trusted clock (for example `AntiRollbackClock::trusted_now`) instead of the wall clock. `authorize` is unchanged. Tests: valid time, time past `exp`, time before `iat`, and clock failure all deny or pass as expected. Not compiled locally; verification is the CI run.

Fixed:
- Device-ID creation is now create-only across processes: `DeviceService::with_lock_file` serializes creators with an exclusive file lock, and `SecureStore::set_if_absent` (default check-then-set; override with an atomic primitive) makes a losing creator adopt the winner's ID. `DeviceService::new` and existing stores are unchanged.

- Requires `rightkit-logs` 0.2.2 (tracing feature release); no API change.

### Earlier unreleased notes

Changed:
- Ownership declaration gains fingerprints for declaration-only capabilities, at the advise tier (`bbd385ed`). `rightkit-ownership.json` only; crate code is unchanged.
- Repository URL moves to `https://github.com/bogusyogi/rightkit` (`9f3ec2d4`). Metadata only.

## 0.1.2 — 2026-10-09

Breaking:
- Minimum supported Rust version is raised from 1.81 to 1.98.0 (`343654bf`).

Changed:
- `getrandom` moves from `=0.2.17` to `0.3`. Device IDs call `getrandom::fill` in place of `getrandom::getrandom`. The ID format is unchanged (`ca41ba38`).
- The `rightkit-license` dependency changes from an exact pin (`=0.1.3`) to a caret requirement (`0.1.3`) (`ee6ec860`).
- Added the ownership declaration `rightkit-ownership.json`, which is declaration-only (`7acf96a8`).
- README documents the public surface, the lack of Cargo features, platform support, and a non-compiled example. It states that the crate has no direct `tauri` dependency (`30e300e4`, `ca41ba38`).

## 0.1.1 — 2026-07-17

Breaking:
- `MutationHook::after_set` and `MutationHook::after_delete` no longer return `Result` (`edb1f415`). Storage has already committed when they run, so they are infallible. Implementors must drop the `Result` return.
- `SecureService::get`, `set`, and `delete` return `StorageError` (fields `operation` and `message`) in place of `String` (`edb1f415`).
- `get_or_create_device` is removed (`edb1f415`). Use `DeviceService::new(store).get_or_create()`. The app no longer supplies a fallback value. The crate generates the device ID (`0367b76f`).
- `LicenseRecord::device_id` is removed. Only `signed_token` remains (`edb1f415`).
- `verified_entitlement` and `VerificationError` are removed (`edb1f415`). Use `AuthorizationService::authorize`, which returns `AuthorizationError`.
- `AuthorizationService::authorize` takes no time argument. The crate reads the clock itself (`affcd514`). Within this window, `edb1f415` had a `now_unix: i64` parameter, which `affcd514` removed. The version-0.1.0 `verified_entitlement` took `now_unix`, so the parameter has no direct replacement.

Added:
- `DeviceService<S>` with `new`, `get`, and `get_or_create`. A creation lock makes read, create, and write atomic per instance. A poisoned lock fails closed with `StorageOperation::DeviceLock` (`edb1f415`, `fb64d221`).
- Device IDs are 128-bit random values in the RFC 4122 version-4 layout, from `getrandom` (`0367b76f`). An RNG failure maps to `StorageOperation::GenerateDeviceId` (`63bb9fa5`).
- `StorageOperation` and `StorageError` (`edb1f415`).
- `AuthorizationService`, `AuthorizationDenial` (missing license, missing token, missing device, invalid token, unmet requirement), `AuthorizationError`, `PaidCommandError`, and `guard_paid_command` (`edb1f415`, `affcd514`).
- `LicenseRequirement`, re-exported from `rightkit-license` (`affcd514`). `edb1f415` had a local enum, which `affcd514` replaced.
- `LogHost` and `LogService`, `DiagnosticHost` and `DiagnosticService`, `HostOperation`, and `HostOperationError`. Each host error names the operation that failed (`edb1f415`).
- Tests: fail-closed device creation with RNG and poisoned-lock failures (`fb64d221`, `63bb9fa5`), and a private clock seam for deterministic expiry tests (`affcd514`).
- `LICENSE-MIT` and `LICENSE-APACHE` are bundled and listed in `include` (`affcd514`).

Changed:
- The `rightkit-license` pin moves from `=0.1.1` to `=0.1.2` (`31490a97`) and then to `=0.1.3` (`27b96e6e`).

Fixed:
- Device creation is atomic per `DeviceService`. Concurrent callers serialize on one lock and share one stored ID (`edb1f415`). Version 0.1.0's `get_or_create_device` had no lock, so concurrent callers could each see no device and each write one.
- Through the `rightkit-license` pin, malformed requirements and entitlement tiers now fail closed. That fix is published as `rightkit-license` 0.1.2 (`31490a97`).

## 0.1.0 — 2026-07-14

Added:
- Initial crate (`32784006`). `SecureStore` and `MutationHook` traits, `NoopHook`, and `SecureService`, which runs the hook after the store succeeds. `get_or_create_device` seeds a device ID from a caller-supplied fallback. `LicenseRecord` and `VerificationError`. `verified_entitlement` verifies a signed token through `rightkit-license` and fails closed on a missing token.
- The README marks the crate as internal during Phase 3, to be published only after all five core apps pass the shared native contract (`32784006`).
