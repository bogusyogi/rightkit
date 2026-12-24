use super::*;

// History API record shapes (only the fields we act on).
#[derive(Deserialize)]
pub struct HistMsgRef {
    pub id: String,
}
#[derive(Deserialize)]
pub struct HistMsgWrap {
    pub message: HistMsgRef,
}
#[derive(Deserialize, Default)]
pub struct HistoryRecord {
    /// The cursor after this record.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(rename = "messagesAdded", default)]
    pub messages_added: Vec<HistMsgWrap>,
    #[serde(rename = "messagesDeleted", default)]
    pub messages_deleted: Vec<HistMsgWrap>,
    #[serde(rename = "labelsAdded", default)]
    pub labels_added: Vec<HistMsgWrap>,
    #[serde(rename = "labelsRemoved", default)]
    pub labels_removed: Vec<HistMsgWrap>,
}

/// Collapse history records into (ids to re-fetch, ids deleted). A message that
/// was added OR had labels added/removed is re-fetched in full so we get its
/// authoritative current label set — this is what makes an archive-on-phone
/// (labelsRemoved INBOX) correctly drop the thread from the Inbox folder.
/// Deleted ids are removed and never re-fetched.
pub fn collect_history_changes(records: &[HistoryRecord]) -> (HashSet<String>, HashSet<String>) {
    let mut changed = HashSet::new();
    let mut deleted = HashSet::new();
    for rec in records {
        for m in &rec.messages_added {
            changed.insert(m.message.id.clone());
        }
        for m in &rec.labels_added {
            changed.insert(m.message.id.clone());
        }
        for m in &rec.labels_removed {
            changed.insert(m.message.id.clone());
        }
        for m in &rec.messages_deleted {
            deleted.insert(m.message.id.clone());
        }
    }
    // A deleted message must not also be re-fetched.
    for d in &deleted {
        changed.remove(d);
    }
    (changed, deleted)
}

/// Most messages one delta fetches. At 60 quota units each and the sync share of the minute, more
/// than this does not finish inside a pass deadline. Above every caller's "too many changes" limit.
const DELTA_FETCH_MAX: usize = 150;

/// How many leading records one pass takes: those that name at most `DELTA_FETCH_MAX` messages to
/// fetch, and at least one record so that the cursor always moves.
fn records_in_one_pass(records: &[HistoryRecord]) -> usize {
    let mut named = HashSet::new();
    for (at, record) in records.iter().enumerate() {
        let fetched = record
            .messages_added
            .iter()
            .chain(&record.labels_added)
            .chain(&record.labels_removed);
        named.extend(fetched.map(|m| m.message.id.as_str()));
        if named.len() > DELTA_FETCH_MAX && at > 0 {
            return at;
        }
    }
    records.len()
}

/// One page of `history.list` (only the fields we act on).
#[derive(Deserialize)]
pub struct HistoryPage {
    #[serde(default)]
    pub history: Vec<HistoryRecord>,
    #[serde(rename = "historyId", default)]
    pub history_id: Option<String>,
    #[serde(rename = "nextPageToken", default)]
    pub next_page_token: Option<String>,
}

/// The extra Gmail call an incremental pass makes beyond a full sync: paged
/// `history.list`. Changed messages are fetched with `FullSyncApi::message`.
/// Implemented by the real `Google` client (zero behaviour change) and by a
/// recording fake in tests.
pub trait IncrementalSyncApi: FullSyncApi {
    fn history_page(
        &self,
        start_history_id: &str,
        page_token: Option<&str>,
    ) -> impl std::future::Future<Output = Result<HistoryPage, GoogleError>> + Send;
}

impl IncrementalSyncApi for Google {
    async fn history_page(
        &self,
        start_history_id: &str,
        page_token: Option<&str>,
    ) -> Result<HistoryPage, GoogleError> {
        let mut query = vec![
            ("startHistoryId", start_history_id.to_string()),
            ("maxResults", "500".to_string()),
        ];
        if let Some(t) = page_token {
            query.push(("pageToken", t.to_string()));
        }
        super::deadline::bounded(
            super::deadline::REQUEST_TIMEOUT,
            "history.list",
            self.get_json::<HistoryPage>(HISTORY_ENDPOINT, &query),
        )
        .await
    }
}

/// Run a History API delta from `start_history_id`, fetching changed messages in
/// full. A 404 (cursor too old) returns `stale = true` so the caller falls back
/// to a full sync.
///
/// The failure arrives as text; [`run_delta_sync_typed`] returns the typed [`GoogleError`].
pub async fn run_delta_sync<A: IncrementalSyncApi>(
    g: &A,
    start_history_id: &str,
) -> Result<DeltaOutcome, String> {
    run_delta_sync_typed(g, start_history_id)
        .await
        .map_err(|e| e.to_string())
}

