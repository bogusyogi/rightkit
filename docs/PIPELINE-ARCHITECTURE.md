# RightKit pipeline architecture

> **Superseded by RK-02 (orthic#36):** `rightkit-gate stage` and `rightkit-gate env-digest --snapshot` were removed with the old gate (the door answers `stage` with exit 2), so the `stage` rows and steps below, and the draft release `rightkit-staging-<commit>` they feed to `publish-app.yml` (retired), describe the old route. The replacement is `right-release publish` (RK-03).

> **Locked 2026-10-28:** [docs/GATE-CONTRACT.md](GATE-CONTRACT.md) is the locked target-state contract; it changes only on Adrian's explicit reopen. This document & its tests describe current architecture/evidence until reconciliation is complete; the contract does not waive existing tests or invariants.
>
> **Step 1C (0.6.96):** the gate door ends at package (`check`, `compile`, `package`). `--to dev|test|qualify|render|release` are refused at the door (`--to qualify|release` still run with `--unit`), and install, QA and release run outside the gate. Text below that names those stages describes the architecture before Step 1C; GATE-CONTRACT.md GC-A07 and its Step 1C amendments govern.

The one path from a commit to a shipped package or app, for every repository that uses RightKit. Changed only by Adrian.
ADR-0001, ADR-0002 and ADR-0003 are decisions under this document: each serves invariants below and none may contradict
them. An invariant without an enforcing test is a gap, listed as one, never claimed as done.
Section 5 names only tests that exist in the tree (path and exact test name); no test checks that automatically at this
revision, because `scripts/ci/pipeline-contract.test.mjs`, which did, was deleted with the unit tests (8811af2d2).

## 1. The pipeline

One door: `rightkit-gate` (`@rightkit/release`). Every check, compile, test, dev build, package, qualification and
release runs through it (`rightkit-gate --to check|compile|package|qualify|release`, `--to dev|test`); everything else is
refused (`right-release` stages without a live door run, the agent hook, the broker's admission). The door picks the
executor: the RustRight broker where one is reachable (Mac, Dell), a refusal on a broker-managed host whose broker is
down, plain cargo on any other host (a cloud container, a CI runner) through the same stages. Class A always runs first.

```
commit
  │
  ① CHECK     seconds · committed files only · no network, compile, install, broker or environment
  │            scripts/preflight.mjs (RightKit) → rightkit-gate check in @rightkit/release (every repo, 0.6.5)
  ▼
  ② BUILD     always local: the Mac and the Dell, warm cache, through the RustRight broker (Linux direct), public or private
  │            compile everything, compile the tests, run the fast unit tests; machine checks of this host
  ▼
  ③ QUALIFY   the exact artifact that ships, on both OSes
  │            public repository  → GitHub (publish.yml), dispatched only after ② is green for that commit
  │            private repository → locally, on the Mac and the Dell
  │            e2e journeys run here, built in the broker and run outside it
  ▼
  ④ RELEASE   upload exactly the qualified bytes; nothing is rebuilt
               RightKit crates and npm packages → registries
               apps → rightkit-gate stage → RightKit publish-app.yml (protected app-publication environment, the only
               holder of R2 / GitHub Releases credentials) → rightkit-gate --to release on the staged sealed bytes
```

Receipts (`<git common dir>/rightkit-gate/receipts/<commit>.json`) bind commit, tree, lockfile digests, gate digest,
toolchain and executor to each stage and to the sealed manifest digest; `--receipt-out` / `--receipt-in` carry them
between hosts and jobs, accepted only for the same commit, tree, lockfiles and gate with the sealed bytes unchanged.

The only difference between a public and a private repository is where ③ runs. Every step reruns ① first: it costs
seconds and proves the rules held for exactly the bytes in hand, so no receipt has to carry that proof between steps.

## 2. The steps

**① Check.** One rule list. Each rule reads the committed files of one commit (for a compile, the commit snapshot:
`--snapshot`) and reports every finding in one run, each with rule, file, reason and fix. A rule that throws is a
FAIL; a question it cannot decide from files is "needs step 2", never a pass. Rules switch on by what the repository
contains: every repository (line endings vs `.gitattributes`, lockfile path versions, file-URL paths); RightKit
(consumer recipes G01, npm surface G02, version copies G03, dispatcher pins G05, consumer locks G08 over every tracked lock, published contents G34, generated docs
G10); apps (release config, `switches.json`, DevTools declaration, relative paths, no secrets or environment at load,
project type vs package root, declared host inputs, ownership fingerprints; 0.6.5). The one place it runs repository
code is RightKit checking itself with its own scripts.

**② Build.** On the Mac and the Dell, every compile goes through the broker (`rustright cargo|rustc|rustdoc`; plain cargo is refused). The
broker owns build slots per host. `cargo test` compiles the tests and runs only fast tests, under the test-run cap; a
Cargo lock wait lends its slots (ADR-0002). Machine checks run here, on each host, because one host cannot vouch for
another: broker attestation, protected trust and elevation, signing identity, notary credentials, host inputs with
their hashes, disk, feature closure (`cargo tree`), live registry freshness.

**③ Qualify.** RightKit crates and packages: `rk-pipeline dispatch` → `publish.yml`: `scans` (① again, then the
class A scans) → pack once → verify the sealed archive on Windows and macOS (Linux where `ci/linux-required.json` says)
→ consumer install → `qualified`. Apps:
`right-release build` on both hosts (signed, sealed) → `right-release qa` (journeys through `rightkit-qa journeys
run`) → admission. `@rightkit/release` also needs the canary: the old and new doctor against every app on both hosts.

**④ Release.** `publish-direct.yml` uploads a green qualification run's own sealed bytes; apps upload with
`right-release upload --release <id> --tier patch|update`. Approvals (recipe hashes, exceptions, `allowIgnored`,
broker enrollment) are reviewed by a person; no tool writes them.

## 3. Owners

| Box | Owner | Where |
|---|---|---|
| ① check, RightKit rules | RightKit | `scripts/preflight.mjs` |
| ① check, app rules; doctor; build, sign, package, QA admission, upload | `@rightkit/release` | `packages/release` (`right-release`, `rightkit-gate`) |
| ② compile slots, test-run cap, lock-wait lending, attestation | RustRight broker | `bogusyogi/rustright` |
| ③ e2e journeys outside the broker | `rightkit-qa` runner | `crates/rightkit-qa` (`journeys run`) |
| RightKit publication loop (check → compile → canary → dispatch → watch) | RightKit | `scripts/ci/rk-pipeline.mjs` |
| ③/④ hosted qualification and upload | RightKit | `.github/workflows/publish.yml`, `publish-direct.yml`, `publish-reviewed.yml` |
| RightKitSwift tag (self-qualifying) | RightKit | `.github/workflows/publish-swift.yml`, `scripts/ci/publish-swift.mjs` |
| Hook installation on the Mac and the Dell | workspace | `tools/setup-workspace.py`, `workspace-doctor` |

## 4. Interfaces

| Command | Step | Contract |
|---|---|---|
| `node scripts/preflight.mjs [--repo <dir>] [--commit <rev> \| --worktree] [--only <rule,...>] [--list] [--print-baseline]` | ① | Exit 0 pass, 1 findings, 2 could not run. Each finding is `FAIL <rule> (<Gnn>): <problem>`, then `     fix: <change>`; last line `preflight: …`. A finding listed in `ci/app-check-baseline.json` prints as `KNOWN <rule>: …` and does not fail; a listed one no longer found fails as `STALE baseline entry …`; `--print-baseline` prints the current identities for a person to paste. Never writes to the repository. |
| *(no git hook)* | — | Commit and push run no gate and no local hook check (`docs/GATE-CONTRACT.md`): RightKit commits no `.githooks`, and `scripts/preflight.mjs` is optional locally and never a push precondition. CI's `plan` job runs it first on every push. |
| `node scripts/ci/rk-pipeline.mjs preflight <unit...>` / `loop` | ①→② | Check of HEAD first; red starts no canary, compile or dispatch. Then `rk-preflight` / `rk-npm-preflight` per unit through the broker; receipts per unit and SHA. |
| `node scripts/ci/rk-pipeline.mjs dispatch <unit...>` | ③ | Only with a green local receipt for HEAD, HEAD on origin; through the digest-pinned `rightkit-dispatch` adapter. |
| `publish.yml` | ①→③ | `guard` → `scans` (preflight first) → `plan` → build lanes → `pack` → `verify` (windows-2025, xcode-27) → `verify-linux` → `qualified`. Every job needs `scans`. |
| `publish-swift.yml` (dispatch from `main`: `gh workflow run publish-swift.yml -f version=X.Y.Z -f commit=<sha>`, dry run by default) | ①→④ | Named P4 exception. `verify` (`xcode-27`, read-only): preflight first, the workflow contract, every guard (trusted context, clean checkout on `origin/main`, VERSION, CHANGELOG, manifest drift, tag absent, approval bound to the tree digest), then `publish-swift.mjs qualify` (`swift build`, `swift test`, generic iOS and watchOS `xcodebuild`). `tag` (`release` environment, `contents: write`) re-verifies, compiles nothing and pushes the one tag. No shared-CI run is required. |
| `ci.yml` (push, pull request) | ① | `plan` runs preflight first; every other job needs `plan`; native jobs run only on a broker dispatch. |
| `right-release doctor [--platform mac\|win] [--gates]` | ①+② | The build's own checks for one app, reported as rows. |
| `right-release build` / `dev` / `qa` / `upload` | ②–④ | Build is upload-free, upload is build-free; upload needs an explicit tier. |
| `rightkit-qa journeys run` | ③ | Builds through the broker, runs outside it; a qualifying run refuses `--build`, `--build-ui`, `--kill-orphans`. |
| `rightkit-gate --to check\|compile\|package\|qualify\|release [--platform mac\|win] [--tier patch\|update] [--receipt-in f] [--receipt-out f]` | ①–④ | Every stage up to the target, in order, class A first; stops at the first failure; clean HEAD only. `package` = `right-release qa --stage source` + `build` (sealed); `qualify` = installed QA of that sealed set; `release` only in the trusted publisher (`GITHUB_ACTIONS=true`, `RIGHTKIT_PUBLISHER=github-environment`). |
| `rightkit-gate --to dev\|test [--commit <rev>] [-- <args>]` | ①+② | Every non-hosted host: class A of the selected commit's snapshot (never `--worktree`), then `right-release dev\|test` run inside that snapshot under a live door run that carries the source split. On Mac and Dell its Cargo calls are carried through the production snapshot carrier (rightkit#1301); there is no checkout route. |
| `rightkit-gate stage --platform mac\|win [--tier patch\|update]` | ③→④ | Needs this host's receipt with package and qualify passed on the unchanged sealed set; uploads it and the receipt to the app's draft release `rightkit-staging-<commit>`; with `--tier`, dispatches `publish-app.yml`. |
| `rightkit-gate install-hook` | all | Installs the agent hook (`.claude/settings.json` → `rightkit-agent-hook`), which denies cargo/tauri/`right-release` builds outside the door on every host. It writes no git hook, and removes the pre-push gate, forwarders and ownership pre-commit hook an earlier release wrote, each only by its own header or marker. |
| `publish-app.yml` | ④ | Dispatch only; one job in `app-publication`; class A on the commit; staged archive unpacked outside the checkout (links and foreign paths refused); `rightkit-gate --to release --receipt-in` per platform. |

## 5. Invariants

Unit tests were removed on 2026-11 (end-to-end tests only; commits 8811af2d2 and c77dfdd23), so most tests this table once named no longer exist. Each row below names only tests that exist in the tree at this revision (path and exact test name), and a row with none is a gap, with the removed tests named in its Gap cell. A listed test shows the part of the invariant it covers; it never certifies the whole row.

| ID | Invariant | Enforced by | Status | Gap |
|---|---|---|---|---|
| P1 | (hard) Nothing compiles, canaries or qualifies before the check passes for exactly those bytes. | `packages/release/app-acceptance-lines.test.mjs` "AA01: the hash the broker signed for the verdict it read is the hash of the verdict the run left; file times are not read"; `packages/release/qualification-verify.test.mjs` "a receipt with no gate evidence bound to this commit's Class A verdict is refused"; `packages/release/guard-verdict.test.mjs` "a failure is never kept: it runs again and refuses again"; `packages/release/early-checks.test.mjs` "the six rules are registered with their tiers; the two sealing refusals cannot be excused by a baseline" | partial | No test now asserts that `ci.yml`'s `plan` job runs preflight first, that `publish.yml`'s `scans` runs it before any tool install, or that the `rk-pipeline` loop checks before any canary, pre-flight or dispatch: `scripts/ci/pipeline-contract.test.mjs`, `scripts/ci/rk-pipeline.test.mjs` and `scripts/ci/rk-release-canary.test.mjs` were deleted (8811af2d2). The broker does not yet refuse a tree that has not passed the check (RustRight: run a pinned check of the request's tree, `--worktree`, cached per tree id), so a direct `rustright cargo` call skips it. Apps: the app rules ship as `rightkit-gate check` / `right-release check`, and `build`, `dev`, `doctor`, `qa`, `upload`, `publish-update`, `github` and the sign commands are meant to refuse to start on a red check, but `packages/release/app-check.test.mjs`, `packages/release/cli/right-release.test.mjs` (c77dfdd23), `packages/ci/render.test.mjs` and `packages/ci/guard-coverage.test.mjs` (8811af2d2) are gone, so none of that is tested; custom workflows declared in the manifest `workflows` block (kinds custom, swift-host, dispatch-matrix, rendered by `workflows.mjs`) need only `private-repo-guard` and build without the check (Legion `linux-audit-artifact.yml`), and the `publish-package-managers` lane installs with lifecycle scripts and syntax-checks the formula before any check; both are open follow-ups. The hook runs only where `core.hooksPath` is set; `tools/setup-workspace.py` in the workspace installs and verifies it. |
| P2 | The check reads committed files only: no network, environment, install, compile or broker. | none | gap | `scripts/preflight.test.mjs` ("P2: preflight on this checkout needs no environment or install and never touches the network"; "P2: --repo checks another repository's committed files, not its working tree") was deleted (8811af2d2). `scripts/preflight.mjs` still implements the rule; nothing tests it. |
| P3 | Every finding in one run, with file and fix; a check that throws is a finding, never a pass and never a crash. | none | gap | `scripts/preflight.test.mjs` "a rule that throws is a FAIL, never a pass" was deleted (8811af2d2). Separately, `right-release doctor` and the build stop at the first problem (37 early exits in `packages/release/release.mjs` before the doctor's rows; `evaluatePrebuildGates` returns at its first finding) and crash on some inputs (HeardRight, Pulse, ScrapeRight canary cells). 0.6.4. |
| P4 | Native compile happens locally first; GitHub compiles natively only when ③ dispatches a commit with a green local receipt. Named exception: `publish-swift.yml`'s `verify` job (RightKitSwift tag) builds and tests the root package on hosted `xcode-27`, read-only (`contents: read`, `actions: read`, no secret, no environment), preflight first, dispatched directly with `gh workflow run` as `publish-reviewed.yml` is; its `tag` job compiles nothing. | `packages/release/ci-compile-admission.test.mjs` "CI identity binds exact repository, workflow, commit, tree and scope"; `packages/release/ci-compile-admission.test.mjs` "CI admission rejects substituted identity and malformed unsigned evidence"; `scripts/ci/ci-dispatch-scope.test.mjs` "CI dispatch requires a proof and carries only the named fixture" | partial | The workflow-shape tests are gone: "P4: ci.yml compiles natively only on a broker dispatch" (`scripts/ci/pipeline-contract.test.mjs`), "default admission refuses direct adapter use before POST when no valid local receipt exists" (`scripts/ci/rightkit-dispatch.test.mjs`) and the `publish-swift.yml` contract test (`scripts/ci/publish-swift.test.mjs`) were deleted (8811af2d2); the exception is therefore untested. |
| P5 | Qualification tests the exact artifact that ships, on both OSes. | `packages/release/qualification-verify.test.mjs` "a receipt of another commit or another tree is refused"; `packages/release/qualification-verify.test.mjs` "a qualification for another tree, or with no unit, is refused"; `scripts/ci/publish-route.test.mjs` "verify records a crate whose test commands ran no test, bound to the commit, tree and sealed archive" | partial | `scripts/ci/publish.test.mjs` "both hosts require strict passing scan proof for exact sealed bytes" was deleted (8811af2d2), so the two-OS requirement has no test. Apps: release QA admission warns and never refuses; the refuse switch is in `@rightkit/release` "Unreleased" (ADR-0001 W4-A), unpublished. Only PostRight's journeys run on the shared runner (pilot). |
| P6 | Only qualified bytes ship; nothing is rebuilt after qualification. | `scripts/ci/upload-gate-package.test.mjs` "the upload refuses the gate package before anything else when no admission record is named"; `packages/release/gate-release-admission.test.mjs` "the archive, the commit, the receipt and the host must be the ones in question"; `scripts/ci/gate-archive-export.test.mjs` "an archive that differs from its manifest line, or a line that could name another file, is refused" | partial | Covers the gate package's archive only. The tests for a green qualification run publishing its own sealed bytes (`scripts/ci/reviewed-candidate.test.mjs`) and for `upload` refusing sealed bytes, commit or receipts that do not bind, or a registry that serves different bytes (`scripts/ci/publish.test.mjs`) were deleted (8811af2d2). Apps: the `right-release upload` sealed-bytes refusals are not tested here. |
| P7 | (hard) No e2e through `cargo test`; tests never hold a broker slot beyond the test-run cap; journeys build in the broker and run outside it. | `packages/release/app-acceptance-lines.test.mjs` "AA08: unit test programs run once; an end-to-end crate's programs are built and not started in a run that stops before qualify"; `packages/release/app-acceptance-lines.test.mjs` "AA09: a QA runner, a test run or nextest as a broker job fails"; `packages/release/gate/gate.test.mjs` "test work stays inside a third of 80% of the machine (3 concurrent apps): programs at once times threads each" | partial | The test-run cap ships off and lists no repository (ADR-0002 D-5/D-8; switch on per repository once its journeys run on the runner). Rule G22 (`e2e-under-cargo-test`, `packages/release/app-check.mjs`, in `COMPILE_TIER_IDS`) refuses a command that runs an end-to-end crate (a non-optional `rightkit-qa` dependency and a driver module) under `cargo test`, `cargo run` or `cargo nextest`; its tests (`packages/release/app-check.test.mjs`, c77dfdd23) and the qualifying-mode refusal test in `crates/rightkit-qa/src/journeys/run.rs` are gone. Its fix, `--no-run` and then `rightkit-qa run-tests`, needs `rightkit-qa` 0.9.1 on the host: crates.io's 0.9.0 (the latest published) has no `run-tests`, and 0.9.1 is not published yet. ADR-0002's Unix suites have not run on the Mac. |
| P8 | One release tool and one config shape for every product: a data config valid against one schema; no app-level release, signing or packaging code. | none | gap | `packages/release/right-suite-contract.test.mjs`, `packages/release/release-config.test.mjs` and `packages/release/template-contract.test.mjs` were deleted (c77dfdd23). Release configs are code: 11 `.mjs` configs compute versions, absolute paths, environment reads and secrets; there is no schema. `desktop-app-template` is the first data config (`right-release.config.json`, M24): from 0.6.6 every command loads a JSON config through `importReleaseConfig` (a `.mjs` still imports until its app moves), and a new app starts as JSON. The published 0.6.4 and 0.6.5 read only the `.mjs` name, so the template's release scripts need 0.6.6, which the template pins (bogusyogi/rightkit#1148). |
| P9 | Copies are derived and drift fails the check; approvals are reviewed by a person; the check never writes. | `scripts/ci/published-manifest.test.mjs` "a published crate whose requirements change at the same version is refused, whether its own manifest or the workspace's changed" | partial | Covers published-requirement drift only. The preflight tests for version-pins, consumer-locks, dispatch-pins, consumer recipes (G01), importClosures (G02) and "it never writes to the checkout" (`scripts/preflight.test.mjs`) were deleted (8811af2d2). No bump command: the version feed, session copy, consumer pins, lock path entries and `INDEX.md` are edited by hand. Broker enrollment (`ci/rk-pipeline.json` `attestation`) is a separate manual commit, not part of installing a broker. Recipe coverage is explicit, not complete: 38 publishable units (26 crates, 12 npm packages) have no reviewed consumer recipe and are listed in `ci/recipe-coverage.json`; publication refuses each until its recipe lands (work item 13). |
| P10 | `@rightkit/release` ships last: only after the canary is green for that exact SHA and version, on both hosts, across every app, and only through the CI publish route: CI-qualified means npm provenance from `publish-direct.yml`, and a local npm publish is never a route. The canary compares the doctor and, per stage, the route the gate takes (`rightkit-gate --to <stage> --route`); compatibility, readiness and coverage are reported separately. | `packages/release/gate-release-admission.test.mjs` "a gate release is admitted when the receipt, the archive, the committed host and every signed claim agree"; `scripts/ci/upload-gate-package.test.mjs` "a record for another archive, version or commit is refused the same way; any other package is not stopped by this check" | partial | Covers the gate package's admission only. The canary tests (`scripts/ci/rk-release-canary.test.mjs` "route probes"; `scripts/ci/rk-npm-preflight.test.mjs`; `scripts/ci/rk-pipeline.test.mjs` "loop: the canary runs before pre-flight for @rightkit/release only"; `packages/release/door-route.test.mjs`) were deleted (8811af2d2, c77dfdd23). The verdict mixes compatibility and readiness (`scripts/ci/rk-release-canary.mjs` `compareCells`: a baseline that cannot run `--gates` turns every candidate gate row into a block; a same-signature fatal is only reported). Coverage is not a separate result. Nothing in the repository refuses a direct npm publish (0.6.10 to 0.6.13 had no provenance): revoking the `npm-rightkit-publish` token, deleting the local publish script and npm trusted publishing bound to `publish-direct.yml` are Adrian's steps (rightkit#1297); OIDC-only `upload.mjs` and RustRight enforcing provenance on the broker pin are follow-ups. |
| P11 | One client name: every compile, status, storage and owns call names `rustright`; the retired `rightkit` alias (rustright#91) appears nowhere outside history, and is refused where it would run. | none | gap | The tests (`packages/release/app-check.test.mjs` P11 cases, `scripts/preflight.test.mjs` "P11: retireAliasText rewrites to rustright and is idempotent", `packages/build-control-policy/src/index.test.mjs`, `crates/rightkit-qa/src/journeys/build_record.rs`) were deleted; the `retired-alias` rule remains in `COMPILE_TIER_IDS`. The published `@rightkit/release` (0.6.2 and 0.6.3, in every app's `node_modules`) still runs `rightkit` itself: progress control, `storage xcode-args`, sidecar staging, the drift check and the gate. Retiring the alias therefore waits for a published release that names `rustright` and every app pinned to it, not only for the source branches; GenRight's release config moves with that bump. The installed broker forwards `rightkit` until then. Generated `AGENTS.md` files keep the old name until the workspace source `docs/agent-rules/workspace.md` is edited and `manage.py sync` runs. |
| P12 | App defects that need only files are refused before any compile (G13–G22: a `platform:` token the QA runner never emits, a `[[test]]` main without `harness = false`, a scenario that skips green, an unknown release provider, updater `keyFile` or Cargo profile, `--skip-checks`, a `qa*` script on `tauri dev`, `allow_in_release_builds` outside tests, no switches inventory, `import Speech` under RightKitSwift (G21), an end-to-end crate run under `cargo test` (G22)); findings that exist today are listed in `ci/app-check-baseline.json` and the list only shrinks: a new finding fails, a listed one that is gone fails as STALE. | none | gap | Every G13–G22 test case (`packages/release/app-check.test.mjs`, c77dfdd23) and the baseline-ratchet case (`scripts/preflight.test.mjs` "ratchet: a listed finding is KNOWN and passes; an unlisted one fails; a listed identity that is gone is STALE and fails", 8811af2d2) were deleted. `packages/release/early-checks.test.mjs` tests the six later early rules (EC-01 to EC-06), not G13–G22. The apps' own baselines are empty until each app's findings are fixed or listed (`--print-baseline`, pasted by a person). The rules ship in the package (`packages/release/app-check.mjs`) and run from `rightkit-gate check`, `right-release check` and in front of every CHECKED command; an app's own `.rightkit/app-check-baseline.json` entries need an issue and a bounded sunset. Apps adopt by pinning 0.6.5 and fixing or listing their findings (coderight 48, postright 12, scraperight 12, sellright 7 at 2026-10-24). |
| P13 | Placement by class, never by consumer count (Adrian, 2026-10-24; supersedes the 2026-10-15 two-consumer rule): a capability is foundation iff its owner is a row of `ownership-mandatory-set.json` for the app's profile, and every app of that profile declares it or lists the row N/A with reason, issue and expiry; every other catalogued capability is an add-on, RightKit-owned from its first consumer; app-specific code is product domain logic and presentation only. Non-product code stays in an app only under a `.rightkit/ownership-exceptions.json` entry with a path or fingerprint (never repo-wide), the RightKit issue that moves it, an expiry of at most 90 days, and a matching approval shipped in `@rightkit/release`; a single-app platform need is a RightKit option plus an app declaration (`devtools-policy.json`). | — | gap | No check or doctor row enforces it yet: the mandatory set is report-only (`ownership-mandatory-set.mjs` behind `--enforce`), exceptions carry no issue, expiry or shipped approval (`ownership.mjs` `validateExceptionEntry`), and the class is not recorded per owner. Work items 0.5 and 0.6 of `bogusyogi/claude` `docs/plans/2026-10-24-foundation-plan.md` (rules G23 foundation-set and G24 exception-ledger, the approval list, the Class column of the generated maps). |

## 6. What an app never does

An app declares; RightKit does. An app has no release, signing, packaging, installer or updater code; no build path that
does not go through the broker; no e2e harness under `cargo test`; no copy of a RightKit version, hash or generated file
written by hand; no environment read, secret or absolute path in its release config; no QA, test, mock or dev-control
code in a release build, behind a flag or otherwise.

## 7. Decisions under this document

| Decision | Serves | Where |
|---|---|---|
| ADR-0001: one RightKit runner for end-to-end proof; build in the broker, run outside it | P5, P7 | `docs/design/ADR-0001-shared-e2e-runner.md` |
| ADR-0002: broker lock-wait lending and per-repository test-run cap | P7 | rustright `origin/main` `dc95191..78ad8c5`; the ADR text is not committed (Dell `D:\scratch\rk-plan`, Mac `~/scratch/rk-dell-handoff/adr-0002`) |
| ADR-0003: release readiness (one definition of releasable, derived copies, enforcement) | P1, P3, P8, P9, P10 | not committed (Mac draft, corrected by Oracle) |
| Scan-gaps report, 2026-10-23 (G01–G13, the 54 later-stage refusals) | P1, P2, P9 | `/Volumes/D/scratch/scan-gaps/astra-report.md` |
| Release-readiness review, 2026-10-24 (app findings) | P3, P8, P10 | `/Volumes/D/scratch/release-readiness-review-2026-10-24.md` |

## 8. Work, in order

Each item closes a gap in section 5; file each as a GitHub issue in its owning repository.

1. Merge the preflight branch to `main` (P1, P2, P9 for RightKit).
2. `right-release doctor` and the build: every finding in one run, never a crash (P3). In 0.6.4.
3. Apps fix their full findings from the release-readiness review; repair the Dell's shared elevation path once (P3, P10).
4. Canary: compatibility, readiness and coverage as separate results (P10); one clean run; publish 0.6.4.
5. RustRight: the broker refuses a compile of a tree that has not passed the check (P1): bogusyogi/rustright#150 (fail
   closed, host-pinned `trustedGate`, RightKit apps outside git refused), waiting for merge.
6. Broker installs carry their own re-enrollment (P9), before any host installs the ADR-0002 broker.
7. Publish `rightkit-qa` 0.8.0 and `rightkit-child-process` 0.5.5; move each app's journeys to the runner; then switch
   the test-run cap on per repository. The check rule that refuses e2e under `cargo test` is done: G22 (P7), in 0.6.6.
8. `rightkit-gate check` with the app rules (0.6.5); data release configs and `desktop-app-template` first (P1, P8): done in
   the template rebuild (rightkit#1089), 0.6.6; the schema and `right-release config export` are not done.
9. `right-release bump` writes every copy (P9).
10. Hooks through `setup-workspace` and `workspace-doctor`, and each repository's cloud-session start (P1, early feedback).
11. Commit ADR-0002 and ADR-0003 next to ADR-0001 so section 7 points into the repository.
12. Land the `rightkit` retirement (P11), in this order: every repository's branch (callers say `rustright`; the alias still
    forwards, so these are safe first); the workspace `docs/agent-rules/workspace.md` edit and `manage.py sync`; a green canary
    and a published `@rightkit/release` whose own commands name `rustright`; every app's pin moved to it (GenRight's stage
    `cmd` with it), verified on the Mac and the Dell; only then rustright's alias removal, a reinstall and re-enrollment
    (`ci/rk-pipeline.json` `attestation`) on both hosts.
13. Write a reviewed consumer recipe for each unit in `ci/recipe-coverage.json` (26 crates, 12 npm packages), each in the
    commit that takes it off the list (G01). A unit about to publish needs its recipe first, whatever the list says.

## 9. Open decisions (Adrian)

1. Split the release hold: publish `rightkit-qa` 0.8.0 and `rightkit-child-process` 0.5.5 ahead of `@rightkit/release`.
2. 0.6.4 scope: keep ADR-0001's QA admission (now in `@rightkit/release` "Unreleased" on `main`) in 0.6.4, or move it
   to 0.6.5. Either way the canary reruns on exactly what publishes.
3. When each repository's test-run cap switches on.

## 10. Install and run (Mac and Dell)

1. RustRight: install per rustright `docs/using-the-broker.md` "Installing and updating", then pin the gate:
   `buildRules.checkAdmission.trustedGate = { "path": "<non-writable dir>/node_modules/@rightkit/release/bin/rightkit-gate.mjs", "sha256": "<shasum -a 256 | Get-FileHash>" }`.
2. Each app: pin `@rightkit/release` (exact version), `pnpm install`, then `pnpm exec rightkit-gate install-hook`.
3. Develop: `pnpm exec rightkit-gate --to dev -- --platform mac` (Dell: `win`); compile and test: `pnpm exec rightkit-gate --to compile`.
4. Release (private apps): qualification and release run through `right-release` (the door has no `--to qualify`; it takes `--to check`, `compile` or `ci`) on the Mac and
   on the Dell with `--platform win`, then `pnpm exec rightkit-gate stage --platform <p> --tier patch|update` on each.
   Public apps qualify on CI.
5. Publisher prerequisites (once, in `bogusyogi/rightkit` settings): environment `app-publication` with required
   reviewers and secrets `APP_REPO_TOKEN` (contents read/write on the app repositories), `CLOUDFLARE_API_TOKEN`,
   `CLOUDFLARE_ACCOUNT_ID`. Hosts hold no publication credential.

## Changing this document

Only Adrian changes an invariant. An ADR that changes one edits section 5 in the same commit, and every row must name an
existing test (path and exact test name), or be a gap.
