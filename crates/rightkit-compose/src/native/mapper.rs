//! Snapshot -> `FrameDescriptor` mapper.
//!
//! Produces the compositor's frame descriptor plus the list of textures the
//! frame-transport layer must supply. The mapper is pure: it never touches the
//! GPU, which keeps timing/mapping tests deterministic and host-independent.

use thiserror::Error;

use crate as rk;
use rightkit_compositor::{
    BlendMode, CanvasClearDescriptor, EffectPassDescriptor, FrameDescriptor, FrameItemDescriptor,
    LayerDescriptor, QuadTransformDescriptor,
};
use rightkit_timeline::{SourceId, Ticks};

use crate::native::base_eval::{self, ActiveBase};
use crate::native::snapshot::{ClipVisual, ComposeSnapshot, LayerTransform};

/// Effect shaders the adapted compositor actually builds pipelines for.
/// Anything else is rejected — never silently approximated.
pub const SUPPORTED_EFFECT_SHADERS: &[&str] = &["gaussian-blur"];

#[derive(Debug, Error)]
pub enum ComposeError {
    #[error("frame {0} is outside the plan's {1} frames")]
    OutOfRange(i64, i64),
    #[error("clip '{clip_id}': {reason}")]
    UnsupportedVisual { clip_id: String, reason: String },
    #[error(
        "clip '{clip_id}': effect shader '{shader}' is not supported (supported: gaussian-blur)"
    )]
    UnsupportedEffect { clip_id: String, shader: String },
    #[error(
        "clip '{clip_id}': mask '{mask}' declared but no mask source exists in the evaluated model"
    )]
    UnsupportedMask { clip_id: String, mask: String },
    #[error("clip '{clip_id}': blend mode '{mode}' is not a recognized compositor blend mode")]
    UnsupportedBlendMode { clip_id: String, mode: String },
    #[error("clip '{clip_id}': transitions are not part of the evaluated model (contiguous ripple only)")]
    UnsupportedTransition { clip_id: String },
    #[error("clip '{clip_id}': invalid visual: {reason}")]
    InvalidVisual { clip_id: String, reason: String },
    #[error("overlay '{0}' references a source the plan does not know")]
    UnknownSource(String),
    #[error("texture request failed: {0}")]
    Transport(String),
}

/// What the frame-transport layer must materialize for a texture id.
/// Decoder/cache ownership stays outside this crate; this is the contract.
#[derive(Debug, Clone, PartialEq)]
pub enum TextureRequirement {
    /// A decoded source frame. `source_time` is the exact tick to decode;
    /// `quality_scale` is the decode-size scale for preview tiers.
    SourceFrame {
        texture_id: String,
        input: usize,
        source: SourceId,
        source_time: Ticks,
        quality_scale: f32,
        /// Source window to sample, as fractions of the source frame.
        /// `Rect::FULL` means the whole frame.
        crop: rk::Rect,
    },
    /// A title raster at full output dimensions (alpha-premultiplied RGBA),
    /// produced by the title rasterizer, not by this adapter.
    RasterizedTitle {
        texture_id: String,
        overlay_id: String,
    },
}

impl TextureRequirement {
    pub fn texture_id(&self) -> &str {
        match self {
            Self::SourceFrame { texture_id, .. } | Self::RasterizedTitle { texture_id, .. } => {
                texture_id
            }
        }
    }
}

/// One output frame's compositor input plus its transport requirements.
#[derive(Debug)]
pub struct ComposedFrame {
    /// Output frame index under the plan's fps.
    pub frame_index: i64,
    /// Output-time position of the frame's start, in ticks (shared rounding).
    pub start: Ticks,
    pub descriptor: FrameDescriptor,
    pub requirements: Vec<TextureRequirement>,
}

fn source_texture_id(input: usize, source_time: Ticks, scale: f32, crop: rk::Rect) -> String {
    // Identity: which source frame, at which decode quality, through which
    // crop window. Two clips of the same source at the same source time share
    // one texture (dedup is correct: the texture is content, not placement).
    if crop == rk::Rect::FULL {
        format!("src:{input}:t{}:q{:.3}", source_time.0, scale)
    } else {
        format!(
            "src:{input}:t{}:q{:.3}:c{:.6},{:.6},{:.6},{:.6}",
            source_time.0, scale, crop.x, crop.y, crop.width, crop.height
        )
    }
}

fn title_texture_id(overlay_id: &str) -> String {
    format!("title:{overlay_id}")
}

fn parse_blend_mode(clip_id: &str, mode: &str) -> Result<BlendMode, ComposeError> {
    let unsupported = || ComposeError::UnsupportedBlendMode {
        clip_id: clip_id.to_string(),
        mode: mode.to_string(),
    };
    // The donor serde repr is kebab-case.
    serde_plain_name(mode).ok_or_else(unsupported)
}

fn serde_plain_name(mode: &str) -> Option<BlendMode> {
    Some(match mode {
        "normal" => BlendMode::Normal,
        "darken" => BlendMode::Darken,
        "multiply" => BlendMode::Multiply,
        "color-burn" => BlendMode::ColorBurn,
        "lighten" => BlendMode::Lighten,
        "screen" => BlendMode::Screen,
        "plus-lighter" => BlendMode::PlusLighter,
        "color-dodge" => BlendMode::ColorDodge,
        "overlay" => BlendMode::Overlay,
        "soft-light" => BlendMode::SoftLight,
        "hard-light" => BlendMode::HardLight,
        "difference" => BlendMode::Difference,
        "exclusion" => BlendMode::Exclusion,
        "hue" => BlendMode::Hue,
        "saturation" => BlendMode::Saturation,
        "color" => BlendMode::Color,
        "luminosity" => BlendMode::Luminosity,
        _ => return None,
    })
}

