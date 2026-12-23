//! Retime: a piecewise map from layer-local output time to source time.
//!
//! A video layer's `retime` segments are laid end to end from layer-local
//! output time zero. Each segment's output duration follows from its kind:
//!
//! - `Play` and `Reverse` cover `source_out - source_in` source ticks at
//!   `speed` source ticks per output tick, so they last `ceil(span / speed)`.
//! - `Hold` freezes `source_at` for its own `duration`.
//!
//! `FramePlay` uses frame-relative half-down rounding; signed holds preserve
//! pre-roll. Legacy output-to-source rounding stays floor-based. A `Play` at
//! output offset `o` reads `source_in + floor(o * speed)`, and a `Reverse`
//! reads `source_out - floor(o * speed)`.

use serde::{Deserialize, Serialize};

use crate::ticks::{Rational, SignedTicks, Ticks};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RetimeSegment {
    /// Frame-quantised unit-speed play. `start_frame` is this segment's
    /// absolute output frame, including any preceding segments. At frame `f`
    /// reads `source_in + fps.frame_to_ticks(f - start_frame)` using half-down
    /// rounding. Tick instants between starts hold that frame's source time.
    FramePlay {
        #[serde(rename = "source_in_ticks")]
        source_in: SignedTicks,
        fps: Rational,
        start_frame: i64,
        frames: i64,
    },
    /// Freeze a signed source time, including pre-roll before source zero.
    SignedHold {
        #[serde(rename = "source_at_ticks")]
        source_at: SignedTicks,
        #[serde(rename = "duration_ticks")]
        duration: Ticks,
    },
    /// Forward playback of `source_in..source_out` at `speed` (> 0).
    Play {
        #[serde(rename = "source_in_ticks")]
        source_in: Ticks,
        #[serde(rename = "source_out_ticks")]
        source_out: Ticks,
        speed: f64,
    },
    /// Holds the frame at `source_at` for `duration`.
    Hold {
        #[serde(rename = "source_at_ticks")]
        source_at: Ticks,
        #[serde(rename = "duration_ticks")]
        duration: Ticks,
    },
    /// Backward playback from `source_out` down to `source_in` at `speed` (> 0).
    Reverse {
        #[serde(rename = "source_in_ticks")]
        source_in: Ticks,
        #[serde(rename = "source_out_ticks")]
        source_out: Ticks,
        speed: f64,
    },
}

impl RetimeSegment {
    /// Forward playback from source zero, open-ended in the source. Used for
    /// constant-speed layers: the layer's own timing bounds the output. A
    /// speed of zero or less fails validation.
    pub fn constant(speed: f64) -> RetimeSegment {
        RetimeSegment::Play {
            source_in: Ticks::ZERO,
            source_out: Ticks::MAX,
            speed,
        }
    }

    /// Output duration in ticks. `Play` and `Reverse` return
    /// `ceil(span / speed)`, saturating at `Ticks::MAX`; `Hold` returns its
    /// `duration`. Not meaningful for invalid speeds; validation rejects those.
    pub fn output_duration(&self) -> Ticks {
        match *self {
            RetimeSegment::FramePlay {
                fps,
                start_frame,
                frames,
                ..
            } => frame_span(fps, start_frame, frames).unwrap_or(Ticks::ZERO),
            RetimeSegment::SignedHold { duration, .. } => duration,
            RetimeSegment::Play {
                source_in,
                source_out,
                speed,
            }
            | RetimeSegment::Reverse {
                source_in,
                source_out,
                speed,
            } => {
                let span = source_out.0.saturating_sub(source_in.0) as f64;
                Ticks((span / speed).ceil() as u64)
            }
            RetimeSegment::Hold { duration, .. } => duration,
        }
    }

