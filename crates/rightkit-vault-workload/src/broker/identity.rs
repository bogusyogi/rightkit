//! Which connections have a live job identity, and the tokens already used.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use super::fetch::Source;
use super::lock;
use super::state::{read_optional, write_private};
use crate::oidc::{verify, KeySet, OidcError, OidcSpec, SeenTokens, Verified, MAX_KEY_SET_BYTES};

/// The shortest gap between two fetches of one issuer's keys. A made-up key id cannot make the broker ask more often.
const REFETCH_SECS: u64 = 30;
/// How long fetched keys are used before they are asked for again.
const KEYS_SECS: u64 = 60 * 60;
/// The most connections with an identity at one time.
const MAX_CONNECTIONS: usize = 256;

struct Identity {
    principal: String,
    expires_at: u64,
}

#[derive(Default)]
struct Connections {
    signed_in: BTreeMap<u64, Identity>,
    /// Connections that named an agent which needs a sign-in, and which agent. Kept until the connection closes.
    marked: BTreeMap<u64, String>,
}

impl Connections {
    fn live(&self, conn: u64, principal: &str, now: u64) -> bool {
        self.signed_in
            .get(&conn)
            .is_some_and(|i| i.principal == principal && i.expires_at > now)
    }
}

struct Held {
    keys: Option<KeySet>,
    asked_at: u64,
}

/// The job identities of one broker.
pub(crate) struct Identities {
    file: PathBuf,
    seen: Mutex<SeenTokens>,
    connections: Mutex<Connections>,
    /// Issuer keys by address.
    keys: Mutex<BTreeMap<String, Held>>,
}

impl Identities {
    /// Reads the tokens used before a restart. A list that cannot be read stops the broker: starting without it would make
    /// used tokens good again.
    pub(crate) fn load(file: PathBuf) -> Result<Identities, String> {
        let seen = match read_optional(&file)? {
            Some(text) => SeenTokens::parse(&text)
                .map_err(|_| format!("{} is not a list of used tokens", file.display()))?,
            None => SeenTokens::default(),
        };
        Ok(Identities {
            file,
            seen: Mutex::new(seen),
            connections: Mutex::new(Connections::default()),
            keys: Mutex::new(BTreeMap::new()),
        })
    }

    /// Checks `token` with the issuer's keys, asking for them again when the token names one that is not held.
    fn check(&self, spec: &OidcSpec, token: &str, now: u64) -> Result<Verified, OidcError> {
        let mut all = lock(&self.keys);
        let held = all.entry(spec.keys_url.clone()).or_insert(Held {
            keys: None,
            asked_at: 0,
        });
        let fresh = now.saturating_sub(held.asked_at) < KEYS_SECS;
        if let (Some(keys), true) = (&held.keys, fresh) {
            match verify(token, spec, keys, now) {
                Err(OidcError::UnknownKey) => {}
                answer => return answer,
            }
        }
        if now.saturating_sub(held.asked_at) < REFETCH_SECS {
            return Err(OidcError::KeySet);
        }
        held.asked_at = now;
        let source = Source::new(&spec.keys_url).ok_or(OidcError::KeySet)?;
        let text = source
            .fetch(MAX_KEY_SET_BYTES)
            .map_err(|_| OidcError::KeySet)?;
        let keys = KeySet::parse(&text)?;
        let answer = verify(token, spec, &keys, now);
        held.keys = Some(keys);
        answer
    }

    /// Takes a job's token for `principal` on this connection. Returns when the identity ends.
    pub(crate) fn sign_in(
        &self,
        conn: u64,
        principal: &str,
        spec: &OidcSpec,
        token: &str,
        now: u64,
    ) -> Result<u64, OidcError> {
        let good = self.check(spec, token, now)?;
        self.admit(conn, principal, &good, now)
    }

    /// The token is written down as used before the connection gets anything for it.
    fn admit(
        &self,
        conn: u64,
        principal: &str,
        good: &Verified,
        now: u64,
    ) -> Result<u64, OidcError> {
        {
            let mut seen = lock(&self.seen);
            seen.accept(good, now)?;
            let text = serde_json::to_string(&*seen).map_err(|_| OidcError::Full)?;
            write_private(&self.file, text.as_bytes()).map_err(|_| OidcError::Full)?;
        }
        let mut connections = lock(&self.connections);
        connections.signed_in.retain(|_, i| i.expires_at > now);
        if connections.signed_in.len() >= MAX_CONNECTIONS {
            return Err(OidcError::Full);
        }
        connections.signed_in.insert(
            conn,
            Identity {
                principal: principal.to_string(),
                expires_at: good.expires_at,
            },
        );
        Ok(good.expires_at)
    }

