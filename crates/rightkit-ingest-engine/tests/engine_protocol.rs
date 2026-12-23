//! Starts the engine process and speaks its stdio protocol: hello, the init request, Health, jobs
//! whose events stream back, then shutdown and bye. The engine is this same program, a real
//! `engine_main` under a neutral host identity. The jobs name real things that cannot be
//! transcribed, so they fail fast without network or models.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use rightkit_ingest_engine::engine_main;
use rightkit_ingest_protocol::host::{CloudNames, IngestHostConfig, IngestText, LicenceNames};
use rightkit_ingest_protocol::{
    parse_event, AuthStateSnapshot, EngineEvent, EnginePaths, EngineRequest, Frame, InitPayload,
    JobInfo, Kind, LicenseTier, Settings, Stage, WireError, ENGINE_CONTRACT_VERSION,
};
use rightkit_speech_client::HostRole;

const STEP_TIMEOUT: Duration = Duration::from_secs(30);
const JOB_TIMEOUT: Duration = Duration::from_secs(60);

/// The `hello` frame's engine name.
const ENGINE_NAME: &str = "rightkit-test-engine";
/// The product name in the engine's messages.
const PRODUCT: &str = "Test Host";

const HOST: IngestHostConfig = IngestHostConfig {
    product: PRODUCT,
    data_folder: "rightkit-test-host",
    engine_name: ENGINE_NAME,
    engine_version: env!("CARGO_PKG_VERSION"),
    app_version: env!("CARGO_PKG_VERSION"),
    app_binary: "rightkit-test-host",
    browser_marker: ".rightkit-test-browser",
    user_agent: "RightkitTestHost/0.1",
    tls_client_env: "RIGHTKIT_TEST_TLS_CLIENT",
    licence: LicenceNames {
        app_key: "rightkit-test-host",
        host: "licence.test.invalid",
        credential_service: "rightkit-test-host",
        device_account: "device-id",
        entitlements_arg: "--rightkit-test-entitlements",
    },
    cloud: CloudNames {
        container: "iCloud.test.invalid.rightkit",
        zone: "RightkitTestSync",
        subscription: "rightkit.test.sync.v1",
        settings_file: "sync-settings.json",
        requests_extras_key: "rightkit.test.requests",
        default_device_name: "Rightkit Test Device",
    },
    text: IngestText::FIELD_NAMES,
};

/// The argument of the run that names no folder.
const NO_FOLDER: &str = "--no-folder";

fn this_program() -> PathBuf {
    std::env::current_exe().expect("this program's path")
}

/// This crate's own README: a real file with no sound in it.
fn crate_readme() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md")
}

struct Engine {
    child: Child,
    frames: Receiver<Frame>,
}

