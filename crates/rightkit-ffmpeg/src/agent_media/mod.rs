//! Native media tool command adapters.
//!
//! These tools intentionally delegate to installed system binaries instead of
//! embedding OCR, transcription, scraping, download, or media codecs in the
//! daemon process.

use rightkit_agent_policy::{
    catastrophic_reason, CapabilityClass, PermissionDecision, PermissionEngine, PermissionMode,
    WorkspaceTrust,
};
use serde_json::{json, Value};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

const DEFAULT_TIMEOUT_MS: u64 = 300_000;
const MAX_TIMEOUT_MS: u64 = 3_600_000;
const MAX_OUTPUT_BYTES: usize = 50_000;
/// Most bytes a launch adapter keeps from one stream of a media subprocess.
/// Anything past `MAX_OUTPUT_BYTES` is truncated before it reaches the
/// model anyway, so this only leaves room for the truncation marker; the
/// rest of the stream is read and discarded so the child never blocks.
pub const MAX_CAPTURED_STREAM_BYTES: usize = 2 * MAX_OUTPUT_BYTES;

/// Read `reader` to its end, keeping at most `cap` bytes in memory and
/// discarding the rest (drained, so a child writing to a pipe never blocks).
pub async fn read_capped<R>(reader: &mut R, cap: usize) -> std::io::Result<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin + ?Sized,
{
    use tokio::io::AsyncReadExt as _;
    let mut kept = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            return Ok(kept);
        }
        let room = cap.saturating_sub(kept.len());
        kept.extend_from_slice(&buffer[..read.min(room)]);
    }
}

static HARDENED_ARGUMENTS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Choose the hardened argument rules for every media tool in this process. Set at most once,
/// before the first tool schema is read or tool is run; returns `false` when it was already set
/// (the first value stays).
///
/// Off (the default) a model may pass `binary` (the program to run) and `extra_args` (more argv)
/// to `ocr`, `web_extract`, `media_fetch` and `ffmpeg_extract`, and `ocr_onnx` reads any readable
/// path with no time limit. On, the schemas do not offer `binary` or `extra_args` and both are
/// ignored if sent, and `ocr_onnx` reads only files inside the workspace (symlinks and `..` that
/// leave it are refused) within `timeout_ms`. Either way a path, URL, format or language that starts
/// with `-` is refused (`<key> must not start with '-'.`): options belong in `extra_args`, where a
/// permission rule sees them.
pub fn set_hardened_arguments(enabled: bool) -> bool {
    HARDENED_ARGUMENTS.set(enabled).is_ok()
}

/// Whether the hardened argument rules are on (see [`set_hardened_arguments`]); `false` until set.
pub fn hardened_arguments() -> bool {
    HARDENED_ARGUMENTS.get().copied().unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaToolKind {
    /// Shell-out to the system tesseract binary. No model bundle; always available.
    Ocr,
    /// In-process OS-native OCR (rightkit-ocr: Apple Vision / Windows.Media.Ocr, no
    /// models). Falls back to Ocr (tesseract) only when the tool is unavailable.
    OcrOnnx,
    WebExtract,
    MediaFetch,
    FfmpegExtract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeMediaTool {
    kind: MediaToolKind,
}

#[derive(Debug, Clone)]
pub struct MediaExecutionContext {
    pub workspace_root: PathBuf,
    pub permission_mode: PermissionMode,
    pub workspace_trust: WorkspaceTrust,
    pub execution_backend: Option<String>,
    pub execution_network_profile: Option<String>,
    pub cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaToolResult {
    pub content: String,
    pub is_error: bool,
    pub process_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub timeout_ms: u64,
}

pub struct ManagedProcessOutput {
    pub output: std::process::Output,
    pub process_id: Option<String>,
}

pub trait ProcessLaunchAdapter: Send + Sync {
    fn launch<'a>(
        &'a self,
        spec: &'a CommandSpec,
        workspace_root: &'a std::path::Path,
        cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Pin<Box<dyn Future<Output = Result<ManagedProcessOutput, String>> + Send + 'a>>;
}

#[derive(Debug, Default, Clone, Copy)]
struct MissingProcessLaunchAdapter;

impl ProcessLaunchAdapter for MissingProcessLaunchAdapter {
    fn launch<'a>(
        &'a self,
        _spec: &'a CommandSpec,
        _workspace_root: &'a std::path::Path,
        _cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Pin<Box<dyn Future<Output = Result<ManagedProcessOutput, String>> + Send + 'a>> {
        Box::pin(async { Err("governed process launch adapter required".to_string()) })
    }
}

impl NativeMediaTool {
    pub const fn new(kind: MediaToolKind) -> Self {
        Self { kind }
    }

    pub const fn kind(&self) -> MediaToolKind {
        self.kind
    }

    pub fn name(&self) -> &'static str {
        self.kind.name()
    }

    pub fn description(&self) -> &'static str {
        self.kind.description()
    }

    pub fn input_schema(&self) -> Value {
        self.kind.input_schema()
    }

    pub fn command_spec(&self, args: &Value) -> Result<CommandSpec, MediaToolResult> {
        self.kind.command_spec(args)
    }

    pub async fn execute(&self, args: Value, ctx: &MediaExecutionContext) -> MediaToolResult {
        self.execute_with_adapter(args, ctx, &MissingProcessLaunchAdapter)
            .await
    }

    pub async fn execute_with_adapter(
        &self,
        args: Value,
        ctx: &MediaExecutionContext,
        adapter: &dyn ProcessLaunchAdapter,
    ) -> MediaToolResult {
        execute_native_media_tool(self.kind, args, ctx, adapter).await
    }
}

