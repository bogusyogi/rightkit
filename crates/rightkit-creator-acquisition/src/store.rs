//! The storage port. The host implements [`AcquisitionStore`] and [`AcqTxn`] over its own database and keeps the schema,
//! the migrations and the SQL. Every method takes the scope explicitly, and the host must enforce it in its SQL.
//!
//! Rules never read or write a table directly: each rule reads through `AcqTxn`, decides, then writes through it.

use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::ChannelLookup;
use rightkit_social_publish::Fail;

/// The storage port the host implements.
pub trait AcquisitionStore {
    /// Runs `body` in one write transaction: committed when it returns `Ok`, rolled back when it returns `Err`.
    /// Reads and writes inside `body` see one consistent state.
    fn with_txn<T>(
        &mut self,
        body: &mut dyn FnMut(&dyn AcqTxn) -> Result<T, Fail>,
    ) -> Result<T, Fail>;
}

/// The operations a transaction offers. Errors are `Fail` values; a database failure is `("db_error", text)`.
/// Scope-bearing methods match the scope exactly.
pub trait AcqTxn: ChannelLookup {
    /// Inserts an approval. `Ok(false)` when the same approval id is already stored.
    fn approval_insert(&self, scope: &Scope, row: &ApprovalRow) -> Result<bool, Fail>;
    /// The approval with this id in this scope.
    fn approval_get(&self, scope: &Scope, approval_id: &str) -> Result<Option<ApprovalRow>, Fail>;

    /// Inserts a request. `Ok(false)` when the same request id is already stored.
    fn request_insert(&self, scope: &Scope, row: &RequestRow) -> Result<bool, Fail>;
    /// The request with this id in this scope.
    fn request_get(&self, scope: &Scope, request_id: &str) -> Result<Option<RequestRow>, Fail>;

    /// The catalogue of a request, by request id only (the caller checks the request's scope first).
    fn catalogue_get(&self, request_id: &str) -> Result<Option<CatalogueStored>, Fail>;
    /// Writes the catalogue of a request, replacing a prior partial one.
    fn catalogue_put(&self, row: &CatalogueWrite) -> Result<(), Fail>;

    /// Every item of a request in this scope, ordered by platform then item id, with its status.
    fn request_items(&self, scope: &Scope, request_id: &str) -> Result<Vec<ItemRow>, Fail>;
    /// Inserts a successful item. `Ok(true)` when it is new.
    fn item_insert_ok(
        &self,
        scope: &Scope,
        platform: &str,
        request_id: &str,
        item: &CatalogueItem,
    ) -> Result<bool, Fail>;
    /// Inserts a failed item with its error code, ignoring an existing row for the same item.
    fn item_insert_failed(
        &self,
        scope: &Scope,
        platform: &str,
        request_id: &str,
        item_id: &str,
        code: &str,
    ) -> Result<(), Fail>;
    /// The item when it is stored with status `ok`. Outer `None`: no such item. Inner: its stored duration, if any.
    fn ok_item(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
    ) -> Result<Option<Option<f64>>, Fail>;
    /// The stored duration of an item of any status. `None` when no duration is stored.
    fn item_duration(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
    ) -> Result<Option<f64>, Fail>;

    /// Inserts a counter row. `Ok(true)` when it is new.
    fn counter_insert(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
        row: &CounterRow,
    ) -> Result<bool, Fail>;
    /// The latest plays counter of an item whose flag for `permitted` is set.
    fn plays_of(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
        permitted: Permitted,
    ) -> Result<Option<Plays>, Fail>;
    /// Whether any plays counter is stored for the item, whatever its provenance.
    fn any_plays(&self, scope: &Scope, platform: &str, item_id: &str) -> Result<bool, Fail>;

    /// Inserts a media record for an item. `Ok(true)` when it is new.
    fn media_insert(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
        row: &MediaRow,
    ) -> Result<bool, Fail>;
    /// The content hashes of the media stored for an item, ordered by hash.
    fn media_hashes(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
    ) -> Result<Vec<String>, Fail>;
    /// The media id and duration of the media record matching the hash, for this item.
    fn media_for_transcript(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
        blake3: &str,
    ) -> Result<Option<(String, f64)>, Fail>;
    /// The media record a reference names, in this scope: `(media id, usage)`.
    fn media_usage(
        &self,
        scope: &Scope,
        media: MediaRef<'_>,
    ) -> Result<Option<(String, String)>, Fail>;
    /// The media record a reference names in any scope, deleted ones included: `(media id, usage)`.
    fn media_usage_anywhere(&self, media: MediaRef<'_>) -> Result<Option<(String, String)>, Fail>;
    /// Media in this scope whose retention ended before `today` (`YYYY-MM-DD`) and not yet deleted, by media id.
    fn media_due(&self, scope: &Scope, today: &str) -> Result<Vec<DueMedia>, Fail>;
    /// Marks a media record deleted at `now`.
    fn media_mark_deleted(&self, media_id: &str, now: &str) -> Result<(), Fail>;
    /// Writes a deletion receipt.
    fn media_receipt_insert(
        &self,
        media_id: &str,
        blake3: &str,
        now: &str,
        reason: &str,
    ) -> Result<(), Fail>;

    /// Inserts a transcript. `Ok(true)` when it is new, `Ok(false)` when one already exists for the item.
    fn transcript_insert(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
        row: &TranscriptRow,
    ) -> Result<bool, Fail>;
    /// The stored transcript of an item.
    fn transcript_get(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
    ) -> Result<Option<TranscriptStored>, Fail>;

    /// The stored labels of an item, as the JSON text written at put time.
    fn labels_get(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
    ) -> Result<Option<String>, Fail>;
    /// Writes the labels of an item once.
    fn labels_insert(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
        row: &LabelsRow,
    ) -> Result<(), Fail>;

    /// Inserts a correlation row. `Ok(false)` when one already exists for the item (the stored row is kept).
    fn correlation_insert(
        &self,
        scope: &Scope,
        platform: &str,
        item_id: &str,
        row: &CorrelationRow,
    ) -> Result<bool, Fail>;

    /// Inserts a playbook. `Ok(false)` when the same playbook id is already stored.
    fn playbook_insert(&self, scope: &Scope, row: &PlaybookRow) -> Result<bool, Fail>;
    /// The playbook with this id in this scope.
    fn playbook_get(&self, scope: &Scope, playbook_id: &str) -> Result<Option<PlaybookRow>, Fail>;

    /// How many stage records the run holds for this stage.
    fn stage_count(&self, scope: &Scope, run_id: &str, stage: &str) -> Result<i64, Fail>;
    /// Whether a stage record exists for this run, stage and input hash.
    fn stage_recorded(
        &self,
        scope: &Scope,
        run_id: &str,
        stage: &str,
        input_hash: &str,
    ) -> Result<bool, Fail>;
    /// Writes one stage record. An existing record for the same run, stage and input hash is kept.
    fn stage_insert(&self, scope: &Scope, row: &StageRow) -> Result<(), Fail>;
}

/// Which provenance flag a plays lookup requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permitted {
    /// Allowed to be correlated with plays.
    Correlation,
    /// Allowed to feed medians.
    Median,
}

