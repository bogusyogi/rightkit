# Changelog

## 0.1.5

- Rotate `OutputSpool` segments before writing once `ROTATE_BYTES` is reached so segment layout is independent of write chunk boundaries, and verify existing segment byte length on `AlreadyExists` during `OutputSpool::finish`.
- Update `Lease` `last_used` timestamp before decrementing the active lease count in `Drop` so `SharedServiceRegistry::evict_idle` cannot immediately evict a newly released long-held lease.

## 0.1.4

- The number before this one is on crates.io with other code: everything since that publication is in this version.
- Changed: `SharedServiceRegistry::acquire` at its limit answers with the requested key, not with some other service's snapshot. Not compiled.
- Fixed: a registry with a zero instance limit refuses an acquire with a snapshot of the requested key, instead of panicking. Not compiled.

## 0.1.3

- `rightkit-fs` with the tree's one feature list (`fs`, `lock`, `json`, `digest`, `transaction`, `app-dirs`). Not compiled.

## 0.1.2

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.1.1 requires 0.4.9. The 0.1.1 manifest on crates.io stays as published; this version carries the new requirements.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `coderight-runtime-resources` (engine).
