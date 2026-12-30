//! Candidate SQLite authority for the existing rightkit-sync-v2/1 roster, log and checkpoints.
//!
//! This is a storage/ordering component, not a network server. The caller must authenticate and
//! authorize the request before constructing a Scope from the authenticated principal, not from
//! JSON or query fields. The authority never sees an unlock key, decrypted item or credential.
//! Do not point it at a client vault or an existing Worker database.

#![forbid(unsafe_code)]

use std::{collections::BTreeMap, path::PathBuf};

use rightkit_db::{
    rusqlite::{params, Connection, OptionalExtension, TransactionBehavior},
    DbOptions, DurabilityProfile,
};
use serde::Serialize;

use crate::{
    chain_link,
    codec::{hex_32, valid_name},
    DeviceId, Hash, OpKind, OpPage, PushItem, Roster, RosterEntry, ServerOp, SignedCheckpoint,
    SignedOp, MAX_CIPHERTEXT, ZERO_HASH,
};

const APPLICATION_ID: u32 = 0x52505632; // RPV2
const MAX_SEQUENCE: u64 = 9_007_199_254_740_991;
const MAX_ROSTER: usize = 1_024;
const MAX_PAGE: usize = 200;
const MAX_BATCH: usize = 40;
const MAX_PUSH_BYTES: usize = 2 * 1024 * 1024;
const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_LOG_QUOTA_BYTES: u64 = 50 * 1024 * 1024;

mod files;
pub use files::{DeviceScope, FileRequest, FileResponse, StagedDownload, StagedUpload};

type Result<T> = std::result::Result<T, AuthorityError>;

