# Changelog

## 0.1.3

- Add `read_mcp_config_file`, `workspace_trust_for`, the idle mutation fence and counters and (`benchmarks`) the session teardown, moved from `-extensions` and `-access`.

## 0.1.2

- Add `SessionReader`, the handle that folds a session and reads its fold archives.
- Add `require_license_feature`, moved from `rightkit-agent-server-access`, and re-export `enforce_trusted_source_authority`.
- `SessionReader` also puts a side question to a live session.

## 0.1.1

- Use the matching server host release in resume compatibility checks.

## 0.1.0

- Extracted from `rightkit-agent-server`. Concrete agent daemon state, session lifecycle, routing and orchestration.
