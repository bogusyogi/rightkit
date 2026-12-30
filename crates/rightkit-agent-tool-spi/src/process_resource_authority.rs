//! Process-wide resource admission for process-backed tool capabilities.
//!
//! Refactor-1 keeps `ResourceGovernor` as the single resource authority. This
//! module is only the product binding seam: the composition root installs one
//! host profile, and process producers reserve capacity through that exact
//! governor. It does not spawn processes or duplicate sandbox policy.

use rightkit_agent_engine_runtime_resources::{
    AdmissionError, ResourceGovernor, ResourcePermit, ServiceScope,
};
pub use rightkit_agent_engine_runtime_resources::{ResourceKind, ResourceProfile};
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use tokio::io::{AsyncRead, AsyncWrite};

#[path = "process_resource_authority_error.rs"]
mod error;
pub use error::ProcessAdmissionError;

/// The default name of the environment variable that selects the resource profile. A host that has
/// set its own environment prefix (`rightkit_agent_config::set_env_prefix`) reads
/// [`process_resource_profile_env_name`] instead; this constant is that name under the default
/// prefix.
pub const PROCESS_RESOURCE_PROFILE_ENV: &str = "RIGHTKIT_RESOURCE_PROFILE";

/// The environment variable that selects the resource profile for this host:
/// `<prefix>_RESOURCE_PROFILE` with the prefix of `rightkit_agent_config::set_env_prefix`
/// (`RIGHTKIT_RESOURCE_PROFILE` by default, [`PROCESS_RESOURCE_PROFILE_ENV`]).
pub fn process_resource_profile_env_name() -> String {
    rightkit_agent_config::env_name("RESOURCE_PROFILE")
}

static PROCESS_GOVERNOR: OnceLock<Arc<ResourceGovernor>> = OnceLock::new();

/// Resolve the local host profile from an explicit operator/test value. Normal
/// local execution remains Practical; Strict and Expanded require an explicit
/// value. Kept pure so qualification can exercise the selector without racing
/// process-global environment mutation.
pub fn local_resource_profile_from_value(raw: Option<&str>) -> Result<ResourceProfile, String> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok(ResourceProfile::Practical),
        Some(value) => ResourceProfile::parse(value),
    }
}

/// The local profile from [`process_resource_profile_env_name`]. With the host option
/// `resource_profile_env_disabled` the variable is not read and the profile is Practical.
pub fn local_resource_profile_from_env() -> Result<ResourceProfile, String> {
    if crate::tool_options::resource_profile_env_disabled() {
        return local_resource_profile_from_value(None);
    }
    let raw = std::env::var(process_resource_profile_env_name()).ok();
    local_resource_profile_from_value(raw.as_deref())
}

/// Install the one process-wide resource governor selected by host composition.
/// Re-installing the same profile is idempotent; attempting to change profile
/// after first use is rejected so unrelated surfaces cannot silently retune
/// process authority mid-runtime.
pub fn install_process_resource_profile(
    profile: ResourceProfile,
) -> Result<Arc<ResourceGovernor>, ResourceProfile> {
    if let Some(existing) = PROCESS_GOVERNOR.get() {
        return if existing.profile() == profile {
            Ok(existing.clone())
        } else {
            Err(existing.profile())
        };
    }

    #[cfg(feature = "test-support")]
    let governor = if profile == ResourceProfile::Expanded {
        // Parallel engine tests share one process-global composition but test
        // independent session lifecycles. Keep every finite per-kind ceiling;
        // omit only aggregate cross-test contention. Production/default builds
        // do not compile this branch and retain Expanded's 16-unit aggregate.
        ResourceGovernor::new(profile.limits())
    } else {
        ResourceGovernor::for_profile(profile)
    };
    #[cfg(not(feature = "test-support"))]
    let governor = ResourceGovernor::for_profile(profile);
    match PROCESS_GOVERNOR.set(governor.clone()) {
        Ok(()) => Ok(governor),
        Err(_) => {
            let existing = PROCESS_GOVERNOR
                .get()
                .expect("process resource governor must exist after set race");
            if existing.profile() == profile {
                Ok(existing.clone())
            } else {
                Err(existing.profile())
            }
        }
    }
}

