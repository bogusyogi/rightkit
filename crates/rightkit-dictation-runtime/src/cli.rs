//! The installed command line for file transcription (`<program> transcribe`), taken from HeardRight (#309).
//!
//! It runs only when the host turned it on with [`crate::host::configure_cli`]; the program,
//! product and message prefix come from there.
//!
//! The CLI is a speech client. It never loads a model: it submits the file to the machine-wide
//! speech service (`speech_service`), which queues it behind dictation. With the app running that
//! is the shell's engine; with the app closed the CLI starts this same executable as a headless
//! `--speech-service` host, then submits as above. The host exits after
//! [`crate::speech_service::HEADLESS_IDLE_EXIT`] idle.
//!
//! Everything here before `run_transcribe` is pure (argv parsing, formats, the exit-code map).

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_speech_client::{
    start_installed_engine, transcribe_via_service_policy, ClientError, EngineLaunch,
    EngineSelector, FileTranscriptResult, HeardRightLauncher, HostRole, Launch, Progress,
    QueueReason, TranscribeOptions,
};

/// Exit codes. Documented in `docs/ENGINE_CLI.md`; agents key off them.
pub const EXIT_OK: i32 = 0;
pub const EXIT_OTHER: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_INPUT: i32 = 3;
pub const EXIT_NO_MODEL: i32 = 4;
pub const EXIT_SERVICE: i32 = 5;
pub const EXIT_CANCELLED: i32 = 130;

/// How long the CLI waits for a host it started to publish its discovery record. The record
/// appears only after the model is warm, and a first CoreML/ANE compile can take minutes. The
/// spawn gives no child handle, so a host that dies at start is noticed only at this bound.
const HOST_START_WAIT: Duration = Duration::from_secs(15 * 60);
/// Stall bound for a host without the job-queue contract (liveness-watched hosts ignore it).
/// Not a job limit: the service's own queue and liveness rules are the only limits on a v1.3 host.
const STALL_NON_QUEUE: Duration = Duration::from_secs(6 * 60 * 60);

fn cli() -> crate::host::CliIdentity {
    crate::host::cli_identity()
        .copied()
        .unwrap_or(crate::host::CliIdentity {
            program: "rightkit-engine",
            product: "RightKit",
            message_prefix: "rightkit",
        })
}

fn usage_text() -> String {
    let cli = cli();
    format!(
        "\
Usage:
  {program} transcribe <file>... [--list <path>] [--format txt|srt|vtt|json] [--out <path>]
  {program} help [transcribe]
  {program} --version

transcribe sends each <file> to the {product} speech service (the running app, or a headless host
it starts) and prints the transcript. It queues behind dictation and never loads a model itself.
Several files are processed one after another in one invocation.

Options:
  --format <f>   txt (default), srt, vtt, or json. srt, vtt and json need word timings, which
                 only the Parakeet model provides.
  --list <path>  Read more input files from <path>, one per line (blank lines ignored). May be
                 combined with files on the command line.
  --out <path>   One file: write the transcript to <path> atomically; stdout stays empty.
                 Several files: <path> is an existing directory and each transcript is written
                 to <path>/<input name>.<format>.

Several files without --out need --format json: stdout is then one JSON array with an entry per
file, each carrying `file`, `text`, `words` (per-word timings), `srt`, `vtt`, `engine` and
`language`, or `file` and `error` when that file failed. A failed file does not stop the others;
the exit code is that of the first failure.

Exit codes: 0 ok, 1 other error, 2 usage, 3 input missing or unreadable, 4 no model installed,
5 speech service busy, unavailable or timed out, 130 cancelled.",
        program = cli.program,
        product = cli.product
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Txt,
    Srt,
    Vtt,
    Json,
}

impl Format {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "txt" => Some(Self::Txt),
            "srt" => Some(Self::Srt),
            "vtt" => Some(Self::Vtt),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    /// Whether the output needs the word timings Parakeet returns (Whisper returns none).
    pub fn needs_word_timings(self) -> bool {
        !matches!(self, Self::Txt)
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Json => "json",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscribeArgs {
    pub files: Vec<PathBuf>,
    pub list: Option<PathBuf>,
    pub format: Format,
    pub out: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    Transcribe(TranscribeArgs),
}

/// A CLI failure, already sorted into its exit-code class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliError {
    Usage(String),
    Input(String),
    NoModel(String),
    Service(String),
    Cancelled,
    Other(String),
}

impl CliError {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Usage(_) => EXIT_USAGE,
            Self::Input(_) => EXIT_INPUT,
            Self::NoModel(_) => EXIT_NO_MODEL,
            Self::Service(_) => EXIT_SERVICE,
            Self::Cancelled => EXIT_CANCELLED,
            Self::Other(_) => EXIT_OTHER,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Usage(m)
            | Self::Input(m)
            | Self::NoModel(m)
            | Self::Service(m)
            | Self::Other(m) => m.clone(),
            Self::Cancelled => "cancelled".to_string(),
        }
    }

    fn with_message(&self, message: String) -> Self {
        match self {
            Self::Usage(_) => Self::Usage(message),
            Self::Input(_) => Self::Input(message),
            Self::NoModel(_) => Self::NoModel(message),
            Self::Service(_) => Self::Service(message),
            Self::Cancelled => Self::Cancelled,
            Self::Other(_) => Self::Other(message),
        }
    }
}

