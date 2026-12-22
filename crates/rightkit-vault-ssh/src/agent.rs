//! The ssh-agent protocol (draft-miller-ssh-agent), server side, sign only.
//!
//! `serve` reads framed requests from one connection and answers them until the stream ends. It owns no key, no
//! listener and no thread. Every request type except identity listing, signing and `session-bind@openssh.com`
//! is answered `FAILURE` and changes nothing; the connection's only mutable state is its list of verified
//! session bindings.

use std::fmt;
use std::io::{self, Read, Write};

use crate::keys::{fingerprint, parse_public_blob, verify_signature};
use crate::policy::{PeerInfo, Refusal, RequestKind, SignContext, UserAuthClaim};
use crate::signer::SshSigner;
use crate::sshsig::parse_signed_data;
use crate::wire::{Out, Reader};

const FAILURE: u8 = 5;
const SUCCESS: u8 = 6;
const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;
const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;
/// 17 add, 18 remove, 19 remove all, 20/21 smartcard, 22 lock, 23 unlock, 25/26 constrained add.
const MUTATING: &[u8] = &[17, 18, 19, 20, 21, 22, 23, 25, 26];
const EXTENSION: u8 = 27;
const SESSION_BIND: &[u8] = b"session-bind@openssh.com";
const USERAUTH_REQUEST: u8 = 50;
const MAX_SESSION_ID: usize = 128;
const MAX_DISPLAY: usize = 128;

/// Bounds on one connection. The defaults are small on purpose: nothing this agent handles is large.
#[derive(Debug, Clone)]
pub struct Limits {
    /// The largest frame body accepted. A larger declared length is answered `FAILURE` and ends the connection
    /// without reading the body.
    pub max_message: usize,
    /// The largest data accepted for signing.
    pub max_sign_data: usize,
    /// Session bindings kept per connection.
    pub max_binds: usize,
    /// Identities listed, before the frame limit.
    pub max_identities: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_message: 64 * 1024,
            max_sign_data: 32 * 1024,
            max_binds: 16,
            max_identities: 256,
        }
    }
}

/// Why `serve` stopped. The host must close the connection on any of them. None carries request data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServeError {
    Io(io::ErrorKind),
    /// A frame declared more than `Limits::max_message` bytes. `FAILURE` was sent; the body was not read.
    Oversize {
        declared: u32,
    },
    /// A zero-length frame.
    Empty,
    /// The stream ended inside a frame.
    Truncated,
    ResponseTooLarge,
}

impl fmt::Display for ServeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServeError::Io(kind) => write!(f, "stream error: {kind}"),
            ServeError::Oversize { declared } => {
                write!(f, "frame of {declared} bytes is over the limit")
            }
            ServeError::Empty => f.write_str("empty frame"),
            ServeError::Truncated => f.write_str("stream ended inside a frame"),
            ServeError::ResponseTooLarge => f.write_str("response does not fit a frame"),
        }
    }
}

impl std::error::Error for ServeError {}

/// What one connection did, returned when its stream ends cleanly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServeStats {
    pub requests: u32,
    pub identity_requests: u32,
    pub signs_ok: u32,
    pub signs_refused: u32,
    pub binds_ok: u32,
    pub binds_refused: u32,
    /// Add, remove, lock, unlock and smartcard requests, all refused.
    pub mutations_refused: u32,
    /// Unknown message types and other extensions, all refused.
    pub others_refused: u32,
}

struct Bind {
    session_id: Vec<u8>,
    hostkey_blob: Vec<u8>,
    fingerprint: String,
    forwarding: bool,
}

/// Serve one connection until the peer closes it. `peer` is what the host's listener learned from the OS; it goes
/// into every `SignContext`. Blocking reads: the host sets a read timeout on the stream.
pub fn serve<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    signer: &dyn SshSigner,
    peer: &PeerInfo,
    limits: &Limits,
) -> Result<ServeStats, ServeError> {
    let mut stats = ServeStats::default();
    let mut binds: Vec<Bind> = Vec::new();
    loop {
        let body = match read_frame(reader, limits.max_message) {
            Ok(Some(body)) => body,
            Ok(None) => return Ok(stats),
            Err(error) => {
                if matches!(error, ServeError::Oversize { .. } | ServeError::Empty) {
                    let _ = write_frame(writer, &[FAILURE]);
                }
                return Err(error);
            }
        };
        stats.requests = stats.requests.saturating_add(1);
        let reply = handle(&body, signer, peer, limits, &mut binds, &mut stats);
        write_frame(writer, &reply)?;
    }
}

