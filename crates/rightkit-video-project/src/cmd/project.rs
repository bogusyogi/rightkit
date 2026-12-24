//! `project.init`, `project.show`, `source.add`, `edit`, `undo` and `redo`, and the parser of
//! their params and of `render`'s. The host runs `render` itself and supplies what only it knows
//! about `project.show` and `edit` through [`ProjectHost`].

use std::path::{Path, PathBuf};

use rightkit_engine_host::env::Env;
use rightkit_timeline::{Action, Fps};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::{bad, media_tools, parse_fps};
use crate::source::add_source_progress;
use crate::{Access, EditOutcome, Project, ProjectError};

pub trait ProjectHost {
    /// Adds the host's own fields to a `project.show` reply.
    fn extend_show(&self, shown: &mut Value, project: &Project) -> Result<(), ProjectError>;
    /// Refuses, before it is applied, an edit the host's rules do not allow.
    fn check_edit(&self, project: &Project, action: &Action) -> Result<(), ProjectError>;
}

/// A fully parsed request.
#[derive(Debug)]
pub enum Request {
    Init {
        dir: PathBuf,
        name: Option<String>,
        fps: Fps,
    },
    Show {
        dir: PathBuf,
    },
    SourceAdd {
        dir: PathBuf,
        file: PathBuf,
        reference: bool,
    },
    Edit {
        dir: PathBuf,
        action: Box<Action>,
        expect_cursor: Option<usize>,
    },
    Undo {
        dir: PathBuf,
        expect_cursor: Option<usize>,
    },
    Redo {
        dir: PathBuf,
        expect_cursor: Option<usize>,
    },
    Render {
        dir: PathBuf,
        preset: String,
        encoder: String,
        out: Option<String>,
        job: Option<String>,
        timeout_secs: Option<u64>,
    },
}

impl Request {
    /// Parses the `params` of one of the methods named by the variants.
    pub fn from_method(method: &str, params: &Value) -> Result<Self, ProjectError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct P {
            dir: Option<PathBuf>,
            name: Option<String>,
            fps: Option<Value>,
            file: Option<PathBuf>,
            reference: Option<bool>,
            action: Option<Value>,
            /// Optional batch of actions applied as one revision (Action::Batch).
            actions: Option<Vec<Value>>,
            /// A batch revision's label, recorded by callers.
            #[serde(rename = "label")]
            _label: Option<String>,
            expect_cursor: Option<usize>,
            preset: Option<String>,
            encoder: Option<String>,
            out: Option<String>,
            job: Option<String>,
            timeout_secs: Option<u64>,
            /// Read by the caller, which passes it to [`execute`].
            #[serde(rename = "dry_run")]
            _dry_run: Option<bool>,
        }
        let empty = json!({});
        let p: P = serde_json::from_value(if params.is_null() {
            empty
        } else {
            params.clone()
        })
        .map_err(|e| bad(format!("invalid params: {e}")))?;
        let dir = || p.dir.clone().ok_or_else(|| bad("missing param: dir"));
        Ok(match method {
            "project.init" => Request::Init {
                dir: dir()?,
                name: p.name.clone(),
                fps: match &p.fps {
                    None => parse_fps("30")?,
                    Some(Value::Number(n)) => parse_fps(&n.to_string())?,
                    Some(Value::String(s)) => parse_fps(s)?,
                    Some(_) => return Err(bad("fps must be a number or string")),
                },
            },
            "project.show" => Request::Show { dir: dir()? },
            "source.add" => Request::SourceAdd {
                dir: dir()?,
                file: p.file.clone().ok_or_else(|| bad("missing param: file"))?,
                reference: p.reference.unwrap_or(false),
            },
            "edit" => Request::Edit {
                dir: dir()?,
                action: Box::new(match (p.action.clone(), p.actions.clone()) {
                    (Some(a), None) => serde_json::from_value::<Action>(a)
                        .map_err(|e| bad(format!("invalid action: {e}")))?,
                    (None, Some(list)) => {
                        if list.is_empty() {
                            return Err(bad("edit actions must not be empty"));
                        }
                        let mut actions = Vec::with_capacity(list.len());
                        for a in list {
                            actions.push(
                                serde_json::from_value::<Action>(a)
                                    .map_err(|e| bad(format!("invalid action: {e}")))?,
                            );
                        }
                        Action::Batch { actions }
                    }
                    _ => return Err(bad("edit needs exactly one of action|actions")),
                }),
                expect_cursor: p.expect_cursor,
            },
            "undo" => Request::Undo {
                dir: dir()?,
                expect_cursor: p.expect_cursor,
            },
            "redo" => Request::Redo {
                dir: dir()?,
                expect_cursor: p.expect_cursor,
            },
            "render" => Request::Render {
                dir: dir()?,
                preset: p
                    .preset
                    .clone()
                    .ok_or_else(|| bad("missing param: preset"))?,
                encoder: p.encoder.clone().unwrap_or_else(|| "auto".into()),
                out: p.out.clone(),
                job: p.job.clone(),
                timeout_secs: p.timeout_secs,
            },
            other => return Err(bad(format!("unknown method {other}"))),
        })
    }
}

