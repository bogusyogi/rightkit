//! The owner's relay: credentials from their own signaling Worker and the stored budget ledger.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_http::{Client, ClientConfig, ProxyMode, Request, RetryPolicy, TrustRoots};
use rightkit_remote_desktop::budget::Ledger;
use rightkit_remote_desktop::ice::{Issuance, RelayPolicy};
use serde_json::json;

const WAIT: Duration = Duration::from_secs(10);
const ANSWER: usize = 16 * 1024;

/// Gets and revokes relay credentials for one session.
pub trait RelayIssuer: Send + Sync {
    /// Asks for credentials. Blocks for at most one request.
    fn credentials(&self, session: [u8; 16], relayed_bytes: u64) -> Issuance;
    /// Revokes what was issued.
    fn revoke(&self, session: [u8; 16], relayed_bytes: u64);
}

/// Signs a POST as this computer: (address, path, time in ms, body) to public key and signature.
pub type Sign = Box<dyn Fn(&str, &str, u64, &[u8]) -> Option<(String, String)> + Send + Sync>;

/// The owner's signaling Worker, asked for one phone.
pub struct WorkerIssuer {
    /// `host` or `host:port`, as the owner typed it.
    pub address: String,
    /// The phone's device key, hex.
    pub phone: String,
    /// This computer's signature.
    pub sign: Sign,
}

impl WorkerIssuer {
    fn grant(&self) -> Vec<u8> {
        json!([{ "id": self.phone, "at": now_ms(), "until": null, "allowed": true, "turn": true }])
            .to_string()
            .into_bytes()
    }

    fn post(&self, path: &str, body: &[u8]) -> Option<(u16, Vec<u8>)> {
        let at = now_ms();
        let (key, signature) = (self.sign)(&self.address, path, at, body)?;
        let name = self.address.split(':').next()?.to_owned();
        let config = ClientConfig {
            proxy: ProxyMode::Environment,
            trust: TrustRoots::Platform,
            https_only: true,
            retry: RetryPolicy::none(),
            max_response_bytes: ANSWER,
            ..ClientConfig::first_party(vec![name])
        }
        .single_deadline(WAIT);
        let request = Request::post(format!("https://{}{path}", self.address))
            .header("content-type", "application/json")
            .header("x-signal-key", key)
            .header("x-signal-at", at.to_string())
            .header("x-signal-signature", signature)
            .body(body.to_vec());
        let response = Client::new(config).send_any(&request).ok()?;
        Some((response.status, response.body))
    }

    fn body(&self, session: [u8; 16], relayed_bytes: u64, with_phone: bool) -> Vec<u8> {
        let session: String = session.iter().map(|b| format!("{b:02x}")).collect();
        let relayed = u32::try_from(relayed_bytes).unwrap_or(u32::MAX);
        let mut body = json!({ "session": session, "relayed_bytes": relayed });
        if with_phone {
            body["phone"] = json!(self.phone);
        }
        body.to_string().into_bytes()
    }
}

impl RelayIssuer for WorkerIssuer {
    fn credentials(&self, session: [u8; 16], relayed_bytes: u64) -> Issuance {
        // The Worker refuses a phone it has not been told of; the owner's grant is told first.
        if !matches!(self.post("/access", &self.grant()), Some((200, _))) {
            return Issuance::Refused;
        }
        match self.post("/turn", &self.body(session, relayed_bytes, true)) {
            Some((status, body)) => {
                Issuance::from_response(status, &String::from_utf8_lossy(&body))
            }
            // Nothing is known about what the Worker did.
            None => Issuance::Unknown,
        }
    }

    fn revoke(&self, session: [u8; 16], relayed_bytes: u64) {
        // An unanswered revoke leaves the credentials to their own expiry.
        let _ = self.post("/turn/revoke", &self.body(session, relayed_bytes, false));
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// A relay only for a session the app gave one to.
pub(crate) fn relay_policy(given: bool) -> RelayPolicy {
    RelayPolicy {
        device_grant: given,
        turn_enabled: given,
    }
}

/// The stored ledger, a new one where none was ever written, and none when it cannot be read.
pub(crate) fn load_ledger(path: &Path, now_ms: u64) -> Option<Ledger> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ledger::from_json(Some(&text)).ok(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Ledger::create(now_ms)),
        Err(_) => None,
    }
}

pub(crate) fn ledger_text(ledger: &Ledger) -> Option<String> {
    ledger.to_json().ok()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rightkit_remote_desktop::ice::{Action, Connection};

    use super::*;

    #[derive(Default)]
    struct Counting(AtomicUsize);

    impl RelayIssuer for Counting {
        fn credentials(&self, _session: [u8; 16], _relayed_bytes: u64) -> Issuance {
            self.0.fetch_add(1, Ordering::SeqCst);
            Issuance::Refused
        }

        fn revoke(&self, _session: [u8; 16], _relayed_bytes: u64) {}
    }

    fn drive(granted: bool) -> usize {
        let issuer = Counting::default();
        let mut ledger = Ledger::create(0);
        let (mut connection, _) = Connection::start(0, false);
        for now in (0..20_000).step_by(500) {
            for action in connection.tick(now, relay_policy(granted), Some(&mut ledger)) {
                if action == Action::RequestCredentials {
                    issuer.credentials([0; 16], 0);
                }
            }
        }
        issuer.0.load(Ordering::SeqCst)
    }

    #[test]
    fn a_phone_without_the_grant_never_reaches_the_issuer() {
        assert_eq!(drive(false), 0);
        assert_eq!(drive(true), 1);
    }
}
