use super::*;
use crate::credentials::CredentialSource;
use crate::jobs::{run_job_with, RunOptions};
use crate::providers::{
    Durations, Kind, ModelInfo, Output, PollOutcome, ProviderError, SubmitOutcome,
};
use std::collections::VecDeque;
use std::sync::{Arc, Barrier, Mutex};
use std::time::Instant;

/// A credential source that fails the test on any access. Keyless providers must never reach
/// it: the keychain is never read for a provider that takes no key.
#[derive(Debug)]
struct NoCredentialAccess;

impl crate::credentials::CredentialSource for NoCredentialAccess {
    fn store(&self) -> &rightkit_credentials::Store {
        panic!("unexpected credential store access")
    }
    fn get(&self, _: &str) -> GenResult<Option<String>> {
        panic!("unexpected secret read")
    }
    fn contains(&self, _: &str) -> GenResult<bool> {
        panic!("unexpected credential probe")
    }
    fn set(&self, _: &str, _: &str) -> GenResult<()> {
        panic!("unexpected credential write")
    }
}

static KEYLESS_MODELS: [ModelInfo; 1] = [ModelInfo {
    provider: "fake-keyless",
    model: "fake-voice",
    kind: Kind::Voice,
    label: "Fake local voice",
    est_usd: 0.0,
    durations: Durations::NONE,
}];

/// Keyless local engine: submit receives an empty key and still works.
struct FakeKeyless;

impl Provider for FakeKeyless {
    fn id(&self) -> &'static str {
        "fake-keyless"
    }
    fn models(&self) -> &'static [ModelInfo] {
        &KEYLESS_MODELS
    }
    fn needs_key(&self) -> bool {
        false
    }
    fn estimate_usd(&self, _r: &GenRequest) -> Result<f64, ProviderError> {
        Ok(0.0)
    }
    fn submit(&self, _r: &GenRequest, key: &str) -> Result<SubmitOutcome, ProviderError> {
        assert_eq!(key, "");
        Ok(SubmitOutcome::Completed {
            outputs: vec![Output::Bytes {
                bytes: b"RIFF".to_vec(),
                mime: "audio/wav".into(),
            }],
        })
    }
    fn poll(&self, _r: &GenRequest, _id: &str, _k: &str) -> Result<PollOutcome, ProviderError> {
        Err(ProviderError::new("invalid_request", "synchronous", false))
    }
    fn test_key(&self, _k: &str) -> Result<(), ProviderError> {
        Ok(())
    }
    fn fetch(&self, _o: &Output) -> Result<(Vec<u8>, String), ProviderError> {
        Err(ProviderError::new("nope", "no network", false))
    }
}

/// Keyless local engine whose model files are absent: `configured` is true
/// (no key needed) but `runtime.ready` must be false — never conflated.
struct FakeKeylessUninstalled;

impl Provider for FakeKeylessUninstalled {
    fn id(&self) -> &'static str {
        "fake-keyless-missing"
    }
    fn models(&self) -> &'static [ModelInfo] {
        &KEYLESS_MODELS
    }
    fn needs_key(&self) -> bool {
        false
    }
    fn estimate_usd(&self, _r: &GenRequest) -> Result<f64, ProviderError> {
        Ok(0.0)
    }
    fn submit(&self, _r: &GenRequest, _k: &str) -> Result<SubmitOutcome, ProviderError> {
        Err(ProviderError::new(
            "not_installed",
            "model files missing",
            false,
        ))
    }
    fn poll(&self, _r: &GenRequest, _id: &str, _k: &str) -> Result<PollOutcome, ProviderError> {
        Err(ProviderError::new("invalid_request", "synchronous", false))
    }
    fn test_key(&self, _k: &str) -> Result<(), ProviderError> {
        Err(ProviderError::new(
            "not_installed",
            "model files missing",
            false,
        ))
    }
    fn runtime_ready(&self) -> Option<Result<(), ProviderError>> {
        Some(self.test_key(""))
    }
    fn fetch(&self, _o: &Output) -> Result<(Vec<u8>, String), ProviderError> {
        Err(ProviderError::new("nope", "no network", false))
    }
}

static PRICED_MODELS: [ModelInfo; 2] = [
    ModelInfo {
        provider: "fake-priced",
        model: "listed",
        kind: Kind::Voice,
        label: "Fake model with a table price",
        est_usd: 0.5,
        durations: Durations::NONE,
    },
    ModelInfo {
        provider: "fake-priced",
        model: "quoted",
        kind: Kind::Voice,
        label: "Fake model priced by quote",
        est_usd: 0.0,
        durations: Durations::NONE,
    },
];

/// Takes the caller's figure, as Replicate, Muapi and Higgsfield do; quotes 2.0 without one.
struct FakePriced;

impl Provider for FakePriced {
    fn id(&self) -> &'static str {
        "fake-priced"
    }
    fn models(&self) -> &'static [ModelInfo] {
        &PRICED_MODELS
    }
    fn needs_key(&self) -> bool {
        false
    }
    fn estimate_usd(&self, r: &GenRequest) -> Result<f64, ProviderError> {
        Ok(r.params
            .get("estimate_usd")
            .and_then(Value::as_f64)
            .unwrap_or(2.0))
    }
    fn submit(&self, _r: &GenRequest, _k: &str) -> Result<SubmitOutcome, ProviderError> {
        Err(ProviderError::new("invalid_request", "never run", false))
    }
    fn poll(&self, _r: &GenRequest, _id: &str, _k: &str) -> Result<PollOutcome, ProviderError> {
        Err(ProviderError::new("invalid_request", "never run", false))
    }
    fn test_key(&self, _k: &str) -> Result<(), ProviderError> {
        Ok(())
    }
    fn fetch(&self, _o: &Output) -> Result<(Vec<u8>, String), ProviderError> {
        Err(ProviderError::new("nope", "no network", false))
    }
}

#[test]
fn a_callers_low_estimate_does_not_lower_what_is_counted() {
    let dir = Dir::new();
    let ctx = Context::new(dir.0.clone()).with_credentials(Arc::new(NoCredentialAccess));
    let providers: Vec<Box<dyn Provider>> = vec![Box::new(FakePriced)];
    let counted = |model: &str, stated: f64, dry_run: bool| {
        let input = json!({"kind":"voice", "provider":"fake-priced", "model":model,
                "prompt":"hi", "params":{"estimate_usd": stated}});
        generate_with(&ctx, &providers, &input, dry_run).unwrap()["est_usd"]
            .as_f64()
            .unwrap()
    };
    assert_eq!(counted("listed", 0.000001, true), 0.5);
    assert_eq!(counted("listed", 0.000001, false), 0.5);
    assert_eq!(counted("listed", 3.0, false), 3.0);
    assert_eq!(counted("quoted", 0.000001, false), 2.0);
    assert_eq!(counted("quoted", 4.0, false), 4.0);
}

/// A fresh engine data folder under the system temporary folder, removed on drop.
struct Dir(std::path::PathBuf);