/// True when a clip's visuals are the identity: a held frame of such a clip
/// is the clip's own frame, so a cross-fade may start from it.
pub(crate) fn is_plain_visual(visual: &ClipVisual) -> bool {
    visual.opacity == 1.0
        && visual.transform.is_none()
        && visual.transform_keys.is_empty()
        && !matches!(visual.crop, Some(c) if !c.is_full())
        && visual.crop_keys.is_empty()
        && visual.opacity_keys.is_empty()
        && visual.blend_mode.is_none()
        && visual.mask.is_none()
        && visual.effect_groups.is_empty()
}

/// Returns the clip's visual parameters (defaults when absent) plus its
/// validated blend mode, after rejecting every unsupported feature.
fn validate_visuals<'a>(
    clip_id: &str,
    snapshot: &'a ComposeSnapshot,
) -> Result<(&'a crate::native::snapshot::ClipVisual, BlendMode), ComposeError> {
    static DEFAULT: std::sync::OnceLock<crate::native::snapshot::ClipVisual> =
        std::sync::OnceLock::new();
    let visual = snapshot
        .visuals
        .get(clip_id)
        .unwrap_or_else(|| DEFAULT.get_or_init(Default::default));
    if visual.transform.is_some() && !visual.transform_keys.is_empty() {
        return Err(ComposeError::UnsupportedVisual {
            clip_id: clip_id.to_string(),
            reason: "static transform (rotation/flip) and keyframed transform cannot be combined"
                .to_string(),
        });
    }
    if visual.cross_fade_in_frames < 0 {
        return Err(ComposeError::InvalidVisual {
            clip_id: clip_id.to_string(),
            reason: "cross-fade frames must not be negative".to_string(),
        });
    }
    if visual.cross_fade_in_frames > 1 && !visual.opacity_keys.is_empty() {
        return Err(ComposeError::UnsupportedVisual {
            clip_id: clip_id.to_string(),
            reason: "cross-fade and keyframed opacity cannot be combined".to_string(),
        });
    }
    if let Some(mask) = &visual.mask {
        return Err(ComposeError::UnsupportedMask {
            clip_id: clip_id.to_string(),
            mask: mask.clone(),
        });
    }
    let blend_mode = match &visual.blend_mode {
        Some(mode) => parse_blend_mode(clip_id, mode)?,
        None => BlendMode::Normal,
    };
    for group in &visual.effect_groups {
        for pass in group {
            if !SUPPORTED_EFFECT_SHADERS.contains(&pass.shader.as_str()) {
                return Err(ComposeError::UnsupportedEffect {
                    clip_id: clip_id.to_string(),
                    shader: pass.shader.clone(),
                });
            }
        }
    }
    Ok((visual, blend_mode))
}

fn quad(transform: Option<LayerTransform>, width: u32, height: u32) -> QuadTransformDescriptor {
    match transform {
        Some(t) => QuadTransformDescriptor {
            center_x: t.center[0],
            center_y: t.center[1],
            width: t.size[0],
            height: t.size[1],
            rotation_degrees: t.rotation_degrees,
            flip_x: t.flip_x,
            flip_y: t.flip_y,
        },
        // Default: fill the output frame.
        None => QuadTransformDescriptor {
            center_x: width as f32 / 2.0,
            center_y: height as f32 / 2.0,
            width: width as f32,
            height: height as f32,
            rotation_degrees: 0.0,
            flip_x: false,
            flip_y: false,
        },
    }
}

/// Aspect-preserving letterbox fit of a `src_w`x`src_h` frame into the output.
/// Sources with unknown geometry (audio-only inputs carry 0x0) fill the frame.
fn fit_quad(src_w: u32, src_h: u32, out_w: u32, out_h: u32) -> QuadTransformDescriptor {
    if src_w == 0 || src_h == 0 {
        return quad(None, out_w, out_h);
    }
    let scale = (out_w as f32 / src_w as f32).min(out_h as f32 / src_h as f32);
    QuadTransformDescriptor {
        center_x: out_w as f32 / 2.0,
        center_y: out_h as f32 / 2.0,
        width: src_w as f32 * scale,
        height: src_h as f32 * scale,
        rotation_degrees: 0.0,
        flip_x: false,
        flip_y: false,
    }
}

/// Title opacity at frame `f` given in/out fades, all in output frames.
pub fn overlay_opacity(
    item_start: i64,
    item_frames: i64,
    fade_in: i64,
    fade_out: i64,
    f: i64,
) -> f32 {
    let into = f - item_start;
    let remaining = item_frames - into - 1;
    let mut opacity = 1.0f32;
    if fade_in > 0 {
        opacity = opacity.min((into + 1) as f32 / fade_in as f32);
    }
    if fade_out > 0 {
        opacity = opacity.min((remaining + 1) as f32 / fade_out as f32);
    }
    opacity.clamp(0.0, 1.0)
}