fn handle(
    body: &[u8],
    signer: &dyn SshSigner,
    peer: &PeerInfo,
    limits: &Limits,
    binds: &mut Vec<Bind>,
    stats: &mut ServeStats,
) -> Vec<u8> {
    let Some((&kind, rest)) = body.split_first() else {
        stats.others_refused = stats.others_refused.saturating_add(1);
        return vec![FAILURE];
    };
    match kind {
        REQUEST_IDENTITIES if rest.is_empty() => {
            stats.identity_requests = stats.identity_requests.saturating_add(1);
            identities_reply(signer, limits)
        }
        SIGN_REQUEST => match try_sign(rest, signer, peer, limits, binds) {
            Ok(reply) => {
                stats.signs_ok = stats.signs_ok.saturating_add(1);
                reply
            }
            Err(_) => {
                stats.signs_refused = stats.signs_refused.saturating_add(1);
                vec![FAILURE]
            }
        },
        EXTENSION => {
            if try_bind(rest, limits, binds).is_some() {
                stats.binds_ok = stats.binds_ok.saturating_add(1);
                vec![SUCCESS]
            } else {
                stats.binds_refused = stats.binds_refused.saturating_add(1);
                vec![FAILURE]
            }
        }
        k if MUTATING.contains(&k) => {
            stats.mutations_refused = stats.mutations_refused.saturating_add(1);
            vec![FAILURE]
        }
        _ => {
            stats.others_refused = stats.others_refused.saturating_add(1);
            vec![FAILURE]
        }
    }
}

/// Printable ASCII only, bounded. Used for every string that came from outside and goes to a screen or a list.
fn display(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .take(MAX_DISPLAY)
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c
            } else {
                '?'
            }
        })
        .collect()
}

fn identities_reply(signer: &dyn SshSigner, limits: &Limits) -> Vec<u8> {
    let mut entries: Vec<Vec<u8>> = Vec::new();
    // Frame body so far: the type byte and the count.
    let mut size: usize = 5;
    for id in signer.identities().into_iter().take(limits.max_identities) {
        // Only keys this crate can sign are listed: a client must not be offered a key it cannot use here.
        if parse_public_blob(&id.public_blob).is_none() {
            continue;
        }
        let mut entry = Out::new();
        entry.string(&id.public_blob);
        entry.string(display(id.comment.as_bytes()).as_bytes());
        let Some(entry) = entry.finish() else {
            continue;
        };
        let Some(next) = size.checked_add(entry.len()) else {
            break;
        };
        if next > limits.max_message {
            break;
        }
        size = next;
        entries.push(entry);
    }
    let mut out = Out::new();
    out.u8(IDENTITIES_ANSWER);
    out.u32(u32::try_from(entries.len()).unwrap_or(0));
    let mut bytes = match out.finish() {
        Some(b) => b,
        None => return vec![FAILURE],
    };
    // A count that did not fit would have been written as zero above; entries is bounded by max_identities, so
    // this guard only trips on a nonsensical Limits.
    if u32::try_from(entries.len()).is_err() {
        return vec![FAILURE];
    }
    for entry in entries {
        bytes.extend_from_slice(&entry);
    }
    bytes
}

/// A parsed `SSH_MSG_USERAUTH_REQUEST` signature payload (RFC 4252 section 7, and the host-bound variant from
/// OpenSSH's PROTOCOL). Everything in it is the client's claim.
struct UserAuth<'a> {
    session_id: &'a [u8],
    user: &'a [u8],
    service: &'a [u8],
    method: &'a [u8],
    algorithm: &'a [u8],
    pubkey: &'a [u8],
    hostbound_hostkey: Option<&'a [u8]>,
}

fn parse_userauth(data: &[u8]) -> Option<UserAuth<'_>> {
    let mut r = Reader::new(data);
    let session_id = r.string()?;
    if session_id.is_empty() || session_id.len() > MAX_SESSION_ID {
        return None;
    }
    if r.u8()? != USERAUTH_REQUEST {
        return None;
    }
    let user = r.string()?;
    let service = r.string()?;
    let method = r.string()?;
    let hostbound = match method {
        b"publickey" => false,
        b"publickey-hostbound-v00@openssh.com" => true,
        _ => return None,
    };
    if !r.boolean()? {
        return None;
    }
    let algorithm = r.string()?;
    let pubkey = r.string()?;
    let hostbound_hostkey = if hostbound { Some(r.string()?) } else { None };
    if !r.is_empty() {
        return None;
    }
    Some(UserAuth {
        session_id,
        user,
        service,
        method,
        algorithm,
        pubkey,
        hostbound_hostkey,
    })
}

