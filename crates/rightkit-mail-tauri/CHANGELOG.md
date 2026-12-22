# Changelog

## 0.1.0
- Native notifications for new mail and ended snoozes, posted while the webview is suspended; they follow the `notify`, `sound` and `notifyAccounts` preferences and name no sender or subject while locked.

- First release: Tauri command wrappers, event bridge, approval announcement, image protocol
  responder, app-lock commands and quit hand-off over `rightkit-mail-engine`.
- `shell`: start-up order and refusals, the data-move window, data roots and instance holds, mailto
  and second launch, updater, renderer log, legal receipt and preference services, window icon and
  WebView2 profile, all configured by one `ShellConfig`.
- `outbox_send_again` command, refused while outside changes are held.
