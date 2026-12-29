//! The provider contract (from `rightkit-media-gen-core`) and this crate's adapters.

pub use rightkit_media_gen_core::providers::*;

pub mod local_blender;
pub mod local_image;
pub mod local_lipsync;
pub mod local_wan2gp;
pub mod musicgen;
pub mod qts;
pub mod realesrgan;