impl Engine {
    fn spawn(root: &Path) -> Self {
        let data = root.join("data");
        std::fs::create_dir_all(&data).expect("data dir");
        let mut child = rightkit_child_process::command_std(this_program())
            // Isolation by injection: `--data-dir` pins the data root before the log and crash
            // folders open; the Init request carries the same root. No environment switch exists.
            .arg("--data-dir")
            .arg(&data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the engine");
        let stdout = child.stdout.take().expect("engine stdout");
        let (tx, frames) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let frame: Frame = serde_json::from_str(&line)
                    .unwrap_or_else(|e| panic!("unparseable engine line {line:?}: {e}"));
                if tx.send(frame).is_err() {
                    break;
                }
            }
        });
        Self { child, frames }
    }

    fn send(&mut self, frame: &Frame) {
        let stdin = self.child.stdin.as_mut().expect("engine stdin");
        let mut line = serde_json::to_string(frame).expect("encode frame");
        line.push('\n');
        stdin.write_all(line.as_bytes()).expect("write frame");
        stdin.flush().expect("flush frame");
    }

    /// Send `request` as a wire `request` frame with id `id`.
    fn call(&mut self, id: u64, request: &EngineRequest) {
        let (method, params) = request.to_call().expect("encode request");
        self.send(&Frame::request(id, method, params));
    }

    fn next(&self, wait: Duration) -> Frame {
        match self.frames.recv_timeout(wait) {
            Ok(frame) => frame,
            Err(RecvTimeoutError::Timeout) => panic!("no engine frame within {wait:?}"),
            Err(RecvTimeoutError::Disconnected) => panic!("engine closed stdout"),
        }
    }

    /// Result of the response to request `id`; events seen on the way are
    /// pushed to `events`.
    fn response(
        &self,
        id: u64,
        events: &mut Vec<EngineEvent>,
    ) -> Result<serde_json::Value, Box<WireError>> {
        let deadline = Instant::now() + STEP_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.next(left) {
                Frame::Response {
                    id: got,
                    ok,
                    result,
                    error,
                    ..
                } => {
                    assert_eq!(got, id, "response id");
                    return if ok {
                        Ok(result.unwrap_or_default())
                    } else {
                        Err(Box::new(
                            error.expect("a failed response carries its error"),
                        ))
                    };
                }
                Frame::Event { event, .. } => events.extend(parse_event(&event)),
                other => panic!("unexpected frame while waiting for a response: {other:?}"),
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn init_payload(root: &Path) -> InitPayload {
    let data = root.join("data");
    assert!(
        data.is_absolute(),
        "app_data_dir must be absolute: {data:?}"
    );
    let data_str = data.to_string_lossy().into_owned();
    let settings = Settings {
        output_dir: root.join("out").to_string_lossy().into_owned(),
        ..Settings::default()
    };
    InitPayload {
        settings,
        paths: EnginePaths {
            resource_dir: data_str.clone(),
            app_data_dir: data_str,
            model_path: String::new(),
            tdt_model_dir: None,
            ort_dylib_path: None,
            pdfium_path: None,
            tls_client_path: None,
            whisper_runtime_root: data.join("whisper").to_string_lossy().into_owned(),
            ffmpeg: None,
            ytdlp: None,
        },
        entitlements: rightkit_ingest_protocol::entitlements_snapshot_for_tier(LicenseTier::Free),
        auth: AuthStateSnapshot::default(),
    }
}

fn job(id: &str, input: &str, kind: Kind, attach_to: Option<&str>) -> JobInfo {
    JobInfo {
        id: id.into(),
        input: input.into(),
        kind,
        stage: Stage::Queued,
        pct: 0,
        title: None,
        error: None,
        error_kind: None,
        needs_auth: None,
        media: None,
        attach_to: attach_to.map(str::to_string),
        prepared: None,
    }
}

/// This crate's own README: a real file with no sound in it.
fn readme() -> String {
    let file = crate_readme();
    assert!(file.is_file(), "{}", file.display());
    file.to_string_lossy().into_owned()
}

/// The ends of jobs seen so far, as (job id, stage), in order.
fn ends(events: &[EngineEvent]) -> Vec<(String, Stage)> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::JobUpdate(u)
                if matches!(u.stage, Stage::Done | Stage::Error | Stage::Cancelled) =>
            {
                Some((u.id.clone(), u.stage))
            }
            _ => None,
        })
        .collect()
}

impl Engine {
    /// Starts the engine and gives it its first request, as a host does.
    fn ready(root: &Path, events: &mut Vec<EngineEvent>) -> Self {
        let mut engine = Self::spawn(root);
        match engine.next(STEP_TIMEOUT) {
            Frame::Hello {
                engine: name,
                contract_version,
                ..
            } => {
                assert_eq!(name, ENGINE_NAME);
                assert_eq!(contract_version, ENGINE_CONTRACT_VERSION);
            }
            other => panic!("first frame must be hello, got {other:?}"),
        }
        engine.call(1, &EngineRequest::Init(Box::new(init_payload(root))));
        engine.response(1, events).expect("Init is answered ok");
        engine
    }

