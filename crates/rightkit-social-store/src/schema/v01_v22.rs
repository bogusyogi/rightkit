//! Schema SQL of versions 1 to 22. Existing stores depend on these bytes: never edit a released step.
//! Each step names the module it came from.

/// `channels-and-proofs` (from `channels.rs`).
pub(super) const V1: &str = "
CREATE TABLE channels (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    brand_code TEXT NOT NULL,
    monetised INTEGER NOT NULL,
    asset_rights TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account)
);
CREATE TABLE proofs (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    answer_id TEXT NOT NULL,
    proof_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('collected', 'withdrawn', 'superseded')),
    subject TEXT NOT NULL,
    value_json TEXT NOT NULL,
    units TEXT NOT NULL,
    origin TEXT NOT NULL,
    observed_from TEXT NOT NULL,
    observed_to TEXT NOT NULL,
    source_excerpt TEXT NOT NULL,
    superseded_by TEXT,
    withdrawal_note TEXT,
    PRIMARY KEY (venture, channel, account, answer_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE INDEX proofs_by_status ON proofs (venture, channel, account, status);
";

/// `briefs-and-calendar` (from `content_plan_store.rs`).
pub(super) const V2: &str = "
CREATE TABLE briefs (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    brief_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    brief_type TEXT NOT NULL,
    title TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, brief_id, revision),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE calendar_entries (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    entry_id TEXT NOT NULL,
    brief_id TEXT NOT NULL,
    brief_revision INTEGER NOT NULL,
    platform TEXT NOT NULL,
    format TEXT NOT NULL,
    caption TEXT NOT NULL,
    media_json TEXT NOT NULL,
    scheduled_at TEXT NOT NULL,
    timezone TEXT NOT NULL,
    local_time TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('draft', 'media_pending', 'ready', 'scheduled', 'late', 'paused', 'published', 'failed')),
    paused_from TEXT CHECK (paused_from IS NULL OR paused_from IN ('draft', 'media_pending', 'ready', 'scheduled')),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    approval_state TEXT NOT NULL CHECK (approval_state IN ('none', 'pending', 'approved', 'rejected', 'invalidated')),
    approved_entry_revision INTEGER,
    approved_by TEXT,
    policy_revision INTEGER,
    rejection_reason TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, entry_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    FOREIGN KEY (venture, channel, account, brief_id, brief_revision) REFERENCES briefs (venture, channel, account, brief_id, revision)
);
CREATE INDEX calendar_by_time ON calendar_entries (venture, channel, account, scheduled_at, entry_id);
";

/// `accounts` (from `publish/store.rs`).
pub(super) const V3: &str = "
CREATE TABLE accounts (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    platform TEXT NOT NULL,
    handle TEXT NOT NULL,
    display_name TEXT NOT NULL,
    account_kind TEXT NOT NULL,
    login_route TEXT CHECK (login_route IS NULL OR (platform = 'instagram' AND login_route IN ('instagram_login', 'facebook_login'))),
    connection_state TEXT NOT NULL CHECK (connection_state IN ('not_connected', 'connected', 'reauth_required', 'unknown')),
    token_expires_at TEXT,
    sandbox_mechanics TEXT NOT NULL CHECK (sandbox_mechanics IN ('not_started', 'in_progress', 'passed', 'blocked', 'unknown')),
    review_submission TEXT NOT NULL CHECK (review_submission IN ('not_started', 'in_progress', 'passed', 'blocked', 'unknown')),
    audience_visible TEXT NOT NULL CHECK (audience_visible IN ('not_started', 'in_progress', 'passed', 'blocked', 'unknown')),
    quota_cooldown_until TEXT,
    paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
    paused_reason TEXT,
    paused_at TEXT,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, platform),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE INDEX accounts_by_platform ON accounts (venture, platform, handle);
";

/// `manual-drafts` (from `content_plan_store.rs`).
pub(super) const V4: &str = "
CREATE TABLE manual_drafts (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    draft_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('post', 'comment', 'reply')),
    target TEXT,
    title TEXT,
    body TEXT NOT NULL,
    disclosure_required INTEGER NOT NULL CHECK (disclosure_required IN (0, 1)),
    state TEXT NOT NULL CHECK (state IN ('drafted', 'approved', 'posted_by_operator', 'skipped', 'stale')),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    posted_url TEXT,
    posted_at TEXT,
    skip_reason TEXT,
    source_note TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, draft_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    CHECK ((state = 'posted_by_operator') = (posted_url IS NOT NULL)),
    CHECK (state <> 'skipped' OR skip_reason IS NOT NULL)
);
CREATE INDEX manual_drafts_by_state ON manual_drafts (venture, channel, account, state, updated_at);
";

