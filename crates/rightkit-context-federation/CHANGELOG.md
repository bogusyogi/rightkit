# Changelog

## 0.5.0

- Breaking for dependents: needs `rightkit-repo-graph` 0.7, and types of that crate are in the public API.

## 0.4.0

- Breaking for dependents: needs `rightkit-context-protocol` 0.4, `rightkit-repo-graph` 0.6, `rightkit-context-core` 0.4, `rightkit-context-provider-sdk` 0.3, and types of at least one of them are in the public API.

## 0.3.0 (unpublished)

- Token ceilings follow the contract's `u64`. Not compiled. (RightKit audit.)
- Security, not compiled: egress redaction is `rightkit_logs::secrets`.
- **Breaking:** `BlueprintClient::new` and `from_operation`, and `NativeBlueprintFederator::new` and `from_operation`, take the types of `rightkit-repo-graph` 0.5 instead of 0.4.
- Requires `rightkit-repo-graph` 0.5.0.
- Security: `FilesystemRootSource` refuses a network or device path (two leading slashes in any mix, or `\??\`) from its text, as `RootError::Aliased`, before the disk is asked. On Windows, looking at `\\server\share` contacts that server and can send it the user's login. A drive path in its long form (`\\?\C:\..`) stays accepted. The refusal applies on Windows only. This source refuses a repository named by a share or `\\wsl.localhost` path. A mapped drive letter is judged by the text the caller passes and stays accepted; its canonical `\\?\UNC\` form is refused if passed back; a runtime that accepts such a root supplies its own `RootPathSource`, as `rightkit-context-runtime` does for enrolled ones.

## 0.2.3

- `egress_redaction` is now a public module; `egress_redaction::redact_for_egress(&str) -> String` is public API.
- Candidate text from the anchors (file anchors), git (branch and HEAD metadata) and skills (catalog title) providers now goes through `redact_for_egress`, as rules text already did. `source_hash` still digests the unredacted source.
- `redact_for_egress` now also catches secret assignments whose key is an underscore-joined identifier (`DB_PASSWORD=`, `OPENAI_API_KEY=`, `AWS_SECRET_ACCESS_KEY=`, `client_secret:`) or a quoted key (`"password": "..."`); before, only a bare key at a word boundary matched.
- `redact_for_egress` now also redacts private-key blocks whose label continues after `PRIVATE KEY` (`-----BEGIN PGP PRIVATE KEY BLOCK-----`) and blocks with no END line, up to the end of the text.
- `redact_for_egress` now redacts a quoted secret value through its closing quote, spaces included (`password: "correct horse"`, `DB_PASSWORD='a b c'`, `"password": "x y"`); a backslash-escaped quote does not close it, and an unterminated quote redacts to the end of the line.

## 0.2.2

- Requires `rightkit-repo-graph` 0.4.0 (dependency requirement raised; no API change here).

## 0.2.1

- Requires `rightkit-repo-graph` 0.3 (was 0.2): its `framework_intelligence::FiFile` now borrows its text. No source change in this crate (#1572).

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-context-core` 0.1 -> 0.2, `rightkit-context-protocol` 0.1 -> 0.2, `rightkit-context-provider-sdk` 0.1 -> 0.2, `rightkit-repo-graph` 0.1 -> 0.2. 0.1.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.0 in place (#1572). No source change in this crate since 0.1.0.

## Unreleased

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `membrane-federation` (engine).
