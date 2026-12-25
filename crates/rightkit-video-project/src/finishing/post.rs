//! The finishing settings of a project on disk, and the filters a render applies for them: audio
//! preset, per-source colour normalisation, shot match, grade, master LUT and the encoder's colour
//! tags.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use rightkit_color::{BuildEnv, ColorError, ColorPlan, FrameStats, Grade};
use rightkit_engine_host::env::Env;
use rightkit_timeline::{FaceTracks, Preset, SourceId, Timeline};
use serde_json::{Map, Value};

use super::{
    caption_style_in_force, captions_burn, encoder_setting, framing_setting, resolve_finishing,
    room_tone_on,
};
use crate::captions;
use crate::engine::{bad, settings_object, settings_path};
use crate::project::RENDERS_DIR;
use crate::render::{EncoderChoice, RenderFinish};
use crate::source::verify_record;
use crate::{MediaTools, Project, ProjectError};

/// The finishing choices a host application makes, and the words its refusals use.
#[derive(Debug, Clone, Copy)]
pub struct Finishing {
    /// The settings the application saves app-wide; a project without its own value gets them.
    pub app_wide_keys: &'static [&'static str],
    /// `rightkit-audio` preset of a project that chose none. An empty saved value opts out.
    pub audio_preset: &'static str,
    /// `rightkit-color` preset of a project that chose none. An empty saved value opts out.
    pub color_preset: &'static str,
    /// Said when the `custom` colour preset names no `.cube` file.
    pub lut_required: &'static str,
    /// Said, followed by the source name, when this FFmpeg cannot convert HDR to SDR.
    pub hdr_unavailable: &'static str,
}

/// The render [`Finishing::render_finish`] is asked to finish.
#[derive(Debug, Clone, Copy)]
pub struct FinishRequest<'a> {
    pub timeline: &'a Timeline,
    pub preset: Preset,
    /// As in [`Finishing::filters`]; `false` is a dry run.
    pub write: bool,
}

/// Finishing filters for one timeline.
#[derive(Debug, Default)]
pub struct PostFinish {
    /// Per-source colour normalisation, applied inside each clip chain before composition (so
    /// mixed HDR/SDR inputs meet on SDR and captions/titles, drawn later, are never recoloured).
    pub video_pre: BTreeMap<SourceId, Vec<String>>,
    /// Post-composition video filters.
    pub video_post: Vec<String>,
    /// Dialogue cleanup/compression on the composed mix, BEFORE loudness mastering.
    pub audio_post: Vec<String>,
    /// Extra encoder/muxer args (colour tags).
    pub encoder_args: Vec<String>,
    /// Files the post filters read (the master LUT); the render must keep them alive.
    pub master_files: Vec<PathBuf>,
}

/// Narrows [`Finishing::filters`] to one source, for the scopes view.
pub struct OneSource<'a> {
    pub source: &'a SourceId,
    /// `false` builds only the SDR normalisation stage: no preset correction, shot match, LUT
    /// or grade.
    pub graded: bool,
}

/// Project values override app defaults; null clears an override.
pub fn automatic_framing(dir: &Path, env: &Env) -> Result<bool, ProjectError> {
    for path in [dir.join("settings.json"), settings_path(env, None)?] {
        // A missing file reads as {} and falls through to the next scope.
        if let Some(auto) = framing_setting(&settings_object(&path)?)? {
            return Ok(auto);
        }
    }
    Ok(false)
}

/// Whether this request approves framing without a reviewer: as [`automatic_framing`] says, and
/// never for a dry run.
pub fn framing_auto_approves(dir: &Path, env: &Env, dry_run: bool) -> Result<bool, ProjectError> {
    Ok(!dry_run && automatic_framing(dir, env)?)
}

/// The saved export encoder: the project's value, then the app's, then `auto`.
pub fn saved_encoder(dir: &Path, env: &Env) -> Result<EncoderChoice, ProjectError> {
    for path in [dir.join("settings.json"), settings_path(env, None)?] {
        if let Some(choice) = encoder_setting(&settings_object(&path)?) {
            return Ok(choice);
        }
    }
    Ok(EncoderChoice::Auto)
}

