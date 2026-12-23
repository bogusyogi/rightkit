use super::*;

mod send_req;
pub use send_req::SendReq;

// Attachments, inline images, message source and the remote-image fetch. Since engine-split Move 8
// every command that needs the database or Google credentials forwards to the engine
// (`mail.list_attachments`, `mail.inline_images`, `mail.download_attachment`,
// `mail.preview_attachment`, `mail.save_attachment_to_drive`, `mail.get_raw_message`,
// `mail.download_eml` in `engine_api/attachments.rs`). The image cache behind the
// `image-scheme://` protocol is the shell's (it keeps an in-memory index that is not coherent
// across processes), so the two image commands cache here and ask the engine only for the
// tracker setting and the raw inline images.

/// Send a message. ONLY ever called from an explicit Send click. Routes through
/// the mutation guard (ReversibleMutation — Gmail offers undo-send) + a durable
/// outbox row (idempotency key) so a failed send is tracked, not lost. The audit
/// detail is body-free (safety rail #10); the API error is kept in the local
/// outbox row only.
#[tauri::command]
pub async fn send_email(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    req: SendReq,
    local_draft_id: Option<String>,
    gmail_draft_id: Option<String>,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "drafts.send_email",
        serde_json::json!({
            "req": req,
            "local_draft_id": local_draft_id,
            "gmail_draft_id": gmail_draft_id,
        }),
    )
    .await
    .map(|_| ())
}

// ===== Backlog features (attachments, drafts, relabel, signature, block, workspace write) =====

/// Attachments present in a message (filename + id + size) for the reader strip.
#[tauri::command]
pub async fn list_attachments(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    message_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.list_attachments",
        serde_json::json!({ "account_id": account_id, "message_id": message_id }),
    )
    .await
}

/// An inline (cid:) image routed through the image-scheme:// cache instead of a
/// base64 data: URL. `hash` is the cache key for the protocol; `data_b64` is a
/// fallback (only set when the image couldn't be cached/normalized).
#[derive(serde::Serialize)]
pub struct InlineImageRef {
    pub cid: String,
    pub mime_type: String,
    pub hash: String,
    pub data_b64: String,
}

/// Inline images for a message, cached for the image-scheme:// protocol so they
/// don't cross IPC as base64 (M10). Falls back to base64 per-image if caching
/// fails (e.g. an undecodable format), so the reader always has something. The engine hands
/// over the raw images; the shell caches them, because the protocol reads this process's cache.
#[tauri::command]
pub async fn inline_image_refs(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    message_id: String,
    // The images as they are, uncached: a reopened draft has to send them again.
    raw_data: Option<bool>,
) -> Result<Vec<InlineImageRef>, String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let raw = rightkit_mail_engine::engine::forward(
        &engine,
        "mail.inline_images",
        serde_json::json!({ "account_id": account_id, "message_id": message_id }),
    )
    .await?;
    let imgs: Vec<rightkit_google_apis::attachments::InlineImage> =
        serde_json::from_value(raw).map_err(|e| format!("inline_image_refs: {e}"))?;
    if raw_data == Some(true) {
        return Ok(imgs
            .into_iter()
            .map(|im| InlineImageRef {
                cid: im.cid,
                mime_type: im.mime_type,
                hash: String::new(),
                data_b64: im.data_b64,
            })
            .collect());
    }
    // base64 decode + image normalize + disk cache is CPU/IO heavy: keep it
    // off the async workers.
    run_blocking("inline_image_refs", move || {
        imgs.into_iter()
            .map(|im| {
                let key = format!("{message_id}:{}", im.cid);
                let cached = STANDARD
                    .decode(im.data_b64.as_bytes())
                    .ok()
                    .and_then(|bytes| {
                        rightkit_mail_engine::images::cache_inline_image(&key, &bytes).ok()
                    });
                match cached {
                    Some(hash) => InlineImageRef {
                        cid: im.cid,
                        mime_type: "image/png".into(),
                        hash,
                        data_b64: String::new(),
                    },
                    None => InlineImageRef {
                        cid: im.cid,
                        mime_type: im.mime_type,
                        hash: String::new(),
                        data_b64: im.data_b64,
                    },
                }
            })
            .collect()
    })
    .await
}

