//! Schema SQL of versions 23 to 44. Existing stores depend on these bytes: never edit a released step.
//! Each step names the module it came from.

/// `delivery-envelope-per-deliverable` (from `contracts_io.rs`).
pub(super) const V23: &str = "
CREATE TABLE delivery_envelopes_v23 (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    envelope_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    brief_id TEXT NOT NULL,
    brief_revision INTEGER NOT NULL CHECK (brief_revision >= 1),
    deliverable TEXT NOT NULL,
    document_json TEXT NOT NULL,
    accepted_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, envelope_id),
    UNIQUE (venture, channel, account, request_id, deliverable),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    FOREIGN KEY (venture, channel, account, request_id) REFERENCES outgoing_briefs (venture, channel, account, request_id)
);
INSERT INTO delivery_envelopes_v23 (venture, channel, account, envelope_id, request_id, brief_id, brief_revision,
    deliverable, document_json, accepted_at)
SELECT venture, channel, account, envelope_id, request_id, brief_id, brief_revision, '', document_json, accepted_at
FROM delivery_envelopes ORDER BY rowid;
DROP TABLE delivery_envelopes;
ALTER TABLE delivery_envelopes_v23 RENAME TO delivery_envelopes;

ALTER TABLE outgoing_briefs ADD COLUMN partial_delivery INTEGER NOT NULL DEFAULT 0;

CREATE TABLE dispatch_attempts_v23 (
    attempt_id INTEGER PRIMARY KEY AUTOINCREMENT,
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    request_id TEXT NOT NULL,
    engine TEXT NOT NULL CHECK (engine IN ('cutright', 'genright')),
    owner_pid INTEGER NOT NULL,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    exit_code INTEGER,
    outcome TEXT NOT NULL CHECK (outcome IN
        ('running', 'delivered', 'partial', 'engine_failed', 'timed_out', 'delivery_invalid', 'engine_missing',
         'interrupted')),
    detail_json TEXT NOT NULL DEFAULT '{}',
    engine_pid INTEGER,
    engine_pgid INTEGER,
    engine_start TEXT,
    engine_exe TEXT,
    engine_identity_source TEXT,
    sweep_action TEXT,
    sweep_at TEXT,
    sweep_detail TEXT,
    abandoned_for_test INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (venture, channel, account, request_id) REFERENCES outgoing_briefs (venture, channel, account, request_id)
);
INSERT INTO dispatch_attempts_v23 (attempt_id, venture, channel, account, request_id, engine, owner_pid, started_at,
    finished_at, exit_code, outcome, detail_json, engine_pid, engine_pgid, engine_start, engine_exe,
    engine_identity_source, sweep_action, sweep_at, sweep_detail, abandoned_for_test)
SELECT attempt_id, venture, channel, account, request_id, engine, owner_pid, started_at,
    finished_at, exit_code, outcome, detail_json, engine_pid, engine_pgid, engine_start, engine_exe,
    engine_identity_source, sweep_action, sweep_at, sweep_detail, abandoned_for_test
FROM dispatch_attempts ORDER BY attempt_id;
DROP TABLE dispatch_attempts;
ALTER TABLE dispatch_attempts_v23 RENAME TO dispatch_attempts;
CREATE INDEX dispatch_attempts_by_request ON dispatch_attempts (venture, channel, account, request_id, attempt_id);
";

/// `publish-state-alias` (from `publish/mod.rs`).
pub(super) const V24: &str = "
ALTER TABLE publish_jobs ADD COLUMN state TEXT
    GENERATED ALWAYS AS (CASE status WHEN 'complete' THEN 'published' ELSE status END) VIRTUAL;
";