    /// Source time at `offset` ticks into this segment's output range. Only
    /// meaningful for `offset < output_duration()`.
    fn source_at_offset(&self, offset: Ticks) -> Option<SignedTicks> {
        let step = (offset.0 as f64 * self.speed_or_one()).floor() as u64;
        Some(match *self {
            RetimeSegment::FramePlay {
                source_in,
                fps,
                start_frame,
                ..
            } => {
                let absolute = fps
                    .frame_to_ticks(start_frame)?
                    .0
                    .checked_add(i128::from(offset.0))?;
                let relative = fps
                    .frame_at_ticks(SignedTicks(absolute))?
                    .checked_sub(start_frame)?;
                SignedTicks(source_in.0.checked_add(fps.frame_to_ticks(relative)?.0)?)
            }
            RetimeSegment::SignedHold { source_at, .. } => source_at,
            RetimeSegment::Play {
                source_in,
                source_out,
                ..
            } => Ticks(source_in.0.saturating_add(step).min(source_out.0)).into(),
            RetimeSegment::Reverse {
                source_in,
                source_out,
                ..
            } => Ticks(source_out.0.saturating_sub(step).max(source_in.0)).into(),
            RetimeSegment::Hold { source_at, .. } => source_at.into(),
        })
    }

    fn speed_or_one(&self) -> f64 {
        match *self {
            RetimeSegment::Play { speed, .. } | RetimeSegment::Reverse { speed, .. } => speed,
            RetimeSegment::Hold { .. }
            | RetimeSegment::SignedHold { .. }
            | RetimeSegment::FramePlay { .. } => 0.0,
        }
    }
}

/// Source time at layer-local output time `output`, or `None` when `output`
/// lies past the end of the segments or no segment covers it. An empty slice
/// is handled by the evaluator as identity, not here. Negative signed source
/// values return `None`; use [`source_time_at_signed`] to preserve them.
pub fn source_time_at(segments: &[RetimeSegment], output: Ticks) -> Option<Ticks> {
    source_time_at_signed(segments, output).and_then(|t| Ticks::try_from(t).ok())
}

/// Signed source time at layer-local output time. Preserves negative pre-roll
/// & all unsigned legacy values. `None` outside coverage or on arithmetic
/// overflow. Empty lists are identity only in `evaluate`.
pub fn source_time_at_signed(segments: &[RetimeSegment], output: Ticks) -> Option<SignedTicks> {
    let mut start = Ticks::ZERO;
    for segment in segments {
        let length = segment.output_duration();
        if length.0 > 0 && output.0 >= start.0 && output.0 - start.0 < length.0 {
            return segment.source_at_offset(Ticks(output.0 - start.0));
        }
        start = start.saturating_add(length);
    }
    None
}

/// Total output duration of the segments, saturating at `Ticks::MAX`.
pub fn output_span(segments: &[RetimeSegment]) -> Ticks {
    segments.iter().fold(Ticks::ZERO, |total, s| {
        total.saturating_add(s.output_duration())
    })
}

/// Structural checks for a retime list against a layer of `layer_span`.
/// Returns a reason on failure.
pub(crate) fn check_retime(
    segments: &[RetimeSegment],
    layer_span: Ticks,
    layer_start: Ticks,
    output_fps: Rational,
) -> Result<(), String> {
    let mut output_start = layer_start;
    for (index, segment) in segments.iter().enumerate() {
        match *segment {
            RetimeSegment::FramePlay {
                source_in,
                fps,
                start_frame,
                frames,
            } => {
                if fps != output_fps
                    || fps.frame_to_ticks(start_frame) != Some(output_start.into())
                    || frame_span(fps, start_frame, frames).is_none()
                    || fps.frame_at_ticks(SignedTicks(0)).is_none()
                    || fps
                        .frame_to_ticks(frames - 1)
                        .and_then(|last| source_in.0.checked_add(last.0))
                        .is_none()
                {
                    return Err(format!(
                        "retime segment {index} has invalid frame timing or source overflow"
                    ));
                }
            }
            RetimeSegment::Play {
                source_in,
                source_out,
                speed,
            }
            | RetimeSegment::Reverse {
                source_in,
                source_out,
                speed,
            } => {
                if !speed.is_finite() || speed <= 0.0 {
                    return Err(format!("retime segment {index} needs a finite speed > 0"));
                }
                if source_in >= source_out {
                    return Err(format!(
                        "retime segment {index} is empty: source_in must be below source_out"
                    ));
                }
            }
            RetimeSegment::Hold { duration, .. } | RetimeSegment::SignedHold { duration, .. } => {
                if duration == Ticks::ZERO {
                    return Err(format!("retime segment {index} is an empty hold"));
                }
            }
        }
        output_start = output_start.saturating_add(segment.output_duration());
        if segment.output_duration() == Ticks::ZERO {
            return Err(format!("retime segment {index} has no output duration"));
        }
    }
    // An empty list is identity (the evaluator's `video_source`), so there is no span to cover.
    if !segments.is_empty() && output_span(segments) < layer_span {
        return Err(format!(
            "retime covers less output time than the layer's {layer_span}"
        ));
    }
    Ok(())
}

