# RightKit Rules

## Purpose
RightKit holds the shared packages, crates, QA, licensing, logging, & release tooling; apps consume published versions, never parent paths.

## Ownership
- Each app repository's chat owns the RightKit packages that app uses and writes, versions, qualifies and publishes them here itself. Never send an app's RightKit work to the RightKit chat.
- The RightKit chat works only on the gate (`rightkit-host-gate`) and the broker (`rustright`).

## Canonical sources
- Read `docs/PIPELINE-ARCHITECTURE.md` before changing any check, build, qualification or release path; keep its section 5 green.
- Read `rightkit/README.md` for package contracts.
- Read `docs/APP-BOUNDARY.md` before moving any app code into RightKit or changing any UI package; it is the locked decision on what lives in RightKit and what stays in the app, and it overrides any plan, mapping table, changelog or handoff.
- Read `docs/RIGHTKIT-SHARED-PACKAGES.md` before package boundaries change.
- Read `docs/RIGHT-SUITE-RELEASE-PIPELINE.md` before release tooling changes.
- Read `docs/RIGHT-SUITE-UPDATE-TIER-ROUTING.md` before tier changes.
- Read signing, distribution, & licensing runbooks before publication.

## Commands
- Compile & test locally through the gate (Mac & Dell via the broker, Linux direct). Only explicit dispatch starts CI under GC-T25, including on main. See `docs/CI.md`.
- Run preflight on the exact commit before every push (`node scripts/preflight.mjs`: seconds, files only); CI's plan job runs it again and is never the first check.
- Run `node scripts/ci/gate.mjs --plan --base <sha>` to preview the units a gate dispatch will verify.
- Batch merges to `main`, then qualify the exact commit through gate dispatch and read the `ci` run. Apply its `fmt.patch` or `Cargo.lock.patch`, never hand-format.
- Record a red unit in `ci/known-red.json` with its reason; never publish a unit listed there.
- RightKit publishes automatically from git through CI after CI qualification; never from the Mac or Dell; see `docs/CI.md` "Publishing".

## Locked invariants
- Keep shared source only under `rightkit/`.
- Code goes to RightKit as mandatory packages and customizable components; an app's look, theme, copy and composition stay in the app. Never move an app's screens, styling or wording into a RightKit package, and never wrap a mandatory package in an app-shaped one: add the missing generic piece to the mandatory package (`docs/APP-BOUNDARY.md`).
- Measure adoption by whether an app composes the mandatory packages directly, never by lines deleted from the app or by a percentage.
- Make apps consume published `@rightkit/*` without Git, link, file, or workspace specs.
- Pin RightKitSwift by repository URL & version tag, never local path.
- Run every release from a selected commit through the gate.
- Keep `right-release build` upload-free & `right-release upload` build-free.
- Require explicit patch or update tier for upload (win and mac); the Android Play internal-track upload takes no tier.
- Android: `right-release build --platform android` makes the signed AAB (upload key from the credential store, passwords only by transient file path); `right-release upload --platform android --release <id>` is dry-run unless `--apply`, build-free, and refuses a debug-signed or unpinned AAB; provider `google-play`, internal track only; never put the keystore, its passwords or the Play service-account JSON in the repo, environment, argv or logs.
- Require explicit `distribution.provider`: public products use `github-releases`; private products use `r2`.
- Keep add-on adoption bound to version, full manifest SHA-256, immutable URL, and target-qualified aliases.
- Never run browser login, `az login`, Azure enrollment, or signing setup; use native-host provisioned signers.
- Upload no unsigned or test artifact.
- Apply identical qualification requirements across distribution providers; see `../../docs/rules/release-signing.md`.

## Gate and broker verification (GC-A36)
- Gate and broker work needs no cross-approval file or HeardRight signoff. Check the exact commit, preserve independent review and qualify through CI.
- After a failure, add the regression check that would have caught it before retrying. Keep CodeRight packet reviews separate.

## Verification
- Run focused package tests before the release contract suite.
- Verify versions & standalone-install portability across all five desktop apps.
- Compare every GitHub Release asset with sealed hashes after an explicitly requested publication.