/// `dispatch-awaiting-approval` (from `dispatch.rs`).
pub(super) const V25: &str = "
CREATE TABLE dispatch_attempts_v25 (
    attempt_id INTEGER PRIMARY KEY AUTOINCREMENT,
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    request_id TEXT NOT NULL,
    engine TEXT NOT NULL CHECK (engine IN ('cutright', 'genright')),
    owner_pid INTEGER NOT NULL,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    exit_code INTEGER,
    outcome TEXT NOT NULL CHECK (outcome IN
        ('running', 'delivered', 'partial', 'engine_failed', 'timed_out', 'delivery_invalid', 'engine_missing',
         'interrupted', 'awaiting_approval')),
    detail_json TEXT NOT NULL DEFAULT '{}',
    engine_pid INTEGER,
    engine_pgid INTEGER,
    engine_start TEXT,
    engine_exe TEXT,
    engine_identity_source TEXT,
    sweep_action TEXT,
    sweep_at TEXT,
    sweep_detail TEXT,
    abandoned_for_test INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (venture, channel, account, request_id) REFERENCES outgoing_briefs (venture, channel, account, request_id)
);
INSERT INTO dispatch_attempts_v25
    (attempt_id, venture, channel, account, request_id, engine, owner_pid, started_at, finished_at, exit_code,
     outcome, detail_json, engine_pid, engine_pgid, engine_start, engine_exe, engine_identity_source, sweep_action,
     sweep_at, sweep_detail, abandoned_for_test)
SELECT attempt_id, venture, channel, account, request_id, engine, owner_pid, started_at, finished_at, exit_code,
     outcome, detail_json, engine_pid, engine_pgid, engine_start, engine_exe, engine_identity_source, sweep_action,
     sweep_at, sweep_detail, abandoned_for_test
FROM dispatch_attempts ORDER BY attempt_id;
DROP TABLE dispatch_attempts;
ALTER TABLE dispatch_attempts_v25 RENAME TO dispatch_attempts;
CREATE INDEX dispatch_attempts_by_request ON dispatch_attempts (venture, channel, account, request_id, attempt_id);
";

/// `publish-quota` (from `publish/store.rs`).
pub(super) const V26: &str = "
CREATE TABLE publish_quota (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    platform TEXT NOT NULL,
    remote_account TEXT NOT NULL,
    opted_in INTEGER NOT NULL CHECK (opted_in IN (0, 1)),
    min_gap_secs INTEGER NOT NULL CHECK (min_gap_secs BETWEEN 60 AND 86400),
    max_per_day INTEGER NOT NULL CHECK (max_per_day BETWEEN 1 AND 100),
    paused_until_secs INTEGER,
    last_create_secs INTEGER,
    count_day INTEGER,
    day_count INTEGER NOT NULL CHECK (day_count >= 0),
    rate_limited_secs INTEGER,
    rate_limited_until_secs INTEGER,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, platform, remote_account),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE publish_quota_sends (
    job_id TEXT NOT NULL,
    attempt_round INTEGER NOT NULL CHECK (attempt_round >= 0),
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    platform TEXT NOT NULL,
    remote_account TEXT NOT NULL,
    utc_day INTEGER NOT NULL,
    sent_secs INTEGER NOT NULL,
    PRIMARY KEY (job_id, attempt_round)
);
";

/// `inbox` (from `inbox_store.rs`).
pub(super) const V27: &str = "
CREATE TABLE inbox_deliveries (
    body_sha256 TEXT NOT NULL PRIMARY KEY,
    platform TEXT NOT NULL CHECK (platform IN ('instagram', 'facebook', 'threads')),
    received_at TEXT NOT NULL,
    body_bytes INTEGER NOT NULL CHECK (body_bytes >= 0),
    status TEXT NOT NULL CHECK (status IN ('parsed', 'unparseable')),
    reason TEXT,
    object TEXT,
    event_count INTEGER NOT NULL CHECK (event_count >= 0)
);
CREATE TABLE inbox_events (
    event_id TEXT NOT NULL PRIMARY KEY,
    body_sha256 TEXT NOT NULL REFERENCES inbox_deliveries (body_sha256),
    seq INTEGER NOT NULL CHECK (seq >= 0),
    platform TEXT NOT NULL CHECK (platform IN ('instagram', 'facebook', 'threads')),
    scope_venture TEXT,
    scope_channel TEXT,
    scope_account TEXT,
    unmatched_account INTEGER NOT NULL CHECK (unmatched_account IN (0, 1)),
    unmatched_reason TEXT,
    recipient_id TEXT,
    kind TEXT NOT NULL CHECK (kind IN ('comment', 'message', 'mention', 'other')),
    platform_event_id TEXT,
    sender_id TEXT,
    text TEXT,
    event_time TEXT,
    oversize INTEGER NOT NULL CHECK (oversize IN (0, 1)),
    raw_json TEXT NOT NULL,
    received_at TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'handled', 'ignored')),
    state_by TEXT,
    state_at TEXT,
    state_note TEXT NOT NULL DEFAULT '',
    CHECK (
        (scope_venture IS NULL AND scope_channel IS NULL AND scope_account IS NULL AND unmatched_account = 1)
        OR (scope_venture IS NOT NULL AND scope_channel IS NOT NULL AND scope_account IS NOT NULL AND unmatched_account = 0)
    )
);
CREATE INDEX inbox_events_by_scope ON inbox_events (scope_venture, scope_channel, scope_account, state, kind);
CREATE INDEX inbox_events_by_delivery ON inbox_events (body_sha256, seq);
CREATE TABLE inbox_refusals (
    platform TEXT NOT NULL CHECK (platform IN ('instagram', 'facebook', 'threads')),
    day TEXT NOT NULL,
    refused INTEGER NOT NULL CHECK (refused >= 1),
    PRIMARY KEY (platform, day)
);
";

