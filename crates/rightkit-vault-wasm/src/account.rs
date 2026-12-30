//! The level-1 account service (contract C4) as the web vault calls it. The verifier, sign-up and sign-in are
//! `rightkit_account_service::client`'s, the one implementation every platform uses. Cloudflare set-up and the recovery
//! proof are not in that client yet, so their bodies are here: bytes are lower-case hex.
#![deny(unsafe_code)]

pub use rightkit_account_client::ACCOUNT_BASE;
use rightkit_account_client::{self as client, ClientError};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{Code, CoreError, Result};
use crate::origin::PinnedOrigin;

pub const MIN_ACCOUNT_PASSWORD_CHARS: usize = 8;
const MAX_ANSWER_BYTES: usize = 64 * 1024;

fn bad_input() -> CoreError {
    CoreError::invalid("Enter an email address and the account password.")
}

/// An email address as the service and the salt see it.
pub fn normalize_email(email: &str) -> Result<String> {
    client::normalize_email(email).ok_or_else(|| CoreError::invalid("Enter an email address."))
}

/// `account_pw_verifier` of C4.
pub fn account_pw_verifier(email: &str, password: &str) -> Result<Zeroizing<String>> {
    client::account_pw_verifier(email, password)
        .map(Zeroizing::new)
        .ok_or_else(bad_input)
}

/// One POST for the page's adapter to send. The body may hold a verifier or a ticket: it is zeroed on drop.
pub struct AccountRequest {
    pub url: String,
    pub body: Zeroizing<String>,
}

impl core::fmt::Debug for AccountRequest {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "AccountRequest({})", self.url)
    }
}

fn request<T: Serialize>(path: &str, body: &T) -> Result<AccountRequest> {
    Ok(AccountRequest {
        url: format!("{ACCOUNT_BASE}{path}"),
        body: Zeroizing::new(serde_json::to_string(body).map_err(|_| CoreError::internal())?),
    })
}

/// The body of `POST /cf/provision` (Contracts v1.3: authenticates with `level1_session`, never `access_ticket`).
#[derive(Serialize)]
pub struct Provision<'a> {
    pub level1_session: &'a str,
    pub oauth_code: &'a str,
    pub code_verifier: &'a str,
    pub redirect_uri: &'a str,
    pub worker_bundle_hashes: &'a serde_json::Value,
    /// `{entry}`: the root self-enrolment of the new vault.
    pub owner_claim: &'a serde_json::Value,
    /// The C2 proof key, and the salt and cost its keys were derived with.
    pub public_key: &'a str,
    pub salt: &'a str,
    pub kdf: &'a serde_json::Value,
}

#[derive(Serialize)]
struct CfProveBody<'a> {
    oauth_code: &'a str,
    code_verifier: &'a str,
    redirect_uri: &'a str,
}

fn sent(request: client::Request) -> AccountRequest {
    AccountRequest {
        url: request.url,
        body: Zeroizing::new(request.body),
    }
}

pub fn signup_email(email: &str, account_password: &str) -> Result<AccountRequest> {
    signup_email_with_totp(email, account_password, None)
}

pub fn signup_email_with_totp(
    email: &str,
    account_password: &str,
    totp_seed: Option<&str>,
) -> Result<AccountRequest> {
    client::sign_up_with_totp_request(email, account_password, totp_seed)
        .map(sent)
        .map_err(client_refusal)
}

pub fn login_email(
    email: &str,
    account_password: &str,
    totp_code: Option<&str>,
) -> Result<AccountRequest> {
    client::sign_in_request(email, account_password, totp_code)
        .map(sent)
        .map_err(client_refusal)
}

pub fn login_oauth(provider: &str, id_token: &str, nonce: Option<&str>) -> Result<AccountRequest> {
    client::login_oauth_request(provider, id_token, nonce)
        .map(sent)
        .map_err(client_refusal)
}

pub fn bind_email_with_session(
    level1_session: &str,
    email: &str,
    account_password: &str,
    totp_seed: Option<&str>,
) -> Result<AccountRequest> {
    client::bind_email_with_session_request(level1_session, email, account_password, totp_seed)
        .map(sent)
        .map_err(client_refusal)
}

