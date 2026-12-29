# Suite QA Architecture: Thin Dev App, Agent-Tested, Owner-Released

- **Status:** Locked owner direction, 2026-12-21. Canonical authority for desktop QA across all Orthic apps once validated by the HeardRight pilot.
- **Decision authority:** Adrian.
- **Scope:** Suite-wide across all Orthic owned desktop apps (**HeardRight, ViewRight, Pulse, CodeRight, MailRight**, and every future app). HeardRight is the first pilot; after HeardRight proves the design, it rolls out to all apps, the shared dev-only QA host package becomes a **mandatory RightKit package** (alongside `rightkit-agent-tools` / `right-ctl`), and this document becomes the binding authority across RightKit docs and enforcement.
- **Supersedes:**
  - **ADR-0001 (external `rightkit-qa` runner):** Superseded because an external runner process cannot read app-owned macOS Keychain items (`SecAccessRef` ACLs), requires runner enrollment and Touch ID approval ceremony, and duplicates orchestration that belongs to the testing agent.
  - **ADR-0005 (in-production control service & owner pass):** Superseded because shipping an owner QA door inside production binaries forced P-256 chip keys, `linux-owner-key`, S8 switch exemptions, and banned `--rightkit-qa-credentials`—creating an unresolvable contradiction with macOS Keychain snapshotting.
  - **Release-coupled QA gating (OD-10 desktop QA prerequisite):** Superseded per owner direction; QA informs the owner and never blocks or authorizes publication.

## 1. Owner Rulings (With Verbatim Words Recorded)

1. **No separate QA runner; QA runs as the app without full recompilation:**
   > *"For QA, it has to not be a separate runner, it has to run as the app, the rk only adds the gate that allows an agent to run it, same as was before but without the recompiling via a separate shim/ crate/ workspace as i asked."*
2. **The agent grades the app, never the app itself:**
   > *"The app is NOT grading itself, the agent is grading the app, it is running the app headlessly as a tester would, this is not debatable."*
   > *"An app has no intelligence to grade itself. The qa is a sequence of tests and screens as a qa tester would run it, the sequence can expose issues but screenshots need to be judged with intelligence either human or machine."*
3. **QA and release are completely independent:**
   > *"I don't think we should link release with qa, it's bitten us before, it's up to me as owner to get it from agents i trust as well as to validate things myself."*
4. **Runs as the real production app (same macOS identity, no fake dev-only identity, no "nothing saved" mode):**
   > *"If it's running as the app, it runs with access to my keychain, proposing anything else means it's not my real app running."*
   > *"The app is exactly the same as my production app, there is no dev etc as far as Mac is concerned. It's an internal thing. The safeguard is that r2 release cannot have that crate, that's it."*
   - **Exception, RightPass only (Adrian, 2026-12-22):** *"for rightpass, we can allow synthetic data since my live passwords shouldn't be exposted. as a very strict exception"*. His words name the data; they are read as covering the tester's own identity (`rightpass-dev`) and data folder too, because a tester with the production identity would open the real vault. Every other app tests with real data.
5. **No unnecessary signing or notarization on dev builds; hard rejection at production signing, notarization, and release upload:**
   > *"Dev build which is an internal flag only, which has qa, doesn't need notarization. On windows, it may not even need signing. The only reason it might need signing on Mac is to avoid prompts. Please ensure this is the case. I don't need unnecessary steps in the build process."*
   > *"The notarising on mac / signing on win rejects the qa thing as does releases that uploads to r2."*
6. **Suite-wide rollout, mandatory package, and canonical authority:**
   > *"After HR is tested, it needs to be implemented across all the apps, the qa thing becomes one of the mandatory packages and the docs etc becomes authority."*

## 2. Ownership & Component Map (Untangling `ctl`, `control`, `qa`, `cli`)

Lock in **who owns what** rather than forcing premature abstractions:

