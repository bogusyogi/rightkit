# rightkit-mail-store

Mail store over SQLCipher: encrypted open with key candidates and lifetime lock, versioned schema and migration gate with backup, accounts, labels, threads, search adapter, outbox and pending queues, sync apply and the local semantic index.

Moved into RightKit from MailRight (src-tauri db/*, db_schema, db_sync_apply, attach_cache, safety) on 2026-11-01.

## Database keys

The host returns a rightkit-db `ProtectedKeyStore` from `MailStoreHost::key_store` (rightkit-credentials'
`CredentialsKeyStore` is one, behind its `db-adapter` feature). Give it the account that holds the existing
key and a separate recovery account.

- `db::open_at` mints a key only when no database file exists. A file with no stored key is refused untouched.
- An interrupted rotation is settled on the next open. That needs the exclusive store lock, so it reports busy
  while another process holds the database open.
- `db::rekey(&mut writer, path, RekeyOptions::default())` keeps the replaced key in the recovery slot. One
  earlier key is kept: a rotation that would destroy a different one is refused unless `drop_retained` is set.
  Close read pools and other connections first.
- `OpenResult::degraded` says why key storage is not fully reconciled.
- `db::current_key` is the key that opened the database, for short-lived connections (`db::open_keyed`).

## Held work

Sends and label changes left in a carried-over store's queues wait for the person.

- After a carry-over, call `db::hold_carried_over(&mut conn)` once, after the open and before the connection is
  published. It holds everything queued, scheduled or failed, whatever its time stamp; later calls do nothing.
  If it fails, do not publish the connection.
- A held send has status `held` in `db::list_outbox`, which returns at most 100 rows with held rows last.
  `db::held_list` returns every held send and label change.
- `db::held_send_again(&mut conn, "message", id)` claims the row and returns it. Send `HeldSend::rfc822` once
  for `HeldSend::account_id`, without `db::outbox_begin_send`, then record `sent`, `failed` or `uncertain` with
  `db::outbox_update_status` inside `db::outbox_record_outcome`. A `failed` one is retried like any failed send.
- `db::held_send_again(&mut conn, "change", id)` makes the label change due again and returns `None`.
- `db::held_discard` removes a held row.

The default feature `sqlcipher-libtomcrypt` selects the SQLCipher provider; use `default-features = false` with
`sqlcipher-system` for the system provider.
