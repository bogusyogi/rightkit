# Changelog

## 0.4.1

- Requires `rightkit-evidence-application` 0.5. Not compiled.

## 0.4.0

- Breaking for dependents: needs `rightkit-evidence-application` 0.4, and types of that crate are in the public API.

## 0.3.0

- Changed: a freeze blocked by an unresolved push or consume names what is blocked and the state file that holds it; no command in this crate clears it. Not compiled.
- Fixed: captured review output is cut to its last 64 KiB per stream before a state write that would pass the 8 MiB store limit, so reserved review launches are not stranded. Not compiled.
- **Fixed:** an unreadable contract seal or binding or host-event file reports `ARC_STORE_CORRUPT` (a missing seal still reports the version mismatch), and the amendment lookup no longer hides one unreadable event. Not compiled.
- **Fixed:** a contract whose budget binding or task budgets are invalid is refused before it is sealed. Not compiled.
- **Fixed:** the review scratch folders, the per-push delivery repository and a trigger's lock are removed or released when their call ends; two triggers can no longer drop each other. Not compiled.
- **Fixed:** an unloadable `--key-dir` is reported for operations that need the stores, and `--key-dir` with no value is refused. Not compiled.
- **Fixed:** `init --write` treats a `.gitignore` line such as `# .audit/` as not containing the entry. Not compiled.
- **Fixed:** a run close that cannot clear its session binding fails instead of reporting success; a second run cannot write the delivery lease over the first. Not compiled.

- **Fixed** (not compiled): `completion evidence` and a run close fail when their receipt is not written; they reported success.
- **Fixed** (not compiled): `init --write` ends with an error on a `.gitignore` it cannot read or that is not UTF-8; it treated it as empty and replaced it.

- Requires `rightkit-evidence-application` 0.3.0.
- A budget amendment proof written by legion contract seal is valid for five minutes instead of expiring when it is written. Not compiled.
- A held freeze transaction lock is reported with its file name and the step to clear it. Not compiled.
- legion run open refuses a version above 4294967295 instead of looking up a truncated budget. Not compiled.
- State snapshots and verification hash surface files in streams, so memory no longer grows with file size. Not compiled.

## 0.2.1

- `commands::run` change from 2a85de778. 0.2.0 on crates.io keeps the earlier files (preflight G34).

## 0.2.0

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from the Legion CLI command modules.
