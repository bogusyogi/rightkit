# Loop Exit Plan: Gate, Broker, Control Service & App Standardization

- **Date:** 2026-12-01
- **Status:** In progress — **Step 1A & 1B DONE** (Dell broker `rustright-2eb95f3` live & `OK`); **Step 1C coded, Step 1D IN PROGRESS** (`0.6.96` bumped + CI pin updated, not yet committed/packed/accepted); **Steps 2 & 3 NOT STARTED**.
- **Last checked:** 2026-12-01 04:40+07:00
- **Scope:** Windows (Dell) first; Mac follows at its own stage.
- **Tracks:** `bogusyogi/rightkit#1514`, `docs/design/ADR-0005-one-control-service-in-every-app.md`.

## Live Progress Summary (2026-12-01 04:40+07:00)

| Step | State | Verified Evidence |
|---|---|---|
| **1A. Dell prep** | **DONE** | 5 schema-2 histories restored; dangling pnpm shim deleted; `config.json` updated (`coalesceIdenticalRequests: false`, dead `admission.trustedEntry` removed); `measure-contract.py:27` pointed at `D:\.rightkit-managed\rightkit-build-control\receipts` (`ok: true`, exit 0). |
| **1B. RustRight broker + cutover** | **DONE** | Built on `0.6.94` (`2eb95f3e`, pushed `origin/main`), signed via `xps-stage.ps1` (`CN=Damned Ventures LLC`), cut over on Dell (PID `148052`). Verified on disk: `health.json` `state: READY`, `health: OK`, `directory-census` 2 runs / 0 skips, `maintenance-gc` 2 runs / 0 skips; `install-readback.json` `attestedProbe: true`; `pins/broker-win32.json` rotated to `0a83e94f…`. |
| **1C. RightKit gate `0.6.96` code** | **DONE (uncommitted)** | All Step 1C fixes + `GATE-CONTRACT.md` (`NN` SHA `b4d30a87…`) + `ci/rk-pipeline.json` Dell pin + `0.6.96` version bump coded in `D:\Claude\rightkit`. **Flag:** at `04:28:55`, a `delete-comment` sweep modified ~500 files across `packages/release` & `packages/build-control-policy` (+ untracked `ADR-0006`) before committing `0.6.96`. |
| **1D. Pack, accept & promote `0.6.96`** | **IN PROGRESS (not started yet)** | No `0.6.96` commit on `main`, no candidate staged in `trusted-gates/candidates`, no `gate-pointer.json`, no active acceptance `node` process running yet. |
| **2. `rightkit-control` + `rightkit-qa`** | **NOT STARTED** | Waits for Step 1D (`0.6.96` promoted). |
| **3. Apps (`HeardRight` → `CodeRight` → `Pulse`)** | **NOT STARTED** | Waits for Step 2. |

## Core Shape (Five Things, Straight Line)

1. **One gate (`rightkit-gate`):** deterministic Class A checks first → 2-phase pre-sidecar/web lint (`GATE-CONTRACT.md:128`) → one Cargo request per workspace/stage/feature-set → real caching → stops at `package`.
2. **One broker (`rustright`):** host target only, one build per app, parallel across apps, 80% machine cap, healthy disk GC, no visible windows.
3. **One release binary (`rightkit-control`):** one build per commit (`tested == shipped`), no `qa-native`, no dev/qualify build, no `eval`/fixtures/seeds.
4. **QA outside the gate (`rightkit-qa`):** install the exact sealed package, snapshot real data, run journeys through the TPM-pass-gated owner door, restore.
5. **Standardized apps:** HeardRight, CodeRight, and Pulse all use the exact same gate, broker, and `rightkit-control`.

### Key Rulings Carried Forward

