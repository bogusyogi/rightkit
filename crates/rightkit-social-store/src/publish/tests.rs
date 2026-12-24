//! What the queue, the phase machine and the gate rely on in this store. All names and rows are made up.
use std::collections::{BTreeMap, BTreeSet};

use rightkit_db::rusqlite::{params, Connection};
use rightkit_social_publish::accounts::{AccountFields, AccountStore};
use rightkit_social_publish::machine::MachineStore;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::queue::{
    self, CalendarEntry, CalendarReader, GateVerdict, JobNames, PostToGate, PublicText, PublishGate,
};
use rightkit_text_gate::{CitedProof, GateClaim, GateError, GateHost, GateNames};
use serde_json::{json, Value};

use super::{PublishClaimReview, PublishHost, PublishStore, StorePublishGate};
use crate::{ChannelStore, Fail};

const STORE: ChannelStore = ChannelStore {
    db_file: "made-up.sqlite",
    publish_jobs: super::create_job_table,
};
const NAMES: JobNames<'static> = JobNames {
    job_id: "made-",
    idempotency_key: "made-up-",
};
const THEN: &str = "2026-01-02T03:04:05Z";
const LATER: &str = "2026-01-02T04:00:00Z";

fn may_publish() -> Result<(), Fail> {
    Ok(())
}

fn no_erase(_: &Connection, _: &Scope, _: &str) -> Result<BTreeMap<String, u64>, Fail> {
    Ok(BTreeMap::new())
}

fn scope() -> Scope {
    Scope {
        venture: "v".into(),
        channel: "c".into(),
        account: "a".into(),
    }
}

fn open(root: &std::path::Path) -> PublishStore {
    let (conn, _) = STORE.open(root).unwrap();
    conn.execute(
        "INSERT INTO channels (venture, channel, account, brand_code, monetised, asset_rights)
         VALUES ('v', 'c', 'a', 'b', 0, 'own')",
        [],
    )
    .unwrap();
    PublishStore::new(
        conn,
        PublishHost {
            require_role: may_publish,
            erase_rows: no_erase,
        },
    )
}

struct OneEntry;

impl CalendarReader for OneEntry {
    fn calendar_entry(&self, _: &Scope, _: &str) -> Result<Option<CalendarEntry>, Fail> {
        Ok(Some(CalendarEntry {
            platform: "x".into(),
            format: "text".into(),
            caption: "hello".into(),
            media: Vec::new(),
            revision: 1,
            approval_state: "approved".into(),
            approved_entry_revision: Some(1),
            first_comment: None,
        }))
    }
}

struct Passes;

impl PublishGate for Passes {
    fn text_gate(&self, _: &PostToGate<'_>) -> Result<GateVerdict, Fail> {
        Ok(GateVerdict::Pass)
    }
    fn claim_check(&self, _: &PostToGate<'_>) -> Result<GateVerdict, Fail> {
        Ok(GateVerdict::Pass)
    }
}

fn enqueue(store: &PublishStore) -> Value {
    let input = json!({ "scope": scope(), "entry_id": "e", "remote_account": "1", "now": THEN });
    queue::enqueue(store, &OneEntry, &Passes, &NAMES, input).unwrap()
}

#[test]
fn a_new_job_is_updated_when_it_is_created_and_is_queued_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let first = enqueue(&store);
    assert_eq!(first["created"], true);
    assert_eq!(first["job"]["created_at"], THEN);
    assert_eq!(first["job"]["updated_at"], THEN);
    assert_eq!(first["job"]["state"], "queued");
    assert_eq!(first["job"]["revision"], 1);
    let second = enqueue(&store);
    assert_eq!(second["created"], false);
    assert_eq!(second["job"], first["job"]);
}

#[test]
fn a_write_keeps_the_commands_instant() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let job_id = enqueue(&store)["job"]["job_id"].clone();
    let input = json!({ "scope": scope(), "job_id": job_id, "now": LATER });
    let job = queue::cancel(&store, input).unwrap();
    assert_eq!(job["state"], "cancelled");
    assert_eq!(job["updated_at"], LATER);
    assert_eq!(job["created_at"], THEN);
    assert_eq!(job["revision"], 2);
}

