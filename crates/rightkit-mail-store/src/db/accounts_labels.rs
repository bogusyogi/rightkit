use super::*;
mod sync_apply;
pub use sync_apply::*;
mod account_removal;
pub use account_removal::*;
/// The `settings(key, value)` table, accessed through the caller's borrowed
/// connection (or transaction, which derefs to it) so calls join its transaction.
fn settings() -> rightkit_app_settings::SqlSettings {
    rightkit_app_settings::SqlSettings::new(rightkit_app_settings::Schema::new(
        crate::host::host().app_slug(),
        1,
    ))
}
/// When a compose draft was last written or removed, Unix milliseconds: a draft row carries no
/// time of its own.
const DRAFT_CHANGED_SETTING: &str = "compose_draft_changed_ms";
/// Stamped before the draft row itself, so a change is never newer than its stamp says.
fn stamp_draft_change(conn: &Connection, key: &str) -> Result<(), String> {
    if !key.starts_with(COMPOSE_DRAFT_PREFIX) {
        return Ok(());
    }
    settings()
        .set(conn, DRAFT_CHANGED_SETTING, &now_ms().to_string())
        .map_err(|e| format!("set setting {DRAFT_CHANGED_SETTING}: {e}"))
}
/// The time of the newest user work the store holds, Unix milliseconds, 0 for none: a queued
/// message, a queued label change, or a local draft written or removed.
pub fn newest_user_work_ms(conn: &Connection) -> Result<i64, String> {
    conn.query_row(
        "SELECT COALESCE(MAX(t), 0) FROM (
           SELECT MAX(created_ms) AS t FROM outbox
           UNION ALL SELECT MAX(created_ms) FROM pending_ops
           UNION ALL SELECT CAST(value AS INTEGER) FROM settings WHERE key = ?1)",
        [DRAFT_CHANGED_SETTING],
        |r| r.get(0),
    )
    .map_err(|e| format!("newest user work: {e}"))
}
pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    stamp_draft_change(conn, key)?;
    settings()
        .set(conn, key, value)
        .map_err(|e| format!("set setting {key}: {e}"))
}
pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    settings()
        .get(conn, key)
        .map_err(|e| format!("get setting {key}: {e}"))
}
/// Delete one setting; absent keys are not an error.
pub fn remove_setting(conn: &Connection, key: &str) -> Result<(), String> {
    stamp_draft_change(conn, key)?;
    settings()
        .remove(conn, key)
        .map(|_| ())
        .map_err(|e| format!("remove setting {key}: {e}"))
}
/// Every `(key, value)` setting whose key starts with `prefix`, ordered by key.
pub fn list_settings(conn: &Connection, prefix: &str) -> Result<Vec<(String, String)>, String> {
    settings()
        .list(conn, prefix)
        .map_err(|e| format!("list settings {prefix}: {e}"))
}

/// The settings key prefix of the locally kept compose drafts, `<prefix><account>:<id>`.
pub const COMPOSE_DRAFT_PREFIX: &str = "compose_draft:";

/// The RFC 822 Message-IDs a reply refers to, oldest first with the parent last: the stored ids of
/// the thread up to `message_id`, or, with none given, of the whole thread. Drafts are left out.
pub fn reply_reference_ids(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
    message_id: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut ids = crate::db::query_map_collect(
        conn,
        "SELECT rfc822_message_id FROM messages
          WHERE account_id = ?1 AND thread_id = ?2 AND rfc822_message_id <> ''
            AND COALESCE(label_ids, '') NOT LIKE '%\"DRAFT\"%'
            AND (?3 IS NULL OR internal_date <=
                 (SELECT internal_date FROM messages WHERE account_id = ?1 AND id = ?3))
          ORDER BY internal_date DESC LIMIT 20",
        params![account_id, thread_id, message_id],
        "reply references",
        |r| r.get::<_, String>(0),
    )?;
    ids.reverse();
    Ok(ids)
}