pub fn usage() -> String {
    usage_text()
}

/// Parse argv (without the program name). `None` means this is not a CLI invocation and the
/// engine's other roles (`--speech-service`, `calibrate`, the stdio launch) own it.
pub fn parse(args: &[OsString]) -> Option<Result<Command, CliError>> {
    let first = args.first()?.to_str().unwrap_or("");
    match first {
        "--version" | "-V" => Some(Ok(Command::Version)),
        "--help" | "-h" | "help" => Some(Ok(Command::Help)),
        "transcribe" => Some(parse_transcribe(&args[1..])),
        _ => None,
    }
}

fn parse_transcribe(args: &[OsString]) -> Result<Command, CliError> {
    let usage = |message: String| CliError::Usage(format!("{message}\n\n{}", usage_text()));
    let mut files: Vec<PathBuf> = Vec::new();
    let mut list: Option<PathBuf> = None;
    let mut format = Format::Txt;
    let mut out: Option<PathBuf> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let text = arg.to_str();
        match text {
            // `transcribe --help` / `-h` prints usage, whatever else is on the line.
            Some("--help" | "-h") => return Ok(Command::Help),
            Some("--format") => {
                let value = iter
                    .next()
                    .ok_or_else(|| usage("--format needs a value".into()))?;
                let value = value.to_str().unwrap_or("");
                format = Format::parse(value).ok_or_else(|| {
                    usage(format!(
                        "unknown format `{value}`; use txt, srt, vtt or json"
                    ))
                })?;
            }
            Some("--out") => {
                let value = iter
                    .next()
                    .ok_or_else(|| usage("--out needs a path".into()))?;
                if out.replace(PathBuf::from(value)).is_some() {
                    return Err(usage("--out given twice".into()));
                }
            }
            Some("--list") => {
                let value = iter
                    .next()
                    .ok_or_else(|| usage("--list needs a path".into()))?;
                if list.replace(PathBuf::from(value)).is_some() {
                    return Err(usage("--list given twice".into()));
                }
            }
            Some(flag) if flag.starts_with("--list=") => {
                let value = flag.strip_prefix("--list=").unwrap_or_default();
                if list.replace(PathBuf::from(value)).is_some() {
                    return Err(usage("--list given twice".into()));
                }
            }
            Some(flag) if flag.starts_with("--format=") => {
                let value = flag.strip_prefix("--format=").unwrap_or_default();
                format = Format::parse(value).ok_or_else(|| {
                    usage(format!(
                        "unknown format `{value}`; use txt, srt, vtt or json"
                    ))
                })?;
            }
            Some(flag) if flag.starts_with("--out=") => {
                let value = flag.strip_prefix("--out=").unwrap_or_default();
                if out.replace(PathBuf::from(value)).is_some() {
                    return Err(usage("--out given twice".into()));
                }
            }
            Some(flag) if flag.starts_with('-') && flag.len() > 1 => {
                return Err(usage(format!("unknown option `{flag}`")));
            }
            _ => files.push(PathBuf::from(arg)),
        }
    }
    if files.is_empty() && list.is_none() {
        return Err(usage("transcribe needs an input file".into()));
    }
    if out.as_ref().is_some_and(|o| o.as_os_str().is_empty()) {
        return Err(usage("--out needs a non-empty path".into()));
    }
    if list.as_ref().is_some_and(|l| l.as_os_str().is_empty()) {
        return Err(usage("--list needs a non-empty path".into()));
    }
    Ok(Command::Transcribe(TranscribeArgs {
        files,
        list,
        format,
        out,
    }))
}

