# Changelog

## 0.2.1

- Fixed: added `EvalEvidence::validate()` requiring finite percentages in `0.0..=100.0` and finite non-negative ratios (`>= 0.0`), enforced at both `ProposalBuilder::build` and `EvalGate::evaluate` before threshold checks.
- Fixed: exported canonical `GateOutcome::db_status(&self) -> &'static str` (`"proceed"`, `"blocked"`, `"pending_review"`), used it in `ProposalStore::upsert`, and updated `ProposalStore::list_pending_review` to return both `"pending_review"` and legacy `"hold"` rows.

## 0.2.0

- Fixed, not compiled: the daily analyzer reported ordinary tool errors as "User frustration detected". It now reads only what the person said while steering. (audit mailright-017-5)
- Breaking: removed the unused `deployer` module (`DeploymentSink`, `ProposalDeployer`, `RecordingSink`) (bogusyogi/rightkit#2006).
- Requires `rightkit-agent-engine-storage` 0.4.0.

## 0.1.2

- Requires `rightkit-agent-engine-storage` 0.3.0 (dependency requirement raised; no API change here).

## 0.1.1

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.1.0 (renamed from `rightkit-adapt` 0.1.2)

- Renamed from `rightkit-adapt` (library `rightkit_agent_learning`): this is CodeRight's post-session learning, and the `rightkit-adapt` name now holds Pulse's governed behavioural learning (`rightkit-adapt` 0.2.0, formerly `rightkit-adapt-taste`). Replace `rightkit_adapt::` with `rightkit_agent_learning::`.
- `harness_radar` (the harness watch-list feed and its `HarnessRadar*` types) moved to `rightkit-agent-server`, its only user, as a private module. Removed from this crate's API.
- Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation.

## rightkit-adapt 0.1.2

- Manifest only: dependency requirements and workspace metadata changed since 0.1.1 was published; no source change.

## rightkit-adapt 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## rightkit-adapt 0.1.0 (unreleased)

- First RightKit release, moved from `coderight-learning` (engine).
