//! memory_save — the tool is `rightkit-memory-client`'s. This host keeps no provenance table
//! (contract rules 16 and 45), so it takes the form without one.

use rightkit_memory_client::backend::MemoryBackend;
use std::sync::Arc;

pub(crate) struct MemorySaveTool;

impl MemorySaveTool {
    #[allow(clippy::new_ret_no_self)]
    pub(crate) fn new(
        memory: Arc<dyn MemoryBackend>,
        workspace_root: &str,
    ) -> rightkit_memory_client::memory_save_tool::MemorySaveTool {
        rightkit_memory_client::memory_save_tool::MemorySaveTool::without_provenance(
            memory,
            workspace_root,
        )
    }
}
