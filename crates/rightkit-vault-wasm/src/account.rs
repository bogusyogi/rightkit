//! The level-1 account service (contract C4) as the web vault calls it. The verifier, sign-up and sign-in are
//! `rightkit_account_service::client`'s, the one implementation every platform uses. Cloudflare set-up and the recovery
//! proof are not in that client yet, so their bodies are here: bytes are lower-case hex.
#![deny(unsafe_code)]

pub use rightkit_account_client::ACCOUNT_BASE;
use rightkit_account_client::{self as client, ClientError};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::app::app;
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
    app()
        .account_pw_verifier(email, password)
        .map(Zeroizing::new)
        .ok_or_else(bad_input)
}

/// One POST for the page's adapter to send. The body may hold a verifier or a ticket: it is zeroed on drop.
pub struct AccountRequest {
    pub url: String,
    pub body: Zeroizing<String>,
    /// Send the account site's session cookie along. Only where the session itself is the credential.
    pub with_session: bool,
}

impl core::fmt::Debug for AccountRequest {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "AccountRequest({})", self.url)
    }
}

fn request<T: Serialize>(path: &str, body: &T) -> Result<AccountRequest> {
    Ok(AccountRequest {
        url: format!("{}{path}", app().account_base),
        body: Zeroizing::new(serde_json::to_string(body).map_err(|_| CoreError::internal())?),
        with_session: false,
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
        with_session: false,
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
    app()
        .sign_up_with_totp_request(email, account_password, totp_seed)
        .map(sent)
        .map_err(client_refusal)
}

pub fn login_email(
    email: &str,
    account_password: &str,
    totp_code: Option<&str>,
) -> Result<AccountRequest> {
    app()
        .sign_in_request(email, account_password, totp_code)
        .map(sent)
        .map_err(client_refusal)
}

pub fn login_oauth(provider: &str, id_token: &str, nonce: Option<&str>) -> Result<AccountRequest> {
    app()
        .login_oauth_request(provider, id_token, nonce)
        .map(sent)
        .map_err(client_refusal)
}

pub fn bind_email_with_session(
    level1_session: &str,
    email: &str,
    account_password: &str,
    totp_seed: Option<&str>,
) -> Result<AccountRequest> {
    app()
        .bind_email_with_session_request(level1_session, email, account_password, totp_seed)
        .map(sent)
        .map_err(client_refusal)
}

pub fn bind_email_with_recovery(
    recovery_session: &str,
    email: &str,
    account_password: &str,
    totp_seed: Option<&str>,
) -> Result<AccountRequest> {
    app()
        .bind_email_with_recovery_request(recovery_session, email, account_password, totp_seed)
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
        )
        .because("account_taken"),
        ClientError::Refused => CoreError::new(Code::SignIn, "That sign-in was not accepted."),
        ClientError::TotpRequired => {
            CoreError::new(Code::SignIn, "Enter the code from your authenticator app.")
        }
        ClientError::RateLimited => CoreError::new(
            Code::Throttled,
            "Too many attempts. Wait a minute and try again.",
        ),
        ClientError::Offline(_) | ClientError::Service => {
            CoreError::new(Code::Sync, app().service_silent)
        }
    }
}

/// `POST /session`: is this browser signed in at the account site, and as whom?
pub fn session() -> Result<AccountRequest> {
    Ok(AccountRequest {
        with_session: true,
        ..request("/session", &serde_json::json!({}))?
    })
}

/// `POST /login/bind` with the Cloudflare proof alone: the vault's account becomes that of the signed-in person.
pub fn bind_session_with_recovery(recovery_session: &str) -> Result<AccountRequest> {
    Ok(AccountRequest {
        with_session: true,
        ..request(
            "/login/bind",
            &serde_json::json!({ "recovery_session": recovery_session }),
        )?
    })
}

/// Where a browser stands at the account site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    WithVault,
    WithoutVault,
    SignedOut,
    EmailUnverified,
    RateLimited,
    /// The account site did not answer the service, or shop sign-in is not set up.
    IdentityUnavailable,
    Offline,
}

impl SessionState {
    /// The refusal in our own sentence; for a signed-in state there is none.
    pub fn error(self) -> Option<CoreError> {
        let (code, message) = match self {
            Self::WithVault | Self::WithoutVault => return None,
            Self::SignedOut => (Code::SignIn, "Sign in to your account first."),
            Self::EmailUnverified => (
                Code::SignIn,
                "Confirm your email address first. Open the link we sent you.",
            ),
            Self::RateLimited => (
                Code::Throttled,
                "Too many attempts. Wait a minute and try again.",
            ),
            Self::IdentityUnavailable | Self::Offline => (Code::Sync, app().service_silent),
        };
        Some(CoreError::new(code, message))
    }
}

