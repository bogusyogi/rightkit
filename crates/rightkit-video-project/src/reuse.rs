//! Reusing a finished render: the reader of the record [`crate::render::execute`] writes.

use std::path::PathBuf;

use serde_json::Value;

use crate::project::RENDERS_DIR;
use crate::render::{finishing_signature, out_stem, record_path_for, RenderOptions, RenderTarget};
use crate::ProjectError;

/// A complete render already on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingRender {
    pub output: PathBuf,
    pub record_path: PathBuf,
    /// BLAKE3 of the output bytes.
    pub hash: String,
    pub bytes: u64,
}

/// The file a render of `target` with `opts` would write, when it is already there. An
/// `.mp4` alone is not enough: its render record must name the same origin, revision,
/// preset, finishing, length, size and bytes. A missing or unreadable file or record is
/// `None`, so the caller renders again.
pub fn existing_render(
    target: &RenderTarget<'_>,
    opts: &RenderOptions,
) -> Result<Option<ExistingRender>, ProjectError> {
    let signature = finishing_signature(opts)?;
    let origin = serde_json::to_value(&opts.origin)
        .map_err(|e| ProjectError::BadInput(format!("render origin: {e}")))?;
    let stem = out_stem(target, opts)?;
    let output = target.dir.join(RENDERS_DIR).join(format!("{stem}.mp4"));
    Ok(bound_render(target, opts, &signature, &origin, output))
}

fn bound_render(
    target: &RenderTarget<'_>,
    opts: &RenderOptions,
    signature: &str,
    origin: &Value,
    output: PathBuf,
) -> Option<ExistingRender> {
    let record_path = record_path_for(&output);
    if !output.is_file() {
        return None;
    }
    let record: Value = serde_json::from_slice(&std::fs::read(&record_path).ok()?).ok()?;
    let recorded = record.get("origin")?;
    let output_text = output.display().to_string();
    if recorded["kind"] != origin["kind"]
        || recorded["name"] != origin["name"]
        || recorded["timeline_head_hash"].as_str() != Some(target.head_hash.as_str())
        || recorded["timeline_cursor"].as_u64() != Some(target.cursor as u64)
        || record["finishing_signature"].as_str() != Some(signature)
        || record["preset"].as_str() != Some(opts.preset.name())
        || record["frames"].as_i64() != Some(target.timeline.total_frames())
        || record["output"].as_str() != Some(output_text.as_str())
    {
        return None;
    }
    let bytes = std::fs::metadata(&output).ok()?.len();
    if record["bytes"].as_u64() != Some(bytes) {
        return None;
    }
    let hash = rightkit_fs::digest::blake3_file(&output).ok()?;
    (record["output_blake3"].as_str() == Some(hash.as_str())).then_some(ExistingRender {
        output,
        record_path,
        hash,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    use rightkit_timeline::{Fps, Preset, TimelineStore};
    use serde_json::json;

    use super::*;
    use crate::loudness::LoudnessSetting;
    use crate::render::{EncoderChoice, RenderOrigin};

    #[test]
    fn only_a_record_binding_this_revision_and_these_bytes_is_reused() {
        let dir = tempfile::tempdir().unwrap();
        let store = TimelineStore::new(Fps::new(30, 1).unwrap());
        let target = RenderTarget {
            dir: dir.path(),
            timeline: store.timeline(),
            head_hash: "head".into(),
            cursor: 0,
        };
        let opts = RenderOptions {
            preset: Preset::Reels,
            encoder: EncoderChoice::Auto,
            out_name: Some("short".into()),
            job: "job".into(),
            timeout: Duration::from_secs(1),
            cancel: Arc::new(AtomicBool::new(false)),
            font: None,
            fit: None,
            loudness: LoudnessSetting::Off,
            captions: Vec::new(),
            caption_style: None,
            caption_words: Vec::new(),
            video_pre: Default::default(),
            video_post: Vec::new(),
            audio_post: Vec::new(),
            music_duck_windows: Vec::new(),
            encoder_args: Vec::new(),
            origin: RenderOrigin::Variant {
                name: "short".into(),
                project_head_hash: "main".into(),
            },
        };
        assert_eq!(existing_render(&target, &opts).unwrap(), None);

        let renders = dir.path().join(RENDERS_DIR);
        std::fs::create_dir_all(&renders).unwrap();
        let output = renders.join("short.mp4");
        std::fs::write(&output, b"video").unwrap();
        let record = json!({
            "origin": {
                "kind": "variant",
                "name": "short",
                "timeline_head_hash": "head",
                "timeline_cursor": 0,
            },
            "finishing_signature": finishing_signature(&opts).unwrap(),
            "preset": opts.preset.name(),
            "frames": 0,
            "output": output.display().to_string(),
            "bytes": 5,
            "output_blake3": rightkit_fs::digest::blake3_file(&output).unwrap(),
        });
        std::fs::write(record_path_for(&output), record.to_string()).unwrap();
        assert_eq!(existing_render(&target, &opts).unwrap().unwrap().bytes, 5);

        // Same size, different bytes.
        std::fs::write(&output, b"other").unwrap();
        assert_eq!(existing_render(&target, &opts).unwrap(), None);
    }
}
