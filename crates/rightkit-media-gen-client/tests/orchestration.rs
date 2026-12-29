//! Submission, recovery and import through `Orchestrator`, against an in-process stand-in for the
//! generation engine (the public `Runner` trait). The stand-in only answers the engine's JSON
//! contract. Assertions read files, the journal and the results the orchestrator returns.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_engine_host::call::CallError;
use rightkit_fs::digest::sha256_bytes;
use rightkit_media_gen_client::orchestrator::{Orchestrator, WaitOptions};
use rightkit_media_gen_client::{
    Commit, Error, GenerateSpec, JobListQuery, MediaKind, ProcessRunner, RawOutput, Recovery,
    RequestEntry, RequestState, Runner,
};
use serde_json::{json, Value};
use tempfile::TempDir;

const PAYLOAD: &[u8] = b"generated image bytes for the import tests";

/// What the stand-in engine answers. Tests change it through `Fake::set`.
struct State {
    contract: u64,
    hidden: Vec<String>,
    durations: bool,
    asset_path: PathBuf,
    resolved: Option<PathBuf>,
    bad_sha: bool,
    ack_fails: bool,
    nope_accepted: bool,
    /// `generate` refuses with this code before it creates a job.
    refusal: Option<&'static str>,
    crash_next_generate: bool,
    running: bool,
    clean_on_ack: bool,
    /// A new job runs, logs progress on each `job status` and finishes on the second one.
    progress: bool,
    /// The most rows `job list` returns, whatever the caller asks for.
    list_cap: Option<usize>,
    /// `asset resolve` no longer knows any asset.
    forgotten: bool,
    /// The engine's probe could not read the asset.
    null_media: bool,
    jobs: Vec<Job>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            contract: 2,
            hidden: Vec::new(),
            durations: false,
            asset_path: PathBuf::new(),
            resolved: None,
            bad_sha: false,
            ack_fails: false,
            nope_accepted: false,
            refusal: None,
            crash_next_generate: false,
            running: false,
            clean_on_ack: false,
            progress: false,
            list_cap: None,
            forgotten: false,
            null_media: false,
            jobs: Vec::new(),
        }
    }
}

struct Job {
    id: String,
    request_id: String,
    status: String,
    acked_by: Option<String>,
    cleaned: bool,
    prompt: String,
    error: Value,
    events: Vec<Value>,
}

/// The stand-in engine. A job completes at once unless `running` or `progress` is set.
#[derive(Clone, Default)]
struct Fake(Arc<Mutex<State>>);

impl Fake {
    fn set(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.0.lock().unwrap());
    }
}

impl Runner for Fake {
    fn run(&self, words: &[&str], input: Option<&str>) -> Result<RawOutput, CallError> {
        let input: Value = match input {
            Some(text) => serde_json::from_str(text).expect("the orchestrator sends JSON"),
            None => json!({}),
        };
        let mut st = self.0.lock().unwrap();
        let stderr = match words {
            ["job", "status", id] if st.progress => {
                format!("{}\n", progress_line(id, "running", "engine"))
            }
            _ => String::new(),
        };
        let stdout = answer(&mut st, words, &input);
        Ok(RawOutput {
            stdout,
            stderr,
            code: Some(0),
        })
    }
}

fn answer(st: &mut State, words: &[&str], input: &Value) -> String {
    match words {
        ["doctor"] => doctor(st),
        ["models"] => models(st),
        ["generate", _] | ["media", "generate", _] => generate(st, input),
        ["job", "status", "--request-id", rid] => status_by_request(st, rid),
        ["job", "status", id] => status(st, id, input),
        ["job", "list"] => list(st, input),
        ["job", "result", id] => result(st, id),
        ["job", "ack", id] => ack(st, id, input),
        ["job", "cancel", id] => cancel(st, id),
        ["asset", "resolve", id] => resolve(st, id),
        _ => error("unknown_command", "not part of this stand-in"),
    }
}

fn error(code: &str, message: &str) -> String {
    json!({"error": {"code": code, "message": message}}).to_string()
}