/// Maps output frame `frame_index` of `snapshot` to a frame descriptor.
///
/// Supported semantics today (matching the evaluated model): one video track
/// of contiguous source clips, hold/black tails, titles as supplied raster
/// textures with fades, per-clip opacity/transform/flip, keyframed opacity,
/// transform and crop, a cross-fade in from a plain clip, supported effect
/// shaders, duck/gain audio (returned via [`crate::native::audio`], not here).
///
/// Which clip, hold or title is active, its stack order, source time, opacity,
/// keyed transform and crop come from `crate::evaluate` (see
/// `crate::native::base_eval`). Static geometry (letterbox fit, pixel transform,
/// rotation, flip), blend, effects, masks, rejection of unsupported
/// combinations and texture identity stay here.
pub fn compose_frame(
    snapshot: &ComposeSnapshot,
    frame_index: i64,
) -> Result<ComposedFrame, ComposeError> {
    let plan = &snapshot.plan;
    if frame_index < 0 || frame_index >= plan.total_frames {
        return Err(ComposeError::OutOfRange(frame_index, plan.total_frames));
    }
    let (width, height) = snapshot.output.effective_size();
    let scale = snapshot.output.scale;
    let mut items = Vec::new();
    let mut requirements = Vec::new();

    if let Some((card, fill)) = plan.cards.iter().find_map(|card| {
        (frame_index >= card.start_frame && frame_index < card.start_frame + card.frames)
            .then_some(card)
            .and_then(|card| card.fill.as_ref().map(|fill| (card, fill)))
    }) {
        let input = &plan.inputs[fill.input];
        let elapsed = plan.fps.frame_to_ticks(frame_index - card.start_frame);
        let mut source_time = Ticks(fill.source_in.0 + elapsed.0);
        if input.duration.0 > 0 {
            let last = (plan.fps.ticks_to_frame(input.duration) - 1).max(0);
            source_time = source_time.min(plan.fps.frame_to_ticks(last));
        }
        let texture_id = source_texture_id(fill.input, source_time, scale, rk::Rect::FULL);
        requirements.push(TextureRequirement::SourceFrame {
            texture_id: texture_id.clone(),
            input: fill.input,
            source: input.source.clone(),
            source_time,
            quality_scale: scale,
            crop: rk::Rect::FULL,
        });
        // Match push_card's even slot dimensions and aspect-preserving fit.
        let even = |v: i64| ((v.max(2) / 2) * 2) as u32;
        let rw = even(i64::from(width) * fill.rect.width / 1000);
        let rh = even(i64::from(height) * fill.rect.height / 1000);
        let mut transform = fit_quad(input.width, input.height, rw, rh);
        transform.width = (transform.width / 2.0).floor().max(1.0) * 2.0;
        transform.height = (transform.height / 2.0).floor().max(1.0) * 2.0;
        transform.center_x += (i64::from(width) * fill.rect.x / 1000) as f32;
        transform.center_y += (i64::from(height) * fill.rect.y / 1000) as f32;
        items.push(FrameItemDescriptor::Layer(LayerDescriptor {
            texture_id,
            transform,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            effect_pass_groups: Vec::new(),
            mask: None,
        }));
    }

    let active = base_eval::evaluate_base_layers(snapshot, frame_index)?;
    for layer in active {
        match layer {
            ActiveBase::Clip {
                clip_id,
                input,
                source_time,
                opacity,
                crop,
                dest,
            } => {
                let (visual, blend_mode) = validate_visuals(&clip_id, snapshot)?;
                let texture_id = source_texture_id(input, source_time, scale, crop);
                requirements.push(TextureRequirement::SourceFrame {
                    texture_id: texture_id.clone(),
                    input,
                    source: plan.inputs[input].source.clone(),
                    source_time,
                    quality_scale: scale,
                    crop,
                });
                let effect_pass_groups = visual
                    .effect_groups
                    .iter()
                    .map(|group| {
                        group
                            .iter()
                            .map(|p| EffectPassDescriptor {
                                shader: p.shader.clone(),
                                uniforms: p.uniforms.clone(),
                            })
                            .collect()
                    })
                    .collect();
                let transform = if let Some(d) = dest {
                    // Keyframed transform, already evaluated by rk in pixels.
                    QuadTransformDescriptor {
                        center_x: d.x as f32 + d.width as f32 / 2.0,
                        center_y: d.y as f32 + d.height as f32 / 2.0,
                        width: d.width as f32,
                        height: d.height as f32,
                        rotation_degrees: 0.0,
                        flip_x: false,
                        flip_y: false,
                    }
                } else if visual.transform.is_some() {
                    quad(visual.transform, width, height)
                } else {
                    fit_quad(
                        plan.inputs[input].width,
                        plan.inputs[input].height,
                        width,
                        height,
                    )
                };
                items.push(FrameItemDescriptor::Layer(LayerDescriptor {
                    texture_id,
                    transform,
                    opacity,
                    blend_mode,
                    effect_pass_groups,
                    mask: None,
                }));
            }
            ActiveBase::Hold {
                input,
                source_time,
                opacity,
            } => {
                let texture_id = source_texture_id(input, source_time, scale, rk::Rect::FULL);
                requirements.push(TextureRequirement::SourceFrame {
                    texture_id: texture_id.clone(),
                    input,
                    source: plan.inputs[input].source.clone(),
                    source_time,
                    quality_scale: scale,
                    crop: rk::Rect::FULL,
                });
                items.push(FrameItemDescriptor::Layer(LayerDescriptor {
                    texture_id,
                    transform: fit_quad(
                        plan.inputs[input].width,
                        plan.inputs[input].height,
                        width,
                        height,
                    ),
                    opacity,
                    blend_mode: BlendMode::Normal,
                    effect_pass_groups: Vec::new(),
                    mask: None,
                }));
            }
            ActiveBase::Title { overlay, opacity } => {
                let overlay = &plan.overlays[overlay];
                let texture_id = title_texture_id(&overlay.id);
                requirements.push(TextureRequirement::RasterizedTitle {
                    texture_id: texture_id.clone(),
                    overlay_id: overlay.id.clone(),
                });
                items.push(FrameItemDescriptor::Layer(LayerDescriptor {
                    texture_id,
                    transform: quad(None, width, height),
                    opacity,
                    blend_mode: BlendMode::Normal,
                    effect_pass_groups: Vec::new(),
                    mask: None,
                }));
            }
        }
    }

    Ok(ComposedFrame {
        frame_index,
        start: plan.fps.frame_to_ticks(frame_index),
        descriptor: FrameDescriptor {
            width,
            height,
            clear: CanvasClearDescriptor {
                color: clear_colour(snapshot, frame_index)?,
            },
            items,
        },
        requirements,
    })
}

