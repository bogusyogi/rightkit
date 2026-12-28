# Changelog

## Unreleased

- The host sends `Unchanged` after a second without a picture; the viewer yields an empty access unit, so a static screen is not stale.
- New crate. `HostSession` and `ViewerSession` over `rightkit-remote-desktop`, `rightkit-remote-desktop-rtc` and the `rightkit-mesh` sealed signaling envelope, with the `ScreenHost` and `SignalRoute` traits. The owner's short-lived TURN credentials are taken when the path rules ask, only for a device with the relay grant.
- `ViewerSession::request_keyframe` for a failed decoder, at most one per `KEYFRAME_INTERVAL_MS`.