/// `analytics-window-24h` (from `analytics_store.rs`).
pub(super) const V28: &str = "
CREATE TABLE metric_observations_copy AS SELECT * FROM metric_observations;
DROP TABLE metric_observations;
CREATE TABLE analytics_pulls_v28 (
    pull_id TEXT NOT NULL PRIMARY KEY,
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    window_name TEXT NOT NULL CHECK (window_name IN ('lifetime', '24h')),
    observed_at TEXT NOT NULL,
    started_at TEXT NOT NULL,
    finished_at TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('complete', 'stopped')),
    stop_code TEXT,
    posts_total INTEGER NOT NULL CHECK (posts_total >= 0),
    posts_observed INTEGER NOT NULL CHECK (posts_observed >= 0),
    posts_skipped INTEGER NOT NULL CHECK (posts_skipped >= 0),
    posts_not_read INTEGER NOT NULL CHECK (posts_not_read >= 0),
    observations_written INTEGER NOT NULL CHECK (observations_written >= 0),
    outcomes_json TEXT NOT NULL,
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
INSERT INTO analytics_pulls_v28 (pull_id, venture, channel, account, window_name, observed_at, started_at, finished_at,
    state, stop_code, posts_total, posts_observed, posts_skipped, posts_not_read, observations_written, outcomes_json)
    SELECT pull_id, venture, channel, account, window_name, observed_at, started_at, finished_at,
    state, stop_code, posts_total, posts_observed, posts_skipped, posts_not_read, observations_written, outcomes_json
    FROM analytics_pulls;
DROP TABLE analytics_pulls;
ALTER TABLE analytics_pulls_v28 RENAME TO analytics_pulls;
CREATE TABLE metric_observations (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    job_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    remote_post_id TEXT NOT NULL,
    published_at TEXT NOT NULL,
    metric TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('value', 'unavailable')),
    value TEXT,
    observed_at TEXT NOT NULL,
    window_name TEXT NOT NULL CHECK (window_name IN ('lifetime', '24h')),
    source TEXT NOT NULL CHECK (source IN ('api')),
    pull_id TEXT NOT NULL,
    PRIMARY KEY (job_id, metric, observed_at, window_name),
    CHECK ((state = 'value' AND value IS NOT NULL) OR (state = 'unavailable' AND value IS NULL)),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    FOREIGN KEY (job_id) REFERENCES publish_jobs (job_id),
    FOREIGN KEY (pull_id) REFERENCES analytics_pulls (pull_id)
);
INSERT INTO metric_observations (venture, channel, account, job_id, platform, remote_post_id, published_at, metric,
    state, value, observed_at, window_name, source, pull_id)
    SELECT venture, channel, account, job_id, platform, remote_post_id, published_at, metric,
    state, value, observed_at, window_name, source, pull_id FROM metric_observations_copy;
DROP TABLE metric_observations_copy;
CREATE INDEX metric_observations_by_scope ON metric_observations (venture, channel, account, metric, observed_at);
";

