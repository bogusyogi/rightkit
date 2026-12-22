//! Local semantic search command surface (C5). Every command here is
//! Pro-gated through `pro_gate::is_pro` — a pure entitlement
//! check, no new licensing plumbing. Free tier: the indexer never runs, the
//! hybrid query path is never invoked, and these commands report the
//! upsell state so the UI can render "Pro" without a second round-trip.
use tauri::State;

#[tauri::command]
pub async fn semantic_status(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "maintenance.semantic_status",
        serde_json::json!({}),
    )
    .await
}

/// Turn semantic search on/off and persist the choice in the settings table
/// (`semantic_enabled`, the flag every semantic path reads). Refuses to enable
/// without Pro; turning it off always works. The indexer/query path both
/// separately re-check `pro_gate::is_pro` too (belt-and-suspenders: a licence
/// lapsing mid-session must not leave a stale "enabled=1" setting doing
/// background CPU work for a free user). Enabling starts the index job.
#[tauri::command]
pub async fn set_semantic_enabled(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    enabled: bool,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "maintenance.set_semantic_enabled",
        serde_json::json!({ "enabled": enabled }),
    )
    .await?;
    // The engine starts the index job itself (in the core process in process mode).
    Ok(())
}

/// Per-account indexing progress for the coverage-banner-style UI (mirrors
/// `archive_progress`'s shape).
#[tauri::command]
pub async fn semantic_index_progress(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "maintenance.semantic_index_progress",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}

/// Force a full reindex for an account (Settings -> "Semantic search" ->
/// re-index button). Clears vectors + progress; the background job (wired
/// into the sync service) picks the account back up on its next pass.
#[tauri::command]
pub async fn reindex_semantic(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "maintenance.reindex_semantic",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
    .map(|_| ())
}

/// The hybrid semantic search command. Takes a plain natural-language query
/// (not the Gmail-operator syntax `search_threads` handles) and returns
/// `ThreadRow`s ranked by meaning. Free tier / disabled -> empty result
/// (never a confusing partial answer) so the UI can show the Pro upsell
/// instead of stale results.
#[tauri::command]
pub async fn semantic_search(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    query: String,
    account_id: Option<String>,
    label: Option<String>,
    category: Option<String>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "maintenance.semantic_search",
        serde_json::json!({
            "query": query, "account_id": account_id, "label": label, "category": category
        }),
    )
    .await
}

/// Model + ONNX Runtime availability for the Settings panel. `reason` is
/// empty when search can run, else the FAIL-LOUD cause (missing model,
/// runtime not available yet, ...).
#[tauri::command]
pub async fn semantic_model_status(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "maintenance.semantic_model_status",
        serde_json::json!({}),
    )
    .await
}

/// Install (or resume) the semantic model through the engine (rightkit-models,
/// per-user store). The engine publishes `semantic-model-install-progress`
/// events (`InstallProgress`: phase/done/total/file) and returns the final
/// status; the index job restarts afterwards.
#[tauri::command]
pub async fn install_semantic_model(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    let status = rightkit_mail_engine::engine::forward(
        &engine,
        "maintenance.install_semantic_model",
        serde_json::json!({}),
    )
    .await?;
    // The engine restarts the index job after an install (it ended while the model was missing).
    Ok(status)
}

/// Engine status of the background semantic index job for the Settings panel.
#[tauri::command]
pub async fn semantic_index_status(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "maintenance.semantic_index_status",
        serde_json::json!({}),
    )
    .await
}
