use crate::resident::ResidentIndex;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use thiserror::Error;

pub const DEFAULT_VECTOR_DIM: usize = 256;
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS rightkit_vectors (
    key TEXT PRIMARY KEY NOT NULL,
    model_id TEXT NOT NULL,
    dimensions INTEGER NOT NULL,
    vector BLOB NOT NULL
);";

const IDENTITY_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS rightkit_vector_identities (
    identity TEXT PRIMARY KEY NOT NULL,
    scope TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    pipeline_id TEXT NOT NULL,
    stored_form TEXT NOT NULL,
    dimensions INTEGER NOT NULL,
    vector BLOB NOT NULL,
    backend TEXT NOT NULL,
    binary TEXT NOT NULL,
    accelerator TEXT NOT NULL,
    parity INTEGER
);
CREATE TABLE IF NOT EXISTS rightkit_vector_links (
    scope TEXT NOT NULL,
    record_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    identity TEXT NOT NULL,
    PRIMARY KEY (scope, record_id)
);
CREATE INDEX IF NOT EXISTS rightkit_vector_links_identity ON rightkit_vector_links(identity);";

/// What a vector is, apart from any record that uses it (RK-D25): the content it was made
/// from, the pipeline that made it and the form it is stored in, inside one scope partition.
/// Two records with the same identity share one stored vector; deduplication never crosses a
/// scope.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VectorIdentity {
    pub scope: String,
    pub content_hash: String,
    pub pipeline_id: String,
    pub stored_form: String,
}

impl VectorIdentity {
    /// The stored key: the four parts with `\` and `|` escaped, so two different identities
    /// never share a key.
    pub fn key(&self) -> String {
        let mut key = String::new();
        for (i, part) in [
            &self.scope,
            &self.content_hash,
            &self.pipeline_id,
            &self.stored_form,
        ]
        .into_iter()
        .enumerate()
        {
            if i > 0 {
                key.push('|');
            }
            for ch in part.chars() {
                if ch == '\\' || ch == '|' {
                    key.push('\\');
                }
                key.push(ch);
            }
        }
        key
    }
}

/// How the vector was computed, stored beside it (RK-D25).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExecutionIdentity {
    pub backend: String,
    pub binary: String,
    pub accelerator: String,
    /// The parity check against the reference run: passed, failed, or not run.
    pub parity: Option<bool>,
}

/// What [`VectorStore::put_identified`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentifiedPut {
    pub identity: String,
    /// The vector was already stored under this identity, so none was written.
    pub reused: bool,
    /// The record's previous vector had no other user and was removed.
    pub orphan_removed: bool,
}

/// What [`VectorStore::purge_record`] removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Purged {
    pub association_removed: bool,
    pub vector_removed: bool,
}

/// A record's association: the revision it was made from and the identity it points to.
#[derive(Debug, Clone, PartialEq)]
pub struct IdentifiedVector {
    pub identity: String,
    pub revision: String,
    pub vector: Vec<f32>,
    pub execution: ExecutionIdentity,
}

#[derive(Debug, Error)]
pub enum VectorError {
    #[error("SQLite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("vector dimension must be {expected}, got {actual}")]
    Dimension { expected: usize, actual: usize },
    #[error("vector contains non-finite values")]
    NonFinite,
    #[error("stored vector for {key} is malformed")]
    Malformed { key: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Nearest {
    pub key: String,
    /// Cosine similarity from `nearest`; NaN from `get`, which has no query to compare with.
    pub score: f32,
    pub vector: Vec<f32>,
}

/// Best-first order of query results: higher score first, then the smaller key.
fn nearest_order(left: &Nearest, right: &Nearest) -> std::cmp::Ordering {
    right
        .score
        .total_cmp(&left.score)
        .then_with(|| left.key.cmp(&right.key))
}

/// Keeps the best `limit` candidates, trimmed whenever the buffer reaches twice `limit`, so a
/// scan does not hold every row. `limit` must be at least 1.
fn keep_best(best: &mut Vec<Nearest>, candidate: Nearest, limit: usize) {
    best.push(candidate);
    if best.len() > limit.saturating_mul(2) {
        best.select_nth_unstable_by(limit - 1, nearest_order);
        best.truncate(limit);
    }
}

/// Sorts the kept candidates best first and keeps `limit` of them.
fn finish_best(mut best: Vec<Nearest>, limit: usize) -> Vec<Nearest> {
    best.sort_by(nearest_order);
    best.truncate(limit);
    best
}

/// Fold a bootstrap failure into the existing error type (keeps `VectorError` exhaustive
/// for callers): SQLite errors pass through; filesystem/bootstrap errors surface as
/// `SQLITE_CANTOPEN` with the message attached.
fn db_error(error: rightkit_db::DbError) -> VectorError {
    match error {
        rightkit_db::DbError::Sqlite(e) => VectorError::Sqlite(e),
        other => VectorError::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
            Some(other.to_string()),
        )),
    }
}

