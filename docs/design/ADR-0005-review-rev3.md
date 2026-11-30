# EGM review: ADR-0005 revision 3 (one control service in every app), 2026-11-30

Target: `D:\Claude\rightkit\docs\design\ADR-0005-one-control-service-in-every-app.md` (198 lines). Earlier review (rev 1/2): Part 2 of `D:\scratch\gate-broker-fix-list-egm-2026-11-30.md`.
Read-only review; no build or test tool was run. Severity: Critical = wrong or cannot be executed as written; High = change before work starts; Medium = should change; Low = nit.

## Reviewer status

| Reviewer | Status | Limits |
| --- | --- | --- |
| design (security and product risk) | completed | did not read the HeardRight command set or `release-switch-scan.mjs` |
| zoom-out (simplicity, scope) | completed | did not open the scratch fix list or audits |
| implementation-readiness | completed | read GC-A07/A10 only partly (search, not full read) |
| codebase-details | completed | Pulse receipt sets (578 s, 115-191 s) and "1 to 7 crates" not reconstructed |
| comprehension | completed | |
| structural | completed | no ADR standard in the plugin; compared with ADR-0001 and ADR-0004 |
| style | completed | read the target only |

Facts confirmed against code by codebase-details: `serve_commands` is `health` plus `version`, `list_models`, `model_status` (`heardright/.../agent_tools.rs:1-16`; service name `control-{app}` at `rightkit-agent-tools/src/backends/control.rs:90,111`; `app_lib.rs:86` gate is "not qa-native"); `embedded/` is 3,825 Rust lines (889+1,597+276+1,063) plus 153 lines of JS; 27 registry entries, `RIGHTKIT_CONTROL_SERVICE` is S3 (`release-switch-registry.json:62`), `RIGHTKIT_QA_HIDDEN` is S1 (`:34`); `qa-native` cfg-attribute counts 91 / 25 / 6; HeardRight QA build receipts median 269 s (177 to 610 s) correct; `DEV_TIER_FEATURES` at `qa-build-features.mjs:23`; sidecar `devFeatures` at `stage-sidecar.mjs:128,445-451`.

---

## CRITICAL

### C1. The grant has no trust anchor, no store and no headless first run (decision 3, lines 97-108; R-1 line 156; A-1 line 158)
- The ADR says a grant "binds the caller's verified executable to a level". The only verification that exists is a path: `rightkit-agent-tools/src/peer.rs:28-31` calls `peer_executable()` "a fact for display and audit ... not an authorisation"; the Windows side reads the image path with `QueryFullProcessImageNameW` after `GetNamedPipeClientProcessId` (`rightkit-daemon/src/peer.rs:581-584`) with no signature check. A signature check exists separately (`rightkit-daemon/src/peer_signature.rs:43-51`) and the ADR never mentions it.
- Not stated: where grants are stored, format, who can write them, what the prompt shows, whether a grant survives an update or a new runner build. A file in the user data root lets any same-user process pre-create a `full` grant and never see a prompt. A path key is defeated by copying a binary to that path; a hash key is invalidated on every commit, and the runner is the journey binary the compile stage just built (line 119), so its hash changes every commit. "A QA host grants its runner once" (line 108) is unimplementable as written.
- Headless: the prompt is in the app, CI has nobody to click. A-1 and the spike use "a stub grant" and "pre-granted runner", i.e. the exact bypass the ADR must define. Any pre-seed reachable by a launch variable or an unprompted file write reproduces the Chrome hole the ADR cites (line 74).
- R-1 conflates two things: forging a grant (avoidable by design) and injecting into a running app (not avoidable on Windows). Only the second is acceptable residual risk.
- Correction: add decisions for (a) grant key = signer identity (use `peer_signature`) plus executable name, with a pinned dev signer for QA runners; (b) store in the OS credential store or a file authenticated by a key held in DPAPI/Keychain, never a plain user-writable file; fail closed to `none` if unreadable; (c) grants created only from the app's own UI on a real user gesture, and no caller at any level can create, edit or revoke grants; (d) a named, documented one-time human step on the QA host (for example `right-ctl grant`, run interactively) and a named failure (not a hang) when the grant is missing, revoked or the prompt is open; (e) re-verify the level on every call, never cache per connection (PID reuse; `peer.rs` records pid plus start time at accept). Reword R-1 to cover injection only.

