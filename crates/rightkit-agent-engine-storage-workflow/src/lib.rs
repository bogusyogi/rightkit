//! Workflow persistence of `rightkit-agent-engine-storage`: the journal writer, repository and
//! trigger writers, over one borrowed SQLite connection. The schema, migrations and connection
//! stay in the storage crate, which re-exports these names; apps depend on that crate.

#[doc(hidden)]
pub mod error;
#[cfg(feature = "workflow")]
mod workflow;

pub use error::{set_product_name, Result, StorageError};
#[cfg(feature = "workflow")]
pub use workflow::*;
