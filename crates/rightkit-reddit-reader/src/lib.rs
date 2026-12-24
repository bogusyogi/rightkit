//! `rightkit-reddit-reader`: the Reddit thread reader's rules over a host-implemented [`ReaderPort`].
//!
//! - [`Reader::fetch`]: one anonymous GET of a subreddit's public listing, every thread checked, then the
//!   threads not yet stored in scope are stored in one host transaction.
//! - [`Reader::list`]: every stored thread in one scope, newest first.
//!
//! The host supplies what this crate must not own: the on/off gate (an environment switch, a setting or a
//! build flag), the role gate, the store and its schema and migration, the endpoint settings behind the
//! base URL, and the product's user agent and platform key (through [`ReaderConfig`]). Nothing here logs in,
//! posts, votes or sends a credential: the one request carries no `Authorization` header, cookie or body.
//!
//! Rules this crate keeps:
//! - Time comes from the input `now`. A fetch without it is `bad_input`; the clock is never read.
//! - A stored thread is keyed by scope and thread id. A later fetch that sees the same id stores nothing new
//!   and the host keeps the first row, so a stored row never changes.
//! - A 429 stops the fetch with `rate_limited` and the retry-after value. A 5xx, a transport failure or a
//!   listing with one bad thread stores nothing: every field is checked before the host is asked to store.
//! - Every stored permalink names the fixed host `https://www.reddit.com`, whatever base URL was used.
//!
//! Module layout: [`protocol`] (payload shapes), [`port`] (the host trait), [`reader`] (the rules).

pub mod port;
pub mod protocol;
pub mod reader;

pub use port::ReaderPort;
pub use reader::{Reader, ReaderConfig};
pub use rightkit_social_publish::Fail;
