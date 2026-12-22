//! The Settings database panel and the writer-busy probe. Both forward to the engine since
//! Move 8 (`db.health`, `db.writer_busy` in `engine_api/status.rs`): they read the state of the
//! database, which the core owns in process mode.
use tauri::State;

/// Never waits on the WRITER mutex; see `engine_api::status`. The shape is
/// `{ ok, encrypted, db_path, tables, account_count, error }`.
#[tauri::command]
pub async fn db_health(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(&engine, "db.health", serde_json::json!({})).await
}

/// L13: cheap, immediate probe for "is the writer connection busy right now" (a `try_lock` in
/// the engine, no waiting). Used by the frontend's debounced sync-complete refresh
/// (`useAppDataEffects`) to defer one extra debounce cycle instead of firing a refresh straight
/// into a held writer lock. True when the writer is held elsewhere or the DB isn't open.
#[tauri::command]
pub async fn writer_busy(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<bool, String> {
    let busy =
        rightkit_mail_engine::engine::forward(&engine, "db.writer_busy", serde_json::json!({}))
            .await?;
    Ok(busy.as_bool().unwrap_or(true))
}
