//! Extracted from `extraction.rs` (audit decomposition). Behavior-preserving
//! code-motion; `use super::*` re-imports the crate-level deps and sibling items.
use super::*;

// ---------------------------------------------------------------------------
// Persist gate. The compute thread installs the running job's cancel token
// here; every output writer checks it immediately before creating files and
// again before the jobs.jsonl / history write. `Queue::remove` and
// `Queue::cancel` set that token, so a job the user removed (or cancelled)
// while computing never leaves finished outputs or a history row behind.
// Threads that install no gate (tests, direct callers) are unaffected.
// ---------------------------------------------------------------------------
thread_local! {
    static PERSIST_GATE: std::cell::RefCell<Option<std::sync::Arc<AtomicBool>>> =
        const { std::cell::RefCell::new(None) };
}

/// Restores the previous (normally empty) gate when dropped, including on
/// unwind.
pub(crate) struct PersistGateGuard(Option<std::sync::Arc<AtomicBool>>);

impl Drop for PersistGateGuard {
    fn drop(&mut self) {
        let previous = self.0.take();
        PERSIST_GATE.with(|gate| *gate.borrow_mut() = previous);
    }
}

pub(crate) fn install_persist_gate(token: std::sync::Arc<AtomicBool>) -> PersistGateGuard {
    PERSIST_GATE.with(|gate| PersistGateGuard(gate.borrow_mut().replace(token)))
}

pub(crate) fn persist_gate_closed() -> bool {
    PERSIST_GATE.with(|gate| {
        gate.borrow()
            .as_ref()
            .is_some_and(|token| token.load(Ordering::SeqCst))
    })
}

