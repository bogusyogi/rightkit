//! Outgoing content briefs (`brief_out.*`), the delivery envelopes that answer them (`delivery.*`) and
//! `contract.check`, over the channel store's `outgoing_briefs` and `delivery_envelopes` tables. Every contract
//! rule is `rightkit-contracts`'s: version negotiation, then schema and semantic rules (`validate`), then the
//! typed view (`check_typed`), stopping at the first stage that refuses. No network call is made and no media
//! file is opened: an envelope names media by its blake3 hash, and the hash is only stored. `now` is an input,
//! used only for stamps.
//!
//! - `brief_out.put` stores a valid content brief under a caller-chosen `request_id`, state `issued`. The same
//!   id with an identical document is a no-op; a different document is `request_mismatch`.
//! - `delivery.accept` stores a valid delivery envelope, keyed by its own `envelopeId`, for the brief named by
//!   `request_id` (`brief_mismatch` otherwise). A brief holds one envelope per `deliverable` key. `final`
//!   (default true) moves the brief to `delivered`; `final` false moves an `issued` brief to `partial`.
//! - [`accept_batch`] accepts several envelopes of one engine result in a single transaction.
//!
//! Every stored-data command checks its scope against a stored channel (`foreign_scope` otherwise).

use std::path::Path;

use rightkit_contracts::types::{ContentBrief, DeliveryEnvelope};
use rightkit_contracts::{check_typed, negotiate, validate, Contract, ContractError};
use rightkit_db::rusqlite::{params, Connection, OptionalExtension, Row};
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::channels::require_channel;
use crate::contracts_wire::{
    BriefOutGetInput, BriefOutListInput, BriefOutListOutput, BriefOutPutInput, BriefOutPutOutput,
    BriefOutRecord, ContractCheckInput, ContractCheckOutput, DeliveryAcceptInput,
    DeliveryAcceptOutput, DeliveryGetInput, DeliveryListInput, DeliveryListOutput,
    DeliveryOutboundInput, DeliveryOutboundOutput, DeliveryRecord, OutboundObject,
};
use crate::{ChannelStore, Fail};

/// Methods that write. A dry run reports these and writes nothing.
pub const CONTRACT_WRITE_METHODS: &[&str] = &["brief_out.put", "delivery.accept"];

/// Every method [`dispatch`] routes.
pub const CONTRACT_METHODS: &[&str] = &[
    "contract.check",
    "brief_out.put",
    "brief_out.get",
    "brief_out.list",
    "delivery.accept",
    "delivery.get",
    "delivery.list",
    "delivery.outbound",
];

/// The channel store as the contract commands use it.
#[derive(Clone, Copy, Debug)]
pub struct ContractStore {
    pub channels: ChannelStore,
    /// The route `delivery.outbound` names for the upload of an envelope.
    pub upload_route: &'static str,
}

impl ContractStore {
    fn open(&self, root: &Path) -> Result<Connection, Fail> {
        self.channels.open(root).map(|(conn, _)| conn)
    }
}

/// Request ids are 1 to this many bytes: letters, digits, `-`, `_`, `.` and `:`.
const MAX_ID: usize = 128;

/// The deliverable key of an envelope accepted without one, and of every envelope stored before schema v23.
pub const DEFAULT_DELIVERABLE: &str = "";

const BRIEF_COLUMNS: &str =
    "request_id, brief_id, revision, state, document_json, created_at, updated_at, partial_delivery";

const DELIVERY_COLUMNS: &str =
    "envelope_id, request_id, brief_id, brief_revision, deliverable, document_json, accepted_at";

const INSERT_BRIEF: &str = "
INSERT INTO outgoing_briefs (venture, channel, account, request_id, brief_id, revision, state, document_json,
    created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'issued', ?7, ?8, ?8)";

const MARK_DELIVERED: &str = "
UPDATE outgoing_briefs SET state = 'delivered', updated_at = ?5
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND request_id = ?4";