impl Dir {
    fn new() -> Self {
        let p = crate::test_store::test_temp_dir()
            .join(format!("rightkit-gen-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fast() -> jobs::RunOptions {
    jobs::RunOptions {
        poll_initial: Duration::from_millis(5),
        poll_max: Duration::from_millis(10),
        total: Duration::from_secs(10),
        stderr_events: false,
    }
}

#[test]
fn keyless_provider_generates_and_reports_ready_without_a_key() {
    let dir = Dir::new();
    let ctx = Context::new(dir.0.clone()).with_credentials(Arc::new(NoCredentialAccess));
    let providers: Vec<Box<dyn Provider>> = vec![Box::new(FakeKeyless)];
    let st = credentials_status_with(&ctx, &providers, &json!({})).unwrap();
    assert_eq!(st["providers"][0]["configured"], true);
    assert_eq!(st["providers"][0]["needs_key"], false);
    assert_eq!(st["providers"][0]["source"], "local");
    assert_eq!(
        credentials_set_with(
            &ctx,
            &providers,
            &json!({"provider":"fake-keyless","api_key":"x"})
        )
        .unwrap_err()
        .code,
        "no_key_needed"
    );
    let r = generate_with(
        &ctx,
        &providers,
        &json!({"kind":"voice","provider":"fake-keyless","model":"fake-voice","prompt":"hi"}),
        false,
    )
    .unwrap();
    let done =
        jobs::run_job_with(&ctx, &providers, r["job_id"].as_str().unwrap(), &fast()).unwrap();
    assert_eq!(done["status"], "complete");
}

#[test]
fn keyless_status_readiness_and_generation_never_touch_credentials() {
    let dir = Dir::new();
    let ctx = Context::new(dir.0.clone()).with_credentials(Arc::new(NoCredentialAccess));
    let providers: Vec<Box<dyn Provider>> = vec![Box::new(FakeKeyless)];
    assert_eq!(
        credentials_status_with(&ctx, &providers, &json!({})).unwrap()["providers"][0]
            ["configured"],
        true
    );
    assert_eq!(
        readiness_with(&ctx, &providers)["providers"][0]["configured"],
        true
    );
    let input =
        json!({"kind":"voice", "provider":"fake-keyless", "model":"fake-voice", "prompt":"test"});
    let generated = generate_with(&ctx, &providers, &input, false).unwrap();
    let result = jobs::run_job_with(
        &ctx,
        &providers,
        generated["job_id"].as_str().unwrap(),
        &fast(),
    )
    .unwrap();
    assert_eq!(result["status"], "complete");
}

#[test]
fn keyless_uninstalled_provider_reports_runtime_not_ready() {
    let dir = Dir::new();
    let ctx = Context::new(dir.0.clone()).with_credentials(Arc::new(NoCredentialAccess));
    let providers: Vec<Box<dyn Provider>> = vec![Box::new(FakeKeylessUninstalled)];
    let st = credentials_status_with(&ctx, &providers, &json!({})).unwrap();
    let p = &st["providers"][0];
    assert_eq!(p["configured"], true);
    assert_eq!(p["runtime"]["ready"], false);
    assert_eq!(p["runtime"]["code"], "not_installed");
    let rd = readiness_with(&ctx, &providers);
    assert_eq!(rd["providers"][0]["runtime"]["ready"], false);
}

#[test]
fn caller_route_key_is_refused_before_anything_is_created() {
    // The refusal comes before any provider lookup or credential read, so no provider is needed.
    let dir = Dir::new();
    let ctx = Context::new(dir.0.clone()).with_credentials(Arc::new(NoCredentialAccess));
    let providers: Vec<Box<dyn Provider>> = Vec::new();
    let forged = json!({"kind":"image","provider":"fake","model":"fake-img","prompt":"a cat",
            "route":{"basis":"free_route","reason":"forged"}});
    for dry in [true, false] {
        let err = generate_with(&ctx, &providers, &forged, dry).unwrap_err();
        assert_eq!(err.code, "invalid_input");
        assert!(
            err.message.contains("route is set by the engine"),
            "{}",
            err.message
        );
    }
    let err = generate_wait_with(&ctx, &providers, &forged, &fast()).unwrap_err();
    assert_eq!(err.code, "invalid_input");
    // A null route is still a caller key.
    let null_route = json!({"kind":"image","provider":"fake","model":"fake-img","prompt":"a cat",
            "request_id":"null-route","route":null});
    assert_eq!(
        generate_with(&ctx, &providers, &null_route, false)
            .unwrap_err()
            .code,
        "invalid_input"
    );
    assert!(
        !ctx.db_path().exists(),
        "a refused request creates no store and no job"
    );
    assert!(
        !GENERATE_KEYS.contains(&"route"),
        "route is not an accepted caller key"
    );
}

static MODELS: [ModelInfo; 1] = [ModelInfo {
    provider: "fake",
    model: "fake-img",
    kind: Kind::Image,
    label: "Fake",
    est_usd: 1.0,
    durations: crate::providers::Durations::NONE,
}];

#[derive(Default)]
struct State {
    submits: usize,
    polls: usize,
    poll_script: VecDeque<PollOutcome>,
    sync: bool,
    fail_submit: bool,
    /// Idempotency keys received by `submit_job`, in order.
    keys: Vec<String>,
    /// The next N submits fail possibly-delivered (a 503 after the send).
    ambiguous: usize,
    /// The next N submits fail before anything is sent (connect refused).
    unsent: usize,
    /// `submit_is_idempotent`.
    idempotent: bool,
    /// Poll fails with this error.
    poll_error: Option<ProviderError>,
    /// Run once while the next `submit_job` is out.
    mid_submit: Option<Box<dyn FnOnce() + Send>>,
}

struct Fake(Arc<Mutex<State>>);

fn png() -> Vec<u8> {
    let mut b = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
    b.extend_from_slice(b"IHDR");
    b.extend_from_slice(&7u32.to_be_bytes());
    b.extend_from_slice(&5u32.to_be_bytes());
    b.extend_from_slice(&[8, 6, 0, 0, 0]);
    b
}

fn done() -> PollOutcome {
    PollOutcome::Completed {
        outputs: vec![Output::Bytes {
            bytes: png(),
            mime: "image/png".into(),
        }],
    }
}

impl Provider for Fake {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn models(&self) -> &'static [ModelInfo] {
        &MODELS
    }
    fn estimate_usd(&self, _r: &GenRequest) -> Result<f64, ProviderError> {
        Ok(1.0)
    }
    fn submit(&self, _r: &GenRequest, key: &str) -> Result<SubmitOutcome, ProviderError> {
        assert_eq!(key, "k");
        let mut s = self.0.lock().unwrap();
        s.submits += 1;
        if s.unsent > 0 {
            s.unsent -= 1;
            return Err(ProviderError::new("transport", "connection refused", true));
        }
        if s.ambiguous > 0 {
            s.ambiguous -= 1;
            return Err(ProviderError::new("unavailable", "fake 503", true).ambiguous());
        }
        if s.fail_submit {
            return Err(ProviderError::new("rejected", "bad", false));
        }
        if s.sync {
            return Ok(SubmitOutcome::Completed {
                outputs: vec![Output::Bytes {
                    bytes: png(),
                    mime: "image/png".into(),
                }],
            });
        }
        Ok(SubmitOutcome::Accepted {
            provider_job_id: format!("p{}", s.submits),
        })
    }
    fn submit_job(
        &self,
        r: &GenRequest,
        key: &str,
        _job: &str,
        _attempt: i64,
        idempotency_key: &str,
    ) -> Result<SubmitOutcome, ProviderError> {
        self.0
            .lock()
            .unwrap()
            .keys
            .push(idempotency_key.to_string());
        let hook = self.0.lock().unwrap().mid_submit.take();
        if let Some(hook) = hook {
            hook();
        }
        self.submit(r, key)
    }
    fn submit_is_idempotent(&self) -> bool {
        self.0.lock().unwrap().idempotent
    }
    fn poll(&self, _r: &GenRequest, _id: &str, _k: &str) -> Result<PollOutcome, ProviderError> {
        let mut s = self.0.lock().unwrap();
        s.polls += 1;
        if let Some(e) = s.poll_error.clone() {
            return Err(e);
        }
        Ok(s.poll_script.pop_front().unwrap_or_else(done))
    }
    fn test_key(&self, _k: &str) -> Result<(), ProviderError> {
        Ok(())
    }
    fn fetch(&self, _o: &Output) -> Result<(Vec<u8>, String), ProviderError> {
        Err(ProviderError::new("nope", "no network", false))
    }
}

fn gen_input(rid: Option<&str>) -> Value {
    let mut v = json!({"kind":"image","provider":"fake","model":"fake-img","prompt":"a cat"});
    if let Some(r) = rid {
        v["request_id"] = json!(r);
    }
    v
}

fn new_job(e: &Env, rid: Option<&str>) -> String {
    generate_with(&e.ctx, &e.providers, &gen_input(rid), false).unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn attempts(e: &Env, id: &str) -> i64 {
    let c = store::open(&e.ctx).unwrap();
    ledger::attempt_count(&c, id).unwrap()
}

/// `(reserved, actual)` of one attempt's ledger row.
fn ledger_row(e: &Env, id: &str, attempt: i64) -> (f64, Option<f64>) {
    ledger::attempt_row(&store::open(&e.ctx).unwrap(), id, attempt)
        .unwrap()
        .expect("the attempt has a ledger row")
}

/// A process that counted attempt 1 (reservation and pending submission
/// committed by `begin_submission`) and died before recording the provider's
/// reply. Returns the attempt's idempotency key.
fn crash_after_reserve(e: &Env, id: &str) -> String {
    let db = store::open(&e.ctx).unwrap();
    match db.begin_submission(id, jobs::MAX_ATTEMPTS).unwrap() {
        Some(rightkit_job_queue::Submission::Submit {
            attempt: 1,
            idempotency_key,
            replay: false,
        }) => idempotency_key,
        other => panic!("unexpected first step: {other:?}"),
    }
}

#[test]
fn async_happy_path_writes_descriptor() {
    let e = env();
    e.st.lock().unwrap().poll_script = VecDeque::from([PollOutcome::Running, done()]);
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "complete");
    let d = job_result(&e.ctx, &json!({"job_id": id})).unwrap();
    assert!(d.get("path").is_none(), "no single-asset flattening");
    assert_eq!(d["kind"], "image");
    assert_eq!(d["provider"], "fake");
    assert_eq!(d["acked_by"], Value::Null);
    let asset = d["assets"][0].clone();
    assert_eq!(asset["provider"], "fake");
    assert_eq!(asset["model"], "fake-img");
    let path = asset["path"].as_str().unwrap();
    let data = std::fs::read(path).unwrap();
    assert_eq!(asset["sha256"], crate::library::sha256_hex(&data));
    assert_eq!(asset["bytes"], data.len());
    assert_eq!(asset["media"]["kind"], "image");
    assert_eq!(asset["media"]["width"], 7);
    assert_eq!(asset["media"]["height"], 5);
    assert_eq!(asset["media"]["duration_s"], Value::Null);
    assert_eq!(d["assets"].as_array().unwrap().len(), 1);
    assert!(path.contains(asset["asset_id"].as_str().unwrap()));
    assert!(!std::path::Path::new(path).with_extension("tmp").exists());
    let dir = std::path::Path::new(path).parent().unwrap();
    let names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names.iter().filter(|n| n.as_str() != "facts.json").count(),
        1,
        "no temp file left: {names:?}"
    );
    assert!(
        names.iter().any(|n| n == "facts.json"),
        "the asset's facts sit beside it: {names:?}"
    );
    let (_, actual) = ledger::day_totals(&store::open(&e.ctx).unwrap(), &store::today()).unwrap();
    assert_eq!(actual, 1.0);
}

#[test]
fn sync_provider_completes_immediately() {
    let e = env();
    e.st.lock().unwrap().sync = true;
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "complete");
    assert_eq!(e.st.lock().unwrap().polls, 0);
}

#[test]
fn failing_submit_marks_failed_and_releases_spend() {
    let e = env();
    e.st.lock().unwrap().fail_submit = true;
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "failed");
    assert_eq!(r["error"]["code"], "rejected");
    let s = spend_status(&e.ctx, &json!({})).unwrap();
    assert_eq!(s["reserved_usd"], 0.0);
    assert_eq!(s["actual_usd"], 0.0);
}

#[test]
fn recovery_after_provider_id_saved_polls_without_resubmit() {
    let e = env();
    let id = new_job(&e, None);
    {
        let mut c = store::open(&e.ctx).unwrap();
        ledger::reserve(&mut c, &id, 1, 1.0).unwrap();
        store::set_provider_id(&c, &id, "p-existing").unwrap();
    }
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "complete");
    assert_eq!(e.st.lock().unwrap().submits, 0);
    assert_eq!(attempts(&e, &id), 1);
}