/// `analytics-lineage` (from `analytics_store.rs`).
pub(super) const V29: &str = "
CREATE TABLE publish_job_lineage (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    job_id TEXT NOT NULL PRIMARY KEY,
    variant_id TEXT NOT NULL,
    render_hash TEXT NOT NULL,
    time_map TEXT NOT NULL,
    created_at TEXT NOT NULL,
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    FOREIGN KEY (job_id) REFERENCES publish_jobs (job_id)
);
";

/// `content-primary-metric` (from `content.rs`).
pub(super) const V30: &str = "
CREATE TABLE content_primary_metrics (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    content_id TEXT NOT NULL,
    metric TEXT NOT NULL,
    window_name TEXT NOT NULL CHECK (window_name IN ('lifetime')),
    declared_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, content_id),
    FOREIGN KEY (venture, channel, account, content_id) REFERENCES content_records (venture, channel, account, content_id)
);
";

/// `spend-app-tables` (from `spend.rs`).
pub(super) const V31: &str = "
CREATE TABLE allowance_currencies (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    month TEXT NOT NULL,
    currency TEXT NOT NULL,
    PRIMARY KEY (venture, channel, month)
);
CREATE TABLE reservation_overrides (
    reservation_id TEXT NOT NULL PRIMARY KEY,
    over_reservation INTEGER NOT NULL CHECK (over_reservation IN (0, 1)),
    reason TEXT
);
CREATE TABLE dispatch_actual_reports (
    engine_request_id TEXT NOT NULL PRIMARY KEY,
    reservation_id TEXT NOT NULL,
    actual_micro INTEGER NOT NULL CHECK (actual_micro >= 0),
    recorded_at TEXT NOT NULL
);
";

/// `calendar-first-comment-settings` (from `content_plan_store.rs`).
pub(super) const V32: &str = "
ALTER TABLE calendar_entries ADD COLUMN first_comment TEXT;
ALTER TABLE calendar_entries ADD COLUMN settings_json TEXT NOT NULL DEFAULT '[]';
";

/// `deletion-requests` (from `publish/store.rs`).
pub(super) const V33: &str = "
CREATE TABLE deletion_requests (
    request_id TEXT NOT NULL PRIMARY KEY,
    source TEXT NOT NULL CHECK (source IN ('email', 'endpoint', 'meta_callback')),
    requester_ref TEXT,
    state TEXT NOT NULL CHECK (state IN ('completed', 'no_match')),
    targets_json TEXT NOT NULL,
    confirmation_code TEXT NOT NULL UNIQUE,
    requested_at TEXT NOT NULL,
    completed_at TEXT NOT NULL
);
";

