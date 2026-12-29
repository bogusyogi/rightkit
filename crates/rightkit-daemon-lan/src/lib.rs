#![allow(clippy::result_large_err)] // errors carry structured diagnostic context by design, as in rightkit-daemon
//! The host layer of `rightkit-daemon`: the loopback HTTP host and its app client, LAN discovery,
//! and the local host, transport, discovery record and peer checks they are built on.
//!
//! Depend on `rightkit-daemon`, which re-exports everything here under its own paths. Items marked
//! hidden are the seam between the two crates, not an API.

pub mod chunk;
pub mod contract;
#[doc(hidden)]
pub mod discovery;
#[doc(hidden)]
pub mod error;
pub mod event_log;
#[doc(hidden)]
pub mod fail_limit;
#[doc(hidden)]
pub mod host_identity;
/// LAN service discovery over multicast DNS: the machine's network address, announcing a service
/// and browsing for one (`lan-discovery` feature).
#[cfg(feature = "lan-discovery")]
pub mod lan_discovery;
/// Loopback-only HTTP host with a bearer token (`remote-loopback` feature).
#[cfg(feature = "remote-loopback")]
pub mod loopback;
pub mod metrics;
#[doc(hidden)]
pub mod peer;
pub mod peer_image;
#[doc(hidden)]
pub mod peer_signature;
pub mod private;
#[doc(hidden)]
pub mod record;
pub mod resident_events;
#[doc(hidden)]
pub mod server;
pub mod stop;
#[doc(hidden)]
pub mod takeover_watch;
#[doc(hidden)]
pub mod transport;

pub use discovery::{
    adopt_or_spawn, discover_apps_in, discover_apps_in_with, discover_macos, discover_macos_with,
    discover_windows, discover_windows_with, parse_plist_string, parse_reg_query, plan_host,
    poll_until, publish_takeover, record_process_matches, resolve_install_dir, resolve_rank,
    should_request_takeover, spawn_detached, takeover_obliges_yield, try_adopt_or_spawn,
    try_plan_host, wait_for_claim_winner, AdoptOrSpawn, Completeness, DiscoverOptions, HostPlan,
    InstalledApp, SpawnClaim, SpawnClaimError, UninstallEntry,
};
pub use discovery::{
    discover_installed_cli_candidates, InstalledCliCandidate, InstalledCliCandidateState,
    InstalledCliDiscovery, InstalledCliProbeFailure,
};
pub use private::{
    exit_when_stdin_closes, watch_reader_eof, watch_stdin_eof, PrivateChild, PrivateSecret,
    SecretError, SECRET_BYTES, SECRET_HEX_LEN,
};
#[allow(deprecated)]
pub use discovery::{discover_apps, KNOWN_APPS};
pub use error::{
    ConnectError, ServiceError, ERROR_BAD_CHUNK, ERROR_CONNECTION_CLOSED, ERROR_FORBIDDEN,
    ERROR_HOST_HANDOFF, ERROR_HOST_IDENTITY, ERROR_NOT_ALLOWED, ERROR_RATE_LIMITED,
    ERROR_REQUEST_TOO_LARGE, ERROR_RESPONSE_TOO_LARGE, ERROR_RESULT_UNDELIVERED,
    ERROR_REVISION_CONFLICT, ERROR_SUITE_UNRESOLVED, ERROR_TIMEOUT, ERROR_UNAUTHENTICATED,
    ERROR_UNAVAILABLE,
};
pub use fail_limit::FailLimiter;
pub use host_identity::{
    executable_name, locate_program, HostExpectation, HostIdentityError, HostIdentityReason,
    HostProcess,
};
#[cfg(unix)]
pub use peer::verify_peer_is_current_user;
#[cfg(windows)]
pub use peer::{
    current_user_sid, owner_only_security_attributes, owner_only_security_attributes_with,
    pipe_security_attributes, verify_pipe_peer_is_current_user, verify_pipe_peer_is_sid,
    verify_pipe_server_is_current_user, OwnerOnlySecurityAttributes,
};
pub use peer::{
    AclEntry, IntegrityLabel, PeerError, PeerFailureKind, PeerIdentity, PeerRefusal,
    ACCESS_GENERIC_ALL, ACCESS_PIPE_OWNER_RW,
};
pub use peer_signature::{
    verify_authenticode, verify_held_authenticode, verify_held_windows_pinned_publisher,
    verify_held_windows_publisher, verify_peer, AuthenticodeSigner, PeerPolicy, SignatureError,
    SigningIdentity, WindowsNameAttribute, WindowsPinnedPublisher, WindowsPublisherPolicy,
    WindowsPublisherRefusal, LICENSE_SNAPSHOT_METHOD,
};
pub use record::{
    clear_takeover_if_owner, read_live_record, read_record, read_takeover, record_path,
    takeover_path, try_read_live_record, try_read_record, try_read_takeover, write_atomic,
    write_takeover, Allowlist, ServiceRecord, TakeoverRequest, PROTOCOL_MAJOR, PROTOCOL_MINOR,
    RANK_UNKNOWN,
};
pub use server::{
    host, host_with_options, valid_service_name, CallContext, Emit, Handler, HostError,
    HostOptions, Hosted, ServiceConfig, ServiceEvent, ServiceStatus, DEFAULT_FRAME_LIMIT,
    DEFAULT_HANDSHAKE_TIMEOUT, DEFAULT_MAX_CONNECTIONS, DEFAULT_RESERVED_SLOTS,
    DEFAULT_WRITE_TIMEOUT, MAX_SERVICE_NAME_LEN,
};
pub use transport::{
    endpoint_candidates, endpoint_for, find_live_endpoint, open_stream, open_stream_expecting,
    pid_alive, probe_endpoint, try_endpoint_for, Accepted, Conn, EndpointError, Listener, Stream,
    DEFAULT_MAX_PIPE_INSTANCES, MAX_UNIX_SOCKET_PATH,
};
pub use rightkit_roots::{Suite, SuiteError};
// The buffer type of `Handler::call_secret`.
pub use zeroize::Zeroizing;
