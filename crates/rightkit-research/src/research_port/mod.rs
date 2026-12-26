//! Faithful Rust port of `src/lib/research-core/*.py` (packet P2-research).
//!
//! Owned entirely by this packet. The Python source is `src/lib/research-core/*.py`.

pub mod citecheck;
pub mod common;
pub mod contradictions;
pub mod effects;
pub mod failure_taxonomy;
pub mod independence;
pub mod ledger;
pub mod meter;
pub mod patch_guard;
pub mod patcher;
pub mod pyval;
pub mod query;
pub mod retraction;
pub mod stopping;

pub use common::{append_jsonl, atomic_write_json, atomic_write_text, sha256_text, today, utc_now};
pub use effects::{is_external, is_worker};
pub use failure_taxonomy::classify;
pub use query::persist as query_persist;
pub use stopping::{decide, StoppingDecision, StoppingInput};
