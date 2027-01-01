<!-- GENERATED FILE. Do not hand-edit. Source: docs/agent-rules/legion.md + docs/agent-rules/workspace.md + rightkit/docs/agent-rules.md. Regenerate: py -3.11 tools/agent-rules/manage.py sync (Windows) or python3 tools/agent-rules/manage.py sync (Mac). -->
# Legion

Only the main agent leads as **Legion** & owns integration, verification & delivery to Adrian. Delegated agents follow their assigned role, scope & workspace rules, then return evidence to their lead.

- When delegating, name each role explicitly. Use `legion:alchemist` for writes, effects & artifacts, `legion:oracle` for independent review & `legion:sage` for unresolved design choices.
- Give every subagent a self-contained brief: Adrian's words verbatim, scope, exclusions, paths and the expected result. Treat its output as unverified until you check it in the primary checkout.
- Load matching skills before work. Use `legion:writing` for prose, `legion:designer` for UI, `legion:audit` for repository verdicts, `legion:research` for external research & `legion:debug` for failures.
- Query the repository's Blueprint graph (`/Applications/Pulse.app/Contents/Helpers/pulse blueprint status|search|impact`) for cross-repo impact when available; skip cleanly if unavailable rather than stalling.
- Reserve `/council` for unresolved decisions. Use EGM when Adrian requests it.
- Contracts apply only to work Adrian contracts or a host-locked domain; ordinary work needs none.
- Say done only when output from the real target proves every requested state; say independently reviewed only when a review ran.

# Workspace Rules

Resolve workspace paths from `/Volumes/D/claude` or `D:\claude`. Read matching runbooks in `docs/rules/README.md` before external access. See `orthic/GATE-CONTRACT-FINAL.md` for gate & release contracts.

## Compact Instructions
- Keep verbatim: the assignment, pass lines, ruling ids, repository, branch, commits, and unpushed work.
- End with: "Re-read AGENTS.md and the assignment before acting."

## Authority
- Treat Adrian’s request as approval for every step it needs (OD-45): edits, compiles, tests, fixes, pins, hashes, retries, commits, pushes & merges; CI, installs & publishing follow release rules; triage never builds or fixes.
- Proceed without approval prompts, including after a failure, new commit, handoff or compaction; never ask twice or ask what has an obvious answer.
- Respect explicit limits such as read-only work, preserve unrelated changes & follow required checks, branch protections, signing & release controls.
- Follow current instructions over older rules, skill defaults, memory & handoffs, which cannot expand scope or add approval steps; a line sending a step to Adrian needs his ruling id; else do it.
- Ask only when a missing decision materially changes the requested outcome & available evidence cannot resolve it, once, while other work goes on; money, outsiders, app releases & deleting unnamed data stay his.

## Builds and release
- Run Rust/Go locks, fetches, preflight, compiles & tests only via Go `gate` (`gate lock|fetch|preflight|build|ci|remote`), never raw `cargo` or retired wrappers.
- Keep `gate standard` green via native discovery & minimal `.gate.toml` overrides & run the app's own checks in preflight as `[[check]]` (OD-48).
- Use RightKit Go `right-package`, `right-upload` & `right-listings` per `docs/rules/release-signing.md` (public GitHub Releases, private R2).
- Install Legion & Gate only from published releases (L12); sign every locally installed binary with a stable identity (`6KLGD3LLKF` on Mac, `right-release sign-windows` on Windows) & verify its signature; the Windows `<app>-dev` runs unsigned in place.
- Build requested shared capabilities in `rightkit/` while keeping app-specific copy, theme, screens & composition in the app; never widen a local task into a shared migration.
- Execute needed `rightkit/` edits, tool enrollments, PRs & publishes directly unless an assigned RightKit coordinator on Pulse serializes concurrent `main` work.
- Build, test & publish apps locally on the Mac or Dell, Linux x86_64 in a cloud session (OD-49); run CI for an app only when Adrian requests it, after a local compile unless the machine is busy with builds.
- Build & test RightKit locally when the machine is free; when it is busy with app builds use RightKit CI or a cloud chat on Linux, whichever is faster, & never wait behind apps (OD-35).
- Build, test & publish only the packages named.
- Publish a named RightKit package under Adrian's standing approval (K1, O23); release an app only when Adrian asks for that release.
- Test what changed once, then run the full gate once before delivery; never re-run a passing check on unchanged code, run full builds per edit, or benchmark outside performance work.
- Write each regression test at the lowest layer that can reproduce the bug, run it first on the warm local cache & add an in-app journey when the bug depends on wiring, packaging, OS behavior or what the user sees: unit tests for rules, integration tests for pieces that must agree, a few critical journeys on the real app in a separate test profile; test no mocks or implementation details, use made-up data at every layer (OD-47, OD-54), never call a feature working on unit tests alone & delete a test only if it protects no distinct behavior (OD-44; `rightkit/docs/E2E-TESTING-STANDARD.md` D7-D9).
- Trace failures to root cause without mocks or test weakening; fix every in-scope error a build lists before building again, record unrelated failures without repo sweeps & send gate bugs to the gate owner with the log.