### C2. "Full" reaches all three harm classes, so D3 and the "driving is none of these" claim (line 68) are asserted, not true (lines 103, 141-142, 64-68)
- Full is "everything the QA server does today". The server's own header says it "accepts same-user input, DOM/eval and screenshot control. Never ship this build" (`rightkit-qa/src/embedded/mod.rs:~623`; `eval` at `:1426`). Script evaluation in the webview can invoke the app's Tauri IPC (licence, credential and data-root commands) and read whatever the window shows (history, transcripts, settings). The release-switch scan checks names, not capability, so the scan cannot show these classes unreachable.
- Hidden windows (`RIGHTKIT_QA_HIDDEN`) make a full-level session invisible to the user; the ADR treats it as a harmless session option.
- Line 141-142 gives a full caller dictation and text delivery (synthetic typing into other apps) and says this "needs Adrian's yes". It is a precondition, not a consequence. The commands-level exclusions (line 102) are bypassed by full via an app QA command; nothing says what stops that.
- Correction: either (a) split full: ship only input, DOM and accessibility reads and per-app typed commands, and keep `eval`, `ipc_fixture`, screenshots of secret-bearing windows, history seeding and text delivery out of the shipped binary (the old "do not ship" line, no library loader needed); or (b) keep full but weaken D3 to "reachable only for a granted, signed test tool" and state the pasteboard rule at full. Either way list the full-level surface command by command and get Adrian's explicit yes on dictation and text delivery before step 2.

### C3. The scan and registry change is under-specified and, as described, weakens M23 (lines 111-114, 137-139, 119)
- `release-switch-scan.mjs` forbids deny names across the whole tree and scans binaries as Latin-1 and UTF-16LE (`:19-21`). A new "control session" class "readable only inside `rightkit-control`" needs scanner code: the scanner accepts only S1 to S7 and errors on anything else; `FORBIDDEN_CLASSES` is S1-S4; a path/crate allowlist and a binary-layer exemption (the names will now be in every shipped binary) do not exist. Earlier P2-B1 already established that every S1-S4 entry must declare `compiledOut` as a feature or cfg (`:349-350`, `:715-744`) and that a runtime branch is "not an enclosure". HeardRight `switches.json` (`:10,418,426,434,442`) declare `feature:qa-native`; deleting the feature invalidates them.
- `devExpectPresentFindings` (`:905-924`), `qa-control-scan.mjs`, `qa-contract.mjs`, `qa-web-pairing.mjs`, `guard.ts` and the `qa-control` / `dev-control` features of the registry all assume a QA marker in a dev binary. "QA marker scans deleted" (line 119) does not say what proves the harm-class names are absent once no dev build exists.
- Moving the names from a deny list to a path allowlist means the scan can no longer assert that they only act after a grant. `RIGHTKIT_CONTROL_SERVICE` selects the service endpoint (S3 "executable, library or service" today), so it is still a selector.
- Correction: list file by file: `release-switch-scan.mjs`, `release-switch-registry.json`, `qa-build-features.mjs`, `qa-contract.mjs`, `qa-control-scan.mjs`, `qa-web-pairing.mjs`, `stage-sidecar.mjs`, `development.mjs`, `templates/cargo-profiles.toml`, each app's `switches.json`. Name the new class (S8?) and its scanner semantics. Add a negative fixture: a control-session name outside `rightkit-control` is refused. Add a positive check: the single binary contains no S1/S3/S4 name outside the allowlist, no `--rightkit-qa-credentials`, and `test-mode` absent. Specify that the variables are inert without a granted full caller (a test in the crate), and the order of events (launch, variables read, listener, caller connects, grant checked); line 110 and 138 are circular today (variables are read at launch, before any caller exists).

