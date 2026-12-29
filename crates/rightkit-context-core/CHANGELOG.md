# Changelog

## 0.4.0

- Breaking for dependents: needs `rightkit-context-protocol` 0.4, and types of that crate are in the public API.

## 0.3.0

- **Breaking:** budget and reconciliation counts are `u64`, like the contract. Not compiled. (RightKit audit.)
- `FederationCommitLedger::commit` refuses a decision of another schema, one that is not `approved`, and one with a required field empty. Before, a parsed `rejected` decision committed.
- Compaction reserves the tokens of protected items first, so an unprotected item that sorts earlier no longer takes their room and leaves the output over budget.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-context-protocol` 0.1 -> 0.2. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572). No source change in this crate since 0.1.1.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `membrane-core` (engine).
