# Changelog

## Unreleased

- **`ciIncremental`: the ci job's Rust build cache follows the default branch, stops on a miss, and keeps one entry per OS (orthic#36 FAULT-LIST row 18).** With `ciIncremental: true` the template turns sccache off (it refuses `CARGO_INCREMENTAL=1`). The target was then cached by `Swatinem/rust-cache`, which never saves again on an exact key hit, so every run restored the first target saved after a Cargo.lock change. Legion's entries were 2,072 MB and 2,043 MB, "full match" every run. The ci job now:
  - names the toolchain for the key: `rustc -Vv` run inside each `rustCache.workspaces` folder, hashed, because a workspace's own `rust-toolchain.toml` (Legion's is `engine/`) applies only there. A toolchain change is recognised in any `rust-toolchain.toml` or `rust-toolchain`, not only at the root. Checked by rendering Legion's real `.rightgit.json` (orthic#36 A25);
  - restores with `actions/cache/restore` from the newest entry with the same OS, toolchain and Cargo.lock, else the newest with the same OS and toolchain;
  - **stops on a miss (D15)** with `RK_CACHE_MISS` and the reason, before anything compiles. A new `workflow_dispatch` trigger with the boolean input `seed_rust_cache` (default false) lets an owner-approved seeding run on the default branch build cold;
  - on the default branch (a push, or that seeding dispatch), saves with `actions/cache/save` under a key ending in the run id and attempt, **only when a file under a target changed since the restore**;
  - lets a toolchain change through: a pull request that changes `rust-toolchain.toml` (or `rust-toolchain`) and carries the label `rust-toolchain-change` (applied only after the owner's words approving that toolchain change are linked in the pull request; any session with write access can apply a label, so the label alone is not approval), and the default-branch push that lands it, build cold once with a `RK_CACHE_SEED` warning. Its pull request cannot restore an entry of the new toolchain, and no default-branch run can seed one before it merges. An unlabelled pull request still stops.

  A new `rust-cache-prune` job (needs `ci`; default-branch pushes and seeding dispatches only; `permissions: actions: write` and nothing else; no checkout and no repository code) keeps the newest entry of each OS and toolchain and deletes the rest with `gh cache delete`. So the repository holds one entry per OS and toolchain instead of one per push; an older toolchain's entry stays for open pull requests until GitHub evicts it after 7 days unused. The `ci` job, which builds pull-request code, keeps `contents: read`.

  The paths are the Cargo registry index and cache, `~/.cargo/git/db` and each `rustCache.workspaces` target. `rustCache.keySuffix` has no effect with `ciIncremental`. A manifest without `ciIncremental` renders byte-identically. New test `incremental-cache.test.mjs`. The first run after an app takes this change misses (the new key cannot read the old rust-cache entry), so it needs one approved seeding dispatch per OS.

## 0.4.1

- **The `release-candidate` lane's check job fetches the default branch before the gate (orthic#36).** A `release-candidate` run is always a `workflow_dispatch` that checks out only `inputs.source_revision` at depth 2. The step that fetches `origin/<defaultBranch>` was emitted for the `ci` lane only, so `lint-waiver-added` (G30) failed on every rust-hybrid release dispatch with "Not a valid object name origin/main" (Orthic-Labs/legion run 48414260076). The step is now emitted for `ci` and `release-candidate`, still guarded by `if: github.event_name == 'workflow_dispatch'`. The two `pull_request` steps stay in `ci` only. New test `release-candidate-fetch.test.mjs`. `ci.yml` renders byte-identically to 0.4.0; `release-candidate.yml` gains the one step in its check job.

## 0.4.0

- **Breaking: the dev build concept is gone (bogusyogi/rightkit#2053, GATE-CONTRACT GC-A15).** There is one build; the release-candidate lane is the only CI build. A manifest that still carries `devArtifact` is refused: "devArtifact was removed: there is one build (GATE-CONTRACT GC-A15); use the release-candidate lane for a signed, notarized build (bogusyogi/rightkit#2053)". `candidate.devQualification` is refused the same way. Nothing is ignored silently.
  - Removed jobs and steps: `dev-artifact-mac`, `dev-artifact-windows`, `dev-mac-sign`, the in-gate dev packaging and upload steps (`dev-windows-<sha>`, `dev-unsigned-mac-<sha>`, `dev-mac-unsigned-<sha>`, `dev-mac-<sha>`), the `dev-qualification` job and its place in the `windows-sign` and `macos-sign` `needs` (now `[admission, candidate]`), the `workflow_dispatch` trigger of `ci.yml` that `devArtifact.dispatch` added, and the dev rust-cache key `<lane>-dev-artifact-<platform>-<suffix>`.
  - Removed manifest keys: `devArtifact` (all fields) and `candidate.devQualification` (schema, validation, README).
  - Removed `signExisting.macPayloadMetadataSource`: it only served the dev packaging step. `signExisting` keeps `macSignManifest`, `macPayloadMetadata` and `environment`.
  - The `sign-existing` lane stays (it is not a build; it signs an artifact an earlier run qualified). It now runs `right-release sign-mac-files` (renamed from `sign-dev-artifact` in `@rightkit/release`, same flags), and its temporary directories are `existing-sign` and `existing-signed` instead of `dev-sign` and `dev-signed`. Sync after the app has bumped `@rightkit/release` to the release that ships `sign-mac-files`.
  - `swift.privatePackages` no longer has the `devArtifact.dispatch` refusal (the key is gone); the dev-artifact-mac row left the README job table. A manifest without `devArtifact` and `devQualification` renders `ci.yml` and `release-candidate.yml` byte-identically to 0.3.12.

## 0.3.12

- **A pull request run of the `ci` lane attaches HEAD to a branch (bogusyogi/rightkit#2021).** A `pull_request` checkout is a detached merge commit, and `right-release build --dry-run` (the gate's compile admission) refuses a detached HEAD, so `rightkit-gate --to compile` stopped before compiling (bogusyogi/rightpass run 47265892648). The `check` job now runs `git switch -C` with the pull request's head branch name, passed through `env`, so the commit under test is unchanged.

## 0.3.11

- **A manual run of the `ci` lane fetches the default branch before the check (bogusyogi/rightkit#2021).** A `workflow_dispatch` run (`devArtifact.dispatch`) checks out only the dispatched ref, so `lint-waiver-added` (G30) found no `origin/<defaultBranch>` (bogusyogi/rightpass run 47264999720). The `check` job now fetches the repository's default branch into that ref, unshallowed, so the merge-base exists.

## 0.3.10

- **On a macOS runner the gate's default roots exist (bogusyogi/rightkit#2021).** 0.3.7 pointed `RIGHTKIT_DATA_ROOT` at the runner's temp, but `@rightkit/release` before 0.6.97 ignores that variable on a Mac host, so `rightkit-gate --to compile` failed with `EACCES: mkdir '/Volumes/D/.rightkit-managed/runs/...'` (bogusyogi/rightpass run 47256029530). The enrol step now creates `/Volumes/D/.rightkit-managed` and `/Volumes/D/.rustright`, owned by the runner user and mode 700, and sets no variable, so every gate version and the enrolment use the same roots.

## 0.3.9

- **The rust-hybrid `ci` job names the pull request base too (bogusyogi/rightkit#2021).** `rightkit-gate --to compile` runs class A again, including `lint-waiver-added` (G30), and its pull request checkout has no `origin/<defaultBranch>` ref, so 0.3.8 fixed only the `check` job (bogusyogi/rightpass run 47251852144). The `ci` job now points `refs/remotes/origin/<defaultBranch>` at the merge commit's first parent on a pull request.

## 0.3.8

- **The `check` job of the `ci` lane names the pull request base (bogusyogi/rightkit#2021).** A pull request checkout holds the merge commit and its parents and no branch ref, so the gate's `lint-waiver-added` rule (G30) failed every pull request with `Not a valid object name origin/main` (bogusyogi/rightpass run 47223112279). On a pull request the job now points `refs/remotes/origin/<defaultBranch>` at the merge commit's first parent before the gate runs.

## 0.3.7

- **Hashes are read from stdin.** GNU `sha256sum` escapes a file name that holds a backslash and prefixes the line with `\`, so on every Windows runner (`$RUNNER_TEMP` is `D:\a\_temp`) the pinned actionlint archive failed its checksum (Orthic-Labs/legion run 46301914944). The actionlint install and the scan-tool enrol step now hash `< file`.
- **On a macOS runner the gate keeps its state in the runner's temp.** The gate's Mac default data root is on `/Volumes/D`, which a hosted runner has not got (`EACCES: mkdir '/Volumes/D/.rightkit-managed/scan-tools'`, same run). The enrol step sets `RIGHTKIT_DATA_ROOT=$RUNNER_TEMP/rightkit-data` for itself and, through `$GITHUB_ENV`, for the gate steps after it (bogusyogi/rightkit#1865).

## 0.3.6

- **The scan-tool enrol step names the real file on Windows runners.** Git Bash answers `command -v` with a `/c/...` path and without `.exe`; the step now adds `.exe` when that file exists and converts the path with `cygpath -w`, so the gate on a Windows runner spawns an executable that exists (bogusyogi/rightkit#1865).

## 0.3.5

- **The `check` job enrols the class A scan tools it installs.** The gate runs shellcheck, actionlint, cargo-deny and cargo-audit only from an enrolment under its data root (`scan-tool-enrolment.mjs`), never from PATH, so with 0.3.4 the check went on to fail with `TOOL_UNTRUSTED` for all four (Orthic-Labs/legion run 46298016318). A new step after the installs enrols each pinned tool (path, sha256 of the installed file, pinned version) under the gate root `managed-roots.mjs` resolves; a `@rightkit/release` without the module skips it. A repository re-syncs (`right-git sync`) after it pins 0.3.5 (bogusyogi/rightkit#1865).

## 0.3.4

- **The `check` job checks out the commit and its parent (`fetch-depth: 2`).** The gate's `lint-waiver-added` rule (G30, `@rightkit/release` 0.6.91 and later) compares a commit already on `origin/main` with its first parent; at depth 1 the parent is missing, so every push to main failed the check with "the commit is on origin/main and has no parent" before any compile (Orthic-Labs/legion runs 46184440272 and 46186097906). A repository re-syncs (`right-git sync`) after it pins 0.3.4 (bogusyogi/rightkit#1865).

## 0.3.3

- **The rust-hybrid `sign-existing` verify step fits the gate's own run-script limit.** The step rendered to 3897 bytes (measured by the gate's own `oversizedRunScripts`), over the 3800 bytes the gate allows an inline `run:` script while actionlint 1.7.12 is pinned (rhysd/actionlint#702), so every repository with that lane failed Class A on its own managed workflow, and one that moved the step into a script (Legion) was then refused as not the protected shape. The step now renders to 3787 bytes, 13 under the limit; the step text is fixed and takes nothing from a repository's configuration, so every repository renders the same size: the same checks in the same order and the same `source-verification.json`, with one-letter jq argument names. A repository with the `sign-existing` lane re-syncs (`right-git sync`) after it pins 0.3.3 (bogusyogi/rightkit#1754).

## 0.3.2

- **One door in app CI.** The rust-hybrid `ci` job and the `regenerate` re-check run `rightkit-gate --to compile` (class A, then every compile, lint and test scan), never the repository's gate script; `gate.path` is only the Rust-change filter. `gate.shards` and `gate.quick` are refused. The `check` job provisions class A's pinned tools (cargo-deny 0.20.2, cargo-audit 0.22.2, actionlint 1.7.12) so `rightkit-gate check` runs class A in full; a missing tool fails the check. Pins in `render.test.mjs` were retaken deliberately; the consumer recipe's shard scenario now asserts the refusal and its sha256 is re-pinned.

## 0.3.1 (2026-10-25)

- **RightKit check job in the lanes that compile or test (rightkit#833; pipeline invariant P1, lane A gap A-11).** `ci`, `qualification`, `package-smoke`, `release-candidate`, `swift-check` and `publish-npm`, on both profiles, render a `check` job right after `private-repo-guard`: it needs only the guard, checks out at depth 1, installs the repository's dependencies with a frozen lockfile and no lifecycle scripts, then runs `rightkit-gate check --commit HEAD` from the installed `@rightkit/release` (committed files only; needs 0.6.5, the first release with `check`). Every other job needs it, directly or through a job that does: `test` (node `ci`), `ci`, `quick`, `qualification`, `clean-tarball`, `candidate`, `swift-check`, `publish-npm`, the release chain's `admission` and the parallel `dev-artifact-*` jobs (`CI_NEEDS` becomes `[private-repo-guard, check]`, or `[private-repo-guard, check, quick]` with `gate.quick`). The `ci` lane's check job also prints the stale-lockfile patch, since the ci job no longer runs when the install fails first. A release-candidate checks `inputs.source_revision`; `publish-npm` checks the release tag (`github.event.release.tag_name`) it then rebuilds with `build-candidate.mjs`, verifies with `check-release.mjs` and publishes with `id-token: write`, and its check job holds no permission, environment or secret. Not rendered: `regenerate` (it repairs what the check flags, and `@rightkit/release` admits it only as `needs: [private-repo-guard]`), `sign-existing` and the `supersede` job (same policy), `publish-package-managers` (it builds and tests nothing: it syntax-checks the committed formula and publishes metadata of a released version), and the `workflows` block. `CHECK_JOB_LANES` and `checkJob` are exported from `manifest.mjs`.
  - **Breaking render change, no flag.** Every render of those lanes changes, so a repository must depend on `@rightkit/release` 0.6.5 or later before it syncs. Pins in `render.test.mjs` were taken again deliberately: the nine `SW_BASELINE` renders (`node/publish-npm` included) and the three shard-case renders; each is also asserted against its previous hash with the check job and the `check` entries removed (`withoutCheckJob`), which proves the job is the whole change. The three lanes without a job keep their hashes. Legion's own manifest renders its committed workflows byte for byte before the change; after it, `ci.yml` and `release-candidate.yml` gain exactly the job and the `needs` entries.
  - **`right-git sync` and `install` check the `@rightkit/release` pin.** When a lane that renders the check job is declared, `planSync` reads `devDependencies` (else `dependencies`) of `package.json`: an exact pin below 0.6.5 is refused at stage `dependency`, before anything is written; a range, a non-registry spec, an unreadable `package.json` or no dependency adds a warning (`plan.warnings`), which the CLI prints as `  warn: ...` on stderr without changing the exit code. A manifest whose lanes render no check job (`regenerate`, `sign-existing`, `publish-package-managers`) is not asked. `sync.test.mjs` and `cli.test.mjs` cover it; the Membrane release-chain case now pins 0.6.5.
  - **The install is not filtered to `@rightkit/release`.** `pnpm install --filter @rightkit/release...` selects workspace projects; in a consumer the package is a registry dependency, so the filter matches nothing, installs nothing and exits 0, and `pnpm exec rightkit-gate` then fails. npm and yarn call `./node_modules/.bin/rightkit-gate` by path because `npm exec` fetches an unknown name from the registry in CI.
  - **Consumer recipe.** `ci/consumers/npm/ci/consumer.mjs`, scenario `gate-shards-render-matrix-group-and-summary`, pinned the previous `quick` and `ci` `needs` lists (three assertions); they now expect `[private-repo-guard, check]`, `[private-repo-guard, check, quick]` and `[private-repo-guard, check]`. The recipe's sha256 in `ci/consumer-recipes.json` still has to be re-pinned by a person.

- **`right-git` puts out everything it wrote before it exits.** The CLI ended with `process.exit()` while stdout was still queued, so when the reader of a pipe had not caught up (`right-git sync --dry-run | tee log`, a CI log collector) the end of the diff and the `would change` line were lost, about one run in ten. The CLI now waits for stdout and stderr to take their queued writes before it returns the exit code (help, `--version`, every command and an unknown command alike); `cli.test.mjs` delays every stdout write to make the queue deterministic.

- **`gate.shards` and `gate.quick` (rust-hybrid `ci`; rightkit#950, Orthic-Labs/legion#117).** A gate that runs everything in one step per runner is as slow as its parts: Legion's macOS gate took 2h35m. The new keys split it:
  - `gate.shards: [{ id }]` adds a `matrix.shard` dimension, so the gate runs once per shard per runner as `bash <path> --group <id>`, on the same Rust cache key.
  - Last-green markers, QA evidence artifact names and the default-branch job concurrency group carry the shard id, so legs never share state.
  - `gate.quick: true` adds a `quick` job (`bash <path> --quick`, `ubuntu-24.04`, 20 minutes) that every leg needs.
  - A `ci-summary` job (`if: always()`) passes only when every leg passed, and `quick` when set. It is the stable status check, since matrix job names follow the shard list.
  - Validation: 2 to 16 shards; ids `^[a-z0-9][a-z0-9-]{0,31}$` and unique; `quick` needs `shards`; a `devArtifact` must be `parallel: true`, because one staged inside the ci job would be built once per shard.
  - Without `shards` the render is byte-identical. Three manifests are pinned by hash to the previous render (`render.test.mjs`), and Legion's own manifest renders identically. The sharded render passes the pinned actionlint 1.7.12.

## 0.3.0 (2026-10-17)

- `workflows` manifest block (Orthic-Labs/rightkit#465, #437): named workflows rendered by code beside the lane files. `kind: "custom"` takes a filename, `push`/`pull_request` triggers with `paths`, a plain `workflow_dispatch`, `pwsh`/`bash` steps with `workingDirectory`, a named artifact (retention, `if-no-files-found`, `{sha}`/`{run_id}`/`{run_attempt}`/`{os}`/`{matrix.<key>}` tokens), per-workflow sparse checkout and long paths, a per-workflow concurrency group and a `dtolnay/rust-toolchain` version pin. `kind: "swift-host"` runs `swift test` per package on Windows and macOS matrix hosts. `kind: "dispatch-matrix"` renders `workflow_dispatch` inputs, a plan job emitting a matrix, per-item jobs and a collect job; inputs reach scripts as `RIGHT_GIT_INPUT_<NAME>` environment variables. Every rendered workflow pins actions to commit SHAs, requests `contents: read`, refuses private repositories through the shared guard job, sets `persist-credentials: false` on every checkout, keeps the ownership scan and refuses any step that mentions `secrets` or interpolates untrusted event data. New `workflows.mjs`, `workflows.test.mjs`; `manifest.schema.json` documents the block. No manifest without `workflows` renders differently. `@rightkit/release`'s `right-git-ci-only` policy accepts only `<lane>.yml` files, so a repository that declares `workflows` needs that policy extended before its release check passes.
- `swift-toolchain` step (Orthic-Labs/rightkit#436): `toolchain.swift { version, sha256 }` renders, on Windows runners only, `<pm> exec right-release toolchain swift --version <v> --sha256 <pin> --github-env` (needs `@rightkit/release` with `right-release toolchain swift`). `swift-host` requires it when its `os` includes a Windows runner.
- `right-git artifacts fetch` (Orthic-Labs/rightkit#439): downloads a run's artifacts through `gh`, merges the per-job artifacts into one tree (conflicting bytes fail), verifies `--expect-sha256` (one file with `--file`, otherwise the tree digest) before anything reaches `--out`, and writes a JSON receipt with `--receipt`/`--json`. New `artifacts.mjs`, `artifacts.test.mjs`.

## 0.2.49

- One CI run per repository (Orthic-Labs/rightkit#338; 0.2.49 is still unpublished, the registry's latest is 0.2.45, so this joins 0.2.49). The `ci` lane now renders a `supersede` job as the only job with `actions: write` (job permissions `contents: read` and `actions: write`, push to the default branch only, `needs: [private-repo-guard]`, `ubuntu-24.04`, 5 minute timeout). It runs the new `supersede.mjs` (embedded verbatim through a heredoc; pure `decideSupersede` function, tested in `supersede.test.mjs`). For every older in-progress or queued run of the same workflow on the default branch, it cancels the run when it never started, when any of its jobs has failed or timed out, or when its elapsed time is under `graceFraction` (default 0.7) of the median duration of the last `medianWindow` (default 10) successful push runs; otherwise it leaves the run alone. With fewer than 3 successful runs there is no median and nothing is cancelled for being young. A failure inside the script only warns and never fails the gate. To keep a nearly done run from being overlapped, the workflow-level group of a default-branch push becomes the run's own id (so its `supersede` job always runs and it is never queued or cancelled at workflow level), and the `ci` (node: `test`) job gets a job-level `concurrency` group `<workflow>-main-<os>-<node>` with `cancel-in-progress: false` for default-branch pushes (a unique group for every other event, so pull requests are not serialised against main). A newer run therefore waits for a kept run, and GitHub drops all but the newest waiting job, so there is never more than one run in progress. `cancel-in-progress` is `${{ !(push to the default branch) }}`: pull request runs still cancel superseded runs. New optional `concurrency.graceFraction` (number above 0, at most 1) and `concurrency.medianWindow` (integer 1 to 100); not allowed with `queue`.
- `concurrency.mainPushes: "queue"` now requires a non-empty single-line `concurrency.reason` (schema and validation), rendered as a YAML comment above the `concurrency` block: `# concurrency.mainPushes queue, recorded exception to one CI run per repo: <reason>`. `queue` renders no `supersede` job and keeps the previous per-ref group and expression, and `reason` is refused without `queue`. A manifest that already uses `queue` fails validation until it records a reason. The publish workflow is untouched: it never cancels.
- Every default ci render changes (new job, group and expression); no hashed baseline covers a ci lane (`SW_BASELINE` pins only the swift-check renders), so no baseline hash changed. Needs `@rightkit/release` with the `right-git-ci-only` policy change that accepts `actions: write` in the exact `supersede` job shape; until then a repository's release check refuses the managed ci.yml.

- `signExisting.macPayloadMetadataSource` (optional): a repository-relative path to a generated payload metadata file. When set, every macOS unsigned dev packaging step (`devArtifact.mac` `sign`, `notarize` or `unsigned`, gate job and parallel `dev-artifact-mac`) stages the `.app` (wrapper layout kept) plus that file and zips them, so the file sits at the inner-zip root under the name given by `macPayloadMetadata` (which must be a bare file name); the step fails if the file is missing. Needs a `devArtifact.mac` leg. Unset, the render is byte-identical.

- rust-hybrid lane `sign-existing` with config `signExisting { macSignManifest, macPayloadMetadata, environment? }` (Orthic-Labs/rightkit#257): a manual-only `sign-existing.yml` workflow for public repositories whose signing must run on protected CI. `workflow_dispatch` inputs `run_id`, `artifact` (artifact id or name) and `source_sha`. The `sign-existing` job (default branch only, the repo's signing environment, `contents: read` and `actions: read`, macOS runner from `matrix.os`) first checks through the GitHub API that the run belongs to this repository, was built from this repository (no fork), completed successfully, and has a head sha that starts with `source_sha`; that exactly one non-expired artifact of that run matches `artifact` and records the same run id, head sha and repository; and that the source commit is an ancestor of the signing revision. Any mismatch refuses before the artifact is downloaded or a secret is read. It then downloads that artifact (pinned `actions/download-artifact`), installs the Developer ID identity exactly as `dev-mac-sign` does (same three secrets, same temporary keychain, removed afterwards), runs `right-release sign-dev-artifact` with the sign manifest and payload metadata, and uploads `signed-<artifact>-<sha>` with the signed zip, `sign-evidence.json` and `source-verification.json`. It never builds, never passes `--release` and never notarizes. The lane is not in `KNOWN_LANES` (the node profile has no template for it); unset, every other rendered workflow is byte-identical to 0.2.48, so no render baseline hash changed. Needs `@rightkit/release` 0.2.172 or later in the app. Note: `@rightkit/release`'s `right-git-ci-only` policy does not yet list `sign-existing` among its lanes, so a repository that enables the lane fails its release check until that policy accepts it.

## 0.2.48

- rust-hybrid `devArtifact.macSignManifest` (with required `macPayloadMetadata`): with `mac: "sign"`, the `dev-mac-sign` job checks out the repo, installs dependencies and runs `right-release sign-dev-artifact` (per-file fixed codesign identifiers from the repo-relative sign manifest, payload metadata refreshed inside the archive, evidence uploaded as `sign-evidence.json`) instead of `codesign --deep` on the `.app` (Orthic-Labs/rightkit#257). Not combinable with `macEntitlements` or `mac: "notarize"`. Unset, the rendered workflow is byte-identical to 0.2.47, so no render baseline hash changed. Needs `@rightkit/release` 0.2.172 or later in the app.

## 0.2.47

- rust-hybrid ci: with `ciAllOs: true` and a Linux runner (`ubuntu-*` or `linux*`) in `matrix.os`, the `RightKit ownership` step renders `if: ${{ runner.os != 'Linux' }}`, so the Linux leg no longer fails with "ownership approval unsupported platform: linux" (Orthic-Labs/rightkit#245, option b; ownership approval supports only macOS and Windows). Every other leg still runs the step. Manifests without `ciAllOs`, or with no Linux runner in `matrix.os`, render byte-identically, as do the release-candidate `admission` job (macos-15) and `regenerate`. No Tauri apt dependencies are installed on the Linux leg: the app's gate script owns its system packages.

## 0.2.46

- rust-hybrid release candidate: the `windows-sign` and `macos-sign` signing steps set `RIGHT_RELEASE_QA_RECEIPT` to `<runner.temp>/unsigned-<platform>-candidate/qa`, the `qa` directory of the downloaded candidate handoff, so `right-release build` reads a source QA receipt carried from the candidate job instead of recording `qa.status: missing` (Orthic-Labs/rightkit#183; needs @rightkit/release with `right-release qa --carry-to`). The app's candidate build writes the receipt to `<artifact root>/qa/source.receipt.json`; with no file there nothing changes. The signing job also needs the QA receipt MAC key (`RIGHTKIT_QA_RECEIPT_KEY` per-run secret).
- rust-hybrid release candidate: the `candidate` job and the generated `dev-qualification` job set `RIGHTKIT_DEV_SIGNING: "ci-adhoc"`, so `right-release dev` on a GitHub-hosted macOS runner installs the unsigned candidate ad hoc instead of requiring a Keychain identity (Orthic-Labs/rightkit#168; needs @rightkit/release 0.2.167). The mode is refused off GitHub-hosted runners and the bundle is marked not a release artifact; signing stays in the protected `macos-sign` job.
- rust-hybrid release candidate: new optional `candidate.devQualification { buildScript, journeyScript }` renders a `dev-qualification` job (Orthic-Labs/rightkit#107). It needs `admission`, runs on the same per-target matrix as `candidate`, checks out the same admitted `source_revision`, builds the dev build with `buildScript` (the QA surface on, never sealed or signed), runs the in-app journeys with `journeyScript`, and uploads its evidence (`<prefix>-<run>-<attempt>-devqual-<platform>-<arch>-<version>-<revision><suffix>`) and a `dev-qualification` stage summary (init/finalize like `candidate`). When configured, `windows-sign` and `macos-sign` need `[admission, candidate, dev-qualification]`, so a failed or skipped dev qualification skips signing. The sealed candidate stays QA-free and installed qualification of the signed bytes is unchanged (external drivers only). Unset, the rendered workflow is byte-identical.
- Manifest validation refuses `candidate.buildScript` or `candidate.checkScript` whose script NAME contains `qa-native`, `qa-control`, `dev-native`, `dev-inspect` or `test-mode`, and a `devQualification.buildScript` equal to `candidate.buildScript`. The manifest holds script names only, not the build command's cargo features, so a QA feature passed inside the script is still caught only by `@rightkit/release`.
- Note: `@rightkit/release`'s `right-git-ci-only` policy matches the signing jobs' `needs: [admission, candidate]` literally; a repository that enables `devQualification` fails its release check until that policy accepts `dev-qualification` (needs list and, with `swift.privatePackages`, the `SWIFT_PRIVATE_JOBS` entry).

## 0.2.45

- rust-hybrid regenerate: the `regenerate` job runs on `macos-15`, not `ubuntu-24.04`. It renders the `right-release ownership` step, which fails on Linux with "ownership approval unsupported platform: linux" (the same defect 0.2.44 fixed for `admission`). The step is not redundant here: the pull request this job opens is created with the workflow token and so triggers no `pull_request` workflow, which makes this run the only gate on the regenerated tree. The `ci` job is unchanged: it renders the app's own `matrix.os` (one runner, preferring `windows-*`, or every entry with `ciAllOs`), so it runs ownership on Linux only when an app declares a Linux runner there; a render test pins that the profile never hard-codes a Linux runner for ownership. The `private-repo-guard` jobs stay on ubuntu and run no ownership step.

## 0.2.44

- rust-hybrid release candidate: the `admission` job runs on `macos-15`, not `ubuntu-24.04`. Its ownership step (`right-release ownership`) fails on Linux with "ownership approval unsupported platform: linux" (Ember run 38715042025), because ownership approval supports only macOS and Windows. A render test asserts admission never renders on a Linux runner. The `ci` and `regenerate` jobs of this profile still render `ubuntu-24.04` with the same ownership step; they were not part of this fix.

## 0.2.43

- Release candidate (non-chain mode): the Windows and macOS sign steps now set `RIGHT_GIT_SOURCE_REVISION` (and `LEGION_SOURCE_REVISION`) from the admission job's output. Before, `LEGION_SOURCE_REVISION` read an undefined workflow variable and right-release's admitted-dispatch exemption could not fire, so signing refused the detached HEAD.

## Unreleased

- Renamed from @rightkit/git; @rightkit/git@0.2.42 remains published under the old name.

- New optional manifest key `defaultBranch` (default `main`) for the push triggers of `ci`, `qualification`, `package-smoke` and the rust-hybrid `release-candidate` admission check. Unset, output is byte-identical.
- New optional manifest block `checkout { longPaths, sparse }`. `longPaths: true` renders a Windows-only `git config --system core.longpaths true` step before every `actions/checkout`; `sparse` renders `sparse-checkout` (cone mode) into each checkout of the repository itself. Applied after template rendering (`checkout.mjs`, called from `renderLanes`), so every lane and generated job is covered. Unset, output is byte-identical.

## 0.2.42

- Node `release-candidate`: the ownership step compared `git rev-parse HEAD` with `inputs.source_revision`, but the workflow declared no inputs, so the comparison was always against an empty string. `workflow_dispatch` now declares a required `source_revision` input (as the rust-hybrid lane does), the checkout uses `ref: ${{ inputs.source_revision || github.sha }}`, and the step compares against the same expression. A dispatch builds and verifies the commit it names; a `v*` tag push has no input and compares against the pushed commit. rust-hybrid and every other lane render unchanged.
- Tests: the actionlint ignore for the undeclared input is gone, and both triggers (dispatch with a matching and a mismatched revision, tag push at and away from HEAD) run the rendered comparison in a scratch git repository.

## 0.2.41

- `swift.privatePackages` now renders its configure and cleanup steps into every lane that builds Swift, not only `ci`. Same steps as `ci` (one implementation): the token reaches the step through `env`, `~/.netrc` is mode 600 and never overwritten, the `insteadOf` rewrite is job-scoped, and the cleanup step runs with `if: always()`. Jobs that now carry them, when the manifest sets `swift.privatePackages` and declares the lane:
  - `release-candidate` (both profiles): the `candidate` job. rust-hybrid: configure before "Build unsigned release candidate", cleanup right after "Check unsigned release candidate", so the stage-summary and upload steps run without the credential. node: configure after the ownership step, cleanup after `check-release.mjs`.
  - `qualification` (node): the `qualification` job (`test:all`). The `schema`, `security`, `hardening` and `conformance` jobs stay secret-free.
  - `regenerate` (both profiles): the `regenerate` job. Configure before the regenerate script; cleanup after the test or gate step and before the pull-request step, so the `git push` never runs under the rewrite.
  - rust-hybrid `devArtifact.parallel`: the `dev-artifact-mac` job (around "Build dev app"). `dev-artifact-windows` and `dev-mac-sign` stay secret-free.
- Never rendered: `package-smoke` (clean-room tarball check), `publish-npm`, `publish-package-managers`, and the signing, installed-qualification and publish jobs of the release chain. Their output is byte-identical with and without `swift.privatePackages`.
- Rendering the configure step into a workflow whose `on:` block lists `pull_request_target` or `workflow_run` now throws. No shipped template has either trigger.
- Validation: `swift.privatePackages` needs one of the lanes `ci`, `qualification`, `release-candidate` or `regenerate` (it previously needed `ci`).
- Unset, every lane renders byte-identical to 0.2.40 (pinned by hash in `render.test.mjs`).
- `@rightkit/release` `right-git-ci-only` still allows the secret only in the `ci` job of `ci.yml` and refuses it when the workflow has a `workflow_dispatch` trigger, so a repository using the new lanes fails its release check until that policy is extended (see the README).

## 0.2.40

- `profile: rust-hybrid` ci: the "Detect Rust-affecting changes" step no longer diffs a push against the previous push (`github.event.before`). A failed run followed by a commit with no Rust changes produced a green run that never ran the Rust checks for the earlier commits. Each matrix job now records the commit it last passed on (a small `actions/cache` entry written as the job's final steps) and a push or manual run is diffed against that commit. No marker, an evicted marker, or a marker that is not an ancestor of the pushed commit means `changed=true`. Pull requests still diff against the PR base. The first run after `right-git sync` has no marker and runs the full Rust checks once.

## 0.2.39

- New opt-in `swift.privatePackages` (ci lane, rust-hybrid and node): a list of `{ host, secret }` entries (at most four, unique hosts, `secret` a GitHub Actions secret name) that lets a public repository's ci job fetch a private Swift package mirror. A configure step placed right before the first build or test step writes `~/.netrc` (mode 600; refuses to overwrite an existing file) and a job-scoped `git config --global url.<base>.insteadOf` rewrite, with the token passed through `env`. An always-run cleanup step at the end of the ci job removes both. Refused with `devArtifact.dispatch: true`. Unset renders byte-identical output.
- `profile: rust-hybrid` and node ci (`pnpm` only): when the frozen install fails, a new step runs `pnpm install --lockfile-only` and prints `git diff -- pnpm-lock.yaml` as a patch block (a `::group::` with a `::error file=pnpm-lock.yaml::` annotation). It runs only after a failed install, never changes the job result, and prints a notice instead when the lockfile already matches. npm and yarn renders are unchanged; the new pnpm step is the only difference in a pnpm render.

## 0.2.38

- `devArtifact.parallel: true` (rust-hybrid) renders one job per platform, `dev-artifact-mac` and `dev-artifact-windows`, that compiles the dev app with the new `devArtifact.buildScript` package script and stages it. The jobs run beside the QA gate job (they need only the private-repo guard) instead of inside it. `dev-mac-sign` now needs `ci` and `dev-artifact-mac`. Parallel jobs do not need `ciAllOs`. Unset or `false` renders the current in-gate output byte-for-byte.
- `rustCache.keySuffix` (rust-hybrid) renders `key: <lane>-<suffix>` into every rust-cache step, so each lane keeps its own cache entry and a repository can rotate its cache. Unset renders no key. Documented: rust-cache never re-saves on an exact key hit.
- `concurrency.mainPushes: "cancel" | "queue"` (requires lane `ci`). `"queue"` renders `cancel-in-progress` as an expression that is false only for default-branch pushes, so those queue; PR runs keep cancelling. `"cancel"` (default) renders the current `cancel-in-progress: true`.
- `right-git drift` (the existing check command; no `doctor` command exists) warns when the manifest declares the `regenerate` lane and the repository's "Allow GitHub Actions to create and approve pull requests" setting is off, read via `gh api repos/{owner}/{repo}/actions/permissions/workflow`. The warning never changes drift or the exit code; a note is printed when gh is unavailable or the setting cannot be read.
- Docs: a gate that passes its own `-derivedDataPath` gets nothing from the `~/Library/Developer/Xcode/DerivedData` cache.
- `manifest.schema.json`: documents the new keys and corrects the `devArtifact.mac` enum to match the validator (`notarize` and `unsigned` were missing).

## 0.2.37

- `devArtifact.mac` accepts `"notarize"`: the `dev-mac-sign` job also submits the Developer ID-signed dev app to the notary service and staples the ticket before uploading `dev-mac-<sha>`. Current macOS refuses to register app extensions (Finder Sync, Share, ...) from an unnotarized Developer ID app, so a `"sign"` dev install silently loses them; use `"notarize"` for apps that ship extensions. Same job gate (push to the default branch, release environment); `"sign"` output is byte-identical to 0.2.36.

## 0.2.36

- New manual-only `regenerate` lane (`lanes: [..., "regenerate"]` + `regenerate: { script }`). The managed `regenerate.yml` runs on `workflow_dispatch` only: checks out the default branch, runs the package script, runs the ownership scan and (rust-hybrid) the ci gate or (node) the test script on the regenerated tree, then pushes it to `right-git/regenerate-<run_id>-<attempt>` and opens a pull request with the workflow token. It never writes to the default branch; `contents: write` and `pull-requests: write` are job-scoped. Pull requests opened with the workflow token do not trigger `pull_request` workflows, which is why the checks run in the lane and the PR body links the run. rust-hybrid now accepts `regenerate` beside `ci` and `release-candidate`.

## 0.2.35

- Every identity-bound release-candidate artifact name (candidate, signed, summary, installed-qualification, and their downloads) now ends with the admission job's `artifact_suffix` output, so a `dry_run` rehearsal produces `…-<sha>-dry-run` artifacts that cannot be mistaken for a real candidate. Admission already emitted the output; the names never consumed it. The publish job's `if:` is unchanged (dry runs are refused by admission, and @rightkit/release pins that gate text). Re-render with `right-git sync`.

## 0.2.34

- `devArtifact.mac` accepts `"unsigned"`: the ci job zips `macAppPath` and uploads it as `dev-mac-unsigned-<sha>` with `retentionDays`, no signing job, no environment, no secrets. `macEntitlements` still requires `"sign"`.
- Opt-in `devArtifact.dispatch: true` adds `workflow_dispatch:` to ci.yml and lets the unsigned legs (`windows: "unsigned"`, `mac: "unsigned"`) also run on a manual dispatch of any ref. The `dev-mac-sign` job and its package step stay push-to-default-branch only, so no secret is reachable from a dispatched run. Unset renders byte-identical output.

## 0.2.33

- `ciIncremental: true` no longer sets `RUSTC_WRAPPER=sccache` (sccache refuses `CARGO_INCREMENTAL=1`); incremental builds rely on the rust-cache target directory. Unset output is unchanged.

## 0.2.32

- Add opt-in `ciIncremental` (boolean, rust-hybrid only): `Swatinem/rust-cache` with `cache-workspace-crates: true`, `CARGO_INCREMENTAL=1` on the ci gate, and an `actions/cache` step for Xcode DerivedData on macOS legs. Unset renders byte-identical output.
- Add opt-in `devArtifact` (rust-hybrid only): `mac: "sign" | "none"`, `windows: "unsigned" | "none"`, `retentionDays`, plus required `macAppPath` / `windowsGlob` (optional `macEntitlements`). On push to the default branch only, the ci job uploads unsigned Windows files as `dev-windows-<sha>`; macOS legs hand the unsigned app to a separate `dev-mac-sign` job (release environment, protection rules apply) that Developer ID-signs with hardened runtime, no notarization, no admission or ownership gate, and uploads `dev-mac-<sha>`. The release-candidate lane is unchanged.

## 0.2.31

- `release-candidate` also runs ownership with `--advisory-when-pending`, so signed builds proceed while approval keys are unenrolled. The flag is inert once keys are enrolled.

## 0.2.30

- The `ci` lane runs `right-release ownership --advisory-when-pending` (needs @rightkit/release 0.2.137): until ownership approval keys are enrolled the scan asserts nothing, so CI reports findings as diagnostics instead of failing. `release-candidate` stays strict.

## 0.2.29

- Add optional `ciAllOs` manifest key (boolean, default false, rust-hybrid only). When `true`, the rust-hybrid `ci` job's matrix uses every `matrix.os` entry in declared order, with `fail-fast: false`, so each runner runs the gate and uploads its own `qa-evidence-<os>` artifact. When unset or `false`, rendered output is byte-identical to 0.2.28.

## 0.2.28

- macOS candidate targets accept self-hosted Xcode runner labels (`xcode-*`, e.g. `xcode-27`) as well as hosted `macos-*` labels.

## 0.2.27

- Add optional `qaEvidencePath` and `qaEvidenceRetentionDays` manifest keys for the rust-hybrid `ci` lane. When `qaEvidencePath` is set, the rendered workflow uploads `${{ runner.temp }}/<path>` after the gate with `if: always()`. Without the key, rendered output is unchanged.
