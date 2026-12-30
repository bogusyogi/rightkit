CREATE TABLE sessions (
    id                TEXT PRIMARY KEY,
    title             TEXT,
    workspace_root    TEXT,
    created_at        TEXT,
    updated_at        TEXT,
    parent_session_id TEXT,
    role              TEXT,
    status            TEXT,
    config_json       TEXT
, compaction_epoch INTEGER NOT NULL DEFAULT 0, tags TEXT DEFAULT '', recovery_marker TEXT);
CREATE TABLE events (
    session_id   TEXT,
    seq          INTEGER,
    kind         TEXT,
    payload_json TEXT,
    created_at   TEXT,
    PRIMARY KEY (session_id, seq)
);
CREATE TABLE tasks (
    session_id TEXT,
    id         TEXT,
    node_json  TEXT,
    PRIMARY KEY (session_id, id)
);
CREATE TABLE artifacts (
    id         TEXT PRIMARY KEY,
    session_id TEXT,
    path       TEXT,
    trust_label TEXT NOT NULL DEFAULT 'unreviewed',
    row_json   TEXT
);
CREATE TABLE remote_channels (
    id              TEXT PRIMARY KEY,
    kind            TEXT NOT NULL,
    profile_id      TEXT NOT NULL,
    enabled         INTEGER NOT NULL DEFAULT 0,
    configured      INTEGER NOT NULL DEFAULT 0,
    toolset         TEXT NOT NULL,
    delivery_policy TEXT NOT NULL,
    trust           TEXT NOT NULL,
    state           TEXT NOT NULL,
    last_success_at TEXT,
    last_error_at   TEXT,
    last_error      TEXT,
    updated_at      TEXT NOT NULL
);
CREATE TABLE remote_bindings (
    id              TEXT PRIMARY KEY,
    channel_id      TEXT NOT NULL,
    target_key      TEXT NOT NULL,
    session_id      TEXT,
    target_label    TEXT,
    target_redacted TEXT,
    status          TEXT NOT NULL,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    UNIQUE(channel_id, target_key)
);
CREATE TABLE remote_deliveries (
    id              TEXT PRIMARY KEY,
    channel_id      TEXT NOT NULL,
    binding_id      TEXT,
    target_redacted TEXT NOT NULL,
    status          TEXT NOT NULL,
    delivery_kind   TEXT NOT NULL,
    payload_json    TEXT NOT NULL,
    error           TEXT,
    created_at      TEXT NOT NULL
);
CREATE TABLE tool_invocations (
    id                  TEXT PRIMARY KEY,
    session_id          TEXT NOT NULL,
    turn_id             TEXT NOT NULL,
    tool_name           TEXT NOT NULL,
    schema_version      TEXT NOT NULL,
    args_hash           TEXT NOT NULL,
    args_redacted_json  TEXT NOT NULL,
    lifecycle_state     TEXT NOT NULL,
    policy_verdict_id   TEXT,
    approval_id         TEXT,
    process_id          TEXT,
    trust_label         TEXT NOT NULL DEFAULT 'unreviewed',
    started_at          TEXT,
    completed_at        TEXT,
    output_hash         TEXT,
    artifact_ids_json   TEXT NOT NULL DEFAULT '[]',
    error_class         TEXT,
    updated_at          TEXT NOT NULL
);
CREATE TABLE tool_invocation_events (
    invocation_id         TEXT NOT NULL,
    session_id            TEXT NOT NULL,
    seq                   INTEGER NOT NULL,
    kind                  TEXT NOT NULL,
    created_at            TEXT NOT NULL,
    payload_redacted_json TEXT NOT NULL,
    PRIMARY KEY (invocation_id, seq, kind)
);
CREATE TABLE tool_invocation_cancellations (
    invocation_id TEXT PRIMARY KEY,
    session_id    TEXT NOT NULL,
    reason        TEXT,
    created_at    TEXT NOT NULL
);
CREATE VIRTUAL TABLE events_fts USING fts5(
    session_id UNINDEXED,
    kind UNINDEXED,
    payload
);
CREATE INDEX idx_sessions_parent ON sessions(parent_session_id);
CREATE INDEX idx_sessions_updated ON sessions(updated_at);
CREATE INDEX idx_artifacts_trust ON artifacts(trust_label);
CREATE INDEX idx_remote_bindings_channel ON remote_bindings(channel_id);
CREATE INDEX idx_remote_bindings_session ON remote_bindings(session_id);
CREATE INDEX idx_remote_deliveries_channel ON remote_deliveries(channel_id, created_at);
CREATE INDEX idx_remote_deliveries_status ON remote_deliveries(status, created_at);
CREATE INDEX idx_tool_invocations_session ON tool_invocations(session_id, updated_at);
CREATE INDEX idx_tool_invocations_state ON tool_invocations(lifecycle_state, updated_at);
CREATE INDEX idx_tool_invocation_events_session ON tool_invocation_events(session_id, seq);
CREATE INDEX idx_tool_invocation_cancellations_session ON tool_invocation_cancellations(session_id, created_at);
CREATE TABLE benchmarks (
    id         TEXT PRIMARY KEY,
    role       TEXT,
    model      TEXT,
    suite      TEXT,
    repeats    INTEGER,
    successes  INTEGER,
    task_id    TEXT,
    passed     INTEGER,
    agent_output TEXT,
    verify_output TEXT,
    verify_error TEXT,
    created_at TEXT
);
CREATE TABLE goals (
    id                 TEXT PRIMARY KEY,
    session_id         TEXT NOT NULL,
    text               TEXT NOT NULL,
    status             TEXT NOT NULL DEFAULT 'active',
    budget_usd         REAL NOT NULL DEFAULT 0,
    budget_tokens      INTEGER NOT NULL DEFAULT 0,
    tokens_used        INTEGER NOT NULL DEFAULT 0,
    continuation_count INTEGER NOT NULL DEFAULT 0,
    no_progress_count  INTEGER NOT NULL DEFAULT 0,
    started_at         TEXT NOT NULL,
    closed_at          TEXT
, dismissed_at TEXT, decomposition_state TEXT NOT NULL DEFAULT 'missing', plan_revision INTEGER NOT NULL DEFAULT 0, now_text TEXT, next_text TEXT, plan_json TEXT NOT NULL DEFAULT '[]', verification_state TEXT NOT NULL DEFAULT 'unverified');
CREATE TABLE compaction_archives (
    id              TEXT PRIMARY KEY,
    session_id      TEXT NOT NULL,
    created_at      TEXT NOT NULL,
    sha256          TEXT NOT NULL,
    byte_length     INTEGER NOT NULL,
    message_count   INTEGER NOT NULL,
    transcript_json BLOB NOT NULL
);
CREATE INDEX idx_compaction_archives_session
    ON compaction_archives(session_id, created_at);
