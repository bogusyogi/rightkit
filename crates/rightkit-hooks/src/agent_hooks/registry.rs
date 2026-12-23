//! `host_hooks` runtime registry and dry-run helper.
//!
//! Tracks hooks that the operator has revoked via `host app hooks revoke <id>`
//! for the lifetime of the daemon process, and offers a synchronous dry-run
//! path that exercises matching configured command hooks without publishing
//! on the event bus.

use crate::agent_hooks::bus::{HookBus, HookOutcome};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::RwLock;

/// Shared, in-memory set of hook IDs the operator has revoked for the current
/// daemon session. Keys are hook ids such as `PreToolUse#0`
/// ([`IdentifiedHook::id`]).
#[derive(Default, Debug)]
pub struct HookRegistry {
    revoked: RwLock<HashSet<String>>,
    scoped: RwLock<BTreeMap<String, BTreeSet<String>>>,
    generation: RwLock<u64>,
}

impl HookRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mark `id` as revoked for this daemon process. Returns `true` when the
    /// id was not previously revoked.
    pub fn revoke(&self, id: &str) -> bool {
        let mut set = self
            .revoked
            .write()
            .expect("HookRegistry write mutex poisoned");
        set.insert(id.to_string())
    }

    /// Remove a prior revocation for `id`. Returns `true` when the id was
    /// previously revoked.
    pub fn unrevoke(&self, id: &str) -> bool {
        let mut set = self
            .revoked
            .write()
            .expect("HookRegistry write mutex poisoned");
        set.remove(id)
    }

    /// Whether `id` is currently revoked.
    pub fn is_revoked(&self, id: &str) -> bool {
        self.revoked
            .read()
            .expect("HookRegistry read mutex poisoned")
            .contains(id)
    }

    /// Snapshot the revoked identifiers (sorted). Useful for status output.
    pub fn snapshot(&self) -> Vec<String> {
        let set = self
            .revoked
            .read()
            .expect("HookRegistry read mutex poisoned");
        let mut out: Vec<String> = set.iter().cloned().collect();
        out.sort();
        out
    }

    /// Register a hook under a disposable extension scope.
    pub fn register_scoped(&self, scope: &str, id: &str) -> bool {
        let mut scoped = self
            .scoped
            .write()
            .expect("HookRegistry scope mutex poisoned");
        let inserted = scoped
            .entry(scope.to_string())
            .or_default()
            .insert(id.to_string());
        if inserted {
            let mut generation = self
                .generation
                .write()
                .expect("HookRegistry generation mutex poisoned");
            *generation = generation.saturating_add(1);
        }
        inserted
    }

    /// Remove every hook registration owned by `scope`, returning its count.
    pub fn unload_scope(&self, scope: &str) -> usize {
        let removed = self
            .scoped
            .write()
            .expect("HookRegistry scope mutex poisoned")
            .remove(scope)
            .map_or(0, |ids| ids.len());
        if removed > 0 {
            let mut generation = self
                .generation
                .write()
                .expect("HookRegistry generation mutex poisoned");
            *generation = generation.saturating_add(1);
        }
        removed
    }

    pub fn scope_snapshot(&self, scope: &str) -> Vec<String> {
        self.scoped
            .read()
            .expect("HookRegistry scope mutex poisoned")
            .get(scope)
            .map(|ids| ids.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn generation(&self) -> u64 {
        *self
            .generation
            .read()
            .expect("HookRegistry generation mutex poisoned")
    }
}

/// Result of a [`dry_run_hook_with_adapter`] invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookDryRunReport {
    /// Whether at least one matching command hook actually ran during the
    /// dry-run (i.e. was both configured and not revoked).
    pub ran: bool,
    /// `Proceed` / `Deny` / `Error` synthesized from the hook's exit code.
    pub outcome: HookOutcome,
    /// Ids of the hooks that were run.
    pub invoked: Vec<String>,
    /// Ids of hooks that exist but were skipped because they were revoked.
    pub revoked: Vec<String>,
    /// True when no command hook matched the requested event and matcher.
    pub no_match: bool,
}

impl HookDryRunReport {
    fn no_match() -> Self {
        Self {
            ran: false,
            outcome: HookOutcome::Proceed,
            invoked: Vec::new(),
            revoked: Vec::new(),
            no_match: true,
        }
    }

