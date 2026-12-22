//! Database compaction commands. Explicit user action only: nothing here runs
//! at startup or on a schedule. The work lives in the engine facade
//! (`engine_api::maintenance`); see the engine's `db_compaction` for the mechanism,
//! the refusal rules and the lock order.
use tauri::State;

/// Whether compaction would run now, and if not why not.
#[tauri::command]
pub async fn compaction_status(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "maintenance.compaction_status",
        serde_json::json!({}),
    )
    .await
}

/// Compact the database file. Holds the writer for the duration (minutes on a
/// multi-GB mailbox), so the UI should show a modal "working" state. The engine
/// starts the full-text rebuild when VACUUM renumbered message rowids.
#[tauri::command]
pub async fn compact_database(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "maintenance.compact_database",
        serde_json::json!({}),
    )
    .await
}
