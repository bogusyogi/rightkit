//! The provider contract (from `rightkit-media-gen-core`), every adapter and the registry.

pub use rightkit_media_gen_core::providers::*;
pub use rightkit_media_gen_local::providers::{
    local_blender, local_image, local_lipsync, local_wan2gp, musicgen, qts, realesrgan,
};
pub use rightkit_media_gen_providers::providers::{
    elevenlabs, evolink, fal, google, heygen, higgsfield, muapi, nanobanana, openai, replicate,
    wavespeed,
};

/// Production adapters.
pub fn registry() -> Vec<Box<dyn Provider>> {
    vec![
        Box::new(fal::Fal::new(
            &base_url_override("RIGHTKIT_FAL_QUEUE_BASE", fal::QUEUE_BASE),
            &base_url_override("RIGHTKIT_FAL_REST_BASE", fal::REST_BASE),
        )),
        Box::new(elevenlabs::ElevenLabs::new(&base_url_override(
            "RIGHTKIT_ELEVENLABS_BASE",
            elevenlabs::BASE,
        ))),
        Box::new(nanobanana::NanoBanana::new(&base_url_override(
            "RIGHTKIT_NANOBANANA_BASE",
            nanobanana::BASE,
        ))),
        Box::new(wavespeed::WaveSpeed::new(&base_url_override(
            "RIGHTKIT_WAVESPEED_BASE",
            wavespeed::BASE,
        ))),
        Box::new(heygen::HeyGen::new(&base_url_override(
            "RIGHTKIT_HEYGEN_BASE",
            heygen::BASE,
        ))),
        Box::new(qts::LocalQts::new()),
        Box::new(local_image::LocalImage::new()),
        Box::new(local_blender::LocalBlender::new()),
        Box::new(local_lipsync::LocalLipsync::new()),
        Box::new(local_wan2gp::LocalWan2Gp::new()),
        Box::new(realesrgan::RealEsrgan::new()),
        Box::new(musicgen::LocalMusicGen::new()),
        Box::new(evolink::Evolink::new(&base_url_override(
            "RIGHTKIT_EVOLINK_BASE",
            evolink::BASE,
        ))),
        Box::new(openai::OpenAi::new(&base_url_override(
            "RIGHTKIT_OPENAI_BASE",
            openai::BASE,
        ))),
        Box::new(google::Google::new(&base_url_override(
            "RIGHTKIT_GOOGLE_BASE",
            google::BASE,
        ))),
        Box::new(replicate::Replicate::new(&base_url_override(
            "RIGHTKIT_REPLICATE_BASE",
            replicate::BASE,
        ))),
        Box::new(higgsfield::Higgsfield::new(&base_url_override(
            "RIGHTKIT_HIGGSFIELD_BASE",
            higgsfield::BASE,
        ))),
        Box::new(muapi::Muapi::new(&base_url_override(
            "RIGHTKIT_MUAPI_BASE",
            muapi::BASE,
        ))),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str) -> serde_json::Value {
        let all: Vec<_> = registry().iter().flat_map(|p| p.models().iter()).collect();
        serde_json::to_value(all.into_iter().find(|m| m.model == id).unwrap()).unwrap()
    }

    #[test]
    fn models_advertise_structured_durations() {
        let veo = model("fal-ai/veo3.1/fast");
        assert_eq!(veo["durations_s"], serde_json::json!([4, 6, 8]));
        assert_eq!(veo["default_duration_s"], 4);
        assert!(veo.get("min_duration_s").is_none());
        let kling = model("kling-3-pro");
        assert_eq!(
            (
                kling["min_duration_s"].as_u64(),
                kling["max_duration_s"].as_u64()
            ),
            (Some(3), Some(15))
        );
        assert!(kling.get("durations_s").is_none());
        assert_eq!(model("wan-ultra")["durations_s"], serde_json::json!([5, 8]));
        let image = model("fal-ai/flux-2/klein/9b");
        assert!(image.get("durations_s").is_none() && image.get("min_duration_s").is_none());
    }
}
