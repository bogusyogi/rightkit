//! The view of an open store that the table adapters are implemented on.
//!
//! A port trait of another crate can only be implemented here for a type of this crate, so the adapters are
//! implemented on [`Tables`], which borrows the application's open store handle. The handle gives the
//! connection ([`StoreSql`]), the channel lookup, the write transaction and, for research digests, the
//! calendar tables; `Tables` passes those three traits through unchanged.

use rightkit_content_plan::calendar::{
    ApprovalWrite, BriefRow, CalendarStore, FailureResolution, StateWrite,
};
use rightkit_content_plan::protocol::CalendarEntry;
use rightkit_db::rusqlite::Connection;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{ChannelLookup, WriteTxn};

use crate::Fail;

/// The open store's connection.
pub trait StoreSql {
    /// The connection every statement of the adapters runs on. It must be the connection the handle's
    /// [`WriteTxn::write_txn`] opens its transaction on, or a write inside a transaction would escape it.
    fn sql(&self) -> &Connection;
}

/// The store's table adapters over an open store handle: `ContentStore`, `TriggerStore`,
/// `PrivateReplyLedger` and `DigestStore`.
#[derive(Debug)]
pub struct Tables<'a, H: ?Sized>(pub &'a H);

impl<H: ChannelLookup + ?Sized> ChannelLookup for Tables<'_, H> {
    fn channel_known(
        &self,
        venture: &str,
        channel: &str,
        account: Option<&str>,
    ) -> Result<bool, Fail> {
        self.0.channel_known(venture, channel, account)
    }
}

impl<H: WriteTxn + ?Sized> WriteTxn for Tables<'_, H> {
    fn write_txn(&self, body: &mut dyn FnMut() -> Result<(), Fail>) -> Result<(), Fail> {
        self.0.write_txn(body)
    }
}

impl<H: CalendarStore + ?Sized> CalendarStore for Tables<'_, H> {
    fn brief(
        &self,
        scope: &Scope,
        brief_id: &str,
        revision: Option<i64>,
    ) -> Result<Option<BriefRow>, Fail> {
        self.0.brief(scope, brief_id, revision)
    }

    fn insert_brief(&self, scope: &Scope, brief_id: &str, brief: &BriefRow) -> Result<(), Fail> {
        self.0.insert_brief(scope, brief_id, brief)
    }

    fn load_entry(&self, scope: &Scope, entry_id: &str) -> Result<Option<CalendarEntry>, Fail> {
        self.0.load_entry(scope, entry_id)
    }

    fn insert_entry(&self, entry: &CalendarEntry) -> Result<(), Fail> {
        self.0.insert_entry(entry)
    }

    fn update_entry(&self, entry: &CalendarEntry, expected_revision: i64) -> Result<bool, Fail> {
        self.0.update_entry(entry, expected_revision)
    }

    fn write_approval(&self, write: &ApprovalWrite<'_>) -> Result<(), Fail> {
        self.0.write_approval(write)
    }

    fn write_state(&self, write: &StateWrite<'_>) -> Result<bool, Fail> {
        self.0.write_state(write)
    }

    fn list_entries(
        &self,
        scope: &Scope,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<Vec<CalendarEntry>, Fail> {
        self.0.list_entries(scope, from, to)
    }

    fn spacing_candidates(
        &self,
        entry: &CalendarEntry,
        lower: &str,
        upper: &str,
    ) -> Result<Vec<(String, String)>, Fail> {
        self.0.spacing_candidates(entry, lower, upper)
    }

    fn put_resolution(&self, resolution: &FailureResolution<'_>) -> Result<(), Fail> {
        self.0.put_resolution(resolution)
    }
}
