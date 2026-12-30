//! The coding tools for reading, editing and patching files.
//!
//! Part of `rightkit-agent-coding-tools`, which re-exports everything here; use that crate.

pub mod apply_patch;
pub mod edit_file;
pub mod edit_helpers;
#[cfg(feature = "host")]
pub mod edited_format;
pub mod file_lifecycle;
mod host;
pub mod line_edit;
pub mod multi_edit;
pub mod read_file;
#[cfg(feature = "host")]
pub mod rich_parser_worker;
#[doc(hidden)]
pub use rightkit_agent_syntax as syntax;
pub mod test_change_flag;
pub mod undo_edit;
pub mod write_file;

#[doc(hidden)]
pub use host::FileToolHost;

pub(crate) use rightkit_agent_tool_spi::{
    context, durable_write, effect_receipt_store, file_service, harness_options, lsp_notify,
    observed_version, output_compaction, path_access, tool_options, tool_trait,
};