/// Canvas clear colour at `frame_index`. A card frame is its card's solid colour
/// (its title is an overlay item, already in `items`); every other frame is black.
fn clear_colour(snapshot: &ComposeSnapshot, frame_index: i64) -> Result<[f32; 4], ComposeError> {
    let Some(card) = snapshot
        .plan
        .cards
        .iter()
        .find(|c| frame_index >= c.start_frame && frame_index < c.start_frame + c.frames)
    else {
        return Ok([0.0, 0.0, 0.0, 1.0]);
    };
    let invalid = || ComposeError::InvalidVisual {
        clip_id: card.id.clone(),
        reason: "card colour must be #RRGGBB".to_string(),
    };
    let hex = card
        .colour
        .strip_prefix('#')
        .filter(|h| h.len() == 6 && h.is_ascii())
        .ok_or_else(invalid)?;
    // from_str_radix takes a leading '+', so every digit is checked first.
    let channel = |i: usize| {
        let pair = &hex[i..i + 2];
        if !pair.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        u8::from_str_radix(pair, 16)
            .map(|v| f32::from(v) / 255.0)
            .map_err(|_| invalid())
    };
    Ok([channel(0)?, channel(2)?, channel(4)?, 1.0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::audio::audio_descriptor;
    use crate::native::snapshot::{CropRect, EffectPassSpec, OutputSpec};
    use rightkit_compositor::{BlendMode, EffectUniformValueDescriptor, FrameItemDescriptor};
    use rightkit_timeline::model::{
        AudioClip, AudioRole, AudioTrack, CardAudio, CardClip, CardSlot, SourceInfo, Timeline,
        UnderAudio, VideoClip, VideoStreamInfo, VideoTrack,
    };
    use rightkit_timeline::{Fps, MilliDb, TICKS_PER_SECOND};
    use std::collections::BTreeMap;

    fn sid(n: u8) -> SourceId {
        SourceId::new(format!("{:064x}", n)).unwrap()
    }

    fn src(n: u8, secs: i64, has_video: bool, has_audio: bool) -> SourceInfo {
        SourceInfo {
            id: sid(n),
            duration: Ticks(secs * TICKS_PER_SECOND),
            video: has_video.then_some(VideoStreamInfo {
                width: 1920,
                height: 1080,
                duration: None,
            }),
            has_audio,
        }
    }

    fn clip(id: &str, src: u8, in_s: i64, out_s: i64) -> VideoClip {
        VideoClip {
            id: id.into(),
            source: sid(src),
            source_in: Ticks(in_s * TICKS_PER_SECOND),
            source_out: Ticks(out_s * TICKS_PER_SECOND),
        }
    }

    fn base_timeline(sources: Vec<SourceInfo>, clips: Vec<VideoClip>) -> Timeline {
        let mut tl = Timeline::new(Fps::new(30, 1).unwrap());
        tl.sources = sources;
        tl.video_tracks = vec![VideoTrack {
            id: "V1".into(),
            clips,
        }];
        tl
    }

    fn snapshot(tl: &Timeline, visuals: BTreeMap<String, ClipVisual>) -> ComposeSnapshot {
        ComposeSnapshot::evaluate(
            "proj-test",
            7,
            "deadbeef",
            tl,
            OutputSpec::full(1920, 1080),
            visuals,
        )
        .unwrap()
    }

    /// The audio-mix contract (gain, duck windows, hold tails) feeds the playback
    /// feeder but is never asserted on delivered samples by the session e2e; the
    /// window math is pinned here instead.
    #[test]
    fn audio_tail_extends_with_hold_of_last_frame() {
        let mut tl = base_timeline(vec![src(1, 60, true, true)], vec![clip("c1", 1, 0, 1)]);
        tl.audio_tracks = vec![AudioTrack {
            id: "A1".into(),
            role: AudioRole::Narration,
            clips: vec![AudioClip {
                id: "n1".into(),
                source: sid(1),
                trim_in: Ticks(0),
                trim_out: Ticks(3 * TICKS_PER_SECOND),
                start: Ticks(0),
                gain: MilliDb::ZERO,
                link: Some("c1".into()),
                under: UnderAudio::Keep,
            }],
        }];
        let snap = snapshot(&tl, BTreeMap::new());
        assert_eq!(snap.plan.total_frames, 90);
        // Frame 60 is inside the Hold tail: it must reuse the clip's last source
        // frame texture (t = source_in + frame 29), not decode a new time.
        let f = compose_frame(&snap, 60).unwrap();
        match &f.requirements[0] {
            TextureRequirement::SourceFrame { source_time, .. } => {
                assert_eq!(*source_time, Ticks(29 * TICKS_PER_SECOND / 30));
            }
            _ => panic!("hold must reference the last source frame"),
        }
        let mix = audio_descriptor(&snap.plan);
        assert_eq!(mix.sample_rate, 48_000);
        assert_eq!(mix.total_samples, 3 * 48_000);
        let n = mix.layers.iter().find(|l| l.id == "n1").unwrap();
        assert_eq!(n.duration_samples, 3 * 48_000);
    }

    #[test]
    fn duck_windows_and_gain_land_in_audio_descriptor() {
        let mut tl = base_timeline(
            vec![src(1, 60, true, true), src(2, 60, true, true)],
            vec![clip("v", 1, 0, 4)],
        );
        tl.audio_tracks = vec![AudioTrack {
            id: "A1".into(),
            role: AudioRole::Narration,
            clips: vec![AudioClip {
                id: "n".into(),
                source: sid(2),
                trim_in: Ticks(0),
                trim_out: Ticks(2 * TICKS_PER_SECOND),
                start: Ticks(TICKS_PER_SECOND), // starts at 1s output
                gain: MilliDb::from_db(-6.0),
                link: Some("v".into()),
                under: UnderAudio::Duck {
                    amount: MilliDb(12_000),
                },
            }],
        }];
        let snap = snapshot(&tl, BTreeMap::new());
        let mix = audio_descriptor(&snap.plan);
        let narration = mix.layers.iter().find(|l| l.id == "n").unwrap();
        assert_eq!(narration.start_sample, 48_000);
        assert!((narration.gain_linear - 0.501).abs() < 0.001);
        // The video clip's own audio carries the duck window 1s..3s.
        let v = mix.layers.iter().find(|l| l.id == "v").unwrap();
        assert_eq!(v.windows.len(), 1);
        assert_eq!(v.windows[0].start_sample, 48_000);
        assert_eq!(v.windows[0].end_sample, 3 * 48_000);
        assert_eq!(v.windows[0].duck, Some(MilliDb(12_000)));
    }

    #[test]
    fn unsupported_features_are_rejected_not_approximated() {
        let tl = base_timeline(vec![src(1, 60, true, true)], vec![clip("v", 1, 0, 2)]);
        let mut visuals = BTreeMap::new();
        visuals.insert(
            "v".to_string(),
            ClipVisual {
                crop: Some(CropRect {
                    x: 0.1,
                    y: 0.0,
                    width: 0.8,
                    height: 1.0,
                }),
                ..Default::default()
            },
        );
        let snap = snapshot(&tl, visuals);
        // Crop is evaluated into the texture requirement, not rejected.
        let frame = compose_frame(&snap, 0).expect("crop is evaluated, not rejected");
        match &frame.requirements[0] {
            TextureRequirement::SourceFrame { crop, .. } => {
                assert!((crop.x - 0.1).abs() < 1e-6 && (crop.width - 0.8).abs() < 1e-6);
            }
            other => panic!("expected a source frame, got {other:?}"),
        }

        let mut visuals = BTreeMap::new();
        visuals.insert(
            "v".to_string(),
            ClipVisual {
                effect_groups: vec![vec![EffectPassSpec {
                    shader: "chromatic-aberration".into(),
                    uniforms: Default::default(),
                }]],
                ..Default::default()
            },
        );
        let snap = snapshot(&tl, visuals);
        assert!(matches!(
            compose_frame(&snap, 0),
            Err(ComposeError::UnsupportedEffect { .. })
        ));

        let mut visuals = BTreeMap::new();
        visuals.insert(
            "v".to_string(),
            ClipVisual {
                mask: Some("any".into()),
                ..Default::default()
            },
        );
        let snap = snapshot(&tl, visuals);
        assert!(matches!(
            compose_frame(&snap, 0),
            Err(ComposeError::UnsupportedMask { .. })
        ));

        let mut visuals = BTreeMap::new();
        visuals.insert(
            "v".to_string(),
            ClipVisual {
                blend_mode: Some("vivid-light".into()),
                ..Default::default()
            },
        );
        let snap = snapshot(&tl, visuals);
        assert!(matches!(
            compose_frame(&snap, 0),
            Err(ComposeError::UnsupportedBlendMode { .. })
        ));
    }

    #[test]
    fn supported_effect_and_transform_pass_through() {
        let tl = base_timeline(vec![src(1, 60, true, true)], vec![clip("v", 1, 0, 2)]);
        let mut uniforms = std::collections::HashMap::new();
        uniforms.insert("u_sigma".into(), EffectUniformValueDescriptor::Number(3.0));
        uniforms.insert("u_step".into(), EffectUniformValueDescriptor::Number(1.0));
        uniforms.insert(
            "u_direction".into(),
            EffectUniformValueDescriptor::Vector(vec![1.0, 0.0]),
        );
        let mut visuals = BTreeMap::new();
        visuals.insert(
            "v".to_string(),
            ClipVisual {
                opacity: 0.5,
                transform: Some(LayerTransform {
                    center: [480.0, 270.0],
                    size: [960.0, 540.0],
                    rotation_degrees: 90.0,
                    flip_x: true,
                    flip_y: false,
                }),
                blend_mode: Some("screen".into()),
                effect_groups: vec![vec![EffectPassSpec {
                    shader: "gaussian-blur".into(),
                    uniforms,
                }]],
                ..Default::default()
            },
        );
        let snap = snapshot(&tl, visuals);
        let f = compose_frame(&snap, 0).unwrap();
        let FrameItemDescriptor::Layer(layer) = &f.descriptor.items[0] else {
            panic!()
        };
        assert_eq!(layer.opacity, 0.5);
        assert_eq!(layer.transform.center_x, 480.0);
        assert_eq!(layer.transform.rotation_degrees, 90.0);
        assert!(layer.transform.flip_x);
        assert_eq!(layer.blend_mode, BlendMode::Screen);
        assert_eq!(layer.effect_pass_groups.len(), 1);
        assert_eq!(layer.effect_pass_groups[0][0].shader, "gaussian-blur");
    }

    #[test]
    fn out_of_range_frame_is_rejected() {
        let tl = base_timeline(vec![src(1, 60, true, true)], vec![clip("v", 1, 0, 1)]);
        let snap = snapshot(&tl, BTreeMap::new());
        assert!(matches!(
            compose_frame(&snap, 30),
            Err(ComposeError::OutOfRange(30, 30))
        ));
        assert!(matches!(
            compose_frame(&snap, -1),
            Err(ComposeError::OutOfRange(-1, 30))
        ));
    }

    /// An opening card is output time before the programme: frame 0 is the card
    /// colour (with its title drawn over it), and programme content starts right
    /// after the card, at programme frame 0.
    #[test]
    fn opening_card_maps_colour_and_title_then_offsets_programme() {
        let mut tl = base_timeline(vec![src(1, 60, true, true)], vec![clip("v", 1, 0, 1)]);
        tl.cards = vec![CardClip {
            id: "open".into(),
            slot: CardSlot::Opening,
            colour: "#102030".into(),
            title: Some("Intro".into()),
            frames: 10,
            audio: CardAudio::Silence,
        }];
        let snap = snapshot(&tl, BTreeMap::new());
        // 10 card frames, then the 30-frame programme.
        assert_eq!(snap.plan.total_frames, 40);

        let card = compose_frame(&snap, 0).unwrap();
        let c = card.descriptor.clear.color;
        assert!((c[0] - 16.0 / 255.0).abs() < 1e-6, "red {c:?}");
        assert!((c[1] - 32.0 / 255.0).abs() < 1e-6, "green {c:?}");
        assert!((c[2] - 48.0 / 255.0).abs() < 1e-6, "blue {c:?}");
        // No programme video under the card; only the card title is drawn.
        assert!(card
            .requirements
            .iter()
            .all(|r| !matches!(r, TextureRequirement::SourceFrame { .. })));
        assert!(card.requirements.iter().any(|r| matches!(
            r,
            TextureRequirement::RasterizedTitle { overlay_id, .. } if overlay_id == "card:open"
        )));
        assert_eq!(card.descriptor.items.len(), 1);

        let first = compose_frame(&snap, 10).unwrap();
        assert_eq!(first.descriptor.clear.color, [0.0, 0.0, 0.0, 1.0]);
        let source_time = first.requirements.iter().find_map(|r| match r {
            TextureRequirement::SourceFrame { source_time, .. } => Some(*source_time),
            _ => None,
        });
        assert_eq!(
            source_time,
            Some(Ticks(0)),
            "programme frame 0 after the card"
        );
        assert!(first.descriptor.items.iter().any(|i| matches!(
            i,
            FrameItemDescriptor::Layer(l) if l.texture_id.starts_with("src:")
        )));
    }

    mod keyframes {
        use super::*;
        use crate::native::snapshot::{ClipVisual, ComposeSnapshot, OutputSpec};
        use rightkit_compositor::LayerDescriptor;
        use rightkit_timeline::Action;

        const EPS: f64 = 1e-6;

        fn sid(n: u8) -> SourceId {
            SourceId::new(format!("{:064x}", n)).unwrap()
        }

        fn src(n: u8) -> SourceInfo {
            SourceInfo {
                id: sid(n),
                duration: Ticks(60 * TICKS_PER_SECOND),
                video: Some(VideoStreamInfo {
                    width: 1920,
                    height: 1080,
                    duration: None,
                }),
                has_audio: false,
            }
        }

        fn clip(id: &str, source: u8, secs: i64) -> VideoClip {
            VideoClip {
                id: id.into(),
                source: sid(source),
                source_in: Ticks(0),
                source_out: Ticks(secs * TICKS_PER_SECOND),
            }
        }

        /// A 30 fps timeline of contiguous clips on one video track, with sources
        /// 1..=n registered in order.
        fn timeline(clips: Vec<VideoClip>, sources: u8) -> Timeline {
            let mut tl = Timeline::new(Fps::new(30, 1).unwrap());
            tl.sources = (1..=sources).map(src).collect();
            tl.video_tracks = vec![VideoTrack {
                id: "V1".into(),
                clips,
            }];
            tl
        }

        fn snapshot(tl: &Timeline, visuals: BTreeMap<String, ClipVisual>) -> ComposeSnapshot {
            ComposeSnapshot::evaluate(
                "proj-visuals",
                1,
                "cafe",
                tl,
                OutputSpec::full(1920, 1080),
                visuals,
            )
            .unwrap()
        }

        /// Keyframe at `secs` seconds of clip-local time.
        fn at<T>(secs: f64, value: T) -> crate::Keyframe<T> {
            crate::Keyframe {
                at: crate::Ticks((secs * crate::TICKS_PER_SECOND as f64) as u64),
                value,
                easing: crate::Easing::Linear,
            }
        }

        fn layer_of(item: &FrameItemDescriptor) -> &LayerDescriptor {
            match item {
                FrameItemDescriptor::Layer(layer) => layer,
                other => panic!("expected a layer item, got {other:?}"),
            }
        }

        fn approx(actual: f64, expected: f64) {
            assert!(
                (actual - expected).abs() < EPS,
                "expected {expected}, got {actual}"
            );
        }

        #[test]
        fn keyframed_transform_is_evaluated_per_frame() {
            // Frame 0 at identity; at one second the clip is at half scale and shifted
            // right by a tenth of the canvas. Frame 15 is halfway through the segment.
            let tl = timeline(vec![clip("v", 1, 2)], 1);
            let mut visuals = BTreeMap::new();
            visuals.insert(
                "v".to_string(),
                ClipVisual {
                    transform_keys: vec![
                        at(
                            0.0,
                            crate::Transform {
                                dx: 0.0,
                                dy: 0.0,
                                scale: 1.0,
                            },
                        ),
                        at(
                            1.0,
                            crate::Transform {
                                dx: 0.1,
                                dy: 0.0,
                                scale: 0.5,
                            },
                        ),
                    ],
                    ..Default::default()
                },
            );
            let snap = snapshot(&tl, visuals);

            let start = compose_frame(&snap, 0).unwrap();
            let t0 = &layer_of(&start.descriptor.items[0]).transform;
            approx(f64::from(t0.center_x), 960.0);
            approx(f64::from(t0.width), 1920.0);

            let mid = compose_frame(&snap, 15).unwrap();
            let t1 = &layer_of(&mid.descriptor.items[0]).transform;
            // Scale 0.75 about the centre, then dx = 0.05 * 1920 = 96 px.
            approx(f64::from(t1.width), 1440.0);
            approx(f64::from(t1.height), 810.0);
            approx(f64::from(t1.center_x), 960.0 + 96.0);
            approx(f64::from(t1.center_y), 540.0);

            let end = compose_frame(&snap, 30).unwrap();
            let t2 = &layer_of(&end.descriptor.items[0]).transform;
            approx(f64::from(t2.width), 960.0);
            approx(f64::from(t2.center_x), 960.0 + 192.0);
        }

        #[test]
        fn keyframed_opacity_is_evaluated_per_frame() {
            let tl = timeline(vec![clip("v", 1, 2)], 1);
            let mut visuals = BTreeMap::new();
            visuals.insert(
                "v".to_string(),
                ClipVisual {
                    opacity_keys: vec![at(0.0, 1.0), at(1.0, 0.0)],
                    ..Default::default()
                },
            );
            let snap = snapshot(&tl, visuals);
            approx(
                f64::from(layer_of(&compose_frame(&snap, 0).unwrap().descriptor.items[0]).opacity),
                1.0,
            );
            approx(
                f64::from(layer_of(&compose_frame(&snap, 15).unwrap().descriptor.items[0]).opacity),
                0.5,
            );
        }

        #[test]
        fn keyframed_crop_reaches_the_source_requirement() {
            // The source window slides from the full frame to its right half over one
            // second; frame 15 is halfway: x 0.25, width 0.75.
            let tl = timeline(vec![clip("v", 1, 2)], 1);
            let mut visuals = BTreeMap::new();
            visuals.insert(
                "v".to_string(),
                ClipVisual {
                    crop_keys: vec![
                        at(
                            0.0,
                            crate::Rect {
                                x: 0.0,
                                y: 0.0,
                                width: 1.0,
                                height: 1.0,
                            },
                        ),
                        at(
                            1.0,
                            crate::Rect {
                                x: 0.5,
                                y: 0.0,
                                width: 0.5,
                                height: 1.0,
                            },
                        ),
                    ],
                    ..Default::default()
                },
            );
            let snap = snapshot(&tl, visuals);
            let frame = compose_frame(&snap, 15).unwrap();
            match &frame.requirements[0] {
                TextureRequirement::SourceFrame {
                    crop, texture_id, ..
                } => {
                    approx(crop.x, 0.25);
                    approx(crop.width, 0.75);
                    assert!(
                        texture_id.contains(":c"),
                        "crop must key the texture: {texture_id}"
                    );
                }
                other => panic!("expected a source frame, got {other:?}"),
            }
            // Cropping samples the source; the drawn quad still fills the canvas.
            approx(
                f64::from(layer_of(&frame.descriptor.items[0]).transform.width),
                1920.0,
            );
        }

        #[test]
        fn static_crop_is_one_key_and_keys_the_texture() {
            let tl = timeline(vec![clip("v", 1, 1)], 1);
            let mut visuals = BTreeMap::new();
            visuals.insert(
                "v".to_string(),
                ClipVisual {
                    crop: Some(CropRect {
                        x: 0.25,
                        y: 0.0,
                        width: 0.5,
                        height: 1.0,
                    }),
                    ..Default::default()
                },
            );
            let snap = snapshot(&tl, visuals);
            for frame_index in [0, 29] {
                let frame = compose_frame(&snap, frame_index).unwrap();
                match &frame.requirements[0] {
                    TextureRequirement::SourceFrame { crop, .. } => {
                        approx(crop.x, 0.25);
                        approx(crop.width, 0.5);
                    }
                    other => panic!("expected a source frame, got {other:?}"),
                }
            }
        }

        #[test]
        fn cross_fade_plays_an_outgoing_handle_or_holds_when_it_is_short() {
            // Clip A (source 1, 30 frames) then clip B (source 2, 60 frames) with a
            // 10-frame cross-fade in. Frame k of the fade draws B at (k + 1) / 10 over
            // A's continued source frames, and the last fade frame is B alone.
            let tl = timeline(vec![clip("a", 1, 1), clip("b", 2, 2)], 2);
            let mut visuals = BTreeMap::new();
            visuals.insert(
                "b".to_string(),
                ClipVisual {
                    cross_fade_in_frames: 10,
                    ..Default::default()
                },
            );
            let snap = snapshot(&tl, visuals);

            // Before the cut: A alone, fully opaque.
            let before = compose_frame(&snap, 29).unwrap();
            assert_eq!(before.descriptor.items.len(), 1);
            approx(
                f64::from(layer_of(&before.descriptor.items[0]).opacity),
                1.0,
            );

            // First fade frame: the outgoing handle starts at A's source_out (1 s)
            // under B at weight 0.1.
            let first = compose_frame(&snap, 30).unwrap();
            assert_eq!(first.descriptor.items.len(), 2);
            approx(f64::from(layer_of(&first.descriptor.items[0]).opacity), 1.0);
            approx(f64::from(layer_of(&first.descriptor.items[1]).opacity), 0.1);
            match &first.requirements[0] {
                TextureRequirement::SourceFrame {
                    input, source_time, ..
                } => {
                    assert_eq!(*input, 0);
                    assert_eq!(source_time.0, TICKS_PER_SECOND);
                }
                other => panic!("expected the outgoing source frame, got {other:?}"),
            }
            match &first.requirements[1] {
                TextureRequirement::SourceFrame {
                    input, source_time, ..
                } => {
                    assert_eq!(*input, 1);
                    assert_eq!(source_time.0, 0);
                }
                other => panic!("expected the incoming source frame, got {other:?}"),
            }

            // Middle of the fade: weight 0.5 at fade frame 4.
            let mid = compose_frame(&snap, 34).unwrap();
            approx(f64::from(layer_of(&mid.descriptor.items[1]).opacity), 0.5);

            match &mid.requirements[0] {
                TextureRequirement::SourceFrame { source_time, .. } => {
                    assert_eq!(source_time.0, 34 * TICKS_PER_SECOND / 30);
                }
                other => panic!("expected the moving outgoing frame, got {other:?}"),
            }

            // Last fade frame: B at full weight over the outgoing handle, which ends with
            // the fade. The frame after is B alone.
            let last = compose_frame(&snap, 39).unwrap();
            assert_eq!(last.descriptor.items.len(), 2);
            approx(f64::from(layer_of(&last.descriptor.items[1]).opacity), 1.0);
            let after = compose_frame(&snap, 40).unwrap();
            assert_eq!(after.descriptor.items.len(), 1);
            approx(f64::from(layer_of(&after.descriptor.items[0]).opacity), 1.0);
            // Less than a complete handle falls back to the last frame before the cut.
            let mut short = tl.clone();
            short.sources[0].duration = Ticks(TICKS_PER_SECOND + TICKS_PER_SECOND / 6);
            let held = compose_frame(&snapshot(&short, snap.visuals.clone()), 34).unwrap();
            match &held.requirements[0] {
                TextureRequirement::SourceFrame { source_time, .. } => {
                    assert_eq!(source_time.0, 29 * TICKS_PER_SECOND / 30);
                }
                other => panic!("expected the held outgoing frame, got {other:?}"),
            }
            assert_eq!(snap.plan.total_frames, 90);
        }

        #[test]
        fn unsupported_visual_combinations_are_rejected_explicitly() {
            // A cross-fade needs a plain outgoing clip: A with static opacity is not.
            let tl = timeline(vec![clip("a", 1, 1), clip("b", 2, 1)], 2);
            let mut visuals = BTreeMap::new();
            visuals.insert(
                "a".to_string(),
                ClipVisual {
                    opacity: 0.5,
                    ..Default::default()
                },
            );
            visuals.insert(
                "b".to_string(),
                ClipVisual {
                    cross_fade_in_frames: 10,
                    ..Default::default()
                },
            );
            let snap = snapshot(&tl, visuals);
            assert!(matches!(
                compose_frame(&snap, 0),
                Err(ComposeError::UnsupportedVisual { .. })
            ));

            // A fade longer than its clip is invalid, not clamped.
            let tl = timeline(vec![clip("a", 1, 1)], 1);
            let mut visuals = BTreeMap::new();
            visuals.insert(
                "a".to_string(),
                ClipVisual {
                    cross_fade_in_frames: 31,
                    ..Default::default()
                },
            );
            let snap = snapshot(&tl, visuals);
            assert!(matches!(
                compose_frame(&snap, 0),
                Err(ComposeError::InvalidVisual { .. })
            ));

            // Keyed opacity cannot be combined with a cross-fade.
            let tl = timeline(vec![clip("a", 1, 1), clip("b", 2, 1)], 2);
            let mut visuals = BTreeMap::new();
            visuals.insert(
                "b".to_string(),
                ClipVisual {
                    cross_fade_in_frames: 10,
                    opacity_keys: vec![at(0.0, 1.0)],
                    ..Default::default()
                },
            );
            let snap = snapshot(&tl, visuals);
            assert!(matches!(
                compose_frame(&snap, 30),
                Err(ComposeError::UnsupportedVisual { .. })
            ));
        }

        #[test]
        fn timeline_keys_set_through_set_clip_visuals_reach_the_evaluated_frame() {
            // Keys go in through the timeline action (permille, timeline ticks), then
            // the snapshot adapter converts them. Frame 15 is halfway through a
            // one-second opacity fade 1000 -> 0 and crop slide full -> right half.
            use rightkit_timeline::{ClipKey, ClipVisualKeys, KeyedCrop};

            let mut tl = timeline(vec![clip("v", 1, 2)], 1);
            let keys = ClipVisualKeys {
                opacity: vec![
                    ClipKey {
                        at: Ticks(0),
                        value: 1000,
                    },
                    ClipKey {
                        at: Ticks(TICKS_PER_SECOND),
                        value: 0,
                    },
                ],
                crop: vec![
                    ClipKey {
                        at: Ticks(0),
                        value: KeyedCrop {
                            x: 0,
                            y: 0,
                            width: 1000,
                            height: 1000,
                        },
                    },
                    ClipKey {
                        at: Ticks(TICKS_PER_SECOND),
                        value: KeyedCrop {
                            x: 500,
                            y: 0,
                            width: 500,
                            height: 1000,
                        },
                    },
                ],
                ..Default::default()
            };
            let (next, _inverse) = rightkit_timeline::action::apply_action(
                &tl,
                &Action::SetClipVisuals {
                    clip_id: "v".into(),
                    visuals: keys,
                },
            )
            .unwrap();
            tl = next;

            let snap = ComposeSnapshot::from_timeline(
                "proj-visuals",
                1,
                "cafe",
                &tl,
                OutputSpec::full(1920, 1080),
            )
            .unwrap();
            let frame = compose_frame(&snap, 15).unwrap();
            approx(f64::from(layer_of(&frame.descriptor.items[0]).opacity), 0.5);
            match &frame.requirements[0] {
                TextureRequirement::SourceFrame { crop, .. } => {
                    approx(crop.x, 0.25);
                    approx(crop.width, 0.75);
                }
                other => panic!("expected a source frame, got {other:?}"),
            }
        }
    }
}
