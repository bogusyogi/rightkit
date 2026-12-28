//! End-to-end sealed signaling for remote desktop: SDP offers and answers, trickle ICE
//! candidates and lifecycle notices, carried by a service that must not be able to read, alter,
//! redirect or repeat them.
//!
//! The envelope is [`crate::seal`] under the pairing keys of the two devices (`keys.rs`); no key
//! is derived from a signing identity. The seal authenticates both device ids, the envelope
//! sequence and, through the record id, the worker audience and session id. Scope, expiry,
//! negotiation generation, DTLS certificate fingerprint and the content are inside the sealed
//! body, and [`SignalSession::open`] checks each against what this side holds.
//!
//! The replay window lives in [`SignalSession`]: keep one per session and never rebuild it for a
//! session id that was already used.

use serde::{Deserialize, Serialize};

use crate::seal::{self, PairKeys};

const DOMAIN: &[u8] = b"rightkit-mesh/signal/v1";

/// The longest SDP accepted.
pub const MAX_SDP: usize = 16 * 1024;
/// The longest ICE candidate line or media id accepted.
pub const MAX_CANDIDATE: usize = 1024;
/// The longest worker audience accepted.
pub const MAX_AUDIENCE: usize = 255;
/// The largest sealed envelope [`SignalSession::open`] reads.
pub const MAX_SEALED: usize = 64 * 1024 + 45;
/// How long a sealed envelope stays valid.
pub const SIGNAL_TTL_MS: u64 = 60_000;
/// How far the two devices' clocks may differ.
pub const SIGNAL_SKEW_MS: u64 = 60_000;

/// SHA-256 of a DTLS certificate.
pub type Fingerprint = [u8; 32];

/// What the desktop owner granted for this session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    View,
    Control,
}

/// A change in the life of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Notice {
    Ready,
    Refused,
    Ended,
    Revoked,
}

/// One signaling message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    Offer {
        sdp: String,
    },
    Answer {
        sdp: String,
    },
    Candidate {
        candidate: String,
        mid: Option<String>,
        line: Option<u16>,
    },
    Notice(Notice),
}

/// Why an envelope was not made or not accepted.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SignalError {
    #[error("not sealed by this peer for this device, audience and session, or altered")]
    NotAuthentic,
    #[error("signal expired")]
    Expired,
    #[error("signal already received or too old")]
    Replayed,
    #[error("signal is from an older negotiation")]
    StaleGeneration,
    #[error("signal scope is not the granted scope")]
    Scope,
    #[error("DTLS fingerprint is missing or does not match")]
    Fingerprint,
    #[error("signal is too large")]
    TooLarge,
    #[error("malformed signal")]
    Malformed,
}

#[derive(Serialize, Deserialize)]
struct Body {
    scope: Scope,
    expires_at_ms: u64,
    generation: u32,
    fingerprint: Option<Fingerprint>,
    signal: Signal,
}

/// A received signal that passed every check.
#[derive(Debug, PartialEq, Eq)]
pub struct Opened {
    pub signal: Signal,
    pub generation: u32,
    pub fingerprint: Option<Fingerprint>,
}

/// One device's side of one signaling session.
#[derive(Debug)]
pub struct SignalSession {
    local: [u8; 32],
    peer: [u8; 32],
    record: [u8; 16],
    scope: Scope,
    sent: u64,
    highest: u64,
    seen: u64,
    generation: u32,
    peer_fingerprint: Option<Fingerprint>,
}

fn record_id(audience: &str, session: &[u8; 16]) -> [u8; 16] {
    let material = [DOMAIN, session.as_slice(), audience.as_bytes()].concat();
    let digest = ring::digest::digest(&ring::digest::SHA256, &material);
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest.as_ref()[..16]);
    out
}

