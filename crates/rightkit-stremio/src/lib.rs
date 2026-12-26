//! The neutral parts of a Stremio add-on client. The add-on protocol itself (transport, manifests, resources, the
//! account API) is the app's: it brings the engine that speaks it and plugs that engine into these types.
//!
//! - [`Web`] and [`Storage`]: bounded HTTPS requests to public addresses, and one owner-only JSON file per key.
//! - [`parse_transport_url`] and [`adoptable`]: which add-on URLs may be installed.
//! - [`inspect_addon`]: the one request that reads a manifest, for the person to confirm and the app to install.
//! - [`configure_page`] and [`take_offer`]: an add-on's own settings page and the one manifest it may offer.
//! - [`classify_stream`], [`Candidates`] and [`resolve`]: what a listed stream plays, with private addresses refused.
//! - [`AccountKeeper`]: the account's session key in the OS credential store.
//! - [`preview`], [`meta`], [`merge_by_id`] and [`run_bounded`]: protocol JSON to app JSON, and bounded fan-out.
//!
//! Every call is blocking and meant for a worker thread.

mod account;
mod addons;
mod candidates_store;
mod catalogues;
mod configure;
mod env;
mod inspect;
mod map;
mod meta_cache;
mod streams;

pub use account::{Account, AccountKeeper};
pub use addons::{adoptable, parse_transport_url};
pub use candidates_store::{Candidates, Listed, DEFAULT_CANDIDATES_CAP};
pub use catalogues::run_bounded;
pub use configure::{configure_page, take_offer};
pub use env::{HostError, Storage, Web, WebLimits};
pub use inspect::{inspect_addon, shown, AddonPreview};
pub use map::{
    candidate_view, classify_stream, merge_by_id, merge_episodes, meta, preview, Candidate,
};
pub use meta_cache::{MetaCache, DEFAULT_META_CACHE_CAP};
pub use streams::resolve;

/// A typed failure: a stable code for the app and a message for logs.
#[derive(Debug, Clone)]
pub struct StremioError {
    pub code: &'static str,
    pub message: String,
}

impl StremioError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for StremioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for StremioError {}

pub type Result<T> = std::result::Result<T, StremioError>;
