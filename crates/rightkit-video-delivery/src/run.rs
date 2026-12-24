//! `brief.check`, `brief.run` and the delivery of one render group.

use std::path::{Path, PathBuf};

use rightkit_contracts::types::content_brief::{ContentBrief, ReviewMode};
use rightkit_contracts::{eyes_gate, Contract, EYES_APPROVAL_REQUIRED};
use rightkit_review::render_qa::{QaReport, QaTools};
use rightkit_video_project::batch::{keep_image, rel, verify_render};
use rightkit_video_project::engine::write_json;
use rightkit_video_project::render::parse_preset;
use serde_json::{json, Value};

use crate::envelope::Delivered;
use crate::plan::{
    aspect, enum_name, envelope_id, load_brief, out_name, plan_brief, plan_json, skipped_json,
    Group,
};
use crate::{internal, io, BatchError, DeliveryConfig, DeliveryHost};

/// The only frame rates the delivery envelope allows.
const ENVELOPE_FPS: &[u32] = &[24, 25, 30, 50, 60];

fn receipt(step: &str, method: &str, status: &str, detail: Value) -> Value {
    json!({"step": step, "method": method, "status": status, "detail": detail})
}

fn tagged_file(role: &str, dir: &Path, path: &Path, blake3_hex: &str, bytes: u64) -> Value {
    json!({"role": role, "path": rel(dir, path), "blake3": tag(blake3_hex), "bytes": bytes})
}

pub(crate) fn tag(blake3_hex: &str) -> String {
    format!("blake3:{blake3_hex}")
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn hash_file(path: &Path) -> Result<(String, u64), BatchError> {
    rightkit_fs::digest::blake3_file_with_len(path)
        .map_err(|e| io(format!("hashing {}", path.display()), e))
}

fn note(progress: &mut dyn FnMut(&Value), brief_id: &str, label: &str, step: &str, status: &str) {
    progress(&json!({
        "event": "brief.step",
        "brief_id": brief_id,
        "preset": label,
        "step": step,
        "status": status,
    }));
}

enum CaptionsPlan {
    /// Export this source's transcript.
    Export(String),
    /// Skip, and say why in the manifest receipts.
    Skip(String),
}

/// `captions.export` takes one source: export when exactly one source on the video tracks has a
/// transcript; otherwise skip rather than guess.
fn captions_plan(shown: &Value, listed: &Value) -> CaptionsPlan {
    let mut on_timeline: Vec<&str> = Vec::new();
    for track in shown["timeline"]["video_tracks"]
        .as_array()
        .into_iter()
        .flatten()
    {
        for clip in track["clips"].as_array().into_iter().flatten() {
            if let Some(id) = clip["source"].as_str() {
                if !on_timeline.contains(&id) {
                    on_timeline.push(id);
                }
            }
        }
    }
    let with_transcript: Vec<&str> = listed["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["has_transcript"].as_bool() == Some(true))
        .filter_map(|s| s["id"].as_str())
        .filter(|id| on_timeline.contains(id))
        .collect();
    match with_transcript.as_slice() {
        [one] => CaptionsPlan::Export((*one).to_string()),
        [] => CaptionsPlan::Skip("no source on the timeline has a transcript".into()),
        many => CaptionsPlan::Skip(format!(
            "{} timeline sources have transcripts; captions.export takes one source",
            many.len()
        )),
    }
}

/// The project's fps as the integer the envelope enum needs.
fn envelope_fps(shown: &Value) -> Result<u32, BatchError> {
    let fps = &shown["project"]["fps"];
    let (num, den) = (fps["num"].as_u64(), fps["den"].as_u64());
    match (num, den) {
        (Some(num), Some(1)) => u32::try_from(num)
            .ok()
            .filter(|n| ENVELOPE_FPS.contains(n))
            .ok_or_else(|| fps_error(&num.to_string())),
        (Some(num), Some(den)) => Err(fps_error(&format!("{num}/{den}"))),
        _ => Err(fps_error("unreadable")),
    }
}

fn fps_error(fps: &str) -> BatchError {
    BatchError::bad(format!(
        "project fps {fps} is not one of 24, 25, 30, 50, 60, which the delivery envelope requires"
    ))
}

pub(crate) struct Exported {
    pub path: PathBuf,
    pub hash: String,
    pub bytes: u64,
}

pub(crate) struct Thumb {
    pub file: Exported,
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
}

/// Loudness of the delivered file, as measured (never inferred).
pub(crate) struct Loudness {
    pub integrated: Option<f64>,
    pub true_peak: Option<f64>,
    pub target: Option<f64>,
}

impl Loudness {
    /// QA's measurement of the delivered file first, else the render record's post-encode
    /// measurement.
    fn measured(report: &QaReport, record: &Value) -> Self {
        let evidence = |id: &str, key: &str| {
            report
                .check(id)
                .and_then(|c| c.evidence.get(key))
                .and_then(Value::as_f64)
        };
        Self {
            integrated: evidence("audio.loudness", "integrated_lufs")
                .or_else(|| record["loudness"]["after"]["input_i"].as_f64()),
            true_peak: evidence("audio.true_peak", "true_peak_dbtp")
                .or_else(|| record["loudness"]["after"]["input_tp"].as_f64()),
            target: evidence("audio.loudness", "target_lufs")
                .or_else(|| record["loudness"]["target"]["integrated_lufs"].as_f64()),
        }
    }
}

/// What a render may be delivered as. Only a person opens a `manual` gate and no approval reaches
/// this crate, so `manual` never delivers; a passed render QA is the automated review
/// `auto_when_clean` asks for.
fn delivery_status(mode: ReviewMode, qa_passed: bool) -> &'static str {
    if !qa_passed {
        "failed_qa"
    } else if eyes_gate(mode, false, qa_passed).is_err() {
        "awaiting_approval"
    } else {
        "delivered"
    }
}

pub(crate) struct Run<'a> {
    pub config: &'a DeliveryConfig,
    host: &'a dyn DeliveryHost,
    pub brief: &'a ContentBrief,
    dir: &'a Path,
    pub tools: QaTools,
    pub policy_revision: u64,
    review_mode: ReviewMode,
    pub fps: u32,
    pub project_name: String,
    captions: CaptionsPlan,
    timeout_secs: Option<u64>,
    /// Receipt of the `recipe.run` that made the edit, when this run made it.
    edit: Option<Value>,
}

