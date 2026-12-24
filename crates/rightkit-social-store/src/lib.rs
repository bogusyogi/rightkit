//! The social channel store: one SQLite database whose tables are changed only by one numbered migration
//! list ([`ChannelStore`], [`SCHEMA_VERSION`]), and verified backup and restore of that database
//! ([`StoreBackups`]). [`ContentPlanStore`] is the SQL side of rightkit-content-plan.
//!
//! The crate names no product. The application passes its file names, format strings, engine version and the
//! one publish-job-table step; errors are [`Fail`], a stable code plus a message.

mod backup;
mod content_plan;
mod open;
mod restore;
mod schema;
#[cfg(test)]
mod tests;
mod wire;

pub use backup::{StoreBackups, METHODS, WRITE_METHODS};
pub use content_plan::{ContentPlanStore, StoreHost};
pub use open::ChannelStore;
pub use rightkit_social_publish::Fail;
pub use schema::{JobTableStep, SCHEMA_VERSION};
pub use wire::{
    StoreBackupInput, StoreBackupManifest, StoreBackupOutput, StoreBackupVerifyInput,
    StoreBackupVerifyOutput, StoreRestoreInput, StoreRestoreOutput, StoreRestoreReceipt,
    StoreRestoreReceiptsOutput,
};
