//! The account service's client (contracts C4, 1.1): the one implementation of the verifier and of
//! sign-up and sign-in, for the web (through WASM), the desktop and the phones. The password never
//! leaves this module; the service gets its verifier.
//!
//! It does no I/O of its own. A native caller implements [`Transport`] and calls [`sign_up`] and
//! [`sign_in`]. A caller whose HTTP is asynchronous (the browser) sends what [`sign_up_request`] or
//! [`sign_in_request`] returns and hands the answer to [`read_sign_up`] or [`read_sign_in`].

use argon2::{Algorithm, Argon2, Params, Version};
use data_encoding::HEXLOWER;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

mod app_sign_in;
mod profile;
pub use app_sign_in::AppSignIn;
pub use profile::{AppProfile, PRANA, WARD};

/// Where the service lives; [`Request::url`] is built on it.
pub const ACCOUNT_BASE: &str = WARD.account_base;

const MAX_ANSWER_BYTES: usize = 64 * 1024;

const MEMORY_KIB: u32 = 19 * 1024;
const ITERATIONS: u32 = 2;
const LANES: u32 = 1;
/// A longer password is refused rather than hashed.
pub const MAX_ACCOUNT_PASSWORD_BYTES: usize = 4096;

/// An address as the service and the salt see it: trimmed and lower-cased. `None` if it is not one.
pub fn normalize_email(email: &str) -> Option<String> {
    let email = email.trim().to_lowercase();
    let shaped = email.len() <= 254
        && email
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty())
        && !email.chars().any(|c| c.is_control() || c.is_whitespace());
    shaped.then_some(email)
}

/// Ward's verifier; another app's is [`AppProfile::account_pw_verifier`].
pub fn account_pw_verifier(email: &str, password: &str) -> Option<String> {
    verifier_for(&WARD, email, password)
}

/// 32 bytes as lower-case hex: Argon2id over the NFC password, salted by the address. `None` for an
/// address or a password that is refused. Takes a while and 19 MiB.
fn verifier_for(app: &AppProfile, email: &str, password: &str) -> Option<String> {
    if password.len() > MAX_ACCOUNT_PASSWORD_BYTES {
        return None;
    }
    let email = normalize_email(email)?;
    let mut salted = Sha256::new();
    salted.update(app.account_password_salt);
    salted.update(u32::try_from(email.len()).ok()?.to_be_bytes());
    salted.update(email.as_bytes());
    let digest = salted.finalize();
    let params = Params::new(MEMORY_KIB, ITERATIONS, LANES, Some(32)).ok()?;
    let normalized: String = password.nfc().collect();
    let mut out = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(normalized.as_bytes(), digest.get(..16)?, &mut out)
        .ok()?;
    Some(HEXLOWER.encode(&out))
}

/// One `POST` with `content-type: application/json`. The body holds a verifier: do not log it.
pub struct Request {
    pub url: String,
    pub body: String,
}

/// The caller's HTTP. It must not follow a redirect.
pub trait Transport {
    /// Send `request` and return the status and body, or say why nothing came back.
    fn post(&self, request: &Request) -> Result<(u16, Vec<u8>), String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientError {
    /// The address or the password cannot be used; nothing was sent.
    InvalidInput,
    /// The address already has an account.
    AccountExists,
    /// Wrong address, password or authenticator code.
    Refused,
    /// The password was right and the account wants its authenticator code.
    TotpRequired,
    /// Too many attempts.
    RateLimited,
    /// Nothing came back; the string is the transport's.
    Offline(String),
    /// An answer this client does not understand.
    Service,
}

impl ClientError {
    /// A stable code for a screen or a foreign-language binding.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput => "invalid_input",
            Self::AccountExists => "account_exists",
            Self::Refused => "login_refused",
            Self::TotpRequired => "totp_required",
            Self::RateLimited => "rate_limited",
            Self::Offline(_) => "offline",
            Self::Service => "service_error",
        }
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ClientError {}

/// What a sign-in gives.
#[derive(Clone, Deserialize, PartialEq, Eq)]
pub struct SignedIn {
    pub account_id: String,
    /// The `https://` origin of the vault; `None` before one has been set up.
    #[serde(default)]
    pub sync_worker_url: Option<String>,
    /// The access ticket (C3), good once at the vault Worker for ten minutes. Never sent to `/login/bind` or `/cf/provision`.
    pub access_ticket: String,
    pub ticket_expires_at: u64,
    /// The level-1 session token (Contracts v1.3), bound to `https://ward.orthiclabs.com`, accepted only at
    /// `/cf/provision`, `/login/bind` and `/login/again`. Never sent to a user's vault Worker.
    #[serde(default)]
    pub level1_session: String,
    #[serde(default)]
    pub session_expires_at: u64,
}

impl std::fmt::Debug for SignedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SignedIn({})", self.account_id)
    }
}