/// A brief that is still `issued` has envelopes but the engine's result was partial. A delivered brief is not moved back.
const MARK_PARTIAL: &str = "
UPDATE outgoing_briefs SET partial_delivery = 1, updated_at = ?5
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND request_id = ?4 AND state = 'issued'";

const INSERT_DELIVERY: &str = "
INSERT INTO delivery_envelopes (venture, channel, account, envelope_id, request_id, brief_id, brief_revision,
    deliverable, document_json, accepted_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";

type BriefRow = (String, String, i64, String, String, String, String, i64);
type DeliveryRow = (String, String, String, i64, String, String, String);

fn bad(msg: impl Into<String>) -> Fail {
    ("bad_input", msg.into())
}

fn db_err(e: impl std::fmt::Display) -> Fail {
    ("db_error", e.to_string())
}

fn internal(e: impl std::fmt::Display) -> Fail {
    ("internal", e.to_string())
}

fn encoded(value: serde_json::Result<Value>) -> Result<Value, Fail> {
    value.map_err(internal)
}

fn not_found(what: &str, id: &str) -> Fail {
    ("not_found", format!("no {what} {id} for this scope"))
}

fn parse<T: DeserializeOwned>(input: Value, method: &str) -> Result<T, Fail> {
    serde_json::from_value(input).map_err(|e| bad(format!("{method} input: {e}")))
}

fn id_ok(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_ID
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

fn check_id(raw: &str, what: &str) -> Result<(), Fail> {
    if id_ok(raw) {
        Ok(())
    } else {
        Err(bad(format!(
            "{what} must be 1 to {MAX_ID} letters, digits, '-', '_', '.' or ':', got {raw:?}"
        )))
    }
}

/// The stage that refused a document, and the crate's messages for it.
struct Refusal {
    stage: &'static str,
    errors: Vec<String>,
}

fn refusal(err: &ContractError) -> Refusal {
    let stage = if err.is_version_refusal() {
        "version"
    } else {
        match err {
            ContractError::WrongContract { .. } => "contract",
            ContractError::Schema { .. } => "schema",
            ContractError::Semantic { .. } => "semantic",
            // Only `Parse` remains: the typed view could not read a document the schema accepted.
            _ => "typed",
        }
    };
    let errors = match err {
        ContractError::Schema { errors, .. } => errors.clone(),
        other => vec![other.to_string()],
    };
    Refusal { stage, errors }
}

/// The crate's pipeline, in order: version negotiation, then schema and semantic rules (`validate`), then the
/// typed view (`check_typed`). Stops at the first refusal.
fn check_document(contract: Contract, document: &Value) -> Result<(), Refusal> {
    let offered = document
        .get("contractVersion")
        .and_then(Value::as_str)
        .ok_or_else(|| refusal(&ContractError::MissingVersion { contract }))?;
    negotiate(contract, offered).map_err(|e| refusal(&e))?;
    validate(contract, document).map_err(|e| refusal(&e))?;
    let text = serde_json::to_string(document).map_err(|e| Refusal {
        stage: "typed",
        errors: vec![e.to_string()],
    })?;
    check_typed(contract, &text).map_err(|e| refusal(&e))
}

fn contract_invalid(contract: Contract, refused: Refusal) -> Fail {
    (
        "contract_invalid",
        format!(
            "{} refused at stage {}: {}",
            contract.name(),
            refused.stage,
            refused.errors.join("; ")
        ),
    )
}

/// The typed view of a document that has already passed `check_document`.
fn typed<T: DeserializeOwned>(document: &Value) -> Result<T, Fail> {
    serde_json::from_value(document.clone()).map_err(internal)
}

/// `contract.check` names only the two contracts this module serves.
fn served_contract(name: &str) -> Result<Contract, Fail> {
    match Contract::from_name(name) {
        Some(c @ (Contract::ContentBrief | Contract::DeliveryEnvelope)) => Ok(c),
        _ => Err(bad(format!(
            "contract must be content-brief or delivery-envelope, got {name}"
        ))),
    }
}

fn brief_row(r: &Row<'_>) -> rightkit_db::rusqlite::Result<BriefRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
    ))
}

