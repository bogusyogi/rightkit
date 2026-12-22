# Changelog

## 0.2.1

- Requires `rightkit-password-vault` 0.3.0.
- Adds `hmac` 0.13 (PRF) to the dependencies.
- Client extensions, typed: `credProps` (`rk` at registration), `prf` (WebAuthn Level 3: `eval` and `evalByCredential`; salt `SHA-256("WebAuthn PRF" || 0x00 || input)`, value `HMAC-SHA-256(CredRandom, salt)`, with separate user-verified and non-verified secrets drawn at registration), and `largeBlob` (up to 2048 bytes per credential, support reported at registration, read and write on assertion; a write needs user verification). Outputs are in `ClientExtensionResults` on `AttestationResult` and `AssertionResult`, not in `authenticatorData`; unknown extensions are ignored and never echoed.
- `PasskeyCredential` gains optional PRF secrets, the largeBlob and `last_used_at`, all with serde defaults in record version 1: a record written before this release loads unchanged.
- `chooser_entries` builds account chooser rows (label, user name, last use when known, credential ID) from `candidates`, with no key material.
- `supported_algorithms()` returns ES256 only.
- Breaking for struct literals: `CreationOptions` gains `extensions`, `RequestOptions` gains `extensions`, `AttestationResult` and `AssertionResult` gain `client_extension_results`. Set the extension inputs with `Default`.

## 0.2.0 (unpublished)

- Replaces the 0.1.0 passkey-rs adapter (#968), which had no origin, public-suffix or app-binding checks, with a platform-neutral core (RightPass W2-02, bogusyogi/rightkit#2021). `create`, `create_with`, `candidates`, `get`, `PasskeyCredential` (versioned JSON record that keeps unknown fields), `der_signature_from_raw`, `AAGUID`.
- ES256 on P-256 only, `none` attestation, discoverable credentials, hand-written canonical CBOR for the COSE_Key and the attestation object.
- Origin and RP ID checks use the `rightkit-password-vault` matcher (https only, registrable suffix of the origin host, no public suffix or IP, verified app bindings for native callers); repeated for every assertion against the credential's stored RP ID.
- UP and UV flags are set only from the caller's `UserProof`; BE and BS follow the credential, BS never without BE; signature counter is 0 for synced credentials and increments, refused at the maximum, for device-bound ones.
- Written without a compiler in reach: not built or run when staged. The offline consumer is the proof once the gate compiles both.
- No unit tests (RightKit rule).

## 0.1.0

- New crate (#968): `CredentialStore` and `UserVerifier` traits for the consumer, `StoreAdapter` and `VerifierAdapter` onto passkey-authenticator 0.6.0 (`CredentialStore`, `UserValidationMethod`), `authenticator(...)`, `normalize_rp_id`. Built from the published docs.rs signatures of passkey-authenticator 0.6.0 and passkey-types 0.6.0 (not from the source: passkey-rs is not in the local registry cache).
- Unverified until the gate compiles it: the `passkey_types::ctap2` paths for `Aaguid`, `Ctap2Error` and `StatusCode`, the `Ctap2Error` variants `Other`, `UnsupportedOption` and `OperationDenied`, `From<Ctap2Error> for StatusCode`, and the `passkey-crypto` 0.1 `CryptoBackend` path. A compile failure there is a path or variant name, not a design change.
- No unit tests and no synthetic store (Adrian: end-to-end only, no dummy data). RightPass exercises it against its real vault.
