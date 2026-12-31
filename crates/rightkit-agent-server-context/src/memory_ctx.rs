//! What the memory routes hold in place of the whole daemon state.

use std::sync::Arc;

use rightkit_memory_client::backend::MemoryBackend;
use rightkit_memory_client::consolidation_status::ConsolidationStatusState;

#[derive(Clone)]
pub struct MemoryCtx {
    pub memory_backend: Arc<dyn MemoryBackend>,
    pub memory_consolidation_status: ConsolidationStatusState,
}
