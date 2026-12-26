//! The supervisor and lease client of an on-demand loopback stream-server sidecar, and with the feature `server` the
//! sidecar itself (`server::main`), which plays one file of a torrent over loopback HTTP. The sidecar binary is the
//! application's own; its `main` calls `server::main`.
//!
//! [`StreamServer`] runs nothing until the first [`StreamServer::lease`]. The sidecar is an owned child
//! (`rightkit-child-process`): contained, killed with its tree, never orphaned. It is spoken to over JSON lines on its
//! stdin and stdout, never over the network. With no lease for [`ClientLimits::idle_stop`] the process is stopped.
//! Dropping the supervisor stops it at once.
//!
//! # What the sidecar must do
//!
//! It is started as
//!
//! ```text
//! <binary> --cache-dir <dir>
//! ```
//!
//! and speaks one JSON object per line, requests on stdin (each with a numeric `id`) and answers on stdout. Its first
//! line is `{"ready":true,"port":N}`, the port of its HTTP listener on 127.0.0.1. Requests:
//!
//! ```text
//! {"id":1,"cmd":"open","infoHash":"<40 hex>","fileIdx":0|null,"trackers":["udp://…"]}
//!     -> {"id":1,"ok":{"lease":"<64 hex>","fileName":"…","length":N}}
//! {"id":2,"cmd":"revoke","lease":"…"}          -> {"id":2,"ok":{}}
//! {"id":0,"cmd":"shutdown"}                     -> the process exits
//! ```
//!
//! Errors: `{"id":n,"error":{"code":"…","message":"…"}}`. The process exits when stdin closes.
//!
//! The file is served at `http://127.0.0.1:<port>/s/<lease>`. This crate only builds that address; everything that
//! keeps it private is the sidecar's duty:
//!
//! - a lease is 256 bits from the operating system's random source, and the only way to reach a file;
//! - the listener is bound to 127.0.0.1 alone and answers `GET` and `HEAD` of `/s/<lease>`, nothing else;
//! - a request from a web page is refused: any with an `Origin` header, or a `Host` other than `127.0.0.1:<port>`;
//! - an open that fails or runs out of the sidecar's own time leaves nothing served, and a revoked lease is not served.
//!
//! An open or a revoke that goes unanswered here is treated as still served: the sidecar is stopped as soon as no other
//! lease is held. A sidecar whose output ends, or is not readable as lines, is stopped and the next lease starts
//! another.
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