#[test]
fn a_refused_token_marks_a_connected_account_for_reconnect_and_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    for (platform, state) in [("x", "connected"), ("threads", "not_connected")] {
        let fields = AccountFields {
            handle: "h".into(),
            display_name: "n".into(),
            account_kind: "unknown".into(),
            login_route: None,
            connection_state: state.into(),
            token_expires_at: None,
            sandbox_mechanics: "passed".into(),
            review_submission: "passed".into(),
            audience_visible: "passed".into(),
            quota_cooldown_until: None,
        };
        store
            .insert_account(&scope(), platform, &fields, THEN)
            .unwrap();
        store.set_reauth_required(&scope(), platform).unwrap();
    }
    let x = store.load_account(&scope(), "x").unwrap().unwrap();
    assert_eq!(
        (x.connection_state.as_str(), x.revision),
        ("reauth_required", 2)
    );
    let threads = store.load_account(&scope(), "threads").unwrap().unwrap();
    assert_eq!(
        (threads.connection_state.as_str(), threads.revision),
        ("not_connected", 1)
    );
}

#[test]
fn the_calendar_read_carries_the_first_comment() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    // The brief the entry belongs to is not what this test is about.
    store
        .conn()
        .execute_batch("PRAGMA foreign_keys = OFF")
        .unwrap();
    store
        .conn()
        .execute(
            "INSERT INTO calendar_entries (venture, channel, account, entry_id, brief_id, brief_revision, platform,
                format, caption, media_json, scheduled_at, timezone, local_time, state, revision, approval_state,
                approved_entry_revision, updated_at, first_comment)
             VALUES ('v', 'c', 'a', 'e', 'b', 1, 'x', 'text', 'hello', ?1, ?2, 'UTC', '2026-01-02T03:04', 'scheduled',
                3, 'approved', 3, ?2, 'more')",
            params![r#"[{"hash":"h","kind":"image"}]"#, THEN],
        )
        .unwrap();
    let entry = store.calendar_entry(&scope(), "e").unwrap().unwrap();
    assert_eq!(entry.first_comment.as_deref(), Some("more"));
    assert_eq!(entry.media[0].hash, "h");
    assert_eq!(
        (entry.revision, entry.approved_entry_revision),
        (3, Some(3))
    );
}

struct NoProofs;

impl GateHost for NoProofs {
    fn require_scope(&self, _: &Connection, _: &Scope) -> Result<(), GateError> {
        Ok(())
    }
    fn cited_proofs(
        &self,
        _: &Connection,
        _: &Scope,
        _: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, CitedProof>, GateError> {
        Ok(BTreeMap::new())
    }
}

impl PublishClaimReview for NoProofs {
    fn claims(
        &self,
        _: &Connection,
        _: &PostToGate<'_>,
        _: &PublicText,
    ) -> Result<Vec<GateClaim>, Fail> {
        Ok(Vec::new())
    }
    fn claim_check(&self, _: &Connection, _: &PostToGate<'_>) -> Result<GateVerdict, Fail> {
        Ok(GateVerdict::Unknown("no review".into()))
    }
}

#[test]
fn a_scope_with_no_policy_queues_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let gate = StorePublishGate {
        store: &store,
        host: &NoProofs,
        names: GateNames {
            rule_set_prefix: "made-up",
            citation_rule: "made-up.citation",
            number_rule: "made-up.number",
            percent_units: &["percent"],
            put_policy_command: "made-up.put",
        },
        review: &NoProofs,
    };
    let input = json!({ "scope": scope(), "entry_id": "e", "remote_account": "1", "now": THEN });
    let refused = queue::enqueue(&store, &OneEntry, &gate, &NAMES, input).unwrap_err();
    assert_eq!(refused.0, "text_gate_unknown");
}
