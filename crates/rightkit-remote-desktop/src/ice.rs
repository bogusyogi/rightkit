//! Short-lived relay (ICE server) rules.
//!
//! A connection is direct unless the owner's own TURN is allowed: a per-device grant, the relay
//! toggle and a budget reservation must all pass before credentials are asked for. The path is
//! read from the selected candidate pair. Every method returns the [`Action`]s the host performs,
//! in order. There is no other fallback.

use serde::Deserialize;

use crate::budget::{Denial, Ledger, RELAYED_BITRATE_CAP};

/// Time given to direct candidates before the owner relay is considered.
pub const DIRECT_WINDOW_MS: u64 = 3_000;
/// Time a direct-only connection gets before it is closed.
pub const DIRECT_ONLY_TIMEOUT_MS: u64 = 15_000;
/// Time allowed for a credential request and for the relayed pair to come up.
pub const RELAY_STEP_TIMEOUT_MS: u64 = 15_000;
/// Lifetime of issued credentials, in seconds.
pub const CREDENTIAL_TTL_S: u64 = 600;
const CREDENTIAL_TTL_MS: u64 = CREDENTIAL_TTL_S * 1000;
const REFRESH_BEFORE_MS: u64 = 60_000;
const MAX_USERNAME: usize = 126;
const MAX_CUSTOM_IDENTIFIER: usize = 64;
const PROVIDER: &str = "https://rtc.live.cloudflare.com/v1/turn/keys";

/// One ICE server entry for the peer connection.
#[derive(Clone, PartialEq, Eq)]
pub struct IceServer {
    /// STUN or TURN addresses.
    pub urls: Vec<String>,
    /// Opaque TURN username.
    pub username: Option<String>,
    /// TURN password.
    pub credential: Option<String>,
}

/// The free STUN server used for direct candidates.
#[must_use]
pub fn stun_server() -> IceServer {
    IceServer {
        urls: vec!["stun:stun.cloudflare.com:3478".to_owned()],
        username: None,
        credential: None,
    }
}

/// Candidate type from WebRTC stats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Candidate {
    /// Local interface address.
    Host,
    /// Server reflexive.
    ServerReflexive,
    /// Peer reflexive.
    PeerReflexive,
    /// Relayed.
    Relay,
}

/// The selected candidate pair whose state is `succeeded`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectedPair {
    /// This side's candidate.
    pub local: Candidate,
    /// The peer's candidate.
    pub remote: Candidate,
}

impl SelectedPair {
    fn relayed(self) -> bool {
        self.local == Candidate::Relay || self.remote == Candidate::Relay
    }
}

/// What the connection is actually using.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    /// No selected pair: no frames and no input.
    None,
    /// Peer to peer.
    Direct,
    /// Through the owner's TURN.
    Relayed,
}

/// The owner's settings for one paired device. Both are off by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelayPolicy {
    /// This device may use the relay.
    pub device_grant: bool,
    /// The owner's TURN is switched on.
    pub turn_enabled: bool,
}

impl RelayPolicy {
    fn allows(self) -> bool {
        self.device_grant && self.turn_enabled
    }
}

/// Why the connection was closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// Stop, revoke or lease end asked for by the host.
    Stopped,
    /// No direct path, and the relay is not granted or not switched on.
    RelayNotAllowed,
    /// The budget refused or ended relay use.
    Budget(Denial),
    /// No credentials, or no relayed pair in time.
    RelayFailed,
    /// Credentials ran out without a refresh.
    CredentialExpired,
    /// A relayed pair appeared although no credentials were issued for this connection.
    UnexpectedRelay,
}

