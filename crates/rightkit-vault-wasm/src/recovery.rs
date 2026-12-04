//! The recovery sign-in proof. The access recovery code is high entropy (at least 128 bits). The server holds a
//! verifier, never the code; the code is the derivation input and never leaves.
//!
//! ```text
//! code      = "RPR1" then 26 to 52 Crockford base32 symbols (130 to 260 bits); case, spaces and hyphens are ignored,
//!             O reads as 0, I and L as 1. canonical = "RPR1" + the symbols, upper case, no separators.
//! lookup    = HKDF-SHA256(salt = none, ikm = canonical, info = "rightpass-recovery/1 lookup" 0x00 account)   32 bytes
//! seed      = HKDF-SHA256(salt = none, ikm = canonical, info = "rightpass-recovery/1 key"    0x00 account)   32 bytes
//! verifier  = the Ed25519 public key of `seed`
//! signature = Ed25519(seed, "rightpass-recovery/1 proof" 0x00 message)
//! ```
//!
//! The key signs nothing but messages with the proof prefix, which no other signature in the suite uses.
#![deny(unsafe_code)]

use ed25519_dalek::{Signer, SigningKey};
use zeroize::Zeroizing;

use crate::crypt::{hex_encode, hkdf32};
use crate::error::{Code, CoreError, Result};
use crate::session::valid_id;

const LOOKUP_INFO: &[u8] = b"rightpass-recovery/1 lookup\0";
const KEY_INFO: &[u8] = b"rightpass-recovery/1 key\0";
const PROOF_PREFIX: &[u8] = b"rightpass-recovery/1 proof\0";
const CODE_PREFIX: &str = "RPR1";
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const MIN_SYMBOLS: usize = 26;
const MAX_SYMBOLS: usize = 52;
/// `recoverCode` in the web worker refuses anything longer.
const MAX_CODE_BYTES: usize = 128;
/// The longest message a proof signs: the proof text names an account, a lookup, a challenge, an audience and a time.
const MAX_MESSAGE_BYTES: usize = 4096;

fn bad_code() -> CoreError {
    CoreError::new(
        Code::RecoveryInvalid,
        "The recovery code is not well formed.",
    )
}

/// The canonical form of a code, or `recovery_invalid`.
fn canonical(code: &str) -> Result<Zeroizing<String>> {
    if code.len() > MAX_CODE_BYTES {
        return Err(bad_code());
    }
    let cleaned: Zeroizing<String> = Zeroizing::new(
        code.chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| c.to_ascii_uppercase())
            .collect(),
    );
    let body = cleaned.strip_prefix(CODE_PREFIX).ok_or_else(bad_code)?;
    if !(MIN_SYMBOLS..=MAX_SYMBOLS).contains(&body.len()) {
        return Err(bad_code());
    }
    let mut out = Zeroizing::new(String::from(CODE_PREFIX));
    for c in body.bytes() {
        let c = match c {
            b'O' => b'0',
            b'I' | b'L' => b'1',
            other => other,
        };
        if !ALPHABET.contains(&c) {
            return Err(bad_code());
        }
        out.push(char::from(c));
    }
    Ok(out)
}

fn info_for(prefix: &[u8], account: &str) -> Vec<u8> {
    let mut info = prefix.to_vec();
    info.extend_from_slice(account.as_bytes());
    info
}

/// The keys derived from one access recovery code for one account.
pub struct RecoveryKeys {
    lookup: String,
    signing: SigningKey,
}

impl RecoveryKeys {
    /// `recovery_invalid` for a code that does not parse; `invalid` for an account that is not a valid name.
    pub fn derive(code: Zeroizing<String>, account: &str) -> Result<RecoveryKeys> {
        if !valid_id(account) {
            return Err(CoreError::invalid("The account id is not valid."));
        }
        let canonical = canonical(&code)?;
        drop(code);
        let lookup = hkdf32(None, canonical.as_bytes(), &info_for(LOOKUP_INFO, account))?;
        let seed = hkdf32(None, canonical.as_bytes(), &info_for(KEY_INFO, account))?;
        drop(canonical);
        Ok(RecoveryKeys {
            lookup: hex_encode(lookup.as_slice()),
            signing: SigningKey::from_bytes(&seed),
        })
    }

    /// The hex lookup id the server finds the verifier by.
    pub fn lookup_id(&self) -> &str {
        &self.lookup
    }

    /// The hex Ed25519 public key the server compares with the verifier it holds.
    pub fn verifier(&self) -> String {
        hex_encode(&self.signing.verifying_key().to_bytes())
    }

    /// Sign `"rightpass-recovery/1 proof\0" + message`.
    pub fn sign(&self, message: &str) -> Result<Vec<u8>> {
        if message.len() > MAX_MESSAGE_BYTES {
            return Err(CoreError::invalid("The message is too long."));
        }
        let mut bytes = PROOF_PREFIX.to_vec();
        bytes.extend_from_slice(message.as_bytes());
        Ok(self.signing.sign(&bytes).to_bytes().to_vec())
    }
}

impl core::fmt::Debug for RecoveryKeys {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("RecoveryKeys(..)")
    }
}
