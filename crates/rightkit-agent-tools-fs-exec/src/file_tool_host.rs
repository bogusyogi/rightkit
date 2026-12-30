//! What this crate passes into the file tools: its stored command output and its sandbox adapter.

use rightkit_agent_tools_fs::FileToolHost;

pub(crate) const FILE_TOOL_HOST: FileToolHost = FileToolHost {
    #[cfg(feature = "host")]
    launch_adapter: || std::sync::Arc::new(crate::shell::NativeCommandSandboxAdapter),
    #[cfg(feature = "host")]
    output_alias: crate::shell::shell_output_alias,
    #[cfg(feature = "host")]
    recovery_unavailable: |path, session_id| {
        crate::shell::shell_output_recovery_unavailable(path, session_id)
            .map(|reason| reason.label())
    },
};
