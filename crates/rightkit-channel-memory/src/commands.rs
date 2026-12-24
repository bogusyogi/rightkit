//! The `memory.*` commands over a store the application implements ([`MemoryStore`]): `memory.put`, `memory.get`,
//! `memory.history` and `memory.banned`. Each revision is one `channel-memory.v1` document; this crate validates
//! it and owns the author gate.
//!
//! - Proofs are not in the document: every revision is written with `proofs: []`. Conflicts are daemon-owned:
//!   every revision is written with `conflicts: []`.
//! - `memory.put` is a compare-and-swap on the revision. `expected_revision` must equal the latest stored revision
//!   (0 when none), else `revision_conflict`. The new revision is `expected_revision + 1` and supersedes the one
//!   before it. Over a stored revision, [`check_write`] refuses a `skill` or `daemon` put that changes anything but
//!   observations and lessons (`E_AUTHOR_FORBIDDEN`, nothing stored).
//! - Open ruling (PostRight audit a05 P1-1): with no stored revision the gate compares the proposed document with
//!   itself, so a `skill` or `daemon` put can write revision 1 with any content. This is the behaviour the
//!   commands had before they moved here; it is not decided.
//! - Identical content is a no-op: `unchanged` is true and nothing is written. Content is compared by its hash,
//!   which covers the typed document with `revision`, `supersedes` and `createdAt` zeroed.
//! - `memory.banned` exposes the latest revision's banned moves and phrases.
//!
//! Every command checks its scope against a stored channel (`foreign_scope` otherwise). The document's own `scope`
//! must match the request (`E_FOREIGN_SCOPE`). No network call is made. No clock is read except `now` when the
//! caller omits it.

use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::util::{
    bad, internal, parse_input, require_channel, to_value, ChannelLookup,
};
pub use rightkit_social_publish::Fail;
use serde_json::{json, Map, Value};

use crate::ids::text_hash;
use crate::protocol::{
    MemoryBannedInput, MemoryBannedMove, MemoryBannedOutput, MemoryGetInput, MemoryGetOutput,
    MemoryHistoryInput, MemoryHistoryOutput, MemoryPutInput, MemoryPutOutput, MemoryRevisionRow,
    Scope,
};
use crate::{
    check_write, parse as parse_document, AppliesTo, Author, ChannelMemory, Intent, MemoryError,
    Scope as MemoryScope, WriteRequest,
};

/// Methods that write. A dry run reports these and writes nothing.
pub const WRITE_METHODS: &[&str] = &["memory.put"];

/// Every method [`dispatch`] routes.
pub const METHODS: &[&str] = &[
    "memory.put",
    "memory.get",
    "memory.history",
    "memory.banned",
];

/// The fields the store sets. A document that names one of them is refused: the caller cannot choose a revision,
/// a time, or a proof.
const STORE_OWNED: [&str; 5] = ["revision", "supersedes", "createdAt", "proofs", "conflicts"];

/// The stored form of one revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRevision {
    pub revision: i64,
    pub supersedes: Option<i64>,
    pub author: String,
    pub created_at: String,
    pub content_hash: String,
    pub document_json: String,
}

/// Reads of the stored revisions of one scope. [`ChannelLookup`] answers whether the scope is a stored channel.
pub trait MemoryReads: ChannelLookup {
    /// The latest revision (`revision` None) or the named one.
    fn revision(
        &self,
        scope: &Scope,
        revision: Option<i64>,
    ) -> Result<Option<StoredRevision>, Fail>;

    /// Every revision of the scope without documents, newest first.
    fn history(&self, scope: &Scope) -> Result<Vec<MemoryRevisionRow>, Fail>;
}

/// The store inside one write transaction. Rows can be added only here.
pub trait MemoryTx: MemoryReads {
    fn insert_revision(&self, scope: &Scope, row: &StoredRevision) -> Result<(), Fail>;
}

/// The application's channel memory records.
pub trait MemoryStore: MemoryReads {
    /// Runs `body` in one write transaction: commit on `Ok`, roll back on `Err`. The transaction must take the
    /// write lock before `body` reads, so that no other writer can move the revision between `memory.put`'s
    /// comparison and its insert.
    fn write_txn(
        &mut self,
        body: &mut dyn FnMut(&dyn MemoryTx) -> Result<(), Fail>,
    ) -> Result<(), Fail>;
}

/// Route one `memory.*` method. `open` is called only after the input has been checked, so a refused input does not
/// open, create or migrate the store. Unknown methods are `unknown_method`.
pub fn dispatch<S: MemoryStore>(
    open: impl FnOnce() -> Result<S, Fail>,
    method: &str,
    input: Value,
) -> Result<Value, Fail> {
    match method {
        "memory.put" => put(open, input),
        "memory.get" => get(open, input),
        "memory.history" => history(open, input),
        "memory.banned" => banned(open, input),
        other => Err(("unknown_method", format!("unknown method: {other}"))),
    }
}

