# RightKit Rules

## Purpose
RightKit holds the shared packages, crates, QA, licensing, logging, & release tooling; apps consume published versions, never parent paths.

## Ownership
- Each app repository's chat owns the RightKit packages that app uses and writes, versions, qualifies and publishes them here itself. Never send an app's RightKit work to the RightKit chat.
- Before changing or publishing a package or crate, read its open issues and close each by folding it in or refuting it (OD-25).
- RustRight owns the single Go `gate` and broker; RightKit owns shared packages, crates, QA, and `right-release` signing, packaging, installed QA, and upload.

## Canonical sources
- Read `docs/PIPELINE-ARCHITECTURE.md` before changing any check, build, qualification or release path; keep its section 5 green.
- Read `README.md` for package contracts.
- Read `docs/APP-BOUNDARY.md` before moving any app code into RightKit or changing any UI package; it is the locked decision on what lives in RightKit and what stays in the app, and it overrides any plan, mapping table, changelog or handoff.
- Read the parent workspace's `docs/RIGHTKIT-SHARED-PACKAGES.md` before package boundaries change.
- Read `docs/RIGHT-SUITE-RELEASE-PIPELINE.md` before release tooling changes.
- Read the parent workspace's `docs/RIGHT-SUITE-UPDATE-TIER-ROUTING.md` before tier changes.
- Read signing, distribution, & licensing runbooks before publication.

## Commands
- Loop on Linux CI while fixing: each crate's author pushes a branch & starts `crate-loop.yml` on it, all crates in one run, without a slot, approval or wait for the Mac or Dell; use `system=windows|macos` or a local build only for OS-specific code (`docs/CI.md` "The compile loop").
- Iterate on a RightKit change an app needs in a scratch copy of RightKit with the app pointed at it, compiled & tested on Linux in a cloud container or CI; open the RightKit PR & publish only once that passes, then build on Windows & Mac in the repository's own folder. Never wait on a publish to go on (Adrian, 29 Dec 2026).
- Run the one `gate` build before publish on the Mac & Dell, naming every crate, never per fix; when they are busy use RightKit CI or a cloud chat on Linux, & never wait in line behind apps (OD-35).
- Run preflight on the exact commit before every push (`node scripts/preflight.mjs`: seconds, files only).
- Qualify each named package through `gate` before publish; never hand-format.
- Publish a new crate name the moment it reaches the merger, as `0.0.1`, in any state: no green, no tests, no Gate pass, never wait for the crate to be ready; crates.io takes one new name per 10 minutes, updates go at once (OD-52, `docs/CI.md` "New names go out first").
- Record a red unit in `ci/known-red.json` with its reason; never publish a unit listed there.
- Publish each named package locally with `right-publish crates|npm --commit <sha> <name>` from the repository root (`--check` first; `right-publish/README.md`) after its own gate build passes; CI only when Adrian asks (`docs/CI.md` "Publishing"); a green `main` is never required.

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
- Apply identical qualification requirements across distribution providers; see the parent workspace's `docs/rules/release-signing.md`.

## Verification
- Run focused package tests before the release contract suite.
- Verify versions & standalone-install portability across all five desktop apps.
- Compare every GitHub Release asset with sealed hashes after an explicitly requested publication.

## Desktop qualification
- Read [desktop release decisions](docs/DESKTOP-RELEASE-DECISIONS.md) before Gate integration, QA, runner approval, installation, updates or publication. Preserve standalone real-data QA, verified restoration, customer state through upgrades & indefinite PASS reuse for identical signed installers.