/// A way to name a media record: by its stored id, or by its content hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaRef<'a> {
    Id(&'a str),
    Blake3(&'a str),
}

/// A stored approval of one live run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRow {
    pub approval_id: String,
    pub platform: String,
    pub handle: String,
    pub profile_url: String,
    pub window_from: String,
    pub window_to: String,
    pub max_items: i64,
    pub approved_by: String,
    pub approval_ref: String,
    pub approved_at: String,
}

/// A stored request for a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestRow {
    pub request_id: String,
    pub platform: String,
    pub handle: String,
    pub profile_url: String,
    pub window_from: String,
    pub window_to: String,
    pub max_items: i64,
    /// `none` or `public_page_text`.
    pub counters: String,
    pub approval_id: String,
    pub requested_at: String,
}

/// A stored catalogue, read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueStored {
    pub catalogue_id: String,
    /// `ok`, `partial` or `failed`.
    pub status: String,
    /// The errors as a JSON array text.
    pub errors_json: String,
    pub result_hash: String,
}

/// A catalogue to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueWrite {
    pub request_id: String,
    pub catalogue_id: String,
    pub status: String,
    pub partial: bool,
    pub captured_at: String,
    pub tool_json: String,
    pub errors_json: String,
    pub result_hash: String,
    pub imported_at: String,
}

/// One item of a request, read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRow {
    pub platform: String,
    pub item_id: String,
    /// `ok` or `failed`.
    pub status: String,
    pub error_code: Option<String>,
}

/// A successful catalogue item as the catalogue reported it.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogueItem {
    pub item_id: String,
    pub url: String,
    pub posted_at: String,
    pub duration_s: f64,
}

/// One counter of an item, with its provenance and the flags the method gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct CounterRow {
    pub name: String,
    pub value: i64,
    pub raw_text: Option<String>,
    pub observed_at: String,
    pub method: String,
    pub source: String,
    pub tool: String,
    pub tool_version: Option<String>,
    pub permitted_correlation: bool,
    pub permitted_median: bool,
}

/// A plays counter read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plays {
    pub plays: i64,
    pub method: String,
    pub source: String,
    pub observed_at: String,
}

/// A media record to store.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaRow {
    pub media_id: String,
    pub blake3: String,
    pub bytes: i64,
    pub duration_s: f64,
    pub media_path: String,
    pub downloaded_at: String,
    pub retain_until: String,
}

/// A media record due for deletion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueMedia {
    pub media_id: String,
    pub blake3: String,
    pub media_path: String,
}

/// A transcript to store.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptRow {
    pub transcript_id: String,
    pub media_blake3: String,
    pub engine_json: String,
    pub language: Option<String>,
    pub text: String,
    pub words_json: String,
    pub srt: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

/// A transcript read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptStored {
    pub transcript_id: String,
    pub media_blake3: String,
    pub text: String,
    pub words_json: String,
}

/// Labels to store once for an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelsRow {
    pub labels_json: String,
    pub labeler_json: String,
    pub labelled_at: String,
    pub transcript_id: String,
}

/// A correlation row to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorrelationRow {
    pub plays: i64,
    pub plays_provenance_json: String,
    pub labels_json: String,
    pub correlated_at: String,
}

/// A playbook, as stored and read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookRow {
    pub playbook_id: String,
    pub niche: String,
    pub request_id: String,
    /// `ok` or `insufficient_evidence`.
    pub status: String,
    pub sample_size: i64,
    pub minimum_sample: i64,
    pub medians_json: Option<String>,
    pub caveats_json: String,
    pub excluded_json: String,
    pub inputs_json: String,
    pub plays_source_json: String,
    pub sample_json: String,
    pub written_at: String,
}

/// A stage record to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageRow {
    pub run_id: String,
    pub stage: &'static str,
    pub request_id: String,
    pub input_hash: String,
    pub output_hash: String,
    /// `ok` or `partial`.
    pub status: &'static str,
    pub detail_json: String,
    /// The start and finish time (both are the time the stage ran).
    pub at: String,
}