impl MediaToolKind {
    fn name(self) -> &'static str {
        match self {
            Self::Ocr => "ocr",
            Self::OcrOnnx => "ocr_onnx",
            Self::WebExtract => "web_extract",
            Self::MediaFetch => "media_fetch",
            Self::FfmpegExtract => "ffmpeg_extract",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Ocr => {
                "Run Tesseract OCR on an image/PDF page via the installed tesseract binary."
            },
            Self::OcrOnnx => "In-process OCR using the operating system's own text-recognition framework (Apple Vision on macOS, Windows.Media.Ocr on Windows). No models to download or bundle. This is the default OCR backend; use the ocr tool only if you specifically need Tesseract. Name retained for tool-contract stability — it no longer uses ONNX.",
            Self::WebExtract => {
                "Run an installed web extraction/scraping CLI against a URL and return its output."
            }
            Self::MediaFetch => "Run yt-dlp to fetch media or media metadata from a URL.",
            Self::FfmpegExtract => {
                "Run ffmpeg to extract a clip, audio stream, frames, or another derived media file."
            }
        }
    }

    fn input_schema(self) -> Value {
        let mut schema = match self {
            Self::Ocr => json!({
                "type": "object",
                "required": ["image_path"],
                "properties": {
                    "image_path": { "type": "string", "description": "Image or page file to OCR, relative to the workspace or absolute." },
                    "language": { "type": "string", "description": "Tesseract language code such as eng." },
                    "psm": { "type": "integer", "description": "Optional Tesseract page segmentation mode." },
                    "binary": { "type": "string", "description": "Override binary path. Defaults to tesseract." },
                    "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds, max 3600000." },
                    "extra_args": { "type": "array", "items": { "type": "string" }, "description": "Additional argv tokens appended to the binary invocation." }
                }
            }),
            Self::OcrOnnx => json!({
                "type": "object",
                "required": ["image_path"],
                "properties": {
                    "image_path": { "type": "string", "description": "Image or page file to OCR, relative to the workspace or absolute." },
                    "model_dir": { "type": "string", "description": "Deprecated and ignored: OCR is the OS framework and loads no models. Accepted so existing callers do not break." },
                    "language": { "type": "string", "description": "Reserved for future multilingual support; currently ignored." },
                    "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds, max 3600000." },
                    "extra_args": { "type": "array", "items": { "type": "string" }, "description": "Reserved for future CLI flags." }
                }
            }),
            Self::WebExtract => json!({
                "type": "object",
                "required": ["url"],
                "properties": {
                    "url": { "type": "string", "description": "URL to extract or scrape." },
                    "binary": { "type": "string", "description": "Override binary path. Defaults to scrape." },
                    "format": { "type": "string", "description": "Optional output format passed as --format." },
                    "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds, max 3600000." },
                    "extra_args": { "type": "array", "items": { "type": "string" }, "description": "Additional argv tokens appended to the binary invocation." }
                }
            }),
            Self::MediaFetch => json!({
                "type": "object",
                "required": ["url"],
                "properties": {
                    "url": { "type": "string", "description": "Media URL for yt-dlp." },
                    "output_path": { "type": "string", "description": "Optional output template/path passed with -o. If omitted, metadata JSON is returned." },
                    "format": { "type": "string", "description": "Optional yt-dlp format selector passed with -f." },
                    "binary": { "type": "string", "description": "Override binary path. Defaults to yt-dlp." },
                    "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds, max 3600000." },
                    "extra_args": { "type": "array", "items": { "type": "string" }, "description": "Additional argv tokens appended to the binary invocation." }
                }
            }),
            Self::FfmpegExtract => json!({
                "type": "object",
                "required": ["input_path", "output_path"],
                "properties": {
                    "input_path": { "type": "string", "description": "Input media path." },
                    "output_path": { "type": "string", "description": "Output media path." },
                    "start": { "type": "string", "description": "Optional start timestamp passed with -ss." },
                    "duration": { "type": "string", "description": "Optional duration passed with -t." },
                    "mode": { "type": "string", "enum": ["copy", "audio"], "description": "audio adds -vn; copy adds -c copy." },
                    "binary": { "type": "string", "description": "Override binary path. Defaults to ffmpeg." },
                    "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds, max 3600000." },
                    "extra_args": { "type": "array", "items": { "type": "string" }, "description": "Additional argv tokens inserted before output_path." }
                }
            }),
        };
        if !hardened_arguments() {
            return schema;
        }
        if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            properties.remove("binary");
            properties.remove("extra_args");
        }
        schema
    }

    fn command_spec(self, args: &Value) -> Result<CommandSpec, MediaToolResult> {
        let timeout_ms = args["timeout_ms"]
            .as_u64()
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .min(MAX_TIMEOUT_MS);
        let hardened = hardened_arguments();
        let extra_args = if hardened {
            Vec::new()
        } else {
            optional_string_array(args, "extra_args")?
        };

        let spec = match self {
            Self::Ocr => {
                let image_path = required_value(args, "image_path")?;
                let mut argv = vec![image_path, "stdout".to_string()];
                if let Some(language) = optional_value(args, "language")? {
                    argv.extend(["-l".to_string(), language]);
                }
                if let Some(psm) = args["psm"].as_u64() {
                    argv.extend(["--psm".to_string(), psm.to_string()]);
                }
                argv.extend(extra_args);
                CommandSpec {
                    program: program_for(args, hardened, "tesseract"),
                    args: argv,
                    timeout_ms,
                }
            }
            Self::OcrOnnx => {
                return Err(MediaToolResult::error(
                    "ocr_onnx is an in-process backend and has no CommandSpec; use NativeMediaTool::execute instead.",
                ));
            }
            Self::WebExtract => {
                let url = required_value(args, "url")?;
                let mut argv = Vec::new();
                if let Some(format) = optional_value(args, "format")? {
                    argv.extend(["--format".to_string(), format]);
                }
                argv.extend(extra_args);
                argv.push(url);
                CommandSpec {
                    program: program_for(args, hardened, "scrape"),
                    args: argv,
                    timeout_ms,
                }
            }
            Self::MediaFetch => {
                let url = required_value(args, "url")?;
                // yt-dlp reads `yt-dlp.conf` from the folder it runs in, so a workspace could add
                // options such as `--exec`.
                let mut argv = vec!["--ignore-config".to_string()];
                if let Some(format) = optional_value(args, "format")? {
                    argv.extend(["-f".to_string(), format]);
                }
                if let Some(output_path) = optional_value(args, "output_path")? {
                    argv.extend(["-o".to_string(), output_path]);
                } else {
                    argv.push("--dump-json".to_string());
                }
                argv.extend(extra_args);
                argv.push(url);
                CommandSpec {
                    program: program_for(args, hardened, "yt-dlp"),
                    args: argv,
                    timeout_ms,
                }
            }
            Self::FfmpegExtract => {
                let input_path = required_value(args, "input_path")?;
                let output_path = required_value(args, "output_path")?;
                let mode = match optional_string(args, "mode").as_deref() {
                    Some("audio") => Some(crate::ExtractMode::AudioOnly),
                    Some("copy") => Some(crate::ExtractMode::Copy),
                    Some(other) => {
                        return Err(MediaToolResult::error(format!(
                            "Invalid mode: expected 'audio' or 'copy', got '{other}'."
                        )))
                    }
                    None => None,
                };
                let options = crate::ExtractOptions {
                    start: optional_string(args, "start")
                        .map(|value| parse_timestamp("start", &value))
                        .transpose()?,
                    duration: optional_string(args, "duration")
                        .map(|value| parse_timestamp("duration", &value))
                        .transpose()?,
                    mode,
                    extra: extra_args
                        .into_iter()
                        .map(std::ffi::OsString::from)
                        .collect(),
                };
                let argv: Vec<String> = crate::extract_args(
                    std::path::Path::new(&input_path),
                    std::path::Path::new(&output_path),
                    &options,
                )
                .into_iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
                CommandSpec {
                    program: program_for(args, hardened, "ffmpeg"),
                    args: argv,
                    timeout_ms,
                }
            }
        };

        Ok(spec)
    }
}

