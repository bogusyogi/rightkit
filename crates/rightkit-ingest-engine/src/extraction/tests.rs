use super::*;
use rightkit_ingest_protocol::{
    entitlements_snapshot_for_tier, AuthStateSnapshot, ErrorKind, JobEvent, JobInfo, Kind,
    LicenseTier, MediaAction, MediaSpec, Settings, Stage,
};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

const CAROUSEL_URL: &str = "https://www.instagram.com/p/ABC123/";

/// Records the job events a stage emits, so a test can tell whether a job reported success.
#[derive(Default)]
struct CollectSink {
    events: Mutex<Vec<JobEvent>>,
}

impl EventSink for CollectSink {
    fn job_update(&self, ev: JobEvent) {
        self.events.lock().unwrap().push(ev);
    }

    fn job_kind(&self, _id: &str, _kind: Kind) {}
}

impl CollectSink {
    fn finished_ok(&self) -> bool {
        self.events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev.stage, Stage::Done) && ev.error.is_none())
    }
}

fn job(id: &str, input: &str, kind: Kind) -> JobInfo {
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
        attach_to: None,
        prepared: None,
    }
}

fn settings_in(out: &std::path::Path) -> Settings {
    Settings {
        output_dir: out.to_string_lossy().into_owned(),
        ..Settings::default()
    }
}

fn expect_err<T>(result: Result<T, ExtractionError>) -> ExtractionError {
    match result {
        Ok(_) => panic!("expected the stage to refuse the job"),
        Err(err) => err,
    }
}

/// The fetch stage for a free-tier job, as the engine's fetch pool calls it.
fn fetch(
    sink: &CollectSink,
    settings: &Settings,
    job: &JobInfo,
    cancelled: bool,
) -> Result<FetchStage, ExtractionError> {
    install_host();
    let auth = AuthStateSnapshot::default();
    let entitlements = entitlements_snapshot_for_tier(LicenseTier::Free);
    let cancel = AtomicBool::new(cancelled);
    process_fetch(sink, settings, &auth, &entitlements, job, &cancel)
}

/// The whole-job path for a free-tier job, as the compute thread calls it.
fn run_whole(
    sink: &CollectSink,
    settings: &Settings,
    job: &JobInfo,
    cancelled: bool,
) -> Result<Option<Kind>, ExtractionError> {
    install_host();
    let auth = AuthStateSnapshot::default();
    let entitlements = entitlements_snapshot_for_tier(LicenseTier::Free);
    let cancel = AtomicBool::new(cancelled);
    process_whole(sink, settings, &auth, &entitlements, job, &cancel)
}

fn install_host() {
    crate::test_host::install_test_host();
}

#[test]
fn remote_audio_input_aimed_at_loopback_is_refused_offline() {
    install_host();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    for url in ["http://127.0.0.1/a.mp3", "http://169.254.169.254/latest"] {
        let sink = CollectSink::default();
        let err = expect_err(fetch(
            &sink,
            &settings_in(&out),
            &job("a3", url, Kind::MediaUrl),
            false,
        ));
        assert!(!err.error.is_empty(), "{url}");
        assert!(!out.join("_work").exists(), "{url} created scratch space");
    }
}

#[test]
fn image_save_never_enters_the_audio_fetch_stage() {
    let dir = tempfile::tempdir().unwrap();
    let mut images = job(
        "a6",
        "https://www.instagram.com/p/ABC123/",
        Kind::InstagramPost,
    );
    images.media = Some(MediaSpec {
        action: MediaAction::Images,
        ..MediaSpec::default()
    });
    let sink = CollectSink::default();
    let stage = fetch(&sink, &settings_in(&dir.path().join("out")), &images, false)
        .expect("images pass through to the compute thread");
    assert!(matches!(stage, FetchStage::Passthrough(None)));
}

#[test]
fn audio_job_cancelled_before_start_leaves_no_work_folder() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let wav = dir.path().join("clip.wav");
    std::fs::write(&wav, b"RIFF").unwrap();
    let sink = CollectSink::default();
    let err = expect_err(fetch(
        &sink,
        &settings_in(&out),
        &job("a1", &wav.to_string_lossy(), Kind::LocalFile),
        true,
    ));
    assert_eq!(err.error_kind, ErrorKind::Cancelled);
    assert!(
        !out.join("_work").exists(),
        "a cancelled job left scratch space"
    );
    assert!(!sink.finished_ok());
}

#[test]
fn carousel_jobs_run_whole_on_the_compute_thread() {
    let dir = tempfile::tempdir().unwrap();
    let sink = CollectSink::default();
    let stage = fetch(
        &sink,
        &settings_in(&dir.path().join("out")),
        &job("c1", CAROUSEL_URL, Kind::Carousel),
        false,
    )
    .expect("carousel fetch stage");
    assert!(matches!(stage, FetchStage::Passthrough(None)));
}

#[test]
fn audio_job_needs_an_output_directory() {
    let sink = CollectSink::default();
    let err = expect_err(fetch(
        &sink,
        &Settings::default(),
        &job("a2", "clip.wav", Kind::LocalFile),
        false,
    ));
    assert!(err.error.contains("output directory"), "{}", err.error);
}

#[test]
fn carousel_needs_an_output_directory() {
    let sink = CollectSink::default();
    let err = expect_err(run_whole(
        &sink,
        &Settings::default(),
        &job("c2", CAROUSEL_URL, Kind::Carousel),
        false,
    ));
    assert!(err.error.contains("output directory"), "{}", err.error);
    assert!(!sink.finished_ok());
}

#[test]
fn carousel_cancelled_before_start_creates_no_slide_folder() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let sink = CollectSink::default();
    let err = expect_err(run_whole(
        &sink,
        &settings_in(&out),
        &job("c3", CAROUSEL_URL, Kind::Carousel),
        true,
    ));
    assert_eq!(err.error_kind, ErrorKind::Cancelled);
    assert!(
        !out.join("ABC123").exists(),
        "a cancelled carousel left a slide folder"
    );
    assert!(!out.join("ABC123.staging").exists());
    assert!(!sink.finished_ok());
}

#[test]
fn attach_is_only_accepted_for_local_media() {
    let dir = tempfile::tempdir().unwrap();
    let mut attach = job("a5", "https://example.com/video", Kind::VideoUrl);
    attach.attach_to = Some("library-item-1".into());
    let sink = CollectSink::default();
    let err = expect_err(fetch(
        &sink,
        &settings_in(&dir.path().join("out")),
        &attach,
        false,
    ));
    assert!(err.error.contains("attach_to"), "{}", err.error);
}

#[test]
fn saved_media_transcription_needs_pro() {
    install_host();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let wav = dir.path().join("saved.wav");
    std::fs::write(&wav, b"RIFF").unwrap();
    let mut attach = job("a4", &wav.to_string_lossy(), Kind::LocalFile);
    attach.attach_to = Some("library-item-1".into());
    let sink = CollectSink::default();
    let err = expect_err(fetch(&sink, &settings_in(&out), &attach, false));
    assert_eq!(err.error, "transcribe_saved_needs_pro");
    assert!(!out.join("_work").exists());
}
