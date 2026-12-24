use super::*;

/// Minimum interval between contact syncs of one account.
const CONTACTS_SYNC_INTERVAL_MS: i64 = 6 * 60 * 60 * 1000; // 6h

/// Pause between rollup repair chunks so UI writes can take the writer.
const REPAIR_CHUNK_PAUSE: std::time::Duration = std::time::Duration::from_millis(5);

/// Log why a step stopped. A locked database is expected and is not logged.
pub(super) fn note_store_error(step: &str, error: &str) {
    if !crate::db_gate::is_locked_error(error) {
        crate::write_perf_diag(&format!("SYNC {step}_failed reason={error}"));
    }
}

/// The writer guard, or `None` (logged) when an earlier holder panicked: the step
/// stops and runs again on a later pass.
fn writer(state: &crate::AppState) -> Option<std::sync::MutexGuard<'_, crate::DbInner>> {
    match state.inner.lock() {
        Ok(guard) => Some(guard),
        Err(_) => {
            crate::write_perf_diag("SYNC writer_unavailable after a panic");
            None
        }
    }
}

/// Fetches the account's contacts (no lock across the await), then replaces the
/// account's cache in one transaction. Best-effort: `list_all_contacts`
/// failures are swallowed (the existing cache keeps serving). This is what makes
/// compose autocomplete work offline and without a per-keystroke round-trip.
///
/// L7: converted to the repos facade. The throttle read goes through
/// `repos.settings.setting_get`; the cache-replace + stamp write (the one
/// mutable-conn case in this lane, since `db::cache_contacts` opens its own
/// transaction) goes through the dedicated
/// `repos.write.cache_contacts_and_stamp` method instead of
/// `state.inner.lock()` + `guard.conn.as_mut()`.
pub(crate) async fn run_contacts_sync_step(
    app: &crate::engine_api::StateRef,
    client_id: &str,
    client_secret: &str,
    account_id: &str,
    refresh: &str,
) {
    let repos = crate::runtime::repos::build_repos(app.clone());
    let key = format!("contacts_synced_at:{account_id}");
    // Throttle: skip if synced within the interval.
    let last = match repos.settings.setting_get(&key) {
        Ok(stamp) => stamp.and_then(|v| v.parse::<i64>().ok()).unwrap_or(0),
        Err(e) => return note_store_error("contacts_stamp_read", &e),
    };
    if db::now_ms() - last < CONTACTS_SYNC_INTERVAL_MS {
        return;
    }

    // Fetch all contacts with NO lock held across the network await.
    let contacts = match crate::people::list_all_contacts(client_id, client_secret, refresh).await {
        Ok(c) => c,
        // Best effort: keep the existing cache; no stamp, so the next pass retries.
        // The class or status only: the rest is Google's response body.
        Err(e) => {
            return crate::write_perf_diag(&format!(
                "SYNC contacts_fetch_failed reason={}",
                e.split(':').next().unwrap_or_default()
            ))
        }
    };

    // Flatten one row per (contact, email).
    let mut rows: Vec<db::CachedContact> = Vec::new();
    for c in &contacts {
        for email in &c.emails {
            rows.push(db::CachedContact {
                name: c.display_name.clone(),
                email: email.clone(),
                photo_url: c.photo_url.clone(),
            });
        }
    }

    // L4: no per-write TRUNCATE here — this ran inside the held writer lock
    // on every contacts sync (every 6h, small write). The pass-boundary +
    // quit/lock/open checkpoints keep the WAL bounded; this hot path no
    // longer pays for its own.
    if let Err(e) = repos
        .write
        .cache_contacts_and_stamp(account_id, &rows, &key)
    {
        note_store_error("contacts_cache", &e);
    }
}

/// Passes one page is held for `http` / `transient` skips before the walk gives
/// those messages up: a message that always fails must not stop older mail.
const MAX_HELD_PASSES: u32 = 10;

/// What a fetched page's skipped messages mean for the cursor.
#[derive(Debug, PartialEq, Eq)]
enum PageStep {
    Advance,
    /// Keep the cursor. `Some` is the updated pass count to store.
    Hold(Option<String>),
    /// Held `MAX_HELD_PASSES` times: log the ids and advance.
    GiveUp,
}

