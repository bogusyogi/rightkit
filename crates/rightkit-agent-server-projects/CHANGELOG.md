# Changelog

## 0.2.2

- Follows the merge of `rightkit-agent-server-live` and `rightkit-agent-server-launch` into `rightkit-agent-server-session` 0.2.0.
- Follows the merge of `rightkit-agent-server-provider` into `rightkit-agent-server-config` 0.2.0.
- Follows the merge of `rightkit-agent-server-stores` into `rightkit-agent-server-contract` 0.1.4.
- `rightkit-agent-server-services` is dissolved: its modules now come from `session`, `contract`, `workspace` and `log`.

## 0.2.1

- Follows `rightkit-agent-server-access` 0.2.0.

## 0.2.0

- Breaking: no route takes the daemon state. Delivery, run-changes, cloud-forge and most workspace handlers take no state; workspace and worktree-pool routers are `Router<SessionReader>`, environments `Router<EnvironmentsCtx>`, specs `Router<SpecsCtx>`.

## 0.1.3

- The GitHub API helpers moved to `rightkit-agent-server-host::github_api` and are re-exported from `api_cloud_forge`.

## 0.1.2

- The workspace file policy and `resolve_workspace_file` moved to the workspace crate; the latter is re-exported here.

## 0.1.1
- `api_fs_watch::router` is a `Router<FsWatchCtx>`.

- Depend on `rightkit-agent-server-access` only in tests.

## 0.1.0

- Extracted from `rightkit-agent-server`. Workspace files, specifications, worktrees, environments and delivery routes.
