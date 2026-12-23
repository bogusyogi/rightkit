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
        return Err(format!(
            "[profile_unsupported] {}",
            crate::text().add.paste_profile_link
        ));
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

#[cfg(test)]
mod tests {
    use super::normalise_profile_url;

    #[test]
    fn profile_url_is_trimmed() {
        assert_eq!(
            normalise_profile_url("  https://www.instagram.com/someone/ \n").unwrap(),
            "https://www.instagram.com/someone/"
        );
    }

    #[test]
    fn needs_auth_keeps_platform_for_sign_in_prompt() {
        use rightkit_ingest_protocol::EngineError;
        let mut err = EngineError::new("needs_auth", "sign in first");
        err.details = Some(serde_json::json!({"platform": "Instagram"}));
        assert_eq!(super::profile_error_text(&err), "[needs_auth] Instagram");
    }

    #[test]
    fn other_profile_errors_keep_code_and_message() {
        use rightkit_ingest_protocol::EngineError;
        let busy = EngineError::new("profile_busy", "a listing is running");
        assert_eq!(
            super::profile_error_text(&busy),
            "[profile_busy] a listing is running"
        );
    }

    #[test]
    fn empty_profile_url_is_refused_with_code() {
        let err = normalise_profile_url("   ").unwrap_err();
        assert!(err.starts_with("[profile_unsupported]"), "{err}");
    }
}
