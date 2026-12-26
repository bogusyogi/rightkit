# Changelog

## 0.1.1

- macOS: this crate's posts and registrations run one at a time, so two threads making a process's first calls no longer fail a registration with `NOTIFY_STATUS_FAILED`. Not compiled.

## 0.1.0

- First release (rightkit#867): `post`, `Watcher`, `Lease` and `LeaseMonitor` over Darwin notifications (macOS) and named events (Windows), moved in shape from the Pulse hub (`watch_notch`, `win_bridge`) and generalised so a notch, a menu-bar helper or a second process can wake its host and show a visibility heartbeat. Written at source level; compile and the Mac and Dell runs are still to do.
