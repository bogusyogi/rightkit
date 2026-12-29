//! On-device provider adapters (sd.cpp, Blender, lip-sync, Wan2GP, MusicGen, Real-ESRGAN, QTS) of `rightkit-media-gen`. Hosts depend on `rightkit-media-gen`.

pub mod providers;

#[cfg(test)]
use rightkit_media_gen_core::test_store;
use rightkit_media_gen_core::{caller_path, capabilities, host, jobs, qts, store, Context};