/// `analytics` (from `analytics_store.rs`).
pub(super) const V6: &str = "
CREATE TABLE analytics_pulls (
    pull_id TEXT NOT NULL PRIMARY KEY,
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    window_name TEXT NOT NULL CHECK (window_name IN ('lifetime')),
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
    window_name TEXT NOT NULL CHECK (window_name IN ('lifetime')),
    source TEXT NOT NULL CHECK (source IN ('api')),
    pull_id TEXT NOT NULL,
    PRIMARY KEY (job_id, metric, observed_at, window_name),
    CHECK ((state = 'value' AND value IS NOT NULL) OR (state = 'unavailable' AND value IS NULL)),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    FOREIGN KEY (job_id) REFERENCES publish_jobs (job_id),
    FOREIGN KEY (pull_id) REFERENCES analytics_pulls (pull_id)
);
CREATE INDEX metric_observations_by_scope ON metric_observations (venture, channel, account, metric, observed_at);
";

/// `tracked-links` (from `analytics_store.rs`).
pub(super) const V7: &str = "
CREATE TABLE campaigns (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    campaign_id TEXT NOT NULL,
    name TEXT NOT NULL,
    utm_campaign TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, campaign_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE tracked_links (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    link_id TEXT NOT NULL,
    campaign_id TEXT NOT NULL,
    variant_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    destination TEXT NOT NULL,
    calendar_entry_id TEXT,
    utm_source TEXT NOT NULL,
    utm_medium TEXT NOT NULL,
    utm_campaign TEXT NOT NULL,
    utm_content TEXT NOT NULL,
    final_url TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, link_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    FOREIGN KEY (venture, channel, account, campaign_id) REFERENCES campaigns (venture, channel, account, campaign_id),
    FOREIGN KEY (venture, channel, account, calendar_entry_id) REFERENCES calendar_entries (venture, channel, account, entry_id)
);
CREATE INDEX tracked_links_by_campaign ON tracked_links (venture, channel, account, campaign_id, variant_id, platform);
CREATE INDEX tracked_links_by_entry ON tracked_links (venture, channel, account, calendar_entry_id);
CREATE TABLE link_visits (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    visit_id TEXT NOT NULL,
    link_id TEXT NOT NULL,
    visited_at TEXT NOT NULL,
    source_note TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, visit_id),
    FOREIGN KEY (venture, channel, account, link_id) REFERENCES tracked_links (venture, channel, account, link_id)
);
CREATE INDEX link_visits_by_link ON link_visits (venture, channel, account, link_id);
";

/// `content-records` (from `content.rs`).
pub(super) const V8: &str = "
CREATE TABLE content_records (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    content_id TEXT NOT NULL,
    title TEXT NOT NULL,
    media TEXT NOT NULL,
    base_caption TEXT NOT NULL,
    evergreen INTEGER NOT NULL CHECK (evergreen IN (0, 1)),
    cooldown_days INTEGER NOT NULL CHECK (cooldown_days >= 0),
    expires_at TEXT,
    state TEXT NOT NULL CHECK (state IN ('active', 'withdrawn')),
    withdrawal_reason TEXT,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, content_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    CHECK ((state = 'withdrawn') = (withdrawal_reason IS NOT NULL))
);
CREATE TABLE content_variants (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    variant_id TEXT NOT NULL,
    content_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('caption', 'cta')),
    text TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, variant_id),
    FOREIGN KEY (venture, channel, account, content_id) REFERENCES content_records (venture, channel, account, content_id)
);
CREATE TABLE content_occurrences (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    occurrence_id TEXT NOT NULL,
    content_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    calendar_entry_id TEXT,
    caption_variant_id TEXT,
    cta_variant_id TEXT,
    scheduled_at TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('planned', 'published', 'cancelled')),
    published_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, occurrence_id),
    FOREIGN KEY (venture, channel, account, content_id) REFERENCES content_records (venture, channel, account, content_id),
    CHECK ((state = 'published') = (published_at IS NOT NULL))
);
CREATE INDEX content_occurrences_by_record ON content_occurrences (venture, channel, account, content_id, platform, scheduled_at);
";