/// Current composition-owned governor, when host composition has installed it.
/// Optionality is for observation only; execution must use the required accessor.
pub fn process_resource_governor() -> Option<Arc<ResourceGovernor>> {
    PROCESS_GOVERNOR.get().cloned()
}

/// Fail before execution when a host omitted its resource-policy binding.
pub fn require_process_resource_governor() -> Result<Arc<ResourceGovernor>, ProcessAdmissionError> {
    process_resource_governor().ok_or(ProcessAdmissionError::Unconfigured)
}

/// Reservations held for the full lifetime of one external execution group.
/// Dropping this releases both the aggregate host slot and the specific
/// capability slot.
pub struct ProcessAdmission {
    _external: Arc<ResourcePermit>,
    _specific: ResourcePermit,
}

/// KRN-009: the Practical profile admits one active external execution
/// *group*. A Practical host is one task in one process, and its processes are
/// reserved under different scopes (a foreground shell under the workspace, a
/// background dev server or a worker's shell under its session), so all of them
/// join the host's one live group instead of competing for a second aggregate
/// slot. An Expanded host has a group for each scope. Per-kind ceilings still
/// bound how many processes run.
fn join_external_group(
    governor: &Arc<ResourceGovernor>,
    scope: &ServiceScope,
    foreground: bool,
) -> Result<Arc<ResourcePermit>, AdmissionError> {
    type Groups =
        std::collections::HashMap<(usize, Option<ServiceScope>), std::sync::Weak<ResourcePermit>>;
    static GROUPS: OnceLock<std::sync::Mutex<Groups>> = OnceLock::new();
    let shared = governor.profile() == ResourceProfile::Practical;
    let key = (
        Arc::as_ptr(governor) as usize,
        (!shared).then(|| scope.clone()),
    );
    let mut groups = GROUPS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(live) = groups.get(&key).and_then(std::sync::Weak::upgrade) {
        return Ok(live);
    }
    groups.retain(|_, group| group.strong_count() > 0);
    let permit = Arc::new(governor.acquire(
        ResourceKind::ExternalExecution,
        scope.clone(),
        1,
        foreground,
    )?);
    groups.insert(key, Arc::downgrade(&permit));
    Ok(permit)
}

/// Reservation for one specific resource kind. Unlike [`ProcessAdmission`],
/// this does not also reserve the aggregate `ExternalExecution` slot.
pub struct SpecificProcessAdmission {
    _specific: ResourcePermit,
}

fn reserve_specific_with_governor(
    governor: &Arc<ResourceGovernor>,
    kind: ResourceKind,
    scope: ServiceScope,
    foreground: bool,
) -> Result<SpecificProcessAdmission, AdmissionError> {
    if kind == ResourceKind::ExternalExecution {
        return Err(AdmissionError {
            kind,
            scope,
            requested: 1,
            limit: 0,
            pressure: governor.pressure(),
        });
    }

    governor
        .acquire(kind, scope, 1, foreground)
        .map(|specific| SpecificProcessAdmission {
            _specific: specific,
        })
}

/// The scope a session's own process is reserved under: the session when one is known, so the
/// profile's per-session limit applies, otherwise the workspace (host-wide limit only).
pub fn session_or_workspace_scope(
    session_id: &str,
    workspace_root: &std::path::Path,
) -> ServiceScope {
    if session_id.trim().is_empty() {
        ServiceScope::Workspace(workspace_root.to_string_lossy().into_owned())
    } else {
        ServiceScope::Session(session_id.to_string())
    }
}

