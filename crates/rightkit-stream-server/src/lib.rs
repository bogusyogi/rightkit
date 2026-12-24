//! An on-demand loopback stream-server sidecar: torrent-backed files served by lease over HTTP range requests, and
//! the supervisor the application uses to run it.
//!
//! [`StreamServer`] runs nothing until the first [`StreamServer::lease`]. The sidecar is an owned child
//! (`rightkit-child-process`): contained, killed with its tree, never orphaned. It is spoken to over JSON lines on its
//! stdin and stdout, never over the network; the only network surface is its loopback HTTP listener. With no lease for
//! [`ClientLimits::idle_stop`] the process is stopped. Dropping the supervisor stops it at once.
//!
//! With the `server` feature, `server::main` is the sidecar itself, for the application's binary:
//!
//! ```text
//! <binary> --cache-dir <dir> --cache-limit-bytes <n>
//! ```
//!
//! Control is JSON lines on stdin (one request per line, each with a numeric `id`), answers are JSON lines on stdout.
//! The first stdout line is `{"ready":true,"port":N}`. Requests:
//!
//! ```text
//! {"id":1,"cmd":"open","infoHash":"<40 hex>","fileIdx":0|null,"trackers":["udp://…"]}
//!     -> {"id":1,"ok":{"lease":"<64 hex>","fileName":"…","length":N}}
//! {"id":2,"cmd":"revoke","lease":"…"}          -> {"id":2,"ok":{}}
//! {"id":3,"cmd":"shutdown"}                     -> the process exits
//! ```
//!
//! Errors: `{"id":n,"error":{"code":"…","message":"…"}}`. The process exits when stdin closes.
//!
//! The HTTP side listens on 127.0.0.1 with a random port and serves only `GET`/`HEAD /s/<lease>`. A lease is 256 random
//! bits and is the only way to reach a file. A request carrying an `Origin` header (any web page, including one inside
//! a local web view) is refused, as is any `Host` other than `127.0.0.1:<port>`. No CORS, no listing, no other path.
//! Files are written under the cache directory and deleted when their last lease is revoked; a file larger than the
//! cache limit is refused. The limit is per file, not a bound on the whole directory.
//!
//! A lease URL is a capability. Hand it to the player through its private control channel; never log it, never put
//! it on a command line, and never give it to a web page.

#![forbid(unsafe_code)]

mod client;
#[cfg(feature = "server")]
pub mod server;

pub use client::{ClientLimits, Lease, StreamError, StreamServer};

/// Longest control line in either direction.
const MAX_LINE: usize = 1024 * 1024;