#[derive(Debug, thiserror::Error)]
pub enum AuthorityError {
    #[error("{code}")]
    Refused { status: u16, code: &'static str },
    #[error("native authority path is unavailable")]
    Io(#[from] std::io::Error),
    #[error("native authority blob storage is unavailable")]
    Blob(#[from] rightkit_fs::FsError),
    #[error("native authority storage is unavailable")]
    Database(#[from] rightkit_db::DbError),
    #[error("native authority transaction failed")]
    Sql(#[from] rightkit_db::rusqlite::Error),
    #[error("native authority data failed encoding")]
    Encoding(#[from] serde_json::Error),
    #[error("native authority state is inconsistent")]
    Corrupt,
}
fn refused(status: u16, code: &'static str) -> AuthorityError {
    AuthorityError::Refused { status, code }
}

/// Namespace obtained from a trusted ingress. Constructing this value does not authenticate anyone.
pub struct Scope {
    app: String,
    account: String,
}
impl Scope {
    pub fn for_authenticated_principal(app: &str, account: &str) -> Result<Self> {
        if !valid_name(app) || !valid_name(account) {
            return Err(refused(400, "invalid_scope"));
        }
        Ok(Self {
            app: app.to_owned(),
            account: account.to_owned(),
        })
    }
}

#[derive(Debug, Serialize)]
pub struct RosterPage {
    pub entries: Vec<RosterEntry>,
    pub more: bool,
    pub head_seq: u64,
    #[serde(with = "hex_32")]
    pub head_hash: Hash,
}
#[derive(Debug, Serialize)]
pub struct RosterWrite {
    pub outcome: &'static str,
    pub head_seq: u64,
    #[serde(with = "hex_32")]
    pub head_hash: Hash,
}
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LogOutcome {
    Accepted {
        server_seq: u64,
        #[serde(with = "hex_32")]
        link: Hash,
    },
    Duplicate {
        server_seq: u64,
        #[serde(with = "hex_32")]
        link: Hash,
    },
    Rejected {
        permanent: bool,
        code: &'static str,
        message: &'static str,
    },
}
#[derive(Debug, Serialize)]
pub struct LogWrite {
    pub outcomes: Vec<LogOutcome>,
    pub head_seq: u64,
    #[serde(with = "hex_32")]
    pub head_link: Hash,
}
#[derive(Debug, Serialize)]
pub struct CheckpointPage {
    pub checkpoints: Vec<SignedCheckpoint>,
    pub floors: BTreeMap<DeviceId, u64>,
}

#[derive(Clone)]
struct Head {
    seq: u64,
    link: Hash,
    used: u64,
}

/// One handle per worker, to an authority-only database. SQLite serializes writers across handles.
pub struct NativeAuthority {
    conn: Connection,
    log_quota_bytes: u64,
    file_quota_bytes: u64,
    blob_dir: PathBuf,
}
impl NativeAuthority {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let mut options = DbOptions::new(path);
        options.durability = DurabilityProfile::Full;
        options.foreign_keys = true;
        // Do not apply writer pragmas to an existing unrelated database.
        if options.path.try_exists()? {
            let read = options.open_read_only()?;
            check_layout(&read)?;
        }
        let mut conn = options.open_writer()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = check_layout(&tx)?;
        let database = std::fs::canonicalize(&options.path)?;
        let mut leaf = database
            .file_name()
            .ok_or(AuthorityError::Corrupt)?
            .to_os_string();
        leaf.push(".sealed-blobs");
        let blob_dir = database.with_file_name(leaf);
        rightkit_fs::atomic::create_dir_all_durable(&blob_dir, true)?;
        // Retry an interrupted directory creation's parent sync even when the leaf already exists.
        rightkit_fs::atomic::try_sync_dir(database.parent().ok_or(AuthorityError::Corrupt)?)?;
        if version == 0 {
            tx.execute_batch(
                "CREATE TABLE roster (
                    app TEXT NOT NULL, account TEXT NOT NULL, seq INTEGER NOT NULL,
                    body BLOB NOT NULL, PRIMARY KEY (app,account,seq)
                 ) WITHOUT ROWID;
                 CREATE TABLE log (
                    app TEXT NOT NULL, account TEXT NOT NULL, seq INTEGER NOT NULL,
                    op_id TEXT NOT NULL, link BLOB NOT NULL, bytes_cum INTEGER NOT NULL,
                    body BLOB NOT NULL, PRIMARY KEY (app,account,seq), UNIQUE (app,account,op_id)
                 ) WITHOUT ROWID;
                 CREATE TABLE checkpoint (
                    app TEXT NOT NULL, account TEXT NOT NULL, device TEXT NOT NULL,
                    floor INTEGER NOT NULL, body BLOB NOT NULL, PRIMARY KEY (app,account,device)
                 ) WITHOUT ROWID;",
            )?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
        }
        if version < 2 {
            tx.execute_batch(
                "CREATE TABLE sealed_file (
                    app TEXT NOT NULL, account TEXT NOT NULL, id TEXT NOT NULL,
                    size INTEGER NOT NULL CHECK(size>0), uploaded INTEGER NOT NULL,
                    digest BLOB NOT NULL CHECK(length(digest)=32),
                    PRIMARY KEY (app,account,id)
                 ) WITHOUT ROWID;
                 CREATE TABLE sealed_chunk (
                    app TEXT NOT NULL, account TEXT NOT NULL, id TEXT NOT NULL,
                    ordinal INTEGER NOT NULL, body BLOB NOT NULL CHECK(length(body) BETWEEN 1 AND 65536),
                    PRIMARY KEY (app,account,id,ordinal),
                    FOREIGN KEY (app,account,id) REFERENCES sealed_file(app,account,id) ON DELETE CASCADE
                 ) WITHOUT ROWID;",
            )?;
        }
        if version < 3 {
            // A NULL blob name keeps v2 inline files readable without rewriting an existing authority.
            tx.execute_batch(
                "ALTER TABLE sealed_file ADD COLUMN blob_name TEXT;
                 CREATE UNIQUE INDEX sealed_file_blob ON sealed_file(blob_name)
                     WHERE blob_name IS NOT NULL;",
            )?;
            tx.pragma_update(None, "user_version", 3)?;
        }
        tx.commit()?;
        Ok(Self {
            conn,
            log_quota_bytes: DEFAULT_LOG_QUOTA_BYTES,
            file_quota_bytes: 1024 * 1024 * 1024,
            blob_dir,
        })
    }

    /// Set the log ciphertext limit per app/account; 0 allows no new ciphertext.
    pub fn set_log_quota_bytes(&mut self, bytes: u64) {
        self.log_quota_bytes = bytes;
    }

    pub fn roster_since(&mut self, scope: &Scope, after: u64, limit: usize) -> Result<RosterPage> {
        let limit = page_limit(after, limit)?;
        let tx = self.conn.transaction()?;
        let roster = read_roster(&tx, scope)?;
        let (head_seq, head_hash) = roster
            .as_ref()
            .map_or((0, ZERO_HASH), |r| (r.head_seq(), r.head_hash()));
        let mut entries = roster
            .as_ref()
            .map_or(&[][..], Roster::entries)
            .iter()
            .filter(|entry| entry.seq > after)
            .take(limit + 1)
            .cloned()
            .collect::<Vec<_>>();
        let more = entries.len() > limit;
        entries.truncate(limit);
        tx.commit()?;
        Ok(RosterPage {
            entries,
            more,
            head_seq,
            head_hash,
        })
    }

    pub fn roster_append(&mut self, scope: &Scope, entry: &RosterEntry) -> Result<RosterWrite> {
        if entry.account != scope.account {
            return Err(refused(422, "account_mismatch"));
        }
        let body = serde_json::to_vec(entry)?;
        if body.len() > 8 * 1024 {
            return Err(refused(413, "body_too_large"));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut roster = read_roster(&tx, scope)?
            .unwrap_or_else(|| Roster::new(&scope.account, entry.device.clone()));
        let outcome = if let Some(saved) = roster.entry(entry.seq) {
            if saved != entry {
                return Err(refused(409, "seq_taken"));
            }
            "already_present"
        } else {
            if entry.seq != roster.head_seq() + 1 {
                return Err(refused(422, "seq_gap"));
            }
            if entry.seq > MAX_ROSTER as u64 {
                return Err(refused(422, "roster_full"));
            }
            if entry.prev_hash != roster.head_hash() {
                return Err(refused(422, "prev_hash_mismatch"));
            }
            if link_at(&tx, scope, entry.log_seq)? != Some(entry.log_link) {
                return Err(refused(422, "log_position_mismatch"));
            }
            roster
                .apply(entry)
                .map_err(|e| refused(422, roster_code(e)))?;
            tx.execute(
                "INSERT INTO roster VALUES (?1,?2,?3,?4)",
                params![scope.app, scope.account, sql_i64(entry.seq)?, body],
            )?;
            "appended"
        };
        let response = RosterWrite {
            outcome,
            head_seq: roster.head_seq(),
            head_hash: roster.head_hash(),
        };
        tx.commit()?;
        Ok(response)
    }

    pub fn push(&mut self, scope: &Scope, batch: &[PushItem]) -> Result<LogWrite> {
        if batch.is_empty() || batch.len() > MAX_BATCH {
            return Err(refused(400, "bad_batch"));
        }
        let size = batch
            .iter()
            .fold(0usize, |n, item| n.saturating_add(item.op.ciphertext.len()));
        if size > MAX_PUSH_BYTES {
            return Err(refused(413, "body_too_large"));
        }
        let cap = self.log_quota_bytes;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let roster = read_roster(&tx, scope)?;
        let mut head = log_head(&tx, scope)?;
        require_floor(&tx, scope, &head)?;
        let mut outcomes = Vec::with_capacity(batch.len());
        let mut seen_ids = std::collections::BTreeSet::new();
        for item in batch {
            outcomes.push(append_one(
                &tx,
                scope,
                roster.as_ref(),
                cap,
                &mut head,
                &mut seen_ids,
                item,
            )?);
        }
        tx.commit()?;
        Ok(LogWrite {
            outcomes,
            head_seq: head.seq,
            head_link: head.link,
        })
    }

    pub fn pull(
        &mut self,
        scope: &Scope,
        cursor: u64,
        limit: usize,
        device: Option<&DeviceId>,
    ) -> Result<OpPage> {
        let limit = page_limit(cursor, limit)?;
        let tx = self.conn.transaction()?;
        let head = log_head(&tx, scope)?;
        let account_floor = require_floor(&tx, scope, &head)?;
        if let Some(device) = device {
            let roster = read_roster(&tx, scope)?;
            if roster
                .as_ref()
                .and_then(|r| r.device(device))
                .is_some_and(|d| d.revoked.is_some())
            {
                return Err(refused(409, "device_revoked"));
            }
        }
        if cursor > head.seq {
            return Err(refused(409, "cursor_ahead"));
        }
        let prev_link = link_at(&tx, scope, cursor)?.ok_or(AuthorityError::Corrupt)?;
        let (mut ops, mut bytes) = (Vec::new(), 0usize);
        {
            let mut stmt = tx.prepare(
                "SELECT seq,length(body),body FROM log WHERE app=?1 AND account=?2 AND seq>?3 ORDER BY seq LIMIT ?4",
            )?;
            let mut rows = stmt.query(params![
                scope.app,
                scope.account,
                sql_i64(cursor)?,
                sql_i64(limit)?
            ])?;
            while let Some(row) = rows.next()? {
                let seq = from_sql_u64(row.get(0)?)?;
                let len =
                    usize::try_from(row.get::<_, i64>(1)?).map_err(|_| AuthorityError::Corrupt)?;
                if bytes.saturating_add(len) > MAX_PAGE_BYTES {
                    if ops.is_empty() {
                        return Err(AuthorityError::Corrupt);
                    }
                    break;
                }
                let expected = ops
                    .last()
                    .map_or(cursor + 1, |last: &ServerOp| last.server_seq + 1);
                if seq != expected {
                    return Err(AuthorityError::Corrupt);
                }
                let op: SignedOp = serde_json::from_slice(
                    row.get_ref(2)?
                        .as_blob()
                        .map_err(|_| AuthorityError::Corrupt)?,
                )?;
                if op.account != scope.account {
                    return Err(AuthorityError::Corrupt);
                }
                ops.push(ServerOp {
                    server_seq: seq,
                    op,
                });
                bytes += len;
            }
        }
        let last = ops.last().map_or(cursor, |entry| entry.server_seq);
        if ops.is_empty() && last < head.seq {
            return Err(AuthorityError::Corrupt);
        }
        let floor: i64 = if let Some(device) = device {
            tx.query_row(
                "SELECT floor FROM checkpoint WHERE app=?1 AND account=?2 AND device=?3",
                params![scope.app, scope.account, device.as_str()],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0)
        } else {
            0
        };
        tx.commit()?;
        Ok(OpPage {
            ops,
            head_seq: head.seq,
            head_link: head.link,
            prev_link,
            more: last < head.seq,
            floor: from_sql_u64(floor)?,
            account_floor,
        })
    }

    /// The acknowledged log position. Identical retries do not change it.
    pub fn checkpoint_put(&mut self, scope: &Scope, cp: &SignedCheckpoint) -> Result<u64> {
        let body = serde_json::to_vec(cp)?;
        if body.len() > 4 * 1024 {
            return Err(refused(413, "body_too_large"));
        }
        if cp.account != scope.account {
            return Err(refused(422, "account_mismatch"));
        }
        if cp.counter == 0
            || cp.counter > MAX_SEQUENCE
            || cp.server_seq > MAX_SEQUENCE
            || cp.roster_seq > MAX_SEQUENCE
        {
            return Err(refused(400, "bad_checkpoint"));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let roster = read_roster(&tx, scope)?;
        let record = roster
            .as_ref()
            .and_then(|r| r.device(&cp.device))
            .ok_or_else(|| refused(422, "device_unknown"))?;
        if record.revoked.is_some() {
            return Err(refused(422, "device_revoked"));
        }
        cp.verify_signature(&record.sign_key)
            .map_err(|_| refused(422, "bad_signature"))?;
        let head = log_head(&tx, scope)?;
        require_floor(&tx, scope, &head)?;
        if cp.server_seq > head.seq {
            return Err(refused(409, "checkpoint_ahead_of_log"));
        }
        if link_at(&tx, scope, cp.server_seq)? != Some(cp.chain_link) {
            return Err(refused(409, "checkpoint_chain_mismatch"));
        }
        let roster_hash = if cp.roster_seq == 0 {
            Some(ZERO_HASH)
        } else {
            roster
                .as_ref()
                .and_then(|r| r.entry(cp.roster_seq))
                .map(RosterEntry::hash)
        };
        if roster_hash != Some(cp.roster_hash) {
            return Err(refused(409, "checkpoint_roster_mismatch"));
        }
        let existing = tx
            .query_row(
                "SELECT body FROM checkpoint WHERE app=?1 AND account=?2 AND device=?3",
                params![scope.app, scope.account, cp.device.as_str()],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .optional()?;
        if let Some(bytes) = existing {
            let old: SignedCheckpoint = serde_json::from_slice(&bytes)?;
            if old == *cp {
                return Ok(cp.server_seq);
            }
            if old.counter == cp.counter {
                return Err(refused(409, "checkpoint_fork"));
            }
            if old.counter > cp.counter {
                return Err(refused(409, "checkpoint_stale"));
            }
            if old.server_seq > cp.server_seq {
                return Err(refused(409, "checkpoint_regression"));
            }
        }
        tx.execute(
            "INSERT INTO checkpoint VALUES (?1,?2,?3,?4,?5)
            ON CONFLICT(app,account,device) DO UPDATE SET floor=excluded.floor,body=excluded.body",
            params![
                scope.app,
                scope.account,
                cp.device.as_str(),
                sql_i64(cp.server_seq)?,
                body
            ],
        )?;
        tx.commit()?;
        Ok(cp.server_seq)
    }

    pub fn checkpoints(&mut self, scope: &Scope) -> Result<CheckpointPage> {
        let tx = self.conn.transaction()?;
        let mut checkpoints = Vec::new();
        let mut floors = BTreeMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT floor,body FROM checkpoint WHERE app=?1 AND account=?2 ORDER BY device",
            )?;
            let mut rows = stmt.query(params![scope.app, scope.account])?;
            while let Some(row) = rows.next()? {
                let floor = from_sql_u64(row.get(0)?)?;
                let cp: SignedCheckpoint = serde_json::from_slice(
                    row.get_ref(1)?
                        .as_blob()
                        .map_err(|_| AuthorityError::Corrupt)?,
                )?;
                if cp.account != scope.account || cp.server_seq != floor {
                    return Err(AuthorityError::Corrupt);
                }
                floors.insert(cp.device.clone(), floor);
                checkpoints.push(cp);
            }
        }
        tx.commit()?;
        Ok(CheckpointPage {
            checkpoints,
            floors,
        })
    }
}

/// Returns an authority database version, or zero for an empty SQLite file.
fn check_layout(db: &Connection) -> Result<u32> {
    let application: u32 = db.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    match (application, version) {
        (APPLICATION_ID, 1..=3) => Ok(version),
        (0, 0) => {
            let existing: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%')",
                [],
                |row| row.get(0),
            )?;
            if existing {
                Err(refused(409, "wrong_database"))
            } else {
                Ok(0)
            }
        }
        _ => Err(refused(409, "wrong_database")),
    }
}

// SQLite INTEGER is signed. The wire retains unsigned values; neither side may wrap.
fn sql_i64(value: impl TryInto<i64>) -> Result<i64> {
    value.try_into().map_err(|_| AuthorityError::Corrupt)
}
fn from_sql_u64(value: i64) -> Result<u64> {
    u64::try_from(value).map_err(|_| AuthorityError::Corrupt)
}

fn page_limit(cursor: u64, limit: usize) -> Result<usize> {
    if cursor > MAX_SEQUENCE {
        return Err(refused(400, "bad_cursor"));
    }
    if limit == 0 {
        return Err(refused(400, "bad_limit"));
    }
    Ok(limit.min(MAX_PAGE))
}
fn read_roster(db: &Connection, scope: &Scope) -> Result<Option<Roster>> {
    let mut stmt = db.prepare(
        "SELECT seq,body FROM roster WHERE app=?1 AND account=?2 ORDER BY seq LIMIT 1025",
    )?;
    let mut rows = stmt.query(params![scope.app, scope.account])?;
    let mut roster = None::<Roster>;
    while let Some(row) = rows.next()? {
        let seq = from_sql_u64(row.get(0)?)?;
        let entry: RosterEntry = serde_json::from_slice(
            row.get_ref(1)?
                .as_blob()
                .map_err(|_| AuthorityError::Corrupt)?,
        )?;
        if entry.seq != seq || seq > MAX_ROSTER as u64 {
            return Err(AuthorityError::Corrupt);
        }
        let current =
            roster.get_or_insert_with(|| Roster::new(&scope.account, entry.device.clone()));
        current.apply(&entry).map_err(|_| AuthorityError::Corrupt)?;
    }
    Ok(roster)
}
fn log_head(db: &Connection, scope: &Scope) -> Result<Head> {
    let row = db.query_row("SELECT seq,link,bytes_cum FROM log WHERE app=?1 AND account=?2 ORDER BY seq DESC LIMIT 1",
        params![scope.app, scope.account], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?))).optional()?;
    match row {
        Some((seq, link, used)) => Ok(Head {
            seq: from_sql_u64(seq)?,
            link: link.try_into().map_err(|_| AuthorityError::Corrupt)?,
            used: from_sql_u64(used)?,
        }),
        None => Ok(Head {
            seq: 0,
            link: ZERO_HASH,
            used: 0,
        }),
    }
}
fn require_floor(db: &Connection, scope: &Scope, head: &Head) -> Result<u64> {
    let floor: i64 = db.query_row(
        "SELECT COALESCE(MAX(floor),0) FROM checkpoint WHERE app=?1 AND account=?2",
        params![scope.app, scope.account],
        |r| r.get(0),
    )?;
    let floor = from_sql_u64(floor)?;
    if head.seq < floor {
        return Err(refused(409, "log_behind_checkpoint"));
    }
    Ok(floor)
}
fn link_at(db: &Connection, scope: &Scope, seq: u64) -> Result<Option<Hash>> {
    if seq == 0 {
        return Ok(Some(ZERO_HASH));
    }
    if seq > MAX_SEQUENCE {
        return Ok(None);
    }
    db.query_row(
        "SELECT link FROM log WHERE app=?1 AND account=?2 AND seq=?3",
        params![scope.app, scope.account, sql_i64(seq)?],
        |r| r.get::<_, Vec<u8>>(0),
    )
    .optional()?
    .map(|link| link.try_into().map_err(|_| AuthorityError::Corrupt))
    .transpose()
}
fn rejection(permanent: bool, code: &'static str, message: &'static str) -> LogOutcome {
    LogOutcome::Rejected {
        permanent,
        code,
        message,
    }
}
fn append_one<'a>(
    tx: &Connection,
    scope: &Scope,
    roster: Option<&Roster>,
    cap: u64,
    head: &mut Head,
    seen_ids: &mut std::collections::BTreeSet<&'a str>,
    item: &'a PushItem,
) -> Result<LogOutcome> {
    let op = &item.op;
    if op.kind == OpKind::Put && (op.ciphertext.is_empty() || op.ciphertext.len() > MAX_CIPHERTEXT)
    {
        return Ok(rejection(
            true,
            "op_too_large",
            "invalid operation ciphertext size",
        ));
    }
    if op.counter > MAX_SEQUENCE
        || op.roster_seq > MAX_SEQUENCE
        || op.key_epoch > MAX_SEQUENCE
        || op.check_shape().is_err()
    {
        return Ok(rejection(true, "invalid_op", "invalid operation envelope"));
    }
    if op.compute_id() != op.op_id {
        return Ok(rejection(
            true,
            "op_id_mismatch",
            "operation id does not bind the envelope",
        ));
    }
    if seen_ids.contains(op.op_id.as_str()) {
        return Ok(rejection(
            true,
            "invalid_op",
            "operation repeated within a push",
        ));
    }
    let found = tx
        .query_row(
            "SELECT seq,link FROM log WHERE app=?1 AND account=?2 AND op_id=?3",
            params![scope.app, scope.account, op.op_id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)),
        )
        .optional()?;
    if let Some((server_seq, link)) = found {
        return Ok(LogOutcome::Duplicate {
            server_seq: from_sql_u64(server_seq)?,
            link: link.try_into().map_err(|_| AuthorityError::Corrupt)?,
        });
    }
    // The Worker processes each proposed position in order. A refusal does not move the
    // head, stop a stored duplicate, or prevent a different operation from naming that head.
    seen_ids.insert(op.op_id.as_str());
    if op.account != scope.account {
        return Ok(rejection(
            true,
            "account_mismatch",
            "operation is for another account",
        ));
    }
    let Some(device) = roster.and_then(|r| r.device(&op.device)) else {
        return Ok(rejection(false, "device_unknown", "device is not enrolled"));
    };
    if device.revoked.is_some() {
        return Ok(rejection(true, "device_revoked", "device was revoked"));
    }
    if op.verify_signature(&device.sign_key).is_err() {
        return Ok(rejection(
            true,
            "bad_signature",
            "operation signature does not verify",
        ));
    }
    if item.seq == 0 || item.seq > MAX_SEQUENCE {
        return Ok(rejection(true, "invalid_op", "invalid proposed sequence"));
    }
    if item.seq != head.seq + 1 || item.prev_link != head.link {
        return Ok(rejection(
            false,
            "chain_mismatch",
            "pull then push from the current head",
        ));
    }
    let used = head
        .used
        .checked_add(op.ciphertext.len() as u64)
        .ok_or(AuthorityError::Corrupt)?;
    if !op.ciphertext.is_empty() && used > cap {
        return Ok(rejection(
            false,
            "quota_exceeded",
            "log ciphertext quota reached",
        ));
    }
    let link = chain_link(&head.link, item.seq, &op.envelope_hash());
    tx.execute(
        "INSERT INTO log VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![
            scope.app,
            scope.account,
            sql_i64(item.seq)?,
            op.op_id,
            &link[..],
            sql_i64(used)?,
            serde_json::to_vec(op)?
        ],
    )?;
    *head = Head {
        seq: item.seq,
        link,
        used,
    };
    Ok(LogOutcome::Accepted {
        server_seq: item.seq,
        link,
    })
}
fn roster_code(err: crate::Error) -> &'static str {
    use crate::Error;
    match err {
        Error::BadSignature => "bad_signature",
        Error::DeviceIdMismatch => "device_id_mismatch",
        Error::UnknownSigner => "signer_unknown",
        Error::RevokedSigner => "signer_revoked",
        Error::DuplicateDevice => "device_present",
        Error::KeyReuse => "key_reuse",
        Error::TooManyDevices => "too_many_devices",
        Error::UnknownDevice => "device_unknown",
        Error::AlreadyRevoked => "already_revoked",
        Error::LastDevice => "last_device",
        Error::LogPositionRegressed => "log_position_regressed",
        Error::BadEntry(_) | Error::UntrustedRoot => "bad_roster_entry",
        _ => "invalid_roster_entry",
    }
}

