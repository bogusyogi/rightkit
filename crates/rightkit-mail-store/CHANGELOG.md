# Changelog

## 0.4.4

- Fix: one message Gmail would not give held the account's cursor, so every pass fetched all later changes again, for as long as the rate limit lasted. The delta is stored, the cursor moves on, and the missing messages are remembered by id in the same transaction. A rate-limited one is never given up; another is given up after three counted failures, as before. With over 500 missing the cursor is held.
- Added `missing_messages` and `apply_refetched`.

## 0.4.3

- Add `UnreadCounts::primary`: unread Inbox mail outside Promotions, Social, Updates and Forums.

## 0.4.2

- Fixed `db_sync_apply::apply_sync_work` to propagate `apply_labels` and `set_history_id` errors inside the sync transaction instead of discarding them, ensuring full rollback on label or cursor write failures.

## 0.4.1

- **Changed:** `db::fts_text::html_to_text` is now a re-export of `rightkit_search::html_text::html_to_text`, which had the same body. The path is deprecated and stays for hosts. Not compiled. (RightKit audit C11)

## 0.4.0

- **Fixed:** the search index could read "Indexing" for good after an older message changed; it now finishes. Not compiled. (audit viewright-004-1)
- **Fixed:** hybrid search found no keyword match for a word with punctuation, such as `follow-up`; it now does. Not compiled. (audit viewright-004-2)
- **Fixed:** unread and folder badges and label counts counted snoozed threads that the lists hide; they no longer do. Not compiled. (audit viewright-004-3)
- **Fixed:** with more than 100 outbox rows a due message could stay unsent; a drain now reads every row (`db::list_outbox_all`). Not compiled. (audit viewright-004-4)
- **Fixed:** removing an account left its correspondents' names and addresses in the database; they are now removed with it. Not compiled. (audit viewright-004-5)
- **Fixed:** an account removed during download-all and added again skipped part of the archive; removal now clears its cursors and marks. Not compiled. (audit viewright-004-6)
- **Fixed:** addresses of accounts removed earlier stayed in the database; they are now deleted once, when the store is opened. Not compiled. (audit viewright-004-5)
- **Fixed:** an account added again within 6 hours of its removal had no contacts. Not compiled. (audit viewright-004-6)
- **Fixed:** a label deleted in Gmail stayed listed; a full sync now drops the user labels that Gmail no longer lists. Not compiled. (audit viewright-004-7)
- **Fixed:** that label also stayed listed between full syncs. New `db::replace_labels` and `db::forget_label` for the engine to call. Not compiled. (audit viewright-004-7)
- **Fixed:** a contact whose name has non-ASCII capitals was not found by name; search now folds both sides the same way. Not compiled. (audit viewright-004-8)
- **Fixed:** adding a connected account again replaced its custom name; the name is now kept. Not compiled. (audit viewright-004-9)
- `db::MessageView` has `sent` (Gmail's SENT label), so a mail that only claims the account's address is told apart from one the account sent. Not compiled.
- **Breaking:** `db::audit` returns `Result<(), String>`; it used to drop a failed insert. `db::apply_sync_work` stores a sync result, its audit record and its cursor in one transaction, and `safety::guard` refuses an action it cannot record. (bogusyogi/mailright#81)
- `db::semantic::model_install::metered()`: whether an automatic model download should wait because the connection is metered. Requires `rightkit-models` 0.7.10.
- **Fixed: the search index counts each message once.** Two workers that held the same batch both added it to `indexed_count`, so "indexed of total" went past the total.
- Dependency requirements raised to the versions published with this release.

## 0.3.4

- Fix: a message whose plain part holds HTML source is indexed by its visible text, not by its tags and attributes. Schema 24 corrects the messages already indexed. (bogusyogi/mailright#14)

## 0.3.3

- Fix: previews no longer show codes such as `&#39;`. Gmail's preview text is decoded when a list, an open message or the search index reads it, so mail already stored is fixed too. (bogusyogi/mailright#70)

## 0.3.2

- Fix: a finished install marks the search model as in use by this app at once, not when search first loads it, so another app's cleanup cannot remove it in between.

## 0.3.1

- The search model downloads from its public address in the `rightkit-models` catalog when the host sets none, so a host no longer has to pack it. A copy another app already downloaded to the shared models folder is used as it is, and marked as in use by this app.

## 0.3.0

- Fix: a sync keeps the local `MUTED` marker, and a new message of a muted thread is stored muted and outside the inbox until the thread is unmuted. A muted thread moved back to the inbox in Gmail comes back here.
- `db::list_message_attachments` marks rows whose Content-ID was never recorded (`content_id_unknown`).
- New `db::newest_user_work_ms`: the newest queued message, label change or local draft change.
- Schema 23: attachment rows keep their Content-ID, so a stored listing carries `content_id`; new `db::attachment_content_ids_unknown` reports rows stored before it, which `db::save_message_attachments` fills in.
- Added `db::list_threads_page` / `db::ListPage` (keyset cursor, unread only, sort, limit) and `db::count_threads`; the Snoozed list is now newest first.

- New `db::search_threads_sorted` and `db::SearchPage` for relevance-ordered search.
- New `db::take_new_mail` and `db::take_due_snoozes` report each new unread inbox message and each ended snooze once; account removal clears the new-mail mark.
- New `db::snoozed_until`; `db::pending_ops_enqueue_messages` queues a label change for named messages only (`PendingOpRow::message_ids`).
- New `db::thread_label_presence`, `db::set_message_label` and `db::refresh_thread_label`, so a bulk label change can be reversed message by message.
- `db::MessageView` gains `draft`, set for a message carrying the Gmail `DRAFT` label.
- Cache entries are encrypted at rest (new `MailStoreHost::cache_key`; old plaintext files are removed); attachment listings are read locally (`list_message_attachments`) and no longer duplicate on re-sync.
- Added `db::list_settings`, `db::COMPOSE_DRAFT_PREFIX` and `db::reply_reference_ids`; removing an account removes its locally kept compose drafts.
- A retry after an interrupted schema upgrade reuses the finished backup of the same version when it still passes the check, and removes the partial backups of dead processes before it checks free space.
- `db::outbox_begin_send` refuses a failed send that already has `db::MAX_SEND_ATTEMPTS` (5) attempts, so a refused message stops being retried and stays `failed`.
- `db::outbox_update_status` takes a new status, `unsent`: a send that never reached the server is recorded `failed` without counting an attempt.
- New `db::outbox_send_again` claims a `failed` send that used up its attempts and resets its count. `db::list_outbox` lists such rows after the other live ones, ahead of held rows.
- Breaking: `db::OutboxRow` gains `attempts` and `given_up`.
- New `db::start_search_rebuild`, `db::stop_search_rebuild` and `db::SearchRebuildEvent`: a single background worker that finishes the v15 search index rebuild in bounded batches, borrowing the host's writer for one step at a time (bogusyogi/rightkit#1515).
- `db::fts_index::rebuild_step` no longer re-indexes after another caller has swapped the new index in, which left the old index undropped; a batch size of zero counts as one (bogusyogi/rightkit#1564).
- Breaking: `MailStoreHost` replaces `get_or_create_db_key`, `read_pending_db_key`, `promote_pending_db_key`, `new_db_key` and `begin_key_rotation` with `key_store() -> Arc<dyn ProtectedKeyStore>`; `KeyRotation` is removed. The protected-storage types are re-exported from `host`.
- Breaking: `db::rekey(writer: &mut Option<Connection>, db_path, RekeyOptions)` replaces `rekey(&Connection)`. It closes the writer, drops the store lock, rotates through rightkit-db and reopens. The previous key is retained by default.
- Breaking: `db::open_at` mints a key only when the database file does not exist. An existing file with no stored key is refused.
- Breaking: features `sqlcipher-libtomcrypt` (default) and `sqlcipher-system` select the SQLCipher provider.
- Breaking: `key_store()` returns `Result`; `OpenResult` gains `degraded`; `rekey` returns `Result<Option<String>, String>` (the degraded reason of the reopen); `RekeyOptions` gains `drop_retained`, and a rotation that would destroy a different retained key is refused without it.
- New held-work API for a store carried over from an older install: `db::hold_carried_over(&mut Connection)` marks every queued, scheduled and failed send and every queued label change, once, so none goes out until the person decides; `db::held_list`, `db::held_send_again` and `db::held_discard` review, release and remove them (`HeldWork`, `HeldMessage`, `HeldChange`, `HeldSend`).
- Breaking: `db::list_outbox` and `db::count_outbox_status` report a new status, `held`, and `list_outbox` sorts held rows after all others.
- New `MailStoreHost::legacy_staging_accounts()` (none by default): accounts an earlier version staged a key change under, so a change it left unfinished is recovered.
- New `db::current_key()`: the key that opened the held database, else the stored primary key; never minted.
- Open and rekey run on rightkit-db's encrypted lifecycle. Existing keys and a `.rotation-pending` marker stay readable through rightkit-credentials' `CredentialsKeyStore`.

## 0.2.3

- The doc comment of `set_download_base_url` no longer shows `option_env!` in its example: it now says the host passes a URL it baked in at its own build or read at run time. Documentation only; no code or API change.

## 0.2.2

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.1 requires 0.4.9. The 0.2.1 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.1

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-app-settings` 0.3 -> 0.4, `rightkit-embed` 0.6 -> 0.7, `rightkit-job-queue` 0.5 -> 0.6, `rightkit-models` 0.5 -> 0.7, `rightkit-onnx` 0.2 -> 0.3. 0.1.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.0 in place (#1572). No source change in this crate since 0.1.0.

## Unreleased

- Public for hosts that call them from outside the store (rustdoc added, names unchanged): `db::pragma_optimize`, `db::store_lock::release`, `db::fts_index::migrate_v15` (module `db::fts_index` is now public), `db::free_space::free_bytes`, `db::query_map_collect`, `db::now_ms`, `db::fts_text::html_to_text`, `attach_cache::cache_set` and `attach_cache::enforce_shared_budget`.
- New `db::open_keyed(db_path, key)`: one keyed, verified writer connection with the store's open contract and no lock, migration or schema step (for short-lived maintenance connections such as a WAL checkpoint).
- New `db::semantic::model_install::set_download_base_url` and `download_base_url`: the host may supply the embedding-model download base URL from its own build variable; `DOWNLOAD_BASE_URL` (`RIGHTKIT_EMBED_MODEL_URL`) stays the default.
- `db::rebuild_step`, `db::RebuildStep` and `db::REBUILD_BATCH` are public: the resumable full-text rebuild that `migrate_v15` registers for a populated mailbox had no caller reachable from outside the crate, so it could never finish (its only callers were unit tests, since removed). The host app's background job drives it.
- `data_dir`: docs no longer name a test-mode refusal; the per-process fallback folder after a host refusal is `<app>-no-data-dir-<pid>` (was `<app>-under-test-<pid>`).
- Pre-migration backup hooks are closures (rightkit-db `BackupName`/`VerifyBackup`, rightkit#770): the key, timestamp name and message-count check are captured per migration, replacing the thread-local that carried them.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from MailRight (src-tauri db/*, db_schema, db_sync_apply, attach_cache, safety).
