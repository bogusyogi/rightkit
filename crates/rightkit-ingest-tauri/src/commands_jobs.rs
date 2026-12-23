use super::*;
use rightkit_ingest_protocol::{DuplicateSubmission, SubmitOutcome};

pub(super) const MAX_PASTED_IMAGE_BYTES: usize = 15 * 1024 * 1024;

/// `add_jobs` failure. `Text` is a whole-batch rejection (validation, or the
/// first job was refused). `Partial` means some jobs were accepted before a
/// later one failed, or some inputs were skipped as duplicates of active jobs
/// (#109): the UI inserts `accepted`, shows `error` when it is non-empty, and
/// shows the "Already queued" notice for `duplicates`.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(untagged)]
pub enum AddJobsError {
    Text(String),
    Partial(AddJobsPartial),
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AddJobsPartial {
    pub accepted: Vec<JobInfo>,
    /// Empty when the batch failed nothing and only skipped duplicates.
    pub error: String,
    /// Inputs skipped because the same URL is already queued or running.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub duplicates: Vec<DuplicateSubmission>,
}

impl From<String> for AddJobsError {
    fn from(message: String) -> Self {
        AddJobsError::Text(message)
    }
}

impl From<&str> for AddJobsError {
    fn from(message: &str) -> Self {
        AddJobsError::Text(message.to_string())
    }
}

#[tauri::command]
pub async fn add_jobs(
    inputs: Vec<String>,
    media: Option<MediaSpec>,
    queue: tauri::State<'_, Queue>,
) -> Result<Vec<JobInfo>, AddJobsError> {
    super::run_blocking(&queue, move |queue| add_jobs_blocking(inputs, media, queue)).await
}

fn add_jobs_blocking(
    inputs: Vec<String>,
    media: Option<MediaSpec>,
    queue: &Queue,
) -> Result<Vec<JobInfo>, AddJobsError> {
    let normalized = normalize_job_inputs(inputs)?;
    // Free queues like Pro (single worker drains serially; concurrency comes
    // from WS-3). What remains gated here is the media request itself: 4K /
    // source-quality downloads and transcript+download need Pro. The engine
    // re-checks on submit so headless CLI callers can't bypass this.
    rightkit_ingest_protocol::validate_media_spec(
        media.as_ref(),
        &crate::license::entitlements_snapshot(),
    )?;
    submit_batch(normalized, media, now_millis(), |job| {
        queue.submit_outcome(job)
    })
}

/// Submit one job per input. Every input is checked before the first is submitted: a refused
/// batch queues nothing, so the page's "not added" is true for all of it.
fn submit_batch(
    inputs: Vec<String>,
    media: Option<MediaSpec>,
    base: impl std::fmt::Display,
    mut submit: impl FnMut(JobInfo) -> Result<SubmitOutcome, String>,
) -> Result<Vec<JobInfo>, AddJobsError> {
    let mut jobs: Vec<JobInfo> = Vec::with_capacity(inputs.len());
    for (i, input) in inputs.into_iter().enumerate() {
        let kind: Kind = classify(&input).into();
        if media.is_some()
            && !matches!(
                kind,
                Kind::YouTube
                    | Kind::Reel
                    | Kind::InstagramPost
                    | Kind::TikTok
                    | Kind::Facebook
                    | Kind::VideoUrl
                    | Kind::MediaUrl
            )
        {
            return Err(crate::text().add.media_links_only.into());
        }
        jobs.push(JobInfo {
            id: format!("job-{base}-{i}"),
            kind,
            input,
            stage: Stage::Queued,
            pct: 0,
            title: None,
            error: None,
            error_kind: None,
            needs_auth: None,
            media,
            attach_to: None,
            prepared: None,
        });
    }
    let mut jobs_out: Vec<JobInfo> = Vec::with_capacity(jobs.len());
    let mut duplicates: Vec<DuplicateSubmission> = Vec::new();
    for job in jobs {
        // S-6: propagate the engine's submit error to the UI instead of
        // swallowing it. If the engine is down/mid-restart, every submitted
        // job would otherwise vanish silently. A duplicate (#109) is skipped
        // and the rest of the batch still queues.
        match submit(job.clone()) {
            Ok(SubmitOutcome::Queued) => jobs_out.push(job),
            Ok(SubmitOutcome::Duplicate(duplicate)) => duplicates.push(duplicate),
            Err(error) => {
                if jobs_out.is_empty() && duplicates.is_empty() {
                    return Err(AddJobsError::Text(error));
                }
                return Err(AddJobsError::Partial(AddJobsPartial {
                    accepted: jobs_out,
                    error,
                    duplicates,
                }));
            }
        }
    }
    if duplicates.is_empty() {
        return Ok(jobs_out);
    }
    Err(AddJobsError::Partial(AddJobsPartial {
        accepted: jobs_out,
        error: String::new(),
        duplicates,
    }))
}

pub(super) fn normalize_job_inputs(inputs: Vec<String>) -> Result<Vec<String>, String> {
    // Cap total input size. Real-world paste batches don't exceed a few KB;
    // 64 KiB is a safe upper bound that still fits a couple dozen long URLs.
    const MAX_INPUT_BYTES: usize = 64 * 1024;
    if inputs.iter().map(|s| s.len()).sum::<usize>() > MAX_INPUT_BYTES {
        return Err(crate::text()
            .add
            .too_large
            .replace("{bytes}", &MAX_INPUT_BYTES.to_string()));
    }
    // Reject path-traversal segments and oversized single strings before they
    // reach the engine. Valid inputs are short URLs or filesystem paths; a
    // path-traversal segment (../ or ..\) signals an attempt to escape the
    // asset scope, and >8 KiB per string is far beyond any legit URL or path.
    for s in &inputs {
        if s.contains("..\\") || s.contains("../") {
            return Err(crate::text().add.path_leaves_folder.into());
        }
        if s.len() > 8 * 1024 {
            return Err(crate::text().add.line_too_long.into());
        }
    }

    let mut seen = HashSet::new();
    Ok(inputs
        .into_iter()
        .flat_map(|s| {
            let trimmed = s.trim();
            let urls = extract_web_urls(trimmed);
            if urls.is_empty() {
                vec![trimmed.to_string()]
            } else {
                urls
            }
        })
        .filter(|s| !s.is_empty())
        .filter(|s| seen.insert(s.clone()))
        .collect())
}

pub(super) fn extract_web_urls(input: &str) -> Vec<String> {
    let bytes = input.as_bytes();
    let mut urls = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if starts_with_http_scheme_at(bytes, i) {
            let start = i;
            let mut end = i;
            while end < bytes.len() && !bytes[end].is_ascii_whitespace() {
                end += 1;
            }
            let url = input[start..end]
                .trim_end_matches(|c| {
                    matches!(
                        c,
                        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '"' | '\''
                    )
                })
                .trim_end_matches('>');
            if !url.is_empty() {
                urls.push(url.to_string());
            }
            i = end;
        } else {
            i += 1;
        }
    }
    urls
}