fn frame_span(fps: Rational, start: i64, frames: i64) -> Option<Ticks> {
    if frames <= 0 {
        return None;
    }
    let end = fps.frame_to_ticks(start.checked_add(frames)?)?.0;
    let start = fps.frame_to_ticks(start)?.0;
    let span = Ticks::try_from(SignedTicks(end - start)).ok()?;
    (span > Ticks::ZERO).then_some(span)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        evaluate_ms, AssetRef, Canvas, Composition, CompositionError, Content, Layer, Payload,
        Rect, Timing,
    };

    fn ms(v: u64) -> Ticks {
        Ticks::from_ms(v)
    }

    fn play(source_in: u64, source_out: u64, speed: f64) -> RetimeSegment {
        RetimeSegment::Play {
            source_in: ms(source_in),
            source_out: ms(source_out),
            speed,
        }
    }

    fn hold(source_at: u64, duration: u64) -> RetimeSegment {
        RetimeSegment::Hold {
            source_at: ms(source_at),
            duration: ms(duration),
        }
    }

    fn reverse(source_in: u64, source_out: u64, speed: f64) -> RetimeSegment {
        RetimeSegment::Reverse {
            source_in: ms(source_in),
            source_out: ms(source_out),
            speed,
        }
    }

    #[test]
    fn play_at_unit_speed_is_identity_offset_by_the_source_in() {
        let segments = [play(1000, 3000, 1.0)];
        assert_eq!(source_time_at(&segments, ms(0)), Some(ms(1000)));
        assert_eq!(source_time_at(&segments, ms(500)), Some(ms(1500)));
        // Output 2000 ms is the first tick past the segment.
        assert_eq!(source_time_at(&segments, ms(1999)), Some(ms(2999)));
        assert_eq!(source_time_at(&segments, ms(2000)), None);
    }

    #[test]
    fn play_at_double_speed_covers_its_source_in_half_the_output() {
        let segments = [play(0, 4000, 2.0)];
        assert_eq!(segments[0].output_duration(), ms(2000));
        assert_eq!(source_time_at(&segments, ms(500)), Some(ms(1000)));
        assert_eq!(source_time_at(&segments, ms(1999)), Some(ms(3998)));
        assert_eq!(source_time_at(&segments, ms(2000)), None);
    }

    #[test]
    fn play_rounds_output_offsets_down_to_source_ticks() {
        // Speed 3 over 1 ms of source: output duration ceil(705,600 / 3) = 235,200.
        let segment = RetimeSegment::Play {
            source_in: Ticks::ZERO,
            source_out: Ticks(705_600),
            speed: 3.0,
        };
        assert_eq!(segment.output_duration(), Ticks(235_200));
        // Output tick 1 reads floor(1 * 3) = 3 source ticks.
        assert_eq!(source_time_at(&[segment], Ticks(1)), Some(Ticks(3)));
        // Output tick 235,199 reads floor(235,199 * 3) = 705,597, still below source_out.
        assert_eq!(
            source_time_at(&[segment], Ticks(235_199)),
            Some(Ticks(705_597))
        );
    }

    #[test]
    fn hold_freezes_one_source_time_for_its_duration() {
        let segments = [hold(750, 500)];
        assert_eq!(source_time_at(&segments, ms(0)), Some(ms(750)));
        assert_eq!(source_time_at(&segments, ms(499)), Some(ms(750)));
        assert_eq!(source_time_at(&segments, ms(500)), None);
    }

    #[test]
    fn reverse_walks_the_source_backwards_from_source_out() {
        let segments = [reverse(1000, 3000, 1.0)];
        assert_eq!(source_time_at(&segments, ms(0)), Some(ms(3000)));
        assert_eq!(source_time_at(&segments, ms(500)), Some(ms(2500)));
        // The last output tick is still at or above source_in.
        let last = source_time_at(&segments, ms(1999)).unwrap();
        assert!(last >= ms(1000) && last < ms(1010));
        assert_eq!(source_time_at(&segments, ms(2000)), None);
    }

    #[test]
    fn segments_chain_end_to_end_and_each_boundary_belongs_to_the_next() {
        // 1000 ms of play (1 s output), then 500 ms hold, then reverse at 2x for 1 s output.
        let segments = [
            play(0, 1000, 1.0),
            hold(1000, 500),
            reverse(2000, 4000, 2.0),
        ];
        assert_eq!(output_span(&segments), ms(2500));
        // Last tick of play, first tick of hold.
        assert_eq!(source_time_at(&segments, ms(999)), Some(ms(999)));
        assert_eq!(source_time_at(&segments, ms(1000)), Some(ms(1000)));
        // Last tick of hold, first tick of reverse.
        assert_eq!(source_time_at(&segments, ms(1499)), Some(ms(1000)));
        assert_eq!(source_time_at(&segments, ms(1500)), Some(ms(4000)));
        // Reverse ends at output 2500 ms, exclusive.
        assert_eq!(
            source_time_at(&segments, ms(2499)).map(|t| t.0 >= ms(2000).0),
            Some(true)
        );
        assert_eq!(source_time_at(&segments, ms(2500)), None);
    }

    #[test]
    fn constant_helper_is_an_open_ended_forward_play_from_source_zero() {
        let segment = RetimeSegment::constant(2.0);
        assert_eq!(
            segment,
            RetimeSegment::Play {
                source_in: Ticks::ZERO,
                source_out: Ticks::MAX,
                speed: 2.0,
            }
        );
        assert_eq!(source_time_at(&[segment], ms(500)), Some(ms(1000)));
        // Open-ended: the span saturates at ceil(2^64 / 2) = 2^63 ticks, far beyond any layer.
        assert_eq!(output_span(&[segment]), Ticks(1 << 63));
    }

    fn video_with(retime: Vec<RetimeSegment>, span_ms: u64) -> Composition {
        let asset = AssetRef {
            id: "src".into(),
            blake3: "b3".into(),
            width: 1920,
            height: 1080,
            duration: None,
        };
        let layer = Layer {
            id: "screen".into(),
            timing: Timing {
                start: Ticks::ZERO,
                end: ms(span_ms),
            },
            transform: Vec::new(),
            opacity: Vec::new(),
            clip: None,
            shadow: None,
            motion_blur: None,
            content: Content::Video {
                asset,
                placement: Rect::FULL,
                crop: Vec::new(),
                retime,
            },
        };
        let mut c = Composition::new(
            Canvas {
                width: 1920,
                height: 1080,
            },
            Rational::new(30, 1),
            ms(10_000),
        );
        c.layers = vec![layer];
        c
    }

    fn source_of(c: &Composition, t_ms: u64) -> Ticks {
        match &evaluate_ms(c, t_ms).unwrap().layers[0].payload {
            Payload::Video { source, .. } => *source,
            other => panic!("video payload, got {other:?}"),
        }
    }

    #[test]
    fn evaluator_drives_video_source_through_the_retime() {
        let c = video_with(vec![hold(500, 1000), play(0, 3000, 1.0)], 3000);
        assert_eq!(source_of(&c, 0), ms(500));
        assert_eq!(source_of(&c, 999), ms(500));
        assert_eq!(source_of(&c, 1000), ms(0));
        assert_eq!(source_of(&c, 2500), ms(1500));
    }

    #[test]
    fn empty_retime_is_identity() {
        let c = video_with(Vec::new(), 2000);
        assert_eq!(source_of(&c, 750), ms(750));
    }

    #[test]
    fn retime_source_is_clamped_to_the_asset_duration() {
        let mut c = video_with(vec![play(0, 10_000, 1.0)], 4000);
        if let Content::Video { asset, .. } = &mut c.layers[0].content {
            asset.duration = Some(ms(1500));
        }
        assert_eq!(source_of(&c, 3000), ms(1500));
    }

    #[test]
    fn validation_rejects_zero_and_non_finite_speeds() {
        for speed in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let c = video_with(vec![play(0, 1000, speed)], 1000);
            assert!(
                matches!(evaluate_ms(&c, 0), Err(CompositionError::Invalid { .. })),
                "speed {speed} should be rejected"
            );
        }
        let c = video_with(vec![reverse(0, 1000, 0.0)], 1000);
        assert!(evaluate_ms(&c, 0).is_err());
    }

    #[test]
    fn validation_rejects_empty_segments() {
        assert!(evaluate_ms(&video_with(vec![play(500, 500, 1.0)], 500), 0).is_err());
        assert!(evaluate_ms(&video_with(vec![play(600, 500, 1.0)], 500), 0).is_err());
        assert!(evaluate_ms(&video_with(vec![hold(0, 0)], 0), 0).is_err());
        assert!(evaluate_ms(&video_with(vec![reverse(700, 700, 1.0)], 700), 0).is_err());
    }

    #[test]
    fn validation_rejects_retime_that_does_not_cover_the_layer() {
        // 1000 ms of output cannot cover a 2000 ms layer.
        let c = video_with(vec![play(0, 1000, 1.0)], 2000);
        assert!(matches!(
            evaluate_ms(&c, 0),
            Err(CompositionError::Invalid { reason, .. }) if reason.contains("less output time")
        ));
        // At double speed, 2000 ms of source covers exactly 1000 ms of output.
        assert!(evaluate_ms(&video_with(vec![play(0, 2000, 2.0)], 1000), 0).is_ok());
        // The same segment is short of a 1200 ms layer.
        assert!(evaluate_ms(&video_with(vec![play(0, 2000, 2.0)], 1200), 0).is_err());
        // 1000 ms of source at double speed is only 500 ms of output: short of 1000 ms.
        assert!(evaluate_ms(&video_with(vec![play(0, 1000, 2.0)], 1000), 0).is_err());
    }

    #[test]
    fn retime_round_trips_through_serde_with_tick_field_names() {
        let segments = vec![play(0, 1000, 1.5), hold(1000, 250), reverse(0, 500, 0.5)];
        let json = serde_json::to_string(&segments).unwrap();
        assert!(json.contains("\"source_in_ticks\""), "{json}");
        assert!(json.contains("\"duration_ticks\""), "{json}");
        let back: Vec<RetimeSegment> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, segments);
    }

    #[test]
    fn non_whole_tick_play_uses_relative_frame_rounding() {
        let fps = Rational::new(11, 1);
        let segment = RetimeSegment::FramePlay {
            source_in: SignedTicks(-705_600_000),
            fps,
            start_frame: 1,
            frames: 4,
        };
        let origin = fps.frame_to_ticks(1).unwrap().0;
        let local =
            Ticks::try_from(SignedTicks(fps.frame_to_ticks(2).unwrap().0 - origin)).unwrap();
        // ft(2) - ft(1) is 64,145,454; ft(1) is 64,145,455.
        assert_eq!(local, Ticks(64_145_454));
        assert_eq!(
            source_time_at_signed(&[segment], local),
            Some(SignedTicks(-641_454_545))
        );
        assert_eq!(source_time_at(&[segment], local), None);
        assert_eq!(
            source_time_at_signed(&[segment], segment.output_duration()),
            None
        );
        assert_eq!(
            source_time_at_signed(&[segment], Ticks(local.0 - 1)),
            Some(SignedTicks(-705_600_000))
        );
        assert_eq!(
            source_time_at_signed(&[segment], Ticks(local.0 + 1)),
            Some(SignedTicks(-641_454_545))
        );
    }

    #[test]
    fn signed_hold_and_legacy_u64_max_are_lossless() {
        let signed = RetimeSegment::SignedHold {
            source_at: SignedTicks(-17),
            duration: Ticks(4),
        };
        assert_eq!(
            source_time_at_signed(&[signed], Ticks(3)),
            Some(SignedTicks(-17))
        );
        assert_eq!(source_time_at_signed(&[signed], Ticks(4)), None);
        let unsigned = RetimeSegment::Hold {
            source_at: Ticks::MAX,
            duration: Ticks(4),
        };
        assert_eq!(
            source_time_at_signed(&[unsigned], Ticks(3)),
            Some(Ticks::MAX.into())
        );
        assert_eq!(source_time_at(&[unsigned], Ticks(3)), Some(Ticks::MAX));
    }
}