/// Delete the files THIS step wrote for a gated job. Only regular files whose
/// name carries the job's `[<id>]` stem suffix are removed, so a file the user
/// already had (a local input, an earlier job's output) is never touched.
pub(crate) fn discard_gated_outputs(job: &JobInfo, artifacts: &[(&str, &Path)]) {
    let marker = format!("[{}]", job.id);
    for (_, path) in artifacts {
        let ours = path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().contains(&marker));
        if ours && path.is_file() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Characters of a title kept on a history row. The writers used 80 in three
/// places and 60 in two; one value now.
pub(crate) const PERSISTED_TITLE_CHARS: usize = 80;

pub(crate) fn persisted_title(title: Option<&str>) -> Option<String> {
    title.map(|value| value.chars().take(PERSISTED_TITLE_CHARS).collect())
}

/// Open the history store beside the outputs (the engine's cached connection for
/// that folder, #242 and #187). A failure is logged, never swallowed: the job
/// still finishes (its files are on disk) but the missing Library row leaves a
/// trace in the engine log.
pub(crate) fn open_history_store(out_dir: &Path) -> Option<crate::history::SharedStore> {
    let path = crate::history::db_path_in(out_dir);
    match crate::history::shared_store(&path) {
        Ok(store) => Some(store),
        Err(error) => {
            tracing::error!(
                target: "rightkit_ingest_engine::extraction::output",
                path = %path.display(),
                stage = "history_open",
                error = %error,
                "history store could not be opened (artifacts on disk are unaffected)"
            );
            None
        }
    }
}

pub(crate) fn write_text_outputs(
    out_dir: &Path,
    job: &JobInfo,
    title: Option<&str>,
    text: &str,
) -> Result<(), ExtractionError> {
    if persist_gate_closed() {
        return Err(ExtractionError::cancelled());
    }
    std::fs::create_dir_all(out_dir).map_err(|e| ExtractionError::other(e.to_string()))?;
    let stem = file_stem(job, title);
    let txt_path = out_dir.join(format!("{stem}.txt"));
    let md_path = out_dir.join(format!("{stem}.md"));
    std::fs::write(&txt_path, text).map_err(|e| ExtractionError::other(e.to_string()))?;
    let md = build_markdown(text, title, false);
    std::fs::write(&md_path, md).map_err(|e| ExtractionError::other(e.to_string()))?;

    let enrichment = enrich_job(job, title, text, None);
    let store = open_history_store(out_dir);
    persist_job_outputs(
        out_dir,
        store.as_ref(),
        job,
        title,
        &[("txt", txt_path.as_path()), ("md", md_path.as_path())],
        PersistedJob {
            title: persisted_title(title),
            lang: None,
            duration_s: None,
            txt_path: Some(txt_path.as_path()),
            md_path: Some(md_path.as_path()),
            srt_path: None,
            slide_dir: None,
            tags: enrichment
                .as_ref()
                .map(|value| value.tags.clone())
                .filter(|value| !value.is_empty()),
            snippet: text.chars().take(160).collect(),
            srt_text: None,

            truncated_at_s: None,
        },
    );
    Ok(())
}

pub(crate) fn write_carousel_outputs(
    out_dir: &Path,
    job: &JobInfo,
    caption: Option<&str>,
    text: &str,
    slide_dir: &Path,
    entitlements: &EntitlementsSnapshot,
) -> Result<(), ExtractionError> {
    if persist_gate_closed() {
        return Err(ExtractionError::cancelled());
    }
    std::fs::create_dir_all(out_dir).map_err(|e| ExtractionError::other(e.to_string()))?;
    let carousel_job = JobInfo {
        kind: Kind::Carousel,
        ..job.clone()
    };
    let stem = file_stem(&carousel_job, caption);
    let txt_path = out_dir.join(format!("{stem}.txt"));
    let md_path = out_dir.join(format!("{stem}.md"));
    std::fs::write(&txt_path, text).map_err(|e| ExtractionError::other(e.to_string()))?;
    let md = build_markdown(text, caption, true);
    std::fs::write(&md_path, md).map_err(|e| ExtractionError::other(e.to_string()))?;
    let _ = save_text_replay(out_dir, &job.id, &job.input, "carousel", Some(text), None);

    let enrichment = enrich_job(&carousel_job, caption, text, None);
    // JSON is a Pro format (same gate as timed exports): Free jobs keep only
    // .txt/.md. Nothing in the app reads this file back.
    let write_json = entitlements.timed_formats;
    let json_path = out_dir.join(format!("{stem}.json"));
    if write_json {
        // Same JSON metadata export as articles: source, text, slides, enrichment.
        let json = serde_json::json!({
            "source_url": job.input,
            "kind": carousel_job.kind.as_str(),
            "title": caption,
            "text": text,
            "artifacts": {
                "txt": txt_path.to_string_lossy(),
                "md": md_path.to_string_lossy(),
                "json": json_path.to_string_lossy(),
                "slides": slide_dir.to_string_lossy(),
            },
            "enrichment": enrichment,
        });
        let json = serde_json::to_string_pretty(&json)
            .map_err(|e| ExtractionError::other(e.to_string()))?;
        std::fs::write(&json_path, json).map_err(|e| ExtractionError::other(e.to_string()))?;
    }
    let mut artifacts: Vec<(&str, &Path)> =
        vec![("txt", txt_path.as_path()), ("md", md_path.as_path())];
    if write_json {
        artifacts.push(("json", json_path.as_path()));
    }
    artifacts.push(("slides", slide_dir));
    let store = open_history_store(out_dir);
    persist_job_outputs(
        out_dir,
        store.as_ref(),
        &carousel_job,
        caption,
        &artifacts,
        PersistedJob {
            title: persisted_title(caption),
            lang: None,
            duration_s: None,
            txt_path: Some(txt_path.as_path()),
            md_path: Some(md_path.as_path()),
            srt_path: None,
            slide_dir: Some(slide_dir),
            tags: enrichment
                .as_ref()
                .map(|value| value.tags.clone())
                .filter(|value| !value.is_empty()),
            snippet: text.chars().take(160).collect(),
            srt_text: None,

            truncated_at_s: None,
        },
    );
    Ok(())
}

pub(crate) fn save_text_replay(
    root: &Path,
    id: &str,
    url: &str,
    kind: &str,
    text: Option<&str>,
    error: Option<&str>,
) -> Result<(), String> {
    let dir = root.join("_replay").join(id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text_path = if let Some(text) = text {
        let path = dir.join("extract.txt");
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
        Some(path)
    } else {
        None
    };
    let meta_path = dir.join("metadata.json");
    let metadata = serde_json::json!({
        "url": url,
        "kind": kind,
        "text_path": text_path.as_ref().map(|path| path.to_string_lossy().to_string()),
        "error": error,
        "created_at": now_epoch_secs(),
    });
    std::fs::write(
        meta_path,
        serde_json::to_string_pretty(&metadata).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

/// The domain and Instagram short code the stored enrichment records for a job: the host-detected
/// domain (a host with a dot, also from a scheme-less link) and, for Instagram kinds only, the
/// post short code.
pub(crate) fn source_domain_and_shortcode(job: &JobInfo) -> (Option<String>, Option<String>) {
    domain_and_shortcode(&job.input, job.kind.as_str())
}

fn domain_and_shortcode(url: &str, kind: &str) -> (Option<String>, Option<String>) {
    let domain = rightkit_media_fetch::detect::host(url).filter(|h| h.contains('.'));
    let shortcode = matches!(kind, "reel" | "instagram_post" | "carousel")
        .then(|| rightkit_media_fetch::detect::instagram_shortcode(url))
        .flatten();
    (domain, shortcode)
}

pub(crate) fn enrich_job(
    job: &JobInfo,
    title: Option<&str>,
    text: &str,
    article_metadata: Option<&ArticleMeta>,
) -> Option<Enrichment> {
    let (domain, shortcode) = source_domain_and_shortcode(job);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::enrichment::enrich(&EnrichmentInput {
            source_url: &job.input,
            kind: job.kind.as_str(),
            shortcode: shortcode.as_deref(),
            domain: SourceDomain::Given(domain.as_deref()),
            title,
            text,
            markdown_text: None,
            slide_sections: None,
            word_tokens: None,
            article_metadata,
            language: None,
            duration_s: None,
        })
    }))
    .ok()
}

pub(crate) fn write_article_json_export(
    job: &JobInfo,
    extract: &ArticleExtract,
    txt_path: &Path,
    md_path: &Path,
    json_path: &Path,
    enrichment: Option<&Enrichment>,
) -> Result<(), String> {
    let json = serde_json::json!({
        "source_url": job.input,
        "kind": job.kind.as_str(),
        "title": extract.title.as_deref(),
        "text": extract.text,
        "fit_text": extract.fit_text.as_deref(),
        "article_source": extract.source,
        "fetch": &extract.metadata,
        "artifacts": {
            "txt": txt_path.to_string_lossy(),
            "md": md_path.to_string_lossy(),
            "json": json_path.to_string_lossy(),
        },
        "enrichment": enrichment,
    });
    std::fs::write(
        json_path,
        serde_json::to_string_pretty(&json).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

pub(crate) fn append_job_jsonl(
    out_dir: &Path,
    job: &JobInfo,
    title: Option<&str>,
    artifacts: &[(&str, &Path)],
    error: Option<(&str, ErrorKind)>,
) {
    let dir = out_dir.join("_exports");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("jobs.jsonl");
    let artifact_json = artifacts
        .iter()
        .filter(|(_, path)| path.exists())
        .map(|(name, path)| (name.to_string(), path.to_string_lossy().to_string()))
        .collect::<HashMap<_, _>>();
    let record = serde_json::json!({
        "id": job.id,
        "source_url": job.input,
        "kind": job.kind.as_str(),
        "title": title,
        "stage": job.stage,
        "artifacts": artifact_json,
        "error": error.map(|(message, kind)| serde_json::json!({
            "message": message,
            "kind": kind,
        })),
        "created_at": now_epoch_secs(),
    });
    if let Ok(line) = serde_json::to_string(&record) {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(file, "{line}");
        }
    }
}

pub(crate) struct PersistedJob<'a> {
    pub(crate) title: Option<String>,
    pub(crate) lang: Option<String>,
    pub(crate) duration_s: Option<f64>,
    pub(crate) txt_path: Option<&'a Path>,
    pub(crate) md_path: Option<&'a Path>,
    pub(crate) srt_path: Option<&'a Path>,
    pub(crate) slide_dir: Option<&'a Path>,
    pub(crate) tags: Option<String>,
    pub(crate) snippet: String,
    /// SRT caption body stored on the record itself (Free-tier rows keep no
    /// timed-format files, so the reader/export fallback reads this copy).
    pub(crate) srt_text: Option<String>,
    /// Seconds into the source where transcription stopped (Free-tier cap).
    pub(crate) truncated_at_s: Option<f64>,
}

pub(crate) fn persist_job_outputs(
    out_dir: &Path,
    store: Option<&crate::history::SharedStore>,
    job: &JobInfo,
    jsonl_title: Option<&str>,
    artifacts: &[(&str, &Path)],
    persisted: PersistedJob<'_>,
) {
    let store = store.map(|shared| shared.lock());
    let store = store.as_deref();
    // Removed or cancelled while computing: no audit line, no history row,
    // and no finished output files for a job the user no longer has.
    if persist_gate_closed() {
        // A job re-run under the same id (a phone request resubmitted) has an
        // earlier result at these same paths that history still points at:
        // leave those files alone.
        let earlier_result = store.is_some_and(|store| matches!(store.get(&job.id), Ok(Some(_))));
        if !earlier_result {
            discard_gated_outputs(job, artifacts);
        }
        return;
    }
    append_job_jsonl(out_dir, job, jsonl_title, artifacts, None);

    if let Some(store) = store {
        let earlier_result = matches!(store.get(&job.id), Ok(Some(_)));
        let outcome = store.upsert(&HistoryRecord {
            id: job.id.clone(),
            url: job.input.clone(),
            kind: job.kind.as_str().to_string(),
            title: persisted.title,
            lang: persisted.lang,
            duration_s: persisted.duration_s,
            created_at: now_epoch_secs().to_string(),
            txt_path: persisted.txt_path.map(path_to_string),
            md_path: persisted.md_path.map(path_to_string),
            srt_path: persisted.srt_path.map(path_to_string),
            slide_dir: persisted.slide_dir.map(path_to_string),
            tags: persisted.tags,
            snippet: Some(persisted.snippet),
            media_path: None,
            media_meta: None,
            media_action: None,
            srt_text: persisted.srt_text,
            truncated_at_s: persisted.truncated_at_s,
        });
        let wrote = outcome.is_ok();
        log_history_upsert_failure(&job.id, outcome);
        // The gate can close between the check above and the write (#62). Look
        // once more now the row exists: a job removed or cancelled in that gap
        // leaves neither a new row nor its finished files behind.
        if wrote && persist_gate_closed() && !earlier_result {
            rollback_gated_persist(store, job, artifacts);
        }
    }
}

/// Undo a persist the gate closed on mid-write: drop the new history row and the
/// files this job wrote. Only called when no earlier result owned the id.
pub(crate) fn rollback_gated_persist(store: &Store, job: &JobInfo, artifacts: &[(&str, &Path)]) {
    let _ = store.delete(&job.id);
    discard_gated_outputs(job, artifacts);
}

/// Artifacts (txt/md/etc.) are already on disk by the time this runs — a
/// history-row failure must never fail the job (the file on disk beats no
/// file at all), but it must not vanish silently either, or the row just
/// disappears from Library/history with zero trace. Routed through `tracing`
/// (S-7) so the failure lands in `<app_data>/logs/<engine>.jsonl`
/// for post-hoc diagnosis. Split out from `persist_job_outputs` so the
/// logging behavior is directly unit-testable without a real SQLite failure.
pub(crate) fn log_history_upsert_failure<E: std::fmt::Display>(
    job_id: &str,
    outcome: Result<(), E>,
) {
    if let Err(e) = outcome {
        tracing::error!(
            target: "rightkit_ingest_engine::extraction::output",
            job_id = %job_id,
            stage = "history_upsert",
            error = %e,
            "history upsert failed (artifacts on disk are unaffected)"
        );
    }
}

pub(crate) fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

pub(crate) fn file_stem(job: &JobInfo, title: Option<&str>) -> String {
    let base = title.map(str::to_string).unwrap_or_else(|| {
        if matches!(job.kind, Kind::LocalFile) {
            Path::new(&job.input)
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_else(|| job.id.clone())
        } else {
            job.id.clone()
        }
    });
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let short: String = cleaned.trim().chars().take(80).collect();
    format!("{} [{}]", short.trim(), job.id)
}

pub(crate) fn build_markdown(text: &str, title: Option<&str>, is_carousel: bool) -> String {
    let mut md = String::with_capacity(text.len() + 128);
    if let Some(t) = title.filter(|t| !t.trim().is_empty()) {
        md.push_str(&format!("# {}\n\n", t.trim()));
    }

    if is_carousel {
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("[caption]") {
                md.push_str(crate::text().jobs.caption_heading);
                md.push_str("\n\n");
                continue;
            }
            if let Some(num) = trimmed
                .strip_prefix("[slide ")
                .or_else(|| trimmed.strip_prefix("[Slide "))
                .and_then(|s| s.strip_suffix(']'))
            {
                md.push_str(&crate::text().jobs.slide_heading.replace("{slide}", num));
                md.push_str("\n\n");
                continue;
            }
            md.push_str(line);
            md.push('\n');
        }
    } else {
        let body = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .and_then(|t| text.strip_prefix(t))
            .and_then(|rest| {
                let starts_with_separator = rest
                    .chars()
                    .next()
                    .map(|c| matches!(c, '\r' | '\n' | ' ' | '\t'))
                    .unwrap_or(true);
                starts_with_separator.then(|| rest.trim_start_matches(['\r', '\n', ' ', '\t']))
            })
            .unwrap_or(text);
        md.push_str(body);
        if !body.ends_with('\n') {
            md.push('\n');
        }
    }
    md
}

pub(crate) use rightkit_library::history::timed_text_and_md_from_srt;

pub(crate) fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