pub(super) fn starts_with_http_scheme_at(bytes: &[u8], index: usize) -> bool {
    const HTTP: &[u8] = b"http://";
    const HTTPS: &[u8] = b"https://";
    bytes[index..]
        .get(..HTTPS.len())
        .is_some_and(|candidate| candidate.eq_ignore_ascii_case(HTTPS))
        || bytes[index..]
            .get(..HTTP.len())
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(HTTP))
}

/// Enqueue an image pasted from the clipboard (e.g. a Win+Shift+S screenshot).
///
/// The frontend hands us the image as base64 (the data-URL payload). We decode
/// it, write it to `<output_dir>/_pasted/`, then submit it through the same
/// path as a dropped/picked file so it routes to the OCR engine.
///
/// Returns the engine's submit error to the UI when the OCR job can't be
/// queued (engine down/mid-restart) — otherwise a pasted screenshot would
/// vanish silently. S-6 queue-error-propagation.
#[tauri::command]
pub async fn add_pasted_image(
    b64: String,
    ext: String,
    queue: tauri::State<'_, Queue>,
) -> Result<Vec<JobInfo>, String> {
    super::run_blocking(&queue, move |queue| {
        let settings = load_settings();
        add_pasted_image_with_submit(&b64, &ext, &settings, |job| queue.submit(job))
    })
    .await
}

#[doc(hidden)]
pub fn add_pasted_image_with_submit(
    b64: &str,
    ext: &str,
    settings: &Settings,
    mut submit: impl FnMut(JobInfo) -> Result<(), String>,
) -> Result<Vec<JobInfo>, String> {
    let bytes = decode_base64(b64)?;
    if bytes.is_empty() {
        return Err(crate::text().add.image_empty.into());
    }
    let safe_ext = safe_image_ext(ext);
    validate_pasted_image_bytes(&bytes, &safe_ext)?;

    let dir = PathBuf::from(&settings.output_dir).join("_pasted");
    std::fs::create_dir_all(&dir).map_err(|e| format!("create paste dir: {e}"))?;

    let ts = now_millis();
    let path = dir.join(format!("paste-{ts}.{safe_ext}"));
    std::fs::write(&path, &bytes).map_err(|e| format!("write paste image: {e}"))?;

    let input = path.to_string_lossy().to_string();
    let job = JobInfo {
        id: format!("job-{ts}-paste"),
        kind: classify(&input).into(),
        input,
        stage: Stage::Queued,
        pct: 0,
        title: Some(crate::text().add.image_title.into()),
        error: None,
        error_kind: None,
        needs_auth: None,
        media: None,
        attach_to: None,
        prepared: None,
    };
    submit(job.clone())?;
    Ok(vec![job])
}

