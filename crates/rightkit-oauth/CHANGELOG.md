# Changelog

## 0.11.3
- **Security**: `GoogleSession::sign_in_loopback` refuses an authorization URL that fails `check_authorization_url` before its closure opens it. Not compiled.
- Fixed, not compiled: a loopback request on a path other than the redirect path (a favicon, a probe) gets 404 Not Found, not the sign-in success page.
- Fixed, not compiled: a token lifetime sent in quotes or as a decimal is read; a dead grant is reported as such even when its record cannot be removed; a helper program that leaves a child behind cannot hang a sign-in; `GatewayExchange` prints no field values.
- Security (not compiled): marking a rejected Google token happens under the refresh lock; waiting for that lock ends after 90 s; on Linux the lock lies in the user's cache folder, not in the shared temporary one.
- Fixed (not compiled): a connection that closes or stalls before its request line no longer ends the sign-in wait.
- Security (not compiled): every endpoint, redirect, gateway and browser URL is read with `rightkit_http::parse_url_target` (requires `rightkit-http` 0.4.4); a URL it cannot read is refused.

- Security (not compiled): `http://localhost:80@evil.example` passed as loopback and opened in the browser over cleartext.
- A stray local request with a wrong or missing state no longer aborts a loopback sign-in; the wait goes on to its deadline. Not compiled.

## 0.11.2
- Fixed: a refresh token of only spaces is refused again; the earlier one is kept.
- #1128: `authorization_request_for` checks the whole host of `redirect_uri`, so a lookalike such as `http://127.0.0.1.example.com` is refused. Not compiled.

- #1128: `OAuthClient::exchange_form` and `OAuthClient::parse_token_response` let a host send the `exchange_code` request over its own transport. `exchange_code` is unchanged. `rightkit-llm` needs a release that has them. Not compiled.

## 0.11.1

- Added `server::ServerStoreAdapter<S: server::TokenStore>` (feature `server`): presents a server-mode store (`SealedFileTokenStore`, `KeychainTokenStore` or any other `server::TokenStore`) as the crate-root `TokenStore`, for one fixed provider name, so a `credentials::Resolver` or `rightkit-google-apis`'s `Google::with_store` can run over the sealed file store. Failures map to `OAuthError::Storage("token store unavailable")` (or `NeedsReauth` when the store asks for reauthorization); `Debug` prints `ServerStoreAdapter { [redacted] }`. No token, key or path reaches an error, a log or `Debug`. No existing item changed.

## 0.11.0

- Requires `rightkit-http` 0.4.0 (a breaking release), so this release is breaking too.

## 0.10.5

- Manifest only: dependency requirements and workspace metadata changed since 0.10.4 was published; no source change.

## 0.10.4 (unpublished)