/// A remote image fetched (and disk-cached) for the reader, served from the
/// cache by `hash` so it never re-downloads.
#[derive(serde::Serialize)]
pub struct RemoteImage {
    pub mime_type: String,
    /// Cache key (URL SHA-256, or the shared tracker-placeholder hash when
    /// `blocked` is true). The reader loads the bytes via the
    /// `image-scheme://localhost/<hash>` protocol — no base64 over IPC.
    pub hash: String,
    /// True when the URL's host matched the tracker blocklist and the fetch
    /// was short-circuited to the placeholder (no network call was made).
    pub blocked: bool,
}

/// Fetch, normalize (re-encode to PNG) + disk-cache a remote image URL (reader
/// "Images" consent only). No account/creds needed — a plain public fetch routed
/// through Rust so the renderer never hits the network. Returns the cache hash;
/// the webview then loads `image-scheme://localhost/<hash>` (no IPC byte copy).
/// Known tracker hosts are short-circuited to a placeholder before any network
/// call when Settings → Privacy → "Block known email trackers" is on (default).
/// The setting is the engine's; the fetch and the cache are the shell's.
#[tauri::command]
pub async fn fetch_remote_image(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    url: String,
) -> Result<RemoteImage, String> {
    let block_trackers = rightkit_mail_engine::engine::forward(
        &engine,
        "settings.get_block_trackers",
        serde_json::json!({}),
    )
    .await?
    .as_bool()
    .ok_or_else(|| "block trackers: unexpected reply".to_string())?;
    let outcome = rightkit_mail_engine::images::fetch_remote_image(&url, block_trackers).await?;
    Ok(RemoteImage {
        mime_type: outcome.mime_type,
        hash: outcome.hash,
        blocked: outcome.blocked,
    })
}

/// Download an attachment to the user's Downloads folder; returns the saved path.
#[tauri::command]
pub async fn download_attachment(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    message_id: String,
    attachment_id: String,
    filename: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.download_attachment",
        serde_json::json!({ "account_id": account_id, "message_id": message_id, "attachment_id": attachment_id, "filename": filename }),
    )
    .await
}

/// Fetch an attachment for in-app preview without saving it to disk. ReadOnly. Capped at what one
/// frame can carry (`engine_api::attachments`); a larger file is downloaded instead.
#[tauri::command]
pub async fn preview_attachment(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    message_id: String,
    attachment_id: String,
    filename: String,
    mime_type: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.preview_attachment",
        serde_json::json!({ "account_id": account_id, "message_id": message_id, "attachment_id": attachment_id, "filename": filename, "mime_type": mime_type }),
    )
    .await
}

/// Save a Gmail attachment directly into Google Drive root (or a future chosen
/// folder). SafeMutation: the created Drive file can be trashed.
#[tauri::command]
pub async fn save_attachment_to_drive(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    message_id: String,
    attachment_id: String,
    filename: String,
    mime_type: String,
    parent_id: Option<String>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.save_attachment_to_drive",
        serde_json::json!({ "account_id": account_id, "message_id": message_id, "attachment_id": attachment_id, "filename": filename, "mime_type": mime_type, "parent_id": parent_id }),
    )
    .await
}