/// The reported state: the stored `state`, except that an `issued` brief with the partial flag is `partial`.
fn reported_state(state: String, partial_delivery: i64) -> String {
    if state == "issued" && partial_delivery != 0 {
        "partial".to_string()
    } else {
        state
    }
}

fn brief_record(
    scope: &Scope,
    row: BriefRow,
    deliveries: Vec<DeliveryRecord>,
) -> Result<BriefOutRecord, Fail> {
    let (
        request_id,
        brief_id,
        revision,
        state,
        document_json,
        created_at,
        updated_at,
        partial_delivery,
    ) = row;
    Ok(BriefOutRecord {
        scope: scope.clone(),
        request_id,
        brief_id,
        revision,
        state: reported_state(state, partial_delivery),
        document: serde_json::from_str(&document_json).map_err(internal)?,
        deliveries,
        created_at,
        updated_at,
    })
}

/// Every envelope of one scope, or of one request, by accept time then envelope id.
fn load_deliveries(
    conn: &Connection,
    scope: &Scope,
    request_id: Option<&str>,
) -> Result<Vec<DeliveryRecord>, Fail> {
    let sql = format!(
        "SELECT {DELIVERY_COLUMNS} FROM delivery_envelopes
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND (?4 IS NULL OR request_id = ?4)
         ORDER BY accepted_at ASC, envelope_id ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(
            params![scope.venture, scope.channel, scope.account, request_id],
            delivery_row,
        )
        .map_err(db_err)?;
    let mut deliveries = Vec::new();
    for row in rows {
        deliveries.push(delivery_record(scope, row.map_err(db_err)?)?);
    }
    Ok(deliveries)
}

fn load_brief(
    conn: &Connection,
    scope: &Scope,
    request_id: &str,
) -> Result<Option<BriefOutRecord>, Fail> {
    let sql = format!(
        "SELECT {BRIEF_COLUMNS} FROM outgoing_briefs
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND request_id = ?4"
    );
    let row = conn
        .query_row(
            &sql,
            params![scope.venture, scope.channel, scope.account, request_id],
            brief_row,
        )
        .optional()
        .map_err(db_err)?;
    match row {
        Some(r) => {
            let deliveries = load_deliveries(conn, scope, Some(request_id))?;
            brief_record(scope, r, deliveries).map(Some)
        }
        None => Ok(None),
    }
}

fn load_briefs(conn: &Connection, scope: &Scope) -> Result<Vec<BriefOutRecord>, Fail> {
    let sql = format!(
        "SELECT {BRIEF_COLUMNS} FROM outgoing_briefs
         WHERE venture = ?1 AND channel = ?2 AND account = ?3
         ORDER BY request_id ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err)?;
    let rows = stmt
        .query_map(
            params![scope.venture, scope.channel, scope.account],
            brief_row,
        )
        .map_err(db_err)?;
    let mut stored = Vec::new();
    for row in rows {
        stored.push(row.map_err(db_err)?);
    }
    let mut deliveries = load_deliveries(conn, scope, None)?;
    let mut briefs = Vec::new();
    for row in stored {
        let (mine, rest): (Vec<DeliveryRecord>, Vec<DeliveryRecord>) =
            deliveries.into_iter().partition(|d| d.request_id == row.0);
        deliveries = rest;
        briefs.push(brief_record(scope, row, mine)?);
    }
    Ok(briefs)
}

fn delivery_row(r: &Row<'_>) -> rightkit_db::rusqlite::Result<DeliveryRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
    ))
}

