# Changelog

## 0.3.19

- Additive: `BrowserPage::console_error_count` counts error lines without copying the console. Not compiled.
- Fixed: `capture` sets `admission: None` explicitly, its network policy being the gate; the docs of `LaunchOptions::admission`, `BrowserPage::raw` and the crate now name what skips the hook. Not compiled.
- **Fixed:** a fixture launch that outlives `expires_after_ms` reports `FixtureError::Expired`, not `Revoked`. Not compiled.
- Addresses are classed and hard-blocked by `rightkit_http::netpolicy`, the HTTP clients' classifier, in place of this crate's own copy. New dependency: `rightkit-http`. Not compiled.
- **Security:** `fill_secret` reads the claimed and the page's origin with the `url` crate, as the browser does. Not compiled. (audit 022-1)
- A fixture's lease (`expires_after_ms`) starts when its browser answers, not when the launch is asked; the launch has its own 60 s bound. Expiry after that is as before. Not compiled.
- Confined fixture sessions on macOS need macOS 26; on macOS 15 the launch is refused (`ConfinementUnavailable`) and the confinement is not widened for it.
- Known limit, for a next version: find a Chrome switch that keeps a headless start away from the window server, so the profile also works on macOS 15.
- Fix: a URL that an interceptor rewrites to is checked by the network policy before it is sent. Not compiled.
- Fix: Chrome for Testing candidates are absolute; with no home directory the ones under it are left out. Not compiled.
- Fix: a symlink target over 4096 bytes fails the install instead of being cut short. Not compiled.
- Fix: a transient accept error no longer ends the fixture server. Not compiled.
- Fix: `source_digest` streams into the hash: the same digest, without a value per byte. Not compiled.
- Fix: `goto` and `reload` fail after 60 s when a load never settles. Not compiled.
- Fix: a failed drag or key chord releases the button or modifier it pressed. Not compiled.
- Fix: `observe` does not read the value of a password field. Not compiled.
- Fix: ref actions no longer send their internal probe through the admission hook as an `Eval`. Not compiled.
- Changed: `fill_secret` refuses a `Target::Selector`; pass a ref. Not compiled.
- The design-mode prompt box is now closed to page script, so page code cannot write the text a submission sends. Not compiled.
- Windows fixture serving no longer copies each body or rebuilds the permitted URL set for every request. Not compiled.
- screenshot_to writes the file without blocking the async runtime. Not compiled.

## 0.3.18

- Security (not compiled): `100.100.100.200`, `168.63.129.16`, `192.0.0.192`, `fd00:ec2::/32` and IPv6 forms that embed them are hard-blocked like link-local: no allow list, class allowance or callback opens them while `hard_block_link_local` is on. An address in `64:ff9b:1::/48` is classed and hard-blocked by every IPv4 address it can embed.

## 0.3.17

- **Fixed: Chrome's helper processes no longer survive a stop on Unix.** Looking for the exit reaped the leader, after which its process group was never signalled. The look no longer reaps, and the group is killed while the unreaped leader still holds its id.
- **Fixed: a consented real-profile session no longer types into a password field reached by focus or a ref.** The refusal matched only the target string, so `type_text`, `press` and a `fill` by `Target::Ref` passed. The focused element is now checked before every key that could write. DevTools follows the focus through closed shadow roots and frames, and the check runs in an isolated world. A frame, `<object>` or `<embed>` page DevTools cannot show from this page (one in its own process) is refused.
- **Fixed: a plain-HTTP proxy request is always decided by the callback or destination filter.** A page check recorded `(host, port)` for any scheme, so after `fetch("https://site:80/")` a worker's `http://site/` request was not asked about and left in plaintext. Behaviour change: the proxy now asks again, as `Connect`, for plain-HTTP requests a page check already allowed.
- **Open gap (audit 028-1), not fixed:** an allowed image from evil:443 records the host and port as allowed; a worker can then POST page data there. Closing it needs the worker's own requests intercepted; refusing the pair at the proxy would also refuse the CDN pictures of sign-in pages and `ws://` hot reload on loopback.
- **Fixed: in a consented real-profile session a `keydown` handler cannot move the text being typed into a password field.** A key that writes text is sent without it, the focus is checked again, then the text is sent. Limit: DevTools cannot check and write in one step, so a `keypress` or `beforeinput` handler or a timer can still move the focus after the second check, and a `keydown` handler can still redirect `Backspace`, `Delete` or a paste. The next key is checked again, but a page that moves the focus back after each write can do this on every key.
- `fill_secret` and `fill_secret_bound` into a password field are refused (`Denied`) in a consented real-profile session. This is intended: a password never passes through the agent there, and sign-ins come from the copied session. Card fields that are not password inputs are still filled, and other sessions are unchanged.
- **Fixed: a browser archive with two members of one name is refused, as documented.** Only the last of them was seen, so it was accepted.
- **Fixed: a name that resolves to several addresses is judged by the worst of them.** `NetworkPolicy::check` looked at the first address that is not public, so an allowed private address listed first hid a link-local or loopback one. The connection itself tested every address already.
- **Fixed: two browser profiles never share one attached session.** `Work 1` and `Work-1` got the same private copy, so one opened with the sign-ins of the other. The new `imported_profile_name(root, consent)` ends the folder name in a digest of the exact profile name; a copy made before is still found when its import record names that profile. It also keeps the name of a long profile within the limit of 64 characters, which used to be refused.

