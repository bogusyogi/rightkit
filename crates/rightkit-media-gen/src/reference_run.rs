//! One locked image-to-image run on one reference image: a chosen style fills the host's prompt,
//! the run is priced, the app's one-time approval allows the upload, one paid job is created and
//! a request record is written.
//!
//! Styles, prompt, locks, names and folders are the host's data.
//!
//! One job per request: before a job is created its request id is written to
//! [`ReferenceRun::pending_dir`], keyed by the request and the image's bytes, and removed only
//! after the record is written. A run that finds a job under a pending id writes the record for
//! that job and creates none, whatever `request_id` it carries.
//!
//! A `request_id` stands for one request for good: repeating it answers with its job, and using it
//! for another image or style fails `request_id_conflict`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::host::approval::{input_hash, TOKEN_FIELDS};
use crate::library::sha256_hex;
use crate::providers::{self, Provider};
use crate::reference_sources::ReferenceSources;
use crate::{api, store, Context, GenError, GenResult};

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Style {
    pub id: String,
    pub label: String,
    pub prompt_fragment: String,
}

/// What a run may not change.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Locks {
    pub provider: String,
    pub model: String,
    pub model_label: String,
    pub aspect: String,
    pub resolution: String,
    pub brand: String,
}

/// The prompt's lines, joined by one space; a line that is exactly `{style}` is the style's text.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Prompt {
    pub lines: Vec<String>,
}

/// Names written into the request record.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct RecordNames {
    pub mode: String,
    pub intent: String,
    pub route_label: String,
    pub execution_mode: String,
}

impl Default for RecordNames {
    fn default() -> Self {
        Self {
            mode: "image_to_image".into(),
            intent: "default".into(),
            route_label: "Default".into(),
            execution_mode: "approved_run".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Workflow {
    pub kind: String,
    pub notes_prefix: String,
    pub default_style: String,
    pub default_project_slug: String,
    pub locks: Locks,
    pub prompt: Prompt,
    pub styles: Vec<Style>,
    pub record: RecordNames,
}

impl Workflow {
    pub fn style(&self, id: &str) -> GenResult<&Style> {
        self.styles.iter().find(|s| s.id == id).ok_or_else(|| {
            let ids: Vec<&str> = self.styles.iter().map(|s| s.id.as_str()).collect();
            GenError::new(
                "invalid_input",
                format!(
                    "Unsupported style \"{id}\". Pick one of: {}",
                    ids.join(", ")
                ),
            )
        })
    }

    pub fn prompt_for(&self, style_id: &str) -> GenResult<String> {
        let style = self.style(style_id)?;
        Ok(self
            .prompt
            .lines
            .iter()
            .map(|line| {
                if line == "{style}" {
                    style.prompt_fragment.as_str()
                } else {
                    line.as_str()
                }
            })
            .collect::<Vec<_>>()
            .join(" "))
    }
}

fn slugify(value: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in value.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let slug: String = out.trim_matches('-').chars().take(60).collect();
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        fallback.to_string()
    } else {
        slug
    }
}

/// A run that may have created its job and has not written its record.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pending {
    request_id: String,
    /// File name of the record in the records folder.
    record: String,
    created_at: String,
}

/// What a request id was used for. Kept for good.
#[derive(Debug, Serialize, Deserialize)]
struct Used {
    /// Hash of the request and the image's bytes.
    content: String,
    /// The job that answers the id (under another id, when an earlier job answered it) and its
    /// record.
    job: Pending,
}

fn unreadable(path: &Path, why: &str) -> GenError {
    GenError::new(
        "record_unreadable",
        format!("{} cannot be read: {why}", path.display()),
    )
}

/// `None` when there is no note. A note that cannot be read or understood stops the run: it may
/// stand for a job already paid for.
fn read_note<T: serde::de::DeserializeOwned>(path: &Path) -> GenResult<Option<T>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unreadable(path, &e.to_string())),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| unreadable(path, &e.to_string()))
}

impl Pending {
    fn checked(self, path: &Path) -> GenResult<Self> {
        let plain_name =
            Path::new(&self.record).file_name() == Some(std::ffi::OsStr::new(&self.record));
        if self.request_id.is_empty() || !plain_name {
            return Err(unreadable(path, "it names no job or no record"));
        }
        Ok(self)
    }