// Judged by text: resolving a share contacts its server with the user's login, so a network or
// device path is resolved only when it is written below a Downloads folder that is itself there.
fn may_resolve(downloads: &std::path::Path, path: &str) -> bool {
    // ASCII case only: wider folding could equate two different server names.
    let plain = |raw: &str| {
        let exact = raw.starts_with(r"\\?\");
        let raw = raw.replace('/', r"\").to_ascii_lowercase();
        match raw.strip_prefix(r"\\?\") {
            Some(rest) => match rest.strip_prefix(r"unc\") {
                Some(share) => format!(r"\\{share}"),
                // Only the exact long form: Windows would resolve a `..` in `//?/C:/../UNC/server`.
                None if exact && rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
                None => raw,
            },
            None => raw,
        }
    };
    let path = plain(path);
    if !path.starts_with(r"\\") && !path.starts_with(r"\??") {
        return true;
    }
    let climbs = |name: &str| name.starts_with("..") && name.trim_matches(['.', ' ']).is_empty();
    !path.split('\\').any(climbs)
        && downloads.to_str().is_some_and(|dir| {
            let dir = plain(dir);
            path.strip_prefix(dir.trim_end_matches('\\'))
                .is_some_and(|below| below.starts_with('\\'))
        })
}

/// Best-effort Windows Defender scan of a downloaded file. Returns a short
/// verdict — "clean" | "threat" | "unavailable" — and never blocks the download.
#[tauri::command]
pub async fn scan_file(path: String) -> String {
    // Spawns MpCmdRun.exe and waits: must never run on the command thread. A
    // join failure degrades to "unavailable" (the scan never blocks a download).
    run_blocking("scan_file", move || -> String {
        use rightkit_fs::malware_scan::{scan_file_with_timeout, ScanVerdict};
        // The renderer may only have a saved download scanned, never an arbitrary path.
        let saved = rightkit_mail_engine::downloads_dir().is_ok_and(|dir| {
            may_resolve(&dir, &path) && rightkit_fs::is_within(&dir, path.as_ref())
        });
        if !saved {
            return "unavailable".into();
        }
        match scan_file_with_timeout(path.as_ref(), None) {
            ScanVerdict::Clean => "clean",
            ScanVerdict::Threat => "threat",
            _ => "unavailable",
        }
        .into()
    })
    .await
    .unwrap_or_else(|_| "unavailable".into())
}

/// Delete the cached attachments and images; returns how many attachment entries were removed.
/// The engine owns the attachment cache's index, so it does that removal. The reader's copies of
/// inline images are in this process's image cache, which is cleared here.
#[tauri::command]
pub async fn clear_attachment_cache(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    let removed = rightkit_mail_engine::engine::forward(
        &engine,
        "mail.clear_attachment_cache",
        serde_json::json!({}),
    )
    .await?;
    run_blocking(
        "clear_attachment_cache",
        rightkit_mail_engine::images::clear_cache,
    )
    .await??;
    Ok(removed)
}

/// The full RFC 822 source of a message ("Show original"), decoded to text.
/// ReadOnly.
#[tauri::command]
pub async fn get_raw_message(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    message_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.get_raw_message",
        serde_json::json!({ "account_id": account_id, "message_id": message_id }),
    )
    .await
}

/// Download a message as a `.eml` file to the user's Downloads folder; returns
/// the saved path. ReadOnly remote (a plain fetch + local file write).
#[tauri::command]
pub async fn download_eml(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    message_id: String,
    filename: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.download_eml",
        serde_json::json!({ "account_id": account_id, "message_id": message_id, "filename": filename }),
    )
    .await
}

/// Save text the UI built (the contacts export) to the Downloads folder; returns the saved path.
#[tauri::command]
pub async fn save_text_download(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    filename: String,
    text: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.save_text_download",
        serde_json::json!({ "filename": filename, "text": text }),
    )
    .await
}

// save_draft / find_draft_id moved to drafts_commands.rs (module size cap).

#[cfg(test)]
mod scan_path_tests {
    use super::may_resolve;
    use std::path::Path;

    #[test]
    fn a_network_path_is_refused_by_its_text() {
        let downloads = Path::new(r"C:\Users\me\Downloads");
        for raw in [
            r"\\server\share\a.pdf",
            "//server/share/a.pdf",
            r"\/server\share\a.pdf",
            r"/\server\share\a.pdf",
            r"\\?\UNC\server\share\a.pdf",
            "//?/C:/../UNC/server/share/a.pdf",
            r"\??\UNC\server\share\a.pdf",
            r"\\.\C:\Users\me\Downloads\a.pdf",
        ] {
            assert!(!may_resolve(downloads, raw), "{raw}");
        }
    }

    #[test]
    fn a_local_path_is_left_to_the_containment_check() {
        let downloads = Path::new(r"C:\Users\me\Downloads");
        for raw in [
            r"C:\Users\me\Downloads\a.pdf",
            r"\\?\C:\Users\me\Downloads\a.pdf",
            "/Users/me/Downloads/a.pdf",
        ] {
            assert!(may_resolve(downloads, raw), "{raw}");
        }
    }

    #[test]
    fn downloads_on_a_share_passes_only_what_is_written_below_it() {
        let downloads = Path::new(r"\\Server\Home\me\Downloads");
        for raw in [
            r"\\server\home\me\downloads\a.pdf",
            "//Server/Home/me/Downloads/sub/a.pdf",
            r"\\?\UNC\Server\Home\me\Downloads\a.pdf",
        ] {
            assert!(may_resolve(downloads, raw), "{raw}");
        }
        for raw in [
            r"\\Server\Home\me\Downloads\..\a.pdf",
            r"\\Server\Home\me\Downloads2\a.pdf",
            r"\\other\Home\me\Downloads\a.pdf",
        ] {
            assert!(!may_resolve(downloads, raw), "{raw}");
        }
    }
}
