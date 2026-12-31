use std::sync::Arc;

/// Host-composed MCP child-process launcher shared by daemon reloads and the
/// inline MCP execution host. Callers fail closed when resource authority is
/// unavailable; no presentation surface gets a native-launch fallback.
pub fn governed_mcp_process_launcher(
) -> Result<Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter>, String> {
    let governor =
        rightkit_agent_coding_tools::process_resource_authority::require_process_resource_governor(
        )
        .map_err(|error| format!("MCP process authority unavailable: {error}"))?;
    Ok(Arc::new(
        rightkit_agent_coding_tools::process_resource_authority::GovernedProcessLaunchAdapter::new(
            // MCP callers declare confinement through ProcessLaunchContext.
            // Honor normal-mode launches & fail closed for required sandboxing.
            rightkit_agent_coding_tools::process_launch::LocalProcessLaunchAdapter,
            governor,
            rightkit_agent_coding_tools::process_resource_authority::ResourceKind::Mcp,
            true,
        ),
    ))
}

/// Host-composed launcher for plugin child processes. The native adapter keeps
/// delivery sandbox preparation intact; governor admission remains attached to
/// returned child until wait/cancel/drop completes.
pub fn governed_child_process_launcher(
) -> Result<Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter>, String> {
    governed_launcher(rightkit_agent_coding_tools::shell::NativeCommandSandboxAdapter)
}

/// [`governed_child_process_launcher`] whose confined child may write `folders`, each a resolved path
/// and one of them the sandbox root: refused when a link took the place of one. `named` is one more
/// folder, which a person named; Windows grants none.
pub fn governed_child_process_launcher_settled(
    folders: Vec<std::path::PathBuf>,
    named: Option<&std::path::Path>,
) -> Result<Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter>, String> {
    let adapter = rightkit_agent_coding_tools::shell::WriteGrantSandboxAdapter::settled(folders);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(folder) = named {
        return governed_launcher(adapter.granting(folder));
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    if named.is_some() {
        return Err("a folder outside the workspace cannot be granted here".to_string());
    }
    governed_launcher(adapter)
}

fn governed_launcher(
    adapter: impl rightkit_sandbox::execution::ProcessLaunchAdapter + 'static,
) -> Result<Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter>, String> {
    let governor =
        rightkit_agent_coding_tools::process_resource_authority::require_process_resource_governor(
        )
        .map_err(|error| format!("child-process authority unavailable: {error}"))?;
    Ok(Arc::new(
        rightkit_agent_coding_tools::process_resource_authority::GovernedProcessLaunchAdapter::new(
            adapter,
            governor,
            rightkit_agent_coding_tools::process_resource_authority::ResourceKind::ChildProcess,
            true,
        ),
    ))
}