    fn read(path: &Path) -> GenResult<Option<Self>> {
        read_note::<Self>(path)?
            .map(|p| p.checked(path))
            .transpose()
    }
}

/// The job stored under `request_id`, as `generate` answers for one it already has.
fn job_under(db: &store::Db, request_id: &str) -> GenResult<Option<Value>> {
    let (jobs, _) = store::list_jobs(db, 1, Some(request_id), None)?;
    Ok(jobs.first().map(|job| {
        json!({
            "job_id": job.job_id,
            "status": job.status,
            "est_usd": job.est_usd,
            "request_id": job.request_id,
            "deduplicated": true,
        })
    }))
}

fn write_json(path: &Path, value: &impl Serialize) -> GenResult<()> {
    let io = |e: String| GenError::new("io", e);
    if let Some(dir) = path.parent() {
        rightkit_fs::ensure_private_dir(dir).map_err(|e| io(e.to_string()))?;
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| io(e.to_string()))?;
    rightkit_fs::atomic_write(path, &bytes).map_err(|e| io(e.to_string()))
}

/// The host's data and folders for one workflow.
#[derive(Debug, Clone, Copy)]
pub struct ReferenceRun<'a> {
    pub sources: &'a ReferenceSources,
    pub workflow: &'a Workflow,
    /// The saved folder list (see [`ReferenceSources::settings_set`]).
    pub settings: &'a Path,
    /// Where request records are written.
    pub records_dir: &'a Path,
    /// Where unfinished runs are noted. Keep it across restarts.
    pub pending_dir: &'a Path,
}