impl Run<'_> {
    /// One group: render, QA, captions, thumbnail, envelope, manifest. Returns the
    /// `deliverables` row. A failed QA still writes the manifest.
    fn deliver(
        &self,
        group: &Group,
        job: Option<String>,
        progress: &mut dyn FnMut(&Value),
    ) -> Result<Value, BatchError> {
        let brief_id = self.brief.brief_id.as_str();
        let dir_arg = path_str(self.dir);
        let out = out_name(self.brief, &group.label);
        let mut receipts: Vec<Value> = Vec::new();
        if let Some(edit) = &self.edit {
            receipts.push(edit.clone());
        }

        // 1. Render the project's edit.
        note(progress, brief_id, &group.label, "render", "start");
        let mut params =
            json!({"dir": dir_arg, "preset": group.preset, "encoder": "auto", "out": out});
        if let Some(job) = job {
            params["job"] = json!(job);
        }
        if let Some(secs) = self.timeout_secs {
            params["timeout_secs"] = json!(secs);
        }
        let rendered = self.host.call("render", &params, progress)?;
        let output = PathBuf::from(
            rendered["output"]
                .as_str()
                .ok_or_else(|| internal("render reply has no output path"))?,
        );
        let verified = verify_render(&output)?;
        let (video_hash, video_bytes, record) = (verified.blake3, verified.bytes, verified.record);
        let content_revision = record["origin"]["timeline_cursor"]
            .as_u64()
            .filter(|c| *c >= 1)
            .ok_or_else(|| internal("the render record has no timeline cursor of at least 1"))?;
        receipts.push(receipt(
            "render",
            "render",
            "ok",
            json!({
                "output": rel(self.dir, &output),
                "bytes": video_bytes,
                "encoder": record["encoder"],
                "frames": record["frames"],
                "job": rendered["job"],
            }),
        ));
        note(progress, brief_id, &group.label, "render", "ok");

        // 2. QA on exactly that file, with the captions that will ship beside it, so the
        // caption checks judge what is delivered.
        let captions = self.export_captions(&out, group, &mut receipts, progress)?;
        note(progress, brief_id, &group.label, "qa", "start");
        let mut qa_params =
            json!({"dir": dir_arg, "render": path_str(&output), "preset": group.qa_preset});
        if let Some(c) = &captions {
            qa_params["captions"] = json!(path_str(&c.path));
        }
        let mut qa_reply = self.host.call("qa.run", &qa_params, progress)?;
        let report: QaReport = serde_json::from_value(qa_reply["report"].take())
            .map_err(|e| internal(format!("qa.run report did not parse: {e}")))?;
        if report.render.blake3 != video_hash {
            return Err(internal("the QA report is bound to a different file"));
        }
        let passed = report.passed();
        let verdict = if passed { "ok" } else { "failed" };
        receipts.push(receipt(
            "qa",
            "qa.run",
            verdict,
            json!({"preset": group.qa_preset, "blocking": report.blocking_ids()}),
        ));
        note(progress, brief_id, &group.label, "qa", verdict);

        let envelope_id = envelope_id(self.brief, &group.label, &video_hash);
        // `:` is not allowed in Windows file names.
        let stem = envelope_id.replace(':', "_");
        let manifests = self.dir.join("exports").join("manifests");
        let mut files = vec![tagged_file(
            "video",
            self.dir,
            &output,
            &video_hash,
            video_bytes,
        )];
        for (role, path) in [
            (
                "qa_report",
                rightkit_review::render_qa::receipt::report_path(self.dir, &video_hash),
            ),
            (
                "qa_receipt",
                rightkit_review::render_qa::receipt::receipt_path(self.dir, &video_hash),
            ),
        ] {
            let (hash, bytes) = hash_file(&path)?;
            files.push(tagged_file(role, self.dir, &path, &hash, bytes));
        }

        // 3. Captions and thumbnail are delivered only with a render that passed.
        let mut thumbnail: Option<Thumb> = None;
        if passed {
            if let Some(c) = &captions {
                files.push(tagged_file("captions", self.dir, &c.path, &c.hash, c.bytes));
            }
            let made = self.make_thumbnail(&output, &record, &stem, &mut receipts, progress)?;
            let f = &made.file;
            files.push(tagged_file(
                "thumbnail",
                self.dir,
                &f.path,
                &f.hash,
                f.bytes,
            ));
            thumbnail = Some(made);
        } else {
            receipts.push(receipt(
                "thumbnail",
                "media.thumbnail",
                "skipped",
                json!("QA failed"),
            ));
        }

        // 4. The envelope, validated before it is written; only when the review gate allows it.
        let status = delivery_status(self.review_mode, passed);
        let loudness = Loudness::measured(&report, &record);
        let mut envelope_path: Option<PathBuf> = None;
        if status == "delivered" {
            let document = self.envelope(&Delivered {
                platforms: &group.platforms,
                aspect: aspect(parse_preset(group.preset)?),
                envelope_id: &envelope_id,
                content_revision,
                output: &output,
                report: &report,
                record: &record,
                loudness: &loudness,
                captions: captions.as_ref(),
                thumbnail: thumbnail.as_ref(),
            })?;
            let path = manifests.join(format!("{stem}.envelope.json"));
            write_json(&path, &document)?;
            let (hash, bytes) = hash_file(&path)?;
            files.push(tagged_file("envelope", self.dir, &path, &hash, bytes));
            receipts.push(receipt(
                "envelope",
                "rightkit_contracts::validate",
                "ok",
                json!({"contract": Contract::DeliveryEnvelope.name(), "path": rel(self.dir, &path)}),
            ));
            envelope_path = Some(path);
        } else {
            receipts.push(receipt(
                "envelope",
                "rightkit_contracts::validate",
                "skipped",
                json!(if passed {
                    EYES_APPROVAL_REQUIRED
                } else {
                    "QA failed"
                }),
            ));
        }

        // 5. The manifest, always.
        let verdicts: Vec<Value> = report
            .checks
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "status": enum_name(&c.status),
                    "severity": enum_name(&c.severity),
                    "message": c.message,
                })
            })
            .collect();
        let envelope_rel = envelope_path.as_deref().map(|p| rel(self.dir, p));
        let manifest = json!({
            "schema": self.config.manifest_schema,
            "brief": {
                "id": self.brief.brief_id,
                "revision": self.brief.revision,
                "type": enum_name(&self.brief.brief_type),
                "hook": self.brief.hook,
            },
            "preset": group.preset,
            "qa_preset": group.qa_preset,
            "platforms": group.platforms,
            "files": files,
            "media": {
                "duration_ms": record["duration_ms"],
                "frames": record["frames"],
                "width": report.media.width,
                "height": report.media.height,
                "fps": self.fps,
                "encoder": record["encoder"],
            },
            "loudness": {
                "integrated_lufs": loudness.integrated,
                "true_peak_dbtp": loudness.true_peak,
                "target_lufs": loudness.target,
            },
            "timeline": {
                "head_hash": record["origin"]["timeline_head_hash"],
                "cursor": content_revision,
            },
            "receipts": receipts,
            "verdicts": verdicts,
            "envelope": envelope_rel,
            "status": status,
        });
        let manifest_path = manifests.join(format!("{stem}.manifest.json"));
        write_json(&manifest_path, &manifest)?;
        note(progress, brief_id, &group.label, "manifest", status);

        Ok(json!({
            "preset": group.preset,
            "platforms": group.platforms,
            "output": rel(self.dir, &output),
            "status": status,
            "envelope": envelope_rel,
            "manifest": rel(self.dir, &manifest_path),
        }))
    }

    /// `captions.export` as SRT in the render preset; `None` (with a receipt saying why) when the
    /// project cannot name exactly one transcript.
    fn export_captions(
        &self,
        out: &str,
        group: &Group,
        receipts: &mut Vec<Value>,
        progress: &mut dyn FnMut(&Value),
    ) -> Result<Option<Exported>, BatchError> {
        let source = match &self.captions {
            CaptionsPlan::Export(source) => source,
            CaptionsPlan::Skip(reason) => {
                receipts.push(receipt(
                    "captions",
                    "captions.export",
                    "skipped",
                    json!(reason),
                ));
                return Ok(None);
            }
        };
        let reply = self.host.call(
            "captions.export",
            &json!({
                "dir": path_str(self.dir),
                "source": source,
                "format": "srt",
                "preset": group.preset,
                "out": out,
            }),
            progress,
        )?;
        let path = PathBuf::from(
            reply["path"]
                .as_str()
                .ok_or_else(|| internal("captions.export reply has no path"))?,
        );
        let (hash, bytes) = hash_file(&path)?;
        receipts.push(receipt(
            "captions",
            "captions.export",
            "ok",
            json!({"source": source, "cues": reply["cues"], "path": rel(self.dir, &path)}),
        ));
        Ok(Some(Exported { path, hash, bytes }))
    }

    /// `media.thumbnail` of the render, copied next to the manifests so the envelope's hash keeps
    /// naming a file that exists after the cache evicts. `media.thumbnail` defaults a render's
    /// frame to 0 ms (it does not know a render's duration), so the frame is asked for 20% in,
    /// from the render record.
    fn make_thumbnail(
        &self,
        output: &Path,
        record: &Value,
        stem: &str,
        receipts: &mut Vec<Value>,
        progress: &mut dyn FnMut(&Value),
    ) -> Result<Thumb, BatchError> {
        let file_name = output
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| internal("render output has no file name"))?;
        let at_ms = record["duration_ms"].as_i64().unwrap_or(0).max(0) / 5;
        let reply = self.host.call(
            "media.thumbnail",
            &json!({
                "dir": path_str(self.dir),
                "render": file_name,
                "at_ms": at_ms,
                "width": self.config.thumbnail_width,
            }),
            progress,
        )?;
        let cached = PathBuf::from(
            reply["frames"][0]["path"]
                .as_str()
                .ok_or_else(|| internal("media.thumbnail reply has no frame"))?,
        );
        let kept = keep_image(&cached, &self.dir.join("exports").join("thumbnails"), stem)?;
        let probed = rightkit_review::render_qa::probe::probe(&self.tools, &kept.path)
            .map_err(|e| BatchError::new("probe_failed", e.to_string()))?;
        let video = probed
            .video
            .ok_or_else(|| internal("ffprobe found no image in the thumbnail"))?;
        receipts.push(receipt(
            "thumbnail",
            "media.thumbnail",
            "ok",
            json!({"at_ms": at_ms, "path": rel(self.dir, &kept.path), "mime_type": kept.mime}),
        ));
        Ok(Thumb {
            file: Exported {
                path: kept.path,
                hash: kept.blake3,
                bytes: kept.bytes,
            },
            mime: kept.mime,
            width: video.width,
            height: video.height,
        })
    }
}