/// [`run_delta_sync`] with the failure kept as the typed [`GoogleError`], so a caller matches on
/// the variant (`Auth`, `RateLimited`, `Http { status, .. }`, `Parse`, `Transient`) instead of on
/// the text of its `Display`.
pub async fn run_delta_sync_typed<A: IncrementalSyncApi>(
    g: &A,
    start_history_id: &str,
) -> Result<DeltaOutcome, GoogleError> {
    let mut records: Vec<HistoryRecord> = Vec::new();
    let mut new_history_id: Option<String> = None;
    let mut page_token: Option<String> = None;
    loop {
        let resp = match g
            .history_page(start_history_id, page_token.as_deref())
            .await
        {
            Ok(r) => r,
            Err(GoogleError::Http { status: 404, .. }) => {
                return Ok(DeltaOutcome {
                    changed: vec![],
                    deleted: vec![],
                    new_history_id: None,
                    latest_history_id: None,
                    stale: true,
                    failed: 0,
                    failed_ids: vec![],
                });
            }
            Err(e) => return Err(e),
        };
        records.extend(resp.history);
        if resp.history_id.is_some() {
            new_history_id = resp.history_id;
        }
        match resp.next_page_token {
            Some(t) => page_token = Some(t),
            None => break,
        }
    }

    // A backlog is taken in parts: a pass that runs out of time stores nothing, so it must be one
    // that can finish.
    let taken = records_in_one_pass(&records);
    if taken < records.len() {
        if let Some(cut) = records[taken - 1].id.clone() {
            new_history_id = Some(cut);
            records.truncate(taken);
        }
    }

    let (changed_ids, deleted) = collect_history_changes(&records);
    let mut changed = Vec::with_capacity(changed_ids.len());
    let mut failed = 0usize;
    let mut failed_ids = Vec::new();
    let ids: Vec<String> = changed_ids.into_iter().collect();
    let ordered = batch_fetch::fetch_with_concurrency(
        &ids,
        batch_fetch::INITIAL_CONCURRENCY,
        |id| async move { g.message(&id).await },
    )
    .await;
    for (_idx, id, res) in ordered {
        match res {
            Ok(m) => changed.push(m),
            // 404: the message was removed between the history event and our
            // fetch — correctly absent, safe to drop.
            Err(GoogleError::Http { status: 404, .. }) => {}
            // Any other failure (after retries) is unreconciled.
            Err(e) => {
                failed += 1;
                // A rate-limited one is left out of `failed_ids`: it is never given up.
                if !batch_fetch::is_throttled(&e) {
                    failed_ids.push(id);
                }
            }
        }
    }
    // Do NOT advance the cursor past changes we couldn't fetch: the next delta
    // must re-attempt them (idempotent re-apply). There is no recurring full
    // resync, so advancing here would lose an inbound message permanently.
    let latest_history_id = new_history_id.clone();
    let new_history_id = if failed > 0 { None } else { new_history_id };
    Ok(DeltaOutcome {
        changed,
        deleted: deleted.into_iter().collect(),
        new_history_id,
        latest_history_id,
        stale: false,
        failed,
        failed_ids,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gmail::{FetchedMessage, LabelInfo};

    /// A mailbox with one change per record; every message is gone by the time it is fetched.
    struct Backlog(usize);

    impl FullSyncApi for Backlog {
        async fn profile_history_id(&self) -> Result<String, GoogleError> {
            Ok(String::new())
        }
        async fn labels(&self) -> Result<Vec<LabelInfo>, GoogleError> {
            Ok(Vec::new())
        }
        async fn label_ids(&self, _: &str, _: u32) -> Result<Vec<String>, GoogleError> {
            Ok(Vec::new())
        }
        async fn message(&self, _: &str) -> Result<FetchedMessage, GoogleError> {
            Err(GoogleError::Http {
                status: 404,
                body: String::new(),
            })
        }
    }

    impl IncrementalSyncApi for Backlog {
        async fn history_page(&self, _: &str, _: Option<&str>) -> Result<HistoryPage, GoogleError> {
            Ok(HistoryPage {
                history: (1..=self.0)
                    .map(|n| HistoryRecord {
                        id: Some(n.to_string()),
                        labels_removed: vec![HistMsgWrap {
                            message: HistMsgRef {
                                id: format!("m{n}"),
                            },
                        }],
                        ..Default::default()
                    })
                    .collect(),
                history_id: Some("head".into()),
                next_page_token: None,
            })
        }
    }

    #[tokio::test]
    async fn a_large_backlog_moves_the_cursor_one_pass_at_a_time() {
        let cursor = |records| async move {
            run_delta_sync(&Backlog(records), "0")
                .await
                .unwrap()
                .new_history_id
        };
        assert_eq!(cursor(600).await.as_deref(), Some("150"));
        assert_eq!(cursor(150).await.as_deref(), Some("head"));
    }
}
