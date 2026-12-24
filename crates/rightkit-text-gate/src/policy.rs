//! The policy store: append-only numbered revisions per scope, checked before they are stored.

use rightkit_db::rusqlite::{params, Connection, Row};
use rightkit_review::RuleSet;
use rightkit_social_publish::protocol::Scope;
use serde_json::json;

use crate::error::GateError;
use crate::rules::build_rules;
use crate::types::{GateHost, GateNames, GatePolicy, GatePolicyBody, GatePolicyPutOutput};

/// The gate's two tables, for the host's own migration list. They reference the host's
/// `channels (venture, channel, account)`. Existing databases depend on these bytes.
pub const SCHEMA: &str = "
CREATE TABLE gate_policies (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    policy_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, revision),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account)
);
CREATE TABLE gate_records (
    venture TEXT NOT NULL,
    channel TEXT NOT NULL,
    account TEXT NOT NULL,
    record_seq INTEGER NOT NULL CHECK (record_seq >= 1),
    subject_id TEXT NOT NULL,
    text_hash TEXT NOT NULL,
    policy_revision INTEGER NOT NULL,
    disposition TEXT NOT NULL CHECK (disposition IN ('pass', 'hold', 'block')),
    record_json TEXT NOT NULL,
    checked_at TEXT NOT NULL,
    PRIMARY KEY (venture, channel, account, record_seq),
    FOREIGN KEY (venture, channel, account) REFERENCES channels (venture, channel, account),
    FOREIGN KEY (venture, channel, account, policy_revision) REFERENCES gate_policies (venture, channel, account, revision)
);
CREATE INDEX gate_records_by_subject ON gate_records (venture, channel, account, subject_id, record_seq);
";

/// Largest threshold accepted, in thousandths (1,000,000.000).
const MILLI_MAX: i64 = 1_000_000_000;
/// Longest phrase or opener list a policy may hold.
const LIST_MAX: usize = 1_000;

fn trimmed_list(list: Vec<String>) -> Vec<String> {
    list.into_iter().map(|s| s.trim().to_string()).collect()
}

/// Trims the lists, checks every number against its domain, and lets `rightkit-review` refuse what it
/// refuses (an empty list, an empty phrase, an opener that is not one to three words).
pub fn clean_policy(
    names: &GateNames,
    mut body: GatePolicyBody,
) -> Result<GatePolicyBody, GateError> {
    body.banned_phrases = trimmed_list(body.banned_phrases);
    body.stock_openers = trimmed_list(body.stock_openers);
    if body.banned_phrases.len() > LIST_MAX || body.stock_openers.len() > LIST_MAX {
        return Err(GateError::bad(format!(
            "a policy list holds at most {LIST_MAX} entries"
        )));
    }
    if body.min_words == 0 {
        return Err(GateError::bad("min_words must be at least 1"));
    }
    if body.variance_min_sentences == 0 || body.tricolon_min_sentences == 0 {
        return Err(GateError::bad(
            "variance_min_sentences and tricolon_min_sentences must be at least 1",
        ));
    }
    let numbers = [
        (
            "dash_max_per_100_words_milli",
            body.dash_max_per_100_words_milli,
        ),
        (
            "semicolon_max_per_100_words_milli",
            body.semicolon_max_per_100_words_milli,
        ),
        ("variance_min_milli", body.variance_min_milli),
        (
            "tricolon_max_per_100_sentences_milli",
            body.tricolon_max_per_100_sentences_milli,
        ),
    ];
    for (name, value) in numbers {
        if !(0..=MILLI_MAX).contains(&value) {
            return Err(GateError::bad(format!(
                "{name} must be between 0 and {MILLI_MAX}, got {value}"
            )));
        }
    }
    let rules = build_rules(
        names,
        &body,
        Vec::new(),
        json!({ "claims": [] }),
        json!({ "claims": [] }),
    );
    RuleSet::new(&format!("{}.validate", names.rule_set_prefix), 1, rules)
        .map_err(|e| GateError::bad(format!("gate policy is not valid: {e}")))?;
    Ok(body)
}