- **Compile rule (`NN-11`):** *"Code everything, then build once"* applies **per step** (Step 1: broker + gate `0.6.96`; Step 2: `rightkit-control` + `rightkit-qa`; Step 3: HeardRight, then CodeRight, then Pulse) — not blind across 5 repos at once.
- **2-phase pre-sidecar lint KEPT (Adrian, 2026-11-30; `GATE-CONTRACT.md:128`):** non-sidecar/non-web workspace crates run `clippy`/`doc` in Phase 1 before staging; sidecar-bound and web-bundle-bound crates (`externalBin` or `frontendDist`) run `clippy`/`doc` in Phase 2 after staging with 100% Phase-1 cache hit; `test` rows never split. Revert any uncommitted removal of the `AA03` 2-phase exception (`packages/release/app-acceptance-lines.mjs`).
- **Non-negotiables & enforcement kept; meta-policing trimmed:** keep Adrian's Non-Negotiables table at the top of `GATE-CONTRACT.md` (with hash pointer in `BROKER-CONTRACT.md`) and Class A enforcement of no fake data / no unapproved unit tests (`EN1`–`EN7`, renamed to avoid colliding with `GATE-CONTRACT.md` §6 `E1`–`E21`). Drop agent-invented commit-quote parsers, second-reader release lines, and redundant acceptance lines already covered by `AA01`–`AA21`.
- **Failed-build rule (`NN-32` / `GC-A32`):** a build failure after Class A produces the 6-field breakdown (what failed, why, avoidable, whose fault, why Class A missed it, prevention) and waits for Adrian's go (`"i say go unless im going to bed and say otherwise"`).

### Explicit Costs of the 3-Step Order

1. **Per-app enforcement activates at Step 3, not Step 1:** `0.6.96` ships the `EN1`–`EN7` scanner and proves it on planted cases in Step 1, but cannot block existing unmigrated app commits until each app deletes its legacy tests/fake data in Step 3.
2. **No app QA or release until its own Step 3:** removing `--to dev` and `--to qualify` in Step 1 means HeardRight, CodeRight, and Pulse have no QA and cannot release until each finishes its Step 3 migration (HeardRight first, then CodeRight, then Pulse).

---

## Step 1: Fix & Promote the Gate + Broker (`rustright`, `rightkit` only)

*Goal: a healthy Dell broker and promoted gate `0.6.96` building all 3 apps cleanly to `package` before touching any app repo.*

### 1A. Dell Pre-Flight Hygiene (No Compile) — `[DONE]`
- [x] Restore the 5 schema-2 history backups (`*.set-aside-20261130T04*Z`) so installed gate `0.6.94` can build `rustright`.
- [x] Delete the dangling global pnpm shim `C:\Users\adrds\AppData\Local\pnpm\bin\rightkit-gate.ps1`.
- [x] Update `D:\.rightkit-managed\config.json`: set `"coalesceIdenticalRequests": false` and remove dead `0.6.29` `admission.trustedEntry`.
- [x] Point `measure-contract.py:27` at `D:\.rightkit-managed\rightkit-build-control\receipts` and fail closed when missing (`ok: true`, exit 0).

### 1B. Broker Fixes (`rustright`) → Build Once & Cut Over (via `0.6.94`) — `[DONE — commit 2eb95f3e, live PID 148052, health: OK]`
- **Health & GC:** fix `directory-census` 60 s deadline reset loop (`storage_impl.rs:580-587`) so `health.json` returns to `HEALTHY`. Teach `evict.rs` to trim stale units against the *current* `Cargo.lock` instead of declining `lockfile-changed-since-last-good-build`; keep whole-target fallback only under cap/floor pressure with a scheduler permit (`gc.rs`).
- **80% host cap:** charge `warmAnalysis` against the machine memory/compile budget (`run_impl.rs:439`); require adapters and native build tools to hold a pool token.
- **Admission & routing:** refuse non-host targets (`L12`); refuse caller-chosen build directories (`L21`); confine Class A verdict paths under `<gateRoot>/class-a-verdicts` and validate scan completeness (`gate_admission.rs`); forward `RUSTRIGHT_GATE_LOCK_FILE`; distinguish identical args across separate workspaces of one app.
- **Scheduling, windows & `sccache`:** start an app's next queued job as soon as its previous process tree exits (`AA05` ≤ 2 s); add no-window flag to `rustright-agent-launch`; size/evict `sccache`, record hit/miss counts + compile command in receipts, and verify `#130` (concurrent sysroot) under 3 concurrent app builds.
- **Installer (`rustright-install`):** promote a gate only on this host's real-app acceptance verdict with broker-signed job verification (`GB-98`/`GB-103`); delete legacy contract-test and 12-line paths; add `demote`; verify `"attestedProbe": true` in `install-readback.json`; print broker digest for CI pin.