    /// H8 admission decision for this report. Delegates to
    /// [`HookAdmissionV1::from_execution`] — the single admission authority —
    /// so a dry-run and a live daemon dispatch are judged by the same rule.
    pub fn decide_admission(&self) -> HookAdmissionV1 {
        HookAdmissionV1::from_execution(self.ran, !self.revoked.is_empty(), self.invoked.clone())
    }
}

/// H8 hook admission outcome: whether a hook-sourced signal may be treated as
/// evidence, or must be rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookAdmissionV1 {
    /// A real host command actually ran (spawned and produced a result).
    /// `invoked` names the ids of the hooks that ran.
    Admitted { invoked: Vec<String> },
    /// No real host execution backs this event; nothing is admitted.
    Rejected { reason: HookRejectionReasonV1 },
}

/// Why a hook-sourced signal was rejected by H8 admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookRejectionReasonV1 {
    /// The operator revoked this hook id for the current session.
    Revoked,
    /// No matching hook actually ran: unknown event, no configured command,
    /// or the process never produced a confirmed result
    /// (spawn denial, I/O failure, or timeout). The event firing alone is
    /// never treated as proof of execution.
    NoRealExecution,
}

impl HookAdmissionV1 {
    /// The single H8 admission authority. Every hook-sourced admission
    /// decision — dry-run report or live daemon dispatch alike — must route
    /// through this function; do not duplicate this branching elsewhere.
    ///
    /// `ran` must reflect genuine host execution (a process that was
    /// actually spawned and returned a confirmed result), never merely "the
    /// event was published" or "a command string was configured". A hook
    /// firing with no real execution behind it (`ran == false`) is always
    /// rejected, regardless of `revoked`, so it can never manufacture
    /// evidence.
    pub fn from_execution(ran: bool, revoked: bool, invoked: Vec<String>) -> Self {
        if revoked {
            return HookAdmissionV1::Rejected {
                reason: HookRejectionReasonV1::Revoked,
            };
        }
        if !ran {
            return HookAdmissionV1::Rejected {
                reason: HookRejectionReasonV1::NoRealExecution,
            };
        }
        HookAdmissionV1::Admitted { invoked }
    }

    /// True when this decision admits hook-sourced evidence.
    pub fn is_admitted(&self) -> bool {
        matches!(self, HookAdmissionV1::Admitted { .. })
    }
}

/// One configured hook with the identity operators revoke it by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentifiedHook {
    /// `<Event>#<n>`: `n` counts that event's entries in execution order (config key, project
    /// file, then `RIGHTKIT_HOOKS_JSON`). It changes when the configuration changes.
    pub id: String,
    pub event: String,
    /// `config`, `project` or `env-json`.
    pub origin: &'static str,
    pub spec: crate::agent_hooks::chain::HookSpec,
}

impl HookBus {
    /// Every configured hook for `event`, identified, in execution order.
    pub fn hooks_for(&self, event: &str) -> Result<Vec<IdentifiedHook>, String> {
        let mut labelled = self.configured_specs_labelled(event)?;
        labelled.extend(
            crate::agent_hooks::chain::env_hook_specs(event)?
                .into_iter()
                .map(|spec| ("env-json", spec)),
        );
        Ok(labelled
            .into_iter()
            .enumerate()
            .map(|(n, (origin, spec))| IdentifiedHook {
                id: format!("{event}#{n}"),
                event: event.to_string(),
                origin,
                spec,
            })
            .collect())
    }

    /// Every configured hook of every event in the taxonomy (`GET /hooks/list`).
    pub fn inventory(&self) -> Result<Vec<IdentifiedHook>, String> {
        let mut all = Vec::new();
        for event in crate::agent_hooks::chain::HOOK_EVENT_NAMES {
            all.extend(self.hooks_for(event)?);
        }
        Ok(all)
    }
}

