# @rightkit/ci

Public-repository-only GitHub Actions workflow layer for Right Suite products. The CLI `right-git` renders and installs CI lanes into `.github/workflows/` from a `.rightgit.json` manifest.

| Item | Value |
|---|---|
| Where it runs | Build and release tooling (repository CI setup) |
| Rust pair | None |
| Version | see INDEX.md |
| License | MIT OR Apache-2.0 |

## Commands

- `right-git install <repo> --lanes ci,...` writes `.rightgit.json` and renders workflows.
- Lanes: `ci`, `qualification`, `package-smoke`, `release-candidate`, `publish-npm`, `publish-package-managers`, `regenerate`, `swift-check`. The `regenerate` lane is manual-only: it runs `regenerate.script`, checks the result, and opens a pull request from a `right-git/regenerate-<run>` branch; it never writes to the default branch.
- `right-git sync` re-renders installed workflows from the manifest.
- `right-git drift --all` checks installed workflows against templates and re-checks visibility. When the manifest declares the `regenerate` lane, drift also warns (never fails) if the repository's "Allow GitHub Actions to create and approve pull requests" setting is off. It reads `gh api repos/{owner}/{repo}/actions/permissions/workflow` and prints a note instead when gh is unavailable.
- `right-git adopt` maps an existing repository's workflows onto lanes for review. With `--out <dir>` it writes the candidate templates to that directory.
- `right-git uninstall` removes every managed file.
- `right-git artifacts fetch --run <id> --out <dir> [--name <glob>] [--repo owner/repo] [--expect-sha256 <hex> [--file <path>]] [--receipt <file>] [--json]` downloads the artifacts of one workflow run through `gh`, merges them into one tree and writes a JSON receipt (see Fetch CI artifacts).

`install` and `sync` refuse private, internal and unconfirmed-visibility repositories. There is no override flag.

## Triggers: gate-dispatched, never push, pull request or schedule (GC-T25)

No rendered workflow starts on `push`, `pull_request` or `schedule` (Adrian, 2026-12-11: "i don't want auto on main either"). The `ci`, `qualification`, `package-smoke`, `swift-check` and node `release-candidate` lanes render only `workflow_dispatch` with the three required string inputs the gate sends (`gh workflow run <workflow> --ref <ref> -f request_id=... -f expected_sha=... -f expected_tree=...`): `request_id`, `expected_sha` and `expected_tree`. This is a trigger-policy change: publication, qualification, the OS and Node matrices, platform-specific testing, the check job and the release safeguards are all kept.

- **Run name.** `run-name: ${{ github.workflow }} of ${{ inputs.expected_sha }} (request ${{ inputs.request_id }})`, so the gate finds its run.
- **Inputs are checked first.** The `private-repo-guard` job's step "Validate the gate dispatch" requires `request_id` to match `^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$` and `expected_sha` and `expected_tree` to be 40 lowercase hex characters. The values reach the script only through `env`, never through the script text.
- **Every checkout of the repository takes `inputs.expected_sha`.** The `check` job's first step after its checkout, "Verify the checked-out tree is the one the gate passed", stops the job unless `HEAD` is `expected_sha` and `HEAD^{tree}` is `expected_tree`; every other job still needs `check`. Where a dispatch used to check out the ref (attached to a branch), the `ci` lane now attaches the checked-out commit to a local branch named for the dispatched ref (`git switch -C`), because `right-release` refuses a detached `HEAD`.
- **Class A is still `rightkit-gate check --commit HEAD`** in the check job. Moving Class A to the Go gate is separate work (RightKit "door"), not part of this change.
- **`ciIncremental`** keeps `seed_rust_cache` as an optional fourth input of the rust-hybrid `ci` workflow.
- **Node `release-candidate`** no longer starts on a `v*` tag push (a push-started workflow). It is dispatched with the three inputs and builds `expected_sha`. `source_revision` stays as an optional input that must equal `expected_sha` when set, so a caller that still passes it keeps working. The rust-hybrid `release-candidate` was already dispatch-only (`version`, `source_revision`, `publish`, ...) and is unchanged, as are `publish-npm` (it starts on the `release` event, not a push), `publish-package-managers`, `regenerate` and `sign-existing`.
- **Manifest `workflows`.** `custom` and `swift-host` workflows render only `workflow_dispatch` with the same three inputs, the same first-step input check, `inputs.expected_sha` checkouts, and the tree check as the first step after the checkout; `on.push` and `on.pull_request` stay valid and are not rendered. Their artifact token `{sha}` renders `inputs.expected_sha`, and `RIGHT_GIT_EXPECTED_SHA` is set in the job environment; `github.sha` in a script is the dispatched ref's tip, which is not necessarily the built commit. `dispatch-matrix` workflows were already dispatch-only and keep their own inputs.
- **Concurrency.** See the `concurrency` entries below.

## RightKit check job (ci, qualification, package-smoke, release-candidate, swift-check, publish-npm)