- Added async gateway calls on `rightkit_http::AsyncClient` behind feature `gateway-async` (#697): `GatewayExchange::exchange_async`, `exchange_tokens_async`, `exchange_raw_async` and `refresh_async`. Same request body, redaction, `NeedsReauth` mapping and token parsing as the blocking calls; the blocking calls are unchanged.
- Added `GatewayExchange::with_insecure_host(endpoint, host)` (#697): accepts plain `http://` for exactly `host` when `host` is the endpoint's own host (LAN gateway the operator configured). Off by default; every other host keeps the loopback-only rule. `with_refresh_endpoint` on the same instance applies the same allowance for that host. It is a constructor because the endpoint is validated when it is set.

## 0.10.3 (unpublished)

- Added `OAuthClient::authorization_request_for(redirect_uri, verifier)` (#1128): an `AuthorizationRequest` for a caller-chosen redirect and an external PKCE verifier (RFC 7636, 43 to 128 unreserved characters). `redirect_uri` must be https or http on `127.0.0.1`, `localhost` or `[::1]`. The state is generated here. Finish with the existing `exchange_code` after the user pastes the code, for when the loopback port is busy.

## 0.10.2 (unpublished)

- Added `CallbackListener::wait_post_json_with(timeout, cancel, allowed_origin, validate)` (#700). `validate` runs on the posted object after the `state` check; an `Err(reason)` is answered `400` with that text and the wait continues, so the browser never sees success for a body the caller discards. `wait_post_json` is unchanged in behaviour and delegates with an always-`Ok` validator.

## 0.10.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.10.0 — unpublished staging

- BREAKING: `SecretTokenStore` (`src/credentials.rs:25-26`) and `SecretTokenStore::new(store: rightkit_credentials::Store)` (`src/credentials.rs:30`) take the `rightkit-credentials` 0.4 `Store`, which changes its identity from 0.3. The dependency is 0.4.1 (`Cargo.toml:44`); published 0.9.0 pins `rightkit-credentials ^0.3.0`. Gated behind feature `secrets` (`src/lib.rs:24-25`, `Cargo.toml:17`). Requires rightkit-credentials 0.4.1 on crates.io (0.4.0 is yanked); publish it before this crate.
- Fixed: a stored token whose `expires_in` or `obtained_at` is present but malformed is refused as unreadable instead of being treated as never expiring.
- Fixed: a stored `expires_in` above 10 years (`MAX_STORED_EXPIRES_IN_SECS`, `src/token_codec.rs`) or whose deadline overflows `obtained_at` is refused on decode, and `TokenSet::is_expired` treats an overflowing deadline as expired (`src/lib.rs`) instead of never expiring.
- Otherwise source-identical to published 0.9.0 (`src/`, `tests/`, `examples/`); README corrected for the Linux backend and the server-mode version pin.

## 0.9.0 — 2026-10-18

- BREAKING (D23): public signatures take `rightkit-credentials` 0.3 types (`Store`, `Secret` or the Android keystore bridge), which changes their type identity from 0.2. Requires rightkit-credentials 0.3.0.

## 0.8.0 (2026-10-17)

Orthic-Labs/rightkit#586, #587, #588, #589, #600 (CodeRight and MailRight ports). Additive: every existing call behaves as before; `OAuthConfig`, `CallbackOptions` and `LoopbackHost` keep their shapes, and the new settings sit behind builder methods on private fields. Endpoint URLs are now parsed, not prefix-checked: userinfo, backslashes and whitespace are refused, and plain `http` is accepted only for the exact hosts `127.0.0.1`, `[::1]`, `localhost`. Not built or run locally.

- #586: `OAuthClient::with_token_param(name, value)` (builder, returns `Result`) appends extra parameters (RFC 8707 `resource`, `scope`) to the code-exchange and refresh bodies; `OAuthClient::new` refuses names the client sets itself. `OAuthClient::with_revocation_url(url)` (builder, returns `Result`) and `OAuthClient::revoke(&Secret, Option<TokenTypeHint>)` (RFC 7009; token scrubbed from errors). `LoopbackAuthorization::wait_code(timeout, cancel)` returns the bare code and the `AuthorizationRequest`; `finish_loopback` now uses it (same behaviour, plus cancel support).
- #587: `callback::CallbackBind` (`CallbackListener::bind_with`): `redirect_host(host)` (spelling of `redirect_uri`'s host; loopback listeners accept only `localhost`, `127.0.0.1`, `[::1]`) and `custom_bind_address(IpAddr)`, an explicit opt-in to bind a non-default address; multicast refused, unspecified needs `redirect_host`. `CallbackListener::bind(state, CallbackOptions)` is unchanged. `OAuthClient::begin_loopback` is unchanged and still binds `127.0.0.1` only.
- #588: `CallbackListener::wait_post_json(timeout, cancel, allowed_origin)` for a CORS-preflighted JSON POST callback: exact origin, exact path, constant-time `state` in the JSON body, `OPTIONS` handling with `Access-Control-Allow-Origin` and Private-Network headers, 64 KiB body cap, ignore-and-continue for everything else. New `callback::MAX_POST_BODY`.
- #589: `GatewayExchange::exchange_tokens` (`GatewayTokens { token_set, extra }`, `Debug` hides values), `exchange_raw` (the whole JSON object), `with_refresh_endpoint` and `refresh(http, &Secret, extra_fields, cancel)` (401 or `invalid_grant`, also when sent with HTTP 200, is `NeedsReauth`; a response without a refresh token keeps the one sent).
- #600: `MemoryTokenStore`, an in-process `TokenStore` for `credentials::Resolver`.
- Orthic-Labs/rightkit#194 needed no change: it is already implemented in 0.7.0 (see below).
- Unverified: the Command Code and Hermes gateway wire formats are taken from the issue text, not from provider documentation.

## 0.8.0 (unpublished)

Orthic-Labs/rightkit#279: sign-in always opens the user's default browser, never an in-app webview. Not built or run locally.

- Add `browser` module: `BrowserOpener`, `SystemBrowser` (OS default handler, argv only), `SignInSurface` (default browser, Android Custom Tab, iOS `ASWebAuthenticationSession`, embedded webview), `check_authorization_url` (https, or loopback http; no whitespace/control/quote characters). Docs cover Sign in with Apple and the mobile surfaces.
- Add `OAuthClient::sign_in_with_browser` and `GoogleSession::sign_in_default_browser`.
- Add `OAuthError::EmbeddedWebviewRefused` and `OAuthError::UnsafeAuthorizationUrl` (the enum is `#[non_exhaustive]`).
- `finish_loopback` now accepts only a request on the exact redirect path (other paths get 404 and are ignored until the deadline), and compares `state` in constant time.

## 0.7.0 (unpublished)

Orthic-Labs/rightkit#194: what the PostRight engine needs for Mastodon and X OAuth with refresh. All additions are under the `server` feature; nothing existing changed except two new `ServerAuthError` variants (`RegistrationFailure`, `StoreNotDurable`) (the enum is `#[non_exhaustive]`). `rightkit-daemon` moves its pin to `0.7.0`.

- Add `server::KeychainTokenStore` (needs `server` + `secrets`, on by default): a cross-platform durable `TokenStore` over the OS credential store (macOS Keychain, Windows Credential Manager) via `rightkit-credentials`, keyed by `(account, provider)`. A file lock in a caller-chosen per-user directory serializes get/refresh/put across processes. `SealedFileTokenStore` is unchanged.
- Add `server::FilePendingStateStore`: a durable `PendingStateStore` shared by processes, so `begin` and `complete` can run in separate CLI invocations. AES-256-GCM sealed record per state, bound to its file name and expiry, under a directory lock; `take` deletes before decrypting (single use, even when corrupt); expired records are purged on insert; capacity bounded. `with_keychain_key` keeps the sealing key in the OS credential store.
- Add `ServerAuthFlow::refresh_token(provider, &Secret)`: refresh from a bare refresh token, independent of any stored `TokenSet`. The returned set carries the rotated refresh token when the provider sends one, else the one passed in.
- Add `ServerAuthFlow::refresh_token_and_store(store, account, provider, &Secret)`: the same under the store lock with an atomic replacement of the stored set (rotated token included); `RefreshPersistence` still returns the new tokens when the write fails; `invalid_grant` deletes the stored set only if it still holds the rejected token.
- Add presets `ServerProvider::mastodon(instance, ..)`, `x_confidential(..)`, `x_public(..)`, `with_default_scopes`, and `register_mastodon_app` (`POST {instance}/api/v1/apps`, JSON body) returning `RegisteredApp { client_id, client_secret, .. }` (redacted `Debug`). New `ServerAuthError::RegistrationFailure { status }`.
- `refresh_token_and_store` re-reads the stored set under the lock: if its refresh token differs from the one passed in (another process already rotated it) the stored set is returned and the stale token is never spent, so a rotated grant is not double-spent. When the provider rejects the grant, a failed read or delete no longer replaces `ReauthRequired` with `Storage`.
- Add `ServerAuthError::StoreNotDurable`. `KeychainTokenStore::new` and `FilePendingStateStore::with_keychain_key` return it when the credential store is not durable (`Store::is_durable()` is false: a tripped guard put it in memory or deny mode) instead of silently losing rotated tokens or the cross-process pending key.
- `KeychainTokenStore` and `FilePendingStateStore::with_keychain_key` need the `secrets` feature (on by default). Consumers that set `default-features = false` must add `features = ["server", "secrets"]` to use them; without `secrets` they do not exist.
- Unverified, see the preset docs: Mastodon PKCE enforcement per version, and the default scope lists.

## 0.6.0 (unpublished)

Includes everything listed as 0.5.1 below (never published) plus the Google sign-in work of Orthic-Labs/rightkit#162.

- **Breaking (0.x minor):** `TokenSet` gains `id_token: Option<Secret>`, filled from the token response (a refresh that omits it keeps the previous one), redacted in `Debug`, and written to the stored form (`"id"`; older stored values still load). Struct literals must add the field. Server mode (`server` feature) clears it, so its stored tokens are unchanged. `rightkit-daemon` moves its pin to `0.6.0`.
- Add `OAuthConfig::google_signin` and `GOOGLE_SIGNIN_SCOPES` (openid, email, drive.appdata).
- Add opt-in `google` feature (implies `secrets`): `google::GoogleIdVerifier` (RS256 ID-token check against Google's JWKS: signature, issuer, audience/azp, expiry, iat/nbf, subject, nonce) and `google::GoogleSession` (loopback sign-in with PKCE S256 and a nonce, drive.appdata and refresh-token checks before storing, refreshing `access_token`, `rejected`, `identity`, `generation`, `sign_out`). Glue to rightkit-sync's `DriveTokenSource` is in the README; no dependency between the crates.

## 0.5.1 (never published; folded into 0.6.0)

Additive: nothing existing changed; `begin_loopback` / `finish_loopback` behave as in 0.5.0.

- New `pkce` module: RFC 7636 `S256`-only helpers. `PkceVerifier::generate` (32 CSPRNG octets, 43 base64url chars), `PkceVerifier::parse` / `validate_verifier` (43 to 128 chars of `[A-Za-z0-9-._~]`), `challenge_s256`, `Pkce::generate`, `generate_state`, `base64url_encode` and `constant_time_eq`. There is no `plain` method. Verifiers redact in `Debug`.
- New `callback` module: `CallbackListener`, a tolerant single-use loopback redirect listener per RFC 8252. Binds `127.0.0.1`, `[::1]` or both on an ephemeral (or fixed) port; answers and ignores favicon, CORS preflight, non-GET, other-path, malformed, stalled and wrong-or-missing-`state` requests; checks `state` in constant time; `wait` takes a bounded timeout and an optional `CancelToken` (so a manual paste can win the race) and consumes the listener, which closes on return.
- New `gateway` module: `GatewayExchange` posts `{"code", "code_verifier", ...extra fields}` as JSON to an HTTPS gateway through `rightkit-http` and parses a strictly typed JSON token response into a `TokenSet`. Extra fields carry values such as `redirect_uri` or an RFC 8707 `resource`. The code and verifier are registered as request secrets and scrubbed from errors; tokens never appear in errors or `Debug`.


## 0.5.0

- Republished on the renamed dependencies: `rightkit-child-process` (was `rightkit-process`), `rightkit-credentials` (was `rightkit-secrets`). The 0.4.0 on crates.io was packaged before the renames and still named the old crates.
- **Breaking (0.x minor):** `SecretTokenStore::new` takes a `rightkit_credentials::Store`.
## 0.4.0

- **Breaking (0.x minor):** public dependencies raised: `rightkit-http` 0.3, `rightkit-secrets` 0.2 and `rightkit-process` 0.4. `OAuthError::Http(HttpError)` and `CredentialStore::new(rightkit_secrets::Store)` expose them, so callers must use matching versions.

- **Fixed:** token-endpoint and device-poll provider errors no longer repeat credentials the client submitted. The refresh token, device code, authorization code, PKCE verifier and client secret are registered as secrets on the request (`Request::secret_form`), and the provider's `error` and `error_description` are scrubbed to `[redacted]` before `OAuthError::Provider` is built, on both the non-2xx and the HTTP 200 provider-error paths. Requires the unreleased `rightkit-http` additions (`secret_form`, `scrub`).

## 0.3.1 - 2026-10-10

- Drop the `base64` and `subtle` dependencies from the `server` feature. HTTP Basic credentials use an in-crate padded standard-alphabet encoder next to the existing `base64url` helper (one shared encoder, sized so it never reallocates), and state/provider/account/binding comparisons use `ring::hmac::verify` over fixed-key HMAC-SHA256 tags (`ring` is already a `server` dependency; `ring::constant_time` is deprecated in ring 0.17, so the public HMAC verify is the constant-time comparison). `base64` stays as a dev-dependency, the independent reference for tests.
- Move `libc` to a `cfg(unix)` target dependency (still optional, still enabled by `server`); Windows builds no longer resolve it.
- No public API changes.

## 0.3.0 — staged, unpublished

- Add opt-in `server` feature for framework-agnostic daemon OAuth, public HTTPS callbacks,
  S256 PKCE, bounded single-use state, OIDC validator integration & coordinated refresh.
- Add configurable provider descriptors, account/provider token-store adapters & Unix
  AES-256-GCM file persistence with authenticated binding, private files & atomic replacement.
- Add optional `server-example` Axum adapter; callback requires authenticated account/route context.
- Add `complete_bound` to reject callback account/provider mismatches before spending codes.
  Raw `complete` requires equivalent host browser-session/provider checks.
- Reject public clients without PKCE, redirect-following HTTP clients & absent/zero connect deadlines.
- Wipe OAuth-owned temporary credentials, JSON, callback & pending buffers; redact provider Debug.
  README documents opaque dependency allocations & host key/memory responsibilities.
- Reject symlink/non-regular/multiply-linked files, foreign ownership & exposed permissions;
  use no-follow/nonblocking opens & recheck root privacy.
- `ServerAuthError::RefreshPersistence.tokens` is `Box<TokenSet>` to keep errors small.
  Borrow for persistence or dereference to recover ownership; no Clippy suppression.
- Pending/callback/authorization records implement `Drop` for wiping; borrow fields or use
  `std::mem::take` when extracting ownership. Desktop API remains unchanged.
- Include server sources, Axum example, tests, README & changelog in crate package.
  Gate desktop integration tests by their features so disabled-feature builds validate cleanly.