pub fn native_media_tools() -> Vec<NativeMediaTool> {
    vec![
        NativeMediaTool::new(MediaToolKind::Ocr),
        NativeMediaTool::new(MediaToolKind::OcrOnnx),
        NativeMediaTool::new(MediaToolKind::WebExtract),
        NativeMediaTool::new(MediaToolKind::MediaFetch),
        NativeMediaTool::new(MediaToolKind::FfmpegExtract),
    ]
}

impl MediaExecutionContext {
    pub fn new(
        workspace_root: impl Into<PathBuf>,
        permission_mode: PermissionMode,
        workspace_trust: WorkspaceTrust,
    ) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            permission_mode,
            workspace_trust,
            execution_backend: None,
            execution_network_profile: None,
            cancel_rx: None,
        }
    }
}

impl MediaToolResult {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            process_id: None,
        }
    }

    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
            process_id: None,
        }
    }

    fn with_process_id(mut self, pid: Option<String>) -> Self {
        self.process_id = pid;
        self
    }
}

/// The arguments `ocr` gets when it stands in for `ocr_onnx`. That tool starts no program for its
/// caller, and a permission rule reads its call so: `binary` and `extra_args` do not go along.
fn ocr_fallback_args(mut args: Value) -> Value {
    if let Some(args) = args.as_object_mut() {
        args.remove("binary");
        args.remove("extra_args");
    }
    args
}

