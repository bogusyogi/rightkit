# R2.2 migration checkpoint 0 — December 7, 2026

Qualification only. Base: PR #2118 head a724c0a8df3987bd65f8710d6790a5919319c07e (main base 932145e06625b0f702210f71401e6b07b9ceafcf). RustRight producer pinned to 3a2d0bb4b01343dbac2d5b9525caf9e22094d346. Main and installed hosts untouched. Audit pack unchanged; all 24 checksums pass. All 429 mapped package files exist; snapshot-check.mjs has 456 lines versus the audit's 454. The pack's LOCATION.md also records a version file change. No deletion or stage switch attempted.

## Stop: audited cut step 0a contradicts executable behavior

- 03-RIGHTKIT-EXTRACTION.md §3.1 and 05-ORDER-OF-WORK.md step 0a propose replacing the `right-release check` call into the legacy gate with app-check.main directly. At this head, bin/rightkit-gate.mjs:3891–4028 executes app rules, deterministic Class A scans, RightKit-specific preflight/export effects, snapshot integrity and applicable partial-verdict semantics. app-check.main alone does not preserve them. The file map marks cli/right-release.mjs KEEP and bin/rightkit-gate.mjs REPLACE, which needs an explicit step-0a exception/clarification.
- Same section proposes directly invoking ownership-hooks.mjs for hooks install. Current gate installHook (bin/rightkit-gate.mjs:1235–1295) retires legacy hook files in multiple directories, preserves/restores foreign hooks, handles core.hooksPath, and registers the existing one-door agent hook in .claude/settings.json. ownership-hooks.mjs:26–49 retires ownership pre-commit only, with different reporting. Direct replacement loses enforcement setup.
- Recommended corrective interpretation: extract the existing hook behavior intact to a kept shared module and call that from both entry points; preserve the complete check implementation in its current path until the scan/rule provider and RustRight delegation demonstrate parity. If extracting the check orchestration before the switch, move the existing implementation intact, rather than substituting app-check.main alone. Keep partial verdict and full-A semantics. No enforcement or stage change in step 0a. Add parity regressions for both entry points.

## Proof

Ran the unchanged proof/assert.sh locally against source-built RustRight 3a2d0bb. Cases 1, 2, 8 were blocked by missing cargo fmt in the local toolchain; the negative cases alone are not evidence of success. Hosted qualification-only proof workflow installs the complete Rust toolchain. No proof code was changed. The Blueprint CLI is unavailable in the cloud checkout, so direct source inspection was used; no graph freshness asserted.

Checkpoint 0 is not closed: complete hosted proof and reconcile caller inventory/remaining file-map drift before any switch. Do not change the checksummed audit. Owner resolution of the identified contradictory step is required under the supplied handoff. No live deployment, publication, deletion, or authoritative status.

## Step 0a — owner approved extraction

Implementation 8a3db5c3a6319a4f9545c8a25c87c44fdc195e69, exact tree 270c710f8e62620171a93faf828e5dd668d5c81e. The 5,224-line old executable was relocated into shared legacy-main (5,165 lines) and hook extraction (72 lines), leaving an 8-line public wrapper; no retired legacy behavior removed. Existing source assertions were redirected to actual implementation; both hash identity inventories include the moved code. Release CLI dispatches through shared check and hook modules, preserving snapshot/scan semantics and the stable gate identity. Three new local parity witnesses passed. Full local release suite: 657 total, 597 pass, 59 fail, 1 skip; missing pnpm dependencies and denied Unix sockets prevent local qualification. Hosted run [47787001442](https://github.com/bogusyogi/rightkit/actions/runs/47787001442) is in progress for the unaltered audit proof plus release suite and T67 on Linux, Windows and macOS. No acceptance claim before hosted results.

Producer coordination: #2120. #2114 is open, its files not touched. No main, deployment, deletion, stage switch or authority change.

## Step 1 contradiction — STOP for owner decision

R2.2 T57 requires old row parity; G40/T81 requires no native compile in Class A. The existing planner at deterministic-scans.mjs:1477 classifies swift-typecheck as A with executes:true; the actual handler at :2404 runs swift build --disable-automatic-resolution (not merely syntax/type checking). CHANGELOG confirms full build/link is deliberate. Cannot retain this in Class A under the new contract; cannot silently remove the check. Recommended: preserve the Swift compile diagnostic in a resource-controlled Class B/build row, retain Swift manifest/lock checks in A, record the explicit stage change under T57, and require native containment before switching. Await owner decision. 

## Owner resolution, December 7
Step 0a run 47787454962: all four jobs green, including T67. Owner approved moving Swift diagnostic compilation to Class B and retaining noncompiling lock and manifest checks in A. The planner and classifier now place both Swift rows in the compile lane, release profile, using the existing broker seam; direct or obsolete internal Swift build rows fail closed. The existing diagnostic formatter is retained. No qualification stage changed authority. Actual T81 native admission/allowance remains unproved until producer RR-7 and hosted/native tests; no claim that Swift builds were executed here. #2114 files untouched. Standing owner rulings apply to subsequent contradictions; record in #2118. No added unit tests.

## Go-live, 8 December (the RightKit audit lane owns the R2.2 migration from 03:05 Bangkok)

Adrian's decision: go live with no week of shadow. Steps 3, 3b, 4, 5 and 6 run back to back, each as soon as its acceptance passes. Step 7 follows. One revert commit per step is kept until the first real release has gone through the new gate.

- **Shadow, retention:** the receipt verifier requires the write-once `verdicts/<repoKey>/<commit>/<classASha256>.json` (RustRight 9aeb601). Proof run 47907402742: "First signed receipt still verifies after a second successful request for the same commit". At 48b5038 the same proof failed with `Class A evidence digest differs` (47903912850).
- **Checkpoint 0 at the current head:** 24 of 24 audit checksums pass and all 429 mapped files exist. Seven files changed size since the audit. The eight candidates have no code caller by file name in RightKit or in 10 app clones.
- **Step 1, `right-release scan` and `right-release steps` (main 57e13299c):** the step list is planned with the old gate's own context. For RightKit on Linux: 566 checks and 4 Cargo workspaces. Named differences (T57):
  - `generated-docs` is left out; preflight G10 runs it.
  - In the gate's copy, which carries no history, G28 and G30 run in preflight instead.
- **Step 3, `--to check` through the RustRight gate (main ac3729684):** run 47916275652, RightKit cold, pass in 15 min 38 s. The same request again: cached 565 of 565, ran 0. With the app rules included it passes again (47953356023 on the tree that landed, 1af278b6).
- **Step 3b, RightKit CI's Class A through the gate (main df1e1bbbd):** `scripts/ci/gate.mjs` no longer imports the scan runner.
  - Named difference: the publish scans receipt (`run-deterministic-scans.mjs`) moves with publication at step 6.
  - The landing push changed CI's global inputs, so its own plan job refused it, as every `ci.yml` change is. Acceptance is the next push's run.
- **Found only in the new gate, and fixed:**
  - missing planner context
  - one dependency install per lock root
  - a workspace's install relative to its folder
  - the repository name in a copy with no remote
  - history rules in a history-less copy
  - a Tauri front end built as workspace setup
  - a double `--no-run`
- **Found by the new gate, failing in both gates:** clippy `manual_checked_ops` in `rightkit-agent-engine-core`. Fixed on main (a7770639e).
- **Steps 4 to 6:** in progress. See #2118.
