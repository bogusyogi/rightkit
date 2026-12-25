# Changelog

## 0.1.0

- `StreamServer`, the sidecar supervisor and lease client, from the Stream app. Written, not compiled.
- Changed from the app: `ClientLimits` chooses the idle stop and the open timeout; a sidecar whose output ends, or that writes unreadable lines in a row, is stopped and replaced; `is_live` tells a lease holder that it stopped; a lease waiting for a start starts nothing after a shutdown; an unanswered open or revoke stops the sidecar once no lease is held; no state lock is held during a start; an error displays the sidecar's message without its code; the idle reaper leaves a sidecar with an open in flight; control lines are bounded at 1 MiB.
