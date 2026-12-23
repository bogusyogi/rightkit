//! #27: iCloud sync orchestration, engine side. This file is the pure mapping
//! from a phone `QueueRequest` mode to the engine's `MediaSpec`. The sync
//! runtime lives in the `cloud_sync_*` modules (schema, mapper, hooks, runtime,
//! service); only the CloudKit transport stays in the shell, because it needs
//! the app process (entitlements, iCloud account, push registration).

use rightkit_ingest_protocol::{
    AudioQuality, CloudMediaPlan, CloudQueueMode, MediaAction, MediaSpec, VideoQuality,
};

use crate::cloud_sync_schema::QueueRequestMode;

/// The request-record mode and its wire tag for `CloudSyncPlanMedia` are the
/// same five modes; this is the only place they are paired.
impl From<QueueRequestMode> for CloudQueueMode {
    fn from(mode: QueueRequestMode) -> Self {
        match mode {
            QueueRequestMode::Transcribe => Self::Transcribe,
            QueueRequestMode::DownloadAudio => Self::DownloadAudio,
            QueueRequestMode::DownloadVideo => Self::DownloadVideo,
            QueueRequestMode::TranscribeAndDownload => Self::TranscribeAndDownload,
            QueueRequestMode::Images => Self::Images,
        }
    }
}

/// Plan the media for a phone-requested mode. `Transcribe` has no media.
pub fn plan_media(mode: CloudQueueMode, quality: Option<&str>) -> Result<CloudMediaPlan, String> {
    let media = match mode {
        CloudQueueMode::Transcribe => None,
        CloudQueueMode::DownloadAudio => Some(MediaSpec {
            action: MediaAction::Download,
            video: None,
            audio: Some(audio_quality(quality.unwrap_or("best"))?),
        }),
        CloudQueueMode::DownloadVideo => Some(MediaSpec {
            action: MediaAction::Download,
            video: Some(video_quality(quality.unwrap_or("p1080"))?),
            audio: None,
        }),
        CloudQueueMode::TranscribeAndDownload => Some(MediaSpec {
            action: MediaAction::Both,
            video: Some(video_quality(quality.unwrap_or("p1080"))?),
            audio: None,
        }),
        CloudQueueMode::Images => Some(MediaSpec {
            action: MediaAction::Images,
            video: None,
            audio: None,
        }),
    };
    Ok(CloudMediaPlan { media })
}

fn video_quality(tag: &str) -> Result<VideoQuality, String> {
    Ok(match tag {
        "p720" => VideoQuality::P720,
        "p1080" => VideoQuality::P1080,
        "p2160" => VideoQuality::P2160,
        "source" => VideoQuality::Source,
        other => return Err(format!("unknown video quality '{other}'")),
    })
}

fn audio_quality(tag: &str) -> Result<AudioQuality, String> {
    Ok(match tag {
        "best" => AudioQuality::Best,
        "compact" => AudioQuality::Compact,
        other => return Err(format!("unknown audio quality '{other}'")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcribe_has_no_media() {
        assert_eq!(
            plan_media(CloudQueueMode::Transcribe, None).unwrap().media,
            None
        );
    }

    #[test]
    fn images_mode_maps_to_images_action() {
        let spec = plan_media(CloudQueueMode::Images, None)
            .unwrap()
            .media
            .unwrap();
        assert_eq!(spec.action, MediaAction::Images);
        assert!(spec.video.is_none() && spec.audio.is_none());
    }

    #[test]
    fn video_defaults_and_bad_quality() {
        let spec = plan_media(CloudQueueMode::DownloadVideo, None)
            .unwrap()
            .media
            .unwrap();
        assert_eq!(spec.video, Some(VideoQuality::P1080));
        assert!(plan_media(CloudQueueMode::DownloadAudio, Some("loud")).is_err());
    }

    #[test]
    fn every_queue_mode_has_a_wire_mode_with_the_same_tag() {
        let modes = [
            QueueRequestMode::Transcribe,
            QueueRequestMode::DownloadAudio,
            QueueRequestMode::DownloadVideo,
            QueueRequestMode::TranscribeAndDownload,
            QueueRequestMode::Images,
        ];
        for mode in modes {
            let wire = serde_json::to_string(&CloudQueueMode::from(mode)).unwrap();
            assert_eq!(wire, format!("\"{}\"", mode.as_str()));
        }
    }

    #[test]
    fn mode_wire_tags() {
        let tags = [
            (CloudQueueMode::DownloadAudio, "download_audio"),
            (CloudQueueMode::TranscribeAndDownload, "both"),
            (CloudQueueMode::Images, "images"),
        ];
        for (mode, tag) in tags {
            assert_eq!(serde_json::to_string(&mode).unwrap(), format!("\"{tag}\""));
        }
    }
}
