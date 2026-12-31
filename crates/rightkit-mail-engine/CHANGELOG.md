# Changelog

## 0.2.2

- Accounts sync side by side, four at once, instead of one after another.
- Each pass asks again for up to 25 messages an earlier pass could not fetch.

## 0.2.1

- Use the new rightkit-mail-gateway 0.4 registry consistently with the mail shell.

## 0.2.0 (unpublished)
- `AiConfig::OPENAI_BASE_URL` and `OPENAI_MODEL`.
- Written, not compiled. Added: `AiAction::default_prompt`, the model instruction for each AI action, for `host::AiConfig::prompt`. Moved from MailRight.
- Fix: a queued label change that Gmail kept answering with a 5xx was never given up, so its thread's later changes never reached Gmail. It is now given up after 300 such answers. Not compiled. (audit rightkit-005-1)
- Fix: an unfinished "Download all mail" kept its page token across a full sync, so it finished as complete without the bodies of the mail that sync stored as headers. A full sync now restarts the walk from the newest mail, also for a page already in flight. Not compiled. (audit rightkit-005-4)
- Fix: a photo with an EXIF orientation showed sideways once cached: the re-encode dropped the tag without applying it. Images cached before this stay as they are until evicted or cleared. Not compiled. (audit rightkit-005-2)
- Fix: a label change overtook an older queued one of the same thread, and the older one, replayed later, undid it. It is now queued behind the older one, and after a 5xx or a refusal the queue leaves that thread's later changes for the next pass. Not compiled. (audit rightkit-005-1)
- Fix: with more than 100 outbox rows a due message could stay unsent; the drains now read every row. Not compiled. (audit viewright-004-4)
- Fix: a label deleted in Gmail or in the app stayed listed. The label list is now read again every 15 minutes, and a label deleted in the app is removed at once. Not compiled. (audit viewright-004-7)
- Added: `people.merge_contacts` (account, contact, duplicates). `people.update_contact` keeps the labels of numbers and addresses. Not compiled. (audit 029-1)
- Fix: `workspace.update_event` takes only the changed fields (`EventPatch`). Editing an event emptied its description and location on Google.
- Fix: queuing or scheduling a message and removing its local copy is one transaction. A copy that cannot be removed answers `not queued`; it used to stay beside the queued message. (bogusyogi/mailright#81)

- Fix: reading a draft for its approval card, sending an approved draft and moving an approved thread to Trash panicked when the calling thread had no async runtime. The agent's Gmail adapters now make one Google client per action. Written, not compiled.
- Fix: connecting or reconnecting an account, a sync and a mailbox action fail without changing anything when their audit record cannot be written. A message Gmail has already sent stays `sent`; there the failure goes to the performance log. (bogusyogi/mailright#81)
- **Breaking:** requires `rightkit-mail-store` 0.4 and `rightkit-google-apis` 0.3. The engine registers the mail store's host, so a caller must use the same `rightkit-mail-store`; with 0.3 beside it, that copy has no host.
- `maintenance.semantic_model_status` also answers `metered`, asked only while the model is missing, so an app can hold an automatic download. `maintenance.install_semantic_model` does not look at it.
- Requires `rightkit-llm` 0.9.0.
- Requires `rightkit-mail-gateway` 0.3.0. Not compiled.

## 0.1.2

- Fix: the semantic index status says whether the model is on the computer while meaning search is off, and reports the progress of a running install. A second install request joins the first instead of failing as busy. (bogusyogi/mailright#61)
- Fix: being offline, throttled or signed out no longer uses up one of a queued label change's five attempts, so a long outage cannot leave the change on this computer only. Google's own failures (5xx) no longer count either. (bogusyogi/mailright#15)

- Dependency requirements raised to the versions published with this release.

## 0.1.1

- Fix: `accounts.sync_all` stores a new account's 50 newest inbox messages and returns; the background loop runs the full sync. It used to wait for several hundred messages.
- Fix: the archive download starts after an account's first full sync, and starts again after a later full sync to fetch the bodies that sync leaves out.

## 0.1.0

- `drafts.send_email` errors that leave nothing in the outbox start with `not queued: `; a sent message whose outcome cannot be recorded says not to resend it.
- `mail.list_attachments` fetches a listing stored without Content-IDs once more, and falls back to the stored one when Gmail cannot be asked.
- `mail.list_threads` pages by cursor with optional `unread_only`, `sort`, `limit`; new `mail.count_threads`.
- Mail is polled every 15 s while the window is focused (`sync.set_focus`); new unread inbox mail and ended snoozes are events (`NewMail`, `SnoozeDue`); download-all runs in its own loop at 150 messages a minute per account and waits when Gmail asks.
- Attachment lists and inline images work offline, `mail.clear_attachment_cache` is new, the cache key is kept in the OS credential store and saved files are marked as downloaded on macOS.

- `mail.search_threads` takes an optional `offset` for relevance order.
- `mail.bulk_action` takes `mute`; it and `mail.relabel` report the labels they changed, and the new `mail.undo_labels` reverses exactly those, offline included; `mail.snooze_thread` and `mail.unsnooze_thread` return the wake time they replaced.
- `drafts.send_email` refused by the app lock before the outbox row exists says so in its own words, apart from a lock that lands later.
- Remote images load by default only for a profile that saved that choice.
- Add `workspace.message_invite`, `workspace.answer_invite` and `settings.replace_filter`.
- Compose safety: encrypted local drafts (`drafts.local_*`), `drafts.discard_gmail_draft`, a sent message's Gmail draft is removed, recipients are checked before a send, and replies carry RFC 822 Message-IDs.
- A scheduled send that failed, offline included, is retried by the sync loop once its time has passed; only the quit drain retried it.
- Each background sync writes one timing line to the performance log: duration, peak parallel fetches, rate-limit replies and waits.
- `LicencePolicy::free_accounts`: the engine refuses a new account at that count without Pro; connected accounts and re-authorisation are unaffected.
- First release: the UI-free engine of a desktop mail app behind a host-supplied configuration.
- `data_move`: `remove_stopped_copy`, `leftovers` (backups included) and `old_left_notice` for the shell; a side file in a new folder with no database is refused unless the move records it.
- A send that never reached Gmail uses up none of its attempts, given-up sends take no place in the retry sweep or
  the quit drain, and `drafts.outbox_send_again` sends a given-up one again.
