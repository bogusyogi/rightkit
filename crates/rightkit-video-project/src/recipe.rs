//! Edit-recipe methods: `recipe.run` orchestrates one unattended pass — transcribe speech sources
//! → autoedit analyze+apply → reframe check for vertical delivery → render each requested format.
//! Every stage emits a `recipe.stage` event `{stage, state: running|done|failed|skipped,
//! fraction?, error?}` so a run panel can mirror it. The run is cancellable through
//! `recipe.cancel` (the stage job `<job>-stage` and the run job) and resumable: a state file under
//! `analysis/` records finished stages keyed by the recipe signature, so a retry skips work whose
//! outputs are current.
//!
//! The engine methods a run calls, and the services this crate cannot reach, are the host's
//! ([`RecipeHost`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rightkit_captions::StyleCatalog;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::channel_recipe::{self, ProjectRecipe, CUT_PRESETS, FINISHING_KEYS};
use crate::engine::{
    analysis_dir, bad, find_source, read_json, renders_list, settings_object, transcript_exists,
    transcript_path, write_json,
};
use crate::render::{format_aspect, format_preset};
use crate::{Access, Project, ProjectError};

/// The application's configured values for what neither the call, the project's recipe nor its
/// settings name.
#[derive(Debug, Clone, Copy)]
pub struct RecipeDefaults {
    /// Cut preset id.
    pub style: &'static str,
    /// Delivery format.
    pub format: &'static str,
    /// Music bed level under the mix in dB, 0 or less.
    pub music_level_db: f64,
    /// Longest opening or end card a recipe may ask for.
    pub max_card_ms: u64,
    /// Card colour as `#RRGGBB`.
    pub card_colour: &'static str,
}

/// The caption decision a render of the project makes, with the host's defaults applied.
pub struct RecipeFinishing {
    pub burn_captions: bool,
    pub caption_style: Option<String>,
}

/// A music bed the host found in its asset library.
pub struct MusicBed<A> {
    pub asset_id: String,
    pub blake3: String,
    /// What the host needs to place it.
    pub asset: A,
}

/// Integrations which use the engine's existing methods, settings, framing and asset services.
pub trait RecipeHost {
    type ActivityGuard;
    type MusicAsset;

