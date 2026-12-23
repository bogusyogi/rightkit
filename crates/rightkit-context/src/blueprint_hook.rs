//! `blueprint hook`: the graph lines an agent hook event delivers, and the mode that gates them.

use crate::hook_files::{patch_files, repo_root, work_id_for};
use crate::modes::read_hook_payload;
use crate::modes::{self, DispatchOutcome};
use rightkit_repo_graph::hook::{
    Event, HookDirs, HookInput, HookRequest, Mode, QualificationReport, Wire,
};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn dirs() -> HookDirs {
    HookDirs::new(&rightkit_context_runtime::cli::state_root())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

pub fn measures() -> Value {
    dirs().measures()
}

fn flag(words: &[String], name: &str) -> Option<String> {
    let inline = format!("{name}=");
    words.iter().enumerate().find_map(|(index, word)| {
        if word == name {
            words.get(index + 1).cloned()
        } else {
            word.strip_prefix(&inline).map(str::to_owned)
        }
    })
}

fn edit_payloads(event: Event, payload: Value, cwd: &Path) -> Vec<Value> {
    if event != Event::PostEdit || HookInput::from_value(&payload).file.is_some() {
        return vec![payload];
    }
    let files = payload
        .get("tool_input")
        .and_then(|input| input.get("command"))
        .and_then(Value::as_str)
        .map(patch_files)
        .unwrap_or_default();
    if files.is_empty() {
        return vec![payload];
    }
    files
        .into_iter()
        .map(|file| {
            let path = Path::new(&file);
            let absolute = if path.is_absolute() {
                file.clone()
            } else {
                cwd.join(path).to_string_lossy().into_owned()
            };
            let mut copy = payload.clone();
            if let Some(input) = copy.get_mut("tool_input").and_then(Value::as_object_mut) {
                input.insert("file_path".to_owned(), Value::String(absolute));
            }
            copy
        })
        .collect()
}

const fn context_event(event: Event) -> Option<&'static str> {
    match event {
        Event::PostEdit | Event::PostBash => Some("PostToolUse"),
        Event::PromptSubmit => Some("UserPromptSubmit"),
        Event::SessionStart => Some("SessionStart"),
        _ => None,
    }
}

struct Delivered {
    ids: Vec<String>,
    texts: Vec<String>,
    through: u64,
}

fn delivered_lines(root: &Path, event: Event, session: &str, work_id: &str) -> Option<Delivered> {
    let query = vec![
        "deliver".to_owned(),
        "--session".to_owned(),
        session.to_owned(),
        "--work".to_owned(),
        work_id.to_owned(),
        "--event".to_owned(),
        event.as_str().to_owned(),
    ];
    let answer = modes::hook_blueprint(root, query)?;
    if answer.get("gated").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let lines = answer.get("lines").and_then(Value::as_array)?;
    let mut delivered = Delivered {
        ids: Vec::new(),
        texts: Vec::new(),
        through: answer
            .get("throughSeq")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    };
    for line in lines {
        let id = line.get("event_id").and_then(Value::as_str)?;
        let text = line.get("text").and_then(Value::as_str)?;
        delivered.ids.push(id.to_owned());
        delivered.texts.push(text.to_owned());
    }
    (!delivered.ids.is_empty()).then_some(delivered)
}

fn confirm_delivery(root: &Path, session: &str, delivered: &Delivered) {
    let mut query = vec![
        "confirm".to_owned(),
        "--subscriber".to_owned(),
        session.to_owned(),
        "--through".to_owned(),
        delivered.through.to_string(),
    ];
    for id in &delivered.ids {
        query.push("--shown".to_owned());
        query.push(id.clone());
    }
    modes::hook_blueprint(root, query);
}

fn settings_documents(root: &Path) -> Vec<Value> {
    let mut files = vec![
        root.join(".claude").join("settings.json"),
        root.join(".claude").join("settings.local.json"),
    ];
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        files.push(PathBuf::from(home).join(".claude").join("settings.json"));
    }
    files
        .iter()
        .filter_map(|path| std::fs::read(path).ok())
        .filter_map(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .collect()
}

