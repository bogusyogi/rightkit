//! A shot list, narration and titles into a timeline. Request ids derive from the project, the
//! assemble id and the item, so running the same assemble again resumes it instead of buying it
//! again, and the clip ids derive the same way, so a rebuild never duplicates entries.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rightkit_media_gen_client::{
    Error as ClientError, GenerateSpec, ImportRecord, Journal, MediaKind,
};
use rightkit_timeline::{Action, OverlayClip, Ticks, TitleTemplate};
use rightkit_video_project::engine::write_json;
use rightkit_video_project::place::{self, secs_to_ticks, short_hash};
use rightkit_video_project::render::{self, EncoderChoice};
use rightkit_video_project::{Access, MediaTools, Project, ProjectError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::error::{Error, Result};
use crate::host::{asset, valid_id, Host, Sink};
use crate::recover::cancel_request;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    #[serde(default)]
    pub prompt: Option<String>,
    pub kind: MediaKind,
    pub duration_s: f64,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub params: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Narration {
    pub text: String,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub voice: Option<String>,
}

/// A title: the timeline's `TitleTemplate` fields (`template`, text...) plus timing in seconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TitleSpec {
    #[serde(flatten)]
    pub template: TitleTemplate,
    pub start_s: f64,
    pub duration_s: f64,
    #[serde(default)]
    pub fade_in_s: f64,
    #[serde(default)]
    pub fade_out_s: f64,
}

/// The input of one assemble. Its serialized form is stored in the run's state and hashed into
/// the default assemble id, so field names and order are part of the resume contract.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssembleInput {
    pub prompt: String,
    /// Stable id for resuming; defaults to a hash of the rest of the input.
    #[serde(default)]
    pub assemble_id: Option<String>,
    pub shots: Vec<Shot>,
    #[serde(default)]
    pub narration: Option<Narration>,
    #[serde(default)]
    pub titles: Vec<TitleSpec>,
    pub preset: String,
    #[serde(default)]
    pub encoder: Option<String>,
    #[serde(default)]
    pub render: bool,
    #[serde(default)]
    pub out: Option<String>,
    /// How far narration ducks the audio under it, in dB.
    #[serde(default)]
    pub duck_db: Option<f64>,
    #[serde(default)]
    pub poll_ms: Option<u64>,
}

pub struct AssembleReq {
    pub dir: PathBuf,
    pub input: AssembleInput,
}

impl AssembleReq {
    pub fn from_params(p: &Value) -> Result<Self> {
        let dir = p["dir"]
            .as_str()
            .ok_or_else(|| Error::bad("missing param: dir"))?;
        let input = p
            .get("input")
            .cloned()
            .ok_or_else(|| Error::bad("missing param: input"))?;
        let input = serde_json::from_value(input)
            .map_err(|e| Error::bad(format!("invalid assemble input: {e}")))?;
        Ok(Self {
            dir: dir.into(),
            input,
        })
    }
}

/// What the host's renderer is asked for once the timeline is built.
pub struct RenderCall<'a> {
    pub dir: &'a Path,
    pub preset: &'a str,
    pub encoder: &'a str,
    /// Output file stem under `renders/`.
    pub out: &'a str,
    /// Registry key the render registers under, so cancelling the assemble stops it.
    pub job: &'a str,
}

