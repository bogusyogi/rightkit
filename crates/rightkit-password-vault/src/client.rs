//! The CLI's side of the vault broker (feature `client`, RightPass work order W1-04).
//!
//! [`VaultClient`] is what a command-line tool links to talk to the app's engine, which hosts the vault through
//! [`crate::broker`]. It answers every call with an [`Outcome`], the CLI output contract of `04_Agent_Access.md`
//! section 6: `{ version, request_id, status, error_code?, result?, receipt_id?, expires_at? }`, with a stable exit
//! code per [`Status`].
//!
//! * **Who the CLI trusts.** The service record and socket are files and paths any program running as the same user
//!   can write or bind. So the client connects with [`rightkit_daemon::Client::connect_expecting`]: the OS names the
//!   process on the listening end, and its executable must be the one in [`ClientOptions::new`]'s
//!   [`HostExpectation`] before the first byte is written. A caller supplies that expectation from its own install
//!   layout (for example [`HostExpectation::sibling_executable`]); nothing here reads an environment variable for
//!   it. An impostor sees a connection that closes without a byte, and the CLI reports transport failure.
//! * **Where it looks.** By default the suite root comes from the account database and never from the environment
//!   (`ignore_env_overrides`), so a launcher that sets variables cannot redirect the CLI. QA builds opt out with
//!   [`ClientOptions::honour_env_overrides`] or by passing an explicit [`Suite`].
//! * **What it can ask.** Only the CLI methods of the broker: status, lock, list, matches and generate, and
//!   the owner's three request methods ([`VaultClient::owner_call`]), which give stored values only after the window
//!   approved that one request. Nothing here unlocks, saves or deletes, and no other method can be named.
//! * **No hang, no prompt.** Every connect and call is bounded by [`ClientOptions::deadline`] (10 s by default). The
//!   client never prompts; a locked vault is `unavailable`, an approval is the host's business.
//! * **No secret in an error.** A failure carries one of a fixed set of codes and [`describe`] gives its fixed text.
//!   The host's own message is dropped, never echoed. The only secret an [`Outcome`] can hold is the value
//!   `generate` was asked to make, in `result`; its `Debug` form hides `result`. Approved values never go in an
//!   [`Outcome`]: `owner_call` returns them bare and the caller wipes them.
use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use rightkit_daemon::{
    Client, ClientConfig, ConnectError, HostExpectation, ServiceError, Suite,
    ERROR_CONNECTION_CLOSED, ERROR_FORBIDDEN, ERROR_HOST_HANDOFF, ERROR_HOST_IDENTITY,
    ERROR_NOT_ALLOWED, ERROR_RATE_LIMITED, ERROR_SUITE_UNRESOLVED, ERROR_TIMEOUT,
    ERROR_UNAUTHENTICATED, ERROR_UNAVAILABLE,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::search::{search, Query, MAX_LIMIT};
use crate::vault::{ItemKind, ItemMeta, ItemSummary};
use crate::{Origin, PasswordOptions};

/// The contract version in every [`Outcome`].
pub const OUTCOME_VERSION: u32 = 1;

/// The default bound on connecting and on each call.
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(10);

/// The longest origin or URL the client sends to be matched.
const MAX_URL_BYTES: usize = 2048;

// The broker's CLI methods (`broker::CLI_METHODS`, `engine::OWNER_LINE_METHODS`). Nothing else is reachable through
// this client.
const STATUS: &str = "vault.status";
const LOCK: &str = "vault.lock";
const LIST: &str = "vault.list";
const MATCHES: &str = "vault.matches";
const GENERATE: &str = "vault.generate";
const OWNER: [&str; 3] = [
    "vault.owner.request",
    "vault.owner.result",
    "vault.owner.cancel",
];

/// The result of a CLI command. Each status has one exit code ([`Status::exit_code`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// The call ran. Exit code 0.
    Ok,
    /// The owner must approve first. Exit code 10. The vault methods the CLI may call never need it; the status
    /// exists for the contract and for calls other brokers gate.
    ApprovalRequired,
    /// The caller is not allowed. Exit code 11. Never retried automatically.
    Denied,
    /// Nothing to talk to or nothing to read: the vault is locked or absent, or the engine is not running. Exit
    /// code 12.
    Unavailable,
    /// The approval or grant lapsed. Exit code 13.
    Expired,
    /// The request itself is malformed. Exit code 14.
    InvalidRequest,
    /// The connection failed, timed out, or reached a program that is not the expected host. Exit code 15.
    TransportFailure,
}

