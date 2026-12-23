// Shared native CoreML.framework bridge (Apple Silicon / ANE).
//
// Generic `MLModel`/`MLMultiArray` plumbing reused by every on-device CoreML
// engine — Parakeet TDT (`coreml_asr`) and WhisperKit (`whisper_coreml`).
// Pure Rust on `objc2-core-ml`; no Swift, no subprocess.
//
// THE load-bearing subtlety: CoreML prediction outputs are NOT guaranteed
// C-contiguous — they can carry arbitrary element strides. `read_f16` gathers
// through `MLMultiArray.strides()`; reading `dataPointer` linearly would
// scramble the layout (and min/max/mean wouldn't reveal it). See
// docs/ARCHITECTURE.md.
#![allow(deprecated)]

mod stage;

// `MLMultiArray` construction, writes and stride-aware reads have one owner.
pub use rightkit_asr::whisper::coreml::{
    f16_set, i32_set, ml_f16, ml_f32, ml_i32, read_f16, read_f32,
};
pub(crate) use stage::inference_lease;
pub(crate) use stage::{clear_evaluator_output_backings, set_evaluator_output_backings};
pub use stage::{exception_bridge_smoke, nserr, Stage};

#[cfg(test)]
mod tests {
    use super::{f16_set, ml_f16, ml_i32};

    #[test]
    fn more_data_than_the_shape_holds_is_refused() {
        assert!(ml_i32(&[1], &[1, 2]).is_err());
    }

    #[test]
    #[should_panic(expected = "out of")]
    fn a_write_past_the_end_panics() {
        if let Ok(arr) = ml_f16(&[1], &[0.0]) {
            f16_set(&arr, 1, 0.0);
        }
    }
}
