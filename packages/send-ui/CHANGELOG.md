# Changelog

## 0.1.1

- Fix: `useSend` now tracks monotonic client lifetimes and reload generations so out-of-order reloads cannot overwrite newer snapshots and commands on a replaced client cannot trigger reloads or mutate errors on the active client.
- Fix: `useSend` now tracks read errors and command errors separately so a successful `reload()` clears stale read errors without masking command failures, and `SendPanel` renders an error alert with a retry action when the initial read fails before any snapshot loads (keeping `aria-busy="true"` while loading).

## 0.1.0 (unpublished staging)

First release (rightkit#407). `SendPanel`, `useSend` and `createSendClient`: the nearby-sharing screen over `rightkit-send`'s JSON command surface (`rightkit_send::commands::invoke`), replacing the per-host `NearbySettings` view and `share_*` wrappers. No unit tests (end-to-end only); not built here.
