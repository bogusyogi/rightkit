//! The proof bank, marks and claim-review records of the channel store: `rightkit-channel-memory`'s
//! [`ProofStore`] over the store's connection. Same SQL and tables as PostRight's proof.rs.

use rightkit_channel_memory::{NewReview, ProofRow, ProofStore, ReviewError, ReviewRow, Scope};
use rightkit_db::rusqlite::{params, Connection, OptionalExtension};

/// [`ProofStore`] over an open channel store connection (or a transaction of it).
#[derive(Debug, Clone, Copy)]
pub struct ProofTables<'c>(pub &'c Connection);

fn db_err(e: impl std::fmt::Display) -> ReviewError {
    ReviewError::new("db_error", e.to_string())
}

impl ProofTables<'_> {
    fn count(&self, sql: &str, scope: &Scope, proof_id: &str) -> Result<i64, ReviewError> {
        self.0
            .query_row(
                sql,
                params![scope.venture, scope.channel, scope.account, proof_id],
                |r| r.get(0),
            )
            .map_err(db_err)
    }

    fn ensure_retired_table(&self) -> Result<(), ReviewError> {
        self.0
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS proof_retired_claims (
            venture TEXT NOT NULL, channel TEXT NOT NULL, account TEXT NOT NULL,
            proof_id TEXT NOT NULL, text TEXT NOT NULL,
            PRIMARY KEY (venture, channel, account, proof_id, text)
        )",
            )
            .map_err(db_err)
    }
}

