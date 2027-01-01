# Changelog

## 0.4.9 (unreleased)

- The credential matcher is `rightkit-passkeys`'s `matcher` and is re-exported here under the same names.

## 0.4.8

- `Vault::compare_heads`, and `fields` in each entry of `vault.conflicts`: which fields differ between the versions. A secret field says only whether it changed.

## 0.4.7

- A damaged vault opened with the right password answers `Format("damaged")` (`vault_format`), not `UnlockFailed`, and records no failed-unlock event. A wrong password answers as before.

## 0.4.6

- For moving a vault away: `VaultHandle::retire`, `VaultHandle::asked_by_extension`, `engine::forget_device_unlock` and `Vault::head_marks`.
- The window's `vault.lock {all: true}` locks every surface.

## 0.4.5

- `vault.status {lock_generation: true}` and `vault.unlock {password, lock_generation}`: an unlock asked for after a wait is refused with `locked_meanwhile` when there was a lock since; `VaultHandle::lock_generation`.

## 0.4.4

- `VaultHandle::as_engine` for the engine's own work, refused only when no surface is open; `vault.extension.decide` for what an open extension waits for while the window is locked.
- The window's `vault.status` has `extension_open`.
- Device unlock cannot be turned on while a Mac's fingerprint reader is only unavailable.
- A locked extension can ask for the master password in the app's window: `vault.extension.unlock`, `vault.extension.refuse` and `extension_requests` in the window's status. It opens the asking session, not the window.
- The window and the browser extension lock apart over one set of keys, which are dropped when both are locked. Opening either one verifies the person, also when the keys are held. A locked surface is answered as a locked vault; agents and the command line need the window open.
- The window locks after 30 minutes unused (was 5). An extension session has no timer and ends about 3 minutes after its browser stops asking. `Broker::lock_for_sleep` is for a locked or sleeping computer.
- `vault.keep_unlocked` and `vault.keep_unlocked.set`: one setting for each surface, off by default. `vault.status` has `keep_unlocked`.
- Device unlock on a Mac with no usable fingerprint uses the login password. `device_unlock` has `method`; `device::enrolled_method`.

## 0.4.3

- `template::first_unfit` names the first changed value that does not fit its field.
- Private keys of SSH keys, servers, certificates and wallets are multiline fields: an editor that gave them one line joined their lines.
- `Vault::rename_collection`. The new name is not sent to devices that already hold the collection.

## 0.4.2

- `Vault::empty_trash` deletes everything in the trash for good, and leaves an item in conflict.
- `form::form_of_item`: the form of a stored item, with every value it holds that its form does not name. `form::kept_out_of_form` names what the vault keeps for itself, which a save made from the form must keep.

## 0.4.1

- `worker_auth_transcript_in` and `worker_rotate_transcript_in`: the Worker proof under another app's domain.

## 0.4.0 (breaking: file format 3)

- A password change is recorded before it is final: `settle_password_change`, `password_change_pending`; until it is settled either password opens the vault.
- `import_revision_after` keeps the ancestry of a compacted revision, so a later edit is not shown as a conflict. Argon2's memory is wiped after use.
- Breaking: `Vault::create`, `create_in_memory` and `create_record_store` (random account id) are behind the `test-vaults` feature; products use the `_for_account` forms.
- Added: `Vault::adopt_header`, taking the password wrap and root key another device wrote.
- Contracts 1.1: the vault id is the level-1 `account_id` (`create_for_account`, `create_record_store_for_account`; engine `vault.create` requires `account_id`). `worker_rotate_transcript` and its vector. A password change can be prepared and committed (`prepare_password_change`, `prepare_password_reset`, `commit_password`).
- Added: `Vault::recovery_wrap` and `unlock_with_recovery` (recovery code or passkey PRF), then `reset_password_after_recovery` (now without the `root-key` feature), for a forgotten master password (R9).
- Added: the `vault.grant.*` methods (contract C6) on the agent endpoint, routed to the agent hook.
- Removed: the Secret Key (`SecretKey`, `EmergencyKit`). `Vault::create*` return a `Vault`; `unlock` takes the password. Files of formats 1 and 2 are refused.
- Added: a master password strength floor (`check_master_password`), NFC normalisation, `MasterKeys` (vault opening key and Ed25519 Worker proof key), `worker_auth_transcript`, `tests/vectors/ward-v3.json`. Argon2id memory is never below 64 MiB.
- Fixed: the key derivation settings, salt and suite are bound to the wrapped root key; revision parents, time, tombstone flag and purge time are sealed; a sealed manifest covers the whole file and is checked on every unlock path.
- Changed: `change_password(current, new)`; `rotate_root()` keeps the password; item bodies are padded (256 bytes to 8 KiB, then 4 KiB); passwords are NFC; attachment chunk binding is unchanged and documented (S20); `engine::SecretKeyStore` is now `engine::DeviceKeyStore` and holds the lookup index key; the engine attaches the lookup index at `chooser_index_path`.