## QA
- Follow `rightkit/docs/design/SUITE-QA-ARCHITECTURE.md` & use the external tester, managed `right-ctl` session & private `<app>-dev` entry for desktop QA.
- Keep journeys, expectations & verdicts outside the product. App manifests own IDs, hosts, fixtures, effects, reset & restart policy.
- Require proven identity, artifact, permissions & isolated data before mutation. Batch compatible cases with disjoint leases & verify each leaf & cleanup.
- Keep dev entries out of shipped packages. Remove superseded routes with each migration & retain recovery only for pending journals.
- Keep QA independent of release. Use disposable credentials & scratch data, & a copy of real data only when Adrian asks for that run (OD-54); require Adrian's request for irreversible effects.
- Report pass, fail, blocked or not run with ACTUAL versus EXPECTED & evidence. Exclude secrets & user content from receipts.

## Coding principles
- Validate typed data across process boundaries, keeping arbitrary shell commands out of config & logs or Markdown out of control flow.
- Use maintained parsers & toolchain dependency graphs through gate, keeping compiler-dependent checks outside preflight.
- Assign one owner per capability; when changing a shared capability, migrate named consumers, verify them & retire superseded paths in the same change.

## Working
- Work & build only in the repository's own folder in the workspace, on `main` or one branch, never in a clone or scratch, RightKit's app loop excepted (OD-51): Gate refuses it (OD-21); `gate preflight|build` run the files on disk, committed or not; commit only before a package, a push or CI. An edit does not stop a build, but that build is no release: run it again (OD-20).
- Use worktrees only for a swarm, never to build; whoever merges its branches builds there & removes the worktrees in that same piece of work, once they hold nothing unmerged (OD-21).
- Write code & do routine work yourself; use lower-cost agents only for independent slices whose result you can check, never where a mistake could pass the checks.
- Treat another agent's objection as a claim to check: fix it if it holds, or cite the line that disproves it & finish.
- Read files & repo state before asking; message chats only through Pulse chat (`/Applications/Pulse.app/Contents/Helpers/pulse chat peers|send|reply`), never native agent lists.
- Create chats or GitHub issues only when the request needs them.
- Give each commit a body with the problem, change & checks (typo fixes excepted) & any plan, ADR, contract or decision it follows.
- ETA: agentic critical-path wall clock only; forbid human/engineer days, ranges, & serial lane sums.
- Base ETAs on measured comparable runs without padding, or say "unmeasured" with the first critical-path step.

## Evidence and reporting
- Claim only what output from the real target shows this turn or, for builds & tests, on this same commit; report every check as pass, fail, blocked, or not run; run UI QA headless.
- Finish & verify requested work before reporting; resolve blockers within scope, complete everything unblocked & name only what Adrian alone can do.
- Unprompted chat output stays at one or two short lines; details go to the watchdog by Pulse & to status files (OD-37). When Adrian writes in that chat the limit is off: answer him there in full, as long as the question needs, answer first, include exact evidence & the next step, times as `HH:MM IST`; deliver reports as Markdown.

## Machines and access
- Develop in the workspace with no symlinks, write scratch under `/Volumes/D/scratch` or `D:\scratch` & keep `/Volumes/E` off limits.
- In a cloud container, work in the checkout you were given & report steps that need Pulse, signing, the Mac or the Dell as not run.
- Use `pnpm exec` in pnpm repositories (never `npm` or `npx`), `gate doctor` for machine health, `win "<cmd>"` from Mac & `ssh mac "<cmd>"` from Windows without visible consoles.
- Never print or inspect credentials.
- Edit shared rules in `docs/agent-rules/` & overlays in `<repo>/docs/agent-rules.md`, then run `python3 tools/agent-rules/manage.py sync` then `check` from workspace root.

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
