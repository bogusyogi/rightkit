use super::*;

/// Which outbox rows a drain should pick up. `send_outbox_batch` filters
/// `list_outbox_all()` down to this predicate before applying `cap`.
#[derive(Clone, Copy)]
pub(crate) enum OutboxFilter {
    /// `dispatch_scheduled_sends`: scheduled rows whose `send_at` has passed.
    DueScheduled,
    /// `retry_failed_sends`: failed sends under the attempt cap, a scheduled one
    /// once its time has passed. Given-up rows are left out here, before `cap`, so they take
    /// no place in the batch.
    RetryableFailed,
    /// `drain_outbox_before_quit`: anything still queued, or failed, that a
    /// clean exit shouldn't strand. Future scheduled sends are deliberately
    /// excluded — quit does not accelerate them.
    QuitDrain,
}

impl OutboxFilter {
    pub(crate) fn matches(self, row: &db::OutboxRow) -> bool {
        match self {
            OutboxFilter::DueScheduled => {
                row.status == "scheduled"
                    && row
                        .send_at
                        .map(|t| t <= crate::db::now_ms())
                        .unwrap_or(false)
            }
            OutboxFilter::RetryableFailed => {
                row.status == "failed"
                    && !row.given_up
                    && row.send_at.is_none_or(|t| t <= crate::db::now_ms())
            }
            OutboxFilter::QuitDrain => {
                row.status == "queued" || (row.status == "failed" && !row.given_up)
            }
        }
    }
}

/// Where a drain gets its Google OAuth client creds from. `dispatch_scheduled_sends`
/// and `retry_failed_sends` already have them passed in by their caller;
/// `drain_outbox_before_quit` has to snapshot its own via
/// `snapshot_creds_and_accounts` (it runs at quit time, off the normal poll
/// pass). Modeled as an enum rather than a closure so the batch helper stays
/// plain data — no `dyn Fn` / lifetime plumbing for three known shapes.
pub(crate) enum CredsSource<'a> {
    Given {
        client_id: &'a str,
        client_secret: &'a str,
    },
    SnapshotOwn,
}

/// The one outbox-drain skeleton shared by `dispatch_scheduled_sends`,
/// `retry_failed_sends`, and `drain_outbox_before_quit` (L7). Snapshots
/// candidate rows matching `filter` (capped at `cap`, `None` = unbounded)
/// through the read repo, sends each with NO DB lock held across the network
/// await, marks the outbox row sent/failed, and on success re-fetches the
/// sent message into the local mirror — identical behavior to what the three
/// call sites each implemented separately before this lane. Returns
/// `(sent_count, failed_count)`; the caller is responsible for forwarding
/// that to the `OutboxService` (some callers also need pre-loop-specific
/// bookkeeping, e.g. `dispatch_scheduled_sends`'s WAL checkpoint after a
/// scheduled send — that stays inline at the one call site that needs it via
/// `checkpoint_after_send`).
pub(crate) async fn send_outbox_batch(
    app: &crate::engine_api::StateRef,
    creds: CredsSource<'_>,
    filter: OutboxFilter,
    cap: Option<usize>,
    checkpoint_after_send: bool,
) -> (usize, usize) {
    let (client_id, client_secret) = match creds {
        CredsSource::Given {
            client_id,
            client_secret,
        } => (client_id.to_string(), client_secret.to_string()),
        CredsSource::SnapshotOwn => match snapshot_creds_and_accounts(app) {
            Some((id, secret, _accounts)) => (id, secret),
            None => return (0, 0),
        },
    };
    let repos = crate::runtime::repos::build_repos(app.clone());
    let candidates: Vec<(String, String, String)> = {
        let rows = match repos.read.list_outbox_all().await {
            Ok(v) => v,
            Err(_) => return (0, 0),
        };
        let matched = rows.into_iter().filter(|r| filter.matches(r));
        let capped: Box<dyn Iterator<Item = db::OutboxRow>> = match cap {
            Some(n) => Box::new(matched.take(n)),
            None => Box::new(matched),
        };
        capped
            .filter(|r| !db::outbox_send_held(&r.id))
            .filter_map(|r| {
                let rfc822 = match repos.read.outbox_rfc822(&r.id) {
                    Ok(s) => s,
                    Err(_) => return None,
                };
                Some((r.id, r.account_id, rfc822))
            })
            .collect()
    };
    let mut sent_count = 0usize;
    let mut failed_count = 0usize;
    for (id, account_id, rfc822) in candidates {
        let Some(refresh) =
            crate::credential_store::read_named(&crate::credential_store::oauth_name(&account_id))
        else {
            continue;
        };
        // Durably claim the row (`sending`, which no drain picks) BEFORE the network call. When
        // the claim cannot be written nothing is sent.
        if repos.write.outbox_begin_send(&id).is_err() {
            failed_count += 1;
            continue;
        }
        let sent = send_claimed(
            app,
            (&client_id, &client_secret, &refresh),
            (&id, &account_id, &rfc822),
            checkpoint_after_send,
        )
        .await;
        match sent {
            Ok(()) => sent_count += 1,
            Err(_) => failed_count += 1,
        }
    }
    (sent_count, failed_count)
}

