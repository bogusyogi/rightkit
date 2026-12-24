//! The table adapters against the migrated schema, with made-up rows: every column and bound value comes
//! back where it was put, and the guarded writes change only what their condition allows.

use rightkit_content_plan::calendar::{
    ApprovalWrite, BriefRow, CalendarStore, FailureResolution, StateWrite,
};
use rightkit_content_plan::protocol::CalendarEntry;
use rightkit_content_records::protocol::{
    ContentMediaItem, ContentOccurrence, ContentRecord, ContentVariant,
};
use rightkit_content_records::ContentStore;
use rightkit_db::rusqlite::{self, params, Connection};
use rightkit_research_digest::protocol::{
    DigestApplication, DigestEntry, DigestRecord, DigestSlotReservation,
};
use rightkit_research_digest::DigestStore;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{db_err, ChannelLookup, WriteTxn};
use rightkit_social_triggers::store::{
    Decision, NewProposal, Outcome, PrivateReplyLedger, RuleRow, TriggerStore,
};
use serde::Serialize;

use crate::{ChannelStore, Fail, StoreSql, Tables};

const T1: &str = "2026-01-02T03:04:05Z";
const T2: &str = "2026-01-03T03:04:05Z";
const T3: &str = "2026-01-04T03:04:05Z";

fn job_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE publish_jobs (job_id TEXT PRIMARY KEY, venture TEXT, channel TEXT, account TEXT,
         entry_id TEXT, status TEXT NOT NULL, updated_at TEXT);",
    )
}

struct Open {
    conn: Connection,
    _root: tempfile::TempDir,
}

fn open() -> Open {
    let root = tempfile::tempdir().unwrap();
    let store = ChannelStore {
        db_file: "made-up.sqlite",
        publish_jobs: job_table,
    };
    let (conn, _) = store.open(root.path()).unwrap();
    conn.execute_batch(
        "INSERT INTO channels (venture, channel, account, brand_code, monetised, asset_rights)
         VALUES ('v', 'c', 'a', 'b', 0, 'own');",
    )
    .unwrap();
    Open { conn, _root: root }
}

/// Rows of tables other features own, without the parent rows their foreign keys name.
fn seed(conn: &Connection, sql: &str) {
    conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
    conn.execute_batch(sql).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
}

impl StoreSql for Open {
    fn sql(&self) -> &Connection {
        &self.conn
    }
}

impl ChannelLookup for Open {
    fn channel_known(&self, venture: &str, channel: &str, _: Option<&str>) -> Result<bool, Fail> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM channels WHERE venture = ?1 AND channel = ?2",
                params![venture, channel],
                |r| Ok(r.get::<_, i64>(0)? > 0),
            )
            .map_err(db_err)
    }
}

impl WriteTxn for Open {
    fn write_txn(&self, body: &mut dyn FnMut() -> Result<(), Fail>) -> Result<(), Fail> {
        let tx = rightkit_db::write_txn_unchecked(&self.conn).map_err(db_err)?;
        body()?;
        tx.commit().map_err(db_err)
    }
}

