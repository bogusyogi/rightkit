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