impl Status {
    /// The process exit code for this status.
    pub fn exit_code(self) -> u8 {
        match self {
            Status::Ok => 0,
            Status::ApprovalRequired => 10,
            Status::Denied => 11,
            Status::Unavailable => 12,
            Status::Expired => 13,
            Status::InvalidRequest => 14,
            Status::TransportFailure => 15,
        }
    }

    /// The status whose [`exit_code`](Self::exit_code) is `code`.
    pub fn from_exit_code(code: u8) -> Option<Status> {
        [
            Status::Ok,
            Status::ApprovalRequired,
            Status::Denied,
            Status::Unavailable,
            Status::Expired,
            Status::InvalidRequest,
            Status::TransportFailure,
        ]
        .into_iter()
        .find(|status| status.exit_code() == code)
    }
}

/// Written only if an outcome cannot be serialised, which its field types rule out. It keeps the one-line
/// contract without a panic. Its status is transport_failure.
const UNSERIALISABLE_LINE: &str =
    r#"{"version":1,"request_id":"0","status":"transport_failure","error_code":"host_error"}"#;

/// The CLI output contract. Optional fields are left out of the JSON when absent.
#[derive(Clone, PartialEq, Serialize)]
pub struct Outcome {
    /// [`OUTCOME_VERSION`].
    pub version: u32,
    /// Generated per call, so a log line and a host record can be matched.
    pub request_id: String,
    pub status: Status,
    /// One of a fixed set of codes (see [`describe`]). Present when `status` is not `ok`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// The method's answer, present on `ok`. Never holds a stored secret; for `generate` it is the new value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// The audit receipt the host issued, when it issued one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<String>,
    /// Unix seconds at which an approval or grant lapses, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
}

impl Outcome {
    /// A successful call.
    pub fn ok(request_id: String, result: Value) -> Outcome {
        Outcome {
            version: OUTCOME_VERSION,
            request_id,
            status: Status::Ok,
            error_code: None,
            result: Some(result),
            receipt_id: None,
            expires_at: None,
        }
    }

    /// A failed call: `code` is one of this module's fixed codes.
    pub fn failure(request_id: String, status: Status, code: &str) -> Outcome {
        Outcome {
            version: OUTCOME_VERSION,
            request_id,
            status,
            error_code: Some(code.to_string()),
            result: None,
            receipt_id: None,
            expires_at: None,
        }
    }

    /// The exit code for this outcome's status.
    pub fn exit_code(&self) -> u8 {
        self.status.exit_code()
    }

    /// A failure decided by the program itself, before any call. Its request id only correlates log lines.
    pub fn local(status: Status, code: &str) -> Outcome {
        Outcome::failure(new_request_id(), status, code)
    }

    /// Writes the outcome to `out` as its single JSON line and returns the exit code. A write failure means
    /// the caller never saw the answer, so it is a transport failure.
    pub fn write_line(&self, out: &mut impl std::io::Write) -> u8 {
        let (line, code) = match self.to_json() {
            Some(line) => (line, self.exit_code()),
            None => (
                UNSERIALISABLE_LINE.to_string(),
                Status::TransportFailure.exit_code(),
            ),
        };
        match writeln!(out, "{line}").and_then(|()| out.flush()) {
            Ok(()) => code,
            Err(_) => Status::TransportFailure.exit_code(),
        }
    }

    /// The JSON line to print. `None` only if serialising failed, which the field types cannot cause.
    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }

    /// The fixed description of `error_code`, for a human line next to the JSON.
    pub fn description(&self) -> Option<&'static str> {
        self.error_code.as_deref().map(describe)
    }
}

impl fmt::Debug for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Outcome")
            .field("version", &self.version)
            .field("request_id", &self.request_id)
            .field("status", &self.status)
            .field("error_code", &self.error_code)
            .field("result", &self.result.as_ref().map(|_| "<hidden>"))
            .field("receipt_id", &self.receipt_id)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// The fixed text for an error code. An unknown code gets the text of `host_error`. Never includes anything the host
/// said.
pub fn describe(code: &str) -> &'static str {
    match code {
        "forbidden" => "the host refused this caller",
        "not_allowed" => "this command is not allowed for the CLI",
        "unauthenticated" => "the host did not accept the caller's credential",
        "rate_limited" => "too many refused attempts; wait and try again",
        "locked" => "the vault is locked",
        "no_vault" => "there is no vault on this device",
        "invalid" => "the request is not valid",
        "not_found" => "no item or field has that name",
        "ambiguous" => "more than one item has that name; name its collection or use its id",
        "busy" => "too many requests are waiting for the owner",
        "service_unavailable" => "the vault engine is not running",
        "host_identity" => "the program serving the vault is not the expected one",
        "timeout" => "the vault engine did not answer in time",
        "connection_closed" => "the connection to the vault engine closed",
        "host_handoff" => "the vault engine is changing hosts; try again",
        "suite_unresolved" => "the Right Suite data location could not be resolved",
        _ => "the vault engine could not complete the request",
    }
}

