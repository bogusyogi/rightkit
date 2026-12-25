# Changelog

## 0.4.5
- What the candidate holds on top of the published 0.4.4.

## 0.4.4

Security. Not compiled.

- `first_party_path_prefix` given a URL scopes that URL's host; given a host it cannot read, the policy refuses every host.
- A host named in a rule (`allow_if`, `allow_host_of`, first-party, path prefix, private resolution) is read by the same parser as a URL's host, so another spelling of an address still names it; one that cannot be read is dropped. A first-party list left empty admits nothing.
- The same holds for the host given to `resolve_vetted`, `resolve_vetted_async` and the transports' resolvers: the IPv4 spelling rule reads it as written, everything else reads it as the URL parser does (IDNA, percent escapes, every trailing dot), and one it cannot read (`""`, `.`, `not a host`) is `AddressDenied`.
- Hosts were split out of URLs by hand, so a host the transport decodes (`allowed%2Eexample`, IDNA spellings) or a URL the splitter could not read skipped `first_party_path_prefix` and was still sent. Trust decisions on a URL now parse with the `url` crate (new dependency, no feature needed).
- New `parse_url_target`, `UrlTarget`, `UrlRefusal` and `canonical_url_host`.
- The rule in both clients: a URL is parsed once, when the request or a redirect hop is taken in; every decision (HTTPS only, address policy, path and credential scopes, proxy route, redirect origins, redaction) reads that `url::Url`, and that object, never the caller's string, is what reqwest or ureq is given. `https:metadata.goog` was judged as host `https` and sent to `metadata.goog`.
- A request URL not written `scheme://host` is `InvalidRequest`. A legacy or percent-encoded IPv4 spelling is refused unless `allow_legacy_ipv4`.
- The blocking client therefore sends what the async client sends: host lowercased and IDNA encoded, default port dropped, `..` resolved, unsafe characters percent-encoded, `user:password@` percent-decoded into `Basic` authorization. `final_url` is that URL.
- `check_url_path` and `CredentialScope::allows`, given a string another transport will send, refuse one that cannot be read or that two parsers would read differently: whitespace, a control character or a backslash anywhere, no `//`, a percent-encoded or non-ASCII host (write an internationalised host as `xn--`), a legacy IPv4 spelling. `ws` and `wss` URLs are judged by path.
- `ApprovedOrigins`, `allow_host_of`, first-party hosts and redirect origins compare canonical hosts (IDNA, percent escapes, IPv4 and IPv6 spellings folded).
- Userinfo is redacted however the URL is written (`https:user:pw@host` reached logs).
- `ProxyMode::SystemForUrl` reads its URL with the same parser.
- `validate_public_https_url` reports a backslash before `@` as `Malformed` (was `Credentials`), and refuses malformed numeric hosts (`1.2.3.4.5`), percent-encoded IPv4 with a port, and spellings that only fold to an address or a local name (`１２７.０.０.１`, `printer。local`).
- `ensure_public_http_url` refuses `localhost..`, a host the `url` crate cannot read (bad punycode) and non-ASCII symbols in userinfo.
- Additive (not compiled): `netpolicy::hard_block` is public, for `rightkit-browser`.
- Security (not compiled): both clients refuse, as `AddressDenied`, a caller's `Host` header naming another host or port than the URL of that hop (a redirect elsewhere included); secrets are scrubbed before a URL is rewritten and also as it percent-encodes them; `ProxyMode` `Debug` hides `user:pw@` with or without a scheme.

## 0.4.3

- A caller that needs HTTP/2 could not have it; `ClientConfig::http2` with the new `http2` feature now offers it on the async client, off by default. A `ClientConfig` literal without `..` must add the field. Not compiled.
- An HTTP/2 connection that died (sleep, network change) could be reused by every retry; one that does not answer a ping is now closed. Not compiled.

## 0.4.2

