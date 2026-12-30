//! The lower half of `rightkit-send`: what needs no running sharing service. Apps depend on
//! `rightkit-send`, which re-exports every module here under its old path.
//!
//! Without the default `transport` feature the crate is only [`hub`]: no TLS and no sockets.

#[doc(hidden)]
#[cfg(feature = "transport")]
#[cfg(all(feature = "bonjour", target_os = "macos"))]
pub mod bonjour;
#[cfg(feature = "transport")]
#[cfg(all(feature = "multicast", not(target_os = "ios")))]
pub mod discovery;
#[cfg(feature = "transport")]
pub mod handoff;
pub mod hub;
#[cfg(feature = "transport")]
pub mod identity_store;
#[cfg(feature = "transport")]
pub mod net;
#[cfg(feature = "transport")]
pub mod proto;
