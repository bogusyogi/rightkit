//! What the file tools need from the process-execution side, passed in as a value: the recovery of
//! stored command output and the sandboxed launch of a helper process. The execution crate owns the
//! concrete implementations.

#[cfg(feature = "host")]
use rightkit_sandbox::execution::ProcessLaunchAdapter;
#[cfg(feature = "host")]
use std::path::{Path, PathBuf};
#[cfg(feature = "host")]
use std::sync::Arc;

#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct FileToolHost {
    /// The sandboxed launch adapter for the rich-file parser process.
    #[cfg(feature = "host")]
    pub launch_adapter: fn() -> Arc<dyn ProcessLaunchAdapter>,
    /// The stored command output a short `shell-output/<name>.txt` path names, if it names one.
    #[cfg(feature = "host")]
    pub output_alias: fn(&str, &Path, &str) -> Option<PathBuf>,
    /// Why a stored command output of this session cannot be read, if it cannot.
    #[cfg(feature = "host")]
    pub recovery_unavailable: fn(&Path, &str) -> Option<&'static str>,
}

#[cfg(test)]
impl FileToolHost {
    /// For this crate's tests, which have no stored command output and launch no helper.
    pub(crate) const TEST: Self = Self {
        #[cfg(feature = "host")]
        launch_adapter: || unreachable!("no test of this crate launches a helper process"),
        #[cfg(feature = "host")]
        output_alias: |_, _, _| None,
        #[cfg(feature = "host")]
        recovery_unavailable: |_, _| None,
    };
}

/// Declares the unit struct `$name`: the `read_file` tool with `$host` as its
/// [`FileToolHost`]. Every `Tool` method `HostedReadFileTool` overrides is forwarded.
#[doc(hidden)]
#[macro_export]
macro_rules! read_file_tool {
    ($name:ident, $host:expr) => {
        pub struct $name;

        impl $name {
            fn hosted() -> &'static $crate::read_file::HostedReadFileTool {
                static HOSTED: $crate::read_file::HostedReadFileTool =
                    $crate::read_file::HostedReadFileTool::with_host($host);
                &HOSTED
            }
        }

        #[::async_trait::async_trait]
        impl ::rightkit_agent_tool_spi::tool_trait::Tool for $name {
            fn name(&self) -> &str {
                ::rightkit_agent_tool_spi::tool_trait::Tool::name(Self::hosted())
            }

            fn is_read_only(&self) -> bool {
                ::rightkit_agent_tool_spi::tool_trait::Tool::is_read_only(Self::hosted())
            }

            fn description(&self) -> &str {
                ::rightkit_agent_tool_spi::tool_trait::Tool::description(Self::hosted())
            }

            fn input_schema(&self) -> ::serde_json::Value {
                ::rightkit_agent_tool_spi::tool_trait::Tool::input_schema(Self::hosted())
            }

            async fn execute(
                &self,
                args: ::serde_json::Value,
                ctx: &::rightkit_agent_tool_spi::context::ToolContext,
            ) -> ::rightkit_agent_tool_spi::tool_trait::ToolResult {
                ::rightkit_agent_tool_spi::tool_trait::Tool::execute(Self::hosted(), args, ctx)
                    .await
            }
        }
    };
}