fn doctor(st: &State) -> String {
    let mut names: Vec<String> = [
        "generate",
        "job.status",
        "job.result",
        "job.list",
        "job.ack",
        "asset.resolve",
        "progress.ndjson",
        "models",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if st.durations {
        names.push("models.durations".to_string());
    }
    let capabilities: Vec<Value> = names
        .into_iter()
        .filter(|n| !st.hidden.contains(n))
        .map(|n| json!({"name": n, "version": 1}))
        .collect();
    json!({
        "app_version": "0.0.0-test",
        "contract_version": st.contract,
        "capabilities": capabilities,
        "commands": [],
        "readiness": {},
    })
    .to_string()
}

fn models(st: &State) -> String {
    let image = json!({"provider": "fake", "model": "fake-img", "kind": "image",
        "label": "Fake image", "est_usd": 0.01});
    let mut veo = json!({"provider": "fal", "model": "fal-ai/veo3.1/fast", "kind": "video",
        "label": "Veo 3.1 Fast text-to-video (4 s, no audio, $0.10/s)", "est_usd": 0.4});
    let mut wan = json!({"provider": "wavespeed", "model": "wan-ultra", "kind": "video",
        "label": "Wan 2.2 480p ultra-fast (5 or 8 s, $0.01/s)", "est_usd": 0.05});
    let mut kling = json!({"provider": "wavespeed", "model": "kling-3-pro", "kind": "video",
        "label": "Kling 3.0 Pro (3-15 s, first+last frame, $0.112/s)", "est_usd": 0.56});
    if st.durations {
        veo["durations_s"] = json!([4, 6, 8]);
        veo["default_duration_s"] = json!(4);
        wan["durations_s"] = json!([5, 8]);
        wan["default_duration_s"] = json!(5);
        kling["min_duration_s"] = json!(3);
        kling["max_duration_s"] = json!(15);
        kling["default_duration_s"] = json!(5);
    }
    // Its length follows the input audio: a range and no default.
    let mut talk = json!({"provider": "wavespeed", "model": "infinitetalk", "kind": "video",
        "label": "InfiniteTalk (length follows the audio)", "est_usd": 0.3});
    if st.durations {
        talk["min_duration_s"] = json!(3);
        talk["max_duration_s"] = json!(600);
    }
    json!([image, veo, wan, kling, talk]).to_string()
}

fn job_view(job: &Job) -> Value {
    json!({
        "job_id": job.id,
        "request_id": job.request_id,
        "status": job.status,
        "attempts": 1,
        "est_usd": 0.02,
        "actual_usd": 0.021,
        "error": job.error,
        "acked_by": job.acked_by,
        "acked_at": job.acked_by.as_ref().map(|_| "2026-10-05T00:01:00Z"),
        "request": {"prompt": job.prompt},
        "progress": job.events.last(),
    })
}

fn progress_line(id: &str, status: &str, stage: &str) -> Value {
    json!({"event": "job.progress", "job_id": id, "status": status, "stage": stage,
        "attempt": 1, "at": "2026-10-05T00:00:00Z"})
}

fn generate(st: &mut State, input: &Value) -> String {
    let model = input["model"].as_str().unwrap_or("");
    let rid = input["request_id"].as_str().unwrap_or("").to_string();
    if let Some(code) = st.refusal {
        return error(code, "refused before a job");
    }
    if model == "nope" && !st.nope_accepted {
        return error("unknown_model", "no such model");
    }
    if let Some(job) = st.jobs.iter().find(|j| j.request_id == rid) {
        return json!({"job_id": job.id, "status": job.status, "est_usd": 0.02,
            "request_id": rid, "deduplicated": true})
        .to_string();
    }
    let id = format!("job-{}", st.jobs.len() + 1);
    st.jobs.push(Job {
        id: id.clone(),
        request_id: rid.clone(),
        status: if st.running || st.progress {
            "running"
        } else {
            "complete"
        }
        .to_string(),
        acked_by: None,
        cleaned: false,
        prompt: input["prompt"].as_str().unwrap_or("").to_string(),
        error: Value::Null,
        events: Vec::new(),
    });
    if std::mem::take(&mut st.crash_next_generate) {
        // The job exists, but the engine died before its reply reached us.
        return String::new();
    }
    json!({"job_id": id, "status": "submitted", "est_usd": 0.02,
        "request_id": rid, "deduplicated": false})
    .to_string()
}

/// The progress log comes with the record only when the caller asks for `events`.
fn status(st: &mut State, id: &str, input: &Value) -> String {
    let progress = st.progress;
    let Some(job) = st.jobs.iter_mut().find(|j| j.id == id) else {
        return error("not_found", "no such job");
    };
    if progress && job.status == "running" {
        let done = !job.events.is_empty();
        if done {
            job.status = "complete".to_string();
        }
        let stage = if done { "complete" } else { "polling" };
        let event = progress_line(&job.id, &job.status, stage);
        job.events.push(event);
    }
    let mut view = job_view(job);
    if input["events"] == true {
        view["events"] = json!(job.events);
    }
    view.to_string()
}

/// Newest first, filtered and cut as asked; `truncated` says that rows were left out.
fn list(st: &State, input: &Value) -> String {
    let asked = input["limit"].as_u64().unwrap_or(50) as usize;
    let limit = asked.min(st.list_cap.unwrap_or(500));
    let mut rows: Vec<Value> = st
        .jobs
        .iter()
        .rev()
        .filter(|j| {
            input["request_id"]
                .as_str()
                .is_none_or(|r| j.request_id == r)
        })
        .filter(|j| input["status"].as_str().is_none_or(|s| j.status == s))
        .map(job_view)
        .collect();
    let truncated = rows.len() > limit;
    rows.truncate(limit);
    json!({"jobs": rows, "truncated": truncated}).to_string()
}

fn status_by_request(st: &State, rid: &str) -> String {
    match st.jobs.iter().find(|j| j.request_id == rid) {
        Some(job) => job_view(job).to_string(),
        None => error("job_not_found", "no job for this request"),
    }
}

fn result(st: &State, id: &str) -> String {
    let Some(job) = st.jobs.iter().find(|j| j.id == id) else {
        return error("not_found", "no such job");
    };
    if job.cleaned {
        return error(
            "result_cleaned",
            "result was cleaned up after acknowledgement",
        );
    }
    if job.status == "cancelled" {
        return error("job_not_successful", "job is cancelled");
    }
    if job.status != "complete" {
        return error("not_ready", &format!("job is {}", job.status));
    }
    let sha = if st.bad_sha {
        "0".repeat(64)
    } else {
        sha256_bytes(PAYLOAD)
    };
    let (width, height) = if st.null_media {
        (Value::Null, Value::Null)
    } else {
        (json!(1280), json!(720))
    };
    json!({
        "job_id": job.id,
        "request_id": job.request_id,
        "provider": "fake",
        "model": "fake-img",
        "kind": "image",
        "assets": [{
            "asset_id": format!("asset-{}", job.id),
            "path": st.asset_path.to_string_lossy(),
            "sha256": sha,
            "bytes": PAYLOAD.len(),
            "mime": "image/png",
            "provider": "asset-fake",
            "model": "asset-fake-img",
            "media": {"kind": "image", "width": width, "height": height, "duration_s": null},
        }],
    })
    .to_string()
}

fn ack(st: &mut State, id: &str, input: &Value) -> String {
    if st.ack_fails {
        return error("db", "database is locked");
    }
    let consumer = input["consumer"].as_str().unwrap_or("").to_string();
    let clean = st.clean_on_ack;
    match st.jobs.iter_mut().find(|j| j.id == id) {
        Some(job) => {
            job.acked_by = Some(consumer);
            job.cleaned = clean;
            job_view(job).to_string()
        }
        None => error("not_found", "no such job"),
    }
}

/// A running job goes cancelled; a finished one stays as it is.
fn cancel(st: &mut State, id: &str) -> String {
    match st.jobs.iter_mut().find(|j| j.id == id) {
        Some(job) => {
            if job.status == "running" {
                job.status = "cancelled".to_string();
                job.error = json!({"code": "cancelled", "message": "cancelled by caller"});
            }
            job_view(job).to_string()
        }
        None => error("not_found", "no such job"),
    }
}

fn resolve(st: &State, id: &str) -> String {
    let known = st.jobs.iter().find(|j| format!("asset-{}", j.id) == id);
    let Some(job) = known.filter(|_| !st.forgotten) else {
        return error("asset_not_found", "no such asset");
    };
    let (path, exists) = match &st.resolved {
        Some(p) => (p.to_string_lossy().into_owned(), true),
        None => (st.asset_path.to_string_lossy().into_owned(), false),
    };
    json!({
        "asset_id": id,
        "job_id": job.id,
        "path": path,
        "sha256": sha256_bytes(PAYLOAD),
        "bytes": PAYLOAD.len(),
        "mime": "image/png",
        "exists": exists,
    })
    .to_string()
}

struct Harness {
    root: TempDir,
    project: PathBuf,
    fake: Fake,
}

/// A fresh project, and an engine whose asset is a real file holding `PAYLOAD`.
fn harness() -> Harness {
    let root = TempDir::new().unwrap();
    let project = root.path().join("project");
    let source = root.path().join("library").join("asset.png");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, PAYLOAD).unwrap();
    let fake = Fake::default();
    fake.set(|st| st.asset_path = source.clone());
    Harness {
        root,
        project,
        fake,
    }
}

