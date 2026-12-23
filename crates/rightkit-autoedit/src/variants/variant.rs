//! Variant documents: creation from the cut engine, persistence, promotion.

use std::fs;
use std::path::{Path, PathBuf};

use crate::cuts::{
    apply_group, plan_cuts, undo_group, ActionGroup, AppliedGroup, CutConfig, CutPlan,
    RealiseOptions, TimeMap,
};
use rightkit_timeline::{Action, Fps, SourceInfo, Timeline, TimelineStore};
use rightkit_transcript::Transcript;
use serde::{Deserialize, Serialize};

use crate::variants::error::VariantError;

pub const VARIANT_KIND: &str = "cutright.variant";
const SCHEMA_VERSION: u32 = 1;
const DIR: &str = "variants";

/// Where a variant came from; recorded in `variant.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub schema_version: u32,
    pub kind: String,
    pub name: String,
    pub source_blake3: String,
    /// BLAKE3 of the transcript's compact JSON ([`transcript_blake3`]).
    pub transcript_blake3: String,
    pub preset: crate::cuts::Preset,
    /// True when `config` differs from the stock `preset` configuration.
    pub custom: bool,
    pub config: CutConfig,
    /// BLAKE3 of `plan.json`'s exact bytes.
    pub plan_blake3: String,
    /// Timeline head hash when the variant was created.
    pub timeline_blake3: String,
    pub fps: Fps,
    pub output_frames: i64,
    pub clips: usize,
    pub cuts: usize,
    pub kept_words: usize,
}

/// A named variant: its provenance, cut plan and own revision-backed timeline.
#[derive(Debug, Clone)]
pub struct Variant {
    pub name: String,
    pub provenance: Provenance,
    pub plan: CutPlan,
    pub store: TimelineStore,
}

impl Variant {
    pub fn time_map(&self) -> TimeMap {
        self.plan.time_map()
    }

    /// True once the variant's own timeline was edited after creation. Compare
    /// and seek data still describe the cut plan as created.
    pub fn is_edited(&self) -> bool {
        self.store.head_hash() != self.provenance.timeline_blake3
    }
}

/// BLAKE3 (hex) of the transcript's compact JSON: the identity a variant binds to.
pub fn transcript_blake3(t: &Transcript) -> String {
    rightkit_fs::digest::blake3_bytes(&serde_json::to_vec(t).expect("transcript serializes"))
}

/// Variant names are path components: `[a-z0-9][a-z0-9_-]{0,47}`.
pub fn validate_variant_name(name: &str) -> Result<(), VariantError> {
    let ok = !name.is_empty()
        && name.len() <= 48
        && name.chars().enumerate().all(|(i, c)| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || (i > 0 && (c == '-' || c == '_'))
        });
    if ok {
        Ok(())
    } else {
        Err(VariantError::BadName(name.into()))
    }
}

/// The registered source matching `transcript` in a timeline (e.g. the main one).
pub fn source_info_for(tl: &Timeline, transcript: &Transcript) -> Option<SourceInfo> {
    tl.sources
        .iter()
        .find(|s| s.id.as_str() == transcript.source_blake3)
        .cloned()
}

/// Plans `cfg` over `transcript` and realises it into a fresh timeline store
/// (V1 + linked narration on A1). Nothing is written to disk.
pub fn create_variant(
    name: &str,
    source: &SourceInfo,
    transcript: &Transcript,
    envelope: Option<&[f32]>,
    cfg: CutConfig,
    fps: Fps,
) -> Result<Variant, VariantError> {
    validate_variant_name(name)?;
    if source.id.as_str() != transcript.source_blake3 {
        return Err(VariantError::Mismatch(format!(
            "transcript describes source {} but the source is {}",
            transcript.source_blake3,
            source.id.as_str()
        )));
    }
    let plan = plan_cuts(transcript, envelope, &cfg, fps)?;
    let mut store = TimelineStore::new(fps);
    store.apply(Action::RegisterSource {
        source: source.clone(),
    })?;
    let group = plan.group(&RealiseOptions::default());
    apply_group(&mut store, &group)?;
    let provenance = Provenance {
        schema_version: SCHEMA_VERSION,
        kind: VARIANT_KIND.into(),
        name: name.into(),
        source_blake3: transcript.source_blake3.clone(),
        transcript_blake3: transcript_blake3(transcript),
        preset: cfg.preset,
        custom: cfg != CutConfig::for_preset(cfg.preset),
        config: cfg,
        plan_blake3: rightkit_fs::digest::blake3_bytes(&plan.to_json()),
        timeline_blake3: store.head_hash(),
        fps,
        output_frames: plan.time_map().output_frames(),
        clips: plan.kept.len(),
        cuts: plan.removed.len(),
        kept_words: plan.kept_words.len(),
    };
    Ok(Variant {
        name: name.into(),
        provenance,
        plan,
        store,
    })
}

