# Changelog

## 0.1.2

- Add `SessionReader`, the handle that folds a session and reads its fold archives.
- Add `require_license_feature`, moved from `rightkit-agent-server-access`, and re-export `enforce_trusted_source_authority`.
- `SessionReader` also puts a side question to a live session.
- Add `session_control::SessionControl`, the handle that rewind, redo and the rewind points take.
- `SessionReader` is defined in `rightkit-agent-server-live`; `session_reader::SessionReader` re-exports it.

## 0.1.1

- Use the matching server host release in resume compatibility checks.

## 0.1.0

- Extracted from `rightkit-agent-server`. Concrete agent daemon state, session lifecycle, routing and orchestration.