CREATE TABLE run_budget_state (
    session_id       TEXT PRIMARY KEY,
    cumulative_used  INTEGER NOT NULL DEFAULT 0,
    last_admit_at    TEXT NOT NULL DEFAULT '0'
);
CREATE INDEX idx_run_budget_state_session
    ON run_budget_state(session_id);
CREATE TABLE driver_bindings (
    id                  TEXT PRIMARY KEY,
    driver_kind         TEXT NOT NULL,
    session_id          TEXT NOT NULL,
    vendor_session_id   TEXT,
    vendor_thread_id    TEXT,
    vendor_turn_id      TEXT,
    binary_version      TEXT NOT NULL,
    schema_hash         TEXT NOT NULL,
    status              TEXT NOT NULL,
    last_event_key      TEXT,
    last_event_cursor   TEXT,
    created_at          TEXT NOT NULL,
    updated_at          TEXT NOT NULL, coderight_agent_id TEXT, parent_agent_id TEXT, provider_id TEXT, transport_kind TEXT, account_profile_id TEXT, auth_mode TEXT, account_fingerprint TEXT, model_id TEXT, executable_path TEXT, executable_sha256 TEXT, protocol_version TEXT, profile_hash TEXT, policy_hash TEXT, tool_schema_hash TEXT, harness_attestation_id TEXT, isolation_mode TEXT, resume_strategy TEXT, context_epoch INTEGER NOT NULL DEFAULT 0, process_generation INTEGER NOT NULL DEFAULT 0,
    UNIQUE(driver_kind, session_id)
);
CREATE TABLE driver_event_inbox (
    binding_id          TEXT NOT NULL,
    event_key           TEXT NOT NULL,
    event_cursor        TEXT,
    event_kind          TEXT NOT NULL,
    payload_json        TEXT NOT NULL,
    status              TEXT NOT NULL,
    received_at         TEXT NOT NULL,
    processed_at        TEXT, result_json TEXT,
    PRIMARY KEY(binding_id, event_key)
);
CREATE TABLE session_capability_leases (
    id                  TEXT PRIMARY KEY,
    token_hash          TEXT NOT NULL UNIQUE,
    nonce               TEXT NOT NULL UNIQUE,
    session_id          TEXT NOT NULL,
    canonical_workspace TEXT NOT NULL,
    tool_ceiling_json   TEXT NOT NULL,
    created_at          TEXT NOT NULL,
    expires_at          TEXT NOT NULL,
    revoked_at          TEXT
, binding_id TEXT NOT NULL DEFAULT '', process_instance_hash TEXT);
CREATE INDEX idx_driver_bindings_session
    ON driver_bindings(session_id, driver_kind);
CREATE INDEX idx_driver_event_inbox_status
    ON driver_event_inbox(binding_id, status, received_at);
CREATE INDEX idx_session_capability_leases_session
    ON session_capability_leases(session_id, expires_at);
CREATE TABLE cli_account_profiles (
    id                   TEXT PRIMARY KEY,
    provider_id          TEXT NOT NULL,
    label                TEXT NOT NULL,
    managed_home         TEXT NOT NULL,
    auth_mode            TEXT NOT NULL,
    signed_in            INTEGER NOT NULL,
    account_fingerprint  TEXT,
    last_verified_at     TEXT,
    created_at           TEXT NOT NULL,
    updated_at           TEXT NOT NULL
);
CREATE TABLE cli_harness_attestations (
    id                   TEXT PRIMARY KEY,
    provider_id          TEXT NOT NULL,
    executable_sha256    TEXT NOT NULL,
    binary_version       TEXT NOT NULL,
    protocol_version     TEXT NOT NULL,
    profile_hash         TEXT NOT NULL,
    policy_hash          TEXT NOT NULL,
    tool_schema_hash     TEXT NOT NULL,
    operating_system     TEXT NOT NULL,
    architecture         TEXT NOT NULL,
    isolation_mode       TEXT NOT NULL,
    result               TEXT NOT NULL,
    evidence_json        TEXT NOT NULL,
    verified_at          TEXT NOT NULL,
    UNIQUE (
        provider_id,
        executable_sha256,
        profile_hash,
        policy_hash,
        tool_schema_hash,
        operating_system,
        architecture,
        isolation_mode
    )
);
CREATE INDEX idx_driver_bindings_agent
    ON driver_bindings(coderight_agent_id);
