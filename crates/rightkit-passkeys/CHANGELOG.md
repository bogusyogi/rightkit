# Changelog

## 0.2.1

- Requires `rightkit-password-vault` 0.3.0.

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
