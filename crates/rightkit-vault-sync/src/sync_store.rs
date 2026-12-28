//! This device's sign-in for the record store of `rightkit-sync`: a [`DeviceTokens`] is the `TokenSource` of its
//! `HttpBackend`, so an app that syncs plain zones signs in with its device key and keeps no token.
//!
//! The first device of a single-owner server calls [`DeviceTokens::claim`] once. A later device is enrolled by one that
//! is already in the roster (`SyncClient::begin_pairing`, `draft_enrollment`, `finish_enrollment`).

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use core::time::Duration;
use std::sync::{Mutex, PoisonError};
use std::time::{Instant, SystemTime};

use rightkit_http::Client;
use rightkit_sync::{SyncError, SyncResult};
use zeroize::Zeroizing;

use crate::http::DeviceSession;
use crate::identity::DeviceKeys;
use crate::transport::{RefusalCode, TransportError};

/// After a refusal the server is not asked again for this long.
const REFUSED: Duration = Duration::from_secs(60);
/// After no usable answer. One pass asks once for each zone, and each would wait for the same dead server.
const UNREACHED: Duration = Duration::from_secs(10);

/// What the last sign-in gave, and until when it stands.
struct Kept {
    outcome: Outcome,
    since: Instant,
    /// A computer that sleeps may stop its monotonic clock, and the server does not wait for it.
    wall: SystemTime,
    life: Duration,
}

enum Outcome {
    Token(Zeroizing<String>),
    Refused,
    Unreached(Option<u64>),
}

impl Kept {
    fn stands(&self) -> bool {
        self.since.elapsed() < self.life && self.wall.elapsed().is_ok_and(|age| age < self.life)
    }
}

/// Short-lived sync tokens for one device of one account.
pub struct DeviceTokens {
    session: DeviceSession,
    kept: Mutex<Option<Kept>>,
    signed_out: AtomicBool,
    generation: AtomicU64,
}

impl DeviceTokens {
    /// Over HTTPS, to `host` only.
    pub fn first_party(
        host: &str,
        account: &str,
        keys: DeviceKeys,
    ) -> Result<DeviceTokens, TransportError> {
        let session = DeviceSession::first_party(host, account, keys, Box::new(|| None))?;
        Ok(DeviceTokens::over(session))
    }

    /// With the caller's client. `base_url` and `audience` are as in `HttpSyncServer::with_device_session`.
    pub fn with_client(
        client: Client,
        base_url: &str,
        audience: &str,
        account: &str,
        keys: DeviceKeys,
    ) -> Result<DeviceTokens, TransportError> {
        let session = DeviceSession::with_client(
            client,
            base_url,
            audience,
            account,
            keys,
            Box::new(|| None),
        )?;
        Ok(DeviceTokens::over(session))
    }

    fn over(session: DeviceSession) -> DeviceTokens {
        DeviceTokens {
            session,
            kept: Mutex::new(None),
            signed_out: AtomicBool::new(false),
            generation: AtomicU64::new(0),
        }
    }

    /// Makes this device the first one of a single-owner server. `claim_secret` is the server's enrolment secret; it is
    /// sent once and not kept. A repeat by the device that already holds the claim succeeds, so a lost answer is no harm.
    pub fn claim(&self, app: &str, claim_secret: &str) -> Result<(), TransportError> {
        let claimed = self.session.claim(app, claim_secret);
        *self.lock() = None;
        match claimed {
            Err(refused @ TransportError::Refused { .. }) => {
                self.session.sign_in().map(|_| ()).map_err(|_| refused)
            }
            other => other,
        }
    }

    /// Ends the session for good: no token is given again and a pass that is running stops.
    pub fn sign_out(&self) {
        self.signed_out.store(true, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
        *self.lock() = None;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Kept>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(&self) -> Kept {
        let (since, wall) = (Instant::now(), SystemTime::now());
        let (outcome, life) = match self.session.sign_in() {
            Ok((token, life)) => (Outcome::Token(token), life),
            Err(TransportError::Refused {
                code: RefusalCode::Auth(_),
                ..
            }) => (Outcome::Refused, REFUSED),
            Err(TransportError::Unavailable { retry_after_ms }) => {
                (Outcome::Unreached(retry_after_ms), UNREACHED)
            }
            Err(_) => (Outcome::Unreached(None), UNREACHED),
        };
        Kept {
            outcome,
            since,
            wall,
            life,
        }
    }
}

impl rightkit_sync::http::TokenSource for DeviceTokens {
    /// `Ok(None)`: signed out, or the server refuses this device. A server that gives no usable answer is an error, never
    /// a sign-out.
    fn bearer(&self) -> SyncResult<Option<String>> {
        let mut kept = self.lock();
        if self.signed_out.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let now = match kept.take() {
            Some(last) if last.stands() => last,
            _ => self.ask(),
        };
        if self.signed_out.load(Ordering::SeqCst) {
            return Ok(None);
        }
        match &kept.insert(now).outcome {
            Outcome::Token(token) => Ok(Some(token.to_string())),
            Outcome::Refused => Ok(None),
            Outcome::Unreached(Some(ms)) => Err(SyncError::RetryAfter {
                secs: Duration::from_millis(*ms).as_secs_f64(),
                detail: "the sync server asked to wait".into(),
            }),
            Outcome::Unreached(None) => Err(SyncError::Transient(
                "the sync server did not answer the sign-in".into(),
            )),
        }
    }

    fn account_scope(&self) -> Option<String> {
        Some(self.session.account().to_string())
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
}