fn parse_fingerprint(text: &str) -> Option<Fingerprint> {
    let mut out = [0u8; 32];
    let mut parts = text.split(':');
    for byte in &mut out {
        let part = parts.next().filter(|p| p.len() == 2)?;
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// Every `a=fingerprint` line of `sdp` must name `bound`, and there must be at least one.
fn sdp_matches(sdp: &str, bound: &Fingerprint) -> bool {
    let mut lines = sdp
        .lines()
        .filter_map(|line| line.trim().strip_prefix("a=fingerprint:"))
        .peekable();
    lines.peek().is_some()
        && lines.all(|line| {
            line.split_once(' ').is_some_and(|(hash, value)| {
                hash.eq_ignore_ascii_case("sha-256")
                    && parse_fingerprint(value.trim()).as_ref() == Some(bound)
            })
        })
}

fn check(signal: &Signal, fingerprint: Option<&Fingerprint>) -> Result<(), SignalError> {
    match signal {
        Signal::Offer { sdp } | Signal::Answer { sdp } => {
            if sdp.len() > MAX_SDP {
                return Err(SignalError::TooLarge);
            }
            if !fingerprint.is_some_and(|bound| sdp_matches(sdp, bound)) {
                return Err(SignalError::Fingerprint);
            }
        }
        Signal::Candidate { candidate, mid, .. } => {
            let mid = mid.as_ref().map_or(0, String::len);
            if candidate.len() > MAX_CANDIDATE || mid > MAX_CANDIDATE {
                return Err(SignalError::TooLarge);
            }
            if fingerprint.is_none() {
                return Err(SignalError::Fingerprint);
            }
        }
        Signal::Notice(_) => {}
    }
    Ok(())
}

impl SignalSession {
    /// `local` and `peer` are the paired devices' keys, `audience` names the signaling route
    /// (the owner's worker, or the direct link), `session` is new for every session and `scope`
    /// is what the owner granted. `None` for an empty or oversized audience.
    pub fn new(
        local: [u8; 32],
        peer: [u8; 32],
        audience: &str,
        session: [u8; 16],
        scope: Scope,
    ) -> Option<SignalSession> {
        if audience.is_empty() || audience.len() > MAX_AUDIENCE || local == peer {
            return None;
        }
        Some(SignalSession {
            local,
            peer,
            record: record_id(audience, &session),
            scope,
            sent: 0,
            highest: 0,
            seen: 0,
            generation: 0,
            peer_fingerprint: None,
        })
    }

    /// Seal `signal` for the peer. `keys` are the newest pairing keys held for it and
    /// `fingerprint` is this device's own DTLS certificate.
    pub fn seal(
        &mut self,
        keys: &PairKeys,
        generation: u32,
        fingerprint: Option<Fingerprint>,
        signal: Signal,
        now_ms: u64,
    ) -> Result<Vec<u8>, SignalError> {
        if keys.peer != self.peer {
            return Err(SignalError::NotAuthentic);
        }
        if generation < self.generation {
            return Err(SignalError::StaleGeneration);
        }
        check(&signal, fingerprint.as_ref())?;
        let body = Body {
            scope: self.scope,
            expires_at_ms: now_ms.saturating_add(SIGNAL_TTL_MS),
            generation,
            fingerprint,
            signal,
        };
        let plain = serde_json::to_vec(&body).map_err(|_| SignalError::Malformed)?;
        let seq = self.sent + 1;
        let sealed = seal::seal(keys, &self.local, &self.record, seq, &plain)
            .map_err(|_| SignalError::NotAuthentic)?;
        self.sent = seq;
        self.generation = generation;
        Ok(sealed)
    }

    /// Open what the peer sealed. `candidates` are the pairing keys held for it. A refused
    /// envelope changes nothing.
    pub fn open(
        &mut self,
        candidates: &[PairKeys],
        sealed: &[u8],
        now_ms: u64,
    ) -> Result<Opened, SignalError> {
        if sealed.len() > MAX_SEALED {
            return Err(SignalError::TooLarge);
        }
        let (seq, plain) = seal::open(candidates, &self.peer, &self.local, &self.record, sealed)
            .map_err(|_| SignalError::NotAuthentic)?;
        let age = self.highest.saturating_sub(seq);
        if seq == 0 || age >= 64 || (seq <= self.highest && self.seen & (1 << age) != 0) {
            return Err(SignalError::Replayed);
        }
        let body: Body = serde_json::from_slice(&plain).map_err(|_| SignalError::Malformed)?;
        let latest = now_ms.saturating_add(SIGNAL_TTL_MS + SIGNAL_SKEW_MS);
        if body.expires_at_ms <= now_ms || body.expires_at_ms > latest {
            return Err(SignalError::Expired);
        }
        if body.scope != self.scope {
            return Err(SignalError::Scope);
        }
        if body.generation < self.generation {
            return Err(SignalError::StaleGeneration);
        }
        check(&body.signal, body.fingerprint.as_ref())?;
        if let (Some(pinned), Some(given)) = (self.peer_fingerprint, body.fingerprint)
            && pinned != given
        {
            return Err(SignalError::Fingerprint);
        }

        if seq > self.highest {
            let step = seq - self.highest;
            self.seen = if step >= 64 { 0 } else { self.seen << step };
            self.highest = seq;
            self.seen |= 1;
        } else {
            self.seen |= 1 << age;
        }
        self.generation = body.generation;
        self.peer_fingerprint = self.peer_fingerprint.or(body.fingerprint);
        Ok(Opened {
            signal: body.signal,
            generation: body.generation,
            fingerprint: body.fingerprint,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: [u8; 32] = [1; 32];
    const PHONE: [u8; 32] = [2; 32];
    const OTHER: [u8; 32] = [3; 32];
    const CERT: Fingerprint = [0xab; 32];
    const NOW: u64 = 1_000_000;

    fn keys(peer: [u8; 32], send: u8, recv: u8) -> PairKeys {
        PairKeys {
            peer,
            epoch: 1,
            send: [send; 32],
            recv: [recv; 32],
        }
    }

    fn side(local: [u8; 32], peer: [u8; 32], audience: &str, scope: Scope) -> SignalSession {
        SignalSession::new(local, peer, audience, [9; 16], scope).unwrap()
    }

    fn offer(cert: Fingerprint) -> Signal {
        let hex: Vec<String> = cert.iter().map(|b| format!("{b:02X}")).collect();
        Signal::Offer {
            sdp: format!("v=0\r\na=fingerprint:sha-256 {}\r\n", hex.join(":")),
        }
    }

    fn sealed(from: &mut SignalSession, generation: u32, cert: Fingerprint) -> Vec<u8> {
        from.seal(&keys(HOST, 4, 5), generation, Some(cert), offer(cert), NOW)
            .unwrap()
    }

    #[test]
    fn an_offer_opens_once_and_only_for_its_binding() {
        let mut phone = side(PHONE, HOST, "worker-a", Scope::View);
        let wire = sealed(&mut phone, 1, CERT);
        let held = [keys(PHONE, 5, 4)];

        let refused = |mut host: SignalSession, held: &[PairKeys], now| {
            host.open(held, &wire, now).unwrap_err()
        };
        let good = || side(HOST, PHONE, "worker-a", Scope::View);
        assert_eq!(
            refused(side(HOST, PHONE, "worker-b", Scope::View), &held, NOW),
            SignalError::NotAuthentic
        );
        assert_eq!(
            refused(
                side(HOST, OTHER, "worker-a", Scope::View),
                &[keys(OTHER, 5, 4)],
                NOW
            ),
            SignalError::NotAuthentic
        );
        assert_eq!(
            refused(side(HOST, PHONE, "worker-a", Scope::Control), &held, NOW),
            SignalError::Scope
        );
        assert_eq!(
            refused(good(), &held, NOW + SIGNAL_TTL_MS),
            SignalError::Expired
        );
        let mut altered = wire.clone();
        *altered.last_mut().unwrap() ^= 1;
        assert_eq!(
            good().open(&held, &altered, NOW),
            Err(SignalError::NotAuthentic)
        );

        let mut host = good();
        let opened = host.open(&held, &wire, NOW).unwrap();
        assert_eq!(opened.signal, offer(CERT));
        assert_eq!(opened.fingerprint, Some(CERT));
        assert_eq!(host.open(&held, &wire, NOW), Err(SignalError::Replayed));
    }

    #[test]
    fn a_changed_certificate_is_refused() {
        let mut phone = side(PHONE, HOST, "worker-a", Scope::View);
        let mut host = side(HOST, PHONE, "worker-a", Scope::View);
        let held = [keys(PHONE, 5, 4)];
        assert_eq!(
            phone.seal(&keys(HOST, 4, 5), 1, Some(CERT), offer([7; 32]), NOW),
            Err(SignalError::Fingerprint)
        );
        let first = sealed(&mut phone, 1, CERT);
        let swapped = sealed(&mut phone, 2, [7; 32]);
        host.open(&held, &first, NOW).unwrap();
        assert_eq!(
            host.open(&held, &swapped, NOW),
            Err(SignalError::Fingerprint)
        );
    }

    #[test]
    fn out_of_order_is_accepted_and_an_old_generation_is_not() {
        let mut phone = side(PHONE, HOST, "worker-a", Scope::View);
        let mut host = side(HOST, PHONE, "worker-a", Scope::View);
        let held = [keys(PHONE, 5, 4)];
        let first = sealed(&mut phone, 1, CERT);
        let second = sealed(&mut phone, 1, CERT);
        let old = sealed(&mut phone, 1, CERT);
        let restart = sealed(&mut phone, 2, CERT);
        host.open(&held, &second, NOW).unwrap();
        host.open(&held, &first, NOW).unwrap();
        assert_eq!(host.open(&held, &second, NOW), Err(SignalError::Replayed));
        host.open(&held, &restart, NOW).unwrap();
        assert_eq!(
            host.open(&held, &old, NOW),
            Err(SignalError::StaleGeneration)
        );
    }
}
