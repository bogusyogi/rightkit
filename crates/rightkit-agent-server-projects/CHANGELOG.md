# Changelog

## 0.1.3

- The GitHub API helpers moved to `rightkit-agent-server-host::github_api` and are re-exported from `api_cloud_forge`.

## 0.1.2

- The workspace file policy and `resolve_workspace_file` moved to the workspace crate; the latter is re-exported here.

## 0.1.1
- `api_fs_watch::router` is a `Router<FsWatchCtx>`.

- Depend on `rightkit-agent-server-access` only in tests.

## 0.1.0

- Extracted from `rightkit-agent-server`. Workspace files, specifications, worktrees, environments and delivery routes.