/// A stored grade that must parse and validate; the error names the settings key. `null` is absent.
pub(crate) fn parse_stored_grade(key: &str, v: &Value) -> Result<Option<Grade>, ProjectError> {
    if v.is_null() {
        return Ok(None);
    }
    let g: Grade =
        serde_json::from_value(v.clone()).map_err(|e| bad(format!("settings key {key}: {e}")))?;
    g.validate()
        .map_err(|e| bad(format!("settings key {key}: {e}")))?;
    Ok(Some(g.clamped()))
}

/// The grade settings give `sid`: `grade_by_source[sid]` wins over the project-wide `grade`
/// outright (no merging; a source grade that is neutral still replaces the project grade).
fn stored_grade(
    settings: &Map<String, Value>,
    sid: &SourceId,
) -> Result<Option<Grade>, ProjectError> {
    if let Some(by_source) = settings.get("grade_by_source").filter(|m| !m.is_null()) {
        let map = by_source
            .as_object()
            .ok_or_else(|| bad("settings key grade_by_source must be an object"))?;
        if let Some(v) = map.get(sid.as_str()) {
            if let Some(g) = parse_stored_grade(&format!("grade_by_source[{sid}]"), v)? {
                return Ok(Some(g));
            }
        }
    }
    match settings.get("grade") {
        Some(v) => parse_stored_grade("grade", v),
        None => Ok(None),
    }
}

/// Colour statistics of the first ten seconds of `media`.
fn sample(tools: &MediaTools, media: &Path) -> Result<FrameStats, ProjectError> {
    rightkit_color::sample_stats(
        &tools.ffmpeg,
        media,
        rightkit_color::ClipSpan {
            start_s: 0.0,
            duration_s: 10.0,
        },
        rightkit_color::SampleSpec::default(),
        None,
    )
    .map_err(|e| bad(format!("sampling colour stats of {}: {e}", media.display())))
}

impl Finishing {
    /// A project's settings with the finishing values in force filled in underneath. Every render
    /// kind reads its finishing through this one call, so they cannot disagree.
    pub fn settings(&self, env: &Env, dir: &Path) -> Result<Map<String, Value>, ProjectError> {
        let mut settings = settings_object(&dir.join("settings.json"))?;
        let app = settings_object(&settings_path(env, None)?)?;
        resolve_finishing(&mut settings, &app, self.app_wide_keys);
        Ok(settings)
    }

