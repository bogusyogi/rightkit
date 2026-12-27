# rightkit-vault-provider

The shared core of a vault's platform providers, in safe Rust. It holds the logic that the Android Credential Manager and Autofill provider, the Apple AutoFill extension and the Apple app all need: enrol a device with the password and Secret Key, open the vault file with a root key, list and reveal logins for a verified target, save a login, generate a password, create and sign passkeys through `rightkit-passkeys`, fill a card and an address, and the read-only identity and assertion calls of an AutoFill copy.

The crate has no JNI, no C ABI and no JSON transport of its own beyond the `ops::envelope` text shape. An app's boundary (its JNI exports, its C functions, its Swift wrapper) stays in the app and calls these functions. Every operation takes the vault file's path, which the host builds with `Layout::vault_path`.

| Module | What it does |
| --- | --- |
| `layout::Layout` | The host's names: vault directory and file, and the field names of a passkey item and a login. The reserved agent collection comes from `rightkit-password-vault`. |
| `session::Session` | `open` (holds the process claim, read-write), `open_read_only` and `open_from_bytes` (no lock, no write method). `identities_json`, `password_fill_json`, `passkey_assert_json`, `fill_items`, `card_fill`, `address_fill`. |
| `ops` | `enrol`, `generate`, `list_logins`, `reveal_login`, `save_login`, `list_passkeys`, `create_passkey`, `get_assertion`, `fill_items`, `card_fill`, `address_fill`, `relying_party`, `decide_app_binding`, `envelope`, `envelope_secret`. |
| `caller` | The caller's facts, what the platform established, and the passkey core's context. |
| `logins` | The target's facts, the scope, and the matcher decision for an item. |
| `assetlinks`, `webauthn` | Digital Asset Links and privileged-browser lists; WebAuthn request and response JSON. |
| `status::Status`, `error::Failure` | The numeric status an ABI reports, and the stable refusal code a host branches on. |

## Enrolment and the root key

`ops::enrol` opens an existing vault file, unlocks it with the password and the Secret Key, and returns the 32-byte Account Root Key **once**, in a `Zeroizing` buffer that wipes itself when dropped. The host must seal those bytes under its own platform key (Android Keystore, Apple Keychain or Secure Enclave wrap) and then zero **its own copy** (the Java `byte[]`, the Swift `Data` or the C buffer). This crate keeps no copy. `enrol` writes nothing and takes no process lock.

Every other operation takes the root key as an argument for one call and keeps nothing after it returns, except the open `Session` of the `open` path, which holds the key for its own life.

## Rules

- A caller is validated before the vault file is read. A refused caller never makes the file be opened.
- A page is believed only through the matcher's `WebBinding` (exact origin plus explicit aliases). A native app only through `decide_app` and its own listed package and certificate.
- A device-bound passkey's signature counter is stored before its signature is released. A read-only copy refuses such a passkey, because it cannot store the count.
- A wrong root key, a wrong password or Secret Key and an altered file answer the same code, `unlock_failed`. A root key that is not 32 bytes is `unlock_failed` with the status `InvalidArgument`.
- A card's number and security code are released only by `card_fill`, for a record of kind card, after the host verified the person. `fill_items` lists the non-secret card and address fields only.
- No error, status or envelope carries a key, a password, a card number or a request value.
- The names of the fields, the vault file and the directory come from the host's `Layout`. The library names none of its host's products.

## Limits

- The process claim serialises the calls of one process only. Another process writing the same file is not excluded.
- A read-write `Session` holds the process claim for its life. A call that opens the file from another thread (`ops::save_login`, `ops::create_passkey`, `ops::get_assertion`, `ops::list_logins`, a second `Session::open`) waits until the claim is released. The same thread answers `locked` at once, because it would wait for itself: a host must close a handle before it writes by path on that thread. The claim is a flag, not a guard, so a handle may be closed on another thread. `enrol`, `generate` and the read-only copy take no claim.
- The replies of `generate`, `reveal_login`, `card_fill` and `Session::password_fill_json` are JSON bytes in a `Zeroizing` buffer of exactly their length, written without a growing intermediate. The buffer zeroes itself; `envelope_secret` wraps one for a host and keeps the same buffer. A host that copies a reply into a Java `String`, a Swift `String` or a log line has left the zeroing guarantee behind, and must not.
- `card_fill` releases the number and the security code only when the caller has verified the person; the crate cannot see that verification, so the host enforces it.
- Not reviewed by an outside specialist. Use synthetic data until it is.

