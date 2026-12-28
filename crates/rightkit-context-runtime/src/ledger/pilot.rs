//! Transcript pilot: the same tasks scored twice, against admitted Cortex facts alone and with raw
//! transcript bodies added. It only reads; the report carries citations and timings, never bodies.

use super::{limits::WorkBudget, transcripts as tx, LedgerDb};
use crate::store::MemoryStore;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, Instant};

pub const TASKS_SCHEMA: &str = "membrane.history.pilot.tasks.v1";
pub const REPORT_SCHEMA: &str = "membrane.history.pilot.v1";
const MAX_TASKS: usize = 200;
const ARM_BUDGET: Duration = Duration::from_secs(10);
const RETRIEVED: usize = 10;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskList {
    pub schema: String,
    pub tasks: Vec<Task>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub query: String,
    /// Transcript scopes the task may read; each must be enrolled.
    pub scopes: Vec<String>,
    /// Cortex scopes the task may read; none listed means no Cortex fact, never all of them.
    #[serde(default)]
    pub memory_scopes: Vec<String>,
    pub expected: Vec<Expected>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expected {
    /// Words the retrieved fact must contain (case-insensitive).
    pub text: String,
    /// The provider session the fact comes from; a citation of another session is wrong.
    #[serde(default)]
    pub session: Option<String>,
}

/// Where a found fact was cited from. A Cortex fact records no session or event: both stay null.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CitedFact {
    pub expected: usize,
    pub source: &'static str,
    pub session: Option<String>,
    pub event_id: Option<String>,
    pub lookup_ref: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WrongCitation {
    pub lookup_ref: String,
    pub reason: &'static str,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Arm {
    /// Every expected fact was found with a good citation.
    pub found: bool,
    pub facts: Vec<CitedFact>,
    /// Indexes into the task's expected facts.
    pub missing: Vec<usize>,
    pub wrong_citations: Vec<WrongCitation>,
    pub failures: Vec<String>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskReport {
    pub id: String,
    pub without_raw: Arm,
    pub with_raw: Arm,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    /// Every task, failed and unaffected ones included.
    pub tasks: usize,
    pub found_without_raw: usize,
    pub found_with_raw: usize,
    pub found_only_with_raw: usize,
    pub unaffected: usize,
    pub wrong_citations: usize,
    pub tasks_with_failures: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub schema: &'static str,
    pub training: &'static str,
    pub deletion: &'static str,
    pub tasks: Vec<TaskReport>,
    pub totals: Totals,
}

/// Scores every task. A named caller (guest, specialist or member) and any scope the manifest does
/// not enrol refuse the whole run before anything is read.
pub fn run(
    db: &LedgerDb,
    manifest: &Path,
    memory: Result<&MemoryStore, &str>,
    list: &TaskList,
    caller: Option<&str>,
) -> Result<Report, String> {
    if caller.is_some() {
        return Err("transcript_pilot_caller_refused".into());
    }
    if list.schema != TASKS_SCHEMA
        || list.tasks.is_empty()
        || list.tasks.len() > MAX_TASKS
        || list.tasks.iter().any(|task| {
            task.expected.is_empty() || task.expected.iter().any(|e| e.text.trim().is_empty())
        })
    {
        return Err("transcript_pilot_tasks_invalid".into());
    }
    for task in &list.tasks {
        tx::authorize_scopes(manifest, &task.scopes)?;
    }
    let enrolled = tx::load_manifest(manifest)?.ok_or("ledger_transcripts_off")?;
    let mut totals = Totals::default();
    let mut tasks = Vec::new();
    for task in &list.tasks {
        let started = Instant::now();
        let mut without_raw = Arm::default();
        cortex(memory, task, &mut without_raw);
        finish(task, &mut without_raw, started);

        let started = Instant::now();
        let mut with_raw = Arm::default();
        cortex(memory, task, &mut with_raw);
        transcripts(db, manifest, &enrolled, task, &mut with_raw);
        finish(task, &mut with_raw, started);

        totals.tasks += 1;
        totals.found_without_raw += usize::from(without_raw.found);
        totals.found_with_raw += usize::from(with_raw.found);
        totals.found_only_with_raw += usize::from(with_raw.found && !without_raw.found);
        totals.unaffected += usize::from(with_raw.found == without_raw.found);
        totals.wrong_citations += with_raw.wrong_citations.len();
        totals.tasks_with_failures +=
            usize::from(!without_raw.failures.is_empty() || !with_raw.failures.is_empty());
        tasks.push(TaskReport {
            id: task.id.clone(),
            without_raw,
            with_raw,
        });
    }
    Ok(Report {
        schema: REPORT_SCHEMA,
        training: "none",
        deletion: "none",
        tasks,
        totals,
    })
}

fn says(body: &str, expected: &Expected) -> bool {
    body.to_lowercase()
        .contains(&expected.text.trim().to_lowercase())
}

fn finish(task: &Task, arm: &mut Arm, started: Instant) {
    arm.missing = (0..task.expected.len())
        .filter(|index| !arm.facts.iter().any(|fact| fact.expected == *index))
        .collect();
    arm.found = arm.missing.is_empty();
    arm.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
}

fn cortex(memory: Result<&MemoryStore, &str>, task: &Task, arm: &mut Arm) {
    if task.memory_scopes.is_empty() {
        return;
    }
    let store = match memory {
        Ok(store) => store,
        Err(error) => {
            arm.failures.push(format!("cortex: {error}"));
            return;
        }
    };
    let (hits, _) =
        store.recall_lexical_bounded_explicit(&task.query, RETRIEVED, &task.memory_scopes);
    for (entry, _) in hits {
        for (index, expected) in task.expected.iter().enumerate() {
            if says(&entry.content, expected) {
                arm.facts.push(CitedFact {
                    expected: index,
                    source: "cortex",
                    session: None,
                    event_id: None,
                    lookup_ref: entry.id.clone(),
                });
            }
        }
    }
}

fn transcripts(
    db: &LedgerDb,
    manifest: &Path,
    enrolled: &tx::Manifest,
    task: &Task,
    arm: &mut Arm,
) {
    let budget = WorkBudget::bounded(ARM_BUDGET);
    let query = tx::TxQuery {
        scopes: task.scopes.clone(),
        text: task.query.clone(),
        limit: RETRIEVED,
        current_path_only: true,
        ..Default::default()
    };
    let result = match tx::search(db, manifest, &query, &budget) {
        Ok(result) => result,
        Err(error) => {
            arm.failures.push(format!("search: {error}"));
            return;
        }
    };
    arm.failures.extend(result.omissions);
    for hit in result.hits {
        let lookup_ref = format!("{}:{}", hit.msg_key, hit.revision);
        let body = match tx::expand(
            db,
            manifest,
            &task.scopes,
            &hit.msg_key,
            &hit.revision,
            0,
            0,
        ) {
            Ok(messages) => messages
                .into_iter()
                .find(|message| message.msg_key == hit.msg_key)
                .map(|message| message.text),
            Err(error) => {
                arm.failures.push(format!("expand: {error}"));
                continue;
            }
        };
        let Some(body) = body else {
            arm.failures.push("expand: message_unavailable".into());
            continue;
        };
        let matched: Vec<usize> = (0..task.expected.len())
            .filter(|index| says(&body, &task.expected[*index]))
            .collect();
        if matched.is_empty() {
            continue;
        }
        let exact = hit.citations.iter().any(|citation| {
            matches!(
                tx::verify_citation(enrolled, &citation.source_id, citation),
                Ok(true)
            )
        });
        if !exact {
            arm.wrong_citations.push(WrongCitation {
                lookup_ref,
                reason: "source_unavailable_or_changed",
            });
            continue;
        }
        for index in matched {
            if task.expected[index]
                .session
                .as_ref()
                .is_some_and(|session| *session != hit.provider_conv_id)
            {
                arm.wrong_citations.push(WrongCitation {
                    lookup_ref: lookup_ref.clone(),
                    reason: "other_session",
                });
                continue;
            }
            arm.facts.push(CitedFact {
                expected: index,
                source: "transcript",
                session: Some(hit.provider_conv_id.clone()),
                event_id: Some(hit.provider_msg_id.clone()),
                lookup_ref: lookup_ref.clone(),
            });
        }
    }
}

/// Runs a task file against the installed Ledger index, transcript manifest and Cortex store.
pub fn run_default(tasks: &Path) -> Result<Report, String> {
    let caller = crate::authorization::session_named_caller().map_err(|e| e.to_string())?;
    let bytes = std::fs::read(tasks).map_err(|_| "transcript_pilot_tasks_unreadable")?;
    let list: TaskList =
        serde_json::from_slice(&bytes).map_err(|_| "transcript_pilot_tasks_invalid")?;
    let memory = crate::MemDb::open_read_only(crate::cli::cortex_db_path())
        .map_err(|error| error.to_string())
        .and_then(MemoryStore::try_open_lexical);
    run(
        &LedgerDb::open_default()?,
        &tx::manifest_path(),
        memory.as_ref().map_err(String::as_str),
        &list,
        caller.as_deref(),
    )
}