impl Harness {
    fn orchestrator(&self) -> Orchestrator<Fake> {
        Orchestrator::new(self.project.clone(), self.fake.clone())
    }
}

fn spec() -> GenerateSpec {
    GenerateSpec {
        kind: MediaKind::Image,
        provider: "fake".into(),
        model: "fake-img".into(),
        prompt: "a red fox".into(),
        params: json!({"aspect": "16:9"}),
    }
}

fn video(provider: &str, model: &str, duration: Value) -> GenerateSpec {
    GenerateSpec {
        kind: MediaKind::Video,
        provider: provider.into(),
        model: model.into(),
        prompt: "a clip".into(),
        params: json!({ "duration": duration }),
    }
}

fn fast() -> WaitOptions {
    WaitOptions {
        poll_interval: Duration::from_millis(1),
        timeout: Some(Duration::from_secs(30)),
        cancel: None,
    }
}

/// Every entry of `<project>/media`, sorted; hidden staging entries are included.
fn media_files(project: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(project.join("media"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn finished_request(o: &Orchestrator<Fake>) -> String {
    let sub = o.submit(&spec(), None).unwrap();
    o.wait(&sub.request_id, &fast()).unwrap();
    sub.request_id
}

#[test]
fn reimport_is_idempotent_and_repairs_a_deleted_copy() {
    let h = harness();
    let o = h.orchestrator();
    let rid = finished_request(&o);
    let first = o.import(&rid).unwrap();
    let second = o.import(&rid).unwrap();
    assert_eq!(first, second);
    assert!(first[0].acked);
    assert_eq!(o.imports().unwrap().len(), 1);
    assert_eq!(media_files(&h.project).len(), 1);

    fs::remove_file(&first[0].media_path).unwrap();
    let third = o.import(&rid).unwrap();
    assert_eq!(third[0].sha256, first[0].sha256);
    assert!(third[0].media_path.is_file());
    assert_eq!(o.imports().unwrap().len(), 1);
}

#[test]
fn a_crash_between_copy_and_journal_write_is_recovered_without_a_duplicate() {
    let h = harness();
    let o = h.orchestrator();
    let rid = finished_request(&o);
    let first = o.import(&rid).unwrap();
    let copies = media_files(&h.project);
    assert_eq!(copies.len(), 1);

    // The crash: the verified copy is on disk, and the journal never recorded it.
    o.journal()
        .update(|d| {
            d.imports.clear();
            Ok(())
        })
        .unwrap();
    assert!(o.imports().unwrap().is_empty());

    let again = o.import(&rid).unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].media_path, first[0].media_path);
    assert_eq!(again[0].sha256, sha256_bytes(PAYLOAD));
    assert!(again[0].acked);
    assert_eq!(o.imports().unwrap().len(), 1);
    assert_eq!(media_files(&h.project), copies);
}

#[test]
fn a_leftover_copy_that_fails_its_hash_is_replaced_by_the_verified_source() {
    let h = harness();
    let o = h.orchestrator();
    let rid = finished_request(&o);
    let first = o.import(&rid).unwrap();
    o.journal()
        .update(|d| {
            d.imports.clear();
            Ok(())
        })
        .unwrap();
    fs::write(&first[0].media_path, b"torn copy").unwrap();

    let again = o.import(&rid).unwrap();
    assert_eq!(again[0].sha256, sha256_bytes(PAYLOAD));
    assert_eq!(fs::read(&again[0].media_path).unwrap(), PAYLOAD);
    assert_eq!(media_files(&h.project).len(), 1);
}

#[test]
fn an_ack_the_engine_refuses_keeps_the_import_and_is_retried_later() {
    let h = harness();
    h.fake.set(|st| st.ack_fails = true);
    let o = h.orchestrator();
    let rid = finished_request(&o);
    let recs = o.import(&rid).unwrap();
    assert!(!recs[0].acked);
    assert!(recs[0].media_path.is_file());

    h.fake.set(|st| st.ack_fails = false);
    let o2 = h.orchestrator();
    assert_eq!(o2.flush_acks().unwrap(), 1);
    assert!(o2.imports().unwrap()[0].acked);
    assert_eq!(o2.flush_acks().unwrap(), 0);
    assert_eq!(
        o2.client().job_status("job-1").unwrap().acked_by.as_deref(),
        Some("rightkit")
    );
}

#[test]
fn a_sha_mismatch_leaves_no_copy_no_journal_record_and_no_ack() {
    let h = harness();
    h.fake.set(|st| st.bad_sha = true);
    let o = h.orchestrator();
    let rid = finished_request(&o);
    let err = o.import(&rid).unwrap_err();
    assert!(matches!(err, Error::ShaMismatch { .. }), "{err:?}");
    assert!(
        media_files(&h.project).is_empty(),
        "no copy, no staging file"
    );
    assert!(o.imports().unwrap().is_empty());
    assert_eq!(o.client().job_status("job-1").unwrap().acked_by, None);
}

#[test]
fn a_source_the_engine_no_longer_has_is_a_typed_error_with_no_partial_import() {
    let h = harness();
    let gone = h.root.path().join("library").join("gone.png");
    h.fake.set(|st| st.asset_path = gone);
    let o = h.orchestrator();
    let rid = finished_request(&o);
    let err = o.import(&rid).unwrap_err();
    assert!(matches!(err, Error::SourceMissing { .. }), "{err:?}");
    assert!(media_files(&h.project).is_empty());
    assert!(o.imports().unwrap().is_empty());
    assert_eq!(o.client().job_status("job-1").unwrap().acked_by, None);
}

#[test]
fn an_asset_moved_by_the_engine_is_found_through_resolve_and_verified() {
    let h = harness();
    let gone = h.root.path().join("library").join("gone.png");
    let moved = h.root.path().join("moved.png");
    fs::write(&moved, PAYLOAD).unwrap();
    h.fake.set(|st| {
        st.asset_path = gone;
        st.resolved = Some(moved.clone());
    });
    let o = h.orchestrator();
    let rid = finished_request(&o);
    let recs = o.import(&rid).unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].sha256, sha256_bytes(PAYLOAD));
    assert_eq!(fs::read(&recs[0].media_path).unwrap(), PAYLOAD);
    assert!(recs[0].acked);
}

