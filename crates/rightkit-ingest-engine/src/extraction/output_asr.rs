//! ASR artifact writers split from output.rs.
use super::output::*;
use super::*;

/// Writes the ASR artifact files. A normal job writes straight to the final
/// names. An attach attempt writes every file to `<final name>.<attempt id>.tmp`
/// beside it instead; `attach_transcript_to_media_staged` renames the complete
/// set over the final names only once the item is confirmed live and the gate
/// is open. Dropping this removes any temporary still present, so a cancel,
/// error, or early return never leaves an attempt-owned file behind and never
/// touches the item's existing transcript files.
struct AsrFileWriter {
    attempt_id: Option<String>,
    staged: Vec<(PathBuf, PathBuf)>,
}

impl AsrFileWriter {
    fn new(attempt_id: Option<String>) -> Self {
        Self {
            attempt_id,
            staged: Vec::new(),
        }
    }

    fn put(&mut self, final_path: &Path, bytes: impl AsRef<[u8]>) -> Result<(), ExtractionError> {
        let target = match &self.attempt_id {
            None => final_path.to_path_buf(),
            Some(id) => {
                let mut name = final_path.file_name().unwrap_or_default().to_os_string();
                name.push(format!(".{id}.tmp"));
                let tmp = final_path.with_file_name(name);
                // Recorded before the write so a half-written file is cleaned.
                self.staged.push((tmp.clone(), final_path.to_path_buf()));
                tmp
            }
        };
        std::fs::write(&target, bytes).map_err(|e| ExtractionError::other(e.to_string()))
    }
}

impl Drop for AsrFileWriter {
    fn drop(&mut self) {
        for (tmp, _) in &self.staged {
            let _ = std::fs::remove_file(tmp);
        }
    }
}

