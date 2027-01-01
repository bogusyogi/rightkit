# Changelog

## 0.2.7 (unreleased)

- Needs `rightkit-passkeys` 0.3.0.

## 0.2.6

- `commit::DetailedPlan` names the rows behind `already_present` and `other_password` (`present_rows`, `other_rows`).

## 0.2.5

- Items of the reserved agent collection no longer count as the owner's copy: they do not make an import skip a row, and a plan does not count them. An export leaves them out, and one made before is read without them (`notes` says how many).

## 0.2.4

- Credential Exchange SSH keys are written as the standard's `keyType` and unencrypted PKCS#8 `privateKey` (a protected key is opened with the item's passphrase) and read back into OpenSSH text. One that cannot be converted stays in labelled fields and is reported.
- A passkey read from a Credential Exchange file or a Bitwarden JSON export becomes a passkey item the vault can sign with. Before, it was saved without the record the passkey store reads. One that cannot be carried (another algorithm, a damaged key, a credential id outside 16 to 64 bytes) is listed under `must_register_again` (Credential Exchange) or keeps the source's values only (Bitwarden).
- `to_cxf` writes a vault passkey with its private key, PRF secrets and largeBlob, and follows the Proposed Standard of 14 August 2025: `username` (not `userName`), header `exporterRpId` and `timestamp`, one account holding every item with collections naming them by id, `string` field types, `totp` with Base32 secret, period, digits and algorithm, and `androidApps` in a scope. Both the old and the new layout are read.
- A duplicate passkey is one with the same relying party and credential id; a second passkey for one account is saved.
- An imported credential id is stored in unpadded base64url whatever the source wrote. A passkey item with no record is exported only if its values make a whole passkey. One that stays behind is listed with its kind. A Bitwarden signature counter or `discoverable: false` that the record does not hold is listed as unmapped. One-time-code settings the vault cannot read keep the bare seed and are listed.

## 0.2.3

- Fixed: `commit::plan` and `commit::commit` match collections case-insensitively (`trim().to_lowercase()`, preferring exact-case matches and reporting ambiguous matches) to align with `Vault::add_collection`.
- Fixed: placement, title, origins, collection name, and item metadata validation now runs before counting `to_save`, indexing pending records for deduplication, or creating collections in `FolderMode::Collections`, so preview matches commit and rejected items never mask duplicates or leave empty collections.
- Additive: `commit::DetailedPlan` and `commit::plan_detailed` expose per-item placement validation failures during preview.

## 0.2.2

- **Fixed: a 1PUX API credential without its token and an SSH key without its private key are marked and counted like a login without a password; notes, cards and identities are not.** Not compiled.
- **Fixed: every 1PUX category takes its password from `details.password`, else the login field designated `password` (`type` or `fieldType`), else a concealed section field that says password; a login with none is marked `password_not_found` and the report notes how many came without one.** Not compiled.
- **Fixed: a 1PUX Password item with no readable password is marked `password_not_found`; a 1PUX field that only mentions passkeys keeps its value; a note-only KeePass entry is a note and large KeePass XML files are read in linear time; Dashlane `payments`, `ids`, `personalInfo` and `otpUrl` are read; Proton extra one-time-code seeds are kept and attached files no longer refuse the export zip.** Not compiled.
- **Fixed: a Keeper CSV was read one column off.** The file starts with the folder. The password was stored as the web address, a plain field that lists and searches show, the login name as the password, and notes were lost. Folder and shared folder are kept now, and `TFC:Keeper` is read as the seed of the one-time codes. Delete the items from an earlier Keeper import, which still hold the password in `source_url`, then import again. Not compiled. (audit 032-1)
- **Fixed: a file of another shape picked as Keeper CSV could put a password in a plain field.** Another export's header row, a row of fewer than 6 cells, or a web address in the password column with none in the URL column now refuses the whole file. Keeper's own header row is skipped, custom cells that do not pair up reject their row, and the report names an empty custom field by its position. Not compiled.
- **Fixed: a KeePass XML `TOTP Seed` or `TimeOtp-Secret` that was not protected was kept as a plain field.** It is a secret now. Items imported before must be deleted and imported again. Not compiled.
- **Fixed: a 1Password (1PUX) or Proton Pass archive with two entries of one name is refused.** Only the last of them was read, so the import could leave one out without a word.