#[test]
fn a_permanent_rejection_is_journaled_and_never_retried() {
    let h = harness();
    let o = h.orchestrator();
    let mut bad = spec();
    bad.model = "nope".into();
    let err = o.submit(&bad, Some("req-bad")).unwrap_err();
    assert!(
        matches!(err, Error::RequestFailed { ref code, .. } if code == "unknown_model"),
        "{err:?}"
    );
    assert_eq!(o.request("req-bad").unwrap().state, RequestState::Failed);

    // The engine would now accept the model; the journaled rejection still stands.
    h.fake.set(|st| st.nope_accepted = true);
    assert!(matches!(
        o.submit(&bad, Some("req-bad")),
        Err(Error::RequestFailed { .. })
    ));
    assert!(o.recover().unwrap().is_empty());
    assert!(o.imports().unwrap().is_empty());
}

#[test]
fn a_refusal_the_user_can_put_right_is_asked_again_only_when_submitted_again() {
    for refusal in ["spend_cap", "no_credentials"] {
        let h = harness();
        let o = h.orchestrator();
        h.fake.set(|st| st.refusal = Some(refusal));
        for _ in 0..2 {
            let err = o.submit(&spec(), Some("req-cap")).unwrap_err();
            assert!(
                matches!(err, Error::RequestFailed { ref code, .. } if code == refusal),
                "{err:?}"
            );
            assert_eq!(o.request("req-cap").unwrap().state, RequestState::Failed);
        }

        // The limit is raised or the key stored: nothing is bought until the user asks again.
        h.fake.set(|st| st.refusal = None);
        assert!(o.recover().unwrap().is_empty());
        let done = o.submit(&spec(), Some("req-cap")).unwrap();
        assert!(!done.deduplicated);
        let entry = o.request("req-cap").unwrap();
        assert_eq!(entry.state, RequestState::Submitted);
        assert_eq!(entry.job_id.as_deref(), Some(done.job_id.as_str()));
        assert!(entry.error.is_none());
    }
}

