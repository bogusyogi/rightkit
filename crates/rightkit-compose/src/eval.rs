//! Pure per-frame evaluation. CutRight's native compositor and its typed FFmpeg
//! export both consume the [`FrameDescription`] this module returns, so preview
//! and export agree by construction.

use serde::{Deserialize, Serialize};

use crate::error::CompositionError;
use crate::model::{
    AssetRef, ClickShape, Clip, Composition, Content, CursorSample, CursorSprite, Layer, Pattern,
    Point, Rect, Rgba, Style, Timing, Transform,
};
use crate::retime::{source_time_at_signed, RetimeSegment};
use crate::ticks::{Rational, SignedTicks, Ticks, TICKS_PER_SECOND};
use crate::track::{sample, Easing, Keyframe};
use crate::validate::validate;

/// Default frame schema, emitted by [`evaluate`] & [`evaluate_ms`]. Video
/// source times are unsigned `Ticks`; a negative source is an evaluation error.
pub const FRAME_SCHEMA: &str = "rightkit.frame.v2";

/// Opt-in frame schema, emitted by [`evaluate_v3`] & [`evaluate_ms_v3`]. Video
/// source times are [`SignedTicks`], so negative pre-roll is representable.
pub const FRAME_SCHEMA_V3: &str = "rightkit.frame.v3";