/// Send one row already claimed as `sending`, record the outcome, and on success fetch the sent
/// message into the mirror. `google` is client id, client secret and refresh token; `row` is id,
/// account id and message.
pub(crate) async fn send_claimed(
    app: &crate::engine_api::StateRef,
    google: (&str, &str, &str),
    row: (&str, &str, &str),
    checkpoint_after_send: bool,
) -> Result<(), String> {
    let (client_id, client_secret, refresh) = google;
    let (id, account_id, rfc822) = row;
    let repos = crate::runtime::repos::build_repos(app.clone());
    match gmail::send_message(client_id, client_secret, refresh, rfc822, None).await {
        Ok(sent) => {
            // Already delivered: if recording it fails the id stays held in memory so no
            // drain sends it again.
            record_send(id, "sent", || {
                repos.write.outbox_update_status(id, "sent", None)
            });
            if checkpoint_after_send {
                repos.write.checkpoint_wal();
            }
            // The message is out: its Gmail draft must not stay behind. Best-effort, and the
            // writer lock is released before the network call.
            let draft = crate::db_gate::with_writer_gated(app.app_state(), |c| {
                crate::engine_api::drafts::take_outbox_draft(c, id)
            });
            if let Ok(Some(draft)) = draft {
                if let Err(e) =
                    crate::drafts::delete_draft(client_id, client_secret, refresh, &draft).await
                {
                    crate::write_perf_diag(&format!(
                        "SYNC draft_not_deleted reason={}",
                        e.split(':').next().unwrap_or_default()
                    ));
                }
            }
            fetch_sent_into_mirror(app, client_id, client_secret, account_id, &sent).await;
            Ok(())
        }
        Err(e) => {
            let status = failure_status(&e);
            // If this write fails the row stays claimed (`sending`), which no drain picks,
            // and the failure goes to the diagnostics log.
            record_send(id, status, || {
                repos.write.outbox_update_status(id, status, Some(&e))
            });
            Err(e)
        }
    }
}

/// The outbox status of a failed send. An uncertain delivery (the request may have reached
/// Gmail) is parked, never retried: `failed` and `unsent` rows are replayed by the retry sweep
/// and the quit drain. `unsent` never reached Gmail, so it uses up no attempt.
pub(crate) fn failure_status(error: &str) -> &'static str {
    if gmail::is_uncertain_send(error) {
        "uncertain"
    } else if gmail::is_unsent_send(error) {
        "unsent"
    } else {
        "failed"
    }
}

fn record_send(id: &str, status: &str, write: impl FnOnce() -> Result<(), String>) {
    if let Err(e) = db::outbox_record_outcome(id, status, write) {
        crate::write_perf_diag(&format!(
            "SYNC outbox_record_failed id={id} status={status} reason={e}"
        ));
    }
}

/// Dispatch any scheduled sends whose send_at has passed. Only fires while
/// the app is running. Thin parameterization of `send_outbox_batch` (L7) —
/// behavior identical to before this lane: no cap, creds from the caller,
/// and a WAL checkpoint after each successful send (this loop is the one
/// that historically paid that checkpoint).
pub async fn dispatch_scheduled_sends(
    app: &crate::engine_api::StateRef,
    client_id: &str,
    client_secret: &str,
) {
    let (sent_count, failed_count) = send_outbox_batch(
        app,
        CredsSource::Given {
            client_id,
            client_secret,
        },
        OutboxFilter::DueScheduled,
        None,
        true,
    )
    .await;
    // Record the tick outcome on the OutboxService so the runtime health
    // surface reflects the most recent drain. The service is registered
    // with the host but stays `Unwired` until its start() is wired.
    record_outbox_tick(sent_count, failed_count);
}