/// Sort a speech-client error into its exit-code class.
pub fn classify(error: &ClientError) -> CliError {
    let text = error.to_string();
    match error {
        ClientError::InputUnreadable { .. } | ClientError::StageLimitExceeded { .. } => {
            CliError::Input(text)
        }
        ClientError::Engine { code, message } => {
            if code == "E_PERMISSION" || message.starts_with("file not found") {
                CliError::Input(message.clone())
            } else if message.contains("missing model artifact") {
                CliError::NoModel(format!("no speech model installed: {message}"))
            } else if matches!(
                code.as_str(),
                "model_lease_unavailable"
                    | "E_QUEUE_FULL"
                    | rightkit_speech_client::ERROR_ENGINE_UNAVAILABLE
                    | rightkit_speech_client::ERROR_NOT_ALLOWED
            ) {
                CliError::Service(text)
            } else {
                CliError::Other(text)
            }
        }
        ClientError::NoService
        | ClientError::NoLiveHost
        | ClientError::HandoffRetry
        | ClientError::HostGone
        | ClientError::Timeout
        | ClientError::Unsupported(_)
        | ClientError::ProtocolMismatch { .. }
        | ClientError::Refused { .. } => CliError::Service(text),
        ClientError::Cancelled => CliError::Cancelled,
        ClientError::Io(_) => CliError::Other(text),
    }
}

/// The bytes to print or write for `format`, or the reason the result cannot honour it.
///
/// `srt`/`vtt`/`json` require Parakeet word timings: a host serving Whisper (its result label
/// names it) or returning no words for non-empty text refuses with a service error.
pub fn render(result: &FileTranscriptResult, format: Format) -> Result<String, CliError> {
    check_word_timings(result, format)?;
    let transcript = &result.transcript;
    Ok(match format {
        Format::Txt => format!("{}\n", transcript.text.trim_end()),
        Format::Srt => transcript.srt.clone(),
        Format::Vtt => transcript.vtt.clone(),
        Format::Json => {
            let mut text = serde_json::to_string_pretty(&json_value(result))
                .map_err(|error| CliError::Other(format!("encode json: {error}")))?;
            text.push('\n');
            text
        }
    })
}

fn json_value(result: &FileTranscriptResult) -> serde_json::Value {
    let transcript = &result.transcript;
    serde_json::json!({
        "text": transcript.text,
        "words": transcript.words,
        "srt": transcript.srt,
        "vtt": transcript.vtt,
        "engine": result.engine,
        "language": result.language,
    })
}

