# ADR-0005: One control service ships in every app; QA, agents and other apps use it

Status: proposed, revision 3, 2026-11-30. Decision authority: Adrian. Not yet reviewed in this revision.
Revision 2 (a QA library loaded at run time by a hook) is withdrawn: an EGM review found six blockers
(`D:/scratch/gate-broker-fix-list-egm-2026-11-30.md`, Part 2) and Adrian chose this direction instead. Revisions 1
and 2 are in git under the earlier file name, `ADR-0005-qa-control-loaded-at-run-time.md`. Tracks fix-list items 8,
12 and O1, bogusyogi/rightkit#1514.

## Request

Adrian, 2026-11-30: "what is the downside of shipping qa inside the production app ... can agents use it instead? can
we combine them into 1 tool that ships with prod can be used for qa as well as for apps to interact with each other".
After the answer: "go on, write it".

## Charter

- **Significance:** significant. It changes locked contract clauses (GATE-CONTRACT GC-A07, rules M21 and M23), what
  ships to customers, three apps, the QA runner and the gate.
- **Depth:** D2. **Rigor:** standard. **Objective:** best shape.
- **Reopened from revision 2.** Cause: owner direction. Scope: the mechanism and driver D2. The baseline and the
  current-state survey carry over.

## Current state (read 2026-11-30)

- **Two servers share one service name.** A release build of HeardRight starts a commands-only service
  (`rightkit-agent-tools` `serve_commands`: `health` plus three read-only commands) named `control-heardright`. A dev
  build starts the QA control server (`rightkit-qa` feature `control`, `src/embedded/`, 3,825 lines) under the same
  name instead (HeardRight `agent_tools.rs:1-16`, `app_lib.rs:86`). The build feature `qa-native` picks which.
- **One client already exists.** `rightkit-agent-tools` 0.4.4 is "one typed tool interface for agents" over each
  app's control service: a toolbox with one gate (hard exposure rules, per-caller allowlist, argument schema,
  admission hook, journal), the `right-ctl <app> <command>` CLI and an MCP provider. It can name the verified
  executable of a caller for a consent prompt (`src/peer.rs`).
- **What the QA server does.** Input into a hidden window, DOM and accessibility reads, screenshots, script
  evaluation, typed app commands, page fixtures. It listens only when launched with `RIGHTKIT_CONTROL_SERVICE` and a
  per-run token file.
- **What the second build costs (broker receipts, Dell, 28 to 30 November, run time only):**

  | App | Dev (`qa-native`) build after a release build of the same tree | Crates recompiled | Switching back |
  |---|---|---|---|
  | HeardRight | median 269 s (177 to 610; 5 builds) | not shown in the log | not measured |
  | Pulse | median 578 s (381 to 1,039; 6 sets) | 1 to 7 | 115 to 191 s (4 sets) |

  The time is in each binary's top crate and link. Source: `D:/scratch/pulse-qualify/build-receipts.json`.
- **Release rules today.** M23: "release code cannot use env/settings to select a test, data-root, executable,
  library or identity". The release-switch scan enforces it with 27 deny names in classes S1 (test mode), S3
  (executable, library or service) and S4 (data root); `RIGHTKIT_CONTROL_SERVICE` is S3 and `RIGHTKIT_QA_HIDDEN` is S1
  (`release-switch-registry.json`). The web half of QA is built only in dev (`__RIGHTKIT_QA__`,
  `qa-web-pairing.mjs`); sidecars are built a second time with `devFeatures`.
- **`qa-native` gates app code too:** 91 sites in Pulse (mostly data-root and store overrides), 25 in HeardRight
  (typed QA commands, hidden mode, a credential-owner mode in `main.rs:13-16`), 6 in CodeRight.

## Drivers