/// This crate's refusal as (code, detail). A reason code passes through unchanged; the other variants name the
/// stage that refused. A schema refusal's detail is `path: message` for each failing path.
fn refusal(error: MemoryError) -> Fail {
    match error {
        MemoryError::Refused { code, detail } => (code.as_str(), detail),
        MemoryError::Parse { message } => ("parse", message),
        MemoryError::Schema { errors } => ("schema", errors.join("; ")),
        MemoryError::Semantic { rule } => ("semantic", rule),
        other => ("contract", other.to_string()),
    }
}

fn memory_scope(scope: &Scope) -> MemoryScope {
    MemoryScope {
        venture: scope.venture.clone(),
        channel: scope.channel.clone(),
        account: scope.account.clone(),
    }
}

fn decode(document_json: &str) -> Result<ChannelMemory, Fail> {
    serde_json::from_str(document_json)
        .map_err(|e| internal(format!("stored channel memory does not decode: {e}")))
}

fn not_found(revision: Option<i64>) -> Fail {
    match revision {
        Some(n) => (
            "not_found",
            format!("no channel memory revision {n} for this scope"),
        ),
        None => ("not_found", "no channel memory for this scope".to_string()),
    }
}

/// The document as the hash sees it: the revision bookkeeping zeroed, so the same content hashes the same at
/// every revision.
fn content_text(memory: &ChannelMemory) -> Result<String, Fail> {
    let mut content = memory.clone();
    content.revision = 0;
    content.supersedes = None;
    content.created_at = String::new();
    serde_json::to_string(&content).map_err(internal)
}

fn applies_name(kind: AppliesTo) -> &'static str {
    match kind {
        AppliesTo::Hook => "hook",
        AppliesTo::Script => "script",
        AppliesTo::Caption => "caption",
        AppliesTo::Carousel => "carousel",
        AppliesTo::Any => "any",
    }
}

/// A `memory.put` whose input has been checked and that has not yet read the store.
struct Put {
    scope: Scope,
    author: Author,
    author_name: String,
    expected_revision: i64,
    base_revision: u32,
    stamp: String,
    document: Map<String, Value>,
}

/// `memory.put`: stores one new revision, or reports `unchanged` for identical content.
fn put<S: MemoryStore>(
    open: impl FnOnce() -> Result<S, Fail>,
    input: Value,
) -> Result<Value, Fail> {
    let req: MemoryPutInput = parse_input(input, "memory.put")?;
    let author: Author =
        serde_json::from_value(Value::String(req.author.clone())).map_err(|_| {
            bad(format!(
                "author must be adrian, skill or daemon, got {}",
                req.author
            ))
        })?;
    let base_revision = u32::try_from(req.expected_revision)
        .map_err(|_| bad("expected_revision must be 0 or more"))?;
    let stamp = time::format_instant(time::now_secs(req.now.as_deref())?);
    let Value::Object(document) = req.document else {
        return Err(bad("document must be a JSON object"));
    };
    for key in STORE_OWNED {
        if document.contains_key(key) {
            return Err(bad(format!(
                "document.{key} is set by the store: remove it"
            )));
        }
    }

    let put = Put {
        scope: req.scope,
        author,
        author_name: req.author,
        expected_revision: req.expected_revision,
        base_revision,
        stamp,
        document,
    };
    let mut store = open()?;
    let mut output = None;
    store.write_txn(&mut |tx| {
        output = Some(write_revision(tx, &put)?);
        Ok(())
    })?;
    to_value(&output.ok_or_else(|| internal("the transaction produced no result"))?)
}

