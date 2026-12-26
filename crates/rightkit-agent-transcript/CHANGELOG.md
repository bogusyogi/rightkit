# Changelog

## 0.2.0
- Breaking: `MirrorHost::revoked` returns `io::Result<()>`.

- Security, not compiled: `redact` takes its shapes from `rightkit_logs::secrets`; it missed `GITHUB_TOKEN=`, `client_secret=`, JSON passwords, key blocks without an END line, `AIza` and `ASIA`. Text stored before this is not changed.
- Additive, moved from a host, not compiled: `peer_mirror::mirror_known`, the mirror pass that does nothing while the switch or the pairings are unknown.
- Additive, written, not compiled: `peer_mirror::PullFailure::from_code`.
- Changed: `peer_mirror` tells `MirrorHost::revoked` of a refusing device also when no mirror of it is left on disk, on every pull it refuses, so that what a host read from it before is revoked too. Not compiled.
- Fixed: a Claude Code user row that carries `toolUseResult` produced no events, so its `tool_result` blocks, failures included, never reached the miner. Now its `tool_result` blocks are kept and only its text is dropped, since that text is not something the user typed. Not compiled. (audit viewright-008-2)
- Fixed (data loss): `peer_mirror::mirror` takes `ended`, the ids of devices whose pairing was revoked, and removes only their mirrors. A device missing from `peers` was enough before, so a registry that was missing or unreadable deleted every mirror. Not compiled.
- Changed: `MirrorHost::revoked` returns `io::Result<()>`; when it fails, the mirror stays and the next call tries again. A renamed device keeps its mirror; it was treated as unpaired and its history deleted. New `peer_mirror::label_is_for`. Not compiled.
- **Behaviour change:** `peer_mirror` calls `MirrorHost::revoked` also for a device whose pairing ended, and before the mirror is removed, so that a host can record the revocation. Not compiled.
- `redact` keeps what 0.1.5 did on top of the shared shapes: a four-digit PIN is masked and `Authorization: Basic` keeps its scheme word. Not compiled.

## 0.1.5

- Not compiled: harmless coding text is no longer masked (type and schema words; digits under token, key and secret names; names ending in `tokens`, `_count`, `_limit`, `_expiry`, `_type`, `_id`; `secretary`, which is not the word `secret`). A masked value keeps its name. Added: URL passwords, `Authorization: Basic`, `pin` as a name.
- Security (not compiled): a transcript is stored with secrets masked under more shapes: named values with a prefix or in JSON, more key prefixes, and a private key that was cut off.
- Additive, moved from a host: `peer_mirror`, other devices' chat history mirrored as Codex rollout files, with the pull and deletion rules supplied by the host. Written, not compiled.

## 0.1.4

- Released with the `rightkit-fs` 0.5 dependency already on main (the published previous version still required `rightkit-fs` ^0.4, so consumers carried two `rightkit-fs` versions; bogusyogi/pulse#643).

## 0.1.3

- Absorbed-stream rows of any agent server's host, not only CodeRight's: `rightkit-agent-server`'s exporter names its rows after the app it runs in (`<app>_event_v1`, `host: "<app>"`), and 0.1.2 dropped every row that was not `coderight_event_v1` from `coderight`. New `parse_absorbed_rows_for_host(host, session_id, tip_digest, rows)` normalizes a session's rows for its own host (every event carries that host), `adapters::host_events(host, row)` reads one such row and `adapters::host_event_type(host)` names its type; `iter_events_for_host` reads a `<host>_event_v1` row of the caller's host. A row of another host, or whose type and `host` disagree, still yields nothing. Additive: `parse_absorbed_rows` and `coderight_events` are unchanged (they are the host `coderight`).

## 0.1.2

- Manifest only: dependency requirements and workspace metadata changed since 0.1.1 was published; no source change.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `membrane-transcript` (engine).