Each lane that compiles or tests renders a `check` job right after `private-repo-guard`, and every other job of that workflow needs it, directly or through a job that does. Nothing builds or qualifies a tree the check refused (pipeline invariant P1, rightkit#833).

- **What it runs.** `actions/checkout` of `inputs.expected_sha` (the revision, tag or dispatched source the lane builds) at depth 2 (`persist-credentials: false`; the gate-dispatched lanes then verify the tree, see above), `setup-node` (first `matrix.node`), the package manager, a frozen install without lifecycle scripts (`pnpm install --frozen-lockfile --ignore-scripts`; `npm ci --ignore-scripts`; `yarn install --frozen-lockfile --ignore-scripts`), then `pnpm exec rightkit-gate check --commit HEAD`. Committed files only: no network after the install, no compile, no broker, no secret. The job runs where the workflow's guard runs, times out after 15 minutes and pins its actions like the other jobs of the same file (tags in the node lane files, commits in `swift-check` and the rust-hybrid files).
- **Dependencies.** It needs only `private-repo-guard`. `test` (node `ci`), `ci` (rust-hybrid), `qualification`, `clean-tarball`, `candidate`, `swift-check`, `publish-npm` and the release chain's `admission` jobs list it in `needs`.
- **The repository must depend on `@rightkit/release` 0.6.5 or later**, the first release with `rightkit-gate check`. Sync the new render only after the app has bumped it, or every run fails at the last step. `right-git sync` and `right-git install` read the pin from `package.json` (`devDependencies`, else `dependencies`) whenever a lane that renders the check job is declared: an exact pin below 0.6.5 is refused at stage `dependency` and nothing is written; a range, a non-registry spec or no `@rightkit/release` dependency prints a `warn:` line to stderr and the sync goes on, because the install may still resolve a new enough version. (`candidate.releaseChain` keeps its own, stricter rule: a direct devDependency pinned to an exact published version.) The install is not filtered to `@rightkit/release`: `pnpm install --filter` selects workspace projects, and in a consumer `@rightkit/release` is a registry dependency, so the filter matches no project, installs nothing and exits 0. npm and yarn call `./node_modules/.bin/rightkit-gate` by path, because `npm exec` fetches an unknown name from the registry in CI.
- **A release-candidate checks the revision it builds** (`inputs.expected_sha` in the node lane, `inputs.source_revision` in the rust-hybrid lane). Its checkout is the one shallow checkout among the jobs of an admitted revision: the check only reads the committed files of HEAD and never runs `right-release`, so it has no reachability to prove.
- **publish-npm checks the release tag it publishes.** The lane checks out `github.event.release.tag_name`, installs, rebuilds the tarball from source (`build-candidate.mjs`), runs `check-release.mjs` and publishes with `id-token: write`, so it builds and tests like the other lanes. Its `check` job checks out the same tag, has no permission beyond the workflow's `contents: read`, no environment and no secret, and the publish job needs it: a tag whose committed files the check refuses never reaches the OIDC token or the registry.
- **Stale lockfile.** The `ci` lane's check job prints the same lockfile patch as the ci job after a failed frozen install; with the check first, the ci job no longer runs when the lockfile is stale.
- **Lanes without it.** `regenerate` repairs derived files and lockfiles, which the check flags, so a red check must not block it. `sign-existing`, the `supersede` job and `regenerate` are admitted by `@rightkit/release` (`right-git-ci-only`) only in their exact rendered shape, `needs: [private-repo-guard]`. `publish-package-managers` builds and tests nothing: it installs, syntax-checks the committed Homebrew formula and opens a tap pull request, or submits a WinGet manifest, for a version that is already released. Workflows under the manifest's `workflows` block render no check job (their triggers changed, see "Triggers").
- **Breaking render change.** Every `ci`, `qualification`, `package-smoke`, `release-candidate`, `swift-check` and `publish-npm` render changes (a new job and a `check` entry in `needs`); there is no manifest flag. `right-git drift` on a synced repository shows exactly that job, and the `needs` lines. The hash-pinned renders in `render.test.mjs` were taken again, and each is also kept against its previous hash with the job removed. 0.5.0 changes the same renders again (triggers, inputs, checkout `ref`, tree step), so a consumer that pins rendered hashes takes them again.

## Job limits (all lanes)

Every job has its own `timeout-minutes`, a plain number in the template, and the limits along the longest chain of `needs` add up to 60 minutes or less. No input raises a limit.

| Lane | Limits (minutes) |
|---|---|
| every lane | `private-repo-guard` 2; where the lane renders them, `check` 15 and `supersede` 5 |
| `ci` (node) | `test` 43 |
| `ci` (rust-hybrid) | `ci` 38 (one recorded seeding run may get more, see `ciSeed` below), `gate-home-prune` 5 |
| `qualification` | `qualification` 28; `schema`, `security`, `hardening`, `conformance` 15 each |
| `package-smoke`, `release-candidate` (node), `swift-check` | `clean-tarball`, `candidate`, `swift-check` 43 |
| `publish-npm` | `publish-npm` 20 |
| `publish-package-managers` | `homebrew` 15, `winget-token` 5, `winget` 20 |
| `regenerate` | `regenerate` 58 |
| `sign-existing` (rust-hybrid) | `sign-existing` 30 |
| a `workflows` entry | `private-repo-guard` 2; `plan` 5 and `collect` 10 unless the entry sets `plan.timeoutMinutes` or `collect.timeoutMinutes`; the work jobs `timeoutMinutes`, by default what is left of 60 (58 for `custom` and `swift-host`, 53 for `dispatch-matrix`, 43 with `collect`) |

A `workflows` entry whose limits add up to more than 60 is refused when the manifest is validated, and the message says the highest `timeoutMinutes` that fits (OWNER-DECISIONS G16). The work jobs of a `dispatch-matrix` workflow run side by side, so the chain is guard, plan, one work job, collect.

Not covered yet: the rust-hybrid `release-candidate` lane (`admission` and `candidate` have no limit; no measured run of it was available). G16 governs each dispatch of it until then. `job-limits.test.mjs` names it and fails when that changes.

## Seeding the gate's home: one longer run, recorded (`ciSeed`, rust-hybrid)

The rust-hybrid `ci` job stops at 38 minutes and saves the gate's home only when it succeeded. An app whose cold build takes longer could therefore never save a home: every run cold, stopped, nothing saved. The way out is one run with a higher limit. A run over 60 minutes is Adrian's alone to approve (OWNER-DECISIONS G16), so the higher limit is never an input and never a standing number. It is one entry in `.rightgit.json`, rendered into the workflow by `right-git sync`, in a reviewed commit of the app:

```json
{ "ciSeed": { "timeoutMinutes": 73, "approvedBy": "Adrian", "quote": "<his words approving a run of 95 minutes>", "issue": "bogusyogi/orthic#36", "expires": "2026-12-15" } }
```

The route, in order:

1. **The app first shows its cold build cannot be brought under 38 minutes** (fewer legs per run, workspaces split across jobs). That is the app's own work.
2. **The app lead asks Adrian** for one seeding run, with a measured estimate of the whole run. `timeoutMinutes` is the `ci` job's limit, not the run's. The jobs run one after another, guard 2 + check 15 + `ci` + prune 5, so the run he approves is `timeoutMinutes` + 22: an approved run of 95 minutes means `timeoutMinutes` 73 at most, not 95. With `ciAllOs` every OS leg gets the limit, so the estimate is the slowest leg's. The seeding job prints both numbers.
3. **The `ciSeed` commit is proposed on the board** (`issue` names where his words stand). `approvedBy` is a string anyone can type, so the reviewer checks the quote against that source before the commit lands.
4. **The lead posts the seeding dispatch before starting it:** this workflow, on the default branch, with `seed_rust_cache=true`. No other dispatch of the default branch is started while the seeding run is going: a newer dispatch's `supersede` job cancels an older run that has not started, has a failed job, or, where three green runs exist, is younger than 0.7 of their median (`supersede.mjs`), and a cancelled seeding run has spent the approval.
5. **The entry is removed in the first commit after the seeding run succeeds.**

What the code holds:

- **One first attempt per dispatch, not one run.** The `ci` job's limit renders as an expression that gives `timeoutMinutes` only to a dispatch with `seed_rust_cache`, on its first attempt (`github.run_attempt == 1`; a re-run reuses the inputs and would be a second run over 60), of the default branch's own tip (the one run that saves the home). Every other run keeps 38. The code cannot count dispatches: until `expires`, each new seeding dispatch of the tip is a first attempt and gets the limit again. So the one run is held by rule: a second seeding dispatch, after one that failed, timed out or was cancelled, needs Adrian's words again. A dispatch of another branch runs that branch's own workflow file, so the code binds the default branch only; elsewhere G16 holds by rule.
- **The last day, inside the run.** The seeding job's first step compares today (UTC) with the rendered `expires` and stops before the checkout once it has passed (`RK_SEED_EXPIRED`). `sync` and `drift` alone would not do: they run only when someone runs them.
- **The last day, in the manifest.** `validateManifest` refuses an entry whose `expires` has passed or is more than 7 days ahead, an `approvedBy` other than "Adrian", a missing quote or issue, and a `timeoutMinutes` that is not above 38 or is over 360. After its day the manifest is refused until the entry is removed.
- Without `ciSeed` the limit is the plain 38 and no seeding step is rendered. With it and without `ciIncremental`, the `seed_rust_cache` input is rendered for this purpose only.

## Default branch

No workflow renders a `push` trigger any more (GC-T25), so `defaultBranch` no longer renders a branch filter. The key stays valid and still sets (a) the remote ref the `ci` and `release-candidate` check jobs fetch for the gate's merge-base rules (`refs/remotes/origin/<branch>`) and (b) the rust-hybrid `release-candidate` admission check (`refs/heads/<branch>`), for a repository whose default branch is not `main`. Unset, it is `main`. What counts as the default branch at run time (the supersede job, the cache saves, the concurrency groups) is the repository's own `github.event.repository.default_branch`, not this key.

## Checkout options (all lanes)

Opt-in `checkout` block applied to every `actions/checkout` step the manifest renders. Unset, `{}` or `longPaths: false` with no `sparse`, the rendered workflows are byte-identical.

```json
{ "checkout": { "longPaths": true, "sparse": ["packages/", "examples/SliceApp"] } }
```

- `longPaths: true` renders a step directly before each checkout: `if: runner.os == 'Windows'`, `shell: bash`, `git config --system core.longpaths true`. It is the documented workaround for `Filename too long` on Windows runners (actions/checkout issue 242 recommends setting `core.longpaths` before the checkout step). Linux and macOS legs skip it, so matrix jobs stay one definition.
- `sparse` renders `sparse-checkout: |` (one directory per line) and `sparse-checkout-cone-mode: true` into each checkout of the repository itself, merged with any existing `with:` inputs. Cone mode always keeps root-level files. Entries are unique safe relative directory paths (no `..`, whitespace, leading `/` or expression syntax). Use it when only part of the tree is needed, or to skip paths that cannot exist on Windows at all. Checkouts of another repository (such as the Homebrew tap) are never sparse.

## Optional QA evidence upload (rust-hybrid)

Set `qaEvidencePath` in `.rightgit.json` to upload the gate's QA output as a workflow artifact. The path is relative to `$RUNNER_TEMP`; the rendered step uses `${{ runner.temp }}/<path>`. Absolute paths and expression syntax are rejected.

```json
{
  "profile": "rust-hybrid",
  "gate": { "path": "scripts/gate.sh" },
  "qaEvidencePath": "pulse-hub-qa",
  "qaEvidenceRetentionDays": 14
}
```

- The step runs after the gate with `if: always()` and `if-no-files-found: ignore`.
- Artifact name: `qa-evidence-${{ matrix.os || runner.os }}-${{ github.run_attempt }}`.
- `qaEvidenceRetentionDays` is an integer from 1 to 90 and defaults to 7. It requires `qaEvidencePath`.
- Omit the key and the rendered `ci.yml` is unchanged.

## Full validation on every OS (rust-hybrid)

Set `"ciAllOs": true` to run the rust-hybrid `ci` gate on every `matrix.os` runner instead of one. Runners run in declared order with `fail-fast: false`. Each leg uploads its own artifact, because the QA artifact name already includes the runner label.

```json
{
  "profile": "rust-hybrid",
  "matrix": { "os": ["xcode-27", "windows-2025"], "node": ["26.15.0"] },
  "ciAllOs": true
}
```

Omit the key, or set it to `false`, and the rendered `ci.yml` keeps one runner, preferring the first `windows-*` entry. `ciAllOs: true` is rejected for other profiles.

## One door (rust-hybrid)

The `ci` job (and the `regenerate` lane's re-check) runs exactly one build step: `rightkit-gate --to compile` from the installed `@rightkit/release`. The gate runs class A first, then every compile, lint and test scan, through the RustRight gate built on the runner (`gate ci`: one process, no resident service, its home under `$RUNNER_TEMP`). `gate.path` only names a file whose change counts as a Rust change; the repository's own script never runs. `gate.shards` and `gate.quick` are gone and are refused.

## The gate's home and `ciIncremental` (rust-hybrid)

Each job that calls the door also builds `gate-standard` from the same pinned checkout. It writes the absolute path and SHA-256 to `GATE_HOME/floor.json` before admission. This file stays outside the restored cache. Sync the app’s `gate.json` to include the standard check before adopting the generated workflow.

The door hands every compile to the RustRight gate, and the gate builds under `GATE_HOME` from its own copy of the commit, never in the checkout's `target` folder. So each job that calls the door (the check job, the `ci` job, the `regenerate` re-check) first builds the gate from one pinned commit of `bogusyogi/rustright` (`RUSTRIGHT_GATE` in `manifest.mjs`) with a pinned Go, and sets `RK_GATE` and `GATE_HOME` (`$RUNNER_TEMP/gate-home`). The `ci` job keeps `gate-home/cache`, `gate-home/artifacts`, `gate-home/builds`, `gate-home/cargo-build`, `gate-home/state/local-identities.json`, and Cargo's registry and git folders together. RR-02 shares intermediate files in `cargo-build` and records which source owns each local package in `state/local-identities.json`. The gate keeps the source copy and index under `builds/<repository>` and separates final outputs by workspace under `builds/<repository>/out/<workspace>`. It is restored from the newest entry with the same OS, gate commit and toolchain; the toolchain in the key is each `rustCache.workspaces` folder's own `rustc -Vv`, because a workspace's `rust-toolchain.toml` applies only inside it. A new entry is saved only when the job succeeded, on a dispatch of the default branch that builds the ref's own tip (`inputs.expected_sha == github.sha`), and only when the gate compiled something; a failed or stopped job, a gate dispatch of an older commit or of another ref saves nothing. A separate `gate-home-prune` job (needs `ci`; the same default-branch tip dispatches only; `actions: write` and nothing else; no checkout, no repository code) runs only after every ci leg succeeded, keeps the newest entry of each OS, gate commit and toolchain and deletes the rest. The `ci` job keeps `contents: read`. The `regenerate` lane restores the newest entry of its OS and gate commit and never saves. There is no `Swatinem/rust-cache` step in `ci` or `regenerate`, and no `CARGO_INCREMENTAL` or `CARGO_PROFILE_*` line: the gate gives a step only the machine's own variables and the ones `gate.json` declares.

`"ciIncremental": true` adds two things. A miss stops the job (D15) before the gate is built; the only cold build is an owner-approved seeding run, `ci.yml` dispatched with `seed_rust_cache: true`, on any ref (a toolchain or gate change is admitted by dispatching its own branch), and only the default branch saves. There is no label or push route to a cold build. It also caches `~/Library/Developer/Xcode/DerivedData` on macOS legs (key: runner + `Cargo.lock` + `Package.resolved` + `project.pbxproj` hash). Without it a miss builds cold and says so (`RK_CACHE_COLD`). It no longer sets `CARGO_INCREMENTAL`. `rustCache.keySuffix` has no effect on the `ci` job.

There is one build (GATE-CONTRACT GC-A15, bogusyogi/rightkit#2053). The release-candidate lane is the only CI build: it produces the signed, notarized candidate. The former `devArtifact` block and `candidate.devQualification` were removed in 0.4.0, and a manifest that still carries either is refused with a message that names this change.

- The `~/Library/Developer/Xcode/DerivedData` cache helps only builds that use Xcode's default derived data location. A gate that passes its own `-derivedDataPath` writes outside that directory and gets nothing from the cache; use the default location, or cache the custom path in the gate.

## Sign an existing artifact (rust-hybrid, `sign-existing` lane)

For a public repository whose signing must run on protected CI, but whose artifact was already built and qualified by an earlier run. The lane never rebuilds, never uses `--release` and never notarizes.

```json
{
  "lanes": ["ci", "sign-existing"],
  "signExisting": {
    "macSignManifest": "build/sign-manifest.json",
    "macPayloadMetadata": "payload.json",
    "environment": "release"
  }
}
```

- `macSignManifest` (repository-relative) and `macPayloadMetadata` (relative to the extracted artifact, and outside every signed bundle: `right-release sign-mac-files` refuses metadata inside a signed `.app`, because refreshing it after signing would break that signature) are the each names a file the lane reads; `environment` is optional and defaults to the signing environment (`release`). `matrix.os` needs a macOS runner; the first one is used.
- Invoke it from the default branch: `gh workflow run sign-existing.yml -f run_id=39001031529 -f artifact=12089612527 -f source_sha=59f451ae`. `artifact` is a numeric artifact id or an artifact name (all digits means id). `source_sha` is 7 to 40 lowercase hex characters and must be a prefix of the run's full head sha.
- The job refuses, before it downloads the artifact or reads a secret, unless the GitHub API shows that the run belongs to this repository, was built from it (not a fork), completed successfully and has a head sha starting with `source_sha`; that exactly one unexpired artifact of that run matches and records the same run, head sha and repository; and that the source commit is an ancestor of the signing revision (the default-branch commit that runs the job, which also supplies the signing code and sign manifest).
- The artifact must hold one zip (extracted with `ditto`) or a plain file tree. The job signs it with `right-release sign-mac-files`, then uploads `signed-<artifact name>-<sha>` containing the signed zip (same layout), `sign-evidence.json` and `source-verification.json`. It uses the three Developer ID secrets (`APPLE_CERTIFICATE_BASE64`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_KEYCHAIN_PASSWORD`) and a temporary keychain, with `contents: read` and `actions: read` only. Needs a `@rightkit/release` that ships `right-release sign-mac-files` (the release published with bogusyogi/rightkit#2053) as a dependency. Unset, nothing changes.

## Cache keys and concurrency (rust-hybrid)

Both keys are opt-in; unset, the rendered workflows are byte-identical.

- `rustCache.keySuffix` (1 to 64 characters: letters, digits, `.`, `_`, `-`; starts with a letter or digit) renders `key: <lane>-<suffix>` into the Swatinem/rust-cache step of `release-candidate`, the only lane that still has one (`ci` and `regenerate` carry the gate's home instead). Swatinem/rust-cache does not re-save a cache on an exact key hit (third-party behavior, not verified in this repository). To rotate the cache, change the suffix, which gives it a new key.
- `concurrency` (requires lane `ci`; both profiles). The rule is one CI run in progress per repository. By default (`mainPushes: "cancel"`) the ci workflow renders a `supersede` job, the only job with `actions: write`, which runs `supersede.mjs`: a newer gate dispatch on the default branch cancels an older dispatched run (`event=workflow_dispatch`, same branch) of the workflow that never started, has a failed job, or is younger than `graceFraction` (default 0.7) of the median duration of the last `medianWindow` (default 10) successful runs. An older run past that point is left to finish, and the new run's `ci` job waits for it through a job-level group with `cancel-in-progress: false`. The workflow-level group of a default-branch dispatch is its own run id (never cancelled by the workflow), and of a dispatch on any other ref `<workflow>-<expected_sha>` with `cancel-in-progress: true`, so a retry of one commit cancels its older run and a different commit's qualification is never cancelled by it. The `supersede` job renders `if: github.event_name == 'workflow_dispatch' && github.ref_name == github.event.repository.default_branch`.
- `concurrency.mainPushes: "queue"` is the opt-out (the key keeps its name; it now means default-branch dispatches): default-branch dispatches share one group per ref and run to completion, no `supersede` job is rendered, and a non-empty single-line `concurrency.reason` is required (the manifest is invalid without one). The reason is rendered as a YAML comment above the `concurrency` block. `graceFraction` and `medianWindow` are not allowed with `queue`. The publish workflow never cancels.

```json
{
  "profile": "rust-hybrid",
  "rustCache": { "workspaces": ["engine"], "keySuffix": "2026-10" },
  "concurrency": { "mainPushes": "queue", "reason": "deploys must see every main commit built in turn" }
}
```

## Private Swift packages (ci, qualification, release-candidate, regenerate lanes)

Set `swift.privatePackages` to let a public repository's workflows fetch a private Swift package, for example `example-org/private-swift-package`:

```json
{
  "profile": "rust-hybrid",
  "swift": { "privatePackages": [{ "host": "github.com", "secret": "RIGHTKIT_SWIFT_TOKEN" }] }
}
```

- `host` is a bare host name, unique within the list (at most four entries). `secret` is a GitHub Actions secret name (letters, digits, `_`; not starting with a digit or `GITHUB_`). The manifest needs at least one of the lanes `ci`, `qualification`, `release-candidate`, `regenerate`.
- The secret must be a fine-grained token with `contents: read` on the private package repository only, and nothing else. The repository owner provisions it; the workflow never prints it.
- One implementation renders everywhere. The configure step runs right before the first build or test step of the job. It writes `~/.netrc` (`machine <host> login x-access-token password <token>`, mode 600) and a job-scoped `git config --global url."https://x-access-token:<token>@<host>/".insteadOf "https://<host>/"`. The token reaches the step through `env` (`${{ secrets.<NAME> }}` in an `env:` block), never the run script.
- It refuses to run when `~/.netrc` already exists, so a persistent self-hosted runner's own file is never overwritten. The cleanup step runs with `if: always()` after the last build or test step of the job, removes the `~/.netrc` and the git rewrite it created, and leaves a pre-existing file alone.
- Any code that runs between the configure and cleanup steps in that job can read the token. Keep the token read-only.
- Unset, the rendered workflows are byte-identical to earlier versions.
- A run from a fork gets no secrets, so the configure step fails with a message that names the secret.
- Rendering the steps into a workflow triggered by `pull_request_target` or `workflow_run` throws; no shipped template has either trigger.

Which jobs get the steps, and why each is safe:

| Lane (workflow) | Job | Position | Triggers and why it is safe |
| --- | --- | --- | --- |
| `ci` (both profiles) | `ci` (rust-hybrid), `test` (node) | rust-hybrid: before the gate, cleanup after it. node: after install, cleanup is the last step | `workflow_dispatch` only (the gate's three inputs; rust-hybrid with `ciIncremental` also `seed_rust_cache`) |
| `qualification` (node) | `qualification` (runs `test:all`) | after the ownership step, cleanup right after `test:all` | `workflow_dispatch` only, as ci. `schema`, `security`, `hardening` and `conformance` stay secret-free; `security` is a secret-egress suite |
| `release-candidate` (both profiles) | `candidate` | rust-hybrid: before "Build unsigned release candidate", cleanup right after "Check unsigned release candidate". node: after the ownership step, cleanup after `check-release.mjs` | rust-hybrid: `workflow_dispatch` only. node: `workflow_dispatch` only (the gate's three inputs, optional `source_revision`; no tag push). Dispatch needs write access, and this job holds no signing credential. The admission, signing, installed-qualification and publish jobs never get the steps |
| `regenerate` (both profiles) | `regenerate` | before the regenerate script, cleanup after the test or gate step and before the pull-request step | `workflow_dispatch` only. The cleanup runs before `git push`, so the push never runs under the `insteadOf` rewrite |

Never rendered: `package-smoke` (a clean-room tarball check), `publish-npm` and `publish-package-managers` (publishing credentials), and the release chain's `windows-sign`, `macos-sign`, `installed-qualification` and `publish` jobs (signing and publish credentials). Their output is the same with and without `swift.privatePackages`.

Release policy. `@rightkit/release` enforces the `right-git-ci-only` policy over the rendered workflows (`validateHostedWorkflows` in `release.mjs`). It refuses a managed workflow that references any secret outside an allowlist. The allowlist admits the `swift.privatePackages` secret only on its `RIGHT_GIT_PRIVATE_TOKEN_<n>: ${{ secrets.<NAME> }}` env line, inside the "Configure private Swift package access" or "Remove private Swift package access" step, of these jobs: `ci.yml` jobs `ci` (either profile) and `test` (node profile); `qualification.yml` job `qualification`; `release-candidate.yml` job `candidate`; and `regenerate.yml` job `regenerate` (`SWIFT_PRIVATE_JOBS`, `release.mjs:86-91`). Each reference also needs its lane listed in `.rightgit.json` and no `pull_request_target` or `workflow_run` trigger. `workflow_dispatch` is allowed only in `release-candidate.yml` and `regenerate.yml` (`swiftPrivateSecretRefusal`, `release.mjs`).

## Named workflows: custom, swift-host and dispatch-matrix

The `workflows` block renders named workflow files beside the lane files (`right-git sync`, `drift` and `uninstall` treat them like lane files; the file starts with the managed marker). Each entry has a `kind`. Every kind renders: top-level `permissions: contents: read`, a `private-repo-guard` job that every job needs, actions pinned to commit SHAs, `persist-credentials: false` on every checkout, the shared ownership scan (skipped on Linux runners, which ownership approval does not support) after the pinned package-manager install, and no `secrets` reference. Steps may not mention `secrets` or interpolate untrusted event data (`github.head_ref`, `github.event.pull_request.*` and similar); `workflow_dispatch` inputs reach scripts as `RIGHT_GIT_INPUT_<NAME>` environment variables. The node and package-manager setup, install and ownership steps come from the manifest's `matrix.node[0]` and `packageManager`, so a sparse checkout must keep `package.json`, the lockfile and whatever the install needs (cone mode keeps root files).

Common fields: `file` (default `<name>.yml`; never a built-in lane filename), `on` (`push` and `pull_request`: `true` or `{ branches, paths }`, accepted and not rendered; `workflow_dispatch: true`; a `custom` or `swift-host` workflow renders `workflow_dispatch` with the gate's three inputs whatever `on` declares), `concurrency` (`{ group, cancelInProgress }`, rendered as `<group>-${{ inputs.expected_sha }}` for `custom` and `swift-host`, `<group>-${{ github.ref }}` for `dispatch-matrix`), `checkout` (`{ sparse, longPaths }`, replaces the global `checkout` for this workflow), `timeoutMinutes` (the limit of the workflow's work jobs; see "Job limits" above for its default and its highest value).

**`custom`** (Orthic-Labs/rightkit#465): `runsOn` (one label or several, which become a matrix), `toolchain` (`rust`: `stable`, `beta`, `nightly` or an exact version, rendered as the pinned `dtolnay/rust-toolchain` `toolchain:` input; `swift`: see below), `steps` (`{ name?, shell: bash|pwsh, workingDirectory?, run }`) and `artifact` (`{ name, path, retentionDays 1-90 (default 14), ifNoFilesFound error|warn|ignore (default error), when success|always }`). Artifact names accept the tokens `{sha}`, `{run_id}`, `{run_attempt}`, `{os}` and `{matrix.<key>}`; with several runners the name must carry `{os}`.

```json
{ "workflows": { "render-windows": {
  "kind": "custom", "file": "render-windows.yml", "runsOn": "windows-2025",
  "on": { "push": { "branches": ["main"], "paths": ["render/**"] }, "workflow_dispatch": true },
  "concurrency": { "group": "render-windows", "cancelInProgress": false },
  "checkout": { "sparse": ["render"], "longPaths": true },
  "toolchain": { "rust": "1.91.0" },
  "steps": [{ "name": "Unit tests", "shell": "pwsh", "workingDirectory": "render", "run": "cargo test --release" }],
  "artifact": { "name": "swiftright-render-{sha}", "path": "render/target/release/render.dll", "retentionDays": 30 }
} } }
```

**`swift-host`** (Orthic-Labs/rightkit#437): `os` (for example `["windows-2025", "macos-15"]`, rendered as a matrix), `packages` (one `swift test` step per package directory), optional `swiftArgs` (plain options such as `--parallel`), `toolchain.swift` (required when `os` has a Windows runner) and an optional `artifact`. `on` defaults to push on the default branch plus `pull_request`.

**`dispatch-matrix`** (Orthic-Labs/rightkit#437): `on.workflow_dispatch: true`, `inputs` (`{ description, type string|boolean|choice, default, required, options }`), `plan` (`{ shell, run, runsOn?, workingDirectory?, timeoutMinutes? }`; the script writes `matrix=<JSON>` to `$GITHUB_OUTPUT`), `jobs` (up to 6 per-item jobs `{ id, runsOn, toolchain?, steps, artifact? }`, each run once per matrix entry, artifact names carrying `{matrix.<key>}`) and an optional `collect` job (`{ runsOn?, download: { pattern, path }, steps, timeoutMinutes? }`, which runs after the item jobs and only when the guard passed).

**`swift-toolchain` step** (Orthic-Labs/rightkit#436): `toolchain.swift = { version, sha256 }` renders, on Windows runners only, `<pm> exec right-release toolchain swift --version <v> --sha256 <pin> --github-env`. The installer's sha256 is verified before it runs, and `--github-env` exports what the installer changed to `GITHUB_ENV` and `GITHUB_PATH` for the later steps. The repository must depend on `@rightkit/release` (the same dependency the ownership scan needs). The step builder is exported as `swiftToolchainStep` from `workflows.mjs`.

`@rightkit/release`'s `right-git-ci-only` policy accepts only `<lane>.yml` files for the declared lanes, so a repository that declares `workflows` fails its release check until that policy also accepts the files named by `workflows` (needs an update in the release package).

## Fetch CI artifacts

`right-git artifacts fetch --run <id> --out <dir>` lists the run's artifacts (`gh api`), keeps those matching `--name` (a glob with `*` and `?`; default all), downloads each by exact name into a staging directory next to `<dir>`, and merges them into `<dir>`. Two artifacts that disagree about a file's bytes fail the fetch. `--repo owner/repo` selects the repository (default: the current checkout's). `--expect-sha256 <hex>` is verified before anything reaches `<dir>`: with `--file <relative path>` it pins that one file (the renderer DLL, for example); without it, the tree digest (sha256 over the sorted lines `<sha256>  <path>`). A mismatch, an expired or unsafe-named artifact, a symbolic link or a failed download exits 1 and leaves `<dir>` untouched. `--receipt <file>` writes the JSON receipt (`schema right-git.artifacts-receipt/1`: run, repo, name pattern, per-artifact files with sizes and sha256, `fileCount`, `treeSha256`, `pin`, `verified`); `--json` prints it.

## Entry points

No importable API. The package has no `main` and no `exports` map. The supported surface is the `right-git` bin.

## Peer dependencies

None. No runtime dependencies (Node builtins only).

## Example

```sh
pnpm add -D @rightkit/ci
pnpm exec right-git install . --lanes ci
pnpm exec right-git drift --all
```

## Known issues

- The optional `publish-package-managers` lane needs two long-lived tokens in GitHub Actions secrets. Their names and scope are in the package templates, and they are not zero-exposure. Read `docs/rules/github-access.md` in the workspace before enabling it.
- Manifest fields are charset-checked before they reach workflow YAML.
- `swift.privatePackages` renders a secret reference into the workflows listed in its section. The `right-git-ci-only` policy in `@rightkit/release` refuses any reference outside the jobs listed under Release policy above.

## Native iOS XCTest (`swift-check`)

Use `lanes: ["swift-check"]` with default `node` profile for standalone Swift validation. Existing `ci` stays optional for this profile. Configure native tools & paths in `.rightgit.json`:

```json
{
  "swift": {
    "check": {
      "runner": "macos-15",
      "xcodeVersion": "16.4",
      "projectDirectory": "ios",
      "spec": "project.yml",
      "project": "Widgets.xcodeproj",
      "scheme": "Widgets",
      "xcodegenVersion": "2.44.1"
    },
    "privatePackages": [{ "host": "github.com", "secret": "SWIFT_READ_TOKEN" }]
  }
}
```

Versions above illustrate configuration; choose exact versions provisioned on selected hosted runner. Xcode & XcodeGen must already match; missing tools or version drift fail before generation. This lane installs no native tools. `projectDirectory` is repository-relative; spec & project paths are relative to that directory. Scheme names permit letters, digits, `.`, `_` & `-`.

Lane checks out without persisted GitHub credentials, installs pinned package-manager dependencies, runs shared ownership scan, verifies native tools, configures shared private-package access, generates project, discovers available iPhone simulator, then runs Debug XCTest with `-scmProvider system` & `CODE_SIGNING_ALLOWED=NO`. Repository must directly depend on published `@rightkit/release` for ownership scan. Credentials remain step-scoped & cleanup always runs before `.xcresult` upload. Fork pull requests fail closed when declared private-package secret is unavailable. Owner provisions a read-only credential limited to required private repositories.

Only the gate's `workflow_dispatch` (request_id, expected_sha, expected_tree) triggers this lane. Workflow requests `contents: read`, pins actions to full commit SHAs & includes public-repository refusal guard. `swift.privatePackages` is optional for public-only dependencies. Omit `swift.check` & lane to preserve existing workflow bytes.