impl ReferenceRun<'_> {
    /// `{status:"draft", request, workflow}` for `{source_path, style?, project_slug?,
    /// request_id?}`. Sends nothing.
    pub fn draft(&self, ctx: &Context, input: &Value) -> GenResult<Value> {
        let text = |key: &str| input.get(key).and_then(Value::as_str);
        let flow = self.workflow;
        let style = flow.style(text("style").unwrap_or(&flow.default_style))?;
        let source = self
            .sources
            .check_source(ctx, self.settings, text("source_path").unwrap_or(""))?
            .to_string_lossy()
            .into_owned();
        let slug = slugify(
            text("project_slug").unwrap_or(""),
            &flow.default_project_slug,
        );
        let locks = &flow.locks;
        let mut request = json!({
            "kind": "image",
            "provider": locks.provider,
            "model": locks.model,
            "prompt": flow.prompt_for(&style.id)?,
            "params": {
                "aspect": locks.aspect,
                "resolution": locks.resolution,
                "image_urls": [source],
            },
        });
        if let Some(id) = text("request_id").filter(|s| !s.is_empty()) {
            request["request_id"] = json!(id);
        }
        Ok(json!({
            "status": "draft",
            "request": request,
            "workflow": {
                "kind": flow.kind,
                "style": style.id,
                "style_label": style.label,
                "locked_model": locks.model_label,
                "locked_aspect": locks.aspect,
                "locked_resolution": locks.resolution,
                "project_slug": slug,
                "brand": locks.brand,
                "source_path": source,
                "notes": format!("{} · {}", flow.notes_prefix, style.label),
            },
        }))
    }

    /// The draft with its estimate. Submits, uploads and records nothing.
    pub fn preflight(&self, ctx: &Context, input: &Value) -> GenResult<Value> {
        self.preflight_with(ctx, &providers::registry(), input)
    }

    pub fn preflight_with(
        &self,
        ctx: &Context,
        providers: &[Box<dyn Provider>],
        input: &Value,
    ) -> GenResult<Value> {
        let mut draft = self.draft(ctx, input)?;
        let estimate = api::generate_with(ctx, providers, &draft["request"], true)?;
        draft["est_usd"] = estimate["est_usd"].clone();
        if estimate["requires_fal_upload_confirmation"] == true {
            draft["requires_fal_upload_confirmation"] = json!(true);
            draft["local_references"] = estimate["local_references"].clone();
        }
        Ok(draft)
    }

    /// Create the one paid job and write its record. With `dry_run` (the argument or
    /// `input.dry_run`) it is [`ReferenceRun::preflight`].
    ///
    /// The upload needs the app's one-time token (`approval_token`, `approval_nonce` in `input`);
    /// without it the call fails `upload_confirmation_required`, naming the approval and the
    /// request to approve. `record_failed` means the job exists (`details.job`) and running again
    /// writes its record.
    pub fn run(&self, ctx: &Context, input: &Value, dry_run: bool) -> GenResult<Value> {
        self.run_with(ctx, &providers::registry(), input, dry_run)
    }

    pub fn run_with(
        &self,
        ctx: &Context,
        providers: &[Box<dyn Provider>],
        input: &Value,
        dry_run: bool,
    ) -> GenResult<Value> {
        // Only an absent, null or false `dry_run` pays: `"true"` or `1` must not submit.
        let live = matches!(
            input.get("dry_run"),
            None | Some(Value::Null | Value::Bool(false))
        );
        if dry_run || !live {
            return self.preflight_with(ctx, providers, input);
        }
        let mut draft = self.draft(ctx, input)?;
        let mut request = draft["request"].clone();
        let asked_id = request
            .as_object_mut()
            .and_then(|o| o.remove("request_id"))
            .and_then(|v| v.as_str().map(String::from));

        rightkit_fs::ensure_private_dir(self.pending_dir)
            .map_err(|e| GenError::new("io", e.to_string()))?;
        let _one_at_a_time = rightkit_fs::FileLock::acquire(
            &self.pending_dir.join(".lock"),
            &rightkit_fs::LockOptions::wait(Duration::from_secs(30)),
        )
        .map_err(|e| GenError::new("busy", e.to_string()))?;
        let image = draft["workflow"]["source_path"]
            .as_str()
            .unwrap_or_default();
        let image = rightkit_fs::digest::sha256_file(Path::new(image))
            .map_err(|e| GenError::new("io", e.to_string()))?;
        let content = input_hash(&json!({"request": request, "image": image}));
        let pending_path = self.pending_dir.join(format!("{content}.json"));
        let db = store::open(ctx)?;

        // The caller's id may already have its job.
        if let Some(id) = asked_id.as_deref() {
            let used_path = self.used_path(id);
            let conflict = || {
                GenError::new(
                    "request_id_conflict",
                    format!("request_id {id} already belongs to another request"),
                )
            };
            match read_note::<Used>(&used_path)? {
                Some(used) => {
                    // Checked with or without a job: a refused run leaves the id and its pending note
                    // bound to one image, and another image must not take that id over.
                    if used.content != content {
                        return Err(conflict());
                    }
                    let note = used.job.checked(&used_path)?;
                    if let Some(job) = job_under(&db, &note.request_id)? {
                        return self.record(draft, job, &note, &pending_path, Some(id));
                    }
                }
                // A job this workflow did not make: what it was for cannot be told.
                None if job_under(&db, id)?.is_some() => return Err(conflict()),
                None => {}
            }
        }

        // A record that exists closes its pending note, even one that could not be removed.
        let earlier =
            Pending::read(&pending_path)?.filter(|p| !self.records_dir.join(&p.record).exists());
        if let Some(note) = &earlier {
            if let Some(job) = job_under(&db, &note.request_id)? {
                // Bound before the note is closed: a repeat of this id must find this job.
                if let Some(id) = asked_id.as_deref() {
                    let used = Used {
                        content,
                        job: note.clone(),
                    };
                    write_json(&self.used_path(id), &used)?;
                }
                return self.record(draft, job, note, &pending_path, asked_id.as_deref());
            }
        }

        // No job yet, so the caller's id stands; an earlier one serves only a caller without.
        let request_id = asked_id
            .or_else(|| earlier.map(|p| p.request_id))
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let created_at = store::now();
        let stamp: String = created_at
            .chars()
            .filter(char::is_ascii_digit)
            .take(14)
            .collect();
        let slug = draft["workflow"]["project_slug"]
            .as_str()
            .unwrap_or_default();
        let id_hash = sha256_hex(request_id.as_bytes());
        let pending = Pending {
            record: format!("image-{stamp}-{slug}-{}.json", &id_hash[..8]),
            request_id,
            created_at,
        };
        // Written before the job exists: if either fails, nothing is submitted.
        let used = Used {
            content,
            job: pending.clone(),
        };
        write_json(&self.used_path(&pending.request_id), &used)?;
        write_json(&pending_path, &pending)?;

        request["request_id"] = json!(pending.request_id);
        draft["request"] = request.clone();
        // The token goes to the engine only, never into the draft or the record.
        for field in TOKEN_FIELDS {
            if let Some(value) = input.get(field) {
                request[field] = value.clone();
            }
        }
        let job = api::generate_with(ctx, providers, &request, false)?;
        self.record(draft, job, &pending, &pending_path, None)
    }

    fn used_path(&self, request_id: &str) -> PathBuf {
        self.pending_dir
            .join(format!("id-{}.json", sha256_hex(request_id.as_bytes())))
    }

    /// Write the job's record, unless it is there, and close its pending note. `asked` is the
    /// caller's id when an earlier job answers it: the record keeps the job's, the answer the
    /// caller's.
    fn record(
        &self,
        mut draft: Value,
        job: Value,
        pending: &Pending,
        pending_path: &Path,
        asked: Option<&str>,
    ) -> GenResult<Value> {
        draft["status"] = json!("submitted");
        draft["job"] = job;
        draft["request"]["request_id"] = json!(pending.request_id);
        let path: PathBuf = self.records_dir.join(&pending.record);
        if !path.is_file() {
            write_json(&path, &self.manifest(&draft, pending, &path)).map_err(|e| {
                let mut failed = GenError::new(
                    "record_failed",
                    format!(
                        "The job was created but its record could not be written: {}. Run again \
                         to write it; no second job is created.",
                        e.message
                    ),
                );
                failed.details = Some(json!({"job": draft["job"]}));
                failed
            })?;
        }
        // Another run's note for the same content is not this one's to close.
        if Pending::read(pending_path)
            .ok()
            .flatten()
            .is_some_and(|p| p.request_id == pending.request_id)
        {
            let _ = std::fs::remove_file(pending_path);
        }
        if let Some(id) = asked {
            draft["request"]["request_id"] = json!(id);
        }
        draft["manifest_path"] = json!(path.to_string_lossy());
        Ok(draft)
    }

    fn manifest(&self, draft: &Value, pending: &Pending, path: &Path) -> Value {
        let w = &draft["workflow"];
        let locks = &self.workflow.locks;
        let names = &self.workflow.record;
        json!({
            "schema_version": "1.0.0",
            "draft_id": pending.record.trim_end_matches(".json"),
            "status": "submitted",
            "execution_mode": names.execution_mode,
            "created_at": pending.created_at,
            "job_id": draft["job"]["job_id"],
            "request": {
                "mode": names.mode,
                "brand": w["brand"],
                "project_slug": w["project_slug"],
                "intent": names.intent,
                "aspect": locks.aspect,
                "prompt": draft["request"]["prompt"],
                "references": [w["source_path"]],
                "resolution": locks.resolution,
                "quality": Value::Null,
                "negativePrompt": Value::Null,
                "style": Value::Null,
                "size": Value::Null,
                "image_size": Value::Null,
                "notes": w["notes"],
                "generation_params": {
                    "resolution": locks.resolution,
                    "aspect": locks.aspect,
                    "references": [w["source_path"]],
                },
                "workflow": {
                    "kind": w["kind"],
                    "style": w["style"],
                    "style_label": w["style_label"],
                    "locked_model": w["locked_model"],
                    "locked_aspect": w["locked_aspect"],
                    "locked_resolution": w["locked_resolution"],
                    "source_path": w["source_path"],
                },
            },
            "engine_request": draft["request"],
            "route": {
                "intent": names.intent,
                "provider": draft["request"]["provider"],
                "model": draft["request"]["model"],
                "label": names.route_label,
            },
            "manifest_path": path.to_string_lossy(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{
        Durations, GenRequest, Kind, ModelInfo, Output, PollOutcome, ProviderError, SubmitOutcome,
    };
    use crate::reference_sources::{KindRule, Root};

    /// Prices a request and is never asked to run it: these tests create jobs and drive none.
    struct Priced(&'static [ModelInfo]);

    impl Provider for Priced {
        fn id(&self) -> &'static str {
            self.0[0].provider
        }
        fn models(&self) -> &'static [ModelInfo] {
            self.0
        }
        fn needs_key(&self) -> bool {
            false
        }
        fn estimate_usd(&self, _r: &GenRequest) -> Result<f64, ProviderError> {
            Ok(0.01)
        }
        fn submit(&self, _r: &GenRequest, _k: &str) -> Result<SubmitOutcome, ProviderError> {
            Err(ProviderError::new("nope", "not run here", false))
        }
        fn poll(&self, _r: &GenRequest, _id: &str, _k: &str) -> Result<PollOutcome, ProviderError> {
            Err(ProviderError::new("nope", "not run here", false))
        }
        fn test_key(&self, _k: &str) -> Result<(), ProviderError> {
            Ok(())
        }
        fn fetch(&self, _o: &Output) -> Result<(Vec<u8>, String), ProviderError> {
            Err(ProviderError::new("nope", "no network", false))
        }
    }

    const fn model(provider: &'static str) -> ModelInfo {
        ModelInfo {
            provider,
            model: "m",
            kind: Kind::Image,
            label: "Fake",
            est_usd: 0.01,
            durations: Durations::NONE,
        }
    }

    /// No upload: the local path is stored as it is.
    static PLAIN: [ModelInfo; 1] = [model("fake-plain")];
    /// The provider id whose local references need an upload approval.
    static UPLOADS: [ModelInfo; 1] = [model("nanobanana")];

    struct Host {
        dir: PathBuf,
        ctx: Context,
        sources: ReferenceSources,
        workflow: Workflow,
    }

    impl Host {
        fn new(provider: &str) -> Self {
            let dir = crate::test_store::test_temp_dir()
                .join(format!("rightkit-refrun-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(dir.join("in")).unwrap();
            std::fs::write(dir.join("in").join("page.png"), b"x").unwrap();
            let sources = ReferenceSources {
                rules: vec![KindRule {
                    kind: "flat".into(),
                    ..KindRule::default()
                }],
                default_roots: vec![Root {
                    path: dir.join("in").to_string_lossy().into_owned(),
                    kind: "flat".into(),
                }],
                ..ReferenceSources::default()
            };
            let workflow = Workflow {
                default_style: "one".into(),
                locks: Locks {
                    provider: provider.into(),
                    model: "m".into(),
                    ..Locks::default()
                },
                prompt: Prompt {
                    lines: vec!["Do it.".into(), "{style}".into()],
                },
                styles: vec![Style {
                    id: "one".into(),
                    label: "One".into(),
                    prompt_fragment: "Softly.".into(),
                }],
                ..Workflow::default()
            };
            Self {
                ctx: Context::new(dir.join("data")),
                dir,
                sources,
                workflow,
            }
        }

        fn run(&self, model: &'static [ModelInfo], input: Value, dry: bool) -> GenResult<Value> {
            let settings = self.dir.join("roots.json");
            let records = self.dir.join("records");
            let pending = self.dir.join("pending");
            let providers: Vec<Box<dyn Provider>> = vec![Box::new(Priced(model))];
            ReferenceRun {
                sources: &self.sources,
                workflow: &self.workflow,
                settings: &settings,
                records_dir: &records,
                pending_dir: &pending,
            }
            .run_with(&self.ctx, &providers, &input, dry)
        }

        fn input(&self) -> Value {
            json!({"source_path": self.dir.join("in").join("page.png").to_string_lossy()})
        }

        fn jobs(&self) -> usize {
            let db = store::open(&self.ctx).unwrap();
            store::list_jobs(&db, 10, None, None).unwrap().0.len()
        }
    }

    impl Drop for Host {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_dry_run_submits_and_records_nothing() {
        let host = Host::new("fake-plain");
        let out = host.run(&PLAIN, host.input(), true).unwrap();
        assert_eq!(out["status"], "draft");
        assert_eq!(out["request"]["prompt"], "Do it. Softly.");
        for value in [json!(true), json!("true"), json!(1)] {
            let mut asked = host.input();
            asked["dry_run"] = value;
            assert_eq!(host.run(&PLAIN, asked, false).unwrap()["status"], "draft");
        }
        assert_eq!(host.jobs(), 0);
        assert!(!host.dir.join("records").exists() && !host.dir.join("pending").exists());
    }

    #[test]
    fn a_failed_record_write_never_leads_to_a_second_job() {
        let host = Host::new("fake-plain");
        // A file where the records folder belongs: the job is created, the record cannot be.
        std::fs::write(host.dir.join("records"), b"").unwrap();
        let first = host.run(&PLAIN, host.input(), false).unwrap_err();
        assert_eq!(first.code, "record_failed");
        let job_id = first.details.unwrap()["job"]["job_id"].clone();
        std::fs::remove_file(host.dir.join("records")).unwrap();
        // The retry carries a new request id, as a second click does.
        let mut again = host.input();
        again["request_id"] = json!("another");
        let out = host.run(&PLAIN, again.clone(), false).unwrap();
        assert_eq!(out["job"]["job_id"], job_id);
        assert_eq!(out["request"]["request_id"], "another");
        assert!(Path::new(out["manifest_path"].as_str().unwrap()).is_file());
        // Its answer may be lost: the same id again is still that job.
        let repeat = host.run(&PLAIN, again, false).unwrap();
        assert_eq!(repeat["job"]["job_id"], job_id);
        assert_eq!(repeat["manifest_path"], out["manifest_path"]);
        assert_eq!(host.jobs(), 1);
        // Once recorded, the next run is a new one.
        let next = host.run(&PLAIN, host.input(), false).unwrap();
        assert_ne!(next["job"]["job_id"], job_id);
        assert_eq!(host.jobs(), 2);
    }

    #[test]
    fn a_request_id_stands_for_one_image_and_style() {
        let mut host = Host::new("fake-plain");
        host.workflow.styles.push(Style {
            id: "two".into(),
            label: "Two".into(),
            prompt_fragment: "Boldly.".into(),
        });
        let mut input = host.input();
        input["request_id"] = json!("id-1");
        let first = host.run(&PLAIN, input.clone(), false).unwrap();
        let again = host.run(&PLAIN, input.clone(), false).unwrap();
        assert_eq!(again["job"]["job_id"], first["job"]["job_id"]);

        let mut style = input.clone();
        style["style"] = json!("two");
        let refused = host.run(&PLAIN, style, false).unwrap_err();
        assert_eq!(refused.code, "request_id_conflict");

        let other = host.dir.join("in").join("other.png");
        std::fs::write(&other, b"y").unwrap();
        let mut image = input.clone();
        image["source_path"] = json!(other.to_string_lossy());
        let refused = host.run(&PLAIN, image, false).unwrap_err();
        assert_eq!(refused.code, "request_id_conflict");

        // The same path with other bytes is another image.
        std::fs::write(host.dir.join("in").join("page.png"), b"z").unwrap();
        let refused = host.run(&PLAIN, input, false).unwrap_err();
        assert_eq!(refused.code, "request_id_conflict");
        assert_eq!(host.jobs(), 1);
    }

    #[test]
    fn a_run_that_made_no_job_does_not_replace_the_next_id() {
        let host = Host::new("nanobanana");
        for id in ["first", "second"] {
            let mut input = host.input();
            input["request_id"] = json!(id);
            let refused = host.run(&UPLOADS, input, false).unwrap_err();
            assert_eq!(refused.code, "upload_confirmation_required");
            assert_eq!(refused.details.unwrap()["request"]["request_id"], id);
        }
        assert_eq!(host.jobs(), 0);
    }

    #[test]
    fn a_refused_id_is_not_free_for_another_image() {
        let host = Host::new("nanobanana");
        let mut input = host.input();
        input["request_id"] = json!("id-1");
        host.run(&UPLOADS, input.clone(), false).unwrap_err();
        std::fs::write(host.dir.join("in").join("page.png"), b"z").unwrap();
        let refused = host.run(&PLAIN, input, false).unwrap_err();
        assert_eq!(refused.code, "request_id_conflict");
        assert_eq!(host.jobs(), 0);
    }

    #[test]
    fn a_boolean_approves_no_upload() {
        let host = Host::new("nanobanana");
        let mut input = host.input();
        input["confirm_fal_upload"] = json!(true);
        let refused = host.run(&UPLOADS, input, false).unwrap_err();
        assert_eq!(refused.code, "upload_confirmation_required");
        assert_eq!(refused.details.unwrap()["approval"]["kind"], "fal_upload");
        assert_eq!(host.jobs(), 0);
    }
}