pub fn bind_email_with_recovery(
    recovery_session: &str,
    email: &str,
    account_password: &str,
    totp_seed: Option<&str>,
) -> Result<AccountRequest> {
    client::bind_email_with_recovery_request(recovery_session, email, account_password, totp_seed)
        .map(sent)
        .map_err(client_refusal)
}

/// The client's refusals in our own sentences.
fn client_refusal(error: ClientError) -> CoreError {
    match error {
        ClientError::InvalidInput => bad_input(),
        ClientError::AccountExists => CoreError::new(
            Code::Conflict,
            "There is already an account for this email.",
        ),
        ClientError::Refused => CoreError::new(Code::SignIn, "That sign-in was not accepted."),
        ClientError::TotpRequired => {
            CoreError::new(Code::SignIn, "Enter the code from your authenticator app.")
        }
        ClientError::RateLimited => CoreError::new(
            Code::Throttled,
            "Too many attempts. Wait a minute and try again.",
        ),
        ClientError::Offline(_) | ClientError::Service => CoreError::new(
            Code::Sync,
            "Ward's account service did not answer. Try again.",
        ),
    }
}

pub fn provision(body: &Provision<'_>) -> Result<AccountRequest> {
    request("/cf/provision", body)
}

pub fn cf_prove(
    oauth_code: &str,
    code_verifier: &str,
    redirect_uri: &str,
) -> Result<AccountRequest> {
    request(
        "/recover/cf-prove",
        &CfProveBody {
            oauth_code,
            code_verifier,
            redirect_uri,
        },
    )
}

/// The service's refusals are `{"error":{"code","message"}}`. Only the code is read, and only to pick one of our own
/// sentences: the service's words are never shown.
fn refusal(status: u16, body: &str) -> CoreError {
    #[derive(Deserialize)]
    struct Body {
        error: Refused,
    }
    #[derive(Deserialize)]
    struct Refused {
        code: String,
    }
    let code = (body.len() <= MAX_ANSWER_BYTES)
        .then(|| serde_json::from_str::<Body>(body).ok())
        .flatten()
        .map(|b| b.error.code);
    match code.as_deref() {
        Some("ticket_refused") => {
            return CoreError::new(
                Code::SignIn,
                "That took too long. Sign in and connect again.",
            )
        }
        Some("vault_exists" | "vault_taken") => {
            return CoreError::new(
                Code::Conflict,
                "This account or address already has a vault.",
            )
        }
        Some("provision_unavailable") => {
            return CoreError::new(
                Code::Unsupported,
                "Ward's service cannot set up Cloudflare yet.",
            )
        }
        _ => {}
    }
    match status {
        401 | 403 => CoreError::new(Code::SignIn, "That sign-in was not accepted."),
        409 => CoreError::new(Code::Conflict, "This account already has a vault."),
        429 => CoreError::new(
            Code::Throttled,
            "Too many attempts. Wait a minute and try again.",
        ),
        _ => CoreError::new(
            Code::Sync,
            "Ward's account service did not answer. Try again.",
        ),
    }
}

fn answer<'a, T: Deserialize<'a>>(status: u16, body: &'a str) -> Result<T> {
    if status != 200 {
        return Err(refusal(status, body));
    }
    if body.len() > MAX_ANSWER_BYTES {
        return Err(refusal(0, ""));
    }
    serde_json::from_str(body).map_err(|_| refusal(0, ""))
}

fn id_ok(id: &str) -> Result<String> {
    if crate::session::valid_id(id) {
        Ok(id.to_string())
    } else {
        Err(refusal(0, ""))
    }
}

pub fn read_signup(status: u16, body: &str) -> Result<String> {
    id_ok(&client::read_sign_up(status, body.as_bytes()).map_err(client_refusal)?)
}

