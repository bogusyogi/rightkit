//! `rightkit-vault-connectors`: typed service connectors for the RightPass broker.
//!
//! An agent gets typed actions and nothing more general. Each action is one fixed host, one method,
//! one path template with typed parameters, one auth header and a response allow-list.
//!
//! - [`Connector`], [`SpecConnector`]: the trait and its one implementation.
//! - [`github`]: `pr.list`, `pr.read`, `pr.create` on `api.github.com`.
//! - [`stripe`]: `invoice.list` (read-only) on `api.stripe.com`.
//! - [`gitlab`]: `mr.list` (read-only) on `gitlab.com`, with the `PRIVATE-TOKEN` header.
//! - [`cloudflare`]: `zone.list` (read-only) on `api.cloudflare.com`.
//! - [`custom::load_custom`]: owner-declared actions from data, validated at load by the same
//!   check.
//!   A PUT, PATCH or DELETE action must set `owner_confirms_each_use`; such an action needs the
//!   owner's approval on every call.
//! - [`ActionSpec::plan`], [`RequestPlan`], [`PreparedRequest`]: request building, separate from
//!   sending and offline; the final URL and redacted headers can be asserted without a network.
//! - [`Transport`], [`HttpTransport`]: the only code that sends, over `rightkit-http`.
//! - [`Gateway`]: `policy::authorize` first, the secret only after an allow, a [`Receipt`] always.
//!
//! The secret goes into the declared auth header and nowhere else. It is registered for redaction
//! by
//! value, refused when too short to redact or not printable ASCII, and never appears in an error, a
//! `Debug` output, a receipt or a result.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod action;
pub mod cloudflare;
pub mod connector;
pub mod custom;
pub mod error;
pub mod gateway;
pub mod github;
pub mod gitlab;
pub mod mint;
pub mod params;
pub mod pinned;
pub mod plan;
pub mod proxy;
pub mod shape;
pub mod stripe;
pub mod transport;
pub mod upstream;

pub use action::{
    ActionSpec, AuthHeader, HttpMethod, ResponseShape, MAX_BODY_BYTES, MAX_RESPONSE_BYTES_CEILING,
    MAX_TIMEOUT_SECS, SENSITIVE_WORDS,
};
pub use connector::{Authorization, Connector, SpecConnector};
pub use custom::{load_custom, CUSTOM_PREFIX, MAX_CUSTOM_BYTES};
pub use error::ConnectorError;
pub use gateway::{
    CallOutcome, CallRequest, Gateway, PolicyContext, Receipt, ReceiptStatus, SecretProvider,
};
pub use params::{ParamKind, ParamSpec, Params, Place};
pub use plan::{PreparedRequest, RequestPlan, MAX_SECRET_LEN, MIN_SECRET_LEN, REDACTED};
pub use shape::{scrub, shape_response, RedactedResult};
pub use transport::{HttpTransport, RawResponse, Transport};
pub use upstream::{Forward, HttpUpstream, Reply, Upstream};

/// Re-exported so a caller names the same types the policy and the secret use.
pub use rightkit_password_vault::{policy, SecretString};
