# RightKit CI

**RightKit builds locally when the machine is free, and never waits behind app builds** (Adrian, 23 December 2026, OD-35, corrected the same day). When the Mac or the Dell is free, build and test here through `gate`, where the cache is warm. When it is busy with app builds, use the workflows here or a cloud chat that compiles on Linux, whichever is faster. Publishing is local too (section "Publishing").

`rightkit-host-gate`, `rightkit-gate` and `rustright cargo` are retired. Where a later section still names one, it describes the earlier gate; use the commands above.

**Dispatch only.** Under [GC-T25](GATE-CONTRACT.md) a push, merge or pull request starts no workflow, including on `main`. Chrome archive pin recording also requires an explicit dispatch. The interim G17 exception ended on 13 December 2026 ([#2351](https://github.com/bogusyogi/rightkit/issues/2351)).

**Merge order.** `scripts/ci/merge-batch.mjs` requires a green dispatch on the current main tip, review and Class A on the exact proposed head, a green [closure run](#closure) on that head, an up-to-date branch, and no active run or hold. After the squash merge it compares trees and repeats Class A. The gate dispatches `ci.yml` for the new main tip after the local build. With `--wait-main`, merge-batch waits for that exact dispatch. A previous push run cannot qualify a commit.

`publish.yml` qualifies sealed archives;
`publish-direct.yml` uploads every green qualification run's sealed bytes as soon as it completes;
`publish-reviewed.yml` promotes committed, reviewed candidates (locally qualified bytes).
RightKit publishes locally ([Publishing](#publishing)). When Adrian requests a CI publication instead ([GC-T23](GATE-CONTRACT.md)), a gate-dispatched qualification that asks for publication publishes once every required check passes; a CI request without one publishes nothing. No publishing route requires a green `ci` run on any commit (GC-T23a): a publication is judged on the commit it publishes and the route's own checks (inputs, ancestry on main, seals, provenance, admission), and no route depends on push CI. Local qualification and publication stay available under GC-T22.
The public-repository guard rejects private forks.

## `@rightkit/release` tests: unit class and broker class

`packages/release/test-support/suites.json` classes every test file as `unit` or `broker`. `pnpm --dir packages/release run test` (what the gate runs on a Linux runner with no RustRight broker) runs the unit class and passes with no skip. The broker class (`pnpm --dir packages/release run test:broker`) starts the installed RustRight broker and runs only on a Mac, a Dell or a host with `rustright` on PATH; it fails where there is no broker and is never skipped or simulated. **Before `@rightkit/release` is published, both classes must have passed on both native hosts at the commit: the Mac and the Dell (Windows), through the gate and the RustRight broker** (step ② of docs/PIPELINE-ARCHITECTURE.md). Push CI never runs this suite natively, and a Linux runner never sees Windows file-system or PATHEXT behaviour: on 2026-11-01 four Windows-only and one macOS failure first appeared in publish.yml's verify jobs (rightkit#1413). `test:all` runs both classes.

## Layout

| File | Role |
|---|---|
| `.rightgit.json` | repository manifest the build policy and the source rules read: `rust-hybrid` profile, `ci` lane, runners `xcode-27` and `windows-2025` |
| `.github/workflows/ci.yml` | Hand-owned sharded workflow (see "Sharded CI") |
| `.github/workflows/ci-closure.yml` | Dependent closure of a tree about to merge (see "Closure") |
| `.github/actions/rk-setup/action.yml` | Shared job setup: Node, pnpm install, Rust toolchain and per-shard Rust cache |
| `scripts/gate.sh` | Thin caller for the gate (runs the best-effort dependency graphs first) |
| `scripts/ci/gate.mjs` | Selects the units a commit touched (or runs the units a shard job names), runs them, writes the summary |
| `scripts/ci/select.mjs` | Pure selection logic, covered by `scripts/ci/select.test.mjs` |
| `scripts/ci/ci-plan.mjs`, `scripts/ci/shards.mjs` | The `plan` job: per-OS selection cut into jobs; pure logic covered by `scripts/ci/shards.test.mjs` |
| `scripts/ci/ci-summary.mjs`, `scripts/ci/secret-scan.mjs` | The final `summary` verdict and the secret crate scan of the `hygiene` job |
| `ci/shards.json` | Shard sizes & units that always get a job of their own |
| `ci/gate.config.json` | Per-crate feature sets, extra paths, serial runs, host limits |
| `ci/known-red.json` | Units that are red today, per host, each with a reason |
| `.github/workflows/publish.yml` | Manual qualification: pack once, verify sealed archives on both native hosts |
| `.github/workflows/publish-direct.yml` | Upload a green `publish.yml` run's sealed bytes directly (`workflow_run`, no candidate or pin) |
| `.github/workflows/publish-reviewed.yml` | Promote a committed candidate without rebuilding |
| `scripts/ci/publish.mjs` | Qualification planning, packing, verification & receipt-ledger import |
| `scripts/ci/reviewed-candidate.mjs`, `scripts/ci/upload.mjs` | Authenticate candidate provenance, enforce approvals & upload sealed bytes |

## Deterministic scans come first

What is implemented today:

- `packages/release/deterministic-scans.mjs` is the one scan module. Class A scans compile nothing
  and run no repository code; class B scans (clippy, check, doc, tsc, tests, the repository's docs
  generator) start only after class A passes. Content scans run on the exported HEAD. A required
  tool that is missing fails the scan.
- `scripts/preflight.mjs` runs first: as the first step of `ci.yml`'s `plan` job on every run (every
  other job needs `plan`; run it locally on the exact commit before every push too: Adrian requires it, rightkit#2199, and no git hook does it for you), at the start of `rk-pipeline preflight` and `loop` (before any canary, compile or dispatch)
  and as the first step of `publish.yml`'s `scans` job (every other job needs `scans`). It reads only the committed files of HEAD: no network, cargo, pnpm, broker or compile, a few
  seconds on any host. Its rules are the predicates the later stages already refuse with (consumer recipe hashes,
  npm surface & import closures, version copies, dispatcher helper digests, consumer locks, CRLF vs `.gitattributes`,
  file-URL paths, generated docs), run for every unit rather than only the one being published. Two more rules catch what
  only the hosted Windows and macOS runners used to show: `eol-pinned` (G25) refuses a tracked text file whose line ending
  `.gitattributes` leaves to `core.autocrlf` (the repository pins `* text=auto eol=lf` once, so a byte-compared or hashed
  file cannot gain CRLF on a Windows checkout), and `tmpdir-realpath` (G26) refuses a test that passes its temp directory to
  `realpath` yet compares the unresolved path (macOS answers `/private/var/...` for `/var/...`). Each `FAIL` line names
  the file and the change. `node scripts/preflight.mjs --list` lists the rules; `--commit <rev>` checks another commit, `--repo <dir>` another repository and `--worktree` the tree on disk for a developer's own run (it never admits a build).
- Commit and push run no gate and no local hook check (`docs/GATE-CONTRACT.md`; Adrian, 2026-10-28: the gate is
  for building). RightKit commits no git hook, there is no `scripts/local-gate.mjs` and no `rightkit-gate --pre-push`
  (an unknown option, exit 2); CI's `plan` job runs preflight first and Class A runs in the gate's own local run before
  dispatch (G17) and in no hosted job. Native compile, clippy, rustdoc & package tests remain mandatory in publication qualification. The full gate
  `rightkit-gate [--base <ref>]` keeps full class A & B coverage; the local-build record
  (`.rightkit-local-build.json`) grants local build & test, and RightKit publishes locally too (`right-publish`, see Publishing below). Cargo runs only through the gate;
  plain cargo is refused. A deferred scan fails the gate. Each crate is its own
  Cargo workspace with its own `crates/<x>/Cargo.lock`, `Cargo.toml`, `deny.toml` and `.cargo/audit.toml` (rightkit#1285): a change
  to one puts that crate and its path dependents in scope. A change to a root workspace file (toolchain, pnpm lock or workspace)
  puts every crate or package in scope.
- The scans are always on in CI: there is no enable switch and no `deterministicScans` config key.
  A missing tool, a deferred scan or a failed scan fails the job; none of them is ever scan success.
- `publish.yml` job 0, `scans`, runs `scripts/ci/run-deterministic-scans.mjs` (class A only, the
  full requested units & shared qualification inputs, never a diff; every planned class A scan must pass) before `plan` and
  every build lane, with `cargo-deny` 0.20.2 and `cargo-audit` 0.22.2 (SHA-pinned
  `taiki-e/install-action`) and a checksum-verified `actionlint` 1.7.12. It runs on Ubuntu, where
  native crates do not compile, so class B (compile, lint) runs in the native `verify` jobs on their own
  hosts. `verify` and `verify-linux` `needs: scans` and pass `needs.scans.result` to `gate.mjs` as
  `RK_SCANS_JOB_RESULT`; `scans` is not a default gate step and those jobs install no scan tools.
  Selected content includes complete requested package directories, crate consumers, referenced external Rust inputs,
  shared CI/release tooling, workflows & root configuration. All Cargo manifests remain metadata inputs; unrelated
  crate/template/vendor Rust is excluded from formatting. Unresolved external source inputs refuse qualification
  (`scripts/ci/run-deterministic-scans.mjs`, `publicationContent`). The receipt binds registry & requested units.
  It uploads the scan receipt (classes `["A"]`), which `publish-reviewed.yml` verifies against the original run (commit,
  each crate's `crates/<x>/Cargo.lock` digest, tool versions, every scan passed) before any upload.
- `ci.yml` runs no Class A (orthic G17): Class A runs in the gate's own local run before the workflow is dispatched and
  CI is reached only after it, so no hosted job runs the gate's check door. Only
  the shard and closure jobs build the pinned RustRight gate, for their crates, and keep its compiled crates between
  runs, never its pass records (`gate-home/cache`). The `hygiene` job keeps the source identity checks, Cargo.lock and
  rustfmt, the secret scan and the import check. Shard and closure jobs `needs: hygiene`, so they start only after
  it succeeds, and receive its result as `RK_SCANS_JOB_RESULT`; a gate job that did not receive that success runs no
  class B work and fails.
  `scripts/ci/ci-scans-contract.mjs` asserts these rules, and that no job runs Class A, on the parsed `ci.yml` and proves them by mutation.
- Native CI & publication qualification run `cargo doc --no-deps` through `scripts/ci/gate.mjs`
  for configured feature sets, with rustdoc warnings treated as errors. Class B in shard jobs does not
  run through the shared runner (clippy and check command lines are shared, execution is not).
- Class A evidence for class B binds to the input content (`inputDigest` of the changed files), the class A
  scan set and a run that included class A; excluding every class A scan, or a plan with none, needs explicit
  prior evidence. Changed paths are checked lexically and by real path (symlinks). Class A pnpm scans run with
  `--ignore-pnpmfile` and `--ignore-scripts` (flags on `install`, the same settings through the environment for `audit`).
- A scan refuses, and never runs, a changed path that is absolute or escapes the content root, and a
  crate or package directory name that is not a plain name. Class B refuses to run without class A
  passing in the same call or valid prior class A evidence for the same scan set. Parsers load from
  the runner's own package; the docs generator runs only from a trusted checkout, with the exported
  commit passed as data.
- `packages/release/pipeline-receipts.mjs` verifies stage receipts (ADMISSION to PUBLISHED); the
  broker signs them. Nothing in CI or the gate issues or checks them yet.
- `local-publish.mjs` does not use the module yet; it follows once its pin is updated. `feed-legacy` (G27) refuses a staged version whose published predecessor is missing from `legacyNpm`/`legacyCargo` (rightkit#1188 dropped qa-chrome 0.1.11; right-suite-contract only saw it minutes into a native verify). After the dependency install and before any compile, signing or pack, `scripts/ci/exports-import-effects.mjs` imports every exported module of every package in a fresh process and refuses one that does anything at import (publish.yml `scans`, ci.yml `hygiene`); the sealed-byte import check in `verify` found this 27 minutes in (run 40168412670). It fails closed: a wildcard export (`./*`) is expanded against the source tree and every match is probed, a target that is missing and not under `./dist/` is a finding, a wildcard that matches nothing is a finding, and every `dist/` target it leaves to the sealed-byte check is printed as `not checked here` (the isolated simulation of 2026-10-25 found the earlier silent skips, A5.06/A5.07). Each probe child runs under Node's permission model (`--permission --allow-fs-read=*`), so an import that writes a file, starts a child process or a worker fails in the runtime and is a finding even when it prints nothing (A5.07b). A deferred scan is a deferral, not evidence: compile evidence for a push is produced only by CI (public repositories) or by the host broker's admitted compile and its HOST RECEIPT (private apps), and a merge requires one of them (A3.02). `feed-legacy` likewise fails when the feed is missing or unparseable instead of passing with nothing to check (A4.05). It probes an exported copy of `HEAD` (`git archive`), never the working directory, with the checkout's installed dependencies linked in and bound by the lockfile and pnpm's installed-state digest, and records the checkout identity before and after (a HEAD that moves during the probe makes the report unusable); untracked, ignored or locally modified files never reach it. Its `dist/` exports are INCOMPLETE, not green: `--report` writes them (`rightkit.import-effects/1`), the scans job uploads the report, and `publish.mjs verify` refuses to run without it (`RK_IMPORT_EFFECTS_REPORT`) and refuses any unit whose INCOMPLETE export the sealed-tarball import check did not import (`consume.mjs` closure: exact set per package, duplicate or conflicting rows and rows for undeclared build output refused); verify also compares the report's probe digest and Node version with its own trusted copies; without `--report` the probe exits 3. `ci.yml` has no sealed-byte stage, so its hygiene report is kept as an artifact and closed only by a publish run. Prior class A evidence handed to `runScans` (`priorClassA`) must carry the same `checker` as the runner judging it: `@rightkit/release@<version>#<digest of deterministic-scans.mjs + scan-digest.mjs>`, so another version, the same version with changed bytes, a bare version or an unknown identity never unlocks class B. Contract rule (C-1, from the same simulation): class A evidence must carry exactly the required rule set, one row per rule id, and an exact-id exception may cover only a rule id in that set, for one tree id, until its expiry; a skipped row whose id is not in the set is a refusal, never an exception candidate.

### The gate in other repositories (`rightkit-gate`)

`@rightkit/release` ships `rightkit-gate`, the same scan module as the gate above for any repository. It reads the layout from
the repository itself and covers all of it; what it cannot scan it names, never skips quietly.

- **Rust.** Every tracked `Cargo.toml` that is a workspace root, or a standalone package not inside another workspace, is its own Cargo
  workspace, read with its own `cargo metadata --no-deps --locked` through the broker (`rustright cargo` or the managed shim). A manifest below
  a workspace that is not one of its members is tried on its own (an `exclude`d crate is a real workspace); when cargo refuses it there it
  is a fixture or vendored crate, and the run prints it as skipped. A workspace member whose manifest is untracked or ignored, and an untracked
  `Cargo.toml`, are skipped with a note too. A manifest outside every workspace that cargo refuses stops the gate.
- **Names.** There is no root Cargo workspace (rightkit#1285). Each crate is its own workspace at `crates/<x>` with its own
  `Cargo.lock`, `deny.toml`, `.cargo/audit.toml` and target dir `crates/<x>/target`; its unit keeps the plain crate name
  (`rightkit-fs`), and its scan ids stay plain (`clippy:rightkit-fs`). Its scans run with `crates/<x>` as cwd and `-p <crate>`; no
  command runs at the repository root or with `--workspace` across crates. A workspace elsewhere (a fixture or vendored crate, an
  `exclude`d crate) keeps the `<cargoDir>:<crate>` name (`hub/src-tauri:app`), and `ci/gate.config.json` `rust` may key its feature sets
  by that name (wins) or by the plain crate name. The per-workspace scans are `cargo-metadata`, `cargo-deny` and `cargo-audit`.
  Reverse dependents (path dependencies on sibling crates, transitively, read from manifests only), the lock scope of a lock-only change
  and the result-cache keys come from each crate's own `Cargo.lock`; a change to one crate's manifest, lock or source puts that crate and
  its path dependents in scope, and nothing else.
- **npm.** The `pnpm-workspace.yaml` globs over tracked `package.json` files. The root `package.json` is a unit as well when that file is
  absent, has no `packages:` or declares `.`; with a `packages:` list that does not name the root, the root is only the workspace manifest.
  A file inside a Rust unit below the root does not put a root package in scope.
- **Hooks.** RightKit has none: commit and push run no gate and no local hook check (`docs/GATE-CONTRACT.md`), and `@rightkit/release` installs no
  hook. `right-release ownership --staged` stays a manual command.

#### Release evidence for an app

`right-release qualify cargo` qualifies crates for a registry upload (below). A product repository, an app, publishes no crate through it:
the pin's evidence "a release qualified locally on both hosts" is the app's own `right-release` release QA, run on both hosts (the sealed
`right-release qa` source and installed receipts of the release for macOS and Windows, which `right-release qa audit` checks), not crate
qualification.

## What runs

A gate dispatch compares the admitted commit with its parent. The planner refuses an unavailable parent.

- **The hook in a Linux cloud container.** Plain `cargo check`, `test`, `clippy` and `build` pass the one-door agent hook when it runs on Linux with
  `CLAUDE_CODE_REMOTE=true` (Adrian, 9 December 2026, O3: "On Linux, the cloud agents can compile"; SSOT D12, Linux runs direct). Every other
  refusal stands there, and nothing changes on Windows or macOS. Compile into one warm target and stop on a cold rebuild (D15). Class A,
  `ghsa-audit` included, still runs in CI before anything lands or publishes.
- **Rust.** A crate is tested and linted when its directory, a third-party package it compiles, or
  its gate config changed. Crates that path-depend on it, transitively, are compiled with `cargo check --all-targets`.
  Each crate's `Cargo.lock` is refreshed first and `cargo fmt --manifest-path crates/<x>/Cargo.toml --all` is applied; a difference fails the `lock` or
  `fmt` unit and the patch is printed in the log and uploaded as evidence. `Cargo.lock.patch` covers every changed `crates/*/Cargo.lock`.
- **npm.** A changed package & its dependents are tested after selected packages’ workspace
  dependency closure builds in dependency order.
- **Swift.** `swift/RightKitSwift` (including the `rightkit-cloudkit-helper` executable product, empty off macOS) builds and tests on the macOS
  runner when its directory changed. The repository-root `Package.swift` (the manifest apps resolve by
  URL and tag) is checked with `swift package describe --type json`, which validates every target path
  without compiling; `scripts/swift-root-manifest.test.mjs` guards it against drift from
  `swift/RightKitSwift/Package.swift`.
- **Root suites.** `ownership-approval`, `characterization`, `infrastructure`, `swift/contracts`
  and `scripts` run when their directory changed.

Not covered yet: `swift/ios-app-template`, `spikes`. `desktop-app-template` is no fixture any more (rightkit#906): it is its own locked Cargo workspace with its own `deny.toml` and `.cargo/audit.toml`, which `rightkit-gate` discovers and scans like an app; this runner-side gate does not build it.

## Sharded CI

Changes to the CI planner, selector or dependent evidence logic select `rightkit-chat-bridge`
and its Rust dependents plus an `@rightkit/ci` package smoke test. These exercise native tests,
dependent checks and package evidence on both hosts. Mixed changes retain every other affected
unit. The reviewed scanner upgrade (#2336), restoration (#2349) dispatch-only migration (#2351) and native cleanup budget (#2366) require exact before and after Git blobs. They also select the release package and dependents of both tooling packages.

For the exact reviewed change to `shards.mjs` in #2350, the Rust test crate is
`rightkit-agent-engine-core`. Its three dependents reproduce the eight checks from #2337
and exercise the split on both hosts. When #2366 accompanies this change, both pairs
of Git blobs must match. The CI and release packages and their dependents also run.
All units selected by other changes still run. Other global inputs still stop planning.

A `pnpm-lock.yaml` change is not a global input when it can be traced: the planner reads the lock at both ends
(`changedPnpmImporters` in `scripts/ci/select.mjs`) and selects each package whose importer entry, or any locked package
it reaches, changed, then their dependents. A change to the lock's configDependencies document (pnpm itself), or to an
importer that is no package unit (the root, a consumer fixture), still stops planning, as do `package.json` and
`pnpm-workspace.yaml`.

Static validation and native shard and closure jobs run together in one dispatch.
Both `ci.yml` & `publish.yml` require `request_id` & full `expected_sha`; first guard checks ID syntax
& SHA equality before planning or native work. Run names carry request correlation. These inputs
are correlation & commit binding, not signed authority; repository access remains unchanged.
Android compilation is dispatch-only with identical correlation checks; broker adapter allowlisting
for Android remains pending. Sources: `.github/workflows/ci.yml:4`, `publish.yml:4`, `android.yml:5`.

**A gate start** (orthic#36 item 138; [GC-T25](GATE-CONTRACT.md)). The RustRight gate starts `ci.yml` with `request_id`,
`expected_sha` and `expected_tree` and nothing else (`rightkit-gate --to ci` or `--to ci-only`, `gate.json` names `ci.yml` on `main`). A
dispatch with `expected_tree` and none of `units`, `units_file`, `all_units_exception` is a gate start:
- the guard checks the three inputs' shape; `plan` stops, before preflight, unless the checkout is `expected_sha` and its
  tree is `expected_tree` (`ci-plan.mjs` checks the same again, and once more in hygiene's admission step);
- it verifies the units changed between the commit and its parent, never every
  unit; it proves no baseline, so the `mark-green` jobs stay skipped;
- hygiene runs Cargo.lock, rustfmt and the secret scan, before any native job (Class A ran in the gate's local run before the dispatch); it needs no compile proof
  and no claim, and trusts nothing it was sent beyond the commit and the tree;
- its jobs' limits add up to 60 minutes along its critical path (G16): the guard 1, `plan` 4, hygiene 24, shards
  26, `summary` 5 (`scripts/ci/ci-gate-start.test.mjs` holds the sum, and that every job has a limit of its
  own). No `ci.yml` job carries a limit above 60 either way. These limits bound what runs along that chain; they do not
  bound the whole run. Time waiting for a runner is outside every limit, and the 26 is per job of a matrix, so a matrix
  must end inside one wave: `ci-plan.mjs` refuses a gate start at `plan` when a matrix is planned with more jobs than its
  own `max-parallel` in `ci.yml` or `ci-closure.yml` (`closure-macos` allows 3 at once; the planner cuts the closure to
  it, so it is never run in waves of 26; `ci/shards.json` still allows up to 4). Each matrix is held to its own
  `max-parallel` only. A gate start's plan prints one line that restates the limits (`G16 estimate (job limits; queue
  time not counted)`); it adds up job limits and is no measure of the whole run.
- [#2366](https://github.com/bogusyogi/rightkit/issues/2366) moves six minutes from hygiene to native jobs.
  Across 24 completed runs sampled on 13 December, hygiene took at most 157 seconds. The longest measured overhead across 201 successful
  [native jobs](https://github.com/bogusyogi/rightkit/actions/runs/49143581209/job/151174747846) was 312 seconds,
  including 191 seconds of cache cleanup. Rounding up gives six minutes for setup and cleanup around the unchanged
  20-minute work budget. A cancelled job still fails qualification.
- Across every workflow, `scripts/ci/workflow-job-limits.test.mjs` holds that each job has a `timeout-minutes` and that no
  arm is above 60, except a named list that may only shrink: `publish-app` and `reviewed-registry-readback` (90 each, no
  run measured yet, so not lowered) and `publish-relay` (180; it waits for crates.io and compiles nothing).

A selector requests the retired fixture route and is refused. The three gate inputs bind the request to a commit and tree. Anyone with dispatch access can supply these strings. They do not prove a local build. The gate follows its own request ID.

`ci.yml` runs independent jobs:

| Job | Runs on | What it does |
|---|---|---|
| `private-repo-guard` | Linux | Refuses a private repository |
| `plan` | Linux | `scripts/ci/ci-plan.mjs`: asks `gate.mjs --plan --host <os>` what Windows and macOS each have to verify (each OS against its own last-green marker), then cuts that into the jobs below |
| `shards-windows`, `shards-macos` | one job per shard | `gate.mjs --select "<tokens>" --steps test`: clippy, feature checks & rustdoc before selected crate tests; failed preflight skips that unit’s tests & consumers while independent units continue; npm package tests; root suites; each Swift package. `fail-fast: false`, so one red shard never hides another |
| `hygiene` | Linux | Required `--steps lock,fmt` for selected crates & shared secret scan of selected crate/package sources; installs frozen release dependency closure with lifecycle scripts disabled |
| `ownership` | Linux | Independent required ownership validation; advisory dependency graphs follow without delaying native qualification |
| `mark-green-windows`, `mark-green-macos` | Linux | Dispatch only: advance that OS's compilation baseline when guard, plan, hygiene & exact host command proof pass; overall ownership remains required independently |
| `summary` | Linux | Required check: proves the static jobs passed and requires the planned native reports of the dispatch |

### Closure

`ci.yml` compiles no dependent: a green `ci.yml` run says nothing about crates that depend on a changed one.
`ci-closure.yml` does, in `closure-windows` (up to 4 jobs) and `closure-macos` (up to 3), after its own guard, `plan`
and `hygiene`, with its own `summary`. `--steps closure` compiles each dependent with default features and its configured
feature sets; jobs are balanced by Cargo check count (`closureTargetWeight`). Its job limits are `ci.yml`'s (G16).
The reason: closure jobs started by every check run held the hosted places a release job waited for.

Start it for a merge to main only, never for a check branch: once, on the final tree, after `ci.yml`'s shards passed.
It diffs from where the branch left main, so every commit of the branch counts.

```bash
gh workflow run ci-closure.yml --ref <branch> -f request_id=closure-<id> \
  -f expected_sha="$(git rev-parse HEAD)" -f expected_tree="$(git rev-parse 'HEAD^{tree}')"
```

`merge-batch.mjs` refuses the merge unless the newest `ci-closure.yml` dispatch on the exact head is completed and green;
the head contains main's tip, so its tree is the merged tree. Not enforced: a merge made without `merge-batch.mjs` (the
GitHub button or API) and publication admission, which reads `ci.yml` only. GitHub starts a dispatch only for a workflow
file that exists on `main`, so the change that first adds this file cannot run it.

How units are cut: a crate is never split, so all of its feature rows share one job and one target directory. Crates are packed
into groups of about 12 build commands (`rustWeight` in `shards.mjs`: test rows, doubled for a serial rerun, plus clippy, rustdoc &
feature-check rows); a crate that weighs that much alone runs alone. A crate with measured minutes in `ci/shards.json` (`rustMinutes`) is packed by those instead. Groups are computed from every crate that applies on the OS,
never from the selection, so a crate always lands in the same job and the same Rust cache key (`rk-<runner>-rust-<anchor crate>`).
npm packages are grouped six to a job; each job builds only its packages' workspace dependency closure. The root suites and the
Swift root-manifest check share the `root` job. `ci/shards.json` can change the sizes (`rustTargetWeight`, `npmTargetWeight`,
`closureChunkSize`, `closureMaxJobs`) or pin units to their own job (`solo`).

Rust cache paths follow Cargo workspace roots: root members share `. -> target`; a standalone crate with its own workspace uses
`crates/<name> -> target`. Each workspace is named once per job. Closure cache keys include the sorted crate names, check feature sets and consumer rows. Changing the contents of a job invalidates its previous exact hit. Cache restoration does not establish compile evidence.
The gate's own build store (`rk-gate-<OS>-<gate>-<toolchain>-<job cache key>-<commit>-<attempt>`) is separate: the gate compiles every
crate into one folder, so a Rust job with no store of its own restores the newest store of any Rust job on the same OS, from its own
branch first and then from `main`. GitHub lets a branch read only its own entries and `main`'s, so a run on `main` is what fills the
cache for every branch. A failed or timed-out job saves its store too. Pass records are never stored, so a restored store can only
save compile time. A closure job
runs plain `cargo check`, which compiles into the repository's `target/`; `rk-setup` caches that folder (`. -> target`), and the job takes
no other job's gate store. The repository's limit is 10 GB; GitHub removes the entries unused the longest first.

`rk-setup` saves no Rust cache from a job that failed or was stopped (`cache-on-failure: false`, orthic#36 item 137):
`rust-cache` never saves again on an exact key hit, so a partial `target` saved once is what every later run with that
key restores. Item 137 is not closed by that. The seeding step of `publish.yml` still saves a
seeding run's cache when the run fails (`cache-on-failure` follows `seed_rust_cache`, by the seeding route's design),
so a failed seed can still leave a partial `target` on an exact key; whether that changes is that workflow's own item.
`scripts/ci/rk-setup-cache.test.mjs` holds the list to these three steps.

The scoped decimal fixture admission for `rust:rightkit-decimal` (a signed compile proof and an exact dispatch claim) is
retired: `ci-plan.mjs --verify-admission` refuses every dispatch except a gate start, and `ci.yml` has no `compile_proof`
input. Class A runs in the gate's own local run before the dispatch (G17); the hosted job verifies only the commit and the
tree. This CI run validates source and does not qualify a sealed publication artifact.

Concurrency: Windows matrices cap shard jobs at 12 & closure jobs at 4; macOS caps them at 5 & 3.
GitHub admits jobs under account-wide runner limits; these caps do not reserve capacity for other workflows.

Gate dispatches use the commit's parent directly. They neither resolve a historical push baseline nor mark partial coverage as an all-unit pass.
The aggregate check is `summary`; branch protection must select it when replacing former per-OS `ci` checks.
Summary requires every prerequisite, accepts matrix skips only for an explicit zero plan count, & checks every planned
shard report against commit, host, selection & steps. Plan freezes every required command; reports must contain
exact successful command coverage, complete result fields & consistent aggregate rows. Empty, failed or incomplete
proof fails. Shard artifacts overwrite their own prior attempt, so retrying failed jobs preserves exact coverage. Each host marker advances only from its
proved aggregate output, even when opposite host fails.

Preview what a shard would run: `node scripts/ci/gate.mjs --plan --select "rust:rightkit-fs"`. Compiling and testing still
happen only in Actions. Tokens: `rust:<crate>`, `rust-check:<crate>`, `npm:<dir>`, `root:<suite id>`, `swift:<package id>`; steps:
`lock`, `fmt`, `test`, `closure`.

## Reading a run

Each job writes a table to its job summary and uploads `qa-evidence-<runner>-<job id>` (`qa-evidence-hygiene-<attempt>` for the hygiene job):
`summary.md`, `summary.json`, one log per unit, and `fmt.patch` or `Cargo.lock.patch` (covering each changed `crates/*/Cargo.lock`) when produced.

```bash
gh run list --workflow ci.yml --limit 5
```

```bash
gh run download <run-id> --dir /tmp/rightkit-ci
```

## Known red

A unit in `ci/known-red.json` still runs & retains its label in gate output. Aggregate shard proof
rejects failed commands, including labelled failures, before advancing last-green markers. An entry
records a defect; a crate or package with an entry on either host cannot publish. When it passes,
gate report names it under "Now green" for removal in next commit.

## The compile loop

Standard way to fix a RightKit crate until it compiles and its tests pass (Adrian, 30 December 2026: "i need this to be standard operating
process for rk"). The author of the crate runs it; nobody waits for the Mac, the Dell or another chat.

1. Push your branch, then start the loop on that commit, with every crate you changed in one run:

   ```bash
   gh workflow run crate-loop.yml -R bogusyogi/rightkit --ref main -f commit=<full sha> -f system=linux -f crates="rightkit-a rightkit-b" -f lane=<your branch>
   ```

   Give `lane` every time, and make it the branch you pushed the commit to. When you push a fix and start again, the run of the later
   commit replaces the run of the earlier one on that system if it is still going, and that run ends as cancelled. Which run is newer
   is read from the commits, not from which was started first: a run of an earlier commit started late steps aside. Either happens
   only when the later run builds every crate the earlier one builds; a run of fewer crates leaves the wider one going. A lane that is
   not a branch holding the commit is refused. Without `lane` nothing is replaced. A SHA the repository does not have is refused in
   the first seconds, before anything is replaced.

2. Read the errors with `gh run view <id> -R bogusyogi/rightkit --log-failed`, fix all of them, push, start again.

   A macOS job that ends as cancelled after 15 minutes with no step run is not your commit: GitHub had no runner for it ("The job was
   not acquired by Runner of type hosted"). `lost-runner.yml` starts such a run again by itself, once, when nothing else in it failed:
   the run shows a second attempt, so watch it again. If the second attempt loses its runner too, the failure stands; start it again by hand.

All the crates are taken together: tests are built, clippy runs with warnings as errors, the test programs run side by side, then
the examples in the docs. One crate's error does not hide another's. The build is kept, also after a failure, and the next run on that
system compiles only what changed. A broken file never passes on an old build: only files whose crate finished count as built.
The parts run on machines of their own at the same time: on Windows two halves of the tests, clippy and the examples; on Linux the tests,
and clippy with the examples. Each list of crates keeps its own build, so name the same crates in every round.
Measured on 30 December 2026 with the 34 crates of the CodeRight split, all green: Windows 5 minutes 14 after a change in one crate and
9 minutes 9 after a change in four that most others use; Linux, still on one machine, 9 minutes 53 for the second. From nothing at all, after a
new toolchain, Windows took 14 minutes 37 and Linux 9 minutes 30.

- Never loop with `measure-build.yml`. It is the stopwatch: always cold, one machine per crate, and 34 crates build the same
  outside libraries 34 times.
- Name only the crates you changed. GitHub runs about 20 machines at once for the whole account.
- Fix the crate the others depend on first; a crate whose dependency does not compile fails with the dependency's error.
- Cancel your own run when you push a newer commit: `gh run cancel <id> -R bogusyogi/rightkit`.
- Linux compiles no Windows or macOS code. If you moved or changed code under `cfg(windows)` or `cfg(target_os = "macos")`, also run the
  loop with `system=windows` or `system=macos` for that crate and the crates that use it, before you report it green: on 30 December 2026
  a split that passed on Linux did not compile on Windows. Skip those systems for a crate without such code.
- A green loop shows that the crate compiles and its tests pass. It is no Gate pass and no publish check: the merger runs `gate` once on
  the finished batch.

## Working method

1. Edit locally. Fix crates with the compile loop above; package test suites, installs & the build before publish run locally through the gate.
2. Preview selection with `node scripts/ci/gate.mjs --plan --base <sha>`.
3. Run preflight on the exact commit, push your branch and merge its pull request. Start the compile loop whenever you need it; dispatch `ci.yml` only when Adrian requests it; independent requests use separate concurrency groups.
4. Apply `fmt.patch` and `Cargo.lock.patch` (each changed `crates/*/Cargo.lock`) from the evidence with `git apply`, then commit.

## Two hosts, one owner

- `main` is protected: every change lands by pull request from its own branch (K18).
- Each dispatched native CI run qualifies its exact commit on both native runners. Report the commit & observed result.
- Green CI proves hosted qualification. Installed-build verification separately names installed commit.

## Publishing

### New names go out first

Owner's rule, 30 December 2026 (OD-52): "We are not going to wait for the crates to be ready to then start queuing the
publish. If it is a new name, it starts getting published as soon as it comes to you in whatever shape or size or form."

crates.io gives one account a new slot for a crate name every 10 minutes, and unused slots add up to a few: on
30 December four names went out within 33 seconds after two hours without one. In a steady queue it is one per 10 minutes. A new version of a crate that is already there
does not wait. On 30 December 46 new names held up a finished batch for most of a day.

1. Whoever adds a crate sends its name and commit to the RightKit merger the same day, before the crate is finished. A split
   sends all its new names at once.
2. The merger puts the name in the queue at once and publishes it as `0.0.1`, one every 10 minutes, all day, next to
   other work. It does not wait for the batch, for the crate's users, for the second machine or for a finished API.
3. The only check is whether the name is new. "It doesn't need to be green, it doesn't need to pass tests, it doesn't need
   to be anything." No test, no Gate pass, no review: `right-publish claim --commit SHA rightkit-NAME...`, from any pushed
   branch. The claim holds the crate's code without its dependencies, so nothing has to be live first.
4. The first release that others use is `0.1.0` and goes out like every update, with the usual checks on both machines.
   Nothing depends on a `0.0.x`.

Two limits, because a version can never be taken back:

- Publish the crate's real code, however small or unfinished. crates.io forbids a name held with nothing behind it and may
  remove it. The README says "early, in development".
- No secrets, no private names, and no detail of a security fault that is not fixed yet.

npm has no such limit; a new npm package goes out with its batch.

After a publish, refresh the record of what the registries serve and commit it: `node scripts/refresh-registry-record.mjs`
(`--check` reports drift without writing). It sets `registry` in `ci/published-versions.json` and its byte copy
from npm and crates.io; the record had been edited by hand and had fallen behind (it said `@rightkit/release` 0.6.104 at 0.6.118).

**Publishing route (Adrian, 2026-11-03, rightkit#1471; either host since 2026-11-10, rightkit#1559; confirmed 2026-12-18): local, from the Mac or the Dell with that host's warm cache, no CI.** `right-publish npm --commit <sha> @rightkit/<name>`, run from the repository root (the Go tool in `right-publish/`; the Node `right-release publish-local` was retired on 2026-12-28, 6e5a7bda97, and refuses), publishes a pushed commit's package after the gate's Class A passes on that commit, with npm
provenance off (rightkit#1472): on the Mac with the Keychain token `npm-rightkit-publish`, on the Dell (gate 0.6.80 or later,
rightkit#1714) with the account's own npm sign-in. Crates publish locally with `right-publish crates --commit <sha> rightkit-<name>` on either host (`--check` publishes nothing); it reads the gate's stored build itself and takes no report file. The gate must have
stored a passing build of that crate, named, at that commit; the commit may be older than the tip of `main`. CI publishes
only for a Linux-container origin (Adrian, 2026-11-25). The gate package `@rightkit/release` is published as the exact archive its
acceptance run admitted (`publish-local npm --archive`, GATE-CONTRACT NN31). Credentials, steps and who does what:
`docs/PUBLISHING-CREDENTIALS.md`.

**CI, only when Adrian asks for it: check first, then publish what was checked.** Two workflows do both; neither waits for a
green ci run (GC-T23b). A check runs from any branch and holds no key. A publication runs from `main` only, and only with a passed
check of the same code by the same scripts on every system the package is written for.
1. Check: `node scripts/ci/start-checks.mjs <linux|macos|windows> <commit> <width> [crate...]` and
   `node scripts/ci/start-checks.mjs npm <commit> [@rightkit/name...]`. Without names it takes every package whose version is not live.
   `node scripts/ci/check-systems.mjs --why <crate>` says which systems a crate needs and why.
   Small crates share a machine, each as a step with its own result; `--solo` gives every crate its own machine; it is
   needed with `--ref` on a branch whose publish-crate-owner.yml has no `batch` input, as GitHub refuses an input it does not know.
   Wait with `node scripts/ci/watch-checks.mjs <run id>...`: it stops at once and prints a FLAG line when a job works over 10 minutes.
2. List the passed runs, and the names that still lack one: `node scripts/ci/start-checks.mjs --runs <commit>`.
3. Publish crates: `gh workflow run publish-crate-owner.yml --repo bogusyogi/rightkit --ref main -f crates="<name> <name>"
   -f commit=<sha> -f proof_runs="<run> <run>"`, dependencies first. The plan proves every crate before the first upload and names
   those without proof. The publishing job tests nothing again: it packs once, compiles the packed file against the registry on each
   Linux feature row, uploads it and reads the version back from the registry. The same line continues a run that stopped.
4. Publish npm packages: `node scripts/ci/publish-npm-batch.mjs`, one after another, in the order they need each other.
5. Build what the registries now hold: `check-live-consumer.yml`. `measure-build.yml` times a build and publishes nothing.

`publish.yml` needs a qualification receipt that no command writes for a hosted run any more, so the two routes described further
down publish nothing today. They are kept as history.

Two CI routes, one uploader (`scripts/ci/upload.mjs`):

- **GitHub qualification publishes directly** (Adrian, 2026-10-22: "As soon as the qualification passes on GitHub, GitHub can
  directly push it to npm and crates"). One dispatch of `publish.yml` from `main` of public `bogusyogi/rightkit`; when that run
  completes green, `publish-direct.yml` (`workflow_run`) uploads the run's own sealed bytes. No candidate, no approval commit,
  no second dispatch. The uploader (`reviewed-candidate.mjs run-qualified`) re-checks the run through the API (dispatch of
  `publish.yml` on `main`, `guard`/`plan`/`pack`/`qualified` and both native `verify` jobs successful in the completed attempt,
  `verify-linux` exactly when `ci/linux-required.json` requires it), downloads `publish-packed` and the verify receipts from
  that run's artifact listing, re-hashes them, reads registry, units and allowsets from the sealed manifest and receipts, and
  publishes exactly those bytes with the run URL recorded as the review reference. Its checkout is the qualified commit.
  Runtime-proof owners (`RUNTIME_PROOF_WORKLOADS` in `scripts/ci/upload.mjs`: logs, job-queue, qa, daemon, tauri-shell)
  publish on this route too (Adrian 2026-10-22: "those can have exceptions"); `publish.yml` carries no runtime workload, so
  their resource budgets are a separate, non-blocking report (local-runtime or `qualify-runtime.yml`), named in the
  publication receipt's candidate as `runtimeBudgetUnproven`.
  Hosted qualification enters through RustRight broker `rightkit-dispatch` for `publish.yml`; local warm-cache
  feedback runs separately. `--with-ci` is retired & refuses before effects. A green hosted run publishes its own
  sealed bytes directly; a local candidate cannot replace bytes of an already published version.
- **Local qualification promotes reviewed candidates** (superseded: RightKit qualification is CI; see "Local qualification", below: both native hosts through the
  RustRight broker, an approval commit, then `publish-reviewed.yml`). This is the route for bytes GitHub did not qualify
  and for every runtime-proof owner.

Superseded by rightkit#1471 (local publish is the route now). Before that: a local `npm publish` of RightKit's own packages was never a route (rightkit#1297): `@rightkit/release` 0.6.10 to 0.6.13 were direct publishes with no npm provenance, skipped the loop's pre-flight receipt check and shipped a gate route nobody ran. The only publish is `publish-direct.yml` through the uploader's `--provenance` upload; a version without registry provenance is not CI-qualified and must not be pinned as a host broker's trusted entry (`admission.trustedEntry`, BR30); the current trusted-entry pins (the installed 0.6.13 on each host) are pending the 0.6.14 pin. The rule is about that pin only: an app or template that depends on the latest published `@rightkit/release` (0.6.13 today) is a registry-version question, not a trust one. The provenance definition is pending in RustRight's BR30 (BROKER-CONTRACT.md says only "published, CI-qualified" today); GATE-CONTRACT.md §1 is RightKit's side of it.

Dispatch `publish.yml` only through `rk-pipeline dispatch` on a broker-managed host (the door has no `--to release` or `--unit`; it takes `--to check`, `compile` or `ci`, and packaging and publication run through `right-release`). The unit's qualification receipt
writes the unit's qualification receipt (`<bundle>/qualification.json`, schema `rightkit.unit-qualification/1`: commit, tree,
unit, the local check/compile/package/qualify stages all ok, one artifact sha256) and hands it to `rk-pipeline dispatch
--qualification`, which the broker's `rightkit-dispatch` adapter re-reads and forwards as the `qualification` input with the
registry, unit, request ID and admitted full SHA (`admission: broker`). Hosted self-admission (`admission: hosted`, the
`publish-admission.mjs dispatch` cloud entry) is retired: it admitted on class A alone, without the local compile and qualify.
Guard rejects a mismatched commit, a dispatch without a request ID or without a qualification, before scans.
Admission is established in the run: the scans job ends with `publish-admission.mjs admit`, which runs
the full `rightkit-gate check --commit <sha>` (app rules, class A, RightKit's own rules; exit 0 with its pass lines), then requires
exact-commit CI evidence for the dispatched commit (`verifyCiEvidence`, read with the run's read-only `GITHUB_TOKEN`: a completed,
successful `ci.yml` run, event `workflow_dispatch` on main, `head_sha` the commit, started by the gate, so its run name is
`rightkit-shared-ci <request_id>` and its `plan` job passed the gate-start step that held the checkout to `expected_sha` and
`expected_tree`; every job success or skipped; the run and job part is `checkGateRunJobs`, shared with `merge-batch.mjs`; the gate
dispatches that run after preflight and, for `--to ci`, a local compile pass, GC-T25). Signed broker receipts are no longer verified here (GC-A27;
RK-03); the qualification's archive digests are still bound to the sealed archive by `publish-admission.mjs bind`. Then it requires
each unit's committed version, absent from its registry, and only allowsets the committed exception policy grants. A broker
request ID is correlation only: this run cannot verify the broker, so an invented one grants nothing. The receipt is the
`publish-admission-<attempt>` artifact; publish-direct refuses an upload whose receipt does not bind this run, attempt, commit,
units, sealed versions, verify allowsets and a passed gate. Deciding who may dispatch at all (any repository writer today) is
a repository setting, not this file's.

`units` is a space-separated, dependency-first list; one registry per qualification run.
Native publication checks cover exactly those units & their configured standalone consumers; reverse workspace
dependents remain ordinary CI obligations (`scripts/ci/select.mjs`, `selectUnits`).
`publish.yml` has no `dry_run` dispatch input & never uploads to a registry. It packs once,
then Windows (`windows-2025`) & macOS (`xcode-27`) verify those sealed archives.
A crate packs with a verifying `cargo package --locked` (it compiles the crate on the packing host), except a crate whose
`ci/gate.config.json` `platforms` leave the packing host's OS out (`rightkit-tts-qwen-sys`: darwin and win32 only, so the Linux
pack of a direct qualification cannot build it): that crate packs with `cargo package --locked --no-verify`
on that host. The archive is the same bytes and is still sealed; its compile and consumer build are proven on the hosts it is
scoped to, by `publish.yml`'s native `verify` jobs, which build the sealed archive as a consumer would. One definition,
`cargoPackageArgs` (`packages/release/local-publish.mjs`, using `crateRunsOn`), serves the gate's package stage, the hosted pack
and the receipts that check the recorded command. A crate with no `platforms`, or one that names the packing host, keeps the verifying pack.
Its per-run concurrency group permits independent qualifications concurrently; `publish-direct.yml` uploads
serially in the `publish` concurrency group, so dependency-ordered dispatches publish in order.

**RightKitSwift tags** are made on the Mac: `right-publish swift publish --commit <sha>` makes a checkout of its own at that commit, runs every guard, preflight, the same builds and tests as the workflow, every guard again, and pushes the tag (OD-53: GitHub had no Mac for the run twice in one evening, and no decision of the owner had made it the only way). GitHub can do it too, with `publish-swift.yml`, dispatched directly (`gh workflow run publish-swift.yml -f version=X.Y.Z -f commit=<sha>`; `dry_run` defaults to true) as `publish-reviewed.yml` is. It qualifies itself and needs no shared-CI run. Its `verify` job (hosted `xcode-27`, `contents: read` and `actions: read` only, no secret, no environment) runs `node scripts/preflight.mjs --commit "$GITHUB_SHA"` first, then the workflow contract, then every guard in `right-publish swift verify`, built from that commit (trusted context, clean checkout on `origin/main`, VERSION, CHANGELOG, manifest drift, tag absent, reviewer approval bound to the tree digest of `Package.swift` and `swift/RightKitSwift`), then the build and tests (`swift build`, `swift test` and the generic iOS and watchOS `xcodebuild` builds of the root package). The `tag` job (`release` environment, `contents: write`) builds only `right-publish`, which re-verifies and pushes the one tag. This is the named Swift exception to P4 in `docs/PIPELINE-ARCHITECTURE.md`.

The rest of this section is the reviewed route. After R8 Astra signoff on exact diff, commit both approval layers in `ci/approved-artifacts.json` (schema 2):

- `artifacts`: every unit's registry, name, version & archive SHA-256, with reviewer & review reference.
- `candidates`: immutable candidate ID, original source SHA, qualification run ID/attempt/workflow ID,
  sealed manifest SHA-256, registry, ordered units & exact allowsets; packed artifact ID/digest &
  both native receipt artifact IDs/digests plus raw receipt SHA-256 values.

Archive approval hashes & candidate provenance hashes are both required. One cannot replace
another. R8 review must cover original source, sealed archives, manifest & native evidence.
Collect authenticated pins with `node scripts/ci/candidate-pins.mjs <run-id> <candidate-id> <new-scratch-directory>`.
Collector emits an unsigned proposal after verifying source identity, artifact digests & native receipts.
It never edits approvals, assigns reviewers or publishes; independent R8 review remains required.

Commit approval after qualification source commit; promotion commit must descend from it.
Dispatch only committed candidate ID:

```bash
gh workflow run publish-reviewed.yml -f candidate_id="<committed-candidate-id>" -f dry_run=false
```

Promotion defaults to `dry_run=true`: admission & authenticated transfer run without registry upload.
Set `dry_run=false` explicitly for publication. Secretless `seal-check` internally runs
`reviewed-candidate.mjs run --dry-run`; credentialed `upload` authenticates its same-run receipt &
uploads exact approved archives without rebuilding. Dispatch cannot supply paths, URLs, units or wider allowsets.

### Local qualification (superseded)

Superseded by [GATE-CONTRACT.md](GATE-CONTRACT.md): RightKit qualification runs on CI. Historical design, Adrian's (2026-10-21/22): every crate is qualified on the two native hosts through the RustRight broker, the exact
bytes are approved by hash in a commit, and `publish-reviewed.yml` uploads exactly those bytes. No GitHub qualification run
and no rebuild stand between the approval and the upload. `publish.yml` qualification is the current route (above).

```bash
# Dell, D:/Claude/rightkit. HEAD pushed to origin/main, the Mac checkout (/Volumes/D/claude/rightkit) at the same HEAD.
right-release qualify cargo --crates rightkit-fs,rightkit-child-process
# without right-release on PATH: node packages/release/cli/right-release.mjs qualify cargo --crates ...
```

`--hosts win,mac` is the default and the only set that cuts a candidate (one host alone writes its bundle and stops);
`--id`, `--allow-ignored-units`, `--jobs`, `--concurrency`, `--runtime-repeats`, `--wait-idle-min`, `--out`, `--win-root`,
`--mac-root` & `--no-release` are the other options (the two runtime options: "Runtime proof (local)", below). Crates only: npm packages use `publish.yml`.

Any repository that publishes crates this way, not only RightKit: the repository (owner/name) is the `origin` remote, and the host
checkout roots, the approvals file and the promotion workflow come from a committed `.rightkit-gate.json`:

```json
{ "hosts": { "win": { "root": "D:/work/widgets" }, "mac": { "root": "/Volumes/D/work/widgets" } },
  "approvedArtifacts": "ci/approved-artifacts.json", "promotionWorkflow": "publish-reviewed.yml" }
```

RightKit's own values (`D:/Claude/rightkit`, `/Volumes/D/claude/rightkit`, `ci/approved-artifacts.json`, `publish-reviewed.yml`) are the
defaults only when the origin is `bogusyogi/rightkit`. For any other repository an absent file, an unknown key or a missing value refuses by
name before anything runs (a host root is needed only for a host in `--hosts`; `--win-root` and `--mac-root` still override), and the
repository must keep crates under `crates/` and ship the CI scripts qualification loads from its own checkout (`scripts/ci/scan-receipt.mjs`,
`reviewed-candidate.mjs`, `upload.mjs`, `publish.mjs`, `archive-secret-scan.mjs`): a missing one refuses by file name. The other host runs
this script from the same layout, or from `node_modules/@rightkit/release` when the repository installs the package. Those scripts' promotion
side (`reviewed-candidate.mjs`, `upload.mjs`) check the repository name they were written for; a repository carrying its own copy keeps
that check in step with its `origin`.

What runs, at once on both hosts (Windows on the Dell; macOS on the Mac through `ssh mac "<cmd>"`, or from the Mac through
`win "<cmd>"`; set `RK_LOCALQ_REMOTE_NODE` when `node` is not on the non-interactive PATH of the other host):

1. `packages/release/local-qualify.mjs host`: the deterministic scans of the units' scope (class A then class B, through the
   broker, none deferred), then per crate its qualification (tests,
   clippy, fmt, secret scan, package verify, publication gate), the archive secret scan of the packed `.crate`, and a hashed
   bundle. The macOS host also writes the crates.io upload metadata: its archive is the canonical one, as on CI's macOS packer.
2. The driver pulls each remote bundle as one hash-checked JSON document (`export`), refuses unless every host packed the SAME
   archive bytes for every unit, seals `packed-<id>.zip` (manifest, `.crate` files, upload metadata) and one `local-verify`
   receipt per host, and runs the same `loadSealed` and `checkLocalReceipts` the promotion runs.
3. `gh release create candidate-<id> --prerelease --target <HEAD>` attaches the three assets, and the driver reads the release
   back. It prints the candidate and the approval rows; it never edits `ci/approved-artifacts.json`.

The printed candidate (`source: "local"`) has this shape; every key is required and nothing else is allowed:

```json
{ "id": "local-fs-032-1a2b3c", "source": "local", "sourceSha": "<HEAD>", "registry": "crates", "units": ["rightkit-fs"],
  "allow": { "hostExclusion": [], "noTest": [], "ignored": [], "missingAssets": [] }, "release": { "tag": "candidate-local-fs-032-1a2b3c" },
  "assets": { "packed": { "name": "packed-<id>.zip", "sha256": "<64 hex>" },
              "windows": { "name": "local-receipt-windows-<id>.json", "sha256": "<64 hex>" },
              "macos": { "name": "local-receipt-macos-<id>.json", "sha256": "<64 hex>" } } }
```

Compatibility only: older combined candidates may contain `ci`; new local qualification does not dispatch hosted work.

The `artifacts` rows come with `reviewer` and `reviewRef` set to `null`, which the approval loader refuses until a reviewer
fills them. After the R8 review, one commit adds the candidate to `candidates`, the filled rows to `artifacts` and the two
sorted lines to `scripts/ci/publish.test.mjs`; the promotion commit must descend from `sourceSha`. Then:

```bash
gh workflow run publish-reviewed.yml -f candidate_id="<candidate-id>" -f dry_run=true
gh workflow run publish-reviewed.yml -f candidate_id="<candidate-id>" -f dry_run=false
```

Promotion of a local candidate, with the workflow file unchanged: `identify` reads the committed candidate, its prerelease, the
tag (a lightweight tag at `sourceSha`) and the compare against the promotion commit; `run --dry-run` downloads each asset by
release asset ID through the API, requires its SHA-256 to equal the committed pin, rebuilds the `packed`/`receipts` layout,
and runs `local-admission.mjs` over the source as data; `scan-receipt.mjs verify` re-checks every host's scan record against
each candidate `crates/<x>/Cargo.lock`; `upload` repeats every pin, approval and receipt check in the credential job.

Binding: a `local-verify` receipt names host and OS, the RustRight client (path and SHA-256), commit and tree (equal to the
candidate's source), the manifest hash, the archive SHA-256 of every unit (equal on both hosts), the gate evidence of every
unit, the archive secret scan, a scan record (classes A and B, nothing deferred, bound to that unit's `cargoLock`, `crates/<x>/Cargo.lock` with its SHA-256) and, for a runtime
owner, its runtime proof (below). Admission also requires each packed file to equal the blob at `sourceSha` and
`.cargo_vcs_info.json` to name it.

**Separate local feedback & hosted qualification.** `--with-ci` is retired: argument parsing, driver & exported
legacy dispatch helpers refuse before effects (source: `packages/release/local-qualify.mjs:150`, `:618`, `:628`).
Run local qualification without that option for warm-cache feedback; submit hosted `publish.yml` qualification
through RustRight broker `rightkit-dispatch`, carrying broker request ID & admitted full SHA. Local feedback
& hosted qualification produce separate evidence; hosted direct publication uploads its own sealed archives.

Compatibility only: existing candidates may retain
`ci: { workflowId, runId, sourceSha, units, dispatchedAt }`, with matching source & units. Existing admission
continues validating that pinned run & writing `ciProof`; historical `allow.ciFailure` cannot waive required Linux
proof. This schema support does not restore combined dispatch or create new candidates with hosted proof.

Use broker-dispatched `publish.yml` when local qualification cannot produce required Linux evidence
(`ci/linux-required.json`), hosts pack different bytes, or required local scan tools are unavailable.
Runtime owners without trusted workload coverage remain unproven locally; hosted qualification does not
supply runtime proof. Direct publication records that separate runtime-budget status as described above.

Not covered by a local candidate: the R2a sealed-registry consumer recipe and the original-run QA artifacts.
`reviewed-registry-readback.yml` and `supplement-archive-scan.yml` read Actions-run fields and do not accept a local
candidate. The R8 review is the compensating control, and it must read the receipts, scan records and runtime receipts.

#### Runtime proof (local)

Runtime-budget owners (`logs`, `job-queue`, `qa`, `daemon`, `tauri-shell`) no longer need `qualify-runtime.yml`. After a
host's units are qualified, and only then (a quiet host is the precondition), `packages/release/local-runtime.mjs` measures
each runtime owner on that host and writes the proof into the host's `local-verify` receipt as `runtime.crates[<crate>]`.
The receipt is pinned by hash in the committed candidate, so the proof is pinned with it; no new asset, no new candidate key.

What runs, per crate, per host:

- **The trusted workloads.** `workloadsFor(crate)` from `scripts/ci/runtime-qualify.mjs` (the table of pinned `cargo test
  --locked --profile release-iterate ... --bench ...` commands, features, trailing arguments, env names, profiles), never the
  candidate's list: `crates/<crate>/benches/workloads.json` must equal that table or the run refuses. Each command runs
  through the broker (`rustright cargo`), after a warm `--no-run` build that is never part of a window.
- **The measured source.** The measured source is the candidate commit before and after every run (it is on
  `origin/main`, as for the rest of local qualification). Every file the measurement depends on is hashed from the git
  blobs of that commit into `bindings`, as CI's `bindSource` does, and the whole harness helper closure
  (`trustedRuntimeHelperPaths`) is hashed into `harness.helpers`; admission requires it to equal the promotion checkout's.
- **The same measurement code.** The bench's own `RESULT budget` line is recorded by the owner's `recordMeasurement` and
  judged by `measurementProblems` against the frozen budget (top-level or profile ceilings, delta basis, required scale).
- **Three runs, the worst submitted.** Each workload runs `--runtime-repeats` times (3 to 9, default 3), each in its own
  window; every run must pass the owner gate and the submitted record is the worst by `value / ceiling`. A lucky quiet run
  cannot hide a noisy workload.

The quiet window (`scripts/ci/local-runtime-proof.mjs`, policy `local-runtime-window/1`), recorded for every run and
**recomputed by admission from the samples** (the receipt's own `quiet` flag is never trusted):

1. before: the broker's `health.json` is fresh, `READY`, not paused, with `inFlight`, `queued` and `admitting` all 0, and
   the host CPU (OS tick counters, all processes) was at least 90% idle over a 10 s sample;
2. during: every broker snapshot shows at most the measured job (`inFlight` <= 1, `queued` 0), with no gap over 15 s;
3. after: a snapshot written after the run ended shows the broker idle again, and CPU was at least 90% idle over 5 s;
4. the broker's job listing (`rustright list`) shows exactly one root job in the measured checkout and no other root job
   overlapping the span from the first CPU sample to the last (this catches a short job that two 5 s snapshots could miss).

A window that fails any of these refuses the run with the reason; it is never retried silently. `--wait-idle-min` (0 to 240,
default 30) bounds how long the host waits for quiet before the first sample; it never waits during or after a run.

**Broker exclusivity: a gap, not a feature.** The broker (`D:/Claude/rustright`) has no client-held exclusive or drain lease.
`pause-admission` / `resume-admission` (`DataRootGate`) is a global, persisted switch that rejects, not queues, every new
root job, including the bench itself (only NESTED jobs pass), and a crashed holder leaves the whole host paused across broker
restarts. `RIGHTKIT_EXCLUSIVE` classes only serialize jobs that declare the same class. The cutover `DRAIN_STATUS`, hold fence
and activation fence belong to the installer. So the proof DETECTS a disturbed window; it does not prevent one. A broker lease
(`EXCLUSIVE_WINDOW` with a TTL, queueing other roots instead of rejecting, the holder's nested jobs admitted) would turn
detection into prevention; ask for it in `rustright` if disturbed windows turn out common.

Admission (`local-admission.mjs`, `runtime-supplement.mjs verifyLocalRuntimeProof`) applies the Actions path's validators to
the receipts of both hosts: trusted workload ids and order, prescription equality, frozen budget (ceilings, scale, profiles),
`validateWorkloadReceipts`, `measurementProblems` and the full owner record gate (`validateRuntimeRecords`) once per repeat
index and once for the submitted records, every source binding against the candidate's blobs, and the window recomputation.
The result is the same opaque handle `runtimeFeatureProofPolicy` accepts, so the unit reads `qualified` with the trusted
workload ids and a proof hash over the pinned runtime evidence, which the credentialed job recomputes from the receipts it
downloaded. `checkLocalReceipts` repeats only the shape checks (both hosts present, workload ids, repeat bounds, raw hashes,
selected record, no runtime claim for a unit without coverage). `rightkit-tauri-shell` and `rightkit-daemon` need the
broker to forward the harness env (`RIGHTKIT_RUNTIME_SCRATCH_ROOT`, TLS fixture paths); if it does not, those workloads fail
closed with the bench's own error.

### Qualification batch & scheduling

Until per-unit candidate/receipt slicing exists, one qualification batch must contain only
review-clean units with compatible dependency closure. Isolate any host-held or asset-held unit
in its own batch; never promote a clean subset from a mixed batch. Schema currently binds entire
ordered unit list, sealed manifest & both native receipts.

Promotion is serialized across registries by global concurrency group `publish`, `queue: max`
(up to 100 pending runs), `cancel-in-progress: false`. Queue order is not a dependency scheduler:
operator dispatches only DAG-ready candidates whose dependencies are available. Preserve every
active promotion; qualification runs need no promotion lock.

Qualification artifacts, native receipts, admission receipts & publication receipts retain 90 days.
Promotion rejects expired or missing artifacts, mismatched digests, wrong source/run/attempt,
failed or incomplete native jobs & altered manifests. Requalify & review after evidence expires;
never rebuild silently under an old approval.

### Qualification jobs

| Job | Host | Evidence / authority |
|---|---|---|
| `guard` | Ubuntu | Requires `main` & public repository |
| `plan` | Ubuntu | Parsed workflow contracts & focused CI contract tests; validates unit names, versions, dependency order, known-red status & explicit allowsets |
| `build-swap` | `xcode-27`, when `@rightkit/release` is selected | Compiles helper without secrets; seals unsigned bytes & source/run/host provenance |
| `sign-swap` | Fresh `xcode-27` runner | Validates same-run unsigned artifact before credential import; signs/verifies without source checkout, dependency install or compilation; only qualification job using `release` environment & signing secrets |
| `pack` | Ubuntu for npm; `xcode-27` for crates | Builds selected dependency closure, packs once & seals name/version/size/SHA-256 in `manifest.json`; npm also seals SHA-1/integrity; crates seal packaged upload metadata |
| `verify` | `xcode-27` & `windows-2025` | Re-hashes archives, runs selected unit gates, consumes sealed packages & writes host receipt bound to source, manifest & run/attempt |
| `qualified` | Ubuntu | Requires successful guard, plan, pack & both-host verification with nonempty plan |

`pack` stays secretless. For `@rightkit/release`, both helper jobs must succeed; a skipped signer
cannot satisfy packing. Pack downloads signed helper, verifies its hash & includes it before sealing.
Unsigned transfer binds source, run/attempt, workflow, native host & bytes; signing checks that binding
before importing identity. `sign-swap` uses `APPLE_CERTIFICATE_BASE64`,
`APPLE_CERTIFICATE_PASSWORD`, `APPLE_KEYCHAIN_PASSWORD` & `vars.APPLE_DEVELOPER_ID` in `release`.

Four optional qualification inputs name requested units explicitly:

- `allow_host_exclusion`: crates excluded from one native host by gate config.
- `allow_no_test`: npm packages without a test script.
- `allow_ignored`: units permitting recorded ignored tests.
- `allow_missing_assets`: units listed in `ci/asset-gated.json` permitting recorded asset/platform skips;
  these run with `RIGHTKIT_REQUIRE_ASSETS=0`. Other units run strict.

Unapproved exclusions, missing scripts, ignored tests & skips fail qualification. These allowsets
record exceptions; they do not establish contract closure or waive native runtime requirements.

Sealed npm consumers install requested tarballs together into scratch projects, resolve declared
entry points, import supported JS entries & run declared safe `binSmoke` commands. Sealed crate
bootstrap checks may patch unpublished request siblings only to acquire upstream dependencies.
Named Cargo R2a examples then build & run in isolation through a directory registry of original
sealed crates, without path patches. Generic npm import smoke alone cannot qualify a named PK recipe.
These checks do not substitute for every release qualification requirement.

### Manual holds & registry equality

Locked [package qualification requirements](plans/2026-10-20-rightkit-implementation/01-packages.md)
remain controlling. Missing external-policy evidence, R7 native runtime-budget evidence for published version/features,
dependency-closure proof or R2a automation stays manual **HOLD**. Workflow success alone does not close these requirements.
R8 review records actual evidence & unresolved holds before candidate approval.

R2a requires isolated consumers resolving through a directory registry of sealed archives before
upload. Existing sealed-consumer checks are evidence, not a claim that complete R2a directory-registry
automation exists. R2b consumes actual registry packages after upload. Record R2b evidence separately;
a successful upload or checksum readback alone does not prove consumer behavior.

Registry equality is mandatory. npm publication sends sealed `.tgz` with `--ignore-scripts`, public
access & provenance; readback checks sealed SHA-1/integrity. Crates upload uses direct registry API
PUT of sealed `.crate` & packaged metadata, avoiding token-bearing compilation; sparse-index checksum
must match sealed SHA-256. Registry errors, unreadable responses or mismatched bytes fail publication.

### Admission & credentials

`reviewed-candidate.mjs` authenticates original `publish.yml` run/attempt, source repository/commit,
workflow identity, successful required jobs & exact artifact IDs/digests through Actions API. It checks
raw native receipt hashes, sealed manifest hash & every per-unit archive approval before promotion.
Secretless admission installs trusted verifier dependencies without lifecycle scripts, then checks out
original source as data outside verifier. Full Git history, clean source tree, original native raw QA,
actual command rows/counts, named PK consumer recipe & runtime owner checks bind admission to bytes.
A same-run hashed admission artifact transfers this verdict into a fresh sparse credential job.
Both jobs use trusted scripts/approval data from promotion commit; source package code is never
checked out or built in credential job. Dry-run executes admission & transfer with neither registry upload.

Historical native receipts remain immutable. If an original receipt lacks its own archive-scan field,
`supplement-archive-scan.yml` can scan retained original archives without rebuilding them. Separate
committed pins in `ci/supplemental-proofs.json` bind successful producer provenance, policy revision,
original candidate/manifest/archive & supplemental proof hashes. Admission authenticates those pins;
failed, null or malformed existing scans remain failures. Runtime, closure & consumer requirements
still need their own evidence. Missing or expired original artifacts refuse reuse.

Npm provenance names promotion workflow & promotion commit; candidate records separately retain
original producing commit & archive identity. Rerunning only failed qualification jobs cannot supply
complete same-attempt native pins; preserve original valid evidence or run complete qualification.

`workflow-contract.mjs` enforces qualification structure, one pack & both native hosts with no registry
privilege. `reviewed-workflow-contract.mjs` pins promotion's candidate ID/dry-run inputs, global queue,
secretless admission, sparse checkout, token scope & upload dependency. Contracts reject weakened
workflow structure; they cannot establish external repository policy or defend against a malicious
committer who changes both workflow & contract.

Trusted `main` writers own workflow, verifier & approval data. Approval records bind exact archive
bytes to independently observed human review; reviewer/reference strings are not cryptographic
signatures. Authenticated Actions provenance establishes artifact origin, not reviewer identity.
The `release` environment has a `main` branch restriction & no required reviewers. Registry secret
names were verified there; repository-level `CARGO_REGISTRY_TOKEN` was removed to prevent unrelated
branch workflows from receiving it. Branch protection would add a separate trust boundary; it is
not claimed by this pipeline or required by existing R8 review policy.
Registry tokens & OIDC authority belong only to promotion `upload`; read-only Actions authentication
is used for artifact admission. Child-process environments are allow-listed; only npm upload child
receives npm token. Secretless admission refuses registry/OIDC credentials. Credential-free transfer receives OIDC
capability from its upload job but never requests an OIDC token.

Current semantic capabilities fail closed: only reviewed PK01/PK11 Cargo recipes are inventoried;
npm named recipes & authenticated isolated runtime feature/workload proof still require producer
integration. Always-on runtime classes remain HOLD until that proof exists. Historical receipts
without canonical source-gate/publication fields cannot be repaired by synthesizing missing metadata.

### Chrome for Testing

Qualification provisions pinned Chrome through `scripts/ci/provision-chrome.mjs` using
`ci/chrome-for-testing.json`, verifies download SHA-256 & caches by pin-file hash. Empty pins fail;
there is no dispatch dry-run pin-discovery route. Windows headless-shell pin supports
`rightkit-browser` AppContainer fixtures. Workspace moving-Stable installer is not qualification evidence.

Ordinary CI gate uses same provisioner for selected Chrome-dependent units, exports
`RIGHTKIT_CHROME_FOR_TESTING_ROOT` & `RIGHTKIT_CHROME_FOR_TESTING`, & reuses an installation only
when recorded digest matches pin. Provisioning failure is red `chrome:provision` evidence.

### Retries & ledger

Every real promotion reconciles all planned versions against registry before sending bytes. Exact
existing bytes are recorded as `published-by-earlier-attempt`; different bytes or unreadable registry
state refuse publication. Current reviewed workflow does not download previous-attempt receipts;
retain those artifacts separately rather than claiming automatic receipt-history carry-forward.
Ambiguous upload outcomes require registry reconciliation, never a guessed success.

`publication-receipt` records source commit, promotion identity/candidate, versions, archive hashes &
publication/readback outcomes. After actual publication:

```bash
gh run download <promotion-run-id> --name publication-receipt --dir D:/scratch/rk-receipt
node scripts/ci/publish.mjs ledger D:/scratch/rk-receipt/publication-receipt.json
```

`ledger` rejects dry-run receipts & records only published, registry-verified rows through strict
`recordPublished` into `ci/published-versions.json` & consumer copies, then reads them
back. Commit resulting ledger files through integration owner. Registry consumer receipts & contract
closure evidence remain bound separately to exact published versions & hashes.