/// The part of `memory.put` inside the write transaction. Order: scope, the compare-and-swap, the document (set by
/// the store, then this crate's schema and semantic rules), the document's scope and memory id, the author gate,
/// then the content comparison.
fn write_revision(tx: &dyn MemoryTx, put: &Put) -> Result<MemoryPutOutput, Fail> {
    require_channel(tx, &put.scope)?;
    let head = tx.revision(&put.scope, None)?;
    let latest = head.as_ref().map_or(0, |s| s.revision);
    if put.expected_revision != latest {
        return Err((
            "revision_conflict",
            format!(
                "channel memory is at revision {latest}; expected_revision {} is stale",
                put.expected_revision
            ),
        ));
    }

    let next = latest + 1;
    let mut document = put.document.clone();
    document.insert("revision".into(), json!(next));
    if latest > 0 {
        document.insert("supersedes".into(), json!(latest));
    }
    document.insert("createdAt".into(), json!(put.stamp));
    document.insert("proofs".into(), json!([]));
    document.insert("conflicts".into(), json!([]));
    let text = serde_json::to_string(&Value::Object(document)).map_err(internal)?;
    let proposed = parse_document(&text).map_err(refusal)?;
    proposed
        .ensure_scope(&memory_scope(&put.scope))
        .map_err(refusal)?;

    let current = match &head {
        Some(stored) => {
            let current = decode(&stored.document_json)?;
            if current.memory_id != proposed.memory_id {
                return Err(bad(format!(
                    "memoryId is fixed per scope: stored is {}, the document names {}",
                    current.memory_id, proposed.memory_id
                )));
            }
            current
        }
        // No head yet: the gate runs with the proposed document as its own revision 0. Only the author and
        // intent gate can refuse, because the frozen-content check needs a different head (open ruling a05
        // P1-1, see the module doc).
        None => ChannelMemory {
            revision: 0,
            supersedes: None,
            ..proposed.clone()
        },
    };
    let request = WriteRequest {
        author: put.author,
        // Only Adrian edits the frozen view; every other author is an observer, and `check_write` refuses any change
        // outside observations, lessons, collected proofs and daemon conflicts with E_AUTHOR_FORBIDDEN.
        intent: if put.author == Author::Adrian {
            Intent::Edit
        } else {
            Intent::Observe
        },
        base_revision: put.base_revision,
        proposed: proposed.clone(),
    };
    check_write(&current, &request).map_err(refusal)?;

    let hash = text_hash(&content_text(&proposed)?);
    if let Some(stored) = &head {
        if stored.content_hash == hash {
            return Ok(MemoryPutOutput {
                scope: put.scope.clone(),
                revision: stored.revision,
                unchanged: true,
                content_hash: hash,
                author: stored.author.clone(),
                created_at: stored.created_at.clone(),
            });
        }
    }

    let row = StoredRevision {
        revision: next,
        supersedes: (latest > 0).then_some(latest),
        author: put.author_name.clone(),
        created_at: put.stamp.clone(),
        content_hash: hash,
        document_json: serde_json::to_string(&proposed).map_err(internal)?,
    };
    tx.insert_revision(&put.scope, &row)?;
    Ok(MemoryPutOutput {
        scope: put.scope.clone(),
        revision: row.revision,
        unchanged: false,
        content_hash: row.content_hash,
        author: row.author,
        created_at: row.created_at,
    })
}

/// `memory.get`: the latest revision, or the named one, with its document.
fn get<S: MemoryStore>(
    open: impl FnOnce() -> Result<S, Fail>,
    input: Value,
) -> Result<Value, Fail> {
    let req: MemoryGetInput = parse_input(input, "memory.get")?;
    let store = open()?;
    require_channel(&store, &req.scope)?;
    let stored = store
        .revision(&req.scope, req.revision)?
        .ok_or_else(|| not_found(req.revision))?;
    let document: Value = serde_json::from_str(&stored.document_json)
        .map_err(|e| internal(format!("stored channel memory does not decode: {e}")))?;
    to_value(&MemoryGetOutput {
        scope: req.scope,
        revision: stored.revision,
        supersedes: stored.supersedes,
        author: stored.author,
        created_at: stored.created_at,
        content_hash: stored.content_hash,
        document,
    })
}

/// `memory.history`: every revision of this scope, newest first, without documents.
fn history<S: MemoryStore>(
    open: impl FnOnce() -> Result<S, Fail>,
    input: Value,
) -> Result<Value, Fail> {
    let req: MemoryHistoryInput = parse_input(input, "memory.history")?;
    let store = open()?;
    require_channel(&store, &req.scope)?;
    let revisions = store.history(&req.scope)?;
    to_value(&MemoryHistoryOutput {
        scope: req.scope,
        revisions,
    })
}

/// `memory.banned`: the latest revision's banned moves and banned phrases, in a flat shape a text gate can read.
/// `not_found` when no revision is stored.
fn banned<S: MemoryStore>(
    open: impl FnOnce() -> Result<S, Fail>,
    input: Value,
) -> Result<Value, Fail> {
    let req: MemoryBannedInput = parse_input(input, "memory.banned")?;
    let store = open()?;
    require_channel(&store, &req.scope)?;
    let stored = store
        .revision(&req.scope, None)?
        .ok_or_else(|| not_found(None))?;
    let memory = decode(&stored.document_json)?;
    let moves = memory
        .banned_moves
        .iter()
        .map(|m| MemoryBannedMove {
            id: m.id.clone(),
            applies_to: applies_name(m.applies_to).to_string(),
            description: m.description.clone(),
            phrases: m.phrases.clone(),
        })
        .collect();
    to_value(&MemoryBannedOutput {
        scope: req.scope,
        revision: stored.revision,
        moves,
        banned_phrases: memory.banned_phrases,
    })
}
