//! Cloud provider adapters and the fal upload path of `rightkit-media-gen`. Hosts depend on `rightkit-media-gen`.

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

pub mod fal_storage;
pub mod providers;

#[cfg(test)]
use rightkit_media_gen_core::test_store;
use rightkit_media_gen_core::{
    caller_path, capabilities, catalogue, credentials, host, library, store, Context, GenError,
    GenResult,
};
