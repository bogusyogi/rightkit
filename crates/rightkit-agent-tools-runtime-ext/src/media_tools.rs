//! `media_tools` — registers the `host_media` crate's native media
//! tools (OCR / web-extract / media-fetch / ffmpeg-extract)
//! as first-class agent tools in the
//! `ToolRegistry`.
//!
//! WS-7, FEATURE-MATRIX `media / HR-SR tool coverage`. The
//! `host_media` crate already builds the `NativeMediaTool`
//! command-spec adapters (ffmpeg / tesseract / whisper / yt-dlp / scrape)
//! in `engine/crates/media/src/lib.rs`. This module is the bridge to the
//! registry's own [`Tool`] trait; the factories in
//! `registry/registry_impl.rs` (`builtin_tool_factories`, CQ-16) register
//! each media tool individually. The actual
//! subprocess execution — `CommandSpec` -> spawn -> capture stdout /
//! stderr / exit code — lives in `rightkit_ffmpeg::agent_media::execute_native_media_tool`
//! and is invoked through `NativeMediaTool::execute`.
//!
//! Permission gating is deliberately separate from arbitrary shell execution:
//! every media tool reports `CapabilityClass::Media`, allowing roles to use
//! OCR/transcription/extraction without receiving `shell` authority.
//! Media tools are filterable through `--allowed-tools` /
//! `--disallowed-tools` / `--toolset` like every other tool — no
//! special-casing.

use crate::context::ToolContext;
use crate::shell::NativeCommandSandboxAdapter;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_ffmpeg::agent_media::OcrFailure;
use rightkit_sandbox::execution::{
    CommandLaunchSpec, ProcessLaunchAdapter as _, ProcessLaunchContext,
};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

struct GovernedMediaProcessLaunchAdapter {
    network_required: bool,
    /// The address of the guarded proxy that a tool with a URL sends all its requests through.
    proxy: Option<String>,
}

/// The arguments and variables that send a URL tool's requests through `proxy`. yt-dlp is told on its command line, which
/// nothing overrides; `scrape` has no such option we know of, so it gets the variables HTTP libraries read.
fn through_proxy(
    program: &str,
    args: &[String],
    proxy: Option<&str>,
) -> (Vec<String>, Vec<(String, String)>) {
    let Some(proxy) = proxy else {
        return (args.to_vec(), Vec::new());
    };
    let name = std::path::Path::new(program)
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let mut argv = Vec::with_capacity(args.len() + 2);
    if name.eq_ignore_ascii_case("yt-dlp") {
        argv.extend(["--proxy".to_string(), proxy.to_string()]);
    }
    argv.extend_from_slice(args);
    let mut env = Vec::new();
    for name in ["http_proxy", "https_proxy", "all_proxy"] {
        env.push((name.to_string(), proxy.to_string()));
        env.push((name.to_ascii_uppercase(), proxy.to_string()));
    }
    // Nothing is reached around the proxy.
    env.push(("no_proxy".to_string(), String::new()));
    env.push(("NO_PROXY".to_string(), String::new()));
    (argv, env)
}

impl rightkit_ffmpeg::agent_media::ProcessLaunchAdapter for GovernedMediaProcessLaunchAdapter {
    fn launch<'a>(
        &'a self,
        spec: &'a rightkit_ffmpeg::agent_media::CommandSpec,
        workspace_root: &'a std::path::Path,
        cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<rightkit_ffmpeg::agent_media::ManagedProcessOutput, String>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let launcher = NativeCommandSandboxAdapter;
            let (argv, env) = through_proxy(&spec.program, &spec.args, self.proxy.as_deref());
            let mut child = launcher
                .spawn(CommandLaunchSpec {
                    program: spec.program.clone(),
                    argv,
                    cwd: workspace_root.to_string_lossy().into_owned(),
                    context: ProcessLaunchContext {
                        workspace_root: workspace_root.to_string_lossy().into_owned(),
                        sandbox_profile: Some("media".to_string()),
                        sandbox_required: true,
                        network_required: self.network_required,
                    },
                    env,
                })
                .await
                .map_err(|error| error.to_string())?;
            let process_id = child.pid().map(|pid| pid.to_string());
            let stdout = child.take_stdout();
            let stderr = child.take_stderr();
            // Bounded capture: output past the cap is drained and dropped, so a
            // process streaming gigabytes cannot exhaust the daemon's memory.
            let (stdout_task, stdout_kept) = spawn_capped_reader(stdout);
            let (stderr_task, stderr_kept) = spawn_capped_reader(stderr);
            let wait = async {
                if let Some(mut cancel_rx) = cancel_rx {
                    tokio::select! {
                        status = child.wait() => status.map_err(|error| error.to_string()),
                        _ = tokio::time::sleep(Duration::from_millis(spec.timeout_ms)) => Err("timeout".to_string()),
                        _ = cancel_rx.changed() => Err("cancelled".to_string()),
                    }
                } else {
                    tokio::time::timeout(Duration::from_millis(spec.timeout_ms), child.wait())
                        .await
                        .map_err(|_| "timeout".to_string())?
                        .map_err(|error| error.to_string())
                }
            }
            .await;
            let status = match wait {
                Ok(status) => status,
                Err(reason) => {
                    let _ = child.cancel().await;
                    // Reap before releasing command ACLs/workspace ownership.
                    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                    stdout_task.abort();
                    stderr_task.abort();
                    return Err(format!(
                        "{reason}:{}",
                        process_id.as_deref().unwrap_or("unknown")
                    ));
                }
            };
            // The child has exited, but a background grandchild can still hold its pipes open,
            // and then EOF never comes. The readers get a short grace, then the call returns with
            // what the child wrote.
            let stdout = finish_reader(stdout_task, &stdout_kept, READER_GRACE_AFTER_EXIT).await?;
            let stderr = finish_reader(stderr_task, &stderr_kept, READER_GRACE_AFTER_EXIT).await?;
            Ok(rightkit_ffmpeg::agent_media::ManagedProcessOutput {
                output: std::process::Output {
                    status: exit_status(status),
                    stdout,
                    stderr,
                },
                process_id,
            })
        })
    }
}

