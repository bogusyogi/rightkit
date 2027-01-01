//! `<engine> transcribe` — headless single or batch runs.
//!
//! Starts the engine in-process, queues every input through the same queue the
//! desktop app uses (normal library or explicit workspace), prints progress
//! to stderr and one result line per job to stdout, then exits. Transcription
//! runs in HeardRight; with no speech service a job fails with the host's
//! `speech_unavailable`.

use super::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

/// The app's sentences for the command line.
fn text() -> &'static rightkit_ingest_protocol::host::CliText {
    &rightkit_ingest_protocol::host::host().text.cli
}

#[derive(Debug, PartialEq)]
pub(super) struct CliArgs {
    pub inputs: Vec<String>,
    pub out: Option<PathBuf>,
    pub workspace: Option<PathBuf>,
    pub json: bool,
    pub timeout: Duration,
    pub video: Option<rightkit_ingest_protocol::VideoQuality>,
    pub audio: Option<rightkit_ingest_protocol::AudioQuality>,
    pub images: bool,
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize)]
struct CliErrorBody {
    code: &'static str,
    message: String,
}

#[derive(Debug, Serialize)]
struct CliErrorEnvelope {
    ok: bool,
    error: CliErrorBody,
}

#[derive(Debug, Serialize)]
struct CliWord {
    text: String,
    start: f64,
    end: f64,
}

#[derive(Debug, Deserialize)]
struct JsonRequest {
    command: Option<String>,
    dry_run: Option<bool>,
    inputs: Option<Vec<String>>,
    input: Option<String>,
    out: Option<String>,
    workspace: Option<String>,
    timeout_min: Option<u64>,
    media: Option<rightkit_ingest_protocol::MediaSpec>,
    limit: Option<u32>,
    /// One platform's sign-in for this request. Read from standard input only.
    auth: Option<AuthStateSnapshot>,
}

/// Return true for headless invocations. Zero arguments must continue into
/// desktop wire-frame stdio mode.
pub(super) fn is_cli_invocation(args: &[String]) -> bool {
    !args.is_empty()
}

/// Request payloads are parsed after dispatch, so skip log-file setup for all
/// request invocations (including requests whose `dry_run` flag is in JSON).
pub(super) fn skips_log_setup(args: &[String]) -> bool {
    args.iter()
        .any(|arg| arg == "--request" || arg == "--dry-run")
}

/// Pin an explicit `--workspace <dir>` as the data root BEFORE the log and crash directories are
/// resolved, so a workspace run writes its logs and crash reports under the workspace and never
/// under the real per-user root. `None`: no `--workspace` flag. `Some(true)`: pinned.
/// `Some(false)`: the flag is present but its value is missing or not a usable directory (the
/// run is dispatched without log setup and reports the error itself).
pub(super) fn pin_workspace_root(args: &[String]) -> Option<bool> {
    match workspace_flag(args) {
        WorkspaceFlag::Absent => None,
        WorkspaceFlag::Invalid => Some(false),
        WorkspaceFlag::One(root) => {
            rightkit_ingest_protocol::pin_app_data_root(&root);
            Some(true)
        }
    }
}

/// What the command line says about `--workspace`, before anything is pinned.
#[derive(Debug, PartialEq, Eq)]
enum WorkspaceFlag {
    /// No `--workspace` before a `--` separator.
    Absent,
    /// Exactly one, with a usable absolute directory.
    One(PathBuf),
    /// Given more than once (the pin and the parser must never disagree about which one counts),
    /// or its value is missing, relative or not a directory. The run is refused by the parser.
    Invalid,
}

/// Scan like [`parse_args`] does: tokens after a `--` separator are inputs, not flags, and a flag's
/// value is not scanned as a flag. A repeated `--workspace` is refused rather than resolved by
/// "first" or "last".
fn workspace_flag(args: &[String]) -> WorkspaceFlag {
    let mut values = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--" {
            break;
        }
        if arg == "--workspace" {
            values.push(it.next());
        } else if matches!(
            arg.as_str(),
            "--out"
                | "--video-quality"
                | "--audio-quality"
                | "--limit"
                | "--batch"
                | "--timeout-min"
        ) {
            // the value of another flag is not a flag, even when it reads like one
            it.next();
        }
    }
    match values.as_slice() {
        [] => WorkspaceFlag::Absent,
        [Some(dir)] => workspace_path(dir).map_or(WorkspaceFlag::Invalid, WorkspaceFlag::One),
        _ => WorkspaceFlag::Invalid,
    }
}

/// Plain-text line for an input skipped because its URL is already queued.
fn duplicate_skip_line(input: &str) -> String {
    text().already_queued.replace("{input}", input.trim())
}

fn print_error(machine: bool, code: &'static str, message: impl Into<String>) {
    let message = message.into();
    if machine {
        println!(
            "{}",
            serde_json::to_string(&CliErrorEnvelope {
                ok: false,
                error: CliErrorBody { code, message },
            })
            .unwrap_or_else(|_| {
                r#"{"ok":false,"error":{"code":"internal_error","message":"json encode failed"}}"#
                    .to_string()
            })
        );
    } else {
        eprintln!("error: {message}");
    }
}

fn emit_progress(event: &Value, machine: bool) {
    if machine {
        eprintln!("{event}");
    } else if let Some(message) = event.get("message").and_then(Value::as_str) {
        eprintln!("{message}");
    }
}

fn dry_run_plan(command: &str, args: &CliArgs) -> Value {
    serde_json::json!({
            "ok": true,
            "command": command,
            "dry_run": true,
            "inputs": args.inputs,
            "out": args.out,
            "workspace": args.workspace,
            "media": (command == "extract").then(|| extract_spec(args)),
            "timeout_min": args.timeout.as_secs() / 60,
            "writes": false,
            "downloads": false,
            "transcription": false,
            "license_activation": false,
            "log_file_init": false,
    })
}

fn dry_run_result(command: &str, args: &CliArgs) {
    println!("{}", dry_run_plan(command, args));
}

