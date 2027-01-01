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

/// Incrementally accumulates a checkpointable prefix of history records across pages up to
/// `DELTA_FETCH_MAX` distinct fetched message IDs. Always accepts at least one record so an
/// indivisible first record still makes progress, and cuts only at a record carrying an `id`.
struct DeltaPrefix {
    records: Vec<HistoryRecord>,
    named: HashSet<String>,
    last_id_index: Option<usize>,
    checkpoint: Option<String>,
}

impl DeltaPrefix {
    fn new() -> Self {
        Self {
            records: Vec::new(),
            named: HashSet::new(),
            last_id_index: None,
            checkpoint: None,
        }
    }

    fn fetched_ids(record: &HistoryRecord) -> impl Iterator<Item = &str> {
        record
            .messages_added
            .iter()
            .chain(&record.labels_added)
            .chain(&record.labels_removed)
            .map(|m| m.message.id.as_str())
    }

    fn count_new_ids(&self, record: &HistoryRecord) -> usize {
        let mut extra = HashSet::new();
        for id in Self::fetched_ids(record) {
            if !self.named.contains(id) {
                extra.insert(id);
            }
        }
        extra.len()
    }

    fn cut_at_checkpoint(&mut self) -> Option<String> {
        let idx = self.last_id_index?;
        self.records.truncate(idx + 1);
        self.records[idx].id.clone()
    }

    /// Absorb one page of history records. Returns `true` when the pass is full and checkpointed
    /// so no further pages should be fetched.
    fn push_page(&mut self, history: Vec<HistoryRecord>, has_more_pages: bool) -> bool {
        for record in history {
            let new_ids = self.count_new_ids(&record);
            let would_exceed = self.named.len().saturating_add(new_ids) > DELTA_FETCH_MAX;
            if would_exceed && !self.records.is_empty() {
                if let Some(cut) = self.cut_at_checkpoint() {
                    self.checkpoint = Some(cut);
                    return true;
                }
            }
            for id in Self::fetched_ids(&record) {
                self.named.insert(id.to_string());
            }
            if record.id.is_some() {
                self.last_id_index = Some(self.records.len());
            }
            self.records.push(record);
        }
        if has_more_pages && self.named.len() >= DELTA_FETCH_MAX {
            if let Some(cut) = self.cut_at_checkpoint() {
                self.checkpoint = Some(cut);
                return true;
            }
        }
        false
    }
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
    let mut prefix = DeltaPrefix::new();
    let mut mailbox_head_history_id: Option<String> = None;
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
                    throttled_ids: vec![],
                });
            }
            Err(e) => return Err(e),
        };
        if resp.history_id.is_some() {
            mailbox_head_history_id = resp.history_id;
        }
        let next_token = resp.next_page_token.filter(|t| !t.is_empty());
        // Stop fetching further pages once the pass prefix is full and checkpointable at a record
        // ID; use the mailbox head history ID only on true exhaustion.
        if prefix.push_page(resp.history, next_token.is_some()) {
            break;
        }
        match next_token {
            Some(t) => page_token = Some(t),
            None => break,
        }
    }

    let new_history_id = prefix.checkpoint.or(mailbox_head_history_id);
    let (changed_ids, deleted) = collect_history_changes(&prefix.records);
    let ids: Vec<String> = changed_ids.into_iter().collect();
    // A message that is gone was removed between the history event and the fetch: safe to drop.
    let Refetched {
        messages: changed,
        gone: _,
        failed_ids,
        throttled_ids,
    } = refetch(g, &ids).await;
    let failed = failed_ids.len() + throttled_ids.len();
    // `new_history_id` does not advance past changes we couldn't fetch: there is no recurring full
    // resync, so that would lose an inbound message permanently. A caller that records both lists
    // of ids with the cursor may move to `latest_history_id` and fetch them by [`refetch_messages`].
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
        throttled_ids,
    })
}

