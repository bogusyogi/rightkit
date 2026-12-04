# rightkit-passkey 0.1.0 offline consumer

Standalone package outside the RightKit workspace; `rightkit-passkey` is a path dependency while staged (the registry recipe pins `=0.1.0` once published). No committed `Cargo.lock`. Extra dependencies: `p256`, `sha2`, `zeroize`, `serde_json`, used to verify the crate's output independently.

Proves, with each check printing `ok:` or `FAIL:` (any FAIL exits 1):

- A fixed-key creation (RFC 6979 A.2.5 P-256 key, rpIdHash of `example.com`) reproduces the authenticatorData, COSE_Key, `none` attestation object and SPKI byte for byte; the vectors are written out in `src/main.rs`, not read from the crate.
- DER signature encoding against the RFC 6979 sample signature (both integers padded) and a leading-zero case.
- An assertion verifies with p256 over `authData || SHA-256(clientDataJSON)`, and fails over altered data or another key.
- UV flag is absent without proof of verification; `required` without proof is refused; no proof of presence is refused.
- Refused: wrong origin, http origin, suffix-trick origin, public-suffix RP IDs (TLD, `co.uk`, `github.io`), sibling and child RP IDs, IP origin, unbound or wrongly signed app, app without RP ID, RS256-only request, bad user handle and challenge, excluded credential, a credential used from another origin.
- Counters: 0 for synced credentials, 1 then 2 for device-bound ones, refusal at `u32::MAX`.
- The stored record: version, unknown-field round trip, refusal of a newer version, an RS256 record, a zero key, short ids, padded base64, BS without BE and wrong counter policy; Debug redacts the key.

Not proved here: live OS integration (the platform work items), and the matcher's own corpus (`rightkit-password-vault`'s consumer).