- **`rightkit-agent-tools` / `right-ctl` (One CLI, already separate from QA):** Keeps one CLI and the existing production product-command interface (`serve_commands`, `health`, `version`, `list_models`, OS `desktop.*`, `browser.*`, `speech.*`). `right-ctl` can also talk to a private dev app's tester door, but it **never becomes a QA runner**.
- **The app owns QA:** The tester drives the real app through a thin private entry point (`<app>-dev`) inside the app's existing workspace. Start with HeardRight. Extract shared door/session plumbing into a dev-only `rightkit-qa-host` crate **only when a second app needs the same plumbing**—at which point it becomes a **mandatory RightKit dev-only package** across the suite. Keep app-specific journeys, data handling, and recovery **inside each app**, not in the shared crate. Do **not** build a generic Keychain snapshot engine.
- **`right-ctl qa open` admits the session; the tester judges it; the owner decides what ships:** Production signing, notarization, and publication on **every channel** (not just R2) refuse any build containing the private QA entry point. That is a packaging/distribution check, never a QA pass gate. If any journey or evidence helpers survive, **never** move them into `@rightkit/release`.

### Current RightKit Inventory vs. Target State

| Component Today | Where It Lives | What It Actually Does Today | Target State |
|---|---|---|---|
| **`right-ctl` / CLI** | `crates/rightkit-agent-tools` (`[[bin]] right-ctl`, v0.4.8) | Already separate from QA. Production product-command server (`serve_commands`) + headless agent CLI (`desktop.*`, `browser.*`, `speech.*`). | **Keep (Mandatory).** Stays decoupled from QA; adds client commands to talk to the private dev door without becoming a runner. |
| **Private QA entry point → `rightkit-qa-host`** | Pilot inside `heardright` workspace; extracted to dev-only `crates/rightkit-qa-host` on 2nd app | New thin dev-only tester door + session plumbing (hidden window, muted media, eyes/hands IPC). | **Adopt across all apps (Mandatory dev-only package after pilot).** Hard-blocked from production signing, notarization, and all release channels. |
| **`rightkit-control`** | `crates/rightkit-control` (v0.6.9) | ADR-0005 crate bundling a public door (`control-<app>`, orders `health` and `command`) and an owner QA door locked by P-256 chip keys. | **Delete (staged).** Retire owner QA door per app. The replacement for the public door already exists: `rightkit-agent-tools` `serve_commands` serves the same `control-<app>` name (`backends/control.rs:620`) and HeardRight already uses it (`agent_tools.rs:76`). Pulse and CodeRight serve public commands only through `rightkit-control` today and must move to `serve_commands` first; ViewRight and MailRight link neither. Checked 2026-12-21 by reading the code, not by running it. |
| **`rightkit-qa`** | `crates/rightkit-qa` (v0.10.30) | External QA runner (`[[bin]] rightkit-qa`, `[[bin]] right-ctl-pass`), external snapshot/restore, and legacy dev-only `control` feature. | **Delete (staged).** Retire standalone runner, `right-ctl-pass`, enrollment, and Touch ID approval once last callers migrate off. |
| **`rightkit-qa-driver`** | `crates/rightkit-qa-driver` (v0.7.2, `publish = false`) | Deprecated shim re-exporting `rightkit-automation` and `rightkit-qa/control`. | **Delete.** Already dead; remove once unused. |
| **`@rightkit/qa`** | `packages/qa` (`rightkit-qa-journeys`) | JS/TS helper package for journey manifests and evidence helpers. | **Retire/delete** once unused; if any lightweight helper survives, keep it outside `@rightkit/release`. |

## 3. Who Does What

