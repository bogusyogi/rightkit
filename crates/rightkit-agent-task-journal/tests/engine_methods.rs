//! `suite::finished` and, with the feature, `task_methods::call`, over a real journal file.

use std::cell::RefCell;
use std::sync::Arc;

use rightkit_agent_task_contract::TaskEnvelope;
use rightkit_agent_task_journal::suite::{self, FinishedSinks};
use rightkit_agent_task_journal::{
    FinishedTask, Journal, JournalHost, KindFacts, LogLevel, TaskError, TaskInput,
};
use rightkit_job_queue::JobResult;
use serde_json::{json, Value};

struct Host;

impl JournalHost for Host {
    fn log(&self, _: LogLevel, _: &str, _: Value) {}
    fn emit(&self, _: &str, _: Value) {}
    fn kind(&self, _: &str) -> Option<KindFacts> {
        None
    }
    fn kinds(&self) -> Vec<KindFacts> {
        Vec::new()
    }
    fn check_submit(&self, _: &str, _: &Value, _: &TaskEnvelope, _: Option<&str>) -> JobResult<()> {
        Ok(())
    }
    fn lost_run_is_clean(&self, _: &str, _: &str) -> bool {
        true
    }
}

fn run(_: &TaskInput<'_>) -> Result<Value, TaskError> {
    Ok(Value::Null)
}

fn journal(dir: &std::path::Path) -> Arc<Journal> {
    Journal::open(&dir.join("tasks.db"), Arc::new(Host), Arc::new(run), None).expect("open")
}

fn folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rightkit-journal-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Kept(RefCell<Vec<String>>);

impl FinishedSinks for Kept {
    fn keep_answer(&self, task: &FinishedTask<'_>) {
        self.0.borrow_mut().push(task.id.to_string());
    }
}

#[test]
fn only_a_task_that_succeeded_has_its_answer_kept() {
    let dir = folder("kept");
    let journal = journal(&dir);
    let kept = Kept(RefCell::new(Vec::new()));
    let params = json!({});
    for (id, succeeded) in [("done", true), ("failed", false)] {
        suite::finished(
            &kept,
            &FinishedTask {
                id,
                kind: "note",
                params: &params,
                envelope: None,
                succeeded,
                journal: &journal,
            },
        );
    }
    assert_eq!(*kept.0.borrow(), ["done"]);
}

#[cfg(feature = "engine-methods")]
mod methods {
    use super::*;
    use rightkit_agent_task_journal::breaker::RunBreaker;
    use rightkit_agent_task_journal::task_methods::{self, MethodHost};
    use rightkit_engine_host::gate::Gate;

    const OWNING: Gate<'static> = Gate {
        app: "Demo",
        owner_surfaces: "the panel",
        read_only: false,
    };

    struct Methods(RunBreaker);

    impl MethodHost for Methods {
        fn breaker(&self) -> (&RunBreaker, std::path::PathBuf) {
            (&self.0, folder("methods").join("breaker.json"))
        }
        fn stop_runs(&self) -> Vec<String> {
            Vec::new()
        }
        fn withdraw_requests(&self) -> usize {
            0
        }
        fn task_list(&self, _: &Journal, _: &Value) -> JobResult<Value> {
            Ok(json!({ "tasks": [] }))
        }
        fn thread_read(&self, _: &Value) -> JobResult<Value> {
            Ok(Value::Null)
        }
        fn thread_post(&self, _: &Value) -> JobResult<Value> {
            Ok(Value::Null)
        }
    }

    #[test]
    fn a_change_has_no_preview_and_a_task_needs_its_id() {
        let journal = journal(&folder("methods"));
        let host = Methods(suite::run_breaker());
        let code = |method: &str, dry_run: bool| {
            task_methods::call(&OWNING, Some(&journal), &host, method, &json!({}), dry_run)
                .err()
                .map(|error| error.code)
        };
        assert_eq!(
            code("task.cancel", true).as_deref(),
            Some("dry_run_unsupported")
        );
        assert_eq!(code("task.status", true).as_deref(), Some("invalid_params"));
        assert_eq!(code("task.list", true), None);
        assert_eq!(
            code("task.nothing", false).as_deref(),
            Some("unknown_method")
        );
    }

    #[test]
    fn a_read_only_engine_and_an_engine_without_a_journal_serve_no_method() {
        let host = Methods(suite::run_breaker());
        let second = Gate {
            read_only: true,
            ..OWNING
        };
        for method in task_methods::METHODS {
            for (engine, wanted) in [(second, "read_only"), (OWNING, "journal_unavailable")] {
                let code = task_methods::call(&engine, None, &host, method, &json!({}), true)
                    .err()
                    .map(|error| error.code);
                assert_eq!(code.as_deref(), Some(wanted), "{method}");
            }
        }
    }
}