/// `spend-ledger` (from `spend.rs`).
pub(super) const V9: &str = "
CREATE TABLE price_rows (
    route_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version >= 1),
    provider TEXT NOT NULL,
    model_slug TEXT NOT NULL,
    unit TEXT NOT NULL CHECK (unit IN ('per_1M_input', 'per_1M_output', 'per_1M_cache_read', 'per_1M_cache_write', 'per_request', 'per_read', 'per_GB_month', 'per_GB_egress', 'per_server_month', 'per_acquisition', 'per_minute_audio', 'per_asset')),
    amount_micro INTEGER NOT NULL CHECK (amount_micro >= 0),
    currency TEXT NOT NULL,
    source_url TEXT,
    source_path_line TEXT,
    fetched_at TEXT NOT NULL,
    verified_by TEXT,
    created_at TEXT NOT NULL,
    PRIMARY KEY (route_id, version),
    CHECK (source_url IS NOT NULL OR source_path_line IS NOT NULL)
);
";

/// `optimise` (from `analytics_store.rs`).
pub(super) const V10: &str = "
CREATE TABLE optimise_proposals (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    proposal_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('remake')),
    source_job_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    metric TEXT NOT NULL,
    window_name TEXT NOT NULL CHECK (window_name IN ('lifetime')),
    observed_at TEXT NOT NULL,
    value TEXT NOT NULL,
    threshold TEXT NOT NULL,
    sample_size INTEGER NOT NULL CHECK (sample_size >= 1),
    decile_size INTEGER NOT NULL CHECK (decile_size >= 1),
    due_at TEXT NOT NULL,
    lineage_jobs_json TEXT NOT NULL,
    lineage_pulls_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('proposed', 'accepted', 'dismissed')),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    decision_note TEXT,
    decided_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, proposal_id),
    UNIQUE (venture, channel, account, kind, source_job_id),
    CHECK ((state = 'proposed' AND decided_at IS NULL) OR (state <> 'proposed' AND decided_at IS NOT NULL)),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    FOREIGN KEY (source_job_id) REFERENCES publish_jobs (job_id)
);
CREATE INDEX optimise_proposals_by_state ON optimise_proposals (venture, channel, account, state, created_at);
";

/// `typed-briefs-and-variants` (from `content_plan_store.rs`).
pub(super) const V11: &str = "
CREATE TABLE typed_briefs (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    brief_id TEXT NOT NULL,
    brief_type TEXT NOT NULL CHECK (brief_type IN ('talking_head', 'faceless_cartoon_short', 'explainer', 'carousel', 'ugc_character_review', 'product_pitch', 'product_demo')),
    hook TEXT NOT NULL,
    body TEXT NOT NULL,
    detail TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, brief_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE brief_variants (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    variant_id TEXT NOT NULL,
    brief_id TEXT NOT NULL,
    brief_revision INTEGER NOT NULL CHECK (brief_revision >= 1),
    platform TEXT NOT NULL,
    rule_revision TEXT NOT NULL CHECK (rule_revision <> ''),
    link_placement TEXT NOT NULL CHECK (link_placement IN ('caption', 'bio', 'first_comment', 'none')),
    caption TEXT NOT NULL,
    link TEXT,
    first_comment TEXT,
    bio_link TEXT,
    created_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, variant_id),
    FOREIGN KEY (venture, channel, account, brief_id) REFERENCES typed_briefs (venture, channel, account, brief_id)
);
CREATE INDEX brief_variants_by_brief ON brief_variants (venture, channel, account, brief_id, platform);
";