/// Reserve one process-backed capability against an explicit governor. Kept
/// separate from the process-global accessor so tests can prove policy without
/// mutating global process state.
pub fn reserve_with_governor(
    governor: &Arc<ResourceGovernor>,
    kind: ResourceKind,
    scope: ServiceScope,
    foreground: bool,
) -> Result<ProcessAdmission, AdmissionError> {
    let external = join_external_group(governor, &scope, foreground)?;
    let specific = governor.acquire(kind, scope, 1, foreground)?;
    Ok(ProcessAdmission {
        _external: external,
        _specific: specific,
    })
}

/// Reserve against the composition-owned governor. Missing composition is a
/// typed error, not permission to launch an ungoverned process. Every successful
/// result owns real permits; there is no migration-only `Ok(None)` escape.
pub fn reserve_process(
    kind: ResourceKind,
    scope: ServiceScope,
    foreground: bool,
) -> Result<ProcessAdmission, ProcessAdmissionError> {
    let governor = require_process_resource_governor()?;
    reserve_with_governor(&governor, kind, scope, foreground)
        .map_err(ProcessAdmissionError::Rejected)
}

/// Reserve only the requested specific resource against the installed
/// governor. `ExternalExecution` is an aggregate authority and is rejected
/// here so callers cannot accidentally charge it twice.
pub fn reserve_specific_process(
    kind: ResourceKind,
    scope: ServiceScope,
    foreground: bool,
) -> Result<SpecificProcessAdmission, ProcessAdmissionError> {
    let governor = require_process_resource_governor()?;
    reserve_specific_with_governor(&governor, kind, scope, foreground)
        .map_err(ProcessAdmissionError::Rejected)
}

/// Process-launch decorator that acquires ResourceGovernor capacity before
/// delegating to the existing platform/sandbox adapter and holds those permits
/// until the returned child is dropped. It does not alter argv, sandbox policy,
/// process-tree ownership, or child I/O.
pub struct GovernedProcessLaunchAdapter<A> {
    inner: A,
    governor: Arc<ResourceGovernor>,
    kind: ResourceKind,
    foreground: bool,
}

impl<A> GovernedProcessLaunchAdapter<A> {
    pub fn new(
        inner: A,
        governor: Arc<ResourceGovernor>,
        kind: ResourceKind,
        foreground: bool,
    ) -> Self {
        Self {
            inner,
            governor,
            kind,
            foreground,
        }
    }
}

#[async_trait::async_trait]
impl<A> rightkit_sandbox::execution::ProcessLaunchAdapter for GovernedProcessLaunchAdapter<A>
where
    A: rightkit_sandbox::execution::ProcessLaunchAdapter,
{
    async fn spawn(
        &self,
        spec: rightkit_sandbox::execution::CommandLaunchSpec,
    ) -> Result<
        Box<dyn rightkit_sandbox::execution::ManagedChild>,
        rightkit_sandbox::execution::EffectExecutionError,
    > {
        let admission = reserve_with_governor(
            &self.governor,
            self.kind,
            ServiceScope::Workspace(spec.context.workspace_root.clone()),
            self.foreground,
        )
        .map_err(|_| rightkit_sandbox::execution::EffectExecutionError::ResourceLimitsMissing)?;

        let child = self.inner.spawn(spec).await?;
        Ok(Box::new(GovernedManagedChild {
            child,
            _admission: admission,
        }))
    }

    async fn spawn_channel(
        &self,
        spec: rightkit_sandbox::execution::CommandLaunchSpec,
        channel: rightkit_sandbox::execution::ExecutionChannel,
    ) -> Result<
        Box<dyn rightkit_sandbox::execution::ManagedChild>,
        rightkit_sandbox::execution::EffectExecutionError,
    > {
        let admission = reserve_with_governor(
            &self.governor,
            self.kind,
            ServiceScope::Workspace(spec.context.workspace_root.clone()),
            self.foreground,
        )
        .map_err(|_| rightkit_sandbox::execution::EffectExecutionError::ResourceLimitsMissing)?;

        let child = self.inner.spawn_channel(spec, channel).await?;
        Ok(Box::new(GovernedManagedChild {
            child,
            _admission: admission,
        }))
    }
}