/// Everything a renderer needs to draw one frame. Layers are in stack order,
/// back to front, and include only layers active at `t`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameDescription {
    pub schema: String,
    /// The evaluated timeline time, in ticks.
    pub t: Ticks,
    pub width: u32,
    pub height: u32,
    pub layers: Vec<FrameLayer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameLayer {
    pub id: String,
    /// Index into `Composition::layers`.
    pub stack_index: usize,
    pub opacity: f64,
    pub clip: Option<ClipPx>,
    pub shadow: Option<ShadowPx>,
    pub motion_blur: Option<MotionBlurFrame>,
    pub payload: Payload,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum ClipPx {
    RoundedRect { radius_px: f64 },
    Circle,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShadowPx {
    pub offset_x_px: f64,
    pub offset_y_px: f64,
    pub blur_px: f64,
    pub color: Rgba,
}

/// Sub-frame time offsets, in signed ticks relative to `t`. A renderer
/// evaluates the composition at each offset and averages the results.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MotionBlurFrame {
    pub offsets_ticks: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Payload {
    Video {
        asset_id: String,
        /// Source time to show, in ticks, after retime and clamping to the asset.
        source: Ticks,
        crop: Rect,
        dest_px: Rect,
    },
    Still {
        asset_id: String,
        crop: Rect,
        dest_px: Rect,
    },
    Webcam {
        asset_id: String,
        source: Ticks,
        dest_px: Rect,
    },
    /// `tip_px` is where the hotspot lands. `visible` is false when the cursor
    /// is hidden, off the followed source, or the followed layer is inactive.
    Cursor {
        asset_id: String,
        visible: bool,
        tip_px: Point,
        sprite_px: Rect,
    },
    Background {
        pattern: Pattern,
    },
    Badge {
        label: String,
        anchor_px: Point,
        style: Style,
    },
    Caption {
        text: String,
        rect_px: Rect,
        style: Style,
    },
    /// Expanding ring. `alpha` is 0 before onset and after completion; the
    /// layer's own opacity is applied separately.
    Ripple {
        center_px: Point,
        radius_px: f64,
        stroke_px: f64,
        alpha: f64,
        style: Style,
    },
    /// Rounded box that grows and fades. `alpha` is 0 outside the animation.
    Highlight {
        rect_px: Rect,
        corner_radius_px: f64,
        alpha: f64,
        style: Style,
    },
}

/// Frame description for the opt-in `rightkit.frame.v3` schema. Same shape as
/// [`FrameDescription`] but layers carry [`PayloadV3`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameDescriptionV3 {
    pub schema: String,
    pub t: Ticks,
    pub width: u32,
    pub height: u32,
    pub layers: Vec<FrameLayerV3>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameLayerV3 {
    pub id: String,
    pub stack_index: usize,
    pub opacity: f64,
    pub clip: Option<ClipPx>,
    pub shadow: Option<ShadowPx>,
    pub motion_blur: Option<MotionBlurFrame>,
    pub payload: PayloadV3,
}

/// v3 payload. Identical to [`Payload`] except `Video::source` is signed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PayloadV3 {
    Video {
        asset_id: String,
        /// Signed source time after retime. Known duration caps only the upper
        /// bound; negative pre-roll is preserved for the caller's decoder policy.
        source: SignedTicks,
        crop: Rect,
        dest_px: Rect,
    },
    Still {
        asset_id: String,
        crop: Rect,
        dest_px: Rect,
    },
    Webcam {
        asset_id: String,
        source: Ticks,
        dest_px: Rect,
    },
    Cursor {
        asset_id: String,
        visible: bool,
        tip_px: Point,
        sprite_px: Rect,
    },
    Background {
        pattern: Pattern,
    },
    Badge {
        label: String,
        anchor_px: Point,
        style: Style,
    },
    Caption {
        text: String,
        rect_px: Rect,
        style: Style,
    },
    Ripple {
        center_px: Point,
        radius_px: f64,
        stroke_px: f64,
        alpha: f64,
        style: Style,
    },
    Highlight {
        rect_px: Rect,
        corner_radius_px: f64,
        alpha: f64,
        style: Style,
    },
}

impl From<Payload> for PayloadV3 {
    fn from(payload: Payload) -> Self {
        match payload {
            Payload::Video {
                asset_id,
                source,
                crop,
                dest_px,
            } => PayloadV3::Video {
                asset_id,
                source: source.into(),
                crop,
                dest_px,
            },
            Payload::Still {
                asset_id,
                crop,
                dest_px,
            } => PayloadV3::Still {
                asset_id,
                crop,
                dest_px,
            },
            Payload::Webcam {
                asset_id,
                source,
                dest_px,
            } => PayloadV3::Webcam {
                asset_id,
                source,
                dest_px,
            },
            Payload::Cursor {
                asset_id,
                visible,
                tip_px,
                sprite_px,
            } => PayloadV3::Cursor {
                asset_id,
                visible,
                tip_px,
                sprite_px,
            },
            Payload::Background { pattern } => PayloadV3::Background { pattern },
            Payload::Badge {
                label,
                anchor_px,
                style,
            } => PayloadV3::Badge {
                label,
                anchor_px,
                style,
            },
            Payload::Caption {
                text,
                rect_px,
                style,
            } => PayloadV3::Caption {
                text,
                rect_px,
                style,
            },
            Payload::Ripple {
                center_px,
                radius_px,
                stroke_px,
                alpha,
                style,
            } => PayloadV3::Ripple {
                center_px,
                radius_px,
                stroke_px,
                alpha,
                style,
            },
            Payload::Highlight {
                rect_px,
                corner_radius_px,
                alpha,
                style,
            } => PayloadV3::Highlight {
                rect_px,
                corner_radius_px,
                alpha,
                style,
            },
        }
    }
}

/// Evaluates the composition at a millisecond time. A thin wrapper over
/// [`evaluate`] that converts exactly, 705,600 ticks per millisecond. A value
/// past the composition's duration returns `OutOfRange`.
pub fn evaluate_ms(
    composition: &Composition,
    t_ms: u64,
) -> Result<FrameDescription, CompositionError> {
    evaluate(composition, Ticks::from_ms(t_ms))
}

/// Evaluates the composition at a millisecond time into the opt-in v3 frame.
pub fn evaluate_ms_v3(
    composition: &Composition,
    t_ms: u64,
) -> Result<FrameDescriptionV3, CompositionError> {
    evaluate_v3(composition, Ticks::from_ms(t_ms))
}

/// Evaluates the composition at timeline time `t` into the default `v2` frame.
/// Validation runs first, so an invalid composition is reported rather than
/// drawn. A video layer whose retimed source is negative is an `Invalid` error;
/// use [`evaluate_v3`] to keep negative pre-roll.
pub fn evaluate(composition: &Composition, t: Ticks) -> Result<FrameDescription, CompositionError> {
    let (width, height, layers) = evaluate_with(
        composition,
        t,
        payload_at,
        |id, stack_index, opacity, clip, shadow, motion_blur, payload| FrameLayer {
            id,
            stack_index,
            opacity,
            clip,
            shadow,
            motion_blur,
            payload,
        },
    )?;
    Ok(FrameDescription {
        schema: FRAME_SCHEMA.to_string(),
        t,
        width,
        height,
        layers,
    })
}

/// Evaluates at `t` into the opt-in `rightkit.frame.v3` frame, whose video
/// source is [`SignedTicks`]. Same validation & layer selection as [`evaluate`].
pub fn evaluate_v3(
    composition: &Composition,
    t: Ticks,
) -> Result<FrameDescriptionV3, CompositionError> {
    let (width, height, layers) = evaluate_with(
        composition,
        t,
        payload_at_v3,
        |id, stack_index, opacity, clip, shadow, motion_blur, payload| FrameLayerV3 {
            id,
            stack_index,
            opacity,
            clip,
            shadow,
            motion_blur,
            payload,
        },
    )?;
    Ok(FrameDescriptionV3 {
        schema: FRAME_SCHEMA_V3.to_string(),
        t,
        width,
        height,
        layers,
    })
}

type Assemble<P, L> =
    fn(String, usize, f64, Option<ClipPx>, Option<ShadowPx>, Option<MotionBlurFrame>, P) -> L;

/// Builds one layer payload for the layer visible at `t` with the given (x, y) placement.
type PayloadFor<P> = fn(&Composition, &Layer, Ticks, (f64, f64)) -> Result<P, CompositionError>;

fn evaluate_with<P, L>(
    composition: &Composition,
    t: Ticks,
    payload_for: PayloadFor<P>,
    assemble: Assemble<P, L>,
) -> Result<(u32, u32, Vec<L>), CompositionError> {
    validate(composition)?;
    if t >= composition.duration {
        return Err(CompositionError::OutOfRange {
            t,
            duration: composition.duration,
        });
    }
    let canvas = composition.canvas;
    let (width, height) = (f64::from(canvas.width), f64::from(canvas.height));
    let min_side = width.min(height);

    let mut layers = Vec::new();
    for (stack_index, layer) in composition.layers.iter().enumerate() {
        if !is_active(layer.timing, t) {
            continue;
        }
        let local = Ticks(t.0 - layer.timing.start.0);
        let opacity = sample(&layer.opacity, local).unwrap_or(1.0);
        let payload = payload_for(composition, layer, t, (width, height))?;
        let clip = layer.clip.map(|c| match c {
            Clip::RoundedRect { radius } => ClipPx::RoundedRect {
                radius_px: radius * min_side,
            },
            Clip::Circle => ClipPx::Circle,
        });
        let shadow = layer.shadow.map(|s| ShadowPx {
            offset_x_px: s.offset_x * min_side,
            offset_y_px: s.offset_y * min_side,
            blur_px: s.blur * min_side,
            color: s.color,
        });
        let motion_blur = layer.motion_blur.map(|m| MotionBlurFrame {
            offsets_ticks: blur_offsets(m.samples, m.shutter_degrees, composition.fps),
        });
        layers.push(assemble(
            layer.id.clone(),
            stack_index,
            opacity,
            clip,
            shadow,
            motion_blur,
            payload,
        ));
    }
    Ok((canvas.width, canvas.height, layers))
}

fn is_active(timing: Timing, t: Ticks) -> bool {
    t >= timing.start && t < timing.end
}

/// v3 payload: video keeps its signed source, everything else is shared.
fn payload_at_v3(
    composition: &Composition,
    layer: &Layer,
    t: Ticks,
    canvas: (f64, f64),
) -> Result<PayloadV3, CompositionError> {
    let Content::Video {
        asset,
        placement,
        crop,
        retime,
    } = &layer.content
    else {
        return payload_at(composition, layer, t, canvas).map(PayloadV3::from);
    };
    let (width, height) = canvas;
    let local = Ticks(t.0 - layer.timing.start.0);
    let (dest, crop) = media_geometry(layer, *placement, crop, local);
    Ok(PayloadV3::Video {
        asset_id: asset.id.clone(),
        source: video_source(retime, local, asset),
        crop,
        dest_px: to_px(dest, width, height),
    })
}

fn payload_at(
    composition: &Composition,
    layer: &Layer,
    t: Ticks,
    canvas: (f64, f64),
) -> Result<Payload, CompositionError> {
    let (width, height) = canvas;
    let local = Ticks(t.0 - layer.timing.start.0);
    Ok(match &layer.content {
        Content::Video {
            asset,
            placement,
            crop,
            retime,
        } => {
            let (dest, crop) = media_geometry(layer, *placement, crop, local);
            let source = Ticks::try_from(video_source(retime, local, asset)).map_err(|_| {
                CompositionError::Invalid {
                    layer: layer.id.clone(),
                    reason: "negative video source time; evaluate with evaluate_v3".to_string(),
                }
            })?;
            Payload::Video {
                asset_id: asset.id.clone(),
                source,
                crop,
                dest_px: to_px(dest, width, height),
            }
        }
        Content::Still {
            asset,
            placement,
            crop,
        } => {
            let (dest, crop) = media_geometry(layer, *placement, crop, local);
            Payload::Still {
                asset_id: asset.id.clone(),
                crop,
                dest_px: to_px(dest, width, height),
            }
        }
        Content::Webcam {
            asset,
            placement,
            source_start,
        } => {
            let dest = place(*placement, layer_transform(layer, local));
            Payload::Webcam {
                asset_id: asset.id.clone(),
                source: clamp_to_asset(source_start.saturating_add(local), asset),
                dest_px: to_px(dest, width, height),
            }
        }
        Content::Cursor {
            follows,
            scale,
            sprite,
            samples,
        } => {
            let spec = CursorSpec {
                follows,
                scale: *scale,
                sprite,
                samples,
            };
            cursor_payload(composition, &spec, local, t, canvas)
        }
        Content::Background { pattern } => Payload::Background {
            pattern: pattern.clone(),
        },
        Content::Badge {
            label,
            anchor,
            style,
        } => Payload::Badge {
            label: label.clone(),
            anchor_px: Point {
                x: anchor.x * width,
                y: anchor.y * height,
            },
            style: *style,
        },
        Content::Caption { text, rect, style } => Payload::Caption {
            text: text.clone(),
            rect_px: to_px(*rect, width, height),
            style: *style,
        },
        Content::ClickEffect {
            anchor,
            effect,
            style,
            onset,
            duration,
            easing,
        } => click_payload(
            *anchor,
            *effect,
            *style,
            (*onset, *duration, *easing),
            local,
            (width, height),
        ),
    })
}

/// Animation progress of a click effect at a layer-local time. Returns
/// `None` before onset; `Some((eased, linear))` while running and `None`
/// once the animation has completed.
fn click_progress(
    onset: Ticks,
    duration: Ticks,
    easing: Easing,
    local: Ticks,
) -> Option<(f64, f64)> {
    if local < onset {
        return None;
    }
    let elapsed = Ticks(local.0 - onset.0);
    if elapsed >= duration {
        return None;
    }
    let linear = elapsed.0 as f64 / duration.0 as f64;
    Some((easing.apply_over(linear, duration), linear))
}

fn click_payload(
    anchor: Point,
    effect: ClickShape,
    style: Style,
    (onset, duration, easing): (Ticks, Ticks, Easing),
    local: Ticks,
    canvas: (f64, f64),
) -> Payload {
    let (width, height) = canvas;
    let min_side = width.min(height);
    let centre = Point {
        x: anchor.x * width,
        y: anchor.y * height,
    };
    let progress = click_progress(onset, duration, easing, local);
    match effect {
        ClickShape::Ripple {
            max_radius,
            stroke_width,
        } => {
            let (radius_px, alpha) = match progress {
                Some((eased, linear)) => (max_radius * min_side * eased, 1.0 - linear),
                None => (0.0, 0.0),
            };
            Payload::Ripple {
                center_px: centre,
                radius_px,
                stroke_px: stroke_width * min_side,
                alpha,
                style,
            }
        }
        ClickShape::Highlight {
            half_width,
            half_height,
            grow,
            corner_radius,
        } => {
            let (scale, alpha) = match progress {
                Some((eased, linear)) => (1.0 + grow * eased, 1.0 - linear),
                None => (1.0, 0.0),
            };
            let (hw, hh) = (half_width * scale * width, half_height * scale * height);
            Payload::Highlight {
                rect_px: Rect {
                    x: centre.x - hw,
                    y: centre.y - hh,
                    width: 2.0 * hw,
                    height: 2.0 * hh,
                },
                corner_radius_px: corner_radius * min_side,
                alpha,
                style,
            }
        }
    }
}

fn layer_transform(layer: &Layer, local: Ticks) -> Transform {
    sample(&layer.transform, local).unwrap_or(Transform::IDENTITY)
}

/// Destination (canvas fractions) and visible crop (source fractions) of a media layer.
fn media_geometry(
    layer: &Layer,
    placement: Rect,
    crop: &[Keyframe<Rect>],
    local: Ticks,
) -> (Rect, Rect) {
    let dest = place(placement, layer_transform(layer, local));
    let crop = sample(crop, local).unwrap_or(Rect::FULL);
    (dest, crop)
}

/// Applies a transform about the placement centre. Scale is uniform.
fn place(placement: Rect, transform: Transform) -> Rect {
    let width = placement.width * transform.scale;
    let height = placement.height * transform.scale;
    let cx = placement.x + placement.width / 2.0;
    let cy = placement.y + placement.height / 2.0;
    Rect {
        x: cx - width / 2.0 + transform.dx,
        y: cy - height / 2.0 + transform.dy,
        width,
        height,
    }
}

/// Source time of a video layer at layer-local `local`. An empty retime is
/// identity. Otherwise the retime maps the time, and validation guarantees the
/// segments cover the layer.
fn video_source(retime: &[RetimeSegment], local: Ticks, asset: &AssetRef) -> SignedTicks {
    let raw = if retime.is_empty() {
        local.into()
    } else {
        source_time_at_signed(retime, local).unwrap_or_default()
    };
    match asset.duration {
        Some(duration) => raw.min(duration.into()),
        None => raw,
    }
}

/// Clamps a source time to the asset's known duration, if it has one.
fn clamp_to_asset(raw: Ticks, asset: &AssetRef) -> Ticks {
    match asset.duration {
        Some(duration) => raw.min(duration),
        None => raw,
    }
}

fn to_px(r: Rect, width: f64, height: f64) -> Rect {
    Rect {
        x: r.x * width,
        y: r.y * height,
        width: r.width * width,
        height: r.height * height,
    }
}

/// Finds the followed Video or Still layer and returns its asset, destination
/// (canvas fractions) and crop (source fractions) at `t`. `None` when the
/// layer is inactive at `t`.
fn follow_geometry<'a>(
    composition: &'a Composition,
    follows: &str,
    t: Ticks,
) -> Option<(&'a AssetRef, Rect, Rect)> {
    let target = composition.layers.iter().find(|l| l.id == follows)?;
    if !is_active(target.timing, t) {
        return None;
    }
    let local = Ticks(t.0 - target.timing.start.0);
    match &target.content {
        Content::Video {
            asset,
            placement,
            crop,
            ..
        }
        | Content::Still {
            asset,
            placement,
            crop,
        } => {
            let (dest, crop) = media_geometry(target, *placement, crop, local);
            Some((asset, dest, crop))
        }
        _ => None,
    }
}