### 1C. Gate `0.6.96` (`rightkit/packages/release`) + Contract Sync — `[DONE — coded, uncommitted]`
- **Safe coexistence & launcher:** write schema-3 history to a new filename so older gates never break (`L3`); delete `collectPreservedStagedDirs` (rely on commit/stage/role staging records); verify `secret-scan.mjs` ships in the published tarball; pointer-file launcher updated only by `promote`/`demote` with pinned Node.
- **Workspace grouping & cache integrity:** keep 2-phase pre-sidecar lint (`GATE-CONTRACT.md:128`) and extend `sidecarBoundCrate` to web-bundle crates (`frontendDist` even when `externalBin` is null); remove `clippySeparate`/`--features` solo splits; never cache proc-macro panics or missing generated inputs (`isDeterministicCompileDiagnostics`) and purge Pulse's poisoned clippy cache; fix `test:rust` `testGroup` `cacheMiss` drop (`deterministic-scans.mjs:3892`); key compile rows on broker client protocol version instead of binary hash; remove false `"shared build input changed (ci/gate.config.json)"` and locate `license` cache deletion.
- **Class A first & 80% cap:** move early checks to Class A before any compile (G28 commit citations, version-already-sealed, notice digests, registry pins on compile-only runs, RightKit version feed, signing readiness); stop swallowing TOML load errors (`early-checks.mjs:300, 640`); cap gate-side Class A (`rightkit-gate.mjs:65`) and test-runner (`deterministic-scans.mjs:2808`) concurrency so 3 concurrent apps stay within 80% CPU (`AA15`); windowless spawns (`generate-npm-license-appendix.mjs:24`, `check-comment-only-diff.mjs:7`); `L16` `main`-only check with GitHub Actions detached-`HEAD` and `--commit <base>` carve-outs; serialize snapshot staging under `L5` co-holding; emit expected stage times + immediate overrun events (`L17`).
- **Gate ends at `package`:** remove `--to dev`, `--to qualify`, `--to test`, `qa-native`, `DEV_TIER_FEATURES`, `development.mjs` and update callers (`publish-app.yml:142`, `rk-release-canary.mjs`, `e2e-app`); compile journey crates in `compile` without running them and record binary path + SHA-256 in the receipt (`GC-I10`); require a valid QA receipt (`package` SHA-256 + journey-list SHA-256 + session record) for app `release`/`upload`/`publish` (`L18`). Keep unit stage for RightKit, RustRight, and any Adrian-approved app test.
- **Enforcement (`EN1`–`EN7`):** implement Class A rules (no unapproved tests outside journey crates, exception file, mock/fake-data ban list, zero-hit list including `remote-debugging-port`/`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`, expanded switch inventory, journey crate restrictions, judge-file protection) with planted failing cases inside the gate package.
- **Contract sync (same commit, zero contradictions):**
  - Top of `GATE-CONTRACT.md`: Non-Negotiables table (`NN-1`–`NN-32`); top of `BROKER-CONTRACT.md`: hash pointer.
  - Inline all replacement/new clauses verbatim (no `"unchanged from draft 2"` cross-references).
  - Update contradicting operative rows: supersede `GC-A16` and `GC-A28`, update `GC-A17`, keep `GC-A18` + `AA03` aligned with 2-phase pre-sidecar/web lint, update `GC-A07`/`A09`/`A10`/`I10`/`A30`–`A32`; in `BROKER-CONTRACT.md`, reconcile line `747`, replace Item `20a` (host target only), update Item `21` (`:768–769` for `warmAnalysis` budget + adapter tokens), update `GB-98`/`GB-103`, retire `GB-112`.

### 1D. Qualification List, Pulse Verification & Promoting `0.6.96` — `[IN PROGRESS — CI pin & 0.6.96 version bumped, awaiting commit/pack/acceptance]`

**Authoritative qualification lists:**
- **Pass list:** `docs/GATE-CONTRACT.md` lines `239–259` (`AA01`–`AA21`), plus the non-duplicate build checks below (`L1`, `L3`, `L4`, `L5`, `L7`, `L12`, broker health).
- **Breakage baseline:** `D:\scratch\gate-broker-fix-list-consolidated-2026-11-30.md` + Step 1A–1C above (note: `70bc3a54` and `54bfba0d8` already resolved the earlier crate-publish and `e2e-app` lockfile items).
- **Evidence sheet (`D:\scratch\gate-broker-ssot\plans\2026-11-30-evidence-sheet.md`):** align step numbers to this plan and fill every build row's `"Why it will pass"` cell with file:line proof *before* starting the acceptance run (`NN-23`).