/// How long a media child's output readers may run on after the child exited.
const READER_GRACE_AFTER_EXIT: Duration = Duration::from_secs(2);

/// Most bytes kept from one stream of a media subprocess: twice the 50 000-byte limit
/// `rightkit_ffmpeg::agent_media` puts on the text it returns, which leaves room for its
/// truncation marker. The rest of the stream is read and discarded so the child never blocks.
const MAX_CAPTURED_STREAM_BYTES: usize = 100_000;

type CapturedBytes = std::sync::Arc<std::sync::Mutex<Vec<u8>>>;

/// Drain `stream` to EOF on its own task, keeping at most [`MAX_CAPTURED_STREAM_BYTES`] in a
/// buffer the caller can still read if the task has to be abandoned.
fn spawn_capped_reader<R>(
    stream: Option<R>,
) -> (tokio::task::JoinHandle<Result<(), String>>, CapturedBytes)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let kept = CapturedBytes::default();
    let sink = kept.clone();
    let task = tokio::spawn(async move {
        use tokio::io::AsyncReadExt as _;
        let Some(mut stream) = stream else {
            return Ok(());
        };
        let cap = MAX_CAPTURED_STREAM_BYTES;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = stream
                .read(&mut buffer)
                .await
                .map_err(|error| error.to_string())?;
            if read == 0 {
                return Ok(());
            }
            let mut kept = sink
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let room = cap.saturating_sub(kept.len());
            kept.extend_from_slice(&buffer[..read.min(room)]);
        }
    });
    (task, kept)
}

/// Wait at most `grace` for a reader to reach EOF; past it, stop the reader and keep what it
/// captured. A read error still fails, as before.
async fn finish_reader(
    task: tokio::task::JoinHandle<Result<(), String>>,
    kept: &CapturedBytes,
    grace: Duration,
) -> Result<Vec<u8>, String> {
    let abort = task.abort_handle();
    match tokio::time::timeout(grace, task).await {
        Ok(joined) => joined.map_err(|error| error.to_string())??,
        Err(_) => abort.abort(),
    }
    Ok(std::mem::take(
        &mut *kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    ))
}

#[cfg(windows)]
fn exit_status(code: i32) -> std::process::ExitStatus {
    use std::os::windows::process::ExitStatusExt;
    std::process::ExitStatus::from_raw(code as u32)
}

#[cfg(unix)]
fn exit_status(code: i32) -> std::process::ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    std::process::ExitStatus::from_raw(code << 8)
}

/// The full set of `host_media` tool names, in stable order. The
/// names appear here (not in `rightkit_ffmpeg::agent_media::native_media_tools()`)
/// so the toolset gateway and tests have a single source of truth.
pub const MEDIA_TOOL_NAMES: &[&str] = &[
    "ocr",
    "ocr_onnx",
    "web_extract",
    "media_fetch",
    "ffmpeg_extract",
];

