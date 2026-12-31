//! Sandboxed workspace processes and bounded streaming diffs.
use tokio::io::AsyncReadExt;

// ─── Helpers ──────────────────────────────────────────────────────────────────

pub struct ManagedProcessOutput {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// The folder a managed process in `workspace_root` may write to. A linked git worktree keeps its git
/// admin dir in the source repository's `.git/worktrees`; confining git to the worktree alone makes
/// it fail with "not a git repository", so the sandbox root is the source repository (which
/// contains the worktree) while the process still runs in the worktree.
pub fn managed_sandbox_root(workspace_root: &str) -> String {
    rightkit_agent_coding_tools::repository_root::linked_worktree_source(std::path::Path::new(
        workspace_root,
    ))
    .map(|source| source.to_string_lossy().into_owned())
    .unwrap_or_else(|| workspace_root.to_string())
}

pub async fn run_managed_process(
    program: &str,
    args: &[&str],
    workspace_root: &str,
) -> Result<ManagedProcessOutput, String> {
    run_managed_process_with_timeout(
        program,
        args,
        workspace_root,
        std::time::Duration::from_secs(60),
    )
    .await
}

pub async fn run_managed_process_with_timeout(
    program: &str,
    args: &[&str],
    workspace_root: &str,
    timeout: std::time::Duration,
) -> Result<ManagedProcessOutput, String> {
    use rightkit_sandbox::execution::{CommandLaunchSpec, ProcessLaunchContext};
    // An agent in the workspace can replace the folder with a link at any moment. Resolved once, the
    // working directory and the sandbox stay with the same folder, and a later link is refused.
    let workspace = rightkit_fs::canonicalize_plain(workspace_root)
        .map_err(|error| format!("managed process workspace {workspace_root}: {error}"))?;
    let workspace_root = workspace.to_string_lossy();
    let sandbox_root = managed_sandbox_root(&workspace_root);
    let mut folders = vec![std::path::PathBuf::from(&sandbox_root)];
    if !workspace.starts_with(&sandbox_root) {
        folders.push(workspace.clone());
    }
    let adapter =
        rightkit_agent_server_config::governed_child_process_launcher_settled(folders, None)
            .map_err(|error| format!("managed process launch policy unavailable: {error}"))?;
    let mut child = adapter
        .spawn(CommandLaunchSpec {
            program: program.to_string(),
            argv: args.iter().map(|arg| (*arg).to_string()).collect(),
            cwd: workspace_root.to_string(),
            context: ProcessLaunchContext {
                workspace_root: sandbox_root,
                sandbox_profile: Some("workspace".to_string()),
                sandbox_required: true,
                network_required: false,
            },
            env: Vec::new(),
        })
        .await
        .map_err(|error| format!("managed process launch failed: {error:?}"))?;
    // No caller of this output helper supplies stdin. Close it before reading
    // so a confined command cannot wait for input from an idle pipe writer.
    drop(child.take_stdin());
    let mut stdout = child
        .take_stdout()
        .ok_or_else(|| "managed process did not provide stdout".to_string())?;
    let mut stderr = child
        .take_stderr()
        .ok_or_else(|| "managed process did not provide stderr".to_string())?;
    let output = async {
        tokio::join!(
            async {
                let mut bytes = Vec::new();
                let result = stdout.read_to_end(&mut bytes).await;
                (result, bytes)
            },
            async {
                let mut bytes = Vec::new();
                let result = stderr.read_to_end(&mut bytes).await;
                (result, bytes)
            },
            child.wait()
        )
    };
    let (stdout, stderr, code) = match tokio::time::timeout(timeout, output).await {
        Ok(output) => output,
        Err(_) => {
            let _ = child.cancel().await;
            let _ = child.wait().await;
            tracing::warn!(program, "managed process output timed out; child reaped");
            return Err(format!("managed process output timed out: {program}"));
        }
    };
    let code = code.map_err(|error| format!("managed process wait failed: {error:?}"))?;
    let success = code == 0 && stdout.0.is_ok() && stderr.0.is_ok();
    let stdout = String::from_utf8_lossy(&stdout.1).into_owned();
    let stderr = String::from_utf8_lossy(&stderr.1).into_owned();
    Ok(ManagedProcessOutput {
        success,
        code: Some(code),
        stdout,
        stderr,
    })
}

#[derive(Debug, Clone)]
pub(crate) struct BoundedManagedDiffOutput {
    pub stdout: String,
    pub truncated: bool,
    pub additions: i64,
    pub deletions: i64,
}

#[derive(Default)]
struct StreamingDiffLineCounter {
    prefix: [u8; 3],
    prefix_len: u8,
    additions: i64,
    deletions: i64,
}

impl StreamingDiffLineCounter {
    fn feed(&mut self, chunk: &[u8]) {
        for &byte in chunk {
            if byte == b'\n' {
                self.finish_line();
            } else if (self.prefix_len as usize) < self.prefix.len() {
                self.prefix[self.prefix_len as usize] = byte;
                self.prefix_len += 1;
            }
        }
    }

