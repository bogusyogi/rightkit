//! Writes a reply that holds a secret into one buffer of exactly its length. A growing intermediate buffer would leave a copy
//! of the secret behind when it reallocates, and nothing zeroes that copy. So the length is counted first, without keeping
//! any bytes, and the reply is then written into a buffer that is never grown.

use serde::Serialize;
use zeroize::Zeroizing;

use crate::error::Failure;

/// Counts the bytes a value serialises to and keeps none of them.
#[derive(Default)]
struct Counter {
    len: usize,
}

impl std::io::Write for Counter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.len = self.len.saturating_add(buf.len());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// How long the JSON text of `value` is, keeping none of it.
pub(crate) fn json_len<T: Serialize>(value: &T) -> Result<usize, Failure> {
    let mut counter = Counter::default();
    serde_json::to_writer(&mut counter, value).map_err(|_| Failure::internal("reply json"))?;
    Ok(counter.len)
}

/// The JSON text of `value`, in a buffer that zeroes itself when it is dropped. The reply is the same bytes
/// `serde_json::to_vec` gives; only the allocation differs.
pub(crate) fn secret_json<T: Serialize>(value: &T) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let mut out = Zeroizing::new(Vec::with_capacity(json_len(value)?));
    serde_json::to_writer(&mut *out, value).map_err(|_| Failure::internal("reply json"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reply_has_the_same_bytes_as_a_plain_serialisation(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let value = serde_json::json!({ "password": "synthetic-value", "n": 3, "none": null });
        let secret = secret_json(&value)?;
        assert_eq!(secret.as_slice(), serde_json::to_vec(&value)?.as_slice());
        Ok(())
    }
}
