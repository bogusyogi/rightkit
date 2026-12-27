# RightKit preflight

All four public routes start with the same required checks on the selected commit. Use `--to preflight` for checks alone, `--to compile` for checks and a local build, `--to ci` for checks and local compilation before dispatch, or `--to ci-only` for checks and direct dispatch with no local compile. CI eligibility and the private-repository restriction remain with the launcher and gate. A planned command, dispatch or cached preflight pass cannot substitute for a successful native run.

The missing link was in `gate.json`. Its syntax and contract tests could pass even when `scripts/preflight.mjs`, invoked separately in hosted CI, would reject the same tree. The mandatory `repository-preflight` check now runs the full rule set in the gate's own committed copy. It checks the selected SHA, supplies the same first parent as hosted CI to the frozen publication rules, and rejects missing history. The selector, shard planner, command builder and package secret scanner run without executing the planned commands. Output gives the base, command counts per host and scan count. No dispatch, compilation or package installation occurs in these checks.

## Runner prerequisites

Both the candidate producer and each packaged consumer must fetch the RightKit commit with its first parent and install the locked release dependency closure before invoking the gate. Use the existing CI preparation command `pnpm install --filter rightkit-shared --filter @rightkit/release... --frozen-lockfile --ignore-scripts`. RustRight's isolated copy has a Git object link back to that checkout. Only the installed parser is resolved there through the existing release loader. Files under test and the Git comparison come from the selected copy. A missing TOML parser fails preflight.

## CI job inventory

Every committed workflow job appears once below. The repository rule refuses a new, renamed, removed or duplicate row. Early checks include the existing manifest rules, gate checks and workflow contract tests. A row with only structural coverage deliberately leaves its external work on its runner. Triggering a separate diagnostics, publication or readback workflow is never part of preflight.

| Workflow | Job IDs | Checked before compilation | Evidence that needs a runner |
| --- | --- | --- | --- |
| ci.yml | private-repo-guard, plan | Dispatch only, SHA, parent, host selection, one-wave limits, command plans | Repository visibility, authenticated event, SHA and tree binding |
| ci.yml | shards-windows, shards-macos | Unit selection, manifest and lock references, expected native command arguments | Actual target builds, tests, exit codes and command reports |
| ci-closure.yml | private-repo-guard, plan, hygiene, closure-windows, closure-macos, summary | Same guard and hygiene as ci.yml, closure selection, one-wave limits, command plans | Dependent compiles, exit codes and command reports |
| ci.yml | hygiene | EOL, script scope, dependency versions, selected secret scan | Cargo resolution, formatter, fresh patch output |
| ci.yml | ownership, publish-route | Source copies, frozen content, publication route tests and recipe checks | Runner evidence of ownership and authorized publication route |
| ci.yml | mark-green-windows, mark-green-macos, summary | Exact plan and runner command regression, summary and green marker contracts | Complete same-attempt reports, artifacts and green-marker writes |
| android.yml | cargo-ndk-check | Manifest and lock references | NDK build and Android toolchain |
| check-live-consumer.yml | consume | Live consumer contract tests | A stranger's project built from the live registries |
| chrome-native-diagnostic.yml | diagnostic | Workflow inventory | Native Chrome execution |
| chrome-pins.yml | record | Workflow inventory | Chrome download, hash and recording |
| ffmpeg-windows.yml | build | Workflow inventory | Windows binary production |
| measure-build.yml | plan, measure | Build measurement contract tests | Times of real builds; publishes nothing |
| release-app.yml | package | Dispatch only, secrets per step, no stored output, upload off by default | Signing, notarizing, packaging, authorized upload |
| publish-app.yml | retired, publish | Workflow inventory | Actual route refusal or authorized publication |
| publish-direct.yml | upload | Receipt contract tests | Actual baseline and upload |
| publish-crate-owner.yml | plan, publish, check | Owner route contract tests | Lint, tests and package of each crate on its systems; the proof, the packed file, registry and credentials |
| publish-npm-owner.yml | proof, publish, check | Owner route and manifest contracts | Tests and install of each package on its systems; the proof, registry, credentials and provenance |
| publish-owner.yml | verify, publish | Publish-route checks | Independent verification, owner authorization and publication |
| publish-relay.yml | relay | Workflow inventory | Scheduled or completed-run event and relay |
| publish-reviewed.yml | seal-check, upload | Reviewed workflow and route contracts | Actual seal, authorized upload and registry result |
| publish-swift.yml | verify, tag | Version pins and workflow inventory | Native verification and tag creation |
| publish.yml | guard, scans, plan | Version pins, recipes, closure and publish-route checks | Actual admission and artifact scans |
| publish.yml | build-swap, sign-swap, build-credentials-helper, sign-credentials-helper | Workflow inventory | Native helpers and signing |
| publish.yml | pack, verify, verify-linux, qualified | Source closure, manifest and evidence contracts | Packaged contents, platform verification and qualified artifacts |
| qualify-existing-swift.yml | qualify | Workflow inventory | Existing Swift release qualification |
| qualify-fs.yml | candidate, native | Package and version checks | Actual candidate and native filesystem behavior |
| qualify-runtime.yml | candidate, measure, qualify | Package and version checks | Candidate behavior and runtime budget measurement |
| r22-qualification-proof.yml | candidate-admission, packaged-launcher, qualified | Engine pin parity, stored archive and gate acceptance contracts | Package once, consume the same bytes on both hosts, verify both reports |
| registry-admin.yml | admin | Workflow inventory | Registry state and authorized administration |
| registry-readback.yml | provenance, consumer | Workflow inventory | Actual registry provenance and clean consumer |
| repair-hygiene.yml | private-repo-guard, hygiene | Manifest and lock checks | Visibility, native tool invocation and repair patch |
| reviewed-registry-readback.yml | provenance, consumer | Workflow inventory | Reviewed artifact provenance and clean consumer |
| supplement-archive-scan.yml | archive-scan | Workflow inventory | Scan of the actual archive |

## Regression boundaries

The [acceptance ledger](gate-acceptance/README.md) maps the RustRight archive observations to behaviors. For this layer the repeatable failures are skipped repository rules, stale or missing comparison bases, accidental push CI, unmatched gate pins, selecting every unit unexpectedly, job waves exceeding the dispatch budget, missing selected-file scans and mismatched release or target arguments. The command regression uses the same native argument transformation as the runner. One machine target still needs distinct native command arguments. Reintroducing separate target directories for each request would violate the current machine policy.

Use `node --test scripts/ci/gate-preflight.test.mjs scripts/ci/ci-plan-command-coverage.test.mjs scripts/ci/ci-plan-selection.test.mjs scripts/ci/push-range.test.mjs` for focused regression tests. The managed run also checks the whole repository on the selected commit. Ordinary worktree diagnostics cannot certify a commit. The gate engine owns cache identity, target leases, cancellation, log streaming and machine-wide concurrency. A passing repository rule cannot certify those behaviors, installation, signing, provenance or publication.
