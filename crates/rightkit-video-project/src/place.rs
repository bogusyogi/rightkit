//! Placing media that already sits under the project's `media/` folder on the timeline: append,
//! narration, music bed, B-roll splice and the silent windows B-roll can cover. The caller names
//! the tracks and the clip ids; with deterministic ids a retry places nothing twice.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rightkit_timeline::{
    Action, AudioClip, AudioRole, Fps, MilliDb, SourceId, SourceInfo, Ticks, Timeline, UnderAudio,
    VideoClip, VideoPlacement, VideoTrack,
};
use serde_json::{json, Value};

use crate::error::ProjectError;
use crate::project::Project;
use crate::source::{register_in_place, require_media_rel, verify_record};
use crate::still::still_to_clip;
use crate::tools::MediaTools;

/// The host's track ids. The music track is created on first use; the others must exist where a
/// placement needs them.
#[derive(Debug, Clone, Copy)]
pub struct Tracks<'a> {
    pub video: &'a str,
    pub narration: &'a str,
    pub music: &'a str,
}

/// How an asset lands on the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceMode {
    /// Append to the gapless video track (video and image assets).
    Append,
    /// Splice over an output range of the video track: the picture is replaced, the programme
    /// audio under the range is carried by explicit narration-track clips, and the B-roll's own
    /// audio is muted.
    Broll,
    /// Linked narration, ducking what sits under it.
    Narration,
    /// Music bed at a reduced level.
    Music,
}