/// Judges a page by the classes of its skipped messages. `parse` is permanent
/// and never holds. `http` and `transient` may be permanent, so their passes on
/// one cursor are counted in `record` (`"<passes>:<token>"`). Any other class
/// (`auth`, `rate_limited`, `uncertain`) is about the account or the service,
/// not one message: it holds without counting.
fn page_step<'a>(
    reasons: impl Iterator<Item = &'a str> + Clone,
    record: Option<&str>,
    token: &str,
) -> PageStep {
    if reasons.clone().all(|reason| reason == "parse") {
        return PageStep::Advance;
    }
    let mut reasons = reasons;
    if !reasons.all(|reason| matches!(reason, "parse" | "http" | "transient")) {
        return PageStep::Hold(None);
    }
    let held = record
        .and_then(|r| r.split_once(':'))
        .filter(|(_, held_token)| *held_token == token)
        .and_then(|(passes, _)| passes.parse::<u32>().ok())
        .unwrap_or(0)
        .saturating_add(1);
    if held >= MAX_HELD_PASSES {
        PageStep::GiveUp
    } else {
        PageStep::Hold(Some(format!("{held}:{token}")))
    }
}

/// Records the message ids a walk is moving past after `MAX_HELD_PASSES`.
fn log_given_up(walk: &str, account_id: &str, outcome: &gmail::SyncOutcome) {
    let ids: Vec<String> = outcome
        .skipped
        .iter()
        .filter(|s| s.reason != "parse")
        .map(|s| format!("{}:{}", s.id, s.reason))
        .collect();
    crate::write_perf_diag(&format!(
        "SYNC {walk}_gave_up account={account_id} passes={MAX_HELD_PASSES} ids=[{}]",
        ids.join(", ")
    ));
}

/// Stored in place of the archive walk's page token after a full sync: the walk starts over from
/// the newest mail. A page token is never this word.
const REWIND: &str = "rewind";

fn token_key(account_id: &str) -> String {
    format!("download_all_token:{account_id}")
}

/// The page token of the next archive step; `None` lists from the newest mail.
fn read_cursor(
    conn: &rightkit_db::rusqlite::Connection,
    account_id: &str,
) -> Result<Option<String>, String> {
    let key = token_key(account_id);
    match db::get_setting(conn, &key)? {
        Some(token) if token == REWIND => {
            db::set_setting(conn, &key, "")?;
            Ok(None)
        }
        token => Ok(token.filter(|t| !t.is_empty())),
    }
}