/// The adapters under test call none of these; `DigestStore` only requires that the handle has them.
impl CalendarStore for Open {
    fn brief(&self, _: &Scope, _: &str, _: Option<i64>) -> Result<Option<BriefRow>, Fail> {
        unreachable!()
    }
    fn insert_brief(&self, _: &Scope, _: &str, _: &BriefRow) -> Result<(), Fail> {
        unreachable!()
    }
    fn load_entry(&self, _: &Scope, _: &str) -> Result<Option<CalendarEntry>, Fail> {
        unreachable!()
    }
    fn insert_entry(&self, _: &CalendarEntry) -> Result<(), Fail> {
        unreachable!()
    }
    fn update_entry(&self, _: &CalendarEntry, _: i64) -> Result<bool, Fail> {
        unreachable!()
    }
    fn write_approval(&self, _: &ApprovalWrite<'_>) -> Result<(), Fail> {
        unreachable!()
    }
    fn write_state(&self, _: &StateWrite<'_>) -> Result<bool, Fail> {
        unreachable!()
    }
    fn list_entries(
        &self,
        _: &Scope,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<Vec<CalendarEntry>, Fail> {
        unreachable!()
    }
    fn spacing_candidates(
        &self,
        _: &CalendarEntry,
        _: &str,
        _: &str,
    ) -> Result<Vec<(String, String)>, Fail> {
        unreachable!()
    }
    fn put_resolution(&self, _: &FailureResolution<'_>) -> Result<(), Fail> {
        unreachable!()
    }
}

fn scope() -> Scope {
    Scope {
        venture: "v".into(),
        channel: "c".into(),
        account: "a".into(),
    }
}

fn same<T: Serialize>(left: &T, right: &T) {
    assert_eq!(
        serde_json::to_value(left).unwrap(),
        serde_json::to_value(right).unwrap()
    );
}

fn occurrence(id: &str, at: &str) -> ContentOccurrence {
    ContentOccurrence {
        scope: scope(),
        occurrence_id: id.into(),
        content_id: "rec".into(),
        platform: "instagram".into(),
        calendar_entry_id: Some("entry".into()),
        caption_variant_id: Some("cap".into()),
        cta_variant_id: Some("cta".into()),
        scheduled_at: at.into(),
        state: "planned".into(),
        published_at: None,
        created_at: T1.into(),
        updated_at: T1.into(),
    }
}

#[test]
fn content_rows_come_back_as_written_and_writes_are_guarded() {
    let open = open();
    let store = Tables(&open);
    let scope = scope();
    let mut record = ContentRecord {
        scope: scope.clone(),
        content_id: "rec".into(),
        title: "title".into(),
        media: vec![ContentMediaItem {
            hash: "h".into(),
            kind: "video".into(),
            duration_ms: Some(7),
        }],
        base_caption: "base".into(),
        evergreen: true,
        cooldown_days: 3,
        expires_at: Some(T3.into()),
        state: "active".into(),
        withdrawal_reason: None,
        revision: 1,
        created_at: T1.into(),
        updated_at: T1.into(),
    };
    store.insert_record(&record).unwrap();
    same(&store.record(&scope, "rec").unwrap().unwrap(), &record);
    assert!(store.record_exists(&scope, "rec").unwrap());

    record.title = "title 2".into();
    record.base_caption = "base 2".into();
    record.evergreen = false;
    record.cooldown_days = 5;
    record.expires_at = None;
    record.revision = 2;
    record.updated_at = T2.into();
    assert!(store.put_record(&record, 1).unwrap());
    assert!(!store.put_record(&record, 1).unwrap());
    same(&store.records_of(&scope).unwrap()[0], &record);

    let cta = ContentVariant {
        scope: scope.clone(),
        variant_id: "cta".into(),
        content_id: "rec".into(),
        kind: "cta".into(),
        text: "act".into(),
        created_at: T1.into(),
    };
    let caption = ContentVariant {
        variant_id: "cap".into(),
        kind: "caption".into(),
        text: "say".into(),
        created_at: T2.into(),
        ..cta.clone()
    };
    store.insert_variant(&cta).unwrap();
    store.insert_variant(&caption).unwrap();
    same(&store.variant(&scope, "cta").unwrap().unwrap(), &cta);
    same(
        &store.variants_of(&scope, "rec").unwrap(),
        &vec![caption, cta],
    );
    record.revision = 3;
    assert!(store.bump_record(&record, 2).unwrap());

    let first = occurrence("o1", T2);
    store.insert_occurrence(&first).unwrap();
    store.insert_occurrence(&occurrence("o2", T3)).unwrap();
    same(&store.occurrence(&scope, "o1").unwrap().unwrap(), &first);
    assert!(store
        .mark_occurrence_published(&scope, "o1", T2, T3)
        .unwrap());
    assert!(!store.cancel_occurrence(&scope, "o1", T3).unwrap());
    assert!(store.cancel_occurrence(&scope, "o2", T3).unwrap());
    store.insert_occurrence(&occurrence("o3", T1)).unwrap();
    store.cancel_planned_for_record(&scope, "rec", T2).unwrap();
    let for_entry = store.occurrences_for_entry(&scope, "entry").unwrap();
    let states: Vec<_> = for_entry
        .iter()
        .map(|o| (o.occurrence_id.as_str(), o.state.as_str()))
        .collect();
    assert_eq!(
        states,
        [
            ("o3", "cancelled"),
            ("o1", "published"),
            ("o2", "cancelled")
        ]
    );
    assert_eq!(for_entry[1].published_at.as_deref(), Some(T2));
    assert_eq!(for_entry[1].updated_at, T3);
    same(&store.occurrences_of(&scope, "rec").unwrap(), &for_entry);

    record.state = "withdrawn".into();
    record.withdrawal_reason = Some("why".into());
    record.revision = 4;
    assert!(store.withdraw_record(&record, 3).unwrap());
    same(&store.record(&scope, "rec").unwrap().unwrap(), &record);

    store
        .insert_declared_metric(&scope, "rec", "views", T2)
        .unwrap();
    assert_eq!(
        store.declared_metric(&scope, "rec").unwrap(),
        Some(("views".to_string(), T2.to_string()))
    );

    seed(
        &open.conn,
        "INSERT INTO publish_jobs (job_id, venture, channel, account, entry_id, status, updated_at) VALUES
           ('j1', 'v', 'c', 'a', 'entry', 'complete', '2026-01-02T00:00:00Z'),
           ('j2', 'v', 'c', 'a', 'entry', 'complete', '2026-01-03T00:00:00Z'),
           ('j3', 'v', 'c', 'a', 'entry', 'failed', '2026-01-04T00:00:00Z');
         INSERT INTO metric_observations (venture, channel, account, job_id, platform, remote_post_id,
           published_at, metric, state, value, observed_at, window_name, source, pull_id) VALUES
           ('v', 'c', 'a', 'j2', 'instagram', 'r', 'p', 'views', 'value', '12', 'seen', 'lifetime', 'api', 'x'),
           ('v', 'c', 'a', 'j2', 'instagram', 'r', 'p', 'views', 'value', '99', 'seen', '24h', 'api', 'x');",
    );
    assert_eq!(
        store.latest_complete_job(&scope, "entry").unwrap(),
        Some(("j2".to_string(), "2026-01-03T00:00:00Z".to_string()))
    );
    let seen = store.lifetime_observations(&scope, "j2", "views").unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].state, "value");
    assert_eq!(seen[0].value.as_deref(), Some("12"));
    assert_eq!(seen[0].observed_at, "seen");
}

