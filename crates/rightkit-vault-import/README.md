# rightkit-vault-import

Import another password manager's export into the RightPass vault, with a report that accounts for every row, and export the vault sealed under a passphrase.

**Status: unreviewed.** Use synthetic data until the reviews required by decision D15 are done. An export file of another manager is plaintext: keep it on an encrypted volume, out of synced folders, and destroy it afterwards (`09_NordPass_Migration.md` steps 2 and 8).

## Formats

| Source | Status | Notes |
| --- | --- | --- |
| NordPass CSV | Supported | Columns are read by header name. The column set is not published by NordPass; an unknown column that holds data is listed as unmapped. Passkeys are not exportable by NordPass. |
| 1Password CSV | Supported | Logins and secure notes (what a 1Password CSV carries). |
| 1Password 1PUX | Supported, partial | Logins, passwords, cards, notes, identities, API credentials, SSH keys; sections and fields. Other categories are rejected by name. Attachments are not read. Passkeys are reported as `must_register_again`. A Password item whose password is in no field that is read is flagged `password_not_found`. |
| Bitwarden JSON (unencrypted) | Supported | Logins, notes, cards, identities, SSH keys, custom fields, FIDO2 credentials (imported as `passkey` items). Encrypted and password-protected exports are refused. |
| Bitwarden CSV | Supported | Logins and notes. Custom fields are kept as secrets, since a CSV does not say which were hidden. |
| KeePass 2.x XML | Supported | File > Export > KeePass XML (2.x). Attachments, history and auto-type are listed as unmapped. |
| KeePass KDBX | Unsupported | No KDBX reader is linked: a `.kdbx` is an encrypted database and reading it needs a maintained KDBX 4 crate whose API and licence were not verifiable offline when this was written. Export XML from KeePass or KeePassXC instead. `import` answers `Error::Unsupported` with that instruction. |
| FIDO Credential Exchange (JSON) | Partial | Version 1.x: basic-auth, totp, note, credit-card, passkey, ssh-key, api-key, custom-fields; other credential types are listed as unmapped. A passkey becomes a passkey item the vault signs with (ES256 only). SSH keys cross as PKCS#8 (Ed25519, ECDSA P-256/384/521, RSA) and are kept as OpenSSH text. |

## Use

```rust
let limits = Limits::default();
let bytes = read_input_file(path, &limits)?;           // bounded, zeroizing
let batch = import(SourceFormat::NordPassCsv, &bytes, &limits)?;
let json = batch.report.to_json()?;                    // names and counts, no secret
let (drafts, report) = batch.into_drafts(&collection_id);
for draft in drafts { vault.save(draft, now)?; }       // or vault.save over the engine
```

## What the report guarantees

- `counts[type]`: `rows = imported + rejected + merged_duplicates + register_again`, and `totals_reconcile` says so.
- `unmapped`: every non-empty source field that has no vault slot, by name, with the item. Values are not kept.
- `must_register_again`: passkeys the source cannot export. No claim is made that they migrated.
- `flagged`: `no_url`, `url_not_https`, `url_no_scheme`, `url_invalid`, `multiple_urls`, `deleted_in_source`, `archived_in_source`, `match_rule_dropped`, `passkey_unrecognised_algorithm`, `password_not_found`.
- `duplicates`: identical items are merged (the first kept); items with the same origin and user name but different content stay side by side.
- `password_flags`: `weak` and `reused` booleans only (a length-and-variety heuristic, not a strength meter).
- `folders`: source folder path to item count. Nothing is assigned; choose tag or collection.

Custom source fields are stored as `custom.<label>`. Card security codes are the secret `cvc`: the agent policy must treat `cvc` (and card `number`, `pin`) as never available to an agent.

## Not covered

- Interrupted-import safety: parsing writes nothing. A host that saves the drafts must make the save loop restartable (for example by saving into a fresh staging collection and discarding it on failure); `source_id` is kept as a field where the source had one.
- Parser intermediates made by `serde_json` and the standard library while parsing are freed, not overwritten.
- Attachments, password history, sharing settings and one-time-code seeds that a source does not put in its export.

## Export

`export_encrypted(&items, passphrase, KdfParams::recommended())` returns JSON (`rightkit-vault-export/1`: Argon2id salt and cost, XChaCha20-Poly1305 nonce and ciphertext; the header is authenticated). `import_encrypted_export` reads it back. `plaintext_csv_for_migration(&items, PlaintextAck::i_understand_this_writes_every_secret_unencrypted())` is the only plaintext path.