/// Move the walk past a stored page; the last page completes the archive. All or nothing: a
/// half-written completion would leave the archive unmarked or a stale cursor behind. A full sync
/// that landed while the page was fetched wins: nothing is written. Returns whether the archive
/// is now complete.
fn advance_cursor(
    conn: &rightkit_db::rusqlite::Connection,
    account_id: &str,
    next: Option<&str>,
) -> Result<bool, String> {
    let token_key = token_key(account_id);
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    if db::get_setting(&tx, &token_key)?.as_deref() == Some(REWIND) {
        return Ok(false);
    }
    db::set_setting(&tx, &format!("download_all_held:{account_id}"), "")?;
    match next {
        Some(t) => db::set_setting(&tx, &token_key, t)?,
        None => {
            // Whole mailbox archived: flip full_archive on, stop the job.
            db::set_setting(&tx, &format!("full_archive:{account_id}"), "1")?;
            db::set_setting(&tx, &format!("download_all_active:{account_id}"), "0")?;
            db::set_setting(&tx, &token_key, "")?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(next.is_none())
}

/// Store a sync result. A full sync brings headers only, so a finished archive download is
/// started again, and an unfinished one walks again from the newest mail: both fetch just the
/// messages without a body.
pub(crate) fn apply_sync_work(
    conn: &rightkit_db::rusqlite::Connection,
    account_id: &str,
    work: gmail::SyncWork,
) -> Result<usize, String> {
    let full = matches!(work, gmail::SyncWork::Full(_));
    // Before the headers are stored, so they are never left behind a kept page token.
    if full {
        db::set_setting(conn, &token_key(account_id), REWIND)?;
    }
    let stored = db::apply_sync_work(conn, account_id, work)?;
    if full && db::get_setting(conn, &format!("full_archive:{account_id}"))?.as_deref() == Some("1")
    {
        db::set_setting(conn, &format!("download_all_active:{account_id}"), "1")?;
    }
    Ok(stored)
}

/// One bounded step of the "Download all mail" archive (T22): fetch FULL bodies
/// for messages that don't have one yet, walking `messages.list` backward via a
/// persistent cursor. Active only while `download_all_active:<acct>` is set
/// (clearing it cancels). When the listing is exhausted it sets
/// `full_archive:<acct>` so local search becomes the default (T21) and stops.
/// One page is 50 gets (20 units each) + 1 list ≈ 1,005 quota units; the
/// download loop runs one page per account every 20 s, about 3,000 units/min of
/// the 6,000 per-user cap. `backoff` is set when the next page should wait, and
/// `retry_after` to the wait Gmail named, which normal sync honours too.
pub(crate) async fn run_download_all_step(
    app: &crate::engine_api::StateRef,
    client_id: &str,
    client_secret: &str,
    account_id: &str,
    refresh: &str,
    backoff: &mut Option<std::time::Duration>,
    retry_after: &mut std::time::Duration,
) {
    const DL_BATCH: u32 = 50;
    /// The wait after a failed or rate-limited page that named none.
    const DEFAULT_BACKOFF: std::time::Duration = std::time::Duration::from_secs(60);
    let active_key = format!("download_all_active:{account_id}");
    let held_key = format!("download_all_held:{account_id}");

    let (active, token) = {
        let state = app.app_state();
        let Some(guard) = writer(state) else {
            return;
        };
        let Some(conn) = guard.conn.as_ref() else {
            return;
        };
        let active = match db::get_setting(conn, &active_key) {
            Ok(v) => v.is_some_and(|v| v == "1"),
            Err(e) => return note_store_error("download_all_active_read", &e),
        };
        // An unread cursor is not "no cursor": restarting would lose the walk's progress.
        let token = match read_cursor(conn, account_id) {
            Ok(v) => v,
            Err(e) => return note_store_error("download_all_cursor_read", &e),
        };
        (active, token)
    };
    if !active {
        return;
    }

    let (ids, next) = match gmail::list_message_page(
        client_id,
        client_secret,
        refresh,
        "-in:chats",
        token.as_deref(),
        DL_BATCH,
    )
    .await
    {
        Ok(r) => r,
        Err(_) => {
            *backoff = Some(DEFAULT_BACKOFF);
            return;
        }
    };

    let missing: Vec<String> = {
        let state = app.app_state();
        let Some(guard) = writer(state) else {
            return;
        };
        let Some(conn) = guard.conn.as_ref() else {
            return;
        };
        // Deletions noted from here on are not stored again by this page.
        if let Err(e) = db::reset_download_deleted(conn, account_id) {
            return note_store_error("download_all_deleted_reset", &e);
        }
        // Fetch full bodies for ids not yet mirrored OR mirrored without a body.
        match db::messages_missing_body(conn, account_id, &ids) {
            Ok(missing) => missing,
            Err(e) => return note_store_error("download_all_missing_read", &e),
        }
    };
    if !missing.is_empty() {
        // On any failure the cursor stays, so the next pass retries this page.
        let (fetched, stats) =
            gmail::fetch_full_batch_reporting(client_id, client_secret, refresh, &missing).await;
        let rate_limited = stats.rate_limit_replies > 0
            || fetched
                .as_ref()
                .is_ok_and(|o| o.skipped.iter().any(|s| s.reason == "rate_limited"));
        *retry_after = stats.longest_retry_after;
        if rate_limited || fetched.is_err() {
            *backoff = Some(stats.longest_retry_after.max(DEFAULT_BACKOFF));
        }
        let outcome = match fetched {
            Ok(outcome) => outcome,
            Err(e) => {
                crate::write_perf_diag(&format!("SYNC download_all_fetch_failed reason={e}"));
                return;
            }
        };
        if !outcome.skipped.is_empty() {
            crate::write_perf_diag(&format!(
                "SYNC download_all_fetch{}",
                outcome.skip_summary()
            ));
        }
        let started = Instant::now();
        let applied = {
            let state = app.app_state();
            let Some(guard) = writer(state) else {
                return;
            };
            let Some(conn) = guard.conn.as_ref() else {
                return;
            };
            // Incremental per-batch apply (touched threads only); a full
            // rollup consistency repair runs once at archive completion
            // below (rebuild_after_download_all).
            // L4: no per-batch TRUNCATE — this ran on every download-all
            // step (every poll pass while active) inside the held writer
            // lock, extending the critical section. Pass-boundary +
            // quit/lock/open checkpoints keep the WAL bounded.
            // Sync runs beside this loop: what it stored during the fetch is newer
            // than this copy, so only messages still without a body are applied.
            let ids: Vec<String> = outcome.messages.iter().map(|m| m.id.clone()).collect();
            db::messages_missing_body(conn, account_id, &ids).and_then(|still| {
                let deleted = db::download_deleted(conn, account_id)?;
                let fresh: Vec<_> = outcome
                    .messages
                    .iter()
                    .filter(|m| still.contains(&m.id) && !deleted.contains(&m.id))
                    .cloned()
                    .collect();
                db::apply_search_messages(conn, account_id, &fresh)
            })
        };
        if let Err(e) = applied {
            crate::write_perf_diag(&format!("SYNC download_all_apply_failed reason={e}"));
            return;
        }
        let ms = started.elapsed().as_millis();
        if ms >= SLOW_SYNC_STEP_MS {
            crate::write_perf_diag(&format!(
                "SYNC download_all_apply ms={ms} account={account_id} messages={}",
                outcome.messages.len()
            ));
        }
        let step = {
            let state = app.app_state();
            let Some(guard) = writer(state) else {
                return;
            };
            let Some(conn) = guard.conn.as_ref() else {
                return;
            };
            let record = match db::get_setting(conn, &held_key) {
                Ok(v) => v,
                Err(e) => return note_store_error("download_all_held_read", &e),
            };
            let step = page_step(
                outcome.skipped.iter().map(|s| s.reason.as_str()),
                record.as_deref(),
                token.as_deref().unwrap_or_default(),
            );
            if let PageStep::Hold(Some(updated)) = &step {
                // The cursor is held either way; an uncounted pass is counted next time.
                if let Err(e) = db::set_setting(conn, &held_key, updated) {
                    note_store_error("download_all_held_write", &e);
                }
            }
            step
        };
        match step {
            PageStep::Advance => {}
            PageStep::Hold(_) => {
                // The same page is fetched again, so not at once.
                *backoff = Some(backoff.unwrap_or(DEFAULT_BACKOFF));
                return;
            }
            PageStep::GiveUp => log_given_up("download_all", account_id, &outcome),
        }
    }

    // Re-check active in case the user cancelled mid-batch, then advance.
    let mut completed = false;
    {
        let state = app.app_state();
        let Some(guard) = writer(state) else {
            return;
        };
        if let Some(conn) = guard.conn.as_ref() {
            match db::get_setting(conn, &active_key) {
                Ok(v) if v.as_deref() == Some("1") => {}
                Ok(_) => return, // cancelled — leave the cursor where it is for a later resume
                Err(e) => return note_store_error("download_all_active_read", &e),
            }
            // On failure this page runs again.
            match advance_cursor(conn, account_id, next.as_deref()) {
                Ok(done) => completed = done,
                Err(e) => return note_store_error("download_all_advance", &e),
            }
        }
    }
    if completed {
        rebuild_after_download_all(app, account_id).await;
    }
}

/// Completion consistency repair of the account's thread rollups, in
/// key-ordered chunks. Every apply path already maintains rollups, labels,
/// the full-text rows and vectors per batch, so this only recomputes threads
/// whose stored rollup disagrees with `messages` and drops orphans; it never
/// touches the full-text index or the semantic vectors. The writer mutex is
/// taken per chunk (one short transaction) and released between chunks so UI
/// writes interleave; each chunk re-reads `messages` as they are then, so
/// interleaved syncs cannot leave a wrong rollup and no cursor is needed.
async fn rebuild_after_download_all(app: &crate::engine_api::StateRef, account_id: &str) {
    let mut cursor: Option<String> = None;
    loop {
        {
            let state = app.app_state();
            let Some(guard) = writer(state) else {
                return;
            };
            let Some(conn) = guard.conn.as_ref() else {
                return;
            };
            match db::repair_rollups_chunk(
                conn,
                account_id,
                cursor.as_deref(),
                db::REPAIR_CHUNK_THREADS,
            ) {
                Ok(next) => cursor = next,
                // Best effort: a later apply repairs the rollups.
                Err(e) => return note_store_error("download_all_rollup_repair", &e),
            }
            if cursor.is_none() {
                // L9: download-all completion is the boundary where the row
                // distribution shifts the most. Refresh planner stats so
                // the planner picks up the new cardinality on the next
                // pass — PRAGMA optimize is self-limiting, best-effort.
                db::pragma_optimize(conn);
                return;
            }
        }
        tokio::time::sleep_until(tokio::time::Instant::now() + REPAIR_CHUNK_PAUSE).await;
    }
}

/// One bounded step of the resumable metadata backfill. The local mirror only
/// holds a recent window; this walks `messages.list` backward (page token
/// persisted in settings) fetching `format=metadata` for messages not already
/// mirrored, so the list becomes complete + correctly ordered without bodies.
///
/// Quota (verified against Gmail API docs 2026): messages.get = 20 units,
/// messages.list = 5; the per-user cap is 6,000 units/min. One batch is
/// `BACKFILL_BATCH`(50) gets + 1 list ≈ 1,005 units, and runs at most once per
/// poll pass, so even a 10s poll stays at/under the cap. Idempotent (upserts);
/// already-mirrored ids are skipped before any get.
/// L7: converted to the repos facade — cursor/done-flag reads and writes go
/// through `repos.settings`, the existing-id check through
/// `repos.read.existing_message_ids`, and the batch apply through
/// `repos.write.apply_search_messages`. No more direct
/// `state.inner.lock()` in this function.
pub(crate) async fn run_backfill_step(
    app: &crate::engine_api::StateRef,
    client_id: &str,
    client_secret: &str,
    account_id: &str,
    refresh: &str,
) {
    const BACKFILL_BATCH: u32 = 50;
    let done_key = format!("metadata_backfill_done:{account_id}");
    let token_key = format!("metadata_backfill_token:{account_id}");
    let held_key = format!("metadata_backfill_held:{account_id}");
    let repos = crate::runtime::repos::build_repos(app.clone());

    // Read cursor + done flag.
    let done = match repos.settings.setting_get(&done_key) {
        Ok(v) => v.map(|s| s == "1").unwrap_or(false),
        Err(e) => return note_store_error("backfill_done_read", &e),
    };
    if done {
        return;
    }
    // An unread cursor is not "no cursor": restarting would lose the walk's progress.
    let token = match repos.settings.setting_get(&token_key) {
        Ok(v) => v,
        Err(e) => return note_store_error("backfill_cursor_read", &e),
    };

    // Enumerate one page of ids (NO lock held across the network call).
    let (ids, next) = match gmail::list_message_page(
        client_id,
        client_secret,
        refresh,
        "-in:chats",
        token.as_deref(),
        BACKFILL_BATCH,
    )
    .await
    {
        Ok(r) => r,
        Err(_) => return, // transient; retry next pass with the same cursor
    };

    // Skip ids already mirrored, then fetch metadata for the rest.
    let missing: Vec<String> = match repos.read.existing_message_ids(account_id, &ids) {
        Ok(have) => ids
            .iter()
            .filter(|id| !have.contains(*id))
            .cloned()
            .collect(),
        Err(e) => return note_store_error("backfill_existing_read", &e),
    };
    if !missing.is_empty() {
        // On any failure the cursor stays, so the next pass retries this page.
        let outcome =
            match gmail::fetch_metadata_batch(client_id, client_secret, refresh, &missing).await {
                Ok(outcome) => outcome,
                Err(e) => {
                    crate::write_perf_diag(&format!("SYNC backfill_fetch_failed reason={e}"));
                    return;
                }
            };
        if !outcome.skipped.is_empty() {
            crate::write_perf_diag(&format!("SYNC backfill_fetch{}", outcome.skip_summary()));
        }
        let started = Instant::now();
        // L4: no per-batch TRUNCATE — this ran on every metadata backfill step
        // (every poll pass until backfill completes) inside the held writer
        // lock. Pass-boundary + quit/lock/open checkpoints keep the WAL bounded.
        if let Err(e) = repos
            .write
            .apply_search_messages(account_id, &outcome.messages)
        {
            crate::write_perf_diag(&format!("SYNC backfill_apply_failed reason={e}"));
            return;
        }
        let ms = started.elapsed().as_millis();
        if ms >= SLOW_SYNC_STEP_MS {
            crate::write_perf_diag(&format!(
                "SYNC backfill_apply ms={ms} account={account_id} messages={}",
                outcome.messages.len()
            ));
        }
        let record = match repos.settings.setting_get(&held_key) {
            Ok(v) => v,
            Err(e) => return note_store_error("backfill_held_read", &e),
        };
        match page_step(
            outcome.skipped.iter().map(|s| s.reason.as_str()),
            record.as_deref(),
            token.as_deref().unwrap_or_default(),
        ) {
            PageStep::Advance => {}
            PageStep::Hold(updated) => {
                if let Some(updated) = updated {
                    // The cursor is held either way; an uncounted pass is counted next time.
                    if let Err(e) = repos.settings.setting_set(&held_key, &updated) {
                        note_store_error("backfill_held_write", &e);
                    }
                }
                return;
            }
            PageStep::GiveUp => log_given_up("backfill", account_id, &outcome),
        }
    }

    // Advance the cursor. No next token → backfill complete.
    // A held record left behind names the old token, so it is ignored.
    if let Err(e) = repos.settings.setting_set(&held_key, "") {
        note_store_error("backfill_held_clear", &e);
    }
    // The token is cleared only after the done flag is stored; on failure the page runs again.
    let advanced = match &next {
        Some(t) => repos.settings.setting_set(&token_key, t),
        None => repos
            .settings
            .setting_set(&done_key, "1")
            .and_then(|()| repos.settings.setting_set(&token_key, "")),
    };
    if let Err(e) = advanced {
        note_store_error("backfill_advance", &e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_sync_makes_an_unfinished_archive_walk_start_over() {
        const A: &str = "a@x.com";
        let (_dir, conn, _) = crate::test_support::open_db();
        db::upsert_account(&conn, A).unwrap();
        let full = || {
            gmail::SyncWork::Full(gmail::SyncResult {
                outcome: gmail::SyncOutcome {
                    messages: Vec::new(),
                    skipped: Vec::new(),
                },
                labels: Vec::new(),
                history_id: Some("1".into()),
            })
        };
        assert!(!advance_cursor(&conn, A, Some("p3")).unwrap());

        apply_sync_work(&conn, A, full()).unwrap();
        assert_eq!(read_cursor(&conn, A).unwrap(), None);

        // A page listed before the full sync neither moves the walk on nor completes it.
        for next in [Some("p4"), None] {
            apply_sync_work(&conn, A, full()).unwrap();
            assert!(!advance_cursor(&conn, A, next).unwrap());
            assert_eq!(read_cursor(&conn, A).unwrap(), None);
        }
        let complete = db::get_setting(&conn, "full_archive:a@x.com").unwrap();
        assert_eq!(complete, None);
        assert!(advance_cursor(&conn, A, None).unwrap());
    }
}
