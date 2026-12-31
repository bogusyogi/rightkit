use crate::api::CollaborationCtx;
use crate::api_permissions::enforce_trusted_source_authority;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{get, post},
    Router,
};
use rightkit_bot_messaging::RemoteChannelAdapter;
use serde::Deserialize;
use serde_json::{json, Map, Value};

#[path = "routes_and_openapi.rs"]
mod routes_and_openapi;
pub use routes_and_openapi::*;
#[path = "telegram_handlers.rs"]
mod telegram_handlers;
use telegram_handlers::*;
#[path = "outbound_and_fanout.rs"]
mod outbound_and_fanout;
use outbound_and_fanout::*;
#[path = "remote_target_helpers.rs"]
mod remote_target_helpers;
use remote_target_helpers::*;
#[path = "channel_profiles.rs"]
mod channel_profiles;
use channel_profiles::*;
#[path = "telegram_payloads.rs"]
mod telegram_payloads;
use telegram_payloads::*;
#[path = "fanout_tests.rs"]
mod fanout_tests;