#[test]
fn a_lost_reply_to_a_request_submitted_again_is_recovered_without_a_second_job() {
    let h = harness();
    let o = h.orchestrator();
    h.fake.set(|st| st.refusal = Some("spend_cap"));
    assert!(o.submit(&spec(), Some("req-cap")).is_err());
    h.fake.set(|st| {
        st.refusal = None;
        st.crash_next_generate = true;
    });
    assert!(
        o.submit(&spec(), Some("req-cap")).is_err(),
        "the reply was lost"
    );
    assert_eq!(o.request("req-cap").unwrap().state, RequestState::Pending);

    let out = o.recover().unwrap();
    assert_eq!(out.len(), 1);
    let sub = out[0].1.as_ref().unwrap();
    assert_eq!(sub.job_id, "job-1");
    assert!(sub.deduplicated);
}

#[test]
fn a_corrupt_journal_is_refused_and_never_overwritten() {
    let h = harness();
    let o = h.orchestrator();
    finished_request(&o);
    let names: Vec<String> = fs::read_dir(h.project.join("imports"))
        .unwrap()
        .flatten()
        .map(|d| d.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .all(|n| n == "journal.json" || n == "journal.lock"),
        "{names:?}"
    );

    fs::write(o.journal().path(), b"{ not json").unwrap();
    let o2 = h.orchestrator();
    assert!(matches!(
        o2.submit(&spec(), None),
        Err(Error::JournalCorrupt { .. })
    ));
    assert_eq!(fs::read(o.journal().path()).unwrap(), b"{ not json");
}

fn refused_before_journaling(change: impl FnOnce(&mut State)) -> Error {
    let h = harness();
    h.fake.set(change);
    let err = h.orchestrator().submit(&spec(), None).unwrap_err();
    assert!(
        !h.project.join("imports").join("journal.json").exists(),
        "nothing journaled"
    );
    err
}

#[test]
fn an_engine_of_another_contract_or_without_a_needed_capability_is_refused() {
    let err = refused_before_journaling(|st| st.contract = 1);
    assert!(
        matches!(
            err,
            Error::ContractVersion {
                found: 1,
                required: 2
            }
        ),
        "{err:?}"
    );
    let err = refused_before_journaling(|st| st.contract = 3);
    assert!(
        matches!(
            err,
            Error::ContractVersion {
                found: 3,
                required: 2
            }
        ),
        "{err:?}"
    );
    let err = refused_before_journaling(|st| st.hidden.push("job.list".into()));
    assert!(
        matches!(err, Error::MissingCapability { ref name, .. } if name == "job.list"),
        "{err:?}"
    );
}

#[test]
fn ids_that_could_escape_a_file_name_are_refused_and_nothing_is_journaled() {
    let h = harness();
    let o = h.orchestrator();
    assert!(matches!(
        o.submit(&spec(), Some("../evil")),
        Err(Error::BadId(_))
    ));
    assert!(matches!(
        o.import_job("a/b", None, None),
        Err(Error::BadId(_))
    ));
    assert!(o.requests().unwrap().is_empty());
    assert!(o.imports().unwrap().is_empty());
}

#[test]
fn a_lost_generate_reply_is_recovered_by_request_id_without_a_second_job() {
    let h = harness();
    h.fake.set(|st| st.crash_next_generate = true);
    let o = h.orchestrator();
    assert!(
        o.submit(&spec(), Some("req-crash")).is_err(),
        "the reply was lost"
    );
    assert_eq!(o.request("req-crash").unwrap().job_id, None);

    let o2 = h.orchestrator();
    let out = o2.recover().unwrap();
    assert_eq!(out.len(), 1);
    let sub = out[0].1.as_ref().unwrap();
    assert_eq!(sub.job_id, "job-1");
    assert!(sub.deduplicated);
    assert_eq!(
        o2.request("req-crash").unwrap().job_id.as_deref(),
        Some("job-1")
    );
    assert!(o2.recover().unwrap().is_empty());
}

#[test]
fn a_request_journaled_but_never_sent_is_submitted_once_on_recovery() {
    let h = harness();
    let o = h.orchestrator();
    o.journal()
        .update(|d| {
            d.requests.insert(
                "req-lost".into(),
                RequestEntry {
                    request_id: "req-lost".into(),
                    kind: MediaKind::Image,
                    provider: "fake".into(),
                    model: "fake-img".into(),
                    prompt: "lost".into(),
                    params: json!({}),
                    state: RequestState::Pending,
                    job_id: None,
                    error: None,
                    created_at: 1,
                    place: None,
                },
            );
            Ok(())
        })
        .unwrap();
    let out = o.recover().unwrap();
    assert_eq!(out[0].1.as_ref().unwrap().job_id, "job-1");
    assert!(o.recover().unwrap().is_empty());
    assert_eq!(
        o.request("req-lost").unwrap().job_id.as_deref(),
        Some("job-1")
    );
}

#[test]
fn with_engine_durations_a_refused_video_length_is_never_journaled() {
    let h = harness();
    h.fake.set(|st| st.durations = true);
    let o = h.orchestrator();
    for bad in [json!(5), json!("5s"), json!(10)] {
        let err = o
            .submit(
                &video("fal", "fal-ai/veo3.1/fast", bad.clone()),
                Some("req-veo"),
            )
            .unwrap_err();
        assert!(
            matches!(err, Error::InvalidParams { ref field, ref message }
                if field == "params.duration" && message.contains("4 or 6 or 8")),
            "{bad}: {err:?}"
        );
    }
    assert!(o.requests().unwrap().is_empty(), "nothing journaled");
    let refused = o.check_spec(&video("fal", "fal-ai/veo3.1/fast", json!(5)));
    assert_eq!(refused.unwrap_err().allowed, ["4", "6", "8"]);

    o.submit(
        &video("fal", "fal-ai/veo3.1/fast", json!(6)),
        Some("req-veo"),
    )
    .unwrap();
    assert_eq!(o.request("req-veo").unwrap().params["duration"], 6);
}

