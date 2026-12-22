# rightkit-vault-health

Vault health for RightPass: which items reuse a password, duplicate another login, have a weak or old password, or sit on a site that offers two-factor sign-in. Everything runs in memory on the device. The report holds item ids, group labels, booleans and scores. It never holds a password, a hash or a hash prefix.

```rust
use rightkit_vault_health::{analyze, advise, HealthInput};
let report = analyze(&inputs);          // inputs built by the engine from the unlocked vault
let json = serde_json::to_string(&report)?;
let next = report.items.iter().map(|h| advise(h, &[])).collect::<Vec<_>>();
```

## Checks

| Field | Meaning |
| --- | --- |
| `reused_group` | `reuse-N` when two or more items share a password. Grouping uses a SHA-256 keyed with a fresh random key per call; key and digests are zeroed before `analyze` returns. Labels are ordinals, not derived from the password. |
| `duplicate_group` | `dup-N` when items share a normalized origin and username (case-insensitive; the host only, with scheme, port, path, trailing slash and a leading `www.` ignored; an item with several origins joins every group any of them matches). |
| `weak_score`, `weak`, `weak_reasons` | Score 0 (trivial) to 4 (strong) from `estimate`, the base-2 log of the estimated guesses. The estimate is the cheapest cover of the password by tokens: one character from the classes present, a repeat, sequence or keyboard run (two characters' worth), a plausible date or year, a word from the embedded common list (about 350 entries, with trailing digit/symbol stripping and leet variants undone), or the account name. A password that is itself a common word scores 0. This is a heuristic in the spirit of zxcvbn, not zxcvbn: no dictionaries beyond the embedded list, no spatial graphs beyond QWERTY rows. `weak` is score below 2. |
| `old` | `age_secs` at or over `Options::old_after_secs` (default 365 days). The engine supplies the age; `analyze` reads no clock. |
| `missing_2fa_hint` | An origin is on the site list that offers 2FA and the item carries no TOTP. A hint, not a fact about the account. The list is versioned; `TwoFactorSites::upgrade_from_json` takes a strictly newer list, and `analyze_with_sites` uses it. |
| `breached` | `null` unless the opt-in breach check ran and answered for this item. `null` is never read as safe. |
| `summary.breached` | `null` when no lookup answered; otherwise the count of items found in the corpus. |
| `summary.lookups_failed` | Lookups that failed for a reason other than the check being off. Those items stay `null`. |

## Advice

`advise(item, origins)` returns one `Advice` per item, with the reason code that produced it: `ChangePassword` (breached, weak or reused), then `AddPasskey` or `EnableTwoFactor` for a missing second factor, otherwise `None`. Age alone never gives `ChangePassword`. A `null` breach is not a reason to change a password.

## Development files

`scan(&Consent, &Limits)` looks for `.env` files, unencrypted private keys, loose key permissions, credentials files and expired JWTs under the roots the owner chose. `Consent::new` takes those roots explicitly and refuses a missing root, a file or a symbolic link as a root. A finding holds only its path and kind. The scan reads at most 64 KiB of a file, only to classify it; it never returns, logs or keeps content. Symbolic links are not followed, the walk stays inside the roots, `.git`, `node_modules` and `target` are skipped, and a scan that reaches its entry or depth limit fails rather than returning a partial list.

## Breach check

Off by default. The engine owns the switch: it passes a `BreachChecker` or none. `DisabledBreachChecker` refuses every query, so no network code runs. `BreachScanner` hashes with SHA-1, passes only the first 5 hex characters to the checker, matches the 35-character suffix locally, ignores padding entries (count 0), and caches ranges in memory only (bounded, never persisted). With feature `pwned-http`, `PwnedPasswords` sends `GET https://api.pwnedpasswords.com/range/{prefix}` with `Add-Padding: true` and nothing else about the password or the item, through a `rightkit-http` first-party client pinned to that host (HTTPS only, public addresses, no proxy, no redirect, no retry).

## Engine methods (proposed, not implemented here)

- `vault.health.report {}` -> `{ items: [{ item_id, reused_group?, duplicate_group?, weak_score, weak, weak_reasons: [...], breached: bool|null, old, missing_2fa_hint }], summary: {...} }`. The engine builds `HealthInput`s from the unlocked vault (revealing passwords inside the engine only), runs `analyze`, and returns the report. Needs an unlocked vault; never a secret in the reply.
- `vault.health.breach_check { enabled: bool }` -> `{ enabled }`. Persists the owner's opt-in setting (in the settings file, not the vault). When false, the engine uses `DisabledBreachChecker`.
- `vault.health.breach_scan {}` -> the same report with `breached` filled. Refused with a typed error when not enabled. Only the 5-character prefixes leave the device. The engine shows the owner what is sent before the first enablement.
- `vault.health.status {}` -> `{ breach_check_enabled, last_scan_at? }`.

Limits: the breach check tells the network that some password hashes share a prefix with the one asked; padding hides how many real entries match. A failed or refused lookup gives `null`, never `false`.