/// Color palette cycled per account so the unified inbox can color-code rows.
const ACCOUNT_COLORS: &[&str] = &[
    "#C46A3D", "#6E8B6B", "#B07A84", "#7E8AA8", "#B59A52", "#8A6BA8",
];
pub fn upsert_account(conn: &Connection, email: &str) -> Result<(), String> {
    let display = email.split('@').next().unwrap_or(email).to_string();
    // Deterministic color: FNV-1a byte-fold so re-adding the same account always
    // picks the same color, regardless of how many other accounts currently exist.
    let color_idx = email
        .bytes()
        .fold(2166136261u32, |h, b| h.wrapping_mul(16777619) ^ b as u32)
        as usize
        % ACCOUNT_COLORS.len();
    let color = ACCOUNT_COLORS[color_idx];
    conn.execute(
        "INSERT INTO accounts(id, display_name, color, created_at)
         VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO NOTHING",
        rightkit_db::rusqlite::params![email, display, color, now_ms()],
    )
    .map_err(|e| format!("upsert account: {e}"))?;
    conn.execute(
        "INSERT INTO sync_state(account_id) VALUES(?1)
         ON CONFLICT(account_id) DO NOTHING",
        [email],
    )
    .map_err(|e| format!("init sync_state: {e}"))?;
    Ok(())
}
// `remove_account_tx` (L7, transactional) lives in `accounts_labels/account_removal.rs`.
/// Append one `audit_log` row. A caller that changes the mailbox writes it in the same transaction,
/// so the change and its record are kept or lost together.
pub fn audit(
    conn: &Connection,
    kind: &str,
    account_id: Option<&str>,
    detail: &str,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO audit_log(at, kind, account_id, detail) VALUES(?1, ?2, ?3, ?4)",
        rightkit_db::rusqlite::params![now_ms(), kind, account_id, detail],
    )
    .map(|_| ())
    .map_err(|e| format!("write audit record: {e}"))
}
#[derive(serde::Serialize)]
pub struct AccountRow {
    pub id: String,
    pub display_name: String,
    pub color: String,
    pub last_error: Option<String>,
    /// Epoch-ms of the last sync attempt (success or failure), for the Settings
    /// sync-health card. None until the first sync stamps it.
    pub last_sync_at: Option<i64>,
}
pub fn list_accounts(conn: &Connection) -> Result<Vec<AccountRow>, String> {
    crate::db::query_map_collect(
        conn,
        "SELECT id, display_name, color, last_error, last_sync_at \
         FROM accounts ORDER BY created_at",
        [],
        "accounts",
        |r| {
            Ok(AccountRow {
                id: r.get(0)?,
                display_name: r.get(1)?,
                color: r.get(2)?,
                last_error: r.get(3)?,
                last_sync_at: r.get(4)?,
            })
        },
    )
}
/// Update an account's display name and accent color (Settings → account card).
/// Local-only metadata; does not touch Gmail. Empty `display_name` is rejected so
/// the row never loses its label.
pub fn set_account_display(
    conn: &Connection,
    account_id: &str,
    display_name: &str,
    color: &str,
) -> Result<(), String> {
    let name = display_name.trim();
    if name.is_empty() {
        return Err("display name cannot be empty".into());
    }
    conn.execute(
        "UPDATE accounts SET display_name = ?2, color = ?3 WHERE id = ?1",
        params![account_id, name, color],
    )
    .map(|_| ())
    .map_err(|e| format!("set account display: {e}"))
}
pub fn thread_message_ids(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
) -> Result<Vec<String>, String> {
    crate::db::query_map_collect(
        conn,
        "SELECT id FROM messages WHERE account_id = ?1 AND thread_id = ?2",
        params![account_id, thread_id],
        "msg ids",
        |r| r.get::<_, String>(0),
    )
}
/// Mark every message in a thread read (local state).
pub fn set_thread_read(conn: &Connection, account_id: &str, thread_id: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE messages SET unread = 0 WHERE account_id = ?1 AND thread_id = ?2",
        params![account_id, thread_id],
    )
    .map_err(|e| format!("mark messages read: {e}"))?;
    conn.execute(
        "UPDATE threads SET unread = 0 WHERE account_id = ?1 AND id = ?2",
        params![account_id, thread_id],
    )
    .map_err(|e| format!("mark thread read: {e}"))?;
    // The UNREAD view lists by label, and a rollup rebuild reads the messages' labels.
    local_drop_label(conn, account_id, thread_id, "UNREAD")
}
/// Mark every message in a thread unread (local state).
pub fn set_thread_unread(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
) -> Result<(), String> {
    conn.execute(
        "UPDATE messages SET unread = 1 WHERE account_id = ?1 AND thread_id = ?2",
        params![account_id, thread_id],
    )
    .map_err(|e| format!("mark messages unread: {e}"))?;
    conn.execute(
        "UPDATE threads SET unread = 1 WHERE account_id = ?1 AND id = ?2",
        params![account_id, thread_id],
    )
    .map_err(|e| format!("mark thread unread: {e}"))?;
    local_add_label(conn, account_id, thread_id, "UNREAD")
}
/// Marks a reply of a muted thread that Gmail has in the inbox and this store keeps out; the
/// row's value is the thread id. `<prefix><account>:<message>`.
const HELD_REPLY_PREFIX: &str = "muted_held:";