/// What a Cloudflare recovery proof (`/recover/cf-prove`, Contracts v1.4) gives.
#[derive(Clone, Deserialize, PartialEq, Eq)]
pub struct CfProved {
    pub account_id: String,
    /// Recovery session token bound to `https://ward.orthiclabs.com`, accepted only at `/login/bind`.
    /// Never sent to a user's sync Worker.
    pub recovery_session: String,
    #[serde(default)]
    pub session_expires_at: u64,
    /// Present when the account already has a provisioned sync Worker.
    #[serde(default)]
    pub sync_worker_url: Option<String>,
    /// Worker-bound recovery ticket, accepted only at that Worker's `/v2/auth/{header,recover,rotate}`.
    #[serde(default)]
    pub recovery_ticket: Option<String>,
    /// Worker-bound access ticket for post-rotation `/v2/auth/challenge`.
    #[serde(default)]
    pub access_ticket: Option<String>,
    #[serde(default)]
    pub ticket_expires_at: u64,
}

impl std::fmt::Debug for CfProved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CfProved({})", self.account_id)
    }
}

impl AppProfile {
    /// Argon2id over the NFC password, salted by this app and the address.
    pub fn account_pw_verifier(&self, email: &str, password: &str) -> Option<String> {
        verifier_for(self, email, password)
    }

    fn request(
        &self,
        path: &str,
        email: &str,
        password: &str,
        code: Option<&str>,
        totp_seed: Option<&str>,
    ) -> Result<Request, ClientError> {
        let email = normalize_email(email).ok_or(ClientError::InvalidInput)?;
        let verifier = self
            .account_pw_verifier(&email, password)
            .ok_or(ClientError::InvalidInput)?;
        let mut body = json!({"email": email, "account_pw_verifier": verifier});
        if let (Some(code), Some(map)) = (
            code.map(str::trim).filter(|c| !c.is_empty()),
            body.as_object_mut(),
        ) {
            map.insert("totp_code".to_owned(), json!(code));
        }
        if let (Some(seed), Some(map)) = (
            totp_seed.map(str::trim).filter(|s| !s.is_empty()),
            body.as_object_mut(),
        ) {
            map.insert("totp_seed".to_owned(), json!(seed));
        }
        Ok(Request {
            url: format!("{}{path}", self.login_base),
            body: body.to_string(),
        })
    }

    pub fn sign_up_request(
        &self,
        email: &str,
        account_password: &str,
    ) -> Result<Request, ClientError> {
        self.sign_up_with_totp_request(email, account_password, None)
    }

    /// Sign-up with an optional Base32 authenticator seed (Contracts v1.3).
    pub fn sign_up_with_totp_request(
        &self,
        email: &str,
        account_password: &str,
        totp_seed: Option<&str>,
    ) -> Result<Request, ClientError> {
        self.request("/signup/email", email, account_password, None, totp_seed)
    }

    pub fn sign_in_request(
        &self,
        email: &str,
        account_password: &str,
        totp_code: Option<&str>,
    ) -> Result<Request, ClientError> {
        self.request("/login/email", email, account_password, totp_code, None)
    }

    /// OAuth sign-in (`POST /login/oauth`).
    pub fn login_oauth_request(
        &self,
        provider: &str,
        id_token: &str,
        nonce: Option<&str>,
    ) -> Result<Request, ClientError> {
        let provider = provider.trim();
        let id_token = id_token.trim();
        if provider.is_empty() || id_token.is_empty() {
            return Err(ClientError::InvalidInput);
        }
        let mut body = json!({"provider": provider, "id_token": id_token});
        if let (Some(nonce), Some(map)) = (
            nonce.map(str::trim).filter(|n| !n.is_empty()),
            body.as_object_mut(),
        ) {
            map.insert("nonce".to_owned(), json!(nonce));
        }
        Ok(Request {
            url: format!("{}/login/oauth", self.login_base),
            body: body.to_string(),
        })
    }