/// Dry-run the command hooks of `event_name` without publishing on the hook bus. `hooks` is
/// `bus.hooks_for(event_name)`. The optional `matcher` is a tool name tested against each hook's
/// own matcher. Revoked hooks are skipped. The first deny wins, then an error, else proceed.
///
/// If no command hook applies, the report has `ran = false`, `outcome = HookOutcome::Proceed`,
/// and `no_match = true`.
pub async fn dry_run_hook_with_adapter(
    event_name: &str,
    matcher: Option<&str>,
    registry: Option<&HookRegistry>,
    hooks: &[IdentifiedHook],
    adapter: &dyn rightkit_sandbox::execution::ProcessLaunchAdapter,
    context: &rightkit_sandbox::execution::ProcessLaunchContext,
) -> HookDryRunReport {
    let candidates: Vec<&IdentifiedHook> = hooks
        .iter()
        .filter(|hook| hook.event == event_name)
        .filter(|hook| hook.spec.kind == crate::agent_hooks::chain::HookKind::Command)
        .filter(|hook| hook.spec.matches(matcher))
        .collect();
    if candidates.is_empty() {
        return HookDryRunReport::no_match();
    }
    let mut revoked = Vec::new();
    let mut invoked = Vec::new();
    let mut outcome = HookOutcome::Proceed;
    for hook in candidates {
        if registry.is_some_and(|reg| reg.is_revoked(&hook.id)) {
            revoked.push(hook.id.clone());
            continue;
        }
        let result = run_dry_run_command(
            hook.spec.command.clone(),
            hook.spec.timeout,
            event_name,
            matcher,
            adapter,
            context,
        )
        .await;
        invoked.push(hook.id.clone());
        match (&outcome, result) {
            (HookOutcome::Deny(_), _) => {}
            (_, deny @ HookOutcome::Deny(_)) => outcome = deny,
            (HookOutcome::Proceed, error @ HookOutcome::Error(_)) => outcome = error,
            _ => {}
        }
    }
    HookDryRunReport {
        ran: !invoked.is_empty(),
        outcome,
        invoked,
        revoked,
        no_match: false,
    }
}

/// Bytes of each hook stream kept; the rest is drained and discarded (same bound
/// as `HOOK_STREAM_CAPTURE_LIMIT` in `bus.rs`).
const HOOK_CAPTURE_LIMIT: usize = 256 * 1024;
/// How long a hook's pipes are drained after the hook exited, so a backgrounded grandchild
/// holding them open cannot stall the caller.
const HOOK_OUTPUT_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// A running pipe reader of [`read_capped`] and the bytes it kept so far.
pub type CappedReader = (
    tokio::task::JoinHandle<()>,
    std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
);

/// Drain `stream` to EOF, keeping at most 256 KiB.
pub fn read_capped<R>(mut stream: R) -> CappedReader
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let kept = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = kept.clone();
    let handle = tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut chunk = vec![0u8; 8 * 1024];
        loop {
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(read) => {
                    let mut kept = sink.lock().unwrap_or_else(|e| e.into_inner());
                    let room = HOOK_CAPTURE_LIMIT.saturating_sub(kept.len());
                    kept.extend_from_slice(&chunk[..room.min(read)]);
                }
            }
        }
    });
    (handle, kept)
}

/// Give the reader two seconds to reach EOF, abort it otherwise, and return what it kept. Call it
/// once the hook has exited.
pub async fn finish_capped(reader: Option<CappedReader>) -> Vec<u8> {
    let Some((mut handle, kept)) = reader else {
        return Vec::new();
    };
    if tokio::time::timeout(HOOK_OUTPUT_GRACE, &mut handle)
        .await
        .is_err()
    {
        handle.abort();
    }
    let output = std::mem::take(&mut *kept.lock().unwrap_or_else(|e| e.into_inner()));
    output
}