fn validate(i: &AssembleInput, max_shots: usize) -> Result<()> {
    if i.prompt.trim().is_empty() {
        return Err(Error::bad("prompt must not be empty"));
    }
    if i.shots.is_empty() || i.shots.len() > max_shots {
        return Err(Error::bad(format!(
            "shots must hold 1 to {max_shots} entries"
        )));
    }
    for (n, s) in i.shots.iter().enumerate() {
        match s.kind {
            MediaKind::Video | MediaKind::Image => {}
            // Audio kinds and transforms (upscale, lipsync) are not shots; avatar
            // shots need script/voice inputs assemble does not carry yet.
            MediaKind::Voice
            | MediaKind::Avatar
            | MediaKind::Music
            | MediaKind::Sfx
            | MediaKind::Upscale
            | MediaKind::Lipsync => {
                return Err(Error::bad(format!(
                    "shots[{n}]: kind must be video or image"
                )))
            }
        }
        if !(s.duration_s.is_finite() && s.duration_s > 0.0 && s.duration_s <= 600.0) {
            return Err(Error::bad(format!(
                "shots[{n}]: duration_s must be in (0, 600]"
            )));
        }
        // Per-model duration rules come from the engine's model catalog and are enforced
        // before any job is submitted (see `run`).
    }
    render::parse_preset(&i.preset)?;
    if let Some(e) = &i.encoder {
        EncoderChoice::parse(e)?;
    }
    if let Some(id) = &i.assemble_id {
        if !valid_id(id) {
            return Err(Error::bad(
                "assemble_id: use letters, digits, '-' or '_' (max 64)",
            ));
        }
    }
    for (n, t) in i.titles.iter().enumerate() {
        let id = format!("title {n}");
        t.template
            .validate(&id)
            .map_err(|e| Error::bad(e.to_string()))?;
        if !(t.start_s >= 0.0 && t.duration_s > 0.0 && t.fade_in_s >= 0.0 && t.fade_out_s >= 0.0) {
            return Err(Error::bad(format!(
                "titles[{n}]: bad start_s/duration_s/fades"
            )));
        }
    }
    Ok(())
}

/// One engine request of an assemble run.
struct Item {
    label: String,
    request_id: String,
    spec: GenerateSpec,
    /// Shot index, or None for narration.
    shot: Option<usize>,
}

fn shot_spec(input: &AssembleInput, s: &Shot) -> GenerateSpec {
    let mut params = match &s.params {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    if s.kind == MediaKind::Video && !params.contains_key("duration") {
        let d = s.duration_s;
        params.insert(
            "duration".into(),
            if d.fract() == 0.0 {
                json!(d as u64)
            } else {
                json!(d)
            },
        );
    }
    GenerateSpec {
        kind: s.kind,
        provider: s.provider.clone(),
        model: s.model.clone(),
        prompt: s
            .prompt
            .clone()
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| input.prompt.clone()),
        params: Value::Object(params),
    }
}

