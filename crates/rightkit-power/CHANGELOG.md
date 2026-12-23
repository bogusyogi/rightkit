# Changelog

## 0.2.1

- New, macOS only: `AccessibilityWatch::start(on_change)` runs the hook when the system posts `com.apple.accessibility.api`, its notice that the Accessibility list changed. Dropping the watch removes the observer. The hook carries no value: the caller reads the trust state itself.

## 0.2.0 (unpublished)

- Breaking (0.x minor): `Event` gains two variants, `SessionInactive` and `SessionActive`, and is now `#[non_exhaustive]`. 0.1.0 had no `#[non_exhaustive]`, so an exhaustive `match` on `Event` stops compiling; add a `_ => {}` arm. With the attribute, later variants no longer break callers.
- New `Event::SessionInactive`: this user's session stopped being the active console session (fast user switching, or a remote session disconnected). The session and the app's memory stay alive while someone else may use the machine, so an app holding decrypted secrets (RightPass) should lock on it. `Event::SessionActive` is the symmetric return. `Conditions::locked` does not change on either.
- Windows: `WM_WTSSESSION_CHANGE` now also handles `WTS_CONSOLE_DISCONNECT` (2) and `WTS_REMOTE_DISCONNECT` (4) as `SessionInactive`, and `WTS_CONSOLE_CONNECT` (1) and `WTS_REMOTE_CONNECT` (3) as `SessionActive`. Values checked against windows-sys 0.61.2 (`Win32/UI/WindowsAndMessaging/mod.rs`).
- macOS: `NSWorkspaceSessionDidResignActiveNotification` and `NSWorkspaceSessionDidBecomeActiveNotification` observed on the NSWorkspace notification center (not the distributed center), from objc2-app-kit 0.3.2. Observers on that center: now four.
- New `Power::is_reading() -> bool`: whether the event reader is running. A failed start was only logged and left a `Power` that never emits; a caller that must not run without events can now refuse. On Windows it is false unless both the suspend and resume registration and the session window started (a partly started reader reports false, since lock and session events would be missing); on macOS it is true once the observers are registered; on Linux it is always false.
- Not done: a device run on Windows (disconnect a remote session, switch user) and macOS (fast user switch) to see both events arrive; no unit tests, per the RightKit rule.

## 0.1.0 (unpublished)

- New crate (#957): the one owner of the device's power and session state. `Power::spawn(wake)` starts the platform reader; `conditions()` (saver, on_battery, display_off, locked), `events()` (`Suspending(Ack)`, `Resumed`, `EndingSession(Ack)`, `Locked`, `Unlocked`), `on_suspending(hook)`, `take_suspended_at()`, `keep_awake(reason, kind)`. `Activity` keeps work out of App Nap on macOS. `PowerAssertion` and `PowerKind` are re-exported from `rightkit-child-process` (they stay there, not duplicated).
- No test double: there is no `Power::fixed`, `set_conditions` or `send`, and `keep_awake` returns `io::Result<PowerAssertion>` (never `None`). Adrian: "no mocks/fakes, no dummy data".
- macOS: sleep (`NSWorkspaceWillSleepNotification`), resume (`NSWorkspaceDidWakeNotification`), screen lock and unlock (the distributed notifications `com.apple.screenIsLocked` and `com.apple.screenIsUnlocked`), Low Power Mode read on demand in `conditions()`. The sleep `Ack` is not waited for (the notification is delivered on the main thread, where the app's own logic pass may be running).
- Windows: suspend and resume through `PowerRegisterSuspendResumeNotification` (the suspend and end-of-session callbacks wait up to 1.5 s for the app's `Ack`), AC or battery, console display state and battery saver through `PowerSettingRegisterNotification`, session lock and unlock through a message-only window and `WTSRegisterSessionNotification`.
- Linux: no reader yet; `Conditions::default()` and no events, and `Power::spawn` logs that state is unavailable. Not done: logind `PrepareForSleep`, `Lock` and `Unlock`.
- Not done: metered network, reachability and EcoQoS (not in this crate's first cut); macOS battery and display state.
- Design reference: `fastframe-power` (no code taken from it).
- Not compiled or run when written. Needs a device run on a Mac and a Windows machine: sleep and wake the machine, lock and unlock the session, and check `Power::events` and `conditions`.