fn video_clips(shown: &Value) -> u64 {
    shown["summary"]["video_clips"].as_u64().unwrap_or(0)
}

pub(crate) fn check(
    config: &DeliveryConfig,
    input: &Path,
    dir: Option<&Path>,
    host: &dyn DeliveryHost,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, BatchError> {
    let brief = load_brief(input)?;
    let plan = plan_brief(config, &brief)?;
    let needs_edit = match dir {
        Some(dir) => {
            let shown = host.call("project.show", &json!({"dir": path_str(dir)}), progress)?;
            Some(video_clips(&shown) == 0)
        }
        None => None,
    };
    let mut reply = json!({
        "status": "ok",
        "brief_id": brief.brief_id,
        "revision": brief.revision,
        "brief_type": enum_name(&brief.brief_type),
        "platforms": brief.platforms,
        "deliverables": brief.deliverables.iter().map(enum_name).collect::<Vec<_>>(),
        "plan": plan_json(&plan),
    });
    if let Some(needs_edit) = needs_edit {
        reply["needs_edit"] = json!(needs_edit);
    }
    Ok(reply)
}

pub(crate) struct Request<'a> {
    pub dir: &'a Path,
    pub input: &'a Path,
    pub job: Option<&'a str>,
    pub timeout_secs: Option<u64>,
    pub dry_run: bool,
}

