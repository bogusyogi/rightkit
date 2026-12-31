# Changelog

## 0.1.2

- Add `SkillsCtx` and `WorkspaceTrustRecords`, the held trust records read over the trust file.
- Add `SkillOptCtx`, the handle the SkillOpt routes hold; the crate now depends on `rightkit-agent-server-host`.

## 0.1.1

- Add `schedules_store_path` and `schedule_store` (moved from `rightkit-agent-server-automation`), `workspace_trust_for` (from `-access`) and `parse_workspace_trust_label` (from `-launch`).

## 0.1.0

- Extracted from `rightkit-agent-server`. Shared JSON stores for daemon permissions, workspace trust, teams, messages and specs.