#[test]
fn replay_of_an_interrupted_paid_submit_is_held_not_resent() {
    let e = env();
    let id = new_job(&e, None);
    // Crashed after reserving and submitting, before saving an id.
    let key = crash_after_reserve(&e, &id);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "outcome_unknown");
    assert_eq!(r["error"]["code"], "outcome_unknown");
    assert_eq!(r["attempts"], 1, "no new attempt was counted");
    assert_eq!(
        r["outcome_unknown"],
        json!({"attempt": 1, "reserved_usd": 1.0, "idempotency_key": key, "recovered": false, "resolve": ["resubmit", "abandon"]})
    );
    assert_eq!(
        e.st.lock().unwrap().submits,
        0,
        "the provider was never called"
    );
    assert_eq!(ledger_row(&e, &id, 1), (1.0, None), "reservation kept");
    assert_eq!(attempts(&e, &id), 1);
    assert_eq!(
        spend_status(&e.ctx, &json!({})).unwrap()["reserved_usd"],
        1.0
    );
    // The held job is reported by status and list with the same details.
    let st = job_status(&e.ctx, &json!({"job_id": id})).unwrap();
    assert_eq!(
        (
            st["status"].as_str(),
            st["outcome_unknown"]["idempotency_key"].as_str()
        ),
        (Some("outcome_unknown"), Some(key.as_str()))
    );
    let held = job_list(&e.ctx, &json!({"status": "outcome_unknown"})).unwrap();
    assert_eq!(held["jobs"][0]["job_id"], json!(id));
}

#[test]
fn replay_of_an_interrupted_idempotent_submit_reuses_the_key_and_reservation() {
    let e = env();
    e.st.lock().unwrap().idempotent = true;
    let id = new_job(&e, None);
    let key = crash_after_reserve(&e, &id);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "complete");
    let s = e.st.lock().unwrap();
    assert_eq!((s.submits, s.keys.clone()), (1, vec![key]));
    drop(s);
    assert_eq!(attempts(&e, &id), 1, "no second reservation");
    assert_eq!(r["attempts"], 1);
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(1.0)));
}

#[test]
fn ambiguous_submit_error_holds_the_job_and_refuses_a_second_run() {
    let e = env();
    e.st.lock().unwrap().ambiguous = 1;
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "outcome_unknown");
    assert_eq!(
        (r["error"]["code"].as_str(), r["error"]["message"].as_str()),
        (Some("unavailable"), Some("fake 503"))
    );
    assert_eq!(
        r["outcome_unknown"]["idempotency_key"],
        json!(format!("{id}:1"))
    );
    assert_eq!(e.st.lock().unwrap().submits, 1);
    assert_eq!(ledger_row(&e, &id, 1), (1.0, None), "reservation kept");
    // A second run refuses and sends nothing.
    let err = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap_err();
    assert_eq!(err.code, "outcome_unknown");
    assert!(err.message.contains("job resolve"), "{}", err.message);
    assert_eq!(e.st.lock().unwrap().submits, 1);
    // Waiting returns at once rather than blocking on a state only the user can change.
    let t = Instant::now();
    let w = job_wait_with(&e.ctx, &json!({"job_id": id}), &fast()).unwrap();
    assert!(t.elapsed() < Duration::from_secs(5));
    assert_eq!(
        (w["status"].as_str(), w["timed_out"].clone()),
        (Some("outcome_unknown"), json!(false))
    );
    // Cancelling would drop the held reservation: refused too.
    assert_eq!(
        job_cancel_with(&e.ctx, &e.providers, &json!({"job_id": id}))
            .unwrap_err()
            .code,
        "outcome_unknown"
    );
    assert_eq!(
        job_status(&e.ctx, &json!({"job_id": id})).unwrap()["status"],
        "outcome_unknown"
    );
}

#[test]
fn ambiguous_error_from_an_idempotent_provider_still_replays() {
    let e = env();
    {
        let mut s = e.st.lock().unwrap();
        s.idempotent = true;
        s.ambiguous = 1;
    }
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(
        (r["status"].as_str(), r["recoverable"].clone()),
        (Some("submitted"), json!(true))
    );
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "complete");
    let s = e.st.lock().unwrap();
    assert_eq!((s.submits, s.keys.len()), (2, 2));
    assert_eq!(s.keys[0], s.keys[1], "the same key is sent on the replay");
    drop(s);
    assert_eq!(attempts(&e, &id), 1);
}

#[test]
fn connect_failure_does_not_consume_an_attempt_or_double_reserve() {
    let e = env();
    e.st.lock().unwrap().unsent = 2;
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "complete");
    assert_eq!(
        r["attempts"], 1,
        "a send that never left is not a paid attempt"
    );
    let s = e.st.lock().unwrap();
    assert_eq!(s.submits, 3, "two refused connects, then the send");
    assert_eq!(
        s.keys,
        vec![format!("{id}:1"); 3],
        "the same attempt and key every time"
    );
    drop(s);
    assert_eq!(
        attempts(&e, &id),
        1,
        "one ledger reservation, never a second"
    );
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(1.0)));
    let (reserved, actual) =
        ledger::day_totals(&store::open(&e.ctx).unwrap(), &store::today()).unwrap();
    assert_eq!((reserved, actual), (0.0, 1.0));
}

#[test]
fn bounded_connect_retries_fail_the_job_with_the_reservation_released() {
    let e = env();
    e.st.lock().unwrap().unsent = 100;
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(
        r["status"], "failed",
        "a transport failure, never outcome_unknown"
    );
    assert_eq!(r["error"]["code"], "transport");
    assert_eq!(r["attempts"], 1, "no extra paid attempt was counted");
    assert_eq!(
        e.st.lock().unwrap().submits as u32,
        1 + jobs::MAX_CONNECT_RETRIES
    );
    assert_eq!(attempts(&e, &id), 1);
    assert_eq!(
        ledger_row(&e, &id, 1),
        (1.0, Some(0.0)),
        "nothing left this machine, nothing is owed"
    );
    let (reserved, actual) =
        ledger::day_totals(&store::open(&e.ctx).unwrap(), &store::today()).unwrap();
    assert_eq!((reserved, actual), (0.0, 0.0));
    assert!(recoverable_jobs(&e.ctx).unwrap().is_empty());
    // A later run sends nothing.
    let again = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(again["status"], "failed");
    assert_eq!(
        e.st.lock().unwrap().submits as u32,
        1 + jobs::MAX_CONNECT_RETRIES
    );
}

#[test]
fn possibly_delivered_failure_after_a_connect_failure_is_still_held() {
    let e = env();
    {
        let mut s = e.st.lock().unwrap();
        s.unsent = 1;
        s.ambiguous = 1;
    }
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "outcome_unknown");
    assert_eq!(
        r["outcome_unknown"]["idempotency_key"],
        json!(format!("{id}:1"))
    );
    assert_eq!(
        e.st.lock().unwrap().submits,
        2,
        "no blind replay after the possibly-delivered send"
    );
    assert_eq!(attempts(&e, &id), 1);
    assert_eq!(ledger_row(&e, &id, 1), (1.0, None), "reservation kept");
}

#[test]
fn resolve_resubmit_allows_exactly_one_new_attempt() {
    let e = env();
    e.st.lock().unwrap().ambiguous = 1;
    let id = new_job(&e, None);
    run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    let v = job_resolve(&e.ctx, &json!({"job_id": id, "action": "resubmit"})).unwrap();
    assert_eq!(v["status"], "submitted");
    assert!(v.get("outcome_unknown").is_none());
    assert_eq!(
        ledger_row(&e, &id, 1),
        (1.0, Some(0.0)),
        "old reservation reconciled to zero"
    );
    assert_eq!(e.st.lock().unwrap().submits, 1, "resolving sends nothing");
    // Not held any more: a second resolve is refused.
    assert_eq!(
        job_resolve(&e.ctx, &json!({"job_id": id, "action": "resubmit"}))
            .unwrap_err()
            .code,
        "not_outcome_unknown"
    );
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(
        (r["status"].as_str(), r["attempts"].clone()),
        (Some("complete"), json!(2))
    );
    let s = e.st.lock().unwrap();
    assert_eq!(s.submits, 2, "exactly one new submit");
    assert_eq!(
        s.keys,
        vec![format!("{id}:1"), format!("{id}:2")],
        "a new attempt number and key"
    );
    drop(s);
    assert_eq!(ledger_row(&e, &id, 2), (1.0, Some(1.0)));
    assert_eq!(spend_status(&e.ctx, &json!({})).unwrap()["actual_usd"], 1.0);
    // Bad actions are refused.
    assert_eq!(
        job_resolve(&e.ctx, &json!({"job_id": id, "action": "retry"}))
            .unwrap_err()
            .code,
        "invalid_input"
    );
}

#[test]
fn resolve_abandon_fails_the_job_and_counts_the_reservation_as_spent() {
    let e = env();
    e.st.lock().unwrap().ambiguous = 1;
    let id = new_job(&e, None);
    run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    let v = job_resolve(&e.ctx, &json!({"job_id": id, "action": "abandon"})).unwrap();
    assert_eq!(v["status"], "failed");
    assert_eq!(v["error"]["code"], "outcome_unknown_abandoned");
    assert_eq!(v["actual_usd"], 1.0);
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(1.0)));
    let s = spend_status(&e.ctx, &json!({})).unwrap();
    assert_eq!(
        (s["reserved_usd"].clone(), s["actual_usd"].clone()),
        (json!(0.0), json!(1.0))
    );
    assert_eq!(e.st.lock().unwrap().submits, 1);
    // A terminal job runs nothing further.
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "failed");
    assert_eq!(e.st.lock().unwrap().submits, 1);
}