    /// Submits one job and returns its error once it has failed.
    fn fails(&mut self, call: u64, job: JobInfo, events: &mut Vec<EngineEvent>) -> String {
        let id = job.id.clone();
        self.call(call, &EngineRequest::SubmitJobs { jobs: vec![job] });
        let result = self.response(call, events).expect("SubmitJobs");
        assert_eq!(result["accepted"], 1, "submit result: {result}");
        let deadline = Instant::now() + JOB_TIMEOUT;
        loop {
            let ended = events.iter().find_map(|event| match event {
                EngineEvent::JobUpdate(u) if u.id == id => match u.stage {
                    Stage::Done | Stage::Cancelled => panic!("job {id} did not fail: {u:?}"),
                    Stage::Error => Some(u.error.clone().expect("a failed job says why")),
                    _ => None,
                },
                _ => None,
            });
            if let Some(error) = ended {
                return error;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.next(left) {
                Frame::Event { id, event, .. } => {
                    assert_eq!(id, None, "job events are unsolicited");
                    events.extend(parse_event(&event));
                }
                other => panic!("unexpected frame during a job: {other:?}"),
            }
        }
    }

    /// Collects what the engine still says until it has been quiet for `quiet`.
    fn settle(&self, quiet: Duration, events: &mut Vec<EngineEvent>) {
        while let Ok(frame) = self.frames.recv_timeout(quiet) {
            if let Frame::Event { event, .. } = frame {
                events.extend(parse_event(&event));
            }
        }
    }

    fn close(mut self, call: u64, events: &mut Vec<EngineEvent>) {
        self.call(call, &EngineRequest::Shutdown);
        self.response(call, events).expect("Shutdown is answered");
        loop {
            match self.next(STEP_TIMEOUT) {
                Frame::Bye { .. } => break,
                Frame::Event { .. } => {}
                other => panic!("expected bye after Shutdown, got {other:?}"),
            }
        }
    }
}

fn engine_speaks_init_job_events_and_shutdown() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let mut events = Vec::new();
    let mut engine = Engine::ready(root, &mut events);

    engine.call(2, &EngineRequest::Health);
    let health = engine.response(2, &mut events).expect("Health after Init");
    assert_eq!(health["rpc_version"], ENGINE_CONTRACT_VERSION);

    // The snapshot requests are answered like any other request.
    let settings = init_payload(root).settings;
    engine.call(3, &EngineRequest::SetSettings(settings));
    engine
        .response(3, &mut events)
        .expect("SetSettings is answered");

    engine.fails(
        4,
        job("readme", &readme(), Kind::LocalFile, None),
        &mut events,
    );
    engine.close(5, &mut events);
}

/// What the window's Retry does: the same link as a new job, then the old row removed.
fn a_failed_job_retried_runs_once_and_leaves_one_row() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut events = Vec::new();
    let mut engine = Engine::ready(dir.path(), &mut events);
    let first = job("first", &readme(), Kind::LocalFile, None);
    let second = job("second", &readme(), Kind::LocalFile, None);
    engine.fails(2, first, &mut events);
    engine.fails(3, second, &mut events);
    engine.call(4, &EngineRequest::RemoveJob { id: "first".into() });
    engine.response(4, &mut events).expect("RemoveJob");

    // Long enough for a second run of either job to show itself.
    engine.settle(Duration::from_secs(5), &mut events);
    assert_eq!(
        ends(&events),
        [
            ("first".to_string(), Stage::Error),
            ("second".to_string(), Stage::Error),
        ],
        "each job ran to its end exactly once"
    );
    engine.call(5, &EngineRequest::GetSnapshot);
    let rows = engine.response(5, &mut events).expect("GetSnapshot");
    let rows = rows.as_array().expect("jobs").clone();
    assert_eq!(rows.len(), 1, "one row: {rows:?}");
    assert_eq!(rows[0]["id"], "second");
    engine.close(6, &mut events);
}

fn an_address_on_this_computer_and_a_free_saved_transcription_are_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut events = Vec::new();
    let mut engine = Engine::ready(dir.path(), &mut events);
    engine.fails(
        2,
        job(
            "loopback",
            "http://127.0.0.1:9/audio.mp3",
            Kind::MediaUrl,
            None,
        ),
        &mut events,
    );
    let refusal = engine.fails(
        3,
        job("attached", &readme(), Kind::LocalFile, Some("loopback")),
        &mut events,
    );
    assert!(refusal.contains("transcribe_saved_needs_pro"), "{refusal}");
    assert!(
        !dir.path().join("out/_work").exists(),
        "a refused job left scratch space"
    );
    engine.close(4, &mut events);
}