/// `reddit-reader` (from `reddit_reader.rs`).
pub(super) const V12: &str = "
CREATE TABLE reddit_threads (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    subreddit TEXT NOT NULL,
    title TEXT NOT NULL,
    author TEXT NOT NULL,
    permalink TEXT NOT NULL,
    created_at TEXT NOT NULL,
    score INTEGER NOT NULL,
    comment_count INTEGER NOT NULL CHECK (comment_count >= 0),
    fetched_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, thread_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE INDEX reddit_threads_by_created ON reddit_threads (venture, channel, account, created_at);
";

/// `optimise-calendar-entry` (from `analytics_store.rs`).
pub(super) const V13: &str = "ALTER TABLE optimise_proposals ADD COLUMN calendar_entry_id TEXT;";

/// `metric-import` (from `analytics_store.rs`).
pub(super) const V14: &str = "
CREATE TABLE metric_imports (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    import_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    source_note TEXT NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('manual_export')),
    request_json TEXT NOT NULL,
    rows_written INTEGER NOT NULL CHECK (rows_written >= 0),
    observations_written INTEGER NOT NULL CHECK (observations_written >= 0),
    created_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, import_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE metric_import_values (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    import_id TEXT NOT NULL,
    row_no INTEGER NOT NULL CHECK (row_no >= 1),
    job_id TEXT NOT NULL,
    platform TEXT NOT NULL,
    remote_post_id TEXT NOT NULL,
    metric TEXT NOT NULL,
    observed_at TEXT NOT NULL,
    value TEXT NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('manual_export')),
    PRIMARY KEY (venture, channel, account, import_id, row_no, metric),
    FOREIGN KEY (venture, channel, account, import_id) REFERENCES metric_imports (venture, channel, account, import_id),
    FOREIGN KEY (job_id) REFERENCES publish_jobs (job_id)
);
CREATE INDEX metric_import_values_by_scope ON metric_import_values (venture, channel, account, job_id, metric, observed_at);
";

/// `hook-test` (from `content_plan_store.rs`).
pub(super) const V15: &str = "
CREATE TABLE hook_test_sets (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    set_id TEXT NOT NULL,
    brief_ref TEXT NOT NULL,
    body TEXT NOT NULL,
    opening_count INTEGER NOT NULL CHECK (opening_count BETWEEN 2 AND 5),
    metric TEXT NOT NULL,
    window_name TEXT NOT NULL CHECK (window_name IN ('lifetime')),
    state TEXT NOT NULL CHECK (state IN ('open', 'decided')),
    winner_opening INTEGER,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    decided_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, set_id),
    CHECK ((state = 'open' AND winner_opening IS NULL AND decided_at IS NULL)
        OR (state = 'decided' AND winner_opening IS NOT NULL AND decided_at IS NOT NULL)),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE hook_test_openings (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    set_id TEXT NOT NULL,
    opening_index INTEGER NOT NULL CHECK (opening_index BETWEEN 1 AND 5),
    text TEXT NOT NULL,
    job_id TEXT,
    bound_at TEXT,
    role TEXT CHECK (role IN ('promoted', 'archived')),
    value TEXT,
    observed_at TEXT,
    pull_id TEXT,
    published_at TEXT,
    PRIMARY KEY (venture, channel, account, set_id, opening_index),
    UNIQUE (venture, channel, account, job_id),
    CHECK ((job_id IS NULL) = (bound_at IS NULL)),
    CHECK (role IS NULL OR (value IS NOT NULL AND observed_at IS NOT NULL AND pull_id IS NOT NULL AND published_at IS NOT NULL)),
    FOREIGN KEY (venture, channel, account, set_id) REFERENCES hook_test_sets (venture, channel, account, set_id),
    FOREIGN KEY (job_id) REFERENCES publish_jobs (job_id)
);
";

/// `research-digest` (from `digest.rs`).
pub(super) const V16: &str = "
CREATE TABLE research_digests (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    digest_id TEXT NOT NULL,
    digest_date TEXT NOT NULL,
    entries_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, digest_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE digest_applications (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    digest_id TEXT NOT NULL,
    digest_entry_id TEXT NOT NULL,
    brief_id TEXT NOT NULL,
    entry_id TEXT NOT NULL,
    applied_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, digest_id, digest_entry_id),
    UNIQUE (venture, channel, account, entry_id),
    FOREIGN KEY (venture, channel, account, digest_id) REFERENCES research_digests (venture, channel, account, digest_id),
    FOREIGN KEY (venture, channel, account, entry_id) REFERENCES calendar_entries (venture, channel, account, entry_id)
);
";