impl ProofStore for ProofTables<'_> {
    fn require_scope(&self, scope: &Scope) -> Result<(), ReviewError> {
        let known: i64 = self
            .0
            .query_row(
                "SELECT COUNT(*) FROM channels WHERE venture = ?1 AND channel = ?2 AND account = ?3",
                params![scope.venture, scope.channel, scope.account],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        if known == 0 {
            return Err(ReviewError::new(
                "foreign_scope",
                format!(
                    "no stored channel for venture={} channel={} account={}",
                    scope.venture, scope.channel, scope.account
                ),
            ));
        }
        Ok(())
    }

    fn latest_memory_document(&self, scope: &Scope) -> Result<Option<String>, ReviewError> {
        self.0
            .query_row(
                "SELECT document_json FROM channel_memory_revisions
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 ORDER BY revision DESC LIMIT 1",
                params![scope.venture, scope.channel, scope.account],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)
    }

    fn proof_record(&self, scope: &Scope, proof_id: &str) -> Result<Option<String>, ReviewError> {
        let json: Option<Option<String>> = self
            .0
            .query_row(
                "SELECT record_json FROM proofs WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND proof_id = ?4",
                params![scope.venture, scope.channel, scope.account, proof_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        Ok(json.flatten())
    }

    fn exists_in_other_scope(&self, scope: &Scope, proof_id: &str) -> Result<bool, ReviewError> {
        let n: i64 = self
            .0
            .query_row(
                "SELECT COUNT(*) FROM proofs WHERE proof_id = ?1 AND NOT (venture = ?2 AND channel = ?3 AND account = ?4)",
                params![proof_id, scope.venture, scope.channel, scope.account],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(n > 0)
    }

    fn proof_rows(&self, scope: &Scope) -> Result<Vec<ProofRow>, ReviewError> {
        let mut stmt = self
            .0
            .prepare(
                "SELECT proof_id, status, record_json FROM proofs
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND record_json IS NOT NULL
             ORDER BY proof_id",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![scope.venture, scope.channel, scope.account], |r| {
                Ok(ProofRow {
                    proof_id: r.get(0)?,
                    status: r.get(1)?,
                    record_json: r.get(2)?,
                })
            })
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;
        Ok(rows)
    }

    fn retired_claims(&self, scope: &Scope) -> Result<Vec<(String, String)>, ReviewError> {
        self.ensure_retired_table()?;
        let mut stmt = self
            .0
            .prepare(
                "SELECT r.proof_id, r.text FROM proof_retired_claims r
             JOIN proofs p ON p.venture = r.venture AND p.channel = r.channel AND p.account = r.account AND p.proof_id = r.proof_id
             WHERE r.venture = ?1 AND r.channel = ?2 AND r.account = ?3 AND p.status IN ('superseded', 'withdrawn')
             ORDER BY r.proof_id, r.text",
            )
            .map_err(db_err)?;
        let kept = stmt
            .query_map(params![scope.venture, scope.channel, scope.account], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;
        Ok(kept)
    }

    fn keep_retired_claim(
        &self,
        scope: &Scope,
        proof_id: &str,
        text: &str,
    ) -> Result<(), ReviewError> {
        self.ensure_retired_table()?;
        self.0
            .execute(
                "INSERT OR IGNORE INTO proof_retired_claims (venture, channel, account, proof_id, text) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![scope.venture, scope.channel, scope.account, proof_id, text],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn is_marked_expired(&self, scope: &Scope, proof_id: &str) -> Result<bool, ReviewError> {
        Ok(self.count(
            "SELECT COUNT(*) FROM proof_expired WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND proof_id = ?4",
            scope,
            proof_id,
        )? > 0)
    }

    fn mark_expired(&self, scope: &Scope, proof_id: &str, at: &str) -> Result<(), ReviewError> {
        self.0
            .execute(
                "INSERT INTO proof_expired (venture, channel, account, proof_id, expired_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![scope.venture, scope.channel, scope.account, proof_id, at],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn expired_count(&self, scope: &Scope) -> Result<u64, ReviewError> {
        let total: i64 = self
            .0
            .query_row(
                "SELECT COUNT(*) FROM proof_expired WHERE venture = ?1 AND channel = ?2 AND account = ?3",
                params![scope.venture, scope.channel, scope.account],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(total as u64)
    }

    fn has_open_conflict(&self, scope: &Scope, proof_id: &str) -> Result<bool, ReviewError> {
        Ok(self.count(
            "SELECT COUNT(*) FROM proof_conflicts
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND proof_id = ?4 AND status = 'open'",
            scope,
            proof_id,
        )? > 0)
    }

    fn review_epoch(&self, scope: &Scope, brief_id: &str) -> Result<u32, ReviewError> {
        let epoch: Option<i64> = self
            .0
            .query_row(
                "SELECT epoch FROM proof_review_epochs WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND brief_id = ?4",
                params![scope.venture, scope.channel, scope.account, brief_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        Ok(epoch.unwrap_or(0) as u32)
    }

    fn set_review_epoch(
        &self,
        scope: &Scope,
        brief_id: &str,
        epoch: u32,
    ) -> Result<(), ReviewError> {
        self.0
            .execute(
                "INSERT INTO proof_review_epochs (venture, channel, account, brief_id, epoch) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (venture, channel, account, brief_id) DO UPDATE SET epoch = excluded.epoch",
                params![scope.venture, scope.channel, scope.account, brief_id, epoch],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn insert_review(&self, scope: &Scope, review: &NewReview<'_>) -> Result<i64, ReviewError> {
        self.0
            .execute(
                "INSERT INTO proof_claim_reviews (venture, channel, account, brief_id, epoch, text_hash, disposition, findings_json, reviewed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![scope.venture, scope.channel, scope.account, review.brief_id, review.epoch, review.text_hash, review.disposition, review.findings_json, review.reviewed_at],
            )
            .map_err(db_err)?;
        Ok(self.0.last_insert_rowid())
    }

    fn reviews(&self, scope: &Scope, brief_id: &str) -> Result<Vec<ReviewRow>, ReviewError> {
        let mut stmt = self
            .0
            .prepare(
                "SELECT review_id, epoch, text_hash, disposition, findings_json, reviewed_at FROM proof_claim_reviews
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND brief_id = ?4 ORDER BY review_id DESC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, brief_id],
                |r| {
                    Ok(ReviewRow {
                        review_id: r.get(0)?,
                        epoch: r.get(1)?,
                        text_hash: r.get(2)?,
                        disposition: r.get(3)?,
                        findings_json: r.get(4)?,
                        reviewed_at: r.get(5)?,
                    })
                },
            )
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;
        Ok(rows)
    }
}