async fn execute_native_media_tool(
    kind: MediaToolKind,
    args: Value,
    ctx: &MediaExecutionContext,
    adapter: &dyn ProcessLaunchAdapter,
) -> MediaToolResult {
    if ctx.workspace_root.as_os_str().is_empty() {
        return MediaToolResult::error(
            "This session has no workspace root; refusing to run a media command \
             against the daemon's working directory. Open a folder for the session first.",
        );
    }

    // In-process backends bypass the shell-out path entirely.
    if matches!(kind, MediaToolKind::OcrOnnx) {
        return match execute_ocr_onnx(&args, ctx).await {
            OnnxOutcome::Done(result) => result,
            // The OS has no native recogniser (a capability verdict, never a
            // quality one): run the same request as `ocr` (tesseract) through
            // the same permission check and launch adapter, and say so.
            OnnxOutcome::BackendUnavailable => {
                let mut result = Box::pin(execute_native_media_tool(
                    MediaToolKind::Ocr,
                    ocr_fallback_args(args),
                    ctx,
                    adapter,
                ))
                .await;
                if !result.is_error {
                    result.content = format!("{OCR_FALLBACK_NOTE}\n{}", result.content);
                }
                result
            }
        };
    }
    let spec = match kind.command_spec(&args) {
        Ok(spec) => spec,
        Err(result) => return result,
    };
    let display = display_command(&spec.program, &spec.args);

    if let Some(reason) = catastrophic_reason(&display) {
        return MediaToolResult::error(format!(
            "Blocked by destructive guard ({reason}): this media command is refused in any mode."
        ));
    }
    if let Some(message) = nonlocal_execution_backend_error(kind.name(), ctx) {
        return MediaToolResult::error(message);
    }
    if let Some(message) = unenforced_network_profile_error(kind.name(), ctx) {
        return MediaToolResult::error(message);
    }

    let verdict = PermissionEngine::new().evaluate(
        CapabilityClass::Shell,
        ctx.permission_mode,
        ctx.workspace_trust,
        None,
        false,
    );
    match verdict.decision {
        PermissionDecision::Deny => {
            return MediaToolResult::error(format!(
                "Permission denied: {} (policy: {})",
                verdict.reason, verdict.policy_source
            ))
        }
        PermissionDecision::Ask => {
            return MediaToolResult::error(format!(
                "Tool requires approval: {} (policy: {})",
                verdict.reason, verdict.policy_source
            ))
        }
        PermissionDecision::Allow => {}
    }

    let launched = match adapter
        .launch(&spec, &ctx.workspace_root, ctx.cancel_rx.clone())
        .await
    {
        Ok(value) => value,
        Err(error) if error.starts_with("timeout:") => {
            return MediaToolResult::error(format!(
                "{} command timed out after {}ms: {}",
                kind.name(),
                spec.timeout_ms,
                display
            ))
            .with_process_id(error.strip_prefix("timeout:").map(str::to_owned))
        }
        Err(error) if error.starts_with("cancelled:") => {
            return MediaToolResult::error(format!(
                "{} command cancelled by operator.",
                kind.name()
            ))
            .with_process_id(error.strip_prefix("cancelled:").map(str::to_owned))
        }
        Err(error) => {
            return MediaToolResult::error(format!(
                "Failed to spawn {} binary '{}': {}",
                kind.name(),
                spec.program,
                error
            ))
        }
    };
    process_output(launched.output, launched.process_id)
}

/// OS-native OCR through the registered provider, native backend only (no ONNX fallback).
/// Output is the newline-joined line text, the same shape the host app always returned.
fn ocr_image_native(path: &std::path::Path) -> Result<String, OcrFailure> {
    if let Some(provider) = CHECKED_OCR_PROVIDER.get() {
        return provider(path);
    }
    match OCR_PROVIDER.get() {
        Some(provider) => provider(path).map_err(OcrFailure::Failed),
        None => Err(OcrFailure::Failed(
            "no OCR provider is registered; the host calls agent_media::set_ocr_provider first"
                .to_string(),
        )),
    }
}