#[test]
fn resolve_resubmit_is_refused_once_every_attempt_is_used() {
    let e = env();
    let id = new_job(&e, None);
    {
        let mut c = store::open(&e.ctx).unwrap();
        c.write(|c| {
            Ok(c.execute(
                "UPDATE jobs SET attempts=?2, status='outcome_unknown' WHERE job_id=?1",
                rightkit_db::rusqlite::params![id, jobs::MAX_ATTEMPTS],
            )?)
        })
        .unwrap();
        ledger::reserve(&mut c, &id, jobs::MAX_ATTEMPTS, 1.0).unwrap();
    }
    assert_eq!(
        job_resolve(&e.ctx, &json!({"job_id": id, "action": "resubmit"}))
            .unwrap_err()
            .code,
        "max_attempts"
    );
    assert_eq!(
        job_resolve(&e.ctx, &json!({"job_id": id, "action": "abandon"})).unwrap()["status"],
        "failed"
    );
}

/// A database written before the hold moved to RightKit: the job row says `outcome_unknown`
/// (set by a plain status update) and the submission row is still `pending`.
fn legacy_hold(e: &Env, id: &str, code: &str) {
    let c = store::open(&e.ctx).unwrap();
    let error = json!({"code": code, "message": "held before the move"}).to_string();
    c.write(|c| {
        Ok(c.execute(
            "UPDATE jobs SET status='outcome_unknown', error_json=?2 WHERE job_id=?1",
            rightkit_db::rusqlite::params![id, error],
        )?)
    })
    .unwrap();
}

#[test]
fn a_job_held_by_the_old_local_code_resolves_through_rightkit() {
    let e = env();
    let id = new_job(&e, None);
    let key = crash_after_reserve(&e, &id);
    legacy_hold(&e, &id, "outcome_unknown");
    let st = job_status(&e.ctx, &json!({"job_id": id})).unwrap();
    assert_eq!(st["outcome_unknown"]["idempotency_key"], json!(key));
    assert_eq!(st["outcome_unknown"]["reserved_usd"], 1.0);
    assert!(
        recoverable_jobs(&e.ctx).unwrap().is_empty(),
        "a held job is never resumed"
    );
    let v = job_resolve(&e.ctx, &json!({"job_id": id, "action": "resubmit"})).unwrap();
    assert_eq!(v["status"], "submitted");
    assert_eq!(v["error"]["code"], "outcome_unknown_resubmitted");
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(0.0)));
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(
        (r["status"].as_str(), r["attempts"].clone()),
        (Some("complete"), json!(2))
    );
    assert_eq!(
        e.st.lock().unwrap().keys,
        vec![format!("{id}:2")],
        "one new attempt with a new key"
    );
    assert_eq!(ledger_row(&e, &id, 2), (1.0, Some(1.0)));

    let held = new_job(&e, None);
    crash_after_reserve(&e, &held);
    legacy_hold(&e, &held, "outcome_unknown");
    let v = job_resolve(&e.ctx, &json!({"job_id": held, "action": "abandon"})).unwrap();
    assert_eq!(
        (v["status"].as_str(), v["error"]["code"].as_str()),
        (Some("failed"), Some("outcome_unknown_abandoned"))
    );
    assert_eq!(
        ledger_row(&e, &held, 1),
        (1.0, Some(1.0)),
        "the abandoned reservation is counted as spent"
    );
}

#[test]
fn the_ledger_refuses_to_release_a_settled_attempt() {
    let e = env();
    let id = new_job(&e, None);
    crash_after_reserve(&e, &id);
    // A charged attempt (settled) must never be released by a resubmit, whatever the error says.
    let mut c = store::open(&e.ctx).unwrap();
    ledger::reconcile(&mut c, &id, 1, 1.0).unwrap();
    legacy_hold(&e, &id, "outcome_unknown");
    let err = c
        .resolve(
            &id,
            &rightkit_job_queue::Resolution::Resubmit,
            Some(store::SUBMITTED),
        )
        .unwrap_err();
    assert_eq!(err.code, jobs::RESULT_RECOVERED);
    assert_eq!(
        store::get_job(&c, &id).unwrap().status,
        "outcome_unknown",
        "still held"
    );
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(1.0)));
}

#[test]
fn recoverable_jobs_skips_a_held_job() {
    let e = env();
    e.st.lock().unwrap().ambiguous = 1;
    let held = new_job(&e, None);
    run_job_with(&e.ctx, &e.providers, &held, &fast()).unwrap();
    let other = new_job(&e, None);
    assert_eq!(recoverable_jobs(&e.ctx).unwrap(), vec![other]);
}

#[test]
fn confirmed_failure_resubmits_as_new_ledger_attempt() {
    // old: any `Failed` resubmitted. new: only for an idempotent adapter (a replay is free).
    let e = env();
    e.st.lock().unwrap().idempotent = true;
    e.st.lock().unwrap().poll_script = VecDeque::from([
        PollOutcome::Failed {
            message: "boom".into(),
        },
        done(),
    ]);
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "complete");
    assert_eq!(e.st.lock().unwrap().submits, 2);
    assert_eq!(attempts(&e, &id), 2);
    assert_eq!(r["attempts"], 2);
    // The failed attempt owes nothing; only the attempt that produced output counts.
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(0.0)));
    assert_eq!(ledger_row(&e, &id, 2), (1.0, Some(1.0)));
    let (res, act) = ledger::day_totals(&store::open(&e.ctx).unwrap(), &store::today()).unwrap();
    assert_eq!((res, act), (0.0, 1.0));
}

#[test]
fn confirmed_failure_of_a_non_idempotent_job_fails_it_released_and_is_not_resubmitted() {
    let e = env();
    e.st.lock().unwrap().poll_script = VecDeque::from([
        PollOutcome::Failed {
            message: "boom".into(),
        },
        done(),
    ]);
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(
        (r["status"].as_str(), r["error"]["code"].as_str()),
        (Some("failed"), Some("provider_failed"))
    );
    assert_eq!(
        (e.st.lock().unwrap().submits, attempts(&e, &id)),
        (1, 1),
        "no second paid attempt"
    );
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(0.0)));
}

#[test]
fn unknown_poll_outcome_holds_the_job_and_keeps_the_reservation() {
    let e = env();
    e.st.lock().unwrap().poll_script = VecDeque::from([
        PollOutcome::Unknown {
            status: "WEIRD".into(),
            detail: "{\"x\":1}".into(),
            completed: false,
        },
        done(),
    ]);
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "outcome_unknown");
    assert!(r["error"]["message"].as_str().unwrap().contains("WEIRD"));
    let (submits, polls) = {
        let st = e.st.lock().unwrap();
        (st.submits, st.polls)
    };
    assert_eq!((submits, polls, attempts(&e, &id)), (1, 1, 1));
    assert_eq!(ledger_row(&e, &id, 1), (1.0, None), "still reserved");
    // A held job is never replayed by a later run.
    assert_eq!(
        run_job_with(&e.ctx, &e.providers, &id, &fast())
            .unwrap_err()
            .code,
        "outcome_unknown"
    );
    assert_eq!(e.st.lock().unwrap().submits, 1);
}

#[test]
fn completed_without_usable_output_holds_settled_and_resubmit_is_refused() {
    let e = env();
    e.st.lock().unwrap().poll_script = VecDeque::from([PollOutcome::Unknown {
        status: "completed, no usable media".into(),
        detail: String::new(),
        completed: true,
    }]);
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(
        (r["status"].as_str(), r["error"]["code"].as_str()),
        (Some("outcome_unknown"), Some("result_unusable"))
    );
    assert_eq!(
        ledger_row(&e, &id, 1),
        (1.0, Some(1.0)),
        "settled at the estimate"
    );
    assert_eq!(
        jobs::resolve_job(&e.ctx, &id, "resubmit").unwrap_err().code,
        "result_unusable"
    );
    // The listing must not offer the refused action.
    let held = r["outcome_unknown"]["resolve"].clone();
    assert_eq!(
        held,
        json!(["abandon"]),
        "result_unusable offers abandon only"
    );
    let v = jobs::resolve_job(&e.ctx, &id, "abandon").unwrap();
    assert_eq!(v["status"], "failed");
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(1.0)));
    let audit = ledger::setting_audit(&store::open(&e.ctx).unwrap(), 10).unwrap();
    assert!(
        audit
            .iter()
            .any(|r| r["command"] == "job.resolve" && r["detail"]["action"] == "abandon"),
        "{audit:?}"
    );
}

#[test]
fn poll_error_on_an_accepted_paid_job_holds_instead_of_releasing() {
    // old: a non-retryable poll error failed the job and released the reservation to 0.
    // new: the job was accepted and may still bill (a 404 may only mean it expired): held.
    let e = env();
    e.st.lock().unwrap().poll_error = Some(ProviderError::new("not_found", "gone", false));
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "outcome_unknown");
    assert_eq!(ledger_row(&e, &id, 1), (1.0, None));
    let s = spend_status(&e.ctx, &json!({})).unwrap();
    assert_eq!(s["reserved_usd"], json!(1.0));
    let v = jobs::resolve_job(&e.ctx, &id, "abandon").unwrap();
    assert_eq!(v["status"], "failed");
    assert_eq!(
        ledger_row(&e, &id, 1),
        (1.0, Some(1.0)),
        "abandon counts it as spent"
    );
}

#[test]
fn descriptor_failure_of_a_paid_result_holds_it_settled() {
    // old: released to 0 and failed `no_output`. new: the provider completed and charged.
    let e = env();
    e.st.lock().unwrap().poll_script = VecDeque::from([PollOutcome::Completed { outputs: vec![] }]);
    let id = new_job(&e, None);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(
        (r["status"].as_str(), r["error"]["code"].as_str()),
        (Some("outcome_unknown"), Some("result_unusable"))
    );
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(1.0)));
    let s = spend_status(&e.ctx, &json!({})).unwrap();
    assert_eq!(
        (s["reserved_usd"].clone(), s["actual_usd"].clone()),
        (json!(0.0), json!(1.0))
    );
}

