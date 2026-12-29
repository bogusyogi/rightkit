//! Generation core: provider adapters, durable jobs (§4.3), the
//! spend ledger (§4.2), credentials (OS keychain), and result descriptors
//! (§4.4). A Rust host drives it through the typed API in [`typed`]
//! ([`typed::GenerateRequest`] to a job to [`typed::Asset`]s); an engine CLI or app sidecar
//! answers JSON commands through [`api`]. Both are the same path.
// Provider adapters are ported as written; these style lints would only churn the moved code.
#![allow(
    clippy::too_many_arguments,
    clippy::needless_range_loop,
    clippy::slow_vector_initialization,
    clippy::repeat_vec_with_capacity,
    clippy::large_enum_variant,
    clippy::type_complexity,
    // JobStore read/write closures return rightkit-job-queue's JobResult and GenError carries structured details by design;
    // both crates allow this lint for the same reason (rightkit-job-queue lib.rs).
    clippy::result_large_err
)]

pub mod api;
pub mod avatars;
#[cfg(test)]
mod caller_path_tests;
pub mod import;
pub mod jobs;
pub mod media_commands;
pub mod providers;
pub mod reference;
pub mod reference_run;
pub mod reference_sources;
pub mod routing;
pub mod runner;
pub mod stock;
pub mod typed;
pub mod voices;

#[cfg(test)]
use rightkit_media_gen_core::test_store;
pub use rightkit_media_gen_core::{
    balances, caller_path, capabilities, catalogue, credentials, descriptor, entitlement, gallery,
    host, lease, ledger, library, provenance, qts, search, store,
};
pub use rightkit_media_gen_core::{
    onnxruntime_report, set_context_factory, Context, GenError, GenResult, OnnxRuntimeReport,
    DEFAULT_DB_FILE_NAME,
};
pub use rightkit_media_gen_providers::fal_storage;
