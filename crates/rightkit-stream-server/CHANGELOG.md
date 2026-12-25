# Changelog

## 0.1.0

- `StreamServer`, the sidecar supervisor and lease client, from the Stream app. Written, not compiled.
- Changed from the app: `ClientLimits` chooses the idle stop, the open timeout and whether a cache limit is passed; the idle reaper leaves a sidecar with an open in flight; control lines are bounded at 1 MiB.
