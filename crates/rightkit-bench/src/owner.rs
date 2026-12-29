//! Benchmarks against the owner's real app database (rightkit#1481).
//!
//! Adrian, 2026-11-03: "dev mode, is mine. im the fucking owner, my data. no dummy data, no
//! fucking made up shit. real data. snapshot and restore." So nothing here generates a corpus:
//!
//! - Reads ([`open_owner_read_only`], [`run_probes`], [`check_plans`], [`table_counts`]) open the
//!   owner's database file read-only (`SQLITE_OPEN_READ_ONLY` plus `PRAGMA query_only`), so they
//!   cannot change it and need no snapshot.
//! Writes to the owner database are unavailable through this module.

use crate::timing::{measure_many, BenchMetric};
use rightkit_db::rusqlite::{params_from_iter, types::Value, Connection};
use rightkit_db::DbOptions;

/// Open the owner's database exactly as given (path, key) read-only. Never creates the file and
/// never runs bootstrap, migrations or a journal fallback, and sets `query_only` on top.
pub fn open_owner_read_only(opts: &DbOptions) -> Result<Connection, String> {
    let conn = opts
        .open_read_only()
        .map_err(|e| format!("open owner database read-only: {e}"))?;
    conn.execute_batch("PRAGMA query_only = ON;")
        .map_err(|e| format!("set query_only: {e}"))?;
    Ok(conn)
}

/// A real query to time, with its bound values.
#[derive(Debug, Clone)]
pub struct Probe {
    /// Metric name.
    pub name: String,
    /// The SQL, read-only (a `SELECT`).
    pub sql: String,
    /// Bound values for `?N` placeholders, in order.
    pub params: Vec<Value>,
    /// Timed runs after one warmup.
    pub runs: usize,
}

impl Probe {
    /// A probe with no bound values and 20 timed runs.
    pub fn new(name: impl Into<String>, sql: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            sql: sql.into(),
            params: Vec::new(),
            runs: 20,
        }
    }
}

/// Time every probe on `conn` (a connection from [`open_owner_read_only`]): each runs once as a
/// warmup and `runs` times timed, reading every result row. Stops at the first failure.
pub fn run_probes(conn: &Connection, probes: &[Probe]) -> Result<Vec<BenchMetric>, String> {
    probes
        .iter()
        .map(|p| {
            measure_many(&p.name, p.runs, || {
                let mut stmt = conn.prepare(&p.sql).map_err(|e| e.to_string())?;
                let mut rows = stmt
                    .query(params_from_iter(p.params.iter()))
                    .map_err(|e| e.to_string())?;
                let mut n = 0usize;
                while rows.next().map_err(|e| e.to_string())?.is_some() {
                    n += 1;
                }
                Ok(n)
            })
        })
        .collect()
}

/// A query plan the owner's schema must keep: substrings the `EXPLAIN QUERY PLAN` text must and
/// must not contain.
#[derive(Debug, Clone)]
pub struct PlanExpect {
    /// Check name.
    pub name: String,
    /// The SQL to explain.
    pub sql: String,
    /// Bound values for `?N` placeholders, in order.
    pub params: Vec<Value>,
    /// Every one of these must appear in the plan (an index name, `SEARCH`).
    pub must_contain: Vec<String>,
    /// None of these may appear (`SCAN`, a temp b-tree).
    pub must_not_contain: Vec<String>,
}

/// Outcome of one [`PlanExpect`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanResult {
    /// Check name.
    pub name: String,
    /// The plan text SQLite returned.
    pub plan: String,
    /// What was missing or forbidden-but-present; empty when the plan holds.
    pub problems: Vec<String>,
}

impl PlanResult {
    /// Whether the plan met every expectation.
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Explain each query on the owner's real schema and compare to its expectations.
pub fn check_plans(conn: &Connection, checks: &[PlanExpect]) -> Result<Vec<PlanResult>, String> {
    checks
        .iter()
        .map(|c| {
            let plan = crate::sqlite::explain_plan_with_params(
                conn,
                &c.sql,
                params_from_iter(c.params.iter()),
            )?;
            let mut problems = Vec::new();
            for want in &c.must_contain {
                if !plan.contains(want.as_str()) {
                    problems.push(format!("plan lacks `{want}`"));
                }
            }
            for bad in &c.must_not_contain {
                if plan.contains(bad.as_str()) {
                    problems.push(format!("plan contains forbidden `{bad}`"));
                }
            }
            Ok(PlanResult {
                name: c.name.clone(),
                plan,
                problems,
            })
        })
        .collect()
}

/// Row count of every user table, so a result reports the size of the real corpus it ran on.
pub fn table_counts(conn: &Connection) -> Result<Vec<(String, u64)>, String> {
    let names: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?
    };
    names
        .into_iter()
        .map(|n| {
            let escaped = n.replace('"', "\"\"");
            let count: i64 = conn
                .query_row(&format!("SELECT count(*) FROM \"{escaped}\""), [], |r| {
                    r.get(0)
                })
                .map_err(|e| format!("count {n}: {e}"))?;
            Ok((n, count.max(0) as u64))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sqlite::{cleanup_db_files, fresh_db_path};

    #[test]
    fn owner_probe_connection_refuses_writes() {
        let path = fresh_db_path("rightkit_bench", "owner_read_only");
        let seed = Connection::open(&path).unwrap();
        seed.execute_batch("CREATE TABLE t (n INTEGER); INSERT INTO t VALUES (1);")
            .unwrap();
        drop(seed);

        let conn = open_owner_read_only(&DbOptions::new(&path)).unwrap();
        assert!(conn.execute("INSERT INTO t VALUES (2)", []).is_err());
        let count: i64 = conn
            .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        drop(conn);
        cleanup_db_files(path.to_str().unwrap());
    }

    #[test]
    fn opening_missing_owner_database_does_not_create_it() {
        let path = fresh_db_path("rightkit_bench", "missing_owner");
        assert!(open_owner_read_only(&DbOptions::new(&path)).is_err());
        assert!(!path.exists());
    }
}
