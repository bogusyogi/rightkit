// Donor-internal helpers take explicit per-parameter contexts; keep the
// original signatures rather than reshaping the donated code.
#![allow(clippy::too_many_arguments)]

mod blend_mode;
mod compositor;
pub mod effects;
mod frame;
pub mod gpu;
pub mod masks;
mod texture_pool;
mod texture_store;

pub use blend_mode::BlendMode;
pub use compositor::{Compositor, CompositorError, RenderFrameOptions};
pub use frame::{
    CanvasClearDescriptor, CanvasTextureDescriptor, EffectPassDescriptor,
    EffectUniformValueDescriptor, FrameDescriptor, FrameItemDescriptor, LayerDescriptor,
    LayerMaskDescriptor, QuadTransformDescriptor,
};

#[cfg(test)]
mod tests {
    /// CPU-side check: every WGSL shader the compositor ships parses and validates
    /// (naga, the shader front end wgpu itself uses). No GPU is needed.
    fn validate(name: &str, source: &str) {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|e| panic!("{name} does not parse: {}", e.emit_to_string(source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{name} does not validate: {e:?}"));
    }

    #[test]
    fn every_shader_parses_and_validates() {
        let fullscreen = include_str!("gpu/shaders/fullscreen.wgsl");
        for (name, source) in [
            ("fullscreen", fullscreen),
            ("blit", include_str!("gpu/shaders/blit.wgsl")),
            (
                "gaussian_blur",
                include_str!("effects/shaders/gaussian_blur.wgsl"),
            ),
            ("jfa_init", include_str!("masks/shaders/jfa_init.wgsl")),
            ("jfa_step", include_str!("masks/shaders/jfa_step.wgsl")),
            (
                "jfa_distance",
                include_str!("masks/shaders/jfa_distance.wgsl"),
            ),
            ("layer", include_str!("shaders/layer.wgsl")),
            ("blend", include_str!("shaders/blend.wgsl")),
            ("mask", include_str!("shaders/mask.wgsl")),
        ] {
            // Some fragment shaders are compiled after the shared fullscreen vertex stage.
            if naga::front::wgsl::parse_str(source).is_ok() {
                validate(name, source);
            } else {
                validate(name, &format!("{fullscreen}\n{source}"));
            }
        }
    }
}