/// Parse `transcribe` arguments (everything after the subcommand).
pub(super) fn parse_args(args: &[String]) -> Result<CliArgs, String> {
    let mut inputs = Vec::new();
    let mut out = None;
    let mut workspace = None;
    let mut video = None;
    let mut audio = None;
    let mut images = false;
    let mut limit = None;
    let mut json = false;
    let mut timeout = Duration::from_secs(240 * 60);
    let mut end_options = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if end_options {
            inputs.push(arg.to_string());
            continue;
        }
        match arg.as_str() {
            "--" => end_options = true,
            "--json" => json = true,
            "--out" => {
                out = Some(PathBuf::from(
                    it.next().ok_or_else(|| text().out_needs_folder)?,
                ));
            }
            "--workspace" => {
                if workspace.is_some() {
                    return Err(text().workspace_given_twice.into());
                }
                workspace = Some(workspace_path(
                    it.next().ok_or_else(|| text().workspace_needs_folder)?,
                )?);
            }
            "--video-quality" => {
                video = Some(match it.next().map(String::as_str) {
                    Some("p720") => rightkit_ingest_protocol::VideoQuality::P720,
                    Some("p1080") => rightkit_ingest_protocol::VideoQuality::P1080,
                    Some("p2160") => rightkit_ingest_protocol::VideoQuality::P2160,
                    Some("source") => rightkit_ingest_protocol::VideoQuality::Source,
                    _ => return Err(text().video_quality_choices.into()),
                });
            }
            "--audio-quality" => {
                audio = Some(match it.next().map(String::as_str) {
                    Some("best") => rightkit_ingest_protocol::AudioQuality::Best,
                    Some("compact") => rightkit_ingest_protocol::AudioQuality::Compact,
                    _ => return Err(text().audio_quality_choices.into()),
                });
            }
            "--images" => images = true,
            "--limit" => {
                limit = Some(
                    it.next()
                        .and_then(|v| v.parse::<u32>().ok())
                        .filter(|n| *n > 0)
                        .ok_or_else(|| text().limit_not_positive)?,
                );
            }
            "--batch" => {
                let file = it.next().ok_or_else(|| text().batch_needs_file)?;
                let text = std::fs::read_to_string(file)
                    .map_err(|e| format!("read batch file {file}: {e}"))?;
                inputs.extend(
                    text.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty() && !l.starts_with('#'))
                        .map(str::to_string),
                );
            }
            "--timeout-min" => {
                let n: u64 = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|n| *n > 0)
                    .ok_or_else(|| text().timeout_not_positive)?;
                timeout =
                    Duration::from_secs(n.checked_mul(60).ok_or_else(|| text().timeout_too_large)?);
            }
            "-h" | "--help" => return Err(String::new()),
            flag if flag.starts_with("--") => {
                return Err(text().unknown_option.replace("{option}", flag))
            }
            input => inputs.push(input.to_string()),
        }
    }
    if inputs.is_empty() {
        return Err(text().no_inputs.to_string());
    }
    Ok(CliArgs {
        inputs: inputs.into_iter().map(absolutize_local).collect(),
        out,
        workspace,
        json,
        timeout,
        video,
        audio,
        images,
        limit,
    })
}

/// Explicit consumer workspace is supported in installed builds. Bundle discovery &
/// verified licensing stay installer-owned; only private data/settings move.
fn workspace_path(value: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err(text().workspace_not_absolute.into());
    }
    if path.exists() && !path.is_dir() {
        return Err(text().workspace_not_a_folder.into());
    }
    Ok(path)
}

fn cli_context(workspace: Option<&Path>) -> (Settings, EnginePaths) {
    let mut paths = runtime::build_cli_paths();
    let Some(root) = workspace else {
        return (runtime::build_standalone_settings(), paths);
    };
    paths.app_data_dir = root.to_string_lossy().into_owned();
    // Never inherit live library/download/cookie paths for an explicit workspace.
    // Workspace defaults; the shared reader keeps whatever the workspace's
    // settings.json supplies and falls back to these for the rest.
    let defaults = Settings {
        output_dir: root.join("transcripts").to_string_lossy().into_owned(),
        downloads_dir: Some(root.join("downloads").to_string_lossy().into_owned()),
        keep_media: true,
        cookies_path: None,
        model_dir: None,
        ort_dylib_path: None,
        article_fit_copy: true,
        model_idle_minutes: rightkit_ingest_protocol::DEFAULT_MODEL_IDLE_MINUTES,
    };
    let mut settings =
        rightkit_ingest_protocol::read_persisted_settings(&root.join("settings.json"), &defaults);
    // An explicit workspace never inherits the live download folder: a
    // settings.json that omits the key still downloads inside the workspace.
    if settings.downloads_dir.is_none() {
        settings.downloads_dir = defaults.downloads_dir.clone();
    }
    (settings, paths)
}

/// Turn a relative local path into an absolute one; URLs pass through.
fn absolutize_local(input: String) -> String {
    let path = std::path::Path::new(&input);
    if input.contains("://") || path.is_absolute() || !path.exists() {
        return input;
    }
    rightkit_fs::plain::canonicalize_plain(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or(input)
}

fn is_terminal(stage: rightkit_ingest_protocol::Stage) -> bool {
    matches!(
        stage,
        rightkit_ingest_protocol::Stage::Done
            | rightkit_ingest_protocol::Stage::Error
            | rightkit_ingest_protocol::Stage::Cancelled
    )
}

/// Copy the finished files into `out`, returning the copied paths.
fn copy_outputs(
    row: &rightkit_ingest_protocol::HistoryRow,
    out: &std::path::Path,
) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(out).map_err(|err| format!("create {}: {err}", out.display()))?;
    let mut copied = Vec::new();
    for source in [&row.txt_path, &row.md_path, &row.srt_path]
        .into_iter()
        .flatten()
    {
        let source = std::path::Path::new(source);
        let name = source
            .file_name()
            .ok_or_else(|| format!("invalid output path {}", source.display()))?;
        let dest = out.join(name);
        rightkit_fs::verified::copy_verified(
            source,
            &dest,
            rightkit_fs::atomic::AtomicWriteOptions::default(),
            None,
        )
        .map_err(|err| format!("copy {} to {}: {err}", source.display(), dest.display()))?;
        copied.push(dest.to_string_lossy().to_string());
    }
    Ok(copied)
}

