use super::*;
use rightkit_child_process::reveal::{self, PathScope};
use rightkit_fs::canonicalize_plain;
use rightkit_tauri_shell::opener::{open_checked, SystemOpener};

pub(super) fn transcript_row(id: &str, queue: &Queue) -> Result<HistoryRow, String> {
    queue.get_transcript_row(id.to_string())
}

pub(super) fn record_txt_path(id: &str, queue: &Queue) -> Result<String, String> {
    transcript_row(id, queue)?
        .txt_path
        .ok_or_else(|| "no transcript file on record".to_string())
}

pub(super) fn record_media_path(id: &str, queue: &Queue) -> Result<String, String> {
    transcript_row(id, queue)?
        .media_path
        .ok_or_else(|| "no downloaded media file on record".to_string())
}

/// Canonical path with the Windows verbatim prefix dropped (`rightkit-fs`), so
/// shell commands and error text never see `\\?\C:\...`.
pub(super) fn canonical_transcript_path(path: &str) -> Result<PathBuf, String> {
    let canonical =
        canonicalize_plain(path).map_err(|_| format!("transcript file not found: {path}"))?;
    if !canonical.is_file() {
        return Err(format!(
            "transcript path is not a file: {}",
            canonical.display()
        ));
    }
    Ok(canonical)
}

#[tauri::command]
pub async fn open_file(id: String, queue: tauri::State<'_, Queue>) -> Result<(), String> {
    super::run_blocking(&queue, move |queue| {
        let p = canonical_transcript_path(&record_txt_path(&id, queue)?)?;
        open_path_in_shell(&p)
    })
    .await
}

#[tauri::command]
pub async fn reveal_in_folder(id: String, queue: tauri::State<'_, Queue>) -> Result<(), String> {
    super::run_blocking(&queue, move |queue| {
        let p = canonical_transcript_path(&record_txt_path(&id, queue)?)?;
        reveal_path_in_shell(&p)
    })
    .await
}

#[tauri::command]
pub async fn open_media_file(id: String, queue: tauri::State<'_, Queue>) -> Result<(), String> {
    super::run_blocking(&queue, move |queue| {
        let p = canonical_transcript_path(&record_media_path(&id, queue)?)?;
        open_path_in_shell(&p)
    })
    .await
}

#[tauri::command]
pub async fn reveal_media_in_folder(
    id: String,
    queue: tauri::State<'_, Queue>,
) -> Result<(), String> {
    super::run_blocking(&queue, move |queue| {
        let p = canonical_transcript_path(&record_media_path(&id, queue)?)?;
        reveal_path_in_shell(&p)
    })
    .await
}

/// WS-6: transcribe the media file a download already saved. The library
/// identity stays the history row id; the returned job is a queue *attempt*
/// with its own id, `input` = the recorded `media_path`, and
/// `attach_to` = the row id — the engine writes the transcript into that
/// existing row instead of creating a new one.
///
/// Defense in depth: the UI only offers this on Pro, and the engine
/// re-checks at job start, but the entitlement is also enforced here — and
/// the one-active-attempt-per-item rule lives in the shell where the queue
/// snapshot is already in hand.
#[tauri::command]
pub async fn transcribe_saved_media(
    id: String,
    queue: tauri::State<'_, Queue>,
) -> Result<JobInfo, String> {
    super::run_blocking(&queue, move |queue| {
        transcribe_saved_media_blocking(id, queue)
    })
    .await
}

fn transcribe_saved_media_blocking(id: String, queue: &Queue) -> Result<JobInfo, String> {
    if !crate::license::entitlements_snapshot().combined_media {
        return Err(format!(
            "Transcribing a saved download needs {} Pro. Upgrade in Settings.",
            rightkit_ingest_protocol::host::host().product
        ));
    }
    let row = transcript_row(&id, queue)?;
    let job = attach_attempt_from_row(&id, &row, &queue.snapshot())?;
    queue.submit(job.clone())?;
    Ok(job)
}