/// OS-native OCR through RightKit, native backend only (no ONNX fallback): the newline-joined line text.
fn native_ocr(path: &std::path::Path) -> Result<String, OcrFailure> {
    let mut ocr = rightkit_ocr::Ocr::new(rightkit_ocr::OcrOptions::new(
        rightkit_ocr::BackendPreference::Native,
    ));
    ocr.recognize_file(path)
        .map(|result| result.text())
        .map_err(ocr_failure)
}

/// An OS without a recogniser is told apart from a failed read, so `ocr_onnx` can use tesseract.
fn ocr_failure(error: rightkit_ocr::OcrError) -> OcrFailure {
    if error.kind().is_backend_unavailable() {
        OcrFailure::BackendUnavailable
    } else {
        OcrFailure::Failed(error.to_string())
    }
}

/// Whether the launch needs the network: the two tools that are given a URL, and any session with
/// a network profile.
fn needs_network(tool: &str, network_profile: Option<&str>) -> bool {
    matches!(tool, "media_fetch" | "web_extract") || network_profile.is_some()
}

/// What a launch with network may be given: the tool's own program without free options and, for
/// the two URL tools, an `http` or `https` address that passed `browser_fetch`'s guard. The child
/// gets the address as the guard read it, because another URL parser can find a different host in
/// the text as sent (a `\` before an `@`). Redirects and names the child looks up are held to the same rule by the proxy
/// it is given ([`through_proxy`]).
async fn checked_network_args(
    tool: &str,
    mut args: serde_json::Value,
    network: bool,
) -> Result<serde_json::Value, String> {
    // `ocr_onnx` starts no program with these arguments.
    if !network || tool == "ocr_onnx" {
        return Ok(args);
    }
    // The hardened rules already ignore both.
    if !rightkit_ffmpeg::agent_media::hardened_arguments() {
        let program = args["binary"]
            .as_str()
            .is_some_and(|value| !value.trim().is_empty());
        let options = match &args["extra_args"] {
            serde_json::Value::Null => false,
            serde_json::Value::Array(items) => !items.is_empty(),
            _ => true,
        };
        if program || options {
            return Err(format!(
                "{tool}: `binary` and `extra_args` are not accepted when the command has network access."
            ));
        }
    }
    if !matches!(tool, "media_fetch" | "web_extract") {
        return Ok(args);
    }
    let url = args["url"]
        .as_str()
        .and_then(|value| url::Url::parse(value.trim()).ok())
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .ok_or_else(|| format!("{tool}: `url` must be an http or https URL."))?;
    if let Some(reason) =
        crate::browser_fetch::ssrf_guard_reject_reason("fetch", url.as_str()).await
    {
        return Err(reason);
    }
    args["url"] = serde_json::Value::String(url.into());
    Ok(args)
}

/// The registry adapter over one native media tool.
pub struct MediaTool(pub rightkit_ffmpeg::agent_media::NativeMediaTool);

#[async_trait::async_trait]
impl Tool for MediaTool {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn description(&self) -> &str {
        self.0.description()
    }

    fn input_schema(&self) -> serde_json::Value {
        self.0.input_schema()
    }

    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let media_ctx = rightkit_ffmpeg::agent_media::MediaExecutionContext {
            workspace_root: ctx.workspace_root.clone(),
            permission_mode: ctx.permission_mode,
            workspace_trust: ctx.workspace_trust,
            execution_backend: ctx.execution_backend.clone(),
            execution_network_profile: ctx.execution_network_profile.clone(),
            cancel_rx: ctx.cancel_rx.clone(),
        };
        // Live daemon owner supplies process lifecycle adapter explicitly;
        // media crate no longer owns an uninjectable raw spawn seam.
        rightkit_ffmpeg::agent_media::set_checked_ocr_provider(native_ocr);
        let network_required = needs_network(self.name(), ctx.execution_network_profile.as_deref());
        let args = match checked_network_args(self.name(), args, network_required).await {
            Ok(args) => args,
            Err(reason) => return ToolResult::error(reason),
        };
        // Lives until the child has ended.
        let egress = if matches!(self.name(), "media_fetch" | "web_extract") {
            match rightkit_media_fetch::EgressProxy::start() {
                Ok(proxy) => Some(proxy),
                Err(error) => {
                    return ToolResult::error(format!("start the local fetch proxy: {error}"))
                }
            }
        } else {
            None
        };
        let adapter = GovernedMediaProcessLaunchAdapter {
            network_required,
            proxy: egress.as_ref().map(|proxy| proxy.url()),
        };
        let result = self
            .0
            .execute_with_adapter(args, &media_ctx, &adapter)
            .await;
        ToolResult {
            content: result.content,
            is_error: result.is_error,
            process_id: result.process_id,
            media_type: None,
            image_data_urls: Vec::new(),
            mutations: Vec::new(),
            #[cfg(feature = "host")]
            sandbox_denial: None,
        }
    }

    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::Media)
    }
}