/// `proof-record-store` (from `channels.rs`).
pub(super) const V17: &str = "
CREATE TABLE proofs_v2 (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    answer_id TEXT NOT NULL,
    proof_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('collected', 'approved', 'withdrawn', 'superseded')),
    subject TEXT NOT NULL,
    value TEXT NOT NULL,
    units TEXT NOT NULL,
    origin TEXT NOT NULL,
    observed_from TEXT NOT NULL,
    observed_to TEXT NOT NULL,
    source_excerpt TEXT NOT NULL,
    superseded_by TEXT,
    withdrawal_note TEXT,
    record_json TEXT,
    PRIMARY KEY (venture, channel, account, answer_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
INSERT INTO proofs_v2 (venture, channel, account, answer_id, proof_id, status, subject, value,
    units, origin, observed_from, observed_to, source_excerpt, superseded_by, withdrawal_note)
SELECT venture, channel, account, answer_id, proof_id, status, subject, value_json,
    units, origin, observed_from, observed_to, source_excerpt, superseded_by, withdrawal_note
FROM proofs;
DROP TABLE proofs;
ALTER TABLE proofs_v2 RENAME TO proofs;
CREATE INDEX proofs_by_status ON proofs (venture, channel, account, status);
CREATE UNIQUE INDEX proofs_by_proof_id ON proofs (venture, channel, account, proof_id);
";

/// `contracts-io` (from `contracts_io.rs`).
pub(super) const V18: &str = "
CREATE TABLE outgoing_briefs (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    request_id TEXT NOT NULL,
    brief_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    state TEXT NOT NULL CHECK (state IN ('issued', 'delivered')),
    document_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, request_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE delivery_envelopes (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    envelope_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    brief_id TEXT NOT NULL,
    brief_revision INTEGER NOT NULL CHECK (brief_revision >= 1),
    document_json TEXT NOT NULL,
    accepted_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, envelope_id),
    UNIQUE (venture, channel, account, request_id),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    FOREIGN KEY (venture, channel, account, request_id) REFERENCES outgoing_briefs (venture, channel, account, request_id)
);
";

/// `text-gate` (from `gate.rs`).
pub(super) const V19: &str = "
CREATE TABLE gate_policies (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    policy_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, revision),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE gate_records (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    record_seq INTEGER NOT NULL CHECK (record_seq >= 1),
    subject_id TEXT NOT NULL,
    text_hash TEXT NOT NULL,
    policy_revision INTEGER NOT NULL,
    disposition TEXT NOT NULL CHECK (disposition IN ('pass', 'hold', 'block')),
    record_json TEXT NOT NULL,
    checked_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, record_seq),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    FOREIGN KEY (venture, channel, account, policy_revision) REFERENCES gate_policies (venture, channel, account, revision)
);
CREATE INDEX gate_records_by_subject ON gate_records (venture, channel, account, subject_id, record_seq);
";

/// `dispatch-attempts` (from `dispatch.rs`).
pub(super) const V20: &str = "
CREATE TABLE dispatch_attempts (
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
        ('running', 'delivered', 'engine_failed', 'timed_out', 'delivery_invalid', 'engine_missing', 'interrupted')),
    detail_json TEXT NOT NULL DEFAULT '{}',
    FOREIGN KEY (venture, channel, account, request_id) REFERENCES outgoing_briefs (venture, channel, account, request_id)
);
CREATE INDEX dispatch_attempts_by_request ON dispatch_attempts (venture, channel, account, request_id, attempt_id);
";

/// `channel-memory-document` (from `memory.rs`).
pub(super) const V21: &str = "
CREATE TABLE channel_memory_revisions (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    supersedes INTEGER,
    author TEXT NOT NULL CHECK (author = 'adrian'),
    created_at TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    document_json TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, revision),
    CHECK ((revision = 1 AND supersedes IS NULL) OR (revision > 1 AND supersedes IS revision - 1)),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
";

/// `dispatch-engine-identity` (from `dispatch.rs`).
pub(super) const V22: &str = "
ALTER TABLE dispatch_attempts ADD COLUMN engine_pid INTEGER;
ALTER TABLE dispatch_attempts ADD COLUMN engine_pgid INTEGER;
ALTER TABLE dispatch_attempts ADD COLUMN engine_start TEXT;
ALTER TABLE dispatch_attempts ADD COLUMN engine_exe TEXT;
ALTER TABLE dispatch_attempts ADD COLUMN engine_identity_source TEXT;
ALTER TABLE dispatch_attempts ADD COLUMN sweep_action TEXT;
ALTER TABLE dispatch_attempts ADD COLUMN sweep_at TEXT;
ALTER TABLE dispatch_attempts ADD COLUMN sweep_detail TEXT;
ALTER TABLE dispatch_attempts ADD COLUMN abandoned_for_test INTEGER NOT NULL DEFAULT 0;
";