/// Map a wire error to a status and one of the fixed codes. The host's code selects; its message is dropped.
fn classify(error: &ServiceError) -> (Status, &'static str) {
    match error.code.as_str() {
        ERROR_FORBIDDEN => (Status::Denied, "forbidden"),
        ERROR_NOT_ALLOWED => (Status::Denied, "not_allowed"),
        ERROR_UNAUTHENTICATED => (Status::Denied, "unauthenticated"),
        ERROR_RATE_LIMITED => (Status::Denied, "rate_limited"),
        "locked" => (Status::Unavailable, "locked"),
        "no_vault" => (Status::Unavailable, "no_vault"),
        ERROR_UNAVAILABLE => (Status::Unavailable, "service_unavailable"),
        "invalid" => (Status::InvalidRequest, "invalid"),
        ERROR_HOST_IDENTITY => (Status::TransportFailure, "host_identity"),
        ERROR_TIMEOUT => (Status::TransportFailure, "timeout"),
        ERROR_CONNECTION_CLOSED => (Status::TransportFailure, "connection_closed"),
        ERROR_HOST_HANDOFF => (Status::TransportFailure, "host_handoff"),
        ERROR_SUITE_UNRESOLVED => (Status::TransportFailure, "suite_unresolved"),
        "not_found" => (Status::InvalidRequest, "not_found"),
        "ambiguous" => (Status::InvalidRequest, "ambiguous"),
        "busy" => (Status::Unavailable, "busy"),
        _ => (Status::TransportFailure, "host_error"),
    }
}

/// 128 random bits as hex. If the OS refuses randomness, the clock's nanoseconds stand in: the id only correlates
/// log lines, it is not a credential.
fn new_request_id() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        bytes = nanos.to_be_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// How a [`VaultClient`] finds and checks the engine.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    service: String,
    app: String,
    expect: HostExpectation,
    suite: Option<Suite>,
    deadline: Duration,
    honour_env_overrides: bool,
}

impl ClientOptions {
    /// Talk to the broker `service` as the CLI `app` label (`BrokerConfig::cli_app`). The host must be the program
    /// `expect` names; an expectation that names no path matches nothing and every connect fails.
    ///
    /// Defaults: the per-user suite root, the environment ignored, a [`DEFAULT_DEADLINE`] bound.
    pub fn new(service: &str, app: &str, expect: HostExpectation) -> Self {
        ClientOptions {
            service: service.to_string(),
            app: app.to_string(),
            expect,
            suite: None,
            deadline: DEFAULT_DEADLINE,
            honour_env_overrides: false,
        }
    }

    /// Use this suite instead of resolving one. A suite that came from the environment is refused unless
    /// [`honour_env_overrides`](Self::honour_env_overrides) is on.
    pub fn suite(mut self, suite: Suite) -> Self {
        self.suite = Some(suite);
        self
    }

    /// Bound on connecting and on each call. At least one millisecond: no wait is unbounded.
    pub fn deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline.max(Duration::from_millis(1));
        self
    }

    /// Let `RIGHTKIT_SUITE_ROOT` and the other overrides pick the suite root. For QA builds and isolated test runs
    /// only; a release CLI leaves this off.
    pub fn honour_env_overrides(mut self, honour: bool) -> Self {
        self.honour_env_overrides = honour;
        self
    }

    fn config(&self) -> ClientConfig {
        let config = ClientConfig::new(self.service.clone(), self.app.clone())
            .deadline(Some(self.deadline))
            .ignore_env_overrides(!self.honour_env_overrides);
        match &self.suite {
            Some(suite) => config.suite(suite.clone()),
            None => config,
        }
    }
}

/// A connection to the vault broker whose host the OS identified as the expected engine. One call at a time.
pub struct VaultClient {
    client: Client,
}

