//! #248: "Save images" for a signed-in profile URL. The engine lists the
//! profile and queues one images job per post; this command only forwards the
//! request through the queue facade and returns the engine's response.

use crate::queue::{engine_error_text, Queue};
use rightkit_ingest_protocol::{EngineError, ProfileImagesResponse};

/// Error text for a failed profile batch. A `needs_auth` error keeps its
/// platform (`details.platform`, e.g. "Instagram") so the UI can offer the
/// existing sign-in prompt: `[needs_auth] Instagram`.
pub(crate) fn profile_error_text(error: &EngineError) -> String {
    if error.code == "needs_auth" {
        let platform = error
            .details
            .as_ref()
            .and_then(|d| d.get("platform"))
            .and_then(|p| p.as_str())
            .unwrap_or("")
            .trim();
        return format!("[needs_auth] {platform}");
    }
    engine_error_text(error)
}

/// Normalise the pasted profile URL before it reaches the engine. An empty
/// value is refused here so the UI does not spend a listing round trip.
pub(crate) fn normalise_profile_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("[profile_unsupported] paste a profile link".to_string());
    }
    Ok(trimmed.to_string())
}

#[tauri::command]
pub async fn submit_profile_images(
    url: String,
    limit: Option<u32>,
    queue: tauri::State<'_, Queue>,
) -> Result<ProfileImagesResponse, String> {
    let url = normalise_profile_url(&url)?;
    crate::commands::run_blocking(&queue, move |queue| queue.submit_profile_images(url, limit))
        .await
}