/// The stock `tight` and `natural` variants of one source.
pub fn create_preset_variants(
    source: &SourceInfo,
    transcript: &Transcript,
    envelope: Option<&[f32]>,
    fps: Fps,
) -> Result<Vec<Variant>, VariantError> {
    [
        ("tight", CutConfig::tight()),
        ("natural", CutConfig::natural()),
    ]
    .into_iter()
    .map(|(n, c)| create_variant(n, source, transcript, envelope, c, fps))
    .collect()
}

fn variant_dir(project: &Path, name: &str) -> PathBuf {
    project.join(DIR).join(name)
}

fn io_err(p: &Path) -> impl FnOnce(std::io::Error) -> VariantError + '_ {
    move |source| VariantError::Io {
        path: p.display().to_string(),
        source,
    }
}

/// Writes `variants/<name>/{timeline,plan,variant}.json`. Fails if the variant
/// exists unless `overwrite`. The main timeline file is never touched.
pub fn save_variant(project: &Path, v: &Variant, overwrite: bool) -> Result<PathBuf, VariantError> {
    validate_variant_name(&v.name)?;
    let dir = variant_dir(project, &v.name);
    if dir.join("variant.json").exists() && !overwrite {
        return Err(VariantError::Exists(v.name.clone()));
    }
    fs::create_dir_all(&dir).map_err(io_err(&dir))?;
    rightkit_fs::atomic_write(&dir.join("plan.json"), &v.plan.to_json())
        .map_err(|e| io_err(&dir.join("plan.json"))(std::io::Error::other(e)))?;
    rightkit_fs::atomic_write(&dir.join("timeline.json"), &v.store.to_canonical_json())
        .map_err(|e| io_err(&dir.join("timeline.json"))(std::io::Error::other(e)))?;
    let mut prov = serde_json::to_vec_pretty(&v.provenance).expect("provenance serializes");
    prov.push(b'\n');
    // variant.json last: its presence marks a complete variant.
    rightkit_fs::atomic_write(&dir.join("variant.json"), &prov)
        .map_err(|e| io_err(&dir.join("variant.json"))(std::io::Error::other(e)))?;
    Ok(dir.join("timeline.json"))
}

/// The exact parent revision a child variant was derived from, stored beside
/// the child as `variants/<child>/parent.json`. The child's `variant.json` is
/// unchanged by it; the link is optional and only written for children.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParentLink {
    /// Parent variant name.
    pub parent: String,
    /// Parent timeline head hash at the derived revision.
    pub parent_head_hash: String,
    /// Parent applied-revision count at the derived revision.
    pub parent_cursor: u64,
    /// BLAKE3 of the render export the child was derived from, when one bound it.
    pub export_blake3: Option<String>,
    /// What derived the child, e.g. `retention:audience`.
    pub relation: String,
}

const PARENT_FILE: &str = "parent.json";

/// Writes a child variant and its [`ParentLink`]. Fails if the child already
/// exists, before anything is written, so an existing link is never replaced.
/// The parent and every other variant are not touched.
pub fn save_child_variant(
    project: &Path,
    v: &Variant,
    parent: &ParentLink,
) -> Result<PathBuf, VariantError> {
    validate_variant_name(&v.name)?;
    let dir = variant_dir(project, &v.name);
    if dir.join("variant.json").exists() {
        return Err(VariantError::Exists(v.name.clone()));
    }
    fs::create_dir_all(&dir).map_err(io_err(&dir))?;
    let mut link = serde_json::to_vec_pretty(parent).expect("parent link serializes");
    link.push(b'\n');
    rightkit_fs::atomic_write(&dir.join(PARENT_FILE), &link)
        .map_err(|e| io_err(&dir.join(PARENT_FILE))(std::io::Error::other(e)))?;
    save_variant(project, v, false)
}