fn delivery_record(scope: &Scope, row: DeliveryRow) -> Result<DeliveryRecord, Fail> {
    let (
        envelope_id,
        request_id,
        brief_id,
        brief_revision,
        deliverable,
        document_json,
        accepted_at,
    ) = row;
    Ok(DeliveryRecord {
        scope: scope.clone(),
        envelope_id,
        request_id,
        brief_id,
        brief_revision,
        deliverable,
        document: serde_json::from_str(&document_json).map_err(internal)?,
        accepted_at,
    })
}

/// One delivery, by its own envelope id.
fn load_delivery(
    conn: &Connection,
    scope: &Scope,
    envelope_id: &str,
) -> Result<Option<DeliveryRecord>, Fail> {
    let sql = format!(
        "SELECT {DELIVERY_COLUMNS} FROM delivery_envelopes
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND envelope_id = ?4"
    );
    let row = conn
        .query_row(
            &sql,
            params![scope.venture, scope.channel, scope.account, envelope_id],
            delivery_row,
        )
        .optional()
        .map_err(db_err)?;
    row.map(|r| delivery_record(scope, r)).transpose()
}

/// The envelope a request already holds for one deliverable key, if any.
fn load_delivery_for(
    conn: &Connection,
    scope: &Scope,
    request_id: &str,
    deliverable: &str,
) -> Result<Option<DeliveryRecord>, Fail> {
    let sql = format!(
        "SELECT {DELIVERY_COLUMNS} FROM delivery_envelopes
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND request_id = ?4 AND deliverable = ?5"
    );
    let row = conn
        .query_row(
            &sql,
            params![
                scope.venture,
                scope.channel,
                scope.account,
                request_id,
                deliverable
            ],
            delivery_row,
        )
        .optional()
        .map_err(db_err)?;
    row.map(|r| delivery_record(scope, r)).transpose()
}

/// Route one method of this module. Unknown methods are `unknown_method`.
pub fn dispatch(
    store: &ContractStore,
    root: &Path,
    method: &str,
    input: Value,
) -> Result<Value, Fail> {
    match method {
        "contract.check" => contract_check(input),
        "brief_out.put" => brief_out_put(store, root, input),
        "brief_out.get" => brief_out_get(store, root, input),
        "brief_out.list" => brief_out_list(store, root, input),
        "delivery.accept" => delivery_accept(store, root, input),
        "delivery.get" => delivery_get(store, root, input),
        "delivery.list" => delivery_list(store, root, input),
        "delivery.outbound" => delivery_outbound(store, root, input),
        other => Err(("unknown_method", format!("unknown method: {other}"))),
    }
}

/// `contract.check`: runs the crate's stages on one document and reports the outcome. A refusal is `ok` false
/// with the stage named, not a command error. Writes nothing.
fn contract_check(input: Value) -> Result<Value, Fail> {
    let req: ContractCheckInput = parse(input, "contract.check")?;
    let contract = served_contract(&req.contract)?;
    let document = req.document.ok_or_else(|| bad("document is required"))?;
    let version = document
        .get("contractVersion")
        .and_then(Value::as_str)
        .map(str::to_string);
    let out = match check_document(contract, &document) {
        Ok(()) => ContractCheckOutput {
            ok: true,
            contract: contract.name().to_string(),
            version,
            stage_failed: None,
            errors: Vec::new(),
        },
        Err(refused) => ContractCheckOutput {
            ok: false,
            contract: contract.name().to_string(),
            version,
            stage_failed: Some(refused.stage.to_string()),
            errors: refused.errors,
        },
    };
    encoded(serde_json::to_value(out))
}