| Part | Owns | Never Owns |
|---|---|---|
| **Private dev app** (`<app>-dev`: compiled `app_lib` `rlib` + thin private entry point) | Runs headlessly as the real app on real data and real Keychain. Enforces a one-at-a-time lock against the live app. Runs app-owned snapshot and restore (encrypted / in-Keychain only). Opens a local session-scoped tester door. | Journeys, assertions, screenshot judgment, pass/fail verdicts, publish authority, or customer distribution. |
| **Agent / human tester** | Opens a session via `right-ctl`, drives the app headlessly (eyes and hands only), inspects real screenshots and observed effects, judges each journey, and writes a clear report for the owner. | Raw secret export, signing, release approval, fake/seeded data, or JS `eval` shortcuts. |
| **RightKit (`rightkit-agent-tools` / `right-ctl`, plus `rightkit-qa-host` once extracted)** | One agent CLI (`right-ctl`) + production command server, and (once extracted for the 2nd app) shared dev-only door plumbing. | A separate external runner daemon/product, app-specific journeys/recovery, generic Keychain snapshot engines, test verdicts, or release gating. |
| **RustRight Gate** (the build tool) | Builds shipped and private dev targets, enforces zero shared-crate recompilation, and records build hashes. | Admitting, running or judging QA. It stays a build tool. |
| **The session gate** (`right-ctl qa open`, RightKit) | Is "the gate that allows an agent to run it": admits one agent session on the dev app under the agent's existing launch policy, and refuses when the live app runs or recovery is pending. | A new machine key, enrolled runner, owner prompt or Gate tier. |
| **RightKit Release (`@rightkit/release`)** | Provenance, production signing/notarization, compiled-unit + string clean scans rejecting QA code at Mac notarization, Win signing, and all release channels (R2, GitHub, updater, installers), plus explicit owner release approval. | Requiring a QA receipt/pass, checking QA status, blocking publication on QA, or hosting QA helpers. |
| **Owner** | Reviews QA reports from trusted agents, runs personal checks on the real signed installer as desired, and gives explicit go/no-go to publish. | Laundering or hand-typing a fake PASS to satisfy a machine gate. |

## 4. Two Independent Paths

```text
Normal release path:
  shared product build -> shipped binary & installer
    -> clean scan rejects QA crate BEFORE Mac notarization / Win prod signing / R2 & all channel uploads
    -> owner approves -> publish

Private QA path (standalone, zero release coupling):
  same compiled product units -> thin private dev binary (<app>-dev: Mac local sign only, no notarization; Win unsigned)
    -> right-ctl qa open admits the agent session
    -> agent drives hidden app via right-ctl, inspects screenshots, writes report
    -> owner reads report (never consumed by publisher)
```

- There is no transition from QA to publish, no release hook checking QA status, and no fake or manual receipt needed to unblock anything.
- QA runs standalone with no release workflow started.
- A dev-app report always identifies the exact commit, `app_lib` digest, and dev executable digest it tested, and never claims to have tested the customer installer.

## 5. Build, Signing, Notarization & Zero-Rebuild Contract

The old `--features qa-native` approach flipped a Cargo feature flag on shared crates and forced full workspace rebuilds. This design replaces it with a thin second binary:

1. **Shared core (compiled once):** Frontend assets + all shared Rust workspace crates + `src-tauri` library (`[lib] crate-type = ["rlib", ...]`). Contains **zero** QA dependencies, **zero** QA Cargo features, and **zero** QA types. Exposes a plain **app-owned startup hook/interface** (e.g., `run(Option<AppStartupHook>)`, factoring shared startup out of `main.rs`—for example, HeardRight's `main.rs` currently has 83 lines of startup logic—without altering normal production startup).
2. **Shipped binary (`<app>_bin`):** Thin `src-tauri/src/main.rs` calling `app_lib::run(None)`. Never links the QA implementation. Bundled, signed, notarized, and packaged into the DMG/MSI.
3. **Thin dev binary (`<app>-dev`):** A non-published member inside the app's existing Cargo workspace that depends on `app_lib` + the private QA entry point and attaches tester controls through the app-owned startup hook. Never notarized, never Win-signed for release, never packaged for any distribution channel. (No separate-workspace fallback; unit reuse must be proven by the 4-way build benchmark below, not assumed from a shared `target/` directory.)

### Minimal Dev Signing vs. Hard Production Rejection
- **Dev build — macOS:** Locally signed with the **same Bundle ID and Developer ID** as the production app as the intended setup so macOS can recognize the same designated requirement (verified in the Gate-Zero Spike on a disposable credential first, not assumed). **Never notarized. Never stapled. Never DMG-packaged.**
- **Dev build — Windows:** **No signing required.** Run the linked dev executable directly without signing or MSI packaging.
- **Defense-in-depth rejection on production paths:** Because Apple's notarization service and Windows SignTool do not know your internal crate names, **RightKit verifies both the build inputs (compiled-unit/dependency closure) and the actual produced artifact (binary string scan)** at all three production gates (never relying on stripped symbols, since release builds set `strip = "symbols"`, and never relying on a string scan alone):
  1. **macOS notarization wrapper** refuses to submit any binary/bundle containing the QA entry point/crate (`rightkit-qa-host`, `<app>-dev`, `--qa-*`, `RIGHTKIT_QA_*`).
  2. **Windows production signing step** refuses to sign any binary/installer containing the QA entry point/crate.
  3. **Release & publication step (every channel — R2, GitHub releases, updater feeds, installers)** refuses to upload or publish any build containing the QA entry point/crate.

### Hard Zero-Rebuild Invariants
- **Zero Cargo feature-unification drift:** The private QA entry point must not enable any Cargo feature on any shared dependency (`tokio`, `serde`, `tauri`, etc.) that differs from the shipped build. Lockfile resolution, target slices, compiler flags, release profile, and embedded frontend assets must match identically.
- **4-Way Benchmark Gate (Mac & Dell, no promised durations):** On each pilot host, measure the same clean commit across (1) cold normal, (2) warm `normal → normal` control, (3) warm `normal → dev`, and (4) warm `dev → normal`. Record compiler-unit freshness, invocations, final link, and local Mac sign time separately. The design passes only if `normal → dev` recompiles **zero** unchanged product crates and `dev → normal` does not perturb normal cache reuse.

## 6. Session Flow & App-Owned Data Protection

```text
right-ctl qa open --app <name>
    <app>-dev acquires exclusive profile lock & checks pending recovery BEFORE either app can write;
    starts hidden & muted; refuses if owner's live app is running or prior recovery is pending;
    app-owned hook snapshots local data (hash-journalled) and Keychain (encrypted / in-Keychain only);
    opens local QA door ONLY for the admitted session (bound to app, process, and user)

right-ctl see | click | type | key | scroll | shot | command ...
    agent drives the private process as a human tester (eyes & hands only)

right-ctl qa restart --app <name>   (optional: same session, same data)
    tells the app's restore guard first, then stops the app and starts it again;
    the guard follows the new process and restores the data if none comes within 60 s

right-ctl qa close
    closes door, quits, restores local data + Keychain, verifies snapshot hashes,
    reports verified: true or exact differences
```

### Session & Safety Rules
- **Real session admission:** The private app opens its QA door **only** for the session admitted via RightKit's existing admission mechanism (`right-ctl qa open`), scoped to that exact app, process, and user, and closes it when the session ends. A bare local token is not sufficient; reuse the existing admission mechanism rather than building another one.
- **Eyes and hands only:** The door exposes accessible text/roles/positions, screenshots, pointer/keyboard/scroll actions, logs, and existing allowlisted product commands. No JS `eval`, no mock/seeded data, no data-folder override, and no widening of production APIs.
- **Headless & non-focus-stealing:** Window stays hidden and media stays muted (`mute_media.js`). Non-focus-stealing behavior is verified as a native acceptance check, not assumed; cases that cannot be observed honestly while hidden are reported blocked or run visibly with the owner's knowledge.
- **One at a time (lock before write):** Neither the live app nor `<app>-dev` may write to the shared profile before the exclusive lock and pending-recovery checks complete. A QA session refuses to open while the owner's live app is running; launching the live app during a session notifies "QA is running" and exits cleanly.
- **Optional mechanical scripts:** Repeatable click/navigation/screenshot steps may be scripted outside the app calling the same `right-ctl` commands (linking zero app code, requiring zero runner enrollment). The script performs mechanical steps; the **agent** inspects the screenshots and judges outcomes.
- **No second program for an app's journey:** Two programs exist per app, the shipped one and `<app>-dev`. A journey never adds a helper app, a separate test app or a runner that needs its own macOS permission. What a journey must see outside the app (for example the text a paste left in another app) is one read-only order that `<app>-dev` registers itself. It works only inside the admitted session, on the one process that journey names, returns no secure field and writes nothing to disk or logs. The shipped program registers no such order. The verdict stays outside, with a screenshot as second witness.
- **Go `desktopinput` is for package tests:** `qa/go/desktopinput` tests RightKit packages below the app, with a paste window of its own. Its need for Accessibility covers the program that runs those tests. It is no reason to build a separate app for an app's journey; where the two texts seem to differ, this document decides.
- **No raw secrets on disk:** App-owned Keychain/Credential Manager snapshots must stay **encrypted or inside the Keychain itself**—raw credential values must never be written to a recovery folder, logged, exported to the agent, or included in a QA report.
- **Crash-safe local recovery:** Local file snapshots and their manifest hashes are journalled before the app mutates state. If `<app>-dev` crashes (`SIGSEGV` / `SIGKILL`), the crash is a test finding, and `<app>-dev --qa-restore` (or the next `open`/`close`) restores and hash-verifies before any new run can start. If required access or recovery fails, mark that journey blocked. Metadata-only watching is never treated as restoration.
- **Pre-approval for irreversible external effects:** Local snapshot/restore **cannot** undo external side effects—including **cloud sync, license/session rotation, paid API requests, or OS permission changes**. Require **explicit owner approval before** running any journey with irreversible external effects; reporting them afterward is not a safeguard.

### Journey Surfaces

Use the `dev` surface for desktop UI journeys against the private dev process. Use the `package` surface for artifact checks without launching the installed app. There is no `installed` surface: an installed-app smoke check belongs outside `qa-journeys` and cannot qualify the private process. The HeardRight pilot requires `rightkit-qa-host` 0.4.1 and `rightkit-agent-tools` 0.5.2, or compatible later versions: earlier hosts ignored the private suite folder and could meet the installed app.

## 7. QA Report (For the Owner, Not the Publisher)

Each QA session produces one human- and agent-readable report in the existing results path:
- App, platform, commit SHA, `app_lib` digest, dev executable digest, and observed process/window identity.
- Logged door orders executed during the session (so every claimed check is backed by real interaction).
- Per-journey results (`pass`, `fail`, `blocked`, or `not run`): ACTUAL vs. EXPECTED, screenshot paths/evidence, and agent judgment.
- Restore verification result (`verified: true/false`, differences, and any non-reversible external side effects).
- Redacted of transcripts, account data, and secrets.
- **Customer-installer section, tagged separately from the dev-app journeys:** the exact signed installer's SHA-256 and the result of install, upgrade from the previous released version, launch, public-command health and quit. These need no door. They exist because journeys run on the dev copy and the release path checks no QA status, so nothing else ever exercises the file customers receive. They inform the owner; they are not a release gate.
- **No signed QA receipt scheme, no pass token, and no release verifier consuming this report.**

## 8. Deletion Ledger (Old Architecture to Retire)

All deletions are **staged per app**—HeardRight proves the design first; shared legacy code is deleted only after its last consumer among **HeardRight, ViewRight, Pulse, CodeRight and MailRight** migrates off it (keeping the separate Linux K9/K12 ruling intact until separately replaced and qualified):

1. **Delete `crates/rightkit-qa-driver`** (already deprecated and unpublished).
2. **Delete the standalone `crates/rightkit-qa` runner product:** `[[bin]] rightkit-qa`, `[[bin]] right-ctl-pass`, runner enrollment (`rightkit.qa-runners/1`), Touch ID runner approval (`approve-runner --host`), and external `--credential-owner` launcher.
3. **Delete the `crates/rightkit-control` owner QA door** (`pass/` P-256 chip-key verifier, owner-pass minting, `RIGHTKIT_OWNER_KEY`, S8 switch exemptions). **Delete `crates/rightkit-control` completely** once Pulse and CodeRight serve their public commands through `rightkit-agent-tools` `serve_commands`.
4. **Done, December 2026 (bogusyogi/rightkit#2960):** the Node release tool is gone, and nothing at release reads a QA receipt. `right-upload` keeps the two checks that protect customers: no QA code, and no Linux development key (K12), in anything it uploads (`r2-upload/qa.go`). It does not check that a Linux app carries the owner's real key; that key does not exist yet, and `rightkit-control` must hold it before the first Linux release.
5. **Retire/delete `packages/qa` (`@rightkit/qa`)** once unused (never fold surviving QA helpers into `@rightkit/release`).
6. **Delete per-app legacy QA glue** as each app migrates: `owner_session.rs`, `--credential-owner` args in `right-release.config.mjs`, `qa.version` runner pins, old `qa-e2e` runner harnesses, and the `qa-native` feature that ViewRight and MailRight still build with.
7. **Supersede stale policy docs in implementation PRs:** Mark `ADR-0001` and `ADR-0005` superseded, amend `OD-10` (and OD-05, OD-18 where they assume one product build and a QA receipt) and `E2E-TESTING-STANDARD.md`; amend `rustright/DESKTOP-RELEASE-DECISIONS.md` ("Use the same production binary for personal use & background QA", "Automatically record PASS or FAIL against exact signed installer SHA-256", "Owner approval of each exact runner"); amend `GATE-CONTRACT.md` GC-A07, GC-A10 and GC-I10; amend the workspace rule "Sign every locally installed binary with a stable identity" to exempt the Windows dev executable, which is run in place and never installed; register the dev-only QA host package in RightKit's mandatory package list (`ADOPTION.md` / ownership catalog), and make this document the canonical authority.
8. **Retire the frozen acceptance rows this design deletes** (the frozen release acceptance suite, R1 to R49): rows on QA receipts, runner enrolment and approval, and publish-requires-QA are withdrawn by their owner; rows on signing, packaging and publication integrity stay; new rows cover the three production rejections and the decoupling proof.

### Decoupling Proof (Without Publishing Publicly)
Using existing release qualification tests in isolation, prove:
- Identical eligible signed production bytes are treated identically whether a QA report is absent, failed, or passed.
- Any build containing the private QA entry point/crate is refused at **macOS notarization**, **Windows production signing**, and **every release upload channel**—even with explicit owner approval.
- Nothing publishes without explicit owner approval.

## 9. Suite Rollout Order

1. **Gate-Zero Spike on HeardRight (Mac + Dell — scratch first, HeardRight-only PR):**
   - **Disposable credential & scratch data first:** Do **not** run the spike against daily user data. First verify Keychain continuity, exclusive profile locking (before either app writes), and recovery on a disposable credential and scratch data.
   - **macOS Keychain continuity check:** Locally sign `heardright-dev` with the same Bundle ID (`app.heardright.next`) and Developer ID (zero notarization) and confirm macOS grants seamless read/restore access without prompts. The items are in the file Keychain, where each item trusts the program that created it; there is no fallback that avoids widening access, so a refusal stops the work and returns to the owner.
   - **macOS permission continuity check:** Confirm the dev executable keeps microphone and accessibility grants without a new system prompt.
   - **Process identity check:** Verify `right-ctl` is driving the launched private `heardright-dev` process (real process read-back). If launching it surfaces or forwards to the installed daily app (single-instance id `app.heardright.next`, LaunchServices), the pilot fails.
   - **4-way zero-rebuild benchmark:** Run cold normal, warm `normal → normal`, warm `normal → dev`, and warm `dev → normal` on Mac (local sign, no notarization) and Dell (unsigned), confirming zero unchanged product crates recompile and the shipped build passes both build-input (compiled-unit) and artifact (string) clean checks.
   - **Scope of first PR:** HeardRight only—thin private entry point, scratch session, real process read-back, and Mac/Dell compile-reuse measurements. No new shared crate, no legacy deletions, and no release changes in that PR.
2. **HeardRight pilot:** Run full agent-driven headless journeys (including real mic/dictation → single paste, settings/history, and verified encrypted/in-Keychain restore) and verify release decoupling + rejection at Mac notarization, Win signing, and R2 upload.
3. **Second app & shared extraction:** Migrate the second app (e.g., ViewRight), extract only the genuinely shared dev-only door plumbing into `crates/rightkit-qa-host` (keeping app-specific journeys and recovery inside each app), and register `rightkit-qa-host` as a **mandatory RightKit dev-only package**.
4. **Complete suite rollout & final deletions:** Migrate Pulse, CodeRight and MailRight, verify every app's exclusion at notarization/signing/upload, and execute final deletion of `rightkit-qa`, `rightkit-control`, `rightkit-qa-driver`, and legacy release-QA code.

## 10. Risks & Open Points

| ID | Risk / Open Point | Handling |
|---|---|---|
| Q-1 | macOS Keychain prompt or refusal on `heardright-dev` | **Gate-Zero Spike #1** (tested on a disposable credential first). Verified with matching Bundle ID + Developer ID local signing before cutover. |
| Q-2 | Broken dev build restores local data poorly | Restore is hash-verified against the journalled pre-session snapshot; mismatches are reported prominently and block the next QA session until resolved. |
| Q-3 | External side effects (cloud sync, license rotation, paid API calls, OS permissions) | Explicitly out of scope for local restore; require explicit owner approval before running and flag in QA reports. |
| Q-4 | Local door admission scope | Opens only for the admitted `right-ctl qa open` session bound to app, process, and user (reusing the existing admission mechanism), closes on session end, and `<app>-dev` is hard-rejected at Mac notarization, Win prod signing, and every publication channel. |
| Q-5 | Existing journeys across HeardRight, ViewRight, Pulse, CodeRight and MailRight need porting | Migrated one app at a time starting with HeardRight; each app keeps its current path until migrated. |
| Q-6 | No automated step exercises the customer installer once release ignores QA | The report's customer-installer section (section 7); the owner decides what weight to give it. |

## 11. Change note

- **2026-12-21 (Claude):** Added session gate naming (`right-ctl qa open`; RustRight Gate stays a build tool), customer-installer section of the report, permission and process-identity spike checks, full list of overridden rules, MailRight and frozen acceptance rows, and verified `rightkit-control` public-door replacement state.
- **2026-12-21 (Gemini, incorporating GPT review):** Fixed §5 build boundary (app-owned startup hook, zero QA types in `app_lib`, dropped separate-workspace fallback), added scratch-first / disposable-credential spike + lock-before-write + pre-approval for irreversible external effects (§§5–6, 9), tightened session admission to existing app/process/user-scoped mechanism (§§6, 10), clarified editing `publish-update.mjs` and keeping/replacing `qa-control-scan.mjs` + Linux K9/K12 (§8), and fixed numbering in §8 and §10. No owner ruling was altered.
- **2026-12-22 (Claude, dependency closure):** section 5's closure check rests on Cargo itself. The dev package depends on the app library, so Cargo refuses any app dependency on it as a cycle, and `devEntry` refuses a config that lists the dev binary among signed or shipped files. No separate `cargo tree` scan exists.
- **2026-12-22 (Claude, session gate built):** `right-ctl qa open|do|close` and `rightkit_control::admit_dev_entry()` implement section 6. Admission reuses two existing checks on every order: the per-run token of the owner door and `CallContext::verify_peer_executable`, which binds the session to the `right-ctl` program that opened it (the daemon already binds it to this app and this user). The token file is deleted once read and the door dies with the process. A build that does not call `admit_dev_entry()` opens no owner door: the owner pass that could open it is retired and nothing makes one (2026-12-29). That function links the marker the release refusals look for. Orders go through `right-ctl qa do` as a JSON list in place of the separate verbs sketched above. The Keychain is not rolled back: the database key must be unchanged for a restore to run, and licence items are left alone because a server-side rotation would make an older copy unusable.
- **2026-12-21 (Claude, spike result):** Keychain continuity on a disposable credential passed on the Mac at 23:13 IST: a second, different executable signed with identifier `app.heardright.next` and team `6KLGD3LLKF` read, rewrote and deleted a file-Keychain item the first had created, with no prompt; an executable signed by the same team under another identifier, and an unsigned one, were refused. Test executables only, not the app bundle or a real HeardRight item. Permission continuity, process identity and the four-way build measurement are not yet run.
- **2026-12-23 (Claude, restart and fixed answers):** `right-ctl qa restart` starts the dev app again on the session's data, for journeys that check what survives a relaunch; one restore guard covers every process of a session. The door gained fixed answers a picture cannot give (caret place, scroll offset, picture size, three text styles, text inside a readable frame, uncaught page errors, script policy) and `storage_clear`, which only a dev session may use. No order takes a script.
- **2026-12-29 (owner pass removed):** `rightkit-qa` 0.12.0 deletes `right-ctl-pass`, `pass_mint` and the Mac key helper, and `qa/go/owner` no longer signs a Linux pass. What is left refuses and names the `<app>-dev` entry. `rightkit-control`'s `pass/` check stays until the last app has moved, then ledger item 3 deletes it.