fn check_word_timings(result: &FileTranscriptResult, format: Format) -> Result<(), CliError> {
    if format.needs_word_timings() {
        let whisper = result
            .engine
            .as_deref()
            .is_some_and(|label| label.to_ascii_lowercase().contains("whisper"));
        if whisper {
            return Err(CliError::Service(
                format!(
                    "the speech host is serving Whisper, which returns no word timings; use --format txt or switch {} to Parakeet",
                    cli().product
                ),
            ));
        }
        if result.transcript.words.is_empty() && !result.transcript.text.trim().is_empty() {
            return Err(CliError::Service(
                "the speech host returned no word timings; use --format txt".into(),
            ));
        }
    }
    Ok(())
}

/// Run argv. `None`: not a CLI invocation. `Some(code)`: the process exit code.
pub fn dispatch(args: &[OsString]) -> Option<i32> {
    crate::host::cli_identity()?;
    let parsed = parse(args)?;
    attach_parent_console();
    let command = match parsed {
        Ok(command) => command,
        Err(error) => return Some(fail(&error)),
    };
    Some(match command {
        Command::Help => {
            print_stdout(&usage_text());
            EXIT_OK
        }
        Command::Version => {
            print_stdout(crate::ipc::engine_version());
            EXIT_OK
        }
        Command::Transcribe(args) => match run_transcribe(&args) {
            Ok(()) => EXIT_OK,
            Err(error) => fail(&error),
        },
    })
}

fn fail(error: &CliError) -> i32 {
    let _ = writeln!(
        std::io::stderr(),
        "{}: {}",
        cli().message_prefix,
        error.message()
    );
    error.exit_code()
}

fn print_stdout(text: &str) {
    // A closed pipe (`| head`) is not an error worth a different exit code.
    let _ = writeln!(std::io::stdout(), "{text}");
}

/// The input as the host will see it: it resolves relative paths against its own working
/// directory, never ours.
fn absolute_input(file: &Path) -> Result<PathBuf, CliError> {
    std::path::absolute(file)
        .map_err(|error| CliError::Input(format!("cannot resolve {}: {error}", file.display())))
}

fn read_list(list: &Path) -> Result<Vec<PathBuf>, CliError> {
    let text = std::fs::read_to_string(list).map_err(|error| {
        CliError::Input(format!("cannot read list {}: {error}", list.display()))
    })?;
    Ok(text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect())
}

fn collect_inputs(args: &TranscribeArgs) -> Result<Vec<PathBuf>, CliError> {
    let mut inputs = args.files.clone();
    if let Some(list) = &args.list {
        let listed = read_list(list)?;
        if listed.is_empty() && inputs.is_empty() {
            return Err(CliError::Usage(format!(
                "the list {} names no files",
                list.display()
            )));
        }
        inputs.extend(listed);
    }
    Ok(inputs)
}

/// Where each input's transcript goes: `None` is stdout. Checked before any service work, so a
/// bad `--out` or a name clash fails before a long run, not after.
fn plan_outputs(
    args: &TranscribeArgs,
    inputs: &[PathBuf],
) -> Result<Vec<Option<PathBuf>>, CliError> {
    if inputs.len() == 1 {
        if let Some(out) = &args.out {
            check_out_dir(out)?;
        }
        return Ok(vec![args.out.clone()]);
    }
    let Some(dir) = &args.out else {
        if args.format == Format::Json {
            return Ok(vec![None; inputs.len()]);
        }
        return Err(CliError::Usage(
            "several input files need --out <directory> or --format json".into(),
        ));
    };
    if !dir.is_dir() {
        return Err(CliError::Usage(format!(
            "with several input files --out must be an existing directory: {}",
            dir.display()
        )));
    }
    let mut seen = std::collections::HashSet::new();
    let mut targets = Vec::with_capacity(inputs.len());
    for input in inputs {
        let stem = input
            .file_stem()
            .ok_or_else(|| CliError::Usage(format!("no file name in {}", input.display())))?;
        let mut name = stem.to_owned();
        name.push(".");
        name.push(args.format.extension());
        if !seen.insert(name.clone()) {
            return Err(CliError::Usage(format!(
                "two inputs would write {}; rename one",
                Path::new(&name).display()
            )));
        }
        targets.push(Some(dir.join(name)));
    }
    Ok(targets)
}

