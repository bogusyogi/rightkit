use std::io::{self, BufRead, BufReader, Read};

pub use rightkit_crypto::{ct_eq as same, wipe};
use rightkit_fs::digest::Sha256Hasher;

use crate::config;

pub const MAX_LINE: usize = 96 * 1024;
pub const OUTPUT_MAX: usize = 256 * 1024;
pub const RUN_MAX_SECS: u64 = 10 * 60;
pub const ISSUED_MAX_MS: u64 = 20 * 60 * 1000;

pub fn command_hash(id: &str, machine: &str, cwd: &str, program: &str, argv: &[String]) -> String {
    let mut ctx = Sha256Hasher::new();
    for part in [config().command_hash_tag, id, machine, cwd, program] {
        ctx.update(&(part.len() as u64).to_le_bytes());
        ctx.update(part.as_bytes());
    }
    for arg in argv {
        ctx.update(&(arg.len() as u64).to_le_bytes());
        ctx.update(arg.as_bytes());
    }
    ctx.finalize()
}

pub fn approval_message(
    computer: &str,
    phone: &str,
    request: &str,
    hash: &str,
    nonce: &str,
    expires_ms: u64,
) -> Vec<u8> {
    let expires = expires_ms.to_string();
    let mut out = Vec::new();
    for part in [
        config().approval_tag,
        computer,
        phone,
        request,
        hash,
        nonce,
        expires.as_str(),
    ] {
        out.extend_from_slice(&(part.len() as u64).to_le_bytes());
        out.extend_from_slice(part.as_bytes());
    }
    out
}

pub fn read_line(from: impl Read) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    BufReader::new(from.take(MAX_LINE as u64 + 1)).read_until(b'\n', &mut line)?;
    if line.len() > MAX_LINE {
        wipe(&mut line);
        return Err(io::Error::other("request line too long"));
    }
    while matches!(line.last(), Some(b'\n' | b'\r')) {
        line.pop();
    }
    Ok(line)
}

pub fn wipe_string(mut text: String) {
    // SAFETY: only zero bytes are written, which are valid UTF-8.
    wipe(unsafe { text.as_bytes_mut() });
}

pub fn refusal(code: &str, message: &str) -> serde_json::Value {
    serde_json::json!({ "ok": false, "code": code, "message": message })
}
