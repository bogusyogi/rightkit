use super::*;

pub fn try_acquire_sync_lease(
    conn: &Connection,
    account_id: &str,
    owner: &str,
    ttl_ms: i64,
) -> Result<bool, String> {
    let now = now_ms();
    let n = conn
        .execute(
            "UPDATE sync_state SET lease_owner = ?2, lease_expires_at = ?3
             WHERE account_id = ?1 AND (lease_expires_at IS NULL OR lease_expires_at < ?4)",
            params![account_id, owner, now + ttl_ms, now],
        )
        .map_err(|e| format!("acquire sync lease: {e}"))?;
    Ok(n == 1)
}

/// Release the per-account sync lease.
pub fn release_sync_lease(conn: &Connection, account_id: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE sync_state SET lease_owner = NULL, lease_expires_at = NULL WHERE account_id = ?1",
        [account_id],
    )
    .map(|_| ())
    .map_err(|e| format!("release sync lease: {e}"))
}

/// Upsert the account's label catalog (system + custom). Custom labels are
/// stored even though their folder UI is deferred, so the data isn't thrown
/// away — a synced message's custom labels also land in thread_labels.
pub fn apply_labels(
    conn: &Connection,
    account_id: &str,
    labels: &[LabelInfo],
) -> Result<(), String> {
    for l in labels {
        conn.execute(
            "INSERT INTO labels(account_id, id, name, type, color) VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(account_id, id) DO UPDATE SET
                 name = excluded.name, type = excluded.type, color = excluded.color",
            params![account_id, l.id, l.name, l.label_type, l.color],
        )
        .map_err(|e| format!("upsert label: {e}"))?;
    }
    Ok(())
}

/// Drop the user labels that a full sync's label list no longer has. Gmail sends
/// the whole list in one reply, and a failed read arrives as an empty list, which
/// deletes nothing. System labels stay.
pub(crate) fn drop_deleted_labels(
    conn: &Connection,
    account_id: &str,
    labels: &[LabelInfo],
) -> Result<(), String> {
    if labels.is_empty() {
        return Ok(());
    }
    let listed: Vec<&str> = labels.iter().map(|l| l.id.as_str()).collect();
    let listed = serde_json::to_string(&listed).map_err(|e| format!("label ids: {e}"))?;
    conn.execute(
        "DELETE FROM labels WHERE account_id = ?1 AND type = 'user'
           AND id NOT IN (SELECT value FROM json_each(?2))",
        params![account_id, listed],
    )
    .map(|_| ())
    .map_err(|e| format!("drop deleted labels: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        crate::db::semantic::vec_ext::ensure_registered();
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .expect("enable fk");
        crate::db::migrations::migrate(&conn).expect("migrate");
        crate::db::ensure_runtime_schema(&conn).expect("ensure runtime schema");
        conn
    }

    #[test]
    fn sync_lease_acquire_and_contention() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        assert!(
            try_acquire_sync_lease(&conn, "a@x.com", "s1", 60_000).unwrap(),
            "first claim acquires"
        );
        assert!(
            !try_acquire_sync_lease(&conn, "a@x.com", "s2", 60_000).unwrap(),
            "second claim blocked by the live lease"
        );
        release_sync_lease(&conn, "a@x.com").unwrap();
        assert!(
            try_acquire_sync_lease(&conn, "a@x.com", "s2", 60_000).unwrap(),
            "claim succeeds once released"
        );
    }

    #[test]
    fn expired_sync_lease_is_reclaimable() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        // A ttl in the past means the lease is already expired the instant it is set.
        assert!(try_acquire_sync_lease(&conn, "a@x.com", "s1", -1).unwrap());
        assert!(
            try_acquire_sync_lease(&conn, "a@x.com", "s2", 60_000).unwrap(),
            "an expired lease can be reclaimed by another owner"
        );
    }
}
