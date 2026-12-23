//! #251: playlist and channel downloads. The engine enumerates the playlist
//! with yt-dlp and queues one child job per video with the parent's media
//! spec; this command only forwards the request through the queue facade and
//! returns the engine's response (the children arrive as ordinary job events).

use crate::queue::Queue;
use rightkit_ingest_protocol::{MediaSpec, PlaylistResponse};

/// Normalise the pasted playlist URL before it reaches the engine. An empty
/// value is refused here so the UI does not spend an enumeration round trip.
pub(crate) fn normalise_playlist_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(format!(
            "[playlist_unsupported] {}",
            crate::text().add.paste_playlist_link
        ));
    }
    Ok(trimmed.to_string())
}

#[tauri::command]
pub async fn submit_playlist(
    url: String,
    limit: Option<u32>,
    media: Option<MediaSpec>,
    queue: tauri::State<'_, Queue>,
) -> Result<PlaylistResponse, String> {
    let url = normalise_playlist_url(&url)?;
    crate::commands::run_blocking(&queue, move |queue| {
        queue.submit_playlist(url, limit, media)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::normalise_playlist_url;

    #[test]
    fn playlist_url_is_trimmed() {
        assert_eq!(
            normalise_playlist_url("  https://www.youtube.com/@someone \n").unwrap(),
            "https://www.youtube.com/@someone"
        );
    }

    #[test]
    fn empty_playlist_url_is_refused_with_code() {
        let err = normalise_playlist_url("   ").unwrap_err();
        assert!(err.starts_with("[playlist_unsupported]"), "{err}");
    }
}