pub(crate) fn write_asr_outputs(
    out_dir: &Path,
    job: &JobInfo,
    title: Option<&str>,
    duration_s: Option<f64>,
    out: &crate::asr::AsrOutput,
    entitlements: &EntitlementsSnapshot,
    truncated_at_s: Option<f64>,
) -> Result<(), ExtractionError> {
    if persist_gate_closed() {
        return Err(ExtractionError::cancelled());
    }
    std::fs::create_dir_all(out_dir).map_err(|e| ExtractionError::other(e.to_string()))?;
    // WS-6: attach artifacts belong to the library item. The saved media
    // file is already named `<title> [<row id>]` by the download — reuse its
    // stem verbatim so transcript and media sit together, instead of letting
    // `file_stem` append the row id a second time. The attempt id only
    // appears in the jobs.jsonl audit line below.
    let stem = match job.attach_to.as_deref() {
        Some(target_id) => Path::new(&job.input)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| {
                let mut attach_job = job.clone();
                attach_job.id = target_id.to_string();
                file_stem(&attach_job, title)
            }),
        None => file_stem(job, title),
    };
    let txt_path = out_dir.join(format!("{stem}.txt"));
    let md_path = out_dir.join(format!("{stem}.md"));
    let timed_txt_path = out_dir.join(format!("{stem}.timed.txt"));
    let timed_md_path = out_dir.join(format!("{stem}.timed.md"));
    let srt_path = out_dir.join(format!("{stem}.srt"));
    let vtt_path = out_dir.join(format!("{stem}.vtt"));
    let json_path = out_dir.join(format!("{stem}.json"));

    let mut writer = AsrFileWriter::new(job.attach_to.as_ref().map(|_| job.id.clone()));
    writer.put(&txt_path, &out.text)?;
    writer.put(&md_path, build_markdown(&out.text, title, false))?;

    // Timed/JSON formats are a Pro export surface. Free jobs keep the SRT on
    // the history record (readers still get timestamps) but the artifact
    // folder only carries .txt/.md.
    let write_timed = entitlements.timed_formats;
    let (timed_text, timed_md) = out
        .srt
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(timed_text_and_md_from_srt)
        .unwrap_or_default();
    if write_timed && !timed_text.trim().is_empty() {
        writer.put(&timed_txt_path, timed_text)?;
    }
    if write_timed && !timed_md.trim().is_empty() {
        writer.put(&timed_md_path, timed_md)?;
    }
    let has_srt = out.srt.as_deref().is_some_and(|s| !s.trim().is_empty());
    if write_timed {
        if let Some(srt) = out.srt.as_deref().filter(|s| !s.trim().is_empty()) {
            writer.put(&srt_path, srt)?;
        }
        if let Some(vtt) = out.vtt.as_deref().filter(|s| !s.trim().is_empty()) {
            writer.put(&vtt_path, vtt)?;
        }
    }

    let word_token_data = if entitlements.pro_enrichment {
        parse_whisper_word_tokens(&out.raw_json)
    } else {
        None
    };
    let (domain, shortcode) = super::output::source_domain_and_shortcode(job);
    let enrichment = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::enrichment::enrich(&EnrichmentInput {
            source_url: &job.input,
            kind: job.kind.as_str(),
            shortcode: shortcode.as_deref(),
            domain: SourceDomain::Given(domain.as_deref()),
            title,
            text: &out.text,
            markdown_text: None,
            slide_sections: None,
            word_tokens: word_token_data.as_deref(),
            article_metadata: None,
            language: out.detected_lang.as_deref(),
            duration_s,
        })
    }))
    .ok();

    if write_timed {
        let json = build_asr_json_export(
            job,
            out,
            &AsrArtifactPaths {
                txt: &txt_path,
                md: &md_path,
                srt: &srt_path,
                vtt: &vtt_path,
            },
            enrichment.as_ref(),
            word_token_data.as_deref(),
        )
        .map_err(ExtractionError::other)?;
        writer.put(&json_path, json)?;
    }

    let store = open_history_store(out_dir);
    let mut artifacts: Vec<(&str, &Path)> =
        vec![("txt", txt_path.as_path()), ("md", md_path.as_path())];
    if write_timed {
        artifacts.extend([
            ("timed_txt", timed_txt_path.as_path()),
            ("timed_md", timed_md_path.as_path()),
            ("srt", srt_path.as_path()),
            ("vtt", vtt_path.as_path()),
            ("json", json_path.as_path()),
        ]);
    }

    // WS-6: an attach attempt's transcript lands on the EXISTING row named by
    // `attach_to` — never a new row keyed on the attempt id. The attempt
    // still gets its jobs.jsonl audit line (queue attempts keep their own
    // ids); the store helper re-checks the target under the lifecycle lock,
    // so a delete that landed mid-transcription discards the completion and
    // removes these artifacts instead of resurrecting the item.
    if let Some(target_id) = job.attach_to.as_deref() {
        // Removed/cancelled mid-transcription: do not attach. Only this
        // attempt's temporaries exist (the writer removes them on return); the
        // item's existing transcript files were never touched. The same check
        // runs again under the lifecycle lock just before the rename.
        if persist_gate_closed() {
            return Err(ExtractionError::cancelled());
        }
        let outcome = crate::history::attach_transcript_to_media_staged(
            out_dir,
            target_id,
            &crate::history::AttachTranscript {
                txt_path: txt_path.clone(),
                md_path: md_path.clone(),
                srt_path: (write_timed && has_srt).then_some(srt_path.clone()),
                extra_paths: writer
                    .staged
                    .iter()
                    .map(|(_, final_path)| final_path)
                    .filter(|path| **path != txt_path && **path != md_path && **path != srt_path)
                    .cloned()
                    .collect(),
                srt_text: out.srt.clone().filter(|s| !s.trim().is_empty()),
                snippet: out.text.chars().take(160).collect(),
                lang: out.detected_lang.clone(),
                tags: enrichment
                    .as_ref()
                    .map(|value| value.tags.clone())
                    .filter(|value| !value.is_empty()),
                duration_s,
                truncated_at_s,
            },
            &writer.staged,
            &persist_gate_closed,
        )
        .map_err(ExtractionError::other)?;
        return match outcome {
            crate::history::AttachOutcome::Attached => {
                // Logged only now: the artifact paths exist on disk.
                append_job_jsonl(out_dir, job, title, &artifacts, None);
                Ok(())
            }
            crate::history::AttachOutcome::Discarded => Err(ExtractionError::cancelled()),
        };
    }

    persist_job_outputs(
        out_dir,
        store.as_ref(),
        job,
        title,
        &artifacts,
        PersistedJob {
            title: persisted_title(title),
            lang: out.detected_lang.clone(),
            duration_s,
            txt_path: Some(txt_path.as_path()),
            md_path: Some(md_path.as_path()),
            srt_path: (write_timed && has_srt).then_some(srt_path.as_path()),
            slide_dir: None,
            tags: enrichment
                .as_ref()
                .map(|value| value.tags.clone())
                .filter(|value| !value.is_empty()),
            snippet: out.text.chars().take(160).collect(),
            srt_text: out.srt.clone().filter(|s| !s.trim().is_empty()),
            truncated_at_s,
        },
    );
    Ok(())
}