    fn finish_line(&mut self) {
        if self.prefix_len > 0 {
            if self.prefix[0] == b'+' && !(self.prefix_len == 3 && &self.prefix == b"+++") {
                self.additions += 1;
            } else if self.prefix[0] == b'-' && !(self.prefix_len == 3 && &self.prefix == b"---") {
                self.deletions += 1;
            }
        }
        self.prefix_len = 0;
    }

    fn finalize(mut self) -> (i64, i64) {
        self.finish_line();
        (self.additions, self.deletions)
    }
}

/// Run a managed diff process while bounding retained stdout in memory to
/// `max_stdout_bytes` (rounded down to a UTF-8 character boundary) and
/// computing exact full-stream addition/deletion counts across all output.
pub(crate) async fn run_managed_process_bounded_diff(
    program: &str,
    args: &[&str],
    workspace_root: &str,
    timeout: std::time::Duration,
    max_stdout_bytes: usize,
) -> Result<BoundedManagedDiffOutput, String> {
    use rightkit_sandbox::execution::{CommandLaunchSpec, ProcessLaunchContext};
    let workspace = rightkit_fs::canonicalize_plain(workspace_root)
        .map_err(|error| format!("managed process workspace {workspace_root}: {error}"))?;
    let workspace_root = workspace.to_string_lossy();
    let sandbox_root = managed_sandbox_root(&workspace_root);
    let mut folders = vec![std::path::PathBuf::from(&sandbox_root)];
    if !workspace.starts_with(&sandbox_root) {
        folders.push(workspace.clone());
    }
    let adapter =
        rightkit_agent_server_config::governed_child_process_launcher_settled(folders, None)
            .map_err(|error| format!("managed process launch policy unavailable: {error}"))?;
    let mut child = adapter
        .spawn(CommandLaunchSpec {
            program: program.to_string(),
            argv: args.iter().map(|arg| (*arg).to_string()).collect(),
            cwd: workspace_root.to_string(),
            context: ProcessLaunchContext {
                workspace_root: sandbox_root,
                sandbox_profile: Some("workspace".to_string()),
                sandbox_required: true,
                network_required: false,
            },
            env: Vec::new(),
        })
        .await
        .map_err(|error| format!("managed process launch failed: {error:?}"))?;
    drop(child.take_stdin());
    let mut stdout = child
        .take_stdout()
        .ok_or_else(|| "managed process did not provide stdout".to_string())?;
    let mut stderr = child
        .take_stderr()
        .ok_or_else(|| "managed process did not provide stderr".to_string())?;

    // Retain up to 3 extra bytes so a multi-byte UTF-8 sequence starting before
    // `max_stdout_bytes` decodes cleanly before rounding down to a char boundary.
    let retain_cap = max_stdout_bytes.saturating_add(3);
    let output = async {
        tokio::join!(
            async {
                let mut retained = Vec::new();
                let mut counter = StreamingDiffLineCounter::default();
                let mut total_bytes = 0usize;
                let mut buf = [0u8; 8192];
                loop {
                    match stdout.read(&mut buf).await {
                        Ok(0) => break Ok((retained, counter.finalize(), total_bytes)),
                        Ok(n) => {
                            let slice = &buf[..n];
                            counter.feed(slice);
                            total_bytes = total_bytes.saturating_add(n);
                            if retained.len() < retain_cap {
                                let take = (retain_cap - retained.len()).min(n);
                                retained.extend_from_slice(&slice[..take]);
                            }
                        }
                        Err(error) => break Err(error),
                    }
                }
            },
            async {
                let mut buf = [0u8; 4096];
                loop {
                    match stderr.read(&mut buf).await {
                        Ok(0) => break Ok(()),
                        Ok(_) => continue,
                        Err(error) => break Err(error),
                    }
                }
            },
            child.wait()
        )
    };
    let (stdout_res, _stderr_res, code) = match tokio::time::timeout(timeout, output).await {
        Ok(output) => output,
        Err(_) => {
            let _ = child.cancel().await;
            let _ = child.wait().await;
            tracing::warn!(program, "managed diff process timed out; child reaped");
            return Err(format!("managed process output timed out: {program}"));
        }
    };
    let _code = code.map_err(|error| format!("managed process wait failed: {error:?}"))?;
    let (retained, (additions, deletions), total_bytes) =
        stdout_res.map_err(|error| format!("managed diff stdout read failed: {error}"))?;
    let mut text = String::from_utf8_lossy(&retained).into_owned();
    let mut truncated = total_bytes > max_stdout_bytes;
    if text.len() > max_stdout_bytes {
        let boundary = text.floor_char_boundary(max_stdout_bytes);
        text.truncate(boundary);
        truncated = true;
    }
    Ok(BoundedManagedDiffOutput {
        stdout: text,
        truncated,
        additions,
        deletions,
    })
}
