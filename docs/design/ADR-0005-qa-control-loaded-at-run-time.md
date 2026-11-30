# ADR-0005: The QA control is loaded at run time, so an app compiles once

Status: draft, NOT READY (2026-11-30). An EGM review the same day (`D:\scratch\gate-broker-fix-list-egm-2026-11-30.md`,
Part 2) found six blockers; the author re-checked four in the code and they hold. The direction stands (one compile of
the app, no QA control in the package). The mechanism in "Decision" is NOT settled: it is chosen after the baseline and
the spike below. Decision authority: Adrian. Owner: `rightkit-qa` (capability `desktop-qa`). Tracks fix-list items 8,
12 and O1 (`D:\scratch\gate-broker-ssot	ools\head.md:98,102,145`), bogusyogi/rightkit#1514.

## Review result (EGM, 2026-11-30) and what changes

| # | Finding | Checked | Effect on this ADR |
|---|---|---|---|
| B1 | The release-switch scan (M23) refuses a release binary that reads a QA switch at run time: `RIGHTKIT_CONTROL_SERVICE`, `RIGHTKIT_QA_HIDDEN`, `--rightkit-qa-credentials` are deny names (`release-switch-registry.json:34,62,126`); a read outside a compiled-out item is `read-not-gated` (`release-switch-scan.mjs:744`). Each app's `switches.json` declares `feature:qa-native` | confirmed | A hook cannot ship until that rule and every app's `switches.json` change with it, with an allowlist of exactly what the hook may read |
| B2 | The in-app part is not "four calls": it must be a Tauri plugin registered before any window exists; it injects page scripts, hooks webview creation, enforces hidden activation and listens for placement events (`embedded/mod.rs:593-627`) | confirmed | The always-shipped part is larger than claimed; the interface must be written as a table and sized before D2 and D5 can be judged |
| B3 | HeardRight's credential-owner mode runs first in `main`, triggered by an argument, before Tauri (`src/main.rs:13-16`) | confirmed | Not covered by a plugin hook; needs its own decision (Mac journey J-017; Mac is deferred) |
| B4 | "macOS checks the signer for free" is false: HeardRight and CodeRight entitlements set `disable-library-validation` (`entitlements.plist:17`) | confirmed | Rule 2 is withdrawn; a signer check, if wanted, lives in the hook on both systems |
| B5 | The spike had no pass or fail rule and came after the expensive work | accepted | The spike is step 1, throwaway, with the pass and fail rules of EGM P2-B5 |
| B6 | The contract amendment is unwritten (GC-A07, GC-A10's installed-app guard, GC-I10 partly revived by the prebuilt journey route) | accepted | A dated amendment quoting Adrian's 30 November words ships in the same commit as the code |
| M1 | The web QA half and the sidecars are also built twice (`qa-web-pairing.mjs`, `stage-sidecar.mjs` `devFeatures`) | not re-checked | The second-build inventory below is incomplete |
| M5 | No measured cost of the second build; a lighter mechanism may do | accepted | Baseline first |

**Before any mechanism is chosen:**
1. **Baseline: done (broker receipts on the Dell, 28 to 30 November; run time only, queue excluded).**

   | App | Dev build (`qa-native`) after a release build of the same tree | Crates recompiled | Next release build after it |
   |---|---|---|---|
   | HeardRight | median 269 s, range 177 to 610 s (5 builds, `build --bins --features qa-native,tauri/custom-protocol`); a release build of the same shape: median 275 s (7 builds) | not shown in the nested build's log | not measured |
   | Pulse | median 578 s, range 381 to 1,039 s (6 dev sets: engine 7 to 140 s, Membrane 2 to 9 s, hub 193 to 618 s, then the Tauri bundle build 150 to 280 s) | engine 1, Membrane 0 to 1, hub 1 to 7 | 115 to 191 s (4 sets): the release build recompiles one crate per binary to switch back |

   Reading: the second build costs about as much as the first (HeardRight about 4.5 minutes, Pulse about 10 minutes
   plus about 3 to switch back), yet it recompiles only one to seven crates. The time is in the top crate of each
   binary and its link, not in the lower crates. So moving the feature up to the top crate only (EGM P2-M5 option c)
   would save little; only a design with one binary removes the cost. Source: `D:\scratch\pulse-qualifyuild-receipts.json`
   (1,979 `cargo build` receipts; 267 with `qa-native`).
2. **Throwaway spike (HeardRight, Windows), two mechanisms side by side:** (a) the control as a loaded library behind a
   plugin hook; (b) no in-app control at all: the runner drives WebView2 over its debugging protocol, which
   `rightkit-qa` already speaks for browsers through `rightkit-browser`, with typed QA commands as ordinary app
   commands. Pass and fail rules: EGM P2-B5 (named journeys pass hidden, zero app-crate compiles during QA, installed
   files identical to the package output, warm QA time recorded, negative cases).
3. Rewrite "Decision" for the mechanism that passes with the smaller always-shipped part.

## Request

Adrian, 2026-11-30: "so to clarify, no more separate dev build, no qualify build. qa has been separated so it doesn't
build the whole app again between dev and release." And on the hook: "what is the harm with a hook being in the
installed app? ... the whole point is to just remove something that isn't needed in production. doesnt' mean i need to
unecessarily complicate things".

## Charter

- **Significance:** significant. It changes a locked contract clause (GC-A07), three apps, the QA runner and the gate.
- **Depth:** D2 (cross-repository). **Rigor:** standard. **Objective:** best shape ("what is the best shape for it").

## Current state (read 2026-11-30)

- **How QA drives an app.** `rightkit-qa` 0.10.18 has a `control` feature: a Tauri plugin (`src/embedded/`, 3,825
  lines of Rust) compiled into the app. It serves orders over a current-user named pipe (Windows) or Unix socket
  (macOS) through `rightkit-daemon`: click, type, evaluate script, screenshot, and typed app commands. It injects input
  inside the process, so a hidden window can be driven. It listens only when the runner launches the app with
  `RIGHTKIT_CONTROL_SERVICE` and a per-run token file (`RIGHTKIT_QA_CONTROL_TOKEN_FILE`).
- **Why the app compiles twice.** The server is switched on by an app feature, `qa-native`. The gate builds the dev
  copy as the release build plus that feature (`packages/release/qa-build-features.mjs:23`). The feature reaches every
  app-owned crate, so each of them compiles once for dev and once for release.
- **`qa-native` gates more than the server.** It also gates app code: 91 sites in 14 files in Pulse (data-root and
  store overrides in `core`, `engine`, Membrane; hub behaviour), 25 in 8 files in HeardRight (the typed QA commands in
  `qa_commands.rs`), 6 in 2 files in CodeRight.
- **Release guard.** A binary that holds the server carries the marker `RIGHTKIT-QA-CONTROL-SERVER-PRESENT`;
  `right-release` refuses to seal a release that contains it (`qa-control-scan.mjs:32`, `hardeningscan.mjs:73`).
- **No design existed.** The fix list has one line ("QA as a separately loaded piece so the app compiles once"). The
  gate fix plan excluded it (`D:\scratch\gate-fix-yes-plan-2026-11-30.md:13`).

## Drivers

| Id | Driver | Check |
|---|---|---|
| D1 | One compile of the app per commit | After the package stage, a QA run sends the broker no compile request for an app-owned crate (broker receipts) |
| D2 | Nothing QA-only ships that production does not need | The release package contains no file with the QA marker (existing hardening scan) |
| D3 | The tested app is the released app | The installed files under QA are byte-identical to the package-stage output |
| D4 | Hidden, headless QA on Windows and macOS keeps working | The existing journeys pass (HeardRight J-016, Pulse J-001) |
| D5 | Simple | One mechanism, one run-time check; no second build recipe, no second install kind |

## Prior art (fetched 2026-11-30)

| Project | What it does | Adoption, licence | Verdict |
|---|---|---|---|
| [@wdio/tauri-service](https://github.com/webdriverio/desktop-mobile) with `tauri-plugin-wdio-webdriver` | WebDriver for Tauri. Tauri's guide: "the service runs an embedded WebDriver server inside your app ... and this is how macOS is supported" ([v2.tauri.app](https://v2.tauri.app/develop/tests/webdriver/)) | 613,424 npm downloads 31 Oct to 29 Nov 2026; MIT | NOT_REUSE: its server is a plugin compiled into the app, the shape this ADR removes; `rightkit-qa` already owns the capability. It confirms macOS needs code inside the app |
| [tauri-driver](https://github.com/tauri-apps/tauri) | Out-of-process WebDriver wrapper, Windows and Linux only | 726,449 crate downloads; Apache-2.0/MIT | NOT_REUSE: no macOS, no hidden-window input |
| WebView2 remote debugging ([Microsoft](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/webview-features-flags)) with [Playwright](https://github.com/microsoft/playwright) | A launch environment variable opens a debugging port; "Elevated apps ignore flags that are set via the local device environment" | Playwright 101,376 stars; Apache-2.0 | NOT_REUSE: Windows only. Its elevated-process rule is reused below |
| [WinAppDriver](https://github.com/microsoft/WinAppDriver), [appium-mac2-driver](https://github.com/appium/appium-mac2-driver) | Accessibility drivers outside the app | 4,053 stars, MIT (last push 2025-04); 189 stars, Apache-2.0 | NOT_REUSE: need a visible, focused window |
| [libloading](https://github.com/nagisa/rust_libloading) | Load a dynamic library from Rust | 676,740,831 crate downloads; ISC | REUSE for the hook's one load call. Already in HeardRight's and CodeRight's lock files |
| [abi_stable](https://github.com/rodrimati1992/abi_stable_crates) | Rust-to-Rust plugin ABI | 4,468,339 downloads; last push 2023-10 | NOT_REUSE: a C interface carrying JSON text needs no Rust ABI |

Shared platform: `rightkit-qa` (desktop-qa) is extended, not replaced. `rightkit-daemon` stays the pipe host inside the
component. No capability in the index owns dynamic library loading, so `libloading` is the recorded third-party use.

## Options

| Id | Option | D1 | D2 | D3 | D4 | D5 | Outcome |
|---|---|---|---|---|---|---|---|
| C-1 | The runner carries the control as a library; a small hook in the app loads it when the runner launches the app | yes | yes | yes | yes | yes | **selected** |
| C-2 | The same library, placed beside the app by a separate "dev install" | yes | yes | no: adding a file changes the Mac bundle seal, so the tested bundle is not the released one | yes | no: a second install kind | rejected |
| C-3 | Today: the `qa-native` feature | no | yes | no | yes | no | rejected by Adrian's decision |
| C-4 | The server always compiled in, switched on at run time | yes | no: 3,825 lines, a pipe host and input injection ship | yes | yes | yes | rejected |
| C-5 | Drivers outside the app only | yes | yes | yes | no: macOS has no such driver; hidden-window input and typed commands are lost | yes | rejected |

## Decision

1. **`rightkit-qa-control`, a dynamic library.** Today's `embedded` module moves into its own crate, built as a
   `.dll`/`.dylib` once per `rightkit-qa` version and shipped inside the managed QA runner, beside `rightkit-qa`. It
   keeps the marker. No app compiles it.
2. **`rightkit-qa-hook`, a small crate every app always compiles.** It keeps today's builder (`Control::new()
   .window("hub").command(..)`), so app call sites change little. It holds no server. At start-up it does one thing:
   when the process was launched by the QA runner, it loads the library the runner names and hands it a C interface.
3. **"Launched by the QA runner"** means: `RIGHTKIT_CONTROL_SERVICE` and a readable, user-only
   `RIGHTKIT_QA_CONTROL_TOKEN_FILE` are set (both exist today), the new `RIGHTKIT_QA_CONTROL_LIB` names the library by
   absolute path, and the process is not elevated. The hook exposes this as `rightkit_qa_hook::active()`.
4. **The C interface is four calls carrying raw handles and JSON text:** the window's native handles by label (HWND and
   the WebView2 COM pointer, or NSWindow and WKWebView), run-on-main-thread, run a typed app command, free a buffer. It
   carries a version number; a mismatch stops the QA run with a named error and leaves the app running normally.
5. **Every `cfg(feature = "qa-native")` becomes `if active()`.** The feature is deleted from all three apps. App QA
   commands and data-root overrides stay in the binary and do nothing unless the runner launched the process.
6. **The gate builds one thing.** `DEV_TIER_FEATURES`, the dev build and the qualify build are deleted. The stages are
   check, compile, package. QA runs outside the gate against an install of the package-stage output and uses the
   journey test binary the compile stage already built (`--from-cargo-json`, `--prebuilt-attestation`), so QA sends the
   broker nothing.
7. **Release guard unchanged in kind.** The hardening scan still refuses a package that contains the marker; the
   marker now lives only in the runner's library. The check that a dev binary carries the marker is deleted.

## The hook in the installed app: what the harm is

Small, and bounded by two rules.

- A process that can set the app's launch environment and write a file already runs as the user; it can replace or
  inject into the user's own app without the hook. The hook adds no new power there. The token already "stops
  accidental ad-hoc driving, not a same-user process" (`embedded/mod.rs`).
- **Rule 1: never in an elevated process.** A user-set variable must not load code into a process with more rights.
  The hook refuses when elevated, and it is linked only into the Tauri app process, never into a service (Pulse's
  `pulse-admin-service` stays without it). WebView2 applies the same rule to its own launch variable.
- **Rule 2 (macOS, free):** with the hardened runtime, the system loads a library only when Apple or the app's own
  Team ID signed it ([Apple](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.disable-library-validation)).
  The runner's library is signed with the product's Team ID; nobody else's loads. No entitlement is added.
- Pulse consequence to accept: pulse#490 compiled the data-root overrides out of installed builds. Under this ADR an
  installed Membrane or engine honours them when launched with the runner's token file.

No signature check is added on Windows. It can be added to the hook later in one place if wanted.

## Consequences

- The app's unit set no longer depends on whether QA will run: one compile, one cache entry per commit (D1).
- The Windows `wv2-*` feature pin goes away: the library talks to WebView2 through its COM pointer, not through the
  app's `webview2-com` version (assumption A-2).
- App QA code that stays in production: the hook (a load call and four callbacks), typed QA commands, override reads.
- The app's `rightkit-qa-hook` version and the runner version must agree; the existing early check
  `qa-runner-pin-mismatch` (EC-03) is pointed at the hook crate.
- GC-A07 is rewritten: "QA runs against the installed release build; the QA control is loaded from the runner."

## Assumptions to prove first

| Id | Assumption | Proof |
|---|---|---|
| A-1 | The runner's macOS library can be signed with the product Team ID, and a dev-signed install loads it | One signed load on the Mac (after Windows, per Adrian) |
| A-2 | The WebView2 COM pointer and HWND from Tauri's `with_webview` drive input from a separate library | Spike: HeardRight on the Dell, three J-016 journeys |
| A-3 | The package-stage output installs for QA without a second build on both hosts | One install from a package-stage folder |

## Order of work

1. RightKit: `rightkit-qa-hook` and `rightkit-qa-control`; the runner sets `RIGHTKIT_QA_CONTROL_LIB`. The old `control`
   feature stays for one version, so apps move one at a time.
2. A-2 spike on HeardRight (Windows).
3. Apps: CodeRight (6 sites), HeardRight (25), Pulse (91): `cfg` to `active()`, delete `qa-native`.
4. Gate: delete the dev and qualify builds; QA consumes the prebuilt journey binary; rewrite GC-A07.
5. Delete the `control` feature and the old module.

```yaml
schema: architecture-decision.v1
decision_id: ADR-0005
record_worthiness: { hard_to_reverse: true, surprising_without_context: true, real_trade_off: true }
decision_status: draft
realization_status: not_started
date: 2026-11-30T11:12:00Z
owner: rightkit-qa
decision_authority: Adrian
decision_question: How does QA drive an installed app without a second compile of the app and without shipping the QA control?
alternatives:
  - { id: C-1, description: runner-carried control library loaded by an in-app hook, disposition: selected }
  - { id: C-2, description: control library placed beside the app by a dev install, disposition: rejected }
  - { id: C-3, description: qa-native feature (today), disposition: rejected }
  - { id: C-4, description: control always compiled in, disposition: rejected }
  - { id: C-5, description: out-of-process drivers only, disposition: rejected }
decision: C-1
rationale: Only C-1 meets one compile, release purity, tested-equals-released, headless QA on both systems and one mechanism together.
evidence_refs: [crates/rightkit-qa/src/embedded/mod.rs, packages/release/qa-build-features.mjs, "https://v2.tauri.app/develop/tests/webdriver/"]
consequences: [GC-A07 rewritten, qa-native deleted in three apps, dev and qualify builds deleted, pulse#490 override rule relaxed to runner launch]
residual_risks: [A-1 Mac signing unproven, A-2 raw-handle driving unproven, same-user process can load code into the app on Windows (accepted)]
reversibility_and_exit: The old control feature stays for one rightkit-qa version; an app returns to it by re-adding its qa-native feature.
review_triggers: [A-2 spike fails, a QA journey needs an in-process capability the four calls cannot carry, an app adds an elevated UI process]
dependents: [GATE-CONTRACT GC-A07, heardright, coderight, pulse, rightkit-qa runner]
related_decisions: [ADR-0001]
```