### C4. The new crate is not "Tauri and `rightkit-daemon` only" (decision 1, line 94-96)
- `rightkit-qa/src/embedded/mod.rs:66-82` uses `rightkit_automation` (`control::admission`, `control::lease`, `json::esc`, `keys::appkit`) and `rightkit_roots::Suite`; `mod.rs:618,840-847` use `crate::control::token` (the token module is harness-side, `rightkit-qa/src/control.rs:157-171`); `:578` uses `control::WINDOW_LABEL_ENV`; `win_view.rs` needs `webview2-com`, `windows` and exactly one `wv2-*` feature (`rightkit-qa/Cargo.toml:25,38-40`); `win_view.rs:12` and `mac_view.rs:11` import types from `mod.rs`. Implementation-readiness adds that `embedded/` depends on `rightkit-qa` internals (`snapshot`, `credential_owner`, `in_app`).
- This is the same error class as old P2-B2 ("the interface cannot carry what the plugin does") in a new form: the move is real work and the cost to every shipped app (compile units, binary size, installer) is unmeasured. R3/R5 are therefore not shown met.
- Correction: state the true dependency list and what moves, what stays (token, snapshot, credential owner), and the `wv2-*` pin story. Put a compile-time and size budget in the spike fail rule (release compile plus link grows by less than X s, installer by less than Y).

### C5. There is no per-app migration of the 91 / 25 / 6 `qa-native` sites, and "one build, delete all QA compiles" is not established (lines 49-50, 111-119, 163-169)
- Decision 5 says only "Pulse's override sites are deleted". Zoom-out counted 116 occurrences in 17 Pulse files (membrane `qa_env.rs` 33 and 15 hits); several are in engine and membrane child processes that never link `rightkit-control` (`engine/src/membrane_child.rs:112-134`, `core/src/home.rs:29`). `rightkit-tauri-shell/qa-probes` (`hub/src-tauri/Cargo.toml:24`) and sidecar `devFeatures` have no disposition.
- HeardRight: `qa-native` also gates single-instance identity (`app_run.rs:185-196`), `heardright-env` suite-root readers (`lib.rs:23-42`), `agent_tools` module existence (`app_lib.rs:86`; transition race for the service name), the credential-owner entry (`main.rs:13-19`, argv `--rightkit-qa-credentials`, `app_lib.rs:104-105`) and the `qa-shot`/`in-app-shot` features that make `rightkit-qa` a non-optional dependency (`Cargo.toml:24,29`). `exclude_from_capture: !cfg!(feature="qa-native")` (`pill_native_win/mod.rs:215`) changes privacy behaviour in production. The ADR is silent on all of these.
- Real-root QA also loses the isolated suite root and instance identity; a developer's running app conflicts with the QA instance, and runs become strictly serial, against R4. The ADR never says so.
- Correction: a per-app table classing each site as delete / `cfg(test)` / typed command / control-service, naming the test-only feature and how the scan proves no app build enables it. State the isolation loss (or define a runner-owned instance name, noting that any launch-variable route back to a data root is S4 again). No app deletes a site until its journeys pass on real data with snapshot and restore; Pulse J-001 has never run (A-4), so Pulse has no baseline.

---

## HIGH

### H1. Three levels and a grant UI are heavier than the owner's steer (lines 97-108, 130, 150)
- Steer: "the whole point is to just remove something that isn't needed in production ... doesn't mean i need to unecessarily complicate things". The ADR adds a prompt, a persisted grant store, a Settings list with revocation, a journal requirement, an off-switch (predicted, not scoped), a new crate, a new registry class and a contract rewrite in three apps. Nothing in the repo provides a grant store, prompt or Settings surface today. The ADR's own R-1 says the grant stops only well-behaved programs.
- Reviewers split: zoom-out recommends two levels and no prompt (commands for everyone; full only for the holder of a per-run token created by the runner, no store, UI or off-switch; agent and app-to-app and the off-switch in a separate ADR). Design recommends keeping the token as a second factor and, if full ships at all, shipping commands only plus a Settings toggle. Note the existing token file is documented as "not protection against another process of the same user" (`rightkit-qa/src/control.rs:157-170`); the ADR drops it without saying so (`embedded/mod.rs:853` today admits no order, `health` included, without it).
- Recommendation: a decision for Adrian, in plain terms. Option 1 (smallest): two levels. `commands` = `serve_commands` as today (agents, apps), no prompt; `full` = per-run token plus signer-verified runner, with the full surface cut as in C2. Prompt, Settings grants and the off-switch deferred. Option 2: keep grants but only with C1 fully specified. Do not accept the current text.