    fn bind_email_request(
        &self,
        credential_field: &str,
        credential: &str,
        email: &str,
        account_password: &str,
        totp_seed: Option<&str>,
    ) -> Result<Request, ClientError> {
        let credential = credential.trim();
        if credential.is_empty() {
            return Err(ClientError::InvalidInput);
        }
        let email = normalize_email(email).ok_or(ClientError::InvalidInput)?;
        let verifier = self
            .account_pw_verifier(&email, account_password)
            .ok_or(ClientError::InvalidInput)?;
        let mut body = json!({
            credential_field: credential,
            "email": email,
            "account_pw_verifier": verifier,
        });
        if let (Some(seed), Some(map)) = (
            totp_seed.map(str::trim).filter(|s| !s.is_empty()),
            body.as_object_mut(),
        ) {
            map.insert("totp_seed".to_owned(), json!(seed));
        }
        Ok(Request {
            url: format!("{}/login/bind", self.login_base),
            body: body.to_string(),
        })
    }

    /// Another access ticket while the sign-in is current (`POST /login/again`). Read the answer with [`read_sign_in`]:
    /// it carries no session, the one sent stays good until its end.
    pub fn sign_in_again_request(&self, level1_session: &str) -> Request {
        Request {
            url: format!("{}/login/again", self.login_base),
            body: json!({"level1_session": level1_session}).to_string(),
        }
    }

    /// Replace an account's email login or authenticator using a `level1_session` token (Contracts v1.3).
    pub fn bind_email_with_session_request(
        &self,
        level1_session: &str,
        email: &str,
        account_password: &str,
        totp_seed: Option<&str>,
    ) -> Result<Request, ClientError> {
        self.bind_email_request(
            "level1_session",
            level1_session,
            email,
            account_password,
            totp_seed,
        )
    }

    /// Replace an account's email login or authenticator using a Cloudflare `recovery_session` (R9, Contracts v1.4).
    pub fn bind_email_with_recovery_request(
        &self,
        recovery_session: &str,
        email: &str,
        account_password: &str,
        totp_seed: Option<&str>,
    ) -> Result<Request, ClientError> {
        self.bind_email_request(
            "recovery_session",
            recovery_session,
            email,
            account_password,
            totp_seed,
        )
    }

    /// Build `POST /recover/cf-prove`.
    pub fn cf_prove_request(
        &self,
        oauth_code: &str,
        code_verifier: &str,
        redirect_uri: &str,
    ) -> Result<Request, ClientError> {
        let (oauth_code, code_verifier, redirect_uri) =
            (oauth_code.trim(), code_verifier.trim(), redirect_uri.trim());
        if oauth_code.is_empty() || code_verifier.is_empty() || redirect_uri.is_empty() {
            return Err(ClientError::InvalidInput);
        }
        Ok(Request {
            url: format!("{}/recover/cf-prove", self.account_base),
            body: json!({
                "oauth_code": oauth_code,
                "code_verifier": code_verifier,
                "redirect_uri": redirect_uri,
            })
            .to_string(),
        })
    }
}

fn answer<T: serde::de::DeserializeOwned>(status: u16, body: &[u8]) -> Result<T, ClientError> {
    if body.len() > MAX_ANSWER_BYTES {
        return Err(ClientError::Service);
    }
    if status == 200 {
        return serde_json::from_slice(body).map_err(|_| ClientError::Service);
    }
    let code = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/code")
                .and_then(|c| c.as_str().map(str::to_owned))
        })
        .unwrap_or_default();
    Err(match (status, code.as_str()) {
        (401, "totp_required") => ClientError::TotpRequired,
        (401, _) => ClientError::Refused,
        (409, "account_exists") => ClientError::AccountExists,
        (429, _) => ClientError::RateLimited,
        _ => ClientError::Service,
    })
}

pub fn sign_up_request(email: &str, account_password: &str) -> Result<Request, ClientError> {
    WARD.sign_up_request(email, account_password)
}

/// Sign-up with an optional Base32 authenticator seed (Contracts v1.3).
pub fn sign_up_with_totp_request(
    email: &str,
    account_password: &str,
    totp_seed: Option<&str>,
) -> Result<Request, ClientError> {
    WARD.sign_up_with_totp_request(email, account_password, totp_seed)
}

/// The new account's id.
pub fn read_sign_up(status: u16, body: &[u8]) -> Result<String, ClientError> {
    #[derive(Deserialize)]
    struct Answer {
        account_id: String,
    }
    answer::<Answer>(status, body).map(|a| a.account_id)
}