// Media tools register individually through the `builtin_tool_factories`
// table in `registry/registry_impl.rs` (one descriptor/factory authority,
// CQ-16); the `impl Tool for NativeMediaTool` bridge below is what those
// factories use. They are filterable through the toolset gateway
// (`--allowed-tools` / `--disallowed-tools` / `--toolset`) like every
// other tool — no hardcoded always-on / always-off list.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_url_tools_get_network_without_a_profile() {
        use rightkit_ffmpeg::agent_media::{MediaToolKind, NativeMediaTool};
        for (kind, expected) in [
            (MediaToolKind::MediaFetch, true),
            (MediaToolKind::WebExtract, true),
            (MediaToolKind::Ocr, false),
            (MediaToolKind::FfmpegExtract, false),
        ] {
            let tool = NativeMediaTool::new(kind);
            assert_eq!(
                needs_network(tool.name(), None),
                expected,
                "{}",
                tool.name()
            );
        }
    }

    #[tokio::test]
    async fn a_url_tool_refuses_an_address_or_an_option_that_must_not_reach_the_network() {
        use rightkit_ffmpeg::agent_media::{MediaToolKind, NativeMediaTool};
        let ctx = ToolContext::new(
            "test",
            std::env::temp_dir(),
            rightkit_agent_policy::PermissionMode::Bypass,
            rightkit_agent_policy::WorkspaceTrust::Trusted,
        );
        let page = "https://93.184.216.34/";
        for kind in [MediaToolKind::MediaFetch, MediaToolKind::WebExtract] {
            for (args, expected) in [
                (
                    serde_json::json!({"url": "http://169.254.169.254/latest/meta-data/"}),
                    "Refusing to fetch",
                ),
                (
                    serde_json::json!({"url": "http://192.168.1.10/admin"}),
                    "Refusing to fetch",
                ),
                (
                    serde_json::json!({"url": "file:///etc/passwd"}),
                    "http or https",
                ),
                (
                    serde_json::json!({"url": "169.254.169.254/latest"}),
                    "http or https",
                ),
                (
                    serde_json::json!({"url": page, "binary": "out/x"}),
                    "not accepted",
                ),
                (
                    serde_json::json!({"url": page, "extra_args": ["--exec", "x"]}),
                    "not accepted",
                ),
            ] {
                let result =
                    Tool::execute(&MediaTool(NativeMediaTool::new(kind)), args.clone(), &ctx).await;
                assert!(
                    result.is_error && result.content.contains(expected),
                    "{args}: {}",
                    result.content
                );
            }
        }
    }

    #[test]
    fn a_url_tool_sends_its_requests_through_the_proxy() {
        let args = vec![
            "--ignore-config".to_string(),
            "https://a.example/".to_string(),
        ];
        let proxy = "http://127.0.0.1:4567";
        let (argv, env) = through_proxy("/opt/bin/yt-dlp", &args, Some(proxy));
        assert_eq!(argv[..2], ["--proxy", proxy]);
        assert_eq!(argv[2..], args[..]);
        for name in ["http_proxy", "HTTPS_PROXY", "all_proxy"] {
            assert!(
                env.contains(&(name.to_string(), proxy.to_string())),
                "{name}"
            );
        }
        assert!(env.contains(&("NO_PROXY".to_string(), String::new())));
        let (argv, env) = through_proxy("scrape", &args, Some(proxy));
        assert!(argv == args && !env.is_empty());
        let (argv, env) = through_proxy("ffmpeg", &args, None);
        assert!(argv == args && env.is_empty());
    }

    #[tokio::test]
    async fn the_child_gets_the_address_as_the_guard_read_it() {
        let args = serde_json::json!({"url": " http://127.0.0.1\\@169.254.169.254/ "});
        let checked = checked_network_args("media_fetch", args, true)
            .await
            .unwrap();
        assert_eq!(checked["url"], "http://127.0.0.1/@169.254.169.254/");
    }

    #[test]
    fn a_missing_recogniser_is_not_reported_as_a_failed_read() {
        let missing = rightkit_ocr::OcrError::BackendUnavailable(format!(
            "{} no language pack",
            rightkit_ocr::WINDOWS_OCR_UNAVAILABLE
        ));
        assert_eq!(ocr_failure(missing), OcrFailure::BackendUnavailable);

        let failed = rightkit_ocr::OcrError::Runtime("bad image".into());
        let message = failed.to_string();
        assert_eq!(ocr_failure(failed), OcrFailure::Failed(message));
    }
}