#[derive(serde::Deserialize)]
struct EntryBody {
    entry: RosterEntry,
}
#[derive(serde::Deserialize)]
struct PushBody {
    ops: Vec<PushItem>,
}
#[derive(serde::Deserialize)]
struct CheckpointBody {
    checkpoint: SignedCheckpoint,
}

impl NativeAuthority {
    /// Adapts the storage authority to the same v2 JSON response and error envelope used by
    /// `WireServer`. The host handles authentication, request-body streaming caps, rate limits,
    /// and TLS before calling this method. Unsupported v1/v2 routes refuse; do not route them here.
    pub fn answer_v2(
        &mut self,
        scope: &Scope,
        post: bool,
        path: &str,
        body: Option<&[u8]>,
    ) -> crate::wire::Answer {
        let result = self.route_v2(scope, post, path, body);
        let (status, body) = match result {
            Ok(body) => (200, body),
            Err(err) => {
                let (status, code) = match err {
                    AuthorityError::Refused { status, code } => (status, code),
                    _ => (503, "authority_unavailable"),
                };
                (
                    status,
                    format!(r#"{{"error":{{"code":"{code}","message":"{code}"}}}}"#).into_bytes(),
                )
            }
        };
        crate::wire::Answer {
            status,
            body,
            retry_after: None,
        }
    }

    fn route_v2(
        &mut self,
        scope: &Scope,
        post: bool,
        target: &str,
        body: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        if target.len() > 2_048 {
            return Err(refused(400, "bad_request"));
        }
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if post && !query.is_empty() || !post && body.is_some() {
            return Err(refused(400, "bad_request"));
        }
        let answer = match (post, path) {
            (false, "/v2/sync/roster") => {
                let q = query_params(query)?;
                serde_json::to_vec(&self.roster_since(scope, q.after, q.limit)?)?
            }
            (true, "/v2/sync/roster") => {
                let payload: EntryBody = parse_body(body, 8 * 1024 + 32)?;
                serde_json::to_vec(&self.roster_append(scope, &payload.entry)?)?
            }
            (false, "/v2/sync/log") => {
                let q = query_params(query)?;
                serde_json::to_vec(&self.pull(scope, q.after, q.limit, q.device.as_ref())?)?
            }
            (true, "/v2/sync/log/push") => {
                let payload: PushBody = parse_body(body, 5 * 1024 * 1024)?;
                serde_json::to_vec(&self.push(scope, &payload.ops)?)?
            }
            (false, "/v2/sync/checkpoints") if query.is_empty() => {
                serde_json::to_vec(&self.checkpoints(scope)?)?
            }
            (true, "/v2/sync/checkpoints") => {
                let payload: CheckpointBody = parse_body(body, 4 * 1024 + 32)?;
                let floor = self.checkpoint_put(scope, &payload.checkpoint)?;
                serde_json::to_vec(&serde_json::json!({
                    "accepted": true, "counter": payload.checkpoint.counter, "floor": floor,
                }))?
            }
            (false, "/v2/sync/health") if query.is_empty() => {
                serde_json::to_vec(&serde_json::json!({
                    "ok": true, "protocol": "rightkit-sync-v2/1", "max_push_ops": MAX_BATCH,
                    "max_push_ciphertext_bytes": MAX_PUSH_BYTES, "signature_verify": true,
                }))?
            }
            _ => return Err(refused(404, "route_not_supported")),
        };
        Ok(answer)
    }
}
fn parse_body<T: serde::de::DeserializeOwned>(body: Option<&[u8]>, limit: usize) -> Result<T> {
    let bytes = body.ok_or_else(|| refused(400, "bad_request"))?;
    if bytes.len() > limit {
        return Err(refused(413, "body_too_large"));
    }
    serde_json::from_slice(bytes).map_err(|_| refused(400, "bad_request"))
}
struct Query {
    after: u64,
    limit: usize,
    device: Option<DeviceId>,
}
fn query_params(query: &str) -> Result<Query> {
    let (mut after, mut limit, mut device, mut compacted) = (None, None, None, None);
    for pair in query.split('&').filter(|part| !part.is_empty()) {
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| refused(400, "bad_request"))?;
        match key {
            "after" if after.is_none() => {
                if value.is_empty()
                    || value.len() > 15
                    || !value.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err(refused(400, "bad_cursor"));
                }
                after = Some(value.parse().map_err(|_| refused(400, "bad_cursor"))?);
            }
            "limit" if limit.is_none() => {
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(refused(400, "bad_limit"));
                }
                limit = Some(value.parse().map_err(|_| refused(400, "bad_limit"))?);
            }
            "device" if device.is_none() => {
                device = Some(DeviceId::parse(value).map_err(|_| refused(400, "bad_device"))?);
            }
            "compacted" if compacted.is_none() => {
                if value != "0" && value != "1" {
                    return Err(refused(400, "bad_request"));
                }
                compacted = Some(value == "1");
            }
            _ => return Err(refused(400, "bad_request")),
        }
    }
    Ok(Query {
        after: after.unwrap_or(0),
        limit: limit.unwrap_or(MAX_PAGE),
        device,
    })
}

#[cfg(test)]
mod tests;