/// Interpolated cursor state at a layer-local time: position and visibility.
/// Visibility holds from the earlier sample until the next one.
fn cursor_state(samples: &[CursorSample], local: Ticks) -> Option<(f64, f64, bool)> {
    let first = samples.first()?;
    if local <= first.at {
        return Some((first.x, first.y, first.visible));
    }
    let last = samples.last()?;
    if local >= last.at {
        return Some((last.x, last.y, last.visible));
    }
    let index = samples.partition_point(|s| s.at <= local) - 1;
    let a = &samples[index];
    let b = &samples[index + 1];
    let u = (local.0 - a.at.0) as f64 / (b.at.0 - a.at.0) as f64;
    Some((a.x + (b.x - a.x) * u, a.y + (b.y - a.y) * u, a.visible))
}

/// The parts of a cursor layer needed to place its sprite.
struct CursorSpec<'a> {
    follows: &'a str,
    scale: f64,
    sprite: &'a CursorSprite,
    samples: &'a [CursorSample],
}

fn cursor_payload(
    composition: &Composition,
    spec: &CursorSpec,
    local: Ticks,
    t: Ticks,
    canvas: (f64, f64),
) -> Payload {
    let (width, height) = canvas;
    let hidden = Payload::Cursor {
        asset_id: spec.sprite.asset.id.clone(),
        visible: false,
        tip_px: Point { x: 0.0, y: 0.0 },
        sprite_px: Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        },
    };
    let Some((x, y, sample_visible)) = cursor_state(spec.samples, local) else {
        return hidden;
    };
    let Some((source, dest, crop)) = follow_geometry(composition, spec.follows, t) else {
        return hidden;
    };

    // Source-normalised point to a fraction of the visible crop.
    let u = (x - crop.x) / crop.width;
    let v = (y - crop.y) / crop.height;
    let inside = (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v);

    // Canvas fractions per source pixel, so the sprite keeps source density.
    let per_px_x = dest.width / (crop.width * f64::from(source.width));
    let per_px_y = dest.height / (crop.height * f64::from(source.height));
    let tip = Point {
        x: dest.x + u * dest.width,
        y: dest.y + v * dest.height,
    };
    let scale = spec.scale;
    let hot = Point {
        x: spec.sprite.hotspot.x * scale * per_px_x,
        y: spec.sprite.hotspot.y * scale * per_px_y,
    };
    let sprite_norm = Rect {
        x: tip.x - hot.x,
        y: tip.y - hot.y,
        width: f64::from(spec.sprite.asset.width) * scale * per_px_x,
        height: f64::from(spec.sprite.asset.height) * scale * per_px_y,
    };

    Payload::Cursor {
        asset_id: spec.sprite.asset.id.clone(),
        visible: sample_visible && inside,
        tip_px: Point {
            x: tip.x * width,
            y: tip.y * height,
        },
        sprite_px: to_px(sprite_norm, width, height),
    }
}