#[test]
fn comment_pages_follow_the_cursor_and_one_private_reply_is_claimed() {
    let open = open();
    let store = Tables(&open);
    let scope = scope();
    seed(
        &open.conn,
        "INSERT INTO inbox_events (event_id, body_sha256, seq, platform, scope_venture, scope_channel,
           scope_account, unmatched_account, recipient_id, kind, sender_id, text, event_time, oversize,
           raw_json, received_at, state) VALUES
           ('e1', 'd', 0, 'instagram', 'v', 'c', 'a', 0, 'me', 'comment', 's', 'hi', 'when', 0, '{}', 't1', 'open'),
           ('e2', 'd', 1, 'instagram', 'v', 'c', 'a', 0, 'me', 'comment', 's', 'hi', 'when', 0, '{}', 't2', 'open'),
           ('e3', 'd', 2, 'instagram', 'v', 'c', 'a', 0, 'me', 'comment', 's', 'hi', 'when', 0, '{}', 't2', 'open'),
           ('e4', 'd', 3, 'instagram', 'v', 'c', 'a', 0, 'me', 'comment', 's', 'hi', 'when', 0, '{}', 't3', 'handled'),
           ('e5', 'd', 4, 'instagram', 'v', 'c', 'a', 0, 'me', 'mention', 's', 'hi', 'when', 0, '{}', 't3', 'open');",
    );
    let mut seen = Vec::new();
    let mut after: Option<(String, String)> = None;
    loop {
        let cursor = after.as_ref().map(|(at, id)| (at.as_str(), id.as_str()));
        let rows = store
            .open_comments(&scope, "instagram", "r1", cursor, 1)
            .unwrap();
        let Some(row) = rows.first() else {
            break;
        };
        assert_eq!(row.sender.as_deref(), Some("s"));
        assert_eq!(row.recipient.as_deref(), Some("me"));
        assert_eq!(row.text.as_deref(), Some("hi"));
        assert_eq!(row.event_time.as_deref(), Some("when"));
        after = Some((row.received_at.clone(), row.event_id.clone()));
        seen.push(row.event_id.clone());
        assert!(seen.len() <= 3, "the cursor does not advance");
    }
    assert_eq!(seen, ["e3", "e2", "e1"]);

    let mut rule = RuleRow {
        scope: scope.clone(),
        rule_id: "r1".into(),
        platform: "instagram".into(),
        trigger_kind: "comment_keyword".into(),
        keyword: "word".into(),
        action_kind: "dm".into(),
        action_text: "text".into(),
        created_at: T1.into(),
        updated_at: T1.into(),
    };
    store.upsert_rule(&rule).unwrap();
    rule.keyword = "word 2".into();
    rule.created_at = T2.into();
    rule.updated_at = T2.into();
    store.upsert_rule(&rule).unwrap();
    rule.created_at = T1.into();
    let rules = store.rule_rows(&scope).unwrap();
    assert_eq!(format!("{rules:?}"), format!("{:?}", vec![rule]));
    assert_eq!(store.rule_count(&scope).unwrap(), 1);
    assert_eq!(
        store.rule_created_at(&scope, "r1").unwrap().as_deref(),
        Some(T1)
    );
    assert!(store.delete_rule(&scope, "r1").unwrap());
    assert!(!store.delete_rule(&scope, "r1").unwrap());

    assert_eq!(store.rate(&scope).unwrap(), None);
    store.put_rate(&scope, 4, T1).unwrap();
    store.put_rate(&scope, 6, T2).unwrap();
    assert_eq!(store.rate(&scope).unwrap(), Some(6));

    let first = NewProposal {
        proposal_id: "p1",
        scope: &scope,
        rule_id: "r1",
        platform: "instagram",
        trigger_kind: "comment_keyword",
        action_kind: "dm",
        subject_kind: "inbox_event",
        subject_id: "e1",
        subject_time: Some("when"),
        text: "text",
        evidence_json: "{\"sender_id\":\"s\"}",
        stamp: T1,
    };
    assert!(store.insert_proposal(&first).unwrap());
    assert!(!store.insert_proposal(&first).unwrap());
    let second = NewProposal {
        proposal_id: "p2",
        rule_id: "r2",
        ..first.clone()
    };
    assert!(store.insert_proposal(&second).unwrap());
    let left = store
        .open_comments(&scope, "instagram", "r1", None, 10)
        .unwrap();
    assert_eq!(left.len(), 2);

    let row = store.load_proposal(&scope, "p1").unwrap().unwrap();
    let p = &row.proposal;
    assert_eq!(row.evidence_json, first.evidence_json);
    assert_eq!(
        [
            &p.rule_id,
            &p.platform,
            &p.trigger_kind,
            &p.action_kind,
            &p.subject_kind,
            &p.subject_id,
            &p.text,
            &p.state,
            &p.created_at,
        ],
        [
            "r1",
            "instagram",
            "comment_keyword",
            "dm",
            "inbox_event",
            "e1",
            "text",
            "pending",
            T1,
        ]
    );
    assert_eq!(p.subject_time.as_deref(), Some("when"));

    let claimed = |except: &str| store.dm_claimed(&scope, "instagram", "e1", except).unwrap();
    assert!(!claimed("p2"));
    let approve = Decision {
        scope: &scope,
        proposal_id: "p1",
        state: "approved",
        by: "person",
        stamp: T2,
        reason: Some("fine"),
        claimed_at: Some(T2),
    };
    assert_eq!(store.set_decision(&approve).unwrap(), 1);
    assert_eq!(store.set_decision(&approve).unwrap(), 0);
    assert!(claimed("p2"));
    assert!(!claimed("p1"));
    assert_eq!(
        store.claims_since(&scope, T1).unwrap(),
        (1, Some(T2.to_string()))
    );
    assert_eq!(store.claims_since(&scope, T2).unwrap(), (0, None));
    let done = Outcome {
        scope: &scope,
        proposal_id: "p1",
        state: "executed",
        detail: "sent",
        stamp: T3,
    };
    assert_eq!(store.set_outcome(&done).unwrap(), 1);
    assert_eq!(store.set_outcome(&done).unwrap(), 0);
    assert!(claimed("p2"));
    let after = store
        .list_proposals(&scope, Some("executed"), 10)
        .unwrap()
        .remove(0)
        .proposal;
    assert_eq!(after.decided_by.as_deref(), Some("person"));
    assert_eq!(after.decided_at.as_deref(), Some(T2));
    assert_eq!(after.decision_reason.as_deref(), Some("fine"));
    assert_eq!(after.outcome_detail, "sent");
    assert_eq!(after.updated_at, T3);
    assert_eq!(store.list_proposals(&scope, None, 10).unwrap().len(), 2);

    assert_eq!(store.outcome_of("e1").unwrap(), None);
    assert!(!store.opted_out(&scope, "s").unwrap());
    seed(
        &open.conn,
        "INSERT INTO dm_outcomes (event_id, platform, venture, channel, account, comment_id, recipient_id,
           outcome, decided_at) VALUES ('e1', 'instagram', 'v', 'c', 'a', 'm', 's', 'unknown', 't');
         INSERT INTO dm_opt_outs (venture, channel, account, recipient_id, by, at)
           VALUES ('v', 'c', 'a', 's', 'person', 't');",
    );
    assert_eq!(store.outcome_of("e1").unwrap().as_deref(), Some("unknown"));
    assert!(store.opted_out(&scope, "s").unwrap());
}