CREATE INDEX idx_driver_bindings_parent
    ON driver_bindings(parent_agent_id);
CREATE INDEX idx_driver_bindings_provider
    ON driver_bindings(provider_id, status);
CREATE UNIQUE INDEX idx_one_active_binding_per_agent
    ON driver_bindings(coderight_agent_id)
    WHERE status IN (
      'leased','starting','connected','running',
      'waiting_for_approval','waiting_for_child','resuming'
    );
CREATE TABLE workflow_definitions (
    id                    TEXT PRIMARY KEY,
    name                  TEXT NOT NULL,
    source_kind           TEXT NOT NULL DEFAULT 'manual',
    created_at            TEXT NOT NULL,
    updated_at            TEXT NOT NULL
);
CREATE INDEX idx_workflow_definitions_source
    ON workflow_definitions(source_kind, updated_at);
CREATE TABLE workflow_versions (
    id                     TEXT PRIMARY KEY,
    workflow_id            TEXT NOT NULL,
    version_number         INTEGER NOT NULL,
    content_hash           TEXT NOT NULL,
    definition_json        TEXT NOT NULL,
    compiled_plan_json     TEXT NOT NULL,
    publication_state      TEXT NOT NULL,
    created_at             TEXT NOT NULL,
    published_at           TEXT,
    created_by             TEXT NOT NULL DEFAULT 'system',
    notes                  TEXT NOT NULL DEFAULT '',
    UNIQUE(workflow_id, version_number)
);
CREATE INDEX idx_workflow_versions_state
    ON workflow_versions(publication_state, created_at);
CREATE INDEX idx_workflow_versions_workflow
    ON workflow_versions(workflow_id, version_number DESC);
