# Changelog

## 0.4.0

- Split: `p5_core`, `p6_inventory`, `p7_host`, `l3_inventory` and `l4_platform` now live in `rightkit-agent-platform-assurance`, and the base layer of `coding` in `rightkit-agent-coding-orchestrator`. Both are re-exported here under the same paths and feature names. Not compiled.
- **Breaking:** `coding::registry::AgentDescriptor::builtin` takes `(model_id, tier)` and `(escalation_path, jury_tags)` as pairs.
- **Breaking:** `l3_inventory::components::build_component_graph` takes its five expected counts as `ExpectedCounts`.
- **Breaking:** `p7_host::policy::organization_policy` takes `version`, `digest` and `signature` as `PolicySeal`.

## 0.3.0

- Breaking for dependents: needs `rightkit-repo-graph` 0.6, and types of that crate are in the public API.

## 0.2.0

- Fixed: the synthesis payload leaves out failed worker drafts. Not compiled.
- **Breaking:** the trace `ts` field is RFC 3339 UTC text, no longer Unix seconds. Not compiled.
- Fixed: an empty verification contract never passes an execution. Not compiled.
- Fixed: failure kinds inferred from raw text match keywords only at a word start, so `microscope` is no longer a scope violation. Not compiled.
- **Breaking:** a request's fingerprint includes its observed capability revision when one is set, so those requests get new fingerprints. Not compiled.
- Fixed: the signoff agent's tool text names its real escalation target, `conductor`. Not compiled.
- Fixed: the catalog budget counts characters, as documented, so non-ASCII descriptions no longer use more of it than intended. Not compiled.
- Fixed: a broad request such as "Exchange the token store across services" no longer takes the small-edit path; the keyword must start a word. Not compiled.
- Fixed: the test-rewrite advisory parses a diff per file with hunk line counts, so an added line that looks like a file header no longer starts a new file. Not compiled.
- Fixed: a failed trace write keeps its entries for the next flush and logs the error, instead of dropping them. Not compiled.
- Security (not compiled): the hand-off folder's `.gitignore` is not written through a link.
- `SequenceAnomalyDetector::observe` counted an action but never the step that led to it, so observed runs stayed unknown to it. It now records the transition. Not compiled. (audit viewright-001-2)
- One queued peer message the fleet manifest no longer admitted made every later `TeamRuntime::receive_for` for that peer fail. It is now logged, skipped and left unacknowledged, and the rest are delivered. Not compiled. (audit viewright-001-3)
- Benchmark tasks tb-001, tb-003, tb-008, tb-009 and tb-010 recorded a correct answer as a failure, or an untouched one as a pass. Their setup files and checks now measure the answer. Not compiled. (audit viewright-001-6)
- A task whose done condition was "tests pass" or "no errors" failed on a summary such as "12 passed; 0 failed" or "0 errors". A count of no failures is now read as a pass, and "tests pass" refuses a count of errors. Not compiled.
- Data loss fixed: `coding::supervision::enter_worktree` no longer resets an existing branch (`git worktree add -B`), which left its unpushed commits in the reflog alone. An existing branch is checked out where it stands. A `base_ref` for one is refused, and so is a name that differs from an existing branch only in case.
- Data loss fixed: `exit_worktree` with `cleanup` no longer forces the removal. A checkout is kept when `unsaved_work` (new) finds something in it: changed or untracked files, an unfinished rebase or merge, commits it made that are on no branch, tag or remote, or another worktree. When the folder is gone already, git's entry for it goes too, unless it is the last name of such a commit or of an unfinished operation. Files git ignores are still removed with it.
- Breaking: `enter_worktree` returns `EnteredWorktree` (`created` is false for a checkout that was already there), `exit_worktree` returns `WorktreeExit`, `plan_enter` takes `branch_exists`, `GitWorktreeExecutor::run` returns `GitOutput`; `plan_exit` and `WorktreeExitPlan` are gone.
- Breaking: removed the unused modules `coding::{artifact_rollback, info_flow, roster_proof, router_proof, skill_agent}` and their re-exports (bogusyogi/rightkit#2006).
- Requires `rightkit-agent-coding-tools` 0.3.0.
- Requires `rightkit-agent-engine-protocol` 0.5.0.
- Requires `rightkit-agent-engine-tasks` 0.4.0.
- Requires `rightkit-llm` 0.9.0.
- A resumed run no longer adopts a saved finished task whose title, role or dependencies differ from the new plan, because strict checkpoint resume is now the default. Not compiled. Not compiled.
- **Breaking:** the membrane comparison refuses a case unless the host supplies its baseline and candidate judgements, instead of reporting no recurrence, false block or authority violation. Not compiled.
- DurationAwareRouter keeps the inner router's agent when the reliability scores tie. Not compiled. Not compiled.
- The checkpoint store keeps one database connection instead of opening a new one for every save and load. Not compiled. Not compiled.
- A StableTaskId read from JSON must be r1b_ followed by 32 hex digits. Not compiled. Not compiled.

## 0.1.11

- Dependency requirements raised to the versions published with this release.

## 0.1.10

- Requires `rightkit-llm` 0.8.0 (dependency requirement raised for the breaking `codex_originator` return; no API change here).

## 0.1.9

- Requires `rightkit-repo-graph` 0.4.0 (dependency requirement raised; no API change here).
- Optional `spend` feature (off by default): `coding::spend_gate` reserves against `rightkit-spend` before admitting a worker; open reservations survive a restart (bogusyogi/rightkit#2025).

## 0.1.8

- Requires `rightkit-agent-coding-tools` 0.2.0 (dependency requirement raised; no API change here).

## 0.1.7

- Publish the dependency requirements main already declares: `rightkit-sandbox` 0.7.0, where the published 0.1.6 requires 0.6.3; `rightkit-fs` 0.5.0, where the published 0.1.6 requires 0.4.9. The 0.1.6 manifest on crates.io stays as published; this version carries the new requirements.

## 0.1.6 (2026-11-16)

- Breaking for a host outside this repository that relied on the implied OS keyring: the optional `rightkit-llm` dependency no longer names `agent_providers-os-keyring` and `agent_router-os-keyring`, so `coding-core`, `coding-repo-graph`, `coding-tools` and `coding` no longer link the OS credential store (`rightkit-credentials`); the coding tools' `rightkit-agent-coding-tools` dependency no longer implies it either. `coding-os-keyring` (still implies `coding`) adds `rightkit-llm`'s `agent_providers-os-keyring` and `agent_router-os-keyring` and `rightkit-agent-coding-tools/os-keyring`, and `coding-host` now implies `coding-os-keyring`, so a host that named `coding-host` or `coding-os-keyring` builds exactly as before. A host that named only `coding` and relied on the keyring adds `coding-os-keyring`. Nothing in the crate's own code needs the keyring, so no item changes.
- Requires rightkit-agent-coding-tools 0.1.8 (its keyring is now a feature of its own).
- `coding::orchestrator::run_graph_with_checkpoint_hook` is `pub` (and re-exported from `coding`), with a doc comment, so a host that keeps its own checkpoint module can drive a graph with a checkpoint callback. Its signature uses only public types; behaviour is unchanged.

## 0.1.5 (2026-11-16)

- Requires rightkit-repo-graph 0.3.1. New `coding::host::set_skeleton_variant` / `skeleton_variant`, fixed once at start-up: `SkeletonVariant::Standard` (the default) keeps the output of `coding::handoff_brief` and `coding::repo_map` exactly as before; `SkeletonVariant::Extended` makes both use the extended skeletonizer of rightkit-repo-graph. A host (CodeRight) calls `set_skeleton_variant(SkeletonVariant::Extended)`.

- `coding` is split into finer features so a host can take the light core without the heavy parts; `coding` is their union and keeps every module, dependency and behaviour it had. `coding-core` is every `coding` module except what needs `rightkit-repo-graph` (tree-sitter grammars and the embedding runtime behind it). `coding-repo-graph` (implies `coding-core`) adds `rightkit-repo-graph` and gates `coding::repo_map` and its re-exports, `SkeletonizeConfig`, `HandoffBriefBuilder::with_skeletonization`, `with_repository_map`, `with_repository_map_after`, `HandoffBrief::repository_map` and `coding::host::set_skeleton_variant` / `skeleton_variant`; without it a handoff brief carries no repository map and its dependency outputs are truncated, never skeletonized. `coding-tools` (implies `coding-core`) adds the `rightkit-agent-coding-tools` and `rightkit-sandbox` dependencies, whose only user, `coding::supervision`, stays behind `coding-host`. `coding-host` and `coding-os-keyring` still imply `coding`. No item is renamed or moved.

- The package no longer ships 87 source files (19,789 lines) that were never compiled: stale copies sitting directly under `src/` (`checkpoint.rs`, `handoff_brief.rs`, `jury.rs`, `conductor/`, `executed_bakeoff/`, `mechanism/`, `teams/`, `orchestrator_tests/` and the rest of the old flat layout) of modules that now live under `src/coding/`. `src/lib.rs` never declared them and each was either identical to its `src/coding/` counterpart or an older form of it (import paths, pre-split `cfg`, older docs). No public item, feature or behaviour changes; the compiled library's dependency-info file list is unchanged.

- The package no longer ships `src/coding/orchestrator_tests/contracts.rs`, `execution.rs` and `predicates.rs`: no `mod` declared the directory (two of the files were a single line, the third a test-helper worker with no tests). No public item, feature or behaviour changes; the compiled library is unchanged.

## 0.1.4 (2026-11-16)

- Requires rightkit-llm 0.7.0. Names `agent_providers-os-keyring` and `agent_router-os-keyring` explicitly, so the build is unchanged. No behaviour change.

## 0.1.3

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.
- `coding` takes CodeRight's newer orchestration code. New `coding::sibling_hold` (`claim`, `SiblingStart`, `LeaderGuard`, `FollowerWait`): the first sub-agent start for a `(parent session, prefix)` pair goes at once, siblings wait for its first byte or a cap, so they read the provider's prompt cache instead of each writing it. New `GovernedArbiter::begin_goal(run_id, goal_key)` resets a run's unbacked-work counters when the goal changes (`reset` also forgets the goal binding); a run that never calls it behaves as before.
- New `coding::host`, each value fixed once at start-up with the value this crate always used until set: `set_task_id_domain` (`rightkit-agent/r1b/task-id/v1`, mixed into every `StableTaskId`), `set_roster_router_name` (`rightkit-agent-router (L2 roster heuristic)`) and `set_strict_checkpoint_resume` (off). With strict resume on, `GraphCheckpointStore::restore_graph` adopts a saved node only when it is `Done` and has the planned node's title, role, done-when and dependencies (the planned node always wins), and `run_graph_resumable` drops saved outputs of nodes that did not resume; off, every planned node is replaced by its saved one as before.
- The workspace state folder under which handoff results (`<state-dir>/handoff-results`, `HandoffArchiveConfig::for_workspace`) and sub-agent worktrees (`<state-dir>/worktrees/<branch>`) live is `rightkit_agent_policy::state_dir_name()` (`.rightkit` until the host calls `rightkit_agent_policy::set_state_dir_name`). New optional dependency `rightkit-agent-policy` 0.2.1 under `coding`. CodeRight calls `set_state_dir_name(".coderight")`, `set_task_id_domain("coderight/r1b/task-id/v1")`, `set_roster_router_name("coderight-router (L2 roster heuristic)")` and `set_strict_checkpoint_resume(true)`.
- Not carried from CodeRight: its `examples/router_proof_report.rs` (an ad-hoc runner), `#[cfg(test)]` modules, and `skill_agent` (this crate maps a host-parsed `SkillManifestSummary`). Kept here: the `Waker::noop` form of `block_on_sync`, the `data/coding` fixture paths, and the newer `completion` module documentation.

## 0.1.2 (unpublished)

- Requires `rightkit-agent-engine-protocol` 0.2.0, whose approval records carry the approvals core's `Binding` (mandatory digest) instead of an optional `payload_digest`. Decision 4 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Agent engine") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-engine-contract-design.md.

## Unreleased

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1 (unreleased)

- Synced `coding` with CodeRight: a failed verification is `Rejected` (not `PartiallyComplete`), a refused spawn is a terminal task failure for `RecoveringWorker`, and `resolve_role_pack_on_single_model` resolves a pack on the one model the user selected.
- Feature `coding` (+ `coding-host`, `coding-os-keyring`): module `coding`, multi-agent orchestration for coding agents (registry, router, conductor, jury, governance, teams, recovery, proof harnesses) moved from CodeRight `coderight-orchestration`. Off by default; the existing API is unchanged.
- Skills come from the host: `coding::skill_agent` maps a host-parsed `SkillManifestSummary` (from `rightkit-agent-host-traits`) onto an agent descriptor and does not parse skills itself.

## 0.1.0 (unreleased)

- First RightKit release, moved from `legion-runtime` (engine).
