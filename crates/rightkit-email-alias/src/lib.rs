//! `rightkit-email-alias`: create and remove email aliases at SimpleLogin, Addy.io and Fastmail
//! (masked email) through typed calls, each to one fixed host per provider.
//!
//! - [`create`] and [`remove`]: the two operations. Each takes a [`Token`], a [`Provider`] and an
//!   [`OwnerApproval`] that only the host's owner path constructs.
//! - [`create_for_login`], [`alias_id`], [`Provider::ALL`]: what a host's alias methods need.
//! - [`CreateRequest`], [`Alias`], [`AliasId`]: checked inputs, and the alias a caller gets back.
//! - [`Transport`], [`HttpTransport`]: the only code that sends, over `rightkit-http`.
//! - [`Request`]: one built call, with its fixed host, path and credential header.
//! - [`AliasError`]: fixed text only. Never a token, an address or the content of a reply.
//!
//! No call has been made against a live account. The package keeps no state, reads no store and
//! writes no file.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod alias;
pub mod error;
mod host;
mod ops;
pub mod token;
pub mod transport;
mod wire;

pub use alias::{Alias, AliasId, CreateRequest, OwnerApproval, Provider};
pub use error::AliasError;
pub use host::{alias_id, create_for_login, Created, ID_FIELD, PROVIDER_FIELD};
pub use ops::{create, remove};
pub use token::{Token, MAX_TOKEN_LEN, MIN_TOKEN_LEN};
pub use transport::{HttpTransport, RawReply, Request, Transport, MAX_REPLY_BYTES, TIMEOUT_SECS};