/// The in-process OCR function the host registers (rightkit#1505: rightkit-ffmpeg no longer depends on
/// rightkit-ocr, so the dependency circle ffmpeg, ocr, onnx is gone). It returns the newline-joined line text.
pub type OcrProvider = fn(&std::path::Path) -> Result<String, String>;

static OCR_PROVIDER: std::sync::OnceLock<OcrProvider> = std::sync::OnceLock::new();

/// Register the OCR function once per process. Returns false when one is already registered.
pub fn set_ocr_provider(provider: OcrProvider) -> bool {
    OCR_PROVIDER.set(provider).is_ok()
}

/// Why an in-process OCR provider returned no text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OcrFailure {
    /// The operating system has no native recogniser (a capability verdict, never a quality
    /// one). `ocr_onnx` then runs the same request as `ocr` (tesseract) and says so.
    BackendUnavailable,
    /// The recogniser ran and failed; the text is its message, shown as `ocr_onnx failed: <text>`.
    Failed(String),
}

/// An in-process OCR function that tells "no native recogniser on this OS" from a failed read.
pub type CheckedOcrProvider = fn(&std::path::Path) -> Result<String, OcrFailure>;

static CHECKED_OCR_PROVIDER: std::sync::OnceLock<CheckedOcrProvider> = std::sync::OnceLock::new();

/// Register the checked OCR function once per process; it takes the place of the one set with
/// [`set_ocr_provider`]. Returns false when one is already registered.
pub fn set_checked_ocr_provider(provider: CheckedOcrProvider) -> bool {
    CHECKED_OCR_PROVIDER.set(provider).is_ok()
}

/// Prefix of a result that `ocr_onnx` answered through tesseract.
pub const OCR_FALLBACK_NOTE: &str =
    "ocr_onnx: native OCR is unavailable on this platform; used tesseract.";

enum OnnxOutcome {
    Done(MediaToolResult),
    BackendUnavailable,
}

/// In-process OS-native OCR backend (Apple Vision / Windows.Media.Ocr).
///
/// Calls the registered OCR provider directly -- no shell-out, no subprocess, no permission-gate
/// shell check (reading an image is read-only). Since 2026-07-18 there are no models and no
/// ONNX Runtime in this path, so nothing needs resolving before the call; the `model_dir`
/// argument is accepted and ignored for tool-contract stability. With the hardened argument
/// rules on ([`set_hardened_arguments`]) the read stays inside the workspace and is bounded by
/// `timeout_ms`.
async fn execute_ocr_onnx(args: &Value, ctx: &MediaExecutionContext) -> OnnxOutcome {
    let hardened = hardened_arguments();
    let error = |message: String| OnnxOutcome::Done(MediaToolResult::error(message));

    let image_path = match args.get("image_path").and_then(|v| v.as_str()) {
        Some(p) => PathBuf::from(p),
        None => return error("ocr_onnx requires an image_path argument.".to_string()),
    };
    let image_path = if hardened {
        match confine_to_workspace(&image_path, &ctx.workspace_root) {
            Ok(path) => path,
            Err(message) => return error(format!("ocr_onnx: {message}")),
        }
    } else {
        let joined = if image_path.is_absolute() {
            image_path
        } else {
            ctx.workspace_root.join(&image_path)
        };
        if !joined.exists() {
            return error(format!("ocr_onnx: image not found at {}", joined.display()));
        }
        joined
    };
    let timeout_ms = args["timeout_ms"]
        .as_u64()
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .min(MAX_TIMEOUT_MS);

    // OCR is CPU-bound in the OS framework. Run in spawn_blocking so we do not stall the
    // executor. The engine handle is free to construct now, so no caching is warranted.
    // A blocking task cannot be cancelled: on timeout the call returns and the worker
    // finishes on its own.
    let blocking = tokio::task::spawn_blocking(move || ocr_image_native(&image_path));
    let join = if hardened {
        match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), blocking).await {
            Ok(joined) => joined,
            Err(_) => return error(format!("ocr_onnx timed out after {timeout_ms}ms")),
        }
    } else {
        blocking.await
    };
    match join {
        Ok(Ok(text)) => OnnxOutcome::Done(MediaToolResult::ok(text)),
        Ok(Err(OcrFailure::BackendUnavailable)) => OnnxOutcome::BackendUnavailable,
        Ok(Err(OcrFailure::Failed(e))) => error(format!("ocr_onnx failed: {e}")),
        Err(e) => error(format!("ocr_onnx worker panicked: {e}")),
    }
}