## 0.3.7

- Additive: `RECOVERY_REQUIRED_REASON` and `Error::needs_owner_recovery`; read-only record-store and chooser-index opens fail closed on hot DELETE rollback journals without touching or recovering the database, reserving hot-journal recovery exclusively for `Vault::open_owner`.
- Additive: explicit unfrozen `CHOOSER_INDEX_FORMAT_VERSION`, `publish_web_chooser_index`, `update_web_chooser_index_for_item`, and `Vault::{attach_web_chooser_index, detach_web_chooser_index, rebuild_web_chooser_index, record_store_identity}` so targeted single-item saves, edits, deletes, conflict resolutions, and imported revisions update the encrypted chooser index incrementally without rescanning the vault.
- Additive: `SecretKeyStore::clear` default method (implemented for `OsKeyStore`) to support transactional rollback on interrupted join/restore flows.
- Additive: cross-target (`native` and `wasm32`) deterministic Known-Answer Test (`kat`) module and test suite covering Argon2id KDF, HKDF AUK, XChaCha20-Poly1305 envelopes, revision/attachment AAD, wraps, and recovery key derivation.

## 0.3.6

- Additive: opt-in native transactional SQLite record store (`feature = "record-store"`, `Vault::create_record_store`, `Vault::stage_record_store`, incremental changed-revision saves, crash recovery on `open_owner`) over existing sealed records; legacy portable JSON vaults continue to open unchanged with no in-place mutation.
- Additive: bounded selected reads (`feature = "selected-read"`, `VaultItemReader`, `read_login_candidates`) and generation-bound separately-keyed web chooser origin index (`stage_web_chooser_index`, `read_indexed_web_login_candidates`).
- Additive: `BrokerConfig::stdio_owner` profile removing socket window/plaintext CLI methods when the host owns a private stdio window channel.
- Additive: `VaultCommands::with_record_store`.

## 0.3.5
- Additive: `names` holds the vault directory, file and field names and the browser lockdown method. Moved from RightPass. Not compiled.
- Security, not compiled: the rule for which secret fields can be revealed is public, so every front end applies the same one.

## 0.3.4
- Fixed, not compiled: an item moved to another collection on one device never moved on the others, and its later changes were refused there. `import_revision` now takes a revision of another collection when it follows the item's one head, and moves the item. Edits made on both sides of a move before they sync are still refused. (audit rightkit-039-1)
- Security, not compiled: `vault.owner.request` for `inject` takes `target` and `overwrite`. Such a request is shown as the action `inject-file` with both, so a window that cannot name the file cannot allow it. An `inject` with no `target` key is refused, so an older client cannot write after an approval that names no file; null means printed. (audit 021-1)
- Fixed, not compiled: a new HOTP seed or new recovery codes saved over old ones start unused. They kept the old counter and the old used marks, so codes were refused or never handed out. A code that was spent stays spent when the list is reordered, extended or put back, and a key keeps its counter in any spelling.

- Additive. `client::VaultClient::list_query` lists and searches in one call.
- Tests: a save through the command set that fails with `vault_io` leaves the file and the open vault readable.
- Additive. `client::Outcome` writes its own fallback line and request id for a failure that never reached the engine, and a failed write of the answer is `transport_failure`.

## 0.3.3

- `Vault::in_one_write`: many changes, one write of the file. If the work or the write fails, the items, the collections and the keys are as they were.
- `client::search_list` filters and ranks a `vault.list` answer with the shared search. `client::Status::from_exit_code` reads a status back from its exit code.

## 0.3.2

- Fixed: the vault did not lock by itself while a one-time code or the list of conflicts was on screen, because the window asks for those again on a timer.

## 0.3.1