fn read(path: &Path) -> Result<Vec<u8>, VariantError> {
    fs::read(path).map_err(io_err(path))
}

/// Loads and verifies a variant: plan hash, timeline replay (every revision's
/// hash) and name/source agreement.
pub fn load_variant(project: &Path, name: &str) -> Result<Variant, VariantError> {
    validate_variant_name(name)?;
    let dir = variant_dir(project, name);
    let vpath = dir.join("variant.json");
    if !vpath.is_file() {
        return Err(VariantError::NotFound(name.into()));
    }
    let bad = |detail: String| VariantError::Integrity {
        name: name.into(),
        detail,
    };
    let provenance: Provenance =
        serde_json::from_slice(&read(&vpath)?).map_err(|e| VariantError::Json {
            path: vpath.display().to_string(),
            detail: e.to_string(),
        })?;
    if provenance.kind != VARIANT_KIND || provenance.schema_version != SCHEMA_VERSION {
        return Err(bad("unexpected kind or schema version".into()));
    }
    if provenance.name != name {
        return Err(bad(format!("document names {:?}", provenance.name)));
    }
    let plan_bytes = read(&dir.join("plan.json"))?;
    if rightkit_fs::digest::blake3_bytes(&plan_bytes) != provenance.plan_blake3 {
        return Err(bad("plan.json does not match its recorded BLAKE3".into()));
    }
    let plan: CutPlan = serde_json::from_slice(&plan_bytes).map_err(|e| VariantError::Json {
        path: dir.join("plan.json").display().to_string(),
        detail: e.to_string(),
    })?;
    if plan.source.as_str() != provenance.source_blake3 {
        return Err(bad("plan source differs from provenance".into()));
    }
    let store = TimelineStore::from_canonical_json(&read(&dir.join("timeline.json"))?)?;
    Ok(Variant {
        name: name.into(),
        provenance,
        plan,
        store,
    })
}

/// Names of the complete variants stored under the project, sorted.
pub fn list_variants(project: &Path) -> Result<Vec<String>, VariantError> {
    let root = project.join(DIR);
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(&root).map_err(io_err(&root))? {
        let entry = entry.map_err(io_err(&root))?;
        if entry.path().join("variant.json").is_file() {
            if let Some(n) = entry.file_name().to_str() {
                if validate_variant_name(n).is_ok() {
                    names.push(n.to_string());
                }
            }
        }
    }
    names.sort();
    Ok(names)
}

/// Removes a variant's directory (its documents only; renders are not owned here).
pub fn delete_variant(project: &Path, name: &str) -> Result<(), VariantError> {
    validate_variant_name(name)?;
    let dir = variant_dir(project, name);
    if !dir.join("variant.json").is_file() {
        return Err(VariantError::NotFound(name.into()));
    }
    fs::remove_dir_all(&dir).map_err(io_err(&dir))
}

/// What [`promote_variant`] recorded on the main timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Promotion {
    pub variant: String,
    pub applied: AppliedGroup,
    pub removed_video_clips: usize,
    pub removed_audio_clips: usize,
    /// Titles are kept as they were; their frames are not retimed.
    pub titles_kept: usize,
}