CREATE TABLE workflow_runs (
    id                     TEXT PRIMARY KEY,
    workflow_id            TEXT NOT NULL,
    workflow_version_id    TEXT NOT NULL,
    parent_run_id          TEXT,
    lifecycle_phase        TEXT NOT NULL,
    lifecycle_revision     INTEGER NOT NULL DEFAULT 0,
    initiated_by_kind      TEXT NOT NULL,
    initiated_by_ref       TEXT,
    trigger_payload_json   TEXT,
    input_json             TEXT NOT NULL DEFAULT '{}',
    started_at             TEXT NOT NULL,
    terminal_at            TEXT,
    terminal_failure_class TEXT,
    runs_root_durable      INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX idx_workflow_runs_version
    ON workflow_runs(workflow_version_id, started_at);
CREATE INDEX idx_workflow_runs_phase
    ON workflow_runs(lifecycle_phase, started_at);
CREATE INDEX idx_workflow_runs_parent
    ON workflow_runs(parent_run_id);
CREATE TABLE workflow_journal (
    run_id                TEXT NOT NULL,
    seq                   INTEGER NOT NULL,
    revision              INTEGER NOT NULL,
    event_kind            TEXT NOT NULL,
    node_id               TEXT,
    payload_json          TEXT NOT NULL,
    created_at            TEXT NOT NULL,
    PRIMARY KEY(run_id, seq)
);
CREATE INDEX idx_workflow_journal_kind
    ON workflow_journal(event_kind, created_at);
CREATE TABLE workflow_node_states (
    run_id                TEXT NOT NULL,
    node_id               TEXT NOT NULL,
    phase                 TEXT NOT NULL,
    attempt               INTEGER NOT NULL DEFAULT 0,
    lease_holder          TEXT,
    lease_expires_at      TEXT,
    last_reducer_revision INTEGER NOT NULL DEFAULT 0,
    last_event_seq        INTEGER NOT NULL DEFAULT 0,
    last_failure_class    TEXT,
    last_updated_at       TEXT NOT NULL,
    PRIMARY KEY(run_id, node_id)
);
CREATE INDEX idx_workflow_node_states_phase
    ON workflow_node_states(phase, last_updated_at);
CREATE TABLE workflow_run_lease (
    run_id                TEXT PRIMARY KEY,
    lease_holder          TEXT NOT NULL,
    lease_expires_at      TEXT NOT NULL,
    lease_fence           INTEGER NOT NULL DEFAULT 0,
    updated_at            TEXT NOT NULL
);
CREATE TABLE learning_proposals (
    id TEXT PRIMARY KEY,
    workflow_id TEXT NOT NULL,
    proposed_by TEXT NOT NULL,
    proposal_json TEXT NOT NULL,
    status TEXT NOT NULL,
    created_at TEXT NOT NULL,
    applied_at TEXT,
    rejection_reason TEXT
);
CREATE TABLE learning_eval_runs (
    id TEXT PRIMARY KEY,
    proposal_id TEXT NOT NULL,
    pass_rate_pct REAL NOT NULL,
    regression_count INTEGER NOT NULL,
    total_runs INTEGER NOT NULL,
    evidence_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_learning_proposals_status ON learning_proposals(status);
CREATE INDEX idx_learning_proposals_workflow_created ON learning_proposals(workflow_id, created_at);
CREATE INDEX idx_learning_eval_runs_proposal ON learning_eval_runs(proposal_id);
CREATE TABLE workflow_triggers (
    id                   TEXT PRIMARY KEY,
    workflow_id          TEXT NOT NULL,
    kind                 TEXT NOT NULL,
    enabled              INTEGER NOT NULL DEFAULT 0,
    cron_expression      TEXT,
    timezone             TEXT,
    version_pin          TEXT,
    dedupe_key           TEXT,
    overlap_policy       TEXT NOT NULL DEFAULT 'forbid',
    misfire_policy       TEXT NOT NULL DEFAULT 'skip',
    concurrency_cap      INTEGER NOT NULL DEFAULT 1,
    next_fire_at_unix_ms INTEGER,
    revision             INTEGER NOT NULL DEFAULT 0,
    created_at           TEXT NOT NULL,
    updated_at           TEXT NOT NULL
);
CREATE INDEX idx_workflow_triggers_workflow_enabled
    ON workflow_triggers(workflow_id, enabled);
CREATE INDEX idx_workflow_triggers_next_fire
    ON workflow_triggers(enabled, next_fire_at_unix_ms);
CREATE TABLE workflow_trigger_events (
    id             TEXT PRIMARY KEY,
    trigger_id     TEXT,
    source         TEXT NOT NULL,
    event_type     TEXT NOT NULL,
    external_id    TEXT,
    dedupe_key     TEXT NOT NULL,
    content_hash   TEXT NOT NULL,
    trust_json     TEXT NOT NULL,
    data_json      TEXT NOT NULL,
    raw_artifact_id TEXT,
    occurred_at    TEXT NOT NULL,
    received_at    TEXT NOT NULL,
    UNIQUE(source, dedupe_key)
);
CREATE INDEX idx_workflow_trigger_events_trigger_received
    ON workflow_trigger_events(trigger_id, received_at);
CREATE INDEX idx_workflow_trigger_events_received
    ON workflow_trigger_events(received_at);
CREATE TABLE workflow_occurrences (
    id                  TEXT PRIMARY KEY,
    trigger_id          TEXT NOT NULL,
    trigger_event_id    TEXT,
    nominal_at_unix_ms  INTEGER NOT NULL,
    decision            TEXT NOT NULL,
    decision_reason     TEXT NOT NULL,
    selected_version_id TEXT,
    concurrency_key     TEXT,
    dedupe_key          TEXT NOT NULL,
    created_at          TEXT NOT NULL,
    UNIQUE(trigger_id, dedupe_key)
);
CREATE INDEX idx_workflow_occurrences_trigger_nominal
    ON workflow_occurrences(trigger_id, nominal_at_unix_ms);
CREATE INDEX idx_workflow_occurrences_concurrency
    ON workflow_occurrences(concurrency_key, decision);
CREATE TABLE workflow_waits (
    id              TEXT PRIMARY KEY,
    run_id          TEXT NOT NULL,
    node_id         TEXT NOT NULL,
    kind            TEXT NOT NULL,
    state           TEXT NOT NULL DEFAULT 'open',
    correlation_key TEXT NOT NULL DEFAULT '',
    topic           TEXT,
    filter_hash     TEXT,
    wake_at_unix_ms INTEGER,
    deadline_unix_ms INTEGER,
    matched_count   INTEGER NOT NULL DEFAULT 0,
    max_matches     INTEGER NOT NULL DEFAULT 1,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
, filter_expression TEXT);
CREATE INDEX idx_workflow_waits_open_due
    ON workflow_waits(state, wake_at_unix_ms, deadline_unix_ms);
CREATE INDEX idx_workflow_waits_run_node
    ON workflow_waits(run_id, node_id);
CREATE TABLE workflow_approvals (
    id                     TEXT PRIMARY KEY,
    run_id                 TEXT NOT NULL,
    node_id                TEXT NOT NULL,
    version_id             TEXT NOT NULL,
    inputs_hash            TEXT NOT NULL,
    outputs_hash           TEXT NOT NULL,
    artifact_refs_json     TEXT NOT NULL DEFAULT '[]',
    capabilities_json      TEXT NOT NULL,
    effect_request_hash    TEXT NOT NULL,
    expires_at_unix_ms     INTEGER NOT NULL,
    role                   TEXT NOT NULL,
    one_shot               INTEGER NOT NULL DEFAULT 1,
    state                  TEXT NOT NULL DEFAULT 'requested',
    decision_id            TEXT,
    decision_actor         TEXT,
    decision_reason        TEXT,
    decision_signature     TEXT,
    decided_at_unix_ms     INTEGER,
    created_at             TEXT NOT NULL,
    updated_at             TEXT NOT NULL,
    UNIQUE(decision_id)
);
CREATE INDEX idx_workflow_approvals_open_expiry
    ON workflow_approvals(state, expires_at_unix_ms);
CREATE INDEX idx_workflow_approvals_run_node
    ON workflow_approvals(run_id, node_id);
CREATE TABLE workflow_effects (
    id                  TEXT PRIMARY KEY,
    run_id              TEXT NOT NULL,
    node_id             TEXT NOT NULL,
    adapter             TEXT NOT NULL,
    operation           TEXT NOT NULL,
    destination_hash    TEXT NOT NULL,
    payload_hash        TEXT NOT NULL,
    idempotency_key     TEXT NOT NULL,
    state               TEXT NOT NULL DEFAULT 'planned',
    attempt_count       INTEGER NOT NULL DEFAULT 0,
    max_attempts        INTEGER NOT NULL DEFAULT 1,
    receipt_json        TEXT,
    outcome_json        TEXT,
    reconciliation_json TEXT,
    failure_json        TEXT,
    requested_at_unix_ms INTEGER NOT NULL,
    ttl_unix_ms         INTEGER NOT NULL,
    created_at          TEXT NOT NULL,
    updated_at          TEXT NOT NULL, claim_holder TEXT, claim_fence INTEGER NOT NULL DEFAULT 0, claim_expires_at_unix_ms INTEGER,
    UNIQUE(adapter, idempotency_key)
);
CREATE INDEX idx_workflow_effects_state_updated
    ON workflow_effects(state, updated_at);
CREATE INDEX idx_workflow_effects_run_node
    ON workflow_effects(run_id, node_id);
CREATE TABLE workflow_deliveries (
    id                TEXT PRIMARY KEY,
    run_id            TEXT NOT NULL,
    node_id           TEXT,
    effect_id         TEXT,
    delivery_type     TEXT NOT NULL,
    destination_json  TEXT NOT NULL,
    payload_hash      TEXT NOT NULL,
    state             TEXT NOT NULL DEFAULT 'pending',
    attempt_count     INTEGER NOT NULL DEFAULT 0,
    receipt_json      TEXT,
    last_error_json   TEXT,
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL
);
CREATE INDEX idx_workflow_deliveries_run_state
    ON workflow_deliveries(run_id, state);
CREATE INDEX idx_workflow_deliveries_state_available
    ON workflow_deliveries(state, updated_at);
CREATE TABLE workflow_outbox (
    id               TEXT PRIMARY KEY,
    run_id           TEXT NOT NULL,
    kind             TEXT NOT NULL,
    topic            TEXT NOT NULL,
    dedupe_key       TEXT NOT NULL UNIQUE,
    payload_json     TEXT NOT NULL,
    state            TEXT NOT NULL DEFAULT 'pending',
    available_at     TEXT NOT NULL,
    attempt_count    INTEGER NOT NULL DEFAULT 0,
    max_attempts     INTEGER NOT NULL DEFAULT 5,
    last_error_json  TEXT,
    next_attempt_at  TEXT,
    created_at       TEXT NOT NULL,
    updated_at       TEXT NOT NULL
, claim_holder TEXT, claim_fence INTEGER NOT NULL DEFAULT 0, claim_expires_at TEXT);
CREATE INDEX idx_workflow_outbox_state_available
    ON workflow_outbox(state, available_at);
CREATE INDEX idx_workflow_outbox_run_kind
    ON workflow_outbox(run_id, kind);
CREATE TABLE workflow_attention (
    id              TEXT PRIMARY KEY,
    run_id          TEXT,
    node_id         TEXT,
    effect_id       TEXT,
    approval_id     TEXT,
    kind            TEXT NOT NULL,
    state           TEXT NOT NULL DEFAULT 'open',
    severity        TEXT NOT NULL DEFAULT 'warning',
    title           TEXT NOT NULL,
    summary         TEXT NOT NULL,
    deep_link_json  TEXT NOT NULL DEFAULT '{}',
    dedupe_key      TEXT NOT NULL UNIQUE,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);
CREATE INDEX idx_workflow_attention_state_created
    ON workflow_attention(state, created_at);
CREATE INDEX idx_workflow_attention_run_kind_state
    ON workflow_attention(run_id, kind, state);
CREATE TRIGGER workflow_effect_terminal_guard
BEFORE UPDATE OF state ON workflow_effects
WHEN OLD.state IN ('confirmed','cancelled') AND NEW.state <> OLD.state
BEGIN
    SELECT RAISE(ABORT, 'terminal effect state cannot change');
END;
CREATE TRIGGER workflow_approval_decision_once
BEFORE UPDATE OF decision_id ON workflow_approvals
WHEN OLD.decision_id IS NOT NULL AND NEW.decision_id IS NOT OLD.decision_id
BEGIN
    SELECT RAISE(ABORT, 'approval decision is one-shot');
END;
CREATE TABLE workflow_commands (run_id TEXT NOT NULL, command_id TEXT NOT NULL, expected_revision INTEGER NOT NULL, command_kind TEXT NOT NULL, payload_json TEXT NOT NULL, created_at TEXT NOT NULL, outcome_json TEXT NOT NULL DEFAULT '{}', PRIMARY KEY(run_id, command_id));
CREATE TABLE workflow_queue (run_id TEXT NOT NULL, node_id TEXT NOT NULL, available_at TEXT NOT NULL, priority INTEGER NOT NULL DEFAULT 0, claimed_by TEXT, claim_fence INTEGER, PRIMARY KEY(run_id, node_id));
CREATE TABLE workflow_attempts (id TEXT PRIMARY KEY, run_id TEXT NOT NULL, node_id TEXT NOT NULL, attempt INTEGER NOT NULL, lease_fence INTEGER NOT NULL, state TEXT NOT NULL, started_at TEXT NOT NULL, finished_at TEXT, heartbeat_at TEXT, result_json TEXT, failure_json TEXT, lease_holder TEXT, lease_expires_at TEXT);
CREATE TABLE "workflow_attempt_claims" (id TEXT PRIMARY KEY, run_id TEXT NOT NULL, node_id TEXT NOT NULL, attempt_id TEXT NOT NULL, holder TEXT NOT NULL, fence INTEGER NOT NULL, claimed_at TEXT NOT NULL, expires_at TEXT NOT NULL, UNIQUE(run_id, node_id, fence));
CREATE TABLE "workflow_legacy_evidence" (id TEXT PRIMARY KEY, run_id TEXT NOT NULL, node_id TEXT, kind TEXT NOT NULL, content_hash TEXT NOT NULL, artifact_ref TEXT, created_at TEXT NOT NULL);
CREATE INDEX idx_workflow_queue_ready ON workflow_queue(available_at, priority);
CREATE INDEX idx_workflow_claims_lease ON "workflow_attempt_claims"(expires_at);
CREATE UNIQUE INDEX idx_workflow_attempt_generation
    ON workflow_attempts(run_id, node_id, lease_fence);
CREATE INDEX idx_workflow_attempt_live_lease
    ON workflow_attempts(state, lease_expires_at);
CREATE INDEX idx_workflow_queue_claim
    ON workflow_queue(claimed_by, available_at, priority DESC);
CREATE TABLE workflow_claims (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES workflow_runs(id) ON DELETE CASCADE,
    node_id TEXT NOT NULL,
    claim_key TEXT NOT NULL,
    statement TEXT NOT NULL,
    state TEXT NOT NULL,
    statement_hash TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(node_id, claim_key)
);
CREATE TABLE workflow_evidence (
    id TEXT PRIMARY KEY,
    claim_id TEXT NOT NULL REFERENCES workflow_claims(id) ON DELETE CASCADE,
    artifact_ref TEXT,
    evidence_type TEXT NOT NULL,
    source_json TEXT NOT NULL,
    verdict TEXT NOT NULL,
    evidence_hash TEXT NOT NULL,
    reviewer_attempt_id TEXT REFERENCES workflow_attempts(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_workflow_claims_run_state ON workflow_claims(run_id, state);
CREATE INDEX idx_workflow_evidence_claim_verdict ON workflow_evidence(claim_id, verdict);
CREATE TRIGGER workflow_command_run_guard
BEFORE INSERT ON workflow_commands
WHEN NOT EXISTS (SELECT 1 FROM workflow_runs WHERE id=NEW.run_id)
BEGIN SELECT RAISE(ABORT, 'workflow command references unknown run'); END;
CREATE TRIGGER workflow_queue_run_guard
BEFORE INSERT ON workflow_queue
WHEN NOT EXISTS (SELECT 1 FROM workflow_runs WHERE id=NEW.run_id)
BEGIN SELECT RAISE(ABORT, 'workflow queue references unknown run'); END;
CREATE TRIGGER workflow_attempt_run_guard
BEFORE INSERT ON workflow_attempts
WHEN NOT EXISTS (SELECT 1 FROM workflow_runs WHERE id=NEW.run_id)
BEGIN SELECT RAISE(ABORT, 'workflow attempt references unknown run'); END;
CREATE TRIGGER workflow_claim_hash_guard
BEFORE INSERT ON workflow_claims
WHEN NEW.statement_hash NOT GLOB 'sha256:*'
BEGIN SELECT RAISE(ABORT, 'workflow claim requires sha256 statement hash'); END;
CREATE TRIGGER workflow_evidence_hash_guard
BEFORE INSERT ON workflow_evidence
WHEN NEW.evidence_hash NOT GLOB 'sha256:*'
BEGIN SELECT RAISE(ABORT, 'workflow evidence requires sha256 evidence hash'); END;
CREATE TABLE workflow_import_quarantine (
    id TEXT PRIMARY KEY,
    raw_artifact_ref TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    signature_status TEXT NOT NULL,
    manifest_json TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'disabled',
    reviewer TEXT,
    reason TEXT NOT NULL,
    created_at TEXT NOT NULL,
    reviewed_at TEXT
);
CREATE INDEX idx_workflow_import_quarantine_state ON workflow_import_quarantine(state, created_at DESC);
CREATE TABLE workflow_promotion_receipts (
    proposal_id TEXT PRIMARY KEY,
    approver TEXT NOT NULL,
    benchmark_id TEXT NOT NULL,
    activation_id TEXT NOT NULL,
    rollback_id TEXT NOT NULL,
    monitoring_id TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'active',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE workflow_monitoring_receipts (
    id TEXT PRIMARY KEY,
    proposal_id TEXT NOT NULL,
    monitoring_id TEXT NOT NULL,
    passed INTEGER NOT NULL,
    reason TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_workflow_monitoring_proposal ON workflow_monitoring_receipts(proposal_id, created_at DESC);
CREATE TABLE workflow_trigger_raw_artifacts (
    id TEXT PRIMARY KEY,
    content_hash TEXT NOT NULL CHECK (content_hash GLOB 'sha256:*'),
    source TEXT NOT NULL,
    provenance_json TEXT NOT NULL,
    trust_json TEXT NOT NULL,
    storage_uri TEXT NOT NULL,
    metadata_json TEXT NOT NULL,
    byte_length INTEGER NOT NULL CHECK (byte_length >= 0),
    created_at TEXT NOT NULL
);
CREATE INDEX idx_workflow_trigger_raw_artifacts_hash
    ON workflow_trigger_raw_artifacts(content_hash);
CREATE TABLE workflow_trigger_admissions (
    trigger_event_id TEXT PRIMARY KEY
        REFERENCES workflow_trigger_events(id) ON DELETE CASCADE,
    occurrence_id TEXT NOT NULL UNIQUE
        REFERENCES workflow_occurrences(id) ON DELETE CASCADE,
    run_id TEXT UNIQUE
        REFERENCES workflow_runs(id) ON DELETE SET NULL,
    raw_artifact_id TEXT NOT NULL
        REFERENCES workflow_trigger_raw_artifacts(id),
    content_hash TEXT NOT NULL CHECK (content_hash GLOB 'sha256:*'),
    hmac_key_id TEXT NOT NULL,
    signature_hash TEXT NOT NULL CHECK (signature_hash GLOB 'sha256:*'),
    admitted_at TEXT NOT NULL
);
CREATE INDEX idx_workflow_trigger_admissions_run
    ON workflow_trigger_admissions(run_id);
CREATE TRIGGER workflow_trigger_events_raw_artifact_insert_guard
BEFORE INSERT ON workflow_trigger_events
WHEN NEW.raw_artifact_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM workflow_trigger_raw_artifacts a
    WHERE a.id = NEW.raw_artifact_id
 )
BEGIN
    SELECT RAISE(ABORT, 'workflow trigger event raw artifact missing');
END;
CREATE TRIGGER workflow_trigger_events_raw_artifact_update_guard
BEFORE UPDATE OF raw_artifact_id ON workflow_trigger_events
WHEN NEW.raw_artifact_id IS NOT NULL
 AND NOT EXISTS (
    SELECT 1 FROM workflow_trigger_raw_artifacts a
    WHERE a.id = NEW.raw_artifact_id
 )
BEGIN
    SELECT RAISE(ABORT, 'workflow trigger event raw artifact missing');
END;
CREATE INDEX idx_workflow_effects_claim
    ON workflow_effects(state, claim_expires_at_unix_ms, claim_fence);
CREATE INDEX idx_workflow_outbox_claim
    ON workflow_outbox(state, available_at, claim_expires_at, claim_fence);
CREATE TABLE direct_inference_connections (
 id TEXT PRIMARY KEY, name TEXT NOT NULL, protocol TEXT NOT NULL CHECK(protocol IN ('openai_compatible','anthropic_compatible')),
 base_url TEXT NOT NULL, auth_kind TEXT NOT NULL, auth_header_name TEXT,
 public_headers_json TEXT NOT NULL, manual_models_json TEXT NOT NULL, trust_private_network INTEGER NOT NULL,
 credential_configured INTEGER NOT NULL, credential_revision INTEGER NOT NULL, configuration_revision INTEGER NOT NULL,
 created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE inference_route_attestations (
 id TEXT PRIMARY KEY, authority TEXT NOT NULL, connection_id TEXT NOT NULL, protocol TEXT NOT NULL, model_id TEXT NOT NULL,
 route_policy_id TEXT, selection_fingerprint TEXT NOT NULL UNIQUE, catalog_entry_hash TEXT NOT NULL,
 security_policy_hash TEXT NOT NULL, tool_schema_hash TEXT NOT NULL, configuration_revision INTEGER NOT NULL,
 credential_revision INTEGER NOT NULL, status TEXT NOT NULL, verified_at TEXT NOT NULL
);
CREATE TABLE inference_runtime_bindings (
 id TEXT PRIMARY KEY, session_id TEXT NOT NULL, agent_id TEXT NOT NULL, parent_agent_id TEXT,
 authority TEXT NOT NULL, connection_id TEXT NOT NULL, protocol TEXT NOT NULL, model_id TEXT NOT NULL,
 route_policy_id TEXT, selection_fingerprint TEXT NOT NULL, attestation_id TEXT NOT NULL, status TEXT NOT NULL,
 created_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE(session_id, agent_id)
);
CREATE INDEX idx_inference_attestations_connection_status ON inference_route_attestations(connection_id, status);
CREATE INDEX idx_inference_bindings_session_status ON inference_runtime_bindings(session_id, status);
CREATE TABLE machine_request_idempotency (
    session_id       TEXT NOT NULL,
    operation        TEXT NOT NULL,
    idempotency_key  TEXT NOT NULL,
    request_digest   TEXT NOT NULL,
    correlation_id   TEXT NOT NULL,
    effect_state     TEXT NOT NULL,
    response_json    TEXT,
    created_at       TEXT NOT NULL,
    updated_at       TEXT NOT NULL, admission_seq INTEGER,
    PRIMARY KEY (session_id, operation, idempotency_key)
);
CREATE INDEX idx_machine_request_correlation
    ON machine_request_idempotency(correlation_id);
CREATE TABLE handoff_sessions (
    session_id          TEXT PRIMARY KEY,
    controller_epoch    INTEGER NOT NULL,
    source_target       TEXT NOT NULL,
    destination_target  TEXT NOT NULL,
    phase               TEXT NOT NULL,
    replay_cursor       INTEGER,
    terminal_detail     TEXT,
    created_at          TEXT NOT NULL,
    updated_at          TEXT NOT NULL,
    CHECK (phase IN ('quiescing', 'source_quiesced', 'resumed', 'completed', 'cancelled', 'failed')),
    CHECK (source_target <> destination_target)
);
CREATE INDEX idx_handoff_sessions_phase
    ON handoff_sessions(phase, updated_at);
CREATE TABLE handoff_journal (
    session_id          TEXT NOT NULL,
    controller_epoch    INTEGER NOT NULL,
    sequence            INTEGER NOT NULL,
    phase               TEXT NOT NULL,
    replay_cursor       INTEGER,
    detail              TEXT,
    recorded_at         TEXT NOT NULL,
    PRIMARY KEY(session_id, sequence)
);
CREATE INDEX idx_handoff_journal_epoch
    ON handoff_journal(session_id, controller_epoch, sequence);
CREATE TABLE handoff_gap_messages (
    session_id       TEXT NOT NULL,
    controller_epoch INTEGER NOT NULL,
    message_key      TEXT NOT NULL,
    payload_json     TEXT NOT NULL,
    delivered_at     TEXT,
    created_at       TEXT NOT NULL,
    PRIMARY KEY(session_id, controller_epoch, message_key)
);
CREATE INDEX idx_handoff_gap_messages_pending
    ON handoff_gap_messages(session_id, controller_epoch, delivered_at);
CREATE TABLE adapt_guidance_records (
    guidance_id TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    subject     TEXT NOT NULL,
    content     TEXT NOT NULL,
    digest      TEXT NOT NULL
);
CREATE INDEX idx_adapt_guidance_records_kind
    ON adapt_guidance_records(kind, guidance_id);
CREATE TABLE adapt_application_receipts (
    receipt_id  TEXT PRIMARY KEY,
    proposal_id TEXT NOT NULL,
    surface     TEXT NOT NULL,
    subject     TEXT NOT NULL,
    receipt_json TEXT NOT NULL,
    created_at  TEXT NOT NULL
);
CREATE INDEX idx_adapt_application_receipts_proposal
    ON adapt_application_receipts(proposal_id, created_at);
CREATE TABLE events_quarantine (
    session_id     TEXT NOT NULL,
    seq            INTEGER NOT NULL,
    kind           TEXT NOT NULL,
    payload_json   TEXT NOT NULL,
    created_at     TEXT NOT NULL,
    reason         TEXT NOT NULL,
    quarantined_at TEXT NOT NULL,
    PRIMARY KEY (session_id, seq)
);
CREATE INDEX idx_events_quarantine_session
    ON events_quarantine(session_id, seq);
CREATE TABLE compaction_decision_consumptions (
    decision_identity TEXT NOT NULL,
    restart_epoch     INTEGER NOT NULL,
    archive_id        TEXT NOT NULL,
    consumed_at       TEXT NOT NULL,
    PRIMARY KEY (decision_identity, restart_epoch)
);
CREATE INDEX idx_compaction_decision_consumptions_archive
    ON compaction_decision_consumptions(archive_id);
CREATE TABLE membrane_transcript_cursors (
    session_id       TEXT PRIMARY KEY,
    last_stream_seq  INTEGER NOT NULL,
    last_source_seq  INTEGER NOT NULL,
    updated_at       TEXT NOT NULL
);
CREATE TABLE adapt_observation_cursors (
    session_id           TEXT NOT NULL,
    task_id              TEXT NOT NULL,
    last_input_sequence  INTEGER NOT NULL,
    last_source_seq      INTEGER NOT NULL,
    provider             TEXT,
    model                TEXT,
    updated_at           TEXT NOT NULL,
    PRIMARY KEY (session_id, task_id)
);
CREATE TABLE observation_ledger (
             id INTEGER PRIMARY KEY CHECK (id = 1),
             snapshot BLOB NOT NULL
         );
CREATE TRIGGER events_ai_fts
AFTER INSERT ON events
BEGIN
    INSERT INTO events_fts(rowid, session_id, kind, payload)
    SELECT new.rowid, new.session_id, new.kind,
           CASE new.kind
               WHEN 'userMessageSubmitted' THEN json_extract(new.payload_json, '$.text')
               ELSE json_extract(new.payload_json, '$.message.content')
           END
     WHERE new.kind IN ('userMessageSubmitted', 'assistantMessageCompleted')
       AND json_valid(new.payload_json);
END;
CREATE TRIGGER events_au_fts
AFTER UPDATE ON events
BEGIN
    DELETE FROM events_fts WHERE rowid = old.rowid;
    INSERT INTO events_fts(rowid, session_id, kind, payload)
    SELECT new.rowid, new.session_id, new.kind,
           CASE new.kind
               WHEN 'userMessageSubmitted' THEN json_extract(new.payload_json, '$.text')
               ELSE json_extract(new.payload_json, '$.message.content')
           END
     WHERE new.kind IN ('userMessageSubmitted', 'assistantMessageCompleted')
       AND json_valid(new.payload_json);
END;
CREATE TRIGGER events_ad_fts
AFTER DELETE ON events
BEGIN
    DELETE FROM events_fts WHERE rowid = old.rowid;
END;
CREATE TABLE effect_receipts (
    session_id      TEXT NOT NULL,
    id              INTEGER NOT NULL,
    paths_json      TEXT NOT NULL,
    summary         TEXT NOT NULL,
    result_kind     TEXT NOT NULL,
    result_error    TEXT,
    recorded_at_ns  TEXT NOT NULL,
    PRIMARY KEY (session_id, id)
);