- Item summaries and earlier versions carry `hidden_fields`: the names in `secret_fields` that no plain row shows (an `attachment.*` secret, `recovery_codes`, `totp_seed`, `totp` and `hotp_seed`).
- `vault.totp` from the browser extension waits for the window: it answers `approval_pending`, then the code once or `denied`. A program that only claims to be the browser could otherwise take the password and the code.
- `AgentHook::agent_at_work`: while it is true the extension is refused `vault.reveal`, `vault.totp`, `vault.capture` and `vault.fill.reveal` with `agent_active`, whatever the extension itself checked.
- A passkey's record (its private key) is never revealed and is one of `hidden_fields`. The approval for a card or an identity names every field that would be filled.
- Only the window's calls put off the idle lock. A page can make the extension call by itself, and an agent or a command line may run unattended.
- Item summaries carry `codes: {totp, hotp, recovery}`: which code commands the item can answer.
- `vault.templates`: each field has `generate`, true for a `password` secret only, and each template has `managed_fields` (`hotp_counter` and `recovery_used`), the plain fields only the engine writes.
- `vault.validate` takes `stored`: the secret names an item already holds. A required secret among them is present without a value.
- `vault.reveal` and `vault.version.reveal` refuse TOTP and HOTP seeds and attachment secrets with `not_revealable`. So does `vault.owner.request`; its field `totp` gives the current code. The engine reads them itself for codes and file access.
- `vault.save` and `vault.edit` refuse an `attachment.*` secret, set or removed, and any change to `hotp_counter` or `recovery_used`, with `invalid`. Attachment commands, HOTP, recovery codes, import, sync, passkeys and the agent call the vault directly and are unchanged.
- The browser extension may call `vault.generate` (the password is kept in the generated history; refused while locked) and two new methods of its own: `vault.fill.list` and `vault.fill.reveal`, for one card or identity the person picked (RP-C26, RP-C27). A card's security code is given only when asked for; its PIN, a date of birth and every other field never. Every reveal waits for the window: it answers `approval_pending` until the owner decides, then `denied` or the fields, once.
- The idle lock no longer restarts on methods a program repeats by itself: `vault.status`, `vault.owner.pending`, `vault.agent.approvals`, `vault.capture.take` and the command line's three request methods. Before, a window polling its status kept the vault open for ever.
- The owner's command line (RP-C73): `vault.owner.request`, `vault.owner.result` and `vault.owner.cancel` for the CLI label, `vault.owner.pending` and `vault.owner.decide` for the window. Values leave once, for the one request and connection the window approved. A connection may have two requests waiting; what the caller says it runs is shown with control and direction characters escaped. New `OWNER_LINE_METHODS` and `VaultClient::owner_call`.
- `Vault::attachment_seals`: every attachment the vault refers to, with the SHA-256 and length of its sealed bytes.

## 0.3.0

