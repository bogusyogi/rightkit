# rightkit-password-vault

A local encrypted credential vault for a password manager: one file that opens only with the account password and a device-held Secret Key.

**Status: unreviewed.** The key hierarchy and file format (`rightkit-password-vault/1`) have had no independent cryptographic review. Use synthetic data until one has passed.

## What it does

- `Vault::create(path, password, first_collection, kdf)` writes a new vault and returns it unlocked with an `EmergencyKit` (the account id and the `SecretKey`). It never overwrites a file.
- `Vault::open(path)` reads a vault, locked. `unlock(password, &secret_key)` opens it; a wrong password, a wrong Secret Key and an altered file all answer `Error::UnlockFailed`. `lock()` drops every key.
- `add_collection`, `collections`: groups of items, each with its own key.
- `save(ItemDraft, now)` creates an item or writes a new revision under a fresh item key. `list` and `get` return `ItemSummary`, which names an item's secret fields but never holds their values. `reveal(id, field)` returns one secret as a `SecretString`. `delete` removes an item.
- `matches_for(page_url)`: the items saved for exactly that https origin. `Origin::parse` and `fills_on` are the rule: same host and port, nothing looser. Userinfo, non-https, non-ASCII hosts and malformed ports are refused.
- `change_password(new, &secret_key)` re-wraps the root key under a new salt.
- `generate_password(PasswordOptions)`: uniform random choice, at least one character of each chosen class, look-alike characters left out.
- `policy::authorize(now, &request, resource_id, &principal, &grants)`: the pure decision for an agent or workload request. Default deny. A connector call must match one grant's host, method and path template. An agent is never allowed plaintext, credential management or a run profile, whatever its grants say.

## Engine command set (feature `engine`)

`engine::VaultCommands::new(path, kdf, key_store)` is the vault as a `rightkit-job-queue` `CommandSet`, so an app's engine adds it to its dispatcher and gets the `vault.*` methods (`status`, `create`, `unlock`, `lock`, `change_password`, `collections`, `collection.add`, `list`, `get`, `matches`, `reveal`, `save`, `delete`, `generate`). It owns the vault and its lock state for the life of the process. Summaries carry no secret value; a secret crosses only as the answer to `vault.reveal` or `vault.generate`, and `vault.create` returns the Secret Key once for the Emergency Kit.

The host says where the device Secret Key is kept by implementing `engine::SecretKeyStore`. Feature `os-keystore` adds `engine::OsKeyStore`, which keeps it in the OS credential store through `rightkit-credentials`. A device with no stored Secret Key answers `secret_key_needed` until the owner types it from the kit.

## Keys

| Key | Made from | Protects |
| --- | --- | --- |
| Account Unlock Key | Argon2id over the password, then HKDF-SHA256 keyed by the Secret Key. Never stored | The root key |
| Account Root Key | Random | Collection keys |
| Collection key | Random, one per collection | Item keys and the collection name |
| Item key | Random, one per item revision | The item body |

Every sealed value is XChaCha20-Poly1305 with a fresh random nonce. Its associated data binds the format, account, purpose, collection, item and revision, so a record moved to another slot fails authentication. `KdfParams` is bounded both ways: a file asking for less than 19 MiB or more than 1 GiB of Argon2id memory is refused.

## What the file shows

Item ids, revision counters, update times and which collection an item is in. Kind, title, user name, origins, fields, secrets and collection names are sealed.

## Not here

- Sync, sharing, device rosters and recovery beyond the Secret Key.
- Passkeys (`rightkit-passkeys`) and OS-bound key release (`rightkit-credentials` `protected-key`). A host keeps the Secret Key with `SecretKey::expose_bytes` and `from_bytes` in its own credential store.
- Tombstones and history: `delete` removes the item from the file.
- Protection against code running as the same OS user while the vault is unlocked.

## Dependencies

`argon2`, `chacha20poly1305`, `hkdf`, `sha2`, `getrandom`, `zeroize`, `serde`, `serde_json`, `thiserror`, and `rightkit-fs` for the private atomic write. Optional: `rightkit-job-queue` (`engine`), `rightkit-credentials` (`os-keystore`).
