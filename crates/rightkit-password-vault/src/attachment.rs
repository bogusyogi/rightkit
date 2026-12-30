//! Files attached to an item, sealed outside the vault file.
//!
//! ```text
//! key    = 32 random bytes, prefix = 19 random bytes, both new for each attachment and used for nothing else
//! chunk  = XChaCha20-Poly1305(key, nonce = prefix | chunk number, 4 bytes big-endian | 1 on the last chunk, else 0)
//!          over 64 KiB of the file, with "rightkit-password-vault/attachment/1" and the attachment id as associated data
//! sealed = the chunks in order
//! ```
//!
//! This is STREAM (Hoang, Reyhanitabar, Rogaway, Vizár 2015), taken from the `aead-stream` crate. The chunk number and the
//! last-chunk mark are in the nonce, so a chunk that was changed, moved, repeated or dropped, and a file that was cut short
//! or added to, does not open.
//!
//! What the associated data does not need to hold: the key is made for one attachment, so a chunk of another never
//! opens under it whatever the data says, and position and end are already in the nonce. The item, the vault and the
//! sizes are bound by where the key is: inside the item's sealed body. (The open review question on chunk binding,
//! S20, is answered so.)
//!
//! The key, the name and the sizes are in the [`Attachment`]. It belongs in a secret field of the item
//! ([`Attachment::field`]), so it is sealed, synced, kept in history and deleted with the item. The sealed bytes tell their
//! holder only their length, and they are of no use without it.
//!
//! Both directions work through one chunk at a time and never hold the whole file.
use std::io::{ErrorKind, Read, Write};

use aead_stream::{DecryptorBE32, EncryptorBE32, Nonce, StreamBE32};
use chacha20poly1305::aead::Payload;
use chacha20poly1305::{Key, XChaCha20Poly1305};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use crate::error::{Error, Result};
use crate::secret::SecretString;

/// The largest file taken.
pub const MAX_ATTACHMENT_BYTES: u64 = 50 * 1024 * 1024;
/// How many attachments one item should have at most. The host enforces it.
pub const MAX_ATTACHMENTS: usize = 20;
/// What the name of the secret field that holds an [`Attachment`] starts with.
pub const FIELD_PREFIX: &str = "attachment.";

const FORMAT: &str = "rightkit-password-vault/attachment/1";
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
const PREFIX: usize = 19;
const MAX_NAME: usize = 200;

type Stream = StreamBE32<XChaCha20Poly1305>;

/// What opens one attachment. It holds the key: keep it in the item it belongs to and nowhere else.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    format: String,
    id: String,
    name: String,
    size: u64,
    sealed_size: u64,
    sealed_sha256: String,
    key: [u8; 32],
    prefix: [u8; PREFIX],
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl core::fmt::Debug for Attachment {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Attachment")
            .field("id", &self.id)
            .field("sealed_size", &self.sealed_size)
            .finish_non_exhaustive()
    }
}

fn bad(reason: &'static str) -> Error {
    Error::Invalid {
        what: "attachment",
        reason,
    }
}