**What a "perfect build pass" requires (Pulse 3-build sequence: `first` → `repeat` → `next commit`):**
1. **Clean baseline first:** run the 3-build qualification on Pulse's **last known-good compiling commit (`origin/main`) first**, *before* Pulse's 11 local uncompiled commits, so any failure is unambiguously a gate/broker defect rather than an uncompiled app error. Then build Pulse's 11 local commits on top of the proven gate.
2. **Stage completion & records:** every build finishes `check → compile → package` with a complete run record (`AA13`).
3. **Class A first & host-target only:** Class A finishes before any broker job (`AA01`), early checks (G28, version-sealed, `early-checks.mjs` without swallowing `smol-toml`) run before compile, and zero Mac/Linux cross-target jobs reach the broker (`L12`).
4. **Workspace grouping & 2-phase early lint:** one broker request per workspace, stage, and feature set, keeping the 2-phase pre-sidecar/web lint split with 100% Phase-1 hit in Phase 2 (`AA03`).
5. **Real caching & `package` reuse:** `repeat` does zero Class A/broker work (`AA06`), a second `--to package` on the same commit does zero work (`L1`), sidecars stage once, `dist/` staging never trips `verifySnapshot`, a forced package failure leaves `compile` standing (`L4`), and `next commit` rebuilds only touched workspaces (`AA07`) with recorded `sccache` hits (`L7`).
6. **Broker health, gaps & coexistence:** `health.json` stays `HEALTHY` (`directory-census` completing, 0 skips), `attestedProbe: true`, consecutive Pulse job gaps ≤ 2 s (`AA05`), no visible windows (`AA12`), no duplicate process or broker command (`AA18`), within time limits (`AA14`), duplicate overlapping Pulse build refuses immediately (`AA11`), different kind on same commit queues at the broker (`L5`), and `0.6.94` still runs cleanly beside `0.6.96` (`L3`).

**Promotion bar (`app-acceptance-run.mjs` — 3 apps together):**
- Pulse solo cannot prove multi-app concurrency (`AA10`) or the 80% CPU/RAM cap under load (`AA15`), and `--to package` proves only the **build pipeline**, not runtime QA (Steps 2–3).
- Pack `0.6.96` as candidate; run `app-acceptance-run.mjs` (`--to package`, concurrent `first` / `repeat` / `next` + probes) across **HeardRight, CodeRight, and Pulse together** so `AA01`–`AA21` + build checks pass under real multi-app load.
- Publish `0.6.96` locally from Dell, promote on Dell, swap launcher.
- **Step 1 Done:** broker is `HEALTHY`, `0.6.96` is promoted, and all 3 apps pass the full build qualification on Dell.

---

## Step 2: Build & Publish `rightkit-control` + `rightkit-qa` (`rightkit` only, via `0.6.96`) — `[NOT STARTED]`

*Runs through the already-promoted `0.6.96` gate — zero `0.6.94` cross-compile deadlock.*

1. **Owner-pass keys:** mint the Dell P-256 signing key inside Windows TPM (`Microsoft Platform Crypto Provider`, verified unelevated/silent on Dell: 582 ms create, 178 ms sign, private export refused) and add a backup public key (Mac Secure Enclave or offline hardware key) to the compiled multi-key list so a TPM reset never locks out previously shipped builds.
2. **`crates/rightkit-control` (1 crate, 2 local-only current-user pipes, zero TCP):**
   - `control-<app>` (always on):
     - **Tier 0 (public same-user):** safe declared product commands + `busy` flag (`health`, `version`, `list_models`, `transcribe_file`); explicitly refuses dictation, delivery, history, pasteboard, and every owner verb.
     - **Tier 1 (peer-signed IPC):** Right Suite app-to-app verbs authenticated via `rightkit-daemon::verify_peer` (Authenticode / Apple Team ID).
   - `control-<app>-owner` (dormant by default; compiled out on Mac until Mac stage):
     - Verbs: eyes (`dom`, `ax`, `screenshot`) and hands (`set_viewport`, `focus`, `move`, `pointer`, `click`, `drag`, `wheel`, `key`, `type`, `wait`, leases) ONLY — zero `eval`, `command`, `invoke`, fixtures, or seeds.
     - Bound with `FILE_FLAG_FIRST_PIPE_INSTANCE` only when launched by `rightkit-qa` with a per-run token and a valid offline P-256 pass verified by 2 zero-RightKit-dependency files (`src/door/pass.rs`, `src/door/bind.rs` calling `ring` directly) against the compiled key list, kernel `HKLM\SOFTWARE\Microsoft\Cryptography\MachineGuid`, process `GetTokenInformation(TokenUser)` SID, app name, and 180-day expiry.
