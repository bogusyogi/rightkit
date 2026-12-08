# 3. What changes in RightKit

The full list is `matrices/file-map.csv`. This page explains the changes that are more than a deletion. Paths are inside `packages/release/` unless they say otherwise; lines are at `main` (`d2e5eae`).

## 3.1 Break the cycle first

`cli/right-release.mjs` loads the gate's own file to run `right-release check` (line 128) and starts it for `right-release hooks install` (line 136). The gate in turn starts `right-release`. That one loop is why 228 files look reachable from both commands.

`right-release check` calls the app check directly, and `hooks install` calls the hook module directly. After that, thinning the gate file cannot break a release command.

This is RD's first decision. It deletes nothing and it comes first.

## 3.2 Two new commands

| Command | What it does | From |
|---|---|---|
| `right-release scan <id> [files...]` | Runs one rule on the folder it is started in. Exits 0 for pass, 1 for findings, 2 when it could not run. `--list` prints the ids | D decision 7 |
| `right-release steps --host <h>` | Prints the step list for one host. `--verify --digest <d>` is the check of itself | D decisions 4 to 6 |

`scan` is a table from an id to a function that exists today. It adds no rule and changes none. The generator uses the same table, so a rule cannot exist without being in the step list.

The generator is today's planner with a different output:

- Every cargo call gets `--release`. Today none has it (`gate/calls.mjs`, `gate/compile.mjs`, `gate/run-calls.mjs`: the string does not occur). The gate refuses a step without it when the list is loaded, and refuses the compile when a script hides it (proof cases 4 and 5). **This changes which lints and tests run in which profile, and it is Adrian's to accept** (decision 2).
- Test binaries are built in `build` with `--no-run` and run in `tests`.
- The declared compile inputs (`compile-inputs.mjs`) become each workspace's `reads`.
- The sealed copy's version and digest go into `fingerprints`.

## 3.3 Mixed files are taken apart, not kept or deleted

| File | Lines | Keep | Remove | Why the designs differed |
|---|---:|---|---|---|
| `deterministic-scans.mjs` | 3,896 | The rules written inside it (parsers, lockfile, licence, changelog-version, path policy, oversized run scripts), the pinned tool versions, and the planner | The runner and the verdict cache | RD deleted it and kept 23 lines. R1 left it unknown. D split it |
| `gate/calls.mjs` | 87 | The feature and target matrix, as the generator's compile rows | Nothing until row parity is shown | R1 keeps, D and RD delete |
| `gate/tests.mjs` | 165 | The judge (section 2.6 of `02`) | Its process management | D deleted it whole |
| `unit-gate.mjs`, `local-publish.mjs`, `tool-build.mjs` | 1,592 | Packing, qualification, publishing | The check and compile parts become a gate run | |
| `stage-ledger.mjs` | 187 | `neutralIgnored` and `diffEntries`, which `app-check.mjs` and `windows-identity-plan.mjs` import | The ledger of what a stage wrote, and only at full parity: generated files attributed to declared staging steps, undeclared outputs and removals caught, output folders checked, symlinks, hard links and reserved paths refused, content digests recorded (T34) | D and RD deleted it whole; Gemini found the two importers; GPT found that "a step that edits the commit fails" is far less than the ledger does |
| `local-qualify.mjs`, `local-runtime.mjs` | 900 | The two-host plan and sealing | The per-host build becomes a gate run | RD deleted `local-runtime.mjs` |

## 3.4 The thin door

`bin/rightkit-gate.mjs` goes from 5,224 lines to about 400. Its packaging bodies (about 630 lines) move to release build. The maps it follows are in section 2.3 of `02`.

RD's reference file is a useful starting sketch and is not used as written: it returns success for an empty job list, passes the gate's exit codes through, and sends `compile` to a stage chosen by name.

**Before the file shrinks, what others import from it must move.** At head:

| Who | Imports |
|---|---|
| `scripts/ci/run-deterministic-scans.mjs:12` | `externalInputs` |
| `scripts/sim/door-lifecycle.mjs:21` | `main` |
| `packages/build-control-policy/src/host-gate.mjs` | Starts the file by path |
| `.github/workflows/qualify-direct.yml`, `scripts/linux-cloud-setup.sh` | Start it by path |

Flags that stay, change or go are in D's command map (its section 4.2), kept here unchanged: `check`, `install-hook` and `stage` stay; `--unit` becomes a workspace; `--changed`, `--base` and `--units-file` are accepted and say once that unchanged work is reused; `--no-broker`, `--all-units-exception`, `snapshot`, `live-scans` and `env-digest` are refused with one line each; the receipt flags wait for RR-1.

## 3.5 Exports do not break

The package exports 36 paths, and it has no wildcard export, so an app can import only those by package name. 35 of them are among the 429 files. After this design 32 are kept or edited in place, and three change:

| Export | What happens | Who imports it |
|---|---|---|
| `bin/rightkit-gate.mjs` | Thin, same path | See 3.4 |
| `door.mjs` | Rewritten, same path and same exported names | One file in the package |
| `managed-cargo.mjs` | Thin, same path. D deleted it; it has 26 importers in the package and is public | None found in the fourteen app repositories read |

`cargo-target.mjs` is imported by CodeRight, HeardRight, Legion and CutRight. It keeps its exported names and what they return.

**The export map is not the whole story.** Apps also reach package files by file path inside the installed package. SwiftRight loads `msix-repair-guard.mjs` that way, and that file is not an export. ScrapeRight imports `requireDoor` from `door.mjs` in three scripts. R2 read five app repositories and assumed an unexported file could have no app caller; it marked `msix-repair-guard.mjs` for deletion. R2.1 searched fourteen repositories by file name (gap G43).

