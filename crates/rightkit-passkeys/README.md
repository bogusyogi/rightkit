# rightkit-passkey

The pure, platform-neutral core of a passkey (FIDO2 / WebAuthn) software authenticator for Right Suite apps. The Windows plugin, the Apple extension, the Android provider and the browser extension do their own prompting and OS plumbing and call this for everything that has to be byte-exact.

**Status: unreviewed.** No independent security review has been done. Use synthetic credentials until one has passed.

## What it does

- `create` / `create_with`: a discoverable ES256 (P-256, COSE -7) credential, `none` attestation, `authenticatorData = rpIdHash || flags || signCount || AAGUID || credIdLen || credId || COSE_Key`, the COSE_Key in canonical CBOR (`{1:2, 3:-7, -1:1, -2:x, -3:y}`, 77 bytes), the attestation object, and the SPKI for `getPublicKey()`.
- `candidates` / `get`: the allow-list filter or the discoverable list, and an assertion: ES256 over `authenticatorData || clientDataHash`, ASN.1 DER with minimal integers.
- `PasskeyCredential`: credential ID (16-64 random bytes), RP ID, user handle, user name and display name, the private key as zeroizing bytes (never returned by an accessor), sign count and policy, `created_at`, `discoverable`, BE and BS. `to_json_bytes` / `from_json_bytes` are a versioned (`v: 1`) record; a newer version is refused and unknown fields are kept across a read and a write.

## Rules it enforces

- **Caller and RP ID** go through the credential matcher of `rightkit-password-vault` (`WebOrigin::parse`, `validate_rp_id`): https only (loopback http only under `MatchPolicy::allow_loopback`), the RP ID is the origin's host or a dotted suffix of it, never a public suffix, a single label or an IP address. The caller supplies the public suffix list. An absent RP ID defaults to the origin's host and is validated the same way. A native app must be one of the apps the relying party's verified bindings list (the platform fetches and checks Digital Asset Links or the Apple and Windows equivalents; an empty list refuses). Validation runs before any key is read and again for every assertion, which also requires the RP ID to equal the credential's stored RP ID.
- **UP and UV** come only from the `UserProof` the caller passes after it ran the prompt. `Verification` implies presence. Every ceremony needs presence; `userVerification: required` without proof of verification is an error, never a flag; `discouraged` with proof still reports UV truthfully.
- **BE and BS**: synced credentials are BE=1 with BS set by the caller; device-bound credentials are 0 and 0. BS without BE cannot exist, in memory or in a record.
- **Signature counter policy**: backup-eligible credentials report 0 forever (a counter shared across devices would go backwards and look like a clone; WebAuthn lets a relying party ignore a 0 counter on a multi-device credential). Device-bound credentials add 1 per assertion, applied to the credential in `get`; the caller persists it before releasing the result. At `u32::MAX` the assertion is refused, not wrapped. A record that pairs the wrong policy with its flags is refused on load.
- **Attestation** is `none`, with an all-zero AAGUID (`AAGUID`): nothing is faked. RightPass has no registered AAGUID yet.
- **Client data**: `ClientData::Hash` for a platform-built `clientDataJSON` (Android, a cross-origin frame, a browser), or `ClientData::FromOrigin` to build `{"type","challenge","origin","crossOrigin":false}` from the validated origin (web, top-level frame only; challenge 16-1024 bytes).

The core reads no clock, opens no file and holds no state. The caller passes `now_unix`, the existing credentials and the chosen credential.

## Not here

The OS prompt, Windows MSIX/COM plugin glue, the Apple credential provider extension, the Android Credential Manager service, fetching app-binding files, the vault and its encryption, sync, Credential Exchange import and export, attestation formats other than `none`, algorithms other than ES256 (an offered list without -7 gets an explicit refusal), and extension outputs (`credProps`, `prf`, `largeBlob`).

## Proof

The offline consumer (`consumers/rightkit-passkey`) reproduces a fixed-key creation byte for byte from vectors written out in the consumer (RFC 6979 A.2.5 key, the published SHA-256 of `example.com`), verifies assertions with p256, and checks the refusals. No unit tests, per the RightKit rule.