pub(crate) fn run(
    config: &DeliveryConfig,
    request: Request<'_>,
    host: &dyn DeliveryHost,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, BatchError> {
    let Request {
        dir,
        input,
        job,
        timeout_secs,
        dry_run,
    } = request;
    let brief = load_brief(input)?;
    let plan = plan_brief(config, &brief)?;
    let (review_mode, policy_revision) = brief
        .review
        .as_ref()
        .and_then(|r| r.policy_revision.map(|revision| (r.mode, revision)))
        .ok_or_else(|| {
            BatchError::bad(
                "brief has no review.policyRevision; the delivery envelope requires one",
            )
        })?;
    let dir_arg = path_str(dir);
    let shown = host.call("project.show", &json!({"dir": dir_arg}), progress)?;
    let needs_edit = video_clips(&shown) == 0;
    if needs_edit {
        let sources = host.call("source.list", &json!({"dir": dir_arg}), progress)?;
        if sources["sources"].as_array().map_or(0, Vec::len) == 0 {
            return Err(BatchError::bad(
                "the project has no sources: add media first",
            ));
        }
    }
    let fps = envelope_fps(&shown)?;

    if dry_run {
        let renders: Vec<Value> = plan
            .groups
            .iter()
            .map(|g| {
                let output = dir
                    .join("renders")
                    .join(format!("{}.mp4", out_name(&brief, &g.label)));
                json!({"preset": g.preset, "platforms": g.platforms, "output": output.display().to_string()})
            })
            .collect();
        return Ok(json!({
            "dry_run": true,
            "would_edit": needs_edit,
            "would": {"command": "brief.run", "renders": renders, "skipped": skipped_json(&plan)},
        }));
    }

    // Sources but no edit: make one with `recipe.run`, for the formats this brief renders.
    // recipe.run has no edit-only mode, so it also renders those formats; those files are not
    // delivered. Every delivered file comes from this crate's own `render` call (its name and
    // record are what the envelope hashes), so a freshly edited revision is rendered twice. That
    // is accepted for v1.
    let mut edit: Option<Value> = None;
    let mut shown = shown;
    if needs_edit {
        let mut formats: Vec<String> = Vec::new();
        for g in &plan.groups {
            // A format is the aspect ratio as the envelope writes it.
            let format = enum_name(&aspect(parse_preset(g.preset)?));
            if !formats.contains(&format) {
                formats.push(format);
            }
        }
        let mut params = json!({"dir": dir_arg, "formats": formats});
        if let Some(job) = job {
            params["job"] = json!(format!("{job}-edit"));
        }
        note(progress, &brief.brief_id, "edit", "edit", "start");
        let made = host.call("recipe.run", &params, progress).map_err(|e| {
            note(progress, &brief.brief_id, "edit", "edit", "failed");
            BatchError::new(&e.code, format!("the edit could not be made: {e}"))
        })?;
        note(progress, &brief.brief_id, "edit", "edit", "ok");
        shown = host.call("project.show", &json!({"dir": dir_arg}), progress)?;
        if video_clips(&shown) == 0 {
            return Err(internal(
                "recipe.run finished but the timeline still holds no video clips",
            ));
        }
        edit = Some(receipt(
            "edit",
            "recipe.run",
            "ok",
            json!({"formats": formats, "status": made["status"], "renders": made["renders"]}),
        ));
    }

    let listed = host.call("source.list", &json!({"dir": dir_arg}), progress)?;
    let runner = Run {
        config,
        host,
        brief: &brief,
        dir,
        tools: host.qa_tools()?,
        policy_revision,
        review_mode,
        fps,
        project_name: shown["project"]["name"]
            .as_str()
            .unwrap_or("project")
            .to_string(),
        captions: captions_plan(&shown, &listed),
        timeout_secs,
        edit,
    };
    let mut deliverables = Vec::with_capacity(plan.groups.len());
    let mut delivered = 0usize;
    for (index, group) in plan.groups.iter().enumerate() {
        let group_job = match (job, plan.groups.len()) {
            (Some(job), 1) => Some(job.to_string()),
            (Some(job), _) => Some(format!("{job}-{}", index + 1)),
            (None, _) => None,
        };
        let row = runner.deliver(group, group_job, progress)?;
        if row["status"] == "delivered" {
            delivered += 1;
        }
        deliverables.push(row);
    }
    if deliverables
        .iter()
        .any(|row| row["status"] == "awaiting_approval")
    {
        return Err(BatchError::new(
            EYES_APPROVAL_REQUIRED,
            format!(
                "review.mode needs a person to approve these renders, so no envelope was written; see the manifests under {}",
                dir.join("exports").join("manifests").display()
            ),
        ));
    }
    Ok(json!({
        "status": if delivered == plan.groups.len() { "done" } else { "partial" },
        "brief_id": brief.brief_id,
        "revision": brief.revision,
        "edited": runner.edit.is_some(),
        "deliverables": deliverables,
        "skipped": skipped_json(&plan),
    }))
}

#[cfg(test)]
mod tests {
    use super::{delivery_status, ReviewMode};

    #[test]
    fn a_manual_review_brief_is_never_enveloped_without_a_person() {
        assert_eq!(
            delivery_status(ReviewMode::Manual, true),
            "awaiting_approval"
        );
        assert_eq!(
            delivery_status(ReviewMode::AutoWhenClean, true),
            "delivered"
        );
        assert_eq!(delivery_status(ReviewMode::None, true), "delivered");
        assert_eq!(
            delivery_status(ReviewMode::AutoWhenClean, false),
            "failed_qa"
        );
    }
}