#[test]
fn with_engine_durations_a_range_is_enforced_and_an_omitted_duration_takes_the_default() {
    let h = harness();
    h.fake.set(|st| st.durations = true);
    let o = h.orchestrator();
    for bad in [json!(2), json!(16)] {
        let err = o
            .submit(&video("wavespeed", "kling-3-pro", bad.clone()), None)
            .unwrap_err();
        assert!(
            matches!(err, Error::InvalidParams { ref field, .. } if field == "params.duration"),
            "{bad}: {err:?}"
        );
    }
    assert!(o.requests().unwrap().is_empty(), "nothing journaled");

    o.submit(
        &video("wavespeed", "kling-3-pro", json!(null)),
        Some("req-default"),
    )
    .unwrap();
    assert_eq!(o.request("req-default").unwrap().params["duration"], 5);
}

#[test]
fn a_known_model_asked_for_the_wrong_kind_is_refused_before_journaling() {
    let h = harness();
    let o = h.orchestrator();
    let mut s = spec();
    s.provider = "wavespeed".into();
    s.model = "wan-ultra".into();
    let err = o.submit(&s, None).unwrap_err();
    assert!(
        matches!(err, Error::InvalidParams { ref field, .. } if field == "kind"),
        "{err:?}"
    );
    assert_eq!(o.check_spec(&s).unwrap_err().allowed, ["video"]);
    assert!(o.requests().unwrap().is_empty());
}

#[test]
fn record_cost_writes_the_job_costs_onto_its_imports_and_keeps_existing_values() {
    let h = harness();
    let o = h.orchestrator();
    let recs = o
        .generate_and_import(&spec(), Some("req-cost"), &fast())
        .unwrap();
    assert_eq!(recs[0].est_usd, None);
    let job = o.job_status("req-cost").unwrap();
    assert_eq!(job.est_usd, Some(0.02));
    assert_eq!(job.actual_usd, Some(0.021));

    o.record_cost("job-1", job.est_usd, job.actual_usd).unwrap();
    let imports = o.imports().unwrap();
    assert_eq!(imports[0].est_usd, Some(0.02));
    assert_eq!(imports[0].actual_usd, Some(0.021));

    // Existing values are kept, and another job's records are untouched.
    o.record_cost("job-1", Some(9.9), Some(9.9)).unwrap();
    assert_eq!(o.imports().unwrap()[0].actual_usd, Some(0.021));
    o.record_cost("job-99", Some(1.0), None).unwrap();
    assert_eq!(o.imports().unwrap()[0].est_usd, Some(0.02));
}

#[test]
fn a_missing_engine_is_a_typed_spawn_error() {
    let root = TempDir::new().unwrap();
    let o = Orchestrator::new(root.path(), ProcessRunner::new(root.path().join("absent")));
    assert!(matches!(o.ensure_ready(), Err(Error::Spawn { .. })));
}

#[test]
fn a_moved_asset_whose_content_changed_is_a_sha_mismatch_with_no_residue() {
    let h = harness();
    let gone = h.root.path().join("library").join("gone.png");
    let moved = h.root.path().join("moved.png");
    fs::write(&moved, b"tampered").unwrap();
    h.fake.set(|st| {
        st.asset_path = gone;
        st.resolved = Some(moved);
    });
    let o = h.orchestrator();
    let rid = finished_request(&o);
    let err = o.import(&rid).unwrap_err();
    assert!(matches!(err, Error::ShaMismatch { .. }), "{err:?}");
    assert!(
        media_files(&h.project).is_empty(),
        "no copy, no staging file"
    );
    assert!(o.imports().unwrap().is_empty());
    assert_eq!(o.client().job_status("job-1").unwrap().acked_by, None);
}

#[test]
fn an_import_before_the_job_finishes_is_not_ready_and_imports_nothing() {
    let h = harness();
    h.fake.set(|st| st.running = true);
    let o = h.orchestrator();
    let sub = o.submit(&spec(), None).unwrap();
    assert!(matches!(
        o.import(&sub.request_id),
        Err(Error::NotReady { .. })
    ));
    assert!(media_files(&h.project).is_empty());
    assert!(o.imports().unwrap().is_empty());
}

#[test]
fn a_cancelled_job_imports_nothing_and_a_finished_job_keeps_its_result() {
    let h = harness();
    h.fake.set(|st| st.running = true);
    let o = h.orchestrator();
    let sub = o.submit(&spec(), Some("req-cancel")).unwrap();
    assert_eq!(
        o.client().job_cancel(&sub.job_id).unwrap().status,
        "cancelled"
    );
    assert!(matches!(
        o.import(&sub.request_id),
        Err(Error::JobNotSuccessful { .. })
    ));
    assert!(o.imports().unwrap().is_empty());

    h.fake.set(|st| st.running = false);
    let done = o.submit(&spec(), Some("req-done")).unwrap();
    assert_eq!(
        o.client().job_cancel(&done.job_id).unwrap().status,
        "complete"
    );
    assert_eq!(o.import(&done.request_id).unwrap().len(), 1);
}