#[test]
fn cancelling_an_accepted_paid_job_without_a_provider_cancel_holds_and_keeps_the_reservation() {
    // old: released the reservation, then called the provider's no-op cancel.
    // new: the Fake has no cancel endpoint (`can_cancel` false): held, reservation kept.
    let e = env();
    let id = new_job(&e, None);
    crash_after_reserve(&e, &id);
    store::set_provider_id(&store::open(&e.ctx).unwrap(), &id, "p1").unwrap();
    let v = job_cancel_with(&e.ctx, &e.providers, &json!({"job_id": id})).unwrap();
    assert_eq!(v["status"], "outcome_unknown");
    assert_eq!(v["cancel"]["applied"], false);
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .contains("cancel requested"));
    assert_eq!(ledger_row(&e, &id, 1), (1.0, None));
    let v = jobs::resolve_job(&e.ctx, &id, "abandon").unwrap();
    assert_eq!(v["status"], "failed");
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(1.0)));
}

#[test]
fn cancelling_while_a_paid_submit_is_out_keeps_the_charge_and_the_result() {
    for sync in [true, false] {
        let e = env();
        e.st.lock().unwrap().sync = sync;
        let id = new_job(&e, None);
        let (ctx, st, job) = (e.ctx.clone(), e.st.clone(), id.clone());
        e.st.lock().unwrap().mid_submit = Some(Box::new(move || {
            let providers: Vec<Box<dyn Provider>> = vec![Box::new(Fake(st))];
            job_cancel_with(&ctx, &providers, &json!({"job_id": job})).unwrap();
        }));
        let v = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
        assert_eq!(v["status"], "cancelled");
        assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(1.0)));
        // A result that came with the reply is indexed.
        let assets = store::open(&e.ctx).unwrap().artifacts(&id).unwrap();
        assert_eq!(assets.len(), usize::from(sync));
        // An id the provider gave after the cancel stays on record.
        let events = store::events(&store::open(&e.ctx).unwrap(), &id).unwrap();
        let kept = events
            .iter()
            .any(|ev| ev["message"].as_str().is_some_and(|m| m.contains("job p1")));
        assert_eq!(kept, !sync);
    }
}

#[test]
fn a_cancelled_job_whose_runner_died_is_counted_as_spent_at_the_next_start() {
    let e = env();
    let id = new_job(&e, None);
    crash_after_reserve(&e, &id);
    let runner = jobs::try_lock(&e.ctx, &id).unwrap();
    job_cancel_with(&e.ctx, &e.providers, &json!({"job_id": id})).unwrap();
    // The runner still holds the job: its reservation is left to the reply.
    recoverable_jobs(&e.ctx).unwrap();
    assert_eq!(ledger_row(&e, &id, 1), (1.0, None));
    drop(runner);
    recoverable_jobs(&e.ctx).unwrap();
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(1.0)));
}

#[test]
fn cancelling_releases_the_open_reservation() {
    let e = env();
    let id = new_job(&e, None);
    crash_after_reserve(&e, &id);
    assert_eq!(
        spend_status(&e.ctx, &json!({})).unwrap()["reserved_usd"],
        1.0
    );
    let v = job_cancel_with(&e.ctx, &e.providers, &json!({"job_id": id})).unwrap();
    assert_eq!(v["status"], "cancelled");
    assert_eq!(ledger_row(&e, &id, 1), (1.0, Some(0.0)));
    let s = spend_status(&e.ctx, &json!({})).unwrap();
    assert_eq!(
        (s["reserved_usd"].clone(), s["actual_usd"].clone()),
        (json!(0.0), json!(0.0))
    );
}

#[test]
fn spend_cap_blocks() {
    let e = env();
    spend_set_cap(&e.ctx, &json!({"cap_usd": 1.5})).unwrap();
    let a = new_job(&e, None);
    run_job_with(&e.ctx, &e.providers, &a, &fast()).unwrap();
    // Second job no longer fits: refused up front.
    let err = generate_with(&e.ctx, &e.providers, &gen_input(None), false).unwrap_err();
    assert_eq!(err.code, "spend_cap");
    // And the authoritative reservation refuses too.
    let c = {
        let mut conn = store::open(&e.ctx).unwrap();
        let r = ledger::reserve(&mut conn, "other", 1, 1.0);
        r.unwrap_err()
    };
    assert_eq!(c.code, "spend_cap");
    assert_eq!(spend_status(&e.ctx, &json!({})).unwrap()["cap_usd"], 1.5);
}

fn budgeted(remaining: Value) -> Value {
    let mut v = gen_input(None);
    v["caller_budget"] = json!({"project": "proj-1", "remaining_usd": remaining});
    v
}

