# Changelog

## 0.1.6

- Linux: notifications call `org.freedesktop.Notifications` through `zbus` instead of `notify-rust`, which put `tauri-winrt-notification` and `windows` 0.62 into every consumer's lock file. Same public API and the same `Notify` and `CloseNotification` calls. Not compiled.

## 0.1.5

- Fixed (`background`, Windows): install a thread-affine RAII COM guard whenever `CoInitializeEx` returns a successful `HRESULT` (`S_OK` or `S_FALSE`), so `CoUninitialize` always runs on drop after notification objects are dropped across both success and error exits.

## 0.1.4
- Additive, moved from a host, not compiled: `push::{registration_reply, RegisterRefusal}` and `PhoneAlerts::register_reply`.

- Changed before its first release, not compiled: `PhoneAlerts::around_chat_send` replaces the public `chat_send_starts` and `chat_sent`; the watch is prepared before the send and added only when it succeeds.
- Additive, moved from a host: `background::send` (Windows), a notification raised from its own thread with COM initialised. Not compiled or run.
- Additive, from a host, written, not compiled: `push::PhoneAlerts` with `PhoneAlertsHost`, `AlertTitles`, `OwedPhoneAlert`, `ReplyMark`, `ChatWatch`, `PASS_EVERY`. Requires `rightkit-wait`.
- Additive, written, not compiled: `push::register_params`.
- Additive, moved from a host: `push::ApnsSender` with `ApnsHost` and `apns_key_changed` (feature `apns-http`), `ReplyWatches::{begin, read, pass}` with `ChatSource`, and `ApprovalsAlerts::deliver_due`. Not compiled.
- Phone alerts never reached Apple because they were sent over HTTP/1.1; feature `apns-http` now sends them over HTTP/2. Not compiled.

## 0.1.3

- `push::{ReplyWatch, ReplyWatches}`: bounded, expiring watches for a phone waiting on a chat reply, from Prana. Not compiled.

## 0.1.2

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.1.1

- Adds dependencies `serde` (derive) and `serde_json` (for the approvals alert and the file token store; source in the same change). `continuous_reason` now names the 1 s and 2 s sleeps between Retry attempts. Not compiled.
- RK-4, transport-independent: new `push` module. `PhoneAlert` (title and item id only, no body; title capped at 64 characters), `build_provider_jwt` and `ProviderTokenCache` (ES256 via `rightkit_crypto::P256Signer`, refreshed at 50 minutes under Apple's 60-minute rule), `build_request` and `PushRequest` (pure, redacted `Debug`), `PushTransport` host trait with `classify`, `backoff_hint` and `send_alert` (200 ok, 410 or `BadDeviceToken` unregisters, 429 and 5xx retry hint, others reported), and `DeviceTokenStore` with `MemoryTokenStore`.
- New dependency: workspace crate `rightkit-crypto` 0.1.4 (carries `P256Signer`, so it is published first). No external crate added.
- Feature `apns-http` (off by default): `push::HttpPushTransport`, a `PushTransport` over `rightkit-http`'s async client on a private single-thread tokio runtime, no retries and no redirects of its own, the authorization header sent as a secret header. New optional dependencies `rightkit-http` 0.4.0 (`async`) and `tokio` (`rt`, `time`, `net`). It cannot reach APNs until `rightkit-http` enables HTTP/2 (its client offers HTTP/1.1 only, which APNs refuses): that decision, which adds the `h2` crate to `rightkit-http`'s tree, is the owner's. Written, not compiled or run against APNs.

## 0.1.0 (unpublished)

- Fixed (Linux, Windows): `dispatch` is used only by the macOS backend and is allowed as dead code elsewhere; the Linux in-place update ignores its `Result` on purpose (the notification stays shown). Both failed the cross-target clippy rows.
Issue #958 (neutral notifications owner and badges).

- New crate: `Client`, `Notification` builder, `Handle::{update, close}`, `Permission`, `Capabilities`, activation callback, `set_badge`.
- macOS: UserNotifications with union-registered action categories, a delegate that forwards clicks, dismissals and button presses, replace and close by request identifier, permission status and prompt, dock badge through `setBadgeCount`.
- Windows: WinRT toasts through the `windows` crate with tag and group (replace and close by key), Start and taskbar number badge. Known gaps documented: no click callback (COM activation), no actions, no overlay icon.
- Linux: freedesktop notifications through `notify-rust`, replace and close by server id.
- `Client::delivered` (what the OS still shows for the app, as `Delivered { key, title, body, thread }`; macOS read-back, empty elsewhere) and `Client::close_all` (macOS delivered and pending, Windows toast history, Linux this process's notifications), plus `Capabilities::delivered`. `rightkit-tauri-shell` `notify.rs` now delegates to them and no longer carries its own UserNotifications read-back.
- Decision: no fake backend and no unit tests, per the suite's end-to-end-only rule; acceptance is a real run per OS.