/// Classify the data to sign. An SSHSIG preamble is recognised first (its magic cannot start a user-authentication
/// request), then a user-authentication request; anything else is `Unknown`.
fn classify(data: &[u8]) -> RequestKind {
    if let Some(request) = parse_signed_data(data) {
        return RequestKind::SshSig {
            namespace: request.namespace,
        };
    }
    if parse_userauth(data).is_some() {
        return RequestKind::SessionAuth;
    }
    RequestKind::Unknown
}

fn build_context(
    key_blob: &[u8],
    data: &[u8],
    binds: &[Bind],
    peer: &PeerInfo,
) -> Result<SignContext, Refusal> {
    let kind = classify(data);
    let mut ctx = SignContext {
        host_key_fingerprint: None,
        session_id: None,
        forwarded: binds.iter().any(|b| b.forwarding),
        client: peer.clone(),
        claimed: None,
        kind,
    };
    // Only a user-authentication request names a session. An SSHSIG or unclassified request carries no host, so
    // it stays unbound: policy decides what an unbound request may do for each key.
    let auth = match parse_userauth(data) {
        Some(auth) if matches!(ctx.kind, RequestKind::SessionAuth) => auth,
        _ => return Ok(ctx),
    };
    if auth.pubkey != key_blob {
        return Err(Refusal::KeyMismatch);
    }
    ctx.claimed = Some(UserAuthClaim {
        username: display(auth.user),
        service: display(auth.service),
        method: display(auth.method),
        public_key_algorithm: display(auth.algorithm),
    });
    match binds.iter().find(|b| b.session_id == auth.session_id) {
        Some(bind) => {
            if let Some(hostkey) = auth.hostbound_hostkey {
                if hostkey != bind.hostkey_blob {
                    return Err(Refusal::SessionMismatch);
                }
            }
            ctx.session_id = Some(bind.session_id.clone());
            ctx.host_key_fingerprint = Some(bind.fingerprint.clone());
        }
        None => {
            // A client that bound sessions on this connection and then asks for a signature over another one is
            // replaying across sessions. A client that never bound is merely old; policy handles that.
            if !binds.is_empty() {
                return Err(Refusal::SessionMismatch);
            }
        }
    }
    Ok(ctx)
}

fn try_sign(
    rest: &[u8],
    signer: &dyn SshSigner,
    peer: &PeerInfo,
    limits: &Limits,
    binds: &[Bind],
) -> Result<Vec<u8>, Refusal> {
    let mut r = Reader::new(rest);
    let (Some(blob), Some(data), Some(flags)) = (r.string(), r.string(), r.u32()) else {
        return Err(Refusal::Malformed);
    };
    if !r.is_empty() || data.len() > limits.max_sign_data {
        return Err(Refusal::Malformed);
    }
    // RSA hash selection flags (2, 4) and every other flag: this agent signs flag-free ed25519 and P-256 only.
    if flags != 0 {
        return Err(Refusal::UnsupportedFlags);
    }
    let public = parse_public_blob(blob).ok_or(Refusal::UnsupportedAlgorithm)?;
    let identity = signer
        .identities()
        .into_iter()
        .find(|i| i.public_blob == blob)
        .ok_or(Refusal::UnknownKey)?;
    let ctx = build_context(blob, data, binds, peer)?;
    let signature = signer.sign(&identity.key_id, data, flags, &ctx)?;
    // Nothing leaves that does not verify under the key that was asked for.
    let wire = signature.to_wire().ok_or(Refusal::Internal)?;
    if signature.format != public.algorithm.name() || !verify_signature(blob, data, &wire) {
        return Err(Refusal::Internal);
    }
    let mut out = Out::new();
    out.u8(SIGN_RESPONSE);
    out.string(&wire);
    out.finish().ok_or(Refusal::Internal)
}

/// `session-bind@openssh.com`: `string hostkey, string session identifier, string signature, bool forwarding`.
/// The signature is the host's own over the session identifier, so a client cannot invent a host.
fn try_bind(rest: &[u8], limits: &Limits, binds: &mut Vec<Bind>) -> Option<()> {
    let mut r = Reader::new(rest);
    if r.string()? != SESSION_BIND {
        return None;
    }
    let hostkey = r.string()?;
    let session_id = r.string()?;
    let signature = r.string()?;
    let forwarding = r.boolean()?;
    if !r.is_empty() || session_id.is_empty() || session_id.len() > MAX_SESSION_ID {
        return None;
    }
    if !verify_signature(hostkey, session_id, signature) {
        return None;
    }
    if let Some(existing) = binds.iter().find(|b| b.session_id == session_id) {
        // The same binding again is harmless. The same session under another host or another forwarding flag is
        // a contradiction, and the first binding stands.
        return (existing.hostkey_blob == hostkey && existing.forwarding == forwarding)
            .then_some(());
    }
    if binds.len() >= limits.max_binds {
        return None;
    }
    binds.push(Bind {
        session_id: session_id.to_vec(),
        hostkey_blob: hostkey.to_vec(),
        fingerprint: fingerprint(hostkey),
        forwarding,
    });
    Some(())
}

