//! Facade: the implementation is `rightkit_agent_tools_fs::read_file`; [`ReadFileTool`] carries
//! this crate's output recovery and sandbox adapter.

pub use rightkit_agent_tools_fs::read_file::*;

rightkit_agent_tools_fs::read_file_tool!(ReadFileTool, crate::file_tool_host::FILE_TOOL_HOST);