/// `brief_out.put`: validates the brief, then stores it once under its request id. An identical repeat is a
/// no-op with `unchanged` true; a different document under the same id is `request_mismatch`.
fn brief_out_put(store: &ContractStore, root: &Path, input: Value) -> Result<Value, Fail> {
    let req: BriefOutPutInput = parse(input, "brief_out.put")?;
    check_id(&req.request_id, "request_id")?;
    let stamp = time::format_instant(time::parse_instant(&req.now, "now")?);
    check_document(Contract::ContentBrief, &req.document)
        .map_err(|r| contract_invalid(Contract::ContentBrief, r))?;
    let brief: ContentBrief = typed(&req.document)?;
    let document_json = serde_json::to_string(&req.document).map_err(internal)?;

    let mut conn = store.open(root)?;
    let tx = rightkit_db::write_txn(&mut conn).map_err(db_err)?;
    require_channel(&tx, &req.scope)?;
    check_brief_channel(&req.document, &req.scope)?;
    let unchanged = match load_brief(&tx, &req.scope, &req.request_id)? {
        Some(stored) => {
            if stored.document != req.document {
                return Err((
                    "request_mismatch",
                    format!(
                        "request {} is already stored with a different brief; an outgoing brief is immutable",
                        req.request_id
                    ),
                ));
            }
            true
        }
        None => {
            tx.execute(
                INSERT_BRIEF,
                params![
                    req.scope.venture,
                    req.scope.channel,
                    req.scope.account,
                    req.request_id,
                    brief.brief_id,
                    brief.revision as i64,
                    document_json,
                    stamp
                ],
            )
            .map_err(db_err)?;
            false
        }
    };
    let record = load_brief(&tx, &req.scope, &req.request_id)?
        .ok_or_else(|| not_found("outgoing brief", &req.request_id))?;
    tx.commit().map_err(db_err)?;
    encoded(serde_json::to_value(BriefOutPutOutput {
        record,
        unchanged,
    }))
}

/// `brief_out.get`: one outgoing brief in scope.
fn brief_out_get(store: &ContractStore, root: &Path, input: Value) -> Result<Value, Fail> {
    let req: BriefOutGetInput = parse(input, "brief_out.get")?;
    let conn = store.open(root)?;
    require_channel(&conn, &req.scope)?;
    let record = load_brief(&conn, &req.scope, &req.request_id)?
        .ok_or_else(|| not_found("outgoing brief", &req.request_id))?;
    encoded(serde_json::to_value(record))
}

/// `brief_out.list`: every outgoing brief in one scope, ordered by request id.
fn brief_out_list(store: &ContractStore, root: &Path, input: Value) -> Result<Value, Fail> {
    let req: BriefOutListInput = parse(input, "brief_out.list")?;
    let conn = store.open(root)?;
    require_channel(&conn, &req.scope)?;
    let briefs = load_briefs(&conn, &req.scope)?;
    encoded(serde_json::to_value(BriefOutListOutput {
        scope: req.scope,
        briefs,
    }))
}

/// A deliverable key: at most `MAX_ID` bytes, no control characters. The empty key is the default; `delivery.accept`
/// refuses it as a given value, and `accept_batch` takes it from an engine row that has no key.
fn deliverable_ok(raw: &str) -> bool {
    raw.len() <= MAX_ID && !raw.chars().any(char::is_control)
}

fn check_deliverable(raw: &str) -> Result<(), Fail> {
    if deliverable_ok(raw) {
        Ok(())
    } else {
        Err(bad(format!(
            "deliverable must be at most {MAX_ID} bytes with no control characters, got {raw:?}"
        )))
    }
}

/// Moves the brief after an accepted envelope: `delivered` when final, else an `issued` brief becomes `partial`.
fn mark_brief(
    tx: &Connection,
    scope: &Scope,
    request_id: &str,
    is_final: bool,
    stamp: &str,
) -> Result<(), Fail> {
    let sql = if is_final {
        MARK_DELIVERED
    } else {
        MARK_PARTIAL
    };
    tx.execute(
        sql,
        params![
            scope.venture,
            scope.channel,
            scope.account,
            request_id,
            stamp
        ],
    )
    .map_err(db_err)?;
    Ok(())
}

