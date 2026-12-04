# rightkit-vault-import 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-vault-import =0.1.0` (and `rightkit-password-vault =0.2.0`) exactly. It runs `src/main.rs`, which exits non-zero on the first failed assertion. Fixtures in `fixtures/` are synthetic and small; the 1PUX zip is built in memory from `fixtures/onepassword.export.data.json`.

## What it proves

- For NordPass CSV, 1Password CSV and 1PUX, Bitwarden JSON and CSV, KeePass 2.x XML and FIDO Credential Exchange JSON: the counts per type (and `totals_reconcile`), the mapping into the vault item shape (kind, user name, exact https origin, fields, secrets), rejected rows with reasons and line or record, passkeys listed as `must_register_again`, and that every source field with no place in the item is named under `unmapped` with its item.
- URLs: an http URL, a URL list and a missing URL are flagged and never become an origin; a path is kept as text.
- Duplicates: identical rows fold into the first; the same site and user with another password stay side by side. Weak and reused passwords appear as booleans only.
- No secret in any report: the report JSON of every format holds none of the fixture secrets (including values from password history and from rejected rows), and an item's `Debug` shows none.
- Bounds: file size, row count, field length, zip entry size (a small archive that inflates past the limit) and zip entry count; errors name a line or record and carry no source content.
- Refusals: a `.kdbx` file, an encrypted or password-protected Bitwarden JSON, inner-protected KeePass XML, a DOCTYPE, an unsupported CXF version.
- Every imported draft saves into a real vault (temporary directory) and matches only its exact origin.
- Export: the sealed export round-trips, opens only with the passphrase, fails on an altered header or ciphertext, holds no plaintext; `plaintext_csv_for_migration` is the only plaintext path.

## What it deliberately does not prove

- The parsers against the real applications' exports (the fixtures follow the documented and observed layouts, not a captured export).
- KDBX, attachments, and one-time-code seeds a source leaves out.
- The export format against an independent review.

State: one vault file under the OS temporary directory, removed at the end; one small input file, removed. No network, no process, no user data.