### H2. The three-level model is really two, and "none" contradicts "silent" (lines 99-103, 127)
- `none` is `health`, which `serve_commands` already serves. The grant only separates commands from full. Line 127 says "silent until a granted caller connects" but level none answers any local program. State what `health` returns (version and app name fingerprint any local program).
- Fix line 127: "answers health to any local caller; everything else needs a grant".

### H3. The transport is never specified for an always-on listener (decision 1)
- `rightkit-daemon` already gives a current-user-only DACL named pipe with remote clients rejected (`rightkit-daemon/src/lib.rs:21-22`, `peer.rs:~783`) and a per-user Unix socket on macOS. The ADR should cite it and add: first-instance creation (no squatting; `RIGHTKIT_CONTROL_SERVICE` is now an attacker-influenced name), listener opens only when a session option is present or a grant exists, and A-2 should measure exposure and not just start-up time.

### H4. Real data root: QA on a customer's actual data (decision 5; GC-A09/A10)
- A shipped service plus a runner that snapshots and restores real data means an agent or user-run QA command can overwrite production data; the restore marker is the only protection. Gate full-level mutating QA commands behind an explicit "this will modify your data" confirmation unless the data root is a runner-owned profile. Credential snapshot (A-3) is not macOS-only: the runner snapshots credentials "through the control server" on Windows too, and that is harm class 2 over the shipped service. Make A-3 a precondition for shipping the service, not a footnote.

### H5. Spike has no falsifiable pass/fail rule (lines 165-167)
- "Named J-016 tests" are not named (J-016 is one journey whose adapter includes J-001..J-006 and J-013..J-015, `journeys.toml:453-463`; some tests use typed qa commands). "Fail: any journey fails for a reason the single build causes" is judged by the tester. A "stub grant" proves nothing about C1.
- Correction: name the test files; use the real grant store (or reword A-1 "journeys pass with the server compiled in"); thresholds, for example release compile plus link delta, start-up p95 at most +5 percent, installer growth at most 2 percent, against a recorded baseline; warm QA at most 120 s (R2); no visible window (R6); zero broker compile requests during QA by request id; installed files sha256-identical to the package-stage output (D2); single-binary scan clean (C3). Negative suite: ungranted caller gets `health` only; commands caller cannot reach dictation, delivery, history or pasteboard; launch variable without grant yields nothing; unsigned or copied runner refused; revoked grant stops a running session; prompt names the right program; no variable set means no listener; second app cannot squat the pipe. On fail: keep `qa-native` and reopen.

### H6. Contract amendments cite the wrong places and miss clauses (lines 132-143)
- M21 and M23 are `docs/APP-BOUNDARY.md:10` mandatory-package rows, not `GATE-CONTRACT.md` clauses; the M23 sentence is the header of `release-switch-scan.mjs:1`. EC-03 `qa-runner-pin-mismatch` is `early-checks.mjs:223,734` and `app-check.mjs:44`; it checks the config `qa.version` against the `rightkit-qa` Cargo requirement, so "compares with `rightkit-control`" is a behaviour change needing a new package pin and a stated comparison key (protocol version, not crate version).
- The GC-A07 title is "Dev is the installed app; there is no debug copy; QA journeys run after the build" (`:44`); "dev is release plus qa-native" is a paraphrase in quote marks, and `:52` holds the locked quote "Control server: dev only. Release cannot have it." The amendment reverses that locked sentence and must quote it. Not covered: GC-A09 ("no test-mode redirect"), GC-A15/A16 (dev signed, not notarised), GC-I10 (see H7), GC-A10 line 76 and `config.rs:136-139` (the installed-app guard looks for the QA marker, which the installed binary will no longer carry; "checks the grant instead" needs a definition).
- Correction: an amendments section with exact dated text per clause, correct file for each, a verifier (who runs Dell and Mac evidence under GC-A06), and Adrian's recorded yes.