fn extract_spec(args: &CliArgs) -> rightkit_ingest_protocol::MediaSpec {
    if args.images {
        return rightkit_ingest_protocol::MediaSpec {
            action: rightkit_ingest_protocol::MediaAction::Images,
            video: None,
            audio: None,
        };
    }
    rightkit_ingest_protocol::MediaSpec {
        action: rightkit_ingest_protocol::MediaAction::Download,
        video: args.video.or_else(|| {
            args.audio
                .is_none()
                .then_some(rightkit_ingest_protocol::VideoQuality::P1080)
        }),
        audio: args.audio,
    }
}

/// Media actions that save files and never produce a transcript.
fn skips_transcript(action: rightkit_ingest_protocol::MediaAction) -> bool {
    matches!(
        action,
        rightkit_ingest_protocol::MediaAction::Download
            | rightkit_ingest_protocol::MediaAction::Images
    )
}

/// Replace each Instagram profile link with its newest post links (capped by
/// `limit`), through the signed-in browser lister. Other inputs pass through.
/// Pro only (profile listing uses the signed-in session).
fn expand_profile_inputs(
    inputs: &[String],
    limit: Option<u32>,
    lister: &dyn crate::profile_batch::ProfileLister,
    source_auth: bool,
) -> Result<Vec<String>, (&'static str, String)> {
    use crate::profile_batch as pb;
    let mut out = Vec::new();
    for input in inputs {
        match rightkit_media_fetch::detect::classify_profile(input) {
            None => out.push(input.clone()),
            Some(_) => {
                if !source_auth {
                    return Err((
                        "license_required",
                        text().profile_images_need_pro.to_string(),
                    ));
                }
                let fetch = &rightkit_ingest_protocol::host::host().text.fetch;
                let posts = pb::enumerate_posts(lister, input, pb::resolve_limit(limit), &|| false)
                    .map_err(|err| match err {
                        pb::ListErr::NeedsAuth(platform) => (
                            "needs_auth",
                            text().sign_in_first.replace("{platform}", &platform),
                        ),
                        pb::ListErr::NotAProfile => {
                            ("profile_list", fetch.not_a_profile.to_string())
                        }
                        pb::ListErr::Unavailable => {
                            ("profile_list", fetch.profile_unavailable.to_string())
                        }
                        pb::ListErr::Other(message) => ("profile_list", message),
                    })?;
                if posts.is_empty() {
                    return Err((
                        "profile_empty",
                        text().no_image_posts.replace("{input}", input),
                    ));
                }
                out.extend(posts);
            }
        }
    }
    Ok(out)
}

/// Replace each playlist or channel link with its first video links (capped by
/// `limit`, default 50, max 500). Other inputs pass through. Not Pro-gated:
/// listing needs no sign-in, and the child jobs are gated as usual.
fn expand_playlist_inputs(
    inputs: &[String],
    limit: Option<u32>,
    lister: &dyn crate::playlist_batch::PlaylistLister,
) -> Result<Vec<String>, (&'static str, String)> {
    use crate::playlist_batch as pl;
    let mut out = Vec::new();
    for input in inputs {
        if !pl::is_playlist_url(input) {
            out.push(input.clone());
            continue;
        }
        let fetch = &rightkit_ingest_protocol::host::host().text.fetch;
        let entries = pl::enumerate_entries(lister, input, pl::resolve_limit(limit), &|| false)
            .map_err(|err| match err {
                pl::PlaylistErr::NotAPlaylist => {
                    ("playlist_list", fetch.not_a_playlist.to_string())
                }
                pl::PlaylistErr::Failed(message) => ("playlist_list", message),
                pl::PlaylistErr::NotListed(output) => (
                    "playlist_list",
                    fetch.playlist_not_listed.replace("{error}", &output),
                ),
                pl::PlaylistErr::TimedOut => {
                    ("playlist_list", fetch.playlist_timed_out.to_string())
                }
                pl::PlaylistErr::Cancelled => {
                    ("playlist_list", fetch.playlist_cancelled.to_string())
                }
            })?;
        if entries.is_empty() {
            return Err(("playlist_empty", text().no_videos.replace("{input}", input)));
        }
        out.extend(entries);
    }
    Ok(out)
}

/// Copy an extraction's output: every saved image for an images job, else the
/// single media file.
fn copy_extracted(
    row: &rightkit_ingest_protocol::HistoryRow,
    out: &Path,
) -> Result<Vec<String>, String> {
    let images = rightkit_ingest_protocol::ImageDownloadMeta::from_row_meta(
        row.media_action.as_deref(),
        row.media_meta.as_deref(),
    );
    match images {
        Some(meta) if !meta.files.is_empty() => {
            let mut copied = Vec::new();
            for file in meta.files {
                let mut one = row.clone();
                one.media_path = Some(file);
                copied.extend(copy_media(&one, out)?);
            }
            Ok(copied)
        }
        _ => copy_media(row, out),
    }
}

fn extraction_input(input: &str) -> bool {
    use rightkit_ingest_protocol::Kind;
    let kind: Kind = classify(input).into();
    matches!(
        kind,
        Kind::InstagramPost
            | Kind::Reel
            | Kind::YouTube
            | Kind::TikTok
            | Kind::VideoUrl
            | Kind::MediaUrl
            | Kind::Threads
            | Kind::Facebook
    )
}