fn mode_command(words: &[String]) -> DispatchOutcome {
    let dirs = dirs();
    if let Some(word) = words.first() {
        let Some(mode) = Mode::parse(word) else {
            return DispatchOutcome::UserError(
                "blueprint hook mode takes off, shadow or managed".into(),
            );
        };
        if let Err(error) = dirs.set_mode(mode) {
            return DispatchOutcome::InternalError(format!("write hook mode: {error}"));
        }
    }
    println!(
        "{}",
        json!({
            "mode": dirs.requested_mode().as_str(),
            "effective_mode": dirs.effective_mode().as_str(),
            "managed_qualified": dirs.qualified(),
        })
    );
    DispatchOutcome::Ok
}

fn qualify_command(words: &[String]) -> DispatchOutcome {
    let Some(path) = words.first() else {
        return DispatchOutcome::UserError("blueprint hook qualify requires <report.json>".into());
    };
    let report = std::fs::read(path)
        .map_err(|error| format!("read {path}: {error}"))
        .and_then(|bytes| {
            serde_json::from_slice::<QualificationReport>(&bytes)
                .map_err(|error| format!("parse {path}: {error}"))
        });
    let report = match report {
        Ok(report) => report,
        Err(error) => return DispatchOutcome::UserError(error),
    };
    match dirs().record_qualification(&report) {
        Ok(()) => {
            println!("{}", json!({"qualified": true, "failures": []}));
            DispatchOutcome::Ok
        }
        Err(failures) => {
            println!("{}", json!({"qualified": false, "failures": failures}));
            DispatchOutcome::Exit(crate::EXIT_USER_ERROR)
        }
    }
}

fn run_event(words: &[String]) -> DispatchOutcome {
    let dirs = dirs();
    if dirs.effective_mode() == Mode::Off {
        return DispatchOutcome::Ok;
    }
    let wire = flag(words, "--wire").and_then(|value| Wire::parse(&value));
    let event = flag(words, "--event").and_then(|value| Event::parse(&value));
    let (Some(wire), Some(event)) = (wire, event) else {
        return DispatchOutcome::Ok;
    };
    let payload = read_hook_payload();
    let cwd = payload
        .get("cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok());
    let Some(cwd) = cwd else {
        return DispatchOutcome::Ok;
    };
    let root = repo_root(&cwd);
    let session = HookInput::from_value(&payload).session;
    let work_id = work_id_for(&root, &session);
    let agent = wire.as_str().to_owned();
    let settings = settings_documents(&root);
    let mut last = None;
    for payload in edit_payloads(event, payload, &cwd) {
        let target = root.clone();
        let refresh_work = (session.clone(), agent.clone(), work_id.clone());
        let request = HookRequest {
            wire,
            event,
            payload,
            settings: settings.clone(),
            repo_root: root.clone(),
            now_ms: now_ms(),
            refresh: Arc::new(move |file: &str| {
                let (session, agent, work_id) = &refresh_work;
                modes::hook_refresh(
                    &target,
                    file,
                    &modes::HookWork {
                        session,
                        agent,
                        work_id,
                    },
                )
            }),
        };
        last = Some(dirs.dispatch_guarded(&request));
    }
    let Some(result) = last else {
        return DispatchOutcome::Ok;
    };
    if let Some(output) = result.output {
        println!("{output}");
        return DispatchOutcome::Ok;
    }
    let Some(name) = context_event(event) else {
        return DispatchOutcome::Ok;
    };
    if session.is_empty() || dirs.effective_mode() != Mode::Managed {
        return DispatchOutcome::Ok;
    }
    let Some(delivered) = delivered_lines(&root, event, &session, &work_id) else {
        return DispatchOutcome::Ok;
    };
    let output = json!({
        "hookSpecificOutput": {
            "hookEventName": name,
            "additionalContext": delivered.texts.join("\n"),
        }
    });
    println!("{output}");
    if std::io::stdout().flush().is_ok() {
        confirm_delivery(&root, &session, &delivered);
    }
    DispatchOutcome::Ok
}

pub fn run(words: &[String]) -> DispatchOutcome {
    match words.first().map(String::as_str) {
        Some("mode") => mode_command(&words[1..]),
        Some("qualify") => qualify_command(&words[1..]),
        _ => run_event(words),
    }
}
