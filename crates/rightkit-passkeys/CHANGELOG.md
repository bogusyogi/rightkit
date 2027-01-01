# Changelog

## 0.3.0

- **Breaking:** `rightkit-password-vault` is no longer a dependency. The credential matcher moved here from that crate unchanged, as the public module `matcher` (every rule, refusal and test corpus). `AppId`, `MatchPolicy`, `PublicSuffixList`, `Refusal` and `WebOrigin` are still at the crate root but are now this crate's own types, so a vault that shares them re-exports them from here.

## 0.2.7

- `refresh_backup_state`: a sign-in reports the credential's current backup state.
- `ExchangedPasskey`, `PasskeyCredential::from_exchange` and `to_exchange`: the FIDO Credential Exchange passkey members (PKCS#8 key, `hmacCredentials`, DEFLATE largeBlob). A device-bound credential is not exported; an algorithm other than ES256 is `UnsupportedAlgorithm`.
- Plugin: a creation against a locked vault asks `vault.passkey.unlock` once, after the OS signature verified; the status call Windows polls is unchanged. The vault connection sends that method with a 120 second deadline.
- Plugin: several matching passkeys open an account chooser (`Prompter::choose`, on Windows one Yes/No/Cancel box per account, closed if Windows cancels the request) instead of declining.
- Plugin (`win::sync_passkeys`): gives Windows the passkey list from `vault.passkey.all`, at server start and before it leaves. It needs `user_handle` in that answer and changes nothing without it.
- `PasskeyCredential::rename` sets the user name and display name, for the current-user-details signal and an owner edit.
- `CreationExtensions::from_json`, `RequestExtensions::from_json` and `ClientExtensionResults::to_json`: the WebAuthn JSON form of `credProps`, `prf` and `largeBlob`.

## 0.2.6

- `plugin::win` (`com::read_operation`): requires `request.request_type == 1` (`WEBAUTHN_PLUGIN_REQUEST_TYPE_CTAP2_CBOR`) and returns `Refusal::Unsupported` (`NTE_NOT_SUPPORTED`) for any other request type.
- `plugin::win` (`com::IPluginAuthenticator::cancel_operation`): catches panics across the COM ABI boundary matching `make_credential`, `get_assertion`, and `get_lock_status`.
- `plugin::host` and `plugin::win::run_provider`: adds non-interactive `--quiet` and `--json` reporting modes (`ProviderInvocation`, `ProviderOutput`, `ProviderReport`, parent-console attachment when stdio is not redirected) so headless runs do not block on `MessageBoxW`; activates the COM server whenever the first argument is `-PluginActivated` regardless of trailing OS arguments (such as `-Embedding`) without showing a dialog, while rejecting trailing unknown CLI arguments on registration/status commands (or `-PluginActivated` in any non-first position) with exit code 2.
- `plugin::win` (`ffi`): requires every allocating `webauthn.dll` export to pair with its matching `free_*` export during dynamic resolution so partial export tables fail closed (`ApiError::Missing`), and adds the Windows build-floor diagnostic helpers (`WindowsBuild`, `MIN_WINDOWS_BUILD`, `BuildFloorDiagnostic`, `diagnose_missing_exports`, `detected_windows_build`, `build_floor_diagnostic`, floor `>= 10.0.26100.6725`).

## 0.2.5
- Additive, not compiled: `plugin::engine::Methods::VAULT`, the vault engine's four passkey method names, moved from the RightPass Windows provider.
## 0.2.4

- New on desktop: `plugin::host` (activity count, idle exit, verified prompt), `plugin::daemon` (one verified connection with a method allowlist) and, on Windows only, `plugin::win` (the passkey plugin COM server, signature check, prompt and registration). The app passes its class id, names, framing and wording.
- `unsafe` stays forbidden everywhere except `plugin::win`.
- On Windows, `plugin::win::run_provider` is the whole provider program: argument, registration calls, server and exit code. The app passes its names, engine and every word.
- `plugin::host`: `clsid_from_text` reads a class id in a const, `ProviderCommand` reads the program's argument.

## 0.2.3

- `plugin::engine::classify` maps a service's error code to `EngineFailure`, so every host reads the codes the same way.

## 0.2.2

- Adds `plugin::ceremony`, the two passkey ceremonies moved out of the Windows app: `make_credential` and `get_assertion` in the enforced order, `vault_unlocked`, the in-flight `Registry` with its replay guard and `CancelToken`, the `RequestVerifier` and `Prompter` seams with `Prompt` and `Verdict`, the `Refusal` codes with `hresult()`, the `E_*` and `NTE_*` values, and `for_display`. `Deps` takes the app's `Methods` and `ResponseFraming`, so the package names no service method and no product.
- Adds `plugin::engine`, the `Engine` seam over the app's connection, `EngineFailure`, `Methods` (the four method names the app supplies), `PROOF_VERIFICATION`, the wire parameter builders, and the strict parsers of the service's answers (`parse_status`, `parse_candidates`, `parse_created`, `parse_assertion`).
- No change to the existing `plugin` codec, `plugin::answer` or the crate's top-level API.

## 0.2.1

- Adds `plugin::answer`, the WebAuthn checks on the signing service's answers (RP ID hash, UP and UV, the attested-credential flag, the registered AAGUID and reported credential id, the requested credential, and the P-256 DER signature shape), moved out of the Windows app. Each check returns `AnswerError` and releases nothing on refusal.

- Adds `plugin`, the codec of a platform passkey plugin authenticator, moved out of the Windows app so that the business rules are in one place: `plugin::cbor` (a bounded CBOR reader that refuses indefinite lengths, tags, deep or oversize documents and repeated keys, and a shortest-form writer), `plugin::request` (`decode_make_credential` and `decode_get_assertion`, with the `MAX_REQUEST_BYTES` bound and the unsupported-means-refused rules), `plugin::response` (makeCredential and getAssertion responses, `authenticatorGetInfo`, and `ResponseFraming`), and `plugin::verify` (`key_kind` for CNG RSA and P-256 key blobs, `request_digest` as SHA-256 of the request bytes, `signature_in_bounds` with `MAX_SIGNATURE_BYTES`).
- The plugin codec has its own unit tests, including hostile input, repeated keys, the allow-list rule that an unusable list is not an empty one, and the refusal of a silent creation or assertion.
- Requires `rightkit-password-vault` 0.3.0.
- Adds `hmac` 0.13 (PRF) to the dependencies.
- Client extensions, typed: `credProps` (`rk` at registration), `prf` (WebAuthn Level 3: `eval` and `evalByCredential`; salt `SHA-256("WebAuthn PRF" || 0x00 || input)`, value `HMAC-SHA-256(CredRandom, salt)`, with separate user-verified and non-verified secrets drawn at registration), and `largeBlob` (up to 2048 bytes per credential, support reported at registration, read and write on assertion; a write needs user verification). Outputs are in `ClientExtensionResults` on `AttestationResult` and `AssertionResult`, not in `authenticatorData`; unknown extensions are ignored and never echoed.
- `PasskeyCredential` gains optional PRF secrets, the largeBlob and `last_used_at`, all with serde defaults in record version 1: a record written before this release loads unchanged.
- `chooser_entries` builds account chooser rows (label, user name, last use when known, credential ID) from `candidates`, with no key material.
- `supported_algorithms()` returns ES256 only.
- Breaking for struct literals: `CreationOptions` gains `extensions`, `RequestOptions` gains `extensions`, `AttestationResult` and `AssertionResult` gain `client_extension_results`. Set the extension inputs with `Default`.

## 0.2.0 (unpublished)

- Replaces the 0.1.0 passkey-rs adapter (#968), which had no origin, public-suffix or app-binding checks, with a platform-neutral core (W2-02, bogusyogi/rightkit#2021). `create`, `create_with`, `candidates`, `get`, `PasskeyCredential` (versioned JSON record that keeps unknown fields), `der_signature_from_raw`, `AAGUID`.
- ES256 on P-256 only, `none` attestation, discoverable credentials, hand-written canonical CBOR for the COSE_Key and the attestation object.
- Origin and RP ID checks use the `rightkit-password-vault` matcher (https only, registrable suffix of the origin host, no public suffix or IP, verified app bindings for native callers); repeated for every assertion against the credential's stored RP ID.
- UP and UV flags are set only from the caller's `UserProof`; BE and BS follow the credential, BS never without BE; signature counter is 0 for synced credentials and increments, refused at the maximum, for device-bound ones.
- Written without a compiler in reach: not built or run when staged. The offline consumer is the proof once the gate compiles both.
- No unit tests (RightKit rule).

## 0.1.0

- New crate (#968): `CredentialStore` and `UserVerifier` traits for the consumer, `StoreAdapter` and `VerifierAdapter` onto passkey-authenticator 0.6.0 (`CredentialStore`, `UserValidationMethod`), `authenticator(...)`, `normalize_rp_id`. Built from the published docs.rs signatures of passkey-authenticator 0.6.0 and passkey-types 0.6.0 (not from the source: passkey-rs is not in the local registry cache).
- Unverified until the gate compiles it: the `passkey_types::ctap2` paths for `Aaguid`, `Ctap2Error` and `StatusCode`, the `Ctap2Error` variants `Other`, `UnsupportedOption` and `OperationDenied`, `From<Ctap2Error> for StatusCode`, and the `passkey-crypto` 0.1 `CryptoBackend` path. A compile failure there is a path or variant name, not a design change.
- No unit tests and no synthetic store (Adrian: end-to-end only, no dummy data). A consumer exercises it against its real vault.
