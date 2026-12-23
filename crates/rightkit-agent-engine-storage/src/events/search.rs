use crate::error::Result;
use crate::Storage;
use rightkit_db::rusqlite::{self, types::Value};
use rightkit_search::{Compiled, Param};

/// One session that matched a full-text search, with a highlighted snippet.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionMatch {
    pub session_id: String,
    pub title: String,
    pub snippet: String,
}

impl Storage {
    /// Full-text search across all session event payloads (cross-session recall).
    /// Returns the best-ranked snippet per matching session, most relevant first.
    ///
    /// The query is sanitized into a safe FTS5 AND-of-terms expression, so raw
    /// user input can't trip FTS syntax errors. An empty/term-less query returns
    /// no matches.
    pub fn search_sessions(&self, query: &str, limit: usize) -> Result<Vec<SessionMatch>> {
        let Some(compiled) = compile_query(query) else {
            return Ok(Vec::new());
        };
        // rightkit-search owns the match expression, the ranked statement and the
        // snippet expression (MATCH_START/MATCH_END markers).
        let snippet = rightkit_search::snippet::fts_snippet_expr(FTS_TABLE, 12);
        let Some(sql) = compiled.ranked_join_select(
            &format!("{FTS_TABLE}.session_id, COALESCE(s.title, ''), {snippet}"),
            FTS_TABLE,
            &format!("LEFT JOIN sessions s ON s.id = {FTS_TABLE}.session_id"),
        ) else {
            return Ok(Vec::new());
        };
        // Binding order: the outer MATCH, then the compiled predicate's own params.
        let params = compiled
            .fts_match
            .iter()
            .map(|expr| Value::Text(expr.clone()))
            .chain(compiled.params.iter().map(|param| match param {
                Param::Text(text) => Value::Text(text.clone()),
                Param::Int(int) => Value::Integer(*int),
            }));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
            Ok(SessionMatch {
                session_id: row.get(0)?,
                title: row.get(1)?,
                snippet: row.get(2)?,
            })
        })?;

        // Dedupe to one (best-ranked) hit per session, preserving rank order.
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for r in rows {
            let m = r?;
            if seen.insert(m.session_id.clone()) {
                out.push(m);
                if out.len() >= limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Rebuild the `events_fts` mirror from `events` so the index converges
    /// with the event log. Idempotent and safe to run at any time: drops the
    /// index contents, then reinserts every `events` row. The triggers
    /// installed in migration v3 keep the index in sync going forward, so
    /// this is the explicit recovery path for a database that was upgraded
    /// from a pre-trigger version with a partial backfill, or for one where
    /// `events_fts` was somehow corrupted by direct SQL.
    ///
    /// Returns the number of `events` rows re-mirrored.
    pub fn reindex_events_fts(&mut self) -> Result<usize> {
        let tx = rightkit_db::write_txn(&mut self.conn)?;
        tx.execute("DELETE FROM events_fts", [])?;
        // The same rows the triggers index: message text only (migration v34).
        let n = tx.execute(
            "INSERT INTO events_fts(rowid, session_id, kind, payload) \
             SELECT rowid, session_id, kind, \
                    CASE kind WHEN 'userMessageSubmitted' THEN json_extract(payload_json, '$.text') \
                              ELSE json_extract(payload_json, '$.message.content') END \
               FROM events \
              WHERE kind IN ('userMessageSubmitted', 'assistantMessageCompleted') \
                AND json_valid(payload_json)",
            [],
        )?;
        tx.commit()?;
        Ok(n)
    }
}

const FTS_TABLE: &str = "events_fts";

/// Turn arbitrary user text into a safe FTS5 query: each whitespace-separated word
/// becomes a quoted prefix term, ANDed. `rightkit-search` compiles the query;
/// `None` when it cannot be compiled. A query with no alphanumeric term compiles
/// without a MATCH expression, so there is nothing to rank.
///
/// The `+` on the rowid stops SQLite from driving the outer FTS scan through the
/// compiled `IN (SELECT rowid ...)` predicate.
fn compile_query(query: &str) -> Option<Compiled> {
    let mut terms = rightkit_search::Query::default();
    terms.text = query.split_whitespace().map(str::to_owned).collect();
    rightkit_search::Schema::new()
        .fts(FTS_TABLE, "+events_fts.rowid")
        .compile(&terms)
        .ok()
}

#[cfg(test)]
mod tests {
    use crate::{SessionRow, Storage};

    fn store() -> Storage {
        Storage::open_in_memory().unwrap()
    }

    fn sess(s: &mut Storage, id: &str, title: &str) {
        s.create_session(&SessionRow {
            id: id.to_string(),
            title: title.to_string(),
            workspace_root: "/ws".into(),
            created_at: "t".into(),
            updated_at: "t".into(),
            parent_session_id: None,
            role: None,
            status: "idle".into(),
            config_json: "{}".into(),
            tags: String::new(),
            recovery_marker: None,
        })
        .unwrap();
    }

    #[test]
    fn finds_the_session_that_mentions_a_term() {
        let mut s = store();
        sess(&mut s, "a", "Auth work");
        sess(&mut s, "b", "Marketing");
        s.append_event(
            "a",
            "userMessageSubmitted",
            r#"{"text":"add a healthcheck endpoint to axum"}"#,
        )
        .unwrap();
        s.append_event(
            "b",
            "userMessageSubmitted",
            r#"{"text":"write homepage copy"}"#,
        )
        .unwrap();

        let hits = s.search_sessions("healthcheck axum", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, "a");
        assert_eq!(hits[0].title, "Auth work");
        let spans = rightkit_search::snippet::split_highlights(&hits[0].snippet);
        let matched: Vec<&str> = spans
            .iter()
            .filter(|span| span.matched)
            .map(|span| span.text.as_str())
            .collect();
        assert!(
            matched.iter().any(|m| m.starts_with("healthcheck")),
            "owner markers must wrap the match: {:?}",
            hits[0].snippet
        );
        assert!(
            !hits[0].snippet.contains('['),
            "no app-local bracket markers"
        );
    }

    #[test]
    fn dedupes_to_one_hit_per_session() {
        let mut s = store();
        sess(&mut s, "a", "T");
        for _ in 0..3 {
            s.append_event(
                "a",
                "userMessageSubmitted",
                r#"{"text":"tokio runtime tokio"}"#,
            )
            .unwrap();
        }
        let hits = s.search_sessions("tokio", 10).unwrap();
        assert_eq!(
            hits.len(),
            1,
            "one session, even with multiple matching events"
        );
    }

    #[test]
    fn empty_or_punctuation_query_returns_nothing_safely() {
        let mut s = store();
        sess(&mut s, "a", "T");
        s.append_event("a", "userMessageSubmitted", r#"{"text":"hello"}"#)
            .unwrap();
        assert!(s.search_sessions("   ", 10).unwrap().is_empty());
        // Punctuation that would be FTS syntax must not error.
        assert!(s.search_sessions("\"*(", 10).unwrap().is_empty());
    }
}
