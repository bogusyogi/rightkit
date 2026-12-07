# R2.2 migration checkpoint 0 — December 7, 2026

Qualification only. Base: PR #2118 head a724c0a8df3987bd65f8710d6790a5919319c07e (main base 932145e06625b0f702210f71401e6b07b9ceafcf). RustRight producer pinned to 3a2d0bb4b01343dbac2d5b9525caf9e22094d346. Main and installed hosts untouched. Audit pack unchanged; all 24 checksums pass. All 429 mapped package files exist; snapshot-check.mjs has 456 lines versus the audit's 454. The pack's LOCATION.md also records a version file change. No deletion or stage switch attempted.

## Stop: audited cut step 0a contradicts executable behavior

- 03-RIGHTKIT-EXTRACTION.md §3.1 and 05-ORDER-OF-WORK.md step 0a propose replacing the `right-release check` call into the legacy gate with app-check.main directly. At this head, bin/rightkit-gate.mjs:3891–4028 executes app rules, deterministic Class A scans, RightKit-specific preflight/export effects, snapshot integrity and applicable partial-verdict semantics. app-check.main alone does not preserve them. The file map marks cli/right-release.mjs KEEP and bin/rightkit-gate.mjs REPLACE, which needs an explicit step-0a exception/clarification.
- Same section proposes directly invoking ownership-hooks.mjs for hooks install. Current gate installHook (bin/rightkit-gate.mjs:1235–1295) retires legacy hook files in multiple directories, preserves/restores foreign hooks, handles core.hooksPath, and registers the existing one-door agent hook in .claude/settings.json. ownership-hooks.mjs:26–49 retires ownership pre-commit only, with different reporting. Direct replacement loses enforcement setup.
- Recommended corrective interpretation: extract the existing hook behavior intact to a kept shared module and call that from both entry points; preserve the complete check implementation in its current path until the scan/rule provider and RustRight delegation demonstrate parity. If extracting the check orchestration before the switch, move the existing implementation intact, rather than substituting app-check.main alone. Keep partial verdict and full-A semantics. No enforcement or stage change in step 0a. Add parity regressions for both entry points.

## Proof

Ran the unchanged proof/assert.sh locally against source-built RustRight 3a2d0bb. Cases 1, 2, 8 were blocked by missing cargo fmt in the local toolchain; the negative cases alone are not evidence of success. Hosted qualification-only proof workflow installs the complete Rust toolchain. No proof code was changed. The Blueprint CLI is unavailable in the cloud checkout, so direct source inspection was used; no graph freshness asserted.

Checkpoint 0 is not closed: complete hosted proof and reconcile caller inventory/remaining file-map drift before any switch. Do not change the checksummed audit. Owner resolution of the identified contradictory step is required under the supplied handoff. No live deployment, publication, deletion, or authoritative status.