#[test]
fn a_result_cleaned_after_ack_still_answers_from_the_journal() {
    let h = harness();
    h.fake.set(|st| st.clean_on_ack = true);
    let o = h.orchestrator();
    let rid = finished_request(&o);
    let first = o.import(&rid).unwrap();
    assert!(first[0].acked);
    let again = o.import(&rid).unwrap();
    assert_eq!(first, again);
}

#[test]
fn a_result_cleaned_by_another_consumer_before_import_is_a_typed_error() {
    let h = harness();
    h.fake.set(|st| st.clean_on_ack = true);
    let o = h.orchestrator();
    let rid = finished_request(&o);
    o.client().job_ack("job-1", "other").unwrap();
    assert!(matches!(o.import(&rid), Err(Error::ResultCleaned { .. })));
    assert!(o.imports().unwrap().is_empty());
}

#[test]
fn a_per_asset_provider_and_model_override_the_result_and_its_media_is_kept() {
    let h = harness();
    let o = h.orchestrator();
    let recs = o
        .generate_and_import(&spec(), Some("req-asset"), &fast())
        .unwrap();
    let r = &recs[0];
    assert_eq!(r.provider, "asset-fake");
    assert_eq!(r.model, "asset-fake-img");
    assert_eq!(r.media["width"], 1280);
    assert_eq!(r.kind, Some(MediaKind::Image));
    assert!(!r.needs_probe);
}

#[test]
fn job_list_filters_and_reports_truncation() {
    let h = harness();
    h.fake.set(|st| st.list_cap = Some(2));
    let o = h.orchestrator();
    o.submit(&spec(), Some("req-0")).unwrap();
    o.submit(&spec(), Some("req-1")).unwrap();
    h.fake.set(|st| st.running = true);
    o.submit(&spec(), Some("req-2")).unwrap();

    // Two rows are far below the default limit: only the engine's flag says more exist.
    let page = o.client().job_page(&JobListQuery::default()).unwrap();
    assert_eq!(page.jobs.len(), 2);
    assert!(page.truncated);

    h.fake.set(|st| st.list_cap = None);
    let one = o
        .client()
        .job_page(&JobListQuery {
            request_id: Some("req-0".into()),
            ..JobListQuery::default()
        })
        .unwrap();
    assert_eq!(one.jobs.len(), 1);
    assert_eq!(one.jobs[0].request_id.as_deref(), Some("req-0"));
    assert!(!one.truncated);

    let running = o
        .client()
        .job_page(&JobListQuery {
            status: Some("running".into()),
            ..JobListQuery::default()
        })
        .unwrap();
    assert_eq!(running.jobs.len(), 1);
    assert_eq!(running.jobs[0].request_id.as_deref(), Some("req-2"));
    assert_eq!(o.client().job_list(1).unwrap().len(), 1);
}

#[test]
fn job_record_carries_the_v2_fields() {
    let h = harness();
    h.fake.set(|st| st.progress = true);
    let o = h.orchestrator();
    let rid = finished_request(&o);
    let rec = o.job_status(&rid).unwrap();
    assert_eq!(rec.status, "complete");
    assert!(rec.error.is_null());
    assert_eq!(rec.request["prompt"], "a red fox");
    assert_eq!(rec.progress["stage"], "complete");
    assert_eq!(rec.progress["event"], "job.progress");
    o.import(&rid).unwrap();
    let rec = o.job_status(&rid).unwrap();
    assert_eq!(rec.acked_by.as_deref(), Some("rightkit"));
    assert!(rec.acked_at.is_some());

    // A record that carries an `error` among other fields is a result, not an error reply.
    h.fake.set(|st| {
        st.progress = false;
        st.running = true;
    });
    let sub = o.submit(&spec(), Some("req-stopped")).unwrap();
    o.client().job_cancel(&sub.job_id).unwrap();
    let rec = o.job_status("req-stopped").unwrap();
    assert_eq!(rec.status, "cancelled");
    assert_eq!(rec.error["code"], "cancelled");
}

#[test]
fn job_progress_events_are_forwarded_once_each() {
    let h = harness();
    h.fake.set(|st| st.progress = true);
    let o = h.orchestrator();
    let events = Arc::new(Mutex::new(Vec::<Value>::new()));
    let sink = events.clone();
    o.set_event_sink(move |v| sink.lock().unwrap().push(v));
    let rid = finished_request(&o);
    assert_eq!(o.client().job_events("job-1").unwrap().len(), 2);

    let ev = events.lock().unwrap();
    // The persisted log, which every poll repeats in full.
    let logged: Vec<&Value> = ev
        .iter()
        .filter(|v| v["event"] == "media_gen.job_progress" && v["request_id"] == rid.as_str())
        .collect();
    let stages: Vec<&str> = logged.iter().filter_map(|v| v["stage"].as_str()).collect();
    assert_eq!(stages, ["polling", "complete"], "{ev:?}");
    assert_eq!(logged[1]["job_id"], "job-1");
    assert_eq!(logged[1]["status"], "complete");
    assert_eq!(logged[1]["attempt"], 1);
    assert!(logged[1]["at"].is_string());
    // A line on the engine's stderr reaches the host too.
    assert!(ev
        .iter()
        .any(|v| v["event"] == "media_gen.job_progress" && v["stage"] == "engine"));
}