    /// Notes that this connection says it is `principal`, which needs a sign-in. False when there is no live one.
    pub(crate) fn mark(&self, conn: u64, principal: &str, now: u64) -> bool {
        let mut connections = lock(&self.connections);
        if !connections.live(conn, principal, now) {
            return false;
        }
        connections.marked.insert(conn, principal.to_string());
        true
    }

    /// Whether a call may go on: the connection was never marked, or its identity is still live.
    pub(crate) fn ok(&self, conn: u64, now: u64) -> bool {
        let connections = lock(&self.connections);
        match connections.marked.get(&conn) {
            Some(principal) => connections.live(conn, principal, now),
            None => true,
        }
    }

    /// The latest end of a live identity for `principal`, on any connection.
    pub(crate) fn live_until(&self, principal: &str, now: u64) -> Option<u64> {
        lock(&self.connections)
            .signed_in
            .values()
            .filter(|i| i.principal == principal && i.expires_at > now)
            .map(|i| i.expires_at)
            .max()
    }

    /// The connection closed.
    pub(crate) fn forget(&self, conn: u64) {
        let mut connections = lock(&self.connections);
        connections.signed_in.remove(&conn);
        connections.marked.remove(&conn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{hex_encode, random_id, sha256};

    type Outcome = Result<(), Box<dyn std::error::Error>>;
    const NOW: u64 = 1_800_000_000;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Result<Scratch, Box<dyn std::error::Error>> {
            let dir = std::env::temp_dir().join(random_id("rk-workload-", 8)?);
            super::super::state::ensure_private(&dir)?;
            Ok(Scratch(dir))
        }

        fn file(&self) -> PathBuf {
            self.0.join("seen-tokens.json")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _removed = std::fs::remove_dir_all(&self.0).is_ok();
        }
    }

    fn token(name: &str, seconds: u64) -> Verified {
        Verified {
            expires_at: NOW + seconds,
            digest: hex_encode(&sha256(name.as_bytes())),
        }
    }

    #[test]
    fn an_identity_belongs_to_one_connection_and_one_agent() -> Outcome {
        let scratch = Scratch::new()?;
        let ids = Identities::load(scratch.file())?;
        assert!(ids.ok(1, NOW), "an agent without a policy is not held up");
        assert!(!ids.mark(1, "a", NOW), "no hello before the sign-in");
        assert_eq!(ids.admit(1, "a", &token("one", 60), NOW), Ok(NOW + 60));
        assert!(!ids.mark(1, "b", NOW), "not for another agent");
        assert!(!ids.mark(2, "a", NOW), "not on another connection");
        assert!(ids.mark(1, "a", NOW));
        assert!(ids.ok(1, NOW + 59));
        assert!(!ids.ok(1, NOW + 60), "it ends with the token");
        assert_eq!(ids.live_until("a", NOW), Some(NOW + 60));
        assert_eq!(ids.live_until("a", NOW + 60), None);
        assert_eq!(ids.live_until("b", NOW), None);
        Ok(())
    }

    #[test]
    fn a_closed_connection_takes_its_identity_along() -> Outcome {
        let scratch = Scratch::new()?;
        let ids = Identities::load(scratch.file())?;
        ids.admit(1, "a", &token("one", 60), NOW)?;
        ids.forget(1);
        assert!(!ids.mark(1, "a", NOW));
        assert_eq!(ids.live_until("a", NOW), None);
        Ok(())
    }

    #[test]
    fn a_used_token_stays_used_after_a_restart() -> Outcome {
        let scratch = Scratch::new()?;
        let ids = Identities::load(scratch.file())?;
        ids.admit(1, "a", &token("one", 60), NOW)?;
        drop(ids);
        let ids = Identities::load(scratch.file())?;
        assert_eq!(
            ids.admit(2, "a", &token("one", 60), NOW + 1),
            Err(OidcError::Replayed)
        );
        assert!(!ids.mark(2, "a", NOW + 1));
        std::fs::write(scratch.file(), b"damaged")?;
        assert!(Identities::load(scratch.file()).is_err());
        Ok(())
    }

    #[test]
    fn a_token_that_cannot_be_written_down_gives_nothing() -> Outcome {
        let scratch = Scratch::new()?;
        let ids = Identities::load(scratch.0.join("missing").join("seen-tokens.json"))?;
        std::fs::write(scratch.0.join("missing"), b"a file, not a directory")?;
        assert!(ids.admit(1, "a", &token("one", 60), NOW).is_err());
        assert!(!ids.mark(1, "a", NOW));
        Ok(())
    }
}