- **Breaking:** `ItemDraft` has `meta` (`None` keeps the stored details) and `keep_history` (`false` for a program's own state). `ItemSummary` has `meta`. `ItemKind` has `Password` and `Record`. `Error` has `Conflict`.
- Record details: template, favourite, tags, folder, sections and custom fields.
- Earlier versions of an item, sealed with it: list, reveal, restore, clear. A restore keeps spent recovery codes spent, the HOTP counter where it is and files attached since. `Vault::edit` changes part of an item and refuses a stale revision.
- A recoverable trash. Trashed items are left out of every list, read and search until restored.
- `rotate_root` replaces the secret key and every collection key and seals every item again.
- A small record that stays on this device, sealed under the root. No revision carries it, so it does not sync; a backup of the whole file holds it.
- Collections can be detached from the file and attached again (travel mode).
- **Breaking:** `PasswordOptions` has `exclude`, a minimum per class, `allowed_symbols` and `avoid_ambiguous`; use `..PasswordOptions::default()`. Passwords are drawn uniformly from those the options allow.
- `template`: item templates, validation, card and address helpers. `search`: ranked search and filters over the listed items, never over a secret.
- `passphrase` (EFF large wordlist, CC BY 3.0 US) and usernames; `SitePolicy`; `entropy_bits`; `generated`, the last 50 generated values for 30 days, in this device's record.
- `hotp` (RFC 4226) and `recovery_codes`: the counter or the used mark is saved before a code leaves. `totp::describe` and `code_at`.
- `accounts` (several vault files in one folder, defaults for new items), `events` (what the owner did, no names or content) and `travel`.
- Engine: `vault.edit`, `vault.versions`, `vault.trash`, `vault.search`, `vault.validate`, `vault.hotp`, `vault.recovery_code.*`, `vault.generate.*`, `vault.generated.*`, `vault.events`, `vault.defaults.*`. `VaultCommands::record_event` lets the host add an event.
- `attachment`: files up to 50 MB sealed in 64 KiB chunks (STREAM over XChaCha20-Poly1305, `aead-stream`). The key, name and size are a secret field of the item; the sealed file is beside the vault file. Engine: `vault.attachments`, `vault.attachment.add`, `.save` and `.remove`. A sealed file is deleted when no item and no earlier version refers to it.
- The window may also call `vault.agent.grants`, `vault.agent.halt` and `vault.agent.resume`, which the agent module answers.
- Fixed: a file altered to name another collection for an item is refused. Before, the item was listed there.
- `export_superseding`: an item changed more than once between two syncs reaches the other devices without a false conflict.
- An item larger than one synced revision can carry (250 KiB before sealing) is refused when saved.
- `add_collection` refuses a name already in use. A failed write leaves the open vault as it was.

## 0.2.4

- Added RFC 6238 TOTP module (`totp`, `TotpCode`) supporting HMAC-SHA1, HMAC-SHA256 and HMAC-SHA512 from raw Base32 or `otpauth://totp/...` URIs with zeroized pads, exposed via `Vault::totp` and `vault.totp` with exact-origin enforcement on `Channel::Extension` (RightPass RP-C21).
- Upgraded `vault.save` with engine-side `keep_secrets` carry-over (avoiding plaintext secret round-trips through renderers) and `expected_revision` compare-and-set conflict detection (RightPass RP-C06).

## 0.2.3

- Browser extension endpoint (RightPass W4-07). Additive API; no dependency added.
- `BrokerConfig::extension_app(label)` (field `extension_app`) adds an endpoint for the browser extension's native messaging host. That label may call `EXTENSION_METHODS` only: `vault.status` (does a vault exist, is it unlocked), `vault.matches` (items saved for one page origin), `vault.reveal` and `vault.capture`. It gets no list, get, save, delete, unlock, lock, generate, device, sync, `vault.agent.*` or `vault.capture.take` method, and its calls refresh the idle lock like the window's. A label equal to the window's, the CLI's or the agent endpoint's, empty or `*` is ignored (fail closed); an extension label equal to the agent label drops the agent endpoint as well, so the order of the two calls does not matter.
- `engine::Channel::Extension`, chosen from the connection's `hello` label, never a parameter. The engine checks the channel's list again before it does anything (`forbidden`). On that channel `vault.reveal` answers only for the `password` of a login that the page `url` parameter matches exactly (`forbidden` for another field, `no_match` for another item); an arbitrary item or field is never revealed.
- `vault.capture` (the extension only; refused on every other channel, so the window label does not get it either) queues a captured login in a bounded in-memory queue (`engine::MAX_CAPTURES`, 16, oldest dropped) and writes nothing to the vault. It needs an unlocked vault, a valid https origin and, for an update, an `item_id` of a login the origin matches. `vault.capture.take` (window only) returns the queued logins `{id, origin, username, password, title, item_id, at}` and empties the queue; the app confirms with the owner before it saves anything. The queue is dropped on `vault.lock`, idle lock and shutdown; passwords are zeroed on drop.
- `engine::METHODS` gains `vault.capture` and `vault.capture.take`; `engine::EXTENSION_METHODS` (re-exported as `broker::EXTENSION_METHODS`) and `engine::EXTENSION_ONLY_METHODS` list the extension's methods and the one only it may call. The window's stdio channel lists neither `AGENT_METHODS` nor `EXTENSION_ONLY_METHODS`. `Channel` is not `#[non_exhaustive]`: a downstream `match` on it needs an `Extension` arm.
- Proven by the registry consumer recipe: the extension label is given exactly `EXTENSION_METHODS` and none of the window's, the CLI's or the agent's; the window, CLI and agent labels get no `vault.capture`; the colliding, empty and `*` labels get no endpoint; the engine refuses the extension channel's every other method, an arbitrary-field or unmatched reveal, and an extension call on the window, and takes captures only on the window channel.

## 0.2.2

- Feature `root-key`: `RootKey` (zeroed on drop, `Debug` prints nothing), `Vault::export_root_key` and `Vault::unlock_with_root_key`, for a host that seals the Account Root Key under a key of its own (the web vault's WebAuthn PRF unlock and enrollment bundle). A key that is not the vault's root answers `UnlockFailed` and leaves the vault locked, exactly like device unlock. Off by default.
- Proven by the registry consumer recipe: a second device unlocks from the exported root key and reads an item; a foreign root key is refused.

## 0.2.1

- Sync support (RightPass W3-03). Additive API; no dependency added.
- Epochs: each collection holds a key per epoch. `Vault::collection_epoch`, `collection_epochs`, `rotate_collection`, `export_collection_key` (`CollectionKeyExport`, zeroed on drop), `import_collection_key`, `adopt_collection` (a collection created on another device).
- Revisions: an item is a graph of revisions with random ids. More than one head is a conflict: `Vault::heads`, `conflicts`, `resolve(item, chosen_revision, now)`, `head_ids`, `primary_revision`; types `HeadInfo`, `Conflict`. An item in conflict reads through its newest live head and refuses `save` and `delete` (`Invalid`) until resolved.
- Tombstones: `delete` and `delete_at(id, now)` write a tombstone revision (`delete_at` returns its id); a deleted item answers `Unknown("item")`. `purge_tombstones(now)` drops tombstones `TOMBSTONE_RETENTION_SECS` (30 days) after deletion.
- Transport: `export_revision(item, revision)` and `import_revision(&envelope, now)` move one revision as a ciphertext `RevisionEnvelope` (`to_bytes`, `from_bytes`); `ImportOutcome::{Attached, Detached, AlreadyKnown}`. Only heads keep sealed content, so a host exports each revision as it writes it. A tombstone envelope has nothing sealed: import one only after the sync layer verified its signature.
- In memory: `Vault::create_in_memory`, `open_from_bytes` and `to_bytes`; an in-memory vault writes nothing. On wasm32 the crate has no filesystem dependency and no `delete` (no system clock); use `delete_at`.
- File format `rightkit-password-vault/2`: a revision's encryption binds the vault id, purpose, collection, item, revision id and epoch. `open` still reads `/1` and migrates it in memory (each item becomes one legacy revision at its collection's epoch 1); the next write persists `/2`. Builds before 0.2.1 refuse a `/2` file.
- Engine: `vault.conflicts` and `vault.resolve` (window only; not CLI or agent methods). The reserved agent collection stays hidden from both.
- Proven by the registry consumer recipe: in-memory round trip, a revision carried between two devices, a conflict and its resolution, a tombstone that travels and is purged, and a revision of another vault refused. Not reviewed: the format has had no independent cryptographic review.

## 0.2.0

- Feature `broker`: `broker::Broker` hosts `engine::VaultCommands` as a local Right Suite service over rightkit-daemon (RightPass W1-04). Owner-only socket or pipe; every call checks that the caller is signed by `BrokerConfig::signer`; the window app may call every `vault.*` method, the CLI app only `CLI_METHODS` (status, lock, list, matches, generate: no reveal, unlock, save or delete); the keys drop after `idle_lock` without a call (5 minutes by default), on `Broker::lock_now` (session lock, suspend, user switch) and when the broker drops.
- Proven by the registry consumer recipe: the broker starts, refuses an unsigned caller and a method off the CLI list, and locks on the host's signal.
- Feature `client`: `client::VaultClient`, the CLI's side of the broker. It connects with `Client::connect_expecting`, so the program serving the vault must be the expected engine executable before any byte is sent; the suite root ignores the environment unless `ClientOptions::honour_env_overrides` is set; every connect and call is bounded (10 s by default); only the CLI methods are reachable. Answers are `client::Outcome`, the CLI output contract (`version`, `request_id`, `status`, `error_code?`, `result?`, `receipt_id?`, `expires_at?`) with exit codes ok 0, approval_required 10, denied 11, unavailable 12, expired 13, invalid_request 14, transport failure 15. An error carries a fixed code, never the host's message.
- Proven by the registry consumer recipe: a client whose expectation names another program is refused with transport failure (exit 15), and the exit code table.
- `Broker::command_set`: the broker's vault as a command set for the window's own channel to the engine, so the window and the service share one vault and window calls keep the idle lock's clock.
- Credential matcher (RightPass W2-01): `WebOrigin`, `WebBinding` (exact scheme, host and port plus explicit owner-declared aliases; no wildcards, no registrable-domain match), punycode normalisation with mixed-script and look-alike refusal, `http` and loopback only under `MatchPolicy::allow_loopback`, IP literals refused. `AppId` and `decide_app` (macOS bundle id plus team id, Windows package family name or signed publisher plus exe name, Android package plus signing certificate SHA-256). `validate_rp_id` with a host-supplied `PublicSuffixList`. A phishing corpus (`WEB_CORPUS`, `RP_CORPUS`, `APP_CORPUS`) and `corpus_check()`, run by the registry consumer. `Vault::matches_for` still uses `Origin`.
- Feature `protected-unlock` (RightPass W1-05): `device::DeviceUnlock` unlocks with Touch ID or Windows Hello from a copy of the Account Root Key sealed by an OS-bound key (`rightkit-credentials` `protected-key`: Secure Enclave bound to the current Touch ID set on macOS, a Hello key credential on Windows). `enroll` (vault unlocked; opens the sealed blob once before keeping it), `unlock`, `unenroll` and `state` (never prompts). A changed biometric set or reset Hello, a damaged or stale record retires the record and answers `DeviceError::Invalidated`; the password with the Secret Key always unlocks. Windows is reported as `less_protected` (wrapping key derived from a Hello-gated signature).
- File format: the vault file is unchanged (`rightkit-password-vault/1`). The device record is a separate file `<vault file name>.device`, format `rightkit-password-vault/device/1`, described in `keys.rs`. A password change keeps it valid; it is ignored if its account, OS mechanism or version does not match.
- Engine: `vault.unlock_device`, `vault.enroll_device`, `vault.unenroll_device` and a `device_unlock` object in `vault.status`; not CLI methods. The OS prompt runs with no vault lock held, and a lock during the prompt wins (`device_cancelled`). Without the feature the methods answer `device_unsupported`. `SecretKeyStore::device_namespace` (default `None`) names where the OS key lives; `OsKeyStore` supplies its store's namespace.
- Written, not compiled, not run: the OS prompts, key release and invalidation need a real Mac with Touch ID and a Windows PC with Hello.
- Agent hook (RightPass W4-04): `engine::AgentHook` (`call`, `on_lock`, `connection_closed`, `attach_vault`), installed with `VaultCommands::with_agent`; the vault crate knows no connector, the module itself is the crate `rightkit-vault-agent`. `engine::METHODS` gains the 15 `vault.agent.*` methods, split into `AGENT_METHODS` (the agent endpoint's nine) and `AGENT_WINDOW_METHODS` (approvals, decide, principals, pair, revoke, receipts: window only). `engine::Channel` (`Window`, `Agent`, `Other`), `Caller`, `PeerCheck` and `NoPeer`, `VaultAccess` and the owned `VaultHandle` (given to the hook once, in `attach_vault`, for SSH signing from the host's endpoint threads). Without a hook every `vault.agent.*` method answers `agent_unavailable`. The hook is told on `vault.lock`, idle lock, session events and shutdown.
- Broker: `BrokerConfig::agent_app(label)` adds an agent endpoint that may call `AGENT_METHODS` only; the window label loses them and keeps the window-only agent methods; the CLI gets no `vault.agent.*` method. A label equal to the window's or CLI's, empty or `*` is ignored (fail closed). The channel is chosen from the connection's `hello` label, never a parameter. Agent traffic does not refresh the idle lock. The window's stdio channel lists no `AGENT_METHODS`.
- Reserved collection `engine::AGENT_COLLECTION` holds the agent module's sealed state: `vault.collections`, `vault.list` and `vault.matches` leave it out; `vault.get`, `vault.reveal` and `vault.delete` on its items, `vault.save` into it or over one of its items, and `vault.collection.add` and `vault.create` with its name answer `reserved`.
- Not compiled, not run: the registry consumers `rightkit-password-vault` (agent label cannot call window methods) and `rightkit-vault-agent` carry the proofs.

## 0.1.0

- First release: `Vault` (create, open, unlock, lock, collections, save, list, get, reveal, delete, exact-origin matching, password change), `SecretKey` with its Emergency Kit form, `KdfParams`, `Origin`, `generate_password`, and `policy::authorize` with its request, principal and grant types.
- Feature `engine`: `engine::VaultCommands`, the `vault.*` command set for an app's engine, with the `SecretKeyStore` trait. Feature `os-keystore`: `engine::OsKeyStore` over `rightkit-credentials`.
- File format `rightkit-password-vault/1`. Unreviewed: no independent cryptographic review has been done.
- Proven by the registry consumer recipe (`ci/consumers/rightkit-password-vault`). No unit tests, per the 2026-11-03 rule.
