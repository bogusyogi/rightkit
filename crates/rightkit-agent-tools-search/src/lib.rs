//! Workspace search and symbol lookup, independent of the Git tools.

pub mod list_files;
pub mod search;
pub mod symbol_index;
pub mod symbol_lookup;

pub(crate) use rightkit_agent_syntax as syntax;
pub(crate) use rightkit_agent_tool_spi::{
    context, harness_options, output_compaction, tool_options, tool_trait,
};
pub(crate) use rightkit_agent_tools_fs_exec::read_file;
