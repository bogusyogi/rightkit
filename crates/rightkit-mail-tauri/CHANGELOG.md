# Changelog

## 0.1.0

- `mailto_status` and `mailto_set`: Windows registers `mailto:` only when asked, never at start-up, and removes only its own entry.
- `drive_upload` takes the file as base64.
- Optional auto-lock after inactivity and on sleep or screen lock, while the app lock is on.
- First release: Tauri command wrappers, event bridge, approval announcement, image protocol
  responder, app-lock commands and quit hand-off over `rightkit-mail-engine`.
- `shell`: start-up order and refusals, the data-move window, data roots and instance holds, mailto
  and second launch, updater, renderer log, legal receipt and preference services, window icon and
  WebView2 profile, all configured by one `ShellConfig`.
- `outbox_send_again` command, refused while outside changes are held.