    fn defaults(&self) -> RecipeDefaults;
    /// Runs one engine method: `models.status`, `transcribe`, `autoedit.analyze`,
    /// `autoedit.apply`, `reframe.analyze_missing` or `render`.
    fn call(
        &self,
        method: &str,
        params: &Value,
        progress: &mut dyn FnMut(&Value),
    ) -> Result<Value, ProjectError>;
    fn register_job(
        &self,
        job: &str,
    ) -> Result<(Self::ActivityGuard, Arc<AtomicBool>), ProjectError>;
    /// The app-wide caption style library.
    fn library_styles(&self) -> Result<StyleCatalog, ProjectError>;
    fn finishing(&self, dir: &Path) -> Result<RecipeFinishing, ProjectError>;
    /// True when the saved policy approves framing without a person.
    fn automatic_framing(&self, dir: &Path) -> Result<bool, ProjectError>;
    /// The automatic-policy plan for one source and aspect, analysed and approved as needed.
    fn delivery_reframe_plan(
        &self,
        dir: &Path,
        source: &str,
        aspect: &str,
        progress: &mut dyn FnMut(&Value),
    ) -> Result<(), ProjectError>;
    /// Whether the stored plan is approved; `None` when there is no plan yet.
    fn reframe_approval(
        &self,
        dir: &Path,
        source: &str,
        aspect: &str,
    ) -> Result<Option<bool>, ProjectError>;
    /// Looks `selection` (an asset id or source BLAKE3) up and checks it can be placed.
    fn music_bed(
        &self,
        dir: &Path,
        selection: &str,
    ) -> Result<MusicBed<Self::MusicAsset>, ProjectError>;
    /// Places the asset on the music track as `clip_id`, `gain_db` below unity.
    fn place_music(
        &self,
        project: &mut Project,
        asset: &Self::MusicAsset,
        clip_id: &str,
        gain_db: f64,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Value, ProjectError>;
}

#[derive(Deserialize)]
struct RunParams {
    /// Cut style (default: recipe → `cut_preset` setting → host default).
    style: Option<String>,
    /// Output formats (default: recipe → host default).
    formats: Option<Vec<String>>,
    /// Restrict to these source ids (default: recipe → all).
    sources: Option<Vec<String>>,
    // There is deliberately no `captions` param: the render reads whether to burn captions from
    // the saved settings, so a per-call value could only make the stage display disagree with the
    // delivered picture. An old caller that still sends `captions` has it ignored.
    /// Music bed: library asset id (or source blake3). Default: recipe `finish.music`.
    music: Option<String>,
    /// Music bed level under the mix in dB. Default: recipe `finish.music_level`.
    music_level: Option<f64>,
    /// Job id for `recipe.cancel`; defaults to `recipe-<pid>`.
    job: Option<String>,
    /// Render the timeline as it is: the recipe neither cuts, places music nor sets cards.
    #[serde(default)]
    keep_timeline: bool,
    /// Where a cut goes on a timeline that already holds clips. Default: where the last one went,
    /// else after them.
    #[serde(default)]
    place: Option<Place>,
    /// Replace clips of an earlier cut or bed even though they were edited.
    #[serde(default)]
    replace_edited: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Place {
    /// After the last clip.
    #[default]
    End,
    /// Before the first clip.
    Front,
}

impl Place {
    /// The place a recorded cut went to.
    fn stored(record: &Value) -> Option<Place> {
        match record["place"].as_str()? {
            "front" => Some(Place::Front),
            _ => Some(Place::End),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Place::End => "end",
            Place::Front => "front",
        }
    }
}

#[derive(Default)]
struct RunState {
    signature: Value,
    done: Map<String, Value>,
}

/// Recipe-owned music-bed clip prefix; a run replaces earlier recipe beds.
const MUSIC_PREFIX: &str = "recipe-music-";

/// The recipe's opening and end cards as timeline cards, in frames of the project's fps. Ids are
/// fixed (`recipe-opening`, `recipe-end-card`) so a rerun replaces them.
fn recipe_cards(
    recipe: &ProjectRecipe,
    fps: rightkit_timeline::Fps,
    default_colour: &str,
) -> Result<Vec<rightkit_timeline::CardClip>, ProjectError> {
    let mut cards = Vec::new();
    for (key, slot, card) in [
        (
            "opening",
            rightkit_timeline::CardSlot::Opening,
            &recipe.opening,
        ),
        (
            "end_card",
            rightkit_timeline::CardSlot::Ending,
            &recipe.end_card,
        ),
    ] {
        let Some(card) = card else { continue };
        let frames = fps.ticks_to_frame(rightkit_timeline::Ticks::from_millis(
            card.duration_ms as i64,
        ));
        if frames < 1 {
            return Err(bad(format!(
                "recipe.{key}.duration_ms is shorter than one frame"
            )));
        }
        cards.push(rightkit_timeline::CardClip {
            id: format!("recipe-{}", key.replace('_', "-")),
            slot,
            colour: card.colour.clone().unwrap_or_else(|| default_colour.into()),
            title: Some(card.text.trim().to_string()),
            frames,
            audio: match card.audio.as_deref() {
                Some("bed") => rightkit_timeline::CardAudio::Bed,
                _ => rightkit_timeline::CardAudio::Silence,
            },
        });
    }
    Ok(cards)
}

/// The language a stored transcript names, if the file exists and records one.
fn transcript_language(dir: &Path, source_id: &str) -> Option<String> {
    read_json::<Value>(&transcript_path(dir, source_id))
        .ok()?
        .get("language")?
        .as_str()
        .map(String::from)
}

/// A colour or audio preset setting applies unless it was set to something that is not a name.
fn preset_on(settings: &Map<String, Value>, key: &str) -> bool {
    settings
        .get(key)
        .is_none_or(|v| v.as_str().is_some_and(|v| !v.is_empty()))
}

fn state_path(dir: &Path) -> PathBuf {
    analysis_dir(dir).join("recipe-state.json")
}

fn load_state(dir: &Path) -> RunState {
    let v = read_json::<Value>(&state_path(dir)).unwrap_or_else(|_| json!({}));
    RunState {
        signature: v["signature"].clone(),
        done: v["done"].as_object().cloned().unwrap_or_default(),
    }
}

/// Stages that edit the timeline. Their record holds only while that edit is still there.
const TIMELINE_STAGES: [&str; 3] = ["cut", "music", "cards"];

/// The recorded stages whose edit is no longer on the timeline.
fn missing_stages(project: &Project, done: &Map<String, Value>) -> Vec<&'static str> {
    TIMELINE_STAGES
        .into_iter()
        .filter(|stage| {
            let Some(record) = done.get(*stage) else {
                return false;
            };
            // A stale bed record only says what the recipe made; this run sets the bed again.
            if *stage == "music" && record["stale"] == true {
                return false;
            }
            match record.get("cards") {
                Some(cards) => json!(project.timeline().cards) != *cards,
                None => !still_applied(project, record) || all_removed(project, record),
            }
        })
        .collect()
}

/// Moves the clips `ids`, in that order, after the last clip of their track. Linked audio follows.
fn move_to_end(dir: &Path, ids: &[String]) -> Result<(), ProjectError> {
    let mut project = Project::open(dir, Access::Write)?;
    for clip_id in ids {
        let Some((track, _)) = project.timeline().find_video_clip(clip_id) else {
            continue;
        };
        let to_index = project.timeline().video_tracks[track].clips.len() - 1;
        let clip_id = clip_id.clone();
        project
            .edit(rightkit_timeline::Action::MoveClip { clip_id, to_index })
            .map_err(|e| bad(format!("cut: {e}")))?;
    }
    Ok(())
}

/// Clip ids on the video tracks, then on the audio tracks.
fn clip_ids(project: &Project) -> (Vec<String>, Vec<String>) {
    let timeline = project.timeline();
    let video = timeline.video_tracks.iter().flat_map(|t| &t.clips);
    let audio = timeline.audio_tracks.iter().flat_map(|t| &t.clips);
    (
        video.map(|c| c.id.clone()).collect(),
        audio.map(|c| c.id.clone()).collect(),
    )
}

/// The clips a recorded cut put on the video (`"video"`) or audio (`"audio"`) tracks.
fn recorded(record: &Value, key: &str) -> Vec<String> {
    let ids = record[key].as_array().into_iter().flatten();
    ids.filter_map(|id| id.as_str().map(String::from)).collect()
}

/// The clips a recorded cut created.
fn owned_ids(record: &Value) -> Vec<String> {
    let mut ids = recorded(record, "video");
    ids.extend(recorded(record, "audio"));
    ids
}

/// The recipe's music beds on the timeline, by their id prefix.
fn beds(project: &Project) -> Vec<String> {
    let audio = clip_ids(project).1.into_iter();
    audio.filter(|id| id.starts_with(MUSIC_PREFIX)).collect()
}

/// What a clip is on the timeline: track, source window and effects. `None` when it is gone.
fn clip_state(project: &Project, id: &str) -> Option<Value> {
    let timeline = project.timeline();
    let sound = timeline.corrections.audio.get(id);
    if let Some((t, i)) = timeline.find_video_clip(id) {
        let track = &timeline.video_tracks[t];
        let visuals = timeline.corrections.visuals.get(id);
        return Some(
            json!({"track": track.id, "clip": track.clips[i], "audio": sound, "visuals": visuals}),
        );
    }
    let (t, i) = timeline.find_audio_clip(id)?;
    let track = &timeline.audio_tracks[t];
    let mut clip = track.clips[i].clone();
    // Linked audio moves with its picture, so its start is counted from there.
    let linked = clip.link.as_ref();
    if let Some(frame) = linked.and_then(|video| timeline.video_starts().get(video).copied()) {
        clip.start = rightkit_timeline::Ticks(clip.start.0 - timeline.fps.frame_to_ticks(frame).0);
    }
    Some(json!({"track": track.id, "clip": clip, "audio": sound}))
}

/// The state of the clips `ids`, to record right after the recipe made them.
fn snapshot(project: &Project, ids: &[String]) -> Value {
    let states = ids
        .iter()
        .filter_map(|id| Some((id.clone(), clip_state(project, id)?)));
    Value::Object(states.collect())
}

/// The clips of others between the first and last clip of a recorded cut, with each one's frames
/// from that first clip.
fn between(project: &Project, record: &Value) -> Vec<(String, i64)> {
    let own = recorded(record, "video");
    let starts = project.timeline().video_starts();
    let mut held = Vec::new();
    for track in &project.timeline().video_tracks {
        let first = track.clips.iter().position(|c| own.contains(&c.id));
        let last = track.clips.iter().rposition(|c| own.contains(&c.id));
        let (Some(first), Some(last)) = (first, last) else {
            continue;
        };
        let from = starts.get(&track.clips[first].id).copied().unwrap_or(0);
        let others = track.clips[first..=last]
            .iter()
            .filter(|c| !own.contains(&c.id));
        held.extend(others.filter_map(|c| Some((c.id.clone(), starts.get(&c.id)? - from))));
    }
    held
}

/// Puts each held clip as long after the new cut's first clip as it was after the old one's, at the
/// first clip boundary from that time on. Linked audio follows.
fn keep_places(dir: &Path, cut: &[String], held: &[(String, i64)]) -> Result<(), ProjectError> {
    for (id, offset) in held {
        // Last first, so the others are counted without it.
        move_to_end(dir, std::slice::from_ref(id))?;
        let mut project = Project::open(dir, Access::Write)?;
        let timeline = project.timeline();
        let Some((track, _)) = timeline.find_video_clip(id) else {
            continue;
        };
        let starts = timeline.video_starts();
        let clips = &timeline.video_tracks[track].clips;
        let new = clips.iter().filter(|c| cut.contains(&c.id));
        let Some(from) = new.filter_map(|c| starts.get(&c.id)).next() else {
            continue;
        };
        let at = from + offset;
        let others = clips.iter().filter(|c| c.id != *id);
        let to_index = others
            .filter(|c| starts.get(&c.id).is_some_and(|start| *start < at))
            .count();
        let clip_id = id.clone();
        project
            .edit(rightkit_timeline::Action::MoveClip { clip_id, to_index })
            .map_err(|e| bad(format!("cut: {e}")))?;
    }
    Ok(())
}

/// The clips of `ids` that are not as `record` says the recipe created them, and the clips of others
/// inside the cut it records. A clip the record says
/// nothing about counts as changed. A trim or a split changes the clip that keeps the id. Among
/// themselves the cut's clips stay in the order it made them; clips of others before or after them
/// do not count.
fn edited(project: &Project, record: Option<&Value>, ids: &[String]) -> Vec<String> {
    let order = record.map(|r| recorded(r, "video")).unwrap_or_default();
    let tracks = project.timeline().video_tracks.iter();
    let now: Vec<&String> = tracks
        .flat_map(|t| &t.clips)
        .map(|c| &c.id)
        .filter(|id| order.contains(id))
        .collect();
    let was = order.iter().filter(|id| now.contains(id));
    let moved: Vec<String> = now
        .iter()
        .zip(was)
        .filter(|pair| *pair.0 != pair.1)
        .map(|pair| pair.0.to_string())
        .collect();
    let inside = record.into_iter().flat_map(|r| between(project, r));
    ids.iter()
        .filter_map(|id| {
            let made = record.map(|r| &r["owned"][id.as_str()]);
            match clip_state(project, id) {
                None => Some(format!("{id} (removed)")),
                Some(now) if made != Some(&now) => Some(format!("{id} (changed)")),
                Some(_) if moved.contains(id) => Some(format!("{id} (moved)")),
                Some(_) => None,
            }
        })
        .chain(inside.map(|(id, _)| format!("{id} (between the cut's clips)")))
        .collect()
}

fn stopped_edited(named: &[String]) -> ProjectError {
    bad(format!(
        "recipe.run stopped: not as the recipe created them: {}. Nothing on the timeline was changed. Run with replace_edited: true to replace them anyway, or keep_timeline: true to render the timeline as it is.",
        named.join(", ")
    ))
}

/// Takes off the clips an earlier cut created, and the recipe's music bed when this run places none,
/// as one revision. Refuses when one of them was edited, unless `replace_edited`. Returns the cursor
/// before it and the head after it.
fn remove_added(
    dir: &Path,
    record: &Value,
    music: Option<&Value>,
    drop_bed: bool,
    replace_edited: bool,
) -> Result<(usize, String), ProjectError> {
    let mut project = Project::open(dir, Access::Write)?;
    let own = owned_ids(record);
    let bed = if drop_bed { beds(&project) } else { Vec::new() };
    if !replace_edited {
        let mut named = edited(&project, Some(record), &own);
        named.extend(edited(&project, music, &bed));
        if !named.is_empty() {
            return Err(stopped_edited(&named));
        }
    }
    let (video, audio) = (recorded(record, "video"), recorded(record, "audio"));
    let (on_video, on_audio) = clip_ids(&project);
    // Audio first: removing a video clip unlinks its audio and leaves it on the timeline.
    let mut actions: Vec<_> = on_audio
        .into_iter()
        .filter(|id| audio.contains(id) || bed.contains(id))
        .map(|clip_id| rightkit_timeline::Action::RemoveAudioClip { clip_id })
        .collect();
    let gone = on_video.into_iter().filter(|id| video.contains(id));
    actions.extend(gone.map(|clip_id| rightkit_timeline::Action::RemoveClip { clip_id }));
    let start = project.cursor();
    if !actions.is_empty() {
        project
            .edit(rightkit_timeline::Action::Batch { actions })
            .map_err(|e| bad(format!("cut: {e}")))?;
    }
    Ok((start, project.store.head_hash()))
}

/// Whether every clip the recorded step created has been taken off the timeline.
fn all_removed(project: &Project, record: &Value) -> bool {
    let (on_video, on_audio) = clip_ids(project);
    let (video, audio) = (recorded(record, "video"), recorded(record, "audio"));
    let (created, on) = if video.is_empty() {
        (audio, on_audio)
    } else {
        (video, on_video)
    };
    !created.is_empty() && created.iter().all(|id| !on.contains(id))
}

/// Whether the timeline still holds what a stage recorded: its revision is applied, not undone,
/// and not replaced by other edits. A record without a `head` (written earlier) is judged by the
/// cursor alone.
fn still_applied(project: &Project, record: &Value) -> bool {
    let Some(cursor) = record["cursor"].as_u64().map(|c| c as usize) else {
        return true;
    };
    if project.cursor() < cursor {
        return false;
    }
    match (record["head"].as_str(), cursor.checked_sub(1)) {
        (Some(head), Some(last)) => project
            .store
            .revisions()
            .get(last)
            .is_some_and(|r| r.result_blake3 == head),
        _ => true,
    }
}

fn save_state(
    dir: &Path,
    signature: &Value,
    done: &Map<String, Value>,
) -> Result<(), ProjectError> {
    write_json(
        &state_path(dir),
        &json!({
            "signature": signature,
            "done": done,
            "finished_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        }),
    )
}

fn emit_stage(
    progress: &mut dyn FnMut(&Value),
    stage: &str,
    state: &str,
    fraction: Option<f64>,
    error: Option<String>,
) {
    let mut ev = Map::new();
    ev.insert("event".into(), json!("recipe.stage"));
    ev.insert("stage".into(), json!(stage));
    ev.insert("state".into(), json!(state));
    if let Some(f) = fraction {
        ev.insert("fraction".into(), json!(f));
    }
    if let Some(e) = error {
        ev.insert("error".into(), json!(e));
    }
    progress(&Value::Object(ev));
}

fn bail_if_cancelled(
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Value),
    stage: &str,
) -> Result<(), ProjectError> {
    if cancel.load(Ordering::SeqCst) {
        emit_stage(progress, stage, "failed", None, Some("cancelled".into()));
        Err(ProjectError::RenderCancelled)
    } else {
        Ok(())
    }
}

/// `recipe.status`: what the last run of this project recorded.
pub fn status(dir: &Path) -> Result<Value, ProjectError> {
    let st = load_state(dir);
    let finished = read_json::<Value>(&state_path(dir))
        .ok()
        .and_then(|v| v["finished_at"].as_str().map(String::from));
    Ok(json!({
        "ran": !st.signature.is_null(),
        "signature": st.signature,
        "done": st.done,
        "finished_at": finished,
    }))
}

/// `recipe.cancel {job}`: stops the run flag and the in-flight stage job through `cancel_job`,
/// which answers whether a job of that id was running.
pub fn cancel(params: &Value, cancel_job: impl Fn(&str) -> bool) -> Result<Value, ProjectError> {
    let job = params
        .get("job")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("missing param: job"))?;
    let run = cancel_job(job);
    let stage = cancel_job(&format!("{job}-stage"));
    Ok(json!({"job": job, "cancelled": run || stage}))
}

/// `recipe.run`.
pub fn run<H: RecipeHost>(
    host: &H,
    dir: &Path,
    params: &Value,
    dry_run: bool,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, ProjectError> {
    let q: RunParams =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let defaults = host.defaults();
    let settings = settings_object(&dir.join("settings.json"))?;
    let recipe = settings.get("recipe").cloned().unwrap_or_else(|| json!({}));
    // Refused before any stage: a malformed recipe must not transcribe, cut or render.
    let typed = channel_recipe::project_recipe(
        &recipe,
        Some(dir),
        || host.library_styles(),
        defaults.max_card_ms,
    )?;
    let auto_framing = host.automatic_framing(dir)?;
    let style_given = q.style.clone().or_else(|| typed.style.clone());
    if let Some(s) = &style_given {
        if !CUT_PRESETS.contains(&s.as_str()) {
            return Err(bad(format!(
                "style {s:?} is not an edit preset: expected tight, natural or punchy"
            )));
        }
    }
    let style = style_given
        .or_else(|| {
            settings
                .get("cut_preset")
                .and_then(Value::as_str)
                .map(String::from)
        })
        .unwrap_or_else(|| defaults.style.into());
    let formats: Vec<String> = q
        .formats
        .or_else(|| typed.formats.clone())
        .unwrap_or_else(|| vec![defaults.format.into()]);
    if formats.is_empty() {
        return Err(bad("at least one output format is required"));
    }
    for format in &formats {
        format_preset(format)?;
    }
    // The speech language the recipe asks for (trimmed; blank was refused above).
    let language: Option<String> = typed.language.as_deref().map(|l| l.trim().to_string());
    let intents = settings
        .get("intents")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let p = Project::open(dir, Access::Read)?;
    let wanted: Vec<String> = match q.sources {
        Some(s) => s,
        None => typed.sources.clone().unwrap_or_else(|| {
            p.meta
                .sources
                .iter()
                .map(|r| r.id.as_str().to_string())
                .collect()
        }),
    };
    let mut selected = Vec::new();
    for id in &wanted {
        selected.push(find_source(&p, id)?.clone());
    }
    if selected.is_empty() {
        return Err(bad("the recipe has no sources to edit"));
    }
    // Refuse before any stage runs: a missing file would otherwise fail mid-run with a raw probe
    // error after earlier stages already spent time.
    if let Some(r) = selected.iter().find(|r| !p.source_path(r).exists()) {
        return Err(ProjectError::SourceNotFound(format!(
            "{} ({})",
            r.name,
            p.source_path(r).display()
        )));
    }
    let audio_of = |id: &str| -> bool {
        p.timeline()
            .sources
            .iter()
            .find(|s| s.id.as_str() == id)
            .map(|s| s.has_audio)
            .unwrap_or(false)
    };
    let video_of = |id: &str| -> Option<(u32, u32)> {
        p.timeline()
            .sources
            .iter()
            .find(|s| s.id.as_str() == id)
            .and_then(|s| s.video.as_ref().map(|v| (v.width, v.height)))
    };

    // R4: the bed is a library asset (asset_id or its registered source blake3); level is
    // negative dB under the mix.
    let finish = typed.finish.as_ref();
    let music_sel = q
        .music
        .clone()
        .or_else(|| finish.and_then(|f| f.music.clone()))
        .or_else(|| typed.music.clone());
    let music_level = q
        .music_level
        .or_else(|| finish.and_then(|f| f.music_level))
        .or(typed.music_level)
        .unwrap_or(defaults.music_level_db);
    channel_recipe::music_level("music level", music_level).map_err(bad)?;

    // The caption look a render burns and whether it burns at all, as the render itself resolves
    // them. Both are part of the signature and of each render's resume key, so changing either
    // renders again.
    let look = host.finishing(dir)?;

    let mut st = load_state(dir);
    // The place stored with the cut holds until another is asked for.
    let place = q
        .place
        .or_else(|| Place::stored(st.done.get("cut")?))
        .unwrap_or_default();

    let mut signature = json!({
        "framing_approval": if auto_framing { "auto" } else { "review" },
        "style": style,
        "formats": formats,
        "sources": wanted,
        "captions": look.burn_captions,
        "caption_style": settings.get("caption_style").cloned().unwrap_or(Value::Null),
        "caption_style_in_force": look.caption_style,
        "burn_in_force": look.burn_captions,
        "language": language,
        "music": music_sel,
        "music_level": music_level,
        "finish": recipe.get("finish").cloned().unwrap_or(Value::Null),
    });
    // Named only for the front, so that the signatures of earlier runs still match.
    if place == Place::Front {
        signature["place"] = json!(place.as_str());
    }
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "recipe.run", "signature": signature},
        }));
    }

    let job = q
        .job
        .unwrap_or_else(|| format!("recipe-{}", std::process::id()));
    let stage_job = format!("{job}-stage");
    let (_guard, cancel) = host.register_job(&job)?;

    // An earlier cut is replaced only by removing the clips it created, and only while they are
    // as it created them.
    if !q.keep_timeline {
        let missing = missing_stages(&p, &st.done);
        if !missing.is_empty() {
            if !q.replace_edited {
                return Err(bad(format!(
                    "recipe.run stopped: what it added in step {} is no longer on the timeline (undone, removed or edited over). Nothing was changed. Bring it back and run again, run with replace_edited: true to add it again, or with keep_timeline: true to render the timeline as it is.",
                    missing.join(", ")
                )));
            }
            for stage in missing {
                if let Some(record) = st.done.get_mut(stage) {
                    record["stale"] = json!(true);
                }
            }
        }
        if !q.replace_edited {
            let recipe_changed = st.signature != signature;
            let cut = st.done.get("cut");
            if let Some(cut) = cut.filter(|r| recipe_changed || r["stale"] == true) {
                let own = owned_ids(cut);
                if own.is_empty() {
                    return Err(bad("recipe.run stopped: the recipe changed and it owns no clips of an earlier cut to replace (the timeline was left as it is), so cutting again would add a second cut. Nothing was changed. Run with replace_edited: true to add it anyway, or keep_timeline: true to render the timeline as it is.".to_string()));
                }
                let mut named = edited(&p, Some(cut), &own);
                if ["music", "music_level"]
                    .iter()
                    .any(|key| st.signature[*key] != signature[*key])
                {
                    named.extend(edited(&p, st.done.get("music"), &beds(&p)));
                }
                if !named.is_empty() {
                    return Err(stopped_edited(&named));
                }
            }
        }
    }
    if st.signature != signature {
        // The earlier cut and bed stay on record until replaced: they say what the recipe made.
        let mut earlier = Map::new();
        for stage in ["cut", "music"] {
            if let Some(mut record) = st.done.remove(stage) {
                record["stale"] = json!(true);
                record["cursor"] = json!(p.cursor());
                record["head"] = json!(p.store.head_hash());
                earlier.insert(stage.into(), record);
            }
        }
        st = RunState {
            signature: signature.clone(),
            done: earlier,
        };
    }
    if q.keep_timeline {
        for stage in TIMELINE_STAGES {
            let left = json!({"left": true, "cursor": p.cursor(), "head": p.store.head_hash(), "place": place.as_str()});
            st.done.insert(stage.into(), left);
        }
    }
    let mark = |st: &mut RunState, key: &str, v: Value| -> Result<(), ProjectError> {
        st.done.insert(key.into(), v);
        save_state(dir, &signature, &st.done)
    };

    // --- transcribe ---------------------------------------------------
    bail_if_cancelled(&cancel, progress, "transcribe")?;
    let need_tx: Vec<_> = selected
        .iter()
        .filter(|r| {
            // A missing transcript, or one in another language than the recipe asks for.
            let stale_language = match (&language, transcript_language(dir, r.id.as_str())) {
                (Some(want), Some(have)) => !have.eq_ignore_ascii_case(want),
                _ => false,
            };
            audio_of(r.id.as_str())
                && (!transcript_exists(&p, r.id.as_str()) || stale_language)
                && intents
                    .get(r.id.as_str())
                    .and_then(Value::as_str)
                    .map(|i| i != "visual")
                    .unwrap_or(true)
        })
        .collect();
    if need_tx.is_empty() || st.done.contains_key("transcribe") {
        emit_stage(progress, "transcribe", "skipped", None, None);
    } else {
        let model_ready = matches!(
            host.call("models.status", &json!({}), progress)?
                .get("speech")
                .and_then(|s| s.get("ready"))
                .and_then(Value::as_bool),
            Some(true)
        );
        if !model_ready {
            emit_stage(
                progress,
                "transcribe",
                "skipped",
                None,
                Some("speech model unavailable".into()),
            );
        } else {
            emit_stage(progress, "transcribe", "running", Some(0.0), None);
            let total = need_tx.len();
            for (i, r) in need_tx.iter().enumerate() {
                bail_if_cancelled(&cancel, progress, "transcribe")?;
                let mut tx_params = json!({
                    "dir": dir,
                    "source": r.id.as_str(),
                    "job": stage_job,
                });
                if let Some(lang) = &language {
                    tx_params["language"] = json!(lang);
                }
                if let Err(e) = host.call("transcribe", &tx_params, progress) {
                    emit_stage(progress, "transcribe", "failed", None, Some(e.to_string()));
                    return Err(e);
                }
                emit_stage(
                    progress,
                    "transcribe",
                    "running",
                    Some((i + 1) as f64 / total as f64),
                    None,
                );
            }
            emit_stage(progress, "transcribe", "done", Some(1.0), None);
            mark(&mut st, "transcribe", json!({"count": total}))?;
        }
    }

    // --- analyse + cut --------------------------------------------------
    bail_if_cancelled(&cancel, progress, "analyse")?;
    if st.done.get("cut").is_some_and(|r| r["stale"] != true) {
        emit_stage(progress, "analyse", "skipped", None, None);
        emit_stage(progress, "takes", "skipped", None, None);
        emit_stage(progress, "cut", "skipped", None, None);
    } else {
        emit_stage(progress, "analyse", "running", None, None);
        let sources: Vec<&str> = selected.iter().map(|r| r.id.as_str()).collect();
        let analysis = host.call(
            "autoedit.analyze",
            &json!({"dir": dir, "preset": style, "sources": sources}),
            progress,
        );
        let analysis = match analysis {
            Ok(v) => v,
            Err(e) => {
                emit_stage(progress, "analyse", "failed", None, Some(e.to_string()));
                return Err(e);
            }
        };
        emit_stage(progress, "analyse", "done", None, None);

        let take_groups: usize = analysis
            .get("plans")
            .and_then(Value::as_array)
            .map(|ps| {
                ps.iter()
                    .map(|pl| {
                        pl.get("take_groups")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len)
                    })
                    .sum()
            })
            .or_else(|| {
                analysis
                    .get("take_groups")
                    .and_then(Value::as_array)
                    .map(Vec::len)
            })
            .unwrap_or(0);
        emit_stage(
            progress,
            "takes",
            if take_groups > 0 { "done" } else { "skipped" },
            None,
            None,
        );

        bail_if_cancelled(&cancel, progress, "cut")?;
        emit_stage(progress, "cut", "running", None, None);
        // A changed recipe replaces the cut it made before, as one undo step.
        let drop_bed = music_sel.as_deref().unwrap_or("").is_empty();
        // With replace_edited, clips of others inside the old cut keep their time in the new one.
        let held = match st.done.get("cut") {
            Some(cut) => between(&Project::open(dir, Access::Read)?, cut),
            None => Vec::new(),
        };
        let removed = st
            .done
            .get("cut")
            .map(|cut| remove_added(dir, cut, st.done.get("music"), drop_bed, q.replace_edited))
            .transpose();
        let replaced = match removed {
            Ok(replaced) => replaced,
            Err(e) => {
                emit_stage(progress, "cut", "failed", None, Some(e.to_string()));
                return Err(e);
            }
        };
        let project = Project::open(dir, Access::Read)?;
        let start = replaced
            .as_ref()
            .map_or(project.cursor(), |(start, _)| *start);
        drop(project);
        let applied = host.call(
            "autoedit.apply",
            &json!({"dir": dir, "preset": style, "sources": sources, "job": stage_job}),
            progress,
        );
        let applied = match applied {
            Ok(v) => v,
            Err(e) => {
                if let Some((start, removed)) = &replaced {
                    // Put the old cut back, unless something else was edited while the new one ran.
                    let mut project = Project::open(dir, Access::Write)?;
                    if project.store.head_hash() == *removed {
                        project.store.rewind(*start)?;
                        project.save_timeline()?;
                    }
                }
                emit_stage(progress, "cut", "failed", None, Some(e.to_string()));
                return Err(e);
            }
        };
        // Only what autoedit says it created is the recipe's; another window may have added clips.
        let clips = &applied["clips"];
        if !clips.is_object() {
            let e = bad("recipe.run: autoedit.apply did not say which clips it created (rightkit-autoedit 0.2.2 does). Its cut is on the timeline: undo it.".to_string());
            emit_stage(progress, "cut", "failed", None, Some(e.to_string()));
            return Err(e);
        }
        let (video, audio) = (recorded(clips, "video"), recorded(clips, "audio"));
        // `autoedit.apply` puts its clips first; unless asked for that, they go after the others.
        let moved = place == Place::End
            && !video.is_empty()
            && clip_ids(&Project::open(dir, Access::Read)?)
                .0
                .iter()
                .any(|id| !video.contains(id));
        if moved {
            move_to_end(dir, &video)?;
        }
        if replaced.is_some() {
            keep_places(dir, &video, &held)?;
        }
        if replaced.is_some() || moved {
            // One undo step, so no undo leaves the cut in front of the user's clips.
            let mut project = Project::open(dir, Access::Write)?;
            project.store.squash(start)?;
            project.save_timeline()?;
        }
        emit_stage(progress, "cut", "done", None, None);
        let p = Project::open(dir, Access::Read)?;
        let record = json!({
            "cursor": p.cursor(),
            "head": p.store.head_hash(),
            "applied": applied,
            "video": video,
            "audio": audio,
            "owned": snapshot(&p, &[video.clone(), audio.clone()].concat()),
            "place": place.as_str(),
        });
        if drop_bed {
            st.done.remove("music");
        }
        mark(&mut st, "cut", record)?;
    }

    // --- framing ----------------------------------------------------------
    // R2: each non-16:9 format has its own aspect-keyed plan and approval; a 9:16 approval never
    // covers 1:1. Landscape sources (aspect far from the target) need an approved plan per
    // requested aspect.
    bail_if_cancelled(&cancel, progress, "framing")?;
    let aspects: Vec<&'static str> = {
        let mut a: Vec<&'static str> = formats.iter().filter_map(|f| format_aspect(f)).collect();
        a.sort();
        a.dedup();
        a
    };
    if aspects.is_empty() || st.done.contains_key("framing") {
        emit_stage(progress, "framing", "skipped", None, None);
    } else {
        emit_stage(progress, "framing", "running", None, None);
        let mut unapproved: Vec<String> = Vec::new();
        for aspect in &aspects {
            let (aw, ah) = aspect
                .split_once(':')
                .and_then(|(a, b)| a.parse::<f64>().ok().zip(b.parse::<f64>().ok()))
                .unwrap_or((9.0, 16.0));
            let target = aw / ah;
            for r in &selected {
                let Some((w, h)) = video_of(r.id.as_str()) else {
                    continue;
                };
                let src = w as f64 / h.max(1) as f64;
                if ((src / target) - 1.0).abs() < 0.05 {
                    continue; // already ~target aspect: no tracking needed
                }
                if auto_framing {
                    if let Err(e) = host.delivery_reframe_plan(dir, r.id.as_str(), aspect, progress)
                    {
                        emit_stage(progress, "framing", "failed", None, Some(e.to_string()));
                        return Err(e);
                    }
                    continue;
                }
                let approval =
                    host.reframe_approval(dir, r.id.as_str(), aspect)
                        .and_then(|approved| match approved {
                            Some(approved) => Ok(approved),
                            // Build a first plan only on absence. Approval stays a human gate.
                            None => host
                                .call(
                                    "reframe.analyze_missing",
                                    &json!({"dir": dir, "source": r.id.as_str(), "aspect": aspect}),
                                    progress,
                                )
                                .map(|summary| {
                                    summary.get("approved").and_then(Value::as_bool) == Some(true)
                                }),
                        });
                let approved = match approval {
                    Ok(approved) => approved,
                    Err(e) => {
                        emit_stage(progress, "framing", "failed", None, Some(e.to_string()));
                        return Err(e);
                    }
                };
                if !approved {
                    unapproved.push(format!("{} ({aspect})", r.name));
                }
            }
        }
        if !unapproved.is_empty() {
            let msg = format!("framing needs approval for: {}", unapproved.join(", "));
            emit_stage(progress, "framing", "failed", None, Some(msg.clone()));
            return Err(bad(msg));
        }
        emit_stage(progress, "framing", "done", None, None);
        mark(&mut st, "framing", json!({"aspects": aspects}))?;
    }

    // --- finishing (resolved here; applied inside each render) -----------
    let any_transcript = selected
        .iter()
        .any(|r| transcript_exists(&p, r.id.as_str()));
    for (stage, on) in [
        ("captions", look.burn_captions && any_transcript),
        ("colour", preset_on(&settings, "color_preset")),
        ("audio", preset_on(&settings, "audio_preset")),
    ] {
        emit_stage(
            progress,
            stage,
            if on { "done" } else { "skipped" },
            None,
            None,
        );
    }

    // --- music ------------------------------------------------------------
    // R4: place the chosen library asset as a bed on the music-role track M1, at the recipe's
    // level, ducked under programme speech and narration clips by the render. Re-running
    // replaces the previous recipe bed (clip ids `recipe-music-*`) instead of stacking; the same
    // bed at the same level is a no-op.
    bail_if_cancelled(&cancel, progress, "music")?;
    let earlier = st.done.get("music").cloned();
    let bed = music_sel
        .filter(|s| !s.is_empty())
        .filter(|_| !earlier.as_ref().is_some_and(|r| r["stale"] != true));
    if let Some(selection) = bed {
        emit_stage(progress, "music", "running", None, None);
        let placed = place_music_bed(
            host,
            dir,
            &selection,
            music_level,
            &cancel,
            earlier.as_ref(),
            q.replace_edited,
        );
        match placed {
            Ok(mut v) => {
                emit_stage(progress, "music", "done", None, None);
                if let Value::Object(record) = &mut v {
                    let p = Project::open(dir, Access::Read)?;
                    record.insert("cursor".into(), json!(p.cursor()));
                    record.insert("head".into(), json!(p.store.head_hash()));
                }
                mark(&mut st, "music", v)?;
            }
            Err(e) => {
                emit_stage(progress, "music", "failed", None, Some(e.to_string()));
                return Err(e);
            }
        }
    } else {
        emit_stage(progress, "music", "skipped", None, None);
    }

    // --- cards ------------------------------------------------------------
    // The recipe's opening and end cards sit on V1 around the programme. Every run reconciles
    // them; a card list that already matches is not edited again.
    {
        let mut project = Project::open(dir, Access::Write)?;
        let want = recipe_cards(&typed, project.timeline().fps, defaults.card_colour)?;
        let left = st.done.get("cards").is_some_and(|r| r["left"] == true);
        if !left && project.timeline().cards != want {
            project
                .edit(rightkit_timeline::Action::SetCards {
                    cards: want.clone(),
                })
                .map_err(|e| bad(format!("cards: {e}")))?;
            let record = json!({
                "cards": want,
                "cursor": project.cursor(),
                "head": project.store.head_hash(),
            });
            mark(&mut st, "cards", record)?;
        }
    }

    // --- renders ---------------------------------------------------------
    let p = Project::open(dir, Access::Read)?;
    let cursor = p.cursor() as u64;
    let renders = renders_list(dir)?;
    let renders = renders["renders"].as_array().cloned().unwrap_or_default();
    let mut outputs = Vec::new();
    // Every setting a render's finishing reads; part of each render stage's resume key.
    let finishing: Value = FINISHING_KEYS
        .iter()
        // The effective burn decision is already included below. Keep existing resume keys.
        .filter(|&&key| key != "burn_captions")
        .map(|k| {
            (
                (*k).to_string(),
                settings.get(*k).cloned().unwrap_or(Value::Null),
            )
        })
        .chain([
            (
                "recipe_finish".to_string(),
                recipe.get("finish").cloned().unwrap_or(Value::Null),
            ),
            (
                "recipe_cards".to_string(),
                json!({
                    "opening": recipe.get("opening").cloned().unwrap_or(Value::Null),
                    "end_card": recipe.get("end_card").cloned().unwrap_or(Value::Null),
                }),
            ),
            (
                "caption_style_in_force".to_string(),
                json!(look.caption_style),
            ),
            ("burn_in_force".to_string(), json!(look.burn_captions)),
        ])
        .collect::<Map<String, Value>>()
        .into();
    for format in &formats {
        let stage = format!("render:{format}");
        bail_if_cancelled(&cancel, progress, &stage)?;
        let preset = match format_preset(format) {
            Ok(p) => p,
            Err(e) => {
                emit_stage(progress, &stage, "failed", None, Some(e.to_string()));
                return Err(e);
            }
        };
        // Resume: skip only a render this recipe made at this revision with these finishing
        // settings, and only while its file is still listed. A changed colour, audio or caption
        // setting renders again.
        let listed = renders.iter().any(|r| {
            r["record"]["origin"]["timeline_cursor"].as_u64() == Some(cursor)
                && r["name"].as_str().is_some_and(|n| n.starts_with(preset))
        });
        let unchanged = st
            .done
            .get(&stage)
            .is_some_and(|d| d["cursor"].as_u64() == Some(cursor) && d["finishing"] == finishing);
        if listed && unchanged {
            emit_stage(progress, &stage, "skipped", None, None);
            outputs.push(json!({"format": format, "preset": preset, "status": "skipped"}));
            continue;
        }
        emit_stage(progress, &stage, "running", Some(0.0), None);
        let stage_name = stage.clone();
        let mut frac_progress = |ev: &Value| {
            progress(ev);
            if ev["event"] == "progress" {
                let frac = match (ev["out_time_ms"].as_f64(), ev["total_ms"].as_f64()) {
                    (Some(o), Some(t)) if t > 0.0 => Some((o / t).clamp(0.0, 1.0)),
                    _ => None,
                };
                emit_stage(progress, &stage_name, "running", frac, None);
            }
        };
        let rendered = host.call(
            "render",
            &json!({"dir": dir, "preset": preset, "job": stage_job}),
            &mut frac_progress,
        );
        match rendered {
            Ok(v) => {
                emit_stage(progress, &stage, "done", Some(1.0), None);
                mark(
                    &mut st,
                    &stage,
                    json!({"cursor": cursor, "output": v["output"], "finishing": finishing}),
                )?;
                outputs.push(json!({
                    "format": format,
                    "preset": preset,
                    "status": "rendered",
                    "output": v["output"],
                }));
            }
            Err(e) => {
                emit_stage(progress, &stage, "failed", None, Some(e.to_string()));
                return Err(e);
            }
        }
    }

    save_state(dir, &signature, &st.done)?;
    // Where the cut on record went; null when the recipe owns none.
    let placed = st.done.get("cut").and_then(|r| r.get("place")).cloned();
    Ok(json!({
        "status": "done",
        "placed": placed,
        "job": job,
        "signature": signature,
        "renders": outputs,
    }))
}