/// Replaces the main timeline's cut structure (V1 clips and the audio clips on
/// A1 or linked to them) with the variant's, as one all-or-nothing group of
/// ordinary revisions: remove old clips, register the source, insert the
/// variant's clips. Titles and other tracks are kept. Returns a promotion with
/// zero revisions when main already has exactly the variant's cut structure.
pub fn promote_variant(
    main: &mut TimelineStore,
    variant: &Variant,
) -> Result<Promotion, VariantError> {
    let opts = RealiseOptions::default();
    let vtl = variant.store.timeline();
    let mtl = main.timeline();
    if mtl.video_tracks == vtl.video_tracks && mtl.audio_tracks == vtl.audio_tracks {
        return Ok(Promotion {
            variant: variant.name.clone(),
            applied: AppliedGroup {
                group_id: format!("promote-{}-noop", variant.name),
                first_seq: None,
                last_seq: None,
                revisions: 0,
            },
            removed_video_clips: 0,
            removed_audio_clips: 0,
            titles_kept: mtl.overlay_tracks.iter().map(|t| t.clips.len()).sum(),
        });
    }

    let mut actions = Vec::new();
    for s in &vtl.sources {
        actions.push(Action::RegisterSource { source: s.clone() });
    }
    let video_ids: Vec<String> = mtl
        .video_tracks
        .iter()
        .filter(|t| t.id == opts.video_track)
        .flat_map(|t| t.clips.iter().map(|c| c.id.clone()))
        .collect();
    let audio_ids: Vec<String> = mtl
        .audio_tracks
        .iter()
        .flat_map(|t| t.clips.iter().map(move |c| (t.id.as_str(), c)))
        .filter(|(tid, c)| {
            *tid == opts.audio_track || c.link.as_ref().is_some_and(|l| video_ids.contains(l))
        })
        .map(|(_, c)| c.id.clone())
        .collect();
    for id in &audio_ids {
        actions.push(Action::RemoveAudioClip {
            clip_id: id.clone(),
        });
    }
    for id in &video_ids {
        actions.push(Action::RemoveClip {
            clip_id: id.clone(),
        });
    }
    let build = variant.plan.group(&opts);
    actions.extend(build.actions);
    let group = ActionGroup {
        id: format!("promote-{}-{}", variant.name, &build.id["autocut-".len()..]),
        label: format!("Promote variant {:?} to main", variant.name),
        video_clip_ids: build.video_clip_ids,
        audio_clip_ids: build.audio_clip_ids,
        actions,
    };
    let titles_kept = mtl.overlay_tracks.iter().map(|t| t.clips.len()).sum();
    let applied = apply_group(main, &group)?;
    Ok(Promotion {
        variant: variant.name.clone(),
        applied,
        removed_video_clips: video_ids.len(),
        removed_audio_clips: audio_ids.len(),
        titles_kept,
    })
}

