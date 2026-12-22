# Changelog

## 0.1.0
- `list_threads` takes an optional `page` (`unreadOnly`, `sort`, `before`, `limit`); new `count_threads` command.

- `search_threads` takes an optional `offset` for relevance order.
- First release: Tauri command wrappers, event bridge, approval announcement, image protocol
  responder, app-lock commands and quit hand-off over `rightkit-mail-engine`.
- `shell`: start-up order and refusals, the data-move window, data roots and instance holds, mailto
  and second launch, updater, renderer log, legal receipt and preference services, window icon and
  WebView2 profile, all configured by one `ShellConfig`.
- `outbox_send_again` command, refused while outside changes are held.
