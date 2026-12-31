# Changelog

## Unreleased

- Changed (macOS): closing the window also takes the app out of the Dock; its menu bar icon stays and brings both back.

## 0.4.2

- Fixed: on Windows an app opened again right after it closed could stop at its start ("the requested resource is in use"). It now waits for the earlier WebView2 to close its profile.

## 0.4.1

- Move the engine and the host to the same rightkit-mail-gateway 0.4 registry.

## 0.4.0

- Breaking: needs `rightkit-tauri-shell` 0.10 and tauri 2.13. No other change. An app that patches `tauri-runtime-wry` moves that pin to `trw-2.14.0-rk1` in the same change.

## 0.3.1
- Requires `rightkit-tauri-shell` 0.9.2 or a later 0.9 release, no longer exactly 0.9.2, so the shell's fixes reach a mail app.

## 0.3.0 (unpublished)
- `shell::IMAGE_HOSTS`; mail fields are always redacted from logs; `SettingsConfig` no longer takes size limits.
- **Breaking:** `UpdateConfig` is the product key alone; the check hosts, artifact hosts and path come from the suite API contract. `shell::update_check_hosts` is re-exported for an app to check its updater endpoint. Not compiled.
- Fix: the native updater accepted only the key in `plugins.updater.pubkey`, so a release signed by a rotated suite key would not verify. It now accepts the keys the suite contract lists, and refuses a release whose key is not listed even when `pubkey` names it. Not compiled.
- Added: the command `merge_contacts`. Not compiled. (audit 029-1)
- Fix: the shell shows the main window at start. It is created hidden and nothing showed it. A login start (`--background`) and a hidden QA session still keep it hidden. (bogusyogi/mailright#81)
- Add `shell::startup::newest_work`, the newest unsent work in a copy of the data folder, moved from MailRight. (bogusyogi/mailright#81)
- **Breaking:** the shell plugin and its policy (webview hardening, suspend delay, close to tray, quit drain, stall and idle log lines, menu clicks) and the list of preference keys belong to this crate, moved from MailRight. `ShellConfig` has `app_name`, `tray` and `menu` (`MenuConfig`) instead of `shell_plugin`, `SettingsConfig` has no `keys`, and `PreferenceKey`, `PreferenceKind`, `hold_external_links` and `reveal_on_menu` are no longer public. (bogusyogi/mailright#81)

- Security: `scan_file` refuses a network or device path from its text, before the disk is asked, unless it is written below a Downloads folder that is itself on a share.
- **Breaking:** requires `rightkit-mail-engine` 0.2; the host registers itself on that crate, so it must use the same version.
- Requires `rightkit-tauri-shell` =0.8.24.
- Requires `rightkit-mail-gateway` 0.3.0. Not compiled.

## 0.2.3

- Uses rightkit-tauri-shell 0.8.22 (title bar double-click on macOS). (bogusyogi/mailright#59)

## 0.2.2

- Dependency requirements raised to the versions published with this release.

## 0.2.1

- Uses rightkit-tauri-shell 0.8.20, whose Windows builds `right-release` accepts again. (rightkit#2472)

## 0.2.0

- Breaking: `LegalConfig` no longer has `manifest_sha256`. The receipt is checked against the documents the user agrees to, so a new version with new third-party notices does not ask for the agreement again. Use with `@rightkit/onboarding` 0.6.16. (bogusyogi/mailright#70)

## 0.1.2

- Uses rightkit-tauri-shell 0.8.19. (bogusyogi/heardright#349)

## 0.1.1

- Uses rightkit-tauri-shell 0.8.18.

## 0.1.0

- On macOS an address clicked in an email opens the composer, not the default mail program.
- A `mailto:` link that starts the app is kept until the renderer emits `<mailto_event>-ready`.
- A link clicked in an email opens in the system browser on Windows too, and an address opens the composer; WebView2 opened a window of its own.
- `list_threads` takes an optional `page` (`unreadOnly`, `sort`, `before`, `limit`); new `count_threads` command.
- Native notifications for new mail and ended snoozes, posted while the webview is suspended; they follow the `notify`, `sound` and `notifyAccounts` preferences and name no sender or subject while locked.
- `clear_attachment_cache` command, which also clears the image cache; `scan_file` scans only files in the Downloads folder.

- `search_threads` takes an optional `offset` for relevance order.
- `undo_labels` command; `bulk_action` and `relabel` return the labels they changed.
- `open_external` writes spaces in a link as %20 instead of refusing it.
- `mailto_status` and `mailto_set`: Windows registers `mailto:` only when asked, never at start-up, and removes only its own entry.
- `drive_upload` takes the file as base64.
- Optional auto-lock after inactivity and on sleep or screen lock, while the app lock is on.
- Add the `message_invite`, `answer_invite` and `replace_filter` commands.
- Commands for locally kept compose drafts and `discard_gmail_draft`; `send_email` and `schedule_send` take optional `localDraftId` and `gmailDraftId`.
- First release: Tauri command wrappers, event bridge, approval announcement, image protocol
  responder, app-lock commands and quit hand-off over `rightkit-mail-engine`.
- `shell`: start-up order and refusals, the data-move window, data roots and instance holds, mailto
  and second launch, updater, renderer log, legal receipt and preference services, window icon and
  WebView2 profile, all configured by one `ShellConfig`.
- `outbox_send_again` command, refused while outside changes are held.