/// Keep extraction copies separate per job & refuse to overwrite existing output.
fn copy_media(
    row: &rightkit_ingest_protocol::HistoryRow,
    out: &Path,
) -> Result<Vec<String>, String> {
    let source = Path::new(
        row.media_path
            .as_deref()
            .ok_or("extraction has no media path")?,
    );
    let name = source
        .file_name()
        .ok_or("extraction has no media filename")?;
    // CLI ids are generated locally, never from remote titles.
    let dir = out.join(&row.id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dir = rightkit_fs::plain::canonicalize_plain(dir).map_err(|e| e.to_string())?;
    let dest = dir.join(name);
    // The shared copy refuses a symlink source; `File::open` followed one, so
    // resolve it first (a missing source still reports the OS error text).
    let source = rightkit_fs::plain::canonicalize_plain(source).map_err(|e| e.to_string())?;
    let options = rightkit_fs::CloneOptions::default().fresh_metadata(true);
    rightkit_fs::clone_or_link_or_copy_nofollow_with(&source, &dest, &options).map_err(
        |error| match error {
            rightkit_fs::FsError::Io { source, .. } => source.to_string(),
            // Same text `create_new` produced for an existing output file.
            rightkit_fs::FsError::AlreadyExists(_) => {
                #[cfg(windows)]
                {
                    std::io::Error::from_raw_os_error(80).to_string()
                }
                #[cfg(not(windows))]
                {
                    std::io::Error::from_raw_os_error(17).to_string()
                }
            }
            other => other.to_string(),
        },
    )?;
    Ok(vec![dest.to_string_lossy().into_owned()])
}

fn expects_word_timing(job: &rightkit_ingest_protocol::JobInfo) -> bool {
    use rightkit_ingest_protocol::Kind;
    if job
        .media
        .as_ref()
        .is_some_and(|media| skips_transcript(media.action))
    {
        return false;
    }
    match job.kind {
        Kind::Reel
        | Kind::YouTube
        | Kind::TikTok
        | Kind::VideoUrl
        | Kind::MediaUrl
        | Kind::Threads
        | Kind::Facebook => true,
        Kind::LocalFile => std::path::Path::new(&job.input)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(rightkit_media_fetch::detect::is_media_ext),
        _ => false,
    }
}

fn parse_word_entry(value: &Value) -> Result<CliWord, String> {
    let (text, start, end) = if let Some(items) = value.as_array() {
        if items.len() < 3 {
            return Err("word token array must contain text, start, end".to_string());
        }
        (
            items[0].as_str().unwrap_or_default().to_string(),
            items[1].as_f64(),
            items[2].as_f64(),
        )
    } else {
        (
            value
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            value
                .get("start")
                .or_else(|| value.get("t0"))
                .and_then(Value::as_f64),
            value
                .get("end")
                .or_else(|| value.get("t1"))
                .and_then(Value::as_f64),
        )
    };
    let (Some(start), Some(end)) = (start, end) else {
        return Err("word token has non-numeric timing".to_string());
    };
    if text.trim().is_empty()
        || !start.is_finite()
        || !end.is_finite()
        || start < 0.0
        || end < 0.0
        || end < start
    {
        return Err("word token has invalid text or timing".to_string());
    }
    Ok(CliWord { text, start, end })
}

fn parse_word_array(value: &Value) -> Result<Vec<CliWord>, String> {
    let Some(items) = value.as_array() else {
        return Err("word token collection is not an array".to_string());
    };
    if items.is_empty() {
        return Err("word token collection is empty".to_string());
    }
    items.iter().map(parse_word_entry).collect()
}

fn words_from_value(value: &Value) -> Result<Vec<CliWord>, String> {
    if let Some(words) = value.get("words") {
        return parse_word_array(words);
    }
    if let Some(words) = value.get("word_tokens") {
        return parse_word_array(words);
    }
    if let Some(segments) = value.get("segments").and_then(Value::as_array) {
        let mut words = Vec::new();
        for segment in segments {
            if let Some(items) = segment.get("words") {
                words.extend(parse_word_array(items)?);
            }
        }
        if !words.is_empty() {
            return Ok(words);
        }
    }
    if let Some(segments) = value.get("transcription").and_then(Value::as_array) {
        let mut words = Vec::new();
        for segment in segments {
            if let Some(items) = segment.get("timestamps") {
                words.extend(parse_word_array(items)?);
            }
        }
        if !words.is_empty() {
            return Ok(words);
        }
    }
    Err("timing export has no words".to_string())
}

#[derive(Debug)]
struct TimingReadError {
    code: &'static str,
    message: String,
    authoritative: bool,
}

/// Read authoritative word timing from `<transcript>.json`. The nested
/// `whisper_json` payload is preferred; `word_tokens` is its export fallback.
/// `Ok(None)` means completed output was not an ASR export.
fn words_for_transcript(
    row: &rightkit_ingest_protocol::HistoryRow,
) -> Result<Option<Vec<CliWord>>, TimingReadError> {
    let txt = row.txt_path.as_deref().ok_or_else(|| TimingReadError {
        code: "timing_export_unreadable",
        message: "transcript has no txt path".to_string(),
        authoritative: false,
    })?;
    let json_path = std::path::Path::new(txt).with_extension("json");
    let raw = match std::fs::read_to_string(&json_path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(TimingReadError {
                code: "timing_export_unreadable",
                message: format!("{}: {err}", json_path.display()),
                authoritative: false,
            })
        }
    };
    let value: Value = serde_json::from_str(&raw).map_err(|err| TimingReadError {
        code: "timing_export_malformed",
        message: format!("{}: {err}", json_path.display()),
        authoritative: false,
    })?;
    let authoritative = value
        .get("engine")
        .and_then(|engine| engine.get("backend"))
        .and_then(Value::as_str)
        .is_some_and(|backend| !backend.trim().is_empty())
        || value.get("whisper_json").is_some()
        || value.get("word_tokens").is_some_and(Value::is_array);
    if let Some(nested) = value.get("whisper_json").and_then(Value::as_str) {
        if let Ok(parsed) = serde_json::from_str::<Value>(nested) {
            if let Ok(words) = words_from_value(&parsed) {
                return Ok(Some(words));
            }
        }
    }
    match words_from_value(&value) {
        Ok(words) => Ok(Some(words)),
        Err(message) if authoritative => Err(TimingReadError {
            code: "timing_export_malformed",
            message,
            authoritative: true,
        }),
        Err(_) => Ok(None),
    }
}