/// After a successful send, immediately fetch the sent message's metadata from
/// Gmail and apply it to the local mirror so it appears in Sent without waiting
/// for the next sync poll. Best-effort: failures are swallowed.
///
/// L7: both the success path (`apply_search_messages`) and the failure path
/// (`audit`) now go through the repos facade instead of `state.inner.lock()`.
async fn fetch_sent_into_mirror(
    app: &crate::engine_api::StateRef,
    client_id: &str,
    client_secret: &str,
    account_id: &str,
    sent: &gmail::SentRef,
) {
    if sent.id.is_empty() {
        return;
    }
    let Some(refresh) =
        crate::credential_store::read_named(&crate::credential_store::oauth_name(account_id))
    else {
        return;
    };
    let repos = crate::runtime::repos::build_repos(app.clone());
    match gmail::fetch_metadata_batch(
        client_id,
        client_secret,
        &refresh,
        std::slice::from_ref(&sent.id),
    )
    .await
    {
        Ok(outcome) => {
            // Best effort: the message is sent, and the next sync brings it in.
            if let Err(e) = repos
                .write
                .apply_search_messages(account_id, &outcome.messages)
            {
                crate::write_perf_diag(&format!("SYNC sent_mirror_apply_failed reason={e}"));
            }
            // L4: no per-call TRUNCATE here — this ran on every
            // dispatch_scheduled_sends/retry_failed_sends success inside
            // the held writer lock. The pass-boundary checkpoint at the
            // end of dispatch_scheduled_sends's per-send loop (see
            // `repos.write.checkpoint_wal()` in `send_outbox_batch`, called
            // with no lock held across it) plus quit/lock/open keep the
            // WAL bounded.
        }
        Err(e) => {
            repos.write.audit(
                "fetch_sent_fail",
                Some(account_id),
                &format!("fetch_metadata_batch for sent {} failed: {e}", sent.id),
            );
        }
    }
}

/// Retry failed outbox sends under the attempt cap. Thin
/// parameterization of `send_outbox_batch` (L7): retryable-failed filter,
/// cap 25, creds from the caller, no per-send checkpoint (this loop never
/// paid one). A message that exhausts the cap stops being picked up and
/// stays 'failed' until the person sends it again or cancels it. Runs each
/// poll pass, and a try that never reached Gmail counts no attempt, so a send
/// that failed on a network drop goes out once connectivity returns.
///
/// Max automatic retries for a failed direct send before it's left for the
/// user to resend or cancel: `crate::db::MAX_SEND_ATTEMPTS` (the original
/// send counts as attempt #1 when Gmail answered it).
pub async fn retry_failed_sends(
    app: &crate::engine_api::StateRef,
    client_id: &str,
    client_secret: &str,
) {
    let (sent_count, failed_count) = send_outbox_batch(
        app,
        CredsSource::Given {
            client_id,
            client_secret,
        },
        OutboxFilter::RetryableFailed,
        Some(25),
        false,
    )
    .await;
    record_outbox_tick(sent_count, failed_count);
}

/// Best-effort final outbox drain before a full app exit. This is deliberately
/// bounded and skips future scheduled sends; its job is to prevent an explicit
/// Quit from stranding a just-clicked direct send. Thin parameterization of
/// `send_outbox_batch` (L7): quit-drain filter, cap 50, creds snapshotted by
/// the batch helper itself (quit runs off the normal poll pass), no
/// per-send checkpoint (this loop never paid one — quit's own checkpoint
/// path covers it separately).
pub async fn drain_outbox_before_quit(app: &crate::engine_api::StateRef) {
    let (sent_count, failed_count) = send_outbox_batch(
        app,
        CredsSource::SnapshotOwn,
        OutboxFilter::QuitDrain,
        Some(50),
        false,
    )
    .await;
    record_outbox_tick(sent_count, failed_count);
}

/// Forward a tick outcome to the `OutboxService` if it is managed. Used by
/// the per-pass loops so the runtime health surface reflects the most
/// recent drain without each loop re-implementing the lookup.
pub(crate) fn record_outbox_tick(sent: usize, failed: usize) {
    if let Some(inner) = crate::runtime::services::outbox::installed() {
        inner.finish_tick(sent, failed);
    }
}