#[test]
fn caller_budget_refuses_over_budget_before_any_job_or_reservation() {
    let e = env();
    // The fake provider estimates 1.0 USD; the budget has 0.5 left.
    for dry_run in [false, true] {
        let err = generate_with(&e.ctx, &e.providers, &budgeted(json!(0.5)), dry_run).unwrap_err();
        assert_eq!(err.code, "caller_budget_exceeded", "dry_run={dry_run}");
        let d = err.details.expect("typed details");
        assert_eq!(
            (
                d["project"].as_str(),
                d["needed"].as_f64(),
                d["remaining"].as_f64()
            ),
            (Some("proj-1"), Some(1.0), Some(0.5))
        );
    }
    assert!(job_list(&e.ctx, &json!({})).unwrap()["jobs"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(e.st.lock().unwrap().submits, 0);
    // Unusable budgets are refused by name, never read as "no budget".
    for bad in [json!(-1.0), json!("5"), Value::Null] {
        let err = generate_with(&e.ctx, &e.providers, &budgeted(bad.clone()), false).unwrap_err();
        assert_eq!(err.code, "invalid_caller_budget", "{bad}");
    }
    let half = {
        let mut v = gen_input(None);
        v["caller_budget"] = json!({"project": "proj-1"});
        v
    };
    assert_eq!(
        generate_with(&e.ctx, &e.providers, &half, false)
            .unwrap_err()
            .code,
        "invalid_caller_budget"
    );
}

#[test]
fn caller_budget_accepts_under_budget_and_reports_the_spend() {
    let e = env();
    let made = generate_with(&e.ctx, &e.providers, &budgeted(json!(1.5)), false).unwrap();
    let id = made["job_id"].as_str().unwrap().to_string();
    let done = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(done["status"], "complete");
    let status = job_status(&e.ctx, &json!({"job_id": id})).unwrap();
    let spend = &status["spend"];
    assert_eq!(spend["project"], "proj-1");
    assert_eq!(spend["reserved_usd"], 1.0, "{spend}");
    assert!(spend["actual_usd"].as_f64().is_some(), "{spend}");
    assert_eq!(spend["run_reserved_usd"], spend["reserved_usd"]);
    assert_eq!(
        job_spend(&e.ctx, &id).unwrap().unwrap()["project"],
        "proj-1"
    );
    // No budget: no `spend` object, behaviour unchanged.
    let plain = new_job(&e, Some("plain"));
    run_job_with(&e.ctx, &e.providers, &plain, &fast()).unwrap();
    assert!(job_status(&e.ctx, &json!({"job_id": plain}))
        .unwrap()
        .get("spend")
        .is_none());
}

#[test]
fn runner_refuses_when_the_caller_budget_is_spent_and_fails_the_job_unreserved() {
    let e = env();
    let id = generate_with(&e.ctx, &e.providers, &budgeted(json!(1.5)), false).unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    // 0.8 of the budget was already reserved against this job; this attempt's 1.0 no longer fits.
    // (`ledger::reserve_budgeted` would also move the job's attempt count, so reserve through
    // the ledger's own attempt function.)
    {
        let conn = store::open(&e.ctx).unwrap();
        let budget = ledger::CallerBudget::new("proj-1", 1.5).unwrap();
        let h = conn.spend().clone();
        let a = ledger::Attempt {
            job_id: &id,
            attempt: 9,
            est_usd: 0.8,
            route: "test",
            scope: None,
            budget: Some(&budget),
            process: None,
            day: store::today(),
        };
        conn.write(|c| ledger::reserve_attempt_on(&ledger::lock(&h), c, &a))
            .unwrap();
    }
    let err = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap_err();
    assert_eq!(err.code, "caller_budget_exceeded");
    let d = err.details.expect("typed details");
    assert_eq!(
        (d["project"].as_str(), d["needed"].as_f64()),
        (Some("proj-1"), Some(1.0))
    );
    assert!((d["remaining"].as_f64().unwrap() - 0.7).abs() < 1e-9, "{d}");
    assert_eq!(
        e.st.lock().unwrap().submits,
        0,
        "nothing was sent to the provider"
    );
    assert_eq!(
        attempts(&e, &id),
        1,
        "only the earlier reservation exists; this attempt reserved nothing"
    );
    let status = job_status(&e.ctx, &json!({"job_id": id})).unwrap();
    assert_eq!(status["status"], "failed");
    assert_eq!(status["error"]["code"], "caller_budget_exceeded");
}

#[test]
fn runner_refuses_when_cap_exhausted() {
    let e = env();
    let id = new_job(&e, None);
    spend_set_cap(&e.ctx, &json!({"cap_usd": 0.5})).unwrap();
    let err = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap_err();
    assert_eq!(err.code, "spend_cap");
    assert_eq!(e.st.lock().unwrap().submits, 0);
    assert_eq!(
        job_status(&e.ctx, &json!({"job_id": id})).unwrap()["status"],
        "failed"
    );
}

#[test]
fn request_id_dedup_returns_same_job() {
    let e = env();
    let a = generate_with(&e.ctx, &e.providers, &gen_input(Some("req-1")), false).unwrap();
    let b = generate_with(&e.ctx, &e.providers, &gen_input(Some("req-1")), false).unwrap();
    assert_eq!(a["job_id"], b["job_id"]);
    assert_eq!(a["deduplicated"], false);
    assert_eq!(b["deduplicated"], true);
    assert_eq!(b["request_id"], "req-1");
    assert_eq!(
        job_list(&e.ctx, &json!({})).unwrap()["jobs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn lock_prevents_two_runners() {
    let e = env();
    let id = new_job(&e, None);
    let held = jobs::try_lock(&e.ctx, &id).unwrap().expect("first lock");
    assert!(jobs::try_lock(&e.ctx, &id).unwrap().is_none());
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "locked_elsewhere");
    assert!(recoverable_jobs(&e.ctx).unwrap().is_empty());
    // From another thread too.
    let ctx = e.ctx.clone();
    let id2 = id.clone();
    assert!(
        std::thread::spawn(move || jobs::try_lock(&ctx, &id2).unwrap().is_none())
            .join()
            .unwrap()
    );
    drop(held);
    assert_eq!(recoverable_jobs(&e.ctx).unwrap(), vec![id.clone()]);
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "complete");
    assert!(recoverable_jobs(&e.ctx).unwrap().is_empty());
}

#[test]
fn unacked_results_survive_cleanup() {
    let e = env();
    e.st.lock().unwrap().sync = true;
    let a = new_job(&e, None);
    let b = new_job(&e, None);
    for id in [&a, &b] {
        run_job_with(&e.ctx, &e.providers, id, &fast()).unwrap();
    }
    let pa = job_result(&e.ctx, &json!({"job_id": a})).unwrap()["assets"][0]["path"]
        .as_str()
        .unwrap()
        .to_string();
    let pb = job_result(&e.ctx, &json!({"job_id": b})).unwrap()["assets"][0]["path"]
        .as_str()
        .unwrap()
        .to_string();
    job_ack(&e.ctx, &json!({"job_id": b, "consumer": "cutright"})).unwrap();
    // Not old enough yet: nothing deleted.
    assert_eq!(crate::descriptor::cleanup_acked(&e.ctx, 1).unwrap(), 0);
    assert!(std::path::Path::new(&pb).exists());
    // Old enough: only the acked one goes.
    assert_eq!(crate::descriptor::cleanup_acked(&e.ctx, 0).unwrap(), 1);
    assert!(
        std::path::Path::new(&pa).exists(),
        "un-acked result survives"
    );
    assert!(!std::path::Path::new(&pb).exists());
    assert!(job_result(&e.ctx, &json!({"job_id": a})).is_ok());
    assert_eq!(
        job_result(&e.ctx, &json!({"job_id": b})).unwrap_err().code,
        "result_cleaned"
    );
}

#[test]
fn dry_run_writes_nothing() {
    let e = env();
    let r = generate_with(&e.ctx, &e.providers, &gen_input(Some("x")), true).unwrap();
    assert_eq!(r["dry_run"], true);
    assert_eq!(r["est_usd"], 1.0);
    assert!(r["would_submit"].is_object());
    assert!(!e.ctx.db_path().exists());
    assert!(!e.ctx.library_dir().exists());
    let bad = json!({"kind":"image","provider":"fake","model":"nope","prompt":"x"});
    assert_eq!(
        generate_with(&e.ctx, &e.providers, &bad, true)
            .unwrap_err()
            .code,
        "unknown_model"
    );
    let empty = json!({"kind":"image","provider":"fake","model":"fake-img","prompt":"  "});
    assert_eq!(
        generate_with(&e.ctx, &e.providers, &empty, true)
            .unwrap_err()
            .code,
        "invalid_input"
    );
    assert!(!e.ctx.db_path().exists());
}

#[test]
fn cancel_stops_runner_and_readiness_is_live() {
    let e = env();
    let id = new_job(&e, None);
    job_cancel_with(&e.ctx, &e.providers, &json!({"job_id": id})).unwrap();
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "cancelled");
    assert_eq!(e.st.lock().unwrap().submits, 0);
    let rd = readiness_with(&e.ctx, &e.providers);
    assert_eq!(rd["db_ok"], true);
    assert_eq!(rd["providers"][0]["configured"], true);
    credentials_set_with(
        &e.ctx,
        &e.providers,
        &json!({"provider":"fake","api_key":""}),
    )
    .unwrap();
    assert_eq!(
        readiness_with(&e.ctx, &e.providers)["providers"][0]["configured"],
        false
    );
}

#[test]
fn generate_without_key_creates_no_job() {
    let e = env();
    credentials_set_with(
        &e.ctx,
        &e.providers,
        &json!({"provider":"fake","api_key":""}),
    )
    .unwrap();
    let err = generate_with(&e.ctx, &e.providers, &gen_input(Some("nokey")), false).unwrap_err();
    assert_eq!(err.code, "no_credentials");
    let jobs = job_list(&e.ctx, &json!({})).unwrap();
    assert_eq!(jobs["jobs"].as_array().map(Vec::len).unwrap_or(0), 0);
}

fn first_asset(e: &Env, job_id: &str) -> Value {
    job_result(&e.ctx, &json!({"job_id": job_id})).unwrap()["assets"][0].clone()
}

#[test]
fn failed_and_cancelled_runs_emit_failed_stage() {
    let e = env();
    e.st.lock().unwrap().fail_submit = true;
    let id = new_job(&e, None);
    run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    let p = job_status(&e.ctx, &json!({"job_id": id})).unwrap()["progress"].clone();
    assert_eq!(
        (p["status"].as_str(), p["stage"].as_str()),
        (Some("failed"), Some("failed"))
    );
    assert_eq!(p["message"], "bad");
}

#[test]
fn wait_runs_in_process_and_returns_final_record() {
    let e = env();
    e.st.lock().unwrap().poll_script = VecDeque::from([PollOutcome::Running, done()]);
    let mut input = gen_input(Some("w1"));
    input["wait"] = json!(true);
    assert!(wants_wait(&input));
    let r = generate_wait_with(&e.ctx, &e.providers, &input, &fast()).unwrap();
    assert_eq!(r["status"], "complete");
    assert_eq!(r["request_id"], "w1");
    assert_eq!(r["progress"]["stage"], "complete");
    assert_eq!(r["result"]["assets"][0]["media"]["width"], 7);
    // `wait` never reaches the stored request.
    assert!(r["request"].get("wait").is_none());
    // Repeat with the same request id returns the same finished job.
    let again = generate_wait_with(&e.ctx, &e.providers, &input, &fast()).unwrap();
    assert_eq!(again["job_id"], r["job_id"]);
    assert_eq!(e.st.lock().unwrap().submits, 1);
}

#[test]
fn asset_resolve_by_id_and_unknown() {
    let e = env();
    e.st.lock().unwrap().sync = true;
    let id = new_job(&e, None);
    run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    let a = first_asset(&e, &id);
    let r = asset_resolve(&e.ctx, &json!({"asset_id": a["asset_id"]})).unwrap();
    assert_eq!(r["job_id"], id.as_str());
    assert_eq!(r["path"], a["path"]);
    assert_eq!(r["sha256"], a["sha256"]);
    assert_eq!(r["bytes"], a["bytes"]);
    assert_eq!(r["mime"], "image/png");
    assert_eq!(r["exists"], true);
    assert_eq!(
        asset_resolve(&e.ctx, &json!({"asset_id": "nope"}))
            .unwrap_err()
            .code,
        "asset_not_found"
    );
    assert_eq!(
        asset_resolve(&e.ctx, &json!({})).unwrap_err().code,
        "invalid_input"
    );
}

#[test]
fn asset_resolve_falls_back_to_descriptor_for_legacy_jobs() {
    let e = env();
    e.st.lock().unwrap().sync = true;
    let id = new_job(&e, None);
    run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    let a = first_asset(&e, &id);
    store::open(&e.ctx)
        .unwrap()
        .write(|c| Ok(c.execute("DELETE FROM assets", [])?))
        .unwrap();
    let r = asset_resolve(&e.ctx, &json!({"asset_id": a["asset_id"]})).unwrap();
    assert_eq!(r["exists"], true);
    assert_eq!(r["job_id"], id.as_str());
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for ent in std::fs::read_dir(from).unwrap() {
        let ent = ent.unwrap();
        let dest = to.join(ent.file_name());
        if ent.path().is_dir() {
            copy_dir(&ent.path(), &dest);
        } else {
            std::fs::copy(ent.path(), dest).unwrap();
        }
    }
}

#[test]
fn asset_resolve_survives_a_moved_library_and_checks_sha() {
    let e = env();
    e.st.lock().unwrap().sync = true;
    let id = new_job(&e, None); // never acked
    run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    let a = first_asset(&e, &id);
    // Same database; library copied elsewhere and the old one gone.
    let moved = Dir::new();
    copy_dir(&e.ctx.library_dir(), &moved.0.join("library"));
    std::fs::remove_dir_all(e.ctx.library_dir()).unwrap();
    let ctx2 = e.ctx.clone().with_library_dir(moved.0.join("library"));
    let r = asset_resolve(&ctx2, &json!({"asset_id": a["asset_id"]})).unwrap();
    assert_eq!(r["exists"], true);
    let p = r["path"].as_str().unwrap();
    assert!(p.starts_with(moved.0.to_str().unwrap()), "{p}");
    assert_eq!(
        std::fs::read(p).unwrap().len() as i64,
        a["bytes"].as_i64().unwrap()
    );
    // The un-acked job result is still retrievable too.
    assert!(job_result(&ctx2, &json!({"job_id": id})).is_ok());
    // Tampered file in the new location is rejected.
    std::fs::write(p, b"tampered").unwrap();
    assert_eq!(
        asset_resolve(&ctx2, &json!({"asset_id": a["asset_id"]}))
            .unwrap_err()
            .code,
        "asset_corrupt"
    );
    // Missing everywhere: exists:false rather than an error.
    std::fs::remove_file(p).unwrap();
    assert_eq!(
        asset_resolve(&ctx2, &json!({"asset_id": a["asset_id"]})).unwrap()["exists"],
        false
    );
}

fn file_count(dir: &std::path::Path) -> usize {
    walk(dir)
}
fn walk(dir: &std::path::Path) -> usize {
    match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .flatten()
            // `facts.json` sits beside each asset and is removed with it; count media files.
            .map(|e| {
                if e.path().is_dir() {
                    walk(&e.path())
                } else {
                    usize::from(e.file_name() != "facts.json")
                }
            })
            .sum(),
        Err(_) => 0,
    }
}