/// The answer to [`bind_session_with_recovery`].
pub fn read_session_bind(status: u16, body: &str) -> Result<SignedIn> {
    if status == 200 {
        return read_login(status, body);
    }
    Err(match refusal_code(body).as_deref() {
        Some("account_exists") => CoreError::new(
            Code::Conflict,
            "The account you are signed in to already has a vault.",
        ),
        Some("ticket_refused") => CoreError::new(
            Code::SignIn,
            "That took too long. Connect Cloudflare again.",
        ),
        _ => read_session(status, body)
            .0
            .error()
            .unwrap_or_else(|| refusal(0, "")),
    })
}

/// The address `/session` adds to a sign-in's answer.
fn session_email(body: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Body {
        email: String,
    }
    serde_json::from_str::<Body>(body)
        .ok()
        .map(|b| b.email)
        .filter(|email| !email.is_empty())
}

/// The answer to [`session`]. An answer that is not understood is never "signed out".
pub fn read_session(status: u16, body: &str) -> (SessionState, Option<SignedIn>) {
    if status == 200 {
        return match read_login(status, body) {
            Ok(mut signed_in) if session_email(body).is_some() => {
                signed_in.email = session_email(body);
                let state = if signed_in.sync_worker.is_some() {
                    SessionState::WithVault
                } else {
                    SessionState::WithoutVault
                };
                (state, Some(signed_in))
            }
            _ => (SessionState::IdentityUnavailable, None),
        };
    }
    let state = match (status, refusal_code(body).as_deref()) {
        (0, _) => SessionState::Offline,
        (401, Some("signed_out")) => SessionState::SignedOut,
        (403, Some("email_unverified")) => SessionState::EmailUnverified,
        (429, _) => SessionState::RateLimited,
        _ => SessionState::IdentityUnavailable,
    };
    (state, None)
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
fn refusal_code(body: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Body {
        error: Refused,
    }
    #[derive(Deserialize)]
    struct Refused {
        code: String,
    }
    (body.len() <= MAX_ANSWER_BYTES)
        .then(|| serde_json::from_str::<Body>(body).ok())
        .flatten()
        .map(|b| b.error.code)
}

/// The sentence for a refusal the service names. One that asks the person to do something says what.
fn named_refusal(named: &str) -> Option<CoreError> {
    let (code, message) = match named {
        "ticket_refused" => (
            Code::SignIn,
            "That took too long. Sign in and connect again.",
        ),
        "vault_exists" => (
            Code::Conflict,
            "This account already has a vault in another place. Sign in to the Cloudflare account it is in.",
        ),
        "vault_taken" => (
            Code::Conflict,
            "The vault in that Cloudflare account belongs to another account. Sign in with that one, or connect another Cloudflare account.",
        ),
        "provision_unavailable" => (Code::Unsupported, app().cannot_set_up),
        "not_the_owner" => (
            Code::SignIn,
            "Only the owner of a Cloudflare account can do this. Sign in to Cloudflare as its owner and connect again.",
        ),
        "choose_cloudflare_account" => (
            Code::Conflict,
            "Allow one Cloudflare account only, then connect again.",
        ),
        "cloudflare_refused" => (
            Code::SignIn,
            "Cloudflare did not accept that sign-in. Connect again.",
        ),
        "setup_failed" | "claim_failed" => (
            Code::Sync,
            "The set-up in your Cloudflare account did not finish. Connect again to go on with it.",
        ),
        "bundle_mismatch" => (
            Code::Unsupported,
            "This page is not up to date. Reload it and connect again.",
        ),
        // The permission outlives the visit unless the person ends it.
        "revoke_failed" => (
            Code::Sync,
            "Cloudflare did not take back the permission you gave. Remove it in your Cloudflare account, then connect again.",
        ),
        "upstream_error" => (
            Code::Sync,
            "Cloudflare did not answer as expected. Wait a moment and connect again.",
        ),
        "storage_error" | "config_error" => (
            Code::Sync,
            "The account service has a fault of its own. Nothing was lost; try again later.",
        ),
        "bad_request" => (
            Code::Unsupported,
            "The account service did not understand this page. Reload it and try again.",
        ),
        "not_proven" => (
            Code::SignIn,
            "No vault known here is in that Cloudflare account, or you are not the account's owner.",
        ),
        "choose_account" => (
            Code::Conflict,
            "That Cloudflare account holds more than one vault, and it does not say which is yours. Open yours on a device that has it.",
        ),
        _ => return None,
    };
    let error = CoreError::new(code, message);
    Some(match reason_of(named) {
        Some(reason) => error.because(reason),
        None => error,
    })
}

/// `View::error_code` of a refusal the service names.
fn reason_of(named: &str) -> Option<&'static str> {
    Some(match named {
        "ticket_refused" => "too_slow",
        "vault_taken" => "other_account",
        "not_the_owner" | "not_proven" => "none_eligible",
        "choose_cloudflare_account" | "choose_account" => "several_eligible",
        "bundle_mismatch" | "bad_request" => "page_outdated",
        "revoke_failed" => "permission_kept",
        "upstream_error" => "cloudflare_unexpected",
        "storage_error" | "config_error" => "service_fault",
        _ => return None,
    })
}

