//! Article artifact writers split from output.rs.
use super::output::*;
use super::*;

pub(crate) fn write_article_outputs(
    out_dir: &Path,
    job: &JobInfo,
    extract: &ArticleExtract,
    entitlements: &EntitlementsSnapshot,
) -> Result<(), ExtractionError> {
    if persist_gate_closed() {
        return Err(ExtractionError::cancelled());
    }
    let text = extract.text.trim();
    let title = extract.title.as_deref().or_else(|| {
        text.lines()
            .next()
            .map(str::trim)
            .filter(|line| !line.is_empty())
    });
    let stem = file_stem(job, title);
    std::fs::create_dir_all(out_dir).map_err(|e| ExtractionError::other(e.to_string()))?;
    let txt_path = out_dir.join(format!("{stem}.txt"));
    let md_path = out_dir.join(format!("{stem}.md"));
    let json_path = out_dir.join(format!("{stem}.json"));
    std::fs::write(&txt_path, text).map_err(|e| ExtractionError::other(e.to_string()))?;
    let md = build_markdown(text, title, false);
    std::fs::write(&md_path, md).map_err(|e| ExtractionError::other(e.to_string()))?;

    // JSON is a Pro format (same gate as timed exports); nothing in the app
    // reads this file back.
    let write_json = entitlements.timed_formats;
    let mut artifacts = vec![("txt", txt_path.as_path()), ("md", md_path.as_path())];
    if write_json {
        artifacts.push(("json", json_path.as_path()));
    }
    let fit_md_path = if let Some(fit) = extract.fit_text.as_deref() {
        if !fit.trim().is_empty() {
            let p = out_dir.join(format!("{stem}.fit.md"));
            std::fs::write(&p, build_markdown(fit, title, false))
                .map_err(|e| ExtractionError::other(e.to_string()))?;
            artifacts.push(("fit.md", p.as_path()));
            Some(p)
        } else {
            None
        }
    } else {
        None
    };
    let article_meta = ArticleMeta {
        title: extract.title.clone(),
        source: Some(
            match extract.source {
                ArticleSource::Http => "http",
                ArticleSource::TlsFingerprint => "tls_fingerprint",
                ArticleSource::BrowserFallback => "browser_fallback",
            }
            .to_string(),
        ),
    };
    let enrichment = enrich_job(job, title, text, Some(&article_meta));
    if write_json {
        write_article_json_export(
            job,
            extract,
            &txt_path,
            &md_path,
            &json_path,
            enrichment.as_ref(),
        )
        .map_err(ExtractionError::other)?;
    }

    let store = open_history_store(out_dir);
    let mut persist_artifacts = vec![("txt", txt_path.as_path()), ("md", md_path.as_path())];
    if write_json {
        persist_artifacts.push(("json", json_path.as_path()));
    }
    if let Some(ref p) = fit_md_path {
        persist_artifacts.push(("fit.md", p.as_path()));
    }
    persist_job_outputs(
        out_dir,
        store.as_ref(),
        job,
        title,
        &persist_artifacts,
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

pub(crate) fn save_article_replay(
    root: &Path,
    id: &str,
    url: &str,
    extract: Option<&ArticleExtract>,
    error: Option<&str>,
) -> Result<(), String> {
    let dir = root.join("_replay").join(id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let html_path = if let Some(html) = extract.and_then(|extract| extract.html.as_deref()) {
        let path = dir.join("source.html");
        std::fs::write(&path, sanitize_html(html)).map_err(|e| e.to_string())?;
        Some(path)
    } else {
        None
    };
    let text_path = if let Some(extract) = extract {
        let path = dir.join("extract.txt");
        std::fs::write(&path, &extract.text).map_err(|e| e.to_string())?;
        Some(path)
    } else {
        None
    };
    let meta_path = dir.join("metadata.json");
    let metadata = serde_json::json!({
        "url": url,
        "kind": "article",
        "html_path": html_path.as_ref().map(|path| path.to_string_lossy().to_string()),
        "text_path": text_path.as_ref().map(|path| path.to_string_lossy().to_string()),
        "extract": extract,
        "error": error,
        "created_at": now_epoch_secs(),
    });
    std::fs::write(
        meta_path,
        serde_json::to_string_pretty(&metadata).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}