fn transcribe_one(
    suite_root: &Path,
    file: &Path,
    format: Format,
) -> Result<FileTranscriptResult, CliError> {
    let input = absolute_input(file)?;
    // Read one byte in THIS process: a denied or missing file is exit 3 before any service work.
    rightkit_dictation_inference::file_transcribe::preflight_read(&input)
        .map_err(CliError::Input)?;
    let mut options = TranscribeOptions::new(STALL_NON_QUEUE).on_progress(progress_reporter());
    if format.needs_word_timings() {
        // The service ignores the selector today (it serves its launch backend); `render` checks
        // the result label, so a Whisper host still ends in exit 5.
        options = options.engine(EngineSelector::parakeet());
    }
    let submit = |options: &mut TranscribeOptions| {
        transcribe_via_service_policy(
            suite_root,
            HostRole::HeardRightHeadless,
            &input,
            options,
            Launch::Never,
            &HeardRightLauncher,
        )
    };
    let mut result = submit(&mut options);
    if matches!(result, Err(ClientError::NoLiveHost)) {
        start_own_host(suite_root)?;
        // Same request id, so a resubmit is the same job.
        result = submit(&mut options);
    }
    result.map_err(|error| classify(&error))
}

fn emit(rendered: &str, target: Option<&Path>) -> Result<(), CliError> {
    match target {
        Some(out) => write_atomic(out, rendered.as_bytes()),
        None => {
            let mut stdout = std::io::stdout().lock();
            // A closed pipe is the reader's choice.
            let _ = stdout.write_all(rendered.as_bytes());
            let _ = stdout.flush();
            Ok(())
        }
    }
}

fn run_transcribe(args: &TranscribeArgs) -> Result<(), CliError> {
    let inputs = collect_inputs(args)?;
    let targets = plan_outputs(args, &inputs)?;
    let suite_root = rightkit_dictation_models::shared::store::paths::suite_root();
    if inputs.len() == 1 {
        let result = transcribe_one(&suite_root, &inputs[0], args.format)?;
        return emit(&render(&result, args.format)?, targets[0].as_deref());
    }

    let total = inputs.len();
    let to_stdout = args.out.is_none();
    let mut entries: Vec<serde_json::Value> = Vec::new();
    let mut first_failure: Option<CliError> = None;
    let mut failed = 0usize;
    for (index, (input, target)) in inputs.iter().zip(&targets).enumerate() {
        let _ = writeln!(
            std::io::stderr(),
            "{}: [{}/{}] {}",
            cli().message_prefix,
            index + 1,
            total,
            input.display()
        );
        let outcome = transcribe_one(&suite_root, input, args.format).and_then(|result| {
            check_word_timings(&result, args.format)?;
            if to_stdout {
                let mut value = json_value(&result);
                if let Some(object) = value.as_object_mut() {
                    object.insert("file".into(), input.display().to_string().into());
                }
                entries.push(value);
                Ok(())
            } else {
                emit(&render(&result, args.format)?, target.as_deref())
            }
        });
        if let Err(error) = outcome {
            if matches!(error, CliError::Cancelled) {
                return Err(error);
            }
            let _ = writeln!(
                std::io::stderr(),
                "{}: {}: {}",
                cli().message_prefix,
                input.display(),
                error.message()
            );
            if to_stdout {
                entries.push(serde_json::json!({
                    "file": input.display().to_string(),
                    "error": error.message(),
                }));
            }
            failed += 1;
            first_failure.get_or_insert(error);
        }
    }
    if to_stdout {
        let mut text = serde_json::to_string_pretty(&entries)
            .map_err(|error| CliError::Other(format!("encode json: {error}")))?;
        text.push('\n');
        emit(&text, None)?;
    }
    match first_failure {
        Some(error) => Err(error.with_message(format!("{failed} of {total} files failed"))),
        None => Ok(()),
    }
}

