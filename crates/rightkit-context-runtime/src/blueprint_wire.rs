use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_child_process::{run_git_read, CaptureOptions};
use rightkit_repo_graph::change_baseline::ProblemInputs;
use rightkit_repo_graph::diagnostic_problem::{AnalysisStatus, Problem};
use rightkit_repo_graph::sensor_key::digest_parts;
use rightkit_repo_graph::shared_regression::WorkItem;
use rightkit_repo_graph::suppression_detect::{
    detect_added_lines, detect_config_edits, detect_deleted_tests, ChangedLine, DetectedSuppression,
};
use rightkit_repo_graph::work_condition::{Condition, PassVerdict, Waiver};
use rightkit_repo_graph::work_store::WAIVER_AUTHORITY;
use serde_json::{json, Value};

use crate::blueprint_delivery::{
    effective_hook_mode, suppression_receipt_lines, work_store_path, AnalysisRequest,
    BlueprintDelivery, ChangeStart, DeliverRequest, DEFAULT_WINDOW_MS,
};
use crate::blueprint_reads::{self, flag};
use crate::sensor_parse::relative_path;

const HOOK_BATCH: usize = 24;
const MAX_TRACKED_BYTES: usize = 1024 * 1024;
const GIT_SHOW_DEADLINE: Duration = Duration::from_secs(5);
const RECEIPT_FILE: &str = "suppression-receipts.jsonl";

struct Pending {
    change_id: String,
    work_id: String,
    session: String,
}

#[derive(Default)]
struct Tracker {
    known: BTreeMap<String, Vec<Problem>>,
    contents: BTreeMap<String, String>,
    pending: BTreeMap<String, Vec<Pending>>,
    epochs: BTreeMap<String, u64>,
    sequence: u64,
    analyses: u64,
}

struct RootState {
    key: String,
    delivery: BlueprintDelivery,
    tracker: Mutex<Tracker>,
}