/// Sub-frame offsets in ticks for a shutter of `shutter_degrees` sampled
/// `samples` times, centred on the frame time. The frame duration is
/// `TICKS_PER_SECOND * den / num`, exact for NTSC rates, and each offset is
/// rounded to the nearest tick.
fn blur_offsets(samples: u32, shutter_degrees: f64, fps: Rational) -> Vec<i64> {
    let frame_ticks = TICKS_PER_SECOND as f64 * f64::from(fps.den) / f64::from(fps.num);
    let count = f64::from(samples);
    let shutter = shutter_degrees / 360.0;
    (0..samples)
        .map(|k| {
            let u = (f64::from(k) + 0.5) / count - 0.5;
            (u * shutter * frame_ticks).round() as i64
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Canvas, Lerp, MotionBlur, Shadow, Stop, Track, SCHEMA};

    const EPS: f64 = 1e-6;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < EPS
    }

    fn canvas() -> Canvas {
        Canvas {
            width: 1920,
            height: 1080,
        }
    }

    fn fps() -> Rational {
        Rational::new(30, 1)
    }

    fn asset(id: &str, width: u32, height: u32, duration_ms: Option<u64>) -> AssetRef {
        AssetRef {
            id: id.into(),
            blake3: format!("blake3-{id}"),
            width,
            height,
            duration: duration_ms.map(Ticks::from_ms),
        }
    }

    fn rgba(a: f64) -> Rgba {
        Rgba {
            r: 0.1,
            g: 0.2,
            b: 0.3,
            a,
        }
    }

    fn style() -> Style {
        Style {
            foreground: rgba(1.0),
            background: rgba(0.5),
        }
    }

    fn layer(id: &str, start_ms: u64, end_ms: u64, content: Content) -> Layer {
        Layer {
            id: id.into(),
            timing: Timing {
                start: Ticks::from_ms(start_ms),
                end: Ticks::from_ms(end_ms),
            },
            transform: Vec::new(),
            opacity: Vec::new(),
            clip: None,
            shadow: None,
            motion_blur: None,
            content,
        }
    }

    fn video(id: &str, source: AssetRef, start_ms: u64, end_ms: u64) -> Layer {
        layer(
            id,
            start_ms,
            end_ms,
            Content::Video {
                asset: source,
                placement: Rect::FULL,
                crop: Vec::new(),
                retime: Vec::new(),
            },
        )
    }

    fn composition(layers: Vec<Layer>) -> Composition {
        let mut c = Composition::new(canvas(), fps(), Ticks::from_ms(10_000));
        c.layers = layers;
        c
    }

    fn kf<T>(at_ms: u64, value: T) -> Keyframe<T> {
        Keyframe {
            at: Ticks::from_ms(at_ms),
            value,
            easing: Easing::Linear,
        }
    }

    fn cursor_layer(follows: &str, samples: Vec<CursorSample>) -> Layer {
        layer(
            "cursor",
            0,
            10_000,
            Content::Cursor {
                follows: follows.into(),
                scale: 1.0,
                sprite: CursorSprite {
                    asset: asset("arrow", 32, 32, None),
                    hotspot: Point { x: 4.0, y: 4.0 },
                },
                samples,
            },
        )
    }

    fn sample_at(at_ms: u64, x: f64, y: f64, visible: bool) -> CursorSample {
        CursorSample {
            at: Ticks::from_ms(at_ms),
            x,
            y,
            visible,
        }
    }

    fn payload(frame: &FrameDescription, id: &str) -> Payload {
        frame
            .layers
            .iter()
            .find(|l| l.id == id)
            .unwrap_or_else(|| panic!("layer {id} not active"))
            .payload
            .clone()
    }

    // --- keyframe sampling and easing -----------------------------------------

    /// `sample` takes layer-local `Ticks`; these tests think in milliseconds, which
    /// convert exactly (705,600 ticks per ms).
    fn sample_ms<T: Lerp>(track: &[Keyframe<T>], local_ms: u64) -> Option<T> {
        sample(track, Ticks::from_ms(local_ms))
    }

    #[test]
    fn linear_track_interpolates_between_keyframes_and_holds_at_the_ends() {
        let track = vec![kf(0, 0.0), kf(1000, 1.0)];
        assert!(close(sample_ms(&track, 250).unwrap(), 0.25));
        assert!(close(sample_ms(&track, 0).unwrap(), 0.0));
        assert!(close(sample_ms(&track, 1000).unwrap(), 1.0));
        assert!(close(sample_ms(&track, 5000).unwrap(), 1.0));
    }

    #[test]
    fn track_holds_first_value_before_its_first_keyframe() {
        let track = vec![kf(100, 0.5), kf(200, 0.8)];
        assert!(close(sample_ms(&track, 0).unwrap(), 0.5));
        assert!(close(sample_ms(&track, 300).unwrap(), 0.8));
        let empty: Track<f64> = Vec::new();
        assert!(sample_ms(&empty, 10).is_none());
    }

    #[test]
    fn easing_shapes_each_segment_by_its_starting_keyframe() {
        let ease_in = vec![
            Keyframe {
                at: Ticks::from_ms(0),
                value: 0.0,
                easing: Easing::EaseIn,
            },
            kf(1000, 1.0),
        ];
        assert!(close(sample_ms(&ease_in, 500).unwrap(), 0.125));

        let ease_in_out = vec![
            Keyframe {
                at: Ticks::from_ms(0),
                value: 0.0,
                easing: Easing::EaseInOut,
            },
            kf(1000, 1.0),
        ];
        assert!(close(sample_ms(&ease_in_out, 500).unwrap(), 0.5));
        assert!(sample_ms(&ease_in_out, 250).unwrap() < 0.25);

        let bezier_linear = vec![
            Keyframe {
                at: Ticks::from_ms(0),
                value: 0.0,
                easing: Easing::CubicBezier {
                    x1: 0.0,
                    y1: 0.0,
                    x2: 1.0,
                    y2: 1.0,
                },
            },
            kf(1000, 1.0),
        ];
        assert!((sample_ms(&bezier_linear, 250).unwrap() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn hold_easing_keeps_its_value_until_the_next_keyframe() {
        let track = vec![
            Keyframe {
                at: Ticks::from_ms(0),
                value: 0.0,
                easing: Easing::Hold,
            },
            kf(1000, 1.0),
        ];
        assert!(close(sample_ms(&track, 999).unwrap(), 0.0));
        assert!(close(sample_ms(&track, 1000).unwrap(), 1.0));
    }

    // --- evaluation at keyframes and between them -----------------------------

    #[test]
    fn transform_keyframes_scale_about_the_placement_centre() {
        let mut v = video("screen", asset("screen-src", 1920, 1080, None), 0, 10_000);
        v.transform = vec![
            Keyframe {
                at: Ticks::from_ms(0),
                value: Transform {
                    dx: 0.0,
                    dy: 0.0,
                    scale: 1.0,
                },
                easing: Easing::Linear,
            },
            Keyframe {
                at: Ticks::from_ms(1000),
                value: Transform {
                    dx: 0.0,
                    dy: 0.0,
                    scale: 2.0,
                },
                easing: Easing::Linear,
            },
        ];
        let c = composition(vec![v]);

        let at_start = evaluate_ms(&c, 0).unwrap();
        let Payload::Video { dest_px, .. } = payload(&at_start, "screen") else {
            panic!("video payload")
        };
        assert!(
            close(dest_px.x, 0.0) && close(dest_px.width, 1920.0) && close(dest_px.height, 1080.0)
        );

        let midway = evaluate_ms(&c, 500).unwrap();
        let Payload::Video { dest_px, .. } = payload(&midway, "screen") else {
            panic!("video payload")
        };
        assert!(close(dest_px.width, 2880.0), "width {}", dest_px.width);
        assert!(close(dest_px.x, -480.0), "x {}", dest_px.x);

        let at_end = evaluate_ms(&c, 1000).unwrap();
        let Payload::Video { dest_px, .. } = payload(&at_end, "screen") else {
            panic!("video payload")
        };
        assert!(close(dest_px.width, 3840.0));
        assert!(close(dest_px.x, -960.0));
    }

    #[test]
    fn opacity_track_is_sampled_at_layer_local_time() {
        let mut v = video("screen", asset("screen-src", 1920, 1080, None), 1000, 5000);
        v.opacity = vec![kf(0, 0.0), kf(2000, 1.0)];
        let c = composition(vec![v]);
        let frame = evaluate_ms(&c, 2000).unwrap();
        assert!(close(frame.layers[0].opacity, 0.5));
    }

    #[test]
    fn video_source_time_follows_speed_and_clamps_to_media_duration() {
        let mut v = video(
            "screen",
            asset("screen-src", 1920, 1080, Some(2000)),
            1000,
            5000,
        );
        // Source 500 ms onward at double speed over the 4000 ms layer: the
        // segment covers 8000 ms of source in 4000 ms of output.
        if let Content::Video { retime, .. } = &mut v.content {
            *retime = vec![RetimeSegment::Play {
                source_in: Ticks::from_ms(500),
                source_out: Ticks::from_ms(8500),
                speed: 2.0,
            }];
        }
        let c = composition(vec![v]);

        let early = evaluate_ms(&c, 1500).unwrap();
        let Payload::Video { source, .. } = payload(&early, "screen") else {
            panic!()
        };
        assert_eq!(source, Ticks::from_ms(1500));

        let late = evaluate_ms(&c, 4000).unwrap();
        let Payload::Video { source, .. } = payload(&late, "screen") else {
            panic!()
        };
        assert_eq!(
            source,
            Ticks::from_ms(2000),
            "clamped to the 2000 ms media duration"
        );
    }

    #[test]
    fn crop_keyframes_pan_the_visible_region_of_a_still() {
        let still = layer(
            "photo",
            0,
            10_000,
            Content::Still {
                asset: asset("photo-src", 4000, 3000, None),
                placement: Rect::FULL,
                crop: vec![
                    kf(
                        0,
                        Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 1.0,
                            height: 1.0,
                        },
                    ),
                    kf(
                        1000,
                        Rect {
                            x: 0.2,
                            y: 0.2,
                            width: 0.5,
                            height: 0.5,
                        },
                    ),
                ],
            },
        );
        let c = composition(vec![still]);
        let frame = evaluate_ms(&c, 1000).unwrap();
        let Payload::Still { crop, .. } = payload(&frame, "photo") else {
            panic!()
        };
        assert!(close(crop.x, 0.2) && close(crop.width, 0.5));
    }

    // --- clipping, shadows, blur ----------------------------------------------

    #[test]
    fn rounded_clip_radius_scales_with_the_shorter_canvas_side() {
        let mut v = video("screen", asset("screen-src", 1920, 1080, None), 0, 10_000);
        v.clip = Some(Clip::RoundedRect { radius: 0.02 });
        v.shadow = Some(Shadow {
            offset_x: 0.0,
            offset_y: 0.01,
            blur: 0.02,
            color: rgba(0.4),
        });
        let c = composition(vec![v]);
        let frame = evaluate_ms(&c, 0).unwrap();
        let f = &frame.layers[0];
        let Some(ClipPx::RoundedRect { radius_px }) = f.clip else {
            panic!("rounded clip")
        };
        assert!(close(radius_px, 21.6), "radius {radius_px}");
        let shadow = f.shadow.expect("shadow");
        assert!(close(shadow.offset_y_px, 10.8) && close(shadow.blur_px, 21.6));
    }

    #[test]
    fn webcam_is_independently_timed_with_its_own_source_offset() {
        let screen = video("screen", asset("screen-src", 1920, 1080, None), 0, 10_000);
        let mut webcam = layer(
            "webcam",
            3000,
            6000,
            Content::Webcam {
                asset: asset("cam-src", 1280, 720, None),
                placement: Rect {
                    x: 0.8,
                    y: 0.7,
                    width: 0.18,
                    height: 0.25,
                },
                source_start: Ticks::from_ms(4000),
            },
        );
        webcam.clip = Some(Clip::Circle);
        let c = composition(vec![screen, webcam]);

        let before = evaluate_ms(&c, 2000).unwrap();
        assert!(before.layers.iter().all(|l| l.id != "webcam"));

        let during = evaluate_ms(&c, 3500).unwrap();
        let Payload::Webcam { source, .. } = payload(&during, "webcam") else {
            panic!()
        };
        assert_eq!(source, Ticks::from_ms(4500));
        let cam = during.layers.iter().find(|l| l.id == "webcam").unwrap();
        assert_eq!(cam.clip, Some(ClipPx::Circle));
    }

    #[test]
    fn motion_blur_offsets_are_centred_on_the_frame_time() {
        let mut v = video("screen", asset("screen-src", 1920, 1080, None), 0, 10_000);
        v.motion_blur = Some(MotionBlur {
            shutter_degrees: 180.0,
            samples: 4,
        });
        let c = composition(vec![v]);
        let frame = evaluate_ms(&c, 0).unwrap();
        let offsets = &frame.layers[0]
            .motion_blur
            .as_ref()
            .expect("blur")
            .offsets_ticks;
        // 30 fps frame = 23,520,000 ticks; a 180 degree shutter sampled 4 times
        // spreads offsets over half a frame, -6.25 ms and +6.25 ms at the ends.
        assert_eq!(offsets.len(), 4);
        assert_eq!(offsets[0], -4_410_000);
        assert_eq!(offsets[3], 4_410_000);
        assert_eq!(offsets.iter().sum::<i64>(), 0);
    }

    // --- layer order, overlays, cursor ----------------------------------------

    #[test]
    fn layers_are_emitted_in_stack_order_back_to_front() {
        let background = layer(
            "bg",
            0,
            10_000,
            Content::Background {
                pattern: Pattern::Solid { color: rgba(1.0) },
            },
        );
        let screen = video("screen", asset("screen-src", 1920, 1080, None), 0, 10_000);
        let cursor = cursor_layer("screen", vec![sample_at(0, 0.5, 0.5, true)]);
        let badge = layer(
            "badge",
            0,
            10_000,
            Content::Badge {
                label: "Ctrl-S".into(),
                anchor: Point { x: 0.5, y: 0.5 },
                style: style(),
            },
        );
        let c = composition(vec![background, screen, cursor, badge]);

        let frame = evaluate_ms(&c, 100).unwrap();
        let ids: Vec<&str> = frame.layers.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, ["bg", "screen", "cursor", "badge"]);
        let indices: Vec<usize> = frame.layers.iter().map(|l| l.stack_index).collect();
        assert_eq!(indices, [0, 1, 2, 3]);
    }

    #[test]
    fn badge_anchor_is_placed_in_canvas_pixels() {
        let badge = layer(
            "badge",
            0,
            10_000,
            Content::Badge {
                label: "Save".into(),
                anchor: Point { x: 0.25, y: 0.5 },
                style: style(),
            },
        );
        let c = composition(vec![badge]);
        let frame = evaluate_ms(&c, 0).unwrap();
        let Payload::Badge { anchor_px, .. } = payload(&frame, "badge") else {
            panic!()
        };
        assert!(close(anchor_px.x, 480.0) && close(anchor_px.y, 540.0));
    }

    #[test]
    fn cursor_tip_and_sprite_follow_a_zoomed_source_layer() {
        let mut screen = video("screen", asset("screen-src", 1920, 1080, None), 0, 10_000);
        // Show the top-left quarter of the source (half width and height) across the canvas.
        if let Content::Video { crop, .. } = &mut screen.content {
            *crop = vec![kf(
                0,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.5,
                    height: 0.5,
                },
            )];
        }
        let c = composition(vec![
            screen,
            cursor_layer("screen", vec![sample_at(0, 0.25, 0.25, true)]),
        ]);
        let frame = evaluate_ms(&c, 0).unwrap();
        let Payload::Cursor {
            visible,
            tip_px,
            sprite_px,
            ..
        } = payload(&frame, "cursor")
        else {
            panic!()
        };
        assert!(visible);
        // The source point (0.25, 0.25) is the centre of the visible crop, so it lands at canvas centre.
        assert!(
            close(tip_px.x, 960.0) && close(tip_px.y, 540.0),
            "tip {tip_px:?}"
        );
        // Source density: 32 sprite pixels become 64 canvas pixels in a 2x zoom; hotspot is 8 px in.
        assert!(
            close(sprite_px.width, 64.0) && close(sprite_px.height, 64.0),
            "sprite {sprite_px:?}"
        );
        assert!(close(sprite_px.x, 952.0) && close(sprite_px.y, 532.0));
    }

    #[test]
    fn cursor_outside_the_visible_crop_is_hidden() {
        let mut screen = video("screen", asset("screen-src", 1920, 1080, None), 0, 10_000);
        if let Content::Video { crop, .. } = &mut screen.content {
            *crop = vec![kf(
                0,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.5,
                    height: 0.5,
                },
            )];
        }
        let c = composition(vec![
            screen,
            cursor_layer("screen", vec![sample_at(0, 0.9, 0.9, true)]),
        ]);
        let frame = evaluate_ms(&c, 0).unwrap();
        let Payload::Cursor { visible, .. } = payload(&frame, "cursor") else {
            panic!()
        };
        assert!(!visible);
    }

    #[test]
    fn cursor_interpolates_position_and_holds_visibility_from_the_earlier_sample() {
        let screen = video("screen", asset("screen-src", 1920, 1080, None), 0, 10_000);
        let samples = vec![
            sample_at(0, 0.0, 0.5, true),
            sample_at(1000, 1.0, 0.5, false),
        ];
        let c = composition(vec![screen, cursor_layer("screen", samples)]);

        let mid = evaluate_ms(&c, 500).unwrap();
        let Payload::Cursor {
            visible, tip_px, ..
        } = payload(&mid, "cursor")
        else {
            panic!()
        };
        assert!(visible, "earlier sample visibility holds");
        assert!(close(tip_px.x, 960.0) && close(tip_px.y, 540.0));

        let later = evaluate_ms(&c, 1000).unwrap();
        let Payload::Cursor { visible, .. } = payload(&later, "cursor") else {
            panic!()
        };
        assert!(!visible, "idle hide takes effect at the sample");
    }

    #[test]
    fn cursor_is_hidden_while_its_followed_layer_is_inactive() {
        let screen = video(
            "screen",
            asset("screen-src", 1920, 1080, None),
            2000,
            10_000,
        );
        let c = composition(vec![
            screen,
            cursor_layer("screen", vec![sample_at(0, 0.5, 0.5, true)]),
        ]);
        let before = evaluate_ms(&c, 1000).unwrap();
        assert!(before.layers.iter().all(|l| l.id != "screen"));
        let Payload::Cursor { visible, .. } = payload(&before, "cursor") else {
            panic!()
        };
        assert!(!visible);
    }

    #[test]
    fn caption_rect_is_scaled_to_canvas_pixels() {
        let caption = layer(
            "caption",
            0,
            10_000,
            Content::Caption {
                text: "Open the export menu".into(),
                rect: Rect {
                    x: 0.1,
                    y: 0.8,
                    width: 0.8,
                    height: 0.1,
                },
                style: style(),
            },
        );
        let c = composition(vec![caption]);
        let frame = evaluate_ms(&c, 0).unwrap();
        let Payload::Caption { rect_px, .. } = payload(&frame, "caption") else {
            panic!()
        };
        assert!(
            close(rect_px.x, 192.0) && close(rect_px.width, 1536.0) && close(rect_px.height, 108.0)
        );
    }

    // --- validation ------------------------------------------------------------

    #[test]
    fn rejects_wrong_schema_duplicate_ids_and_out_of_range_times() {
        let mut wrong = composition(vec![]);
        wrong.schema = "rightkit.composition.v0".into();
        assert!(matches!(
            evaluate_ms(&wrong, 0),
            Err(CompositionError::Schema(_))
        ));

        let dup = composition(vec![
            video("screen", asset("a", 10, 10, None), 0, 10_000),
            video("screen", asset("b", 10, 10, None), 0, 10_000),
        ]);
        assert!(
            matches!(evaluate_ms(&dup, 0), Err(CompositionError::LayerId(id)) if id == "screen")
        );

        let ok = composition(vec![video("screen", asset("a", 10, 10, None), 0, 10_000)]);
        assert!(matches!(
            evaluate_ms(&ok, 10_000),
            Err(CompositionError::OutOfRange { .. })
        ));
    }

    #[test]
    fn rejects_transform_on_background_and_cursor_following_a_later_layer() {
        let mut bg = layer(
            "bg",
            0,
            10_000,
            Content::Background {
                pattern: Pattern::Solid { color: rgba(1.0) },
            },
        );
        bg.transform = vec![kf(0, Transform::IDENTITY)];
        assert!(matches!(
            evaluate_ms(&composition(vec![bg]), 0),
            Err(CompositionError::Invalid { .. })
        ));

        let early_cursor = cursor_layer("screen", vec![sample_at(0, 0.5, 0.5, true)]);
        let c = composition(vec![
            early_cursor,
            video("screen", asset("a", 10, 10, None), 0, 10_000),
        ]);
        assert!(
            matches!(evaluate_ms(&c, 0), Err(CompositionError::Invalid { layer, .. }) if layer == "cursor")
        );
    }

    #[test]
    fn rejects_unsorted_keyframes_bad_opacity_and_bezier_points() {
        let mut unsorted = video("screen", asset("a", 10, 10, None), 0, 10_000);
        unsorted.opacity = vec![kf(500, 0.5), kf(100, 1.0)];
        assert!(matches!(
            evaluate_ms(&composition(vec![unsorted]), 0),
            Err(CompositionError::Invalid { .. })
        ));

        let mut bad_opacity = video("screen", asset("a", 10, 10, None), 0, 10_000);
        bad_opacity.opacity = vec![kf(0, 1.5)];
        assert!(matches!(
            evaluate_ms(&composition(vec![bad_opacity]), 0),
            Err(CompositionError::Invalid { .. })
        ));

        let mut bad_bezier = video("screen", asset("a", 10, 10, None), 0, 10_000);
        bad_bezier.opacity = vec![
            Keyframe {
                at: Ticks::from_ms(0),
                value: 1.0,
                easing: Easing::CubicBezier {
                    x1: 1.5,
                    y1: 0.0,
                    x2: 0.5,
                    y2: 1.0,
                },
            },
            kf(1000, 0.0),
        ];
        assert!(matches!(
            evaluate_ms(&composition(vec![bad_bezier]), 0),
            Err(CompositionError::Invalid { .. })
        ));
    }

    #[test]
    fn rejects_layers_whose_timing_exceeds_the_composition() {
        let late = video("screen", asset("a", 10, 10, None), 5000, 20_000);
        assert!(matches!(
            evaluate_ms(&composition(vec![late]), 0),
            Err(CompositionError::Invalid { .. })
        ));
    }

    // --- serialisation and the edit-reopen round trip ---------------------------

    fn full_composition() -> Composition {
        let mut screen = video(
            "screen",
            asset("screen-src", 1920, 1080, Some(8000)),
            0,
            8000,
        );
        screen.transform = vec![
            Keyframe {
                at: Ticks::from_ms(0),
                value: Transform::IDENTITY,
                easing: Easing::EaseInOut,
            },
            Keyframe {
                at: Ticks::from_ms(2000),
                value: Transform {
                    dx: -0.1,
                    dy: 0.0,
                    scale: 1.6,
                },
                easing: Easing::Hold,
            },
            Keyframe {
                at: Ticks::from_ms(4000),
                value: Transform {
                    dx: 0.0,
                    dy: 0.0,
                    scale: 1.0,
                },
                easing: Easing::CubicBezier {
                    x1: 0.2,
                    y1: 0.0,
                    x2: 0.0,
                    y2: 1.0,
                },
            },
        ];
        screen.clip = Some(Clip::RoundedRect { radius: 0.015 });
        screen.shadow = Some(Shadow {
            offset_x: 0.0,
            offset_y: 0.008,
            blur: 0.02,
            color: rgba(0.35),
        });
        screen.motion_blur = Some(MotionBlur {
            shutter_degrees: 180.0,
            samples: 5,
        });

        let background = layer(
            "bg",
            0,
            8000,
            Content::Background {
                pattern: Pattern::LinearGradient {
                    angle_deg: 135.0,
                    stops: vec![
                        Stop {
                            at: 0.0,
                            color: rgba(1.0),
                        },
                        Stop {
                            at: 1.0,
                            color: rgba(0.2),
                        },
                    ],
                },
            },
        );
        let webcam = layer(
            "cam",
            1000,
            6000,
            Content::Webcam {
                asset: asset("cam-src", 1280, 720, Some(9000)),
                placement: Rect {
                    x: 0.78,
                    y: 0.68,
                    width: 0.2,
                    height: 0.28,
                },
                source_start: Ticks::from_ms(500),
            },
        );
        let cursor = cursor_layer(
            "screen",
            vec![
                sample_at(0, 0.2, 0.2, true),
                sample_at(3000, 0.6, 0.4, true),
                sample_at(5000, 0.6, 0.4, false),
            ],
        );
        let badge = layer(
            "badge",
            2000,
            3500,
            Content::Badge {
                label: "Ctrl-S".into(),
                anchor: Point { x: 0.5, y: 0.1 },
                style: style(),
            },
        );
        let caption = layer(
            "caption",
            0,
            8000,
            Content::Caption {
                text: "Press Control S to save".into(),
                rect: Rect {
                    x: 0.1,
                    y: 0.85,
                    width: 0.8,
                    height: 0.08,
                },
                style: style(),
            },
        );
        let mut c = Composition::new(canvas(), fps(), Ticks::from_ms(10_000));
        c.layers = vec![background, screen, webcam, cursor, badge, caption];
        c
    }

    #[test]
    fn composition_survives_serialisation_with_identical_frames() {
        let original = full_composition();
        validate(&original).expect("fixture is valid");
        let json = serde_json::to_string_pretty(&original).unwrap();
        assert!(json.contains("\"schema\": \"rightkit.composition.v2\""));
        let reopened: Composition = serde_json::from_str(&json).unwrap();
        assert_eq!(reopened, original);

        for t in [0, 1, 999, 2000, 3000, 3499, 3500, 4500, 6000, 7999] {
            assert_eq!(
                evaluate_ms(&original, t).unwrap(),
                evaluate_ms(&reopened, t).unwrap(),
                "frame {t}"
            );
        }
    }

    #[test]
    fn edit_then_reopen_changes_only_the_edited_frames() {
        let original = full_composition();
        let before = evaluate_ms(&original, 2000).unwrap();

        let mut edited = original.clone();
        if let Some(screen) = edited.layers.iter_mut().find(|l| l.id == "screen") {
            screen.transform[1].value = Transform {
                dx: 0.0,
                dy: 0.0,
                scale: 2.0,
            };
        }
        let json = serde_json::to_string(&edited).unwrap();
        let reopened: Composition = serde_json::from_str(&json).unwrap();
        assert_eq!(reopened, edited);

        let after = evaluate_ms(&reopened, 2000).unwrap();
        assert_ne!(before, after, "the edited keyframe changes its frame");
        let Payload::Video { dest_px, .. } = payload(&after, "screen") else {
            panic!()
        };
        assert!(
            close(dest_px.width, 3840.0),
            "edited scale 2.0 applied, got {}",
            dest_px.width
        );

        // Frames after the last keyframe of the edited track are unchanged.
        assert_eq!(
            evaluate_ms(&original, 5000).unwrap(),
            evaluate_ms(&reopened, 5000).unwrap()
        );
    }

    // --- click effects ---------------------------------------------------------

    fn colour(a: f64) -> Rgba {
        Rgba {
            r: 0.9,
            g: 0.4,
            b: 0.1,
            a,
        }
    }

    fn click_style() -> Style {
        Style {
            foreground: colour(1.0),
            background: colour(0.25),
        }
    }

    fn click_layer(effect: ClickShape, onset_ms: u64, duration_ms: u64, easing: Easing) -> Layer {
        Layer {
            id: "click".into(),
            timing: Timing {
                start: Ticks::from_ms(0),
                end: Ticks::from_ms(2000),
            },
            transform: Vec::new(),
            opacity: Vec::new(),
            clip: None,
            shadow: None,
            motion_blur: None,
            content: Content::ClickEffect {
                anchor: Point { x: 0.5, y: 0.5 },
                effect,
                style: click_style(),
                onset: Ticks::from_ms(onset_ms),
                duration: Ticks::from_ms(duration_ms),
                easing,
            },
        }
    }

    fn composition_with(layer: Layer) -> Composition {
        Composition {
            schema: SCHEMA.to_string(),
            canvas: canvas(),
            fps: Rational::new(30, 1),
            duration: Ticks::from_ms(3000),
            layers: vec![layer],
        }
    }

    fn ripple_at(composition: &Composition, t_ms: u64) -> (f64, f64) {
        let frame = evaluate_ms(composition, t_ms).expect("evaluates");
        match frame.layers.first().map(|l| &l.payload) {
            Some(Payload::Ripple {
                radius_px, alpha, ..
            }) => (*radius_px, *alpha),
            other => panic!("expected a ripple at {t_ms} ms, got {other:?}"),
        }
    }

    #[test]
    fn ripple_is_timed_by_onset_and_duration() {
        let ripple = ClickShape::Ripple {
            max_radius: 0.1,
            stroke_width: 0.01,
        };
        let composition = composition_with(click_layer(ripple, 500, 1000, Easing::Linear));

        // Before onset the ring is absent: zero radius and alpha.
        assert_eq!(ripple_at(&composition, 400), (0.0, 0.0));
        // At onset it starts at zero radius at full alpha.
        assert_eq!(ripple_at(&composition, 500), (0.0, 1.0));
        // Halfway: linear easing, radius = 0.1 * 1080 * 0.5, alpha 0.5.
        let (radius, alpha) = ripple_at(&composition, 1000);
        assert!((radius - 54.0).abs() < EPS, "radius {radius}");
        assert!((alpha - 0.5).abs() < EPS, "alpha {alpha}");
        // At and after completion the ring is gone again.
        assert_eq!(ripple_at(&composition, 1500), (0.0, 0.0));
        assert_eq!(ripple_at(&composition, 1900), (0.0, 0.0));
    }

    #[test]
    fn ripple_radius_follows_spring_without_overshoot_when_critical() {
        let max_radius = 0.1;
        let composition = composition_with(click_layer(
            ClickShape::Ripple {
                max_radius,
                stroke_width: 0.01,
            },
            0,
            1000,
            Easing::Spring {
                stiffness: 100.0,
                damping: 20.0,
                mass: 1.0,
            },
        ));
        let limit = max_radius * 1080.0 + EPS;
        for t in (0..1000).step_by(20) {
            let (radius, _) = ripple_at(&composition, t);
            assert!(radius <= limit, "radius {radius} exceeds {limit} at {t} ms");
        }
    }

    #[test]
    fn highlight_grows_and_fades_within_its_animation() {
        let highlight = ClickShape::Highlight {
            half_width: 0.1,
            half_height: 0.05,
            grow: 0.5,
            corner_radius: 0.01,
        };
        let composition = composition_with(click_layer(highlight, 200, 800, Easing::Linear));

        let rect_at = |t_ms: u64| {
            let frame = evaluate_ms(&composition, t_ms).expect("evaluates");
            match &frame.layers[0].payload {
                Payload::Highlight { rect_px, alpha, .. } => (*rect_px, *alpha),
                other => panic!("expected highlight, got {other:?}"),
            }
        };

        let (start, start_alpha) = rect_at(200);
        let (mid, mid_alpha) = rect_at(600);
        // Width at onset is 2 * 0.1 * 1920; the box grows by (1 + 0.5 * eased).
        assert!((start.width - 2.0 * 0.1 * 1920.0).abs() < EPS);
        assert!(mid.width > start.width);
        assert!((start_alpha - 1.0).abs() < EPS);
        assert!((mid_alpha - 0.5).abs() < EPS);
        // Centred on the anchor throughout.
        assert!((mid.x + mid.width / 2.0 - 960.0).abs() < EPS);
        assert!((mid.y + mid.height / 2.0 - 540.0).abs() < EPS);
        // Gone once the animation has completed.
        assert_eq!(rect_at(1000).1, 0.0);
    }

    #[test]
    fn click_effect_json_round_trips_and_defaults_to_ease_out() {
        let composition = composition_with(click_layer(
            ClickShape::Highlight {
                half_width: 0.1,
                half_height: 0.1,
                grow: 0.2,
                corner_radius: 0.0,
            },
            0,
            500,
            Easing::Spring {
                stiffness: 50.0,
                damping: 6.0,
                mass: 2.0,
            },
        ));
        let json = serde_json::to_string(&composition).expect("serialises");
        let back: Composition = serde_json::from_str(&json).expect("deserialises");
        assert_eq!(back, composition);

        let without_easing = r#"{"schema":"rightkit.composition.v2","canvas":{"width":1920,"height":1080},"fps":{"num":30,"den":1},"duration_ticks":2116800000,"layers":[{"id":"c","timing":{"start_ticks":0,"end_ticks":705600000},"content":{"kind":"click_effect","anchor":{"x":0.5,"y":0.5},"effect":{"shape":"ripple","max_radius":0.05,"stroke_width":0.005},"style":{"foreground":{"r":1,"g":1,"b":1,"a":1},"background":{"r":0,"g":0,"b":0,"a":0}},"onset_ticks":0,"duration_ticks":352800000}}]}"#;
        let parsed: Composition = serde_json::from_str(without_easing).expect("deserialises");
        match &parsed.layers[0].content {
            Content::ClickEffect { easing, .. } => assert_eq!(*easing, Easing::EaseOut),
            other => panic!("unexpected content {other:?}"),
        }
    }

    #[test]
    fn rejects_invalid_spring_and_click_parameters() {
        let good = ClickShape::Ripple {
            max_radius: 0.1,
            stroke_width: 0.01,
        };
        let bad_spring = Easing::Spring {
            stiffness: 0.0,
            damping: 1.0,
            mass: 1.0,
        };
        let rejected = [
            click_layer(good, 0, 0, Easing::Linear),
            click_layer(good, 0, 100, bad_spring),
            click_layer(
                ClickShape::Ripple {
                    max_radius: -0.1,
                    stroke_width: 0.01,
                },
                0,
                100,
                Easing::Linear,
            ),
            click_layer(
                ClickShape::Highlight {
                    half_width: 0.1,
                    half_height: 0.1,
                    grow: -1.0,
                    corner_radius: 0.0,
                },
                0,
                100,
                Easing::Linear,
            ),
        ];
        for layer in rejected {
            assert!(evaluate_ms(&composition_with(layer), 0).is_err());
        }

        // A spring on an opacity track is validated too.
        let mut layer = click_layer(good, 0, 100, Easing::Linear);
        layer.content = Content::Background {
            pattern: Pattern::Solid { color: colour(1.0) },
        };
        layer.opacity = vec![
            Keyframe {
                at: Ticks::from_ms(0),
                value: 0.0,
                easing: Easing::Spring {
                    stiffness: 10.0,
                    damping: -1.0,
                    mass: 1.0,
                },
            },
            Keyframe {
                at: Ticks::from_ms(500),
                value: 1.0,
                easing: Easing::Linear,
            },
        ];
        assert!(evaluate_ms(&composition_with(layer), 0).is_err());
    }

    // --- signed sources, frame ownership and fade bits (CutRight parity) -------

    mod parity {
        use super::*;
        use crate::{FrameFade, Opacity, OpacityError};

        fn ft(fps: Rational, frame: i64) -> i128 {
            let n = i128::from(frame) * i128::from(fps.den) * 705_600_000;
            let d = i128::from(fps.num);
            let q = n.div_euclid(d);
            let r = n.rem_euclid(d);
            q + i128::from(2 * r > d)
        }

        fn tick(fps: Rational, frame: i64) -> Ticks {
            Ticks(u64::try_from(ft(fps, frame)).unwrap())
        }

        fn reference_opacity(start: i64, frames: i64, fade_in: i64, fade_out: i64, f: i64) -> f32 {
            let into = f - start;
            let remaining = frames - into - 1;
            let mut opacity = 1.0f32;
            if fade_in > 0 {
                opacity = opacity.min((into + 1) as f32 / fade_in as f32);
            }
            if fade_out > 0 {
                opacity = opacity.min((remaining + 1) as f32 / fade_out as f32);
            }
            opacity.clamp(0.0, 1.0)
        }

        fn layer(start: Ticks, end: Ticks, retime: Vec<RetimeSegment>) -> Layer {
            Layer {
                id: "clip".into(),
                timing: Timing { start, end },
                transform: vec![],
                opacity: vec![],
                clip: None,
                shadow: None,
                motion_blur: None,
                content: Content::Video {
                    asset: AssetRef {
                        id: "input".into(),
                        blake3: String::new(),
                        width: 1920,
                        height: 1080,
                        duration: None,
                    },
                    placement: Rect::FULL,
                    crop: vec![],
                    retime,
                },
            }
        }

        fn composition(fps: Rational, layers: Vec<Layer>, frames: i64) -> Composition {
            let mut c = Composition::new(
                Canvas {
                    width: 1920,
                    height: 1080,
                },
                fps,
                tick(fps, frames),
            );
            c.layers = layers;
            c
        }

        fn source(c: &Composition, t: Ticks) -> SignedTicks {
            match evaluate_v3(c, t).unwrap().layers[0].payload {
                PayloadV3::Video { source, .. } => source,
                ref other => panic!("expected video, got {other:?}"),
            }
        }

        #[test]
        fn source_parity_all_frames_and_boundary_ticks() {
            for fps in [
                Rational::new(11, 1),
                Rational::new(13, 1),
                Rational::new(30, 1),
                Rational::new(30000, 1001),
            ] {
                for start in [0, 1, 4, 13] {
                    for source_in in [
                        -705_600_000i128,
                        7,
                        999_999_999_000,
                        i128::from(u64::MAX) - 10_000_000_000,
                    ] {
                        let frames = 12;
                        let retime = vec![RetimeSegment::FramePlay {
                            source_in: SignedTicks(source_in),
                            fps,
                            start_frame: start,
                            frames,
                        }];
                        let c = composition(
                            fps,
                            vec![layer(tick(fps, start), tick(fps, start + frames), retime)],
                            start + frames + 1,
                        );
                        for f in start..start + frames {
                            let expected = SignedTicks(source_in + ft(fps, f - start));
                            assert_eq!(
                                source(&c, tick(fps, f)),
                                expected,
                                "{fps:?}, start {start}, frame {f}"
                            );
                            assert_eq!(source(&c, Ticks(tick(fps, f + 1).0 - 1)), expected);
                            assert_eq!(source(&c, Ticks(tick(fps, f).0 + 1)), expected);
                        }
                        assert!(evaluate_v3(&c, tick(fps, start + frames))
                            .unwrap()
                            .layers
                            .is_empty());
                        // Ensure signed source fields survive composition & evaluated JSON.
                        let json = serde_json::to_string(&c).unwrap();
                        let back = Composition::from_json_str(&json).unwrap();
                        assert_eq!(back, c);
                        let frame = evaluate_v3(&back, tick(fps, start)).unwrap();
                        assert_eq!(frame.schema, "rightkit.frame.v3");
                        let json = serde_json::to_string(&frame).unwrap();
                        assert_eq!(
                            serde_json::from_str::<FrameDescriptionV3>(&json).unwrap(),
                            frame
                        );
                        // v2 stays the default: same composition, unsigned source when
                        // non-negative, evaluation error when negative.
                        let v2 = evaluate(&back, tick(fps, start));
                        if source_in < 0 {
                            assert!(matches!(v2, Err(CompositionError::Invalid { .. })));
                        } else {
                            let v2 = v2.unwrap();
                            assert_eq!(v2.schema, "rightkit.frame.v2");
                            let Payload::Video { source, .. } = &v2.layers[0].payload else {
                                panic!("video")
                            };
                            assert_eq!(SignedTicks::from(*source), SignedTicks(source_in));
                        }
                    }
                }
            }
        }

        #[test]
        fn frame_conversion_round_trips_and_matches_signed_half_down_oracle() {
            for fps in [
                Rational::new(11, 1),
                Rational::new(13, 1),
                Rational::new(30, 1),
                Rational::new(30000, 1001),
            ] {
                for f in -1000..=1000 {
                    let t = fps.frame_to_ticks(f).unwrap();
                    assert_eq!(t.0, ft(fps, f));
                    assert_eq!(fps.ticks_to_frame(t), Some(f));
                    assert_eq!(fps.frame_at_ticks(t), Some(f));
                    assert_eq!(fps.frame_at_ticks(SignedTicks(t.0 - 1)), Some(f - 1));
                    if f >= 0 {
                        assert_eq!(
                            Ticks::from_frames_rounded(f as u64, fps),
                            Some(Ticks(t.0 as u64))
                        );
                    }
                }
            }
        }

        #[test]
        fn fade_tracks_match_cutright_bits_including_overlap_and_clipped_titles() {
            for fps in [
                Rational::new(11, 1),
                Rational::new(30, 1),
                Rational::new(30000, 1001),
            ] {
                for (start, frames, fade_in, fade_out) in [
                    (1, 10, 3, 4),
                    (2, 6, 5, 5),
                    (-3, 10, 6, 5),
                    (3, 1, 1, 1),
                    (1, 5, 0, -1),
                    (0, 4, 9, 7),
                    (0, 10, 1, 0),
                ] {
                    let visible_start = start.max(0);
                    let visible_end = (start + frames).min(9);
                    let fade = FrameFade {
                        start_frame: start,
                        frames,
                        fade_in_frames: fade_in,
                        fade_out_frames: fade_out,
                    };
                    let mut title = layer(tick(fps, visible_start), tick(fps, visible_end), vec![]);
                    title.opacity = fade.opacity_track(fps, visible_start, visible_end).unwrap();
                    title.id = "title".into();
                    let c = composition(fps, vec![title], visible_end + 1);
                    for f in visible_start..visible_end {
                        let expected = reference_opacity(start, frames, fade_in, fade_out, f);
                        let frame = evaluate(&c, tick(fps, f)).unwrap();
                        assert_eq!(
                            (frame.layers[0].opacity as f32).to_bits(),
                            expected.to_bits()
                        );
                        let before_next = evaluate(&c, Ticks(tick(fps, f + 1).0 - 1)).unwrap();
                        assert_eq!(
                            (before_next.layers[0].opacity as f32).to_bits(),
                            expected.to_bits()
                        );
                    }
                    assert!(evaluate(&c, tick(fps, visible_end))
                        .unwrap()
                        .layers
                        .is_empty());
                    assert_eq!(
                        Composition::from_json_str(&serde_json::to_string(&c).unwrap()).unwrap(),
                        c
                    );
                }
            }
        }

        #[test]
        fn crossfade_ramp_and_static_opacity_follow_cutright_precision() {
            let fps = Rational::new(11, 1);
            for n in [2, 3, 7, 11] {
                let visual_opacity = 0.37f32;
                let opacity = Opacity::new(f64::from(visual_opacity)).unwrap();
                let fade = FrameFade {
                    start_frame: 4,
                    frames: n + 3,
                    fade_in_frames: n,
                    fade_out_frames: 0,
                };
                let mut incoming = layer(tick(fps, 4), tick(fps, 4 + n + 3), vec![]);
                incoming.opacity = fade.opacity_track(fps, 4, 4 + n + 3).unwrap();
                for key in &mut incoming.opacity {
                    key.value *= opacity.as_f64();
                }
                let c = composition(fps, vec![incoming], 4 + n + 3);
                for k in 0..n + 3 {
                    let weight = if k < n {
                        (k + 1) as f32 / n as f32
                    } else {
                        1.0
                    };
                    let expected = (f64::from(weight) * f64::from(visual_opacity)) as f32;
                    assert_eq!(
                        (evaluate(&c, tick(fps, 4 + k)).unwrap().layers[0].opacity as f32)
                            .to_bits(),
                        expected.to_bits()
                    );
                }
            }
        }

        #[test]
        fn negative_hold_and_outgoing_handle_need_no_local_source_path() {
            let fps = Rational::new(11, 1);
            let end_source = -705_600_000 + ft(fps, 4);
            let held = -705_600_000 + ft(fps, 3);
            let segments = vec![
                RetimeSegment::FramePlay {
                    source_in: SignedTicks(-705_600_000),
                    fps,
                    start_frame: 1,
                    frames: 4,
                },
                RetimeSegment::SignedHold {
                    source_at: SignedTicks(held),
                    duration: Ticks(tick(fps, 7).0 - tick(fps, 5).0),
                },
                RetimeSegment::FramePlay {
                    source_in: SignedTicks(end_source),
                    fps,
                    start_frame: 7,
                    frames: 3,
                },
            ];
            let c = composition(fps, vec![layer(tick(fps, 1), tick(fps, 10), segments)], 11);
            assert_eq!(source(&c, tick(fps, 5)), SignedTicks(held));
            assert_eq!(source(&c, tick(fps, 6)), SignedTicks(held));
            assert_eq!(
                source(&c, tick(fps, 8)),
                SignedTicks(end_source + ft(fps, 1))
            );
            let hold_json = serde_json::to_string(&c).unwrap();
            assert_eq!(Composition::from_json_str(&hold_json).unwrap(), c);
        }

        #[test]
        fn invalid_opacity_is_typed_by_constructor_and_invalid_in_composition() {
            let fps = Rational::new(30, 1);
            for (value, expected) in [
                (1.5, OpacityError::OutOfRange),
                (-0.25, OpacityError::OutOfRange),
                (f64::NAN, OpacityError::NonFinite),
                (f64::INFINITY, OpacityError::NonFinite),
            ] {
                assert_eq!(Opacity::new(value), Err(expected));
                let mut clip = layer(tick(fps, 0), tick(fps, 4), vec![]);
                clip.opacity = vec![Keyframe {
                    at: Ticks::ZERO,
                    value,
                    easing: Easing::Linear,
                }];
                let c = composition(fps, vec![clip], 4);
                assert!(evaluate_v3(&c, Ticks::ZERO).is_err());
                assert!(
                    matches!(evaluate(&c, Ticks::ZERO), Err(CompositionError::Invalid { layer, .. }) if layer == "clip")
                );
            }
            let mut clip = layer(tick(fps, 0), tick(fps, 4), vec![]);
            clip.opacity = Opacity::new(f64::from(0.37f32)).unwrap().constant_track();
            let c = composition(fps, vec![clip], 4);
            assert_eq!(
                (evaluate(&c, Ticks::ZERO).unwrap().layers[0].opacity as f32).to_bits(),
                0.37f32.to_bits()
            );
        }

        #[test]
        fn invalid_frame_retime_is_rejected_before_evaluation() {
            let fps = Rational::new(11, 1);
            for (rate, start, frames, source_in) in [
                (fps, 0, 0, 0),
                (fps, 0, -1, 0),
                (fps, 0, 1, 0), // insufficient coverage
                (Rational::new(0, 1), 0, 4, 0),
                (Rational::new(11, 0), 0, 4, 0),
                (Rational::new(30, 1), 0, 4, 0), // output FPS mismatch
                (fps, 1, 4, 0),                  // absolute start mismatch
                (fps, i64::MAX, 4, 0),
                (fps, 0, 4, i128::MAX),
            ] {
                let retime = vec![RetimeSegment::FramePlay {
                    source_in: SignedTicks(source_in),
                    fps: rate,
                    start_frame: start,
                    frames,
                }];
                let c = composition(fps, vec![layer(tick(fps, 0), tick(fps, 4), retime)], 4);
                assert!(matches!(
                    evaluate(&c, Ticks::ZERO),
                    Err(CompositionError::Invalid { .. })
                ));
            }
        }

        #[test]
        fn v2_default_rejects_negative_source_and_v3_preserves_it() {
            let fps = Rational::new(30, 1);
            let retime = vec![RetimeSegment::SignedHold {
                source_at: SignedTicks(-17),
                duration: tick(fps, 4),
            }];
            let c = composition(fps, vec![layer(tick(fps, 0), tick(fps, 4), retime)], 4);
            assert!(matches!(
                evaluate(&c, Ticks::ZERO),
                Err(CompositionError::Invalid { .. })
            ));
            assert_eq!(source(&c, Ticks::ZERO), SignedTicks(-17));
            assert_eq!(FRAME_SCHEMA, "rightkit.frame.v2");
        }

        #[test]
        fn v2_and_v3_agree_on_non_video_and_unsigned_video_layers() {
            let fps = Rational::new(30, 1);
            let c = composition(fps, vec![layer(tick(fps, 0), tick(fps, 4), vec![])], 4);
            let v2 = evaluate_ms(&c, 10).unwrap();
            let v3 = evaluate_ms_v3(&c, 10).unwrap();
            assert_eq!(v2.layers.len(), v3.layers.len());
            assert_eq!(
                PayloadV3::from(v2.layers[0].payload.clone()),
                v3.layers[0].payload
            );
            assert_eq!(v2.layers[0].opacity, v3.layers[0].opacity);
        }
    }
}
