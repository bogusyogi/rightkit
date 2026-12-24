//! `publish.enqueue` writes a job only when the text gate and the claim check both pass, over every text the
//! post would carry.

use rightkit_social_publish::Fail;
use rightkit_social_publish::jobs::PublishJobStore;
use rightkit_social_publish::protocol::{PublishJob, PublishRemote, Scope};
use rightkit_social_publish::queue::{
    CalendarEntry, CalendarReader, GateVerdict, JobNames, NewPublishJob, PostToGate, PublishGate,
    PublishQueueStore, enqueue,
};
use rightkit_social_publish::util::{ChannelLookup, WriteTxn};
use serde_json::{Value, json};
use std::sync::Mutex;

/// Jobs in memory. A failed transaction keeps none of its writes.
#[derive(Default)]
struct Store {
    jobs: Mutex<Vec<PublishJob>>,
    refuse_role: bool,
}

impl ChannelLookup for Store {
    fn channel_known(&self, _: &str, _: &str, _: Option<&str>) -> Result<bool, Fail> {
        Ok(true)
    }
}

impl WriteTxn for Store {
    fn write_txn(&self, body: &mut dyn FnMut() -> Result<(), Fail>) -> Result<(), Fail> {
        let before = self.jobs.lock().unwrap().clone();
        let out = body();
        if out.is_err() {
            *self.jobs.lock().unwrap() = before;
        }
        out
    }
}

impl PublishJobStore for Store {
    fn load_job(&self, _: &Scope, job_id: &str) -> Result<Option<PublishJob>, Fail> {
        let jobs = self.jobs.lock().unwrap();
        Ok(jobs.iter().find(|j| j.job_id == job_id).cloned())
    }
    fn save_job(&self, _: &mut PublishJob, _: &str) -> Result<(), Fail> {
        unreachable!("enqueue saves no existing job")
    }
    fn other_remote_json(&self, _: &Scope, _: &str, _: &str) -> Result<Vec<String>, Fail> {
        Ok(Vec::new())
    }
    fn require_role(&self) -> Result<(), Fail> {
        if self.refuse_role {
            return Err(("role_forbidden", "no daemon role".to_string()));
        }
        Ok(())
    }
}