fn io(error: &std::io::Error) -> Error {
    Error::Io(error.kind().to_string())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A file name and nothing more: no folder, no control character, not `.` or `..`.
fn check_name(name: &str) -> Result<()> {
    let ok = !name.trim().is_empty()
        && name.len() <= MAX_NAME
        && name != "."
        && name != ".."
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'));
    ok.then_some(())
        .ok_or_else(|| bad("the file name is not valid"))
}

/// The sealed length of a file: one tag for each chunk, and an empty file has one chunk.
fn sealed_len(size: u64) -> u64 {
    let (chunk, tag) = (CHUNK as u64, TAG as u64);
    size + size.div_ceil(chunk).max(1) * tag
}

/// Reads until `buffer` is full or the input ends. Returns how much was read.
fn fill(input: &mut impl Read, buffer: &mut [u8]) -> Result<usize> {
    let mut at = 0;
    while let Some(rest) = buffer.get_mut(at..).filter(|rest| !rest.is_empty()) {
        match input.read(rest) {
            Ok(0) => break,
            Ok(n) => at += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(io(&e)),
        }
    }
    Ok(at)
}

/// Hands out an input's chunks of `size` bytes, saying which one is the last. The last may be short; it is empty only when
/// the whole input is.
struct Chunks<R> {
    input: R,
    now: Zeroizing<Vec<u8>>,
    next: Zeroizing<Vec<u8>>,
    next_len: usize,
    started: bool,
    done: bool,
}

impl<R: Read> Chunks<R> {
    fn new(input: R, size: usize) -> Self {
        Chunks {
            input,
            now: Zeroizing::new(vec![0; size]),
            next: Zeroizing::new(vec![0; size]),
            next_len: 0,
            started: false,
            done: false,
        }
    }

    fn advance(&mut self) -> Result<Option<(&[u8], bool)>> {
        if self.done {
            return Ok(None);
        }
        if !self.started {
            self.next_len = fill(&mut self.input, &mut self.next)?;
            self.started = true;
        }
        core::mem::swap(&mut self.now, &mut self.next);
        let len = self.next_len;
        self.next_len = if len == self.now.len() {
            fill(&mut self.input, &mut self.next)?
        } else {
            0
        };
        self.done = self.next_len == 0;
        let chunk = self.now.get(..len).unwrap_or_default();
        Ok(Some((chunk, self.done)))
    }
}

impl Attachment {
    /// The random id, 32 lower-case hex characters. Name the sealed bytes by it; it says nothing about the file.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The file's name, without a folder.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The file's length in bytes.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The length of the sealed bytes.
    pub fn sealed_size(&self) -> u64 {
        self.sealed_size
    }

    /// The SHA-256 of the sealed bytes, in hex. A store can check a transfer with it.
    pub fn sealed_sha256(&self) -> &str {
        &self.sealed_sha256
    }

    /// The name of the item's secret field that holds this.
    pub fn field(&self) -> String {
        format!("{FIELD_PREFIX}{}", self.id)
    }

    /// The value of that field.
    pub fn to_secret(&self) -> Result<SecretString> {
        serde_json::to_string(self)
            .map(SecretString::new)
            .map_err(|_| bad("it could not be encoded"))
    }

    /// Reads the value of that field.
    pub fn from_secret(value: &SecretString) -> Result<Attachment> {
        let found: Attachment = serde_json::from_str(value.expose())
            .map_err(|_| bad("the stored details are not readable"))?;
        found.check()?;
        Ok(found)
    }

    fn check(&self) -> Result<()> {
        check_name(&self.name)?;
        let ok = self.format == FORMAT
            && is_hex(&self.id, 32)
            && is_hex(&self.sealed_sha256, 64)
            && self.size <= MAX_ATTACHMENT_BYTES
            && self.sealed_size == sealed_len(self.size);
        ok.then_some(())
            .ok_or_else(|| bad("the stored details are not valid"))
    }

    fn aad(&self) -> Vec<u8> {
        format!("{FORMAT}\0{}", self.id).into_bytes()
    }

    fn nonce(&self) -> Nonce<XChaCha20Poly1305, Stream> {
        self.prefix.into()
    }

    /// Seals `input` into `output`. On an error, throw away what was written.
    pub fn seal(name: &str, input: impl Read, mut output: impl Write) -> Result<Attachment> {
        check_name(name)?;
        let (mut id, mut key, mut prefix) = ([0u8; 16], [0u8; 32], [0u8; PREFIX]);
        for part in [id.as_mut_slice(), &mut key, &mut prefix] {
            getrandom::fill(part).map_err(|_| Error::Random)?;
        }
        let mut made = Attachment {
            format: FORMAT.to_string(),
            id: hex(&id),
            name: name.to_string(),
            size: 0,
            sealed_size: 0,
            sealed_sha256: String::new(),
            key,
            prefix,
        };
        key.zeroize();
        let aad = made.aad();
        let mut stream =
            EncryptorBE32::<XChaCha20Poly1305>::new(&Key::from(made.key), &made.nonce());
        let mut chunks = Chunks::new(input, CHUNK);
        let mut hash = Sha256::new();
        while let Some((msg, last)) = chunks.advance()? {
            made.size += msg.len() as u64;
            if made.size > MAX_ATTACHMENT_BYTES {
                return Err(bad("the file is larger than 50 MB"));
            }
            let part = Payload { msg, aad: &aad };
            let sealed = if last {
                stream.encrypt_last(part)
            } else {
                let sealed = stream.encrypt_next(part);
                made.write(&mut output, &mut hash, sealed)?;
                continue;
            };
            made.write(&mut output, &mut hash, sealed)?;
            break;
        }
        output.flush().map_err(|e| io(&e))?;
        made.sealed_sha256 = hex(&hash.finalize());
        Ok(made)
    }

    fn write(
        &mut self,
        output: &mut impl Write,
        hash: &mut Sha256,
        sealed: chacha20poly1305::aead::Result<Vec<u8>>,
    ) -> Result<()> {
        let sealed = sealed.map_err(|_| Error::Authentication)?;
        hash.update(&sealed);
        self.sealed_size += sealed.len() as u64;
        output.write_all(&sealed).map_err(|e| io(&e))
    }

    /// Opens `input` into `output`. Every chunk is checked before it is written, but only the last one proves the file is
    /// whole: on an error, throw away what was written. [`Self::verify`] first when that is not possible.
    pub fn open(&self, input: impl Read, mut output: impl Write) -> Result<()> {
        self.check()?;
        let aad = self.aad();
        let mut stream =
            DecryptorBE32::<XChaCha20Poly1305>::new(&Key::from(self.key), &self.nonce());
        let mut chunks = Chunks::new(input, CHUNK + TAG);
        let (mut size, mut hash) = (0u64, Sha256::new());
        while let Some((msg, last)) = chunks.advance()? {
            hash.update(msg);
            let part = Payload { msg, aad: &aad };
            let plain = if last {
                // `last` ends the loop: the stream is used up.
                let plain = stream.decrypt_last(part);
                let plain = Zeroizing::new(plain.map_err(|_| Error::Authentication)?);
                size += plain.len() as u64;
                if size != self.size || hex(&hash.finalize()) != self.sealed_sha256 {
                    return Err(Error::Authentication);
                }
                output.write_all(&plain).map_err(|e| io(&e))?;
                return output.flush().map_err(|e| io(&e));
            } else {
                stream.decrypt_next(part)
            };
            let plain = Zeroizing::new(plain.map_err(|_| Error::Authentication)?);
            size += plain.len() as u64;
            if size > self.size {
                return Err(Error::Authentication);
            }
            output.write_all(&plain).map_err(|e| io(&e))?;
        }
        Err(Error::Authentication)
    }

    /// Checks that `input` is this attachment, whole and unchanged, and writes nothing.
    pub fn verify(&self, input: impl Read) -> Result<()> {
        self.open(input, std::io::sink())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Outcome = std::result::Result<(), Box<dyn std::error::Error>>;

    fn file(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    fn sealed(plain: &[u8]) -> Result<(Attachment, Vec<u8>)> {
        let mut out = Vec::new();
        let made = Attachment::seal("passport.pdf", plain, &mut out)?;
        Ok((made, out))
    }

    /// Gives its bytes three at a time, as a slow disk or network may.
    struct Slow<'a>(&'a [u8]);

    impl Read for Slow<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.len().min(buffer.len()).min(3);
            let (now, later) = self.0.split_at(n);
            if let Some(to) = buffer.get_mut(..n) {
                to.copy_from_slice(now);
            }
            self.0 = later;
            Ok(n)
        }
    }

    #[test]
    fn files_of_every_edge_length_come_back_whole() -> Outcome {
        for len in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK, 2 * CHUNK + 7] {
            let plain = file(len);
            let (made, blob) = sealed(&plain)?;
            assert_eq!(made.size(), len as u64);
            assert_eq!(made.sealed_size(), blob.len() as u64);
            assert_eq!(made.sealed_size(), sealed_len(len as u64), "{len}");
            let mut back = Vec::new();
            made.open(blob.as_slice(), &mut back)?;
            assert_eq!(back, plain, "{len}");
            made.verify(blob.as_slice())?;
        }
        let (made, blob) = sealed(&file(CHUNK + 9))?;
        made.verify(Slow(&blob))?;
        Ok(())
    }

    #[test]
    fn a_changed_cut_moved_or_lengthened_blob_does_not_open() -> Outcome {
        let (made, blob) = sealed(&file(3 * CHUNK))?;
        let whole = CHUNK + TAG;
        let refused = |bad: &[u8]| made.verify(bad).is_err();
        for at in [0, whole - 1, whole, blob.len() - 1] {
            let mut bad = blob.clone();
            if let Some(byte) = bad.get_mut(at) {
                *byte ^= 1;
            }
            assert!(refused(&bad), "changed at {at}");
        }
        for len in [0, 1, whole, 2 * whole, blob.len() - 1] {
            assert!(refused(blob.get(..len).unwrap_or_default()), "cut to {len}");
        }
        let part = |n: usize| blob.get(n * whole..(n + 1) * whole).unwrap_or_default();
        assert!(refused(&[part(1), part(0), part(2)].concat()), "swapped");
        assert!(refused(&[part(0), part(2)].concat()), "one dropped");
        assert!(
            refused(&[blob.as_slice(), part(2)].concat()),
            "one repeated"
        );
        assert!(refused(&[blob.as_slice(), &[0]].concat()), "one byte more");
        Ok(())
    }

    #[test]
    fn one_attachment_does_not_open_another() -> Outcome {
        let (first, _) = sealed(b"the same bytes")?;
        let (second, blob) = sealed(b"the same bytes")?;
        assert_ne!(first.id(), second.id());
        assert!(first.verify(blob.as_slice()).is_err());
        // The key alone is not enough: the id is part of what each chunk is checked against.
        let mut renamed = second.clone();
        renamed.id = first.id.clone();
        assert!(renamed.verify(blob.as_slice()).is_err());
        Ok(())
    }

    #[test]
    fn the_details_travel_as_a_secret_and_are_checked_when_read() -> Outcome {
        let (made, blob) = sealed(b"synthetic")?;
        let value = made.to_secret()?;
        let read = Attachment::from_secret(&value)?;
        read.verify(blob.as_slice())?;
        assert_eq!(read.field(), format!("attachment.{}", made.id()));
        let shown = format!("{made:?}");
        assert!(!shown.contains("passport") && !shown.contains("key"));
        for (from, to) in [
            ("passport.pdf", "../passport.pdf"),
            ("\"size\":9", "\"size\":8"),
            ("attachment/1", "attachment/9"),
        ] {
            assert!(value.expose().contains(from));
            let changed = SecretString::new(value.expose().replace(from, to));
            assert!(Attachment::from_secret(&changed).is_err(), "{to}");
        }
        Ok(())
    }

    #[test]
    fn a_name_with_a_folder_or_a_file_over_the_limit_is_refused() {
        for name in ["", " ", ".", "..", "a/b", "a\\b", "C:x", "a\nb"] {
            let made = Attachment::seal(name, b"x".as_slice(), std::io::sink());
            assert!(made.is_err(), "{name:?}");
        }
        let endless = std::io::repeat(7);
        assert!(Attachment::seal("big.bin", endless, std::io::sink()).is_err());
        let exact = std::io::repeat(7).take(MAX_ATTACHMENT_BYTES);
        assert!(Attachment::seal("big.bin", exact, std::io::sink()).is_ok());
    }

    /// The layout written out by hand, so a change of library cannot change it unseen.
    #[test]
    fn the_layout_is_the_documented_one() -> Outcome {
        use chacha20poly1305::aead::{Aead, KeyInit};
        use chacha20poly1305::XNonce;
        let plain = file(CHUNK + 5);
        let (made, blob) = sealed(&plain)?;
        let cipher = XChaCha20Poly1305::new(&Key::from(made.key));
        let aad = format!("rightkit-password-vault/attachment/1\0{}", made.id());
        let mut expected = Vec::new();
        for (number, msg) in plain.chunks(CHUNK).enumerate() {
            let mut nonce = [0u8; 24];
            nonce[..19].copy_from_slice(&made.prefix);
            nonce[19..23].copy_from_slice(&u32::try_from(number)?.to_be_bytes());
            nonce[23] = u8::from(number == 1);
            let part = Payload {
                msg,
                aad: aad.as_bytes(),
            };
            let sealed = cipher.encrypt(&XNonce::from(nonce), part);
            expected.extend(sealed.map_err(|_| "seal")?);
        }
        assert_eq!(blob, expected);
        Ok(())
    }
}
