//! The one digest behind stored ids and text hashes. Ids and hashes made here are already in applications'
//! databases: the separator, the truncation and the `sha256:` prefix must not change.

/// Lowercase hex SHA-256 (rightkit-fs) of the parts joined by a 0x1f separator. A single part is exactly the
/// SHA-256 of its bytes.
pub fn sha256_joined(parts: &[&str]) -> String {
    let mut bytes = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            bytes.push(0x1f);
        }
        bytes.extend_from_slice(part.as_bytes());
    }
    rightkit_fs::digest::sha256_bytes(&bytes)
}

/// Deterministic id: `prefix`, then the first 128 bits of [`sha256_joined`] as 32 hex digits.
pub fn derived_id(prefix: &str, parts: &[&str]) -> String {
    format!("{prefix}{}", &sha256_joined(parts)[..32])
}

/// `sha256:` plus the 64 hex digits over the text bytes: the `text_hash` and `content_hash` form.
pub fn text_hash(text: &str) -> String {
    format!("sha256:{}", sha256_joined(&[text]))
}