## Synthetic provider fill witness

On the official RightKit checkout, run `gate build . --workspace rightkit-vault-provider`.
The crate's `synthetic_cold_and_warm_provider_fill_at_scale` test makes its own 1,000- and
10,000-login vaults and checks exact successful fills through both provider entry points.
When successful test output is captured by the runner, the witness is the test result;
for measured comparison use the approved benchmark runner with test output enabled.
With stdout/stderr visible it prints encrypted file bytes, five-sample median and max
for Apple snapshot read/open/fill, fill in an already-open Apple session, and Android
path-based open/fill. Fresh-session samples are not cold filesystem-cache or OS-process starts.
No timings are asserted on a shared host. Tests use no credentials from a device and must not be
pointed at a real vault. No passkey, native UI, authentication prompt, or device memory claims
follow from a passing core test.

For release qualification, exercise the provider via the native credential UI on physical iOS and
Android, in disposable signed test apps on a separate account/profile, after termination and again
warm, with the same synthetic scales and the selected record near the end. Record OS/build/device,
first-fill time, peak provider memory and any memory-pressure termination/refusal; repeat for a
wrong origin and confirm it receives no credential. Separate user-verification time from provider
time. No universal memory cutoff is implied by the crate test.

### Selected fills and record store adoption

Apple's one-shot ABI and Android's existing password reveal now use the same scoped selected
reader after platform verification. Identity/chooser lists, passkey operations and writes are
separate paths; this is not an indexed chooser or a provider-initiated passkey write change.
An absent, reserved, deleted or trashed row, an incorrect origin or requested username, and
a failed unlock do not return a password. On the existing JSON file the reader still scans
sealed rows but does not keep the unrelated bodies. Build with `record-store` to qualify the
indexed file path through the same public entry, using the app's supported SQLite linker
for its target. The in-crate scale witness exercises both stored formats with that feature.

The one-shot Apple path requires ABI 4 in both RightKitSwift's C header and the linked
`rightkit-vault-provider-ffi` static library. For a record-backed native app, enable that
crate's `record-store` feature and Android's `rightkit-android/vault-record-store` with
their matching package pins. Do not point providers at a live engine DB in the Apple App
Group: export the sealed snapshot through the authorized app writer and publish it atomically.
The app must stage the compatible provider snapshot and verify the exact bytes and file type
it is handing to each platform. Local qualification on JSON does not establish indexed native
provider qualification, nor that a release App Group copy uses the indexed format.

### Bounded native chooser hints (record-store)

A native caller that already has opaque identity IDs may call `ops::list_nominated_logins`
after user verification. It checks up to 32 input IDs in one read-only record-store
snapshot: at most one indexed item query per distinct ID, at most 2 MiB in aggregate
sealed item rows, and the existing sealed header limit. It returns only the eligible
login identities, in nomination order; absence, trash and hidden collections are not
suggestions. Input IDs are hints, not authorization: origin and app binding are still
checked, and fill authorizes again. A portable JSON snapshot refuses rather than
silently doing a full scan.

This is not origin discovery and is not wired to an OS chooser that supplies only a
site or app identifier. Origins are inside sealed credential bodies. The existing
full chooser and identity-store refresh therefore remain unbounded in vault size.
An origin-only cold chooser requires a separate reviewed local index with an
explicit privacy/staleness budget, or a native source of candidate IDs. No
plaintext shadow index or new cryptographic format is introduced here.

### Owner-staged encrypted web chooser

The experimental exact-web-origin path uses a separate SQLCipher index containing
only canonical HTTPS origins and record IDs. It is not a new vault format or a sync
artifact. The index is built offline by an already unlocked owner from a pinned
record-store snapshot; callers must provide their own independent random 256-bit
index key via native OS-keystore custody. Keep the index in the device's private,
backup-excluded storage. Never reuse the vault root key or export the index/key to
an agent, browser extension, logging system, backup or server.

Whole-index staging may visit all items once in the owner process. Cold reads after
owner provisioning are indexed, bounded and read-only. The selected record lookup
rechecks the index's record-store incarnation and generation inside the same
transaction that reads the items. Stale/oversized results fail rather than
falling back; the trusted native owner may rebuild or present the full vault UI.
The index does not authorize fill, does not implement passkey discovery and is
not automatically wired into an OS credential provider. Release requires native
key enrolment/rotation, atomic publication with the matching read-only snapshot,
and signed-device latency/memory/security validation.
