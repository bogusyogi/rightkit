//! Capture-side conditioning of PCM before ASR: `rightkit-vad` owns the code.

pub use rightkit_vad::conditioning::{condition_for_asr, rms};
