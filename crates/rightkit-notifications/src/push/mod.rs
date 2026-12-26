//! Phone push (APNs), the parts that need no network (RK-4).
//!
//! Everything here is a pure function or a trait the host implements: the alert shape, the provider
//! token, the request description, the response classification and the device token registry. The
//! HTTP/2 connection itself is a [`PushTransport`]: the host's own, or `HttpPushTransport`
//! (feature `apns-http`).
//!
//! Content rule: an alert carries a short title and an opaque item id and nothing else. There is no
//! body field, so message text can never reach Apple's servers through this crate.

mod alert;
#[cfg(feature = "apns-http")]
mod apns_sender;
mod approvals_alert;
mod file_store;
#[cfg(feature = "apns-http")]
mod http;
mod phone_alerts;
mod registry;
mod reply_watch;
mod request;
mod sender;
mod token;
mod transport;

pub use alert::{PhoneAlert, MAX_ITEM_ID_BYTES, MAX_TITLE_CHARS};
#[cfg(feature = "apns-http")]
pub use apns_sender::{apns_key_changed, ApnsHost, ApnsKey, ApnsSender};
pub use approvals_alert::{ApprovalsAlerts, APPROVAL_ESCALATE_SECS};
pub use file_store::{
    register_params, registration_reply, valid_token, Environment, FileTokenStore, RegisterRefusal,
    Registration,
};
#[cfg(feature = "apns-http")]
pub use http::HttpPushTransport;
pub use phone_alerts::{
    AlertTitles, ChatWatch, OwedPhoneAlert, PhoneAlerts, PhoneAlertsHost, ReplyMark, PASS_EVERY,
};
pub use registry::{DeviceTokenStore, MemoryTokenStore};
pub use reply_watch::{ChatSource, ReplyWatch, ReplyWatches, Unreadable};
pub use request::{
    build_request, ApnsEnvironment, DeviceToken, Priority, PushRequest, MAX_DEVICE_TOKEN_BYTES,
    MIN_DEVICE_TOKEN_BYTES,
};
pub use sender::{
    alert_error_code, deliver, item_alert_result, loggable_reason, NotConfiguredSender, Outcome,
    PhoneAlertSender, SenderSlot, ATTEMPTS,
};
pub use token::{
    build_provider_jwt, ProviderTokenCache, MAX_TOKEN_AGE_SECS, MIN_REFRESH_INTERVAL_SECS,
    REFRESH_AFTER_SECS,
};
pub use transport::{
    backoff_hint, classify, send_alert, ApnsConfig, PushOutcome, PushResponse, PushTransport,
    MAX_BACKOFF_SECS,
};

/// Why a push step failed. No variant carries a key, a provider token or a device token.
#[derive(Debug, thiserror::Error)]
pub enum PushError {
    #[error("alert title is empty")]
    TitleEmpty,
    #[error("alert title is longer than the cap")]
    TitleTooLong,
    #[error("alert title contains a control character")]
    TitleControl,
    #[error("alert item id must be 1 to 128 characters of A-Z a-z 0-9 . _ : -")]
    BadItemId,
    /// A configuration or request field is malformed (which one is named, never its value).
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("signing the provider token failed")]
    Signing,
    #[error("no device token is registered for this device")]
    NoDeviceToken,
    /// The host's token store failed. The message is the host's; stores must not put tokens in it.
    #[error("device token store failed: {0}")]
    Store(String),
}