fn refusal(status: u16, body: &str) -> CoreError {
    if let Some(named) = refusal_code(body).as_deref().and_then(named_refusal) {
        return named;
    }
    match status {
        401 | 403 => CoreError::new(Code::SignIn, "That sign-in was not accepted."),
        409 => CoreError::new(Code::Conflict, "The account service refused. Try again."),
        429 => CoreError::new(
            Code::Throttled,
            "Too many attempts. Wait a minute and try again.",
        ),
        _ => CoreError::new(Code::Sync, app().service_silent),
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
    /// The address signed in at the account site; only [`session`] gives it.
    pub email: Option<String>,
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
        email: None,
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
    let a = client::read_cf_prove(status, body.as_bytes()).map_err(|error| {
        refusal_code(body)
            .as_deref()
            .and_then(named_refusal)
            .unwrap_or_else(|| client_refusal(error))
    })?;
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
    fn each_answer_about_the_account_site_has_one_meaning() -> Result<()> {
        let request = session()?;
        assert!(request.with_session);
        assert!(request.url.ends_with("/api/account/v1/session"));
        assert!(!login_email("a@example.com", "made up password", None)?.with_session);

        let with = r#"{"account_id":"acct_1","access_ticket":"t","ticket_expires_at":9,"level1_session":"s","session_expires_at":9,"email":"a@example.com","sync_worker_url":"https://w.example.workers.dev"}"#;
        let without = with.replace(r#","sync_worker_url":"https://w.example.workers.dev""#, "");
        let nameless = with.replace(r#""email":"a@example.com","#, "");
        let refused = |code: &str| format!(r#"{{"error":{{"code":"{code}"}}}}"#);
        for (status, body, state) in [
            (200, with.to_string(), SessionState::WithVault),
            (200, without, SessionState::WithoutVault),
            (200, nameless, SessionState::IdentityUnavailable),
            (200, "<html>".to_string(), SessionState::IdentityUnavailable),
            (401, refused("signed_out"), SessionState::SignedOut),
            (401, String::new(), SessionState::IdentityUnavailable),
            (
                403,
                refused("email_unverified"),
                SessionState::EmailUnverified,
            ),
            (
                403,
                refused("origin_refused"),
                SessionState::IdentityUnavailable,
            ),
            (429, refused("rate_limited"), SessionState::RateLimited),
            (502, String::new(), SessionState::IdentityUnavailable),
            (0, String::new(), SessionState::Offline),
        ] {
            let (read, signed_in) = read_session(status, &body);
            assert_eq!(read, state, "{status} {body}");
            assert_eq!(
                signed_in.is_some(),
                read.error().is_none(),
                "{status} {body}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_refused_move_to_the_signed_in_person_says_why() {
        let refused = |code: &str| format!(r#"{{"error":{{"code":"{code}"}}}}"#);
        for (status, code, words) in [
            (401, "signed_out", "Sign in to your account"),
            (401, "ticket_refused", "took too long"),
            (403, "email_unverified", "Confirm your email"),
            (409, "account_exists", "already has a vault"),
            (502, "upstream_error", "did not answer"),
        ] {
            let error = read_session_bind(status, &refused(code)).map_err(|e| e.message());
            assert!(error.is_err_and(|m| m.contains(words)), "{code}");
        }
    }

    #[test]
    fn each_refusal_of_a_set_up_and_a_proof_says_what_happened_or_what_to_do() {
        let refused = |code: &str| format!(r#"{{"error":{{"code":"{code}","message":"theirs"}}}}"#);
        for (status, code, words) in [
            (403, "not_the_owner", "as its owner"),
            (
                409,
                "choose_cloudflare_account",
                "one Cloudflare account only",
            ),
            (409, "bundle_mismatch", "Reload"),
            (409, "vault_exists", "in another place"),
            (409, "vault_taken", "belongs to another account"),
            (502, "upstream_error", "Cloudflare did not answer"),
            (503, "storage_error", "fault of its own"),
            (503, "config_error", "fault of its own"),
            (400, "bad_request", "Reload"),
            (401, "cloudflare_refused", "Connect again"),
            (502, "setup_failed", "did not finish"),
            (502, "claim_failed", "did not finish"),
            (502, "revoke_failed", "Remove it in your Cloudflare account"),
            (403, "not_proven", "No vault known here"),
            (409, "choose_account", "more than one vault"),
        ] {
            let body = refused(code);
            for said in [
                read_provision(status, &body).map_err(|e| e.message()).err(),
                read_cf_prove(status, &body).map_err(|e| e.message()).err(),
            ] {
                let said = said.unwrap_or_default();
                assert!(
                    said.contains(words) && !said.contains("theirs"),
                    "{code}: {said}"
                );
            }
        }
        let unnamed = read_provision(409, &refused("a_new_code")).map_err(|e| e.message());
        assert!(unnamed.is_err_and(|m| !m.contains("vault")));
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