/// Work for the host.
#[derive(Clone, PartialEq, Eq)]
pub enum Action {
    /// Stop sending frames and accepting input.
    StopFrames,
    /// Send frames and accept input, capping the encoder when a cap is given.
    AllowFrames(Option<u32>),
    /// Persist the ledger, then send [`TurnKey::issue_request`] and pass the result to
    /// [`Connection::issued`].
    RequestCredentials,
    /// Set these servers and restart ICE.
    RestartIce(Vec<IceServer>),
    /// Close capture, the input lease and the peer connection.
    Close(Closed),
    /// Send [`TurnKey::revoke_request`] for this username. Never wait for it.
    Revoke(String),
}

/// Outcome of one credential request.
#[derive(Clone, PartialEq, Eq)]
pub enum Issuance {
    /// Credentials, with the username of each TURN entry.
    Issued(Vec<IceServer>),
    /// The provider definitely issued nothing.
    Refused,
    /// Timeout, server error or unreadable answer: credentials may exist. Never retried.
    Unknown,
}

impl Issuance {
    /// Reads the provider's answer. A transport failure is [`Issuance::Unknown`].
    #[must_use]
    pub fn from_response(status: u16, body: &str) -> Self {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum OneOrMany<T> {
            Many(Vec<T>),
            One(T),
        }
        #[derive(Deserialize)]
        struct Server {
            urls: OneOrMany<String>,
            username: Option<String>,
            credential: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            ice_servers: OneOrMany<Server>,
        }
        fn many<T>(value: OneOrMany<T>) -> Vec<T> {
            match value {
                OneOrMany::Many(values) => values,
                OneOrMany::One(value) => vec![value],
            }
        }
        if (400..500).contains(&status) && status != 408 {
            return Self::Refused;
        }
        let Ok(answer) = serde_json::from_str::<Answer>(body) else {
            return Self::Unknown;
        };
        let servers: Vec<IceServer> = many(answer.ice_servers)
            .into_iter()
            .map(|server| IceServer {
                urls: many(server.urls),
                username: server.username,
                credential: server.credential,
            })
            .collect();
        let mut names = servers.iter().filter_map(|server| server.username.as_ref());
        let usable = (200..300).contains(&status)
            && names.clone().next().is_some()
            && names.all(|name| !name.is_empty() && name.len() <= MAX_USERNAME);
        if usable {
            Self::Issued(servers)
        } else {
            Self::Unknown
        }
    }
}

/// A request the caller sends with its own HTTP client, as `POST`.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// Full address.
    pub url: String,
    /// Bearer token for the `Authorization` header. Never log it.
    pub bearer: String,
    /// JSON body; empty when the request has none.
    pub body: String,
}

/// The owner's TURN key. It deliberately has no `Debug`.
#[derive(Clone)]
pub struct TurnKey {
    key_id: String,
    api_token: String,
}

impl TurnKey {
    /// Accepts a `k1` key; legacy keys and anything unsafe in an address are refused.
    #[must_use]
    pub fn new(key_id: &str, api_token: &str) -> Option<Self> {
        let safe = key_id.starts_with("k1") && key_id.bytes().all(|b| b.is_ascii_alphanumeric());
        (safe && !api_token.is_empty()).then(|| Self {
            key_id: key_id.to_owned(),
            api_token: api_token.to_owned(),
        })
    }

