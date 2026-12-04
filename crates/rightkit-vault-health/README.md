# rightkit-vault-health

Vault health for RightPass (W5-01): which items reuse a password, duplicate another login, have a weak or old password, or sit on a site that offers two-factor sign-in. Everything runs in memory on the device. The report holds item ids, group labels, booleans and scores. It never holds a password, a hash or a hash prefix.

```rust
use rightkit_vault_health::{analyze, HealthInput};
let report = analyze(&inputs);          // inputs built by the engine from the unlocked vault
let json = serde_json::to_string(&report)?;
```

## Checks

| Field | Meaning |
| --- | --- |
| `reused_group` | `reuse-N` when two or more items share a password. Grouping uses a SHA-256 keyed with a fresh random key per call; key and digests are zeroed before `analyze` returns. Labels are ordinals, not derived from the password. |
| `duplicate_group` | `dup-N` when items share a normalized origin and username (case-insensitive; the host only, with scheme, port, path, trailing slash and a leading `www.` ignored; an item with several origins joins every group any of them matches). |
| `weak_score`, `weak`, `weak_reasons` | Score 0 (trivial) to 4 (strong) from an entropy estimate that charges a keyboard run, sequence or repetition as two characters, caps a short, common or account-name password, and treats the embedded common list (about 300 entries, lowercase text, with trailing digit/symbol stripping and leet variants) as score 0. This is a heuristic in the spirit of zxcvbn, not zxcvbn: no dictionaries beyond the embedded list, no spatial graphs beyond QWERTY rows. `weak` is score below 2. |
| `old` | `age_secs` at or over `Options::old_after_secs` (default 365 days). The engine supplies the age; the crate reads no clock. |
| `missing_2fa_hint` | An origin is on a small embedded list of sites that offer 2FA and the item carries no TOTP. A hint, not a fact about the account. |
| `breached` | `null` unless the opt-in breach check ran; then `true`, `false`, or `null` for an item whose lookup failed. |

## Breach check

Off by default. The engine owns the switch: it passes a `BreachChecker` or none. `DisabledBreachChecker` refuses every query, so no network code runs. `BreachScanner` hashes with SHA-1, passes only the first 5 hex characters to the checker, matches the 35-character suffix locally, ignores padding entries (count 0), and caches ranges in memory only (bounded, never persisted). With feature `pwned-http`, `PwnedPasswords` sends `GET https://api.pwnedpasswords.com/range/{prefix}` with `Add-Padding: true` and nothing else about the password or the item, through a `rightkit-http` first-party client pinned to that host (HTTPS only, public addresses, no proxy, no redirect, no retry).

## Engine methods (proposed, not implemented here)

- `vault.health.report {}` -> `{ items: [{ item_id, reused_group?, duplicate_group?, weak_score, weak, weak_reasons: [...], breached: bool|null, old, missing_2fa_hint }], summary: {...} }`. The engine builds `HealthInput`s from the unlocked vault (revealing passwords inside the engine only), runs `analyze`, and returns the report. Needs an unlocked vault; never a secret in the reply.
- `vault.health.breach_check { enabled: bool }` -> `{ enabled }`. Persists the owner's opt-in setting (in the settings file, not the vault). When false, the engine uses `DisabledBreachChecker`.
- `vault.health.breach_scan {}` -> the same report with `breached` filled. Refused with a typed error when not enabled. Only the 5-character prefixes leave the device. The engine shows the owner what is sent before the first enablement.
- `vault.health.status {}` -> `{ breach_check_enabled, last_scan_at? }`.

Limits: the breach check tells the network that some password hashes share a prefix with the one asked; padding hides how many real entries match. A failed or refused lookup gives `null`, never `false`.
