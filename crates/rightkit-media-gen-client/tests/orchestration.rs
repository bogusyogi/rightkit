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
    Error, GenerateSpec, MediaKind, ProcessRunner, RawOutput, RequestEntry, RequestState, Runner,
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
    crash_next_generate: bool,
    running: bool,
    clean_on_ack: bool,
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
            crash_next_generate: false,
            running: false,
            clean_on_ack: false,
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
}

/// The stand-in engine. A job completes at once unless `running` is set.
#[derive(Clone, Default)]
struct Fake(Arc<Mutex<State>>);

impl Fake {
    fn set(&self, change: impl FnOnce(&mut State)) {
        change(&mut *self.0.lock().unwrap());
    }
}

impl Runner for Fake {
    fn run(&self, words: &[&str], input: Option<&str>) -> Result<RawOutput, CallError> {
        let input: Value = match input {
            Some(text) => serde_json::from_str(text).expect("the orchestrator sends JSON"),
            None => json!({}),
        };
        let mut st = self.0.lock().unwrap();
        let stdout = answer(&mut st, words, &input);
        Ok(RawOutput {
            stdout,
            stderr: String::new(),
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
        ["job", "status", id] => status(st, id),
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
    json!([image, veo, wan, kling]).to_string()
}

fn job_view(job: &Job) -> Value {
    json!({
        "job_id": job.id,
        "request_id": job.request_id,
        "status": job.status,
        "attempts": 1,
        "est_usd": 0.02,
        "actual_usd": 0.021,
        "error": null,
        "acked_by": job.acked_by,
    })
}

fn generate(st: &mut State, input: &Value) -> String {
    let model = input["model"].as_str().unwrap_or("");
    let rid = input["request_id"].as_str().unwrap_or("").to_string();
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
        status: if st.running { "running" } else { "complete" }.to_string(),
        acked_by: None,
        cleaned: false,
    });
    if std::mem::take(&mut st.crash_next_generate) {
        // The job exists, but the engine died before its reply reached us.
        return String::new();
    }
    json!({"job_id": id, "status": "submitted", "est_usd": 0.02,
        "request_id": rid, "deduplicated": false})
    .to_string()
}

fn status(st: &State, id: &str) -> String {
    match st.jobs.iter().find(|j| j.id == id) {
        Some(job) => job_view(job).to_string(),
        None => error("not_found", "no such job"),
    }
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
            "media": {"kind": "image", "width": 1280, "height": 720, "duration_s": null},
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
            }
            job_view(job).to_string()
        }
        None => error("not_found", "no such job"),
    }
}

fn resolve(st: &State, id: &str) -> String {
    let Some(job) = st.jobs.iter().find(|j| format!("asset-{}", j.id) == id) else {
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
