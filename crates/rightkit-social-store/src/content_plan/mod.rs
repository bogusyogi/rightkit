//! The SQL side of rightkit-content-plan over the channel store: [`ContentPlanStore`] implements `CalendarStore`,
//! `DraftStore`, `HookTestStore`, `VariantStore` and `SignatureStore`. The tables are steps of the migration list in
//! this crate; the command logic is rightkit-content-plan.

use rightkit_db::rusqlite::Connection;
use rightkit_platform_rules::Catalog;
use rightkit_social_publish::util::{ChannelLookup, WriteTxn};

use crate::Fail;

mod calendar;
mod drafts;
mod hook_tests;
mod signatures;
mod variants;

/// The application's open channel store, as these adapters use it. Its [`WriteTxn`] must run on the connection that
/// [`StoreHost::conn`] returns, and a `write_txn` inside another must join it.
pub trait StoreHost: WriteTxn {
    /// The open connection of the channel store.
    fn conn(&self) -> &Connection;
    /// The job state that a stored `publish_jobs.status` stands for (a complete job reads `published`).
    fn job_state<'a>(&self, status: &'a str) -> &'a str;
}

/// The content-plan stores over one [`StoreHost`], with the platform-rule catalog captions are checked against.
pub struct ContentPlanStore<'a> {
    host: &'a dyn StoreHost,
    catalog: &'a Catalog,
}

impl<'a> ContentPlanStore<'a> {
    pub fn new(host: &'a dyn StoreHost, catalog: &'a Catalog) -> Self {
        Self { host, catalog }
    }

    fn conn(&self) -> &Connection {
        self.host.conn()
    }
}

impl ChannelLookup for ContentPlanStore<'_> {
    fn channel_known(
        &self,
        venture: &str,
        channel: &str,
        account: Option<&str>,
    ) -> Result<bool, Fail> {
        self.host.channel_known(venture, channel, account)
    }
}

impl WriteTxn for ContentPlanStore<'_> {
    fn write_txn(&self, body: &mut dyn FnMut() -> Result<(), Fail>) -> Result<(), Fail> {
        self.host.write_txn(body)
    }
}