#[test]
fn digest_rows_come_back_as_written_and_repeats_are_ignored() {
    let open = open();
    let store = Tables(&open);
    let scope = scope();
    let digest = DigestRecord {
        scope: scope.clone(),
        digest_id: "d".into(),
        digest_date: "2026-01-02".into(),
        entries: vec![DigestEntry {
            entry_id: "de".into(),
            topic: "topic".into(),
            finding: "finding".into(),
            source: "path:1".into(),
            fetched_on: "2026-01-01".into(),
            platform: "instagram".into(),
            format: "reel".into(),
        }],
        created_at: T1.into(),
    };
    store.insert_digest(&digest).unwrap();
    same(&store.digest(&scope, "d").unwrap().unwrap(), &digest);
    same(&store.digests(&scope).unwrap(), &vec![digest.clone()]);

    seed(
        &open.conn,
        "INSERT INTO calendar_entries (venture, channel, account, entry_id, brief_id, brief_revision, platform,
           format, caption, media_json, scheduled_at, timezone, local_time, state, revision, approval_state,
           updated_at) VALUES ('v', 'c', 'a', 'entry', 'brief', 1, 'instagram', 'reel', '', '[]', 'at', 'UTC',
           'at', 'draft', 1, 'none', 't');",
    );
    assert_eq!(
        store.entry_times(&scope).unwrap(),
        [("entry".to_string(), "at".to_string())]
    );

    let application = DigestApplication {
        digest_id: "d".into(),
        digest_entry_id: "de".into(),
        brief_id: "brief".into(),
        entry_id: "entry".into(),
        applied_at: T2.into(),
    };
    assert!(store.insert_application(&scope, &application).unwrap());
    assert!(!store.insert_application(&scope, &application).unwrap());
    same(
        &store.applications(&scope, "d").unwrap(),
        &vec![application],
    );

    let reservation = DigestSlotReservation {
        digest_id: "d".into(),
        digest_entry_id: "de".into(),
        entry_id: "entry".into(),
        scheduled_at: T3.into(),
        reserved_at: T2.into(),
    };
    store.insert_reservation(&scope, &reservation).unwrap();
    store.insert_reservation(&scope, &reservation).unwrap();
    same(
        &store.reservations(&scope, None).unwrap(),
        &vec![reservation.clone()],
    );
    same(
        &store.reservations(&scope, Some("d")).unwrap(),
        &vec![reservation],
    );
    assert!(store
        .reservations(&scope, Some("other"))
        .unwrap()
        .is_empty());
    assert!(store.delete_reservation(&scope, "d", "de").unwrap());
    assert!(!store.delete_reservation(&scope, "d", "de").unwrap());
}