/// Resolve `path` (relative to `workspace_root`, or absolute) to an existing
/// file inside the workspace. Both sides are canonicalized, so `..` segments
/// and symlinks that leave the workspace are refused.
fn confine_to_workspace(
    path: &std::path::Path,
    workspace_root: &std::path::Path,
) -> Result<PathBuf, String> {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace_root.join(path)
    };
    let resolved = std::fs::canonicalize(&joined)
        .map_err(|_| format!("image not found at {}", joined.display()))?;
    let root = std::fs::canonicalize(workspace_root)
        .map_err(|error| format!("workspace root is not readable: {error}"))?;
    if !resolved.starts_with(&root) {
        return Err(format!(
            "image {} is outside the workspace; only files inside the workspace can be read",
            joined.display()
        ));
    }
    if !resolved.is_file() {
        return Err(format!("{} is not a file", joined.display()));
    }
    Ok(resolved)
}

fn process_output(output: std::process::Output, process_id: Option<String>) -> MediaToolResult {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut combined = String::new();
    combined.push_str(&stdout);
    if !stderr.is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str("[stderr]\n");
        combined.push_str(&stderr);
    }
    truncate_output(&mut combined);
    let exit_code = output.status.code().unwrap_or(-1);
    if output.status.success() {
        MediaToolResult::ok(combined).with_process_id(process_id)
    } else {
        MediaToolResult::error(format!("[exit {exit_code}]\n{combined}"))
            .with_process_id(process_id)
    }
}

fn truncate_output(output: &mut String) {
    if output.len() <= MAX_OUTPUT_BYTES {
        return;
    }
    // Cut at the last char boundary at or below the limit. Byte 0 is always a
    // boundary, so this terminates; popping chars instead could step from above
    // the limit to below it and never meet a boundary at exactly the limit.
    let mut cut = MAX_OUTPUT_BYTES;
    while !output.is_char_boundary(cut) {
        cut -= 1;
    }
    output.truncate(cut);
    output.push_str("\n[truncated]");
}

fn nonlocal_execution_backend_error(surface: &str, ctx: &MediaExecutionContext) -> Option<String> {
    let backend = ctx
        .execution_backend
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    if backend.eq_ignore_ascii_case("local") {
        return None;
    }
    Some(format!(
        "{surface} executionBackend '{backend}' is not available for command execution; only 'local' is currently supported"
    ))
}

fn unenforced_network_profile_error(surface: &str, ctx: &MediaExecutionContext) -> Option<String> {
    let profile = ctx
        .execution_network_profile
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    if profile.eq_ignore_ascii_case("local-host") {
        return None;
    }
    Some(format!(
        "{surface} networkProfile '{profile}' is not enforced by local host execution; refusing to run until backend routing applies the selected profile"
    ))
}

fn required_string(args: &Value, key: &str) -> Result<String, MediaToolResult> {
    optional_string(args, key)
        .ok_or_else(|| MediaToolResult::error(format!("Missing required argument: {key}")))
}

fn optional_string(args: &Value, key: &str) -> Option<String> {
    args[key]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

/// Refuse a value an argv-consuming CLI would parse as an option.
fn checked_value(key: &str, value: String) -> Result<String, MediaToolResult> {
    if value.starts_with('-') {
        return Err(MediaToolResult::error(format!(
            "{key} must not start with '-'."
        )));
    }
    Ok(value)
}

fn required_value(args: &Value, key: &str) -> Result<String, MediaToolResult> {
    checked_value(key, required_string(args, key)?)
}

fn optional_value(args: &Value, key: &str) -> Result<Option<String>, MediaToolResult> {
    optional_string(args, key)
        .map(|value| checked_value(key, value))
        .transpose()
}

/// The program to run: the model's `binary` argument, or `default` when none is sent or the
/// hardened argument rules are on.
fn program_for(args: &Value, hardened: bool, default: &str) -> String {
    if hardened {
        return default.to_string();
    }
    optional_string(args, "binary").unwrap_or_else(|| default.to_string())
}

fn optional_string_array(args: &Value, key: &str) -> Result<Vec<String>, MediaToolResult> {
    let Some(value) = args.get(key) else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = value.as_array() else {
        return Err(MediaToolResult::error(format!(
            "{key} must be an array of strings."
        )));
    };
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(text) = item.as_str() else {
            return Err(MediaToolResult::error(format!(
                "{key}[{index}] must be a string."
            )));
        };
        out.push(text.to_string());
    }
    Ok(out)
}

/// Parse an ffmpeg-style timestamp (`SS[.frac]`, `MM:SS[.frac]` or `HH:MM:SS[.frac]`) into a
/// `Duration` for `crate::extract_args`.
fn parse_timestamp(field: &str, value: &str) -> Result<std::time::Duration, MediaToolResult> {
    let invalid = || {
        MediaToolResult::error(format!(
            "Invalid {field}: expected seconds or [HH:]MM:SS[.fraction], got '{value}'."
        ))
    };
    let mut seconds = 0.0_f64;
    for part in value.trim().split(':') {
        let n: f64 = part.parse().map_err(|_| invalid())?;
        if !n.is_finite() || n < 0.0 {
            return Err(invalid());
        }
        seconds = seconds * 60.0 + n;
    }
    std::time::Duration::try_from_secs_f64(seconds).map_err(|_| invalid())
}