    /// The `generate-ice-servers` request. `session_tag` is an opaque tag of at most 64
    /// characters from `A-Z a-z 0-9 - _`; never put a device or person name in it.
    #[must_use]
    pub fn issue_request(&self, session_tag: &str) -> Option<HttpRequest> {
        let opaque = !session_tag.is_empty()
            && session_tag.len() <= MAX_CUSTOM_IDENTIFIER
            && session_tag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        opaque.then(|| HttpRequest {
            url: format!(
                "{PROVIDER}/{}/credentials/generate-ice-servers",
                self.key_id
            ),
            bearer: self.api_token.clone(),
            body: format!(r#"{{"ttl":{CREDENTIAL_TTL_S},"customIdentifier":"{session_tag}"}}"#),
        })
    }

    /// The revoke request for one issued username. The provider answers `204` when it accepts;
    /// until then, or until the credential expires, report the revocation as unresolved.
    #[must_use]
    pub fn revoke_request(&self, username: &str) -> HttpRequest {
        let mut escaped = String::new();
        for byte in username.bytes() {
            if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
                escaped.push(char::from(byte));
            } else {
                escaped.push_str(&format!("%{byte:02X}"));
            }
        }
        HttpRequest {
            url: format!("{PROVIDER}/{}/credentials/{escaped}/revoke", self.key_id),
            bearer: self.api_token.clone(),
            body: String::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Gathering { since: u64 },
    Requesting { since: u64 },
    Restarting { since: u64 },
    Direct,
    Relayed,
    Closed,
}

/// Path rules for one desktop connection. Times are Unix milliseconds. Pass `None` for the
/// ledger when it cannot be read.
pub struct Connection {
    phase: Phase,
    reservation: Option<u64>,
    usernames: Vec<String>,
    expires_ms: u64,
    requested_ms: Option<u64>,
    refresh_blocked: bool,
}

impl Connection {
    /// Starts gathering. Give the peer connection no TURN server: with STUN on, only
    /// [`stun_server`].
    #[must_use]
    pub fn start(now_ms: u64, stun: bool) -> (Self, Vec<IceServer>) {
        let connection = Self {
            phase: Phase::Gathering { since: now_ms },
            reservation: None,
            usernames: Vec::new(),
            expires_ms: 0,
            requested_ms: None,
            refresh_blocked: false,
        };
        let servers = if stun {
            vec![stun_server()]
        } else {
            Vec::new()
        };
        (connection, servers)
    }

    /// The path now in use, as last reported by the selected pair.
    #[must_use]
    pub fn path(&self) -> Path {
        match self.phase {
            Phase::Direct => Path::Direct,
            Phase::Relayed => Path::Relayed,
            _ => Path::None,
        }
    }

    /// Feeds the selected succeeded pair from stats; `None` when there is none.
    pub fn selected_pair(
        &mut self,
        now_ms: u64,
        pair: Option<SelectedPair>,
        ledger: Option<&mut Ledger>,
    ) -> Vec<Action> {
        if self.phase == Phase::Closed {
            return Vec::new();
        }
        let before = self.path();
        match pair {
            None => {
                if before == Path::None {
                    return Vec::new();
                }
                self.phase = Phase::Gathering { since: now_ms };
                vec![Action::StopFrames]
            }
            Some(pair) if pair.relayed() => {
                let Some(id) = self.reservation.filter(|_| !self.usernames.is_empty()) else {
                    return self.close(now_ms, Closed::UnexpectedRelay, ledger);
                };
                if before == Path::Relayed {
                    return Vec::new();
                }
                let Some(ledger) = ledger else {
                    return self.close(now_ms, Closed::Budget(Denial::LedgerUnreadable), None);
                };
                ledger.relay_started(id, now_ms);
                if let Err(denial) = ledger.check(id, now_ms) {
                    return self.close(now_ms, Closed::Budget(denial), Some(ledger));
                }
                self.phase = Phase::Relayed;
                vec![Action::AllowFrames(Some(RELAYED_BITRATE_CAP))]
            }
            Some(_) => {
                if before == Path::Direct {
                    return Vec::new();
                }
                self.phase = Phase::Direct;
                let mut actions = vec![Action::AllowFrames(None)];
                actions.extend(self.drop_relay(now_ms, ledger));
                actions
            }
        }
    }

    /// Advances timers and re-checks the policy and budget. Call at least once a second.
    pub fn tick(
        &mut self,
        now_ms: u64,
        policy: RelayPolicy,
        ledger: Option<&mut Ledger>,
    ) -> Vec<Action> {
        match self.phase {
            Phase::Gathering { since } => {
                let waited = now_ms.saturating_sub(since);
                if waited < DIRECT_WINDOW_MS {
                    Vec::new()
                } else if !policy.allows() {
                    if waited < DIRECT_ONLY_TIMEOUT_MS {
                        Vec::new()
                    } else {
                        self.close(now_ms, Closed::RelayNotAllowed, ledger)
                    }
                } else {
                    self.fall_back(now_ms, ledger)
                }
            }
            Phase::Requesting { since } | Phase::Restarting { since } => {
                if !policy.allows() {
                    self.close(now_ms, Closed::RelayNotAllowed, ledger)
                } else if now_ms.saturating_sub(since) >= RELAY_STEP_TIMEOUT_MS {
                    self.close(now_ms, Closed::RelayFailed, ledger)
                } else {
                    Vec::new()
                }
            }
            Phase::Relayed => self.tick_relayed(now_ms, policy, ledger),
            Phase::Direct | Phase::Closed => Vec::new(),
        }
    }

    fn tick_relayed(
        &mut self,
        now_ms: u64,
        policy: RelayPolicy,
        ledger: Option<&mut Ledger>,
    ) -> Vec<Action> {
        if !policy.allows() {
            return self.close(now_ms, Closed::RelayNotAllowed, ledger);
        }
        let (Some(id), Some(ledger)) = (self.reservation, ledger) else {
            return self.close(now_ms, Closed::Budget(Denial::LedgerUnreadable), None);
        };
        if let Err(denial) = ledger.check(id, now_ms) {
            return self.close(now_ms, Closed::Budget(denial), Some(ledger));
        }
        if now_ms >= self.expires_ms {
            return self.close(now_ms, Closed::CredentialExpired, Some(ledger));
        }
        let due = now_ms.saturating_add(REFRESH_BEFORE_MS) >= self.expires_ms;
        if due && !self.refresh_blocked && self.requested_ms.is_none() {
            self.requested_ms = Some(now_ms);
            return vec![Action::RequestCredentials];
        }
        Vec::new()
    }

    fn fall_back(&mut self, now_ms: u64, ledger: Option<&mut Ledger>) -> Vec<Action> {
        let Some(ledger) = ledger else {
            return self.close(now_ms, Closed::Budget(Denial::LedgerUnreadable), None);
        };
        if self.reservation.is_some() {
            return self.close(now_ms, Closed::RelayFailed, Some(ledger));
        }
        match ledger.reserve(now_ms) {
            Ok(id) => {
                self.reservation = Some(id);
                self.requested_ms = Some(now_ms);
                self.phase = Phase::Requesting { since: now_ms };
                vec![Action::RequestCredentials]
            }
            Err(denial) => self.close(now_ms, Closed::Budget(denial), Some(ledger)),
        }
    }

    /// Takes the result of the outstanding credential request. Late credentials are revoked.
    pub fn issued(
        &mut self,
        now_ms: u64,
        issuance: Issuance,
        ledger: Option<&mut Ledger>,
    ) -> Vec<Action> {
        let Some(requested) = self.requested_ms.take() else {
            return Vec::new();
        };
        let wanted = matches!(self.phase, Phase::Requesting { .. } | Phase::Relayed);
        match issuance {
            Issuance::Issued(servers) if wanted => {
                self.usernames
                    .extend(servers.iter().filter_map(|server| server.username.clone()));
                self.expires_ms = requested.saturating_add(CREDENTIAL_TTL_MS);
                if self.phase != Phase::Relayed {
                    self.phase = Phase::Restarting { since: now_ms };
                }
                vec![Action::RestartIce(servers)]
            }
            Issuance::Issued(servers) => {
                if let (Some(ledger), Some(id)) = (ledger, self.reservation.take()) {
                    ledger.release(id);
                }
                servers
                    .into_iter()
                    .filter_map(|server| server.username)
                    .map(Action::Revoke)
                    .collect()
            }
            Issuance::Unknown => {
                self.refresh_blocked = true;
                if let (Some(ledger), Some(id)) = (ledger, self.reservation) {
                    ledger.hold(id, requested.saturating_add(CREDENTIAL_TTL_MS));
                }
                match self.phase {
                    Phase::Requesting { .. } => {
                        self.reservation = None;
                        self.close(now_ms, Closed::RelayFailed, None)
                    }
                    _ => Vec::new(),
                }
            }
            Issuance::Refused => {
                self.refresh_blocked = true;
                if self.phase == Phase::Relayed {
                    return Vec::new();
                }
                if let (Some(ledger), Some(id)) = (ledger, self.reservation.take()) {
                    ledger.release(id);
                }
                if self.phase == Phase::Closed {
                    Vec::new()
                } else {
                    self.close(now_ms, Closed::RelayFailed, None)
                }
            }
        }
    }

    /// Adds the host's cumulative relayed byte count; `None` when it cannot be read.
    pub fn relayed_bytes(
        &mut self,
        now_ms: u64,
        total: Option<u64>,
        ledger: Option<&mut Ledger>,
    ) -> Vec<Action> {
        if self.phase == Phase::Closed {
            return Vec::new();
        }
        let Some(id) = self.reservation else {
            return Vec::new();
        };
        let Some(ledger) = ledger else {
            return self.close(now_ms, Closed::Budget(Denial::LedgerUnreadable), None);
        };
        match ledger.report(id, now_ms, total) {
            Ok(()) => Vec::new(),
            Err(denial) => self.close(now_ms, Closed::Budget(denial), Some(ledger)),
        }
    }

    /// Stop, revoke or lease end. The close comes first and needs nothing from the provider.
    pub fn stop(&mut self, now_ms: u64, ledger: Option<&mut Ledger>) -> Vec<Action> {
        if self.phase == Phase::Closed {
            return Vec::new();
        }
        self.close(now_ms, Closed::Stopped, ledger)
    }

    fn close(&mut self, now_ms: u64, why: Closed, ledger: Option<&mut Ledger>) -> Vec<Action> {
        self.phase = Phase::Closed;
        let mut actions = vec![Action::Close(why)];
        actions.extend(self.drop_relay(now_ms, ledger));
        actions
    }

    fn drop_relay(&mut self, now_ms: u64, ledger: Option<&mut Ledger>) -> Vec<Action> {
        if let (Some(ledger), Some(id)) = (ledger, self.reservation) {
            match self.requested_ms {
                Some(requested) => {
                    ledger.hold(id, requested.max(now_ms).saturating_add(CREDENTIAL_TTL_MS));
                }
                None => {
                    ledger.release(id);
                    self.reservation = None;
                }
            }
        }
        self.usernames.drain(..).map(Action::Revoke).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_798_000_000_000;
    const ON: RelayPolicy = RelayPolicy {
        device_grant: true,
        turn_enabled: true,
    };
    const DIRECT: SelectedPair = SelectedPair {
        local: Candidate::Host,
        remote: Candidate::ServerReflexive,
    };
    const RELAY: SelectedPair = SelectedPair {
        local: Candidate::Host,
        remote: Candidate::Relay,
    };

    fn issued() -> Issuance {
        Issuance::from_response(
            201,
            r#"{"iceServers":[{"urls":["turn:turn.example:3478"],"username":"u/1","credential":"c"}]}"#,
        )
    }

    #[test]
    fn no_credentials_without_grant_toggle_and_reservation() {
        for (device_grant, turn_enabled) in [(false, false), (true, false), (false, true)] {
            let policy = RelayPolicy {
                device_grant,
                turn_enabled,
            };
            let mut ledger = Ledger::create(T);
            let (mut connection, servers) = Connection::start(T, true);
            assert!(servers.iter().all(|server| server.credential.is_none()));
            let actions = connection.tick(T + DIRECT_ONLY_TIMEOUT_MS, policy, Some(&mut ledger));
            assert!(actions == [Action::Close(Closed::RelayNotAllowed)]);
        }
        let (mut connection, _) = Connection::start(T, true);
        assert!(
            connection
                .tick(T + DIRECT_WINDOW_MS - 1, ON, None)
                .is_empty()
        );
        let actions = connection.tick(T + DIRECT_WINDOW_MS, ON, None);
        assert!(actions == [Action::Close(Closed::Budget(Denial::LedgerUnreadable))]);
    }

    #[test]
    fn relay_is_read_from_the_pair_and_needs_issued_credentials() {
        let mut ledger = Ledger::create(T);
        let (mut connection, _) = Connection::start(T, true);
        let actions = connection.selected_pair(T, Some(RELAY), Some(&mut ledger));
        assert!(actions == [Action::Close(Closed::UnexpectedRelay)]);
    }

    #[test]
    fn lost_direct_stops_frames_until_the_owner_relay_is_up_then_stop_revokes() {
        let mut ledger = Ledger::create(T);
        let (mut connection, _) = Connection::start(T, true);
        connection.selected_pair(T, Some(DIRECT), Some(&mut ledger));
        assert!(connection.selected_pair(T, None, Some(&mut ledger)) == [Action::StopFrames]);
        assert_eq!(connection.path(), Path::None);
        let actions = connection.tick(T + DIRECT_WINDOW_MS, ON, Some(&mut ledger));
        assert!(actions == [Action::RequestCredentials]);
        connection.issued(T + DIRECT_WINDOW_MS, issued(), Some(&mut ledger));
        assert_eq!(connection.path(), Path::None);
        let actions = connection.selected_pair(T + 4_000, Some(RELAY), Some(&mut ledger));
        assert!(actions == [Action::AllowFrames(Some(RELAYED_BITRATE_CAP))]);
        let actions = connection.stop(T + 5_000, Some(&mut ledger));
        assert!(
            actions
                == [
                    Action::Close(Closed::Stopped),
                    Action::Revoke("u/1".to_owned())
                ]
        );
        assert!(ledger.reserve(T + 5_000).is_ok());
    }

    #[test]
    fn unknown_issuance_holds_the_slot_and_late_credentials_are_revoked() {
        assert!(Issuance::from_response(502, "bad gateway") == Issuance::Unknown);
        let mut ledger = Ledger::create(T);
        let (mut connection, _) = Connection::start(T, true);
        connection.tick(T + DIRECT_WINDOW_MS, ON, Some(&mut ledger));
        connection.issued(T + 4_000, Issuance::Unknown, Some(&mut ledger));
        assert_eq!(ledger.reserve(T + 5_000), Err(Denial::SessionActive));
        assert!(
            ledger
                .reserve(T + DIRECT_WINDOW_MS + CREDENTIAL_TTL_MS)
                .is_ok()
        );

        let mut ledger = Ledger::create(T);
        let (mut connection, _) = Connection::start(T, true);
        connection.tick(T + DIRECT_WINDOW_MS, ON, Some(&mut ledger));
        assert!(connection.stop(T + 4_000, Some(&mut ledger)) == [Action::Close(Closed::Stopped)]);
        assert_eq!(ledger.reserve(T + 5_000), Err(Denial::SessionActive));
        let late = connection.issued(T + 6_000, issued(), Some(&mut ledger));
        assert!(late == [Action::Revoke("u/1".to_owned())]);
    }

    #[test]
    fn requests_carry_ttl_and_opaque_tag_and_escape_usernames() {
        assert!(TurnKey::new(&"a".repeat(64), "token").is_none());
        let key = TurnKey::new("k1abc", "token").unwrap();
        assert!(key.issue_request(&"a".repeat(65)).is_none());
        assert!(key.issue_request("a\"b").is_none());
        let request = key.issue_request("s-1").unwrap();
        assert_eq!(request.body, r#"{"ttl":600,"customIdentifier":"s-1"}"#);
        assert!(
            key.revoke_request("a/b?")
                .url
                .ends_with("/credentials/a%2Fb%3F/revoke")
        );
    }
}