/// A dry run reads without the project lock and can save nothing.
pub fn open_mode(dry_run: bool) -> Access {
    if dry_run {
        Access::Read
    } else {
        Access::Write
    }
}

fn stale_note(p: &Project) -> Value {
    match p.recovered_stale_lock() {
        Some(o) => json!({"pid": o.pid, "hostname": o.hostname, "started": o.started}),
        None => Value::Null,
    }
}

/// Runs every request but `render`, which is refused. `source.add` reports its phases to
/// `progress`.
pub fn execute(
    request: Request,
    env: &Env,
    host: &dyn ProjectHost,
    dry_run: bool,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, ProjectError> {
    match request {
        Request::Init { dir, name, fps } => {
            if dry_run {
                let status = Project::plan_init(&dir, fps)?;
                return Ok(json!({
                    "dry_run": true,
                    "would": {"command": "project.init", "status": status.as_str(), "dir": dir.display().to_string(), "fps": fps},
                }));
            }
            let (status, meta) = Project::init(&dir, name.as_deref(), fps)?;
            Ok(
                json!({"status": status.as_str(), "project": {"id": meta.id, "name": meta.name, "fps": meta.fps, "created": meta.created}, "dir": dir.display().to_string()}),
            )
        }
        Request::Show { dir } => {
            let p = Project::open(&dir, Access::Read)?;
            let mut shown = p.show();
            host.extend_show(&mut shown, &p)?;
            Ok(shown)
        }
        Request::SourceAdd {
            dir,
            file,
            reference,
        } => {
            let tools = media_tools(env)?;
            let mut p = Project::open(&dir, open_mode(dry_run))?;
            let file_name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.display().to_string());
            let r = add_source_progress(
                &mut p,
                &tools,
                &file,
                reference,
                dry_run,
                &mut |phase, fraction| {
                    progress(&json!({
                        "event": "source.add.progress",
                        "file": file_name,
                        "phase": phase,
                        "fraction": fraction,
                    }));
                },
            )?;
            let mut out = json!({
                "status": r.status,
                "source": {
                    "id": r.id,
                    "duration": r.info.duration,
                    "video": r.info.video,
                    "has_audio": r.info.has_audio,
                    "fps": r.fps.map(|(n, d)| json!({"num": n, "den": d})),
                    "mode": r.mode,
                    "path": r.path,
                    "size": r.size,
                },
                "revision": p.revision_summary(),
                "recovered_stale_lock": stale_note(&p),
            });
            if dry_run {
                out["dry_run"] = json!(true);
            }
            Ok(out)
        }
        Request::Edit {
            dir,
            action,
            expect_cursor,
        } => {
            let mut p = Project::open(&dir, open_mode(dry_run))?;
            if let Some(expected) = expect_cursor {
                let actual = p.cursor();
                // Retry safety: when the identical head action already landed at
                // expected+1, fall through so apply reports already_applied.
                if actual != expected && !(actual == expected + 1 && p.last_action_matches(&action))
                {
                    return Err(ProjectError::CursorMismatch { expected, actual });
                }
            }
            host.check_edit(&p, &action)?;
            let outcome = if dry_run {
                p.apply(*action)?
            } else {
                p.edit(*action)?
            };
            let mut out = json!({
                "status": outcome.as_str(),
                "seq": match outcome { EditOutcome::Recorded(s) => json!(s), _ => Value::Null },
                "revision": p.revision_summary(),
                "total_frames": p.timeline().total_frames(),
                "recovered_stale_lock": stale_note(&p),
            });
            if dry_run {
                out["dry_run"] = json!(true);
            }
            Ok(out)
        }
        Request::Undo { dir, expect_cursor } => step(&dir, dry_run, expect_cursor, true),
        Request::Redo { dir, expect_cursor } => step(&dir, dry_run, expect_cursor, false),
        Request::Render { .. } => Err(bad("render is run by the host")),
    }
}

fn step(
    dir: &Path,
    dry_run: bool,
    expect_cursor: Option<usize>,
    undo: bool,
) -> Result<Value, ProjectError> {
    let mut p = Project::open(dir, open_mode(dry_run))?;
    let changed = match (undo, dry_run) {
        (true, true) => p.undo_in_memory(expect_cursor)?,
        (true, false) => p.undo(expect_cursor)?,
        (false, true) => p.redo_in_memory(expect_cursor)?,
        (false, false) => p.redo(expect_cursor)?,
    };
    let status = match (undo, changed) {
        (true, true) => "undone",
        (true, false) => "already_undone",
        (false, true) => "redone",
        (false, false) => "already_redone",
    };
    let mut out = json!({
        "status": status,
        "revision": p.revision_summary(),
        "total_frames": p.timeline().total_frames(),
        "recovered_stale_lock": stale_note(&p),
    });
    if dry_run {
        out["dry_run"] = json!(true);
    }
    Ok(out)
}