### H7. The prebuilt route revives GC-I10 unmentioned (decision 7, line 119)
- `prebuilt.rs:3` ("the gate is the only compiler") and `GATE-CONTRACT.md:841` (GC-I10 superseded by GC-A07). Decision 7 relies on `--from-cargo-json` and `--prebuilt-attestation` (`prebuilt.rs:42-43`); runner marker checks need a new definition (`binary.rs:171,205,632,681`; `journeys/manifest.rs:95-114`; `build_record.rs:59-90,1489`; `receipt.rs:2136`). "QA runs outside the gate" (line 119) conflicts with D1's wording; say whether the gate runs QA at all.

### H8. The web half is hand-waved (decision 6, line 116)
- Only `ipc_fixture.js` and `mute_media.js` (153 lines) are injected today, and only when `RIGHTKIT_CONTROL_SERVICE` is set (`mod.rs:717-750`). `__RIGHTKIT_QA__` is used in `packages/config/src/vite.ts`, `agent-ui-core/src/qaBuild.ts`, `qa-web-pairing.mjs`, `qa-control-scan.mjs`, `packages/qa/src/guard.ts` and 32 package files (mostly `env.d.ts`); what `QA_BUILD` branches do is unaudited. "The rest of the web QA code goes the same way" does not show the dev web build can be deleted. Name what is injected, from where, versioned against what, and at which level (`ipc_fixture` replaces IPC, so full only).

---

## MEDIUM

- M1. Release timing: old P2-M4 (nothing delivered until the gate change, H1/H2 absent) is only partly addressed. Order of work omits H1 (prebuilt journey flags) and H2 (Class A history namespace), which are independent and unblock the 0.1.260 line. State what happens to the already-sealed 0.1.260 (legacy path, D3 not claimed).
- M2. Reversibility is wrong in prose and YAML (lines 194): after step 3 deletes Pulse overrides, an app cannot re-enable `qa-native`. Give per-app exit criteria and a rollback boundary.
- M3. macOS: R-2 and A-3 are unproven yet "every app" ships the service. Block a macOS release until proven, or say the Windows build ships first. Add a Mac driving spike with its own fail rule (carried over from P2-M8).
- M4. Consequences omit attack surface and binary size of shipping a 3,825-line server (plus `eval`) to every customer, the managed-endpoint (EDR) angle, an interface version, and who owns stable command names. D6 "more deleted than added" has no count and is unfalsifiable; give a count or mark "to prove".
- M5. Journal (line 108): say where it is stored, that it is append-only, and that it records caller identity and level.
- M6. Where do the prompt UI and the Settings list live? Three apps need a shared component or each writes its own; none is named.
- M7. R1 and R6 are not engaged: any new registry class and scan rule must run in class A before compile (state where); "hidden windows" must be a named D5 check and the prompt window itself is visible by design (ask Adrian).
- M8. A grant for `rightkit-qa` as "a test tool" is undefined: define "test tool", "QA host", "runner", "agent", "other Right app" and "control session" (comprehension). Define grant scope: per signer or path, per version, per user, per machine.

## LOW

- Option ids skip C-2; there is no prose per rejected option and no options for grant store or off-switch policy; C-6 D5 "to prove" while D6 "yes" lacks proof (structural).
- YAML: no `rev` or `review_status`; `owner: rightkit-agent-tools` although the crate that is created is `rightkit-control`; `residual_risks` omits A-1, A-2, A-4, grant forgery and the `eval` exposure; `consequences` omits GC-A10, M21, EC-03; reversibility and review triggers only in YAML; "Decisions needed from Adrian" section (ADR-0004 style) missing.
- Harm classes 1 to 3 versus scan classes S1/S3/S4 are not mapped (S2 is missing). "Gate" is used for both the release gate and the toolbox gate. Quote marks inside quote marks at line 134; "Dell, 28 to 30 November, run time only" cryptic; "the measured second build" while HeardRight switching back is unmeasured. "D2" is both a charter depth and driver D2. "BSD-style", star and download counts are over-precise; "NOT_REUSE" and "REUSE the owner" are unexplained. "No design removes it on Windows" should read "no design considered".
- Line 3: "Not yet reviewed in this revision" is now outdated. The header packs five items into five lines; split into labelled fields and copy the review reference out of scratch into the repo.

