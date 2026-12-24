//! Keeping a person's edits when a short is accepted again under the same variant name.

use std::path::Path;

use rightkit_autoedit::variants::{load_variant, VariantError};

use crate::error::ShortsError;

/// Refuses to replace the variant `name` of `project` when its timeline was edited after it
/// was saved, or when it cannot be read to tell. A missing or unedited variant may be replaced.
pub fn refuse_edited_variant(project: &Path, name: &str) -> Result<(), ShortsError> {
    match load_variant(project, name) {
        Ok(existing) if existing.is_edited() => Err(ShortsError::Invalid(format!(
            "variant {name:?} was edited; accept under another name to keep the edits"
        ))),
        Ok(_) | Err(VariantError::NotFound(_)) => Ok(()),
        Err(e) => Err(ShortsError::Invalid(format!(
            "variant {name:?} is not replaced, its edits cannot be checked: {e}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use rightkit_autoedit::cuts::CutConfig;
    use rightkit_autoedit::variants::{create_variant, save_variant};
    use rightkit_timeline::{
        Action, Fps, OverlayClip, SourceId, SourceInfo, Ticks, TitleTemplate, VideoStreamInfo,
    };
    use rightkit_transcript::{
        EndSource, ModelRef, Span, Transcript, Word, LEGACY_SCHEMA as SCHEMA,
    };

    use super::*;

    #[test]
    fn an_edited_variant_is_not_replaced() {
        let id = "ab".repeat(32);
        let transcript = Transcript {
            schema: SCHEMA.into(),
            source_blake3: id.clone(),
            language: "en".into(),
            duration_ms: 3_000,
            words: vec![Word {
                text: "Hello.".into(),
                start_ms: 500,
                end_ms: 1_500,
                confidence: Some(0.9),
                end_source: EndSource::Model,
            }],
            vad: vec![Span {
                start_ms: 500,
                end_ms: 1_500,
            }],
            model: ModelRef {
                id: "synthetic".into(),
                revision: "1".into(),
                backend: "synthetic".into(),
            },
        };
        let source = SourceInfo {
            id: SourceId::new(&id).unwrap(),
            duration: Ticks::from_millis(3_000),
            video: Some(VideoStreamInfo {
                width: 1920,
                height: 1080,
                duration: None,
            }),
            has_audio: true,
        };
        let mut variant = create_variant(
            "short",
            &source,
            &transcript,
            None,
            CutConfig::tight(),
            Fps::new(30, 1).unwrap(),
        )
        .unwrap();

        let dir = tempfile::tempdir().unwrap();
        refuse_edited_variant(dir.path(), "short").unwrap();
        save_variant(dir.path(), &variant, true).unwrap();
        // Accepting the same proposal again stays possible.
        refuse_edited_variant(dir.path(), "short").unwrap();

        variant
            .store
            .apply(Action::AddTitle {
                track_id: "T1".into(),
                clip: OverlayClip {
                    id: "hand".into(),
                    start_frame: 0,
                    frames: 10,
                    template: TitleTemplate::Caption { text: "x".into() },
                    fade_in_frames: 0,
                    fade_out_frames: 0,
                },
            })
            .unwrap();
        save_variant(dir.path(), &variant, true).unwrap();
        assert!(refuse_edited_variant(dir.path(), "short").is_err());
    }
}
