//! Facade: the implementation is `rightkit_agent_tools_fs::read_file`; the value of
//! [`ReadFileTool`] carries this crate's output recovery and sandbox adapter.

pub use rightkit_agent_tools_fs::read_file::*;

/// The `read_file` tool, reading stored command output and parsing rich files in the sandbox.
#[allow(non_upper_case_globals)]
pub const ReadFileTool: ReadFileTool = ReadFileTool::with_host(crate::file_tool_host::FILE_TOOL_HOST);