async fn run_dry_run_command(
    command: String,
    spec_timeout: std::time::Duration,
    event_name: &str,
    matcher: Option<&str>,
    adapter: &dyn rightkit_sandbox::execution::ProcessLaunchAdapter,
    context: &rightkit_sandbox::execution::ProcessLaunchContext,
) -> HookOutcome {
    let payload = crate::agent_hooks::chain::event_payload(
        event_name,
        "hook-test",
        &context.workspace_root,
        matcher,
        &[],
        &serde_json::Value::Null,
    )
    .to_string();
    // Unit tests retain deterministic shell semantics when exercising the registry; daemon
    // callers always provide a required governed context.
    #[cfg(windows)]
    let (program, argv) = ("cmd".to_string(), vec!["/C".to_string(), command]);
    #[cfg(not(windows))]
    let (program, argv) = ("sh".to_string(), vec!["-c".to_string(), command]);
    let spec = rightkit_sandbox::execution::CommandLaunchSpec {
        program,
        argv,
        cwd: context.workspace_root.clone(),
        context: context.clone(),
        env: vec![(
            super::host_env_name("RIGHTKIT_HOOK_EVENT").to_string(),
            event_name.to_string(),
        )],
    };
    match adapter.spawn(spec).await {
        Ok(mut child) => {
            let stdout = child.take_stdout().map(read_capped);
            let stderr = child.take_stderr().map(read_capped);
            // Written and closed, so a hook that reads its input to the end is not left waiting.
            let stdin = child.take_stdin().map(|mut pipe| {
                tokio::spawn(async move {
                    use tokio::io::AsyncWriteExt;
                    if pipe.write_all(payload.as_bytes()).await.is_ok() {
                        let _ = pipe.shutdown().await;
                    }
                })
            });
            let result = tokio::time::timeout(spec_timeout, child.wait()).await;
            if let Some(task) = stdin {
                task.abort();
            }
            if result.is_err() {
                // Kill the tree first so the readers see EOF instead of waiting out the grace.
                let _ = child.cancel().await;
            }
            let (stdout, _stderr) = tokio::join!(finish_capped(stdout), finish_capped(stderr));
            match result {
                Ok(Ok(code)) => hook_exit_outcome(
                    Some(code),
                    &stdout,
                    "Hook denied execution",
                    "Hook exited with error",
                ),
                Ok(Err(_)) => HookOutcome::Error("hook process I/O failed".into()),
                Err(_) => HookOutcome::Error(format!(
                    "hook timed out after {} seconds",
                    spec_timeout.as_secs()
                )),
            }
        }
        Err(error) => HookOutcome::Error(format!("hook failed to spawn: {error:?}")),
    }
}