impl VaultClient {
    /// Connect and verify the host. On failure the [`Outcome`] is the answer to print:
    /// `unavailable` when no engine is running, `transport_failure` for everything else, including a host that is
    /// not the expected program (to which nothing was sent).
    pub fn connect(options: &ClientOptions) -> Result<VaultClient, Box<Outcome>> {
        match Client::connect_expecting(&options.config(), &options.expect) {
            Ok(client) => Ok(VaultClient { client }),
            Err(error) => {
                let (status, code) = match &error {
                    ConnectError::Service(e) => classify(e),
                    // A refused host is never `unavailable`: something answered and it was the wrong program.
                    _ => (Status::TransportFailure, "host_identity"),
                };
                Err(Box::new(Outcome::failure(new_request_id(), status, code)))
            }
        }
    }

    /// `vault.status`: whether a vault exists and is unlocked.
    pub fn status(&self) -> Outcome {
        self.call(STATUS, json!({}))
    }

    /// `vault.lock`: drop the keys. Locking is always allowed to the CLI.
    pub fn lock(&self) -> Outcome {
        self.call(LOCK, json!({}))
    }

    /// `vault.list`: item summaries, never secret values.
    pub fn list(&self) -> Outcome {
        self.call(LIST, json!({}))
    }

    /// [`Self::list`] narrowed to the items the shared search finds for `text`, best first ([`search_list`]).
    pub fn list_query(&self, text: &str) -> Outcome {
        search_list(self.list(), &text_query(text))
    }

    /// `vault.matches`: summaries of the items that fill on `origin`, an exact https origin or a URL on one. A value
    /// that is not one, or is over 2048 bytes, is `invalid_request` without a call.
    pub fn matches(&self, origin: &str) -> Outcome {
        if origin.len() > MAX_URL_BYTES || Origin::parse(origin).is_err() {
            return Outcome::failure(new_request_id(), Status::InvalidRequest, "invalid");
        }
        self.call(MATCHES, json!({ "url": origin }))
    }

    /// `vault.generate`: a new random password. It is not stored; it is the one secret an [`Outcome`] carries.
    pub fn generate(&self, options: PasswordOptions) -> Outcome {
        self.call(
            GENERATE,
            json!({
                "length": options.length,
                "lower": options.lower,
                "upper": options.upper,
                "digits": options.digits,
                "symbols": options.symbols,
            }),
        )
    }

    /// One of the owner's calls: `vault.owner.request`, `vault.owner.result` or `vault.owner.cancel`; anything else is
    /// refused here. The answer to `result` holds secret values, so it is never an [`Outcome`], which is made to print.
    /// The error is a status and one of the fixed codes.
    pub fn owner_call(&self, method: &str, params: Value) -> Result<Value, (Status, &'static str)> {
        if !OWNER.contains(&method) {
            return Err((Status::InvalidRequest, "invalid"));
        }
        self.client
            .call(method, params)
            .map_err(|error| classify(&error))
    }

    fn call(&self, method: &'static str, params: Value) -> Outcome {
        let request_id = new_request_id();
        match self.client.call(method, params) {
            Ok(result) => Outcome::ok(request_id, result),
            Err(error) => {
                let (status, code) = classify(&error);
                Outcome::failure(request_id, status, code)
            }
        }
    }
}

/// The query of a plain text search over a whole list: every hit, up to the search's own limit.
fn text_query(text: &str) -> Query {
    Query {
        text: text.to_owned(),
        limit: MAX_LIMIT,
        ..Query::default()
    }
}

/// Keeps the items of a successful `vault.list` answer that [`search`] finds for `query`, in the search's order (its
/// `sort`, relevance by default). Each kept item is the host's own JSON, not a re-encoding. An item that does not read
/// as a summary is dropped, so it is never shown. Any other answer is returned as it is.
pub fn search_list(mut outcome: Outcome, query: &Query) -> Outcome {
    if outcome.status != Status::Ok {
        return outcome;
    }
    let Some(mut result) = outcome.result.take() else {
        return outcome;
    };
    if let Some(Value::Array(items)) = result.get_mut("items") {
        let taken = std::mem::take(items);
        *items = found(taken, query);
    }
    outcome.result = Some(result);
    outcome
}

/// The items `query` finds, best first, as the host sent them.
fn found(items: Vec<Value>, query: &Query) -> Vec<Value> {
    let mut summaries = Vec::with_capacity(items.len());
    let mut kept: Vec<Option<Value>> = Vec::with_capacity(items.len());
    for item in items {
        if let Some(summary) = summary_of(&item) {
            summaries.push(summary);
            kept.push(Some(item));
        }
    }
    search(&summaries, query)
        .into_iter()
        .filter_map(|hit| kept.get_mut(hit.index).and_then(Option::take))
        .collect()
}

