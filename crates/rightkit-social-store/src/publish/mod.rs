//! The publish store: the SQL behind `rightkit-social-publish`'s store traits, over the channel store's one
//! database. The phase machine, pacing, account rules, deletion flow and queue rules live in that crate.
//!
//! The host supplies what has no safe default ([`PublishHost`]): whether this process may publish, and the
//! account erase list. The publish gate is [`StorePublishGate`].
use std::cell::Cell;
use std::collections::BTreeMap;

use rightkit_db::rusqlite::{params, Connection};
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{db_err, ChannelLookup, WriteTxn};

use crate::Fail;

mod accounts;
mod gate;
mod jobs;
mod quota;
#[cfg(test)]
mod tests;

pub use gate::{PublishClaimReview, StorePublishGate};
pub use jobs::create_job_table;

/// `role_forbidden` unless this process may publish.
pub type RequireRole = fn() -> Result<(), Fail>;
/// Erases every row kept about one account on one platform, on the caller's transaction (foreign-key checks
/// are already deferred to the commit), and returns the row count per label.
pub type EraseRows = fn(&Connection, &Scope, &str) -> Result<BTreeMap<String, u64>, Fail>;

/// The host's parts of the store. Neither has a default.
#[derive(Clone, Copy, Debug)]
pub struct PublishHost {
    pub require_role: RequireRole,
    pub erase_rows: EraseRows,
}

/// One open connection to the channel store, implementing every store trait of rightkit-social-publish.
pub struct PublishStore {
    conn: Connection,
    host: PublishHost,
    in_txn: Cell<bool>,
}

impl PublishStore {
    /// `conn` is a connection from [`crate::ChannelStore::open`].
    pub fn new(conn: Connection, host: PublishHost) -> Self {
        Self {
            conn,
            host,
            in_txn: Cell::new(false),
        }
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }
}

impl ChannelLookup for PublishStore {
    fn channel_known(
        &self,
        venture: &str,
        channel: &str,
        account: Option<&str>,
    ) -> Result<bool, Fail> {
        let known: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM channels WHERE venture = ?1 AND channel = ?2 AND (?3 IS NULL OR account = ?3)",
                params![venture, channel, account],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(known > 0)
    }
}

struct ClearOnDrop<'a>(&'a Cell<bool>);

impl Drop for ClearOnDrop<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl WriteTxn for PublishStore {
    fn write_txn(&self, body: &mut dyn FnMut() -> Result<(), Fail>) -> Result<(), Fail> {
        // A body that runs inside a transaction of this store joins it.
        if self.in_txn.get() {
            return body();
        }
        let tx = rightkit_db::write_txn_unchecked(&self.conn).map_err(db_err)?;
        self.in_txn.set(true);
        // Cleared on a panic too: a flag left set would run later writes outside any transaction.
        let _clear = ClearOnDrop(&self.in_txn);
        body()?;
        tx.commit().map_err(db_err)
    }
}
