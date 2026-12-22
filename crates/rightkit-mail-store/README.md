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

## Search index rebuild

Upgrading a populated mailbox to schema v15 keeps the old search index in service and registers a rebuild. The
host finishes it with one call after every open and unlock:

```rust
db::start_search_rebuild(
    move |step| {
        let writer = writer.lock().map_err(|e| e.to_string())?;
        step(writer.as_ref().ok_or("database not open")?);
        Ok(())
    },
    |event| { /* log SearchRebuildEvent */ },
)?;
```

One worker thread borrows the writer for one batch (`REBUILD_BATCH` messages) or one cleanup step at a time, and
pauses between them. Return `Err` from the closure while the database is locked or closed. `db::stop_search_rebuild`,
a lock or a quit can interrupt it; the next start resumes at the stored cursor.

## Held work

Sends and label changes left in a carried-over store's queues wait for the person.

- After a carry-over, call `db::hold_carried_over(&mut conn)` once, after the open and before the connection is
  published. It holds everything queued, scheduled or failed, whatever its time stamp; later calls do nothing.
  If it fails, do not publish the connection.
- A held send has status `held` in `db::list_outbox`, which returns at most 100 rows with held rows last.
  `db::held_list` returns every held send and label change.
- `db::held_send_again(&mut conn, "message", id)` claims the row and returns it. Send `HeldSend::rfc822` once
  for `HeldSend::account_id`, without `db::outbox_begin_send`, then record `sent`, `failed` or `uncertain` with
  `db::outbox_update_status` inside `db::outbox_record_outcome`. A `failed` one is retried like any failed send,
  up to `db::MAX_SEND_ATTEMPTS` attempts.
  Record a failure that never reached the server as `unsent`; it counts no attempt. A row with
  `OutboxRow::given_up` is sent again only through `db::outbox_send_again`.
- `db::held_send_again(&mut conn, "change", id)` makes the label change due again and returns `None`.
- `db::held_discard` removes a held row.

The default feature `sqlcipher-libtomcrypt` selects the SQLCipher provider; use `default-features = false` with
`sqlcipher-system` for the system provider.