    /// The filters and encoder arguments for `tl` (the project timeline or a derived variant
    /// snapshot), for every placed source or for just `only` (which need not be placed). With a
    /// colour preset every one of them is probed and gets its own normalisation fragment;
    /// probe/sample failures are explicit errors, never a silent degrade. `out.write = false`
    /// (dry run) builds deterministic LUT paths without touching disk.
    pub fn filters(
        &self,
        env: &Env,
        p: &Project,
        tools: &MediaTools,
        tl: &Timeline,
        out: BuildEnv<'_>,
        only: Option<OneSource<'_>>,
    ) -> Result<PostFinish, ProjectError> {
        let graded = only.as_ref().is_none_or(|o| o.graded);
        let mut post = PostFinish::default();
        // Automatic delivery is polished by default: an absent preset means the application's
        // default chain; an explicit empty string opts out.
        let settings = self.settings(env, &p.dir)?;
        let audio = settings
            .get("audio_preset")
            .and_then(Value::as_str)
            .unwrap_or(self.audio_preset);
        if !audio.is_empty() {
            let preset = rightkit_audio::Preset::builtin(audio).map_err(|e| bad(e.to_string()))?;
            post.audio_post = preset.chain.filters().iter().map(|f| f.render()).collect();
        }
        let color_id = settings
            .get("color_preset")
            .and_then(Value::as_str)
            .unwrap_or(self.color_preset);
        if color_id.is_empty() {
            return Ok(post);
        }
        // The LUT belongs to the custom finish only: `lut_path` is read and applied only when
        // the colour preset is "custom". Under any other preset it is ignored, so a missing
        // .cube does not fail that render.
        let custom = color_id == "custom";
        let lut_path = if custom {
            settings
                .get("lut_path")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        } else {
            None
        };
        let lut_intensity = settings
            .get("lut_intensity")
            .and_then(Value::as_f64)
            .unwrap_or(100.0)
            / 100.0;
        let base_plan = if custom {
            if lut_path.is_none() {
                return Err(bad(self.lut_required));
            }
            ColorPlan::default()
        } else {
            rightkit_color::preset(color_id)
                .ok_or_else(|| bad(format!("unknown color preset {color_id:?}")))?
                .plan
        };
        let caps = rightkit_color::FilterCapabilities::probe(&tools.ffmpeg)
            .map_err(|e| bad(e.to_string()))?;
        // Every placed video source gets its own fragment keyed by its probed space.
        let mut seen = BTreeSet::new();
        let sources: Vec<SourceId> = tl
            .video_tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(|c| c.source.clone()))
            .filter(|s| seen.insert(s.clone()))
            .collect();
        // Match shots (default on with >= 2 video sources): every non-reference source is
        // colour-matched to the main talking-head source — the first placed source with audio —
        // before the grade.
        let match_shots = settings
            .get("match_shots")
            .and_then(Value::as_bool)
            .unwrap_or(sources.len() >= 2)
            && graded;
        let reference_sid = match_shots
            .then(|| {
                sources
                    .iter()
                    .find(|sid| tl.source(sid).map(|s| s.has_audio).unwrap_or(false))
                    .cloned()
            })
            .flatten();
        // Sample the reference first so every other source can be matched in the same pass
        // regardless of placement order.
        let mut reference_stats = None;
        if let Some(ref_sid) = &reference_sid {
            if let Some(record) = p.source_record(ref_sid) {
                reference_stats = Some(sample(tools, &verify_record(p, record)?)?);
            }
        }
        let master_lut = graded
            .then(|| {
                lut_path.as_ref().map(|path| rightkit_color::LutRef {
                    path: path.clone(),
                    intensity: lut_intensity,
                })
            })
            .flatten();
        let targets = match &only {
            Some(o) => vec![o.source.clone()],
            None => sources,
        };
        for sid in targets {
            let record = p
                .source_record(&sid)
                .ok_or_else(|| bad(format!("source {sid} is not registered")))?;
            let media = verify_record(p, record)?;
            let kind = rightkit_color::probe_color_tags(&tools.ffprobe, &media)
                .map(|t| rightkit_color::detect_color_space(&t))
                .map_err(|e| bad(format!("probing colour of {}: {e}", media.display())))?;
            let mut plan = if graded {
                base_plan.clone()
            } else {
                ColorPlan::default()
            };
            // `auto` presets need frame stats: sample this source.
            let mut stats = None;
            if plan.auto.is_some() && plan.correction.is_none() {
                let s = sample(tools, &media)?;
                plan.resolve_auto(&s);
                stats = Some(s);
            }
            if let (Some(ref_sid), Some(reference)) = (&reference_sid, &reference_stats) {
                if *ref_sid != sid {
                    let clip_stats = match stats {
                        Some(s) => s,
                        None => sample(tools, &media)?,
                    };
                    plan.shot_match = Some(rightkit_color::match_clip_to_reference(
                        reference,
                        &clip_stats,
                        &rightkit_color::ShotMatchLimits::default(),
                    ));
                }
            }
            if graded {
                plan.grade = stored_grade(&settings, &sid)?;
            }
            // The LUT is a master stage applied once after composition, never per source.
            plan.lut = None;
            let frag = rightkit_color::build_fragment(&plan, kind, &out)
                .map_err(|e| bad(e.to_string()))?;
            if let Err(e) = caps.check(&frag) {
                // Missing HDR conversion is a computer limit the application names plainly; any
                // other missing filter keeps the generic error.
                let hdr_missing = match &e {
                    ColorError::MissingFilters(m) => {
                        m.split(", ").any(|f| f == "zscale" || f == "tonemap")
                    }
                    _ => false,
                };
                return Err(if kind.needs_zscale() && hdr_missing {
                    ProjectError::ColourUnavailable(format!(
                        "{}: {}",
                        self.hdr_unavailable, record.name
                    ))
                } else {
                    bad(e.to_string())
                });
            }
            if !frag.filter.is_empty() {
                post.video_pre.insert(sid, vec![frag.filter]);
            }
            rightkit_color::merge_encoder_args(&mut post.encoder_args, &frag.encoder_args);
        }
        // One master LUT stage after composition, so a mixed timeline is graded once.
        let mut master_plan = base_plan.clone();
        master_plan.lut = master_lut;
        let master = rightkit_color::build_master_stage(&master_plan, &out)
            .map_err(|e| bad(e.to_string()))?;
        if let Some(master) = master {
            // Same refusal as the per-source fragments: a filter the bundled ffmpeg lacks is a
            // typed MissingFilters error, not a failed render.
            let missing: Vec<&str> = master
                .requires
                .iter()
                .copied()
                .filter(|f| !caps.has(f))
                .collect();
            if !missing.is_empty() {
                return Err(bad(
                    ColorError::MissingFilters(missing.join(", ")).to_string()
                ));
            }
            post.video_post.push(master.filter);
            post.master_files = master.files;
        }
        // Source fragments normalize each input before composition. Repeat the output tags after
        // captions/titles so concat and overlays cannot leave mixed-source metadata on the
        // delivered stream.
        post.video_post.push(
            "setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv".into(),
        );
        Ok(post)
    }

    /// The finished look of `request.timeline` at `request.preset`, from the project's settings in
    /// force: its captions, its filters and the room-tone choice, with the encoder left automatic.
    /// `face_tracks` is the host's framing, told whether to approve it without a reviewer
    /// ([`framing_auto_approves`]); it runs after captions and before the filters, so a refused one
    /// writes nothing.
    ///
    /// This is the look of a render derived from the main one (a variant, a short, a clip). The
    /// project's own render is `cmd::render`, which alone also places captions from the picture.
    pub fn render_finish(
        &self,
        env: &Env,
        p: &Project,
        tools: &MediaTools,
        request: FinishRequest<'_>,
        face_tracks: impl FnOnce(bool) -> Result<Option<FaceTracks>, ProjectError>,
    ) -> Result<RenderFinish, ProjectError> {
        self.assemble(env, p, tools, request, None, face_tracks)
    }

    /// [`Finishing::render_finish`] for the main render: when captions burn and no style is set,
    /// one is chosen from the picture, before the framing and the filters.
    pub(crate) fn main_render_finish(
        &self,
        env: &Env,
        p: &Project,
        tools: &MediaTools,
        request: FinishRequest<'_>,
        cancel: &Arc<AtomicBool>,
        face_tracks: impl FnOnce(bool) -> Result<Option<FaceTracks>, ProjectError>,
    ) -> Result<RenderFinish, ProjectError> {
        self.assemble(env, p, tools, request, Some(cancel), face_tracks)
    }

    fn assemble(
        &self,
        env: &Env,
        p: &Project,
        tools: &MediaTools,
        request: FinishRequest<'_>,
        // The main render's cancel flag; only that render places captions.
        place_captions: Option<&Arc<AtomicBool>>,
        face_tracks: impl FnOnce(bool) -> Result<Option<FaceTracks>, ProjectError>,
    ) -> Result<RenderFinish, ProjectError> {
        let FinishRequest {
            timeline: tl,
            preset,
            write,
        } = request;
        let settings = self.settings(env, &p.dir)?;
        let track = captions::burn_track(&p.dir, tl, preset, captions_burn(&settings))?;
        let mut caption_style = caption_style_in_force(&settings);
        let mut caption_placement = Value::Null;
        // A dry run starts no media tool, so it reports no placement.
        if let Some(cancel) = place_captions {
            if write && !track.cues.is_empty() && caption_style.is_none() {
                (caption_style, caption_placement) =
                    captions::placement::choose(p, tools, preset, cancel)?;
            }
        }
        let face_tracks = face_tracks(framing_auto_approves(&p.dir, env, !write)?)?;
        let color_dir = p.dir.join(RENDERS_DIR).join(".color");
        let out = BuildEnv {
            work_dir: &color_dir,
            write,
        };
        let post = self.filters(env, p, tools, tl, out, None)?;
        Ok(RenderFinish {
            captions: track.cues,
            caption_words: track.words,
            caption_style,
            caption_placement,
            face_tracks,
            video_pre: post.video_pre,
            video_post: post.video_post,
            audio_post: post.audio_post,
            encoder: EncoderChoice::Auto,
            encoder_args: post.encoder_args,
            room_tone: room_tone_on(&settings),
        })
    }
}
