//! What arrived and what woke up since it was last asked: the mail a notification is due for, and
//! the snoozes that have ended.
use rightkit_db::rusqlite::{params, Connection};

use super::{get_setting, in_txn, now_ms, set_setting};

/// How far behind the newest announced message a late arrival is still announced.
const LATE_ARRIVAL_MS: i64 = 10 * 60 * 1000;

/// The unread inbox messages of one account not reported before, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewMail {
    pub count: usize,
    /// Sender and subject of the newest one.
    pub from: String,
    pub subject: String,
}

/// A snooze whose time has passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueSnooze {
    pub account_id: String,
    pub subject: String,
}

/// `floor`: nothing dated at or before the first call is ever reported (the initial backfill and
/// the archive). `high`: the newest date seen. `seen`: ids already considered within the window.
#[derive(serde::Serialize, serde::Deserialize)]
struct Mark {
    floor: i64,
    high: i64,
    seen: Vec<(String, i64)>,
}

/// Report each new unread inbox message of `account_id` once. Mail the account sent, drafts, spam
/// and trash never count. The first call only records where to start.
pub fn take_new_mail(conn: &Connection, account_id: &str) -> Result<NewMail, String> {
    let key = format!("new_mail_mark:{account_id}");
    let mut found = NewMail::default();
    in_txn(conn, || {
        let stored: Option<Mark> =
            get_setting(conn, &key)?.and_then(|raw| serde_json::from_str(&raw).ok());
        let first = stored.is_none();
        let mut mark = match stored {
            Some(mark) => mark,
            None => {
                let now = now_ms();
                Mark {
                    floor: now,
                    high: now,
                    seen: Vec::new(),
                }
            }
        };
        let since = mark.floor.max(mark.high.saturating_sub(LATE_ARRIVAL_MS));
        let mut statement = conn
            .prepare_cached(
                "SELECT id, internal_date, unread, from_name, from_addr, subject
                   FROM messages
                  WHERE account_id = ?1 AND internal_date > ?2
                    AND EXISTS(SELECT 1 FROM json_each(label_ids) WHERE value = 'INBOX')
                    AND NOT EXISTS(SELECT 1 FROM json_each(label_ids)
                                    WHERE value IN ('SENT','DRAFT','SPAM','TRASH'))
                    AND lower(coalesce(from_addr,'')) <> lower(?1)
                  ORDER BY internal_date DESC",
            )
            .map_err(|e| format!("prepare new mail: {e}"))?;
        let rows = statement
            .query_map(params![account_id, since], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(|e| format!("query new mail: {e}"))?;
        let mut changed = first;
        for row in rows {
            let (id, date, unread, name, addr, subject) =
                row.map_err(|e| format!("read new mail: {e}"))?;
            if mark.seen.iter().any(|(seen, _)| *seen == id) {
                continue;
            }
            if unread && !first {
                if found.count == 0 {
                    found.from = name
                        .filter(|n| !n.trim().is_empty())
                        .or(addr)
                        .unwrap_or_default();
                    found.subject = subject.unwrap_or_default();
                }
                found.count += 1;
            }
            // A future-dated message must not move the window past real mail.
            mark.high = mark.high.max(date.min(now_ms()));
            mark.seen.push((id, date));
            changed = true;
        }
        if changed {
            let keep_after = mark.high.saturating_sub(LATE_ARRIVAL_MS);
            mark.seen.retain(|(_, date)| *date > keep_after);
            let raw = serde_json::to_string(&mark).map_err(|e| format!("new mail mark: {e}"))?;
            set_setting(conn, &key, &raw)?;
        }
        Ok(())
    })?;
    Ok(found)
}

/// Drop the snoozes whose time has passed and return them, each reported once.
pub fn take_due_snoozes(conn: &Connection) -> Result<Vec<DueSnooze>, String> {
    let now = now_ms();
    let mut due = Vec::new();
    in_txn(conn, || {
        let mut statement = conn
            .prepare_cached(
                "SELECT s.account_id, coalesce(t.subject, '')
                   FROM snoozes s
                   LEFT JOIN threads t ON t.account_id = s.account_id AND t.id = s.thread_id
                  WHERE s.until_ms <= ?1",
            )
            .map_err(|e| format!("prepare due snoozes: {e}"))?;
        let rows = statement
            .query_map(params![now], |r| {
                Ok(DueSnooze {
                    account_id: r.get(0)?,
                    subject: r.get(1)?,
                })
            })
            .map_err(|e| format!("query due snoozes: {e}"))?;
        for row in rows {
            due.push(row.map_err(|e| format!("read due snooze: {e}"))?);
        }
        if !due.is_empty() {
            conn.execute("DELETE FROM snoozes WHERE until_ms <= ?1", params![now])
                .map_err(|e| format!("purge snoozes: {e}"))?;
        }
        Ok(())
    })?;
    Ok(due)
}
