# Changelog

## 0.1.0

- First release (RightPass W5-01). `analyze` / `analyze_with` over `HealthInput` (item id, origins, username, password as `Zeroizing<String>`, age, TOTP flag) give a `HealthReport` of ids, group labels, booleans and scores only.
- Reuse: passwords grouped by a SHA-256 keyed with a random per-call key that is zeroed afterwards and never stored or returned. Duplicates: same normalized origin and username, merged across items that share any pair. Weak: score 0 to 4 with reasons (length, character classes, embedded common-password list with trailing-digit and leet variants, keyboard runs, sequences, repetition, account name inside the password). Old: age at or over a threshold (365 days). Missing 2FA hint: origin on a small embedded list and the item has no TOTP.
- Breach check, opt-in: `BreachChecker` trait, `BreachScanner` (SHA-1, 5-character prefix only, in-memory range cache, padded entries ignored), `DisabledBreachChecker`, `apply_breach_check`. Feature `pwned-http` adds `PwnedPasswords`: `https://api.pwnedpasswords.com/range/{prefix}` with `Add-Padding: true` through a first-party `rightkit-http` client pinned to that host, no proxy, no redirect, no retry.
- Proven by the registry consumer recipe (`ci/consumers/rightkit-vault-health`), offline, with a fake checker. No unit tests, per the 2026-11-03 rule.