/// Undoes a promotion; it must still be the latest edit on `main`.
pub fn undo_promotion(main: &mut TimelineStore, p: &Promotion) -> Result<(), VariantError> {
    Ok(undo_group(main, &p.applied)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cuts::{CutConfig, ManualRemoval};
    use crate::variants::*;
    use rightkit_timeline::{
        Action, AudioClip, Encoder, Fps, MilliDb, OverlayClip, SourceId, SourceInfo, Ticks,
        TimelineStore, TitleTemplate, UnderAudio, VideoClip, VideoStreamInfo,
    };
    use rightkit_transcript::{
        EndSource, ModelRef, Span, Transcript, Word, LEGACY_SCHEMA as SCHEMA,
    };
    use std::path::{Path, PathBuf};

    const HEX: &str = "abababababababababababababababababababababababababababababababab";

    fn fps() -> Fps {
        Fps::new(30, 1).unwrap()
    }

    fn w(text: &str, s: u64, e: u64) -> Word {
        Word {
            text: text.into(),
            start_ms: s,
            end_ms: e,
            confidence: None,
            end_source: EndSource::Model,
        }
    }

    /// Pauses of 1500 / 400 ms and a filler: tight and natural must differ.
    fn transcript() -> Transcript {
        let words = vec![
            w("Hello", 0, 400),
            w("there", 450, 800),
            w("friends.", 2300, 2900),
            w("um", 3300, 3500),
            w("we", 3900, 4100),
            w("go", 4150, 4500),
        ];
        let mut vad: Vec<Span> = Vec::new();
        for x in &words {
            match vad.last_mut() {
                Some(l) if x.start_ms - l.end_ms < 150 => l.end_ms = x.end_ms,
                _ => vad.push(Span {
                    start_ms: x.start_ms,
                    end_ms: x.end_ms,
                }),
            }
        }
        Transcript {
            schema: SCHEMA.into(),
            source_blake3: HEX.into(),
            language: "en".into(),
            duration_ms: 5000,
            words,
            vad,
            model: ModelRef {
                id: "m".into(),
                revision: "r".into(),
                backend: "synthetic".into(),
            },
        }
    }

    fn source() -> SourceInfo {
        SourceInfo {
            id: SourceId::new(HEX).unwrap(),
            duration: Ticks::from_millis(5000),
            video: Some(VideoStreamInfo {
                width: 1920,
                height: 1080,
                duration: None,
            }),
            has_audio: true,
        }
    }

    fn main_store() -> TimelineStore {
        let mut s = TimelineStore::new(fps());
        let src = source();
        s.apply(Action::RegisterSource {
            source: src.clone(),
        })
        .unwrap();
        s.apply(Action::InsertClip {
            track_id: "V1".into(),
            index: 0,
            clip: VideoClip {
                id: "base".into(),
                source: src.id.clone(),
                source_in: Ticks::ZERO,
                source_out: src.duration,
            },
        })
        .unwrap();
        s.apply(Action::AddAudioClip {
            track_id: "A1".into(),
            clip: AudioClip {
                id: "base-a".into(),
                source: src.id,
                trim_in: Ticks::ZERO,
                trim_out: src.duration,
                start: Ticks::ZERO,
                gain: MilliDb::ZERO,
                link: Some("base".into()),
                under: UnderAudio::Keep,
            },
        })
        .unwrap();
        s.apply(Action::AddTitle {
            track_id: "T1".into(),
            clip: OverlayClip {
                id: "t1".into(),
                start_frame: 3,
                frames: 30,
                template: TitleTemplate::Centered { text: "Hi".into() },
                fade_in_frames: 0,
                fade_out_frames: 0,
            },
        })
        .unwrap();
        s
    }

    fn two() -> (Variant, Variant) {
        let t = transcript();
        let v = create_preset_variants(&source(), &t, None, fps()).unwrap();
        let mut it = v.into_iter();
        (it.next().unwrap(), it.next().unwrap())
    }

    #[test]
    fn custom_config_variant_is_marked_and_removes_words() {
        let t = transcript();
        let mut cfg = CutConfig::natural();
        cfg.manual_removals.push(ManualRemoval {
            start_ms: 450,
            end_ms: 800,
        });
        let v = create_variant("no-there", &source(), &t, None, cfg, fps()).unwrap();
        assert!(v.provenance.custom);
        assert!(!v.plan.kept_words.contains(&1));
        let (_, natural) = two();
        let (report, _) = compare_variants(&natural, &v, &t).unwrap();
        assert_eq!(report.only_a, vec![1]);
        assert!(report.only_b.is_empty());
        assert_eq!(report.words[1].status, WordStatus::OnlyA);
    }

    #[test]
    fn bad_names_and_mismatched_transcript_are_refused() {
        let t = transcript();
        for n in ["", "Tight", "a/b", "..", "-x", "a b"] {
            assert!(
                matches!(
                    create_variant(n, &source(), &t, None, CutConfig::tight(), fps()),
                    Err(VariantError::BadName(_))
                ),
                "{n}"
            );
        }
        let mut other = t.clone();
        other.source_blake3 = "cd".repeat(32);
        assert!(matches!(
            create_variant("x", &source(), &other, None, CutConfig::tight(), fps()),
            Err(VariantError::Mismatch(_))
        ));
        let (a, b) = two();
        let mut t2 = t;
        t2.language = "fr".into();
        assert!(matches!(
            compare_variants(&a, &b, &t2),
            Err(VariantError::Mismatch(_))
        ));
    }

    #[test]
    fn save_load_list_delete_and_main_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let main_path = dir.path().join("timeline.json");
        let main = main_store();
        std::fs::write(&main_path, main.to_canonical_json()).unwrap();
        let before = std::fs::read(&main_path).unwrap();

        let (tight, natural) = two();
        let p = save_variant(dir.path(), &tight, false).unwrap();
        assert!(p.ends_with("variants/tight/timeline.json"));
        save_variant(dir.path(), &natural, false).unwrap();
        assert!(matches!(
            save_variant(dir.path(), &tight, false),
            Err(VariantError::Exists(_))
        ));
        save_variant(dir.path(), &tight, true).unwrap();
        assert_eq!(list_variants(dir.path()).unwrap(), ["natural", "tight"]);

        let back = load_variant(dir.path(), "tight").unwrap();
        assert_eq!(back.provenance, tight.provenance);
        assert_eq!(back.plan, tight.plan);
        assert_eq!(back.store.head_hash(), tight.store.head_hash());
        assert!(!back.is_edited());
        assert_eq!(std::fs::read(&main_path).unwrap(), before);

        // Tampering with the plan is detected.
        let plan_path = dir.path().join("variants/tight/plan.json");
        let mut bytes = std::fs::read(&plan_path).unwrap();
        bytes.push(b' ');
        std::fs::write(&plan_path, bytes).unwrap();
        assert!(matches!(
            load_variant(dir.path(), "tight"),
            Err(VariantError::Integrity { .. })
        ));
        delete_variant(dir.path(), "tight").unwrap();
        assert!(matches!(
            load_variant(dir.path(), "tight"),
            Err(VariantError::NotFound(_))
        ));
        assert_eq!(list_variants(dir.path()).unwrap(), ["natural"]);
    }

    #[test]
    fn editing_a_variant_timeline_is_flagged() {
        let dir = tempfile::tempdir().unwrap();
        let (mut tight, _) = two();
        tight
            .store
            .apply(Action::AddTitle {
                track_id: "T1".into(),
                clip: OverlayClip {
                    id: "tt".into(),
                    start_frame: 0,
                    frames: 10,
                    template: TitleTemplate::Caption { text: "x".into() },
                    fade_in_frames: 0,
                    fade_out_frames: 0,
                },
            })
            .unwrap();
        assert!(tight.is_edited());
        save_variant(dir.path(), &tight, false).unwrap();
        assert!(load_variant(dir.path(), "tight").unwrap().is_edited());
    }

    #[test]
    fn alignment_is_word_locked_and_matches_the_time_maps() {
        let t = transcript();
        let (tight, natural) = two();
        let (report, seek) = compare_variants(&tight, &natural, &t).unwrap();
        assert_eq!(report.schema, COMPARE_SCHEMA);
        assert_eq!(report.words.len(), t.words.len());
        assert_eq!(report.a.name, "tight");
        assert_eq!(report.b.name, "natural");
        assert_eq!(
            report.duration_delta_ms,
            report.b.output_ms - report.a.output_ms
        );
        assert!(report.duration_delta_ms > 0);
        assert_eq!(report.cut_in_both, 1, "the filler");
        assert_eq!(report.words[3].status, WordStatus::Neither);
        assert_eq!(report.shared_words, 5);

        let (ta, tb) = (tight.time_map(), natural.time_map());
        for (i, word) in t.words.iter().enumerate() {
            if i == 3 {
                assert!(seek.entries[i].a_ms.is_none() && seek.entries[i].b_ms.is_none());
                continue;
            }
            // Independent check against the source->output map (word starts sit
            // inside kept ranges here).
            let a = ta.source_ms_to_output_ms(word.start_ms as i64).unwrap();
            let b = tb.source_ms_to_output_ms(word.start_ms as i64).unwrap();
            let e = seek.entries[i];
            assert_eq!((e.a_ms, e.b_ms), (Some(a), Some(b)), "word {i}");
            assert_eq!(report.words[i].delta_ms, Some(b - a));
            assert_eq!(seek.seek(i, Side::A), Some(a));
            // The map inverts back to the same source word.
            assert_eq!(ta.output_ms_to_source_ms(a), Some(word.start_ms as i64));
            assert_eq!(tb.output_ms_to_source_ms(b), Some(word.start_ms as i64));
        }
        // Words after a longer pause are later in natural than in tight.
        assert!(report.words[2].delta_ms.unwrap() > 0);
        assert_eq!(report.words[0].delta_ms, Some(0));
        assert_eq!(
            report.max_abs_delta_ms,
            report.words[5].delta_ms.unwrap().abs()
        );

        // Cut word snaps to the next kept word; past-the-end snaps to duration.
        assert_eq!(seek.seek(3, Side::A), seek.entries[4].a_ms);
        assert_eq!(seek.seek(3, Side::B), seek.entries[4].b_ms);
        assert_eq!(seek.next_shared(3), Some(4));
        assert_eq!(seek.a_duration_ms, report.a.output_ms);

        // Player sync: the position of a word in A maps to the same word in B,
        // and to the right offset inside it.
        let a2 = seek.entries[2].a_ms.unwrap();
        let b2 = seek.entries[2].b_ms.unwrap();
        assert_eq!(seek.sync(Side::A, a2), Some(b2));
        assert_eq!(seek.sync(Side::A, a2 + 100), Some(b2 + 100));
        assert_eq!(seek.sync(Side::B, b2), Some(a2));

        // Report round-trips through JSON for the UI.
        let json = serde_json::to_string(&report).unwrap();
        assert_eq!(
            serde_json::from_str::<CompareReport>(&json).unwrap(),
            report
        );
    }

    #[test]
    fn identical_variants_compare_as_equal() {
        let t = transcript();
        let (tight, _) = two();
        let (r, _) = compare_variants(&tight, &tight, &t).unwrap();
        assert_eq!(r.duration_delta_ms, 0);
        assert_eq!(r.max_abs_delta_ms, 0);
        assert!(r.only_a.is_empty() && r.only_b.is_empty());
    }

    #[test]
    fn promote_is_undoable_redoable_and_idempotent() {
        let (tight, natural) = two();
        let mut main = main_store();
        let original = main.head_hash();
        let original_cursor = main.cursor();

        let p = promote_variant(&mut main, &tight).unwrap();
        assert_eq!(p.removed_video_clips, 1);
        assert_eq!(p.removed_audio_clips, 1);
        assert_eq!(p.titles_kept, 1);
        assert!(p.applied.revisions > 0);
        let (mtl, vtl) = (main.timeline(), tight.store.timeline());
        assert_eq!(mtl.video_tracks, vtl.video_tracks);
        assert_eq!(mtl.audio_tracks, vtl.audio_tracks);
        assert_eq!(mtl.overlay_tracks[0].clips[0].id, "t1");
        mtl.validate().unwrap();
        let promoted = main.head_hash();

        // Re-promoting the same variant records nothing.
        let again = promote_variant(&mut main, &tight).unwrap();
        assert_eq!(again.applied.revisions, 0);
        assert_eq!(main.head_hash(), promoted);
        undo_promotion(&mut main, &again).unwrap(); // no-op group

        // Switching to the other variant is its own group; undo returns to tight.
        let q = promote_variant(&mut main, &natural).unwrap();
        assert_eq!(
            main.timeline().video_tracks,
            natural.store.timeline().video_tracks
        );
        undo_promotion(&mut main, &q).unwrap();
        assert_eq!(main.head_hash(), promoted);

        // Undo the first promotion: main is exactly as before.
        undo_promotion(&mut main, &p).unwrap();
        assert_eq!(main.head_hash(), original);
        assert_eq!(main.cursor(), original_cursor);
        // Redo replays the whole group.
        for _ in 0..p.applied.revisions {
            main.redo().unwrap();
        }
        assert_eq!(main.head_hash(), promoted);

        // The main document still verifies after promote + undo + redo.
        let reopened = TimelineStore::from_canonical_json(&main.to_canonical_json()).unwrap();
        assert_eq!(reopened.head_hash(), promoted);
    }

    #[test]
    fn undoing_a_stale_promotion_is_refused() {
        let (tight, _) = two();
        let mut main = main_store();
        let p = promote_variant(&mut main, &tight).unwrap();
        main.apply(Action::AddTitle {
            track_id: "T1".into(),
            clip: OverlayClip {
                id: "t2".into(),
                start_frame: 0,
                frames: 5,
                template: TitleTemplate::Caption {
                    text: "later".into(),
                },
                fade_in_frames: 0,
                fade_out_frames: 0,
            },
        })
        .unwrap();
        assert!(undo_promotion(&mut main, &p).is_err());
    }

    #[test]
    fn promote_into_a_main_without_the_source_registers_it() {
        let (tight, _) = two();
        let mut main = TimelineStore::new(fps());
        let p = promote_variant(&mut main, &tight).unwrap();
        assert_eq!(p.removed_video_clips, 0);
        assert_eq!(main.timeline().sources.len(), 1);
        assert_eq!(
            main.timeline().video_tracks,
            tight.store.timeline().video_tracks
        );
        undo_promotion(&mut main, &p).unwrap();
        assert!(main.timeline().sources.is_empty());
    }

    // ---- compare render ------------------------------------------------------

    fn font() -> PathBuf {
        std::env::var_os("RIGHTKIT_FONT")
            .map(PathBuf::from)
            .unwrap_or_default()
    }

    fn request<'a>(
        a: &'a Path,
        b: &'a Path,
        dir: &'a Path,
        out: &'a Path,
        font: &'a Path,
        word: usize,
        layout: CompareLayout,
    ) -> CompareRenderRequest<'a> {
        CompareRenderRequest {
            a_video: a,
            b_video: b,
            a_label: "tight",
            b_label: "natural",
            layout,
            anchor_word: word,
            lead_ms: 800,
            max_duration_ms: None,
            panel_width: 320,
            panel_height: 180,
            fps: 30,
            audio: CompareAudio::A,
            encoder: Encoder::host_system(),
            font,
            text_dir: dir,
            output: out,
        }
    }

    #[test]
    fn compare_render_command_locks_both_sides_on_the_word() {
        let t = transcript();
        let (tight, natural) = two();
        let (report, seek) = compare_variants(&tight, &natural, &t).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (a, b, out, f) = (
            dir.path().join("a.mp4"),
            dir.path().join("b.mp4"),
            dir.path().join("o.mp4"),
            font(),
        );
        let req = request(&a, &b, dir.path(), &out, &f, 4, CompareLayout::SideBySide);
        let built = build_compare_render(&seek, &report, &req).unwrap();
        // Word 4 starts at its own output time in each; both clips start 800 ms earlier.
        assert_eq!(
            built.start_a_ms + built.anchor_at_ms,
            seek.entries[4].a_ms.unwrap()
        );
        assert_eq!(
            built.start_b_ms + built.anchor_at_ms,
            seek.entries[4].b_ms.unwrap()
        );
        assert_eq!(built.anchor_at_ms, 800);
        assert_ne!(built.start_a_ms, built.start_b_ms);
        let args: Vec<String> = built
            .command
            .to_os_args()
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        let graph = args.iter().find(|a| a.contains("hstack")).unwrap();
        assert!(graph.contains("drawtext") && graph.contains("[p0][p1]hstack=inputs=2[v]"));
        assert_eq!(built.text_files.len(), 4);
        assert!(built.text_files.iter().any(|f| f.content == "A: tight"));
        assert!(built.text_files.iter().any(|f| f.content == "we"));

        let stacked = request(&a, &b, dir.path(), &out, &f, 4, CompareLayout::Stacked);
        let s = build_compare_render(&seek, &report, &stacked).unwrap();
        assert!(s
            .command
            .to_os_args()
            .iter()
            .any(|a| a.to_string_lossy().contains("vstack")));

        // Lead is clamped so the lock holds even for the first word.
        let first = request(&a, &b, dir.path(), &out, &f, 0, CompareLayout::Stacked);
        let fb = build_compare_render(&seek, &report, &first).unwrap();
        assert_eq!((fb.start_a_ms, fb.start_b_ms, fb.anchor_at_ms), (0, 0, 0));

        // A word cut in either variant cannot anchor the render.
        let cut = request(&a, &b, dir.path(), &out, &f, 3, CompareLayout::Stacked);
        assert!(matches!(
            build_compare_render(&seek, &report, &cut),
            Err(VariantError::WordNotShared { index: 3, .. })
        ));
        let none = request(&a, &b, dir.path(), &out, &f, 99, CompareLayout::Stacked);
        assert!(matches!(
            build_compare_render(&seek, &report, &none),
            Err(VariantError::NoSuchWord(99))
        ));
    }
}