## 0.3.16

Additive (Prana VLT-2). Written, not compiled by its author; the gate compiles it. No unit tests, per the 2026-11-03 rule. No default behaviour changed.

- **Added (feature `secret-fill`): `BrowserPage::fill_secret_bound(target, secret, page, form_action, revision, clear)` and `BrowserPage::navigation_revision()`.** A typed fill bound to what the vault verified, not only to an origin. `page` and `form_action` are `(host, port, path prefix)`. Refused with nothing typed unless, at the moment of the call: the revision equals the page's current observation epoch (a replaced document is `StaleRef`); the page's own address is `https` on exactly that host and port with a path inside the prefix at a segment boundary (percent-encoding, backslash, empty and dot segments never match); the field belongs to a form whose resolved submit address (read from the live document with `document.baseURI`) is `https` on exactly the bound host and port inside its prefix, and no control of that form carries its own `formaction`; and the field is a password or card field. A field in another frame is never reached because refs resolve in the main document only. `fill_secret` shares the typing tail. Since 0.3.17 both refuse a password field in a consented real-profile session.
- **Added: `DestinationFilter::for_sites(sites, classes)`.** A closed list of approved sites and their subdomains for the given resource classes.
- **Added (feature `profile-vault`): `ProfileVault::with_sealed_root_key(root_key)`.** For a headless Linux host with no OS credential store: each vault's key is HKDF-SHA256 of the service manager's sealed root key with the profile's account name as context, so each agent has its own key from one sealed key. The credential store is not asked, a changed root key fails authentication (`Corrupt`) and never mints a new key, and a root key under 32 bytes is refused. Pair it with `rightkit_credentials::Store::sealed_service_key` (0.5.14), which only the vault process should call.

## 0.3.15

Additive (Prana VLT-1, with rightkit-credentials 0.5.13). Written, not compiled by its author; the gate compiles it. No unit tests, per the 2026-11-03 rule.

- **Added: `DestinationFilter`, `DestinationRule`, `ResourceClass` and `NetworkPolicy::with_destination_filter`.** A closed list of destinations by resource class, so script, worker, fetch, XHR, WebSocket and every other connection must go to a listed host and port, not only the page address. A rule names one host exactly (`DestinationRule::exact`) or a domain with its subdomains on a label boundary (`subdomains_of`), the ports (default 443) and the classes (default all). Only `https` and `wss` match, an unknown resource type counts as `Connect`, a request that matches no rule is denied, and an empty filter denies every networked request. The filter can only deny: a request it permits still meets every default block (private, loopback, link-local, metadata, unresolved) and the per-request callback, so it never opens one. It runs where the callback runs, for page requests (every redirect hop and subresource) and, through `admit_proxied`, for the connections page interception never sees (workers, WebSocket handshakes). Its denial reason names the class, host and port, never the URL. `with_destination_filter` also turns `unrestricted` off, and a later `allow_with` does not remove it. A policy with no filter behaves exactly as in 0.3.14. Limits: the filter decides per host and port for proxied connections, not per path; a rule naming a public suffix (`co.uk`) allows every site under it, because the crate does not carry the public suffix list.
- **Added (feature `profile-vault`): `ProfileVault::for_agent(store, root, &AgentProfileId)` and `ProfileVault::agent_id`.** One profile per agent, named `agent.<id>`: its own sealed file, working directory, lock and credential-store key (the account carries the profile name). The identity type is `rightkit_credentials::vault_request::AgentProfileId`; the crate now requires `rightkit-credentials` 0.5.13 for it. Nothing about the archive format changes, and `ProfileVault::new` is unchanged.
- No public type or function changed; no default behaviour changed.

## 0.3.14

