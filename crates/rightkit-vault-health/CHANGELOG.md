# Changelog

## 0.2.1

- `check_up` lays a `HealthReport` out as the check-up screen: ordered sections of item ids (breached, reused, weak, passkey available, two-factor available, duplicate, old) and a `BreachState`, so no surface decides what a `null` means.
- `check_email`, `EmailBreachChecker` and, with `pwned-http`, `pwned::PwnedAccounts`: the opt-in e-mail breach watch by k-anonymity range search, with the owner's own Have I Been Pwned key. Only a 6-character SHA-1 prefix of the address is sent.
- `BreachError` gains `InvalidAddress` and `InvalidKey`.

## 0.2.0

- `Summary` gains `lookups_failed: u32`. `breached` is `null` when no lookup answered, so an unchecked vault is never reported as safe; a lookup that fails leaves its item `null`.
- `Strength` gains `estimate: f64`, the base-2 log of the estimated guesses. The estimate is the cheapest cover by tokens: characters, repeats, sequences and keyboard runs, plausible dates and years, common words with leet substitutions, and the account name. `WeakReason` names are unchanged. `Strength` no longer implements `Eq`, because of the `f64`.
- `TwoFactorSites`: the two-factor site list is versioned (`BUILTIN_VERSION`). `TwoFactorSites::upgrade_from_json` accepts a strictly newer list as JSON, at most 64 KiB and 1024 domains, with no escapes and no other keys. The newer list replaces the one in use in full. No network code is involved. `analyze_with_sites` takes the list in use.
- `advise` and `Advice` (`ChangePassword`, `EnableTwoFactor`, `AddPasskey`, `None`), each with an `AdviceReason`. Age alone never gives `ChangePassword`, and an unchecked breach is never a reason to change a password.
- `scan` with `Consent` (built from the roots the owner chose) and `Limits` (entries and depth). It finds `.env` files, unencrypted private keys, loose key permissions, credentials files and expired JWTs. It reads at most 64 KiB of a file, only to classify it, through a handle that must be the file that was listed, and never returns, logs or keeps content; the read buffer is zeroed in full. An expiry is the top-level `exp` key only. Symbolic links are not followed, `.git`, `node_modules` and `target` are skipped, and a scan that reaches a bound fails instead of returning a partial list.

## 0.1.0

- First release (RightPass W5-01). `analyze` / `analyze_with` over `HealthInput` (item id, origins, username, password as `Zeroizing<String>`, age, TOTP flag) give a `HealthReport` of ids, group labels, booleans and scores only.
- Reuse: passwords grouped by a SHA-256 keyed with a random per-call key that is zeroed afterwards and never stored or returned. Duplicates: same normalized origin and username, merged across items that share any pair. Weak: score 0 to 4 with reasons (length, character classes, embedded common-password list with trailing-digit and leet variants, keyboard runs, sequences, repetition, account name inside the password). Old: age at or over a threshold (365 days). Missing 2FA hint: origin on a small embedded list and the item has no TOTP.
- Breach check, opt-in: `BreachChecker` trait, `BreachScanner` (SHA-1, 5-character prefix only, in-memory range cache, padded entries ignored), `DisabledBreachChecker`, `apply_breach_check`. Feature `pwned-http` adds `PwnedPasswords`: `https://api.pwnedpasswords.com/range/{prefix}` with `Add-Padding: true` through a first-party `rightkit-http` client pinned to that host, no proxy, no redirect, no retry.
- Proven by the registry consumer recipe (`ci/consumers/rightkit-vault-health`), offline, with a fake checker. No unit tests, per the 2026-11-03 rule.