fn read_policy_row(scope: &Scope, r: &Row<'_>) -> Result<GatePolicy, GateError> {
    let revision: i64 = r.get(0).map_err(GateError::db)?;
    let json: String = r.get(1).map_err(GateError::db)?;
    let created_at: String = r.get(2).map_err(GateError::db)?;
    let policy: GatePolicyBody = serde_json::from_str(&json)
        .map_err(|e| GateError::db(format!("stored gate policy revision {revision}: {e}")))?;
    Ok(GatePolicy {
        scope: scope.clone(),
        revision,
        policy,
        created_at,
    })
}

/// The latest policy revision of the scope, or the one named. `None` when there is none.
pub(crate) fn load_policy(
    conn: &Connection,
    scope: &Scope,
    revision: Option<i64>,
) -> Result<Option<GatePolicy>, GateError> {
    let mut stmt = conn
        .prepare(
            "SELECT revision, policy_json, created_at FROM gate_policies
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND (?4 IS NULL OR revision = ?4)
             ORDER BY revision DESC LIMIT 1",
        )
        .map_err(GateError::db)?;
    let mut rows = stmt
        .query(params![
            scope.venture,
            scope.channel,
            scope.account,
            revision
        ])
        .map_err(GateError::db)?;
    let found = rows.next().map_err(GateError::db)?;
    match found {
        Some(row) => read_policy_row(scope, row).map(Some),
        None => Ok(None),
    }
}

pub(crate) fn policy_missing(names: &GateNames, scope: &Scope, revision: Option<i64>) -> GateError {
    let which = match revision {
        Some(r) => format!("revision {r} of the gate policy"),
        None => "a gate policy".to_string(),
    };
    GateError::new(
        "policy_missing",
        format!(
            "no {which} for venture={} channel={} account={}; {} one first",
            scope.venture, scope.channel, scope.account, names.put_policy_command
        ),
    )
}

/// Appends the next policy revision for the scope; never an edit. A body equal to the latest revision
/// returns that revision with `created` false. `expected_revision`, when given, must be the latest (0 when
/// there is none). `stamp` is the host's formatted current instant.
pub fn put_policy<H: GateHost + ?Sized>(
    conn: &mut Connection,
    host: &H,
    names: &GateNames,
    scope: &Scope,
    body: GatePolicyBody,
    expected_revision: Option<i64>,
    stamp: &str,
) -> Result<GatePolicyPutOutput, GateError> {
    let body = clean_policy(names, body)?;
    let tx = rightkit_db::write_txn(conn).map_err(GateError::db)?;
    host.require_scope(&tx, scope)?;
    let latest = load_policy(&tx, scope, None)?;
    let current = latest.as_ref().map_or(0, |p| p.revision);
    if let Some(expected) = expected_revision {
        if expected != current {
            return Err(GateError::new(
                "revision_conflict",
                format!(
                    "the gate policy is at revision {current}; expected_revision {expected} is stale"
                ),
            ));
        }
    }
    if let Some(existing) = latest {
        if existing.policy == body {
            return Ok(GatePolicyPutOutput {
                policy: existing,
                created: false,
            });
        }
    }
    let revision = current + 1;
    let stored = serde_json::to_string(&body).map_err(GateError::internal)?;
    tx.execute(
        "INSERT INTO gate_policies (venture, channel, account, revision, policy_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            scope.venture,
            scope.channel,
            scope.account,
            revision,
            stored,
            stamp
        ],
    )
    .map_err(GateError::db)?;
    tx.commit().map_err(GateError::db)?;
    Ok(GatePolicyPutOutput {
        policy: GatePolicy {
            scope: scope.clone(),
            revision,
            policy: body,
            created_at: stamp.to_string(),
        },
        created: true,
    })
}

/// The latest revision, or the one named. No policy is `policy_missing`.
pub fn get_policy<H: GateHost + ?Sized>(
    conn: &Connection,
    host: &H,
    names: &GateNames,
    scope: &Scope,
    revision: Option<i64>,
) -> Result<GatePolicy, GateError> {
    host.require_scope(conn, scope)?;
    load_policy(conn, scope, revision)?.ok_or_else(|| policy_missing(names, scope, revision))
}