#[test]
fn cleanup_never_touches_unacked_complete_jobs() {
    let e = env();
    e.st.lock().unwrap().sync = true;
    let id = new_job(&e, None);
    run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    // Make it arbitrarily old.
    store::open(&e.ctx)
        .unwrap()
        .write(|c| Ok(c.execute("UPDATE jobs SET updated_at='2000-01-01T00:00:00Z'", [])?))
        .unwrap();
    let before = file_count(&e.ctx.library_dir());
    assert_eq!(before, 1);
    for days in [0, 1, 365, 100_000] {
        assert_eq!(crate::descriptor::cleanup_acked(&e.ctx, days).unwrap(), 0);
    }
    assert_eq!(file_count(&e.ctx.library_dir()), before);
    assert!(job_result(&e.ctx, &json!({"job_id": id})).is_ok());
    assert_eq!(
        asset_resolve(
            &e.ctx,
            &json!({"asset_id": first_asset(&e, &id)["asset_id"]})
        )
        .unwrap()["exists"],
        true
    );
    // Once acked and old, cleanup removes the files; the asset record remains.
    job_ack(&e.ctx, &json!({"job_id": id, "consumer": "cutright"})).unwrap();
    store::open(&e.ctx)
        .unwrap()
        .write(|c| Ok(c.execute("UPDATE jobs SET updated_at='2000-01-01T00:00:00Z'", [])?))
        .unwrap();
    let aid = first_asset(&e, &id)["asset_id"].clone();
    assert_eq!(crate::descriptor::cleanup_acked(&e.ctx, 1).unwrap(), 1);
    assert_eq!(file_count(&e.ctx.library_dir()), 0);
    assert_eq!(
        asset_resolve(&e.ctx, &json!({"asset_id": aid})).unwrap()["exists"],
        false
    );
}

#[test]
fn no_other_api_deletes_assets() {
    let e = env();
    e.st.lock().unwrap().sync = true;
    let id = new_job(&e, None);
    run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    let before = file_count(&e.ctx.library_dir());
    job_cancel_with(&e.ctx, &e.providers, &json!({"job_id": id})).unwrap();
    assert_eq!(
        job_status(&e.ctx, &json!({"job_id": id})).unwrap()["status"],
        "complete"
    );
    job_ack(&e.ctx, &json!({"job_id": id, "consumer": "c"})).unwrap();
    let _ = job_list(&e.ctx, &json!({}));
    let _ = job_result(&e.ctx, &json!({"job_id": id}));
    let _ = asset_resolve(
        &e.ctx,
        &json!({"asset_id": first_asset(&e, &id)["asset_id"]}),
    );
    // Re-running a finished job, recovery scans and credential changes keep files too.
    run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    let _ = recoverable_jobs(&e.ctx);
    credentials_set_with(
        &e.ctx,
        &e.providers,
        &json!({"provider":"fake","api_key":""}),
    )
    .unwrap();
    assert_eq!(file_count(&e.ctx.library_dir()), before);
    assert!(job_result(&e.ctx, &json!({"job_id": id})).is_ok());
    // And a failed job (store_asset is only reached on success) never deletes.
    let e2 = env();
    e2.st.lock().unwrap().fail_submit = true;
    let bad = new_job(&e2, None);
    run_job_with(&e2.ctx, &e2.providers, &bad, &fast()).unwrap();
    assert!(!e2.ctx.library_dir().exists());
}

// ---- Concurrency, wait timeouts, idempotent re-generate ----

fn ledger_rows(e: &Env) -> i64 {
    store::open(&e.ctx)
        .unwrap()
        .read(|c| {
            Ok(
                c.query_row("SELECT COUNT(*) FROM media_gen_spend_attempts", [], |r| {
                    r.get(0)
                })?,
            )
        })
        .unwrap()
}

fn job_rows(e: &Env) -> i64 {
    store::open(&e.ctx)
        .unwrap()
        .read(|c| Ok(c.query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0))?))
        .unwrap()
}

