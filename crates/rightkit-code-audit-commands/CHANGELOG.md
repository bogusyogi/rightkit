# Changelog

## 0.4.1

- Requires `rightkit-evidence-application` 0.5. Not compiled.

## 0.4.0

- Breaking for dependents: needs `rightkit-evidence-application` 0.4, `rightkit-evidence-commands` 0.4, and types of at least one of them are in the public API.

## 0.3.0

- Requires `rightkit-evidence-application` 0.3.0.
- Requires `rightkit-evidence-commands` 0.3.0.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-review` 0.4 -> 0.5. 0.1.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.0 in place (#1572). No source change in this crate since 0.1.0.

## Unreleased

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from the Legion CLI audit command modules.
