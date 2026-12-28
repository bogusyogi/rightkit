# Changelog

## Unreleased

- `Control::Unchanged`: the host says a quiet display is still current.
- New crate. `session` holds the view-only default, the single control lease, local Stop, indicator state, stale-input rejection and the release list; `wire` holds the bounded `control` and `pointer` channel messages.
- `ice`: direct-only by default; owner TURN only with device grant, toggle and budget reservation; path read from the selected candidate pair; credential and revoke request builders.
- `budget`: one relayed session, 30 minutes, 2 Mbps cap, 50 GB per month estimate; unreadable ledger or counter fails closed.
- `wire`: `control_request`, `control_release` and `control_state` messages; `session` releases held input on a viewer release.