pub struct VectorStore {
    conn: Connection,
    dimension: usize,
}

impl VectorStore {
    pub fn open(path: impl AsRef<Path>, dimension: usize) -> Result<Self, VectorError> {
        let conn = rightkit_db::DbOptions::new(path.as_ref())
            .open_writer()
            .map_err(db_error)?;
        Self::from_connection(conn, dimension)
    }

    pub fn in_memory(dimension: usize) -> Result<Self, VectorError> {
        let conn = rightkit_db::open_in_memory().map_err(db_error)?;
        Self::from_connection(conn, dimension)
    }

    pub fn from_connection(conn: Connection, dimension: usize) -> Result<Self, VectorError> {
        if dimension == 0 {
            return Err(VectorError::Dimension {
                expected: 1,
                actual: 0,
            });
        }
        conn.execute_batch(SCHEMA)?;
        conn.execute_batch(IDENTITY_SCHEMA)?;
        Ok(Self { conn, dimension })
    }

    pub fn dimension(&self) -> usize {
        self.dimension
    }

    pub fn len(&self) -> Result<usize, VectorError> {
        let count: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM rightkit_vectors", [], |row| {
                    row.get(0)
                })?;
        Ok(count as usize)
    }

    pub fn is_empty(&self) -> Result<bool, VectorError> {
        Ok(self.len()? == 0)
    }

    pub fn put(&self, key: &str, model_id: &str, vector: &[f32]) -> Result<(), VectorError> {
        validate(vector, self.dimension)?;
        self.conn.execute(
            "INSERT INTO rightkit_vectors(key, model_id, dimensions, vector)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(key) DO UPDATE SET model_id=excluded.model_id,
             dimensions=excluded.dimensions, vector=excluded.vector",
            params![key, model_id, self.dimension as i64, encode(vector)],
        )?;
        Ok(())
    }

    pub fn put_batch<'a, I>(&mut self, rows: I) -> Result<(), VectorError>
    where
        I: IntoIterator<Item = (&'a str, &'a str, &'a [f32])>,
    {
        let tx = self.conn.transaction()?;
        for (key, model_id, vector) in rows {
            validate(vector, self.dimension)?;
            tx.execute(
                "INSERT INTO rightkit_vectors(key, model_id, dimensions, vector)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(key) DO UPDATE SET model_id=excluded.model_id,
                 dimensions=excluded.dimensions, vector=excluded.vector",
                params![key, model_id, self.dimension as i64, encode(vector)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn get(&self, key: &str) -> Result<Option<Nearest>, VectorError> {
        let row = self
            .conn
            .query_row(
                "SELECT dimensions, vector FROM rightkit_vectors WHERE key=?1",
                params![key],
                |row| {
                    let dimensions: i64 = row.get(0)?;
                    let bytes: Vec<u8> = row.get(1)?;
                    Ok((dimensions, bytes))
                },
            )
            .optional()?;
        row.map(|(dimensions, bytes)| {
            if dimensions != self.dimension as i64 {
                return Err(VectorError::Malformed {
                    key: key.to_owned(),
                });
            }
            let vector = decode(&bytes, self.dimension).map_err(|_| VectorError::Malformed {
                key: key.to_owned(),
            })?;
            Ok(Nearest {
                key: key.to_owned(),
                score: f32::NAN,
                vector,
            })
        })
        .transpose()
    }

    pub fn nearest(
        &self,
        model_id: &str,
        query: &[f32],
        limit: usize,
    ) -> Result<Vec<Nearest>, VectorError> {
        validate(query, self.dimension)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT key, dimensions, vector FROM rightkit_vectors
             WHERE model_id=?1 AND dimensions=?2 ORDER BY key",
        )?;
        // Rows of another width are skipped, not fatal to every query of the model.
        let rows = stmt.query_map(params![model_id, self.dimension as i64], |row| {
            let key: String = row.get(0)?;
            let dimensions: i64 = row.get(1)?;
            let bytes: Vec<u8> = row.get(2)?;
            Ok((key, dimensions, bytes))
        })?;
        let mut best: Vec<Nearest> = Vec::new();
        for row in rows {
            let (key, dimensions, bytes) = row?;
            if dimensions != self.dimension as i64 {
                return Err(VectorError::Malformed { key });
            }
            let vector = decode(&bytes, self.dimension)
                .map_err(|_| VectorError::Malformed { key: key.clone() })?;
            let candidate = Nearest {
                score: cosine_similarity(query, &vector),
                key,
                vector,
            };
            keep_best(&mut best, candidate, limit);
        }
        Ok(finish_best(best, limit))
    }

    /// Snapshot of every vector stored for `model_id`, quantised to int8 and held in memory.
    /// One full read of the table; writes made after the call are not in the index. See
    /// [`ResidentIndex`] for the layout and the error it carries.
    pub fn resident_index(&self, model_id: &str) -> Result<ResidentIndex, VectorError> {
        let mut stmt = self.conn.prepare(
            "SELECT key, dimensions, vector FROM rightkit_vectors
             WHERE model_id=?1 ORDER BY key",
        )?;
        let rows = stmt.query_map(params![model_id], |row| {
            let key: String = row.get(0)?;
            let dimensions: i64 = row.get(1)?;
            let bytes: Vec<u8> = row.get(2)?;
            Ok((key, dimensions, bytes))
        })?;
        let mut vectors = Vec::new();
        for row in rows {
            let (key, dimensions, bytes) = row?;
            if dimensions != self.dimension as i64 {
                return Err(VectorError::Malformed { key });
            }
            let vector = decode(&bytes, self.dimension)
                .map_err(|_| VectorError::Malformed { key: key.clone() })?;
            vectors.push((key, vector));
        }
        ResidentIndex::from_vectors(self.dimension, vectors)
    }

    pub fn remove(&self, key: &str) -> Result<bool, VectorError> {
        Ok(self
            .conn
            .execute("DELETE FROM rightkit_vectors WHERE key=?1", params![key])?
            != 0)
    }

    pub fn clear_model(&self, model_id: &str) -> Result<usize, VectorError> {
        Ok(self.conn.execute(
            "DELETE FROM rightkit_vectors WHERE model_id=?1",
            params![model_id],
        )?)
    }

    /// Stores `vector` under its identity and points `record_id` at `revision` of it (RK-D25).
    /// The vector is written only if no vector has that identity yet. If the record pointed at
    /// another identity that nothing else uses, that vector is removed. One transaction.
    pub fn put_identified(
        &mut self,
        record_id: &str,
        revision: &str,
        identity: &VectorIdentity,
        vector: &[f32],
        execution: &ExecutionIdentity,
    ) -> Result<IdentifiedPut, VectorError> {
        validate(vector, self.dimension)?;
        let key = identity.key();
        let tx = self.conn.transaction()?;
        let inserted = tx.execute(
            "INSERT INTO rightkit_vector_identities(identity, scope, content_hash, pipeline_id,
             stored_form, dimensions, vector, backend, binary, accelerator, parity)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(identity) DO NOTHING",
            params![
                key,
                identity.scope,
                identity.content_hash,
                identity.pipeline_id,
                identity.stored_form,
                self.dimension as i64,
                encode(vector),
                execution.backend,
                execution.binary,
                execution.accelerator,
                execution.parity.map(i64::from),
            ],
        )?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT identity FROM rightkit_vector_links WHERE scope=?1 AND record_id=?2",
                params![identity.scope, record_id],
                |row| row.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT INTO rightkit_vector_links(scope, record_id, revision, identity)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(scope, record_id) DO UPDATE SET revision=excluded.revision,
             identity=excluded.identity",
            params![identity.scope, record_id, revision, key],
        )?;
        let orphan_removed = match previous.filter(|old| *old != key) {
            Some(old) => remove_orphan(&tx, &old)?,
            None => false,
        };
        tx.commit()?;
        Ok(IdentifiedPut {
            identity: key,
            reused: inserted == 0,
            orphan_removed,
        })
    }

    /// The vector a record points to in `scope`, with the revision and how it was computed.
    pub fn get_identified(
        &self,
        scope: &str,
        record_id: &str,
    ) -> Result<Option<IdentifiedVector>, VectorError> {
        let row = self
            .conn
            .query_row(
                "SELECT l.identity, l.revision, v.dimensions, v.vector, v.backend, v.binary,
                 v.accelerator, v.parity
                 FROM rightkit_vector_links l
                 JOIN rightkit_vector_identities v ON v.identity = l.identity
                 WHERE l.scope=?1 AND l.record_id=?2",
                params![scope, record_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Vec<u8>>(3)?,
                        ExecutionIdentity {
                            backend: row.get(4)?,
                            binary: row.get(5)?,
                            accelerator: row.get(6)?,
                            parity: row.get::<_, Option<i64>>(7)?.map(|p| p != 0),
                        },
                    ))
                },
            )
            .optional()?;
        row.map(|(identity, revision, dimensions, bytes, execution)| {
            if dimensions != self.dimension as i64 {
                return Err(VectorError::Malformed { key: identity });
            }
            let vector = decode(&bytes, self.dimension).map_err(|_| VectorError::Malformed {
                key: identity.clone(),
            })?;
            Ok(IdentifiedVector {
                identity,
                revision,
                vector,
                execution,
            })
        })
        .transpose()
    }

    /// Removes the record's association in `scope`, then its vector if no other record uses
    /// it (RK-D25). One transaction.
    pub fn purge_record(&mut self, scope: &str, record_id: &str) -> Result<Purged, VectorError> {
        let tx = self.conn.transaction()?;
        let identity: Option<String> = tx
            .query_row(
                "SELECT identity FROM rightkit_vector_links WHERE scope=?1 AND record_id=?2",
                params![scope, record_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(identity) = identity else {
            return Ok(Purged::default());
        };
        tx.execute(
            "DELETE FROM rightkit_vector_links WHERE scope=?1 AND record_id=?2",
            params![scope, record_id],
        )?;
        let vector_removed = remove_orphan(&tx, &identity)?;
        tx.commit()?;
        Ok(Purged {
            association_removed: true,
            vector_removed,
        })
    }

    /// The records in `scope` made by `pipeline_id` nearest to `query`, one entry per record
    /// (`Nearest::key` is the record id). Records sharing a vector score the same and are
    /// ordered by id.
    pub fn nearest_identified(
        &self,
        scope: &str,
        pipeline_id: &str,
        query: &[f32],
        limit: usize,
    ) -> Result<Vec<Nearest>, VectorError> {
        validate(query, self.dimension)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT l.record_id, v.dimensions, v.vector
             FROM rightkit_vector_links l
             JOIN rightkit_vector_identities v ON v.identity = l.identity
             WHERE l.scope=?1 AND v.pipeline_id=?2 ORDER BY l.record_id",
        )?;
        let rows = stmt.query_map(params![scope, pipeline_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        let mut best: Vec<Nearest> = Vec::new();
        for row in rows {
            let (key, dimensions, bytes) = row?;
            if dimensions != self.dimension as i64 {
                return Err(VectorError::Malformed { key });
            }
            let vector = decode(&bytes, self.dimension)
                .map_err(|_| VectorError::Malformed { key: key.clone() })?;
            let candidate = Nearest {
                score: cosine_similarity(query, &vector),
                key,
                vector,
            };
            keep_best(&mut best, candidate, limit);
        }
        Ok(finish_best(best, limit))
    }

    /// The number of distinct stored identities.
    pub fn identity_count(&self) -> Result<usize, VectorError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM rightkit_vector_identities",
            [],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }
}

fn remove_orphan(conn: &Connection, identity: &str) -> Result<bool, VectorError> {
    Ok(conn.execute(
        "DELETE FROM rightkit_vector_identities WHERE identity=?1
         AND NOT EXISTS (SELECT 1 FROM rightkit_vector_links WHERE identity=?1)",
        params![identity],
    )? != 0)
}

pub fn cosine_similarity(left: &[f32], right: &[f32]) -> f32 {
    if left.len() != right.len() || left.is_empty() {
        return 0.0;
    }
    // f64 so that large unnormalised components cannot overflow to NaN.
    let mut dot = 0.0f64;
    let mut left_norm = 0.0f64;
    let mut right_norm = 0.0f64;
    for (&a, &b) in left.iter().zip(right) {
        let (a, b) = (f64::from(a), f64::from(b));
        dot += a * b;
        left_norm += a * a;
        right_norm += b * b;
    }
    if left_norm == 0.0 || right_norm == 0.0 {
        0.0
    } else {
        (dot / (left_norm.sqrt() * right_norm.sqrt())) as f32
    }
}

pub(crate) fn validate(vector: &[f32], dimension: usize) -> Result<(), VectorError> {
    if vector.len() != dimension {
        return Err(VectorError::Dimension {
            expected: dimension,
            actual: vector.len(),
        });
    }
    if vector.iter().any(|value| !value.is_finite()) {
        return Err(VectorError::NonFinite);
    }
    Ok(())
}

fn encode(vector: &[f32]) -> Vec<u8> {
    vector
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn decode(bytes: &[u8], dimension: usize) -> Result<Vec<f32>, ()> {
    if bytes.len() != dimension * std::mem::size_of::<f32>() {
        return Err(());
    }
    let mut vector = Vec::with_capacity(dimension);
    for chunk in bytes.as_chunks::<4>().0 {
        vector.push(f32::from_le_bytes(*chunk));
    }
    if vector.iter().any(|value| !value.is_finite()) {
        return Err(());
    }
    Ok(vector)
}

#[cfg(test)]
mod get_score_tests {
    use super::{finish_best, keep_best, nearest_order, Nearest, VectorStore};

    #[test]
    fn get_reports_no_similarity_score() {
        let store = VectorStore::in_memory(2).unwrap();
        store.put("k", "model", &[1.0, 0.0]).unwrap();
        let found = store.get("k").unwrap().unwrap();
        assert_eq!(found.vector, vec![1.0, 0.0]);
        assert!(found.score.is_nan());
    }

    #[test]
    fn bounded_selection_keeps_the_same_top_rows_as_a_full_sort() {
        // Scores repeat, so the key tie-break decides several of the kept rows.
        let make = |i: u32| Nearest {
            key: format!("k{:03}", (i * 37) % 200),
            score: ((i * 7) % 11) as f32,
            vector: Vec::new(),
        };
        let mut sorted: Vec<Nearest> = (0..200u32).map(make).collect();
        sorted.sort_by(nearest_order);
        sorted.truncate(5);
        let mut best = Vec::new();
        for i in 0..200u32 {
            keep_best(&mut best, make(i), 5);
        }
        let kept = finish_best(best, 5);
        let keys = |rows: &[Nearest]| rows.iter().map(|n| n.key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&kept), keys(&sorted));
    }
}