pub(super) fn decode_base64(s: &str) -> Result<Vec<u8>, String> {
    let payload = s.split_once(',').map(|(_, data)| data).unwrap_or(s);
    let compact: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    STANDARD
        .decode(compact.as_bytes())
        .map_err(|e| format!("invalid base64 image data: {e}"))
}

pub(super) fn safe_image_ext(ext: &str) -> String {
    match ext.to_ascii_lowercase().as_str() {
        // Formats the engine's `image` build decodes; webp is not among them
        // (native libwebp), so webp data falls through to a .png save.
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "tif" | "tiff" => ext.to_ascii_lowercase(),
        _ => "png".to_string(),
    }
}

pub(super) fn validate_pasted_image_bytes(bytes: &[u8], ext: &str) -> Result<(), String> {
    if bytes.len() > MAX_PASTED_IMAGE_BYTES {
        return Err(crate::text()
            .add
            .image_too_large
            .replace("{bytes}", &bytes.len().to_string())
            .replace("{limit}", &MAX_PASTED_IMAGE_BYTES.to_string()));
    }
    if image_magic_matches(bytes, ext) {
        Ok(())
    } else {
        Err(crate::text().add.image_mismatch.replace("{type}", ext))
    }
}

pub(super) fn image_magic_matches(bytes: &[u8], ext: &str) -> bool {
    match ext {
        "png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "jpg" | "jpeg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "bmp" => bytes.starts_with(b"BM"),
        "tif" | "tiff" => bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*"),
        _ => false,
    }
}

#[cfg(test)]
mod submit_batch_tests {
    use super::{submit_batch, AddJobsError, MediaSpec, SubmitOutcome};

    #[test]
    fn a_batch_with_one_unsupported_link_queues_nothing() {
        let batch = |inputs: &[&str]| {
            let mut submitted = Vec::new();
            let inputs = inputs.iter().map(|s| s.to_string()).collect();
            let result = submit_batch(inputs, Some(MediaSpec::default()), 1, |job| {
                submitted.push(job.input);
                Ok(SubmitOutcome::Queued)
            });
            (result, submitted)
        };
        let video = "https://www.youtube.com/watch?v=aaaaaaaaaaa";

        let (result, submitted) = batch(&[video, "https://example.com/an-article"]);
        assert!(
            matches!(&result, Err(AddJobsError::Text(said)) if said == crate::text().add.media_links_only),
            "{result:?}"
        );
        assert!(submitted.is_empty(), "already queued: {submitted:?}");

        let (result, submitted) = batch(&[video]);
        assert_eq!(result.expect("a supported link").len(), 1);
        assert_eq!(submitted, [video]);
    }
}

#[cfg(test)]
mod add_jobs_error_tests {
    use super::{AddJobsError, AddJobsPartial};

    #[test]
    fn whole_batch_rejection_serializes_as_plain_string() {
        let json = serde_json::to_value(AddJobsError::from("refused")).unwrap();
        assert_eq!(json, serde_json::json!("refused"));
    }

    #[test]
    fn partial_success_serializes_accepted_and_first_error() {
        let partial = AddJobsError::Partial(AddJobsPartial {
            accepted: Vec::new(),
            error: "[down] engine is down".into(),
            duplicates: Vec::new(),
        });
        let json = serde_json::to_value(partial).unwrap();
        assert_eq!(json["error"], "[down] engine is down");
        assert!(json["accepted"].as_array().is_some_and(|a| a.is_empty()));
        assert!(json.get("duplicates").is_none(), "{json}");
    }

    #[test]
    fn duplicate_only_batch_serializes_empty_error_and_the_duplicates() {
        use rightkit_ingest_protocol::DuplicateSubmission;
        let partial = AddJobsError::Partial(AddJobsPartial {
            accepted: Vec::new(),
            error: String::new(),
            duplicates: vec![DuplicateSubmission {
                input: "https://example.com/a".into(),
                existing_job_id: "job-1".into(),
            }],
        });
        let json = serde_json::to_value(partial).unwrap();
        assert_eq!(json["error"], "");
        assert_eq!(json["duplicates"][0]["input"], "https://example.com/a");
        assert_eq!(json["duplicates"][0]["existing_job_id"], "job-1");
    }
}
