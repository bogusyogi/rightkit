//! The wire methods of a generation host: routing, parameters, dry-run replies and the job a
//! running command registers so it can be cancelled.
//!
//! The engine's own methods are prefixed with [`Host::engine_id`] (`<id>.status`, `.models`,
//! `.jobs`, `.recover`, `.cancel`). The others are `assets.list`, `assets.place`, `assets.relink`,
//! `broll.cover_silence`, `generated-source.import`, `generated-source.regenerate`, `generate`,
//! `assemble`, `assemble.status` and `assemble.cancel`.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use rightkit_video_project::render::next_job_id;
use rightkit_video_project::{MediaTools, ProjectError};
use serde_json::{json, Value};

use crate::assemble::{assemble, assemble_status, cancel, AssembleReq, Render};
use crate::error::{Error, Result, WireError};
use crate::generate::{generate, generate_job, GenerateReq};
use crate::generated::import_generated_manifest;
use crate::host::Host;
use crate::library::{assets_list, assets_place, assets_relink, cover_silence};
use crate::recover::{cancel_request, jobs, recover};
use crate::regenerate::regenerate;
use crate::status::{models, status};

/// Finds a file's silences.
pub(crate) type Silences<'a> =
    &'a dyn Fn(&MediaTools, &Path, f64, i64, i64) -> Result<Vec<(i64, i64)>>;

/// What only the host can do for a command.
pub struct Hooks<'a> {
    /// Renders for an assemble.
    pub render: Render<'a>,
    /// A file's silences for `broll.cover_silence`: see [`crate::cover_silence`].
    pub silences: Silences<'a>,
}

/// Runs `method`; `None` when it is not one of this crate's. `dry_run` is the caller's flag,
/// which `params.dry_run` also sets. A dry run never submits a generation. The cancel methods
/// cancel either way: a host answers their dry run itself.
pub fn handle_method(
    host: &Host<'_>,
    hooks: &Hooks<'_>,
    method: &str,
    params: &Value,
    dry_run: bool,
) -> Option<std::result::Result<Value, WireError>> {
    let dry = rightkit_engine_host::is_dry_run(dry_run, params);
    dispatch(host, hooks, method, params, dry)
        .map_err(|e| e.wire(host.engine_id))
        .transpose()
}

/// Consent is a JSON `true` and nothing else.
fn asked(params: &Value, key: &str) -> bool {
    params[key].as_bool().unwrap_or(false)
}