/// `digest-slot-reservations` (from `digest.rs`).
pub(super) const V34: &str = "
CREATE TABLE digest_slot_reservations (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    scheduled_at TEXT NOT NULL,
    digest_id TEXT NOT NULL,
    digest_entry_id TEXT NOT NULL,
    entry_id TEXT NOT NULL,
    reserved_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, scheduled_at),
    UNIQUE (venture, channel, account, digest_id, digest_entry_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
";

/// `proof-semantics` (from `proof.rs`).
pub(super) const V35: &str = "
CREATE TABLE proof_review_epochs (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    brief_id TEXT NOT NULL,
    epoch INTEGER NOT NULL CHECK (epoch >= 0),
    PRIMARY KEY (venture, channel, account, brief_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE proof_claim_reviews (
    review_id INTEGER PRIMARY KEY AUTOINCREMENT,
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    brief_id TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    text_hash TEXT NOT NULL,
    disposition TEXT NOT NULL CHECK (disposition IN ('pass', 'blocked')),
    findings_json TEXT NOT NULL,
    reviewed_at TEXT NOT NULL,
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE INDEX proof_claim_reviews_by_brief ON proof_claim_reviews (venture, channel, account, brief_id, review_id);
CREATE TABLE proof_expired (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    proof_id TEXT NOT NULL,
    expired_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, proof_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE proof_conflicts (
    conflict_id TEXT NOT NULL,
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    proof_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('open', 'resolved')),
    record_json TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, conflict_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
";

/// `dm-automation` (from `automation_store.rs`).
pub(super) const V36: &str = "
CREATE TABLE dm_rules (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    rule_id TEXT NOT NULL,
    platform TEXT NOT NULL CHECK (platform IN ('instagram', 'facebook')),
    keyword TEXT NOT NULL,
    reply_text TEXT NOT NULL,
    link_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, rule_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE dm_rate (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    per_hour INTEGER NOT NULL CHECK (per_hour >= 1),
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE dm_opt_outs (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    recipient_id TEXT NOT NULL,
    by TEXT NOT NULL,
    at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, recipient_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE dm_outcomes (
    event_id TEXT NOT NULL PRIMARY KEY,
    platform TEXT NOT NULL,
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    comment_id TEXT NOT NULL,
    recipient_id TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('sending', 'sent', 'unknown', 'rejected', 'refused', 'drafted', 'skipped')),
    reason TEXT,
    rule_id TEXT,
    link_id TEXT,
    remote_id TEXT,
    detail TEXT NOT NULL DEFAULT '',
    event_time TEXT,
    claimed_at TEXT,
    decided_at TEXT NOT NULL
);
CREATE UNIQUE INDEX dm_outcomes_once ON dm_outcomes (platform, venture, channel, account, comment_id, recipient_id);
CREATE INDEX dm_outcomes_by_claim ON dm_outcomes (venture, channel, account, claimed_at);
CREATE TABLE dm_drafts (
    draft_id TEXT NOT NULL PRIMARY KEY,
    platform TEXT NOT NULL,
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    comment_id TEXT NOT NULL,
    sender_id TEXT NOT NULL,
    comment_text TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'dismissed')),
    state_by TEXT,
    state_at TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX dm_drafts_by_scope ON dm_drafts (venture, channel, account, state, created_at);
";

/// `spend-cost-model` (from `spend.rs`).
pub(super) const V37: &str = "
CREATE TABLE route_safety_factors (
    route_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version >= 1),
    factor_milli INTEGER NOT NULL CHECK (factor_milli >= 1000),
    declared_by TEXT NOT NULL,
    basis TEXT,
    created_at TEXT NOT NULL,
    PRIMARY KEY (route_id, version)
);
CREATE TABLE variance_acks (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    month TEXT NOT NULL,
    route_id TEXT NOT NULL,
    measured_micro INTEGER NOT NULL,
    acknowledged_at TEXT NOT NULL,
    note TEXT NOT NULL,
    PRIMARY KEY (venture, channel, month, route_id)
);
";

/// `acquisition-chain` (from `acquisition.rs`).
pub(super) const V38: &str = "
CREATE TABLE acquisition_approvals (
    approval_id TEXT NOT NULL PRIMARY KEY,
    venture TEXT NOT NULL, channel TEXT NOT NULL, account TEXT NOT NULL,
    platform TEXT NOT NULL, handle TEXT NOT NULL, profile_url TEXT NOT NULL,
    window_from TEXT NOT NULL, window_to TEXT NOT NULL, max_items INTEGER NOT NULL,
    approved_by TEXT NOT NULL, approval_ref TEXT NOT NULL, approved_at TEXT NOT NULL
);
CREATE TABLE acquisition_requests (
    request_id TEXT NOT NULL PRIMARY KEY,
    venture TEXT NOT NULL, channel TEXT NOT NULL, account TEXT NOT NULL,
    platform TEXT NOT NULL, handle TEXT NOT NULL, profile_url TEXT NOT NULL,
    window_from TEXT NOT NULL, window_to TEXT NOT NULL, max_items INTEGER NOT NULL,
    counters TEXT NOT NULL CHECK (counters IN ('none', 'public_page_text')),
    approval_id TEXT NOT NULL REFERENCES acquisition_approvals (approval_id),
    requested_at TEXT NOT NULL
);
CREATE TABLE acquisition_catalogues (
    request_id TEXT NOT NULL PRIMARY KEY REFERENCES acquisition_requests (request_id),
    catalogue_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('ok', 'partial', 'failed')),
    partial INTEGER NOT NULL,
    captured_at TEXT NOT NULL,
    tool_json TEXT NOT NULL,
    errors_json TEXT NOT NULL,
    result_hash TEXT NOT NULL,
    imported_at TEXT NOT NULL
);
CREATE TABLE acquisition_items (
    venture TEXT NOT NULL, channel TEXT NOT NULL, account TEXT NOT NULL,
    platform TEXT NOT NULL, item_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    url TEXT, posted_at TEXT, duration_s REAL,
    status TEXT NOT NULL CHECK (status IN ('ok', 'failed')),
    error_code TEXT,
    PRIMARY KEY (venture, channel, account, platform, item_id)
);
CREATE TABLE acquisition_counters (
    venture TEXT NOT NULL, channel TEXT NOT NULL, account TEXT NOT NULL,
    platform TEXT NOT NULL, item_id TEXT NOT NULL,
    name TEXT NOT NULL, value INTEGER NOT NULL CHECK (value >= 0),
    raw_text TEXT, observed_at TEXT NOT NULL,
    method TEXT NOT NULL, source TEXT NOT NULL, tool TEXT NOT NULL, tool_version TEXT,
    permitted_correlation INTEGER NOT NULL, permitted_median INTEGER NOT NULL,
    PRIMARY KEY (venture, channel, account, platform, item_id, name, method, observed_at)
);
CREATE TABLE acquisition_media (
    media_id TEXT NOT NULL UNIQUE,
    venture TEXT NOT NULL, channel TEXT NOT NULL, account TEXT NOT NULL,
    platform TEXT NOT NULL, item_id TEXT NOT NULL,
    blake3 TEXT NOT NULL, bytes INTEGER NOT NULL, duration_s REAL NOT NULL,
    media_path TEXT NOT NULL, downloaded_at TEXT NOT NULL, retain_until TEXT NOT NULL,
    usage TEXT NOT NULL CHECK (usage = 'analysis_only'),
    deleted_at TEXT,
    PRIMARY KEY (venture, channel, account, blake3)
);
CREATE TABLE acquisition_media_receipts (
    receipt_id INTEGER PRIMARY KEY AUTOINCREMENT,
    media_id TEXT NOT NULL, blake3 TEXT NOT NULL, deleted_at TEXT NOT NULL, reason TEXT NOT NULL
);
CREATE TABLE acquisition_transcripts (
    venture TEXT NOT NULL, channel TEXT NOT NULL, account TEXT NOT NULL,
    platform TEXT NOT NULL, item_id TEXT NOT NULL,
    transcript_id TEXT NOT NULL, media_blake3 TEXT NOT NULL,
    engine_json TEXT NOT NULL, language TEXT, text TEXT NOT NULL, words_json TEXT NOT NULL, srt TEXT,
    started_at TEXT, finished_at TEXT,
    PRIMARY KEY (venture, channel, account, platform, item_id)
);
CREATE TABLE acquisition_labels (
    venture TEXT NOT NULL, channel TEXT NOT NULL, account TEXT NOT NULL,
    platform TEXT NOT NULL, item_id TEXT NOT NULL,
    labels_json TEXT NOT NULL, labeler_json TEXT NOT NULL, labelled_at TEXT NOT NULL, transcript_id TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, platform, item_id)
);
CREATE TABLE acquisition_correlations (
    venture TEXT NOT NULL, channel TEXT NOT NULL, account TEXT NOT NULL,
    platform TEXT NOT NULL, item_id TEXT NOT NULL,
    plays INTEGER NOT NULL, plays_provenance_json TEXT NOT NULL, labels_json TEXT NOT NULL, correlated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, platform, item_id)
);
CREATE TABLE acquisition_playbooks (
    playbook_id TEXT NOT NULL PRIMARY KEY,
    venture TEXT NOT NULL, channel TEXT NOT NULL, account TEXT NOT NULL,
    niche TEXT NOT NULL, request_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('ok', 'insufficient_evidence')),
    sample_size INTEGER NOT NULL, minimum_sample INTEGER NOT NULL,
    medians_json TEXT, caveats_json TEXT NOT NULL, excluded_json TEXT NOT NULL,
    inputs_json TEXT NOT NULL, plays_source_json TEXT NOT NULL, sample_json TEXT NOT NULL,
    written_at TEXT NOT NULL
);
";

/// `review-devices` (from `review_surface.rs`).
pub(super) const V39: &str = "
CREATE TABLE review_devices (
    device_id TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    token_hmac TEXT NOT NULL UNIQUE,
    issued_at TEXT NOT NULL,
    revoked_at TEXT
);
CREATE TABLE review_device_accounts (
    device_id TEXT NOT NULL REFERENCES review_devices (device_id),
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    autonomy TEXT NOT NULL CHECK (autonomy IN ('reviewed', 'review-light', 'autonomous')),
    PRIMARY KEY (device_id, venture, channel, account)
);
";

/// `calendar-failure-resolutions` (from `content_plan_store.rs`).
pub(super) const V40: &str = "
CREATE TABLE calendar_failure_resolutions (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    entry_id TEXT NOT NULL,
    entry_revision INTEGER NOT NULL,
    entry_updated_at TEXT NOT NULL,
    resolved_by TEXT NOT NULL,
    note TEXT NOT NULL,
    resolved_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, entry_id)
);
";