/// Existing process producers use their current sandbox adapter through this
/// required admission seam. Denial, including missing composition, occurs
/// before the inner adapter is invoked; permits belong to the returned child.
pub async fn spawn_with_process_authority<A>(
    inner: &A,
    spec: rightkit_sandbox::execution::CommandLaunchSpec,
    kind: ResourceKind,
    foreground: bool,
) -> Result<
    Box<dyn rightkit_sandbox::execution::ManagedChild>,
    rightkit_sandbox::execution::EffectExecutionError,
>
where
    A: rightkit_sandbox::execution::ProcessLaunchAdapter + ?Sized,
{
    spawn_with_process_authority_channel(
        inner,
        spec,
        rightkit_sandbox::execution::ExecutionChannel::Pipe,
        kind,
        foreground,
    )
    .await
}

/// Channel-aware form of the one process authority. Resource admission is
/// deliberately acquired before either pipe or PTY creation, so a denied PTY
/// request cannot allocate a ConPTY/openpty handle or spawn a child first.
pub async fn spawn_with_process_authority_channel<A>(
    inner: &A,
    spec: rightkit_sandbox::execution::CommandLaunchSpec,
    channel: rightkit_sandbox::execution::ExecutionChannel,
    kind: ResourceKind,
    foreground: bool,
) -> Result<
    Box<dyn rightkit_sandbox::execution::ManagedChild>,
    rightkit_sandbox::execution::EffectExecutionError,
>
where
    A: rightkit_sandbox::execution::ProcessLaunchAdapter + ?Sized,
{
    let admission = reserve_process(
        kind,
        ServiceScope::Workspace(spec.context.workspace_root.clone()),
        foreground,
    )
    .map_err(|_| rightkit_sandbox::execution::EffectExecutionError::ResourceLimitsMissing)?;

    let child = inner.spawn_channel(spec, channel).await?;
    Ok(Box::new(GovernedManagedChild {
        child,
        _admission: admission,
    }))
}

struct GovernedManagedChild {
    child: Box<dyn rightkit_sandbox::execution::ManagedChild>,
    _admission: ProcessAdmission,
}

#[async_trait::async_trait]
impl rightkit_sandbox::execution::ManagedChild for GovernedManagedChild {
    fn pid(&self) -> Option<u32> {
        self.child.pid()
    }

    fn sandbox_proof(&self) -> Option<rightkit_sandbox::execution::SandboxProcessProof> {
        self.child.sandbox_proof()
    }

    fn execution_channel(&self) -> rightkit_sandbox::execution::ExecutionChannel {
        self.child.execution_channel()
    }

    fn start_kill(&mut self) -> bool {
        self.child.start_kill()
    }

    fn take_stdin(&mut self) -> Option<Pin<Box<dyn AsyncWrite + Send>>> {
        self.child.take_stdin()
    }

    fn take_stdout(&mut self) -> Option<Pin<Box<dyn AsyncRead + Send>>> {
        self.child.take_stdout()
    }

    fn take_stderr(&mut self) -> Option<Pin<Box<dyn AsyncRead + Send>>> {
        self.child.take_stderr()
    }

    fn resize_pty(
        &mut self,
        size: rightkit_sandbox::execution::PtySize,
    ) -> Result<(), rightkit_sandbox::execution::EffectExecutionError> {
        self.child.resize_pty(size)
    }

    async fn wait(&mut self) -> Result<i32, rightkit_sandbox::execution::EffectExecutionError> {
        self.child.wait().await
    }

    async fn cancel(&mut self) -> Result<(), rightkit_sandbox::execution::EffectExecutionError> {
        self.child.cancel().await
    }
}
