/// Result returned by the shared manual/automatic context-compaction path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionOutcome {
    pub compacted: bool,
    pub summary: String,
    pub dropped_count: usize,
    pub archive: Option<crate::compaction_archive::CompactionArchiveReceipt>,
}