pub(crate) fn parse_whisper_word_tokens(
    raw_json: &Option<String>,
) -> Option<Vec<crate::enrichment::WordToken>> {
    let j = raw_json.as_deref()?;
    let v: serde_json::Value = serde_json::from_str(j).ok()?;
    let segments = v.get("transcription")?.as_array()?;
    let mut tokens = Vec::new();
    // The shared runtime's shape: top-level `words` as `{text, start, end}` in
    // seconds. The per-segment `timestamps` arrays below are the older
    // `whisper-cli -ojf` shape, still present in stored history.
    for word in v
        .get("words")
        .and_then(|w| w.as_array())
        .into_iter()
        .flatten()
    {
        let text = word
            .get("text")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .trim();
        let (Some(start), Some(end)) = (
            word.get("start").and_then(|n| n.as_f64()),
            word.get("end").and_then(|n| n.as_f64()),
        ) else {
            continue;
        };
        if !text.is_empty() {
            tokens.push(crate::enrichment::WordToken {
                text: text.to_string(),
                start: start as f32,
                end: end as f32,
            });
        }
    }
    if !tokens.is_empty() {
        return Some(tokens);
    }
    for seg in segments {
        if let Some(texts) = seg.get("timestamps").and_then(|t| t.as_array()) {
            for entry in texts {
                if let Some(arr) = entry.as_array() {
                    if arr.len() >= 3 {
                        let text = arr[0].as_str().unwrap_or("");
                        let start = arr[1].as_f64().unwrap_or(0.0) as f32;
                        let end = arr[2].as_f64().unwrap_or(0.0) as f32;
                        if !text.is_empty() {
                            tokens.push(crate::enrichment::WordToken {
                                text: text.to_string(),
                                start,
                                end,
                            });
                        }
                    }
                }
            }
        }
    }
    Some(tokens)
}

/// The four artifact files written for an ASR job, grouped so the JSON-export
/// builder takes one path argument instead of four.
pub(crate) struct AsrArtifactPaths<'a> {
    txt: &'a Path,
    md: &'a Path,
    srt: &'a Path,
    vtt: &'a Path,
}

pub(crate) fn build_asr_json_export(
    job: &JobInfo,
    out: &crate::asr::AsrOutput,
    paths: &AsrArtifactPaths<'_>,
    enrichment: Option<&Enrichment>,
    word_tokens: Option<&[crate::enrichment::WordToken]>,
) -> Result<String, String> {
    let word_tokens = word_tokens.map(|tokens| {
        tokens
            .iter()
            .map(|token| {
                serde_json::json!({
                    "text": token.text,
                    "start": token.start,
                    "end": token.end,
                })
            })
            .collect::<Vec<_>>()
    });

    let json = serde_json::json!({
        "source_url": job.input,
        "kind": job.kind.as_str(),
        "engine": {
            "backend": out.backend,
        },
        "language": out.detected_lang,
        "text": &out.text,
        "raw_text": &out.text,
        "whisper_json": out.raw_json.as_deref(),
        "word_tokens": word_tokens,
        "enrichment": enrichment,
        "artifacts": {
            "txt": paths.txt.to_string_lossy(),
            "md": paths.md.to_string_lossy(),
            "srt": paths.srt.exists().then(|| paths.srt.to_string_lossy().to_string()),
            "vtt": paths.vtt.exists().then(|| paths.vtt.to_string_lossy().to_string()),
        },
    });
    serde_json::to_string_pretty(&json).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
