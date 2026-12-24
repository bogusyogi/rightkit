//! The social channel store: one SQLite database whose tables are changed only by one numbered migration
//! list ([`ChannelStore`], [`SCHEMA_VERSION`]), and verified backup and restore of that database
//! ([`StoreBackups`]).
//!
//! The crate names no product. The application passes its file names, format strings, engine version and the
//! one publish-job-table step; errors are [`Fail`], a stable code plus a message.

mod backup;
mod digest;
mod open;
mod records;
mod restore;
mod schema;
mod tables;
#[cfg(test)]
mod tables_tests;
#[cfg(test)]
mod tests;
mod triggers;
mod wire;

pub use backup::{StoreBackups, METHODS, WRITE_METHODS};
pub use open::ChannelStore;
pub use rightkit_social_publish::Fail;
pub use schema::{JobTableStep, SCHEMA_VERSION};
pub use tables::{StoreSql, Tables};
pub use wire::{
    StoreBackupInput, StoreBackupManifest, StoreBackupOutput, StoreBackupVerifyInput,
    StoreBackupVerifyOutput, StoreRestoreInput, StoreRestoreOutput, StoreRestoreReceipt,
    StoreRestoreReceiptsOutput,
};