Behaviour fixes (audit R2 W2-02; findings F05 and F16b; Adrian, 7 December 2026: "F05: never retry before the server's Retry-After. Over the cap, return the error with the wait time. Validate the retry config. Minor bump."; bogusyogi/rightkit#2099).

- F05: a retry is never sent before the server's `Retry-After`. `RetryPolicy::delay` no longer cuts a Retry-After to `max_retry_after`, and a Retry-After longer than `max_retry_after` always ends the retry loop: the call returns the response, or `HttpError::Status` with the full `retry_after`, for the caller to schedule (`QuotaSchedule`). `defer_over_cap` is ignored and now defaults to `true`; `defers()` no longer reads it. Before, the default slept 30 s and asked again, early, while the server's wait was still running.
- `RetryPolicy::validate()` and `RetryPolicyError` (additive). Both clients validate the configured policy when built (`Client::try_new`, `AsyncClient::new`; `Client::new` records it as its configuration error) and each request's own policy before the first attempt, and refuse an invalid one with `HttpError::InvalidRequest`: `max_attempts` 0, a multiplier below 1.0 or not finite, jitter outside 0.0 to 1.0, `initial_backoff` above `max_backoff`, a per-kind budget of 0, a retry status outside 100 to 599, or `honor_retry_after: false`.
- F16b: `Secret` overwrites its bytes with zeros when dropped.

## 0.4.1

- Released with the `rightkit-fs` 0.5 dependency already on main (the published previous version still required `rightkit-fs` ^0.4, so consumers carried two `rightkit-fs` versions; bogusyogi/pulse#643).

## 0.4.0

- `ClientConfig::single_deadline(timeout)` and `Client::try_new_or_direct(config)`: one overall deadline per call (phase limits cleared, `request_timeout` and `stream_timeout` set), and a client that falls back to a direct connection when the proxy settings cannot be used, as `ureq` did. Replace the per-app `parity_client` wrappers in HeardRight's telemetry and text-pipeline crates (#1572).
- Breaking: the `agent_host` feature and the `http_client` module are removed; the module moved to `rightkit-agent-daemon` (`rightkit_agent_daemon::http_client`), its only users being the agent host and the bot-messaging relay (#1572).
- Breaking: `wrap_untrusted_web_text_coderight` and `CODERIGHT_TAG` are removed. `wrap_untrusted_envelope(source, text, &EnvelopeOptions { tag, source_prefix, max_bytes, block_on_injection })` takes the host's element name and source prefix; with `tag: "coderight-untrusted-context"` and `source_prefix: "tool:"` its output is byte-identical to the old function (#1572).


## 0.3.11

- `AddressPolicy::first_party_path_prefix(host, prefix)` and `AddressPolicy::check_url_path(url)`: path-prefix scope for a first-party host (whole decoded segments, several prefixes, traversal and encoded separators refused), enforced on the first request and every redirect hop in both clients (#744).
- Adapter contract for foreign transports (a TLS-fingerprint client such as ScrapeRight's tls-client) documented in the README as the existing string-level guards; impersonation itself stays app-owned (gap ledger row 117) (#744).
- `RedirectRefusal::UnusableLocation` and `RedirectRefusal::TooLong`, `MAX_REDIRECT_URL_LEN` (8192): a 3xx with an empty or unresolvable `Location` is now `HttpError::RedirectRefused { reason: UnusableLocation }` instead of `InvalidRequest` (class `Invalid` either way); a resolved target over the cap, or with port 0, is refused on every hop before anything is sent (#819 items 1 and 2).
- `HttpError::request_may_have_been_delivered()`: false only for errors that prove nothing was sent; use it before replaying a non-idempotent submit (#718).
- `AddressPolicy::allow_host_of(url)`: pins the one configured host (any address it resolves to); other hosts keep the public-only policy, and the never-overridden denials still apply (#696).
- `percent_decode_strict` and `PercentError`: strict decoding of untrusted URL text, with a malformed escape or invalid UTF-8 as an error (#1139).

## 0.3.12
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.3.10

- Add `agent_host` feature: modules http_client (moved from an agent host binary).

## 0.3.9 (unpublished)

- `urlguard`: string-level public-URL guard for non-rightkit-http transports (`ensure_public_http_url`: canonical IPv4 only, no fold-to-digit or percent hosts, port check), `strict_public_web_policy` (public_web plus NAT64 /32 and 6to4), `public_web_client`, `rate_limit_retry_policy`, `vet_resolved_host`, `ensure_public_and_resolved`, `error_text`, `is_policy_refusal`, `read_body_limited`. Moved from ScrapeRight (engine net.rs). Existing API unchanged.
- Dependency: `ureq` 3.4 -> 3.5 (minimum version); no source change. (rightkit#1284)

## 0.3.8 — unpublished staging

- **Added: `testing::DeclaredLengthResponse` and `testing::MockServer::start_declared_length`** (`testing` feature only; consumer: `rightkit-models` integration tests, which no longer dev-depend on `rightkit-qa`). `start_declared_length` takes a handler that returns a `DeclaredLengthResponse::new(status, body, content_length)`; the mock writes exactly `body` and one generated `Content-Length: content_length`, so a test can serve a precise interrupted download (declare the full length, send a prefix) or a HEAD response (declare the length, send no body). Purely additive: a new type and a new method; `MockBody`, `MockResponse` and `MockServer::start` are unchanged.

## 0.3.7 — 2026-10-20

- **Fixed: fractional rate-limit reset precision** (PostRight). ISO-8601 reset instants with fractional seconds keep their sub-second part instead of truncating to the whole second, so `parse_rate_limit_reset_at` no longer reports a reset that has not yet arrived as due (or vice versa). The comparison is done in exact durations since the epoch, because a Windows `SystemTime` has 100 ns resolution and would otherwise truncate a sub-100 ns fraction to zero (found by the Windows run on 2026-10-20). Tests in `retry.rs` (107 pass on Windows).
- **Added: redirect origin allowlist, typed redirect error and string-level guard** (PK12-3; consumers CodeRight, MailRight). `Request::approved_redirect_origins(ApprovedOrigins)` confines a request's redirects to its own origin plus the listed origins (scheme, host, port, compared canonically like `CredentialScope`). A hop outside the set is refused before anything is sent to it with the new `HttpError::RedirectRefused { host, reason: RedirectRefusal }` (`ErrorClass::Invalid`, never retried, scrubbed like the other variants; the error carries the target's host only). A request without a set follows redirects as before. New public items: `ApprovedOrigins` (`new`, `parse`, `with_origin`, `allows`), `RedirectRefusal` (`UnapprovedOrigin`, `SchemeDowngrade`, `Credentials`, `Malformed`; `#[non_exhaustive]`), `check_redirect_target(request_url, from_url, location, &ApprovedOrigins)` (the same shape and origin check on strings, for transports that follow redirects themselves; it also refuses every `https` to `http` hop) and `HttpError::RedirectRefused` (`HttpError` is `#[non_exhaustive]`, so the variant is additive). The blocking and async clients run the same check on every hop through the existing redirect loop, after the `https_only` and address-policy scheme rules, so those errors keep their precedence. No existing signature changed.
- **Changed (behaviour, hardening): a redirect target with userinfo is refused.** `Location: https://user:pw@host/` and the `https://good.example@evil.example/` disguise now fail with `RedirectRefused` and `RedirectRefusal::Credentials` on every hop, with or without an approved set, where they were followed before. A `Location` that does not resolve to an absolute http(s) URL still returns `InvalidRequest`.
- **Unchanged and now tested:** an `https` to `http` redirect is still refused by the address policy (`HttpError::AddressDenied`, or `HttpsRequired { redirect: true, .. }` under `https_only`), not by `RedirectRefused`, so existing matches keep working; a cross-origin hop still drops `Authorization`, `Cookie`, credential-named headers and secret-valued headers (existing tests in `address_policy.rs`). New tests: `tests/redirect_guard.rs` (unapproved origin refused and never contacted, approved origin followed with credentials dropped, a later hop out of the set, no set keeps following, userinfo refused without echoing it, the string guard table, `ApprovedOrigins` parsing; async mirrors under `--features async`), `tests/tls_local.rs` (end-to-end HTTPS to HTTP refusal by default, blocking and async), and unit tests in `redirect.rs` and `error.rs`.
- **Docs (PK12-1):** README version text (published 0.3.6, no stale 0.2.5/0.3.0 "published/planned" claims, downloader note corrected), the reqwest version (0.13, as in `Cargo.toml`; the README said 0.12.28 with `rustls-tls`), and SOCKS (not supported by either client: `Explicit` with `socks5://` is `InvalidRequest`, `Environment` skips such a variable, `System` ignores `socks=` entries; the `ProxyMode::Explicit` doc comment wrongly listed `socks5://` as an example). `SecretStore` decision: documented as an interface with one in-memory implementation, `MemorySecretStore`; no production implementation exists in this repository (`rightkit-credentials` has its own `Store`/`Secret` and does not implement the trait or depend on this crate), so the README, `src/secret.rs` and `src/lib.rs` no longer say it does. No implementation was added.
- **Release number:** this adds API, so the next release number is selected at publish time by the packet's R5 rule (all current packages are pre-1.0, so an additive compatible change takes the next patch after the published 0.3.6, confirmed against the live registry lookup); the `Cargo.toml` version is a staging label and was not changed here. PK12-1 also keeps the WinHTTP PAC test against a real proxy as an open item (no real-proxy run happened here).

## 0.3.6 (published)

- Reports physical-hop outcomes, bounds retry budgets, and scopes credentials without changing request configuration.
- A refused or timed-out connect on a redirect hop now reports `AttemptDelivery::NotSent` for that hop in `on_attempt_outcome` (it was `Uncertain`); the call's error, retry decision, and the rule that a POST whose first hop was answered is never replayed are unchanged. Blocking and async clients. Tests in `tests/attempt_outcomes.rs`; not compiled or run here.

## 0.3.5 (2026-10-17)

- **Public https URL policy (rightkit#374).** `netpolicy::validate_public_https_url(&str) -> Result<(), UrlPolicyError>` (also re-exported from the crate root). It accepts only `https` (any case), no userinfo, a non-empty host that is a public IP literal or a multi-label name, and refuses `localhost`, `*.localhost`, `*.local`, `*.internal`, single-label names, and legacy IPv4 spellings. It reads the string only and does not resolve; the request-time SSRF guard still vets resolved addresses. `UrlPolicyError` is `#[non_exhaustive]`. Tests in `netpolicy::public_url_tests`. Not compiled or run.

- **Unreleased (rightkit#240, #368, #447, #497, #648-#653; additive, not yet compiled or run here).** New on `Client` and `AsyncClient` (not `ClientConfig`, so struct literals keep compiling): `compression(bool)` (default `true`; `false` sends `Accept-Encoding: identity` when the request sets none). `ClientConfig::idle_timeout` now also applies to `AsyncClient` streamed bodies, with one timer and no thread. New on `Response`: `header_all`, `final_url`, `retry_after`; `header_all` on `ResponseHead` and `StreamResponse`; `StreamResponse::copy_to(writer, max_bytes, progress)`; `AsyncStreamResponse::read_text(limit)`; `AsyncClient::send_any` sets `Response::final_url`. Encoding: `percent_encode_component` (RFC 3986, space to `%20`) and `percent_decode_component`. Address policy: `allow_loopback()`, `local_first()`, `allow_if_any_host(pred)`, `refuse_mixed_loopback()`, and `resolve_vetted_async` returning `ResolveError::{Private, Blocked, Dns}` (feature `async`). SSE: `SseDecoder::eager()`, `with_eager()`, `finish()` (returns `Result`, so a bad final line is an error), `has_pending()`, `EofPolicy` on `SseReader` (with `with_decoder`) and `SseStream`. Quota: `QuotaSchedule::{defer_at, remaining_at, defer_for_header_at}` take an injected `SystemTime`; `QuotaStore` trait (get, max-merge); `defer_in`, `remaining_in`. Rate-limit reset: `parse_rate_limit_reset(_at)` reads epoch seconds and ISO-8601 instants. Multipart: `MultipartRelated` and `Request::multipart_related`. Version not bumped.
- **0.3.5 (rightkit#284, for Ember): `Client::send_with_flag(&Request, &AtomicBool)` and `Client::send_any_with_flag`.** Cancel a buffered blocking call through a borrowed flag, for callers that own an `AtomicBool` and cannot hand out an `Arc` (Ember's `crates/fetch` polled one every 250 ms). Checked between attempts, during retry sleeps and before every body read, like a `CancelToken`; it replaces any `Request::cancel` token on that call. A socket call already waiting for headers is still bounded only by `response_timeout`. Streams keep taking a `CancelToken` (a stream outlives the borrow). Additive. Tests: `tests/borrowed_cancel.rs`. Written without a build here; not yet compiled or run. **Publish part of #284 (rightkit-cache 0.2.1, rightkit-fs 0.4.2) is outside this crate and still open; rightkit-http 0.3.5 itself is also unpublished and goes out at the next publish.**
- **0.3.4 (rightkit#305, for PostRight RK-C5): `ClientConfig::on_attempt` (and the `ClientConfig::on_attempt(hook)` builder), `AttemptEvent`.** A hook that runs before every attempt, including the first, beneath the retry loop in `Client` and `AsyncClient`, so budget and spend gates re-enter on each try. It gets the redacted URL, the method, the attempt number and `max_attempts`; `Err(reason)` ends the call with `HttpError::InvalidRequest("attempt N refused: reason")` (never retried) and nothing is sent for that attempt. Default `None` (nothing changes). New field on the non-`#[non_exhaustive]` `ClientConfig`: literals that do not end in `..Default::default()` need it. Tests: `tests/attempt_hook.rs`. Written without a build here; not yet compiled or run.
- **0.3.3 (rightkit#307, for PostRight): Retry-After beyond the cap, HTTP-date form, durable quota scheduling, connect-reset phase.** (1) `parse_retry_after` now also reads an HTTP-date (IMF-fixdate, RFC 850, asctime; GMT) as a delay from the current clock, a past date being zero; new `parse_retry_after_at(value, now)` takes the clock. `HttpError::Status::retry_after` therefore carries the full, uncapped wait in both forms. (2) New `RetryPolicy::defer_over_cap` (default `false`, nothing changes) and `RetryPolicy::defers(retry_after)`: when true and the server asks for longer than `max_retry_after`, the retry loop (blocking and async) stops and returns the response or `HttpError::Status` instead of sleeping the capped time and asking too early. New field on the non-`#[non_exhaustive]` `RetryPolicy`: literals without `..RetryPolicy::default()` need it. (3) New `QuotaSchedule` (`quota.rs`): per-provider "not before" wall-clock times, `defer`, `defer_for_header`, `defer_for_error`, `remaining`, `clear`, `pending`, persisted atomically (temp file, fsync, rename) when opened with `QuotaSchedule::open(path)`, so a long wait survives a restart. It never sleeps or calls the network; the app re-queues the job. (4) **Fixed: a reset before the connection existed is `Phase::Connect`.** The blocking client's connector chain now marks when a new connection starts and when it is ready (TCP, proxy tunnel, TLS); a failure that names no phase while a connect was unfinished is `Phase::Connect` (`connect_phase = true`), so a job nothing was sent for is retried (also for POST) instead of stranded. A reused pooled connection never starts a connect, so its failures stay `Headers`. The async client is unchanged (reqwest classifies connect errors itself; not re-checked here). Tests: unit tests in `retry.rs` and `quota.rs`. Written without a build here; not yet compiled or run.
- **Added (rightkit#240, for Ember): `ClientConfig::idle_timeout` (and the `ClientConfig::idle_timeout(Option<Duration>)` builder).** An idle (no bytes received) limit for streamed bodies (`Client::stream`, `Client::stream_any`), separate from `response_timeout` (headers), `recv_body_timeout` and `stream_timeout` (totals). A read that gets no bytes for the limit fails with `io::ErrorKind::TimedOut`; the clock restarts on every chunk, so a slow steady multi-GB download survives while a stall ends. Default `None` (nothing changes). While set, one helper thread per stream does the blocking read (std has no per-read socket deadline through ureq); a waiting read still observes the request `CancelToken` every 50 ms. Blocking client only; buffered `send` is unchanged. New field on the non-`#[non_exhaustive]` `ClientConfig`: struct literals that do not end in `..Default::default()` need it.
- **Added (rightkit#240): `CancelToken::from_flag(Arc<AtomicBool>)` and `CancelToken::flag() -> &Arc<AtomicBool>`.** The token adopts a flag the caller already owns (both directions: the owner setting it cancels, `cancel()` sets the owner's flag). `new()`, `Default` and `as_atomic()` are unchanged.
- Tests: `tests/idle_cancel.rs` (stall, steady slow body, idle vs header timeout, no limit, cancel during an idle wait, flag sharing, a request cancelled through an adopted flag) and unit tests in `src/idle.rs`. Written without a build here; not yet compiled or run.
- `wrap_untrusted_web_text_coderight` escapes the closing `</coderight-untrusted-context` tag case-insensitively (mixed-case closers can no longer end the block early).

## 0.3.2

- **Added (rightkit#187): `ProxyMode::SystemForUrl(url)` and `ProxyModeUsed::SystemForUrl`.** Windows proxy parity for apps that used `WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`. The proxy is resolved for one target URL when the client is built: a PAC script and/or "Automatically detect settings" go through WinHTTP's own resolver (`WinHttpGetProxyForUrl`, 5 s per phase, auto-logon on); otherwise the static proxy is applied exactly for that URL (the scheme's own endpoint, and the bypass list evaluated for that host, including `<local>`, wildcards anywhere, `.suffix` and scheme-limited entries), so nothing is refused for being per-URL. A PAC script that is set but cannot be evaluated is `HttpError::SystemProxyUnsupported`; detection that finds nothing falls back to the static proxy, then the environment proxy, then direct (`SystemFallbackEnvironment`/`SystemFallbackDirect`). A non-`http(s)` URL is `HttpError::InvalidRequest`. Limit: one decision per client, so use one client per target host; a redirect to another host reuses it. `ProxyMode::System` is unchanged. Additive to the enums (add an arm to an exhaustive `match`). Other systems behave as `Environment`. Tests are unit tests with an injected resolver; the WinHTTP calls themselves are not run in CI here and need a check on a machine with a PAC or WPAD proxy. Footprint (binary size, resident memory) is not measured in this change; it needs a build on the Dell.
- **Changed (rightkit#216): `ProxyMode::System` resolves the static Windows proxy per request URL.** Different proxies per scheme (`http=a:80;https=b:443`, a scheme with no endpoint connects directly) and bypass lists a by-host `NO_PROXY` cannot express (`<local>`, wildcards anywhere, a scheme-limited entry such as `https://host`) are no longer `HttpError::SystemProxyUnsupported`. Each request, and each redirect hop, goes to its own scheme's proxy unless the bypass list matches that URL's host, in both `Client` (per-request ureq proxy) and `AsyncClient` (one transport per proxy). One endpoint for both schemes with a plain-host bypass list still builds one client-wide proxy as before. A PAC script under `System` is still refused (use `SystemForUrl`). `Client::proxy_diagnostic()` and `AsyncClient::proxy_diagnostic()` are `None` when the choice is per request; `proxy_mode_used()` is `ProxyModeUsed::System`. Nothing is cached (the decision is a string match). The bypass matcher now also strips the port from a bracketed IPv6 entry (`[::1]:8080`). Tests: pure matcher and routing tests in `system_proxy.rs`, per-scheme, scheme-limited and `<local>` tests plus a blocking-client test against two local recording proxies in `client.rs`; not run on a real Windows proxy configuration, and not yet built.
- Confirmed, no change: `Client::stream` gives a reader the caller copies into a writer with its own byte cap and progress callback, and a numeric `Retry-After` is parsed into `HttpError::RateLimit { retry_after }` (see the README).

## 0.3.1

- **Docs (Android compile pass, rightkit#152):** no `cfg` in this crate selects a macOS or Linux API, so nothing needed gating for `target_os = "android"`: `ProxyMode::System` is the portable "nothing configured" branch (the Windows registry code is `cfg(windows)` only) and both clients use rustls with `ring`, never OpenSSL or `native-tls`. `ProxyMode::System` and `TrustRoots` now document the Android behaviour: the device proxy is not read, `TrustRoots::Platform` needs `rustls-platform-verifier`'s one-time JNI initialisation (done by the `rightkit-android` bridge, not here) and fails closed until it has run, and `TrustRoots::Bundled` works without JNI. No code change, no behaviour change; not run on a device or emulator.
- **Fixed (behaviour change, issue #100):** `ProxyMode::System` no longer fails on a default Windows install. "Automatically detect settings" is on by default, and 0.3.0 refused it with `HttpError::SystemProxyUnsupported` even when no proxy was configured at all, so apps fell back to `ProxyMode::Environment` themselves. Now (a) automatic detection with no static proxy string and no PAC script uses the environment proxy variables (`ALL_PROXY`, `HTTPS_PROXY`, `HTTP_PROXY`) when set and a direct connection otherwise, and (b) automatic detection together with a static proxy this client can follow exactly ignores the detection flag and follows the static proxy. Every case where the user configured a proxy that cannot be followed exactly is unchanged and still returns `HttpError::SystemProxyUnsupported`: a PAC script (with or without the detection flag), different routes for HTTP and HTTPS, and `<local>` or another unexpressible bypass entry next to a static proxy.
- **Added:** `ProxyModeUsed` (`Direct`, `Environment`, `Explicit`, `System`, `SystemFallbackEnvironment { reason }`, `SystemFallbackDirect { reason }`), `Client::proxy_mode_used()` and `AsyncClient::proxy_mode_used()`. For case (a) the mode is `SystemFallbackEnvironment` or `SystemFallbackDirect` with the reason `automatic detection only; no static proxy or PAC configured`. Additive; `ProxyModeUsed` is a new type, not a new variant of an existing one.

## 0.3.0

- **Breaking: default features are now empty (`default = []`).** 0.2.x built `gzip` and `untrusted` by default. Name what you use: `features = ["gzip"]` for transparent gzip decoding, `features = ["untrusted"]` for `wrap_untrusted_web_text*` and `WrapOptions` (pulls `rightkit-fs` digest). In-repo dependents `rightkit-oauth` and `rightkit-llm` now name `gzip`.

- **Added (opt-in, no change to existing behaviour; preserve M17 OG17-6):** `wrap_untrusted_web_text_coderight(source, text, &WrapOptions)` wraps text in CodeRight's `<coderight-untrusted-context ...>` envelope (`trust="toolUntrusted"`, `source="tool:<source>"`, `approval_authority="false"`). `wrap_untrusted_web_text` and `_with` still produce the `<<<UNTRUSTED_CONTENT` format. Documented differences: `content_hash` is the body SHA-256 (CodeRight leaves it empty) and a body containing the closing tag is escaped. Tests: `tests/untrusted_coderight.rs`.

- **Removed before publication: the downloader.** `Client::download_to_path`, `DownloadOptions`, `DownloadProgress`, `DownloadReport` and `DownloadError` (the `download` module) are not part of 0.3.0. The entries in the Unreleased and 0.3.0 sections below that describe the downloader are marked "(removed before publication)": they describe code that no published version contains, and are kept as history. Four comparative reviews of the downloader did not converge (each fix for a hole in it added a mechanism that the next review found a hole in), and no application calls it (models are downloaded by `rightkit-models`' own code), while the rest of the crate passed every round. Removed with it, because nothing else used them: the `wire` module (the thread-local `Content-Encoding` sniffer wrapped around ureq's connector, which now uses `DefaultConnector` directly), `Client::preflight_url`, the `wire_head` field of the internal `Raw` response, the `sha2` and (Unix) `libc` dependencies, and the downloader's tests and test helpers. The crate-internal visibility that the downloader needed on the `Client` `config` field and on `Client::execute` is narrowed back to private. `rightkit-fs` is optional again, enabled by the `untrusted` feature with only its `digest` feature. File downloads are planned for 0.3.1.

- (removed before publication) **Fixed (behaviour change, third comparative review; this round removes behaviour):** a download is always private and publishes the one file this call created or made private. (1) Publication copies nothing from the file it replaces: `set_published_mode` and the rename-failure `restrict_part` restore are deleted, so the published file is the staged file as it is (`0600` on Unix, the owner-only DACL on Windows, no `allow` entry on macOS) and **a replaced destination's mode, ACL and owner are no longer preserved**; the earlier "keeps its mode, masked to `0o777`" behaviour of the first comparative review entry below is gone. It copied mode bits, not effective access: on macOS a replaced file's deny entry was lost, and on Linux a raised ACL mask could activate an inherited named-user entry. A caller that wants other access sets it after the call. (2) A resumed partial is made private by this call before any byte is appended, on every platform, not only checked: `rightkit_fs::restrict_owner_only` narrows it to `0600` on Unix (macOS refuses an `allow` entry with `DownloadError::UnsafeAcl`, now also for a leftover partial, where the previous entry returned `PartialNotPrivate`) and replaces the whole DACL on Windows, where `is_owner_only` always reports true and a leftover partial with an explicit Everyone entry used to be trusted. A failure ends the call before any request and the partial is neither appended to nor deleted. The Unix `is_owner_only` check stays after it; `restrict_part` (the separate mode step) and `PART_MODE` are deleted because `restrict_owner_only` covers them. (3) A fresh partial is the inode this call created: `create_new` kept dropping the write-only handle from `create_private_new` and reopening by path, so another process could rename a different file over the empty partial in between and the download then appended to it and could delete it. The creation handle is now kept open until it has been compared with the reopened handle (device and inode on Unix, volume serial and file index on Windows; new private helper `same_open_file`); a different file fails the call with `Io` ("the partial file was replaced during creation") without writing to or deleting it. Tests: `tests/download_publication.rs`, `tests/download_acl.rs`, unit tests in `src/download.rs`. Not tested: the creation race of (3) cannot be forced without a hook, and no test claims to.
- (removed before publication) **Fixed (behaviour change, second comparative review, blocker 1, found in the fix for the first):** a destination written as `important.bin/` or `important.bin/.` was rebuilt from `parent()` and `file_name()`, which drop a trailing separator and a trailing `.`, so `download_to_path` replaced the existing `important.bin`; before `resolve_destination` the rename onto the literal path failed because the prefix is not a directory. A destination that names a directory is now refused as given, before the URL policy and before any normalisation: it ends in a path separator (`/`; on Windows also `\`) or its last component is `.` or `..` (decided on the raw bytes, or UTF-16 units on Windows). It returns `DownloadError::Io` saying the destination names a directory; no request is sent and nothing is created or changed. Test: `tests/download_publication.rs`, unit test in `src/download.rs`.
- (removed before publication) **Fixed (behaviour change, second comparative review, blocker 2):** the download directory and the partial file are created through `rightkit-fs` (`ensure_private_dir`, `create_private_new`) instead of with mode bits only. On macOS an inheritable ACL `allow` entry of the parent was handed to both and survived into the published file whatever the mode; now the download is refused with the new `DownloadError::UnsafeAcl { path }` before any request, with nothing created (a `deny`-only ACL is accepted), and an existing `.rk-download` or new partial that carries an `allow` entry is refused the same way. A resumed partial is set to `0600` and used only if `rightkit_fs::private::is_owner_only` is true (read by path, nothing opened); otherwise the new `DownloadError::PartialNotPrivate { path }` is returned and the file is neither appended to nor deleted. On Windows the staged file is created with an owner-only protected DACL, so **the published file carries that owner-only access, not the parent's inherited access** (before, it inherited; a caller that wants a shared file changes its access after the call); a replaced file's own DACL is not carried over either. `is_owner_only` reports true on Windows, so a leftover partial there was not verified (the third comparative review entry above replaces its DACL instead). Publication on Unix: see the third comparative review entry above (nothing is copied from the replaced file). Tests: `tests/download_acl.rs` (macOS and Windows tests, written, not run). Dependency: `rightkit-fs` (`0.3.4`, feature `fs`) is now always a dependency of `rightkit-http` (it was optional, for `untrusted` only); `untrusted` is now `rightkit-fs/digest`; consumers with `default-features = false` now compile `rightkit-fs`'s `fs` feature (`thiserror`, and `libc` on Unix, which `rightkit-http` already used).

- (removed before publication) **Fixed (behaviour change, comparative review blocker 1):** `download_to_path` resolves the destination's parent (links followed; it must exist) after the URL policy and before any file is created, and refuses the download, with the same error as the lexical check, when any component of the resolved parent is `.rk-download`. A destination reached through a link to a coordination directory (`alias/<key>.lock`, `alias` linking to `dir/.rk-download`) used to pass and could replace another download's claim or partial file. The resolved parent is used for the claim, the partial file and the rename. A parent component swapped for a link after the check is not covered. Test: `tests/download_publication.rs`.
- (removed before publication) **Fixed (behaviour change, comparative review blocker 2):** on Unix the partial file is created `0600` and a resumed partial is set to `0600` before any byte is appended; at publication the file took the permission bits of a regular file it replaced, masked to `0o777`, and any other destination was published `0600` (superseded by the third comparative review entry above: nothing is copied any more, every published file is `0600`, and the rename-failure restore described here is deleted). Windows permissions were unchanged by this entry (superseded: see the second comparative review entry above); the parent is canonicalized there too (junctions resolve), and the `\\?\` form is used only inside the crate. Test: `tests/download_publication.rs`.
- **Changed (source compatibility, found by the comparative review):** `Response` has a private field (`redact`, `src/client.rs:741`), so a struct literal `Response { status, headers, body, attempts }` outside the crate no longer compiles. Build responses through the client.

- Tests: a refused connection now comes from `tests/common/refused.rs`. On Windows a loopback socket is bound with
  exclusive address use, never listens and is held until the assertions are done. On Unix that cannot be used (on
  macOS a connect to a bound socket that does not listen hangs; it is not refused), so the port is taken from
  20000..30000, below every system's dynamic range, after checking that it can be bound and that a connect to it is
  refused. The eight places in six test
  files that bound a listener, read its port and dropped it assumed the freed port stayed closed; on the Windows CI
  leg another test's server was given that port, and `tests/phases.rs` `connection_refused_is_the_connect_phase` got a
  302 and `a_connect_failure_on_the_first_request_stays_retryable_for_post` got a 200. No product change.
- **Fixed (behaviour change, fifth read finding 11):** `ProxyMode::System` follows the Windows proxy settings exactly or not at all. A bypass entry that is not a plain host (`<local>`, a scheme-limited `https://host`, an inner wildcard) used to be dropped while the proxy stayed in use, so traffic configured as direct went through the proxy; a PAC script or automatic detection was ignored. All of these, and different routes for HTTP and HTTPS, now fail closed with `HttpError::SystemProxyUnsupported { element }` (class `Invalid`, never retried), which names the first unsupported element; nothing is sent. This replaces `HttpError::SystemProxyPerScheme`, which was never published. Machines with `<local>` or automatic detection set get the error: an app catches it and uses `Environment` or `Explicit`. Per-request routing is a later version.

Fixes from the fifth read (docs/audits/2026-10-11-astra-http-fifth-read.md, findings 9, 10 and the remainder of 5; finding 11 is the Windows system-proxy work and is not changed here). No published version contained `download_to_path` (0.2.5 had no download module), so none of this changes published behaviour. It is a reduction of the unreleased download code: the earlier rounds added mechanisms, this one removes them. The lock, partial-file and `416` statements in the third read, fourth read, 0.3.0 and 0.2.6 entries below describe states of the unreleased tree and are superseded by the entries here. The `download_to_path` entries under this heading were removed before publication.

- (removed before publication) **Changed (behaviour change, finding 9):** a download no longer creates anything beside the destination. The claim (`<key>.lock`) and the partial file (`<key>.part`) live in one hidden directory, `.rk-download`, in the destination's parent (created owner-only on Unix; a file or link at that path is refused), where `<key>` is the lowercase hex SHA-256 of the destination's file name (raw bytes on Unix, UTF-16LE on Windows). No destination name in the parent can be one of those files, so a different spelling of a destination (a case or Unicode alias such as `out.locK`, which APFS equates with `out.lock`) can no longer replace another download's lock or partial file. The claim file holds the destination's exact file name; it is read after the lock is taken, and a partial file is kept only when the record matches (a first claim, or any other content, deletes the partial file and records the name). This replaces name-derived identity with a hash and a verified record, and removes the ASCII-folded `.lock`/`.part` suffix check: **names ending in `.lock` or `.part` are ordinary destinations again.** Refused instead, before any request or file access, on every platform: a destination whose file name or any directory in its parent path is `.rk-download` (simple Unicode case fold, so `.RK-DOWNLOAD` and a Kelvin-sign spelling are refused too), and, as before, a name ending in a dot or space; on Windows a name with `:`, a device name or `~<digit>`. Claim and partial file are opened without following links as before, and a claim file with more than one hard link is refused like a partial file. Where the claim is held the second call still fails at once with `DownloadError::Io` ("another download of this destination is in progress"); different destinations in one directory still download side by side. Limits: two spellings that one filesystem treats as one file are two independent downloads with separate partial files (not excluded from each other; the later rename wins); one claim file stays in `.rk-download` per destination name; `.rk-download` and the destination must be on one filesystem; the directory is not hidden on Windows.
- (removed before publication) **Changed (behaviour change):** anything that looked for `<dest>.part` or `<dest>.lock` beside the destination (to delete a leftover partial file, to show resume state) must look in `.rk-download` instead. There is no public helper for the path; the layout is documented in the README and the module docs. No crate in this repository does this: `rightkit-models` has its own downloader and does not call `download_to_path`.
- (removed before publication) **Fixed (behaviour change, finding 10):** a `416` never publishes saved bytes. Every `416` to a ranged request restarts from zero (the prefix is discarded, validators are forgotten, the next request has no `Range`), whatever its `Content-Range` says. The audit's sequence (a chunked `200` with ETag `"v1"` and no total cut after `AAAA`; the ranged retry answered `416 bytes */4` with ETag `"v2"`) used to publish the stale `AAAA` and now ends with the bytes of the plain request. A `416` to a request with no `Range` is an error. Cost: a complete partial file proven by `expected_sha256` is no longer verified on a `416` without fetching; it is downloaded again.
- (removed before publication) **Removed:** the `416`-as-completion branch (total equals the local length), the once-only `416` restart flag, the `416` resource and total comparisons, `DestLock`, `lock_path`, `part_path` and the `.lock`/`.part` suffix refusal, with their tests and state-table rows.
- (removed before publication) **Tests:** the unit test `the_same_file_check_notices_a_replaced_part` panics, instead of returning success, when its rename fixture fails (finding 5). Partial files are planted in `.rk-download` with a claim record (`tests/common/mod.rs`). New: `tests/fifth_read.rs`, and unit tests for the layout, the claim record, the owner-only directory and the refused names in `src/download.rs`.
- (removed before publication) **Not changed:** no public API signature changed (`download_to_path`, `DownloadOptions`, `DownloadReport`, `DownloadProgress`, `DownloadError`); no dependency or feature was added, and the std file lock is kept (`rightkit-fs`'s lock is behind its `lock` feature and would make `download_to_path` pull `rightkit-fs` into HTTP-only consumers such as `rightkit-models`).

- **Fixed (behaviour change, fourth read findings 7 and 8):** `ProxyMode::System` no longer sends plain HTTP to the endpoint the system configures for HTTPS, and no longer widens a bypass entry limited to one scheme. The static proxy string is read per scheme as Windows reads it (`http=`, `https=`, a bare entry for the rest, direct otherwise). One endpoint for both schemes is used as before. Settings that route the two schemes differently (two endpoints, or a proxy for one scheme only) cannot be followed by a client with one proxy, so the client now fails closed with the new typed `HttpError::SystemProxyUnsupported` (first named `SystemProxyPerScheme`, see above) ("Windows proxy settings route HTTP and HTTPS differently; this version supports one proxy for both", class `Invalid`, never retried) instead of using the HTTPS endpoint for everything. A bypass entry limited to one scheme (`https://host`) is dropped, so that host goes through the proxy for both schemes instead of bypassing it for both. Per-request routing by scheme is not implemented.
- **Added:** `ProxyMode::System`: the proxy the operating system is configured with for the current user. On Windows it reads the static proxy and bypass list of the system proxy settings (`WinHttpGetIEProxyConfigForCurrentUser`); an `http`/`https` proxy is used and the bypass list becomes the `NO_PROXY` list where it can be expressed (`<local>` and patterns such as `10.*` are dropped, so those hosts go through the proxy). A proxy auto-config script and auto-detection are **not** evaluated. With no static proxy, and on other systems, it behaves as `ProxyMode::Environment`. The default is unchanged (`ProxyMode::None`). `ProxyMode` gained a variant: add an arm to any exhaustive `match`.

Fixes from the fourth read (docs/audits/2026-10-11-astra-http-fourth-read.md, findings 2 and 6; 7 and 8 are the Windows system-proxy work and are not changed here):

- (removed before publication) **Fixed (behaviour change):** destination names that Windows normalizes onto a reserved name are refused on every platform before any request or filesystem access: a trailing dot or space (`out.lock.` reached `out.lock` on Windows and replaced a held lock). On Windows, names with `:` (alternate data stream), a device name (`NUL`, `COM1`, `con.txt`) or `~<digit>` (8.3 alias such as `OUT~1.LOC`) are refused too. A destination with no file name (`..`, a root) is refused. Same class, swept: the lock and partial names are the only ones derived from the destination. (Superseded by the fifth read entries above: those files are no longer beside the destination, and only `.rk-download` is reserved.)
- (removed before publication) **Fixed (behaviour change):** `download_to_path` no longer publishes bytes from an earlier representation without a strong validator. A saved prefix is extended only when this call saw a strong ETag (`If-Range`) or `expected_sha256` is set; otherwise it is discarded and the download restarts without `Range`. A `.part` left by an earlier call therefore needs `expected_sha256` to be resumed (validators are not stored on disk). A `206` whose ETag, `Last-Modified`, resource or total contradicts the saved ones restarts, and the saved total is no longer overwritten by a `206` without a total. A `416` whose total contradicts the saved total (the same-URL shrink: `Content-Range: bytes */4` after a declared length of 10) restarts instead of verifying and publishing the old prefix. (Every `416` restarts now: see the fifth read entries above.) Weak ETags are no longer sent as `If-Range`. The full decision table is in the module docs of `src/download.rs`; tests per row in `tests/fourth_read.rs`.
- (removed before publication) **Tests:** existing resume tests that start from a `.part` of an earlier call now set `expected_sha256`.

Fixes from the third read (docs/audits/2026-10-11-astra-http-third-read.md):

- (removed before publication) **Fixed:** `download_to_path` refuses a `.part` that has more than one hard link (Unix `nlink`, Windows link count) before any write or truncation, so a hard link to another file is never rewritten on resume.
- (removed before publication) **Fixed (behaviour change):** destination file names ending in `.lock` or `.part` (ASCII case-insensitive) are refused with `DownloadError::Io` before any filesystem access or request; they collided with the internal lock and partial files and let one download replace another's active lock. (Superseded: the internal files moved to `.rk-download` and these names are accepted again; see the fifth read entries above.)
- (removed before publication) **Fixed (behaviour change):** the resource-change check now compares the full final URL including the query (fragment only dropped) and also applies to `416`, so a reconnect that lands on a different resource restarts instead of publishing the saved prefix. A redirect that re-signs its query on every request now restarts the download rather than resuming.
- **Added:** `Request::secret_form(pairs, secret_names)`, `Request::redact_value(value)` and `Request::scrub(text)`. Values registered through them are scrubbed from error text and `Debug` like secret headers. `rightkit-oauth` must adopt them to stop echoing submitted tokens (the OAuth side of audit finding 4 lives in that crate and is not changed here).
- **Tests:** the Windows link and swap tests now fail, instead of skipping, when the symlink or junction fixture cannot be created. Regression tests in `tests/third_read.rs`.

- **Fixed:** a bodiless GET, HEAD or DELETE no longer sends `Content-Length: 0` (the blocking client's ureq framed every request with a body; the async client now matches it). POST, PUT and PATCH with an empty body still send `Content-Length: 0`.

- **Breaking:** `HttpError`, `Phase`, `ErrorClass` and `DownloadError` are `#[non_exhaustive]`: add a fallback arm to any exhaustive `match`. Later variants are then not breaking. (The downloader part of this entry was removed before publication.)

- **HTTP 408 is now `ErrorClass::Timeout` (behaviour change).** `HttpError::Status { status: 408 }` previously
  classified as `ErrorClass::Client`; it now classifies as `ErrorClass::Timeout`, matching its meaning (the
  server timed out waiting for the request). HTTP 407 remains `ErrorClass::Auth`. Callers that map
  `ErrorClass::Client` to a non-retryable error, or that match 408 explicitly, must review their mapping.
- **`ClientConfig::legacy_ureq_parity(user_agent)`** (additive) returns the settings of a plain `ureq`
  agent: environment proxies, `TrustRoots::Bundled`, 10 redirects, `RetryPolicy::none()` and the given user
  agent. All other fields keep their defaults, and private-address resolution stays off.

This is the 0.2.6 work renumbered: it carries source-visible breaks (`HttpError` variants and shapes, new
`ClientConfig` fields, the default address policy), so sibling crates' requirements on `rightkit-http`
need updating. Fixes from the adversarial read (docs/audits/2026-10-11-astra-rightkit-http-0.2.6.md):

- **Default trust source changes (behaviour change).** Both clients now verify servers against the
  operating system's trust store by default (`ClientConfig::trust = TrustRoots::Platform`), where 0.2.x
  trusted only the bundled Mozilla roots. Enterprise and TLS-inspection roots installed on the machine
  are now honoured, and a certificate chaining only to a bundled root that the machine has removed is
  no longer trusted. `TrustRoots::Bundled` restores the old behaviour. Blocking client: ureq
  `platform-verifier` (`rustls-platform-verifier` 0.7, the OS verifier). Async client: the same
  verifier installed in reqwest 0.12 (feature `rustls-tls`, unchanged) with `use_preconfigured_tls`; no
  second reqwest major. `verifier_kind()` on both clients reports `"platform"` or `"bundled"`. Verification
  cannot be disabled. New dependencies: `rustls-platform-verifier` (ureq, and directly under `async`), `rustls` 0.23
  (direct, `async` only, `ring`), and the OS crates the verifier pulls in.
- **`ClientConfig::https_only`** (default `false`, so existing behaviour is preserved) refuses a non-https
  initial URL and every redirect hop to a non-https URL, in both clients and in downloads, with the new
  `HttpError::HttpsRequired { host, scheme, redirect }` (`ErrorClass::Invalid`, never retried). Callers that
  match `HttpError` exhaustively need an arm for it. `ClientConfig` gains `trust` and `https_only`:
  struct-literal construction without `..Default::default()` needs both. (The downloader part of this entry was removed before publication.)
- **Retry default changes (behaviour change).** `Request::retry_unsafe_statuses` now defaults to `false`:
  POST and PATCH are not replayed after 429/5xx unless the request opts in. A replayed single-use OAuth code
  exchange is harmful. Callers that relied on POST status retries (LLM calls) must opt in per request.
- README documents the defaults of no redirects, quiet-stream timeouts (no idle cut after headers) and
  lossy UTF-8 text decoding.
- **Second independent read** (docs/audits/2026-10-11-astra-rightkit-http-0.3.0.md):
  - Async TLS: both trust choices now install an explicit rustls `ClientConfig` through
    `use_preconfigured_tls`, so `Bundled` is exactly the Mozilla roots even if another crate enables
    reqwest `default-tls` or `rustls-tls-native-roots`; ALPN advertises `http/1.1` only (no `h2`,
    no hyper-util panic without reqwest's `http2` feature). New direct dependencies under `async`:
    `webpki-roots` (already in the lock through ureq). The blocking client names the rustls provider
    and root source explicitly too.
  - Proxy routing: one matcher decides proxy-or-direct per hop for both policy and transport; the
    async client holds a direct and a proxied reqwest client and no longer lets reqwest read the
    environment or apply its own `NO_PROXY` rules (they differ for wildcard entries).
  - (removed before publication) Downloads: whole-resource completion against the advertised total; the wire `Content-Encoding`
    is read before ureq decodes, so chunked gzip is refused; a `Content-Range` ending at `u64::MAX`
    is rejected and arithmetic on header integers is checked or saturating.
  - Async retries: the drain of a retryable response and the retry sleep are clamped to the attempt
    deadline, the request deadline and `recv_body_timeout`.
  - `Debug` of `Response` and `ResponseHead` scrubs configured and per-request secrets.
  - `testing::add_bundled_test_root` (feature `testing`) lets a test trust a throwaway CA under
    `TrustRoots::Bundled`; new dev-dependencies `rcgen` and `rustls` (both already in the lock).
- **Third independent read** (docs/audits/2026-10-11-astra-rightkit-http-second-read.md; fixes on
  the 0.3.0 source, which that review ruled not publishable until these landed):
  - (removed before publication) Downloads, Windows: `.part` is opened with `FILE_FLAG_OPEN_REPARSE_POINT` and the opened handle
    is refused if it is a symlink, junction or other reparse point, before any write or truncate,
    so a link swapped in between the path check and the open is never followed. The path-versus-handle
    check before the rename now compares volume serial and file index on Windows (it compared nothing
    there before). The destination lock file is opened the same way.
  - (removed before publication) Downloads, concurrency (behaviour change): each download takes an exclusive OS lock (`flock` /
    `LockFileEx`, through `std::fs::File::try_lock`; no new dependency) on `<dest>.lock` before it
    opens `.part` and holds it until the rename or cleanup. A call that finds the lock held fails
    at once with `DownloadError::Io` and sends no request; it does not wait. `<dest>.lock` is a
    zero-byte file that stays beside `dest` after the download (deleting it would let two holders lock
    different files). A filesystem that cannot lock now fails the download instead of running
    unlocked. Completion also compares the byte count with the real length of the file, so a writer
    that ignored the lock cannot make a 200-byte file pass `expected_bytes = 100`: that is
    `DownloadError::LengthMismatch` and the `.part` is deleted.
  - (removed before publication) Downloads, wire sniffer (behaviour change): "head not observed" is no longer read as "no
    `Content-Encoding`". A download whose response head was not observed is refused with
    `HttpError::Stream`. The sniffer accepts the head syntax `ureq` accepts: blank lines before the
    status line, bare `\n` line endings, several `Content-Encoding` lines (any non-`identity` coding
    refuses the download), and a final head already buffered behind a 1xx head.
  - Async: a `BodyStream` (and `SseStream`) whose request has a `CancelToken` re-arms a 25 ms timer
    while it is pending, so `cancel()` now ends a stream that is waiting on a server that sent
    headers and then nothing. Before, only socket activity polled it again.
  - Blocking client: the retry sleep is clamped to what `Request::deadline` has left after the failed
    response was drained, as the async client already did, so a stalled error body no longer adds a
    full backoff past the deadline. `RetryEvent::delay` still reports the unclamped delay.
  - Redirects: with `https_only` set, a redirect to `http` is now reported as `HttpsRequired { redirect:
    true }` in both clients. The address policy's always-on HTTPS-to-HTTP refusal used to run first
    and report `AddressDenied`, which hid the rule the caller had set and contradicted the
    documented behaviour (CI: `tls_local` `*_https_only_refuses_an_https_to_http_redirect`). The
    redirect is refused either way and nothing is sent to the `http` URL.
  - Tests: `tests/second_read.rs`, `tests/second_read_async.rs`, unit tests in `src/download.rs` and
    `src/wire.rs`, and a TLS download in `tests/tls_local.rs`. `rightkit-oauth`'s
    `token_post_is_not_replayed_after_a_5xx` now uses `testing::loopback_config()` (the default
    policy refused its mock, so it never reached the retry path) and asserts the 503 and one request. (The downloader part of this entry was removed before publication.)
  - (removed before publication) API: no public signature changed. `DownloadError` gains no variant, so the busy-destination
    refusal is a `DownloadError::Io` whose text says a download is in progress.
- **Not done:** `ProxyMode::System` (OS proxy settings, gap ledger row 110 item 3) is not in this release: it needs per-scheme proxy selection per request, which the single-proxy client does not have.

- **Security.** `Retry-After` values too large for a `Duration` no longer panic either client (also
  present in published 0.2.5); they saturate and then meet `max_retry_after`. Legacy IPv4 spellings
  (`127.1`, `0177.0.0.1`, `0x7f.0.0.1`, `2130706433`) are canonicalised the way `inet_aton` does before
  classification, in both clients, through proxies and on redirects. The local-use NAT64 space
  `64:ff9b:1::/48` (RFC 8215) is inspected for embedded IPv4 in every RFC 6052 layout
  (`netpolicy::embedded_v4s`). Cloud metadata is now an unconditional block that no hook can allow:
  link-local, `fd00:ec2::/32`, `100.100.100.200`, `168.63.129.16`, `192.0.0.192`, and IPv6 forms that embed
  them. The trusted proxy endpoint is exempt only for the real proxy connection (host, port and a call
  that goes through the proxy); `NO_PROXY` destinations and any other port get the full check. An `http`
  proxy named by host is pinned by `AsyncClient` to the address it resolved at construction; an `https`
  proxy named by host is vetted like a destination there. HTTPS to HTTP redirects are refused by default
  (`AddressPolicy::allow_insecure_redirects` opts in; `allows_redirect` exposes the rule).
- **Host spelling.** `parse_host_ip` and `parse_legacy_ipv4` are public, with `ParsedHostIp`,
  `HostIpKind` and an `is_canonical` flag, so other transports can guard with the same parse (the
  `inet_aton` rules: one to four parts, decimal, octal or hex, the last part filling the rest). The public-web
  policy now refuses every non-canonical IPv4 host spelling (`127.1`, `0177.0.0.1`, `0x7f.0.0.1`,
  `2130706433`, `1.1.1.1.`) outright with `AddressDenied`, in both clients, through proxies and on
  redirects, instead of normalising it: parsers disagree about these spellings and a mismatch is an SSRF
  bypass. `AddressPolicy::allow_legacy_ipv4()` opts out (the address classes still apply). No legitimate
  URL spells a host this way, so refusing by default breaks nothing real.
- **Proxy.** `Client::proxy_diagnostic()` and `AsyncClient::proxy_diagnostic()` report the proxy
  endpoint (no credentials), whether it came from the environment, and that it is exempt from the
  destination class check only because the caller or environment configured it. A destination denied
  through a proxy says that only names and literals can be checked.
- (removed before publication) **Downloads.** `.part` is created exclusively or opened with `O_NOFOLLOW`; an existing link is removed,
  never followed. The URL policy runs before the filesystem is touched. The file is fsynced, hashed
  through the same handle and checked against the path just before the rename, and the directory is
  fsynced. The resume validator belongs to the resource that supplied the prefix; a reconnect that lands
  on another resource restarts. `Content-Range` is parsed strictly and must agree with `Content-Length`.
  Bodies past `expected_bytes`, the declared range or the declared length stop the download. Responses
  whose framing shows transparent decoding are refused. Error bodies are read with cancellation.
- **Redaction.** `Request`'s `Debug` hides credential-named headers and every recorded secret inside any
  header value. `Response` and `ResponseHead` `Debug` redact `Set-Cookie`, credential headers and URL
  headers and print the body length only. `DownloadError` and JSON decode errors are scrubbed, and JSON
  errors name only the category and position, never body text. (The downloader part of this entry was removed before publication.)
- **Async parity.** `AsyncClient` now honours `Request::cancel`, `Request::deadline`,
  `Request::max_response_bytes` and `Request::headers_only`, like `Client`.
- **Timeouts.** Name lookup for blocking calls runs under the connect timeout (default 10 s), including
  streams with no global timeout. Retry and error-body drains stop on cancellation.
- **Not changed.** `ureq` logs the full URL only at TRACE, which its documentation describes as
  unredacted wire logging; at DEBUG it prints the URL without its query. The crate cannot intercept the
  global `log` filter, so do not enable TRACE for a process that carries secrets in URLs.


Mostly additive. Call sites that use builders compile unchanged; source-level changes for code that
builds structs by hand or matches `HttpError` exhaustively, and the new default address policy, are listed
below.

- Add `Request::put`, `Request::delete`, `Request::set_header` (replaces every header with the same
  name, ASCII case-insensitive, keeping the first position), `Request::secret_header`, and
  `Request::multipart`.
- Add per-request overrides: `Request::retry_unsafe_statuses(bool)`, `Request::max_response_bytes(usize)`,
  `Request::deadline(Duration)` (budget for all attempts and retry sleeps together; the per-attempt
  `timeout` is unchanged), and `Request::cancel(CancelToken)`.
- `Client::stream` now honours `Request::timeout` as its total budget. Before, it ignored it and used
  `ClientConfig::stream_timeout` only.
- Add `CancelToken` and `is_cancelled_io`. Cancellation is checked between attempts, during retry
  sleeps, and before every body read in buffered calls, streams, and downloads. A cancelled call
  returns `HttpError::Cancelled`. Cancellation cannot interrupt a socket wait for response headers. (The downloader part of this entry was removed before publication.)
- Add `ClientConfig::redact_values(Vec<String>)`. Configured values and each request's secret values
  are replaced with `[redacted]` in error messages, `RetryEvent` URLs and reasons, stream I/O error
  text, and `Debug` output. `Request`'s `Debug` no longer prints the body bytes, only their length.
- (removed before publication) Add `Client::download_to_path` with `DownloadOptions`, `DownloadProgress`, `DownloadReport`, and
  `DownloadError`. Bytes go to a partial file (`<dest>.part` in this entry's tree; now in `.rk-download`),
  which is fsynced and renamed on success. Resume uses
  `Range` with `If-Range` on the first ETag seen in the call. `206` appends, `200` restarts, and a
  `416` restarts (an earlier tree verified the file on a `416` whose total equalled the local length). Mid-body failures reconnect up
  to `max_reconnects`. Hash or length mismatches delete `.part`. Cancellation keeps it. Requests send
  `Accept-Encoding: identity` unless the caller sets one.
- Add `Multipart` (`new`, `with_boundary`, `text`, `file_bytes`, `file_path`, `content_type`,
  `into_body`) with CRLF framing, `Content-Disposition` on every part, `Content-Type` only on file
  parts, and `"`, CR, and LF replaced with `_` in names and filenames. `into_body` fails if the
  boundary occurs inside a part.
- Add `HttpError::Cancelled`. Exhaustive `match` expressions on `HttpError` need a new arm.
- (removed before publication) Add the `sha2` 0.11 dependency for download hashing. It is already in the lockfile.
- Add an outbound address policy (SSRF guard), on by default, for `Client` and `AsyncClient`.
  The host of the request and of every redirect hop is resolved once by the crate's own resolver,
  every resolved address is classified, and the connection is made only to the checked addresses
  (ureq: a custom `Resolver` whose result `TcpConnector` connects to; reqwest: a custom DNS
  `Resolve`), so there is no second lookup between check and connect. Denied by default:
  loopback, RFC 1918, link-local including `169.254.169.254`, CGNAT `100.64/10`, multicast,
  reserved, unspecified and broadcast addresses, IPv6 ULA `fc00::/7` and link-local `fe80::/10`,
  IPv4-mapped, IPv4-compatible, NAT64 `64:ff9b::/96` and 6to4 `2002::/16` forms by the class of
  the embedded IPv4 address, `localhost` and `*.localhost`, cloud metadata host names, and any
  name that resolves to no address. One denied address among several denies the host.
  **Behaviour change:** calls to loopback or LAN servers, including the `testing` `MockServer`,
  now fail with `HttpError::AddressDenied` until the host is listed with `allow_if`.
- Add `netpolicy` (`AddressClass`, `classify_ip`, `embedded_v4`, `IpNet`, `AddressPolicy`). The
  classification mirrors `rightkit-browser`'s `policy.rs`; `tests/classify_parity.rs` reads that
  source and checks every address its tests expect.
- Add `AddressPolicy` builders: `deny_ranges(Vec<IpNet>)`, `deny_if(Fn(&IpAddr) -> Option<String>)`
  (the text becomes the error `reason`), `allow_if(hosts, Fn(&IpAddr) -> bool)` (listed hosts only),
  and `with_resolver` (offline tests, pinned DNS). Custom denials beat `allow_if`. Link-local and
  metadata destinations cannot be allowed by any hook. IPv6 forms are also tested by their
  embedded IPv4 address against `deny_ranges` and `deny_if`.
- Add `ClientConfig::first_party(hosts)`, `Client::first_party(hosts)` and
  `AsyncClient::first_party(hosts)`: only the listed hosts (exact match), only over HTTPS, on every
  redirect hop; resolved addresses are classified with the public-web classes unless the host is opted out with `allow_private_resolution`.
- Add `AddressPolicy::resolve_vetted(host, port) -> Result<Vec<SocketAddr>, HttpError>`: resolve once and
  vet with exactly the client rules, so other transports apply the identical policy and pin to the
  returned addresses. A transport that cannot pin leaves a DNS-rebinding window.
- First-party hosts are classified with the public-web classes on their resolved addresses. A listed host
  that resolves to a private address is refused unless `AddressPolicy::allow_private_resolution(host)`
  opts it out (on-premises servers). Link-local, metadata, `deny_ranges` and `deny_if` still apply.
- Add `ClientConfig::address_policy`, `ClientConfig::proxy` and `ClientConfig::proxy_bypass_first_party`
  (public fields with builder methods), `ProxyMode::{None, Environment, Explicit(url)}` and
  `Client::try_new`. **Behaviour change:** environment proxies are no longer honoured by default
  (`ProxyMode::None`); set `ProxyMode::Environment` (`ALL_PROXY`, `HTTPS_PROXY`, `HTTP_PROXY`,
  `NO_PROXY`, either case) or `ProxyMode::Explicit(url)` (`http`/`https` only) to use one. The proxy
  endpoint is trusted (no address-class denial, often a private address). Every destination is still
  vetted: IP literals and `localhost` by class, hostnames by name rules (`localhost`, `*.localhost`,
  `*.local`, `*.internal` and single-label names refused unless `allow_if` lists them), metadata names,
  the first-party pin, and every redirect hop. The proxy resolves hostnames itself, so their addresses
  cannot be pinned: the guarantee through a proxy is name- and literal-based, weaker than a direct
  connection. Hosts matching `NO_PROXY` connect directly with the full check.
  `proxy_bypass_first_party(true)` skips the proxy for a first-party client. Proxy credentials never
  appear in `Debug` or errors.
- Add `HttpError::AddressDenied { host, addr, class, reason }`. `addr` and `class` are `Option`
  because some denials concern a name or scheme, not an address. It is never retried and its text is
  scrubbed like every other error. Exhaustive `match` expressions need another arm.
- Redirects are now followed by the crate, hop by hop, in both clients; ureq and reqwest never follow
  one. `max_redirects` and `max_redirects_will_error` keep their meaning. Rules match ureq's
  (301/302/303 and other 3xx become `GET` except `GET`/`HEAD`; 307/308 are not followed for
  `POST`/`PUT`/`PATCH`/`DELETE`; a 3xx without `Location` is returned). On a cross-origin hop
  (scheme, host or port differs) `Authorization`, `Cookie`, any header whose name contains
  `authorization`, `authentication`, `cookie`, `token`, `secret`, `api-key`, `apikey` or `password`,
  and any header holding a recorded secret value are dropped. Same-origin hops keep them (ureq
  dropped `Authorization` and `Cookie` on every hop).
- URLs are never echoed with their query string or userinfo. `RetryEvent::url`, `Request`'s `Debug`
  and every error and event that mentions a URL render `scheme://host[:port]/path?[redacted]`; any
  `scheme://...` text inside a message from a lower layer is rewritten the same way, and the query and
  userinfo of the request URL join the scrub list. This covers `InvalidRequest`, `Transport`,
  `Timeout`, `Stream` and `AddressDenied`; a `Status` body is the server's text and is only scrubbed
  of secret values.
- `Client::send_headers(req) -> ResponseHead { status, headers, final_url, hops, attempts }` and
  `Request::headers_only()` return status and headers for any status (3xx with redirects off, 4xx,
  5xx after retries) without reading the body, with the same per-hop address policy; the unread body is
  dropped, which closes that connection. `Client::stream_any` returns any status with its headers and
  streaming body, like `AsyncClient::stream_any`. `Client::stream` still turns non-2xx into
  `HttpError::Status`.
- `HttpError::Timeout` is now `Timeout { message, phase }` and `HttpError::Transport` gains `phase`, with
  `Phase::{Connect, Headers, Body, Redirect}` and `HttpError::phase()`. `connect_phase` stays and is
  true exactly for `Phase::Connect`. `Redirect` marks failures on a redirect hop after the first request
  and an exhausted redirect limit. **Source-level change:** patterns `HttpError::Timeout(_)` become
  `HttpError::Timeout { .. }`, and exhaustive `Transport { .. }` patterns need `..` or `phase`.
- `AsyncClient::stream` and `stream_any` honour `Request::timeout` as the total stream budget, like
  `Client::stream`. `AsyncClient` also applies secret scrubbing and URL redaction to its errors and
  retry events, as the blocking client does.
- `testing::loopback_policy()` and `testing::loopback_config()` allow the `MockServer` through
  `allow_if` for consumer tests. The `async` feature now enables `tokio/net`.
- Add `HttpError::class() -> ErrorClass` with `ErrorClass::{Auth, RateLimit { retry_after }, Server,
  Client, Timeout, Transport, Cancelled, AddressDenied, Invalid}`, so apps map their own error classes
  and retry sets from one typed helper. The table is in the README.
- Source-level changes for code that builds structs by hand: `Request` gains private fields, so
  external struct literals of `Request` no longer compile; use `Request::new`/`get`/`post`/`put`/`delete`
  and the builder methods. `ClientConfig` gains the public fields `redact_values`, `address_policy`, `proxy` and
  `proxy_bypass_first_party`, so literals must use `..ClientConfig::default()`, as the README already shows.


## 0.2.5

- New default-on feature `untrusted` gates the `untrusted` module and its only dependency,
  `rightkit-fs` (SHA-256). Default builds are unchanged; HTTP-only consumers can use
  `default-features = false, features = ["gzip"]` to drop `rightkit-fs`.
- `getrandom` 0.3 -> 0.4 (retry jitter only), matching `rightkit-logs`/`rightkit-pdf` and the
  newest major already in the lockfile.

## 0.2.4

- Internal: rename a private helper to satisfy clippy `wrong_self_convention` (no API change).

## 0.2.3

- Add `AsyncClient::stream_any`: streaming request returning any final status
  with its headers and streaming body (the caller inspects 401/404 etc. and
  bounds the body). Dropping the future or stream cancels the request.

## 0.2.2

- Add optional `async` feature: `AsyncClient` (reqwest + tokio, rustls only) with
  the same policy layer as `Client` (shared `ClientConfig`, `Request`, `Response`,
  `HttpError`): per-phase timeouts, retry/backoff with `Retry-After`, retry-safety
  for non-idempotent methods, redirect limit/credential rules, user agent,
  environment proxies, bounded bodies, URL-free error messages.
- Add `AsyncStreamResponse`/`BodyStream` (typed-error chunk stream with stream
  and body deadlines) and `SseStream` (`sse()`, `sse_with_limits()`).
- Add `SseDecoder::with_limits(max_line, max_event)`; `SseDecoder::new` is
  unchanged (events unbounded). Default features and the blocking API are unchanged.

## 0.2.0

- Breaking: `ClientConfig::connect_timeout` & `response_timeout` now use
  `Option<Duration>`. Wrap explicit durations in `Some`; `None` removes per-phase
  deadlines. Default connect/header deadlines remain 10s/60s.
- Add `ClientConfig::recv_body_timeout`, optional total body-phase deadline
  independent of connect, header & global deadlines. Default: `None`.
- Add `ClientConfig::max_redirects_will_error`, default `true` like ureq.
  Exhausted nonzero redirect limits map to `HttpError::Transport` with
  `connect_phase: false`, retaining idempotent retry behavior. `false` returns
  final 3xx; zero redirect limit retains no-follow behavior.
- Enable `gzip` feature by default, forwarding `ureq/gzip` for automatic
  negotiation & transparent decoding. Use `default-features = false` to opt out.
- Preserve typed `HttpError::Timeout` for ureq timeouts wrapped by body readers.