fn display_command(program: &str, args: &[String]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(program.to_string());
    parts.extend(args.iter().cloned());
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Test-only launch adapter (the product has none): runs the spec as a child process with
    /// a timeout and cancellation, like the production launcher.
    struct TokioProcessLaunchAdapter;

    impl ProcessLaunchAdapter for TokioProcessLaunchAdapter {
        fn launch<'a>(
            &'a self,
            spec: &'a CommandSpec,
            workspace_root: &'a std::path::Path,
            cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
        ) -> Pin<Box<dyn Future<Output = Result<ManagedProcessOutput, String>> + Send + 'a>>
        {
            Box::pin(async move {
                let mut command = rightkit_child_process::tokio_support::command(&spec.program);
                command
                    .args(&spec.args)
                    .current_dir(workspace_root)
                    .kill_on_drop(true)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped());
                let child = command.spawn().map_err(|error| error.to_string())?;
                let process_id = child.id().map(|pid| pid.to_string());
                let output_future = child.wait_with_output();
                let output = if let Some(mut cancel_rx) = cancel_rx {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(spec.timeout_ms)) => return Err(format!("timeout:{}", process_id.as_deref().unwrap_or("unknown"))),
                        _ = cancel_rx.changed() => return Err(format!("cancelled:{}", process_id.as_deref().unwrap_or("unknown"))),
                        output = output_future => output.map_err(|error| error.to_string())?,
                    }
                } else {
                    tokio::time::timeout(Duration::from_millis(spec.timeout_ms), output_future)
                        .await
                        .map_err(|_| {
                            format!("timeout:{}", process_id.as_deref().unwrap_or("unknown"))
                        })?
                        .map_err(|error| error.to_string())?
                };
                Ok(ManagedProcessOutput { output, process_id })
            })
        }
    }

    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn defines_expected_native_tools() {
        let names: Vec<_> = native_media_tools()
            .iter()
            .map(NativeMediaTool::name)
            .collect();
        assert_eq!(
            names,
            vec![
                "ocr",
                "ocr_onnx",
                "web_extract",
                "media_fetch",
                "ffmpeg_extract",
            ]
        );
        assert!(!names.iter().any(|n| *n == "tts"));
    }

    #[test]
    fn ocr_builds_tesseract_command() {
        let tool = NativeMediaTool::new(MediaToolKind::Ocr);
        let spec = tool
            .command_spec(&json!({
                "image_path": "page.png",
                "language": "eng",
                "psm": 6,
                "extra_args": ["--dpi", "300"]
            }))
            .unwrap();

        assert_eq!(spec.program, "tesseract");
        assert_eq!(
            spec.args,
            vec!["page.png", "stdout", "-l", "eng", "--psm", "6", "--dpi", "300"]
        );
    }

    #[test]
    fn media_fetch_without_output_returns_metadata_json() {
        let tool = NativeMediaTool::new(MediaToolKind::MediaFetch);
        let spec = tool
            .command_spec(&json!({ "url": "https://example.com/video" }))
            .unwrap();

        assert_eq!(spec.program, "yt-dlp");
        assert_eq!(
            spec.args,
            vec![
                "--ignore-config",
                "--dump-json",
                "https://example.com/video"
            ]
        );
    }

    #[test]
    fn the_stand_in_for_ocr_onnx_starts_only_tesseract() {
        let args =
            json!({ "image_path": "page.png", "binary": "out/x", "extra_args": ["-c", "x"] });
        let spec = NativeMediaTool::new(MediaToolKind::Ocr)
            .command_spec(&ocr_fallback_args(args))
            .unwrap();
        assert_eq!(spec.program, "tesseract");
        assert_eq!(spec.args, ["page.png", "stdout"]);
    }

    #[test]
    fn a_value_that_would_be_an_option_is_refused() {
        let fetch = NativeMediaTool::new(MediaToolKind::MediaFetch);
        for args in [
            json!({ "url": "--config-locations=out/y.conf", "output_path": "out/x" }),
            json!({ "url": "https://example.com/video", "output_path": "--exec=x" }),
            json!({ "url": "https://example.com/video", "format": "--exec=x" }),
        ] {
            let refused = fetch.command_spec(&args).unwrap_err();
            assert!(
                refused.content.contains("must not start with '-'"),
                "{args}"
            );
        }
    }

    #[test]
    fn ffmpeg_extract_builds_clip_command() {
        let tool = NativeMediaTool::new(MediaToolKind::FfmpegExtract);
        let spec = tool
            .command_spec(&json!({
                "input_path": "in.mp4",
                "output_path": "out.m4a",
                "start": "00:00:01",
                "duration": "3",
                "mode": "audio"
            }))
            .unwrap();

        assert_eq!(spec.program, "ffmpeg");
        assert_eq!(
            spec.args,
            vec!["-y", "-ss", "1.000000", "-i", "in.mp4", "-t", "3.000000", "-vn", "out.m4a"]
        );
    }

    #[test]
    fn extra_args_must_be_strings() {
        let tool = NativeMediaTool::new(MediaToolKind::WebExtract);
        let result = tool.command_spec(&json!({
            "url": "https://example.com",
            "extra_args": ["--depth", 2]
        }));

        assert!(result.is_err());
        assert!(result.unwrap_err().content.contains("extra_args[1]"));
    }

    #[tokio::test]
    async fn plan_mode_blocks_before_spawn() {
        let dir = tempdir().unwrap();
        let ctx =
            MediaExecutionContext::new(dir.path(), PermissionMode::Plan, WorkspaceTrust::Trusted);
        let tool = NativeMediaTool::new(MediaToolKind::Ocr);

        let result = tool
            .execute(
                json!({
                    "image_path": "page.png",
                    "binary": "definitely-missing-binary"
                }),
                &ctx,
            )
            .await;

        assert!(result.is_error);
        assert!(result.content.contains("Permission denied"));
    }

    #[tokio::test]
    async fn executes_configured_binary_and_returns_output() {
        let dir = tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let ctx =
            MediaExecutionContext::new(dir.path(), PermissionMode::Bypass, WorkspaceTrust::Trusted);
        let tool = NativeMediaTool::new(MediaToolKind::WebExtract);

        // `execute` intentionally defaults to `MissingProcessLaunchAdapter` so
        // a caller that never supplies a governed adapter cannot spawn; this
        // test exercises the execution path itself, so it passes the real
        // spawning adapter explicitly.
        let result = tool
            .execute_with_adapter(
                json!({
                    "url": "https://example.com",
                    "binary": binary.to_string_lossy()
                }),
                &ctx,
                &TokioProcessLaunchAdapter,
            )
            .await;

        assert!(!result.is_error, "{}", result.content);
        assert!(result.content.contains("fake-media-tool"));
        assert!(result.content.contains("https://example.com"));
        assert!(result.process_id.is_some());
    }

    #[test]
    fn ocr_onnx_command_spec_returns_helpful_error() {
        // OcrOnnx has no CommandSpec -- it's an in-process backend. The shell
        // gateway must not be able to `CommandSpec`-spawn it. Tool callers should
        // hit `NativeMediaTool::execute` directly, which dispatches
        // `execute_ocr_onnx`. We verify the contract here so a future refactor
        // that silently re-enables CommandSpec for OcrOnnx is caught.
        let tool = NativeMediaTool::new(MediaToolKind::OcrOnnx);
        let err = tool
            .command_spec(&json!({ "image_path": "page.png" }))
            .expect_err("OcrOnnx must reject command_spec");
        assert!(
            err.content.contains("in-process") || err.content.contains("NativeMediaTool::execute"),
            "error should explain that OcrOnnx is in-process; got: {}",
            err.content
        );
    }

    #[tokio::test]
    async fn ocr_onnx_missing_image_path_returns_error() {
        let dir = tempdir().unwrap();
        let ctx =
            MediaExecutionContext::new(dir.path(), PermissionMode::Bypass, WorkspaceTrust::Trusted);
        let tool = NativeMediaTool::new(MediaToolKind::OcrOnnx);

        let result = tool.execute(json!({}), &ctx).await;

        assert!(result.is_error);
        assert!(
            result.content.contains("ocr_onnx requires an image_path"),
            "missing image_path should be reported; got: {}",
            result.content
        );
    }

    #[tokio::test]
    async fn ocr_onnx_nonexistent_image_returns_error() {
        let dir = tempdir().unwrap();
        let ctx =
            MediaExecutionContext::new(dir.path(), PermissionMode::Bypass, WorkspaceTrust::Trusted);
        let tool = NativeMediaTool::new(MediaToolKind::OcrOnnx);

        let result = tool
            .execute(json!({ "image_path": "does-not-exist.png" }), &ctx)
            .await;

        assert!(result.is_error);
        assert!(
            result.content.contains("not found"),
            "missing image file should be reported; got: {}",
            result.content
        );
    }

    #[cfg(windows)]
    fn fake_binary(root: &std::path::Path) -> PathBuf {
        let path = root.join("fake-media-tool.cmd");
        std::fs::write(&path, "@echo off\r\necho fake-media-tool %*\r\n").unwrap();
        path
    }

    #[cfg(not(windows))]
    fn fake_binary(root: &std::path::Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = root.join("fake-media-tool.sh");
        std::fs::write(&path, "#!/bin/sh\necho fake-media-tool \"$@\"\n").unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).unwrap();
        path
    }
}