/// A brief's own `channel` must be the scope it is stored and answered under.
fn check_brief_channel(document: &Value, scope: &Scope) -> Result<(), Fail> {
    let Some(channel) = document.get("channel") else {
        return Ok(());
    };
    let field = |key: &str| channel.get(key).and_then(Value::as_str);
    if field("venture") == Some(scope.venture.as_str())
        && field("channel") == Some(scope.channel.as_str())
        && field("account") == Some(scope.account.as_str())
    {
        return Ok(());
    }
    Err((
        "channel_mismatch",
        format!(
            "the brief names channel {channel}, but the command scope is venture={} channel={} account={}",
            scope.venture, scope.channel, scope.account
        ),
    ))
}

/// Every media hash an envelope payload names: string values under a key `hash` or ending in `Hash`.
fn media_hashes_of(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                match item {
                    Value::String(text) if key == "hash" || key.ends_with("Hash") => {
                        out.push(text.clone())
                    }
                    other => media_hashes_of(other, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| media_hashes_of(item, out)),
        _ => {}
    }
}

/// `blake3:` and exactly 64 lower-case hex digits.
fn hash_well_formed(text: &str) -> bool {
    text.strip_prefix("blake3:").is_some_and(|hex| {
        hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Media hashes of an envelope must be well formed and, when the caller verified some, be among them.
fn check_media_hashes(document: &Value, verified: Option<&[String]>) -> Result<(), Fail> {
    let mut named = Vec::new();
    if let Some(payload) = document.get("payload") {
        media_hashes_of(payload, &mut named);
    }
    for hash in &named {
        if !hash_well_formed(hash) {
            return Err((
                "media_hash_invalid",
                format!("media hash {hash:?} is not blake3: and 64 lower-case hex digits"),
            ));
        }
    }
    if let Some(verified) = verified {
        for hash in &named {
            if !verified.contains(hash) {
                return Err((
                    "media_hash_mismatch",
                    format!("the envelope names media {hash}, which is not among the hashes verified against the media bytes"),
                ));
            }
        }
    }
    Ok(())
}

/// The envelope stored by one `accept_in_tx`, and whether this call stored it.
struct Accepted {
    delivery: DeliveryRecord,
    recorded: bool,
}

/// One envelope offered to a request.
struct Offered<'a> {
    request_id: &'a str,
    deliverable: &'a str,
    document: &'a Value,
    is_final: bool,
    stamp: &'a str,
    verified: Option<&'a [String]>,
}

/// The shared acceptance rule, inside the caller's transaction. Validates the envelope, checks it names the stored
/// brief, and then: a replay of the stored envelope (same request, deliverable and content) stores nothing; a
/// different envelope under the same envelope id is `envelope_mismatch`; a different envelope for a (request,
/// deliverable) that already has one is `already_delivered`; otherwise the envelope is stored. The brief then moves
/// to `delivered` when `is_final`, else an `issued` brief is flagged `partial`. A refusal leaves the transaction
/// to the caller, which drops it.
fn accept_in_tx(tx: &Connection, scope: &Scope, offered: Offered<'_>) -> Result<Accepted, Fail> {
    let Offered {
        request_id,
        deliverable,
        document,
        is_final,
        stamp,
        verified,
    } = offered;
    check_document(Contract::DeliveryEnvelope, document)
        .map_err(|r| contract_invalid(Contract::DeliveryEnvelope, r))?;
    check_media_hashes(document, verified)?;
    let envelope: DeliveryEnvelope = typed(document)?;
    let document_json = serde_json::to_string(document).map_err(internal)?;
    let brief = load_brief(tx, scope, request_id)?.ok_or_else(|| {
        (
            "unknown_request",
            format!("no outgoing brief for request {request_id} in this scope"),
        )
    })?;
    check_brief_channel(&brief.document, scope)?;
    if brief.brief_id != envelope.brief_id || brief.revision as u64 != envelope.brief_revision {
        return Err((
            "brief_mismatch",
            format!(
                "envelope {} names brief {} revision {}, but request {} is brief {} revision {}",
                envelope.envelope_id,
                envelope.brief_id,
                envelope.brief_revision,
                request_id,
                brief.brief_id,
                brief.revision
            ),
        ));
    }
    if let Some(stored) = load_delivery(tx, scope, &envelope.envelope_id)? {
        if stored.request_id != request_id
            || stored.deliverable != deliverable
            || stored.document != *document
        {
            return Err((
                "envelope_mismatch",
                format!(
                    "envelope {} is already accepted with different content, for another request or under another deliverable; an envelope is immutable",
                    envelope.envelope_id
                ),
            ));
        }
        // A replay changes no envelope, but a final replay completes a brief an earlier call left partial.
        if is_final && brief.state != "delivered" {
            mark_brief(tx, scope, request_id, true, stamp)?;
        }
        return Ok(Accepted {
            delivery: stored,
            recorded: false,
        });
    }
    if load_delivery_for(tx, scope, request_id, deliverable)?.is_some() {
        return Err((
            "already_delivered",
            format!(
                "request {request_id} already holds an envelope for deliverable {deliverable:?}; a second, different envelope cannot be accepted"
            ),
        ));
    }
    tx.execute(
        INSERT_DELIVERY,
        params![
            scope.venture,
            scope.channel,
            scope.account,
            envelope.envelope_id,
            request_id,
            envelope.brief_id,
            envelope.brief_revision as i64,
            deliverable,
            document_json,
            stamp
        ],
    )
    .map_err(db_err)?;
    mark_brief(tx, scope, request_id, is_final, stamp)?;
    let delivery = load_delivery(tx, scope, &envelope.envelope_id)?
        .ok_or_else(|| not_found("delivery envelope", &envelope.envelope_id))?;
    Ok(Accepted {
        delivery,
        recorded: true,
    })
}

/// `delivery.accept`: see `accept_in_tx`. `deliverable` defaults to the empty key and `final` to true, which is the
/// single-envelope behaviour every caller had before schema v23.
fn delivery_accept(store: &ContractStore, root: &Path, input: Value) -> Result<Value, Fail> {
    let req: DeliveryAcceptInput = parse(input, "delivery.accept")?;
    check_id(&req.request_id, "request_id")?;
    let deliverable = match req.deliverable.as_deref() {
        None => DEFAULT_DELIVERABLE,
        Some("") => return Err(bad("deliverable, when given, must not be empty")),
        Some(given) => {
            check_deliverable(given)?;
            given
        }
    };
    let is_final = req.final_.unwrap_or(true);
    let stamp = time::format_instant(time::parse_instant(&req.now, "now")?);

    let mut conn = store.open(root)?;
    let tx = rightkit_db::write_txn(&mut conn).map_err(db_err)?;
    require_channel(&tx, &req.scope)?;
    let accepted = accept_in_tx(
        &tx,
        &req.scope,
        Offered {
            request_id: &req.request_id,
            deliverable,
            document: &req.document,
            is_final,
            stamp: &stamp,
            verified: req.media_hashes.as_deref(),
        },
    )?;
    let brief = load_brief(&tx, &req.scope, &req.request_id)?
        .ok_or_else(|| not_found("outgoing brief", &req.request_id))?;
    tx.commit().map_err(db_err)?;
    encoded(serde_json::to_value(DeliveryAcceptOutput {
        delivery: accepted.delivery,
        brief,
        recorded: accepted.recorded,
    }))
}

/// One envelope of an engine result, with the row key the engine gave it (empty when the row has none).
pub struct BatchEnvelope {
    pub deliverable: String,
    pub document: Value,
}

/// Accepts every envelope of one engine result for `request_id` in a single transaction: all are stored or, if any
/// is refused (the refusal's code and message are returned), none. `is_final` is true for an engine result of
/// `done` (the brief becomes `delivered`) and false for `partial` (an `issued` brief becomes `partial`). Returns the
/// stored envelopes in the order given. Not a routed method; the dispatch module calls it.
pub fn accept_batch(
    store: &ContractStore,
    root: &Path,
    scope: &Scope,
    request_id: &str,
    envelopes: &[BatchEnvelope],
    is_final: bool,
    now: &str,
) -> Result<Vec<DeliveryRecord>, Fail> {
    check_id(request_id, "request_id")?;
    let stamp = time::format_instant(time::parse_instant(now, "now")?);
    for envelope in envelopes {
        check_deliverable(&envelope.deliverable)?;
    }
    let mut conn = store.open(root)?;
    let tx = rightkit_db::write_txn(&mut conn).map_err(db_err)?;
    require_channel(&tx, scope)?;
    let mut stored = Vec::new();
    for envelope in envelopes {
        let accepted = accept_in_tx(
            &tx,
            scope,
            Offered {
                request_id,
                deliverable: &envelope.deliverable,
                document: &envelope.document,
                is_final,
                stamp: &stamp,
                verified: None,
            },
        )?;
        stored.push(accepted.delivery);
    }
    tx.commit().map_err(db_err)?;
    Ok(stored)
}

/// `delivery.get`: one accepted delivery in scope, by its envelope id.
fn delivery_get(store: &ContractStore, root: &Path, input: Value) -> Result<Value, Fail> {
    let req: DeliveryGetInput = parse(input, "delivery.get")?;
    let conn = store.open(root)?;
    require_channel(&conn, &req.scope)?;
    let delivery = load_delivery(&conn, &req.scope, &req.envelope_id)?
        .ok_or_else(|| not_found("delivery envelope", &req.envelope_id))?;
    encoded(serde_json::to_value(delivery))
}

/// `delivery.list`: every accepted delivery in one scope, by accept time then envelope id.
fn delivery_list(store: &ContractStore, root: &Path, input: Value) -> Result<Value, Fail> {
    let req: DeliveryListInput = parse(input, "delivery.list")?;
    let conn = store.open(root)?;
    require_channel(&conn, &req.scope)?;
    let deliveries = load_deliveries(&conn, &req.scope, None)?;
    encoded(serde_json::to_value(DeliveryListOutput {
        scope: req.scope,
        deliveries,
    }))
}

/// `delivery.outbound`: one stored envelope as the bytes a device sends to the daemon (an upload of the envelope
/// document), with its size and SHA-256. Reads only; the engine makes no network call. The device performs the
/// upload with the daemon client, so the daemon holds the envelope as a committed object.
fn delivery_outbound(store: &ContractStore, root: &Path, input: Value) -> Result<Value, Fail> {
    let req: DeliveryOutboundInput = parse(input, "delivery.outbound")?;
    let conn = store.open(root)?;
    require_channel(&conn, &req.scope)?;
    let delivery = load_delivery(&conn, &req.scope, &req.envelope_id)?
        .ok_or_else(|| not_found("delivery envelope", &req.envelope_id))?;
    let text = serde_json::to_string(&delivery.document).map_err(internal)?;
    let mut media_hashes = Vec::new();
    if let Some(payload) = delivery.document.get("payload") {
        media_hashes_of(payload, &mut media_hashes);
    }
    media_hashes.sort();
    media_hashes.dedup();
    encoded(serde_json::to_value(DeliveryOutboundOutput {
        scope: req.scope,
        envelope_id: delivery.envelope_id,
        request_id: delivery.request_id,
        deliverable: delivery.deliverable,
        route: store.upload_route.to_string(),
        object: OutboundObject {
            size: text.len() as u64,
            sha256: rightkit_fs::digest::sha256_bytes(text.as_bytes()),
            text,
        },
        media_hashes,
    }))
}
