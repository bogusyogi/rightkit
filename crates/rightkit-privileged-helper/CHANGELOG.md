# Changelog

## 0.3.1

- Built on `rightkit-app-manager` 0.4.

## 0.3.0

- **Breaking:** requires `rightkit-app-manager` 0.3. `run` installs its elevator in that copy; a host still on 0.2 has none.
- Dependency requirements raised to the versions published with this release.

## 0.2.1

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-app-manager` 0.1 -> 0.2. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572). No source change in this crate since 0.1.1.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from Pulse (`pulse-engine`: elevate.rs).
