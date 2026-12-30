//! A journal that an earlier engine wrote opens: the schema version never moves below a number
//! that journals on disk already record.

use std::path::Path;
use std::sync::Arc;

use rightkit_agent_task_contract::TaskEnvelope;
use rightkit_agent_task_journal::{
    Journal, JournalHost, KindFacts, Lane, LogLevel, TaskError, TaskInput,
};
use rightkit_job_queue::rusqlite::{params, Connection};
use rightkit_job_queue::JobResult;
use serde_json::Value;

struct Host;

impl Host {
    const NOTE: KindFacts = KindFacts {
        name: "note",
        read_only: true,
        effect_free: true,
        audited: false,
        beats: false,
        needs_device: false,
        lane: Lane::General,
        route: None,
        background_wait_secs: None,
    };
}

impl JournalHost for Host {
    fn log(&self, _: LogLevel, _: &str, _: Value) {}
    fn emit(&self, _: &str, _: Value) {}
    fn kind(&self, name: &str) -> Option<KindFacts> {
        (name == Self::NOTE.name).then_some(Self::NOTE)
    }
    fn kinds(&self) -> Vec<KindFacts> {
        vec![Self::NOTE]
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

/// Every number a released engine has recorded for this journal. Journals from before the
/// 2026-10-23 port recorded 2; a build that wrote 1 as the current version refused all of them
/// (`journal_schema_newer`). Add to this list; never remove from it.
const RECORDED: [u32; 3] = [1, 2, 3];

fn open(path: &Path) -> JobResult<Arc<Journal>> {
    Journal::open(path, Arc::new(Host), Arc::new(run), None)
}

#[test]
fn a_journal_recorded_by_an_earlier_engine_still_opens() {
    let dir = std::env::temp_dir().join(format!("rk-journal-versions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    for version in RECORDED {
        let path = dir.join(format!("tasks-{version}.db"));
        drop(open(&path).expect("a new journal"));
        let changed = Connection::open(&path)
            .expect("open the file")
            .execute(
                "UPDATE pulse_journal_meta SET value=?1 WHERE key='schema_version'",
                params![version.to_string()],
            )
            .expect("record the version");
        assert_eq!(changed, 1);
        if let Err(error) = open(&path) {
            panic!(
                "a journal recorded at version {version} is refused: {}",
                error.code
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