/// Build the attach-attempt `JobInfo` for a saved-download row, or explain
/// why none can start. Pure apart from the media-path existence check so the
/// retry/one-active rules stay unit-testable without a queue.
fn attach_attempt_from_row(
    row_id: &str,
    row: &HistoryRow,
    snapshot: &[JobInfo],
) -> Result<JobInfo, String> {
    let media_path = row
        .media_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| "this item has no saved media to transcribe".to_string())?;
    if !Path::new(media_path).is_file() {
        return Err("the saved media file is no longer on disk".into());
    }
    // Only one active attempt per item. A terminal attempt (done, failed,
    // cancelled) never blocks a retry — retries get their own ids.
    let active = snapshot.iter().any(|job| {
        job.attach_to.as_deref() == Some(row_id)
            && !matches!(job.stage, Stage::Done | Stage::Error | Stage::Cancelled)
    });
    if active {
        return Err("a transcription is already running for this item".into());
    }
    Ok(JobInfo {
        id: format!("job-{}-attach", now_millis()),
        kind: Kind::LocalFile,
        input: media_path.to_string(),
        stage: Stage::Queued,
        pct: 0,
        title: row.title.clone(),
        error: None,
        error_kind: None,
        needs_auth: None,
        media: None,
        attach_to: Some(row_id.to_string()),
        prepared: None,
    })
}

/// Reject a Save-As destination that resolves inside the app's own
/// app-data root, `auth/`, `runtime/`, or `models/` — the same sensitive-path
/// idea `contract.rs::output_dir_exposes_sensitive_data` already applies to
/// the output-directory setting. A Save As dialog otherwise accepts any path
/// the OS file picker can reach (Documents/Desktop/Downloads/etc. all stay
/// allowed); this only blocks a crafted `dest` from overwriting our own
/// cookie/settings/model state.
fn reject_sensitive_save_as_dest(dest: &Path) -> Result<(), String> {
    // The file itself doesn't exist yet (Save As creates it) — check the
    // parent directory. `output_dir_exposes_sensitive_data` compares against
    // the raw (non-canonical) `app_data_root()`, so the raw parent is checked
    // first (this is the path that matches on every machine, seeded or not).
    // The canonicalized form is checked too when it resolves and differs from
    // the raw form, so a symlink pointing into a sensitive dir is still
    // caught — canonicalize() on Windows prepends a `\\?\` verbatim prefix,
    // which would make a canonical-only comparison silently miss the common
    // case, so raw comes first and canonical is additive, never a replacement.
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if output_dir_exposes_sensitive_data(parent) {
        return Err(format!(
            "refusing to save into {} application data: {}",
            rightkit_ingest_protocol::host::host().product,
            parent.display()
        ));
    }
    if let Ok(canonical) = std::fs::canonicalize(parent) {
        if canonical != parent && output_dir_exposes_sensitive_data(&canonical) {
            return Err(format!(
                "refusing to save into {} application data: {}",
                rightkit_ingest_protocol::host::host().product,
                canonical.display()
            ));
        }
    }
    Ok(())
}

/// Pick which recorded transcript body a Save-As export writes. Mirrors the
/// reader's `textForTab` fallback chain so an export can never diverge from
/// what the reader showed.
fn transcript_export_content(
    detail: &rightkit_ingest_protocol::TranscriptDetail,
    format: rightkit_ingest_protocol::ExportFormat,
) -> Result<String, String> {
    use rightkit_ingest_protocol::ExportFormat as F;
    let text = detail.text.clone();
    Ok(match format {
        F::Txt => text,
        F::Md => detail.md_text.clone().unwrap_or(text),
        F::TxtTimed => detail.timed_text.clone().unwrap_or(text),
        F::MdTimed => detail
            .timed_md_text
            .clone()
            .or_else(|| detail.md_text.clone())
            .unwrap_or(text),
        F::Srt => detail.srt.clone().unwrap_or(text),
        F::Vtt | F::Json => {
            return Err("that export format is only written in the transcript folder".into())
        }
    })
}

/// Write a transcript export to a user-chosen path (Save As). `format`
/// selects the recorded artifact body — timed formats (timed text, timed
/// markdown, SRT) are a Pro surface and refused for Free licenses, enforced
/// here so the WebView can't bypass the disabled menu items.
#[tauri::command]
pub async fn save_transcript_as(
    id: String,
    dest: String,
    format: String,
    queue: tauri::State<'_, Queue>,
) -> Result<(), String> {
    super::run_blocking(&queue, move |queue| {
        save_transcript_as_blocking(id, dest, format, queue)
    })
    .await
}