/// What a sign-in gives: who, where the vault is (none before setup), the short-lived Worker ticket (C3)
/// and the level-1 session token (Contracts v1.3, accepted only at the account service).
#[derive(Debug, Clone)]
pub struct SignedIn {
    pub account_id: String,
    pub sync_worker: Option<PinnedOrigin>,
    pub ticket: Zeroizing<String>,
    pub ticket_expires_at: u64,
    pub level1_session: Zeroizing<String>,
    pub session_expires_at: u64,
}

pub fn read_login(status: u16, body: &str) -> Result<SignedIn> {
    let a = client::read_sign_in(status, body.as_bytes()).map_err(client_refusal)?;
    Ok(SignedIn {
        account_id: id_ok(&a.account_id)?,
        sync_worker: a
            .sync_worker_url
            .filter(|u| !u.is_empty())
            .map(|u| PinnedOrigin::parse(&u))
            .transpose()?,
        ticket: Zeroizing::new(a.access_ticket),
        ticket_expires_at: a.ticket_expires_at,
        level1_session: Zeroizing::new(a.level1_session),
        session_expires_at: a.session_expires_at,
    })
}

pub fn read_provision(status: u16, body: &str) -> Result<PinnedOrigin> {
    #[derive(Deserialize)]
    struct Answer {
        sync_worker_url: String,
    }
    PinnedOrigin::parse(&answer::<Answer>(status, body)?.sync_worker_url)
}

/// What `POST /recover/cf-prove` returns (Contracts v1.4): `recovery_session` for `/login/bind`
/// only, and when a Worker is provisioned, `sync_worker`, `recovery_ticket`, and `access_ticket`.
#[derive(Debug, Clone)]
pub struct CfProved {
    pub account_id: String,
    pub recovery_session: Zeroizing<String>,
    pub session_expires_at: u64,
    pub sync_worker: Option<PinnedOrigin>,
    pub recovery_ticket: Option<Zeroizing<String>>,
    pub access_ticket: Option<Zeroizing<String>>,
    pub ticket_expires_at: u64,
}

pub fn read_cf_prove(status: u16, body: &str) -> Result<CfProved> {
    let a = client::read_cf_prove(status, body.as_bytes()).map_err(client_refusal)?;
    Ok(CfProved {
        account_id: id_ok(&a.account_id)?,
        recovery_session: Zeroizing::new(a.recovery_session),
        session_expires_at: a.session_expires_at,
        sync_worker: a
            .sync_worker_url
            .filter(|u| !u.is_empty())
            .map(|u| PinnedOrigin::parse(&u))
            .transpose()?,
        recovery_ticket: a
            .recovery_ticket
            .filter(|t| !t.is_empty())
            .map(Zeroizing::new),
        access_ticket: a
            .access_ticket
            .filter(|t| !t.is_empty())
            .map(Zeroizing::new),
        ticket_expires_at: a.ticket_expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_the_services_client_and_carry_no_password() -> Result<()> {
        let r = login_email("Ward-Dev@Example.com ", "made up password", Some(" "))?;
        assert_eq!(
            r.url,
            "https://ward.orthiclabs.com/api/account/v1/login/email"
        );
        assert!(!r.body.contains("made up password"));
        assert!(!r.body.contains("totp_code"));
        let verifier = account_pw_verifier("ward-dev@example.com", "made up password")?;
        assert_eq!(verifier.len(), 64);
        assert!(r.body.contains(verifier.as_str()));
        Ok(())
    }

    #[test]
    fn answers_are_checked() {
        let ok = r#"{"account_id":"acct_1","access_ticket":"t","ticket_expires_at":9,"level1_session":"s","session_expires_at":9,"sync_worker_url":"https://w.example.workers.dev"}"#;
        assert!(read_login(200, ok).is_ok());
        let forged = ok.replace("https://w.example.workers.dev", "http://evil.example.com");
        assert!(read_login(200, &forged).is_err());
        assert_eq!(
            read_login(401, "").map_err(|e| e.code()).err(),
            Some(Code::SignIn)
        );
        assert_eq!(
            read_signup(409, r#"{"error":{"code":"account_exists"}}"#)
                .map_err(|e| e.code())
                .err(),
            Some(Code::Conflict)
        );
    }
}