pub(super) fn held_reply_key(account_id: &str, message_id: &str) -> String {
    format!("{HELD_REPLY_PREFIX}{account_id}:{message_id}")
}

/// Forget the held replies of one thread, first putting them back in the inbox when `restore`.
fn release_held_replies(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
    restore: bool,
) -> Result<(), String> {
    let prefix = held_reply_key(account_id, "");
    let mut restored = false;
    for (key, thread) in list_settings(conn, &prefix)? {
        if thread != thread_id {
            continue;
        }
        if let Some(message_id) = key.strip_prefix(&prefix).filter(|_| restore) {
            set_message_label(conn, account_id, message_id, "INBOX", true)?;
            restored = true;
        }
        remove_setting(conn, &key)?;
    }
    if restored {
        refresh_thread_label(conn, account_id, thread_id, "INBOX")?;
    }
    Ok(())
}

/// Optimistically drop a label from a thread locally (e.g. archive removes
/// INBOX so the thread leaves the Inbox folder immediately). The next sync
/// reconciles the authoritative server state.
pub fn local_drop_label(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
    label: &str,
) -> Result<(), String> {
    // Unmuting puts held replies back, where Gmail has them. Taking the thread out of the inbox
    // removes them in Gmail too, so there is nothing left to put back.
    if label == "MUTED" || label == "INBOX" {
        release_held_replies(conn, account_id, thread_id, label == "MUTED")?;
    }
    conn.execute(
        "DELETE FROM thread_labels WHERE account_id = ?1 AND thread_id = ?2 AND label = ?3",
        params![account_id, thread_id, label],
    )
    .map_err(|e| format!("drop label: {e}"))?;
    // Also strip it from each message's label_ids JSON — `rebuild_rollups`
    // rebuilds thread_labels from messages.label_ids on every sync, so leaving
    // the message labels stale would resurrect the dropped label on the next
    // sync (the "deleted mail comes back" bug).
    conn.execute(
        "UPDATE messages
            SET label_ids = (
                SELECT json_group_array(value)
                FROM json_each(messages.label_ids)
                WHERE value <> ?3
            )
          WHERE account_id = ?1 AND thread_id = ?2 AND messages.label_ids IS NOT NULL",
        params![account_id, thread_id, label],
    )
    .map(|_| ())
    .map_err(|e| format!("drop label from messages: {e}"))
}
/// Optimistically add a label to a thread locally (e.g. trash adds TRASH).
pub fn local_add_label(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
    label: &str,
) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO thread_labels(account_id, thread_id, label) VALUES(?1, ?2, ?3)",
        params![account_id, thread_id, label],
    )
    .map_err(|e| format!("add label: {e}"))?;
    // Mirror into each message's label_ids JSON (see local_drop_label) so a
    // later rebuild_rollups keeps the optimistic label instead of dropping it.
    conn.execute(
        "UPDATE messages
            SET label_ids = (
                SELECT json_group_array(value) FROM (
                    SELECT value FROM json_each(COALESCE(messages.label_ids, '[]'))
                    UNION
                    SELECT ?3
                )
            )
          WHERE account_id = ?1 AND thread_id = ?2
            AND NOT EXISTS(
                SELECT 1 FROM json_each(COALESCE(messages.label_ids, '[]')) WHERE value = ?3
            )",
        params![account_id, thread_id, label],
    )
    .map(|_| ())
    .map_err(|e| format!("add label to messages: {e}"))
}
/// Set a thread's starred flag (optimistic mirror of the STARRED label so the
/// list reflects a star toggle before the next sync).
pub fn set_thread_starred(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
    starred: bool,
) -> Result<(), String> {
    conn.execute(
        "UPDATE threads SET starred = ?3 WHERE account_id = ?1 AND id = ?2",
        params![account_id, thread_id, starred as i64],
    )
    .map(|_| ())
    .map_err(|e| format!("set thread starred: {e}"))
}
/// Each message of a thread and whether it carries `label`, so that a label change can be
/// reversed exactly. UNREAD is read from the `unread` column, which marking read updates.
pub fn thread_label_presence(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
    label: &str,
) -> Result<Vec<(String, bool)>, String> {
    crate::db::query_map_collect(
        conn,
        "SELECT id, CASE WHEN ?3 = 'UNREAD' THEN unread <> 0 ELSE EXISTS(
             SELECT 1 FROM json_each(COALESCE(messages.label_ids, '[]')) WHERE value = ?3
         ) END
         FROM messages WHERE account_id = ?1 AND thread_id = ?2",
        params![account_id, thread_id, label],
        "label presence",
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
    )
}
/// Add or remove one label on one message (local state). Follow with [`refresh_thread_label`].
pub fn set_message_label(
    conn: &Connection,
    account_id: &str,
    message_id: &str,
    label: &str,
    present: bool,
) -> Result<(), String> {
    let sql = if present {
        "UPDATE messages SET label_ids = (
             SELECT json_group_array(value) FROM (
                 SELECT value FROM json_each(COALESCE(messages.label_ids, '[]'))
                 UNION SELECT ?3
             )
         )
         WHERE account_id = ?1 AND id = ?2"
    } else {
        "UPDATE messages SET label_ids = (
             SELECT json_group_array(value)
             FROM json_each(COALESCE(messages.label_ids, '[]')) WHERE value <> ?3
         )
         WHERE account_id = ?1 AND id = ?2"
    };
    conn.execute(sql, params![account_id, message_id, label])
        .map_err(|e| format!("set message label: {e}"))?;
    if label == "UNREAD" {
        conn.execute(
            "UPDATE messages SET unread = ?3 WHERE account_id = ?1 AND id = ?2",
            params![account_id, message_id, present as i64],
        )
        .map_err(|e| format!("set message unread: {e}"))?;
    }
    Ok(())
}
/// Bring a thread's label row (and its unread or starred flag) in line with its messages.
pub fn refresh_thread_label(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
    label: &str,
) -> Result<(), String> {
    let present = thread_label_presence(conn, account_id, thread_id, label)?
        .iter()
        .any(|(_, has)| *has);
    let sql = if present {
        "INSERT OR IGNORE INTO thread_labels(account_id, thread_id, label) VALUES(?1, ?2, ?3)"
    } else {
        "DELETE FROM thread_labels WHERE account_id = ?1 AND thread_id = ?2 AND label = ?3"
    };
    conn.execute(sql, params![account_id, thread_id, label])
        .map_err(|e| format!("refresh thread label: {e}"))?;
    match label {
        "UNREAD" => conn
            .execute(
                "UPDATE threads SET unread = ?3 WHERE account_id = ?1 AND id = ?2",
                params![account_id, thread_id, present as i64],
            )
            .map(|_| ())
            .map_err(|e| format!("refresh thread unread: {e}")),
        "STARRED" => set_thread_starred(conn, account_id, thread_id, present),
        _ => Ok(()),
    }
}
/// Count threads carrying a label (sidebar folder badges, e.g. DRAFT). When
/// `account` is Some, scope to that account so the badge matches the
/// account-scoped folder view; None counts across all accounts.
pub fn count_threads_with_label(
    conn: &Connection,
    account: Option<&str>,
    label: &str,
) -> Result<i64, String> {
    conn.query_row(
        "SELECT count(*) FROM thread_labels tl
         WHERE tl.label = ?1 AND (?2 IS NULL OR tl.account_id = ?2)
           AND NOT EXISTS(
             SELECT 1 FROM snoozes s
             WHERE s.account_id = tl.account_id AND s.thread_id = tl.thread_id
               AND s.until_ms > ?3
           )",
        params![label, account, now_ms()],
        |r| r.get(0),
    )
    .map_err(|e| format!("count label: {e}"))
}
/// The set of labels carried by a thread (union across its messages), for the
/// reader's label chips. Caller filters out non-display labels (UNREAD, etc.).
pub fn thread_label_list(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
) -> Result<Vec<String>, String> {
    crate::db::query_map_collect(
        conn,
        "SELECT label FROM thread_labels
         WHERE account_id = ?1 AND thread_id = ?2 ORDER BY label",
        params![account_id, thread_id],
        "thread labels",
        |r| r.get::<_, String>(0),
    )
}
#[derive(serde::Serialize)]
pub struct LabelRow {
    pub id: String,
    pub name: String,
    pub label_type: String, // "system" | "user"
    pub total: i64,
    pub unread: i64,
    /// Background color hex synced from Gmail, if the user set one server-side.
    pub color: Option<String>,
}
/// The account's full label catalog with per-label thread + unread counts, for a
/// data-driven sidebar. This is what makes the user's real labels (custom +
/// system) render instead of a hardcoded folder list. Labels with zero threads
/// are still returned (the UI decides what to show).
pub fn list_label_catalog(conn: &Connection, account_id: &str) -> Result<Vec<LabelRow>, String> {
    crate::db::query_map_collect(
        conn,
        "SELECT l.id, l.name, l.type,
           (SELECT COUNT(*) FROM thread_labels tl
              WHERE tl.account_id = l.account_id AND tl.label = l.id
                AND NOT EXISTS(SELECT 1 FROM snoozes s WHERE s.account_id = tl.account_id
                  AND s.thread_id = tl.thread_id AND s.until_ms > ?2)) AS total,
           (SELECT COUNT(*) FROM thread_labels tl
              JOIN threads t ON t.account_id = tl.account_id AND t.id = tl.thread_id
              WHERE tl.account_id = l.account_id AND tl.label = l.id AND t.unread = 1
                AND NOT EXISTS(SELECT 1 FROM snoozes s WHERE s.account_id = tl.account_id
                  AND s.thread_id = tl.thread_id AND s.until_ms > ?2)) AS unread,
           l.color
         FROM labels l
         WHERE l.account_id = ?1
         ORDER BY l.name",
        params![account_id, now_ms()],
        "label catalog",
        |r| {
            Ok(LabelRow {
                id: r.get(0)?,
                name: r.get(1)?,
                label_type: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                total: r.get(3)?,
                unread: r.get(4)?,
                color: r.get::<_, Option<String>>(5)?,
            })
        },
    )
}
/// Record (or clear) the last sync error for an account, stamping last_sync_at.
pub fn set_account_error(
    conn: &Connection,
    account_id: &str,
    err: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "UPDATE accounts SET last_error = ?2, last_sync_at = ?3 WHERE id = ?1",
        params![account_id, err, now_ms()],
    )
    .map(|_| ())
    .map_err(|e| format!("set account error: {e}"))
}