Behaviour change for builds that relied on the environment (bogusyogi/rightkit#1805, CodeRight #567). Written, not compiled by its author; the gate compiles it.

- **Changed: the two environment overrides of Chrome resolution are behind the new off-by-default cargo feature `host-env`.** `RIGHTKIT_CHROME_FOR_TESTING` (an executable) and `RIGHTKIT_CHROME_FOR_TESTING_ROOT` (the managed root) are class S3 release-switch selectors: the release gate refuses any binary whose bytes contain the name (CodeRight Mac package, rule `release-switch-names`). A default build now resolves `LaunchOptions::chrome_path`, then the managed `current` folder at the default root, then app installs and caches, and reads neither variable; the install hint no longer names them. With `host-env` the behaviour is exactly 0.3.13.
- **Changed: `CHROME_FOR_TESTING_ENV` and `CHROME_FOR_TESTING_ROOT_ENV` exist only with `host-env`.** No crate in this repository, and no Pulse, CodeRight or HeardRight source, uses either constant (only the literal names appear, in scripts and test code), so no consumer breaks; it stays a patch release for that reason. A tool or test that still sets the variables enables `host-env` (the R2 consumer `ci/consumers/rightkit-browser` does).
- Unchanged and not S3 selectors this release removes: `PUPPETEER_CACHE_DIR`, `PLAYWRIGHT_BROWSERS_PATH` (cache locations), `CHROME` (system Chrome, only with `system_chrome`), `RIGHTKIT_CHROME_HEADLESS_SHELL` (Windows fixture only).
- Tests (`tests/devtools_pipe_e2e.rs`, `tests/kill_on_parent_exit_e2e.rs`) now read the two names themselves and pass the executable explicitly, so they run the same in the default, all-features and per-feature rounds.

## 0.3.13

Additive (bogusyogi/rightkit#1802, CodeRight #567). Written, not compiled by its author; the gate compiles it.

- **Changed: Chrome opens no debugging port on any platform.** Every launch (`BrowserSession::launch`, `attach_user_browser` and `attach_user_browser_revocable`, and the macOS and Windows fixtures) passes the DevTools pipe switch and talks CDP over a descriptor or handle pair it hands to Chrome. On macOS and Linux Chrome reads commands on fd 3 and writes replies on fd 4; the parent's copies of Chrome's two ends are closed as soon as the spawn returns, and no other descriptor above stderr reaches Chrome. On Windows an ordinary launch passes an inherited handle pair with `--remote-debugging-io-pipes`, the way the fixture already did. Security effect: before, Chrome listened on `127.0.0.1:<random port>` with no authentication for the life of the session, so any local process could drive the browser (cookies, pages). Now the browser has no listener at all.
- **Changed: one loopback relay for every launch.** chromiumoxide connects only to a WebSocket URL, so the Windows `PipeBridge` is now the relay on every platform, with the restrictions it already had: the URL path is a 256-bit random secret (never in argv or the environment), the handshake must be a `GET` upgrade on exactly that path with no `Origin` header, the peer must be 127.0.0.1, and the listener is dropped as soon as the first authenticated client is accepted, before any pipe traffic. The secret is never put in an error message. An ordinary session relays until it stops or Chrome's pipe closes; a fixture relay is still bound to its lease.
- **Changed: launch readiness is a real answer from Chrome.** Pipe-mode Chrome prints no "DevTools listening" line, so `launch` now returns only after Chrome answers `Browser.getVersion` over the pipe, within `launch_timeout` (it used to bound the wait for that stderr line). A Chrome that does not answer is killed and the launch fails with its exit status and stderr tail.
- **Changed: `validate_extra_args` also refuses `--remote-debugging-io-pipes`**, which would redirect Chrome's pipe pair.
- No public type or function changed. Needs `libc` on Unix; `async-tungstenite` and `getrandom` are now dependencies on every platform (they were Windows only). New end-to-end test `tests/devtools_pipe_e2e.rs` (Linux and macOS): a real Chrome launched with the defaults answers a page script, runs with the pipe switch and no debugging port switch, listens on no TCP port, and is gone after `shutdown`.

## 0.3.12

- Fixed: on macOS and Linux Chrome is tied to the host (`kill_on_parent_exit`, spawned from a dedicated launcher thread), so a crashed or SIGKILLed host no longer leaves Chrome running (CodeRight #470).
- **Added (feature `secret-fill`): `BrowserPage::fill_secret(&Target, &rightkit_crypto::Secret, claimed_origin, clear)`** (AG-14, typed fill on Linux and every other platform the crate runs on). Nothing is typed unless the claimed origin equals the origin of the page's own address and the target is one `<input>` of type password or with an `autocomplete` of `current-password`, `new-password` or `cc-*`; refusals are `Denied` or `Invalid` and carry no value. The audit record holds the character count only. The secret is wiped on drop; the per-key event descriptors are not (a limit). Written, not compiled.

Additive (AG-10 / RK-12, blueprint 2026-11-24). Written, not compiled. No unit tests, per the 2026-11-03 rule.

- **Added: `BrowserPage::act(node_ref, &RefAction) -> ActResult`.** One action on an observed ref (`RefAction::{Click, DoubleClick, Hover, Fill { text, clear }, SelectOption { value }}`), then the diff it caused (`ObservationDiff`: `added` nodes with their new refs, `removed` selectors, `changed` role/name/visible/disabled before and after, both epochs, both URLs, `document_replaced`). The action and the observation after it run under one hold of the page lane. The admission hook sees the ref plus the element's role and name.
- **Changed: the ref check compares role.** A ref was checked by epoch, tag and name; the role stored at observe was never compared, so a same-tag element that took over a selector with another role passed. The check now also requires the role as `observe` computes it (one shared JavaScript expression, `ROLE_EXPR`, serves both). A mismatch is `BrowserError::StaleRef`, as before. Affects every `Target::Ref` use (`click`, `fill`, ...), not only `act`.
- **Changed: a ref goes stale when its frame is replaced.** `observe` records the main frame's id and loader id; a ref is refused when they differ now (a link click, a script navigation or a reload that `goto`/`reload`/`history` did not themselves invalidate), and the epoch advances when the document is replaced even if its controls look the same. An observation that straddles a document swap fails with a `Cdp` error instead of mixing two pages. Only the main frame is observed (unchanged), so iframe replacement is not tracked.
- **Added: action-loop watchdog.** An action (or a failed action) that leaves no diff counts against its (ref, action) pair; after `DEFAULT_ACTION_LOOP_LIMIT` (5) in a row the next identical one is refused with the new `BrowserError::ActionLoop`, and so is every action after it until `reset_action_watch()`. `set_action_loop_limit(n)` (n >= 1) changes the limit. A diff, or a different action or ref, resets the count. A, B, A, B cycles are not detected. `BrowserError` gains the `ActionLoop` variant: a caller that matches it exhaustively must add an arm.
- Pulse pins `rightkit-browser =0.3.7` (`core/Cargo.toml`). To adopt: move the pin to the release that carries this entry (crossing 0.3.9 changes the `ScreenshotOptions` struct literal, which Pulse does not use; 0.3.11 requires `rightkit-models` 0.7.0); rebuild `core/src/browser/mod.rs:518-604` and the driver on `observe` + `act` instead of `Target::Point`; map `StaleRef` and `ActionLoop` in `driver.rs` `map_error` to their own codes (today both fall into `browser_failed`); keep `reset_action_watch` for the owner's "continue".

## 0.3.11 (unpublished)

- Requires `rightkit-models` 0.7.0 (one on-disk model store, shape review 2026-11-11, pending the owner's confirmation). No behaviour change in this crate.
- Note for macOS: with the real keychain (0.3.9) the hosted macOS verify host stalls in the first cookie operation of the registry consumer; the consumer now names the sub-step that stalls, and the verify host sets up its own unlocked default keychain. Chrome's keychain behaviour is unchanged by this crate.

## 0.3.10
- Docs: links to `profile-vault`-only items (`ProfileVault`, `LaunchOptions::encrypted_profile`, `VaultError`, `ProfileSpec::Encrypted`) are plain code, so the default-feature doc build (`-D warnings`) passes.

## 0.3.9 (unpublished)

- **Changed: Chrome now uses the real OS keychain.** `--use-mock-keychain` and `--password-store=basic` are removed from the base launch flags (`src/session.rs`; Adrian: no mocks, real data) (#1306). On macOS Chrome (or Chrome for Testing) may ask for access to its "Safe Storage" Keychain item the first time; the macOS fixture runs under Seatbelt, which does not grant Keychain access, so its Chrome cannot read that item (device run needed to confirm it starts and runs cleanly).
- **Added: feature `profile-vault`, `ProfileVault` and `ProfileSpec::Encrypted` / `LaunchOptions::encrypted_profile`** (#1306, Pulse #577 BD11). The persistent profile is one AES-256-GCM chunked, authenticated file (`<name>.rkvault`) keyed from `rightkit-credentials` (`Store::get_or_create_key`, account `rightkit-browser.profile-vault.<name>`) through HKDF-SHA256 from `rightkit-crypto`. The authenticated header binds the format version and the profile id. A session decrypts to a private `<name>.work` directory (0700 on Unix), and `shutdown`/`close`/`cancel`/`Drop` re-seal (atomic replace) and wipe it. Crash recovery at next start: a leftover working directory with state `open` is sealed into the vault then wiped; `extracting` or `sealed` is only wiped. A key that cannot be read is `VaultError::KeyUnavailable` (nothing touched); a vault whose key vanished is `KeyLost` and is never overwritten; a second session is `InUse`. `ProfileVault::migrate_plaintext` moves an earlier plaintext `Named` profile into the vault (verified by re-reading it) and `discard` is the explicit way out of `KeyLost`/`Corrupt`. Archive format decision: a purpose-built stream (directories and regular files only, no symlinks, escaping paths refused), no tar or zip dependency; details in the README and `src/vault.rs`. New optional dependencies `rightkit-credentials` and `rightkit-crypto`: the crate's Cargo.lock must be regenerated by the root integration.
- **Added: `BrowserSession::close()`, `shutdown_report()` and `cancel_report()` and `StopReport`.** `shutdown()` and `cancel()` returned unit and discarded the process-termination result. The new calls return the terminal outcome of each cleanup step: process tree stopped, profile released (temporary profile gone, or encrypted profile sealed and wiped). A temporary profile that is still on disk after removal is now reported instead of ignored. New `BrowserError::Stop` and (feature `profile-vault`) `BrowserError::Vault` (#821, #1306).
- **Added: `capture(CaptureRequest, &CaptureCancellation) -> CaptureReport`** (#821, option 2). Loads one real http(s) URL in its own session at one viewport and returns the load result, PNG screenshot, navigation and paint metrics, console and uncaught exceptions, and with feature `axe` the axe-core result, each written as an artifact with length and SHA-256 and bound to the session id, PID, profile, page, target, frame, loader and main-world execution context and to the caller's plan, source, probe and action digests. Failure, timeout and cancellation return the partial output plus the terminal cleanup result; unavailable or truncated observations, a failed or HTTP error load and incomplete cleanup make the status `Incomplete` with reasons. Option 2 over option 1 (`FixtureSession`): a fixture serves sealed synthetic files and Adrian's rule is no fixtures or dummy data, while Legion's live surfaces are real pages. No script evaluation is exposed; observations run in an isolated world.
- **Added: feature `axe`, the vendored axe-core 4.14.0** (`third-party/axe-core/`, unmodified `axe.min.js`, SHA-256 `20c09fe1...e878` checked before every use, MPL-2.0 text, upstream pointer and notice). MPL-2.0 is already allowed by the workspace `deny.toml` for unmodified third-party code and the crate code stays `MIT OR Apache-2.0` (same layout as rightkit-ffmpeg's `third-party/`); off by default so a consumer without it ships no MPL-covered file (#821).
- **Added: `install::ensure_default_chrome_for_testing(progress)`** puts the pinned Chrome for Testing at the suite-wide `ManagedRoot::resolve()` with `(downloaded, total)` progress; `ManagedRoot` itself has been re-exported since 0.3.5 (#736).
- **Added: `BrowserPage::set_user_agent(ua, accept_language)`** (`Emulation.setUserAgentOverride`) and **`BrowserPage::set_extra_headers(&[(name, value)])`** (`Network.setExtraHTTPHeaders`): validated (token names, no CR/LF/NUL, at most 32 headers, duplicates refused, values never in the admission detail), admitted as `Eval`-kind effects (#736).
- **Fixed: per-user Windows installs are found.** `find_chrome` and `real_session::browser_executable` also look under `%LOCALAPPDATA%` (Chrome, Edge, Brave) after the machine-wide paths (#736).
- **Added: `run_visible_until_exit(VisibleLaunch)`** opens a visible browser on a caller-owned profile directory without a DevTools endpoint and returns the exit status once the person closes it (sign-in flows) (#736).
- Cookie import already on main (0.3.5): `cookies::parse_netscape` and `BrowserPage::import_cookies` (#736 item 3).
- **Changed (breaking for struct literals): `ScreenshotOptions` gains `format`, `clip` and `scale`.** `ScreenshotFormat::{Png, Jpeg { quality }}` (quality 1 to 100; `omit_background` refused with JPEG), `ScreenshotClip { x, y, width, height }` and `scale` (positive, finite; with no clip it captures the visual viewport at that scale). `ScreenshotOptions` is no longer `Eq` because of the float fields. `ScreenshotOptions::default()` is still the viewport as PNG (#921).
## 0.3.8 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.3.7 (unpublished)

- Dependencies (Windows): `async-tungstenite` 0.32.1 -> 0.35 (tungstenite 0.30) and `getrandom` 0.3.4 -> 0.4; no source change. (rightkit#1284)

## 0.3.6 — unreleased

- **Fixed: the network policy callback now also decides traffic the page never sees (rightkit#925).** Before, the egress proxy decided only with the DNS pin, so workers, SharedWorkers, WebSockets and Chrome's own background fetches ignored a `Deny` from the `allow_request` callback; and a page request allowed to `127.0.0.1:A` approved the whole host, so other loopback ports passed. Now each session records the `(host, port)` pairs the page requests were allowed for, and the proxy asks the callback once for any other pair, as `resource_type = "Connect"` with `https://host:port/` (CONNECT) or the full URL (plain HTTP); the pin and the metadata/link-local block still always run. No API change; sessions without a callback are unchanged.
- Behaviour change for callers that restrict loopback ports (GenRight): workers and WebSockets now get only the allowed port, as the callback intended.
- **Fixed: fixture lease expiry is always reported as `Expired`, never `Revoked`.** The lease timer and the run deadline fired together, so a verify poll could see the timer's revocation first; an earlier security revocation still wins.
- Documented gaps: a page-allowed `host:port` is not re-decided for another scheme on the same pair; a denied `Connect` attempt still appears in `pinned_connections()`.

## 0.3.5 — 2026-10-20

- Requires rightkit-sandbox 0.6.1: Chrome for Testing 156 (the pinned Stable) needs the Core Animation render-service lookup in the macOS fixture profile.
- Chrome for Testing 155.0.8059.39 -> 156.0.8078.47 (current Stable): archive and executable SHA-256 pins recomputed from the official downloads.
- **Fixed: `install::ensure_chrome_for_testing` was uncallable** — `ManagedRoot` is now re-exported, so callers can construct the root it takes (ScrapeRight G8).
- Added: `cookies::parse_netscape` and `BrowserPage::import_cookies` — bounded Netscape cookies.txt parsing (values redacted in Debug and errors) and CDP import into the current profile; domain filtering and consent stay with the caller (ScrapeRight G7).
- Raises rightkit-models dependency floor to 0.5.0.
- Added (feature `cookie-export`, PK12-4): `CookieExport`, the cookie artifact owner for ScrapeRight's in-app sign-in. It keeps the cookies of declared domains (the domain and its subdomains; case and leading dot ignored), serialises them as Netscape `cookies.txt` and publishes the file privately through rightkit-fs `AtomicWriter` (owner-only from creation, durable, bounded Windows sharing retry). An export with nothing in the declared domains, a cookie the format cannot carry (unless `skip_invalid(true)`), too many cookies or too large a file writes nothing; the text is parsed back and compared before writing and the staged temp file is read back before it replaces the artifact, so a failed export leaves the old file byte for byte. `CookieExport::clear` / `clear_with(path, callback)` remove the artifact and run the callback only once it is gone (`ClearOutcome::{Removed, Absent}`), which is where the caller invalidates its engine authentication snapshot. Errors and `Debug` carry counts and field names, never a cookie name or value. The `#HttpOnly_` prefix is off by default (`mark_http_only(true)` writes it): ScrapeRight's `cookie_pairs_from_netscape` skips every `#` line, so the prefix would hide the HttpOnly session cookie from it.
- Added: `NetscapeCookie::new(domain, name, value)` with `with_include_subdomains`, `with_path`, `with_secure`, `with_http_only`, `with_expires` and `CookieFieldError`, so a caller can build cookies from its own store; the checks are the ones `parse_netscape` applies. A host starting with `#` is now refused by the parser as well (it could only be read as a comment).
- Raises the optional rightkit-fs dependency floor to 0.4.3 (`try_sync_dir`).
- Fixed (Windows, standard user): the fixture Chrome launch no longer fails with `AppContainer ancestor access failed on C:\Users: Win32 error 5`. Raises the rightkit-sandbox requirement to 0.6.0 (the manifest floor; it carries the 0.5.1 pipe-pair launch), whose pipe-pair launch skips ancestor traverse ACEs the user cannot write instead of failing (grants stay strict). No browser source change.

## 0.3.4 (2026-10-17)

- Doc fix (rightkit#267): the `PINNED_CHROME_FOR_TESTING` comment no longer says every digest is `Sha256Pin::Todo`; the 155.0.8059.39 table carries recorded digests for mac-arm64, mac-x64, linux64 and win64 (plus the win64 headless shell). `Sha256Pin::Todo` still refuses a download.

Additive for the CodeRight and GenRight ports (#463, #575-#579, #641). Nothing removed. Two behaviour changes: `BrowserPage::history` waits at most 10 s, and `observe` makes two more CDP calls (the main frame id and a depth-bounded accessibility tree). `ObservedNode` and `Observation` gain public fields, so code that builds them by struct literal must add the fields; code that only reads them is unaffected.

- `BrowserPage::history` waits at most 10 s for a navigation event after the traversal (#576). A bfcache or same-document traversal returns instead of hanging; the page is read as it is.
- `BrowserPage::accessibility_tree_with(depth)`: the accessibility tree cut off below `depth` (#577). `accessibility_tree()` is unchanged.
- `BrowserPage::frames() -> Result<Vec<String>>` lists CDP frame ids (#577). It returns `Result` because the CDP call can fail.
- `BrowserPage::target_id() -> &str` is the CDP target id, the stable identity of a tab (#577). `id()` is still the session's own sequence.
- `BrowserSession::new_page_with(url, PageSetup { interceptor, download })` installs the request interceptor and download behaviour before the first navigation, so the interceptor sees the very first request (#578). `new_page` is unchanged.
- `BrowserPage::scroll_by(target, dx, dy)` runs `scrollBy` on the element, point or window (#579). It is admitted as a wheel-kind effect.
- `BrowserPage::set_transparent_background(bool)` and `BrowserPage::screenshot_with(ScreenshotOptions { omit_background })` for alpha screenshots (#463). `screenshot()` is unchanged. The motion render and encode owner (rightkit-motion) is not in this crate.
- `observe` adds, on `ObservedNode`: `sensitive` (password-like fields; the name is already masked), `frame_id` (main frame id), `stable_id` (kept across consecutive observations of the same document for the same selector; `0` without a selector). `Observation` adds `ax: Vec<AxSummary>` (role, name, frame id of the non-ignored nodes of the main frame's accessibility tree, bounded to depth `OBSERVE_AX_DEPTH` = 12) (#575 is partial: `frame_id` always names the main frame, iframe content is not observed, and frame-qualified targeting is not implemented).
- `design_mode` module (#641): the picker runs in a host-created isolated world and reports through a `Runtime.addBinding` function bound only to that world, so page script cannot read or forge messages (console output is never trusted). `BrowserPage::enable_design_mode(nonce)` returns a `DesignModeSession` event receiver; `design_mode_result` shows the outcome in the popup. `DesignModeBridge::accept` takes a submission only with the right binding, context and nonce, an id above every earlier one (replay rejected), and one `NativeGestureLatch` gesture (a pointer press or key down the page dispatched; consumed per submission, 1.5 s window). Also: `normalize_capture_rect` and `build_design_mode_script(nonce)` (nonce non-empty ASCII alphanumeric; script is `src/design_mode_picker.js`). Replaces the console-marker API (`markers_for_nonce`, `parse_console_marker`, `accept_console_marker`), which was unreleased. The picker cannot read React fiber expandos from the isolated world, so component names are omitted.
- Not compiled or run yet.

## 0.3.4

Consented real-session mode (#286, #287). New items on a public enum (`ProfileSpec::ImportedFrom`, `BrowserError::Consent`, `BrowserError::Unsupported`): code that matches those enums exhaustively must add arms. Nothing else changed or removed.

- `default_browser() -> BrowserKind`: default web browser on Windows (registry `UserChoice`), macOS (LaunchServices handlers; Safari when none is recorded) and Linux (`xdg-settings`). `BrowserKind` is Chrome, Edge, Chromium, Brave, Safari, Firefox or Unknown.
- `UserConsentReceipt`: serde receipt the app persists and shows: id, browser, source profile, domains (`None` = all; each covers its subdomains), granted, expiry and revoked times. `revoke`, `is_active_at`, `permits_url`, `to_json` / `from_json`. `ConsentRevocation` is a live switch for a running session.
- `ProfileSpec::ImportedFrom { root, name, import: ImportSpec }` (and `LaunchOptions::imported_profile`): a named, locked RightKit profile seeded from a Chromium-family profile. Consent, browser and profile match, and domain narrowing are checked before any browser data is read. The cookie database, local storage and `Local State` are copied; `Login Data`, `Web Data` and history never are. A marker file records the consent id, so a later launch does not copy again unless `ImportSpec::reimport()` is set (re-import on demand). `purge_imported_profile` deletes an imported profile when consent is revoked. `list_profiles`, `user_data_dir` and `browser_executable` serve the consent screen.
- Every action of an imported session goes through a scope check ahead of the caller's admission hook: URLs outside the consented domains, non-http(s) pages, typing into a field whose target names a password, and any action after revocation or expiry are denied.
- `BrowserSession::attach_user_browser(consent, root, opts)` and `attach_user_browser_revocable`: visible session on a private copy of the consented profile, launched from the SAME browser executable so its sign-in key applies (Chrome 136+ ignores a debugging port on the default user-data directory and a running profile is locked, so the live browser is not driven in place). Chrome and Edge. Safari and Firefox return `BrowserError::Unsupported` (Safari goes through rightkit-automation).
- `LaunchOptions::headless(bool)` and `visible()`: headless or visible per session; the action API is identical.
- Not implemented: per-domain cookie counts (`ImportReport::domain_counts` is `None`; counting needs the cookie database opened) and cookie filtering by domain at copy time (the database is copied whole; actions are confined to the consented domains). A browser-extension / native-messaging route for the user's live browser is not built.
- Chrome for Testing digests (#267): the `chrome-pins` workflow downloads each pinned archive and records its SHA-256 and size; `node scripts/chrome-pins.mjs --apply chrome-pins.json` writes them into `PINNED_CHROME_FOR_TESTING` (and qa-chrome's pin). `cft_chrome!` gained a three-argument form that carries the digest. Not compiled yet.
- Not compiled or run yet. Needs a live run: Windows Chrome 127+ binds cookies with app-bound encryption to the Chrome install and may not decrypt in a copied profile; macOS Chrome keeps its key in the keychain under the same name the copy's browser uses (same executable), which a live run must confirm.

## 0.3.3

- Chrome for Testing lives at ONE fixed path: `<shared>/chrome-for-testing/current/`, with a single `current.previous` kept for rollback (Adrian's rule: no new id, no new folder, for every app). The resolver prefers `current`. An explicit path, RIGHTKIT_CHROME_FOR_TESTING and the Puppeteer/Playwright caches stay as dev fallbacks (#267).
- New `install` feature: `install::ensure_chrome_for_testing` for installer-time and updater-time delivery. It downloads through rightkit-models, checks the pinned SHA-256 before extracting, extracts to staging, swaps into `current` and keeps `current.previous`. Google does not publish digests for Chrome for Testing, so each pin is computed once when its version is pinned. Until then every pin is `Sha256Pin::Todo`, and the installer refuses to download with `DigestNotPinned`.
- Recorded measurement for the Chrome sandbox-access check (Windows AppContainer grants), from GenRight on the Dell: 34 s with the managed Chrome for Testing, which already carries the grants, against 152 s with a Playwright copy that lacks them and must be granted on first launch (#221).
- Not compiled or run yet.

## 0.3.2

Additive: no existing item changed or removed. New items on `BrowserPage`, so a minor bump.

- Request interception hook: `BrowserPage::set_request_interceptor(Option<RequestInterceptor>)`. The hook receives each paused request (`InterceptedRequest`: url, method, headers, resource type, frame id, redirect marker, stage) and answers `InterceptDecision::{Continue, ContinueWith(ContinueOverrides), Fulfill, Fail(InterceptFailure)}`. Redirect hops arrive as their own requests with `redirected_from` set, so an origin pin revalidates each hop. It runs after `NetworkPolicy`, whose refusals stay final; a hook can only narrow what the policy allows. A hook silent for 30 s fails the request. Works on unrestricted sessions too (Fetch interception starts on first use). Not available on fixture pages, which own `Fetch`.
- `BrowserPage::accessibility_tree()` returns `Vec<AxNode>` from `Accessibility.getFullAXTree` (role, name, description, value, properties, parent/child ids, backend DOM node id, frame id; ignored nodes flagged).
- Exception events: `BrowserPage::exceptions()`, `clear_exceptions()` and `subscribe_exceptions()` (a `tokio::sync::broadcast` receiver) carry `PageException` (text, description, url, line, column, timestamp, stack frames) from `Runtime.exceptionThrown`. They are collected from page creation, before the first navigation. At most `MAX_EXCEPTIONS` (200) are kept. The existing console log still gets its `exception` line.
- `BrowserPage::set_page_scale(f64)` (`Emulation.setPageScaleFactor`; positive and finite).
- `BrowserPage::set_download_behavior(&DownloadBehavior)` (`Browser.setDownloadBehavior`): `Deny`, `Allow { dir }`, `AllowAndName { dir }`, `Default`. A directory must be absolute and exist. Admitted through the admission hook as an `Eval`-kind effect with detail `download_behavior ...`.
- Unit tests decode recorded CDP wire messages (requestPaused incl. a redirect hop, getFullAXTree, exceptionThrown) and check the exact commands built for continue, fulfil and fail, with no browser.

## 0.3.1

- Republished on the renamed dependencies: `rightkit-child-process` (was `rightkit-process`). The 0.3.0 on crates.io was packaged before the renames and still named the old crates.
- Requires `rightkit-sandbox` 0.4.0 (was 0.3.5), so a fresh resolution no longer reaches a release that names renamed-away crates.
## 0.3.0

- Windows fixture: runs `chrome-headless-shell.exe` (same Chrome for Testing version, `chrome-headless-shell-win64/` beside `chrome-win64/`; override `RIGHTKIT_CHROME_HEADLESS_SHELL`) instead of `chrome.exe`, because `chrome.exe`'s browser process unconditionally starts the crashpad handler (`components/crash/core/app/crashpad_win.cc`), whose `CreateNamedPipe` is denied inside an AppContainer (CHECK, exit 0x80000003); the shell never starts it on Windows (`headless/lib/headless_content_main_delegate.cc`). `--headless=new` is not passed to the shell. Fixture only; production launches and macOS are unchanged.

- **Breaking (0.x minor):** the public exhaustive `BrowserError` gained the `ChromeSandboxAccess` variant; exhaustive matches must handle it.

- Tests: the three real-Chrome test files say in their headers that they run the installed Chrome for Testing on a
  temporary profile that is removed, and open no real browser profile.
- Tests: the managed-folder discovery test points `PLAYWRIGHT_BROWSERS_PATH` at an empty temporary folder, so it no
  longer lists the user's own `ms-playwright` folder. No product change.
- Launch passes `--disable-component-update`, `--disable-domain-reliability` and `--no-pings`. With `--disable-background-networking` alone Chrome still asked for `clients2.google.com` (the component updater), which reached a session's resolver and network policy as if a page had asked. A session now sees only its pages' requests.
- Windows: `BrowserSession::launch` checks that Chrome's sandbox can read the browser before starting it and returns the new `BrowserError::ChromeSandboxAccess { directory, principals, fix }` when it cannot. A Chrome unpacked from an archive outside `Program Files` has no read and execute grant for `ALL APPLICATION PACKAGES` (`S-1-15-2-1`) and `ALL RESTRICTED APPLICATION PACKAGES` (`S-1-15-2-2`); Chrome then logs "Sandbox cannot access executable", its network service crashes at startup, and a first navigation hangs or aborts. This was the cause of the Windows navigation timeouts on CI. The error names the directory and the `icacls` command that grants the access. A launch with `no-sandbox` in `extra_args` is not checked, and an access list that cannot be read does not stop a launch. `BrowserError` gains a variant: an exhaustive `match` on it needs a new arm.

## 0.2.4

- Trim the dependency tree: tokio no longer enables `fs`, `macros` or `rt-multi-thread` for production builds (the e2e tests move them to dev-dependencies), and `chromiumoxide` is used with `default-features = false`. No public API change.

## 0.2.1

- Add `LaunchOptions::profile_dir(path)` & `ProfileSpec::Directory(PathBuf)` for
  existing absolute user-data directories. Preserve spaces, Unicode & native
  path bytes; validate directory existence/type without named-profile rules,
  creation or temporary-profile cleanup.
- Add `LaunchOptions::system_chrome_only()` for exclusive `find_chrome()`
  resolution with `ChromeNotFound` on absence. Keep default CfT selection &
  `system_chrome()` fallback behavior.
- Search RightKit-managed CfT versions before existing install/cache locations,
  newest numeric version first; support `RIGHTKIT_CHROME_FOR_TESTING_ROOT`.
  Explicit executable overrides retain priority.
- Add browser-free unit coverage for profile validation/preservation, native
  argv handling, Chrome selection & managed discovery. Defaults unchanged.