/// App closed: start this executable as a headless speech host. It serves Parakeet from the
/// derived models root, so no Parakeet install is exit 4 here, before anything is spawned.
fn start_own_host(suite_root: &Path) -> Result<(), CliError> {
    // The engine's roots, as `entry::run` installs them for a service host.
    crate::engine_paths::install();
    if crate::entry::resolve_speech_service_parakeet_dir().is_none() {
        return Err(CliError::NoModel(format!(
            "no speech model installed: open {} once to finish model setup",
            cli().product
        )));
    }
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|error| CliError::Other(format!("cannot locate this executable: {error}")))?;
    let _ = writeln!(
        std::io::stderr(),
        "{}: starting the speech host (first load can take minutes)",
        cli().message_prefix
    );
    // `HeardRightLauncher` cannot do this: `plan_host` answers HostMyself for HeardRight roles.
    start_installed_engine(
        suite_root,
        &exe,
        &EngineLaunch::heardright(),
        HOST_START_WAIT,
    )
    .map_err(|error| classify(&error))
}

fn check_out_dir(out: &Path) -> Result<(), CliError> {
    let parent = match out.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    if parent.is_dir() {
        Ok(())
    } else {
        Err(CliError::Usage(format!(
            "--out directory does not exist: {}",
            parent.display()
        )))
    }
}

/// Temp file in the destination directory, then rename: a reader never sees a partial file.
fn write_atomic(out: &Path, bytes: &[u8]) -> Result<(), CliError> {
    let fail = |error: std::io::Error| CliError::Other(format!("write {}: {error}", out.display()));
    let mut temp = out.as_os_str().to_owned();
    temp.push(format!(".{}.tmp", std::process::id()));
    let temp = PathBuf::from(temp);
    let written = std::fs::File::create(&temp).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    let result = written.and_then(|()| std::fs::rename(&temp, out));
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(fail(error));
    }
    Ok(())
}

/// Queue and run state on stderr, one line per change, so an agent can see why it is waiting.
fn progress_reporter() -> impl FnMut(&Progress) + Send + 'static {
    let mut last = String::new();
    move |progress| {
        let line = match progress {
            Progress::Queued {
                position, reason, ..
            } => match reason {
                QueueReason::DictationActive => {
                    format!("queued behind dictation (position {position})")
                }
                QueueReason::BehindJobs => {
                    format!("queued behind other jobs (position {position})")
                }
                QueueReason::LoadingModel => "waiting for the model to load".to_string(),
                QueueReason::WaitingForModelLease | QueueReason::Other(_) => {
                    format!("queued: {}", reason.as_str())
                }
            },
            Progress::Running { .. } => "transcribing".to_string(),
            Progress::Reconnecting { .. } | Progress::HandoffRetry { .. } => {
                "speech host changed; resubmitting the same job".to_string()
            }
            _ => return,
        };
        if line != last {
            let _ = writeln!(std::io::stderr(), "{}: {line}", cli().message_prefix);
            last = line;
        }
    }
}

