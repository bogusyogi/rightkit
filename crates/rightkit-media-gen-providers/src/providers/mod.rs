//! The provider contract (from `rightkit-media-gen-core`) and this crate's adapters.

pub use rightkit_media_gen_core::providers::*;

pub mod elevenlabs;
pub mod evolink;
pub mod fal;
pub mod google;
pub mod heygen;
pub mod higgsfield;
pub mod muapi;
pub mod nanobanana;
pub mod openai;
pub mod replicate;
pub mod wavespeed;

#[cfg(test)]
mod tests {
    use super::*;

    /// The catalogue refuses to redefine these ids, so they must match the adapter tables.
    #[test]
    fn core_builtin_ids_match_the_adapter_tables() {
        let fal = fal::Fal::new(fal::QUEUE_BASE, fal::REST_BASE);
        assert_eq!(
            fal.models()
                .iter()
                .filter(|m| fal::is_builtin(m.model))
                .count(),
            FAL_BUILTIN_MODELS.len()
        );
        assert!(FAL_BUILTIN_MODELS.iter().all(|m| fal::is_builtin(m)));
        let wavespeed = wavespeed::WaveSpeed::new(wavespeed::BASE);
        assert_eq!(
            wavespeed
                .models()
                .iter()
                .filter(|m| wavespeed::is_builtin(m.model))
                .count(),
            WAVESPEED_BUILTIN_MODELS.len()
        );
        assert!(WAVESPEED_BUILTIN_MODELS
            .iter()
            .all(|m| wavespeed::is_builtin(m)));
    }
}