fn dispatch(
    host: &Host<'_>,
    hooks: &Hooks<'_>,
    method: &str,
    params: &Value,
    dry: bool,
) -> Result<Option<Value>> {
    let dir_of = || {
        params["dir"]
            .as_str()
            .map(PathBuf::from)
            .ok_or_else(|| Error::bad("missing param: dir"))
    };
    let register = |job: &str| {
        host.jobs
            .register(job)
            .map_err(|e| Error::from(ProjectError::BadInput(e.message)))
    };
    let engine_method = method
        .strip_prefix(host.engine_id)
        .and_then(|rest| rest.strip_prefix('.'));
    Ok(Some(match (engine_method, method) {
        (Some("status"), _) => status(host, dry),
        (Some("models"), _) => models(host, dry)?,
        (Some("jobs"), _) => jobs(
            host,
            &dir_of()?,
            params["request_id"].as_str(),
            asked(params, "live"),
        )?,
        (Some("recover"), _) => recover(
            host,
            &dir_of()?,
            params["request_id"].as_str(),
            asked(params, "retry_failed"),
            dry,
        )?,
        (Some("cancel"), _) => cancel_request(host, params)?,
        (_, "assets.list") => assets_list(&dir_of()?, params["query"].as_str())?,
        (_, "assets.place") => assets_place(host, params, dry, &Arc::new(AtomicBool::new(false)))?,
        (_, "broll.cover_silence") => {
            let job = params["job"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(next_job_id);
            let (_guard, cancel) = register(&job)?;
            cover_silence(host, params, dry, &cancel, hooks.silences)?
        }
        (_, "assets.relink") => assets_relink(host, params, dry)?,
        (_, "generated-source.import") => {
            let manifest = params["manifest"]
                .as_str()
                .ok_or_else(|| Error::bad("missing param: manifest"))?;
            let dir = dir_of()?;
            if dry {
                json!({"dry_run": true, "would": {"command": "generated-source.import", "dir": dir, "manifest": manifest, "source": params["source"]}})
            } else {
                import_generated_manifest(
                    host,
                    &dir,
                    Path::new(manifest),
                    params["source"].as_str().map(Path::new),
                )?
            }
        }
        (_, "generated-source.regenerate") => {
            if dry {
                json!({"dry_run": true, "would": {"command": "generated-source.regenerate", "dir": params["dir"], "job_id": params["job_id"], "shot_id": params["shot_id"], "source": params["source"], "request_id": params["request_id"], "overrides": params["overrides"]}})
            } else {
                regenerate(host, params)?
            }
        }
        (_, "generate") => {
            let request = GenerateReq::from_params(params)?;
            // One wait per request id at a time: a second is refused before anything is asked.
            let (guard, cancel) = match &request.input.request_id {
                Some(id) => {
                    let (guard, cancel) = register(&generate_job(id))?;
                    (Some(guard), cancel)
                }
                None => (None, Arc::new(AtomicBool::new(false))),
            };
            let out = generate(host, request, dry, &cancel);
            drop(guard);
            out?
        }
        (_, "assemble") => assemble(host, AssembleReq::from_params(params)?, dry, hooks.render)?,
        (_, "assemble.status") => assemble_status(&dir_of()?, params["assemble_id"].as_str())?,
        (_, "assemble.cancel") => cancel(host, params)?,
        _ => return Ok(None),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::RenderCall;
    use crate::host::{Defaults, Sink};
    use rightkit_job_queue::InlineCancelRegistry;
    use rightkit_media_gen_client::{Journal, MediaKind, RequestEntry, RequestState};
    use rightkit_timeline::Fps;
    use rightkit_video_project::place::Tracks;
    use rightkit_video_project::Project;
    use std::cell::Cell;
    use std::time::Duration;

    /// A host whose engine is not there, so anything that tried to run it would fail. Returns the
    /// reply and how often the engine was looked for.
    fn call(
        jobs: &InlineCancelRegistry,
        method: &str,
        params: Value,
        dry_run: bool,
    ) -> (Option<std::result::Result<Value, WireError>>, u32) {
        let looked = Cell::new(0);
        let engine = || -> Result<PathBuf> {
            looked.set(looked.get() + 1);
            Ok(PathBuf::from("absent-engine"))
        };
        let tools = || -> Result<MediaTools> { Err(Error::new("no_tools", "no tools")) };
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
            jobs,
            sink,
        };
        let render = |_: RenderCall<'_>, _: &mut dyn FnMut(&Value)| -> Result<Value> {
            Err(Error::new("render", "not rendered here"))
        };
        let silences =
            |_: &MediaTools, _: &Path, _: f64, _: i64, _: i64| -> Result<Vec<(i64, i64)>> {
                Ok(Vec::new())
            };
        let hooks = Hooks {
            render: &render,
            silences: &silences,
        };
        let reply = handle_method(&host, &hooks, method, &params, dry_run);
        (reply, looked.get())
    }

    fn project(root: &Path) -> PathBuf {
        let dir = root.join("project");
        Project::init(&dir, None, Fps::new(30, 1).unwrap()).unwrap();
        dir
    }

    fn generate_params(dir: &Path, request_id: &str) -> Value {
        json!({"dir": dir, "kind": "video", "place": true,
            "input": {"provider": "p", "model": "m", "prompt": "a", "request_id": request_id}})
    }

    fn shots(count: usize) -> Value {
        let shot = json!({"kind": "video", "duration_s": 5.0, "provider": "p", "model": "m"});
        json!({"prompt": "a", "preset": "youtube", "shots": vec![shot; count]})
    }

    fn requests(dir: &Path) -> usize {
        Journal::open(dir).read().unwrap().requests.len()
    }

    // B-roll with no start can never be placed, so it must not be bought.
    #[test]
    fn a_placement_that_cannot_work_is_refused_before_the_engine() {
        let root = tempfile::tempdir().unwrap();
        let dir = project(root.path());
        let jobs = InlineCancelRegistry::new();
        let params = json!({"dir": dir, "kind": "broll", "place": true,
            "input": {"provider": "p", "model": "m", "prompt": "a"}});

        let (reply, looked) = call(&jobs, "generate", params, false);

        assert_eq!(reply.unwrap().unwrap_err().code(), "bad_input");
        assert_eq!(looked, 0);
        assert_eq!(requests(&dir), 0);
    }

    #[test]
    fn a_dry_run_submits_nothing() {
        let root = tempfile::tempdir().unwrap();
        let dir = project(root.path());
        let jobs = InlineCancelRegistry::new();
        let cases = [
            ("generate", generate_params(&dir, "r1")),
            ("assemble", json!({"dir": dir, "input": shots(1)})),
            ("engine.recover", json!({"dir": dir, "retry_failed": true})),
            (
                "generated-source.regenerate",
                json!({"dir": dir, "job_id": "j", "shot_id": "s"}),
            ),
            (
                "generated-source.import",
                json!({"dir": dir, "manifest": "m.json"}),
            ),
        ];
        for (method, params) in cases {
            let mut by_param = params.clone();
            by_param["dry_run"] = json!(true);
            for (params, flag) in [(params, true), (by_param, false)] {
                let reply = call(&jobs, method, params, flag).0.unwrap().unwrap();
                assert_eq!(reply["dry_run"], json!(true), "{method}");
            }
        }
        assert_eq!(requests(&dir), 0);
        assert!(jobs.get(&generate_job("r1")).is_none());
    }

    #[test]
    fn a_request_already_running_is_refused_before_the_engine_is_asked() {
        let root = tempfile::tempdir().unwrap();
        let dir = project(root.path());
        let jobs = InlineCancelRegistry::new();
        let _running = jobs.register(&generate_job("r1")).unwrap();
        let (reply, looked) = call(&jobs, "generate", generate_params(&dir, "r1"), false);
        assert!(reply.unwrap().is_err());
        assert_eq!(looked, 0);
        assert_eq!(requests(&dir), 0);
    }

    #[test]
    fn the_shot_limit_is_enforced_before_the_engine_is_asked() {
        let root = tempfile::tempdir().unwrap();
        let dir = project(root.path());
        let jobs = InlineCancelRegistry::new();
        let params = json!({"dir": dir, "input": shots(2)});
        let (reply, looked) = call(&jobs, "assemble", params, false);
        let error = reply.unwrap().unwrap_err();
        assert_eq!(error.code(), "bad_input");
        assert_eq!(error.message, "shots must hold 1 to 1 entries");
        assert_eq!(looked, 0);
    }

    #[test]
    fn a_refused_request_stays_refused_in_a_dry_run() {
        let root = tempfile::tempdir().unwrap();
        let dir = project(root.path());
        let failed = |id: &str| RequestEntry {
            request_id: id.into(),
            kind: MediaKind::Image,
            provider: "p".into(),
            model: "m".into(),
            prompt: "x".into(),
            params: json!({}),
            state: RequestState::Failed,
            job_id: None,
            error: None,
            created_at: 0,
            place: None,
        };
        Journal::open(&dir)
            .update(|d| {
                d.requests.insert("r".into(), failed("r"));
                d.requests.insert("r2".into(), failed("r2"));
                Ok(())
            })
            .unwrap();
        let jobs = InlineCancelRegistry::new();
        let params = json!({"dir": dir, "retry_failed": true});
        let reply = call(&jobs, "engine.recover", params, true)
            .0
            .unwrap()
            .unwrap();
        assert_eq!(reply["would"]["open_requests"], json!([]));
        let retry_ids: Vec<&str> = reply["would"]["retry_requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["request_id"].as_str().unwrap())
            .collect();
        assert_eq!(retry_ids, vec!["r", "r2"]);

        let single = json!({"dir": dir, "request_id": "r", "retry_failed": true});
        let single_reply = call(&jobs, "engine.recover", single, true)
            .0
            .unwrap()
            .unwrap();
        assert_eq!(single_reply["would"]["open_requests"], json!([]));
        let single_retry_ids: Vec<&str> = single_reply["would"]["retry_requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["request_id"].as_str().unwrap())
            .collect();
        assert_eq!(single_retry_ids, vec!["r"]);

        let no_retry = call(&jobs, "engine.recover", json!({"dir": dir}), true)
            .0
            .unwrap()
            .unwrap();
        assert_eq!(no_retry["would"]["open_requests"], json!([]));
        assert_eq!(no_retry["would"]["retry_requests"], json!([]));

        let journal = Journal::open(&dir).read().unwrap();
        assert_eq!(journal.requests["r"].state, RequestState::Failed);
        assert_eq!(journal.requests["r2"].state, RequestState::Failed);
    }

    #[test]
    fn only_a_json_true_is_consent() {
        for params in [
            json!({}),
            json!({"retry_failed": "true"}),
            json!({"retry_failed": 1}),
        ] {
            assert!(!asked(&params, "retry_failed"), "{params}");
        }
        assert!(asked(&json!({"retry_failed": true}), "retry_failed"));
    }

    #[test]
    fn a_method_that_is_not_this_crates_is_left_to_the_host() {
        let jobs = InlineCancelRegistry::new();
        for method in ["render", "engine", "engine.nope", "other.status"] {
            assert!(
                call(&jobs, method, json!({}), false).0.is_none(),
                "{method}"
            );
        }
    }
}