impl PublishQueueStore for Store {
    fn insert_job(&self, new: &NewPublishJob) -> Result<bool, Fail> {
        self.jobs.lock().unwrap().push(PublishJob {
            job_id: new.job_id.clone(),
            scope: new.scope.clone(),
            remote_account: new.remote_account.clone(),
            platform: new.platform.clone(),
            entry_id: new.entry_id.clone(),
            entry_revision: new.entry_revision,
            payload: new.payload.clone(),
            idempotency_key: new.idempotency_key.clone(),
            phase: new.phase.to_string(),
            remote: PublishRemote::default(),
            attempts: 0,
            polls: 0,
            reconciles: 0,
            inflight: None,
            next_attempt_at: None,
            state: "queued".to_string(),
            last_error_code: None,
            last_error_message: None,
            created_at: new.created_at.clone(),
            updated_at: new.created_at.clone(),
            revision: 1,
            resolution: None,
        });
        Ok(true)
    }
    fn list_jobs(
        &self,
        _: &Scope,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<Vec<PublishJob>, Fail> {
        Ok(self.jobs.lock().unwrap().clone())
    }
}

/// The one approved entry, with the follow-up comment given.
struct Calendar(Option<&'static str>);

impl CalendarReader for Calendar {
    fn calendar_entry(&self, _: &Scope, _: &str) -> Result<Option<CalendarEntry>, Fail> {
        Ok(Some(CalendarEntry {
            platform: "mastodon".to_string(),
            format: "text".to_string(),
            caption: "Caption text".to_string(),
            media: Vec::new(),
            revision: 3,
            approval_state: "approved".to_string(),
            approved_entry_revision: Some(3),
            first_comment: self.0.map(str::to_string),
        }))
    }
}

struct Gate {
    text: Result<GateVerdict, Fail>,
    claim: Result<GateVerdict, Fail>,
    seen: Mutex<Vec<(String, String)>>,
}

impl Gate {
    fn new(text: Result<GateVerdict, Fail>, claim: Result<GateVerdict, Fail>) -> Self {
        Gate {
            text,
            claim,
            seen: Mutex::new(Vec::new()),
        }
    }
}

impl PublishGate for Gate {
    fn text_gate(&self, post: &PostToGate<'_>) -> Result<GateVerdict, Fail> {
        *self.seen.lock().unwrap() = post
            .texts
            .iter()
            .map(|t| (t.field.clone(), t.text.clone()))
            .collect();
        self.text.clone()
    }
    fn claim_check(&self, _: &PostToGate<'_>) -> Result<GateVerdict, Fail> {
        self.claim.clone()
    }
}

fn run(store: &Store, gate: &Gate) -> Result<Value, Fail> {
    run_with(store, gate, None)
}

fn run_with(
    store: &Store,
    gate: &Gate,
    first_comment: Option<&'static str>,
) -> Result<Value, Fail> {
    enqueue(
        store,
        &Calendar(first_comment),
        gate,
        &JobNames {
            job_id: "job-",
            idempotency_key: "key-",
        },
        json!({
            "scope": { "venture": "v", "channel": "c", "account": "a" },
            "entry_id": "entry-1",
            "remote_account": "42",
            "settings": { "link": "https://example.com/a", "visibility": "public" },
            "now": "2026-01-01T00:00:00Z"
        }),
    )
}

#[test]
fn anything_but_two_passes_refuses_and_writes_nothing() {
    let pass = || Ok(GateVerdict::Pass);
    let refused = || Ok(GateVerdict::Refused("no".to_string()));
    let unknown = || Ok(GateVerdict::Unknown("no policy".to_string()));
    let error = || Err(("db_error", "unreadable".to_string()));
    let cases = [
        (refused(), pass(), "text_gate_refused"),
        (unknown(), pass(), "text_gate_unknown"),
        (error(), pass(), "db_error"),
        (pass(), refused(), "claim_check_refused"),
        (pass(), unknown(), "claim_check_unknown"),
        (pass(), error(), "db_error"),
    ];
    for (text, claim, code) in cases {
        let store = Store::default();
        let out = run(&store, &Gate::new(text, claim));
        assert_eq!(out.unwrap_err().0, code);
        assert!(store.jobs.lock().unwrap().is_empty(), "{code}");
    }
}

#[test]
fn a_pass_queues_the_job_and_every_text_was_gated() {
    let store = Store::default();
    let gate = Gate::new(Ok(GateVerdict::Pass), Ok(GateVerdict::Pass));
    // A blank follow-up comment is none.
    let out = run_with(&store, &gate, Some("  ")).expect("queued");
    assert_eq!(out["created"], json!(true));
    assert_eq!(out["job"]["payload"]["first_comment"], Value::Null);
    let seen = gate.seen.lock().unwrap().clone();
    let want = [
        ("caption", "Caption text"),
        ("settings.link", "https://example.com/a"),
    ];
    assert_eq!(
        seen,
        want.map(|(f, t)| (f.to_string(), t.to_string())).to_vec()
    );
}

#[test]
fn a_first_comment_refuses_the_enqueue_and_writes_nothing() {
    let store = Store::default();
    let gate = Gate::new(Ok(GateVerdict::Pass), Ok(GateVerdict::Pass));
    let out = run_with(&store, &gate, Some("Comment text"));
    assert_eq!(out.unwrap_err().0, "comment_unsupported");
    assert!(store.jobs.lock().unwrap().is_empty());
}

#[test]
fn a_host_that_may_not_publish_queues_nothing() {
    let store = Store {
        refuse_role: true,
        ..Store::default()
    };
    let gate = Gate::new(Ok(GateVerdict::Pass), Ok(GateVerdict::Pass));
    assert_eq!(run(&store, &gate).unwrap_err().0, "role_forbidden");
    assert!(store.jobs.lock().unwrap().is_empty());
}
