//! An agent's identity on the wire: its own Ed25519 key pair and the signature on each of its requests.
//!
//! The OS can say which program and which user is at the other end of a connection, not which of two agents run by
//! one program under one user. So each agent has a key. The owner pairs the public half; the private half stays in a
//! file the agent's user alone reads. `vault.agent.hello` answers a fresh `challenge`, and every later request on that
//! connection carries `auth: {seq, signature}` over:
//!
//! ```text
//! lp("WARD-AGENT-REQUEST-V1") || lp(principal_id) || lp(challenge) || seq_u64_be || lp(method) || lp(canonical(params))
//! ```
//!
//! `lp(x)` is a 4-byte big-endian length and then `x`; `canonical(params)` is the parameters without `auth`, as JSON
//! with every object's keys in byte order. `seq` rises on each request, so a signature is used once.

use std::io::{self, Read, Write};
use std::path::Path;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde_json::{json, Value};
use zeroize::Zeroizing;

/// The parameter that carries a request's signature.
pub const AUTH: &str = "auth";
const CONTEXT: &[u8] = b"WARD-AGENT-REQUEST-V1";

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The bytes of exactly `N` bytes of hex.
pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; N];
    for (n, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(n * 2..n * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// `value` as JSON with every object's keys in byte order, whatever order the map keeps them in.
pub fn canonical(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (n, key) in keys.into_iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                if let Some(inner) = map.get(key) {
                    write_canonical(inner, out);
                }
            }
            out.push('}');
        }
        Value::Array(list) => {
            out.push('[');
            for (n, inner) in list.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                write_canonical(inner, out);
            }
            out.push(']');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

fn lp(out: &mut Vec<u8>, part: &[u8]) {
    let length = u32::try_from(part.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(part);
}

/// What is signed. `params` must not hold [`AUTH`].
fn transcript(principal: &str, challenge: &str, seq: u64, method: &str, params: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    lp(&mut out, CONTEXT);
    lp(&mut out, principal.as_bytes());
    lp(&mut out, challenge.as_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    lp(&mut out, method.as_bytes());
    lp(&mut out, canonical(params).as_bytes());
    out
}

/// Whether `text` is a public key an agent can be paired with.
pub fn is_public_key(text: &str) -> bool {
    unhex::<32>(text).is_some_and(|b| VerifyingKey::from_bytes(&b).is_ok_and(|k| !k.is_weak()))
}

/// Takes [`AUTH`] out of `params` and checks it. Answers the request's `seq`; the caller refuses one it has seen.
pub fn verify(
    public_key: &str,
    principal: &str,
    challenge: &str,
    method: &str,
    params: &Value,
) -> Option<u64> {
    let mut rest = params.as_object()?.clone();
    let auth = rest.remove(AUTH)?;
    let seq = auth.get("seq")?.as_u64()?;
    let signature = unhex::<64>(auth.get("signature")?.as_str()?)?;
    let key = VerifyingKey::from_bytes(&unhex::<32>(public_key)?).ok()?;
    let signed = transcript(principal, challenge, seq, method, &Value::Object(rest));
    key.verify_strict(&signed, &Signature::from_bytes(&signature))
        .ok()?;
    Some(seq)
}

/// An agent's private key. Its bytes are zeroed on drop.
pub struct AgentKey(SigningKey);

impl std::fmt::Debug for AgentKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AgentKey({})", self.public_key())
    }
}

impl AgentKey {
    pub fn generate() -> io::Result<AgentKey> {
        let mut seed = Zeroizing::new([0u8; 32]);
        getrandom::fill(seed.as_mut_slice()).map_err(|_| io::Error::other("no randomness"))?;
        Ok(AgentKey(SigningKey::from_bytes(&seed)))
    }

    /// The half the owner pairs, as hex.
    pub fn public_key(&self) -> String {
        hex(self.0.verifying_key().as_bytes())
    }

    /// Writes the key to a new file that this user alone reads. An existing file is an error.
    ///
    /// On Windows no mode is set: the file takes the directory's access rules.
    pub fn save_new(&self, path: &Path) -> io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        let text = Zeroizing::new(hex(Zeroizing::new(self.0.to_bytes()).as_slice()));
        file.write_all(text.as_bytes())?;
        file.sync_all()
    }

    /// Reads a key file. On unix one that another user can read is refused.
    pub fn load(path: &Path) -> io::Result<AgentKey> {
        let file = std::fs::File::open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if file.metadata()?.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the agent key file is readable by others",
                ));
            }
        }
        let mut text = Zeroizing::new(String::new());
        file.take(256).read_to_string(&mut text)?;
        let seed =
            Zeroizing::new(unhex::<32>(text.trim()).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "not an agent key file")
            })?);
        Ok(AgentKey(SigningKey::from_bytes(&seed)))
    }

    /// Adds [`AUTH`] to `params`, which must be a JSON object. `seq` must be larger than the last one used on
    /// this connection.
    pub fn sign(
        &self,
        principal: &str,
        challenge: &str,
        seq: u64,
        method: &str,
        params: &mut Value,
    ) {
        let Some(object) = params.as_object_mut() else {
            return;
        };
        object.remove(AUTH);
        let signed = transcript(principal, challenge, seq, method, params);
        let signature = hex(&self.0.sign(&signed).to_bytes());
        if let Some(object) = params.as_object_mut() {
            object.insert(AUTH.into(), json!({ "seq": seq, "signature": signature }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_signature_answers_one_agent_connection_method_and_parameters() -> TestResult {
        let key = AgentKey::generate()?;
        let mut params = json!({ "service": "github", "args": { "b": 1, "a": "x" } });
        key.sign("ag_1", "challenge-1", 7, "vault.agent.call", &mut params);
        let public = key.public_key();
        let check = |principal: &str, challenge: &str, method: &str, params: &Value| {
            verify(&public, principal, challenge, method, params)
        };
        assert_eq!(
            check("ag_1", "challenge-1", "vault.agent.call", &params),
            Some(7)
        );
        assert_eq!(
            check("ag_2", "challenge-1", "vault.agent.call", &params),
            None
        );
        assert_eq!(
            check("ag_1", "challenge-2", "vault.agent.call", &params),
            None
        );
        assert_eq!(
            check("ag_1", "challenge-1", "vault.agent.request", &params),
            None
        );
        let mut changed = params.clone();
        changed["service"] = json!("stripe");
        assert_eq!(
            check("ag_1", "challenge-1", "vault.agent.call", &changed),
            None
        );
        let mut replayed = params.clone();
        replayed[AUTH]["seq"] = json!(8);
        assert_eq!(
            check("ag_1", "challenge-1", "vault.agent.call", &replayed),
            None
        );
        let other = AgentKey::generate()?;
        assert_eq!(
            verify(
                &other.public_key(),
                "ag_1",
                "challenge-1",
                "vault.agent.call",
                &params
            ),
            None
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_key_file_is_private_and_a_shared_one_is_refused() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("rkva-key-{}", std::process::id()));
        let _left = std::fs::remove_file(&path);
        let key = AgentKey::generate()?;
        key.save_new(&path)?;
        assert_eq!(
            std::fs::metadata(&path)?.permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(AgentKey::load(&path)?.public_key(), key.public_key());
        assert!(key.save_new(&path).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640))?;
        assert!(AgentKey::load(&path).is_err());
        std::fs::remove_file(&path)?;
        Ok(())
    }
}
