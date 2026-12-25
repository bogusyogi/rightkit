//! ASR-facing audio conditioning: `rightkit-dictation-core` owns the code, so every app feeds
//! Parakeet the same front end.

pub use rightkit_dictation_core::audio_conditioning::{condition_for_asr, rms};