## 0.2.1

- Requires `rightkit-password-vault` 0.3.3.
- Fixed: `commit::commit` rewrote the whole vault file for every item, so an import of 10,000 items outlasted the engine's 30-second answer limit and stopped partway. It now writes once. An error means that nothing was saved.

## 0.2.0

- Requires `rightkit-password-vault` 0.3.0.
- **Breaking:** `ImportedItem` has `meta` (tags, sections, template, favourite). `SourceFormat` has new formats.
- Reads KeePass KDBX 3.1 and 4 (password, key file or both), password-protected Bitwarden JSON, and Apple Passwords, Chrome, Firefox, LastPass, Dashlane, Keeper, Proton Pass and RoboForm exports. A database that asks for more than 1 GiB of memory, or for far more work than a real one, is refused before any key is derived.
- `commit::plan` and `commit::commit`: put a batch in a vault, saving only what is missing. The same account with other content is never overwritten or dropped without a report.
- `to_cxf` writes a FIDO Credential Exchange document and lists every field it could not carry. `export_encrypted_reported` does the same for the sealed export, which now keeps item details. `to_cxf` takes the exporting app's name.
- Attached files are not exported. `not_carried` names each one, and their keys are left out of every export.
- An item counts as already present only when the vault's copy has every one of its origins.

## 0.1.1

- Aligned `rightkit-password-vault` dependency to `0.2.4` for compatibility with TOTP and CAS edit support (RightPass RP-C42..RP-C46).

## 0.1.0

- First release (RightPass W3-05). `import(format, bytes, &Limits)` reads NordPass CSV, 1Password CSV and 1PUX, Bitwarden CSV and unencrypted JSON, KeePass 2.x XML and FIDO Credential Exchange JSON (version 1.x, partial: draft specification) into an `ImportBatch` of `ImportedItem`s (the vault's `ItemKind`, title, username, exact https origins, fields, secrets; `into_draft` gives the `ItemDraft`) and an `ImportReport`.
- The report accounts for every source row: counts per item type that reconcile (`rows = imported + rejected + merged_duplicates + register_again`), rejected rows with reasons, `unmapped` source fields by name per item, `must_register_again` passkeys, flagged URLs (no URL, not https, no scheme, invalid, several), exact duplicates merged, same-origin-and-username items kept side by side, weak and reused password booleans, folders with counts. It holds no secret value and nothing derived from one but those two booleans.
- URLs are reduced to an exact https origin by the vault's own `Origin::parse`; anything else is kept as text in `source_url` and flagged, never guessed. Bitwarden URI match rules are not carried over (they would loosen exact-origin matching) and are flagged `match_rule_dropped`.
- Bounds: `Limits` (file size, rows, field length, archive entries); a zip entry is inflated through a size-capped reader, deflate only. Errors name a line or a record and never carry source content.
- Secrets are `SecretString`s, CSV cells zeroizing strings, parsed JSON trees overwritten on drop.
- KDBX: not read (`Error::Unsupported`); the KeePass 2.x XML export is. Encrypted and password-protected Bitwarden JSON: refused by name.
- Export: `export_encrypted` (JSON items sealed with XChaCha20-Poly1305 under an Argon2id key from a passphrase of 12 or more characters, versioned authenticated header `rightkit-vault-export/1`), `import_encrypted_export` (restore), `collect_from_vault`. The only plaintext path is `plaintext_csv_for_migration`, which needs a `PlaintextAck` and writes no file.
- Unreviewed: neither the export format nor the parsers have had an independent review. No unit tests; proven by the registry consumer recipe (`ci/consumers/rightkit-vault-import`), offline, on synthetic exports.