impl PlaceMode {
    pub fn parse(text: &str) -> Result<Self, ProjectError> {
        match text {
            "append" => Ok(Self::Append),
            "broll" | "b_roll" | "b-roll" => Ok(Self::Broll),
            "narration" | "voice" => Ok(Self::Narration),
            "music" | "music_bed" | "bed" => Ok(Self::Music),
            o => Err(bad(format!(
                "unknown place_mode {o:?}: expected append, broll, narration or music"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Append => "append",
            Self::Broll => "broll",
            Self::Narration => "narration",
            Self::Music => "music",
        }
    }
}

/// One placement.
#[derive(Debug, Clone)]
pub struct PlaceArgs {
    pub mode: PlaceMode,
    /// Deterministic clip id base: an existing id is left alone.
    pub clip_id: String,
    /// Length of a placed still, in seconds.
    pub still_s: f64,
    /// Narration or music start, or the B-roll range start (required for B-roll).
    pub start_s: Option<f64>,
    /// B-roll range end; the start plus the asset's length when absent.
    pub end_s: Option<f64>,
    /// Narration: the clip to follow, which the bed ducks.
    pub link_clip: Option<String>,
    /// Narration duck depth in dB.
    pub duck_db: f64,
    /// Music bed level under the mix in dB: 24 is a gain of -24 dB.
    pub gain_db: f64,
}

/// A media file under the project's `media/` folder.
#[derive(Debug, Clone, Copy)]
pub struct Asset<'a> {
    /// Project-relative path with forward slashes.
    pub media_rel: &'a str,
    pub blake3: &'a str,
    /// A still image: it is placed as a derived clip of whole frames.
    pub still: bool,
    /// A spoken recording: it has no picture to append or splice.
    pub voice: bool,
}

fn bad(message: impl Into<String>) -> ProjectError {
    ProjectError::BadInput(message.into())
}

/// The first `n` hex digits of the BLAKE3 of `parts`, each closed by a zero byte: the stable part
/// of deterministic clip and request ids.
pub fn short_hash(parts: &[&str], n: usize) -> String {
    let mut h = rightkit_fs::digest::Blake3Hasher::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update(&[0]);
    }
    h.finalize()[..n].to_string()
}

/// Seconds as timeline ticks, to the millisecond.
pub fn secs_to_ticks(seconds: f64) -> Ticks {
    Ticks::from_millis((seconds * 1000.0).round() as i64)
}

/// `expected_end`, or the source's duration when the source is short of it by less than 1% of a
/// frame and its frame rate is exactly `fps`: some MP4 muxers record a container duration a few
/// time-base ticks short of the last packet. `None` when the range does not fit the source.
pub fn bounded_source_end(
    expected_end: Ticks,
    source_duration: Ticks,
    media_fps: Option<(u32, u32)>,
    fps: Fps,
) -> Option<Ticks> {
    if expected_end.0 <= source_duration.0 {
        return Some(expected_end);
    }
    let fps_matches = media_fps.is_some_and(|(num, den)| {
        u64::from(num) * u64::from(fps.den) == u64::from(fps.num) * u64::from(den)
    });
    let tolerance = (fps.frame_to_ticks(1).0 / 100).max(1);
    let shortfall = i128::from(expected_end.0) - i128::from(source_duration.0);
    (fps_matches && shortfall <= i128::from(tolerance)).then_some(source_duration)
}

/// Registers the asset as a timeline source, in place.
pub fn register(
    project: &mut Project,
    tools: &MediaTools,
    asset: &Asset<'_>,
) -> Result<SourceInfo, ProjectError> {
    Ok(register_in_place(project, tools, asset.media_rel, Some(asset.blake3))?.info)
}

/// A video clip of the whole asset. A still becomes `still_s` seconds of frames first.
pub fn video_clip(
    project: &mut Project,
    tools: &MediaTools,
    asset: &Asset<'_>,
    still_s: f64,
    clip_id: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<VideoClip, ProjectError> {
    if asset.still {
        let frames = project
            .meta
            .fps
            .ticks_to_frame(secs_to_ticks(still_s))
            .max(1);
        return asset_still_clip(project, tools, asset, frames, clip_id, cancel);
    }
    let info = register(project, tools, asset)?;
    if info.video.is_none() {
        return Err(bad(format!(
            "imported asset {} has no video stream",
            asset.media_rel
        )));
    }
    Ok(VideoClip {
        id: clip_id.into(),
        source: info.id,
        source_in: Ticks(0),
        source_out: info.duration,
    })
}

fn asset_still_clip(
    project: &mut Project,
    tools: &MediaTools,
    asset: &Asset<'_>,
    frames: i64,
    clip_id: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<VideoClip, ProjectError> {
    let frames = frames.max(1);
    let name = still_name(asset.blake3, frames)?;
    still_clip(
        project,
        tools,
        asset.media_rel,
        &name,
        frames,
        clip_id,
        cancel,
    )
}

/// The derived clip's file name. The hash comes from a journal file, so it is checked before it
/// becomes part of a path.
fn still_name(blake3: &str, frames: i64) -> Result<String, ProjectError> {
    let id = SourceId::new(blake3)?;
    Ok(format!("still-{}-{frames}f.mp4", &id.as_str()[..16]))
}

/// An image under `media/` as an N-frame clip written to `media/<name>`. The raw image has no
/// duration, so only the derived clip is registered as a source.
pub fn still_clip(
    project: &mut Project,
    tools: &MediaTools,
    image_rel: &str,
    name: &str,
    frames: i64,
    clip_id: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<VideoClip, ProjectError> {
    let fps = project.meta.fps;
    let rel = format!("media/{name}");
    require_media_rel(image_rel)?;
    require_media_rel(&rel)?;
    let out = project.dir.join(&rel);
    if !out.is_file() {
        still_to_clip(
            tools,
            &project.dir.join(image_rel),
            &out,
            fps,
            frames,
            Arc::clone(cancel),
        )?;
    }
    let registered = register_in_place(project, tools, &rel, None)?;
    let want = fps.frame_to_ticks(frames);
    Ok(VideoClip {
        id: clip_id.into(),
        source: registered.info.id,
        source_in: Ticks(0),
        source_out: Ticks(want.0.min(registered.info.duration.0)),
    })
}

/// Appends `clip` to `track` unless a clip with that id is already on the timeline.
pub fn append_video(
    project: &mut Project,
    track: &str,
    clip: VideoClip,
) -> Result<bool, ProjectError> {
    if project.timeline().find_video_clip(&clip.id).is_some() {
        return Ok(false);
    }
    let index = project
        .timeline()
        .video_tracks
        .iter()
        .find(|t| t.id == track)
        .map_or(0, |t| t.clips.len());
    project.edit(Action::InsertClip {
        track_id: track.into(),
        index,
        clip,
    })?;
    Ok(true)
}

/// Places narration on `track` unless a clip with that id exists. `start` defaults to the start of
/// the linked clip, else the timeline end; with neither a link nor a start the narration follows
/// the last video clip.
pub fn place_narration(
    project: &mut Project,
    track: &str,
    info: &SourceInfo,
    clip_id: &str,
    start: Option<Ticks>,
    link: Option<&str>,
    duck_db: f64,
) -> Result<bool, ProjectError> {
    if project.timeline().find_audio_clip(clip_id).is_some() {
        return Ok(false);
    }
    let tl = project.timeline();
    let fps = tl.fps;
    let link = match (link, start) {
        (Some(l), _) => Some(l.to_string()),
        (None, Some(_)) => None,
        (None, None) => tl
            .video_starts()
            .into_iter()
            .max_by_key(|(_, at)| *at)
            .map(|(id, _)| id),
    };
    let start = match (start, link.as_deref()) {
        (Some(s), _) => s,
        (None, Some(l)) => {
            let at = tl
                .video_starts()
                .get(l)
                .copied()
                .ok_or_else(|| bad(format!("unknown clip to link: {l}")))?;
            fps.frame_to_ticks(at)
        }
        (None, None) => fps.frame_to_ticks(tl.total_frames()),
    };
    let under = if link.is_some() && duck_db > 0.0 {
        UnderAudio::Duck {
            amount: MilliDb::from_db(duck_db),
        }
    } else {
        UnderAudio::Keep
    };
    project.edit(Action::AddAudioClip {
        track_id: track.into(),
        clip: AudioClip {
            id: clip_id.into(),
            source: info.id.clone(),
            trim_in: Ticks(0),
            trim_out: info.duration,
            start,
            gain: MilliDb::ZERO,
            link,
            under,
        },
    })?;
    Ok(true)
}

/// Music bed on the music track, trimmed to the timeline. The bed's level is fixed: the render
/// plan has no duck windows for music layers.
fn place_music(
    project: &mut Project,
    track: &str,
    info: &SourceInfo,
    args: &PlaceArgs,
) -> Result<bool, ProjectError> {
    if project.timeline().find_audio_clip(&args.clip_id).is_some() {
        return Ok(false);
    }
    if !project
        .timeline()
        .audio_tracks
        .iter()
        .any(|t| t.id == track)
    {
        project.edit(Action::AddAudioTrack {
            track_id: track.into(),
            role: AudioRole::Music,
        })?;
    }
    let tl = project.timeline();
    let fps = tl.fps;
    let start = args
        .start_s
        .map(|s| fps.snap(secs_to_ticks(s)))
        .unwrap_or(Ticks(0));
    if start.0 < 0 {
        return Err(bad("start_s must not be negative"));
    }
    // Cover the rest of the timeline (or the whole bed when shorter).
    let total = fps.frame_to_ticks(tl.total_frames());
    let want = Ticks((total.0 - start.0).max(0));
    let trim_out = Ticks(
        info.duration
            .0
            .min(if want.0 > 0 { want.0 } else { info.duration.0 }),
    );
    if trim_out.0 <= 0 {
        return Err(bad("music bed: nothing to place"));
    }
    project.edit(Action::AddAudioClip {
        track_id: track.into(),
        clip: AudioClip {
            id: args.clip_id.clone(),
            source: info.id.clone(),
            trim_in: Ticks(0),
            trim_out,
            start,
            gain: MilliDb::from_db(-args.gain_db),
            link: None,
            under: UnderAudio::Keep,
        },
    })?;
    Ok(true)
}

/// Places one asset per `args`; returns the placed entries. Idempotent: deterministic clip ids
/// make a retry a no-op.
pub fn place(
    project: &mut Project,
    tools: &MediaTools,
    tracks: Tracks<'_>,
    asset: &Asset<'_>,
    args: &PlaceArgs,
    cancel: &Arc<AtomicBool>,
) -> Result<Vec<Value>, ProjectError> {
    let entry = |track: &str, added: bool| json!({"track": track, "clip": args.clip_id, "added": added, "mode": args.mode.as_str()});
    let placed = match args.mode {
        PlaceMode::Append => {
            if asset.voice {
                return Err(bad(format!(
                    "cannot append an audio-only asset to {}; use narration or music",
                    tracks.video
                )));
            }
            let clip = video_clip(project, tools, asset, args.still_s, &args.clip_id, cancel)?;
            entry(tracks.video, append_video(project, tracks.video, clip)?)
        }
        PlaceMode::Narration => {
            if !asset.voice && !register(project, tools, asset)?.has_audio {
                return Err(bad(format!(
                    "asset {} has no audio stream; cannot place as narration",
                    asset.media_rel
                )));
            }
            let info = register(project, tools, asset)?;
            let added = place_narration(
                project,
                tracks.narration,
                &info,
                &args.clip_id,
                args.start_s.map(secs_to_ticks),
                args.link_clip.as_deref(),
                args.duck_db,
            )?;
            entry(tracks.narration, added)
        }
        PlaceMode::Music => {
            let info = register(project, tools, asset)?;
            if !info.has_audio {
                return Err(bad(format!(
                    "asset {} has no audio stream; cannot place as a music bed",
                    asset.media_rel
                )));
            }
            entry(
                tracks.music,
                place_music(project, tracks.music, &info, args)?,
            )
        }
        PlaceMode::Broll => {
            if asset.voice {
                return Err(bad(
                    "cannot place an audio-only asset as B-roll; use narration or music",
                ));
            }
            place_broll(project, tools, tracks, asset, args, cancel)?
        }
    };
    Ok(vec![placed])
}

/// Programme audio that a covered range keeps: a window of the occurrence's source,
/// played from `out_start`, with the gain, mute and under-audio it had before.
#[derive(Debug, Clone)]
struct AudioPiece {
    out_start: Ticks,
    src_start: Ticks,
    src_end: Ticks,
    gain: MilliDb,
    muted: bool,
    under: UnderAudio,
}

/// One video occurrence touched by a covered range.
#[derive(Debug, Clone)]
struct BrollSpan {
    /// Position of the occurrence on the video track.
    index: usize,
    clip: VideoClip,
    /// Output frames of the whole occurrence.
    start: i64,
    end: i64,
    /// Output frames of the part under the covered range.
    cov_start: i64,
    cov_end: i64,
    /// Source window of the part under the covered range.
    src_in: Ticks,
    src_out: Ticks,
}

/// The occurrences of the track that overlap output frames `[start, end)`, with the source window
/// each covered part plays.
fn broll_spans(
    tl: &Timeline,
    track: &VideoTrack,
    placements: &[VideoPlacement],
    start: i64,
    end: i64,
) -> Result<Vec<BrollSpan>, ProjectError> {
    let fps = tl.fps;
    let mut spans = Vec::new();
    for (index, (clip, place)) in track.clips.iter().zip(placements).enumerate() {
        let a = place.start_frame;
        let b = a + place.frames;
        let c = a.max(start);
        let d = b.min(end);
        if c >= d {
            continue;
        }
        let src_in = Ticks(clip.source_in.0 + fps.frame_to_ticks(c - a).0);
        let src_out = if d == b {
            clip.source_out
        } else {
            Ticks(clip.source_out.0 - fps.frame_to_ticks(b - d).0)
        };
        if src_out.0 <= src_in.0 {
            return Err(bad(format!(
                "broll cannot split clip {} inside one frame",
                clip.id
            )));
        }
        spans.push(BrollSpan {
            index,
            clip: clip.clone(),
            start: a,
            end: b,
            cov_start: c,
            cov_end: d,
            src_in,
            src_out,
        });
    }
    Ok(spans)
}

/// Gain and mute corrections recorded for an audio-bearing clip id.
fn audio_correction(tl: &Timeline, id: &str) -> (MilliDb, bool) {
    tl.corrections
        .audio
        .get(id)
        .map_or((MilliDb::ZERO, false), |c| (c.gain, c.muted))
}

/// Carries a video clip's audio corrections over to the clip that replaces its right part, so the
/// programme keeps its gain and mute.
fn copy_video_correction(tl: &Timeline, from: &str, to: &str, actions: &mut Vec<Action>) {
    let (gain, muted) = audio_correction(tl, from);
    if gain != MilliDb::ZERO {
        actions.push(Action::SetGain {
            clip_id: to.into(),
            gain,
        });
    }
    if muted {
        actions.push(Action::SetMute {
            clip_id: to.into(),
            muted: true,
        });
    }
}

/// Splits a piece at every narration `under` edge that overlaps it, so each sub-piece carries one
/// total duck depth or a mute. The render plan attenuates a source layer by each overlapping
/// window; gain and mute on the replacement reproduce that exactly.
fn split_at_narration_under(tl: &Timeline, piece: AudioPiece) -> Vec<AudioPiece> {
    let span = piece.src_end.0 - piece.src_start.0;
    let (s, e) = (piece.out_start.0, piece.out_start.0 + span);
    // (window start, window end, Some(duck amount) | None for a mute)
    let mut windows: Vec<(i64, i64, Option<i64>)> = Vec::new();
    for track in tl
        .audio_tracks
        .iter()
        .filter(|t| t.role == AudioRole::Narration)
    {
        for clip in &track.clips {
            let duck = match clip.under {
                UnderAudio::Keep => continue,
                UnderAudio::Duck { amount } => Some(i64::from(amount.0)),
                UnderAudio::Mute => None,
            };
            let (ws, we) = (clip.start.0, clip.end().0);
            if ws < e && s < we {
                windows.push((ws, we, duck));
            }
        }
    }
    if windows.is_empty() {
        return vec![piece];
    }
    let mut cuts: BTreeSet<i64> = BTreeSet::from([s, e]);
    for &(ws, we, _) in &windows {
        for p in [ws, we] {
            if p > s && p < e {
                cuts.insert(p);
            }
        }
    }
    let cuts: Vec<i64> = cuts.into_iter().collect();
    cuts.windows(2)
        .map(|pair| {
            let (p, q) = (pair[0], pair[1]);
            let mut duck = 0i64;
            let mut mute = false;
            for &(ws, we, amount) in &windows {
                if ws <= p && q <= we {
                    match amount {
                        Some(a) => duck += a,
                        None => mute = true,
                    }
                }
            }
            let gain = (i64::from(piece.gain.0) - duck)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            AudioPiece {
                out_start: Ticks(p),
                src_start: Ticks(piece.src_start.0 + (p - s)),
                src_end: Ticks(piece.src_start.0 + (q - s)),
                gain: MilliDb(gain),
                muted: piece.muted || mute,
                under: piece.under,
            }
        })
        .collect()
}

/// Where a piece plays from: its camera window, or the attached microphone at the same alignment
/// the render plan uses. `None` when the microphone has no audio there.
fn piece_source(
    tl: &Timeline,
    camera: &SourceId,
    piece: &AudioPiece,
) -> Result<Option<(SourceId, Ticks, Ticks, Ticks)>, ProjectError> {
    let Some(att) = tl.mic_attachment(camera) else {
        return Ok(Some((
            camera.clone(),
            piece.src_start,
            piece.src_end,
            piece.out_start,
        )));
    };
    let mic_len = tl
        .source(&att.microphone)
        .map(|s| s.duration.0)
        .ok_or_else(|| {
            bad(format!(
                "mic attachment names missing source {}",
                att.microphone
            ))
        })?;
    let overflow = || bad("microphone offset exceeds timestamp range");
    let wanted_start = piece
        .src_start
        .0
        .checked_add(att.offset.0)
        .ok_or_else(overflow)?;
    let wanted_end = piece
        .src_end
        .0
        .checked_add(att.offset.0)
        .ok_or_else(overflow)?;
    let lo = wanted_start.max(0);
    let hi = wanted_end.min(mic_len);
    if hi <= lo {
        return Ok(None);
    }
    let head = lo - wanted_start;
    Ok(Some((
        att.microphone.clone(),
        Ticks(lo),
        Ticks(hi),
        Ticks(piece.out_start.0 + head),
    )))
}

/// Splices B-roll over an output range of the video track without changing programme timing or
/// programme audio.
///
/// 1. The covered range is the requested range, capped at the track end and at the asset's own
///    length. An asset shorter than the range covers only its length; the rest of the range keeps
///    its picture.
/// 2. Each occurrence the covered range touches keeps its outside parts. The first occurrence's
///    head keeps its id (so narration linked to it stays linked), the last occurrence's tail
///    becomes `{base}-rest`, and occurrences inside the range are removed. The B-roll takes the
///    covered slot, so later clips keep their start frames.
/// 3. The programme audio under the covered range is re-created as explicit narration-track clips,
///    per occurrence: camera audio, or the attached microphone at the render plan's alignment.
///    Narration ducks and mutes become gain and mute. Linked camera audio is trimmed or re-linked
///    rather than unlinked, so camera audio never plays unmapped beside an attached microphone.
/// 4. Captions come from the transcripts, never from placed clips. A covered occurrence's words
///    are read back through the microphone clips that carry its programme audio
///    (`engine::mic_covered_ranges`), so no caption carrier is placed.
/// 5. The B-roll's own audio is muted by correction.
///
/// Everything is one batch, so one undo reverts the placement. Clip ids derive from the B-roll id,
/// so a retry finds the placed clip and changes nothing.
fn place_broll(
    project: &mut Project,
    tools: &MediaTools,
    tracks: Tracks<'_>,
    asset: &Asset<'_>,
    args: &PlaceArgs,
    cancel: &Arc<AtomicBool>,
) -> Result<Value, ProjectError> {
    let start_s = args
        .start_s
        .ok_or_else(|| bad("broll placement needs start_s"))?;
    if !(start_s >= 0.0 && start_s.is_finite()) {
        return Err(bad("start_s must be >= 0"));
    }
    let base = args.clip_id.clone();
    // A still probes without a duration and registers only its derived clip.
    let info = if asset.still {
        None
    } else {
        let i = register(project, tools, asset)?;
        if i.video.is_none() {
            return Err(bad(format!(
                "asset {} has no video stream; cannot place as B-roll",
                asset.media_rel
            )));
        }
        Some(i)
    };
    // Idempotent: a placed B-roll clip means this request already ran.
    if project.timeline().find_video_clip(&base).is_some() {
        return Ok(json!({"track": tracks.video, "clip": base, "added": false, "mode": "broll"}));
    }
    let fps = project.timeline().fps;
    let asset_ticks = info
        .as_ref()
        .map_or_else(|| secs_to_ticks(args.still_s), |i| i.duration);
    let asset_frames = fps.ticks_to_frame(asset_ticks).max(1);
    let start_frame = fps.ticks_to_frame(secs_to_ticks(start_s));
    let (track_index, placements) = {
        let tl = project.timeline();
        let index = tl
            .video_tracks
            .iter()
            .position(|t| t.id == tracks.video)
            .ok_or_else(|| bad(format!("timeline has no {} track", tracks.video)))?;
        (index, tl.placements(&tl.video_tracks[index]))
    };
    let track_end = placements.last().map_or(0, |p| p.start_frame + p.frames);
    if start_frame >= track_end {
        return Err(bad(format!(
            "broll start {start_s}s is past the end of {}",
            tracks.video
        )));
    }
    let requested_end = match args.end_s {
        Some(e) => fps.ticks_to_frame(secs_to_ticks(e)),
        None => start_frame + asset_frames,
    };
    if requested_end <= start_frame {
        return Err(bad("broll range end must be after its start"));
    }
    let range_end = requested_end.min(track_end);
    let want = (range_end - start_frame).min(asset_frames);
    let broll = match &info {
        Some(i) => VideoClip {
            id: base.clone(),
            source: i.id.clone(),
            source_in: Ticks::ZERO,
            source_out: Ticks(fps.frame_to_ticks(want).0.min(asset_ticks.0)),
        },
        None => asset_still_clip(project, tools, asset, want, &base, cancel)?,
    };
    let covered_frames = project.timeline().clip_frames(&broll);
    if covered_frames < 1 {
        return Err(bad(format!(
            "broll asset {} has no length to cover",
            asset.media_rel
        )));
    }
    let covered_end = start_frame + covered_frames;

    // Planning reads the timeline only; the batch below is applied at the end.
    let tl = project.timeline();
    let spans = broll_spans(
        tl,
        &tl.video_tracks[track_index],
        &placements,
        start_frame,
        covered_end,
    )?;
    let (Some(first), Some(last)) = (spans.first(), spans.last()) else {
        return Err(bad(format!(
            "broll range covers no clip on {}",
            tracks.video
        )));
    };
    if !tl.audio_tracks.iter().any(|t| t.id == tracks.narration) {
        return Err(bad(format!(
            "timeline has no {} narration track for B-roll audio",
            tracks.narration
        )));
    }
    let broll_audio = info.as_ref().is_some_and(|i| i.has_audio);
    let microphone = spans
        .iter()
        .find_map(|s| tl.mic_attachment(&s.clip.source))
        .map(|a| a.microphone.to_string());
    let rest_id = format!("{base}-rest");
    let last_right = last.cov_end < last.end;
    let first_index = first.index;
    let b_index = first_index + usize::from(first.cov_start > first.start);
    let mut actions: Vec<Action> = Vec::new();

    // 1. Picture: the first head is trimmed in place; every other touched occurrence is removed;
    //    the B-roll and the last tail fill the covered slot.
    for span in &spans {
        if span.index == first_index && span.cov_start > span.start {
            actions.push(Action::TrimClip {
                clip_id: span.clip.id.clone(),
                source_in: span.clip.source_in,
                source_out: span.src_in,
            });
        } else {
            actions.push(Action::RemoveClip {
                clip_id: span.clip.id.clone(),
            });
        }
    }
    actions.push(Action::InsertClip {
        track_id: tracks.video.into(),
        index: b_index,
        clip: broll.clone(),
    });
    if last_right {
        actions.push(Action::InsertClip {
            track_id: tracks.video.into(),
            index: b_index + 1,
            clip: VideoClip {
                id: rest_id.clone(),
                source: last.clip.source.clone(),
                source_in: last.src_out,
                source_out: last.clip.source_out,
            },
        });
        copy_video_correction(tl, &last.clip.id, &rest_id, &mut actions);
    }
    if broll_audio {
        actions.push(Action::SetMute {
            clip_id: base.clone(),
            muted: true,
        });
    }

    // 2. Programme audio and captions, occurrence by occurrence.
    let mut seq = 0usize;
    let mut carriers = 0usize;
    let mut linked_audio = 0usize;
    for span in &spans {
        let clip = &span.clip;
        let cov_out = fps.frame_to_ticks(span.cov_start);
        let has_audio = tl.source(&clip.source).is_some_and(|s| s.has_audio);
        let linked: Vec<&AudioClip> = tl
            .audio_tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .filter(|a| a.link.as_deref() == Some(clip.id.as_str()) && a.source == clip.source)
            .collect();
        if linked.len() > 1 {
            return Err(bad(format!(
                "clip {} has {} linked camera audio clips; B-roll placement supports one",
                clip.id,
                linked.len()
            )));
        }
        let mut pieces: Vec<AudioPiece> = Vec::new();
        if let Some(l) = linked.first() {
            linked_audio += 1;
            if l.start != fps.frame_to_ticks(span.start)
                || l.trim_in != clip.source_in
                || l.trim_out != clip.source_out
            {
                return Err(bad(format!(
                    "linked camera audio {} is not aligned with picture {}; \
                     B-roll would change its programme audio",
                    l.id, clip.id
                )));
            }
            let muted = audio_correction(tl, &l.id).1;
            if span.cov_start > span.start {
                actions.push(Action::TrimAudioClip {
                    clip_id: l.id.clone(),
                    trim_in: l.trim_in,
                    trim_out: span.src_in,
                });
            } else {
                actions.push(Action::RemoveAudioClip {
                    clip_id: l.id.clone(),
                });
            }
            if span.cov_end < span.end {
                let rest_audio = format!("{base}-urest");
                actions.push(Action::AddAudioClip {
                    track_id: tracks.narration.into(),
                    clip: AudioClip {
                        id: rest_audio.clone(),
                        source: clip.source.clone(),
                        trim_in: span.src_out,
                        trim_out: l.trim_out,
                        start: fps.frame_to_ticks(span.cov_end),
                        gain: l.gain,
                        link: Some(rest_id.clone()),
                        under: l.under,
                    },
                });
                if muted {
                    actions.push(Action::SetMute {
                        clip_id: rest_audio,
                        muted: true,
                    });
                }
            }
            pieces.push(AudioPiece {
                out_start: cov_out,
                src_start: span.src_in,
                src_end: span.src_out,
                gain: l.gain,
                muted,
                under: l.under,
            });
        } else if has_audio {
            let (gain, muted) = audio_correction(tl, &clip.id);
            pieces = split_at_narration_under(
                tl,
                AudioPiece {
                    out_start: cov_out,
                    src_start: span.src_in,
                    src_end: span.src_out,
                    gain,
                    muted,
                    under: UnderAudio::Keep,
                },
            );
        }
        for piece in pieces {
            let id = format!("{base}-au{seq}");
            seq += 1;
            let Some((source, trim_in, trim_out, start)) = piece_source(tl, &clip.source, &piece)?
            else {
                continue;
            };
            actions.push(Action::AddAudioClip {
                track_id: tracks.narration.into(),
                clip: AudioClip {
                    id: id.clone(),
                    source,
                    trim_in,
                    trim_out,
                    start,
                    gain: piece.gain,
                    link: None,
                    under: piece.under,
                },
            });
            if piece.muted {
                actions.push(Action::SetMute {
                    clip_id: id,
                    muted: true,
                });
            }
            carriers += 1;
        }
    }
    project.edit(Action::Batch { actions })?;
    Ok(json!({
        "track": tracks.video, "clip": base, "added": true, "mode": "broll",
        "covered": {
            "start_frame": start_frame,
            "end_frame": covered_end,
            "frames": covered_frames,
            "start_s": start_frame as f64 * f64::from(fps.den) / f64::from(fps.num),
            "end_s": covered_end as f64 * f64::from(fps.den) / f64::from(fps.num),
        },
        "shortened_to_asset": covered_frames < range_end - start_frame,
        "audio": {
            "broll_muted": broll_audio,
            "microphone": microphone,
            "carriers": carriers,
            "linked_camera_audio": linked_audio,
        },
    }))
}

/// A silent stretch of the programme on the video track, in output frames, with the id its cover
/// clip takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SilenceWindow {
    pub clip_id: String,
    pub start_frame: i64,
    pub end_frame: i64,
}

/// The silences of the video track's own sources, mapped to output frames in play order. `detect`
/// reports a verified source file's silences as `(start_ms, end_ms)` given its duration in
/// milliseconds; it runs once per source. Windows already covered keep their id, so covering twice
/// adds nothing. `None` when `cancel` was set.
pub fn silence_windows<E: From<ProjectError>>(
    project: &Project,
    video_track: &str,
    cancel: &AtomicBool,
    mut detect: impl FnMut(&Path, i64) -> Result<Vec<(i64, i64)>, E>,
) -> Result<Option<Vec<SilenceWindow>>, E> {
    let tl = project.timeline();
    let fps = tl.fps;
    let track = tl
        .video_tracks
        .iter()
        .find(|t| t.id == video_track)
        .ok_or_else(|| bad(format!("timeline has no {video_track} track")))?;
    let mut detected: BTreeMap<String, Vec<(i64, i64)>> = BTreeMap::new();
    let mut windows: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for (clip, placement) in track.clips.iter().zip(tl.placements(track)) {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        // A remaining programme tail retains the original occurrence's identity.
        let generated = clip
            .id
            .strip_prefix("silence-")
            .and_then(|id| id.split_once('-'))
            .filter(|(origin, key)| {
                let key = key.strip_suffix("-rest").unwrap_or(key);
                origin.len() == 16
                    && origin.bytes().all(|b| b.is_ascii_hexdigit())
                    && key.len() == 24
                    && key.bytes().all(|b| b.is_ascii_hexdigit())
            });
        let origin = if let Some((origin, key)) = generated {
            if !key.ends_with("-rest") {
                continue;
            }
            origin.to_string()
        } else {
            short_hash(&[&clip.id], 16)
        };
        let info = tl
            .source(&clip.source)
            .ok_or_else(|| bad(format!("missing source {}", clip.source)))?;
        if !info.has_audio {
            continue;
        }
        let source = clip.source.to_string();
        if !detected.contains_key(&source) {
            let record = project
                .source_record(&clip.source)
                .ok_or_else(|| bad(format!("unregistered source {source}")))?;
            let path = verify_record(project, record)?;
            let silences = detect(&path, info.duration.to_units(1000))?;
            detected.insert(source.clone(), silences);
        }
        let offset = placement.start_frame - fps.ticks_to_frame(clip.source_in);
        for &(start_ms, end_ms) in &detected[&source] {
            let source_start = Ticks::from_millis(start_ms).0.max(clip.source_in.0);
            let source_end = Ticks::from_millis(end_ms).0.min(clip.source_out.0);
            if source_end <= source_start {
                continue;
            }
            let start =
                (offset + fps.ticks_to_frame(Ticks(source_start))).max(placement.start_frame);
            let end = (offset + fps.ticks_to_frame(Ticks(source_end)))
                .min(placement.start_frame + placement.frames);
            if end <= start {
                continue;
            }
            // Full source windows retain identity after a short asset splits a clip.
            let id = format!(
                "silence-{origin}-{}",
                short_hash(
                    &[
                        &source,
                        &offset.to_string(),
                        &start_ms.to_string(),
                        &end_ms.to_string(),
                    ],
                    24
                )
            );
            windows
                .entry(id)
                .and_modify(|range| {
                    range.0 = range.0.min(start);
                    range.1 = range.1.max(end);
                })
                .or_insert((start, end));
        }
    }
    let mut windows: Vec<SilenceWindow> = windows
        .into_iter()
        .map(|(clip_id, (start_frame, end_frame))| SilenceWindow {
            clip_id,
            start_frame,
            end_frame,
        })
        .collect();
    windows.sort_by_key(|w| (w.start_frame, w.end_frame));
    Ok(Some(windows))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Both values come from the project's journal file.
    #[test]
    fn a_still_reads_and_writes_only_under_media() {
        let hash = "0123456789abcdef".repeat(4);
        assert_eq!(
            still_name(&hash, 3).unwrap(),
            "still-0123456789abcdef-3f.mp4"
        );
        assert!(still_name("../../../../outside", 3).is_err());
        assert!(still_name(&"\u{e9}".repeat(32), 3).is_err());
        assert!(require_media_rel("media/a.png").is_ok());
        for rel in [
            "/etc/a.png",
            "C:/a.png",
            "media/../../a.png",
            "media\\a.png",
        ] {
            assert!(require_media_rel(rel).is_err(), "{rel}");
        }
    }

    #[test]
    fn a_source_a_hair_short_is_clamped_only_at_the_exact_rate() {
        let fps = Fps::new(30, 1).unwrap();
        let end = fps.frame_to_ticks(30);
        let short = Ticks(end.0 - 1);
        assert_eq!(bounded_source_end(end, end, None, fps), Some(end));
        assert_eq!(
            bounded_source_end(end, short, Some((60, 2)), fps),
            Some(short)
        );
        assert_eq!(bounded_source_end(end, short, Some((25, 1)), fps), None);
        assert_eq!(
            bounded_source_end(end, fps.frame_to_ticks(29), Some((30, 1)), fps),
            None
        );
    }
}
