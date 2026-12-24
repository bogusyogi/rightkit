//! The store side of `rightkit-social-analytics`: the SQL of its four stores ([`AnalyticsStore`],
//! [`MetricImportStore`], [`OptimiseStore`] and [`LinksStore`]) over the channel store's tables.
//!
//! [`AnalyticsSql`] wraps the application's database handle and implements the four traits. The handle gives
//! the connection, the channel check and the write transaction ([`ChannelDb`]); what is not SQL comes through
//! [`InsightsHost`], [`CalendarHost`] and [`LinksHost`].
//!
//! [`AnalyticsStore`]: rightkit_social_analytics::analytics::AnalyticsStore
//! [`MetricImportStore`]: rightkit_social_analytics::metric_import::MetricImportStore
//! [`OptimiseStore`]: rightkit_social_analytics::optimise::OptimiseStore
//! [`LinksStore`]: rightkit_social_analytics::links::LinksStore

mod insights;
mod links;
mod metric_import;
mod optimise;
pub mod visits;

use rightkit_db::rusqlite::Connection;
use rightkit_social_publish::http::Reply;
use rightkit_social_publish::util::{ChannelLookup, WriteTxn};
use serde_json::Value;

use crate::Fail;

/// The application's open channel store.
pub trait ChannelDb: WriteTxn {
    /// The connection every statement runs on. [`WriteTxn::write_txn`] must run its transaction on this
    /// same connection.
    fn connection(&self) -> &Connection;
}

/// What `analytics.pull` needs besides the tables.
pub trait InsightsHost: ChannelDb {
    /// The validated base URL for a platform: `given` (the command's `base_url`), else the host's setting.
    fn base_url(&self, platform: &str, given: Option<&str>) -> Result<String, Fail>;
    /// GETs `url` with `token` as the bearer credential and classifies the answer. The token is scrubbed
    /// from every message in the reply.
    fn http_get(&self, url: &str, token: &str) -> Reply;
}

/// The calendar commands an accepted remake calls, and the calendar's placeholder caption prefix.
pub trait CalendarHost: ChannelDb {
    /// The `calendar.get` command for `input`.
    fn calendar_get(&self, input: Value) -> Result<Value, Fail>;
    /// The `brief.put` command for `input`.
    fn brief_put(&self, input: Value) -> Result<Value, Fail>;
    /// The `calendar.put` command for `input`.
    fn calendar_put(&self, input: Value) -> Result<Value, Fail>;
    /// The caption prefix the calendar uses to mark a placeholder caption.
    fn placeholder_caption_prefix(&self) -> &str;
}

/// What the link commands need besides the tables.
pub trait LinksHost: ChannelDb {
    /// Platforms accepted besides the account platforms (those that only have drafts, no account).
    fn draft_only_platforms(&self) -> &[&str];
}

/// The analytics stores over one application database handle.
pub struct AnalyticsSql<'a, H: ?Sized> {
    host: &'a H,
}

impl<'a, H: ChannelDb + ?Sized> AnalyticsSql<'a, H> {
    pub fn new(host: &'a H) -> Self {
        Self { host }
    }

    fn conn(&self) -> &Connection {
        self.host.connection()
    }
}

impl<H: ChannelDb + ?Sized> ChannelLookup for AnalyticsSql<'_, H> {
    fn channel_known(
        &self,
        venture: &str,
        channel: &str,
        account: Option<&str>,
    ) -> Result<bool, Fail> {
        self.host.channel_known(venture, channel, account)
    }
}

impl<H: ChannelDb + ?Sized> WriteTxn for AnalyticsSql<'_, H> {
    fn write_txn(&self, body: &mut dyn FnMut() -> Result<(), Fail>) -> Result<(), Fail> {
        self.host.write_txn(body)
    }
}
