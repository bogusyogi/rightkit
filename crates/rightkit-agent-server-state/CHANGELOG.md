# Changelog

## 0.1.4

- Goes with `rightkit-agent-server-host` 0.7.6; nothing else changed.

## 0.1.3

- Add `DaemonState::skills_ctx`; `workspace_trust_record` delegates to the stores crate's `WorkspaceTrustRecords`.
- Add `DaemonState::skillopt_ctx`.
- Add `DaemonState::memory_ctx`.
- Requires `rightkit-agent-server-host` 0.7.5.

## 0.1.2
- Add `DaemonState::license` and `DaemonState::fs_watch_ctx`; the licence queries delegate to the host crate's `License`.

- Add `SessionReader`, the handle that folds a session and reads its fold archives.
- Add `require_license_feature`, moved from `rightkit-agent-server-access`, and re-export `enforce_trusted_source_authority`.
- `SessionReader` also puts a side question to a live session.
- Add `session_control::SessionControl`, the handle that rewind, redo and the rewind points take.
- `SessionReader` is defined in `rightkit-agent-server-live`; `session_reader::SessionReader` re-exports it.

## 0.1.1

- Use the matching server host release in resume compatibility checks.

## 0.1.0

- Extracted from `rightkit-agent-server`. Concrete agent daemon state, session lifecycle, routing and orchestration.