## 3.6 RightKit's own scripts: the part no design covered

`scripts/ci/` holds 70 scripts and 19,482 lines, and 39 of them import this package. `matrices/outside-callers.csv` lists 81 files outside the package that name its files; 35 of them need work before the files they name can change.

| Script | What it takes from the package | What must happen |
|---|---|---|
| `scripts/ci/gate.mjs` (783 lines) | `planScans`, `runScans`, `scanDeferrals`, `scanFailures`, `checkArgs`, `clippyArgs` from `deterministic-scans.mjs` | It is RightKit's own gate for its own repository. It moves to `gate ci` with a step list like any other repository, or the runner cannot be deleted |
| `scripts/ci/run-deterministic-scans.mjs` | The same planner and runner, and `externalInputs` from the gate file. `publish.yml` runs it | The same |
| `rk-pipeline.mjs`, `rk-preflight.mjs`, `rk-npm-preflight.mjs`, `rightkit-dispatch.mjs` | `broker-client.mjs`, by import and by a pinned hash | Stop calling the old broker |
| `publish-admission.mjs`, `upload.mjs`, `ci-plan.mjs` | The receipt and admission files that wait for RR-1 | Move with the receipt |
| `gate.mjs`, `last-green.mjs`, `publish.mjs`, `select.mjs` | `crate-workspaces.mjs`, which D deleted | Keep the file, or move these four first |
| `.github/workflows/publish-direct.yml` | Lists 113 package files by path as a sparse checkout | Every deletion also removes a line here |

The whole inventory is `matrices/scripts-and-launcher.csv`, added in R2.1: 51 files in `scripts/`, `build-control-policy`, `packages/ci` and `packages/outdated` that import the package, call the old broker or name the gate. 26 scripts (11,327 lines) and 2 launcher files (705 lines) need a change; each row says what it imports and why.

So the step "delete the runner" is not a step inside the package. It is the step where RightKit's own repository starts using the gate. That belongs in the order of work as its own item (step 3b in `05`).

## 3.7 The host launcher

`packages/build-control-policy` (4,273 lines) holds `rightkit-host-gate`, the command the apps and Legion call. It is outside the audit's 429 files. Two things about it are part of this migration:

- It starts `bin/rightkit-gate.mjs` from the sealed copy. That keeps working with a thin door, provided the sealed copy and the Go gate on the host are a matching pair. Something must say which gate version a RightKit version needs.
- Its messages and its hook text still name the old broker's tools. They change with the cutover instructions (RR-9).

Whether the launcher stays as it is, becomes thinner, or is replaced by the gate's own install is not decided by any design. It is decision 6.

## 3.8 What goes, and when

Rewritten in R2.1. R2 had a list of 17 files to delete at once. Both reviews found it unsafe, and the wider search proved them right: one of the 17 has a caller in SwiftRight, and deleting two others would have taken three unrelated test files with them.

**Nothing is deleted "now".** The class is renamed DELETE-CANDIDATE, and a candidate is deleted only after Adrian approves the list.

| What | Files | Lines | Rule |
|---|---:|---:|---|
| Candidates | 8 | 754 | No importer in the package, not exported, no caller by file name in RightKit's scripts and workflows or in fourteen app repositories. Deleted on Adrian's approval |
| Verify first | 15 | 2,115 | A caller was found, or the designs disagree, or the file is release code whose capability may still be wanted (decision 11) |
| After a cut step | 54 | 9,332 | Each row of the file map names what the code does today, which of its names kept files still import, who replaces it, the tests that prove the replacement, and the condition that must be true |
| Held | 25 | 4,230 | Waits on something outside RightKit |

What R2 got wrong in the 17, file by file:

| File | R2 | R2.1 | Why |
|---|---|---|---|
| `msix-repair-guard.mjs` | Delete now | Keep | SwiftRight imports it by path |
| `release-qa-fixtures.mjs` | Delete now, with its tests | Keep | It is a helper for two live tests of listing reuse and cache poisoning |
| `node-check-cache.mjs` | Delete now, with its tests | After step 3 | `checker-closure.test.mjs` tests other things and imports it |
| `pipeline-receipts.mjs`, `verifier.mjs` | Delete now | Verify | Read against the receipt and authorisation work first |
| `asr-artifact-adoption.mjs`, `android-dev.mjs`, `ios-dev.mjs`, `install-tauri-devid.mjs` | Delete now | Verify | Release-side capabilities; Adrian says whether each is retired |

**Tests are not lost with files.** A test file is removed only if every module it imports is removed. 24 of the 54 files that go after a cut step are imported by a test that also tests something kept; those tests are moved, not deleted (column `tests_shared`; T83).

**No kept file is left importing a deleted one.** R2 had two such edges, both into `stage-ledger.mjs`. The file map now has none, and the check is part of how the map is built.

**Conditions are objective.** R2's usual condition was "after the cut step named, when the gate does this work", which GPT rightly called circular. Each row now names tests by id and a condition a reader can check.

## 3.9 Seven things dropped on purpose

D's decision 16 lists seven behaviours that are not carried over, among them negative-result caching, the early start of packaging, and the quiet-test lease. GPT asks that none be dropped before its replacement is measured. Both are right about different halves: the list stands as the proposal, and each item is dropped only after the shadow period shows what it cost (decision 9). The early package start is the one most likely to matter.

## 3.10 Boundaries, so the web does not grow back

No file moves during the cut. A folder tree is the nicer picture; it would also bury the real deletions under about 350 renames in signing code. Instead each file is assigned an area, and one rule, itself a Class A check on RightKit's repository, says which area may import which (D section 7). Folders can follow later.