/// `acquisition-stages` (from `acquisition.rs`).
pub(super) const V41: &str = "
CREATE TABLE acquisition_stages (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    venture TEXT NOT NULL, channel TEXT NOT NULL, account TEXT NOT NULL,
    run_id TEXT NOT NULL,
    stage TEXT NOT NULL CHECK (stage IN ('catalogue', 'media', 'transcript', 'labels', 'correlation', 'playbook')),
    request_id TEXT NOT NULL, input_hash TEXT NOT NULL, output_hash TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('ok', 'partial')),
    detail_json TEXT NOT NULL,
    started_at TEXT NOT NULL, finished_at TEXT NOT NULL,
    UNIQUE (venture, channel, account, run_id, stage, input_hash)
);
";

/// `channel-memory-author-widen` (from `memory.rs`).
pub(super) const V42: &str = "
CREATE TABLE channel_memory_revisions_v42 (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    supersedes INTEGER,
    author TEXT NOT NULL CHECK (author IN ('adrian', 'skill', 'daemon')),
    created_at TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    document_json TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, revision),
    CHECK ((revision = 1 AND supersedes IS NULL) OR (revision > 1 AND supersedes IS revision - 1)),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
INSERT INTO channel_memory_revisions_v42 (venture, channel, account, revision, supersedes, author, created_at,
    content_hash, document_json)
