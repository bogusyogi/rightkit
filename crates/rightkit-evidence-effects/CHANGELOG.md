# Changelog

## 0.1.6

- Fixed `ArtifactWriter::write_immutable` to write and `sync_all` to a unique sibling temporary file and publish atomically without overwrite, cleaning up the temporary file on failure so an interrupted write never blocks its own retry.

## 0.1.5
- Fixed: a tool file replaced while its command runs is no longer sealed: the receipt is unsealed with the gap `executable_changed_during_run`. Not compiled.

- Fixed: an artifact path with a drive prefix, a backslash traversal or a `..` component is refused on every platform. Not compiled.
- Fixed: an executable's digest is computed in chunks, not by loading the whole file. Not compiled.
- Fixed: a sandbox profile is written as a new owner-only file, and a link planted at its path is not followed. Not compiled.
- Fixed, Windows: a child whose job assignment fails is ended, and its pipes are created only while no other spawn can inherit them. Not compiled.
- Fixed (not compiled), Unix: a descendant in a session of its own that keeps a pipe open no longer keeps `run` from returning.
- Security (not compiled), Windows: arguments of a `.cmd` or `.bat` are quoted by `cmd.exe`'s rules; one holding a line break or NUL is refused.
- `tokio` and `windows-sys` are the workspace's requirements. No code change. Not compiled.
- Evidence no longer reports network enabled for runs whose sandbox denies network; it now reports only the runs that allow it. Not compiled.

## 0.1.4

- Security (macOS, not compiled): a confined command could write a `.command` file and `open` it, send an Apple event or submit a launchd job, and so run outside the profile. All profiles deny `lsopen`, `appleevent-send` and `job-creation`.
- Fix (Windows): a cancelled, timed-out or over-limit child is asked to stop before it is killed. It had a console of its own, which the request could not reach, so it was always killed. It now shares the console of a host that has one; for a host without one it keeps its own, without a window, and the host joins that for the request.

## 0.1.3

- Windows: the child starts with `CREATE_NO_WINDOW`, so no console window shows (2a85de778). 0.1.2 on crates.io keeps the earlier files (preflight G34).

## 0.1.2

- Publish the dependency requirements main already declares: `rightkit-sandbox` 0.7.0, where the published 0.1.1 requires 0.6.3. The 0.1.1 manifest on crates.io stays as published; this version carries the new requirements.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `legion-effects` (engine).