#[test]
fn resolve_saying_not_exists_or_unknown_asset_is_source_missing() {
    let h = harness();
    let gone = h.root.path().join("library").join("gone.png");
    h.fake.set(|st| st.asset_path = gone);
    let o = h.orchestrator();
    let rid = finished_request(&o);
    let known = o.client().asset_resolve("asset-job-1").unwrap().unwrap();
    assert!(!known.exists);
    assert!(o.client().asset_resolve("nope").unwrap().is_none());

    h.fake.set(|st| st.forgotten = true);
    let err = o.import(&rid).unwrap_err();
    assert!(matches!(err, Error::SourceMissing { .. }), "{err:?}");
    assert!(media_files(&h.project).is_empty());
    assert!(o.imports().unwrap().is_empty());
    assert_eq!(o.client().job_status("job-1").unwrap().acked_by, None);
}

#[test]
fn null_probe_is_flagged_so_the_caller_falls_back_to_ffprobe() {
    let h = harness();
    h.fake.set(|st| st.null_media = true);
    let o = h.orchestrator();
    let recs = o.generate_and_import(&spec(), None, &fast()).unwrap();
    assert!(recs[0].media["width"].is_null());
    assert!(
        recs[0].needs_probe,
        "an image without dimensions must be probed"
    );
    assert!(o.imports().unwrap()[0].needs_probe);
}

#[test]
fn with_engine_durations_a_default_joins_the_other_params_and_a_replay_is_the_same_request() {
    let h = harness();
    h.fake.set(|st| st.durations = true);
    let o = h.orchestrator();
    let mut s = video("wavespeed", "kling-3-pro", json!(null));
    s.params = json!({"aspect": "16:9"});
    let first = o.submit(&s, Some("req-default")).unwrap();
    assert_eq!(
        o.request("req-default").unwrap().params,
        json!({"aspect": "16:9", "duration": 5})
    );
    let replay = o.submit(&s, Some("req-default")).unwrap();
    assert_eq!(replay.job_id, first.job_id);
    assert!(replay.deduplicated);

    // A model without a default is left alone.
    o.submit(
        &video("wavespeed", "infinitetalk", json!(null)),
        Some("req-talk"),
    )
    .unwrap();
    assert!(o.request("req-talk").unwrap().params["duration"].is_null());
}

#[test]
fn without_the_capability_labels_are_enforced_and_no_default_is_added() {
    let h = harness();
    let o = h.orchestrator();
    assert!(!o.models().unwrap().structured_durations);
    let err = o
        .submit(&video("wavespeed", "wan-ultra", json!(6)), None)
        .unwrap_err();
    assert!(
        matches!(err, Error::InvalidParams { ref field, .. } if field == "params.duration"),
        "{err:?}"
    );
    assert!(o.requests().unwrap().is_empty(), "nothing journaled");

    // A one-value label is only the model's default: the engine decides.
    o.submit(&video("fal", "fal-ai/veo3.1/fast", json!(5)), None)
        .unwrap();
    o.submit(&video("fal", "fal-ai/veo3.1/fast", json!(6)), None)
        .unwrap();
    o.submit(
        &video("wavespeed", "kling-3-pro", json!(null)),
        Some("req-no-default"),
    )
    .unwrap();
    assert!(o.request("req-no-default").unwrap().params["duration"].is_null());
}

#[test]
fn an_uncommitted_import_is_held_until_recovery_commits_it_once() {
    let h = harness();
    let o = h.orchestrator();
    let rid = finished_request(&o);
    o.import_unacked(&rid).unwrap();
    // The host stopped here. Another operation's retry of acks must leave this one.
    assert_eq!(o.flush_acks().unwrap(), 0);
    assert!(!o.imports().unwrap()[0].acked);

    let failed = o
        .recover_results::<(), &str>(None, false, |_, _| Err("no room"))
        .unwrap();
    assert!(
        matches!(failed.as_slice(), [(id, Recovery::CommitFailed { .. })] if *id == rid),
        "{failed:?}"
    );
    assert!(!o.imports().unwrap()[0].acked);

    let done = o
        .recover_results::<(), &str>(None, false, |_, records| {
            assert_eq!(records.len(), 1);
            Ok(Commit::Done(()))
        })
        .unwrap();
    assert!(
        matches!(done.as_slice(), [(_, Recovery::Imported { assets: 1, .. })]),
        "{done:?}"
    );
    assert!(o.imports().unwrap()[0].acked);
    let again = o
        .recover_results::<(), &str>(None, false, |_, _| Err("committed twice"))
        .unwrap();
    assert!(again.is_empty(), "{again:?}");

    let targeted = o
        .recover_results::<(), &str>(Some(rid.as_str()), false, |_, _| Err("committed twice"))
        .unwrap();
    assert!(targeted.is_empty(), "{targeted:?}");
}

#[test]
fn recovering_a_refused_request_buys_nothing_without_retry_failed() {
    let h = harness();
    let o = h.orchestrator();
    h.fake.set(|st| st.refusal = Some("spend_cap"));
    o.submit(&spec(), Some("req-cap")).unwrap_err();
    h.fake.set(|st| st.refusal = None);

    let out = o
        .recover_results::<(), ()>(Some("req-cap"), false, |_, _| Ok(Commit::Done(())))
        .unwrap();
    assert!(
        matches!(
            out.as_slice(),
            [(_, Recovery::Refused(Error::RequestFailed { .. }))]
        ),
        "{out:?}"
    );
    assert!(o
        .client()
        .job_status_by_request("req-cap")
        .unwrap()
        .is_none());
}
