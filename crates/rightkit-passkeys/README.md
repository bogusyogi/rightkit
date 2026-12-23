# rightkit-passkey

The pure, platform-neutral core of a passkey (FIDO2 / WebAuthn) software authenticator for Right Suite apps. The Apple extension, the Android provider and the browser extension do their own prompting and OS plumbing and call this for everything that has to be byte-exact; the Windows plugin's COM server and prompt are in `plugin::win`.

**Status: unreviewed.** No independent security review has been done. Use synthetic credentials until one has passed.

## What it does

- `create` / `create_with`: a discoverable ES256 (P-256, COSE -7) credential, `none` attestation, `authenticatorData = rpIdHash || flags || signCount || AAGUID || credIdLen || credId || COSE_Key`, the COSE_Key in canonical CBOR (`{1:2, 3:-7, -1:1, -2:x, -3:y}`, 77 bytes), the attestation object, and the SPKI for `getPublicKey()`.
- `candidates` / `chooser_entries` / `get`: the allow-list filter or the discoverable list, the account chooser rows (label, user name, last use when known, credential ID; no key material), and an assertion: ES256 over `authenticatorData || clientDataHash`, ASN.1 DER with minimal integers.
- `supported_algorithms()`: ES256 (-7) only.
- `PasskeyCredential`: credential ID (16-64 random bytes), RP ID, user handle, user name and display name, the private key and the PRF secrets as zeroizing bytes (never returned by an accessor), sign count and policy, `created_at`, `discoverable`, BE and BS, `last_used_at`, the largeBlob. `to_json_bytes` / `from_json_bytes` are a versioned (`v: 1`) record; a newer version is refused and unknown fields are kept across a read and a write.
- Client extensions, typed in `CreationExtensions` and `RequestExtensions`, with outputs in `ClientExtensionResults`: `credProps`, `prf` and `largeBlob` (see below).

## Rules it enforces

- **Caller and RP ID** go through the credential matcher of `rightkit-password-vault` (`WebOrigin::parse`, `validate_rp_id`): https only (loopback http only under `MatchPolicy::allow_loopback`), the RP ID is the origin's host or a dotted suffix of it, never a public suffix, a single label or an IP address. The caller supplies the public suffix list. An absent RP ID defaults to the origin's host and is validated the same way. A native app must be one of the apps the relying party's verified bindings list (the platform fetches and checks Digital Asset Links or the Apple and Windows equivalents; an empty list refuses). Validation runs before any key is read and again for every assertion, which also requires the RP ID to equal the credential's stored RP ID.
- **UP and UV** come only from the `UserProof` the caller passes after it ran the prompt. `Verification` implies presence. Every ceremony needs presence; `userVerification: required` without proof of verification is an error, never a flag; `discouraged` with proof still reports UV truthfully.
- **BE and BS**: synced credentials are BE=1 with BS set by the caller; device-bound credentials are 0 and 0. BS without BE cannot exist, in memory or in a record.
- **Signature counter policy**: backup-eligible credentials report 0 forever (a counter shared across devices would go backwards and look like a clone; WebAuthn lets a relying party ignore a 0 counter on a multi-device credential). Device-bound credentials add 1 per assertion, applied to the credential in `get`; the caller persists it before releasing the result. At `u32::MAX` the assertion is refused, not wrapped. A record that pairs the wrong policy with its flags is refused on load.
- **Attestation** is `none`, with an all-zero AAGUID (`AAGUID`): nothing is faked. No AAGUID is registered yet.
- **Client data**: `ClientData::Hash` for a platform-built `clientDataJSON` (Android, a cross-origin frame, a browser), or `ClientData::FromOrigin` to build `{"type","challenge","origin","crossOrigin":false}` from the validated origin (web, top-level frame only; challenge 16-1024 bytes).

## Client extensions

- **Where outputs go.** `credProps`, `prf` and `largeBlob` results are client extension outputs: they are returned beside the response in `ClientExtensionResults` on `AttestationResult` and `AssertionResult`. They are not written into `authenticatorData`, no authenticator extension map is written, and the `ED` flag (0x80) is never set.
- **Unknown extensions** have no field, so they are ignored and never echoed.
- **`credProps`** at registration reports `rk`, whether the credential is discoverable.
- **`prf`** (WebAuthn Level 3). Salt: `SHA-256("WebAuthn PRF" || 0x00 || input)`. Value: `HMAC-SHA-256(CredRandom, salt)`. Each credential holds two random 32-byte `CredRandom` secrets, one used when the assertion is user-verified and one when it is not, so a presence-only ceremony never yields the verified value. The secrets are drawn at registration when `prf` is requested, and stored in the record. A credential without them (an older record, or one made without `prf`) returns no PRF output. At assertion, an `evalByCredential` entry for the credential that answers replaces `eval` for that credential only. Registration reports `enabled: true`, and returns values only when `eval` was given.
- **`largeBlob`**. A credential created with `largeBlob` reports `supported: true` and holds one blob of at most 2048 bytes (`MAX_LARGE_BLOB_LEN`). A read returns the stored blob. A write needs user verification and is refused without it; a longer blob is refused; a credential without largeBlob support reports `written: false` and stores nothing. The write is stored only after the signature is made.
- **Last use.** A successful assertion records `last_used_at` from the caller's `now_unix`, with the counter.