fn save_transcript_as_blocking(
    id: String,
    dest: String,
    format: String,
    queue: &Queue,
) -> Result<(), String> {
    let path = Path::new(&dest);
    reject_sensitive_save_as_dest(path)?;
    let format = rightkit_ingest_protocol::ExportFormat::parse(&format)
        .ok_or_else(|| "unknown transcript export format".to_string())?;
    if format.is_timed() && !crate::license::entitlements_snapshot().timed_formats {
        return Err(format!(
            "Timed formats need {} Pro. Upgrade in Settings.",
            rightkit_ingest_protocol::host::host().product
        ));
    }
    let detail = queue.get_transcript_full(id)?;
    let content = transcript_export_content(&detail, format)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create directory: {e}"))?;
    }
    rightkit_fs::atomic_write(path, content.as_bytes()).map_err(|e| format!("write file: {e}"))
}

/// Open the original source link for a transcript in the OS default handler
/// (browser for http(s), default app for a local file path). Looked up by id so
/// the frontend never has to pass — or be trusted with — an arbitrary string.
#[tauri::command]
pub async fn open_source_url(id: String, queue: tauri::State<'_, Queue>) -> Result<(), String> {
    super::run_blocking(&queue, move |queue| open_source_url_blocking(id, queue)).await
}

fn open_source_url_blocking(id: String, queue: &Queue) -> Result<(), String> {
    let row = transcript_row(&id, queue)?;
    let url = row.url.trim();
    if url.is_empty() {
        return Err("no source url recorded for this transcript".to_string());
    }
    // Web links go through rightkit's checked opener, which admits only the
    // http(s) and mailto schemes. This stops a crafted history entry from
    // launching dangerous URI handlers (file://, UNC, search-ms:, ms-msdt:,
    // custom app protocols) through the OS shell.
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return open_checked(&SystemOpener, url);
    }
    // A local file opens only as a document: rightkit refuses anything the OS would run.
    if Path::new(url).is_file() {
        open_path_in_shell(Path::new(url))
    } else {
        Err(format!("refusing to open non-web, non-file source: {url}"))
    }
}

/// The launch scope for one file: its own folder. Callers pass a canonical
/// path, so the scope admits it; rightkit still refuses runnable files on open.
fn launch_scope(p: &Path) -> Result<PathScope, String> {
    let folder = p
        .parent()
        .ok_or_else(|| "transcript has no parent directory".to_string())?;
    PathScope::new([folder]).map_err(|e| e.to_string())
}

/// Open a file in the OS default application (rightkit-child-process).
pub(super) fn open_path_in_shell(p: &Path) -> Result<(), String> {
    let scope = launch_scope(p)?;
    reveal::open(p, &scope).map_err(|e| e.to_string())
}

/// Select a file in Explorer / Finder / the file manager (rightkit-child-process).
pub(super) fn reveal_path_in_shell(p: &Path) -> Result<(), String> {
    let scope = launch_scope(p)?;
    reveal::reveal(p, &scope).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ingest-files-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn canonical_transcript_path_accepts_a_file_and_returns_it_without_verbatim_prefix() {
        let dir = temp_dir("canonical-file");
        let file = dir.join("transcript.txt");
        fs::write(&file, b"hello").expect("write fixture");
        let got = canonical_transcript_path(&file.to_string_lossy()).expect("file resolves");
        assert!(got.is_absolute());
        assert!(got.is_file());
        assert!(!got.to_string_lossy().starts_with(r"\\?\C:"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn canonical_transcript_path_refuses_a_directory_and_a_missing_path() {
        let dir = temp_dir("canonical-dir");
        let err = canonical_transcript_path(&dir.to_string_lossy()).unwrap_err();
        assert!(err.starts_with("transcript path is not a file: "), "{err}");
        let missing = dir.join("no-such-transcript.txt");
        let err = canonical_transcript_path(&missing.to_string_lossy()).unwrap_err();
        assert!(err.starts_with("transcript file not found: "), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn launch_scope_is_the_file_folder_and_admits_the_file() {
        let dir = temp_dir("scope");
        let file = dir.join("notes.md");
        fs::write(&file, b"x").expect("write fixture");
        let canonical = canonical_transcript_path(&file.to_string_lossy()).expect("resolves");
        let scope = launch_scope(&canonical).expect("scope builds");
        assert!(scope.resolve(&canonical).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn launch_scope_refuses_a_path_with_no_parent() {
        // A filesystem root has no parent folder on every platform.
        let err = launch_scope(Path::new(std::path::MAIN_SEPARATOR_STR)).unwrap_err();
        assert!(!err.is_empty());
    }
}