fn request_before_init_is_refused_with_not_initialized() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut engine = Engine::spawn(dir.path());
    assert!(matches!(engine.next(STEP_TIMEOUT), Frame::Hello { .. }));
    engine.call(7, &EngineRequest::Health);
    let error = engine
        .response(7, &mut Vec::new())
        .expect_err("a pre-Init request must not succeed");
    assert_eq!(error.code, "not_initialized");
    // A snapshot request before Init is refused the same way, not dropped.
    engine.call(8, &EngineRequest::SetSettings(Settings::default()));
    let error = engine
        .response(8, &mut Vec::new())
        .expect_err("a pre-Init snapshot must not succeed");
    assert_eq!(error.code, "not_initialized");
}

fn an_undecodable_request_is_answered_not_dropped() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut engine = Engine::spawn(dir.path());
    assert!(matches!(engine.next(STEP_TIMEOUT), Frame::Hello { .. }));
    engine.send(&Frame::request(11, "no_such_method", serde_json::json!({})));
    let error = engine
        .response(11, &mut Vec::new())
        .expect_err("an unknown method must be refused");
    assert_eq!(error.code, "bad_request");
}

fn init_with_relative_app_data_dir_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let mut engine = Engine::spawn(root);
    assert!(matches!(engine.next(STEP_TIMEOUT), Frame::Hello { .. }));
    let mut payload = init_payload(root);
    payload.paths.app_data_dir = "relative-data".into();
    engine.call(1, &EngineRequest::Init(Box::new(payload)));
    // Init fails with a coded error, then the engine says bye and exits.
    let error = engine
        .response(1, &mut Vec::new())
        .expect_err("a relative app_data_dir must not be accepted");
    assert_eq!(error.code, "init_failed");
    assert!(
        error.message.contains("app_data_dir_relative"),
        "{}",
        error.message
    );
    loop {
        if matches!(engine.next(STEP_TIMEOUT), Frame::Bye { .. }) {
            break;
        }
    }
}

/// The program again, now asking for the data folder without having said whose folders it uses: it is
/// stopped before it learns where the user's are.
fn a_process_that_chose_no_folder_is_stopped() {
    let output = rightkit_child_process::command_std(this_program())
        .arg(NO_FOLDER)
        .output()
        .expect("run this program");
    assert!(!output.status.success(), "it went on");
    assert!(output.stdout.is_empty(), "it learned a folder");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("no user folders were chosen"), "{said}");
}

/// The checks, or with `--data-dir <folder>` first the engine they start: this program is both, so no
/// check looks for another program's file.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--data-dir") => {
            let root = args.get(1).expect("--data-dir needs a folder");
            rightkit_ingest_protocol::isolate_user_folders(Path::new(root));
            engine_main(HOST, HostRole::Neutral);
        }
        Some(NO_FOLDER) => {
            rightkit_ingest_protocol::host::install(HOST).expect("host config");
            println!("{}", rightkit_ingest_protocol::app_data_root().display());
        }
        _ => run(&args),
    }
}

/// Runs each check whose name holds one of the filters in `args`, or all. A failure ends the run.
fn run(args: &[String]) {
    let checks: [(&str, fn()); 7] = [
        (
            "engine_speaks_init_job_events_and_shutdown",
            engine_speaks_init_job_events_and_shutdown,
        ),
        (
            "a_failed_job_retried_runs_once_and_leaves_one_row",
            a_failed_job_retried_runs_once_and_leaves_one_row,
        ),
        (
            "an_address_on_this_computer_and_a_free_saved_transcription_are_refused",
            an_address_on_this_computer_and_a_free_saved_transcription_are_refused,
        ),
        (
            "request_before_init_is_refused_with_not_initialized",
            request_before_init_is_refused_with_not_initialized,
        ),
        (
            "an_undecodable_request_is_answered_not_dropped",
            an_undecodable_request_is_answered_not_dropped,
        ),
        (
            "init_with_relative_app_data_dir_is_refused",
            init_with_relative_app_data_dir_is_refused,
        ),
        (
            "a_process_that_chose_no_folder_is_stopped",
            a_process_that_chose_no_folder_is_stopped,
        ),
    ];
    let filters: Vec<&String> = args.iter().filter(|arg| !arg.starts_with('-')).collect();
    for (name, check) in checks {
        if !filters.is_empty() && !filters.iter().any(|filter| name.contains(filter.as_str())) {
            continue;
        }
        println!("test {name} ...");
        if !args.iter().any(|arg| arg == "--list") {
            check();
            println!("test {name} ... ok");
        }
    }
}
