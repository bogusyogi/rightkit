# Changelog

## 0.2.2

- Enrolling or rebinding a repository (`native_init::init`) builds the proposed account registry under the registry lock and refuses, writing nothing, when that registry would leave a profile registry binding without its account counterpart (for example a rebind of a root both registries bind), with the runtime's `profile_registry_orphaned` detail. It calls `rightkit_context_runtime::authorization::refuse_orphaning_registry_write`, so the writer and the reader apply one rule. It no longer refuses on the existing state before the write, so an enrollment that repairs an orphan is accepted. The `rightkit-context-runtime` requirement is now 0.1.9, the first release that carries that check.
- `history` sets the new `kind` field of the runtime's history query to `None`; behavior is unchanged.

## 0.2.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.0 requires 0.4.9. The 0.2.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-context-client` 0.1 -> 0.2, `rightkit-context-protocol` 0.1 -> 0.2, `rightkit-crash` 0.3 -> 0.4, `rightkit-memory-core` 0.1 -> 0.2. 0.1.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.0 in place (#1572). No source change in this crate since 0.1.0.

## Unreleased

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `membrane` (engine).