#[test]
fn parallel_generates_create_distinct_jobs_without_busy_errors() {
    let e = env();
    const N: usize = 16;
    let barrier = Barrier::new(N);
    let ids: Vec<String> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..N)
            .map(|i| {
                let (e, b) = (&e, &barrier);
                s.spawn(move || {
                    b.wait(); // everyone hits a brand-new database at once
                    let r = generate_with(
                        &e.ctx,
                        &e.providers,
                        &gen_input(Some(&format!("par-{i}"))),
                        false,
                    )
                    .expect("no busy/db error under contention");
                    assert_eq!(r["deduplicated"], false);
                    r["job_id"].as_str().unwrap().to_string()
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut uniq = ids.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), N);
    assert_eq!(job_rows(&e), N as i64);
}

#[test]
fn spend_reservation_under_the_cap_is_exact_under_contention() {
    let e = env();
    e.st.lock().unwrap().sync = true;
    spend_set_cap(&e.ctx, &json!({"cap_usd": 5.0})).unwrap();
    const N: usize = 16;
    let ids: Vec<String> = (0..N)
        .map(|i| new_job(&e, Some(&format!("cap-{i}"))))
        .collect();
    let barrier = Barrier::new(N);
    let outcomes: Vec<GenResult<Value>> = std::thread::scope(|s| {
        let hs: Vec<_> = ids
            .iter()
            .map(|id| {
                let (e, b) = (&e, &barrier);
                s.spawn(move || {
                    b.wait();
                    run_job_with(&e.ctx, &e.providers, id, &fast())
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let done = outcomes
        .iter()
        .filter(|r| matches!(r, Ok(v) if v["status"] == "complete"))
        .count();
    let capped = outcomes
        .iter()
        .filter(|r| matches!(r, Err(x) if x.code == "spend_cap"))
        .count();
    assert_eq!(
        (done, capped),
        (5, N - 5),
        "only a busy/db error would break this: {outcomes:?}"
    );
    assert_eq!(
        ledger_rows(&e),
        5,
        "exactly the cap's worth of reservations"
    );
    assert_eq!(
        e.st.lock().unwrap().submits,
        5,
        "nothing past the cap reached the provider"
    );
    let st = spend_status(&e.ctx, &json!({})).unwrap();
    assert!(
        st["reserved_usd"].as_f64().unwrap() + st["actual_usd"].as_f64().unwrap() <= 5.0 + 1e-9
    );
}

#[test]
fn same_request_id_in_parallel_yields_one_job_and_one_runner() {
    let e = env();
    e.st.lock().unwrap().poll_script = VecDeque::from([
        PollOutcome::Running,
        PollOutcome::Running,
        PollOutcome::Running,
        done(),
    ]);
    const K: usize = 16;
    let barrier = Barrier::new(K);
    let made: Vec<Value> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..K)
            .map(|_| {
                let (e, b) = (&e, &barrier);
                s.spawn(move || {
                    b.wait();
                    generate_with(&e.ctx, &e.providers, &gen_input(Some("same")), false).unwrap()
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(job_rows(&e), 1);
    assert!(made.iter().all(|m| m["job_id"] == made[0]["job_id"]));
    assert_eq!(
        made.iter().filter(|m| m["deduplicated"] == false).count(),
        1
    );
    assert_eq!(
        made.iter().filter(|m| m["deduplicated"] == true).count(),
        K - 1
    );

    // Every caller then runs the job at once (generate --wait style).
    let id = made[0]["job_id"].as_str().unwrap().to_string();
    let barrier = Barrier::new(K);
    // The only other legitimate answer to a run is the wall-clock pause:
    // once `RunOptions::total` elapses the runner returns the job still
    // `submitted`/`running` with `recoverable: true`. Every DB write
    // fsyncs, so on a loaded machine the 10s of `fast()` can run out
    // (item 197); this test is about exclusivity, not run time, so give
    // the winning runner a limit that load cannot reach.
    let patient = RunOptions {
        total: Duration::from_secs(300),
        ..fast()
    };
    let outcomes: Vec<GenResult<Value>> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..K)
            .map(|_| {
                let (e, b, id, o) = (&e, &barrier, &id, &patient);
                s.spawn(move || {
                    b.wait();
                    run_job_with(&e.ctx, &e.providers, id, o)
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let runs: Vec<Value> = outcomes
        .iter()
        .map(|r| {
            r.as_ref()
                .unwrap_or_else(|x| {
                    panic!("a duplicate runner got an error: {x:?}; all: {outcomes:?}")
                })
                .clone()
        })
        .collect();
    assert!(
        runs.iter()
            .all(|r| r["status"] == "complete" || r["status"] == "locked_elsewhere"),
        "unexpected run status: {runs:?}"
    );
    assert!(runs.iter().any(|r| r["status"] == "complete"));
    assert_eq!(e.st.lock().unwrap().submits, 1, "one runner drove the job");
    assert_eq!(attempts(&e, &id), 1, "one ledger reservation per attempt");
    assert_eq!(
        job_status(&e.ctx, &json!({"job_id": id})).unwrap()["status"],
        "complete"
    );
}

#[test]
fn job_wait_follows_a_job_driven_elsewhere_and_times_out_without_killing_it() {
    let e = env();
    let id = new_job(&e, None);
    // Another "process" holds the lock and is not progressing: wait times out.
    let held = jobs::try_lock(&e.ctx, &id).unwrap().unwrap();
    let t = Instant::now();
    let v = job_wait_with(&e.ctx, &json!({"job_id": id, "timeout_s": 0.2}), &fast()).unwrap();
    assert!(t.elapsed() >= Duration::from_millis(200));
    assert_eq!(v["timed_out"], true);
    assert_eq!(v["status"], "submitted");
    assert!(v.get("result").is_none());
    // job.wait neither took the lock nor altered the job.
    assert!(jobs::try_lock(&e.ctx, &id).unwrap().is_none());
    assert_eq!(attempts(&e, &id), 0);
    drop(held);

    // Now a runner in another thread drives it while job.wait only watches.
    e.st.lock().unwrap().poll_script =
        VecDeque::from([PollOutcome::Running, PollOutcome::Running, done()]);
    let v = std::thread::scope(|s| {
        let runner = s.spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap()
        });
        let v = job_wait_with(&e.ctx, &json!({"job_id": id, "timeout_s": 30}), &fast()).unwrap();
        runner.join().unwrap();
        v
    });
    assert_eq!(v["timed_out"], false);
    assert_eq!(v["status"], "complete");
    assert!(v["result"]["assets"][0]["asset_id"].is_string());
    // Already terminal: returns at once even with a zero timeout.
    let v = job_wait_with(&e.ctx, &json!({"job_id": id, "timeout_s": 0}), &fast()).unwrap();
    assert_eq!(
        (v["status"].as_str(), v["timed_out"].clone()),
        (Some("complete"), json!(false))
    );
    assert_eq!(
        job_wait(&e.ctx, &json!({"job_id": "missing"}))
            .unwrap_err()
            .code,
        "job_not_found"
    );
    assert_eq!(
        job_wait(&e.ctx, &json!({"job_id": id, "timeout_s": -1}))
            .unwrap_err()
            .code,
        "invalid_input"
    );
    assert_eq!(
        job_wait(&e.ctx, &json!({"job_id": id, "timeout_s": "soon"}))
            .unwrap_err()
            .code,
        "invalid_input"
    );
}

#[test]
fn repeating_generate_after_completion_and_ack_returns_the_finished_job() {
    let e = env();
    e.st.lock().unwrap().sync = true;
    // Cap is exactly used up by the one job: a repeat must not be refused.
    spend_set_cap(&e.ctx, &json!({"cap_usd": 1.0})).unwrap();
    let first = generate_with(&e.ctx, &e.providers, &gen_input(Some("crash")), false).unwrap();
    let id = first["job_id"].as_str().unwrap().to_string();
    run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    let expected = job_result(&e.ctx, &json!({"job_id": id})).unwrap();

    let again = generate_with(&e.ctx, &e.providers, &gen_input(Some("crash")), false).unwrap();
    assert_eq!(
        (
            again["job_id"].as_str(),
            again["status"].as_str(),
            again["deduplicated"].clone()
        ),
        (Some(id.as_str()), Some("complete"), json!(true))
    );
    assert_eq!(
        job_result(&e.ctx, &json!({"job_id": id})).unwrap(),
        expected
    );
    // generate --wait on the same id returns the result without new work.
    let w = generate_wait_with(&e.ctx, &e.providers, &gen_input(Some("crash")), &fast()).unwrap();
    assert_eq!(w["status"], "complete");
    assert_eq!(w["result"], expected);
    assert_eq!(
        (e.st.lock().unwrap().submits, job_rows(&e), ledger_rows(&e)),
        (1, 1, 1)
    );

    // After ack the same holds, and assets stay until cleanup_acked.
    job_ack(&e.ctx, &json!({"job_id": id, "consumer": "cutright"})).unwrap();
    let again = generate_with(&e.ctx, &e.providers, &gen_input(Some("crash")), false).unwrap();
    assert_eq!(
        (again["job_id"].as_str(), again["status"].as_str()),
        (Some(id.as_str()), Some("complete"))
    );
    let res = job_result(&e.ctx, &json!({"job_id": id})).unwrap();
    assert_eq!(res["acked_by"], "cutright");
    let path = res["assets"][0]["path"].as_str().unwrap().to_string();
    assert!(std::path::Path::new(&path).exists());
    assert_eq!(crate::descriptor::cleanup_acked(&e.ctx, 1).unwrap(), 0);
    assert!(std::path::Path::new(&path).exists());
    assert_eq!(crate::descriptor::cleanup_acked(&e.ctx, 0).unwrap(), 1);
    assert!(!std::path::Path::new(&path).exists());
    let again = generate_with(&e.ctx, &e.providers, &gen_input(Some("crash")), false).unwrap();
    assert_eq!(again["job_id"], json!(id));
    assert_eq!(
        job_result(&e.ctx, &json!({"job_id": id})).unwrap_err().code,
        "result_cleaned"
    );
    assert_eq!(e.st.lock().unwrap().submits, 1);
}

#[test]
fn job_result_follows_a_moved_library() {
    let mut v =
        json!({"assets": [{"asset_id": "a1", "path": "/nonexistent/old/library/a1/a1.png"}]});
    let dir =
        crate::test_store::test_temp_dir().join(format!("gr-relocate-{}", std::process::id()));
    let ctx = Context::new(dir.clone());
    std::fs::create_dir_all(ctx.library_dir().join("a1")).unwrap();
    std::fs::write(ctx.library_dir().join("a1").join("a1.png"), b"x").unwrap();
    relocate_asset_paths(&ctx, &mut v);
    assert_eq!(
        v["assets"][0]["path"].as_str().unwrap(),
        ctx.library_dir()
            .join("a1")
            .join("a1.png")
            .to_string_lossy()
    );
    let _ = std::fs::remove_dir_all(dir);
}

struct Env {
    ctx: Context,
    st: Arc<Mutex<State>>,
    providers: Vec<Box<dyn Provider>>,
    _dir: Dir,
}

/// The licence gate every keyed run asks for. These tests exercise the money and key paths of
/// the runner, not the licence, so the process gate grants every feature (it can be set once).
struct Licensed;

impl crate::entitlement::Gate for Licensed {
    fn require(&self, _feature: &str) -> GenResult<()> {
        Ok(())
    }
}

/// A keyed fake provider (key `k`) over an in-memory credential store and a fresh temporary folder.
fn env() -> Env {
    crate::entitlement::install(Box::new(Licensed));
    let dir = Dir::new();
    let creds = Arc::new(crate::test_store::MemCreds::new());
    creds.set("fake", "k").unwrap();
    let ctx = Context::new(dir.0.clone()).with_credentials(creds);
    let st = Arc::new(Mutex::new(State::default()));
    let providers: Vec<Box<dyn Provider>> = vec![Box::new(Fake(st.clone()))];
    Env {
        ctx,
        st,
        providers,
        _dir: dir,
    }
}

#[test]
fn parallel_generate_wait_with_same_request_id_all_get_the_result() {
    let e = env();
    e.st.lock().unwrap().poll_script =
        VecDeque::from([PollOutcome::Running, PollOutcome::Running, done()]);
    const K: usize = 8;
    let barrier = Barrier::new(K);
    let recs: Vec<Value> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..K)
            .map(|_| {
                let (e, b) = (&e, &barrier);
                s.spawn(move || {
                    b.wait();
                    generate_wait_with(&e.ctx, &e.providers, &gen_input(Some("w")), &fast())
                        .unwrap()
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(recs
        .iter()
        .all(|r| r["status"] == "complete" && r["result"]["assets"][0]["sha256"].is_string()));
    assert!(recs.iter().all(|r| r["job_id"] == recs[0]["job_id"]));
    assert_eq!(
        (job_rows(&e), ledger_rows(&e), e.st.lock().unwrap().submits),
        (1, 1, 1)
    );
}

#[test]
fn generate_wait_timeout_returns_the_live_job_and_the_job_still_finishes() {
    let e = env();
    e.st.lock().unwrap().poll_script = (0..10_000).map(|_| PollOutcome::Running).collect();
    let mut input = gen_input(Some("slow"));
    input["wait_timeout_s"] = json!(0.3);
    let t = Instant::now();
    let v = generate_wait_with(&e.ctx, &e.providers, &input, &fast()).unwrap();
    assert!(t.elapsed() < Duration::from_secs(5));
    assert_eq!(v["timed_out"], true);
    assert_eq!(v["status"], "running", "the job is not cancelled or failed");
    assert!(v.get("result").is_none());
    let id = v["job_id"].as_str().unwrap().to_string();
    assert!(
        jobs::try_lock(&e.ctx, &id).unwrap().is_some(),
        "this run released the lock"
    );
    // A later runner (the detached one the CLI spawns) picks it up: no resubmit.
    e.st.lock().unwrap().poll_script.clear();
    let r = run_job_with(&e.ctx, &e.providers, &id, &fast()).unwrap();
    assert_eq!(r["status"], "complete");
    assert_eq!((e.st.lock().unwrap().submits, attempts(&e, &id)), (1, 1));
    // Same request_id with a timeout after completion: complete, not timed out.
    let v = generate_wait_with(&e.ctx, &e.providers, &input, &fast()).unwrap();
    assert_eq!(
        (v["status"].as_str(), v["timed_out"].clone()),
        (Some("complete"), json!(false))
    );
    assert!(v["result"].is_object());
    // Bad timeout is refused before any job exists.
    let mut bad = gen_input(Some("bad"));
    bad["wait_timeout_s"] = json!(-3);
    assert_eq!(
        generate_wait_with(&e.ctx, &e.providers, &bad, &fast())
            .unwrap_err()
            .code,
        "invalid_input"
    );
    assert_eq!(job_rows(&e), 1);
}
