# Changelog

## 0.5.20

- `protected_key::fingerprint`: whether a Mac has a fingerprint to ask for, has none, or cannot ask now. Never prompts.

## 0.5.19
- macOS: added `macos::set_group_secret`, `macos::delete_group_secret`, and `macos::GroupPresence` for writing and deleting non-synchronizable, presence-gated items in the Data Protection Keychain under a shared `keychain-access-groups` group (matching `RightKitRootKeyStore` for macOS AutoFill extension root-key sync).

## 0.5.18
- Fix: on macOS, memory could build up on long-lived threads that checked or asked for user verification (Touch ID). Each call and the reply now drain their own autorelease pool. Not compiled.
- `card_provider`: `reconcile` closes the card before it answers and reads the charges again, so a late charge is not released and an overcharged card is closed. Closed orders no longer count towards `MAX_TRACKED_ORDERS`.
- `card_provider`: after `Settled { card_deactivated: false }` the card can still be closed with `close_card`; it answered `UnknownOrder`.
- `vault_request`: a takeover that expires or is terminated advances the agent's fence, as a hand-back does. Ending one takeover can no longer remove a newer one that started meanwhile.
- The crate's own base64 encoder is gone; it uses `rightkit-crypto`, which is now a dependency of every build.
- macOS: `set_isolated` and `access_admits_only_self` no longer reject the "any application" entries that Apple puts on a new item for encrypting and for its integrity record, which by reading of the code and of Apple's published source refused and deleted every new isolated slot (bogusyogi/rightkit#884). Decrypt, export, any, change-access and unknown authorizations are checked as before. A partition list that also names `unsigned:` programs is refused. Another program of the same team can still replace a stored value; only reading is limited to the creator. Untested: not compiled, and no run against a real keychain. A test on a temporary keychain file is not written, because `SecKeychainCreate` saves the new keychain into the user's search list.

## 0.5.17
- Windows: a second Windows Hello question or prompt (`protected_key`, `os_auth`) no longer ends the process with an access violation. The multithreaded apartment now stays open once used, so the cached class factories stay valid.

## 0.5.16

- `Config::read_only()` and `Store::is_read_only()`: a store that refuses `set`, `add_if_absent`, `delete`, `delete_if_equals`, `set_isolated`, slot and key-slot writes and every rotation step with the new `Error::ReadOnly { op }`, before the OS store or the rotation lock is touched. Reads are unchanged, and a read that would have to create a key is refused. `migrate_between` reports a read-only destination as `refused` and keeps a read-only source (`retained`); `migrate_legacy_namespaces` does nothing and writes no marker. Stores are writable unless asked otherwise. Code that matches every `Error` variant needs an arm for the new one.

## 0.5.15