SELECT venture, channel, account, revision, supersedes, author, created_at, content_hash, document_json
FROM channel_memory_revisions;
DROP TABLE channel_memory_revisions;
ALTER TABLE channel_memory_revisions_v42 RENAME TO channel_memory_revisions;
";

/// `caption-signatures-account-sets` (from `signatures.rs`).
pub(super) const V43: &str = "
CREATE TABLE caption_signatures (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    signature_id TEXT NOT NULL,
    platform TEXT,
    text TEXT NOT NULL,
    separator TEXT NOT NULL CHECK (separator IN ('blank_line', 'newline', 'space')),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, signature_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE account_sets (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    set_id TEXT NOT NULL,
    name TEXT NOT NULL,
    platforms_json TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, set_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
";

/// `engagement-triggers` (from `triggers.rs`).
pub(super) const V44: &str = "
CREATE TABLE trigger_rules (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    rule_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    trigger_kind TEXT NOT NULL CHECK (trigger_kind IN ('comment_keyword')),
    keyword TEXT NOT NULL,
    action_kind TEXT NOT NULL CHECK (action_kind IN ('reply', 'dm', 'repost')),
    action_text TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, rule_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE trigger_proposals (
    proposal_id TEXT NOT NULL PRIMARY KEY,
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    rule_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    trigger_kind TEXT NOT NULL,
    action_kind TEXT NOT NULL,
    subject_kind TEXT NOT NULL CHECK (subject_kind IN ('inbox_event')),
    subject_id TEXT NOT NULL,
    subject_time TEXT,
    text TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'approved', 'rejected', 'executed', 'failed')),
    decided_by TEXT,
    decided_at TEXT,
    decision_reason TEXT,
    claimed_at TEXT,
    outcome_detail TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    UNIQUE (venture, channel, account, rule_id, subject_id)
);
CREATE INDEX trigger_proposals_by_scope ON trigger_proposals (venture, channel, account, state, created_at);
CREATE INDEX trigger_proposals_by_claim ON trigger_proposals (venture, channel, account, claimed_at);
CREATE TABLE trigger_rate (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    per_hour INTEGER NOT NULL CHECK (per_hour >= 1),
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
";