/// Read bytes until `buf` is full or the stream ends; answers how many arrived.
fn read_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<usize, ServeError> {
    let mut filled = 0usize;
    while filled < buf.len() {
        let Some(rest) = buf.get_mut(filled..) else {
            break;
        };
        match reader.read(rest) {
            Ok(0) => break,
            Ok(n) => filled = filled.saturating_add(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(ServeError::Io(e.kind())),
        }
    }
    Ok(filled)
}

/// One frame body, `None` at a clean end of stream between frames.
fn read_frame<R: Read>(reader: &mut R, max: usize) -> Result<Option<Vec<u8>>, ServeError> {
    let mut head = [0u8; 4];
    match read_up_to(reader, &mut head)? {
        0 => return Ok(None),
        4 => {}
        _ => return Err(ServeError::Truncated),
    }
    let declared = u32::from_be_bytes(head);
    let len = usize::try_from(declared).map_err(|_| ServeError::Oversize { declared })?;
    if len == 0 {
        return Err(ServeError::Empty);
    }
    if len > max {
        return Err(ServeError::Oversize { declared });
    }
    let mut body = vec![0u8; len];
    if read_up_to(reader, &mut body)? != len {
        return Err(ServeError::Truncated);
    }
    Ok(Some(body))
}

fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> Result<(), ServeError> {
    let len = u32::try_from(payload.len()).map_err(|_| ServeError::ResponseTooLarge)?;
    writer
        .write_all(&len.to_be_bytes())
        .and_then(|()| writer.write_all(payload))
        .and_then(|()| writer.flush())
        .map_err(|e| ServeError::Io(e.kind()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{generate_ed25519, sign_with, verify_signature, Signature};
    use crate::signer::Identity;
    use crate::sshsig::{signed_data, HashAlgorithm};
    use std::error::Error;
    use std::sync::Mutex;
    use zeroize::Zeroizing;

    /// A user-authentication request for `session_id`, as a client sends it to be signed.
    fn userauth(session_id: &[u8], pubkey: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
        let mut out = Out::new();
        out.string(session_id);
        out.u8(USERAUTH_REQUEST);
        out.string(b"git");
        out.string(b"ssh-connection");
        out.string(b"publickey");
        out.u8(1);
        out.string(b"ssh-ed25519");
        out.string(pubkey);
        Ok(out.finish().ok_or("encode")?)
    }

    #[test]
    fn classify_recognises_each_class() -> Result<(), Box<dyn Error>> {
        let digest = HashAlgorithm::Sha512.digest(b"commit");
        let sshsig = signed_data(b"git", HashAlgorithm::Sha512, &digest).ok_or("encode")?;
        assert_eq!(
            classify(&sshsig),
            RequestKind::SshSig {
                namespace: "git".to_string()
            }
        );
        let mut trailing = sshsig.clone();
        trailing.push(0);
        assert_eq!(classify(&trailing), RequestKind::Unknown);
        assert_eq!(
            classify(&userauth(b"session", &[3u8; 8])?),
            RequestKind::SessionAuth
        );
        assert_eq!(classify(b"not a request"), RequestKind::Unknown);
        assert_eq!(classify(b""), RequestKind::Unknown);
        Ok(())
    }

    #[test]
    fn sshsig_context_is_unbound_and_carries_its_namespace() -> Result<(), Box<dyn Error>> {
        let digest = HashAlgorithm::Sha256.digest(b"file");
        let sshsig = signed_data(b"file", HashAlgorithm::Sha256, &digest).ok_or("encode")?;
        let ctx = build_context(&[1u8; 8], &sshsig, &[], &PeerInfo::default())?;
        assert!(ctx.session_id.is_none());
        assert!(ctx.host_key_fingerprint.is_none());
        assert!(ctx.claimed.is_none());
        assert_eq!(
            ctx.kind,
            RequestKind::SshSig {
                namespace: "file".to_string()
            }
        );
        Ok(())
    }

    #[test]
    fn userauth_naming_another_key_is_refused() -> Result<(), Box<dyn Error>> {
        let data = userauth(b"session", &[3u8; 8])?;
        assert_eq!(
            build_context(&[4u8; 8], &data, &[], &PeerInfo::default()).err(),
            Some(Refusal::KeyMismatch)
        );
        Ok(())
    }

    /// A signer that lists one key, records the class of each sign request, and signs it.
    struct Probe {
        blob: Vec<u8>,
        secret: Zeroizing<[u8; 32]>,
        seen: Mutex<Vec<RequestKind>>,
    }

    impl SshSigner for Probe {
        fn identities(&self) -> Vec<Identity> {
            vec![Identity {
                key_id: "k1".to_string(),
                public_blob: self.blob.clone(),
                comment: "probe".to_string(),
            }]
        }

        fn sign(
            &self,
            _key_id: &str,
            data: &[u8],
            _flags: u32,
            context: &SignContext,
        ) -> Result<Signature, Refusal> {
            if let Ok(mut seen) = self.seen.lock() {
                seen.push(context.kind.clone());
            }
            sign_with(&self.blob, self.secret.as_slice(), data)
        }
    }

    /// What one served sign request left: the key, the framed reply, the classes seen, and the stats.
    struct Served {
        blob: Vec<u8>,
        framed: Vec<u8>,
        seen: Vec<RequestKind>,
        stats: ServeStats,
    }

    /// Serve one SIGN_REQUEST for `data` over an in-memory stream, with no flags.
    fn serve_sign(data: &[u8]) -> Result<Served, Box<dyn Error>> {
        let key = generate_ed25519()?;
        let probe = Probe {
            blob: key.public_blob.clone(),
            secret: Zeroizing::new(*key.secret),
            seen: Mutex::new(Vec::new()),
        };
        let mut request = Out::new();
        request.u8(SIGN_REQUEST);
        request.string(&key.public_blob);
        request.string(data);
        request.u32(0);
        let body = request.finish().ok_or("encode")?;
        let mut input = u32::try_from(body.len())?.to_be_bytes().to_vec();
        input.extend_from_slice(&body);
        let mut reader = std::io::Cursor::new(input);
        let mut framed: Vec<u8> = Vec::new();
        let stats = serve(
            &mut reader,
            &mut framed,
            &probe,
            &PeerInfo::default(),
            &Limits::default(),
        )?;
        let seen = probe.seen.lock().map_err(|_| "probe lock")?.to_vec();
        Ok(Served {
            blob: key.public_blob,
            framed,
            seen,
            stats,
        })
    }

    /// The signature a SIGN_RESPONSE in `framed` carries, after checking the reply is one.
    fn signature_of(framed: &[u8]) -> Result<&[u8], Box<dyn Error>> {
        let body = framed.get(4..).ok_or("short reply")?;
        let (&kind, rest) = body.split_first().ok_or("empty reply")?;
        if kind != SIGN_RESPONSE {
            return Err("reply is not a signature".into());
        }
        Ok(Reader::new(rest).string().ok_or("signature")?)
    }

    #[test]
    fn an_sshsig_request_reaches_the_signer_as_sshsig_and_verifies() -> Result<(), Box<dyn Error>> {
        let digest = HashAlgorithm::Sha512.digest(b"commit body");
        let data = signed_data(b"git", HashAlgorithm::Sha512, &digest).ok_or("encode")?;
        let served = serve_sign(&data)?;
        assert_eq!(
            served.seen,
            vec![RequestKind::SshSig {
                namespace: "git".to_string()
            }]
        );
        assert_eq!(served.stats.signs_ok, 1);
        assert_eq!(served.stats.signs_refused, 0);
        assert!(verify_signature(
            &served.blob,
            &data,
            signature_of(&served.framed)?
        ));
        Ok(())
    }

    #[test]
    fn an_unclassified_request_reaches_the_signer_as_unknown() -> Result<(), Box<dyn Error>> {
        let served = serve_sign(b"arbitrary bytes")?;
        assert_eq!(served.seen, vec![RequestKind::Unknown]);
        assert_eq!(served.stats.signs_ok, 1);
        Ok(())
    }

    #[test]
    fn a_trailing_byte_after_an_sshsig_is_unknown_not_sshsig() -> Result<(), Box<dyn Error>> {
        let digest = HashAlgorithm::Sha512.digest(b"commit body");
        let mut data = signed_data(b"git", HashAlgorithm::Sha512, &digest).ok_or("encode")?;
        data.push(0);
        let served = serve_sign(&data)?;
        assert_eq!(served.seen, vec![RequestKind::Unknown]);
        Ok(())
    }
}
