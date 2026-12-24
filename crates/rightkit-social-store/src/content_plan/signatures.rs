//! `SignatureStore` over `caption_signatures` and `account_sets`.

use rightkit_content_plan::protocol::{AccountSet, CaptionSignature, Scope};
use rightkit_content_plan::signatures::SignatureStore;
use rightkit_db::rusqlite::{params, OptionalExtension, Row};
use rightkit_platform_rules::Catalog;
use rightkit_social_publish::util::{db_err, in_txn, internal};

use super::ContentPlanStore;
use crate::Fail;

const SIGNATURE_COLUMNS: &str =
    "venture, channel, account, signature_id, platform, text, separator, revision, created_at, updated_at";
const SET_COLUMNS: &str =
    "venture, channel, account, set_id, name, platforms_json, revision, created_at, updated_at";

fn read_signature(r: &Row<'_>) -> rightkit_db::rusqlite::Result<CaptionSignature> {
    Ok(CaptionSignature {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        signature_id: r.get(3)?,
        platform: r.get(4)?,
        text: r.get(5)?,
        separator: r.get(6)?,
        revision: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
    })
}

type SetRow = (Scope, String, String, String, i64, String, String);

fn read_set(r: &Row<'_>) -> rightkit_db::rusqlite::Result<SetRow> {
    Ok((
        Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
    ))
}

fn finish_set(
    (scope, set_id, name, platforms_json, revision, created_at, updated_at): SetRow,
) -> Result<AccountSet, Fail> {
    let platforms: Vec<String> = serde_json::from_str(&platforms_json)
        .map_err(|e| internal(format!("stored account set does not decode: {e}")))?;
    Ok(AccountSet {
        scope,
        set_id,
        name,
        platforms,
        revision,
        created_at,
        updated_at,
    })
}

impl SignatureStore for ContentPlanStore<'_> {
    fn catalog(&self) -> &Catalog {
        self.catalog
    }

    fn load_signature(
        &self,
        scope: &Scope,
        signature_id: &str,
    ) -> Result<Option<CaptionSignature>, Fail> {
        self.conn()
            .query_row(
                &format!(
                    "SELECT {SIGNATURE_COLUMNS} FROM caption_signatures \
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND signature_id = ?4"
                ),
                params![scope.venture, scope.channel, scope.account, signature_id],
                read_signature,
            )
            .optional()
            .map_err(db_err)
    }

    /// The command creates a signature at revision 1 with `created_at` equal to `updated_at`; the statement
    /// stores exactly that.
    fn insert_signature(&self, s: &CaptionSignature) -> Result<(), Fail> {
        self.conn()
            .execute(
                "INSERT INTO caption_signatures (venture, channel, account, signature_id, platform, text, separator, \
                 revision, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?8)",
                params![
                    s.scope.venture,
                    s.scope.channel,
                    s.scope.account,
                    s.signature_id,
                    s.platform,
                    s.text,
                    s.separator,
                    s.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn update_signature(&self, s: &CaptionSignature, expected_revision: i64) -> Result<bool, Fail> {
        // The statement does not name the revision: read and write share one transaction.
        in_txn(self, || {
            let current = self.load_signature(&s.scope, &s.signature_id)?;
            if current.map(|c| c.revision) != Some(expected_revision) {
                return Ok(false);
            }
            let n = self
                .conn()
                .execute(
                    "UPDATE caption_signatures SET platform = ?5, text = ?6, separator = ?7, revision = ?8, \
                     updated_at = ?9 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND signature_id = ?4",
                    params![
                        s.scope.venture,
                        s.scope.channel,
                        s.scope.account,
                        s.signature_id,
                        s.platform,
                        s.text,
                        s.separator,
                        s.revision,
                        s.updated_at
                    ],
                )
                .map_err(db_err)?;
            Ok(n == 1)
        })
    }

    fn delete_signature(&self, scope: &Scope, signature_id: &str) -> Result<bool, Fail> {
        let n = self
            .conn()
            .execute(
                "DELETE FROM caption_signatures WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND signature_id = ?4",
                params![scope.venture, scope.channel, scope.account, signature_id],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn list_signatures(
        &self,
        scope: &Scope,
        platform: Option<&str>,
    ) -> Result<Vec<CaptionSignature>, Fail> {
        let mut stmt = self
            .conn()
            .prepare(&format!(
                "SELECT {SIGNATURE_COLUMNS} FROM caption_signatures \
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 \
             AND (?4 IS NULL OR platform IS NULL OR platform = ?4) ORDER BY signature_id"
            ))
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, platform],
                read_signature,
            )
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }

    fn load_set(&self, scope: &Scope, set_id: &str) -> Result<Option<AccountSet>, Fail> {
        let row = self
            .conn()
            .query_row(
                &format!(
                    "SELECT {SET_COLUMNS} FROM account_sets \
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND set_id = ?4"
                ),
                params![scope.venture, scope.channel, scope.account, set_id],
                read_set,
            )
            .optional()
            .map_err(db_err)?;
        row.map(finish_set).transpose()
    }

    /// The command creates a set at revision 1 with `created_at` equal to `updated_at`; the statement stores
    /// exactly that.
    fn insert_set(&self, set: &AccountSet) -> Result<(), Fail> {
        let platforms_json = serde_json::to_string(&set.platforms).map_err(internal)?;
        self.conn()
            .execute(
                "INSERT INTO account_sets (venture, channel, account, set_id, name, platforms_json, revision, \
                 created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7)",
                params![
                    set.scope.venture,
                    set.scope.channel,
                    set.scope.account,
                    set.set_id,
                    set.name,
                    platforms_json,
                    set.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn update_set(&self, set: &AccountSet, expected_revision: i64) -> Result<bool, Fail> {
        let platforms_json = serde_json::to_string(&set.platforms).map_err(internal)?;
        // The statement does not name the revision: read and write share one transaction.
        in_txn(self, || {
            let current = SignatureStore::load_set(self, &set.scope, &set.set_id)?;
            if current.map(|c| c.revision) != Some(expected_revision) {
                return Ok(false);
            }
            let n = self
                .conn()
                .execute(
                    "UPDATE account_sets SET name = ?5, platforms_json = ?6, revision = ?7, updated_at = ?8 \
                     WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND set_id = ?4",
                    params![
                        set.scope.venture,
                        set.scope.channel,
                        set.scope.account,
                        set.set_id,
                        set.name,
                        platforms_json,
                        set.revision,
                        set.updated_at
                    ],
                )
                .map_err(db_err)?;
            Ok(n == 1)
        })
    }

    fn delete_set(&self, scope: &Scope, set_id: &str) -> Result<bool, Fail> {
        let n = self
            .conn()
            .execute(
                "DELETE FROM account_sets WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND set_id = ?4",
                params![scope.venture, scope.channel, scope.account, set_id],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn list_sets(&self, scope: &Scope) -> Result<Vec<AccountSet>, Fail> {
        let mut stmt = self
            .conn()
            .prepare(&format!(
                "SELECT {SET_COLUMNS} FROM account_sets \
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 ORDER BY set_id"
            ))
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account],
                read_set,
            )
            .map_err(db_err)?;
        let mut sets = Vec::new();
        for row in rows {
            sets.push(finish_set(row.map_err(db_err)?)?);
        }
        Ok(sets)
    }
}