static ROOTS: Mutex<BTreeMap<String, Arc<RootState>>> = Mutex::new(BTreeMap::new());

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn root_key(root: &Path) -> String {
    root.canonicalize()
        .unwrap_or_else(|_| root.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn root_state(root: &Path) -> Result<Arc<RootState>, String> {
    let key = root_key(root);
    let mut roots = locked(&ROOTS);
    if let Some(state) = roots.get(&key) {
        return Ok(Arc::clone(state));
    }
    let delivery = BlueprintDelivery::open(Path::new(&key))
        .map_err(|error| format!("blueprint work store: {error}"))?;
    let state = Arc::new(RootState {
        key: key.clone(),
        delivery,
        tracker: Mutex::new(Tracker::default()),
    });
    roots.insert(key, Arc::clone(&state));
    Ok(state)
}

fn log_failure(stage: &str, root: &str, error: &str) {
    crate::lifecycle_log::emit(
        json!({"event": "blueprint_delivery_failure", "stage": stage, "root": root, "error": error}),
    );
}

fn diff_lines(path: &str, old: &str, new: &str) -> (Vec<ChangedLine>, Vec<ChangedLine>) {
    let unmatched = |from: &str, against: &str| {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for line in against.lines() {
            *counts.entry(line).or_insert(0) += 1;
        }
        let mut found = Vec::new();
        for (index, line) in from.lines().enumerate() {
            match counts.get_mut(line) {
                Some(count) if *count > 0 => *count -= 1,
                _ => found.push(ChangedLine {
                    path: path.to_owned(),
                    line: u32::try_from(index + 1).unwrap_or(u32::MAX),
                    text: line.to_owned(),
                }),
            }
        }
        found
    };
    (unmatched(new, old), unmatched(old, new))
}

fn detect(path: &str, old: Option<&str>, new: Option<&str>) -> Vec<DetectedSuppression> {
    let (Some(old), Some(new)) = (old, new) else {
        return Vec::new();
    };
    if old == new {
        return Vec::new();
    }
    let (added, removed) = diff_lines(path, old, new);
    let mut found = detect_added_lines(&added);
    found.extend(detect_config_edits(&[path.to_owned()]));
    found.extend(detect_deleted_tests(&removed, &added));
    found
}

fn append_receipts(root: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    let Some(directory) = work_store_path(Path::new(root))
        .parent()
        .map(Path::to_path_buf)
    else {
        return;
    };
    let opened = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join(RECEIPT_FILE));
    let written = opened.and_then(|mut file| {
        for line in lines {
            writeln!(file, "{line}")?;
        }
        file.flush()
    });
    if let Err(error) = written {
        log_failure("suppression_receipts", root, &error.to_string());
    }
}

fn committed_content(root: &Path, relative: &str) -> Option<Vec<u8>> {
    let options = CaptureOptions::new()
        .stdout_cap(MAX_TRACKED_BYTES)
        .stderr_cap(0)
        .timeout(GIT_SHOW_DEADLINE);
    let output = run_git_read(root, ["show", &format!("HEAD:./{relative}")], &options).ok()?;
    if output.timed_out || output.stdout.truncated || !output.status.success() {
        return None;
    }
    Some(output.stdout.bytes)
}

fn first_edit_baseline(root: &Path, relative: &str) -> Option<Vec<Problem>> {
    let spec = format!(":(literal){relative}");
    if blueprint_reads::git(root, &["ls-files", "--cached", "--", &spec])?.is_empty() {
        return Some(Vec::new());
    }
    if blueprint_reads::git(root, &["ls-tree", "--name-only", "HEAD", "--", &spec])?.is_empty() {
        return Some(Vec::new());
    }
    let committed = committed_content(root, relative)?;
    crate::sensor_hub::analyse_committed(root, relative, &committed)
}

pub fn note_change(args: &Value) {
    let text = |name: &str| {
        args.get(name)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
    };
    let (Some(cwd), Some(file), Some(session)) = (text("cwd"), text("file"), text("session"))
    else {
        return;
    };
    let agent = text("agent").unwrap_or("agent");
    let work_id = text("workId").map_or_else(|| format!("session:{session}"), str::to_owned);
    let root = Path::new(cwd);
    let Ok(state) = root_state(root) else {
        return;
    };
    let relative = relative_path(root, file);
    let known = locked(&state.tracker).known.get(&relative).cloned();
    let baseline = match known {
        Some(baseline) => baseline,
        None => match first_edit_baseline(root, &relative) {
            Some(baseline) => baseline,
            None => {
                log_failure(
                    "baseline_unknown",
                    &state.key,
                    &format!("git could not be read for {relative} before its first analysis"),
                );
                return;
            }
        },
    };
    let mut tracker = locked(&state.tracker);
    if tracker
        .pending
        .get(&relative)
        .is_some_and(|waiting| waiting.iter().any(|change| change.session == session))
    {
        return;
    }
    tracker.sequence += 1;
    let started = state.delivery.begin_change(ChangeStart {
        session,
        agent,
        work_id: &work_id,
        files: vec![relative.clone()],
        sequence: tracker.sequence,
        baseline,
        now_ms: now_ms(),
    });
    match started {
        Ok(record) => tracker.pending.entry(relative).or_default().push(Pending {
            change_id: record.change_id,
            work_id,
            session: session.to_owned(),
        }),
        Err(error) => log_failure("begin_change", &state.key, &error.to_string()),
    }
}

/// The resident sensors' `SensorHost::complete_file`.
pub fn complete_file(root: &Path, file: &Path, problems: Vec<Problem>, complete: bool) {
    let status = if complete {
        AnalysisStatus::Completed
    } else {
        AnalysisStatus::Failed
    };
    let Ok(state) = root_state(root) else {
        return;
    };
    let relative = relative_path(root, &file.to_string_lossy());
    let current = std::fs::read(file)
        .ok()
        .filter(|bytes| bytes.len() <= MAX_TRACKED_BYTES)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let mut tracker = locked(&state.tracker);
    let waiting = tracker.pending.remove(&relative).unwrap_or_default();
    let detected = detect(
        &relative,
        tracker.contents.get(&relative).map(String::as_str),
        current.as_deref(),
    );
    tracker.analyses += 1;
    let generation = tracker.analyses;
    for change in &waiting {
        let items = [WorkItem {
            work_id: change.work_id.clone(),
            repository: state.key.clone(),
            branch: String::new(),
            inputs: vec![relative.clone()],
        }];
        let inputs_of = |problem: &Problem| ProblemInputs::for_problem(problem, Vec::new());
        let request = AnalysisRequest {
            change_id: &change.change_id,
            generation,
            after: &problems,
            status,
            suppressions: &detected,
            work_items: &items,
            reverted_changes: &[],
            inputs_of: &inputs_of,
            window_ms: DEFAULT_WINDOW_MS,
            now_ms: now_ms(),
        };
        match state.delivery.complete_analysis(&request) {
            Ok(Some(outcome)) => {
                append_receipts(&state.key, &suppression_receipt_lines(&outcome.receipts));
            }
            Ok(None) => {}
            Err(error) => log_failure("complete_analysis", &state.key, &error.to_string()),
        }
    }
    if status == AnalysisStatus::Completed {
        tracker.known.insert(relative.clone(), problems);
    }
    if let Some(text) = current {
        tracker.contents.insert(relative, text);
    }
}

fn all_flags(words: &[String], name: &str) -> Vec<String> {
    words
        .iter()
        .enumerate()
        .filter(|(_, word)| word.as_str() == name)
        .filter_map(|(index, _)| words.get(index + 1).cloned())
        .collect()
}

fn store_error(error: impl std::fmt::Display) -> String {
    format!("blueprint work store: {error}")
}

fn deliver(root: &Path, words: &[String]) -> Result<Value, String> {
    let session = flag(words, "--session")
        .filter(|value| !value.is_empty())
        .ok_or("blueprint deliver requires --session")?;
    let subscriber = flag(words, "--subscriber").unwrap_or_else(|| session.clone());
    let work_id = flag(words, "--work");
    let restarted = flag(words, "--event").as_deref() == Some("session-start");
    let state = root_state(root)?;
    let epoch = {
        let mut tracker = locked(&state.tracker);
        let slot = tracker.epochs.entry(subscriber.clone()).or_insert(0);
        if restarted {
            *slot += 1;
        }
        *slot
    };
    let mode = effective_hook_mode(&crate::cli::state_root());
    let delivery = state
        .delivery
        .deliver(&DeliverRequest {
            subscriber: &subscriber,
            session: &session,
            work_id: work_id.as_deref(),
            hook_mode: mode,
            epoch,
            limit: HOOK_BATCH,
            not_before_ms: 0,
        })
        .map_err(store_error)?;
    if !delivery.gated && delivery.lines.is_empty() && delivery.through_seq > 0 {
        state
            .delivery
            .acknowledge(&subscriber, delivery.through_seq, now_ms())
            .map_err(store_error)?;
    }
    Ok(json!({
        "operation": "deliver",
        "gated": delivery.gated,
        "mode": mode.as_str(),
        "epoch": epoch,
        "throughSeq": delivery.through_seq,
        "alreadyShown": delivery.already_shown,
        "lines": delivery.lines,
    }))
}

fn confirm(root: &Path, words: &[String]) -> Result<Value, String> {
    let subscriber =
        flag(words, "--subscriber").ok_or("blueprint confirm requires --subscriber")?;
    let through = flag(words, "--through")
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or("blueprint confirm requires --through")?;
    let shown = all_flags(words, "--shown");
    let state = root_state(root)?;
    let epoch = locked(&state.tracker)
        .epochs
        .get(&subscriber)
        .copied()
        .unwrap_or(0);
    state
        .delivery
        .confirm_ids(&subscriber, &shown, through, epoch, now_ms())
        .map_err(store_error)?;
    Ok(json!({"operation": "confirm", "recorded": shown.len(), "throughSeq": through}))
}

fn condition_item(condition: &Condition) -> Value {
    json!({
        "conditionId": condition.condition_id,
        "workId": condition.work_id,
        "origin": condition.origin,
        "fingerprint": condition.fingerprint,
        "status": condition.status.as_str(),
        "path": condition.problem.as_ref().map(|problem| problem.path.clone()),
        "line": condition.problem.as_ref().map(|problem| problem.line),
        "code": condition.problem.as_ref().map(|problem| problem.code.clone()),
        "message": condition.problem.as_ref().map(|problem| problem.message.clone()),
        "check": condition.check,
        "openedAtMs": condition.opened_at_ms,
    })
}

fn verdict_value(verdict: &PassVerdict) -> Value {
    match verdict {
        PassVerdict::Clear => json!({"verdict": "clear", "mayPass": true}),
        PassVerdict::Blocked { open } => {
            json!({"verdict": "blocked", "mayPass": false, "open": open})
        }
        PassVerdict::Refused { reason } => {
            json!({"verdict": "refused", "mayPass": false, "reason": reason})
        }
    }
}

fn conditions(root: &Path, words: &[String]) -> Result<Value, String> {
    let state = root_state(root)?;
    let work = flag(words, "--work");
    let open = state.delivery.open_conditions().map_err(store_error)?;
    let items: Vec<Value> = open
        .iter()
        .filter(|condition| work.as_deref().is_none_or(|id| condition.work_id == id))
        .map(condition_item)
        .collect();
    let verdict = match work.as_deref() {
        Some(id) => verdict_value(&state.delivery.pass_verdict(id).map_err(store_error)?),
        None => Value::Null,
    };
    Ok(json!({
        "operation": "conditions",
        "repository": state.key,
        "open": items.len(),
        "conditions": items,
        "passVerdict": verdict,
    }))
}

fn waive(root: &Path, words: &[String]) -> Result<Value, String> {
    let condition_id = flag(words, "--condition").ok_or("blueprint waive requires --condition")?;
    let reason = flag(words, "--reason")
        .filter(|value| !value.is_empty())
        .ok_or("blueprint waive requires --reason")?;
    let granted_by = flag(words, "--granted-by").ok_or_else(|| {
        format!("blueprint waive requires --granted-by {WAIVER_AUTHORITY}; only RightKit grants a waiver")
    })?;
    let at_ms = now_ms();
    let waiver = Waiver {
        waiver_id: digest_parts(&["waiver", &condition_id, &at_ms.to_string()]),
        condition_id,
        granted_by,
        reason,
        at_ms,
    };
    let state = root_state(root)?;
    let closed = state.delivery.waive(&waiver).map_err(store_error)?;
    Ok(json!({
        "operation": "waive",
        "waiverId": waiver.waiver_id,
        "condition": condition_item(&closed),
    }))
}

fn verdict(root: &Path, words: &[String]) -> Result<Value, String> {
    let work = flag(words, "--work").ok_or("blueprint verdict requires --work")?;
    let state = root_state(root)?;
    let verdict = state.delivery.pass_verdict(&work).map_err(store_error)?;
    Ok(json!({"operation": "verdict", "workId": work, "passVerdict": verdict_value(&verdict)}))
}

fn conditions_view(root: &Path) -> Value {
    if !work_store_path(root).exists() {
        return json!({"open": 0, "items": [], "store": "absent"});
    }
    let opened = root_state(root).and_then(|state| {
        state
            .delivery
            .open_conditions()
            .map_err(store_error)
            .map(|open| open.iter().map(condition_item).collect::<Vec<Value>>())
    });
    match opened {
        Ok(items) => json!({"open": items.len(), "items": items, "store": "ready"}),
        Err(error) => json!({"open": null, "items": [], "store": "unreadable", "error": error}),
    }
}

fn sensors_view(root: &Path) -> Value {
    let status = crate::sensor_hub::status_json();
    let wanted = root_key(root);
    let keys: Vec<Value> = status
        .get("keys")
        .and_then(Value::as_array)
        .map(|keys| {
            keys.iter()
                .filter(|key| {
                    key.get("repositoryRoot")
                        .and_then(Value::as_str)
                        .is_some_and(|candidate| root_key(Path::new(candidate)) == wanted)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    json!({
        "resident": status.get("resident").cloned().unwrap_or(Value::Null),
        "compileControl": status.get("compileControl").cloned().unwrap_or(Value::Null),
        "keys": keys,
    })
}

pub fn root_entry(
    root: &str,
    generation: Option<&Value>,
    complete: Option<bool>,
    state: &str,
) -> Value {
    let path = Path::new(root);
    let coverage = match complete {
        Some(true) => "complete",
        Some(false) => "partial",
        None => "unknown",
    };
    json!({
        "root": root,
        "generationId": generation.cloned().unwrap_or(Value::Null),
        "complete": complete,
        "state": state,
        "answerLabel": {
            "completeness": "lower_bound",
            "coverage": coverage,
            "freshness": state,
            "certificate": null,
        },
        "sensors": sensors_view(path),
        "conditions": conditions_view(path),
    })
}

pub fn query_verb(query: &[String], cwd: Option<&Path>) -> Option<Result<Value, String>> {
    let verb = query.first()?.as_str();
    let known = [
        "conditions",
        "waive",
        "verdict",
        "deliver",
        "confirm",
        "read_exact",
        "list",
        "evidence",
        "check-docs",
    ];
    if !known.contains(&verb) {
        return None;
    }
    let root = match cwd
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
    {
        Some(root) => root,
        None => return Some(Err("blueprint requires a repository root".into())),
    };
    let words = &query[1..];
    Some(match verb {
        "conditions" => conditions(&root, words),
        "waive" => waive(&root, words),
        "verdict" => verdict(&root, words),
        "deliver" => deliver(&root, words),
        "confirm" => confirm(&root, words),
        "read_exact" => blueprint_reads::read_exact(&root, words),
        "list" => blueprint_reads::list(&root, words),
        "check-docs" => crate::blueprint_documents::check_documents(&root)
            .and_then(|report| serde_json::to_value(report).map_err(|error| error.to_string())),
        _ => blueprint_reads::evidence(&root, words),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_lines_are_compared() {
        let (added, removed) = diff_lines("a.rs", "one\ntwo\ntwo\n", "two\nthree\n");
        assert_eq!(
            added
                .iter()
                .map(|l| (l.line, l.text.as_str()))
                .collect::<Vec<_>>(),
            [(2, "three")]
        );
        assert_eq!(
            removed
                .iter()
                .map(|l| (l.line, l.text.as_str()))
                .collect::<Vec<_>>(),
            [(1, "one"), (3, "two")]
        );
    }

    #[test]
    fn a_verb_of_another_kind_is_left_to_the_graph() {
        assert!(query_verb(&["search".into()], None).is_none());
        assert!(query_verb(&[], None).is_none());
    }
}
