# rightkit-vault-health 0.1.0 registry consumer

Standalone consumer, outside the workspace. Staged with a path dependency; once the crate is published it pins `rightkit-vault-health =0.1.0` exactly and runs `src/main.rs` through the offline directory registry. The program exits non-zero on the first failed assertion.

All items and passwords are synthetic, written in the source. No network, no file, no process. The default features are used, so the `pwned-http` code is not even compiled.

## What it proves

- Items sharing a password get one `reuse-N` label and the others none. Items sharing a site and username (case, trailing slash and `www.` ignored) get one `dup-N` label.
- Scores: a common word, a keyboard run with a sequence, a short password and a repetition score 0 or 1 with the matching reasons; a long mixed password and a passphrase score 3 or 4; a password holding the username is capped at 2.
- Old is true only at or past the threshold; the missing-2FA hint is set for a listed site without TOTP and cleared by TOTP or an unlisted site.
- The serialized report contains none of the fixture passwords, none of their SHA-1 hashes and none of their 5-character prefixes.
- The breach check through a fake checker: the checker sees only 5-character uppercase hex prefixes; two items with one password cost one query (cache); padding entries (count 0) are never a match; a checker error leaves `null`, not `false`; `DisabledBreachChecker` leaves every item `null` with no query made.

## What it deliberately does not prove

- The real Pwned Passwords service or `rightkit-http` behavior (feature `pwned-http`): that needs a network run on a real machine.
- Zeroization of memory: by construction (`Zeroizing`), not measured.
