//! The quit hand-off between the shell's quit gate and the engine.

use rightkit_mail_engine::engine::{forward, Engine};

#[tauri::command]
pub async fn finish_quit(
    app: tauri::AppHandle,
    engine: tauri::State<'_, Engine>,
) -> Result<(), String> {
    // The shell's quit gate emitted `rightkit-shell://quit-requested` and the renderer has
    // drained its undo-send timers. The outbox and the database are the engine's, so the drain and
    // the quit checkpoint are an engine call, and the engine is then asked to exit and waited for
    // (`shutdown` stops supervising first, so the exit is not read as a crash). Quit regardless
    // of how either step ends; the shell's `quit` marks the app exiting so the exit it raises
    // does not start another drain.
    if let Err(e) = forward(&engine, "ui.prepare_quit", serde_json::json!({})).await {
        rightkit_mail_engine::write_perf_diag(&format!("quit: the engine did not prepare: {e}"));
    }
    if let Err(e) =
        rightkit_mail_engine::run_blocking("finish_quit", rightkit_mail_engine::ipc::shutdown).await
    {
        rightkit_mail_engine::write_perf_diag(&format!("quit: the engine was not shut down: {e}"));
    }
    rightkit_tauri_shell::lifecycle::quit(&app);
    Ok(())
}