/// The engine is a GUI-subsystem program on Windows (no console of its own), so a CLI run from a
/// terminal attaches to the parent's console and points any missing standard handle at it.
/// Redirected handles (pipes, files) are left alone. No-op on other platforms.
#[cfg(windows)]
fn attach_parent_console() {
    use std::os::windows::io::IntoRawHandle;

    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
        fn GetStdHandle(which: u32) -> isize;
        fn SetStdHandle(which: u32, handle: isize) -> i32;
    }
    // Fails harmlessly when the parent has no console (an agent's pipes, a service).
    // SAFETY: plain Win32 calls with no pointers; the handles set are leaked on purpose so they
    // live for the process.
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return;
        }
        for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let current = GetStdHandle(which);
            if current != 0 && current != -1 {
                continue;
            }
            if let Ok(console) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
                SetStdHandle(which, console.into_raw_handle() as isize);
            }
        }
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    fn transcribe(items: &[&str]) -> Result<TranscribeArgs, CliError> {
        match parse(&argv(items)) {
            Some(Ok(Command::Transcribe(args))) => Ok(args),
            Some(Err(error)) => Err(error),
            other => panic!("not a transcribe command: {other:?}"),
        }
    }

    #[test]
    fn one_file_parses_as_before() {
        let args = transcribe(&["transcribe", "a.wav"]).unwrap();
        assert_eq!(args.files, vec![PathBuf::from("a.wav")]);
        assert_eq!(args.list, None);
        assert_eq!(args.format, Format::Txt);
    }

    #[test]
    fn several_files_and_a_list_parse() {
        let args = transcribe(&[
            "transcribe",
            "a.wav",
            "b.wav",
            "--list",
            "more.txt",
            "--format=json",
            "--out",
            "dir",
        ])
        .unwrap();
        assert_eq!(
            args.files,
            vec![PathBuf::from("a.wav"), PathBuf::from("b.wav")]
        );
        assert_eq!(args.list, Some(PathBuf::from("more.txt")));
        assert_eq!(args.format, Format::Json);
        assert_eq!(args.out, Some(PathBuf::from("dir")));
    }

    #[test]
    fn a_list_alone_is_enough() {
        let args = transcribe(&["transcribe", "--list=all.txt"]).unwrap();
        assert!(args.files.is_empty());
        assert_eq!(args.list, Some(PathBuf::from("all.txt")));
    }

    #[test]
    fn no_input_is_a_usage_error() {
        assert!(matches!(
            transcribe(&["transcribe", "--format", "json"]),
            Err(CliError::Usage(_))
        ));
    }

    #[test]
    fn several_files_without_out_need_json() {
        let args = transcribe(&["transcribe", "a.wav", "b.wav"]).unwrap();
        let inputs = collect_inputs(&args).unwrap();
        assert!(matches!(
            plan_outputs(&args, &inputs),
            Err(CliError::Usage(_))
        ));
        let json = transcribe(&["transcribe", "a.wav", "b.wav", "--format", "json"]).unwrap();
        assert_eq!(plan_outputs(&json, &inputs).unwrap(), vec![None, None]);
    }

    #[test]
    fn clashing_output_names_are_refused() {
        let dir = std::env::temp_dir();
        let args = TranscribeArgs {
            files: vec![PathBuf::from("x/a.wav"), PathBuf::from("y/a.mp3")],
            list: None,
            format: Format::Srt,
            out: Some(dir),
        };
        let inputs = collect_inputs(&args).unwrap();
        assert!(matches!(
            plan_outputs(&args, &inputs),
            Err(CliError::Usage(_))
        ));
    }

    #[test]
    fn usage_errors_exit_two() {
        for parts in [
            &["transcribe"][..],
            &["transcribe", "--format"],
            &["transcribe", "a.opus", "--format", "mp3"],
            &["transcribe", "a.opus", "--format=docx"],
            &["transcribe", "a.opus", "--out"],
            &["transcribe", "a.opus", "--out", "x", "--out", "y"],
            &["transcribe", "a.opus", "--bogus"],
            &["transcribe", "a.opus", "--out="],
        ] {
            let Err(error) = transcribe(parts) else {
                panic!("{parts:?} parsed");
            };
            assert!(matches!(error, CliError::Usage(_)), "{parts:?}: {error:?}");
            assert_eq!(error.exit_code(), EXIT_USAGE);
        }
        // Two inputs parse; without --out or --format json they are refused before any work.
        let args = transcribe(&["transcribe", "a.opus", "b.opus"]).unwrap();
        let inputs = collect_inputs(&args).unwrap();
        let error = plan_outputs(&args, &inputs).unwrap_err();
        assert!(matches!(error, CliError::Usage(_)), "{error:?}");
        assert_eq!(error.exit_code(), EXIT_USAGE);
    }
}
