# Changelog

## 0.1.8

- Requires the task journal and attention releases that no longer link a product's device link (`rightkit-agent-task-journal` 0.3.0, `rightkit-agent-engine-attention` 0.3.0). Not compiled.

## 0.1.7

- Follows the merge of `rightkit-agent-server-live` and `rightkit-agent-server-launch` into `rightkit-agent-server-session` 0.2.0.
- Follows the merge of `rightkit-agent-server-provider` into `rightkit-agent-server-config` 0.2.0.
- Follows the merge of `rightkit-agent-server-stores` into `rightkit-agent-server-contract` 0.1.4.
- `DaemonState::skillopt_ctx` is gone; `commands::composition::skillopt_ctx` builds it.
- `rightkit-agent-server-services` is dissolved: its modules now come from `session`, `contract`, `workspace` and `log`.

## 0.1.6

- `SessionControl` gains `team_directory`, `linked_isolation_refusal` and `submit_remote_channel_text_with_nonce`. Eight `DaemonState` fields that no other crate names are no longer public.

## 0.1.5

- `SessionControl` gains the session methods the route crates call (create, resume, submit, spawn, conductor, benchmark, promotion, trust, CLI launch contexts, dispatch classifier, message dispatcher).
- Add the sealed trait `DaemonHandle`; the CLI profile functions, `governed_tool_call`, `model_switch_cache_warning` and `update_session_route` take the daemon state or a `SessionControl`.
- The plugin middleware sync moved to `rightkit-agent-server-launch` and is re-exported from `plugins`. `src` is 19,910 lines.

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