3. **`crates/rightkit-qa`:**
   - Consumes the compile-stage journey binary (`--from-cargo-json`, `--prebuilt-attestation`) and compiles nothing.
   - Verifies installed files match package output SHA-256 and `control-<app>-owner` server PID (`GetNamedPipeServerProcessId` → image SHA-256) equals the installed package binary.
   - Hashes (does not copy) multi-GB immutable files during snapshots; fails fast on dead app; refuses while app is running/busy (agent quits app, runner restarts on candidate/previous package after verified restore); uses a machine lease only for speaker/mic/global input so non-audio apps run QA concurrently.
   - Records step timings, reads/actions per journey unit, and fails any journey unit with zero app calls or zero eyes reads.
4. **Publish & install runner:** push `rightkit` commits to `origin/main` first, then run `publish-local cargo` for `rightkit-control` and `rightkit-qa` (two explicit invocations) through `0.6.96`, plus `rightkit-gate --to tool --unit cargo:rightkit-qa`. Clean up `docs/design/ADR-0005-one-control-service-in-every-app.md` so revision 6 is the single canonical text.

---

## Step 3: Standardize Apps One by One (`HeardRight` → `CodeRight` → `Pulse`) — `[NOT STARTED]`

Each app runs the same isolated 4-step migration — a journey failure in one app never blocks the gate or the other two apps:

1. Pin published `rightkit-control` + `rightkit-qa`.
2. Delete `qa-native`, dev/qualify wiring, fake data (`seed_*`, mocks, fixtures, root/identity overrides), and unapproved Rust/JS/Windows tests.
3. Rewrite `eval`/script journey sites to `rightkit-control` eyes/hands or real product commands; obtain Adrian's typed approval of the app's journey list in that app's chat.
4. Run `rightkit-gate --to package` (1 compile, signed once) → `install-app` → `rightkit-qa` on real data (snapshot + restore) → verify all journeys and QA lines (`L2`, `L6`, `L9`, `L14`, `L23`) pass → enable full `EN1`–`EN7` + `L18` release gating and add the 1-paragraph customer docs note (`control-<app>` local-only + vendor-signed owner pass).

### Per-App Delta
- **3A. HeardRight:** migrate 17 journeys (75 call sites), remove orphan secret-scan records, fix Windows J-016 crash (not only hide window). First full end-to-end proof of the single-build QA pipeline.
- **3B. CodeRight:** migrate 5 journeys (22 call sites), delete mock provider, tag real-provider journeys tier `paid`.
- **3C. Pulse:** migrate 3 call sites, delete `scripts\qa\win-installed` (browser debug port 9333 crawl) and its `PULSE_QA_*` switches. **Leave the 34 Mac Swift files (`PULSE_QA`, `Runtime.isUnderTest`, `PulseHubFixtures`, `ViewShots`, `Demo.swift`) for the Mac stage** so Xcode compiles and verifies credential/sign-in cuts instead of editing them blind on Windows.

---

## Explicitly Deferred (After All 3 Apps Are Green on Dell)

- **Mac stage:** Mac Secure Enclave key, Mac owner door, Mac credential snapshot, Mac Swift `PULSE_QA`/fixture deletion under real Xcode compilation, Mac notary/qualify.
- **Repo/CI housekeeping:** archiving the 119 old GitHub branches + main-only branch ruleset, `rightkit-shared-ci` / `publish-direct` parity check, `legion-ci`, SellRight worktrees/clones, broken SwiftRight HEAD.
- **5 November toolchain plan (`rustright/docs/plans/rustright-toolchain-plan.md`):** P1–P4 (configurable roots, linker comparison, daily Legion regression scan, broker crash/supervision drills).

## Open Before Starting Step 1 Code
- **Step 1 owner (`packages/release` + `rustright`):** assign explicitly (Plan v2 left this as *"Muse — not yet found"*).
- **Pause overlapping edits:** hold uncoordinated commits to `rightkit` from other chats until Step 1 lands and `0.6.96` is promoted.
