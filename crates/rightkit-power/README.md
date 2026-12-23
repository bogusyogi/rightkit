# rightkit-power

One owner of the device's power and session state for Right Suite apps: sleep and resume
(with a bounded acknowledgement before the system sleeps), session lock, battery or AC,
energy saver, display off, and keeping the computer awake.

**Use it** for RightPass lock on sleep or session lock, HeardRight reconnect after wake,
PlayRight pause on sleep.
**Do not use it** to decide app policy: it reports state and events, the app decides.

```rust
use rightkit_power::{Event, Power};

let power = Power::spawn(|| { /* ask for the next logic pass */ });
// An app that must not run without these events refuses to start without them.
assert!(power.is_reading());
for event in power.events() {
    match event {
        Event::Suspending(ack) | Event::EndingSession(ack) => { /* save */ ack.done(); }
        Event::Resumed => { /* reconnect what the sleep broke */ }
        Event::Locked | Event::SessionInactive => { /* lock the vault */ }
        Event::Unlocked | Event::SessionActive => {}
        _ => {} // `Event` is non-exhaustive
    }
}
```

`SessionInactive` is the user's session leaving the console (fast user switching, remote
disconnect) without a lock; `SessionActive` is its return. `is_reading()` is false when the
reader failed to start or started only in part, and always on Linux.

`PowerAssertion` and `PowerKind` (keep awake) are
re-exported from `rightkit-child-process`.

## Accessibility changes (macOS)

`AccessibilityWatch::start(on_change)` runs the hook when macOS posts `com.apple.accessibility.api`, its notice that the Accessibility list changed. Keep the watch alive for as long as events are wanted; drop removes the observer. The hook carries no value: read the trust state yourself (`AXIsProcessTrusted`), and re-read it shortly after, since the notice can arrive before the new value does.

## Platform support

| Capability | macOS | Windows | Linux |
|---|---|---|---|
| Suspending, Resumed | yes (the `Ack` is not waited for) | yes (waits up to 1.5 s) | not yet |
| Locked, Unlocked | screen lock notifications | session notification window | not yet |
| SessionInactive, SessionActive | `NSWorkspaceSessionDidResignActive`/`DidBecomeActive` | `WTS_CONSOLE_`/`WTS_REMOTE_` `DISCONNECT`/`CONNECT` | not yet |
| `is_reading()` | yes | yes (needs the suspend registration and the session window) | always false |
| saver | Low Power Mode, read in `conditions()` | battery saver | not yet |
| on_battery, display_off | no | yes | not yet |
| `Activity` (App Nap) | yes | no-op | no-op |

A platform that cannot report a field leaves its default, the unconstrained value.
