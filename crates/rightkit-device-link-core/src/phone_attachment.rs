//! The one image held beside a pending approval for the phone to read in chunks.

use serde_json::{Value, json};

pub use rightkit_owner_approvals::PhoneError;

const ATTACHMENT_HELD_MAX: usize = 4 * 1024 * 1024;
const ATTACHMENT_CHUNK: usize = 96 * 1024;

pub struct HeldAttachment {
    reference: String,
    sha256: String,
    bytes: Vec<u8>,
}

impl HeldAttachment {
    /// Holds `bytes` only when they are the JPEG `operation.attachment` names, by size and sha256.
    pub fn new(operation: &Value, bytes: Vec<u8>) -> Result<Self, PhoneError> {
        let named = &operation["attachment"];
        let Some(reference) = named["ref"].as_str() else {
            return Err(PhoneError::invalid(
                "the operation names no attachment for these bytes",
            ));
        };
        if named["mime"] != "image/jpeg" || !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            return Err(PhoneError::invalid(
                "only a JPEG attachment can be shown on the phone",
            ));
        }
        if bytes.len() > ATTACHMENT_HELD_MAX {
            return Err(PhoneError::invalid("the attachment is larger than 4 MiB"));
        }
        let sha256 = rightkit_crypto::hex_encode(&rightkit_crypto::sha256(&bytes));
        if named["size"].as_u64() != Some(bytes.len() as u64)
            || named["sha256"].as_str() != Some(sha256.as_str())
        {
            return Err(PhoneError::invalid(
                "the attachment does not match its size and sha256",
            ));
        }
        Ok(Self {
            reference: reference.to_string(),
            sha256,
            bytes,
        })
    }

    /// The name the operation gave this file.
    pub fn reference(&self) -> &str {
        &self.reference
    }

    /// The chunk of the file that starts at `offset`.
    pub fn chunk(&self, offset: u64) -> Result<Value, PhoneError> {
        let Some(start) = usize::try_from(offset)
            .ok()
            .filter(|start| *start < self.bytes.len())
        else {
            return Err(PhoneError::invalid("`offset` is inside the file"));
        };
        let end = self.bytes.len().min(start + ATTACHMENT_CHUNK);
        Ok(json!({
            "offset": start,
            "size": self.bytes.len(),
            "sha256": self.sha256,
            "data": rightkit_crypto::base64_encode(&self.bytes[start..end]),
        }))
    }
}
