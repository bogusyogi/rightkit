# Changelog

## 0.1.3
- Fixed: a run stopped inside discovery leaves its Discovering stage record `completed: false`; it was marked done. Not compiled.
- Fixed: a command's reads refuse a source record over 8 MiB before reading it. Not compiled.
- Fixed: contradiction priority ranks `high` above `low`; citecheck arrays classify as unbound or unsupported. Not compiled.
- Fixed: a network command after a newline, parenthesis or wrapper word (`sudo`, `env`, `xargs`) counts as external. Not compiled.
- Fixed: a DOI disclosed with a `doi:` prefix matches its retraction. Not compiled.
- Fixed: a source's `retrieved_at` must be a real calendar date. Not compiled.
- Fixed: a newline in claim text, titles, publishers, locators or urls cannot start a forged Sources line in the brief. Not compiled.
- Security (not compiled): `registrable_domain` reads the host with the `url` crate, so a backslash cannot add an independent source and unicode or percent-encoded spellings count as one host.

- `atomic_write_text` and `atomic_write_json` use `rightkit-fs`'s atomic replace (new dependency): two writers of one file no longer share a temp name, and a failed write leaves no temp file.
- Saved research query files are written atomically, so a crash cannot leave a half-written query.md. Not compiled.

## 0.1.2 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1 (unreleased)

- Added `command`: the `research` command (host-opened-record search and the pure ledger, citecheck, meter, retraction and patch steps) as `ResearchOptions` and `run`, moved from Legion's `commands/research.rs`. The app maps argv onto the options and links its signal handling through `Cancellation::from_probe`. Additive.

## 0.1.0 (unreleased)

- First RightKit release, moved from `legion-research` (engine).