pub fn sign_in_request(
    email: &str,
    account_password: &str,
    totp_code: Option<&str>,
) -> Result<Request, ClientError> {
    WARD.sign_in_request(email, account_password, totp_code)
}

/// OAuth sign-in (`POST /login/oauth`).
pub fn login_oauth_request(
    provider: &str,
    id_token: &str,
    nonce: Option<&str>,
) -> Result<Request, ClientError> {
    WARD.login_oauth_request(provider, id_token, nonce)
}

/// Replace an account's email login or authenticator using a `level1_session` token (Contracts v1.3).
pub fn bind_email_with_session_request(
    level1_session: &str,
    email: &str,
    account_password: &str,
    totp_seed: Option<&str>,
) -> Result<Request, ClientError> {
    WARD.bind_email_with_session_request(level1_session, email, account_password, totp_seed)
}

/// Replace an account's email login or authenticator using a Cloudflare `recovery_session` (R9, Contracts v1.4).
pub fn bind_email_with_recovery_request(
    recovery_session: &str,
    email: &str,
    account_password: &str,
    totp_seed: Option<&str>,
) -> Result<Request, ClientError> {
    WARD.bind_email_with_recovery_request(recovery_session, email, account_password, totp_seed)
}

/// Build `POST /recover/cf-prove`.
pub fn cf_prove_request(
    oauth_code: &str,
    code_verifier: &str,
    redirect_uri: &str,
) -> Result<Request, ClientError> {
    WARD.cf_prove_request(oauth_code, code_verifier, redirect_uri)
}

/// Parse the response of `POST /recover/cf-prove` (Contracts v1.4).
pub fn read_cf_prove(status: u16, body: &[u8]) -> Result<CfProved, ClientError> {
    let proved: CfProved = answer(status, body)?;
    if proved.account_id.is_empty() || proved.recovery_session.is_empty() {
        return Err(ClientError::Service);
    }
    if proved
        .sync_worker_url
        .as_deref()
        .is_some_and(|url| !url.starts_with("https://"))
    {
        return Err(ClientError::Service);
    }
    Ok(proved)
}

pub fn read_sign_in(status: u16, body: &[u8]) -> Result<SignedIn, ClientError> {
    let signed_in: SignedIn = answer(status, body)?;
    // The device is about to send a proof there.
    if signed_in
        .sync_worker_url
        .as_deref()
        .is_some_and(|url| !url.starts_with("https://"))
    {
        return Err(ClientError::Service);
    }
    Ok(signed_in)
}

/// Make an account and return its id, which is the vault's account id (C1). The account password
/// must differ from the master password; only the caller knows both.
pub fn sign_up(
    transport: &impl Transport,
    email: &str,
    account_password: &str,
) -> Result<String, ClientError> {
    sign_up_with_totp(transport, email, account_password, None)
}

/// Make an account with an optional Base32 authenticator seed and return its id.
pub fn sign_up_with_totp(
    transport: &impl Transport,
    email: &str,
    account_password: &str,
    totp_seed: Option<&str>,
) -> Result<String, ClientError> {
    let request = sign_up_with_totp_request(email, account_password, totp_seed)?;
    let (status, body) = transport.post(&request).map_err(ClientError::Offline)?;
    read_sign_up(status, &body)
}

pub fn sign_in(
    transport: &impl Transport,
    email: &str,
    account_password: &str,
    totp_code: Option<&str>,
) -> Result<SignedIn, ClientError> {
    let request = sign_in_request(email, account_password, totp_code)?;
    let (status, body) = transport.post(&request).map_err(ClientError::Offline)?;
    read_sign_in(status, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_verifier_ignores_address_case_and_password_form_and_nothing_else() {
        // "é" composed and decomposed.
        let a = account_pw_verifier("Ward-Dev@Example.com ", "caf\u{e9} made up");
        assert_eq!(
            a,
            account_pw_verifier("ward-dev@example.com", "cafe\u{301} made up")
        );
        assert!(a.as_ref().is_some_and(|v| v.len() == 64));
        assert_ne!(
            a,
            account_pw_verifier("other@example.com", "caf\u{e9} made up")
        );
        assert_ne!(
            a,
            account_pw_verifier("ward-dev@example.com", "cafe made up")
        );
        assert_eq!(account_pw_verifier("not-an-address", "made up"), None);
    }
}