| Id | Driver | Check |
|---|---|---|
| D1 | One build per commit | No `qa-native` feature, dev build or `devFeatures` exists; a QA run sends the broker no compile request |
| D2 | What is tested is what ships | The installed files under QA are the package-stage output, byte for byte |
| D3 | No commercial harm from what ships | None of the three harm classes below is reachable in a shipped build (release-switch scan) |
| D4 | One interface for QA, agents and other apps | QA journeys, `right-ctl` and one app calling another all use the same service and protocol |
| D5 | Headless QA keeps working | The existing journeys pass hidden on the single build |
| D6 | Less machinery than today | More deleted than added: count of gate rules, build recipes and scans |

**The three harm classes** (what makes shipping test code a business risk):
1. **Getting paid features without paying:** a switch that points the app at a fake licence or provider.
2. **Reading or restoring secrets:** the credential-owner mode.
3. **Redirecting where data or identity lives:** data-root, store and identity overrides.

Driving the app (click, type, read the screen, run its commands) is none of these. It is what an agent needs.

## Prior art (fetched 2026-11-30)

| Project | Relevant fact | Adoption, licence | Verdict |
|---|---|---|---|
| Chrome remote debugging ([Chrome blog](https://developer.chrome.com/blog/remote-debugging-port)) | A control interface that ships in production, off unless launched with a switch. Malware used it to steal data, so "from Chrome 136 ... these switches will no longer be respected if attempting to debug the default Chrome data directory" | ships in every Chrome; BSD-style | Lesson reused: a launch switch alone must not give control over the user's real data. Hence grants (decision 3) |
| Android debug bridge ([Android docs](https://developer.android.com/tools/adb)) | Ships on every device, off by default; "the system shows a dialog asking whether to accept an RSA key that allows debugging through this computer" | Apache-2.0 | Model reused: off by default, one remembered approval per controlling program |
| [playwright-mcp](https://github.com/microsoft/playwright-mcp), [MCP servers](https://github.com/modelcontextprotocol/servers) | Agents drive software through a tool interface the product exposes | 40,336 and 92,373 stars | Confirms the product value of D4. `rightkit-agent-tools` already provides the MCP side; REUSE the owner |
| [@wdio/tauri-service](https://github.com/webdriverio/desktop-mobile) | Tauri testing through "an embedded WebDriver server inside your app"; "this is how macOS is supported" ([Tauri guide](https://v2.tauri.app/develop/tests/webdriver/)) | 613,424 npm downloads in 30 days; MIT | NOT_REUSE: `rightkit-qa` already owns the capability. Confirms the server belongs inside the app |

Shared platform: `rightkit-agent-tools` (agent-tools) and `rightkit-daemon` (local-services) are reused. One new
crate is recorded below with its reason.

## Options

| Id | Option | D1 | D2 | D3 | D4 | D5 | D6 | Outcome |
|---|---|---|---|---|---|---|---|---|
| C-6 | Ship one control service; what a caller may do is decided by a grant; harm-class switches stay forbidden | yes | yes | yes | yes | to prove | yes | **selected** |
| C-1 | Revision 2: a QA library loaded by a hook | yes | yes | yes | no | to prove | no: new library, C interface, signing, scan changes | withdrawn |
| C-3 | Today: `qa-native`, two builds | no | no | yes | no | yes | no | rejected: 4.5 to 10 minutes per commit |
| C-4 | Ship everything QA has today, switched on by the launch variables alone | yes | yes | no: harm classes 1 to 3 ship, and Chrome's lesson applies | yes | yes | yes | rejected |
| C-5 | Drive the app from outside only | yes | yes | yes | no | no: macOS has no such driver | yes | rejected |

## Decision

1. **One control service in every app, always compiled.** The server moves out of `rightkit-qa` into a small crate,
   `rightkit-control`, that depends on Tauri and `rightkit-daemon` only. Reason for a new crate: a shipped app must
   not link the QA harness. The commands-only host (`serve_commands`) folds into it. `qa-native` is deleted.
2. **Three levels, decided by the service for each caller:**

   | Level | Who | Can do |
   |---|---|---|
   | none | any program without a grant | `health` only |
   | commands | agents (`right-ctl`, MCP) and other Right apps | the app's declared commands, inside the hard exposure rules that exist today (no pasteboard, ever; HeardRight: no dictation, text delivery or history) |
   | full | a test tool | everything the QA server does today: input, reads, screenshots, script, page fixtures, hidden windows, the app's QA commands |

3. **A level above none needs a grant.** A grant binds the caller's verified executable to a level. It is created
   only by a prompt inside the app that names the program ("rightkit-qa wants full control of HeardRight"), is
   remembered, and is listed and revocable in Settings. A QA host grants its runner once; runs after that are
   headless. Every call is journalled (the toolbox journal exists).
4. **The launch variables stay, as session options of a granted full-level caller only:** service name, token file,
   hidden windows, mute. They select nothing in harm classes 1 to 3.
5. **Never shipped (M23 stays):** data-root, store, identity, executable and library selectors; licence or provider
   endpoint overrides; the credential-owner mode; `test-mode`. QA runs on the real data root with the snapshot and
   restore the runner already has (GC-A09, GC-A10). Pulse's override sites are deleted from shipped code, so
   pulse#490 stays closed; unit tests that need them keep a test-only feature that no app build enables.
6. **The page side is injected, not built.** The service already injects `ipc_fixture.js` and `mute_media.js` for a
   QA session; the rest of the web QA code goes the same way. `__RIGHTKIT_QA__` and the dev web build are deleted.
7. **The gate builds once.** Deleted: the dev build, the qualify build, `DEV_TIER_FEATURES`, sidecar `devFeatures`,
   the QA marker scans and the dev marker checks. QA runs outside the gate on an install of the package output, with
   the journey binary the compile stage built (`--from-cargo-json`, `--prebuilt-attestation`).
8. **One protocol now, one client later.** The QA runner and `rightkit-agent-tools` both speak to the same service.
   Merging the runner's own client code into the toolbox is optional follow-up, not needed for D1 to D5.

## What ships and what does not

| Ships in every app | Never ships |
|---|---|
| The control service, silent until a granted caller connects | Fake licence or provider switches |
| The app's commands for agents and other apps | Credential-owner mode |
| The app's QA commands, reachable at full level only | Data-root, store and identity overrides |
| The grant list in Settings | `test-mode` |

## Contract and rule changes (dated amendments, in the same commits as the code)

- **GC-A07:** "2026-11-30 supersedes 2026-11-02 'dev is release plus `qa-native`'. There is one build. The control
  service ships. Full control needs a grant." It quotes Adrian's words above. The same-profile constraint lapses
  with the dev build.
- **M21, M23 and the release-switch registry:** `RIGHTKIT_CONTROL_SERVICE`, the token-file variable,
  `RIGHTKIT_QA_HIDDEN` and `RIGHTKIT_QA_MUTE` move from the deny list to a new class, "control session", readable
  only inside `rightkit-control`. Classes S3 and S4 and `--rightkit-qa-credentials` stay denied.
- **GC-A10:** the installed-app guard stops looking for the QA marker and checks the grant instead.
- **The locked exposure rules need one amendment, and the spike cannot pass on HeardRight without it.** Today the
  rules are "not overridable by configuration" (`rightkit-agent-tools` `exposure.rs:1-2`): no pasteboard or clipboard
  command for any app, and for HeardRight (locked by app name, `backends/control.rs:52`) no dictation, delivery or
  history command and no generic read channel (script, DOM, accessibility, screenshot). The QA server is outside
  those rules only because it is a separate surface compiled under `qa-native`. All 12 J-016 tests use something the
  rules refuse to agents (9 use script, DOM, click or screenshot; 2 use `toggle_recording`; 1 uses `seed_history`).
  Amendment for Adrian's yes: "The exposure rules bind the commands level: agents and other apps. The full level is a
  test tool, not an agent; it is a separate path that does not pass the agent exposure filter, exactly as the QA
  build is today." The commands level stays as strict as now, in code as well as in wording.
- **EC-03** (`qa-runner-pin-mismatch`) compares the runner with `rightkit-control`.

## Consequences

- One compile, one install kind, one artifact. The measured second build goes away.
- Every Right app becomes operable by agents and by other Right apps through one interface.
- The interface becomes a product surface: its commands need stable names and a version.
- Business buyers will ask for an off switch: a policy setting that refuses all grants.

## Risks and assumptions to prove

| Id | Risk or assumption | Handling |
|---|---|---|
| R-1 | On Windows, a program already running as the user can forge a grant or inject into the app. The grant stops other programs and agents by default; it does not stop malware | Accepted and stated. No design removes it on Windows |
| R-2 | On macOS the service could let a program without Accessibility permission drive the app | The grant prompt is the consent step. Proof waits for the Mac phase |
| A-1 | The journeys pass hidden on a single build with a pre-granted runner and no prompt | Spike, step 1 |
| A-2 | Always compiling the service does not slow start-up or grow the installer materially | Measured in the spike |
| A-3 | macOS credential snapshot (HeardRight J-017) works without the credential-owner mode | Open. Mac phase; may need a different snapshot design |
| A-4 | Pulse journeys can run on real roots with snapshot and restore | Pulse J-001 has never run; proven when Pulse adopts |

## Order of work

1. **Spike, throwaway (HeardRight, Windows):** build once with the server always on and a stub grant; run three
   J-016 tests hidden (`qa-e2e/tests/release_windows.rs`, last pass run 0a61a201):
   `about_legal::about_shows_the_version_and_the_notices` (script, click, screenshot),
   `history::a_deleted_transcript_stays_deleted` (`seed_history`, and a grant that survives a restart) and
   `dictation_capture::a_recording_from_the_real_microphone_seals` (`toggle_recording`, real microphone). Record QA
   time, start-up time and installer size; confirm zero compile requests during QA. Fail rule: any of the three fails
   for a reason the single build causes.
2. RightKit: `rightkit-control` with levels, grants and the prompt; registry class; runner and `right-ctl` on it.
3. HeardRight, then CodeRight, then Pulse (delete overrides, journeys on snapshot and restore).
4. Gate deletions and the contract amendments.
5. macOS after Windows.

```yaml
schema: architecture-decision.v1
decision_id: ADR-0005
record_worthiness: { hard_to_reverse: true, surprising_without_context: true, real_trade_off: true }
decision_status: proposed
realization_status: not_started
date: 2026-11-30T11:39:00Z
owner: rightkit-agent-tools
decision_authority: Adrian
decision_question: Should the QA control ship inside the production app, and if so as what?
alternatives:
  - { id: C-6, description: one shipped control service with grant levels; harm-class switches stay forbidden, disposition: selected }
  - { id: C-1, description: QA library loaded by a hook (revision 2), disposition: withdrawn }
  - { id: C-3, description: qa-native feature and two builds (today), disposition: rejected }
  - { id: C-4, description: ship all QA code behind launch variables alone, disposition: rejected }
  - { id: C-5, description: out-of-process drivers only, disposition: rejected }
decision: C-6
rationale: One build and tested-equals-shipped, plus an agent and app-to-app interface, with the three harm classes still excluded by M23.
evidence_refs: [crates/rightkit-agent-tools/src/lib.rs, crates/rightkit-qa/src/embedded/mod.rs, packages/release/release-switch-registry.json, "D:/scratch/pulse-qualify/build-receipts.json", "https://developer.chrome.com/blog/remote-debugging-port"]
consequences: [GC-A07 superseded, release-switch registry gains a control-session class, qa-native and the dev build deleted, control interface becomes a product surface]
residual_risks: [R-1 same-user forgery on Windows, R-2 macOS consent unproven, A-3 macOS credential snapshot open]
reversibility_and_exit: Until step 4 the qa-native path still exists; an app returns to it by re-enabling the feature. After customers rely on the interface, removal is a product decision.
review_triggers: [spike fails, a harm-class switch is found reachable in a shipped build, a buyer requires the service absent rather than off]
dependents: [GATE-CONTRACT GC-A07 GC-A10, rules M21 M23, heardright, coderight, pulse, rightkit-qa, rightkit-agent-tools]
related_decisions: [ADR-0001]
```
