//! The `delivery-envelope` document of one passed render.

use std::path::Path;

use rightkit_contracts::types::delivery_envelope::{
    Aspect, Audio, CaptionFormat, CaptionTrack, Codec, Container, DeliveryEnvelope, Payload,
    Producer, Still, VideoMedia,
};
use rightkit_contracts::Contract;
use rightkit_review::render_qa::QaReport;
use serde_json::Value;

use crate::run::{tag, Exported, Loudness, Run, Thumb};
use crate::{internal, BatchError};

/// What the envelope describes.
pub(crate) struct Delivered<'a> {
    pub platforms: &'a [String],
    pub aspect: Aspect,
    pub envelope_id: &'a str,
    pub content_revision: u64,
    pub output: &'a Path,
    pub report: &'a QaReport,
    pub record: &'a Value,
    pub loudness: &'a Loudness,
    pub captions: Option<&'a Exported>,
    pub thumbnail: Option<&'a Thumb>,
}

impl Run<'_> {
    /// Built from the QA report and validated against the embedded schema.
    pub(crate) fn envelope(&self, d: &Delivered<'_>) -> Result<Value, BatchError> {
        let media = &d.report.media;
        let missing =
            |what: &str| internal(format!("the QA report has no {what} for a passed render"));
        let codec = match media.video_codec.as_deref() {
            Some("h264") => Codec::H264,
            Some("hevc") => Codec::Hevc,
            Some("prores") => Codec::Prores,
            other => {
                return Err(internal(format!(
                    "delivered video codec {other:?} is not one the envelope allows"
                )))
            }
        };
        let duration_ms = media
            .duration_ms
            .filter(|ms| *ms > 0)
            .or_else(|| d.record["duration_ms"].as_i64())
            .and_then(|ms| u64::try_from(ms).ok())
            .ok_or_else(|| missing("duration"))?;
        let probed = rightkit_review::render_qa::probe::probe(&self.tools, d.output)
            .map_err(|e| BatchError::new("probe_failed", e.to_string()))?;
        let audio = match probed.audio {
            Some(stream) => {
                let channels = stream.channels;
                Some(Audio {
                    codec: stream.codec,
                    channels: u8::try_from(channels).map_err(|_| {
                        internal(format!(
                            "{channels} audio channels exceed the envelope maximum"
                        ))
                    })?,
                    sample_rate: stream
                        .sample_rate
                        .ok_or_else(|| internal("ffprobe reported no audio sample rate"))?,
                    // The schema bounds loudness to [-70, 0]; outside it the value is
                    // omitted rather than clamped.
                    loudness_lufs: d.loudness.integrated.filter(|l| (-70.0..=0.0).contains(l)),
                })
            }
            None => None,
        };
        let envelope = DeliveryEnvelope {
            contract: Contract::DeliveryEnvelope.name().to_string(),
            contract_version: Contract::DeliveryEnvelope.supported_version().to_string(),
            envelope_id: d.envelope_id.to_string(),
            brief_id: self.brief.brief_id.clone(),
            brief_revision: self.brief.revision,
            content_revision: d.content_revision,
            policy_revision: self.policy_revision,
            rule_revision: self.brief.rule_revision,
            rule_revision_ref: self.brief.rule_revision_ref.clone(),
            producer: Producer {
                engine: self.config.engine,
                engine_version: self.config.engine_version.to_string(),
            },
            platforms: d.platforms.to_vec(),
            copy: None,
            payload: Payload::Video {
                media: VideoMedia {
                    hash: tag(&d.report.render.blake3),
                    container: Container::Mp4,
                    codec,
                    width: media.width.ok_or_else(|| missing("width"))?,
                    height: media.height.ok_or_else(|| missing("height"))?,
                    fps: self.fps,
                    duration_ms,
                    aspect: d.aspect,
                    audio,
                },
                captions: d.captions.map(|c| CaptionTrack {
                    format: CaptionFormat::Srt,
                    hash: tag(&c.hash),
                }),
                thumbnail: d.thumbnail.map(|t| Still {
                    hash: tag(&t.file.hash),
                    mime_type: t.mime.to_string(),
                    width: t.width,
                    height: t.height,
                    alt: (self.config.thumbnail_alt)(&self.project_name),
                }),
            },
        };
        let document = serde_json::to_value(&envelope)
            .map_err(|e| internal(format!("serialising the delivery envelope: {e}")))?;
        rightkit_contracts::validate(Contract::DeliveryEnvelope, &document).map_err(|e| {
            internal(format!(
                "delivery envelope {} failed contract validation: {e}",
                d.envelope_id
            ))
        })?;
        Ok(document)
    }
}