/// Headless Pro gate: `Err` carries the `license_required` message (exit 3).
/// Dry runs and doctor are never gated; Free is refused for transcribe and extract.
fn headless_pro_gate(
    command: &str,
    dry_run: bool,
    tier: rightkit_ingest_protocol::LicenseTier,
) -> Result<(), String> {
    if dry_run || command == "doctor" {
        return Ok(());
    }
    if tier != rightkit_ingest_protocol::LicenseTier::Free {
        return Ok(());
    }
    if command == "extract" {
        Err(text().extract_needs_pro.to_string())
    } else {
        Err(text().transcribe_needs_pro.to_string())
    }
}

fn run_media_cli_with_options(
    command: &str,
    args: &[String],
    dry_run: bool,
    machine: bool,
    aggregate: bool,
    auth: AuthStateSnapshot,
) -> i32 {
    let mut args = match parse_args(args) {
        Ok(a) => a,
        Err(msg) => {
            if !msg.is_empty() {
                print_error(machine, "invalid_request", msg);
            }
            if !machine {
                eprintln!("{}", text().usage);
            }
            return 2;
        }
    };

    let extracting = command == "extract";
    if extracting
        && args.inputs.iter().any(|input| {
            !(extraction_input(input)
                || (args.images && rightkit_media_fetch::detect::classify_profile(input).is_some()))
        })
    {
        print_error(
            machine,
            "unsupported_input",
            text().extract_needs_media_link,
        );
        return 2;
    }
    if args.video.is_some() && args.audio.is_some() {
        print_error(machine, "invalid_request", text().one_quality_only);
        return 2;
    }
    if args.images && !extracting {
        print_error(machine, "invalid_request", text().images_need_extract);
        return 2;
    }
    if args.images && (args.video.is_some() || args.audio.is_some()) {
        print_error(machine, "invalid_request", text().images_take_no_quality);
        return 2;
    }
    if args.limit.is_some()
        && !args.images
        && !args
            .inputs
            .iter()
            .any(|input| crate::playlist_batch::is_playlist_url(input))
    {
        print_error(machine, "invalid_request", text().limit_needs_a_list);
        return 2;
    }
    if !extracting && (args.video.is_some() || args.audio.is_some()) {
        print_error(machine, "invalid_request", text().quality_needs_extract);
        return 2;
    }
    if dry_run {
        dry_run_result(command, &args);
        return 0;
    }

    let (settings, paths) = cli_context(args.workspace.as_deref());
    let entitlements = main_license::load_verified_entitlements();
    if let Err(message) = headless_pro_gate(command, dry_run, entitlements.tier) {
        print_error(machine, "license_required", message);
        return 3;
    }
    let media = extracting.then(|| extract_spec(&args));
    if let Err(error) = rightkit_ingest_protocol::validate_media_spec(media.as_ref(), &entitlements)
    {
        print_error(machine, "license_required", error);
        return 3;
    }
    if args.workspace.is_some() {
        rightkit_ingest_protocol::pin_app_data_root(Path::new(&paths.app_data_dir));
    }
    if args.images {
        let lister = crate::browser_lister(&auth);
        match expand_profile_inputs(&args.inputs, args.limit, &lister, entitlements.source_auth) {
            Ok(inputs) => args.inputs = inputs,
            Err((code, message)) => {
                print_error(machine, code, message);
                return if code == "license_required" { 3 } else { 1 };
            }
        }
    }
    if !args.images {
        // #251: a playlist or channel link expands to one input per video; each
        // input then runs with the same media options as any other link.
        let lister = crate::yt_dlp_lister();
        match expand_playlist_inputs(&args.inputs, args.limit, &lister) {
            Ok(inputs) => args.inputs = inputs,
            Err((code, message)) => {
                print_error(machine, code, message);
                return 1;
            }
        }
    }
    // Private per-run queue file: never touch the desktop app's queue.json.
    let state_dir = PathBuf::from(&paths.app_data_dir).join("cli-runs");
    let state_path = state_dir.join(format!("queue-{}.json", std::process::id()));
    let eng = match Engine::new_with_state(
        settings,
        paths,
        auth,
        entitlements.clone(),
        state_path.clone(),
        false,
    ) {
        Ok(e) => e,
        Err(e) => {
            print_error(machine, "engine_start_failed", e.to_string());
            return 10;
        }
    };
    eng.apply_entitlements(entitlements);

    let total = args.inputs.len();
    let mut order = Vec::with_capacity(total);
    let mut failed = 0usize;
    let mut result_records = Vec::with_capacity(total);
    for input in &args.inputs {
        let id = format!("cli-{}", rightkit_logs::identity::random_uuid());
        let job = rightkit_ingest_protocol::JobInfo {
            id: id.clone(),
            input: input.clone(),
            kind: classify(input).into(),
            stage: rightkit_ingest_protocol::Stage::Queued,
            pct: 0,
            title: None,
            error: None,
            error_kind: None,
            needs_auth: None,
            media,
            attach_to: None,
            prepared: None,
        };
        if let Err(err) = eng.queue.lock().submit(job) {
            // A URL that is already queued or running is a skip, not a
            // failure: the earlier job covers it, so the run stays successful.
            if let Some(duplicate) = rightkit_ingest_protocol::parse_duplicate_rejection(&err) {
                if aggregate {
                    result_records.push(serde_json::json!({
                        "input": input,
                        "id": id,
                        "ok": true,
                        "skipped": "already_queued",
                        "existing_job_id": duplicate.existing_job_id,
                        "words": [],
                    }));
                } else if machine {
                    println!(
                        "{}",
                        serde_json::json!({
                            "ok": true,
                            "skipped": "already_queued",
                            "input": input,
                            "existing_job_id": duplicate.existing_job_id,
                        })
                    );
                } else {
                    println!("{}", duplicate_skip_line(input));
                }
                continue;
            }
            let message = text()
                .not_queued
                .replace("{input}", input)
                .replace("{error}", &err);
            if aggregate {
                result_records.push(serde_json::json!({
                    "input": input,
                    "id": id,
                    "ok": false,
                    "error": {"code": "queue_failed", "message": message},
                    "words": [],
                }));
            } else {
                print_error(machine, "queue_failed", message);
            }
            failed += 1;
            continue;
        }
        order.push((id, input.clone()));
    }

    let start = Instant::now();
    let mut last: HashMap<String, (rightkit_ingest_protocol::Stage, u8)> = HashMap::new();
    let mut finished: HashMap<String, ()> = HashMap::new();
    while finished.len() < order.len() {
        if start.elapsed() > args.timeout {
            for (id, input) in &order {
                if !finished.contains_key(id) {
                    eng.queue.lock().cancel(id.clone());
                    if aggregate {
                        result_records.push(serde_json::json!({
                            "input": input,
                            "id": id,
                            "ok": false,
                            "error": {"code": "timeout", "message": text().timed_out.replace("{input}", input)},
                            "words": [],
                        }));
                    }
                    emit_progress(
                        &serde_json::json!({
                            "event": "error",
                            "code": "timeout",
                            "message": text().timed_out.replace("{input}", input),
                        }),
                        machine,
                    );
                    failed += 1;
                }
            }
            break;
        }
        let snapshot = eng.queue.lock().snapshot();
        for (n, (id, input)) in order.iter().enumerate() {
            if finished.contains_key(id) {
                continue;
            }
            let Some(job) = snapshot.iter().find(|j| &j.id == id) else {
                continue;
            };
            let state = (job.stage, job.pct);
            if last.get(id) != Some(&state) {
                emit_progress(
                    &serde_json::json!({
                        "event": "progress",
                        "index": n + 1,
                        "total": total,
                        "id": id,
                        "input": input,
                        "stage": format!("{:?}", job.stage),
                        "pct": job.pct,
                        "message": format!("[{}/{}] {:?} {}%  {}", n + 1, total, job.stage, job.pct, input),
                    }),
                    machine,
                );
                last.insert(id.clone(), state);
            }
            if !is_terminal(job.stage) {
                continue;
            }
            finished.insert(id.clone(), ());
            let ok = job.stage == rightkit_ingest_protocol::Stage::Done;
            if !ok {
                failed += 1;
            }
            let failure_code = match job.stage {
                rightkit_ingest_protocol::Stage::Cancelled => "cancelled",
                rightkit_ingest_protocol::Stage::Error => "job_failed",
                _ => "job_failed",
            };
            let row = ok
                .then(|| history::get_transcript_row(&eng.settings.lock().clone(), id).ok())
                .flatten();
            let mut timing_error: Option<(&'static str, String)> = None;
            let words = if ok
                && !job
                    .media
                    .as_ref()
                    .is_some_and(|media| skips_transcript(media.action))
            {
                match row.as_ref() {
                    Some(row) => match words_for_transcript(row) {
                        Ok(Some(words)) => Some(words),
                        Ok(None) => {
                            if expects_word_timing(job) {
                                failed += 1;
                                timing_error = Some((
                                    "timing_export_unreadable",
                                    text().timing_missing.to_string(),
                                ));
                                if machine {
                                    Some(Vec::new())
                                } else {
                                    None
                                }
                            } else {
                                Some(Vec::new())
                            }
                        }
                        Err(error) => {
                            if !error.authoritative && !expects_word_timing(job) {
                                Some(Vec::new())
                            } else {
                                let (code, message) = (error.code, error.message);
                                failed += 1;
                                timing_error = Some((code, message.clone()));
                                if machine {
                                    Some(Vec::new())
                                } else {
                                    emit_progress(
                                        &serde_json::json!({
                                            "event": "error",
                                            "code": code,
                                            "message": message,
                                        }),
                                        false,
                                    );
                                    None
                                }
                            }
                        }
                    },
                    None => {
                        if expects_word_timing(job) {
                            failed += 1;
                            timing_error = Some((
                                "timing_export_unreadable",
                                text().record_missing.to_string(),
                            ));
                            if machine {
                                Some(Vec::new())
                            } else {
                                None
                            }
                        } else {
                            Some(Vec::new())
                        }
                    }
                }
            } else if ok {
                Some(Vec::new())
            } else {
                None
            };
            if ok && extracting && row.as_ref().and_then(|r| r.media_path.as_ref()).is_none() {
                failed += 1;
                timing_error = Some(("media_export_missing", text().media_missing.into()));
            }
            let mut copy_error: Option<String> = None;
            let copied = match (&row, &args.out) {
                (Some(row), Some(out)) => match if extracting {
                    copy_extracted(row, out)
                } else {
                    copy_outputs(row, out)
                } {
                    Ok(paths) => paths,
                    Err(message) => {
                        failed += 1;
                        copy_error = Some(message);
                        Vec::new()
                    }
                },
                // A failed job never gets a row; its own error is reported below.
                (None, Some(out)) if ok => {
                    failed += 1;
                    copy_error = Some(
                        text()
                            .nothing_to_copy
                            .replace("{folder}", &out.display().to_string()),
                    );
                    Vec::new()
                }
                _ => Vec::new(),
            };
            if args.json {
                let line = serde_json::json!({
                    "input": input,
                    "id": id,
                    "ok": ok && timing_error.is_none() && copy_error.is_none(),
                    "error": copy_error.as_ref().map(|message| serde_json::json!({"code":"copy_failed","message":message})).or_else(|| timing_error.as_ref().map(|(code, message)| serde_json::json!({"code":code,"message":message}))).or_else(|| job.error.as_ref().map(|message| serde_json::json!({"code":failure_code,"message":message}))).or_else(|| (!ok).then(|| serde_json::json!({"code":failure_code,"message":text().job_ended.replace("{stage}", &format!("{:?}", job.stage))}))),
                    "title": row.as_ref().and_then(|r| r.title.clone()),
                    "media_path": row.as_ref().and_then(|r| r.media_path.clone()),
                    "media_meta": row.as_ref().and_then(|r| r.media_meta.clone()),
                    "txt": row.as_ref().and_then(|r| r.txt_path.clone()),
                    "md": row.as_ref().and_then(|r| r.md_path.clone()),
                    "srt": row.as_ref().and_then(|r| r.srt_path.clone()),
                    "copied": copied,
                    "words": words,
                });
                if aggregate {
                    result_records.push(line);
                } else {
                    println!("{line}");
                }
            } else if ok && timing_error.is_none() && copy_error.is_none() {
                let path = copied
                    .first()
                    .cloned()
                    .or_else(|| {
                        row.as_ref().and_then(|r| {
                            if extracting {
                                r.media_path.clone()
                            } else {
                                r.txt_path.clone()
                            }
                        })
                    })
                    .unwrap_or_default();
                println!("done\t{input}\t{path}");
            } else {
                println!(
                    "failed\t{input}\t{}",
                    timing_error
                        .as_ref()
                        .map(|(_, message)| message.clone())
                        .or_else(|| copy_error.clone())
                        .or_else(|| job.error.clone())
                        .unwrap_or_else(|| format!("{:?}", job.stage))
                );
            }
        }
        std::thread::park_timeout(Duration::from_millis(500));
    }
    // Close the queue (joins its threads, drops the run's store handle), then
    // release the engine, before the files go: Windows cannot delete open files.
    eng.queue.lock().close();
    drop(eng);
    remove_run_state(&state_path);
    if aggregate {
        result_records.sort_by_key(|record| {
            record
                .get("input")
                .and_then(Value::as_str)
                .and_then(|input| args.inputs.iter().position(|candidate| candidate == input))
                .unwrap_or(usize::MAX)
        });
        println!(
            "{}",
            serde_json::json!({
                "ok": failed == 0,
                "command": command,
                "results": result_records,
            })
        );
    }
    i32::from(failed > 0)
}

fn run_doctor_cli(dry_run: bool, workspace: Option<&Path>) -> i32 {
    if dry_run {
        println!(
            "{}",
            serde_json::json!({
                "ok": true,
                "command": "doctor",
                "dry_run": true,
                "writes": false,
                "downloads": false,
                "transcription": false,
                "license_activation": false,
                "log_file_init": false,
            })
        );
        return 0;
    }
    let (settings, paths) = cli_context(workspace);
    if workspace.is_some() {
        rightkit_ingest_protocol::pin_app_data_root(Path::new(&paths.app_data_dir));
    }
    let report = runtime::build_doctor_report(&settings, &paths);
    match serde_json::to_string_pretty(&report) {
        Ok(json) => println!("{json}"),
        Err(err) => {
            print_error(true, "doctor_encode_failed", err.to_string());
            return 10;
        }
    }
    eprintln!(
        "{}",
        serde_json::json!({
            "event": "doctor",
            "asr": report.asr_engine,
            "backend": report.active_asr_backend,
            "timings": report.asr_timings_supported,
            "tdt_ok": report.tdt_model_ok,
            "ocr": report.ocr_available,
            "ytdlp": report.ytdlp,
            "ffmpeg": report.ffmpeg,
        })
    );
    0
}

fn request_args(request: JsonRequest) -> Result<(Vec<String>, bool), String> {
    let command = request
        .command
        .as_deref()
        .ok_or_else(|| text().request_needs_command)?;
    if !matches!(command, "transcribe" | "extract") {
        return Err(text()
            .request_command_unsupported
            .replace("{command}", command));
    }
    let mut inputs = request.inputs.unwrap_or_default();
    if let Some(input) = request.input {
        inputs.push(input);
    }
    let mut args = Vec::new();
    if let Some(workspace) = request.workspace {
        workspace_path(&workspace)?;
        args.extend(["--workspace".to_string(), workspace]);
    }
    if let Some(out) = request.out {
        args.extend(["--out".to_string(), out]);
    }
    if let Some(media) = request.media {
        if command != "extract"
            || !matches!(
                media.action,
                rightkit_ingest_protocol::MediaAction::Download
                    | rightkit_ingest_protocol::MediaAction::Images
            )
        {
            return Err(text().request_media_unsupported.into());
        }
        if media.action == rightkit_ingest_protocol::MediaAction::Images {
            args.push("--images".into());
        }
        if let Some(video) = media.video {
            args.extend(["--video-quality".into(), wire_name(video)?]);
        }
        if let Some(audio) = media.audio {
            args.extend(["--audio-quality".into(), wire_name(audio)?]);
        }
    }
    if let Some(limit) = request.limit {
        args.extend(["--limit".to_string(), limit.to_string()]);
    }
    // JSON requests always get JSON result records, even when caller omits
    // legacy `json` flag; request mode is the machine contract.
    args.push("--json".to_string());
    if let Some(timeout) = request.timeout_min {
        args.extend(["--timeout-min".to_string(), timeout.to_string()]);
    }
    args.push("--".to_string());
    args.extend(inputs);
    Ok((args, request.dry_run.unwrap_or(false)))
}

/// The name a choice has on the wire.
fn wire_name(choice: impl serde::Serialize) -> Result<String, String> {
    match serde_json::to_value(choice).map_err(|e| e.to_string())? {
        serde_json::Value::String(name) => Ok(name),
        other => Err(format!("not a named choice: {other}")),
    }
}

/// The sign-in of a request, checked. A payload given as an argument shows in the process list, so a
/// sign-in there is refused.
fn request_sign_in(
    auth: Option<AuthStateSnapshot>,
    from_stdin: bool,
) -> Result<AuthStateSnapshot, String> {
    let Some(mut auth) = auth else {
        return Ok(AuthStateSnapshot::default());
    };
    if !from_stdin {
        return Err("auth is read from standard input only: use --request -".into());
    }
    if auth.platform.as_deref().is_none_or(str::is_empty) {
        return Err("auth needs a platform".into());
    }
    if auth.profile_dir.is_none() && auth.exported_cookies_path.is_none() {
        return Err("auth needs profile_dir or exported_cookies_path".into());
    }
    let present = |path: &Option<String>, name: &str, found: fn(&Path) -> bool| match path {
        None => Ok(false),
        Some(path) if Path::new(path).is_absolute() && found(Path::new(path)) => Ok(true),
        Some(_) => Err(format!("auth {name} must be an absolute path that exists")),
    };
    auth.profile_present = present(&auth.profile_dir, "profile_dir", Path::is_dir)?;
    auth.exported_cookies_present = present(
        &auth.exported_cookies_path,
        "exported_cookies_path",
        Path::is_file,
    )?;
    Ok(auth)
}

fn run_request(payload: &str, global_dry_run: bool, from_stdin: bool) -> i32 {
    let mut request = match serde_json::from_str::<JsonRequest>(payload) {
        Ok(request) => request,
        Err(err) => {
            print_error(true, "invalid_request", err.to_string());
            return 2;
        }
    };
    let dry_run = global_dry_run || request.dry_run.unwrap_or(false);
    let command = request.command.clone();
    match command.as_deref() {
        Some("doctor") => {
            let workspace = match request.workspace.as_deref().map(workspace_path).transpose() {
                Ok(workspace) => workspace,
                Err(message) => {
                    print_error(true, "invalid_request", message);
                    return 2;
                }
            };
            run_doctor_cli(dry_run, workspace.as_deref())
        }
        Some(name @ ("transcribe" | "extract")) => {
            match request_sign_in(request.auth.take(), from_stdin)
                .and_then(|auth| request_args(request).map(|(args, dry)| (auth, args, dry)))
            {
                Ok((auth, args, request_dry_run)) => run_media_cli_with_options(
                    name,
                    &args,
                    dry_run || request_dry_run,
                    true,
                    true,
                    auth,
                ),
                Err(message) => {
                    print_error(true, "invalid_request", message);
                    2
                }
            }
        }
        Some(command) => {
            print_error(true, "unknown_command", command.to_string());
            2
        }
        None => {
            print_error(true, "invalid_request", text().request_needs_command);
            2
        }
    }
}

/// Dispatch headless commands while leaving zero-argument desktop stdio mode
/// untouched. `--request -` consumes stdin as one JSON request.
pub(super) fn run_cli(args: &[String]) -> i32 {
    let global_dry_run = args.iter().any(|arg| arg == "--dry-run");
    if let Some(index) = args.iter().position(|arg| arg == "--request") {
        let extra = args
            .iter()
            .enumerate()
            .filter(|(position, arg)| {
                *position != index && *position != index + 1 && arg.as_str() != "--dry-run"
            })
            .map(|(_, arg)| arg.as_str())
            .collect::<Vec<_>>();
        if !extra.is_empty() || args.iter().skip(index + 1).any(|arg| arg == "--request") {
            print_error(true, "invalid_request", text().request_takes_one_payload);
            return 2;
        }
        let Some(source) = args.get(index + 1) else {
            print_error(true, "invalid_request", text().request_needs_payload);
            return 2;
        };
        let payload = if source == "-" {
            let mut payload = String::new();
            if let Err(err) = std::io::stdin().read_to_string(&mut payload) {
                print_error(true, "request_read_failed", err.to_string());
                return 2;
            }
            payload
        } else {
            source.clone()
        };
        return run_request(&payload, global_dry_run, source == "-");
    }

    let mut filtered: Vec<String> = args
        .iter()
        .filter(|arg| arg.as_str() != "--dry-run")
        .cloned()
        .collect();
    let Some(command) = filtered.first().cloned() else {
        print_error(true, "usage", text().expected_command);
        return 2;
    };
    filtered.remove(0);
    match command.as_str() {
        "doctor" => {
            let workspace = match filtered.as_slice() {
                [] => None,
                [flag, dir] if flag == "--workspace" => match workspace_path(dir) {
                    Ok(dir) => Some(dir),
                    Err(message) => {
                        print_error(true, "invalid_request", message);
                        return 2;
                    }
                },
                _ => {
                    print_error(true, "invalid_request", text().doctor_takes_workspace_only);
                    return 2;
                }
            };
            run_doctor_cli(global_dry_run, workspace.as_deref())
        }
        "transcribe" | "extract" => run_media_cli_with_options(
            &command,
            &filtered,
            global_dry_run,
            filtered.iter().any(|arg| arg == "--json"),
            false,
            AuthStateSnapshot::default(),
        ),
        other => {
            print_error(true, "unknown_command", other);
            2
        }
    }
}

/// Remove a headless run's private state: the `.json` state and its `.tmp`, the run's sqlite
/// store with its `-wal`, `-shm` and `-journal` sidecars, and the job lock directory. The store
/// path matches `queue_jobs::store_path` for a `queue-<pid>.json` state file (sibling
/// `queue-<pid>.sqlite`, locks in `queue-<pid>.locks`). Callers drop the engine first.
fn remove_run_state(state_path: &Path) {
    let _ = std::fs::remove_file(state_path);
    let _ = std::fs::remove_file(state_path.with_extension("json.tmp"));
    let db = state_path.with_extension("sqlite");
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = db.as_os_str().to_os_string();
        name.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(name));
    }
    let locks = state_path.with_extension("locks");
    if let Err(error) = rightkit_media_fetch::extraction::remove_dir_all_retrying(&locks) {
        eprintln!(
            "[{}] {} not removed: {error}",
            rightkit_ingest_protocol::host::host().engine_name,
            locks.display()
        );
    }
}

#[cfg(test)]
mod tests;