/// Places (or replaces) the recipe's music bed. Deterministic clip id per asset makes a
/// same-asset retry a no-op; a different selection removes the previous recipe bed first. When
/// the same bed is already placed but the level changed, its gain is updated.
fn place_music_bed<H: RecipeHost>(
    host: &H,
    dir: &Path,
    selection: &str,
    level_db: f64,
    cancel: &Arc<AtomicBool>,
    earlier: Option<&Value>,
    replace_edited: bool,
) -> Result<Value, ProjectError> {
    let bed = host.music_bed(dir, selection)?;
    // The hash comes from the project's journal file, so it is cut by characters, not bytes.
    let short: String = bed.blake3.chars().take(12).collect();
    let clip_id = format!("{MUSIC_PREFIX}{short}");
    let gain_db = level_db.abs().max(0.0);
    let mut project = Project::open(dir, Access::Write)?;
    // Replace previous recipe beds; leave user-placed music alone.
    let stale: Vec<String> = project
        .timeline()
        .audio_tracks
        .iter()
        .filter(|t| t.role == rightkit_timeline::AudioRole::Music)
        .flat_map(|t| t.clips.iter().map(|c| c.id.clone()))
        .filter(|id| id.starts_with(MUSIC_PREFIX) && id != &clip_id)
        .collect();
    let want = rightkit_timeline::MilliDb::from_db(-gain_db);
    let present = project.timeline().find_audio_clip(&clip_id);
    let regain =
        present.is_some_and(|(t, c)| project.timeline().audio_tracks[t].clips[c].gain != want);
    let own = std::slice::from_ref(&clip_id);
    let kept_owned = earlier.map(|r| r["owned"].clone()).unwrap_or_default();
    let known = !kept_owned[clip_id.as_str()].is_null();
    // The person took the recipe's bed off: a later run does not bring it back.
    let placed_before = earlier.is_some_and(|r| r["clip"] == clip_id.as_str());
    if present.is_none() && placed_before && !replace_edited {
        return Ok(
            json!({"status": "removed", "clip": clip_id, "asset_id": bed.asset_id,
            "gain_db": -gain_db, "owned": kept_owned}),
        );
    }
    let as_made = edited(&project, earlier, own).is_empty();
    let mut touched = stale.clone();
    if regain {
        touched.push(clip_id.clone());
    }
    let named = edited(&project, earlier, &touched);
    if !replace_edited && !named.is_empty() {
        return Err(stopped_edited(&named));
    }
    // A bed left alone, or edited before this run, keeps the state the recipe created it in. One
    // with no record of that gets one when the person consents, so it is asked about once.
    for id in stale {
        project
            .edit(rightkit_timeline::Action::RemoveAudioClip { clip_id: id })
            .map_err(|e| bad(format!("music: {e}")))?;
    }
    // Same bed already placed: only a changed level needs an edit.
    if present.is_some() {
        if regain {
            project
                .edit(rightkit_timeline::Action::SetGain {
                    clip_id: clip_id.clone(),
                    gain: want,
                })
                .map_err(|e| bad(format!("music: {e}")))?;
        }
        let owned = if (regain && as_made) || (replace_edited && !known) {
            snapshot(&project, own)
        } else {
            kept_owned
        };
        return Ok(
            json!({"status": "kept", "clip": clip_id, "asset_id": bed.asset_id,
            "gain_db": -gain_db, "owned": owned}),
        );
    }
    let placed = host.place_music(&mut project, &bed.asset, &clip_id, gain_db, cancel)?;
    Ok(
        json!({"status": "placed", "clip": clip_id, "asset_id": bed.asset_id,
        "gain_db": -gain_db, "placed": placed, "owned": snapshot(&project, own)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SourceMode, SourceRecord};
    use rightkit_timeline::{
        Action, AudioClip, Fps, MilliDb, SourceId, SourceInfo, Ticks, UnderAudio, VideoClip,
        VideoStreamInfo,
    };

    /// Cuts two clips for `natural` and three otherwise, each with linked audio.
    struct Host;

    impl RecipeHost for Host {
        type ActivityGuard = ();
        type MusicAsset = ();

        fn defaults(&self) -> RecipeDefaults {
            RecipeDefaults {
                style: "natural",
                format: "16:9",
                music_level_db: -18.0,
                max_card_ms: 5000,
                card_colour: "#000000",
            }
        }

        fn call(
            &self,
            method: &str,
            params: &Value,
            _: &mut dyn FnMut(&Value),
        ) -> Result<Value, ProjectError> {
            if method != "autoedit.apply" {
                return Ok(json!({"speech": {"ready": false}, "output": "out.mp4"}));
            }
            let style = params["preset"].as_str().unwrap();
            let source = SourceId::new(params["sources"][0].as_str().unwrap()).unwrap();
            let count = if style == "natural" { 2 } else { 3 };
            let (mut video, mut audio) = (Vec::new(), Vec::new());
            let mut project =
                Project::open(Path::new(params["dir"].as_str().unwrap()), Access::Write)?;
            for i in 0..count {
                let id = format!("{style}-{i}");
                let (from, to) = (
                    Ticks::from_millis(i * 1000),
                    Ticks::from_millis(i * 1000 + 500),
                );
                project.edit(Action::InsertClip {
                    track_id: "V1".into(),
                    index: i as usize,
                    clip: VideoClip {
                        id: id.clone(),
                        source: source.clone(),
                        source_in: from,
                        source_out: to,
                    },
                })?;
                project.edit(Action::AddAudioClip {
                    track_id: "A1".into(),
                    clip: AudioClip {
                        id: format!("{id}-a"),
                        source: source.clone(),
                        trim_in: from,
                        trim_out: to,
                        start: Ticks::from_millis(i * 500),
                        gain: MilliDb::ZERO,
                        link: Some(id.clone()),
                        under: UnderAudio::Keep,
                    },
                })?;
                audio.push(format!("{id}-a"));
                video.push(id);
            }
            // `punchy` stands for another window adding a clip while the cut runs.
            if style == "punchy" {
                let index = project.timeline().video_tracks[0].clips.len();
                project.edit(Action::InsertClip {
                    track_id: "V1".into(),
                    index,
                    clip: VideoClip {
                        id: "other".into(),
                        source,
                        source_in: Ticks::from_millis(8000),
                        source_out: Ticks::from_millis(8500),
                    },
                })?;
            }
            Ok(json!({"status": "applied", "clips": {"video": video, "audio": audio}}))
        }

        fn register_job(&self, _: &str) -> Result<((), Arc<AtomicBool>), ProjectError> {
            Ok(((), Arc::new(AtomicBool::new(false))))
        }

        fn library_styles(&self) -> Result<StyleCatalog, ProjectError> {
            Ok(StyleCatalog::builtin())
        }

        fn finishing(&self, _: &Path) -> Result<RecipeFinishing, ProjectError> {
            Ok(RecipeFinishing {
                burn_captions: false,
                caption_style: None,
            })
        }

        fn automatic_framing(&self, _: &Path) -> Result<bool, ProjectError> {
            Ok(false)
        }

        fn delivery_reframe_plan(
            &self,
            _: &Path,
            _: &str,
            _: &str,
            _: &mut dyn FnMut(&Value),
        ) -> Result<(), ProjectError> {
            Ok(())
        }

        fn reframe_approval(
            &self,
            _: &Path,
            _: &str,
            _: &str,
        ) -> Result<Option<bool>, ProjectError> {
            Ok(Some(true))
        }

        fn music_bed(&self, _: &Path, _: &str) -> Result<MusicBed<()>, ProjectError> {
            Ok(MusicBed {
                asset_id: "song".into(),
                blake3: "b".repeat(64),
                asset: (),
            })
        }

        fn place_music(
            &self,
            project: &mut Project,
            _: &(),
            clip_id: &str,
            gain_db: f64,
            _: &Arc<AtomicBool>,
        ) -> Result<Value, ProjectError> {
            if !project.timeline().audio_tracks.iter().any(|t| t.id == "M1") {
                project.edit(Action::AddAudioTrack {
                    track_id: "M1".into(),
                    role: rightkit_timeline::AudioRole::Music,
                })?;
            }
            project.edit(Action::AddAudioClip {
                track_id: "M1".into(),
                clip: AudioClip {
                    id: clip_id.into(),
                    source: SourceId::new(&"a".repeat(64)).unwrap(),
                    trim_in: Ticks::from_millis(0),
                    trim_out: Ticks::from_millis(1000),
                    start: Ticks::from_millis(0),
                    gain: MilliDb::from_db(-gain_db),
                    link: None,
                    under: UnderAudio::Keep,
                },
            })?;
            Ok(json!({}))
        }
    }

    fn project_with_video(dir: &Path) {
        Project::init(dir, Some("p"), Fps::new(30, 1).unwrap()).unwrap();
        let mut project = Project::open(dir, Access::Write).unwrap();
        let id = SourceId::new(&"a".repeat(64)).unwrap();
        let file = dir.join("take.mp4");
        std::fs::write(&file, b"take").unwrap();
        project.meta.sources.push(SourceRecord {
            id: id.clone(),
            name: "take.mp4".into(),
            mode: SourceMode::Reference,
            path: file.to_string_lossy().into_owned(),
            size: 4,
            added: "2026-01-01T00:00:00Z".into(),
        });
        project.save_meta().unwrap();
        project
            .edit(Action::RegisterSource {
                source: SourceInfo {
                    id,
                    duration: Ticks::from_millis(10_000),
                    video: Some(VideoStreamInfo {
                        width: 1920,
                        height: 1080,
                        duration: None,
                    }),
                    has_audio: true,
                },
            })
            .unwrap();
    }

    fn cut(dir: &Path, style: &str) -> (Vec<String>, Vec<String>) {
        run(&Host, dir, &json!({"style": style}), false, &mut |_| {}).unwrap();
        clip_ids(&Project::open(dir, Access::Read).unwrap())
    }

    #[test]
    fn a_changed_recipe_replaces_its_own_cut_in_one_undo_step() {
        let (changed, fresh) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        project_with_video(changed.path());
        project_with_video(fresh.path());
        let first = cut(changed.path(), "natural");
        let second = cut(changed.path(), "tight");
        assert_eq!(second, cut(fresh.path(), "tight"));
        assert_eq!((second.0.len(), second.1.len()), (3, 3));
        let mut project = Project::open(changed.path(), Access::Write).unwrap();
        project.undo(None).unwrap();
        assert_eq!(clip_ids(&project), first);
    }

    #[test]
    fn a_first_cut_goes_after_the_clips_already_there_unless_asked_for_the_front() {
        for (place, expected) in [
            ("end", ["user-0", "user-1", "natural-0", "natural-1"]),
            ("front", ["natural-0", "natural-1", "user-0", "user-1"]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            project_with_video(dir.path());
            let mut project = Project::open(dir.path(), Access::Write).unwrap();
            let source = SourceId::new(&"a".repeat(64)).unwrap();
            for i in 0..2usize {
                let from = Ticks::from_millis(5000 + i as i64 * 1000);
                project
                    .edit(Action::InsertClip {
                        track_id: "V1".into(),
                        index: i,
                        clip: VideoClip {
                            id: format!("user-{i}"),
                            source: source.clone(),
                            source_in: from,
                            source_out: Ticks(from.0 + Ticks::from_millis(500).0),
                        },
                    })
                    .unwrap();
            }
            drop(project);
            let params = json!({"style": "natural", "place": place});
            let result = run(&Host, dir.path(), &params, false, &mut |_| {}).unwrap();
            assert_eq!(result["placed"], place);
            let read = || Project::open(dir.path(), Access::Read).unwrap();
            assert_eq!(clip_ids(&read()).0, expected);
            // The same recipe again, without `place`: the stored one holds and nothing is cut.
            let cursor = read().cursor();
            let params = json!({"style": "natural"});
            let again = run(&Host, dir.path(), &params, false, &mut |_| {}).unwrap();
            assert_eq!(again["placed"], place);
            assert_eq!(
                (read().cursor(), clip_ids(&read()).0),
                (cursor, expected.map(String::from).to_vec())
            );
        }
    }

    #[test]
    fn a_re_cut_replaces_only_clips_still_as_the_recipe_made_them() {
        let source = SourceId::new(&"a".repeat(64)).unwrap();
        let id = || "natural-0".to_string();
        let copy = Action::InsertClip {
            track_id: "V1".into(),
            index: 2,
            clip: VideoClip {
                id: "mine".into(),
                source,
                source_in: Ticks::from_millis(0),
                source_out: Ticks::from_millis(500),
            },
        };
        let mut before_cut = copy.clone();
        if let Action::InsertClip { index, .. } = &mut before_cut {
            *index = 0;
        }
        let trim = Action::TrimClip {
            clip_id: id(),
            source_in: Ticks::from_millis(0),
            source_out: Ticks::from_millis(300),
        };
        let split = Action::SplitClip {
            clip_id: id(),
            at: Ticks::from_millis(200),
            new_clip_id: "half".into(),
        };
        let moved = Action::MoveClip {
            clip_id: id(),
            to_index: 1,
        };
        let mute = Action::SetMute {
            clip_id: id(),
            muted: true,
        };
        // Name, first style, the hand edit, whether the re-cut must stop, a clip that survives.
        let cases = [
            ("trim", "natural", Some(trim), true, None),
            ("split", "natural", Some(split), true, Some("half")),
            ("move", "natural", Some(moved), true, None),
            ("effect", "natural", Some(mute), true, None),
            ("copy", "natural", Some(copy), false, Some("mine")),
            (
                "a clip added before the cut",
                "natural",
                Some(before_cut),
                false,
                Some("mine"),
            ),
            ("style change", "natural", None, false, None),
            ("second window", "punchy", None, false, Some("other")),
        ];
        for (name, first, edit, stops, survivor) in cases {
            let dir = tempfile::tempdir().unwrap();
            project_with_video(dir.path());
            cut(dir.path(), first);
            if let Some(edit) = edit {
                let mut project = Project::open(dir.path(), Access::Write).unwrap();
                project.edit(edit).unwrap();
            }
            let read = || clip_ids(&Project::open(dir.path(), Access::Read).unwrap()).0;
            let before = read();
            let params = json!({"style": "tight"});
            let mut outcome = run(&Host, dir.path(), &params, false, &mut |_| {});
            if stops {
                let message = outcome.map(|_| ()).unwrap_err().to_string();
                assert!(message.contains("natural-0"), "{name}: {message}");
                assert_eq!(read(), before, "{name}");
                let replace = json!({"style": "tight", "replace_edited": true});
                outcome = run(&Host, dir.path(), &replace, false, &mut |_| {});
            }
            outcome.unwrap();
            let after = read();
            let tight = after.iter().filter(|c| c.starts_with("tight-")).count();
            assert_eq!(tight, 3, "{name}: {after:?}");
            assert!(
                !after.iter().any(|c| c.starts_with(first)),
                "{name}: {after:?}"
            );
            if let Some(survivor) = survivor {
                assert!(after.iter().any(|c| c == survivor), "{name}: {after:?}");
            }
        }
    }

    #[test]
    fn a_clip_of_yours_inside_the_cut_stops_the_re_cut_and_keeps_its_time() {
        let dir = tempfile::tempdir().unwrap();
        project_with_video(dir.path());
        cut(dir.path(), "natural");
        let read = || clip_ids(&Project::open(dir.path(), Access::Read).unwrap()).0;
        let mine = Action::InsertClip {
            track_id: "V1".into(),
            index: 1,
            clip: VideoClip {
                id: "mine".into(),
                source: SourceId::new(&"a".repeat(64)).unwrap(),
                source_in: Ticks::from_millis(0),
                source_out: Ticks::from_millis(500),
            },
        };
        let mut project = Project::open(dir.path(), Access::Write).unwrap();
        project.edit(mine).unwrap();
        drop(project);
        let before = read();
        let params = json!({"style": "tight"});
        let stopped = run(&Host, dir.path(), &params, false, &mut |_| {}).map(|_| ());
        let message = stopped.unwrap_err().to_string();
        assert!(message.contains("mine (between"), "{message}");
        assert_eq!(read(), before);
        let replace = json!({"style": "tight", "replace_edited": true});
        run(&Host, dir.path(), &replace, false, &mut |_| {}).unwrap();
        assert_eq!(read(), ["tight-0", "mine", "tight-1", "tight-2"]);
    }

    #[test]
    fn a_removed_bed_stays_removed_and_an_unrecorded_one_is_asked_about_once() {
        let with = |dir: &Path, style: &str, level: f64, replace: bool| {
            let params = json!({"style": style, "music": "song", "music_level": level, "replace_edited": replace});
            run(&Host, dir, &params, false, &mut |_| {}).map(|_| ())
        };
        let beds_of = |dir: &Path| beds(&Project::open(dir, Access::Read).unwrap());

        let removed = tempfile::tempdir().unwrap();
        project_with_video(removed.path());
        with(removed.path(), "natural", -18.0, false).unwrap();
        let bed = beds_of(removed.path());
        assert_eq!(bed.len(), 1);
        let mut project = Project::open(removed.path(), Access::Write).unwrap();
        let clip_id = bed[0].clone();
        project.edit(Action::RemoveAudioClip { clip_id }).unwrap();
        drop(project);
        with(removed.path(), "tight", -18.0, false).unwrap();
        assert!(beds_of(removed.path()).is_empty());

        let unrecorded = tempfile::tempdir().unwrap();
        project_with_video(unrecorded.path());
        with(unrecorded.path(), "natural", -18.0, false).unwrap();
        let mut st = load_state(unrecorded.path());
        st.done["music"].as_object_mut().unwrap().remove("owned");
        save_state(unrecorded.path(), &st.signature, &st.done).unwrap();
        assert!(with(unrecorded.path(), "natural", -12.0, false).is_err());
        with(unrecorded.path(), "natural", -12.0, true).unwrap();
        with(unrecorded.path(), "natural", -9.0, false).unwrap();
    }

    #[test]
    fn keep_timeline_owns_nothing() {
        let dir = tempfile::tempdir().unwrap();
        project_with_video(dir.path());
        let first = cut(dir.path(), "natural");
        let keep = json!({"style": "natural", "keep_timeline": true});
        run(&Host, dir.path(), &keep, false, &mut |_| {}).unwrap();
        let changed = run(
            &Host,
            dir.path(),
            &json!({"style": "tight"}),
            false,
            &mut |_| {},
        );
        assert!(changed.is_err());
        assert_eq!(
            clip_ids(&Project::open(dir.path(), Access::Read).unwrap()),
            first
        );
    }

    #[test]
    fn a_timeline_emptied_by_hand_is_neither_skipped_nor_cut_again() {
        let dir = tempfile::tempdir().unwrap();
        project_with_video(dir.path());
        let (video, audio) = cut(dir.path(), "natural");
        let mut project = Project::open(dir.path(), Access::Write).unwrap();
        for clip_id in audio {
            project.edit(Action::RemoveAudioClip { clip_id }).unwrap();
        }
        for clip_id in video {
            project.edit(Action::RemoveClip { clip_id }).unwrap();
        }
        drop(project);
        for style in ["natural", "tight"] {
            let outcome = run(
                &Host,
                dir.path(),
                &json!({"style": style}),
                false,
                &mut |_| {},
            );
            assert!(outcome.is_err(), "{style}");
        }
        let after = clip_ids(&Project::open(dir.path(), Access::Read).unwrap());
        assert!(after.0.is_empty() && after.1.is_empty());
    }

    #[test]
    fn only_the_stages_that_are_gone_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        Project::init(dir.path(), Some("p"), Fps::new(30, 1).unwrap()).unwrap();
        let mut p = Project::open(dir.path(), Access::Write).unwrap();
        p.edit(Action::AddVideoTrack {
            track_id: "cut".into(),
        })
        .unwrap();
        let mut done = Map::new();
        done.insert(
            "cut".into(),
            json!({"cursor": p.cursor(), "head": p.store.head_hash()}),
        );
        done.insert("cards".into(), json!({"cards": []}));
        assert!(missing_stages(&p, &done).is_empty());
        p.edit(Action::AddVideoTrack {
            track_id: "mine".into(),
        })
        .unwrap();
        assert!(missing_stages(&p, &done).is_empty());
        p.undo(None).unwrap();
        p.undo(None).unwrap();
        assert_eq!(missing_stages(&p, &done), ["cut"]);
    }

    #[test]
    fn a_stage_whose_edit_was_undone_or_edited_over_is_no_longer_applied() {
        let dir = tempfile::tempdir().unwrap();
        Project::init(dir.path(), Some("p"), Fps::new(30, 1).unwrap()).unwrap();
        let mut p = Project::open(dir.path(), Access::Write).unwrap();
        let add = |p: &mut Project, id: &str| {
            p.edit(Action::AddVideoTrack {
                track_id: id.into(),
            })
            .unwrap();
        };
        add(&mut p, "cut");
        let record = json!({"cursor": p.cursor(), "head": p.store.head_hash()});
        add(&mut p, "later");
        assert!(still_applied(&p, &record));
        p.undo(None).unwrap();
        p.undo(None).unwrap();
        assert!(!still_applied(&p, &record));
        add(&mut p, "mine");
        assert!(!still_applied(&p, &record));
    }
}