fn items_for(input: &AssembleInput, project_id: &str, aid: &str) -> Vec<Item> {
    let base = short_hash(&[project_id, aid], 12);
    let mut items: Vec<Item> = input
        .shots
        .iter()
        .enumerate()
        .map(|(n, s)| Item {
            label: format!("shot{n}"),
            request_id: format!("asm-{base}-s{n}"),
            spec: shot_spec(input, s),
            shot: Some(n),
        })
        .collect();
    if let Some(nar) = &input.narration {
        let mut params = Map::new();
        if let Some(v) = &nar.voice {
            params.insert("voice".into(), json!(v));
        }
        items.push(Item {
            label: "narration".into(),
            request_id: format!("asm-{base}-n"),
            spec: GenerateSpec {
                kind: MediaKind::Voice,
                provider: nar.provider.clone(),
                model: nar.model.clone(),
                prompt: nar.text.clone(),
                params: Value::Object(params),
            },
            shot: None,
        });
    }
    items
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct State {
    schema: u32,
    assemble_id: String,
    project_id: String,
    input: Value,
    updated: u64,
    /// running | done | failed | cancelled
    status: String,
    stage: String,
    error: Option<Value>,
    requests: BTreeMap<String, String>,
    timeline_built: bool,
    render: Option<Value>,
}

fn state_path(dir: &Path, aid: &str) -> PathBuf {
    dir.join("imports").join(format!("assemble-{aid}.json"))
}

fn load_state(dir: &Path, aid: &str) -> Result<Option<State>> {
    match std::fs::read(state_path(dir, aid)) {
        Ok(b) => serde_json::from_slice(&b)
            .map(Some)
            .map_err(|e| Error::new("project_corrupt", format!("assemble state: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ProjectError::io("reading assemble state", e).into()),
    }
}

fn save_state(dir: &Path, st: &mut State) -> Result<()> {
    st.updated = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    write_json(&state_path(dir, &st.assemble_id), &*st)?;
    Ok(())
}

fn assemble_id_of(input: &AssembleInput) -> String {
    match &input.assemble_id {
        Some(id) => id.clone(),
        None => {
            // Rendering choices do not change what is generated.
            let text = serde_json::to_string(&json!({
                "prompt": input.prompt, "shots": input.shots,
                "narration": input.narration, "titles": input.titles,
            }))
            .unwrap_or_default();
            short_hash(&[&text], 16)
        }
    }
}

/// Why a run stored with input `old` cannot go on with `new`. Only what is generated or already built counts: a
/// refusal sends the caller to a new id, which buys every shot again.
fn conflict(old: &Value, new: &Value, built: bool) -> Option<&'static str> {
    if ["prompt", "shots", "narration", "titles"]
        .iter()
        .any(|k| old[*k] != new[*k])
    {
        return Some("already exists with different input; choose another assemble_id");
    }
    if built && !new["narration"].is_null() && old["duck_db"] != new["duck_db"] {
        return Some(
            "has its timeline built with another duck_db; repeat the earlier duck_db (another assemble_id would buy every shot again)",
        );
    }
    None
}

pub(crate) const ASSEMBLE_JOB_PREFIX: &str = "assemble-";

/// Registry key [`cancel`] stops an assemble under.
pub fn assemble_job(aid: &str) -> String {
    format!("{ASSEMBLE_JOB_PREFIX}{aid}")
}

/// The request ids of one assemble run; none when `aid` names no run of this project.
pub(crate) fn assemble_requests(dir: &Path, aid: &str) -> Vec<String> {
    match load_state(dir, aid) {
        Ok(Some(st)) => st.requests.into_values().collect(),
        _ => Vec::new(),
    }
}

/// Registry key of the render job nested in assemble job `job`.
fn render_job(job: &str) -> String {
    format!("{job}-render")
}

/// What renders for an assemble.
pub(crate) type Render<'a> = &'a dyn Fn(RenderCall<'_>, &mut dyn FnMut(&Value)) -> Result<Value>;

pub fn assemble(
    host: &Host<'_>,
    req: AssembleReq,
    dry_run: bool,
    render: Render<'_>,
) -> Result<Value> {
    let AssembleReq { dir, input } = req;
    validate(&input, host.defaults.max_shots)?;
    let project = Project::open(&dir, Access::Read)?;
    let dir = project.dir.clone();
    let project_id = project.meta.id.clone();
    drop(project);
    let aid = assemble_id_of(&input);
    let items = items_for(&input, &project_id, &aid);
    if dry_run {
        let plan: Vec<Value> = items
            .iter()
            .map(|i| {
                json!({"label": i.label, "request_id": i.request_id,
                "kind": i.spec.kind.as_str(), "provider": i.spec.provider,
                "model": i.spec.model, "params": i.spec.params})
            })
            .collect();
        return Ok(json!({"dry_run": true, "would": {"command": "assemble",
            "assemble_id": aid, "requests": plan, "titles": input.titles.len(),
            "render": input.render, "preset": input.preset}}));
    }
    let engine = (host.engine)()?;
    let tools = (host.tools)()?;
    let job = assemble_job(&aid);
    let (guard, cancel) = host
        .jobs
        .register(&job)
        .map_err(|e| ProjectError::BadInput(e.message))?;
    let tag = Arc::clone(&host.sink);
    let tagged: Sink = {
        let aid = aid.clone();
        Arc::new(move |mut ev: Value| {
            if let Some(o) = ev.as_object_mut() {
                o.entry("assemble_id").or_insert(json!(aid));
            }
            tag(ev)
        })
    };
    let existing = load_state(&dir, &aid)?;
    let mut st = match existing {
        Some(mut st) => {
            let next = serde_json::to_value(&input).unwrap_or(Value::Null);
            if st.project_id == project_id {
                if let Some(why) = conflict(&st.input, &next, st.timeline_built) {
                    return Err(Error::new(
                        "assemble_conflict",
                        format!("assemble id {aid} {why}"),
                    ));
                }
            }
            // A render made with other settings is not this call's render.
            if ["preset", "encoder", "out"]
                .iter()
                .any(|k| st.input[*k] != next[*k])
            {
                st.render = None;
            }
            st.input = next;
            st
        }
        None => State {
            schema: 1,
            assemble_id: aid.clone(),
            project_id: project_id.clone(),
            input: serde_json::to_value(&input).unwrap_or(Value::Null),
            updated: 0,
            status: "running".into(),
            stage: "submitting".into(),
            error: None,
            requests: items
                .iter()
                .map(|i| (i.label.clone(), i.request_id.clone()))
                .collect(),
            timeline_built: false,
            render: None,
        },
    };
    let resumed = st.updated != 0;
    st.status = "running".into();
    st.error = None;
    save_state(&dir, &mut st)?;
    tagged(
        json!({"event": "assemble.started", "shots": input.shots.len(),
        "narration": input.narration.is_some(), "resumed": resumed,
        "requests": st.requests}),
    );
    let run = Run {
        host,
        dir: &dir,
        input: &input,
        items: &items,
        engine: &engine,
        tools: &tools,
        sink: &tagged,
        cancel: &cancel,
        render,
    };
    let result = run.run(&mut st);
    drop(guard);
    match result {
        Ok(v) => {
            st.status = "done".into();
            st.stage = "done".into();
            save_state(&dir, &mut st)?;
            tagged(json!({"event": "assemble.done", "result": v}));
            Ok(v)
        }
        Err(e) => {
            let code = e.code(host.engine_id);
            let message = e.to_string();
            let cancelled = code == "cancelled" || code == "render_cancelled";
            st.status = if cancelled { "cancelled" } else { "failed" }.into();
            st.error = Some(json!({"code": code, "message": message}));
            // The run's own failure is what the caller must see.
            let _ = save_state(&dir, &mut st);
            tagged(json!({"event": "assemble.failed", "code": code, "message": message}));
            Err(e)
        }
    }
}

struct Run<'a, 'h> {
    host: &'a Host<'h>,
    dir: &'a Path,
    input: &'a AssembleInput,
    items: &'a [Item],
    engine: &'a Path,
    tools: &'a MediaTools,
    sink: &'a Sink,
    cancel: &'a Arc<AtomicBool>,
    render: Render<'a>,
}

impl Run<'_, '_> {
    fn run(&self, st: &mut State) -> Result<Value> {
        if !st.timeline_built {
            self.generate_and_build(st)?;
        }
        let mut out = json!({"status": "assembled", "assemble_id": st.assemble_id});
        if self.input.render {
            out["render"] = self.render_timeline(st)?;
        }
        Ok(out)
    }

    fn generate_and_build(&self, st: &mut State) -> Result<()> {
        let cancelled = || Error::new("cancelled", "assemble cancelled");
        let sink = self.sink;
        let orch = self.host.orchestrator(self.dir, self.engine, sink);
        orch.ensure_ready()?;
        // Validate every spec against the engine's model catalog before any job exists.
        for it in self.items {
            orch.check_spec(&it.spec).map_err(ClientError::from)?;
        }
        // Submit in order; a rejected spec stops further submissions. Submitting a
        // request id that already exists never creates a second job.
        for it in self.items {
            if self.cancel.load(Ordering::SeqCst) {
                return Err(cancelled());
            }
            orch.submit(&it.spec, Some(&it.request_id))?;
        }
        st.stage = "waiting".into();
        save_state(self.dir, st)?;
        let opts = self.host.wait_options(self.input.poll_ms, self.cancel);
        let results: Vec<Result<Vec<ImportRecord>>> = std::thread::scope(|scope| {
            let handles: Vec<_> = self
                .items
                .iter()
                .map(|it| {
                    let orch = &orch;
                    let opts = &opts;
                    scope.spawn(move || -> Result<Vec<ImportRecord>> {
                        let job = orch.wait(&it.request_id, opts)?;
                        // Acknowledged only after the timeline holds the whole run.
                        let records = orch.import_unacked(&it.request_id)?;
                        orch.record_cost(&job.job_id, job.est_usd, job.actual_usd)?;
                        let rec = records
                            .first()
                            .ok_or_else(|| Error::new("import_failed", "job returned no assets"))?;
                        sink(json!({"event": "import.done", "item": it.label,
                            "request_id": it.request_id, "job_id": rec.job_id,
                            "path": rec.media_rel, "blake3": rec.blake3,
                            "needs_probe": rec.needs_probe}));
                        Ok(records)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err(Error::new("internal", "import worker panicked")))
                })
                .collect()
        });
        let mut records = Vec::with_capacity(results.len());
        for (n, r) in results.into_iter().enumerate() {
            records.push(r.map_err(|e| {
                Error::new(
                    &e.code(self.host.engine_id),
                    format!("{}: {e}", self.items[n].label),
                )
            })?);
        }
        st.stage = "building".into();
        save_state(self.dir, st)?;
        self.build_timeline(&records)?;
        st.timeline_built = true;
        save_state(self.dir, st)?;
        orch.ack_imports(records.into_iter().flatten().collect())?;
        let _ = orch.flush_acks();
        Ok(())
    }

    /// Builds V1, the narration and the titles from each item's first asset.
    fn build_timeline(&self, records: &[Vec<ImportRecord>]) -> Result<()> {
        let tracks = self.host.tracks;
        let input = self.input;
        let mut project = Project::open(self.dir, Access::Write)?;
        let base = short_hash(&[&project.meta.id, &assemble_id_of(input)], 8);
        let first_of = |n: usize| records.get(n).and_then(|r| r.first());
        let mut first_clip: Option<String> = None;
        let mut added_clips = 0usize;
        for (n, it) in self.items.iter().enumerate() {
            let (Some(shot), Some(rec)) = (it.shot, first_of(n)) else {
                continue;
            };
            let s = &input.shots[shot];
            let id = format!("asm-{base}-v{shot}");
            let clip = place::video_clip(
                &mut project,
                self.tools,
                &asset(rec, s.kind),
                s.duration_s,
                &id,
                self.cancel,
            )?;
            if place::append_video(&mut project, tracks.video, clip)? {
                added_clips += 1;
            }
            first_clip.get_or_insert(id);
        }
        for (n, it) in self.items.iter().enumerate() {
            if it.shot.is_some() {
                continue;
            }
            let Some(rec) = first_of(n) else {
                continue;
            };
            let info = place::register(&mut project, self.tools, &asset(rec, MediaKind::Voice))?;
            place::place_narration(
                &mut project,
                tracks.narration,
                &info,
                &format!("asm-{base}-n"),
                Some(Ticks(0)),
                first_clip.as_deref(),
                input.duck_db.unwrap_or(self.host.defaults.duck_db),
            )?;
        }
        let fps = project.meta.fps;
        for (n, t) in input.titles.iter().enumerate() {
            let id = format!("asm-{base}-t{n}");
            if project.timeline().find_title(&id).is_some() {
                continue;
            }
            let frames = |s: f64| fps.ticks_to_frame(secs_to_ticks(s));
            project.edit(Action::AddTitle {
                track_id: self.host.title_track.into(),
                clip: OverlayClip {
                    id,
                    start_frame: frames(t.start_s),
                    frames: frames(t.duration_s).max(1),
                    template: t.template.clone(),
                    fade_in_frames: frames(t.fade_in_s),
                    fade_out_frames: frames(t.fade_out_s),
                },
            })?;
        }
        (self.sink)(json!({"event": "timeline.built", "video_clips": project
            .timeline().video_tracks.iter().map(|t| t.clips.len()).sum::<usize>(),
            "added_clips": added_clips, "titles": input.titles.len(),
            "total_frames": project.timeline().total_frames(),
            "revision": project.revision_summary()}));
        Ok(())
    }

    fn render_timeline(&self, st: &mut State) -> Result<Value> {
        st.stage = "rendering".into();
        save_state(self.dir, st)?;
        let name = self
            .input
            .out
            .clone()
            .unwrap_or_else(|| format!("final-{}", short_hash(&[&st.assemble_id], 8)));
        let stem = render::sanitize_out_name(&name)?;
        let final_path = self.dir.join("renders").join(format!("{stem}.mp4"));
        if let Some(prior) = st.render.clone().filter(|_| final_path.is_file()) {
            return Ok(prior);
        }
        if self.cancel.load(Ordering::SeqCst) {
            return Err(Error::new("cancelled", "assemble cancelled"));
        }
        let job = render_job(&assemble_job(&st.assemble_id));
        let sink = self.sink;
        let report = (self.render)(
            RenderCall {
                dir: self.dir,
                preset: &self.input.preset,
                encoder: self.input.encoder.as_deref().unwrap_or("auto"),
                out: &stem,
                job: &job,
            },
            &mut |ev| {
                sink(json!({"event": "render.progress", "frame": ev["frame"],
                    "out_time_ms": ev["out_time_ms"], "total_ms": ev["total_ms"]}))
            },
        )?;
        st.render = Some(report.clone());
        save_state(self.dir, st)?;
        Ok(report)
    }
}

/// The assemble state and request journal of one run, or of every run; never calls the engine.
pub fn assemble_status(dir: &Path, aid: Option<&str>) -> Result<Value> {
    let project = Project::open(dir, Access::Read)?;
    let dir = project.dir.clone();
    let journal = Journal::open(&dir).read()?;
    let describe = |st: &State| {
        let reqs: Vec<Value> = st
            .requests
            .iter()
            .map(|(label, rid)| {
                let e = journal.requests.get(rid);
                json!({"item": label, "request_id": rid,
                    "state": e.map(|e| e.state), "job_id": e.and_then(|e| e.job_id.clone()),
                    "imported": journal.imported(rid)})
            })
            .collect();
        // The stored render can name a file that is gone (renders are not bundled, or the
        // user deleted it); resume re-renders in that case, so report it plainly.
        let render_exists = st
            .render
            .as_ref()
            .and_then(|r| r["output"].as_str())
            .is_some_and(|p| Path::new(p).is_file());
        json!({"assemble_id": st.assemble_id, "status": st.status, "stage": st.stage,
            "error": st.error, "timeline_built": st.timeline_built, "render": st.render,
            "render_exists": render_exists,
            "requests": reqs, "updated": st.updated})
    };
    if let Some(aid) = aid {
        if !valid_id(aid) {
            return Err(Error::bad("bad assemble_id"));
        }
        let st = load_state(&dir, aid)?
            .ok_or_else(|| Error::new("not_found", format!("no assemble {aid} in this project")))?;
        return Ok(describe(&st));
    }
    let mut all = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir.join("imports")) {
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.starts_with("assemble-") && n.ends_with(".json"))
            .collect();
        names.sort();
        for n in names {
            let id = n.trim_start_matches("assemble-").trim_end_matches(".json");
            if let Some(st) = load_state(&dir, id)? {
                all.push(describe(&st));
            }
        }
    }
    Ok(json!({"assembles": all}))
}

/// Stops a running assemble and its render; with `request_id`, a running generate instead.
pub fn cancel(host: &Host<'_>, params: &Value) -> Result<Value> {
    if params["request_id"].is_string() {
        return cancel_request(host, params);
    }
    let job = if let Some(id) = params["assemble_id"].as_str() {
        assemble_job(id)
    } else if let Some(j) = params["job"].as_str() {
        j.to_string()
    } else {
        return Err(Error::bad("missing param: assemble_id"));
    };
    let assemble_cancelled = host.jobs.cancel(&job);
    // An assemble in its render stage runs the render as a nested job; stop it too.
    let render_cancelled = host.jobs.cancel(&render_job(&job));
    Ok(json!({"job": job, "cancelled": assemble_cancelled || render_cancelled}))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Resume depends on these ids: a changed one buys the shot again.
    #[test]
    fn request_ids_depend_on_project_and_assemble_not_on_render_choices() {
        let input: AssembleInput = serde_json::from_value(json!({
            "prompt": "p", "preset": "youtube",
            "shots": [{"kind": "video", "duration_s": 5.0, "provider": "a", "model": "m"}],
        }))
        .unwrap();
        let mut rendered = input.clone();
        rendered.preset = "reels".into();
        rendered.render = true;
        assert_eq!(assemble_id_of(&input), assemble_id_of(&rendered));
        let items = items_for(&input, "project", "run");
        let again = items_for(&rendered, "project", "run");
        assert_eq!(items[0].request_id, again[0].request_id);
        assert_eq!(items[0].spec, again[0].spec);
        assert_eq!(items[0].spec.params, json!({"duration": 5}));
        assert_ne!(
            items[0].request_id,
            items_for(&input, "other", "run")[0].request_id
        );
    }

    // The engine is absent: a call that tried to generate again would fail.
    #[test]
    fn a_built_assemble_takes_new_render_choices_without_buying_again() {
        use crate::host::Defaults;
        use rightkit_job_queue::InlineCancelRegistry;
        use rightkit_timeline::Fps;
        use rightkit_video_project::place::Tracks;
        use std::cell::Cell;
        use std::time::Duration;

        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        Project::init(&dir, None, Fps::new(30, 1).unwrap()).unwrap();
        let project = Project::open(&dir, Access::Read).unwrap();
        let (dir, project_id) = (project.dir.clone(), project.meta.id.clone());
        drop(project);
        std::fs::create_dir_all(dir.join("imports")).unwrap();
        std::fs::create_dir_all(dir.join("renders")).unwrap();
        let first: AssembleInput = serde_json::from_value(json!({
            "prompt": "p", "preset": "youtube", "out": "cut",
            "shots": [{"kind": "video", "duration_s": 5.0, "provider": "a", "model": "m"}],
        }))
        .unwrap();
        let aid = assemble_id_of(&first);
        let mut st = State {
            schema: 1,
            assemble_id: aid.clone(),
            project_id,
            input: serde_json::to_value(&first).unwrap(),
            updated: 0,
            status: "done".into(),
            stage: "done".into(),
            error: None,
            requests: BTreeMap::new(),
            timeline_built: true,
            render: None,
        };
        save_state(&dir, &mut st).unwrap();

        let engine = || -> Result<PathBuf> { Ok(PathBuf::from("absent")) };
        let tools = || -> Result<MediaTools> {
            Ok(MediaTools {
                ffmpeg: PathBuf::from("absent"),
                ffprobe: PathBuf::from("absent"),
            })
        };
        let jobs = InlineCancelRegistry::new();
        let sink: Sink = Arc::new(|_| {});
        let host = Host {
            consumer: "host",
            engine_id: "engine",
            engine_name: "Engine",
            engine: &engine,
            tools: &tools,
            tracks: Tracks {
                video: "V1",
                narration: "A1",
                music: "M1",
            },
            title_track: "T1",
            defaults: Defaults {
                still_s: 3.0,
                duck_db: 12.0,
                gain_db: 24.0,
                poll_ms: 10,
                wait_timeout: Duration::from_secs(1),
                max_shots: 1,
            },
            jobs: &jobs,
            sink,
        };
        let renders = Cell::new(0);
        let render = |call: RenderCall<'_>, _: &mut dyn FnMut(&Value)| -> Result<Value> {
            renders.set(renders.get() + 1);
            std::fs::write(call.dir.join("renders").join("cut.mp4"), b"x").unwrap();
            Ok(json!({"preset": call.preset}))
        };
        let run = |input: AssembleInput| {
            let req = AssembleReq {
                dir: dir.clone(),
                input,
            };
            assemble(&host, req, false, &render)
        };

        let mut wanted = first.clone();
        wanted.render = true;
        assert_eq!(run(wanted.clone()).unwrap()["render"]["preset"], "youtube");
        wanted.preset = "reels".into();
        assert_eq!(run(wanted.clone()).unwrap()["render"]["preset"], "reels");
        assert_eq!(renders.get(), 2);

        wanted.assemble_id = Some(aid);
        wanted.prompt = "another".into();
        let refused = run(wanted).unwrap_err();
        assert_eq!(refused.code("engine"), "assemble_conflict");
    }
}
