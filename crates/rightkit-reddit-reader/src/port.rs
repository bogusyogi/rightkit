//! The host's side of the reader: its channel lookup, its endpoint settings and its thread table.
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::ChannelLookup;
use rightkit_social_publish::Fail;

use crate::protocol::RedditThread;

/// What the host app provides. Every method is one call on the host's own store or settings; none of them
/// is called from inside another method of this trait.
pub trait ReaderPort: ChannelLookup {
    /// The base URL the host resolves for `platform`: `given` when the caller names one, else the host's
    /// endpoint setting for `platform`. The host applies its own rule to it (a loopback address, or a remote
    /// one only when the host allows it) and returns the refusal as a [`Fail`].
    fn base_url(&self, platform: &str, given: Option<&str>) -> Result<String, Fail>;

    /// Stores `threads` in one write transaction. A thread already stored under the same scope and thread
    /// id keeps its first row and is not counted. Returns how many rows were new.
    fn store_threads(&self, scope: &Scope, threads: &[RedditThread]) -> Result<i64, Fail>;

    /// Every stored thread in `scope`, ordered by `created_at` descending, then `thread_id` descending.
    fn list_threads(&self, scope: &Scope) -> Result<Vec<RedditThread>, Fail>;
}