The core reads no clock, opens no file and holds no state. The caller passes `now_unix`, the existing credentials and the chosen credential.

## Windows plugin codec (`plugin`)

`rightkit_passkeys::plugin` holds a platform passkey plugin authenticator. The codec and the ceremonies are pure: no OS call, no clock, no key, no file. The host rules, the daemon connection and the Windows glue are in `plugin::host`, `plugin::daemon` and `plugin::win`. The app supplies only its class id, names, framing and wording.

- `plugin::cbor`: `decode` reads one CBOR value. It refuses indefinite lengths, tags, nesting deeper than 8, more than 4096 items, lengths beyond the bytes left, trailing bytes and a repeated map key (`Value::int_keyed` and `Value::text_keyed` refuse a repeat too). The writers (`uint`, `int`, `bstr`, `tstr`, `array_header`, `map_header`, `boolean`) emit shortest-form, definite heads.
- `plugin::request`: `decode_make_credential` and `decode_get_assertion` take the CTAP2 map, with or without its one-byte command, and return typed requests. A request over 64 KiB, a malformed field, a non-boolean option or a repeated key is `Malformed`. A creation with no public-key algorithm, or `up = false` on either operation, is `Unsupported`. An allow list whose entries are all of another type or too long reports `allow_requested` with an empty `allow`, so a caller can answer "no credential" rather than "any credential".
- `plugin::response`: `make_credential_response` (`none` attestation), `get_assertion_response` (user handle only when given), `authenticator_info`, and `ResponseFraming` (bare map, or a leading 0x00 status byte). The framing is the caller's choice; it is not a constant of this crate.
- `plugin::verify`: `key_kind` accepts only a CNG RSA public key of at least 2048 bits (with exactly the blob's length) or a CNG P-256 ECC public key, and refuses everything else. `request_digest` is SHA-256 of the bytes as delivered. `signature_in_bounds` accepts 1 to `MAX_SIGNATURE_BYTES` (1024) bytes. The RSA-PSS salt length is `PSS_SALT_BYTES` (32).

- `plugin::answer`: the WebAuthn checks on an answer from the signing service. `check_authenticator_data` binds the RP ID hash (ASCII, lower-cased; a non-ASCII RP ID is refused), requires UP and UV, and requires the attested-credential flag exactly for a creation. `check_attested_credential` requires the registered AAGUID and the reported credential id. `check_requested_credential` requires the asked-for id. `check_der_signature` accepts only a SEQUENCE of 8 to 72 bytes, the P-256 `ECDSA-Sig-Value` range. Each returns `AnswerError`, and the caller releases nothing on an error.
- `plugin::engine`: the `Engine` seam over the connection to the signing service, `EngineFailure`, and `Methods`, the four method names the app supplies. `Methods` and `ResponseFraming` are the only service and platform choices in `Deps`; nothing here names a method. `parse_status`, `parse_candidates`, `parse_created` and `parse_assertion` cross-check each answer against the request with `plugin::answer` and release nothing on a failure. `PROOF_VERIFICATION` is the only `user_proof` the package sends.
- `plugin::ceremony`: `make_credential` and `get_assertion` in the order the plugin enforces, `vault_unlocked`, and the in-flight `Registry` (a transaction id is used once, and `CancelToken` stops an operation between steps). `RequestVerifier` and `Prompter` are the seams for the OS signature check and the person's verification, which must be bound to the request. A `Refusal` maps to one HRESULT by `Refusal::hresult`, and `for_display` strips control and bidirectional characters from relying-party text before a prompt.

- `plugin::host`: the portable rules of a plugin host: `Activity` (idle exit), `bounded_len` for OS buffers, `CachedKeyVerifier` (the OS key is refetched once, and a fetched key is kept only after it verified), `VerifiedPrompter` (key, prompt, cancel checks, signature check) and the registration results.
- `plugin::daemon` (Windows, macOS, Linux): `DaemonEngine`, one verified `rightkit-daemon` connection to the sibling program the app names; only the four names in `Methods` are sent.
- `plugin::win` (Windows): `serve` with `ServerOptions`, `register`, `unregister`, `status` and `show_notice`: the COM server, the CNG signature check, the Windows Hello prompt and the `webauthn.dll` binding.

The app supplies its class id, display name, service and program names, method names, framing and wording. An unverified key blob, an unknown shape or a signature outside these bounds must make the caller refuse, never verify anyway.

## Not here

The Windows MSIX package, the Apple credential provider extension, the Android Credential Manager service, fetching app-binding files, the vault and its encryption, sync, Credential Exchange import and export, attestation formats other than `none`, algorithms other than ES256 (an offered list without -7 gets an explicit refusal), and the CTAP authenticator-side hmac-secret and largeBlob commands (the client extension outputs above are computed by this core directly).

## Proof

Unit tests in each module cover the RFC 4231 HMAC-SHA-256 vectors, a PRF value computed independently in the test, the verified and presence outputs differing, `evalByCredential` precedence, a record written without the new fields still loading, the largeBlob bound and its refusals, and the PRF secrets staying out of `Debug`. The offline consumer (`consumers/rightkit-passkey`) reproduces a fixed-key creation byte for byte from vectors written out in the consumer (RFC 6979 A.2.5 key, the published SHA-256 of `example.com`), verifies assertions with p256, and checks the refusals.
