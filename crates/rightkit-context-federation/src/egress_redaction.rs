use rightkit_logs::secrets;
use std::path::Path;

/// `text` with each secret (the shapes of `rightkit_logs::secrets`), and the word that names it,
/// replaced by `[REDACTED]`. A quoted value under a secret name goes at any length.
pub fn redact_for_egress(text: &str) -> String {
    let found = secrets::find(text.as_bytes(), |value, quoted| quoted || value.len() >= 6);
    secrets::replace(text, &found, true, |_| "[REDACTED]")
}

pub(crate) fn is_sensitive_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    let file_name = Path::new(&normalized)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    normalized == ".env"
        || normalized.starts_with(".env.")
        || normalized.ends_with("/.env")
        || normalized.contains("/.env.")
        || normalized == ".aws/credentials"
        || normalized.ends_with("/.aws/credentials")
        || matches!(file_name, "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519")
        || matches!(
            Path::new(file_name)
                .extension()
                .and_then(|value| value.to_str()),
            Some("pem" | "key" | "p12" | "pfx")
        )
}
