//! Stremio add-on engine for RightKit apps.
//!
//! stremio-core is the engine: its add-on transport, protocol types and API requests are used as they are, on an
//! [`env::DesktopEnv`] whose HTTP goes through `rightkit-http`. This crate adds what an app needs around it: the
//! installed add-on collection (persisted, Cinemeta by default), catalogue rows, meta, stream lists as opaque
//! candidates, the Stremio account (sign-in, add-on collection and library sync), and stremio-core's own memory of the
//! stream last played per title (`StreamsBucket`) and of the episode that follows (`MetaItem::next_video`).
//!
//! Every call is blocking and meant for an engine worker thread. Add-ons are untrusted: HTTPS only, public addresses
//! only, bounded bodies. One failing add-on never fails a whole call; its row carries an `error`.
//!
//! The JSON this crate returns is camelCase and stable; the app renders it and never calls an add-on itself.
//!
//! The app passes what is its own: the data directory, the storage keys, the OS credential store and the slot the
//! account's session key is kept in, and every limit.

mod account;
mod addons;
mod candidates_store;
mod catalogues;
pub mod env;
mod map;
mod streams;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use futures::executor::block_on;
use stremio_core::addon_transport::AddonHTTPTransport;
use stremio_core::runtime::{Env, EnvError};
use stremio_core::types::addon::Descriptor;
use stremio_core::types::resource::MetaItem;
use url::Url;

use account::Account;
pub use addons::parse_transport_url;
use candidates_store::Candidates;
use env::DesktopEnv;
pub use map::{classify_stream, Candidate};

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

impl From<EnvError> for StremioError {
    fn from(e: EnvError) -> Self {
        StremioError::new("addon_request_failed", e.message())
    }
}

pub type Result<T> = std::result::Result<T, StremioError>;

/// The keys the engine's records are stored under, one file each in the data directory.
pub struct StorageKeys {
    pub addons: String,
    pub account: String,
    pub library: String,
}

/// Every bound of the engine.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Add-on requests run at most this many at once.
    pub max_concurrent: usize,
    /// Items kept per home row.
    pub row_items: usize,
    /// Catalogues of one add-on asked by one home or search call.
    pub catalogs_per_addon: usize,
    /// Add-ons adopted from the account's collection.
    pub synced_addons: usize,
    /// Characters of a search text.
    pub query_chars: usize,
    /// Listed candidates kept in memory; older lists are dropped once the table holds this many.
    pub candidates_kept: usize,
    /// Streams remembered per title; the oldest are dropped past this many.
    pub streams_kept: usize,
    /// Largest add-on or API response accepted.
    pub max_body_bytes: usize,
    pub max_redirects: u32,
    pub request_timeout: Duration,
}

pub struct StremioConfig {
    /// Private directory for the add-on collection, the account record and stremio-core's storage.
    pub data_dir: PathBuf,
    pub user_agent: String,
    pub app_version: String,
    pub keys: StorageKeys,
    /// Where the account's session key is kept. Without a durable store nobody can sign in.
    pub credentials: Option<rightkit_credentials::Store>,
    /// The account name of the session key in that store.
    pub session_key_slot: String,
    pub limits: Limits,
}

/// The engine. One per process.
pub struct Stremio {
    addons: Mutex<Vec<Descriptor>>,
    candidates: Mutex<Candidates>,
    /// Meta fetched this run, by meta id, with the add-on that served it: stremio-core's last-stream and next-video
    /// rules read the video list.
    metas: Mutex<HashMap<String, (MetaItem, Url)>>,
    account: Mutex<Option<Account>>,
    /// Held over a read, change and write of the remembered streams.
    history: Mutex<()>,
    keys: StorageKeys,
    credentials: Option<rightkit_credentials::Store>,
    session_key_slot: String,
    limits: Limits,
}

fn store_get<T: serde::de::DeserializeOwned + 'static>(key: &str) -> Result<Option<T>> {
    block_on(DesktopEnv::get_storage::<T>(key))
        .map_err(|e| StremioError::new("storage", e.message()))
}

fn store_set<T: serde::Serialize>(key: &str, value: Option<&T>) -> Result<()> {
    block_on(DesktopEnv::set_storage(key, value))
        .map_err(|e| StremioError::new("storage", e.message()))
}

fn transport(url: &Url) -> AddonHTTPTransport<DesktopEnv> {
    AddonHTTPTransport::<DesktopEnv>::new(url.clone())
}

impl Stremio {
    /// Open the engine: set up the environment and load the add-on collection (Cinemeta when there is none yet).
    /// Nothing is fetched until a call needs it, except Cinemeta's manifest on the very first run.
    pub fn open(config: StremioConfig) -> Result<Self> {
        env::init(
            config.data_dir,
            &config.user_agent,
            &config.app_version,
            &config.limits,
        )
        .map_err(|e| StremioError::new("storage", e))?;
        let addons: Option<Vec<Descriptor>> = store_get(&config.keys.addons)?;
        let account = account::restore_stored(
            &config.keys.account,
            config.credentials.as_ref(),
            &config.session_key_slot,
        )?;
        let engine = Stremio {
            addons: Mutex::new(addons.unwrap_or_default()),
            candidates: Mutex::new(Candidates::default()),
            metas: Mutex::new(HashMap::new()),
            account: Mutex::new(account),
            history: Mutex::new(()),
            keys: config.keys,
            credentials: config.credentials,
            session_key_slot: config.session_key_slot,
            limits: config.limits,
        };
        Ok(engine)
    }
}
