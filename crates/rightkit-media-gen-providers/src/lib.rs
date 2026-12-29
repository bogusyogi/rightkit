//! Cloud provider adapters and the fal upload path of `rightkit-media-gen`. Hosts depend on `rightkit-media-gen`.

pub mod fal_storage;
pub mod providers;

#[cfg(test)]
use rightkit_media_gen_core::test_store;
use rightkit_media_gen_core::{
    caller_path, capabilities, catalogue, credentials, host, library, store, Context, GenError,
    GenResult,
};