/// Fetch `ids` in full and sort the answers.
async fn refetch<A: FullSyncApi>(g: &A, ids: &[String]) -> Refetched {
    let ordered = batch_fetch::fetch_with_concurrency(
        ids,
        batch_fetch::INITIAL_CONCURRENCY,
        |id| async move { g.message(&id).await },
    )
    .await;
    let mut out = Refetched::default();
    for (_idx, id, res) in ordered {
        match res {
            Ok(m) => out.messages.push(m),
            Err(GoogleError::Http { status: 404, .. }) => out.gone.push(id),
            Err(e) if batch_fetch::is_throttled(&e) => out.throttled_ids.push(id),
            Err(_) => out.failed_ids.push(id),
        }
    }
    out
}

/// Fetch messages an earlier delta could not, with the rate-limit figures of
/// [`fetch_sync_reporting`]. Bounded by `REFETCH_DEADLINE`; on expiry nothing is returned.
pub async fn refetch_messages(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    ids: &[String],
) -> (Result<Refetched, String>, SyncStats) {
    let g = Google::new(
        client_id.to_string(),
        client_secret.to_string(),
        refresh_token.to_string(),
    );
    super::pass_stats::collect(super::sync_full::with_pass_deadline(
        super::deadline::REFETCH_DEADLINE,
        async { Ok(refetch(&g, ids).await) },
    ))
    .await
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

    /// `m1` arrives, `m2` is rate limited, `m3` is refused and `m4` is gone.
    struct Mixed;

    impl FullSyncApi for Mixed {
        async fn profile_history_id(&self) -> Result<String, GoogleError> {
            Ok(String::new())
        }
        async fn labels(&self) -> Result<Vec<LabelInfo>, GoogleError> {
            Ok(Vec::new())
        }
        async fn label_ids(&self, _: &str, _: u32) -> Result<Vec<String>, GoogleError> {
            Ok(Vec::new())
        }
        async fn message(&self, id: &str) -> Result<FetchedMessage, GoogleError> {
            let http = |status, body: &str| {
                Err(GoogleError::Http {
                    status,
                    body: body.into(),
                })
            };
            match id {
                "m2" => http(403, "userRateLimitExceeded"),
                "m3" => http(400, "refused"),
                "m4" => http(404, ""),
                _ => Ok(FetchedMessage {
                    id: id.into(),
                    thread_id: id.into(),
                    from_name: String::new(),
                    from_addr: String::new(),
                    to_addrs: String::new(),
                    cc_addrs: String::new(),
                    reply_to: None,
                    list_unsubscribe: None,
                    auth_results: None,
                    subject: String::new(),
                    snippet: String::new(),
                    internal_date: 1,
                    unread: false,
                    label_ids: Vec::new(),
                    body_plain: None,
                    body_html: None,
                    has_attachments: false,
                    attachments: Vec::new(),
                    size_estimate: None,
                    rfc822_message_id: None,
                }),
            }
        }
    }

    impl IncrementalSyncApi for Mixed {
        async fn history_page(
            &self,
            start: &str,
            token: Option<&str>,
        ) -> Result<HistoryPage, GoogleError> {
            Backlog(4).history_page(start, token).await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_delta_names_every_message_it_could_not_fetch() {
        let out = run_delta_sync_typed(&Mixed, "0").await.unwrap();
        let ids: Vec<_> = out.changed.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["m1"]);
        assert_eq!(out.throttled_ids, ["m2"]);
        assert_eq!(out.failed_ids, ["m3"]);
        assert_eq!(out.failed, 2);
        assert_eq!(out.new_history_id, None);
        assert_eq!(out.latest_history_id.as_deref(), Some("head"));
    }

    /// Multi-page history stand-in that tracks page request count and starts after `start_history_id`.
    struct PagedBacklog {
        total: usize,
        page_size: usize,
        fail_after_pages: Option<usize>,
        requests: std::sync::atomic::AtomicUsize,
        first_record_messages: Option<usize>,
    }

    impl PagedBacklog {
        fn new(total: usize, page_size: usize) -> Self {
            Self {
                total,
                page_size,
                fail_after_pages: None,
                requests: std::sync::atomic::AtomicUsize::new(0),
                first_record_messages: None,
            }
        }
    }

    impl FullSyncApi for PagedBacklog {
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

    impl IncrementalSyncApi for PagedBacklog {
        async fn history_page(
            &self,
            start_history_id: &str,
            page_token: Option<&str>,
        ) -> Result<HistoryPage, GoogleError> {
            let req = self
                .requests
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            if self.fail_after_pages.is_some_and(|limit| req > limit) {
                return Err(GoogleError::Http {
                    status: 500,
                    body: "later page should not have been fetched".into(),
                });
            }
            let base: usize = start_history_id.parse().unwrap_or(0);
            let offset: usize = page_token.and_then(|t| t.parse().ok()).unwrap_or(0);
            let from = base + offset + 1;
            let to = (from + self.page_size - 1).min(self.total);
            let history = if from <= self.total {
                (from..=to)
                    .map(|n| {
                        let count = if n == 1 {
                            self.first_record_messages.unwrap_or(1)
                        } else {
                            1
                        };
                        let labels_removed = (0..count)
                            .map(|k| HistMsgWrap {
                                message: HistMsgRef {
                                    id: format!("m{n}-{k}"),
                                },
                            })
                            .collect();
                        HistoryRecord {
                            id: Some(n.to_string()),
                            labels_removed,
                            ..Default::default()
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let next_page_token = (to < self.total).then(|| (offset + self.page_size).to_string());
            Ok(HistoryPage {
                history,
                history_id: Some("head".into()),
                next_page_token,
            })
        }
    }

    #[tokio::test]
    async fn paged_delta_stops_fetching_once_prefix_is_full_and_resumes_at_checkpoint() {
        let mut api = PagedBacklog::new(600, 60);
        // 10 pages exist; pass 1 must stop on page 3 (records 1..=180 cut at 150) and never touch page 4.
        api.fail_after_pages = Some(3);
        let first = run_delta_sync_typed(&api, "0").await.unwrap();
        assert_eq!(first.new_history_id.as_deref(), Some("150"));
        assert_eq!(
            api.requests.load(std::sync::atomic::Ordering::SeqCst),
            3,
            "should stop after 3 pages instead of downloading all 10"
        );

        // Next pass starts at "150" and advances to "300" in 3 pages.
        api.requests.store(0, std::sync::atomic::Ordering::SeqCst);
        let second = run_delta_sync_typed(&api, "150").await.unwrap();
        assert_eq!(second.new_history_id.as_deref(), Some("300"));
        assert_eq!(api.requests.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn paged_delta_stops_at_exact_page_boundary_and_uses_head_only_on_exhaustion() {
        let mut api = PagedBacklog::new(200, 50);
        api.fail_after_pages = Some(3);
        let first = run_delta_sync_typed(&api, "0").await.unwrap();
        assert_eq!(first.new_history_id.as_deref(), Some("150"));
        assert_eq!(api.requests.load(std::sync::atomic::Ordering::SeqCst), 3);

        // Remaining 50 records exhaust the mailbox -> cursor advances to mailbox head.
        api.requests.store(0, std::sync::atomic::Ordering::SeqCst);
        let second = run_delta_sync_typed(&api, "150").await.unwrap();
        assert_eq!(second.new_history_id.as_deref(), Some("head"));
        assert_eq!(api.requests.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn oversized_first_record_makes_progress_without_fetching_further_pages() {
        let mut api = PagedBacklog::new(20, 5);
        api.first_record_messages = Some(DELTA_FETCH_MAX + 25);
        api.fail_after_pages = Some(1);
        let first = run_delta_sync_typed(&api, "0").await.unwrap();
        assert_eq!(first.new_history_id.as_deref(), Some("1"));
        assert_eq!(api.requests.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
