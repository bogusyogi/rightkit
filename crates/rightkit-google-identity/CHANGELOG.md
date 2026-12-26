# Changelog

## 0.4.0
- Fix: `Home::access_token_for_sync` said "sign in again" for every failure, also when offline or when Google answered an error. Only a missing, revoked or expired grant says that now. A 5xx answer from Google is `google_unavailable`, no longer `google_http`. Not compiled.

- Additive: `carry`, `CarryStop`, `Home::{status, mail_failure, discover_mail, fetch_mail, calendar_events}`; written, not compiled.
- Requires `rightkit-google-apis` 0.3.0, which removes `discovery::Fault::Text`.

## 0.3.0 (unpublished, `publish = false`)

- `publish = false` removed, and the "deprecated" description replaced: the crate now holds Pulse's Google account home. Depends on `rightkit-google-apis` (`sealed-store`), `rightkit-credentials` 0.5.0, `serde_json` and `tokio` (`rt-multi-thread`, `time`). `package.metadata.rightkit` declares the process-wide runtime (`home.rs`). Not compiled.

Taken on the recommended option of the shape review (decision 9), pending the owner's confirmation.

- BREAKING, deprecated: the duplicate PKCE (`Pkce`, `AuthRequest`, `parse_redirect`), token bodies and `TokenResponse`, base64url codec, in-crate RSA verifier (`rsa.rs`), ID-token verification (`verify_id_token`, `verify_jws_rs256`, `JwkSet`, `validate_claims`, claim types), `RefreshTokenStore` and the unimplemented `IdTokenProvider` seam are deleted in favour of `rightkit-oauth` (feature `google`): `OAuthClient` with `OAuthConfig::google`, `GoogleIdVerifier`, `verify_with_jwks`, `GoogleSession`. Nothing Google-specific remained that `rightkit-oauth` lacks, so the crate only re-exports `rightkit_oauth::google`.
- `publish = false`: no dependant; 0.1.0 stays on crates.io and no new version is published. The only dependency is now `rightkit-oauth` 0.10.5 (`google`). The registry consumer recipe is removed.

## 0.2.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.2.0 — unpublished staging

- BREAKING (D23): public signatures take `rightkit-credentials` 0.4 types (`Store`, `Secret` or the Android keystore bridge), which changes their type identity from 0.2. Requires rightkit-credentials 0.4.0 (unpublished staging).

## 0.1.0 (2026-10-17)

- New crate 0.1.0 (Orthic-Labs/rightkit#162). OAuth PKCE (`Pkce`, `AuthRequest`, `parse_redirect`), token request bodies and `TokenResponse`, ID-token claim decoding and `validate_claims`, `RefreshTokenStore` over rightkit-credentials, `IdTokenProvider` seam for the Android Credential Manager path.
- Unverified: the Google endpoint URLs, the `drive.appdata` scope URL and the accepted issuers come from Google's public documentation as remembered, not from the issue text or a fetched source. Key-set fetching and caching stay with the caller.
- ID-token authentication: `verify_id_token` / `verify_jws_rs256` check RS256 (only) against a caller-supplied `JwkSet` with an in-crate RSA-PKCS1-v1_5 verifier (RFC 7515 A.2 vector tested) and return `VerifiedClaims`; `IdClaims` is renamed `UnverifiedClaims` and grants nothing.
- Not implemented: the Android Credential Manager call itself (needs rightkit-android), browser launch, HTTP, Drive access.
- Not compiled or run when written; verification is the CI run.
