//! Held work (`engine_api::held`): list it, send one item again, discard one.
use serde_json::json;
use tauri::State;

use rightkit_mail_engine::engine::{forward, Engine};

#[tauri::command]
pub async fn held_work_list(engine: State<'_, Engine>) -> Result<serde_json::Value, String> {
    forward(&engine, "held.list", json!({})).await
}

#[tauri::command]
pub async fn held_work_send_again(
    engine: State<'_, Engine>,
    kind: String,
    id: String,
) -> Result<(), String> {
    forward(
        &engine,
        "held.send_again",
        json!({ "kind": kind, "id": id }),
    )
    .await
    .map(|_| ())
}

#[tauri::command]
pub async fn held_work_discard(
    engine: State<'_, Engine>,
    kind: String,
    id: String,
) -> Result<(), String> {
    forward(&engine, "held.discard", json!({ "kind": kind, "id": id }))
        .await
        .map(|_| ())
}