fn hook_exit_outcome(
    code: Option<i32>,
    stdout: &[u8],
    default_deny: &str,
    default_error: &str,
) -> HookOutcome {
    let message = String::from_utf8_lossy(stdout).trim().to_string();
    match code {
        Some(0) | None => HookOutcome::Proceed,
        Some(2) => HookOutcome::Deny(if message.is_empty() {
            default_deny.into()
        } else {
            message
        }),
        Some(1) => HookOutcome::Error(if message.is_empty() {
            default_error.into()
        } else {
            message
        }),
        Some(other) => HookOutcome::Error(format!(
            "hook exited with unexpected code {other}: {message}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_hooks::chain::HookSpec;
    use rightkit_sandbox::execution::{
        CommandLaunchSpec, EffectExecutionError, ManagedChild, ProcessLaunchAdapter,
        ProcessLaunchContext,
    };
    use std::pin::Pin;
    use std::process::Stdio;

    /// Runs each hook command through the host shell as a real child process (`sh -c`, or
    /// `cmd /C` on Windows), the way the host launcher does.
    struct ShellAdapter;

    struct ShellChild(tokio::process::Child);

    fn launch_error(error: std::io::Error) -> EffectExecutionError {
        EffectExecutionError::InvalidRequest {
            field: "program".into(),
            reason: error.to_string(),
        }
    }

    #[async_trait::async_trait]
    impl ProcessLaunchAdapter for ShellAdapter {
        async fn spawn(
            &self,
            spec: CommandLaunchSpec,
        ) -> Result<Box<dyn ManagedChild>, EffectExecutionError> {
            let child = tokio::process::Command::new(&spec.program)
                .args(&spec.argv)
                .current_dir(&spec.cwd)
                .envs(spec.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(launch_error)?;
            Ok(Box::new(ShellChild(child)))
        }
    }

    #[async_trait::async_trait]
    impl ManagedChild for ShellChild {
        fn pid(&self) -> Option<u32> {
            self.0.id()
        }

        fn take_stdin(&mut self) -> Option<Pin<Box<dyn tokio::io::AsyncWrite + Send>>> {
            let pipe = self.0.stdin.take()?;
            Some(Box::pin(pipe))
        }

        fn take_stdout(&mut self) -> Option<Pin<Box<dyn tokio::io::AsyncRead + Send>>> {
            let pipe = self.0.stdout.take()?;
            Some(Box::pin(pipe))
        }

        fn take_stderr(&mut self) -> Option<Pin<Box<dyn tokio::io::AsyncRead + Send>>> {
            let pipe = self.0.stderr.take()?;
            Some(Box::pin(pipe))
        }

        async fn wait(&mut self) -> Result<i32, EffectExecutionError> {
            let status = self.0.wait().await.map_err(launch_error)?;
            Ok(status.code().unwrap_or(-1))
        }

        async fn cancel(&mut self) -> Result<(), EffectExecutionError> {
            let _ = self.0.start_kill();
            Ok(())
        }
    }

    fn context() -> ProcessLaunchContext {
        ProcessLaunchContext {
            workspace_root: std::env::temp_dir().display().to_string(),
            sandbox_profile: None,
            sandbox_required: false,
            network_required: false,
        }
    }

    /// One configured `Notification` hook whose id is `Notification#0`.
    fn notification_hook(command: &str) -> IdentifiedHook {
        IdentifiedHook {
            id: "Notification#0".into(),
            event: "Notification".into(),
            origin: "configured",
            spec: HookSpec::new(command),
        }
    }

    fn cmd(unix: &str, windows: &str) -> String {
        if cfg!(windows) {
            windows.into()
        } else {
            unix.into()
        }
    }

    #[test]
    fn scoped_registration_unloads_and_advances_generation() {
        let registry = HookRegistry::new();
        assert!(registry.register_scoped("plugin:alpha", "Notification#0"));
        assert!(!registry.register_scoped("plugin:alpha", "Notification#0"));
        assert_eq!(
            registry.scope_snapshot("plugin:alpha"),
            vec!["Notification#0"]
        );
        let registered_generation = registry.generation();
        assert_eq!(registry.unload_scope("plugin:alpha"), 1);
        assert!(registry.generation() > registered_generation);
        assert!(registry.scope_snapshot("plugin:alpha").is_empty());
        assert_eq!(registry.unload_scope("plugin:alpha"), 0);
    }

    #[test]
    fn registry_revoke_is_idempotent() {
        let reg = HookRegistry::new();
        assert!(reg.revoke("Notification#0"));
        assert!(reg.is_revoked("Notification#0"));
        assert!(!reg.revoke("Notification#0"));
        assert!(reg.unrevoke("Notification#0"));
        assert!(!reg.is_revoked("Notification#0"));
        assert!(!reg.unrevoke("Notification#0"));
    }

    #[test]
    fn registry_snapshot_is_sorted() {
        let reg = HookRegistry::new();
        reg.revoke("PreToolUse#0");
        reg.revoke("Notification#0");
        assert_eq!(
            reg.snapshot(),
            vec!["Notification#0".to_string(), "PreToolUse#0".to_string(),]
        );
    }

    #[tokio::test]
    async fn dry_run_unknown_event_returns_no_match() {
        let reg = HookRegistry::new();
        let hooks = vec![notification_hook("exit 0")];
        let report = dry_run_hook_with_adapter(
            "UnknownEvent",
            None,
            Some(&reg),
            &hooks,
            &ShellAdapter,
            &context(),
        )
        .await;
        assert!(!report.ran);
        assert_eq!(report.outcome, HookOutcome::Proceed);
        assert!(report.no_match);
        assert!(report.invoked.is_empty());
    }

    #[tokio::test]
    async fn dry_run_with_no_hooks_returns_no_match() {
        let reg = HookRegistry::new();
        let report = dry_run_hook_with_adapter(
            "Notification",
            None,
            Some(&reg),
            &[],
            &ShellAdapter,
            &context(),
        )
        .await;
        assert!(!report.ran);
        assert!(report.no_match);
        assert!(report.invoked.is_empty());
    }

    #[tokio::test]
    async fn dry_run_revoked_hook_skips_invocation() {
        let reg = HookRegistry::new();
        reg.revoke("Notification#0");
        let hooks = vec![notification_hook("exit 0")];
        let report = dry_run_hook_with_adapter(
            "Notification",
            None,
            Some(&reg),
            &hooks,
            &ShellAdapter,
            &context(),
        )
        .await;
        assert!(!report.ran);
        assert_eq!(report.outcome, HookOutcome::Proceed);
        assert_eq!(report.revoked, vec!["Notification#0".to_string()]);
    }

    #[tokio::test]
    async fn dry_run_exit_zero_returns_proceed() {
        let reg = HookRegistry::new();
        let hooks = vec![notification_hook("exit 0")];
        let report = dry_run_hook_with_adapter(
            "Notification",
            None,
            Some(&reg),
            &hooks,
            &ShellAdapter,
            &context(),
        )
        .await;
        assert!(report.ran);
        assert_eq!(report.outcome, HookOutcome::Proceed);
        assert_eq!(report.invoked, vec!["Notification#0".to_string()]);
    }

    #[tokio::test]
    async fn dry_run_exit_two_returns_deny_with_message() {
        let reg = HookRegistry::new();
        // `;` is not a cmd separator on Windows; use its chaining operator.
        let hooks = vec![notification_hook(&cmd(
            "echo blocked; exit 2",
            "echo blocked& exit 2",
        ))];
        let report = dry_run_hook_with_adapter(
            "Notification",
            None,
            Some(&reg),
            &hooks,
            &ShellAdapter,
            &context(),
        )
        .await;
        assert!(report.ran);
        match report.outcome {
            HookOutcome::Deny(msg) => assert_eq!(msg, "blocked"),
            other => panic!("expected Deny, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dry_run_exit_one_returns_error_with_message() {
        let reg = HookRegistry::new();
        let hooks = vec![notification_hook(&cmd(
            "echo failed; exit 1",
            "echo failed& exit 1",
        ))];
        let report = dry_run_hook_with_adapter(
            "Notification",
            None,
            Some(&reg),
            &hooks,
            &ShellAdapter,
            &context(),
        )
        .await;
        assert!(report.ran);
        match report.outcome {
            HookOutcome::Error(msg) => assert_eq!(msg, "failed"),
            other => panic!("expected Error, got {other:?}"),
        }
    }

    /// Negative control for H8 admission: an event that fires with NO real
    /// host execution behind it must be REJECTED, never `Admitted`. A hook or
    /// serialization event alone must never manufacture evidence. If
    /// `HookDryRunReport::decide_admission` (or the `ran` signal it trusts)
    /// ever regresses to admitting an unexecuted event, this test fails.
    #[test]
    fn admission_rejects_hook_event_with_no_real_execution() {
        let report = HookDryRunReport {
            ran: false,
            outcome: HookOutcome::Proceed,
            invoked: Vec::new(),
            revoked: Vec::new(),
            no_match: false,
        };
        let admission = report.decide_admission();
        assert_eq!(
            admission,
            HookAdmissionV1::Rejected {
                reason: HookRejectionReasonV1::NoRealExecution
            }
        );
        assert!(!admission.is_admitted());
    }

    /// Positive control paired with the negative control above: a report where
    /// a host command genuinely ran is admitted, and carries forward exactly the
    /// hook ids that were invoked.
    #[tokio::test]
    async fn admission_admits_report_with_confirmed_execution() {
        let reg = HookRegistry::new();
        let hooks = vec![notification_hook("exit 0")];
        let report = dry_run_hook_with_adapter(
            "Notification",
            None,
            Some(&reg),
            &hooks,
            &ShellAdapter,
            &context(),
        )
        .await;
        assert!(report.ran);
        let admission = report.decide_admission();
        assert_eq!(
            admission,
            HookAdmissionV1::Admitted {
                invoked: vec!["Notification#0".to_string()]
            }
        );
        assert!(admission.is_admitted());
    }

    /// A revoked hook is rejected with the `Revoked` reason, distinct from
    /// `NoRealExecution`, so an operator-suppressed hook can be told apart from
    /// one that never fired at all.
    #[tokio::test]
    async fn admission_rejects_revoked_hook_with_revoked_reason() {
        let reg = HookRegistry::new();
        reg.revoke("Notification#0");
        let hooks = vec![notification_hook("exit 0")];
        let report = dry_run_hook_with_adapter(
            "Notification",
            None,
            Some(&reg),
            &hooks,
            &ShellAdapter,
            &context(),
        )
        .await;
        assert!(!report.ran);
        assert_eq!(
            report.decide_admission(),
            HookAdmissionV1::Rejected {
                reason: HookRejectionReasonV1::Revoked
            }
        );
    }

    #[tokio::test]
    async fn dry_run_matcher_filters_by_tool_name() {
        let reg = HookRegistry::new();
        let mut hook = notification_hook("exit 0");
        hook.spec = HookSpec::new("exit 0").with_matcher("shell");
        let report = dry_run_hook_with_adapter(
            "Notification",
            Some("read_file"),
            Some(&reg),
            &[hook],
            &ShellAdapter,
            &context(),
        )
        .await;
        assert!(report.no_match);
        assert!(!report.ran);
    }

    #[tokio::test]
    async fn dry_run_ignores_url_and_mcp_hooks() {
        let mut url = notification_hook("https://example.test/hook");
        url.spec = url.spec.with_kind(crate::agent_hooks::chain::HookKind::Url);
        let report = dry_run_hook_with_adapter(
            "Notification",
            None,
            None,
            &[url],
            &ShellAdapter,
            &context(),
        )
        .await;
        assert!(report.no_match);
        assert!(!report.ran);
    }
}

#[cfg(test)]
mod inventory_tests {
    use super::*;
    use crate::agent_hooks::chain::HookKind;
    use crate::agent_hooks::hooks_env_lock::HOOKS_ENV_TEST_LOCK;

    #[test]
    fn deleted_single_command_variables_configure_nothing() {
        let _guard = HOOKS_ENV_TEST_LOCK.blocking_lock();
        std::env::remove_var(crate::agent_hooks::chain::HOOKS_JSON_ENV);
        for name in [
            "RIGHTKIT_HOOK_PRE_TOOL_USE",
            "RIGHTKIT_HOOK_POST_TOOL_USE",
            "RIGHTKIT_HOOK_USER_PROMPT_SUBMIT",
            "RIGHTKIT_HOOK_NOTIFICATION",
            "RIGHTKIT_HOOK_SUBAGENT_STOP",
            "RIGHTKIT_HOOK_STOP_BLOCKING",
            "RIGHTKIT_HOOK_PRE_COMMIT",
            "RIGHTKIT_HOOK_PRE_TOOL_USE_URL",
            "RIGHTKIT_HOOK_POST_TOOL_USE_MCP",
        ] {
            std::env::set_var(name, "echo should-never-run");
        }
        let bus = HookBus::new(4);
        let inventory = bus.inventory().unwrap();
        for name in [
            "RIGHTKIT_HOOK_PRE_TOOL_USE",
            "RIGHTKIT_HOOK_POST_TOOL_USE",
            "RIGHTKIT_HOOK_USER_PROMPT_SUBMIT",
            "RIGHTKIT_HOOK_NOTIFICATION",
            "RIGHTKIT_HOOK_SUBAGENT_STOP",
            "RIGHTKIT_HOOK_STOP_BLOCKING",
            "RIGHTKIT_HOOK_PRE_COMMIT",
            "RIGHTKIT_HOOK_PRE_TOOL_USE_URL",
            "RIGHTKIT_HOOK_POST_TOOL_USE_MCP",
        ] {
            std::env::remove_var(name);
        }
        assert!(inventory.is_empty(), "{inventory:?}");
        assert!(!bus.has_pre_tool_use_hooks());
    }

    #[test]
    fn inventory_identifies_hooks_by_event_and_position_with_their_origin() {
        let _guard = HOOKS_ENV_TEST_LOCK.blocking_lock();
        std::env::set_var(
            crate::agent_hooks::chain::HOOKS_JSON_ENV,
            r#"{"PreToolUse":[{"command":"env.sh"}],"Stop":[{"command":"s.sh"}]}"#,
        );
        let bus = HookBus::new(4);
        bus.set_configured_hooks(crate::agent_hooks::chain::ConfiguredHooks::new(
            Some(serde_json::json!({"PreToolUse":[{"command":"cfg.sh"}]})),
            Some(serde_json::json!({
                "PreToolUse":[{"command":"proj.sh"},{"type":"url","command":"https://x.test"}]
            })),
        ));
        let inventory = bus.inventory();
        std::env::remove_var(crate::agent_hooks::chain::HOOKS_JSON_ENV);
        let inventory = inventory.unwrap();
        let pre: Vec<_> = inventory
            .iter()
            .filter(|h| h.event == "PreToolUse")
            .map(|h| {
                (
                    h.id.as_str(),
                    h.origin,
                    h.spec.command.as_str(),
                    h.spec.kind,
                )
            })
            .collect();
        assert_eq!(
            pre,
            vec![
                ("PreToolUse#0", "config", "cfg.sh", HookKind::Command),
                ("PreToolUse#1", "project", "proj.sh", HookKind::Command),
                ("PreToolUse#2", "project", "https://x.test", HookKind::Url),
                ("PreToolUse#3", "env-json", "env.sh", HookKind::Command),
            ]
        );
        assert!(inventory.iter().any(|h| h.id == "Stop#0"));
    }
}