- New module `database_key` (moved from HeardRight, heardright#349): `DatabaseKey` binds the one key slot of an application's encrypted database and answers `state`, `get_or_create`, `mint` and, with `db-adapter`, `key_store`. The app gives its names, lock folder and waits in `DatabaseKeySpec`.
- `keyring_store(service)`: a store with the keyring crate's layout, interactive and refused under a guard.
- `create_rotation_lock_dir` now makes the directory private (`0700`) on Unix, also when it already exists. Before, the rotation lock refused a directory made under a usual umask.
- Additive.

## 0.5.14
- `vault_request::Vault` (additive; Prana VLT-2, R4 `05` and `14`): the decision core of the vault process. `handle_bytes(Option<&CallerBinding>, bytes, now_ms)` answers only a caller the transport authenticated (anything else gets one uniform `NotPermitted` and nothing is parsed), and `handle` runs `VaultRequest::check` (every protected kind is refused while `VaultConfig::protected_kinds_enabled`, default `false`, is off), `check_binding`, a once-only `ReplayLedger` (owner, agent and request id), and refuses every request while a takeover runs for that agent. The vault's own record (`EntryDirectory` returning a `VaultEntry`, which has no field for a value) must agree on owner, agent, kind and action and be neither revoked nor expired; a miss answers `NotPermitted`. A sign-in or field fill needs the page, the form action and any frame to sit inside the entry's sites; a card fill needs the page to be the approved merchant, the form action and frame inside the merchant or the card's listed processors, the limit not above the card's own ceiling, and a `SpendAuthority` verdict; an attach needs the call's destination inside the entry's sites, issues a one-use `AttachLease` (1 to 300 seconds) that `redeem_lease` hands only to the same owner, agent and task, before expiry and for a destination inside the one named, and allows `EphemeralScoped` only for a provider-scoped entry whose policy record matches. A protected input session opens only when the host's `Actuator` reports every `REQUIRED_EXCLUSIONS` channel excluded; `finish_input`, `abandon_input` and `sweep` end it and call `discard_protected_input` for any session that ended without a submission. A takeover runs the `TakeoverSession` table: the model sees `takeover_view` only, `takeover_quiesced` needs the full worker acknowledgement, and `takeover_hand_back` needs the full return check and returns the new fence. The effect side is the `Actuator` trait (the only code that reads a stored value); it answers counts, units or an `ActuationFailure`, never a value.
- `Store::sealed_service_key(name)` (Linux; other systems answer `Unavailable`): reads a key the service manager sealed (`CREDENTIALS_DIRECTORY`, systemd `LoadCredentialEncrypted=` or `ImportCredential=`) for a headless host with no Secret Service. Refuses a directory or file that is a link, not the current user's, open to group or others, swapped between check and open, or not 32 to 4096 bytes; no fallback, nothing written. The vault process alone holds the variable, so an agent's shell cannot read the key.
- Added card_provider: a card provider seam behind the vault. It issues a one-time or agent-only card only after a verified spend approval and a mandate reservation. It is switched off by default and has no field for a card number.
- Nothing is switched on: the protected kinds stay off until the vault passes its journeys. Written, not compiled, not run.

## 0.5.13
- `vault_request` (additive; Prana VLT-1, R4 `05` and `14`): the typed contract of the vault, shapes and pure rules only, no I/O, no new dependency and no feature. `VaultRequest` (owner, agent, task, attempt, policy epoch, issue and expiry, at most 15 minutes) carries one `VaultOperation`: `SignIn`, `FillField`, `FillCard`, `AttachCredential`, `ProtectedInput` or `Takeover`. A request names a credential by an opaque `VaultHandle` (id, kind, label, the one action it is for) and has no field that can hold a secret value; the answer, `VaultResponse` and `VaultOutcome`, carries a status, a character count, a receipt id or a masked label, never a value. `VaultRequest::check(now, protected_kinds_enabled)` refuses every request while the switch is off, `check_binding` compares the request with the `CallerBinding` the vault authenticated (a stale policy epoch is its own error), and `from_json` reads a bounded request and validates it; errors name a field or a position, never a value.
- `Destination`: an exact HTTPS origin plus a path prefix, validated on construction and on deserialisation (lowercase DNS name of two labels or more, no wildcard, no IP form including `0x` numbers, no `local` or `internal` style name, no percent-encoding, query, backslash, empty or dot segment); `matches` compares origin and path at a segment boundary and fails closed on an encoded or dotted candidate. `PageBinding` binds a fill to the page, the approved frame, the form's destination and the navigation revision.
- `PaymentMethodRef` is not an approval to spend: `FillCard` needs a `SpendBinding` (approval id, approval digest, the approved merchant's origin, a limit in the card's currency not above the card's own ceiling), and the checkout page must be that merchant. Labels are refused when they hold a run of twelve digits or more.
- `CallTarget` (`Git`, `Api`, `Cli`) names the destination, operation and digests of one call; a push needs exact refs, the expected remote ref and the approved diff digest and a remote that names a repository path. No header, query, redirect or auth-scheme field exists, so the caller cannot choose how the credential is sent. `Delivery::Injected` is the default; `EphemeralScoped` needs a named policy. Life is 1 to 300 seconds.
- `ProtectedInputSession` (a protected input opens only when screen, audio, keystrokes, clipboard, DOM, accessibility, tracing and model transcript are all excluded; an abandoned, expired or cancelled one reports `must_discard_input`), `TakeoverSession` (the R4 `05` state table, one controller, no model view outside `AgentControl`, a full browser-worker acknowledgement to reach `HumanControl`, a lost connection stays paused, a passed return check and a new fence to come back), `PlacementRecord` (official interface, managed browser, enrolled desktop; no route change while an effect is pending; after `ACCESS_RESTRICTED` only the person's own desktop) and `AgentProfileId` (`agent.<id>` profile name, lowercase ids, one profile and one key per agent).
- Nothing here switches anything on: the types are inert until the vault (VLT-2) uses them, and the protected kinds stay off until it passes. Written, not compiled, not run.

## 0.5.12
- `secure_prompt::ask_locked(target, caption, message, fixed_name) -> Result<Option<Entered>, String>` (additive; Pulse issue #650): `ask` with the visible box filled with `fixed_name` and locked, so the owner is not asked to type a meaningless word there. Windows: the same `CredUIPromptForCredentialsW` call with `CREDUI_FLAGS_KEEP_USERNAME` (`0x100000`, `1048576` in the `windows` crate) added to the flags, which `wincred.h` documents as "don't allow the user to change the supplied username", and the name copied into the user buffer first; an empty name, one with a control character, or one over 513 UTF-16 units is an `Err` before the dialog opens. Other systems answer the same unsupported error as `ask`. `ask` is unchanged. Written, not compiled, not run.
- `handoff::write_frame(&Message, &Limits) -> Result<Zeroizing<Vec<u8>>>`, `read_frame(&[u8], &Limits) -> Result<Message>`, `receive_delivery_frame` and `receive_snapshot_delivery_frame` (additive; Pulse issue #664): the binary frame of `write_message` held in memory in a zeroizing buffer, for a carrier that moves bytes, so a hand-off need not pass through a `String` or a JSON value whose buffers cannot be wiped. `read_frame` refuses trailing bytes and a cut-short frame as `read_hex` does. The hex functions are unchanged and already return `Zeroizing<String>`. Written, not compiled.

## 0.5.11
- macOS, additive (GATE-CONTRACT #1552, for the `rightkit-qa` snapshot store): `Store::access_admits_only_self(account, team_id) -> Result<macos::AccessProof>` reads an item's access object (`SecKeychainItemCopyAccess`, `SecAccessCopyACLList`, `SecACLCopyAuthorizations`, `SecACLCopyContents`) and answers `SelfOnly` only when every entry that can read the secret trusts exactly one application, which the running executable satisfies, no entry trusts "any application", an entry that can change the access trusts no other application, and the partition list (if the item has one) names only `team_id`; `Absent`, `Foreign(reason)` otherwise; an access object that cannot be read is an `Err`. `Store::set_isolated(account, secret, team_id)` creates the item with an explicit access that trusts only the running process (`SecTrustedApplicationCreateFromPath(NULL)`, `SecAccessCreate`, `SecKeychainItemCreateFromContent`), on the same pinned default keychain and under the same exclusion as `Store::put`, reads the new item back and deletes it if the proof fails; an existing item is updated in place only when proven self-only and otherwise refused untouched. `Backend` gains the matching macOS-only provided methods (default `Unavailable`). Nothing else changes. Written, not compiled, not run on a Mac.

## 0.5.10
- Add `key_slot::SharedKeySlot` (a `static` cell that binds a `KeySlot` once and retries after a failed bind), `Store::get_text`, `Secret::to_text` and `create_rotation_lock_dir`. Additive.

## 0.5.9

- `protected_key::hello_supported() -> bool` (feature `protected-key`): the Windows Hello support probe (`KeyCredentialManager::IsSupportedAsync` on a bounded worker thread), `false` on a failed query and on every other platform. Lets Pulse drop its last direct `windows::Security::Credentials` use. Written, not compiled.
- Additive, feature `protected-key` (#410): `ProtectedKey::existing(credential)` opens a key an app enrolled under its own credential name, without the namespace prefix (Pulse's Windows Hello key `pulse-owner-v1`), and `protected_key::rsa_pkcs1_from_spki` turns the `SubjectPublicKeyInfo` that a Windows Hello `PublicKey::bytes` holds into the PKCS#1 `RSAPublicKey` Pulse derived its key id from. Signing is already the same RSASSA-PKCS1-v1_5 SHA-256 Hello signature over the caller's bytes. Written, not compiled, not run against Hello;.

## 0.5.8

- `exec` & `status` accept `--windows-target` so callers can address existing Credential Manager entries with the original target naming and encoding. The default slash format is unchanged.

## 0.5.7

- Add `key_slot` for bounded credential-slot access, atomic minting and rotation, and process shutdown. Verified handles share mutation coordination and keep cached values scoped to their own binding.

## 0.5.6

- Added `slots`: explicit app-owned credential slots, per-read interaction policy,
  distinct missing/refused/inaccessible outcomes & one optional read retry.
- Added `SlotStore::clear_many` / `clear_all`: attempt remaining declared slots
  after deletion failures & return every per-slot outcome. Deletion preserves OS
  authorization & guards without imposing licence entitlement checks.

## 0.5.5

- `secure_prompt::set_unsupported_message`: the host sets the error `secure_prompt::ask` returns on a system with no native prompt (default unchanged).

## 0.5.4

- Apple helper: a broken pipe on the request write is no longer the reported failure. A helper that exits before reading its request (killed at launch, a loader failure) is now reported by what it left behind: `HelperFailure::NoOutput` with its stderr, or its reply if it wrote one. Other write errors are unchanged (#1572).

## 0.5.3

- New: `apple_helper::SPAWN_FAILED_PREFIX`, the fixed start (`cannot start helper: `) of the `Error::Helper` text for a helper that could not be spawned, so a caller can tell that case from the rest. The text itself is unchanged.
- New: `apple_helper::HelperFailure` (`#[non_exhaustive]`: `Spawn { detail, kind }`, `NoOutput { stderr }`, `Unparseable { error, line }`, `TimedOut { secs, stderr }`, `Reported { detail }`) and `AppleHelper::last_failure()`, the raw facts of the most recent failed call (the full OS error text of a failed spawn, the helper's stderr, the unparseable line, the helper's `error` or else `detail` text), for a caller that words the condition itself. `Error` and every `Display` text are unchanged and no variant was added, so this is semver-compatible; a clone of the client starts with an empty record. The helper's stderr is now read on a third thread (up to 1 MiB kept) instead of being discarded. The text is the helper's own output and can be sensitive: a `read` reply is never kept as `line`, and `Debug` omits the text.

## 0.5.2

- Changed: the bundled-helper path resolvers and the code-signature check now live in `rightkit-child-process` (`resolve_bundled`, `resolve_bundled_login_item`, `verify_team_signature`); `apple_helper` calls them, with the same checks and the same error text. New dependency on `rightkit-child-process`. No behaviour change.

- Fixed (rightkit#1572): a text secret over 1,200 bytes could not be stored in a `WindowsTarget::KeyringCompat` namespace on Windows. Chunking wrote a binary manifest (with a random generation) and cut chunks at byte 1,200, and the namespace's UTF-16 codec refused both with `Error::NotUtf8` (the manifest in about 255 of 256 writes; a chunk whenever byte 1,200 fell inside a character). Text of 1,201 to 1,280 UTF-16 units, which fitted one item before chunking existed, failed too. Now, in a keyring-compatible namespace: text up to 1,280 UTF-16 units (the 2,560-byte blob limit, the `keyring` crate's own limit; exported as `CHUNK_KEYRING_INLINE_UNITS`) is one inline item exactly as `keyring` stores it; longer text is cut on character boundaries into chunks of at most 1,280 units behind the ASCII manifest `RKCHUNK2 <generation> <count> <total bytes>`, so every stored blob is text. Chunk accounts are unchanged.
- Compatibility: every item stored before is read byte for byte: inline items of any size, and the binary manifest with its 1,200-byte chunks (still read in every namespace, still written outside keyring-compatible ones, where nothing changes). A version before this one reads a text-chunked item as its manifest text; such a secret could not be stored at all before. In a keyring-compatible namespace an inline item that begins with `RKCHUNK2` and is not that manifest reads as an error, as one beginning with `RKCHUNK1` already did; a secret written through this crate that begins with either marker is chunked and round-trips. A secret that is not text is still `Error::NotUtf8` there.

## 0.5.1

- Publishes the source changes made since 0.5.0 was published under the same version number (src/handoff.rs).

## 0.5.0 (unpublished)

- Removed (breaking, rightkit#1505): the `settings-probe` feature and the optional `rightkit-app-settings` dependency. RightKit is one Cargo workspace with one lock (GATE-CONTRACT GC-T24), and cargo refuses a dependency circle even through an optional dependency (credentials, app-settings, daemon, oauth). The `SecretProbe` presence adapter for `Store` moved to `rightkit-app-settings` 0.3.4 behind its `credentials-probe` feature; enable that feature there instead.

## 0.4.6 (unpublished)

- Removed: the `isolated-test-keychain` feature, `macos::IsolatedKeychain`, `KeychainBackend::open_isolated_file`, the CLI's `--isolated-keychain` and `--keychain-password`, and `tests/e2e.rs` (it only drove the throwaway keychain). An explicit keychain file is read and delete only in every build. Adrian, 2026-11-03: "My decision was no unit tests. Only e2e." and "dev mode, is mine. im the fucking owner, my data. no dummy data, no fucking made up shit. real data. snapshot and restore." Caller to fix: `ci/gate.config.json` still passes the feature to the crate's test run.
- Removed (breaking, rightkit#1437): the `memory-backend` feature, `MemoryBackend`, `os_auth::ScriptedAuthenticator` and `GuardMode::Memory`. A tripped guard is always `GuardMode::Deny`; `Config::new` defaults to it. In every build since 0.4.4 `Memory` already resolved to `Deny` unless a dependent enabled `memory-backend`, so a dependent that named `GuardMode::Memory` (rightkit-media-gen `host::keychain`) must change to `GuardMode::Deny` or drop the call, and one that enabled `memory-backend` must drop it.
- Why: Adrian, 2026-11-03: "dev mode, is mine. im the fucking owner, my data. no dummy data, no fucking made up shit. real data. snapshot and restore." QA reads and restores the real OS store items through `Store` (rightkit-qa 0.10.3 `snapshot`), and no in-memory stand-in exists to run a journey against.

- Added (rightkit#1126): `ChunkedBackend` (exported, with `CHUNK_INLINE_MAX`) wraps any `Backend` and stores a secret over 1,200 bytes as generation-tagged chunk items behind a manifest committed last; a smaller secret is stored exactly as before. `system_backend()` on Windows is now the chunked Credential Manager, so a secret above the 2,560-byte blob limit (an OAuth access plus refresh token) stores through `Store` unchanged. A missing or short chunk is an error, never "absent". Items written by earlier versions stay readable. Chunk accounts are `<account>.rkchunk.<generation>.<index>`.
- Added (rightkit#1071): text form of the hand-off frame in `handoff`: `write_hex` (one pre-sized zeroizing buffer, lowercase hex), `read_hex`, `receive_delivery_hex`, `receive_snapshot_delivery_hex` and `expect_ack_hex`. Odd length and non-hex bytes are `HandoffError::Malformed` (no byte of the text), a frame cut short is `Truncated`, bytes after the frame are `TrailingBytes`, and every decoded scratch is zeroized on every path. The text is exactly the binary frame, two characters per byte.
- Added (rightkit#749): `apple_helper::resolve_bundled_trusted(name, HelperTrust)` resolves a bundled helper and verifies its Developer ID team now; the returned client verifies again before every spawn.
- Added (rightkit#964, #944, #410), feature `protected-key`: `protected_key::ProtectedKey` (create, `public_key`, `sign`, `seal`, `unseal`, `delete`). macOS: a Secure Enclave P-256 key with `biometryCurrentSet` (or the weaker explicit `userPresence`) plus `privateKeyUsage`, ECDSA P-256 SHA-256 signatures, ECIES wrapping; a public-key marker item lets a key lost to a changed enrolment be reported as `Invalidated`. Windows: a Hello key credential, RSA PKCS#1 v1.5 SHA-256 signatures, and a wrapping key that is the HKDF of the signature over a fixed per-key challenge (nothing stored). Typed `ProtectedKeyError` (`Unsupported`, `NotEnrolled`, `Denied`, `Cancelled`, `Invalidated`, `Missing`, ...); every other platform is `Unsupported`; a plaintext key reaches the caller only after the OS operation. Also `seal_with_pin` / `unseal_with_pin` (PBKDF2-HMAC-SHA256, 600,000 iterations, AES-256-GCM) and `seal_with_store` / `unseal_with_store` (an AES-256-GCM key kept in the OS credential store). Needs a signed macOS app with the `keychain-access-groups` entitlement; verification is a device run on both OSes. Not compiled here.
- Decided (rightkit#859): no file-backed store. Adrian's decision D4: no credentials sit in files; the OS keychain and Credential Manager only. A headless Linux service user without a Secret Service session gets `Error::Unavailable`, as before.
- Fixed (rightkit#1339): a tripped guard never replaces an explicitly chosen backend with another store; with the in-memory swap removed above it refuses every call with `Error::Guarded`.
- Dependency: `rightkit-db` feature names follow rightkit-db 0.5.5 (`sqlcipher-libtomcrypt` replaces `sqlcipher`); documentation only, no source change.

## 0.4.5 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.4.4 (GATE-CONTRACT GC-A07)

- Gate: the `db-adapter` + SQLCipher feature sets moved from the tested sets to the check sets. Every tested set is linted for macOS and Windows with the zig toolchain, and a bundled SQLCipher cannot be built for those targets there (`os/log.h`, CommonCrypto missing); the sets still compile and document natively. `tests/db_adapter.rs` is run by the app that selects the SQLCipher provider.

- Changed: no `debug_assertions` switches. `MemoryBackend` and the `GuardMode::Memory` swap compile under `cfg(test)` or the new non-default `memory-backend` feature, which dependents enable only in `[dev-dependencies]`. Without it a tripped guard is `Deny` in every build. Fixes dependents' release-profile tests that could not name `MemoryBackend`.
- Fixed: a tripped `GuardMode::Memory` guard keeps a caller-injected memory backend instead of replacing it with the shared process-wide map, so tests that inject one no longer see each other's secrets.

## 0.4.3 (unreleased)

- Added the `secure_prompt` module (every OS, no feature): `ask(target, caption, message)` opens the system credential dialog (Windows `CredUIPromptForCredentialsW`, nothing persisted, buffers wiped) and returns `Entered { visible, masked }` with the masked box zeroized on drop; other systems answer an error. Moved from Pulse's hub. Additive.

## 0.4.2 — 2026-10-22

- Astra review hardening (hand-off): duplicate-name detection is set-based (linear, was quadratic with permissive `Limits`); `expect_reply` refuses a directly constructed strict reply that carries Absent or ReadFailed entries; the docs no longer claim stale-reply rejection beyond the id check (callers use unique ids and accept one reply; the transport owns replay protection). Two regression tests added.
- Added the `handoff` module (rightkit#886): owner-binary secret hand-off. A versioned, length-prefixed envelope (kinds Request, Reply, Error, Ack; u64 correlation id; `write_message`, `read_message`, `expect_reply`, `expect_ack`), strict and snapshot (Present, Absent, ReadFailed) replies with a full-replacement rule, `read_stdin_snapshot` / `read_stdin_bundle` returning `Delivery { id, bundle }` over an owned unbuffered stdin duplicate (one session per process, no unsafe), `scrub_inherited_env`, `SecretBundle` (names-only `Debug`, zeroizing, not `Clone`), and the owner-side `HandoffPolicy` of explicit (logical name, account) pairs answering non-interactively from the owner's own `Store`. Also `Store::non_interactive()`. Transport-agnostic, additive, every OS; no keychain access widening (cross-binary sharing stays settled as never, #884).

## 0.4.1

- Fixed (PK08-7, rightkit#771): Android OS-auth now refuses with typed `Unavailable` on API 28/29 — and when the API level is unknown — before any prompt opens, with no `BIOMETRIC_WEAK` downgrade. `BiometricBridge` gains `android_api_level()` (additive, defaults to `None` = fail closed); bridges report `Build.VERSION.SDK_INT`. Fake-bridge tests assert 28, 29 and unknown refuse with zero prompt calls and that API 30 passes through. 0.4.0 lacked this refusal; prefer this release on Android.

## 0.4.0 — unreleased (PK03-1, PK08-7)

Cumulative since the published 0.3.0 (crates.io has no 0.3.1 or 0.3.2; the staged 0.3.1 changes are folded in here).

- Added `db-adapter`: `CredentialsKeyStore` implements rightkit-db's `ProtectedKeyStore`, returning an owned `ProtectedKeySession` over pinned `Store` slots, exact pending revisions, mapped legacy staging & durable recovery slots. Slot methods exist only on that Send session, which owns credentials' canonical rotation fence; DB retains lifecycle ownership. SQLCipher provider is explicitly selected by the application, never by this adapter.
- Timed-out credential operations return typed DB `Unsettled`; all adapter slot access & new-session admission refuse active mutation workers, including after session drop. Native Windows regression source delays an actual Credential Manager promotion beyond caller timeout & retains pending/recovery keys until settlement.
- Fixed Windows Hello timeout ownership: a cancelled/delayed worker is refused before prompt initiation, and an admitted worker retains the process prompt gate until its OS operation ends. Caller timeout cannot allow overlapping prompts or return a late verification.

- BREAKING (R5 ruling, reviewer Astra, 2026-10-20): the optional `settings-probe` dependency moved from `rightkit-app-settings` `^0.2.0` (the published 0.3.0) to `0.3.0`, so `impl rightkit_app_settings::SecretProbe for Store` now implements the app-settings 0.3 trait. A different app-settings minor is a different trait, so the 0.2 impl is gone and a consumer that passes a `Store` as a `SecretProbe` must move to rightkit-app-settings 0.3. As a minor bump of a 0.x crate this is also a new resolution line: every dependent's `^0.3` requirement stops matching, and a dependent whose public API exposes `Store` or `Secret` changes type identity when it moves to 0.4.
- Added (M12): `Store::rotation_status(account) -> Result<RotationStatus { held, pending }>` and `RotationStatus::is_idle`. A non-blocking probe of the rotation fence: `held` is true while a rotation call, or an abandoned (timed-out) mutation of the credential or its marker, is still inside a backend call; `pending` is true while a marker exists. It lets a reader (the licence authorizers) fail closed while a late write could still replace the value it is about to read. Additive; no existing behaviour changed. A durable store needs `rotation_lock_dir`, as for rotation.
- Added: `apple_helper::resolve_bundled_login_item` (nested LoginItems helper, containment-checked) and `AppleHelper::new_trusted(path, HelperTrust::team(..))`, which verifies the helper's code signature against the team requirement immediately before every spawn and refuses to deliver secrets otherwise (ScrapeRight G10; plan M11 native prerequisite).
- Added (PK08-7): feature `os-auth` and module `os_auth`, the OS user-presence primitive for app-lock coordinators: `availability()` (passive), `authenticate(&Request) -> Result<Verified, OsAuthError>` (blocking prompt), the `OsAuthenticator` trait with `SystemAuthenticator`, `Request` (reason, timeout, owner window, extra guard variable), `Availability`, `OsAuthError` (stable `code()`, `is_user_decision()`), and debug/test-only `ScriptedAuthenticator`. macOS uses `LocalAuthentication` (`LAContext`, `deviceOwnerAuthentication`); Windows uses Windows Hello (`UserConsentVerifier`, window-owned through the interop interface when an owner window is given); Android goes through an injected `BiometricBridge` (`install_biometric_bridge`); every other target is typed `Unsupported`. Only `Verified` is success; no secret is read, returned or exposed to a webview. Additive and feature-gated: no existing API, default build or dependency set changes. New optional dependencies reuse versions already in the workspace lock: `objc2` 0.6, `block2` 0.6 and `objc2-foundation` 0.3 on macOS, `windows` 0.62 on Windows (no new crate; `windows-future` is not named by this crate). `OsAuthError::SystemCancelled` (code `system-cancelled`) is the system or app cancelling the prompt (`LAErrorSystemCancel`, `LAErrorAppCancel`, an operation the system cancelled); `is_user_decision()` counts `Cancelled`, `Failed` and `LockedOut` only, so a backgrounded app is never counted as a failed attempt. Windows is Windows Hello only: there is no CredUI or password fallback, so a user with no Hello method gets `NotEnrolled` and no prompt, and the caller supplies any other fallback.
- The pure OS-code mappings, request validation, guard, busy-lock, Android-bridge and scripted-authenticator paths are unit-tested on every host; the macOS and Windows prompts, cancellation, timeout and lockout behaviour are NOT verified on real hardware (a manual `--ignored os_auth_manual` test exists) and the code was not compiled when it was written.
- Changed: `store::env_tripped` is `pub(crate)` so `os_auth` applies the same guard truthiness rules.

## 0.3.0 (published)

- BREAKING (D23): a durable store now refuses rotation without `rotation_lock_dir`, and `MemoryBackend` is no longer compiled into release builds. Published as a minor bump, not a patch.

- Changed (M11): release builds never select the volatile memory store. A tripped guard is `Deny` in release whether the environment or `Config::guard_when` asked for `Memory`; debug/test builds keep the configured mode.
- Adds pinned key rotation through `Store::pinned` and the credentials exec path.
- Fixes (adversarial review R4, P1): rotation was serialised per process only, so an abort/rebegin/commit in another process could let a stale commit overwrite a newer primary. `begin`/`commit`/`abort` now also hold a per-credential lock file (`Config::rotation_lock_dir`, `Store::with_rotation_lock_dir`) across their whole read-write-remove sequence, bounded by the store timeout (`Error::InProgress`). The lock file stays owned by each mutation's worker thread until its backend call returns, so a call that timed out (and is still running) keeps every other process out until it ends. The lock file is named from the canonical native store identity (`Backend::exclusion_identity`) and credential identity (`Backend::credential_identity`) only, never `Backend::name`, so aliases of one native store (for example the macOS default keychain and an explicit file on the same keychain) contend on one lock. A durable (OS) store with no lock directory now refuses to rotate (`Error::Unavailable`). Adds `Store::commit_rotation_of` and `Store::abort_rotation_of`, which act only while the caller's own new value is still the pending one: a stale commit is refused with `Error::Invalid { what: "pending rotation", .. }` and a newer primary or marker is never touched. Additive API; behaviour change for durable stores that rotate without a lock directory. Covered by separate-process tests (`tests/rotation_process.rs`).
- **Breaking for release builds (plan completion R10):** `MemoryBackend` (including `MemoryBackend::new`, `simulating_durable` and `process_wide`) and its use by `GuardMode::Memory` are compiled only with debug assertions or under `cfg(test)`. A release build has no in-memory store: `GuardMode::Memory` stays an enum value but resolves to `GuardMode::Deny` there, and `Config::backend` still accepts genuine custom backends. Apps that reference `MemoryBackend` outside `cfg(test)`/debug builds must migrate (use a test-only `Backend` of their own, or gate the code with `cfg(any(test, debug_assertions))`). Tests moved: the release-profile guard tests live in `tests/guard_release.rs`; `tests/store.rs` is a debug-profile suite.

## 0.2.1 (2026-10-17)

- Added (rightkit#509): `Store::generate_key(bytes) -> Result<Secret>`, a public fresh-key generator (OS CSPRNG, standard base64 text, 16..=1024 bytes, nothing stored) for rotation keys; `get_or_create_key` now uses it. Additive.
- Added (rightkit#611): `apple_helper::resolve_bundled(name) -> Option<PathBuf>` resolves a helper under `Contents/{MacOS,Helpers,Library/LoginItems}` of the running app's bundle, canonical, regular file, contained in the bundle, `None` on any doubt or a name with a path component. Placement only; no code-signature check. Additive.
- Cleared version for macOS (Orthic-Labs/rightkit#308, ledger 103). `rightkit-secrets` 0.1.3 and earlier read, modified and deleted through the whole user keychain search list on macOS (the default-keychain defect fixed in 0.2.0 below), so they are not cleared. The cleared line is `rightkit-credentials` 0.2.0 or newer (the crate renamed from `rightkit-secrets`; this release, 0.2.1, is the first that also carries the Linux and Android backends). Migrate with `rightkit-credentials = "0.2.1"` and the new crate name. No code change; documentation only.

## 0.2.1

- Added (rightkit#153): Android Keystore store (`android` module: `AndroidKeystoreBackend`, `KeystoreBridge`, `BridgeError`, `install`; `system_backend()` on `target_os = "android"`). An AES-256-GCM key per namespace service stays inside `AndroidKeyStore`; secrets are encrypted through an injected `KeystoreBridge` (the JNI side belongs to the `rightkit-android` bridge crate, rightkit#149; this crate links no JNI and adds no dependency) and only ciphertext is written to `<files_dir>/rightkit-credentials/credentials-v1.json`, bound to its `(service, account)` through the GCM AAD. Mutations take a per-directory `flock` and replace the file by rename. Before `install` (or with a bridge that reports no context) every call is `Error::Unavailable`; a store file that is unreadable or of an unknown version fails closed and is never overwritten; a credential whose Keystore key is gone is an error (code -4), never `Ok(None)`. Additive, so it stays inside 0.2.1. The module compiles on every platform and is unit-tested on the host with a fake bridge; the real Keystore and multi-process behaviour are unverified on a device.
- Added: Linux Secret Service backend (`SecretServiceBackend`, `system_backend()` on `target_os = "linux"`), built on `secret-service` 5.2.0 (blocking API, `rt-async-io-crypto-rust`). Item layout matches `keyring-core` with `zbus-secret-service-keyring-store` (`service` and `username` attributes, default collection, raw bytes), so existing items stay readable. Fails closed when no session bus, provider or default collection exists; a locked store is `InteractionRequired` unless the call is interactive; an ambiguous match is an error. Mutations take a per-user `flock` in `$XDG_RUNTIME_DIR`. Replaces the app-owned `cfg(linux)` keyring code; apps can drop `keyring-core` and `zbus-secret-service-keyring-store` for Linux. Closes #90.
- Additive: no existing API changes, so this is a patch release and `rightkit-oauth` and `rightkit-record` keep their `0.2.0` requirement. The Linux backend is verified only by CI on Linux (no live Secret Service in the default runner: the live test skips there); the `tests/linux_secret_service.rs` round-trip runs with `RIGHTKIT_TEST_REAL_USER_STORES=1` against a running Secret Service.

Renamed from rightkit-secrets; 0.1.3 remains published under the old name.

- Added (M11-O3): pending-rotation recovery on `Store`: `begin_rotation`, `pending_rotation`, `commit_rotation`, `abort_rotation` (marker item `<account>.rotation-pending` holds the new value; commit is idempotent). Additive; replaces an app-owned pending-key item.
- Tests only (M11-O1): `scope_changing_calls_send_the_documented_command_and_read_copied` pins the wire request and `copied` reply of `AppleHelper::delete_everywhere` and `copy_synced_to_device_only`; the matching semantics are tested in RightKitSwift `AppleCredentialTests`. No product change.

## 0.2.0

Published version number: this release changes or removes public items, so it is a breaking release under Cargo's rules for 0.x versions. It was developed as 0.1.4, which was never published. `migrate_plaintext_file`, `FileMigration`, the `settings-probe` trait version and the CLI `set` behaviour all changed.

- **Windows: a mutation also takes the lock 0.1.0 to 0.1.3 take (comparative review, 2026-10-12).** Those versions hold
  `Local\rightkit-secrets-<hash of service and account>` across the check and the write; this version held only the new
  `Global\rightkit-secrets-t-<hash>`. With an older and a newer build of one app running at once, both could find a database
  key absent, each create one, and the later write would replace the key the other had already returned. Every mutation now
  takes the new lock and then the old one, in that fixed order; failing to take either is an error. An older process takes
  one lock only, so no cycle can form. Tests: `the_legacy_lock_has_the_name_older_versions_take`,
  `a_mutation_waits_for_a_holder_of_the_legacy_lock`. Limit: the old lock is per logon session, so an older process in
  another session of the same user is still not excluded (it never was).
- Not listed before, both breaking: the `settings-probe` feature implements `rightkit_settings::SecretProbe` of
  rightkit-settings **0.2** (0.1.3 implemented the 0.1 trait, so a consumer still on settings 0.1 no longer gets the
  implementation); and the CLI's `set` refuses when a credential exists unless `--replace` is given (0.1.3 replaced).
- Tests: the Windows tests that write to the real Credential Manager (`tests/store.rs` round trip, `windows_target.rs`,
  `windows_lock.rs`, `windows_keyring_compat.rs`) run only on CI (`GITHUB_ACTIONS=true`) or with `RIGHTKIT_TEST_REAL_USER_STORES=1`, and otherwise print why and pass.
  Each asserts that the name it writes starts with its own test prefix, and the round trip now removes its credential
  however it ends. Shared helper: `tests/common/mod.rs`. No product change.
- **Publication-path reduction (2026-10-11), after `docs/audits/2026-10-11-astra-publication-path-consult.md`
  and the fifth read (`docs/audits/2026-10-11-astra-secrets-fifth-read.md`). Removes optional
  machinery, keeps the proven fixes and adds no platform call. 0.1.4 is unreleased and, like the
  rest of it, breaking relative to 0.1.3.**
  - **Plaintext-file retirement is removed.** `LegacyFile` (with `RetireIfUnchanged`), the
    rename-aside, the re-verification, the wipe and the delete of the legacy file, and their tests are
    gone. No step of retiring a file can be made safe against that file's writers (the fifth read's
    remaining race is a writer that holds the file open and writes in place between the last check and
    the wipe), and 0.1.3 wiped and deleted by pathname with no check at all, so the reduction is to
    delete nothing. `migrate_plaintext_file(store, account, path)` has 0.1.3's signature again: it
    opens the file read-only, stores the trimmed value with `WriteIntent::CreateOnly`, reads it back
    and ALWAYS leaves the file exactly as it was. Removing the file is the app's explicit, separate
    step, taken after it has verified the stored value. **`FileMigration` is now `NoFile | Retained |
    StoredValueDiffers | StoreUnavailable`**: `Migrated` and `AlreadyStored` are removed (only the
    retirement path produced them, and keeping them with a changed meaning would let a caller that
    matches `Migrated` assume the file is gone), `SourceChanged` is renamed `StoredValueDiffers` (it
    now means only that the store already holds a value different from the file's, and neither was
    changed), and `Retained` means the store holds exactly the file's value and the file is
    untouched. A source-scan test pins that `migrate.rs` contains no file-mutating call.
  - **macOS: the keychain a mutation locks is the keychain it writes (fifth read, finding 11).**
    The exclusion identity was read by resolving the user-default keychain in `Store`, and the write
    resolved the default again in the worker, so a default switched while an earlier call was stalled
    let that call land on the new default under the old keychain's permit (and a first resolution that
    failed gave a placeholder identity that a later success no longer matched). One function now
    decides: new `Backend::pinned` (default `Ok(None)`, so existing backends are unchanged) lets a
    backend whose target can change fix it ONCE per mutation. `Store` takes the exclusion identity from
    the pinned backend and runs the mutation on that same backend. On macOS `pin_default` resolves the
    default once, reads the identity of its file from that same reference, and the pinned backend keeps
    the reference, so the write and the identity cannot differ. A default that cannot be resolved or
    whose file cannot be identified refuses the mutation (`Error::Unavailable`) before anything is
    locked or written; the placeholder identity is gone. A pinned backend that reports no identity is
    refused too. Reads still resolve the default inside their own call. No new Security.framework call.
    Tests: default-switch and resolution-failure interleavings on a fake backend (all platforms), and
    `pin_default` unit tests on macOS that use no keychain.
  - **Docs: "every write goes through `Store::put`" is narrowed to `Store`.** The claim was false for
    the public `apple_helper::AppleHelper::write` and `copy_synced_to_device_only`, which drive the
    Swift helper outside `Store` and its exclusion and replace by design; they are unchanged from
    0.1.3. The source-scan guard is documented as covering `migrate.rs` only. The `open_file` and README
    text now say what the code does: a write to any explicit keychain is always refused, not only when
    it is not the default.

- **Fourth independent read (2026-10-11): seven fixes, each applied to the whole class of defect
  (`docs/audits/2026-10-11-astra-secrets-fourth-read.md`). API changes are breaking; 0.1.4 is unreleased.**
  - **Destructive replacement needs typed intent (finding 8).** Every operation that can remove or
    overwrite a persistent credential is now reached through one guarded primitive.
    `Store::put(account, secret, WriteIntent::{CreateOnly, Replace})` is the only write (`set` is
    `Replace`, `add_if_absent` is `CreateOnly`); a presence check followed by a write is gone from the
    crate. `migrate_between` refuses a destination that is not durable (new `Store::is_durable`, new
    `Backend::durable`, default `false`; OS backends `true`; `MemoryBackend::simulating_durable()` for
    tests) and lists the accounts in the new `MigrationReport::refused`, copying and removing nothing,
    so a guarded (memory or deny) destination can no longer cost the only persistent copy. The source
    is removed in exactly one function, `remove_copied_source`, which re-checks durability and that the
    destination still holds the copy, then uses `delete_if_equals`. `migrate_legacy_namespaces` writes
    no marker while any account is `refused`. Scope: `Store` and `migrate.rs`; the `apple_helper` driver
    is a separate client of the Swift helper and is outside this primitive.
  - **`import_env(overwrite: bool)` is now `import_env(intent: WriteIntent)` (finding 9).**
    `CreateOnly` is one `add_if_absent` under the target's exclusion, so a credential saved between the
    old `exists` and `set` is no longer overwritten by a stale environment value. `Store::add_if_absent`
    now also rejects an empty secret, like `set`.
  - **Native naming has one function per platform (finding 10).** New `Backend::credential_identity`
    (default: the Windows identity) is what `Store` keys its mutation exclusion on. macOS uses the new
    public `macos_credential_identity` (`macos:<folded service>\u{1f}<folded account>`, Windows prefix
    ignored), Windows `windows_credential_identity` (`windows:<normalised target>`, also the lock
    name's input), `MemoryBackend` its exact key. The native macOS calls take service and account only
    from `Namespace::keychain_item`. Tests pin the strings. A custom backend that does not address by
    Windows target must override `credential_identity`.
  - **macOS exclusion is per keychain file (finding 2).** The user-default target and an explicit
    target on the same file used different identities; both now use the canonical keychain path (the
    default is resolved once per mutation, see the reduction entry above).
  - **Explicit-keychain writes are not compiled into production builds (finding 1).** The fixture
    exemption keyed on a file name is gone: `IsolatedKeychain` and `open_isolated_file` exist only for
    this crate's tests and the non-default `isolated-test-keychain` feature (used by `tests/e2e.rs` and
    the CLI's `--isolated-keychain`). Without it `write_is_refused` holds for every explicit keychain.
  - **Plaintext file retirement (finding 4).** Superseded: the retirement path (`LegacyFile`,
    `RetireIfUnchanged`, move aside, wipe, delete) was removed in the reduction entry above;
    `migrate_plaintext_file` only copies.
  - **Zeroization probe replaced (finding 6).** The allocator-wide scan is deleted. A decoded `value` is
    held in `SecretBuf`, whose `Drop` wipes the initialised bytes and, under test, reports `len`,
    capacity at creation and at drop (equal: no growth, so no unwiped copy), and that every byte it
    wrote reads zero afterwards. Only bytes the program wrote are ever read. Error paths are tested.
  - **Tests (in-memory and fake backends only):** durability refusal for Memory and Deny guards and a
    plain memory backend; the moving case with a durable fake; `put` semantics; import race with a
    fake that saves between check and write; macOS-style naming across Windows prefixes with a stalled
    call; pinned identity strings; a source-scan guard that
    `migrate.rs` reaches writers only through the guarded primitives (plaintext-race tests were removed
    with the retirement path). macOS-only tests (identity of
    default versus explicit target) need `--features isolated-test-keychain`.

- **Third independent read (2026-10-11): six fixes (`docs/audits/2026-10-11-astra-license-secrets-third-read.md`).**
  - **macOS, explicit keychains are never written (finding 1).** The "is it the current default"
    check before the add could not be made atomic with the add (another process can switch the
    default and delete the file in between, and the OS add then stores the secret in the new
    default). A write through `KeychainBackend::open_file` is now ALWAYS `Error::Unavailable`; reads
    and deletes still work. `add_checked` no longer takes a default-keychain probe. The remaining
    non-destination-bound write is the throwaway fixture path (`IsolatedKeychain::backend()` and
    `open_isolated_file`), which holds fake data and is needed by the end-to-end suite and the CLI's
    `--isolated-keychain`; `open_isolated_file` now accepts only a keychain `IsolatedKeychain::create`
    made (directory `rightkit-secrets-test-*`, file `isolated.keychain-db`, under the temp directory),
    not an arbitrary temp file, so the bypass cannot be pointed at real data.
  - **All platforms, reopened `Store` (finding 2).** Mutation exclusion was keyed on the backend's
    `Arc` address, so a `Store` reopened over a fresh `system_backend()` bypassed the timed-out-call
    protection. New `Backend::exclusion_identity()` (default `None`, keeps the per-instance key, so
    existing custom backends compile and behave as before) lets instances of one OS store share a
    key. The macOS user-default keychain (and an explicit keychain by file path) and the Windows
    Credential Manager implement it.
  - **Windows, lock scope (finding 3).** The target mutex was `Local\`, scoped to one logon
    session, while the credential is persisted `CRED_PERSIST_LOCAL_MACHINE` and visible to every
    session of the user. It is now `Global\rightkit-secrets-t-<hash>`, the hash covering the user's
    SID and the normalised target, created with a DACL that grants only that SID. Failure to create
    it (including access denied because another user holds the name) is an error, never an unlocked
    write. Needs the `windows-sys` features `Win32_Security` and `Win32_Security_Authorization`
    (already pulled in by this crate; consumers enable nothing). (Superseded by the first
    entry of this version: the old lock is taken as well, so older and newer processes exclude each other.)
  - **Plaintext migration (finding 4).** Superseded: this entry added deletion of the legacy file
    guarded by an identity and content check. The reduction entry above removed the deletion;
    `migrate_plaintext_file` now never changes the file. The reading side stands: the file is opened
    once and exactly those bytes are stored, and a `Store` whose guard put it in memory or deny mode
    returns `StoreUnavailable` and leaves the file, since copying into process memory and deleting the
    only persistent copy loses the secret.
  - **Windows, decoded secret prefixes (finding 5).** `KeyringCompat` blobs are decoded into one
    zeroizing buffer sized for the worst case (3 UTF-8 bytes per UTF-16 unit), so it never grows and
    an unpaired surrogate after a long valid prefix leaves nothing unwiped. Previously
    `String::from_utf16` grew a plain `String` and freed it on the error path.
  - **Test-only, zeroization probe (finding 6).** The counting allocator in `apple_helper` scanned
    entire freed blocks, including uninitialised capacity (undefined behaviour). While armed it now
    allocates zeroed and scans only the blocks it recorded itself, so every byte read is initialised.
  - **Test coverage (note 7, with `rightkit-license`).** New tests: explicit keychains refuse writes
    even when default; reopened-store exclusion; migration with a rewritten file, a replaced file, a
    guarded store, and the uncontended path; decoder allocates once; Windows lock is `Global\` and
    SID-bound. Not covered (needs two real logon sessions or a hostile peer): cross-session Windows
    exclusion and the access-denied squat case.

- **Second independent read (2026-10-11): nine fixes. Behaviour consumers will see.**
  - **Windows, `WindowsTarget::KeyringCompat` (HeardRight).** The blob encoding is now chosen by the
    namespace and never guessed: UTF-16LE text for reads and writes, byte-compatible with the
    `keyring` crate. The old heuristic read UTF-16LE text whose bytes were also valid UTF-8 as the
    wrong string (`"\u{4142}"` came back as `"BA"`). Consequences: a secret that is not valid UTF-8
    text can no longer be written in this layout (`Error::NotUtf8`), and a stored blob that is not
    valid UTF-16LE (odd length, unpaired surrogate) reads as `Error::NotUtf8` instead of passing
    through. Items that 0.1.1 and 0.1.2 stored as raw UTF-8 are read through the new
    `WindowsTarget::KeyringCompatLegacyUtf8` (same target name, raw bytes, read and delete only);
    migrate by reading through it and writing through `KeyringCompat`. Items written by the
    `keyring` crate and by 0.1.3+ are unaffected. `Namespace::try_windows_target` is new.
  - **Windows, target names.** A `WindowsTarget::Slash` prefix, and the service and account, must be
    non-empty, at most 250 bytes and free of control characters (NUL included). Windows ends a
    target name at the first NUL, so `prefix = "victim\0x"` addressed `victim` for any account and
    `delete` could remove an unrelated credential. Every `Backend` rejects such a namespace with
    `Error::Invalid` before any OS call, `Store` rejects it for every operation, and the new
    `Namespace::try_windows_target` rejects it at construction (`windows_target` keeps its
    signature and cannot fail, so it defers to the backend check).
  - **Windows, locking.** `set`, `delete`, `add_if_absent` and the new `delete_if_equals` now all run
    under one named mutex keyed on the normalised native target name (case-folded), held across the
    presence check and the write. Before, only `add_if_absent` locked, so a concurrent `set` between
    its check and its write was overwritten while it reported success, and two services sharing a
    prefix locked different names for the same entry. Reads take no lock.
  - **All platforms, timeouts.** A timed-out mutation keeps running inside the OS call. Mutations of
    one native credential are now serialised per target and the target stays claimed until the OS call
    returns: a retry arriving while a timed-out call is still running gets the new
    `Error::InProgress { op }` (counted by `is_unavailable_or_blocked`) instead of racing it and being
    overwritten later. A call still within its caller's deadline is waited for. `Error` gains this
    variant; code that matches it exhaustively needs an arm.
  - **All platforms, migration.** `migrate_between` (and `migrate_legacy_namespaces`) no longer delete
    the source unconditionally. It deletes only through the new `Backend::delete_if_equals` /
    `Store::delete_if_equals`: remove the item only if it still holds the value that was copied.
    The memory and Windows backends implement it atomically; the trait default is
    `ConditionalDelete::Unsupported`, which removes nothing. **On macOS the source is now kept** (the
    keychain has no compare-and-delete), so PostRight and Pulse migrations copy and verify but leave
    the legacy item in place; the new `MigrationReport::retained` lists those accounts and `moved`
    lists only accounts whose source was actually removed. A source replaced between the read and the
    delete is retained instead of destroyed.
  - **macOS, where a write can land.** Apple's creation calls do not fail closed for an explicit
    keychain. Source-derived, not run: `SecKeychainAddGenericPassword`, and `SecItemAdd` with
    `kSecUseKeychain` (it delegates to `SecKeychainItemCreateFromContent`), catch every failure to use
    the requested keychain and retry through the default keychain. So the post-write relocation check
    (request the item, compare its keychain, delete it) is removed (a crash or a failed delete left the
    secret in the wrong keychain) and the guarantee is made before the write: the destination must be
    a valid reference whose file exists and is unlocked (locked and non-interactive is
    `Error::InteractionRequired`), and a write is only made where the fallback destination is the
    requested one. The user-domain default target (what apps use) qualifies. Any other explicit
    keychain opened with `KeychainBackend::open_file` is read and delete only: a write is
    `Error::Unavailable` unless the keychain is the current default. Throwaway test keychains
    (`IsolatedKeychain`, and the new `KeychainBackend::open_isolated_file`, which accepts only a file
    under the temp directory) can still be written. The CLI's `--isolated-keychain` uses
    `open_isolated_file`.
  - **`apple_helper`, secret copies.** The `value` of a `read` reply is decoded by a small in-crate
    JSON string unescaper straight from the zeroised reply line into one pre-sized `Zeroizing` buffer
    (no reallocation, wiped on every error path), instead of through serde_json, whose scratch buffer
    for escaped strings was freed unwiped. A regression test uses a counting allocator to prove no
    freed block still holds the decoded secret.
  - **`apple_helper`, deadline.** `AppleHelper::timeout` is now one deadline over writing the request,
    reading the reply and the helper exiting. The request is written on its own thread, so a helper
    that never reads stdin no longer blocks the call; the helper is killed and reaped on every path,
    so one that closes stdout but stays alive no longer blocks the final wait.

- **Credential-safety fixes (independent review of 0.1.4).**
  - macOS `set`: a failed update (`errSecAuthFailed`, read-only keychain) now returns that failure;
    it no longer deletes the existing item and re-adds (a failed add lost the credential).
  - Every `Backend` (macOS, Windows, memory, unavailable) validates service and account before any
    OS call and returns `Error::Invalid`; an empty account used to omit account filtering on macOS,
    so `delete` could remove the first item for the service. `Store` already validated.
  - `Secret::ct_eq` compares full lengths (a `u8`-truncated XOR made 32- and 288-byte secrets with
    a shared prefix equal, so migration could delete the original after a lossy copy).
  - macOS add verified the created item's keychain after the write and deleted it if misplaced.
    Superseded by the second read above: that check is removed and the destination is gated before
    the write.
  - `apple_helper`: the secret is serialized into, and the reply read into, zeroed buffers; no
    `serde_json::Value` holds it. Still unwiped: OS pipe buffers and the helper process's own memory
    (serde_json's scratch buffer was fixed by the second read above).
  - macOS default-keychain resolution: every failure is `Error::Unavailable`.

- **macOS: the system backend now targets the user-domain default keychain explicitly.** 0.1.3
  passed a null keychain to `SecKeychainFindGenericPassword`, which means the whole user keychain
  search list, so a duplicate service and account item in another keychain on the list could be
  read, modified (`set`) or deleted instead of the default keychain's own item. `get`, `exists`,
  `set` (including its replace-on-duplicate path), `add_if_absent` and `delete` now pass the
  default keychain returned by `SecKeychainCopyDomainDefault(kSecPreferencesDomainUser)`, resolved
  on every call (the same keychain the `keyring` crate's apple-native store used, so existing
  installs keep reading the same items). "Not found in the default keychain" is `Ok(None)` /
  `Ok(false)` even when another keychain holds a match. If the default keychain cannot be
  resolved the call returns `Error::Unavailable`; it never falls back to the search list. Item
  names, attributes and the data-protection / synchronizable `apple_helper` paths are unchanged.
  `KeychainBackend::open_file` (explicit keychain file) is unchanged. Add passes the same
  explicit keychain instead of null (`SecKeychainCopyDefault`); the target is identical for an
  ordinary user process and now cannot differ from the keychain `find` searches.

## 0.1.3

(0.1.2 was already on crates.io; the entries below ship as 0.1.3.)

- Dropped the `base64` dependency: minted DB keys (`get_or_create_key`) are encoded by a 15-line
  in-crate standard-base64 helper with RFC 4648 vector tests. Output is unchanged.

- **`WindowsTarget::KeyringCompat` is byte-compatible with the `keyring` crate's windows-native store.** Writes store UTF-8 text as UTF-16LE with no terminator (non-UTF-8 secrets stay raw bytes); reads decode UTF-16LE blobs back to UTF-8 and pass 0.1.x UTF-8 and binary blobs through. Existing keyring-written items no longer read back as NUL-interleaved bytes. The default `Slash` target is unchanged.
