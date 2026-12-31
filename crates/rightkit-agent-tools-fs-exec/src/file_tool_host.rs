//! What this crate passes into the file tools: its stored command output and its sandbox adapter.

use rightkit_agent_tools_fs::FileToolHost;

#[cfg(feature = "host")]
pub(crate) const FILE_TOOL_HOST: FileToolHost = FileToolHost {
    launch_adapter: || std::sync::Arc::new(crate::shell::NativeCommandSandboxAdapter),
    output_alias: crate::shell::shell_output_alias,
    recovery_unavailable: |path, session_id| {
        crate::shell::shell_output_recovery_unavailable(path, session_id)
            .map(|reason| reason.label())
    },
};

#[cfg(not(feature = "host"))]
pub(crate) const FILE_TOOL_HOST: FileToolHost = FileToolHost::UNHOSTED;