/// One item of a `vault.list` answer, read back into the search's summary type. Keys it does not name (the host's
/// `hidden_fields` and `codes`) are ignored.
#[derive(Deserialize)]
struct WireSummary {
    id: String,
    collection: String,
    kind: ItemKind,
    title: String,
    username: Option<String>,
    origins: Vec<String>,
    fields: BTreeMap<String, String>,
    secret_fields: Vec<String>,
    meta: ItemMeta,
    revision: u64,
    updated_at: u64,
}

/// The summary a `vault.list` item reads as, or `None` when it does not read.
fn summary_of(item: &Value) -> Option<ItemSummary> {
    let wire = WireSummary::deserialize(item).ok()?;
    Some(ItemSummary {
        id: wire.id,
        collection: wire.collection,
        kind: wire.kind,
        title: wire.title,
        username: wire.username,
        origins: wire.origins,
        fields: wire.fields,
        secret_fields: wire.secret_fields,
        meta: wire.meta,
        revision: wire.revision,
        updated_at: wire.updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn wire(id: &str, title: &str) -> Value {
        json!({
            "id": id,
            "collection": "col_home",
            "kind": "login",
            "title": title,
            "username": null,
            "origins": [],
            "fields": {},
            "secret_fields": [],
            "hidden_fields": [],
            "codes": [],
            "revision": 1,
            "updated_at": 1,
            "meta": {},
        })
    }

    #[test]
    fn list_search_keeps_the_hits_in_rank_order_as_the_host_sent_them() -> TestResult {
        let answer = Outcome::ok(
            "req".to_owned(),
            json!({"items": [wire("a", "Digital Wallet"), json!({"id": "not-a-summary"}), wire("b", "GitLab")]}),
        );
        let query = Query {
            text: "git".to_owned(),
            limit: MAX_LIMIT,
            ..Query::default()
        };
        let found = search_list(answer, &query);
        let items = found
            .result
            .as_ref()
            .and_then(|r| r.get("items"))
            .and_then(Value::as_array)
            .ok_or("no items")?;
        let ids: Vec<&str> = items
            .iter()
            .filter_map(|item| item.get("id").and_then(Value::as_str))
            .collect();
        assert_eq!(ids, ["b", "a"]);
        assert_eq!(items.first(), Some(&wire("b", "GitLab")));
        Ok(())
    }

    #[test]
    fn a_text_query_searches_every_item() {
        let query = text_query("git");
        assert_eq!(query.text, "git");
        assert_eq!(query.limit, MAX_LIMIT);
        let answer = Outcome::ok(
            "req".to_owned(),
            json!({"items": [wire("a", "Bank"), wire("b", "GitLab")]}),
        );
        assert_eq!(
            search_list(answer, &query).result,
            Some(json!({"items": [wire("b", "GitLab")]}))
        );
    }

    #[test]
    fn every_status_reads_back_from_its_exit_code() {
        for code in [0, 10, 11, 12, 13, 14, 15] {
            assert_eq!(
                Status::from_exit_code(code).map(Status::exit_code),
                Some(code)
            );
        }
        assert_eq!(Status::from_exit_code(1), None);
    }

    struct Closed;

    impl std::io::Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_local_failure_is_one_line_with_its_exit_code() {
        let outcome = Outcome::local(Status::InvalidRequest, "invalid");
        assert_eq!(outcome.request_id.len(), 32);
        let mut out = Vec::new();
        assert_eq!(outcome.write_line(&mut out), 14);
        let text = String::from_utf8_lossy(&out);
        assert!(text.ends_with('\n') && text.lines().count() == 1);
        assert_eq!(Some(text.trim_end()), outcome.to_json().as_deref());
    }

    #[test]
    fn a_line_nobody_received_is_a_transport_failure() {
        let outcome = Outcome::local(Status::InvalidRequest, "invalid");
        assert_eq!(outcome.write_line(&mut Closed), 15);
    }

    #[test]
    fn the_unserialisable_line_keeps_the_contract() {
        let line: Option<Value> = serde_json::from_str(UNSERIALISABLE_LINE).ok();
        assert_eq!(
            line,
            Outcome::failure("0".to_owned(), Status::TransportFailure, "host_error")
                .to_json()
                .and_then(|text| serde_json::from_str(&text).ok())
        );
    }

    #[test]
    fn a_failed_list_is_returned_unchanged() {
        let failed = Outcome::failure("req".to_owned(), Status::Unavailable, "locked");
        let query = Query {
            text: "git".to_owned(),
            ..Query::default()
        };
        assert_eq!(search_list(failed.clone(), &query), failed);
    }
}
