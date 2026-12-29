//! MCP client, server host, pools and trust gate. Apps use it through the `rightkit-mcp` facade.
//!
//! `ClientOptions::connect_timeout` configures spawn/connect & initialize independently of requests.
//! `McpClient::connect_with_extensions_cancellable` aborts cold handshakes with `McpError::Cancelled`.
//! `McpError::StdioPrefixTooLarge` reports skipped startup output exceeding 64 KiB.
//! Responses require `jsonrpc: "2.0"` & either `error` or `result` (including null).
//! `EndpointOriginPolicy::allow_any_origin_insecure` explicitly opts into unrestricted HTTP(S) origins.
//! `ElicitationContext::request_id` exposes original wire id; `cancellation` observes originating call cancellation.

#[cfg(feature = "advanced-http")]
mod advanced_http;
#[cfg(not(feature = "advanced-http"))]
#[path = "advanced_http_off.rs"]
mod advanced_http;
pub mod auth;
pub mod client;
pub mod client_features;
pub mod config;
mod error;
pub mod events;
pub mod leased_pool;
pub mod pool;
mod raw;
mod sanitize;
pub mod server;
pub mod session_status;
pub mod trust;
mod types;

/// Version of this crate, which a client reports when the host sets none.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub use auth::{AuthProvider, Secret};
pub use client::{ClientOptions, McpClient, ServerSpec};
pub use client_features::{
    CallOptions, CancellationToken, ClientExtensions, DefaultProcessLauncher, ElicitationContext,
    ElicitationHandler, EndpointOriginPolicy, LaunchRequest, LaunchedProcess, NotificationHandler,
    ProcessChild, ProcessLauncher, ResponseLimits, ServerNotification,
};
pub use error::{McpError, Result};
pub use events::{EventSink, LifecycleKind, McpEvent};
pub use leased_pool::{EntrySnapshot, EntryState, Lease, LeasedPool, LeasedPoolConfig};
pub use pool::{Catalog, ConnectionPool, PoolConfig, QualifiedTool, ServerEntry};
pub use raw::{to_wire_string, RawJson};
pub use sanitize::{parse_qualified_name, sanitize_tool_name};
pub use server::{
    Admission, AdmissionHook, AdmissionRequest, AsyncRequestHandler, BatchPolicy, CallHandle,
    CancelledResponse, HttpServeOptions, HttpServer, IdPolicy, InitializeOverrides,
    InitializedPolicy, ReadContext, ReadOnlyPolicy, RequestContext, RequestValidation,
    ResponseInfo, ServerHost, ServerOptions, ServerTransport, StdioInputMode, ToolProvider,
    TransformContext, TransformInfo,
};
pub use session_status::{
    engine_source_status, session_source_status, EngineConnection, EngineSource, SessionDiscovery,
    SourceState, SourceStatus,
};
pub use trust::{
    fingerprint, ImportedTrust, PendingApproval, ServerSource, TrustDecision, TrustStore,
};
pub use types::*;