---

## Earlier P2 findings mapped to revision 3

| Earlier finding | Status in rev 3 | Notes |
| --- | --- | --- |
| P2-B1 release-switch scan forbids the run-time switch | Changed, still open | M23 is now explicitly amended (new "control session" class) but the scanner work, `compiledOut` rule, `switches.json` invalidation, dev-expect-present check and the loss of a positive allowlist are unspecified (C3). |
| P2-B2 "four calls" interface cannot carry the plugin | Resolved in form, replaced | No FFI, no loaded library. Replaced by C4: the extraction dependencies are understated. |
| P2-B3 credential-owner mode unaddressed | Partly resolved | Decision 5 says it never ships. Still open: runner and J-017 need it on macOS (A-3 open), and credential snapshot over the shipped service on Windows (H4). |
| P2-B4 Windows load path no guard; macOS entitlement false | Changed | Library load path is gone (resolved). HeardRight's `disable-library-validation` (`entitlements.plist:17-18`) still lets any dylib into the app, so the macOS injection residual risk remains and R-2 is unproven. New equivalent: the grant trust anchor (C1). |
| P2-B5 spike without pass/fail, rollback, order | Partly resolved | Now step 1 and throwaway, fail rule exists. Still open: unnamed tests, stub grant, no thresholds, no negative suite, no rollback (H5). |
| P2-B6 contract change not written or accepted | Partly resolved | A contract section exists with GC-A07, GC-A10, M21/M23, EC-03. Wrong file citations, missing GC-A09/A15/A16/I10, locked quote not named, no verifier, Adrian's yes unrecorded (H6). |
| P2-M1 compile-once false for web build and sidecars | Changed, still open | Decisions 6 and 7 name the web build and `devFeatures` but give no inventory (`qa-contract.mjs`, `development.mjs`, `app-check.mjs:679`, `ci/manifest.mjs`, per-app configs) (H8, C3). |
| P2-M2 `qa-native` gates more than the server | Still open | No per-site disposition; `qa-shot`, `heardright-env`, single-instance identity, `agent_tools` name race, capture exclusion unaddressed (C5). |
| P2-M3 prebuilt route revives GC-I10 | Still open | Decision 7 relies on it unmentioned (H7). |
| P2-M4 release timing, delivers nothing until step 4 | Partly resolved | HeardRight first is now right and no legacy path; H1/H2 still absent and 0.1.260 fate unstated (M1). |
| P2-M5 simplicity, steer, no measured baseline | Partly resolved | Baseline measured and receipts confirmed (269 s, 578 s). Complexity now moved to grants, Settings, off-switch, new crate (H1). |
| P2-M6 version coupling | Changed | EC-03 compares runner with `rightkit-control`; needs an interface version and a pin for the new crate (H6). |
| P2-M7 Pulse not confined to the Tauri process | Mostly resolved by deleting overrides | Remaining: engine and membrane children, `qa-probes`, sidecar flags, unit-test feature scan (C5). |
| P2-M8 Mac unproven but marked met | Still open | R-2, A-3 stated but the service ships to Mac before proof (M3). |
| New in rev 3 | N/A | C1 grant trust anchor, C2 full exposes harm classes, H2-H4 transport, always-on surface, real-root QA, M4 attack-surface and size not in consequences, owner decision on dictation/text delivery. |

## Questions to put to Adrian once

1. Is a per-program grant prompt, Settings list and off-switch wanted now, or is "commands for everyone, full only by a per-run token held by the runner" enough for this ADR?
2. Does full-level script evaluation and text delivery ship to customers, or stay out of the shipped binary (C2)?
3. Is real-data-root QA with snapshot and restore acceptable, given serial runs and loss of isolation (C5, H4)?
4. Does the prompt window count against "no visible windows" (R6)?
