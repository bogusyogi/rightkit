# Changelog

## 0.3.0

- **Fixed** (not compiled): `completion evidence` and a run close fail when their receipt is not written; they reported success.
- **Fixed** (not compiled): `init --write` ends with an error on a `.gitignore` it cannot read or that is not UTF-8; it treated it as empty and replaced it.

- Requires `rightkit-evidence-application` 0.3.0.

## 0.2.1

- `commands::run` change from 2a85de778. 0.2.0 on crates.io keeps the earlier files (preflight G34).

## 0.2.0

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from the Legion CLI command modules.
